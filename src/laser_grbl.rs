// =============================================================================
// EH3D-SERVER - src/laser_grbl.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The link of a laser machine to its GRBL controller over TCP (a grblHAL board with a network port, or a serial port behind a network bridge),
//! for its inputs: with `grbl_link = tcp` the server asks the controller for its status report (the real-time `?`, one byte) every `grbl_poll_ms`
//! and reads the enclosure, the air assist and the focus from the `Pn:` field by the rules of the machine (`pin_enclosure_closed`,
//! `pin_air_assist_on`, `pin_focused`), as `POST .../laser/inputs` does with a report a program sends. Off by default.
//!
//! The link sends nothing but `?`: no program, no setting, no command that moves the machine or lights the laser; the jobs still run in the
//! simulator of the plugin. A report that cannot be read, a lost connection or a controller that does not answer within `grbl_timeout_ms` records
//! nothing, so after `interlock_max_age_s` the inputs count as open, off and not focused and the laser does not fire (fail-safe). The link starts the
//! first time the server is asked about the machine and ends when the machine is gone, the switch is turned off or the address changes.

use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::laser::{pins_of_status, Inputs, LaserConfig, LaserEngine};
use crate::state::AppState;

/// The most bytes read while waiting for one status report (the welcome line, `ok` lines and the report itself).
const MAX_WAIT_BYTES: usize = 4096;
/// The longest pause between two tries to reach a controller that does not answer.
const MAX_BACKOFF: Duration = Duration::from_secs(5);

/// The status report of a GRBL controller out of what it sent: the last complete `<...>`, if there is one.
pub fn complete_report(bytes: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(bytes);
    let end = text.rfind('>')?;
    let start = text[..end].rfind('<')?;
    Some(text[start..=end].to_string())
}

/// Asks the controller for its status report (`?`) and reads it, within `timeout`.
pub fn read_report(stream: &mut TcpStream, timeout: Duration) -> Result<String, String> {
    stream
        .write_all(b"?")
        .map_err(|e| format!("the controller could not be asked: {e}"))?;
    let deadline = Instant::now() + timeout;
    let mut got = Vec::new();
    let mut chunk = [0u8; 256];
    loop {
        if let Some(report) = complete_report(&got) {
            return Ok(report);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("the controller sent no status report in time".into());
        }
        if got.len() > MAX_WAIT_BYTES {
            return Err("the controller sent too much without a status report".into());
        }
        let _ = stream.set_read_timeout(Some(left.min(Duration::from_millis(200))));
        match stream.read(&mut chunk) {
            Ok(0) => return Err("the controller closed the connection".into()),
            Ok(n) => got.extend_from_slice(&chunk[..n]),
            Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(e) => return Err(format!("the connection to the controller failed: {e}")),
        }
    }
}

/// The three inputs of a status report by the rules of the machine.
pub fn inputs_of_report(report: &str, cfg: &LaserConfig) -> Result<Inputs, String> {
    let pins = pins_of_status(report)?;
    Ok(Inputs::from_pins(&pins, cfg))
}

/// What a link is doing now, for `GET /work/machines/{id}`.
#[derive(Debug, Clone, Default)]
struct LinkState {
    address: String,
    running: bool,
    connected: bool,
    reports: u64,
    last_report: Option<Instant>,
    last_error: Option<String>,
}

/// The links of the laser machines to their controllers.
#[derive(Default)]
pub struct GrblLinks {
    links: Mutex<HashMap<String, LinkState>>,
}

impl GrblLinks {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, LinkState>) -> R) -> R {
        let mut g = self.links.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    /// Starts the link of the machine when its settings ask for one and none runs for that address. The link reads the settings again at every report.
    pub fn ensure(
        self: &Arc<Self>,
        st: &Arc<AppState>,
        engine: &Arc<LaserEngine>,
        machine: &str,
        cfg: &LaserConfig,
    ) {
        if !cfg.grbl_link {
            return;
        }
        let address = cfg.grbl_address.clone();
        let start = self.with(|links| {
            let state = links.entry(machine.to_string()).or_default();
            if state.running && state.address == address {
                return false;
            }
            *state = LinkState {
                address: address.clone(),
                running: true,
                ..LinkState::default()
            };
            true
        });
        if !start {
            return;
        }
        let links = Arc::clone(self);
        let engine = Arc::clone(engine);
        let weak: Weak<AppState> = Arc::downgrade(st);
        let name = machine.to_string();
        std::thread::spawn(move || {
            let current = || {
                let st = weak.upgrade()?;
                let settings = crate::plugins::work_machine_settings(&st, &name, "laser")?;
                LaserConfig::from_settings(&settings).ok()
            };
            let record = |inputs: Inputs| {
                engine.record_inputs(&name, inputs);
            };
            let event = |state: &str, detail: &str| {
                if let Some(st) = weak.upgrade() {
                    st.audit.event(
                        "laser_grbl_link",
                        &[("machine", &name), ("state", state), ("detail", detail)],
                    );
                }
            };
            links.run(&name, &address, current, record, event);
        });
    }

