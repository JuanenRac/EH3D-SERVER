// =============================================================================
// EH3D-SERVER - src/mqtt_publish.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The state of the server published on an MQTT broker of the owner, off unless `mqtt_publish_enabled` is on (docs/MQTT.md lists the topics and their JSON).
//!
//! It only speaks: it never subscribes, and whatever the broker sends besides its welcome and the answer to a ping is read and thrown away, so nothing that arrives
//! can order anything. The messages carry identifiers of machines, states, counts and a percentage: no name of a file, of a person or of a job, no address and no
//! secret. The line is plain TCP to an address of the local network, or TLS with the certificate of the broker pinned by its fingerprint.

use std::collections::BTreeMap;
use std::io::Write;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::bambu_mqtt::{
    ping_packet, publish_packet, read_packet, read_packet_within, MqttError, Packet,
};
use crate::config::ServerConfig;
use crate::jobs::JobState;
use crate::machines::Connection;
use crate::plugins::WorkState;
use crate::state::AppState;
use crate::sync::Locked;
use crate::tls_pin::{self, Bounded, PinnedStream};

/// The first part of every topic when `mqtt_topic_prefix` is empty.
pub const DEFAULT_PREFIX: &str = "eh3d";
/// The longest a connection, a write or an answer of the broker may take.
const TIMEOUT: Duration = Duration::from_secs(5);
/// How often the switch is looked at.
const STEP: Duration = Duration::from_millis(200);
/// The longest wait between two tries to reach a broker that does not answer.
const LONGEST_WAIT: Duration = Duration::from_secs(60);

const OFFLINE: &str = r#"{"online":false,"schema":1}"#;
const ONLINE: &str = r#"{"online":true,"schema":1}"#;

/// The wait before the next try after `failures` tries in a row that failed: 1, 2, 4... seconds, up to a minute.
pub fn retry_after(failures: u32) -> Duration {
    Duration::from_secs(1u64 << failures.saturating_sub(1).min(6)).min(LONGEST_WAIT)
}