    /// The loop of one link: asks for a report, records the inputs it gives and waits `grbl_poll_ms`, until `current` gives no settings (the machine
    /// or the server is gone) or settings that no longer ask for this link. A failure records nothing and waits longer each time, up to five seconds.
    pub fn run(
        &self,
        machine: &str,
        address: &str,
        current: impl Fn() -> Option<LaserConfig>,
        record: impl Fn(Inputs),
        event: impl Fn(&str, &str),
    ) {
        let mut stream: Option<TcpStream> = None;
        let mut failures: u32 = 0;
        while let Some(cfg) = current() {
            if !cfg.grbl_link || cfg.grbl_address != address {
                break;
            }
            let timeout = Duration::from_millis(cfg.grbl_timeout_ms);
            if stream.is_none() {
                match connect(address, timeout) {
                    Ok(s) => {
                        stream = Some(s);
                        self.with(|l| {
                            if let Some(st) = l.get_mut(machine) {
                                st.connected = true;
                            }
                        });
                        event("connected", address);
                    }
                    Err(e) => {
                        failures += 1;
                        self.fail(machine, &e);
                        std::thread::sleep(backoff(cfg.grbl_poll_ms, failures));
                        continue;
                    }
                }
            }
            let read = stream
                .as_mut()
                .map(|s| read_report(s, timeout))
                .unwrap_or_else(|| Err("no connection".into()))
                .and_then(|report| inputs_of_report(&report, &cfg));
            match read {
                Ok(inputs) => {
                    failures = 0;
                    record(inputs);
                    self.with(|l| {
                        if let Some(st) = l.get_mut(machine) {
                            st.reports += 1;
                            st.last_report = Some(Instant::now());
                            st.last_error = None;
                        }
                    });
                    std::thread::sleep(Duration::from_millis(cfg.grbl_poll_ms));
                }
                Err(e) => {
                    failures += 1;
                    if stream.take().is_some() {
                        event("lost", &e);
                    }
                    self.fail(machine, &e);
                    std::thread::sleep(backoff(cfg.grbl_poll_ms, failures));
                }
            }
        }
        self.with(|l| {
            if let Some(st) = l.get_mut(machine) {
                if st.address == address {
                    st.running = false;
                    st.connected = false;
                }
            }
        });
    }

    fn fail(&self, machine: &str, error: &str) {
        self.with(|l| {
            if let Some(st) = l.get_mut(machine) {
                st.connected = false;
                st.last_error = Some(error.to_string());
            }
        });
    }

    /// The state of the link of the machine: off when its settings ask for none.
    pub fn view(&self, machine: &str, cfg: &LaserConfig) -> Value {
        if !cfg.grbl_link {
            return json!({"mode": "off"});
        }
        self.with(|l| match l.get(machine) {
            Some(st) => json!({
                "mode": "tcp",
                "address": st.address,
                "running": st.running,
                "connected": st.connected,
                "reports": st.reports,
                "last_report_age_ms": st.last_report.map(|t| t.elapsed().as_millis() as u64),
                "last_error": st.last_error,
            }),
            None => json!({"mode": "tcp", "address": cfg.grbl_address, "running": false, "connected": false, "reports": 0}),
        })
    }
}

fn connect(address: &str, timeout: Duration) -> Result<TcpStream, String> {
    let target = address
        .to_socket_addrs()
        .map_err(|e| format!("{address} cannot be resolved: {e}"))?
        .next()
        .ok_or_else(|| format!("{address} has no address"))?;
    let stream = TcpStream::connect_timeout(&target, timeout)
        .map_err(|e| format!("the controller at {address} cannot be reached: {e}"))?;
    let _ = stream.set_nodelay(true);
    let _ = stream.set_write_timeout(Some(timeout));
    Ok(stream)
}