/// Whether a text can be the first part of the topics: parts of letters, digits, `-` and `_`, joined by `/`.
pub fn prefix_ok(prefix: &str) -> bool {
    prefix.len() <= 64
        && prefix.split('/').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

/// Whether a password may go to this address with no TLS, and the state too: only this computer and the local network.
pub fn local_address(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            v6.is_loopback()
                || (v6.segments()[0] & 0xfe00) == 0xfc00
                || (v6.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    let length = u16::try_from(bytes.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&length.to_be_bytes());
    out.extend_from_slice(&bytes[..usize::from(length)]);
}

/// The packet that opens the conversation: a clean session, a last will (kept by the broker) that says the server is gone, and the user and password when there are.
pub fn connect_packet(
    client: &str,
    will_topic: &str,
    user: Option<&str>,
    password: Option<&str>,
    keep_alive_s: u16,
) -> Vec<u8> {
    let mut body = Vec::new();
    put_bytes(&mut body, b"MQTT");
    body.push(4);
    let mut flags = 0x02 | 0x04 | 0x20;
    if user.is_some() {
        flags |= 0x80;
        if password.is_some() {
            flags |= 0x40;
        }
    }
    body.push(flags);
    body.extend_from_slice(&keep_alive_s.to_be_bytes());
    put_bytes(&mut body, client.as_bytes());
    put_bytes(&mut body, will_topic.as_bytes());
    put_bytes(&mut body, OFFLINE.as_bytes());
    if let Some(user) = user {
        put_bytes(&mut body, user.as_bytes());
        if let Some(password) = password {
            put_bytes(&mut body, password.as_bytes());
        }
    }
    let mut out = vec![0x10];
    let mut n = body.len();
    loop {
        let mut byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(&body);
    out
}

/// A message the broker keeps and gives to whoever subscribes later.
fn retained(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut out = publish_packet(topic, payload);
    out[0] |= 0x01;
    out
}

/// What is published, by the end of its topic (`server`, `machines/<id>`).
pub fn snapshot(state: &AppState) -> BTreeMap<String, String> {
    let machines: Vec<(String, &'static str)> = state
        .machines
        .locked()
        .list()
        .iter()
        .map(|m| {
            let kind = match m.connection {
                Connection::Demo => "demo",
                Connection::Node { .. } => "node",
                Connection::Grbl { .. } => "grbl",
            };
            (m.id.clone(), kind)
        })
        .collect();
    let jobs: Vec<(String, JobState, usize, usize)> = state
        .jobs
        .locked()
        .list()
        .iter()
        .filter(|j| !j.state.finished())
        .map(|j| (j.machine.clone(), j.state, j.items_done, j.items_total))
        .collect();
    // the machines of the plugins (laser, CNC, 3D printers, pick and place...) and their jobs are kept apart from the ones above
    let others: Vec<(String, String)> = state
        .work
        .machines
        .locked()
        .list()
        .iter()
        .filter(|m| machines.iter().all(|x| x.0 != m.id))
        .map(|m| (m.id.clone(), m.plugin.clone()))
        .collect();
    let other_jobs: Vec<(String, WorkState, u64)> = state
        .work
        .jobs
        .locked()
        .list()
        .iter()
        .filter(|j| !j.state.finished() && others.iter().any(|m| m.0 == j.machine))
        .map(|j| (j.machine.clone(), j.state, j.percent()))
        .collect();
    let count = |wanted: fn(JobState) -> bool| jobs.iter().filter(|j| wanted(j.1)).count();
    let count_others =
        |wanted: fn(WorkState) -> bool| other_jobs.iter().filter(|j| wanted(j.1)).count();
    let mut out = BTreeMap::new();
    out.insert(
        "server".to_string(),
        json!({
            "schema": 1,
            "version": env!("CARGO_PKG_VERSION"),
            "machines": machines.len() + others.len(),
            "jobs": {
                "ready": count(|s| s == JobState::Ready)
                    + count_others(|s| s == WorkState::Queued),
                "running": count(|s| matches!(s, JobState::Connecting | JobState::Running))
                    + count_others(|s| matches!(s, WorkState::Running | WorkState::Stopping)),
                "waiting_operator": count(|s| s == JobState::WaitingOperator)
                    + count_others(|s| s == WorkState::Paused),
            },
        })
        .to_string(),
    );
    for (id, kind) in machines {
        // the job the machine is on; a job that is only ready leaves the machine idle
        let active = jobs.iter().find(|j| j.0 == id && j.1.active());
        let (state_name, progress) = match active {
            Some((_, job_state, done, total)) => (
                match job_state {
                    JobState::Connecting => "connecting",
                    JobState::WaitingOperator => "waiting_operator",
                    _ => "running",
                },
                (done.saturating_mul(100) / (*total).max(1)).min(100),
            ),
            None => ("idle", 0),
        };
        out.insert(
            format!("machines/{id}"),
            json!({"schema": 1, "kind": kind, "state": state_name, "progress_pct": progress})
                .to_string(),
        );
    }
    for (id, kind) in others {
        let active = other_jobs
            .iter()
            .find(|j| j.0 == id && j.1 != WorkState::Queued);
        let (state_name, progress) = match active {
            Some((_, WorkState::Paused, percent)) => ("waiting_operator", *percent),
            Some((_, _, percent)) => ("running", *percent),
            None => ("idle", 0),
        };
        out.insert(
            format!("machines/{id}"),
            json!({"schema": 1, "kind": kind, "state": state_name, "progress_pct": progress})
                .to_string(),
        );
    }
    out
}

/// Where the broker is and who to say we are, from `server.cfg`.
#[derive(Clone, Debug)]
pub struct Broker {
    pub host: String,
    pub port: u16,
    pub tls: bool,
    pub fingerprint: String,
    pub user: String,
    pub password_file: std::path::PathBuf,
    pub prefix: String,
    pub interval: Duration,
}

impl Broker {
    pub fn from_config(cfg: &ServerConfig) -> Broker {
        Broker {
            host: cfg.mqtt_host.clone(),
            port: cfg.mqtt_port,
            tls: cfg.mqtt_tls,
            fingerprint: cfg.mqtt_tls_fingerprint.clone(),
            user: cfg.mqtt_user.clone(),
            password_file: cfg.mqtt_password_file.clone(),
            prefix: if cfg.mqtt_topic_prefix.is_empty() {
                DEFAULT_PREFIX.to_string()
            } else {
                cfg.mqtt_topic_prefix.clone()
            },
            interval: Duration::from_secs(cfg.mqtt_interval_s),
        }
    }

    fn topic(&self, end: &str) -> String {
        format!("{}/{end}", self.prefix)
    }

    /// The password, or none when the file is not there. The error never quotes the file.
    fn password(&self) -> Result<Option<String>, String> {
        match std::fs::read_to_string(&self.password_file) {
            Ok(text) => Ok(Some(text.trim_end_matches(['\r', '\n']).to_string())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("mqtt_password_file cannot be read ({})", e.kind())),
        }
    }
}

enum Line {
    Plain(TcpStream),
    Tls(Box<PinnedStream>),
}

impl Line {
    fn open(broker: &Broker) -> Result<Line, String> {
        if broker.tls {
            let pin =
                Some(broker.fingerprint.as_str()).filter(|fingerprint| !fingerprint.is_empty());
            return tls_pin::connect(&broker.host, broker.port, pin, TIMEOUT)
                .map(|s| Line::Tls(Box::new(s)))
                .map_err(|e| e.text());
        }
        let address: SocketAddr = (broker.host.as_str(), broker.port)
            .to_socket_addrs()
            .ok()
            .and_then(|mut all| all.next())
            .ok_or("the name of the broker does not give an address")?;
        if !local_address(address.ip()) {
            return Err("with mqtt_tls off the broker has to be on the local network".to_string());
        }
        let socket = TcpStream::connect_timeout(&address, TIMEOUT)
            .map_err(|e| format!("the broker does not answer ({})", e.kind()))?;
        let _ = socket.set_write_timeout(Some(TIMEOUT));
        let _ = socket.set_nodelay(true);
        Ok(Line::Plain(socket))
    }

    fn send(&mut self, bytes: &[u8]) -> Result<(), String> {
        let done = match self {
            Line::Plain(s) => s.write_all(bytes).and_then(|()| s.flush()),
            Line::Tls(s) => s.stream.write_all(bytes).and_then(|()| s.stream.flush()),
        };
        done.map_err(|e| format!("the line to the broker failed ({})", e.kind()))
    }

    fn receive(&mut self, until: Instant) -> Result<Packet, MqttError> {
        let left = until.saturating_duration_since(Instant::now());
        match self {
            Line::Plain(sock) => {
                let mut bounded = Bounded { sock, until };
                read_packet(&mut bounded)
            }
            Line::Tls(line) => read_packet_within(line, left, left),
        }
    }

    /// Reads until a packet of the kind `wanted`; anything else is thrown away.
    fn wait_for(&mut self, wanted: u8) -> Result<Packet, String> {
        let until = Instant::now() + TIMEOUT;
        loop {
            let packet = self
                .receive(until)
                .map_err(|e| format!("the broker did not answer ({e:?})"))?;
            if packet.kind == wanted {
                return Ok(packet);
            }
            if Instant::now() >= until {
                return Err("the broker did not answer in time".to_string());
            }
        }
    }
}

/// A conversation that is open, with what the broker keeps of it.
struct Session {
    line: Line,
    sent: BTreeMap<String, String>,
    next: Instant,
}

impl Session {
    fn open(broker: &Broker) -> Result<Session, String> {
        if broker.host.is_empty() {
            return Err("mqtt_host is empty".to_string());
        }
        let user = Some(broker.user.as_str()).filter(|user| !user.is_empty());
        let password = match user {
            Some(_) => broker.password()?,
            None => None,
        };
        let mut line = Line::open(broker)?;
        let client = format!("eh3d-{:08x}", rand::random::<u32>());
        let keep_alive = u16::try_from(broker.interval.as_secs() * 2 + 30).unwrap_or(u16::MAX);
        line.send(&connect_packet(
            &client,
            &broker.topic("status"),
            user,
            password.as_deref(),
            keep_alive,
        ))?;
        let welcome = line.wait_for(2)?;
        if welcome.body.get(1) != Some(&0) {
            return Err("the broker refused the connection (user or password)".to_string());
        }
        line.send(&retained(&broker.topic("status"), ONLINE.as_bytes()))?;
        Ok(Session {
            line,
            sent: BTreeMap::new(),
            next: Instant::now(),
        })
    }

    /// Publishes what changed, forgets what is gone and checks that the broker is there.
    fn round(&mut self, broker: &Broker, now: BTreeMap<String, String>) -> Result<(), String> {
        for gone in self.sent.keys().filter(|key| !now.contains_key(*key)) {
            self.line.send(&retained(&broker.topic(gone), b""))?;
        }
        for (end, payload) in &now {
            if self.sent.get(end) != Some(payload) {
                self.line
                    .send(&retained(&broker.topic(end), payload.as_bytes()))?;
            }
        }
        self.sent = now;
        self.line.send(&ping_packet())?;
        self.line.wait_for(13)?;
        self.next = Instant::now() + broker.interval;
        Ok(())
    }

    /// The end that was asked for: the broker is left saying the server does not publish, with nothing of the machines kept.
    fn close(mut self, broker: &Broker) {
        for end in self.sent.keys() {
            if self.line.send(&retained(&broker.topic(end), b"")).is_err() {
                return;
            }
        }
        let _ = self
            .line
            .send(&retained(&broker.topic("status"), OFFLINE.as_bytes()));
        let _ = self.line.send(&[0xE0, 0x00]);
    }
}

/// Publishes while the switch is on. The switch is looked at all the time, so turning it off ends the conversation at once; the thread ends when the server is gone.
pub fn spawn(state: Arc<AppState>) -> std::thread::JoinHandle<()> {
    let broker = Broker::from_config(&state.cfg);
    let state = Arc::downgrade(&state);
    std::thread::spawn(move || {
        let mut session: Option<Session> = None;
        let mut failures = 0u32;
        let mut not_before = Instant::now();
        let mut said = String::new();
        while let Some(state) = state.upgrade() {
            if !state.policy.get().mqtt_publish_enabled {
                if let Some(open) = session.take() {
                    open.close(&broker);
                }
                failures = 0;
                not_before = Instant::now();
                said.clear();
            } else if Instant::now() >= not_before {
                let result = match session.as_mut() {
                    Some(open) if Instant::now() < open.next => Ok(()),
                    Some(open) => open.round(&broker, snapshot(&state)),
                    None => Session::open(&broker).and_then(|mut open| {
                        open.round(&broker, snapshot(&state))?;
                        session = Some(open);
                        Ok(())
                    }),
                };
                match result {
                    Ok(()) => {
                        failures = 0;
                        said.clear();
                    }
                    Err(why) => {
                        session = None;
                        failures = failures.saturating_add(1);
                        not_before = Instant::now() + retry_after(failures);
                        // said once until it changes, not at every try
                        if said != why {
                            eprintln!("eh3d-server: MQTT: {why}");
                            said = why;
                        }
                    }
                }
            }
            drop(state);
            std::thread::sleep(STEP);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wait_after_a_failure_doubles_up_to_a_minute() {
        let waits: Vec<u64> = (1..=9).map(|n| retry_after(n).as_secs()).collect();
        assert_eq!(waits, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
    }

    #[test]
    fn a_prefix_cannot_carry_wildcards_or_empty_parts() {
        for good in ["eh3d", "shop/eh3d", "a_b-1"] {
            assert!(prefix_ok(good), "{good}");
        }
        for bad in [
            "",
            "/a",
            "a/",
            "a//b",
            "a/#",
            "+",
            "$SYS",
            "a b",
            &"a".repeat(65),
        ] {
            assert!(!prefix_ok(bad), "{bad}");
        }
    }

    #[test]
    fn without_tls_only_the_local_network_is_taken() {
        for good in [
            "127.0.0.1",
            "192.168.0.10",
            "10.1.2.3",
            "169.254.0.1",
            "::1",
            "fd00::1",
        ] {
            assert!(local_address(good.parse().unwrap()), "{good}");
        }
        for bad in ["8.8.8.8", "172.32.0.1", "2001:db8::1"] {
            assert!(!local_address(bad.parse().unwrap()), "{bad}");
        }
    }

    #[test]
    fn the_opening_packet_carries_the_last_will_and_the_password_only_with_a_user() {
        let p = connect_packet("c", "e/status", None, Some("x"), 60);
        assert_eq!(p[0], 0x10);
        assert_eq!(p[1] as usize, p.len() - 2);
        assert_eq!(&p[2..10], &[0, 4, b'M', b'Q', b'T', b'T', 4, 0x26]);
        let text = String::from_utf8_lossy(&p).to_string();
        assert!(text.contains("e/status") && text.contains(OFFLINE));
        assert!(!text.ends_with('x'));
        let with = connect_packet("c", "e/status", Some("u"), Some("pw"), 60);
        assert_eq!(with[9 + usize::from(with[1] > 127)], 0xE6);
        assert!(with.ends_with(&[0, 1, b'u', 0, 2, b'p', b'w']));
    }

    #[test]
    fn a_retained_message_has_the_retain_bit() {
        assert_eq!(retained("t", b"x")[0], 0x31);
    }

    fn broker_of(host: &str, port: u16, tls: bool, fingerprint: &str) -> Broker {
        Broker {
            host: host.to_string(),
            port,
            tls,
            fingerprint: fingerprint.to_string(),
            user: String::new(),
            password_file: "no-such-file".into(),
            prefix: DEFAULT_PREFIX.to_string(),
            interval: Duration::from_secs(2),
        }
    }

    #[test]
    fn with_tls_only_the_pinned_certificate_is_taken() {
        let server = crate::tls_pin::tests::TestServer::start_with(4, |tls| {
            while let Ok(p) = read_packet(tls) {
                let answer: &[u8] = match p.kind {
                    1 => &[0x20, 0x02, 0x00, 0x00],
                    12 => &[0xD0, 0x00],
                    _ => continue,
                };
                if tls.write_all(answer).and_then(|()| tls.flush()).is_err() {
                    return;
                }
            }
        });
        let pinned = broker_of("127.0.0.1", server.port, true, &server.fingerprint);
        let mut session = Session::open(&pinned).unwrap_or_else(|e| panic!("{e}"));
        session
            .round(&pinned, BTreeMap::from([("server".into(), "{}".into())]))
            .unwrap();
        session.close(&pinned);
        let other = "b".repeat(64);
        for fingerprint in [other.as_str(), ""] {
            let wrong = broker_of("127.0.0.1", server.port, true, fingerprint);
            assert!(Session::open(&wrong).is_err(), "{fingerprint:?}");
        }
    }

    #[test]
    fn without_tls_a_broker_outside_the_local_network_is_not_reached() {
        let far = broker_of("8.8.8.8", 1883, false, "");
        let why = Session::open(&far).err().expect("refused");
        assert!(why.contains("local network"), "{why}");
        assert!(Session::open(&broker_of("", 1883, false, "")).is_err());
    }
}