fn backoff(poll_ms: u64, failures: u32) -> Duration {
    let ms = poll_ms.saturating_mul(1u64 << failures.min(6));
    Duration::from_millis(ms).min(MAX_BACKOFF)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn cfg_for(address: &str) -> LaserConfig {
        LaserConfig::from_settings(&json!({
            "grbl_link": "tcp", "grbl_address": address, "grbl_poll_ms": 100, "grbl_timeout_ms": 500,
            "pin_enclosure_closed": "!D", "pin_air_assist_on": "X", "pin_focused": "!P",
        }))
        .unwrap()
    }

    #[test]
    fn the_settings_of_the_link_are_off_by_default_and_checked() {
        let d = LaserConfig::default();
        assert!(!d.grbl_link && d.grbl_address.is_empty());
        assert_eq!((d.grbl_poll_ms, d.grbl_timeout_ms), (250, 1000));
        assert!(cfg_for("127.0.0.1:23").grbl_link);
        for bad in [
            json!({"grbl_link": "tcp"}),
            json!({"grbl_link": "tcp", "grbl_address": "no-port"}),
            json!({"grbl_link": "tcp", "grbl_address": "a b:23"}),
            json!({"grbl_link": "serial", "grbl_address": "127.0.0.1:23"}),
            json!({"grbl_poll_ms": 50}),
            json!({"grbl_timeout_ms": 20000}),
            json!({"grbl_address": 23}),
        ] {
            assert!(LaserConfig::from_settings(&bad).is_err(), "{bad}");
        }
        assert!(
            !LaserConfig::from_settings(&json!({"grbl_link": "off"}))
                .unwrap()
                .grbl_link
        );
    }

    #[test]
    fn a_report_is_found_among_the_other_lines_of_the_controller() {
        assert_eq!(
            complete_report(
                b"Grbl 1.1h ['$' for help]\r\nok\r\n<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:XD>\r\n"
            )
            .as_deref(),
            Some("<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:XD>")
        );
        assert_eq!(complete_report(b"<Idle|MPos:0.0"), None);
        assert_eq!(complete_report(b"ok\r\n"), None);
        let cfg = cfg_for("127.0.0.1:23");
        assert_eq!(
            inputs_of_report("<Run|Pn:X>", &cfg).unwrap(),
            Inputs {
                enclosure_closed: true,
                air_assist_on: true,
                focused: true
            }
        );
        assert!(inputs_of_report("<Idle|Pn:d;rm>", &cfg).is_err());
    }

    #[test]
    fn the_link_reads_the_pins_of_a_controller_and_ends_when_the_settings_no_longer_ask_for_it() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let asked = Arc::new(AtomicUsize::new(0));
        let seen_by_server = Arc::clone(&asked);
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"Grbl 1.1h ['$' for help]\r\n").unwrap();
            let mut one = [0u8; 1];
            while let Ok(1) = s.read(&mut one) {
                // the link sends nothing but the real-time question
                assert_eq!(one[0], b'?');
                let n = seen_by_server.fetch_add(1, Ordering::SeqCst);
                let pins = if n == 0 { "XD" } else { "X" };
                if s.write_all(
                    format!("ok\r\n<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:{pins}>\r\n").as_bytes(),
                )
                .is_err()
                {
                    break;
                }
            }
        });
        let links = GrblLinks::default();
        links.with(|l| {
            l.insert(
                "l1".into(),
                LinkState {
                    address: address.clone(),
                    running: true,
                    ..LinkState::default()
                },
            );
        });
        let cfg = cfg_for(&address);
        let calls = AtomicUsize::new(0);
        let got = Mutex::new(Vec::new());
        let events = Mutex::new(Vec::new());
        links.run(
            "l1",
            &address,
            || (calls.fetch_add(1, Ordering::SeqCst) < 3).then(|| cfg.clone()),
            |i| got.lock().unwrap().push(i),
            |state, _| events.lock().unwrap().push(state.to_string()),
        );
        let got = got.into_inner().unwrap();
        assert_eq!(got.len(), 3, "{got:?}");
        // the door pin reported: the enclosure is open; then closed
        assert!(!got[0].enclosure_closed && got[1].enclosure_closed);
        assert!(got.iter().all(|i| i.air_assist_on && i.focused));
        assert_eq!(events.into_inner().unwrap(), ["connected"]);
        let view = links.view("l1", &cfg);
        assert_eq!(view["reports"], 3);
        assert_eq!(view["running"], false);
        assert_eq!(links.view("l1", &LaserConfig::default())["mode"], "off");
        drop(links);
        server.join().unwrap();
        assert_eq!(asked.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_controller_that_cannot_be_reached_records_nothing() {
        // a port that was free a moment ago: nothing listens there
        let address = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().to_string()
        };
        let links = GrblLinks::default();
        links.with(|l| {
            l.insert(
                "l2".into(),
                LinkState {
                    address: address.clone(),
                    running: true,
                    ..LinkState::default()
                },
            );
        });
        let cfg = cfg_for(&address);
        let calls = AtomicUsize::new(0);
        let got = Mutex::new(Vec::new());
        links.run(
            "l2",
            &address,
            || (calls.fetch_add(1, Ordering::SeqCst) < 2).then(|| cfg.clone()),
            |i| got.lock().unwrap().push(i),
            |_, _| {},
        );
        assert!(got.into_inner().unwrap().is_empty());
        let view = links.view("l2", &cfg);
        assert_eq!(view["connected"], false);
        assert!(
            view["last_error"]
                .as_str()
                .is_some_and(|e| e.contains("cannot be reached")),
            "{view}"
        );
        // a settings change of the address ends the link at once
        let other = cfg_for("127.0.0.1:1");
        links.run("l2", &address, || Some(other.clone()), |_| {}, |_, _| {});
    }
}
