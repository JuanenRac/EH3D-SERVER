// =============================================================================
// EH3D-SERVER - src/laser_grbl.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The link of a laser machine to its GRBL controller over TCP (a grblHAL board with a network port, or a serial port behind a network bridge).
//! With `grbl_link = tcp` the server asks the controller for its status report (the real-time `?`, one byte) every `grbl_poll_ms` and reads the
//! enclosure, the air assist and the focus from the `Pn:` field by the rules of the machine (`pin_enclosure_closed`, `pin_air_assist_on`,
//! `pin_focused`), as `POST .../laser/inputs` does with a report a program sends. Off by default.
//!
//! The jobs go to the controller only when `laser_grbl_jobs` is on in `server.cfg` (off by default); otherwise they run in the simulator of the plugin
//! and the link sends nothing but `?`. A job sent to the controller ([`stream_job`]):
//! - is looked at first: nothing is sent unless the controller answers with a status report that says `Idle` (never in `Alarm`);
//! - goes only to a controller that reports in millimetres: its settings are asked for first (`$$`), and with `$13=1` (reports in inches) every position
//!   it tells would be misread, so no line of the job is sent;
//! - goes out only from the place it was analysed from: the units and modes ([`MODES`], which select `G54`) go first, and once the controller took them its work
//!   position (`WPos`, or `MPos` less `WCO`, in millimetres), so the one of `G54`, may not be more than [`START_TOLERANCE_MM`] away; a controller that does not
//!   tell it gets no line of the job;
//! - goes out line by line with the receive buffer of the controller counted (`grbl_rx_buffer_bytes`, 128 for GRBL 1.1): a line goes out only while
//!   the lines not yet answered with `ok` leave room for it;
//! - ends at the first `error:N`, `ALARM:N`, restart of the controller, lost connection or missing status report, and at an enclosure that opens or an
//!   air assist that stops while it runs, with the feed hold and the soft reset ([`ESTOP_BYTES`]);
//! - is held with the feed hold (`!`) and resumed with `~`;
//! - is done when every line was answered and the controller says `Idle` again.
//!
//! The emergency stop of the machine ([`GrblLinks::emergency_stop`]) writes the feed hold and the soft reset at once from any thread, through the
//! connection of the link or, with none, through a new one. A report that cannot be read, a lost connection or a controller that does not answer
//! within `grbl_timeout_ms` records nothing, so after `interlock_max_age_s` the inputs count as open, off and not focused and the laser does not fire
//! (fail-safe). The link starts the first time the server is asked about the machine and ends when the machine is gone, the switch is turned off or the
//! address changes. Tried against a simulated controller only, not on a machine.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use eh3d_controller::grbl::LineTransport;
use serde_json::{json, Value};

use crate::laser::{pins_of_status, Inputs, LaserConfig, LaserEngine};
use crate::state::AppState;

/// The most bytes read while waiting for one status report (the welcome line, `ok` lines and the report itself), and the longest line taken.
const MAX_WAIT_BYTES: usize = 4096;
/// The longest pause between two tries to reach a controller that does not answer.
const MAX_BACKOFF: Duration = Duration::from_secs(5);
/// How long a job waits for a line of the controller before it looks again at what was asked of it (a stop, a pause).
const READ_SLICE: Duration = Duration::from_millis(20);

/// The emergency stop of GRBL: the feed hold (`!`) and then the soft reset (`0x18`), which switches the laser off and empties the buffer of the
/// controller at once. The position may be lost (GRBL then asks for homing): the beam going off comes first.
pub const ESTOP_BYTES: [u8; 2] = [b'!', 0x18];

/// The real-time overrides of GRBL 1.1 that put the feed (`0x90`) and the power of the laser (`0x99`) back to 100 percent. They go before and after every job when the
/// adjustment of a job that runs is on (`laser_live_adjust`), so that an override left from before never changes the power of the next job. The soft reset of the emergency
/// stop puts them back too.
pub const RESET_OVERRIDES: [u8; 2] = [0x90, 0x99];

/// The real-time bytes that move an override of GRBL from `from` percent to `to` percent in steps of 10 and of 1, without going past `to` on the way: the feed
/// (`spindle` false: `0x91` +10, `0x92` -10, `0x93` +1, `0x94` -1) or the power of the laser (`spindle` true: `0x9A`, `0x9B`, `0x9C`, `0x9D`). Nothing when they are equal.
pub fn override_steps(spindle: bool, from: f64, to: f64) -> Vec<u8> {
    let (up_ten, down_ten, up_one, down_one): (u8, u8, u8, u8) = if spindle {
        (0x9A, 0x9B, 0x9C, 0x9D)
    } else {
        (0x91, 0x92, 0x93, 0x94)
    };
    let delta = (to.round() - from.round()) as i32;
    let (ten, one) = if delta >= 0 {
        (up_ten, up_one)
    } else {
        (down_ten, down_one)
    };
    let steps = delta.unsigned_abs() as usize;
    let mut out = Vec::with_capacity(steps / 10 + steps % 10);
    out.extend(std::iter::repeat_n(ten, steps / 10));
    out.extend(std::iter::repeat_n(one, steps % 10));
    out
}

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

/// Whether a job may go on with these inputs: an enclosure that opens (when the machine latches on it) or an air assist that stops ends it.
pub fn interlock(cfg: &LaserConfig, inputs: Inputs) -> Result<(), String> {
    if cfg.require_enclosure_closed && cfg.latch_on_door_open && !inputs.enclosure_closed {
        return Err("the enclosure was opened".into());
    }
    if cfg.require_air_assist && !inputs.air_assist_on {
        return Err("the air assist stopped".into());
    }
    Ok(())
}

/// A status report alone on a line (`<Idle|...>`).
fn report_of_line(line: &str) -> Option<String> {
    let l = line.trim();
    (l.starts_with('<') && l.ends_with('>')).then(|| l.to_string())
}

/// The state a status report gives: `Idle`, `Run`, `Hold`, `Alarm`, `Door`...
pub fn state_of(report: &str) -> &str {
    let body = report.trim().trim_start_matches('<');
    let end = body.find(['|', ':', '>']).unwrap_or(body.len());
    &body[..end]
}

/// How far the head may be from the place a job was analysed from, in millimetres.
pub const START_TOLERANCE_MM: f64 = 0.1;

/// How many reports are asked for until one says where the work origin is: GRBL adds `WCO` to one report in every few (10 while it is idle).
const POSITION_ASKS: usize = 40;

/// The first two numbers of the field `name` (`MPos:`, `WPos:`, `WCO:`) of a status report.
fn pair_of(report: &str, name: &str) -> Option<(f64, f64)> {
    let body = report.trim().trim_start_matches('<').trim_end_matches('>');
    let mut numbers = body
        .split('|')
        .find_map(|field| field.strip_prefix(name))?
        .split(',')
        .map(|n| n.trim().parse::<f64>().ok().filter(|v| v.is_finite()));
    Some((numbers.next()??, numbers.next()??))
}

/// The work position a status report gives: `WPos`, or `MPos` less the offset of the work origin. `offset` keeps the last `WCO` the controller told, which is not
/// in every report; with `MPos` and none told yet the position is not known.
pub fn work_position(report: &str, offset: &mut Option<(f64, f64)>) -> Option<(f64, f64)> {
    if let Some(told) = pair_of(report, "WCO:") {
        *offset = Some(told);
    }
    if let Some(work) = pair_of(report, "WPos:") {
        return Some(work);
    }
    let (machine, origin) = (pair_of(report, "MPos:")?, (*offset)?);
    Some((machine.0 - origin.0, machine.1 - origin.1))
}

/// Whether two positions are the same for the start of a job.
pub fn same_place(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).hypot(a.1 - b.1) <= START_TOLERANCE_MM + 1e-9
}

/// Why a job is not sent from `found` when it was analysed from `analysed`.
pub fn moved_detail(analysed: (f64, f64), found: (f64, f64)) -> String {
    format!(
        "the head is at X{:.3} Y{:.3} and the job was analysed from X{:.3} Y{:.3}: no line of the job was sent; the server takes the position of the controller, prepare the job again",
        found.0, found.1, analysed.0, analysed.1
    )
}

/// Asks for the status report (`?`) over a line transport and reads it: the other lines (the welcome, `ok`, messages) are skipped.
pub fn ask_report<T: LineTransport>(t: &mut T, timeout: Duration) -> Result<String, String> {
    t.write_all(b"?")
        .map_err(|e| format!("the controller could not be asked: {e}"))?;
    let deadline = Instant::now() + timeout;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("the controller sent no status report in time".into());
        }
        match t.read_line(left) {
            Ok(Some(l)) => {
                if let Some(report) = report_of_line(&l) {
                    return Ok(report);
                }
            }
            Ok(None) => return Err("the controller sent no status report in time".into()),
            Err(e) => return Err(format!("the connection to the controller failed: {e}")),
        }
    }
}

/// A TCP connection to the controller read line by line.
pub struct TcpLine {
    stream: TcpStream,
    buf: Vec<u8>,
}

impl TcpLine {
    pub fn new(stream: TcpStream) -> TcpLine {
        TcpLine {
            stream,
            buf: Vec::new(),
        }
    }

    /// A second handle of the same connection, for the emergency stop from another thread.
    fn writer(&self) -> Option<TcpStream> {
        self.stream.try_clone().ok()
    }
}

impl LineTransport for TcpLine {
    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.stream.write_all(bytes)
    }

    fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
        let deadline = Instant::now() + timeout;
        let mut chunk = [0u8; 256];
        loop {
            if let Some(i) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=i).collect();
                return Ok(Some(
                    String::from_utf8_lossy(&line)
                        .trim_end_matches(['\r', '\n'])
                        .to_string(),
                ));
            }
            if self.buf.len() > MAX_WAIT_BYTES {
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "the controller sent a line that is too long",
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            self.stream
                .set_read_timeout(Some(left.max(Duration::from_millis(1))))?;
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "the controller closed the connection",
                    ))
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
                Err(e) => return Err(e),
            }
        }
    }
}

/// Where a job sent to the controller stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealState {
    /// Waiting for the link to take it.
    Waiting,
    Running,
    /// Held with the feed hold.
    Held,
    Done,
    /// Ended by an emergency stop.
    Stopped(String),
    Failed(String),
}

impl RealState {
    pub fn finished(&self) -> bool {
        matches!(
            self,
            RealState::Done | RealState::Stopped(_) | RealState::Failed(_)
        )
    }

    pub fn name(&self) -> &'static str {
        match self {
            RealState::Waiting => "waiting",
            RealState::Running => "running",
            RealState::Held => "held",
            RealState::Done => "done",
            RealState::Stopped(_) => "stopped",
            RealState::Failed(_) => "failed",
        }
    }

    pub fn message(&self) -> &str {
        match self {
            RealState::Stopped(m) | RealState::Failed(m) => m,
            _ => "",
        }
    }
}

/// A job of a laser machine that goes to its real controller: the lines the plugin checked, and what was asked of it from outside.
pub struct RealJob {
    pub native_id: String,
    /// Who started it, for the audit.
    pub by: String,
    lines: Vec<String>,
    /// How many lines the controller answered with `ok`.
    acked: AtomicUsize,
    /// A byte went to the controller for the job (a line, a hold). The line of the units and modes does not count when the controller took it: it moves nothing.
    sent: AtomicBool,
    state: Mutex<RealState>,
    hold: AtomicBool,
    stop: AtomicBool,
    /// The feed hold and the soft reset could not be written: the link owes them to the controller.
    undelivered: AtomicBool,
    /// Whether [`MODES`] goes before the first line.
    modes: bool,
    /// The place the job was analysed from: nothing is sent to a controller whose head is elsewhere.
    start: Option<(f64, f64)>,
    /// Where the head was found when the job was refused for being elsewhere.
    found: Mutex<Option<(f64, f64)>>,
}

impl RealJob {
    pub fn new(native_id: &str, by: &str, lines: Vec<String>) -> Arc<RealJob> {
        Arc::new(Self::plain(native_id, by, lines))
    }

    /// A job that sets the units and the modes of the controller before its first line, so that what a job or a hand left set there does not reach it, and that
    /// goes only from `start`, the place it was analysed from.
    pub fn checked(
        native_id: &str,
        by: &str,
        lines: Vec<String>,
        start: (f64, f64),
    ) -> Arc<RealJob> {
        Arc::new(RealJob {
            modes: true,
            start: Some(start),
            ..Self::plain(native_id, by, lines)
        })
    }

    /// Where the head was found, for a job refused because it was not where the job was analysed from.
    pub fn found_elsewhere(&self) -> Option<(f64, f64)> {
        *self.found.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn plain(native_id: &str, by: &str, lines: Vec<String>) -> RealJob {
        RealJob {
            native_id: native_id.to_string(),
            by: by.to_string(),
            lines,
            acked: AtomicUsize::new(0),
            sent: AtomicBool::new(false),
            state: Mutex::new(RealState::Waiting),
            hold: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            undelivered: AtomicBool::new(false),
            modes: false,
            start: None,
            found: Mutex::new(None),
        }
    }

    pub fn state(&self) -> RealState {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn set(&self, s: RealState) {
        *self.state.lock().unwrap_or_else(|e| e.into_inner()) = s;
    }

    pub fn acked(&self) -> usize {
        self.acked.load(Ordering::SeqCst)
    }

    pub fn total(&self) -> usize {
        self.lines.len()
    }

    /// Whether anything went to the controller for this job.
    pub fn sent(&self) -> bool {
        self.sent.load(Ordering::SeqCst)
    }

    pub fn pause(&self) {
        self.hold.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.hold.store(false, Ordering::SeqCst);
    }

    /// The emergency stop of the job: the thread that sends it writes the feed hold and the soft reset at its next turn (the link writes them at once too).
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
    }

    fn view(&self) -> Value {
        let state = self.state();
        json!({
            "job": self.native_id, "state": state.name(), "message": state.message(),
            "acked": self.acked(), "total": self.total(), "by": self.by,
        })
    }
}

/// Millimetres, absolute distances, the XY plane, feed per minute, the first work coordinates and the beam off: the lines of a job are planned for this.
pub const MODES: &str = "G21G90G17G94G54M5S0";

/// How a job is sent to the controller.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamOptions {
    /// The bytes of the receive buffer of the controller the lines in flight may fill.
    pub rx_buffer: usize,
    /// How often the status report is asked for while the job runs.
    pub poll: Duration,
    /// How long the controller may take to answer a status report.
    pub timeout: Duration,
}

impl StreamOptions {
    pub fn of(cfg: &LaserConfig) -> StreamOptions {
        StreamOptions {
            rx_buffer: cfg.grbl_rx_buffer,
            poll: Duration::from_millis(cfg.grbl_poll_ms),
            timeout: Duration::from_millis(cfg.grbl_timeout_ms),
        }
    }
}

/// Writes the feed hold and the soft reset, and says what became of them: a job is not told they were sent when the line took nothing.
fn held_up<T: LineTransport>(t: &mut T, job: &RealJob) -> &'static str {
    if t.write_all(&ESTOP_BYTES).is_ok() {
        "feed hold and soft reset sent to the controller"
    } else {
        job.undelivered.store(true, Ordering::SeqCst);
        "the stop could not be sent to the controller: use the physical stop"
    }
}

/// Sends the lines of the job to the controller (see the head of this file); `on_report` is given every status report and ends the job with its reason
/// when it says so (the inputs of the machine). The state the job ended in, which the job keeps too.
pub fn stream_job<T: LineTransport>(
    t: &mut T,
    job: &RealJob,
    o: StreamOptions,
    mut on_report: impl FnMut(&str) -> Result<(), String>,
) -> RealState {
    let end = stream_inner(t, job, o, &mut on_report);
    job.set(end.clone());
    end
}

fn stream_inner<T: LineTransport>(
    t: &mut T,
    job: &RealJob,
    o: StreamOptions,
    on_report: &mut impl FnMut(&str) -> Result<(), String>,
) -> RealState {
    // looked at before anything is sent
    if job.stop.load(Ordering::SeqCst) {
        return RealState::Stopped(
            "emergency stop before the job started: nothing was sent".into(),
        );
    }
    let report = match ask_report(t, o.timeout) {
        Ok(r) => r,
        Err(e) => return RealState::Failed(format!("{e}: nothing was sent")),
    };
    if let Err(why) = on_report(&report) {
        return RealState::Failed(format!("{why}: nothing was sent"));
    }
    match state_of(&report) {
        "Idle" => {}
        "Alarm" => {
            return RealState::Failed(
                "the controller is in alarm: nothing was sent (look at the machine and unlock it there)".into(),
            )
        }
        other => {
            return RealState::Failed(format!(
                "the controller says {other}, not Idle: nothing was sent"
            ))
        }
    }
    if let Some(i) = job.lines.iter().position(|l| l.len() + 1 > o.rx_buffer) {
        return RealState::Failed(format!(
            "line {} is longer than the receive buffer of the controller ({} bytes): nothing was sent",
            i + 1,
            o.rx_buffer
        ));
    }
    let mut report = report;
    if job.modes {
        if let Some(end) = not_in_millimetres(t, job, o, on_report) {
            return end;
        }
        if let Some(end) = set_modes(t, job, o, on_report) {
            return end;
        }
        // asked again: the work position is the one of the system the modes selected
        report = match ask_report(t, o.timeout) {
            Ok(r) => r,
            Err(e) => return RealState::Failed(format!("{e}: no line of the job was sent")),
        };
        if let Err(why) = on_report(&report) {
            return RealState::Failed(format!("{why}: no line of the job was sent"));
        }
        let state = state_of(&report);
        if state != "Idle" {
            return RealState::Failed(format!(
                "the controller says {state}, not Idle: no line of the job was sent"
            ));
        }
    }
    if let Some(analysed) = job.start {
        if let Some(why) = not_at_start(t, job, o, on_report, report, analysed) {
            return why;
        }
    }
    job.set(RealState::Running);
    let mut next = 0usize;
    let mut in_flight: VecDeque<usize> = VecDeque::new();
    let mut held = false;
    let mut asked_at: Option<Instant> = None;
    let mut last_ask = Instant::now();
    loop {
        if job.stop.load(Ordering::SeqCst) {
            let stopped = held_up(t, job);
            return RealState::Stopped(format!("emergency stop: {stopped}"));
        }
        let want_hold = job.hold.load(Ordering::SeqCst);
        if want_hold != held {
            let byte = if want_hold { b'!' } else { b'~' };
            job.sent.store(true, Ordering::SeqCst);
            if let Err(e) = t.write_all(&[byte]) {
                let stopped = held_up(t, job);
                return RealState::Failed(format!(
                    "the connection to the controller failed: {e}; {stopped}"
                ));
            }
            held = want_hold;
            job.set(if held {
                RealState::Held
            } else {
                RealState::Running
            });
        }
        if !held {
            // character counting: a line goes out only while the lines not yet answered leave room for it in the buffer of the controller
            while let Some(line) = job.lines.get(next) {
                let used: usize = in_flight.iter().sum();
                if used + line.len() + 1 > o.rx_buffer {
                    break;
                }
                job.sent.store(true, Ordering::SeqCst);
                if let Err(e) = t.write_all(format!("{line}\n").as_bytes()) {
                    let stopped = held_up(t, job);
                    return RealState::Failed(format!(
                        "the connection to the controller failed: {e}; {stopped}"
                    ));
                }
                in_flight.push_back(line.len() + 1);
                next += 1;
            }
        }
        match asked_at {
            Some(at) if at.elapsed() > o.timeout => {
                let stopped = held_up(t, job);
                return RealState::Failed(format!(
                    "the controller sent no status report in time; {stopped}"
                ));
            }
            None if last_ask.elapsed() >= o.poll => {
                if let Err(e) = t.write_all(b"?") {
                    let stopped = held_up(t, job);
                    return RealState::Failed(format!(
                        "the connection to the controller failed: {e}; {stopped}"
                    ));
                }
                asked_at = Some(Instant::now());
                last_ask = Instant::now();
            }
            _ => {}
        }
        let line = match t.read_line(READ_SLICE) {
            Ok(Some(l)) => l,
            Ok(None) => continue,
            Err(e) => {
                let stopped = held_up(t, job);
                return RealState::Failed(format!(
                    "the connection to the controller failed: {e}; {stopped}"
                ));
            }
        };
        let l = line.trim();
        if l == "ok" {
            if in_flight.pop_front().is_none() {
                let stopped = held_up(t, job);
                return RealState::Failed(format!(
                    "the controller answered a line that was not sent; {stopped}"
                ));
            }
            job.acked.fetch_add(1, Ordering::SeqCst);
        } else if let Some(code) = l.strip_prefix("error:") {
            let stopped = held_up(t, job);
            // GRBL answers the lines in the order they went: the refused one is the first not yet answered
            let n = job.acked() + 1;
            let text = job.lines.get(n - 1).map_or("", String::as_str);
            return RealState::Failed(format!(
                "line {n} ({text}) was refused with error:{code}; {stopped}"
            ));
        } else if let Some(code) = l.strip_prefix("ALARM:") {
            let stopped = held_up(t, job);
            return RealState::Failed(format!("the controller raised ALARM:{code}; {stopped}"));
        } else if l.starts_with("Grbl") {
            let stopped = held_up(t, job);
            return RealState::Failed(format!(
                "the controller restarted by itself while the job ran; {stopped}"
            ));
        } else if let Some(report) = report_of_line(l) {
            asked_at = None;
            if let Err(why) = on_report(&report) {
                let stopped = held_up(t, job);
                return RealState::Failed(format!("{why}; {stopped}"));
            }
            let state = state_of(&report);
            if state == "Alarm" {
                let stopped = held_up(t, job);
                return RealState::Failed(format!("the controller is in alarm; {stopped}"));
            }
            if next == job.lines.len() && in_flight.is_empty() && state == "Idle" {
                return RealState::Done;
            }
        }
        // the other lines (`[MSG:...]`, `[GC:...]`) are skipped
    }
}

/// The most lines taken of the list of settings of a controller.
const MAX_SETTING_LINES: usize = 1000;

/// Asks the controller for its settings (`$$`) before anything else goes to it: how the job ends when it reports in inches (`$13=1`) or does not list them,
/// and `None` when it reports in millimetres. A list with no `$13` is taken as millimetres, the setting GRBL starts with. The `$G20` and `$G21` of a program
/// do not change the unit of the reports, only `$13` does.
fn not_in_millimetres<T: LineTransport>(
    t: &mut T,
    job: &RealJob,
    o: StreamOptions,
    on_report: &mut impl FnMut(&str) -> Result<(), String>,
) -> Option<RealState> {
    let why = 'refused: {
        if let Err(e) = t.write_all(b"$$\n") {
            break 'refused format!("the connection to the controller failed: {e}");
        }
        let mut deadline = Instant::now() + o.timeout;
        let mut inches = false;
        let mut taken = 0;
        loop {
            if job.stop.load(Ordering::SeqCst) {
                let stopped = held_up(t, job);
                return Some(RealState::Stopped(format!("emergency stop: {stopped}")));
            }
            if Instant::now() >= deadline || taken > MAX_SETTING_LINES {
                break 'refused "the controller did not list its settings ($$)".to_string();
            }
            let line = match t.read_line(READ_SLICE) {
                Ok(Some(l)) => l,
                Ok(None) => continue,
                Err(e) => break 'refused format!("the connection to the controller failed: {e}"),
            };
            deadline = Instant::now() + o.timeout;
            taken += 1;
            let l = line.trim();
            if l == "ok" {
                if !inches {
                    return None;
                }
                break 'refused "the controller reports in inches ($13=1): set $13=0 on it"
                    .to_string();
            } else if let Some(value) = l.strip_prefix("$13=") {
                inches = value.split_whitespace().next() != Some("0");
            } else if let Some(code) = l.strip_prefix("error:") {
                break 'refused format!(
                    "the controller refused to list its settings with error:{code}"
                );
            } else if let Some(code) = l.strip_prefix("ALARM:") {
                break 'refused format!("the controller raised ALARM:{code}");
            } else if let Some(report) = report_of_line(l) {
                if let Err(why) = on_report(&report) {
                    break 'refused why;
                }
            }
        }
    };
    Some(RealState::Failed(format!(
        "{why}: no line of the job was sent"
    )))
}

/// Sends [`MODES`] and waits for the controller to take them: how the job ends when it does not, and `None` when it did.
fn set_modes<T: LineTransport>(
    t: &mut T,
    job: &RealJob,
    o: StreamOptions,
    on_report: &mut impl FnMut(&str) -> Result<(), String>,
) -> Option<RealState> {
    let why = 'refused: {
        if let Err(e) = t.write_all(format!("{MODES}\n").as_bytes()) {
            break 'refused format!("the connection to the controller failed: {e}");
        }
        let deadline = Instant::now() + o.timeout;
        loop {
            if job.stop.load(Ordering::SeqCst) {
                let stopped = held_up(t, job);
                return Some(RealState::Stopped(format!("emergency stop: {stopped}")));
            }
            if Instant::now() >= deadline {
                break 'refused "the controller did not answer the line that sets the units and the modes".to_string();
            }
            let line = match t.read_line(READ_SLICE) {
                Ok(Some(l)) => l,
                Ok(None) => continue,
                Err(e) => break 'refused format!("the connection to the controller failed: {e}"),
            };
            let l = line.trim();
            if l == "ok" {
                return None;
            } else if let Some(code) = l.strip_prefix("error:") {
                break 'refused format!(
                    "the line that sets the units and the modes was refused with error:{code}"
                );
            } else if let Some(code) = l.strip_prefix("ALARM:") {
                break 'refused format!("the controller raised ALARM:{code}");
            } else if l.starts_with("Grbl") {
                break 'refused "the controller restarted by itself".to_string();
            } else if let Some(report) = report_of_line(l) {
                if let Err(why) = on_report(&report) {
                    break 'refused why;
                }
            }
        }
    };
    job.sent.store(true, Ordering::SeqCst);
    let stopped = held_up(t, job);
    Some(RealState::Failed(format!("{why}; {stopped}")))
}

/// Looks where the head is before the first line of a job: how the job ends when it is not at `analysed` or the controller does not tell, and `None` when it may
/// go. `report` is the one already read, after the modes.
fn not_at_start<T: LineTransport>(
    t: &mut T,
    job: &RealJob,
    o: StreamOptions,
    on_report: &mut impl FnMut(&str) -> Result<(), String>,
    mut report: String,
    analysed: (f64, f64),
) -> Option<RealState> {
    let mut offset = None;
    for asked in 1.. {
        if let Some(found) = work_position(&report, &mut offset) {
            if same_place(analysed, found) {
                return None;
            }
            *job.found.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
            return Some(RealState::Failed(format!(
                "laser_position_changed: {}",
                moved_detail(analysed, found)
            )));
        }
        if asked >= POSITION_ASKS {
            break;
        }
        if job.stop.load(Ordering::SeqCst) {
            return Some(RealState::Stopped(
                "emergency stop before the job started: no line of the job was sent".into(),
            ));
        }
        report = match ask_report(t, o.timeout) {
            Ok(r) => r,
            Err(e) => {
                return Some(RealState::Failed(format!(
                    "{e}: no line of the job was sent"
                )))
            }
        };
        if let Err(why) = on_report(&report) {
            return Some(RealState::Failed(format!(
                "{why}: no line of the job was sent"
            )));
        }
        let state = state_of(&report);
        if state != "Idle" {
            return Some(RealState::Failed(format!(
                "the controller says {state}, not Idle: no line of the job was sent"
            )));
        }
    }
    Some(RealState::Failed(
        "the controller does not tell its work position: no line of the job was sent".into(),
    ))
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
    /// The work position of the last report of an idle controller, and when it came; none while a job is on it.
    position: Option<((f64, f64), Instant)>,
}

/// Why the link did not take a job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// Another job of the machine has not finished on the controller.
    Busy,
    /// A stop ended the job, or latched the machine, before it could be handed over.
    Stopped,
}

/// The links of the laser machines to their controllers.
#[derive(Default)]
pub struct GrblLinks {
    links: Mutex<HashMap<String, LinkState>>,
    /// The last job of each machine that went (or goes) to its controller.
    jobs: Mutex<HashMap<String, Arc<RealJob>>>,
    /// A second handle of the connection of each link, for the emergency stop from any thread, with the address it was opened to.
    writers: Mutex<HashMap<String, (String, TcpStream)>>,
    /// The machines whose controller did not get an emergency stop: it goes first on the next connection.
    owed: Mutex<HashSet<String>>,
}

impl GrblLinks {
    fn with<R>(&self, f: impl FnOnce(&mut HashMap<String, LinkState>) -> R) -> R {
        let mut g = self.links.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut g)
    }

    fn jobs(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<RealJob>>> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn writers(&self) -> std::sync::MutexGuard<'_, HashMap<String, (String, TcpStream)>> {
        self.writers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Forgets the connection a link to `address` opened; the one of the link that took its place (the address was changed) stays.
    fn drop_writer(&self, machine: &str, address: &str) {
        let mut writers = self.writers();
        if writers.get(machine).is_some_and(|(of, _)| of == address) {
            writers.remove(machine);
        }
    }

    /// Hands a job to the link of the machine: the link sends it at its next turn. A job of the machine that has not finished is refused.
    pub fn submit(&self, machine: &str, job: Arc<RealJob>) -> Result<(), String> {
        self.submit_if(machine, job, || true)
            .map_err(|_| "a job is already on the controller of this machine".into())
    }

    /// [`Self::submit`] that asks `allowed` with the jobs in hand: an emergency stop takes the same lock to stop the job, so it either is seen by `allowed` or finds
    /// the job here.
    pub fn submit_if(
        &self,
        machine: &str,
        job: Arc<RealJob>,
        allowed: impl FnOnce() -> bool,
    ) -> Result<(), Refused> {
        let mut jobs = self.jobs();
        if !allowed() {
            return Err(Refused::Stopped);
        }
        if jobs.get(machine).is_some_and(|j| !j.state().finished()) {
            return Err(Refused::Busy);
        }
        jobs.insert(machine.to_string(), job);
        // the job moves the head: what was read before it says nothing of where it will be after
        self.position_read(machine, None);
        Ok(())
    }

    fn position_read(&self, machine: &str, position: Option<(f64, f64)>) {
        self.with(|l| {
            if let Some(st) = l.get_mut(machine) {
                st.position = position.map(|p| (p, Instant::now()));
            }
        });
    }

    /// The work position the controller of the machine reported while it was idle, if the report is recent and no job is on it.
    pub fn idle_position(&self, machine: &str, cfg: &LaserConfig) -> Option<(f64, f64)> {
        if self
            .jobs()
            .get(machine)
            .is_some_and(|j| !j.state().finished())
        {
            return None;
        }
        let recent = Duration::from_millis(cfg.grbl_poll_ms + cfg.grbl_timeout_ms);
        self.with(|l| {
            l.get(machine)
                .filter(|st| st.connected && st.address == cfg.grbl_address)
                .and_then(|st| st.position)
                .filter(|(_, at)| at.elapsed() <= recent)
                .map(|(p, _)| p)
        })
    }

    /// Marks the job on the controller of the machine, sent or not, to be stopped.
    pub fn stop_job(&self, machine: &str) {
        if let Some(job) = self.jobs().get(machine) {
            job.stop();
        }
    }

    /// The job of the controller with this id, if it is the last one of its machine.
    pub fn job(&self, native_id: &str) -> Option<Arc<RealJob>> {
        self.jobs()
            .values()
            .find(|j| j.native_id == native_id)
            .cloned()
    }

    /// The job that waits for the link of the machine, if there is one.
    fn waiting(&self, machine: &str) -> Option<Arc<RealJob>> {
        self.jobs()
            .get(machine)
            .filter(|j| j.state() == RealState::Waiting)
            .cloned()
    }

    /// Ends the job that waits for the link of the machine: the link cannot reach the controller.
    fn fail_waiting(&self, machine: &str, why: &str) {
        if let Some(job) = self.waiting(machine) {
            job.set(RealState::Failed(format!("{why}: nothing was sent")));
        }
    }

    /// The emergency stop of the machine: the job on its controller is stopped and the feed hold and the soft reset go to the controller now, through the
    /// connection of the link or, with none, through a new one. Whether the bytes went out, and what happened.
    pub fn emergency_stop(&self, machine: &str, cfg: &LaserConfig) -> (bool, String) {
        if let Some(job) = self.jobs().get(machine) {
            job.stop();
        }
        let sent = || {
            (
                true,
                "feed hold and soft reset sent to the controller".to_string(),
            )
        };
        let through_link = self.writers().get(machine).map(|(_, w)| {
            let mut w: &TcpStream = w;
            w.write_all(&ESTOP_BYTES)
                .map_err(|e| format!("the connection to the controller failed: {e}"))
        });
        if let Some(Ok(())) = through_link {
            return sent();
        }
        if !cfg.grbl_link {
            let why = match through_link {
                Some(Err(e)) => e,
                _ => "the machine has no link to a controller (grbl_link = off)".into(),
            };
            return (false, why);
        }
        // with no connection of the link, or one that took nothing, a new one
        let fresh = connect(
            &cfg.grbl_address,
            Duration::from_millis(cfg.grbl_timeout_ms),
        )
        .and_then(|mut s| {
            s.write_all(&ESTOP_BYTES)
                .map_err(|e| format!("the connection to the controller failed: {e}"))
        });
        match fresh {
            Ok(()) => {
                self.owed().remove(machine);
                sent()
            }
            Err(e) => {
                self.owed().insert(machine.to_string());
                (false, e)
            }
        }
    }

    fn owed(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.owed.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Writes real-time bytes (the overrides of GRBL) to the connection of the link of the machine at once. Nothing is written without a connection: the answer says so.
    pub fn send_realtime(&self, machine: &str, bytes: &[u8]) -> Result<(), String> {
        if bytes.is_empty() {
            return Ok(());
        }
        let writers = self.writers();
        let Some((_, w)) = writers.get(machine) else {
            return Err("the link to the controller is not connected".to_string());
        };
        let mut w: &TcpStream = w;
        w.write_all(bytes)
            .map_err(|e| format!("the connection to the controller failed: {e}"))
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
                    // the jobs sent to the controller have an event of their own in the audit
                    let kind = if state.starts_with("job_") {
                        "laser_grbl_job"
                    } else {
                        "laser_grbl_link"
                    };
                    st.audit.event(
                        kind,
                        &[("machine", &name), ("state", state), ("detail", detail)],
                    );
                }
            };
            links.run(&name, &address, current, record, event);
        });
    }

    /// The loop of one link: asks for a report, records the inputs it gives and waits `grbl_poll_ms`, until `current` gives no settings (the machine
    /// or the server is gone) or settings that no longer ask for this link. A job handed to it ([`GrblLinks::submit`]) is sent at its next turn. A
    /// failure records nothing and waits longer each time, up to five seconds.
    pub fn run(
        &self,
        machine: &str,
        address: &str,
        current: impl Fn() -> Option<LaserConfig>,
        record: impl Fn(Inputs),
        event: impl Fn(&str, &str),
    ) {
        let mut stream: Option<TcpLine> = None;
        let mut failures: u32 = 0;
        // the offset of the work origin, as the controller of this connection last told it
        let mut offset = None;
        while let Some(cfg) = current() {
            if !cfg.grbl_link || cfg.grbl_address != address {
                break;
            }
            let timeout = Duration::from_millis(cfg.grbl_timeout_ms);
            if stream.is_none() {
                match connect(address, timeout) {
                    Ok(s) => {
                        let mut line = TcpLine::new(s);
                        if self.owed().contains(machine) {
                            if line.write_all(&ESTOP_BYTES).is_err() {
                                failures += 1;
                                std::thread::sleep(backoff(cfg.grbl_poll_ms, failures));
                                continue;
                            }
                            self.owed().remove(machine);
                            event("stop_sent_late", address);
                        }
                        if let Some(w) = line.writer() {
                            self.writers()
                                .insert(machine.to_string(), (address.to_string(), w));
                        }
                        stream = Some(line);
                        offset = None;
                        self.position_read(machine, None);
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
                        self.fail_waiting(machine, &e);
                        std::thread::sleep(backoff(cfg.grbl_poll_ms, failures));
                        continue;
                    }
                }
            }
            if let (Some(job), Some(line)) = (self.waiting(machine), stream.as_mut()) {
                event(
                    "job_started",
                    &format!("{} ({} lines, by {})", job.native_id, job.total(), job.by),
                );
                let end = stream_job(line, &job, StreamOptions::of(&cfg), |report| {
                    let inputs = inputs_of_report(report, &cfg)?;
                    record(inputs);
                    self.with(|l| {
                        if let Some(st) = l.get_mut(machine) {
                            st.reports += 1;
                            st.last_report = Some(Instant::now());
                        }
                    });
                    interlock(&cfg, inputs)
                });
                if job.undelivered.load(Ordering::SeqCst) {
                    self.owed().insert(machine.to_string());
                }
                let detail = format!(
                    "{}: {} of {} lines answered{}",
                    job.native_id,
                    job.acked(),
                    job.total(),
                    if end.message().is_empty() {
                        String::new()
                    } else {
                        format!("; {}", end.message())
                    }
                );
                event(&format!("job_{}", end.name()), &detail);
                if end != RealState::Done {
                    // after a reset or a failure the connection is opened again, so nothing that was on its way is taken for a new answer
                    stream = None;
                    self.drop_writer(machine, address);
                }
                // the head is somewhere else after a job: it is read again
                self.position_read(machine, None);
                continue;
            }
            let read = stream
                .as_mut()
                .map(|s| ask_report(s, timeout))
                .unwrap_or_else(|| Err("no connection".into()))
                .and_then(|report| Ok((inputs_of_report(&report, &cfg)?, report)));
            match read {
                Ok((inputs, report)) => {
                    failures = 0;
                    let position = work_position(&report, &mut offset);
                    // before the inputs: whoever sees a reading of them finds the position too
                    self.position_read(machine, position.filter(|_| state_of(&report) == "Idle"));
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
                        self.drop_writer(machine, address);
                        event("lost", &e);
                    }
                    self.fail(machine, &e);
                    std::thread::sleep(backoff(cfg.grbl_poll_ms, failures));
                }
            }
        }
        // when the address was changed another link has the machine already: its connection and the job that waits for it are not of this one
        self.drop_writer(machine, address);
        let replaced = self.with(|l| l.get(machine).is_some_and(|st| st.address != address));
        if !replaced {
            self.fail_waiting(machine, "the link to the controller ended");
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
                st.position = None;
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

    /// What a client sees of the jobs of the machine on its controller: whether they go there and the last one.
    pub fn jobs_view(&self, machine: &str, real: bool, server_switch: bool) -> Value {
        json!({
            "to_controller": real,
            "server_switch": server_switch,
            "needs_authorization": real,
            "last": self.jobs().get(machine).map(|j| j.view()),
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

    #[test]
    fn an_override_moves_in_steps_that_never_go_past_the_target() {
        // the power of the laser: 0x9A +10, 0x9B -10, 0x9C +1, 0x9D -1
        assert_eq!(override_steps(true, 100.0, 100.0), Vec::<u8>::new());
        assert_eq!(override_steps(true, 100.0, 80.0), vec![0x9B, 0x9B]);
        assert_eq!(
            override_steps(true, 100.0, 85.0),
            vec![0x9B, 0x9D, 0x9D, 0x9D, 0x9D, 0x9D]
        );
        assert_eq!(override_steps(true, 100.0, 120.0), vec![0x9A, 0x9A]);
        assert_eq!(override_steps(true, 80.0, 83.0), vec![0x9C, 0x9C, 0x9C]);
        // the feed: 0x91 +10, 0x92 -10, 0x93 +1, 0x94 -1
        assert_eq!(override_steps(false, 100.0, 110.0), vec![0x91]);
        assert_eq!(override_steps(false, 100.0, 109.0), vec![0x93; 9]);
        assert_eq!(override_steps(false, 100.0, 91.0), vec![0x94; 9]);
        assert_eq!(override_steps(false, 100.0, 89.0), vec![0x92, 0x94]);
        assert_eq!(override_steps(false, 150.0, 100.0), vec![0x92; 5]);
        // going from `from` to `to` by the steps always ends at `to` and never overshoots
        for (from, to) in [
            (100.0, 10.0),
            (10.0, 200.0),
            (100.0, 37.0),
            (63.0, 64.0),
            (200.0, 100.0),
        ] {
            let mut now = from;
            for byte in override_steps(true, from, to) {
                now += match byte {
                    0x9A => 10.0,
                    0x9B => -10.0,
                    0x9C => 1.0,
                    0x9D => -1.0,
                    other => panic!("{other:#x} is not a step of the power"),
                };
                assert!(
                    (to - from) * (now - from) >= 0.0 && (now - from).abs() <= (to - from).abs()
                );
            }
            assert_eq!(now, to);
        }
        // the reset puts the feed and the power back to 100 percent
        assert_eq!(RESET_OVERRIDES, [0x90, 0x99]);
    }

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

    // ---- the jobs sent to the controller, against a simulated GRBL -------------------------------------------------------------------------------

    /// A GRBL as the firmware answers on its line: it keeps the lines it received in a receive buffer of `rx` bytes (a line that does not fit is a
    /// failure of the test: the sender did not count), takes one of them each time the program reads, and answers it with `ok`, or with `error:N` or
    /// `ALARM:N` when it is the line set to fail. The real-time bytes act at once.
    struct FakeTransport {
        rx: usize,
        state: &'static str,
        buffer: VecDeque<String>,
        partial: Vec<u8>,
        out: VecDeque<String>,
        written: Vec<u8>,
        /// The lines taken, in order.
        lines: Vec<String>,
        /// The most bytes the buffer held at once.
        most: usize,
        fail_at: Option<(usize, &'static str)>,
        /// What it lists of its settings to `$$`, before the `ok`; `None` is no answer at all.
        settings: Option<&'static [&'static str]>,
        /// The `?` it answers before it falls silent.
        reports_left: usize,
        /// Whether the next read answers a waiting report before a line.
        report_turn: bool,
    }

    impl FakeTransport {
        fn new(rx: usize) -> FakeTransport {
            FakeTransport {
                rx,
                state: "Idle",
                buffer: VecDeque::new(),
                partial: Vec::new(),
                out: VecDeque::new(),
                written: Vec::new(),
                lines: Vec::new(),
                most: 0,
                fail_at: None,
                settings: Some(&["$0=10", "$13=0", "$32=1"]),
                reports_left: usize::MAX,
                report_turn: false,
            }
        }

        fn used(&self) -> usize {
            self.buffer.iter().map(|l| l.len() + 1).sum()
        }

        fn reset(&self) -> bool {
            self.written.contains(&0x18)
        }
    }

    impl LineTransport for FakeTransport {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            for &b in bytes {
                self.written.push(b);
                match b {
                    b'?' => {
                        if self.reports_left == 0 {
                            continue;
                        }
                        self.reports_left -= 1;
                        let state = if self.state == "Idle" && !self.buffer.is_empty() {
                            "Run"
                        } else {
                            self.state
                        };
                        self.out
                            .push_back(format!("<{state}|MPos:0.000,0.000,0.000|FS:0,0|Pn:X>"));
                    }
                    b'!' => self.state = "Hold",
                    b'~' => self.state = "Idle",
                    0x18 => {
                        self.buffer.clear();
                        self.state = "Alarm";
                    }
                    b'\n' => {
                        let line = String::from_utf8(std::mem::take(&mut self.partial)).unwrap();
                        if line == "$$" {
                            if let Some(list) = self.settings {
                                self.out.extend(list.iter().map(|l| l.to_string()));
                                self.out.push_back("ok".into());
                            }
                            continue;
                        }
                        assert!(
                            self.used() + line.len() < self.rx,
                            "the receive buffer would overflow with {line}"
                        );
                        self.buffer.push_back(line);
                        self.most = self.most.max(self.used());
                    }
                    other => self.partial.push(other),
                }
            }
            Ok(())
        }

        fn read_line(&mut self, _timeout: Duration) -> io::Result<Option<String>> {
            // a waiting report and a line of the buffer take turns, as on the real line, so that a question asked at every turn never starves the program
            self.report_turn = !self.report_turn;
            if self.state != "Idle"
                || self.buffer.is_empty()
                || (self.report_turn && !self.out.is_empty())
            {
                return Ok(self.out.pop_front());
            }
            let line = self.buffer.pop_front().unwrap();
            self.lines.push(line);
            match self.fail_at {
                Some((n, answer)) if n == self.lines.len() => {
                    if answer.starts_with("ALARM") {
                        self.state = "Alarm";
                    }
                    Ok(Some(answer.to_string()))
                }
                _ => Ok(Some("ok".into())),
            }
        }
    }

    fn program(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("G1 X{}.000 Y{}.500 S300 F1200", i % 90, i % 70))
            .collect()
    }

    fn quick() -> StreamOptions {
        StreamOptions {
            rx_buffer: 128,
            poll: Duration::ZERO,
            timeout: Duration::from_millis(200),
        }
    }

    #[test]
    fn a_job_goes_to_the_controller_with_its_receive_buffer_counted_and_ends_when_it_is_idle() {
        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w1", "ana", program(40));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        assert_eq!(end, RealState::Done);
        assert_eq!(job.state(), RealState::Done);
        assert_eq!((job.acked(), job.total()), (40, 40));
        assert_eq!(g.lines, program(40));
        // several lines were in the buffer at once (not one line and wait), never more than it holds
        assert!(g.most > 60 && g.most <= 128, "{}", g.most);
        assert!(!g.reset() && !g.written.contains(&b'!'));
    }

    #[test]
    fn nothing_is_sent_to_a_controller_in_alarm_or_not_idle_or_that_does_not_answer() {
        for (state, said) in [
            ("Alarm", "in alarm"),
            ("Run", "says Run"),
            ("Door", "says Door"),
        ] {
            let mut g = FakeTransport::new(128);
            g.state = state;
            let job = RealJob::new("w2", "ana", program(3));
            let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
            let RealState::Failed(why) = end else {
                panic!("{end:?}")
            };
            assert!(
                why.contains(said) && why.contains("nothing was sent"),
                "{why}"
            );
            // only the question went out
            assert_eq!(g.written, b"?");
            assert!(!job.sent());
        }
        let mut g = FakeTransport::new(128);
        g.reports_left = 0;
        let job = RealJob::new("w3", "ana", program(3));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("no status report")),
            "{end:?}"
        );
        assert_eq!(g.written, b"?");
        // a line longer than the buffer is refused before anything goes
        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w4", "ana", vec!["G1".to_string() + &" X1".repeat(60)]);
        let opts = StreamOptions {
            rx_buffer: 64,
            ..quick()
        };
        assert!(
            matches!(stream_job(&mut g, &job, opts, |_| Ok(())), RealState::Failed(w) if w.contains("longer than the receive buffer"))
        );
        assert_eq!(g.written, b"?");
    }

    #[test]
    fn the_first_error_or_alarm_ends_the_job_with_the_feed_hold_and_the_soft_reset() {
        let mut g = FakeTransport::new(128);
        g.fail_at = Some((5, "error:20"));
        let job = RealJob::new("w5", "ana", program(40));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        let RealState::Failed(why) = end else {
            panic!("{end:?}")
        };
        assert!(why.contains("line 5") && why.contains("error:20"), "{why}");
        assert!(why.contains(&program(40)[4]), "{why}");
        assert_eq!(job.acked(), 4);
        assert!(g.written.ends_with(&ESTOP_BYTES));
        // nothing goes after the refusal
        let at = g.written.iter().rposition(|b| *b == b'!').unwrap();
        assert_eq!(&g.written[at..], &ESTOP_BYTES);

        let mut g = FakeTransport::new(128);
        g.fail_at = Some((3, "ALARM:1"));
        let job = RealJob::new("w6", "ana", program(40));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("ALARM:1")),
            "{end:?}"
        );
        assert!(g.written.ends_with(&ESTOP_BYTES));
        assert!(job.sent());
    }

    #[test]
    fn a_stop_from_outside_and_an_interlock_end_the_job_with_the_feed_hold_and_the_soft_reset() {
        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w7", "ana", program(400));
        let mut seen = 0;
        let end = stream_job(&mut g, &job, quick(), |_| {
            seen += 1;
            if seen == 3 {
                job.stop();
            }
            Ok(())
        });
        assert!(
            matches!(&end, RealState::Stopped(w) if w.contains("emergency stop")),
            "{end:?}"
        );
        assert!(g.written.ends_with(&ESTOP_BYTES));
        assert!(job.acked() < 400);

        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w8", "ana", program(400));
        let mut seen = 0;
        let end = stream_job(&mut g, &job, quick(), |_| {
            seen += 1;
            if seen == 2 {
                Err("the enclosure was opened".into())
            } else {
                Ok(())
            }
        });
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("enclosure")),
            "{end:?}"
        );
        assert!(g.written.ends_with(&ESTOP_BYTES));
        // the rules of the interlock
        let cfg = cfg_for("127.0.0.1:23");
        let ok = Inputs {
            enclosure_closed: true,
            air_assist_on: true,
            focused: false,
        };
        assert!(interlock(&cfg, ok).is_ok());
        assert!(interlock(
            &cfg,
            Inputs {
                enclosure_closed: false,
                ..ok
            }
        )
        .is_err());
        assert!(interlock(
            &cfg,
            Inputs {
                air_assist_on: false,
                ..ok
            }
        )
        .is_err());
        // a stop asked before the job started sends nothing
        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w9", "ana", program(3));
        job.stop();
        assert!(matches!(
            stream_job(&mut g, &job, quick(), |_| Ok(())),
            RealState::Stopped(_)
        ));
        assert!(g.written.is_empty());
    }

    #[test]
    fn a_pause_is_the_feed_hold_and_the_resume_lets_the_job_finish() {
        let mut g = FakeTransport::new(128);
        let job = RealJob::new("w10", "ana", program(60));
        let mut seen = 0;
        let end = stream_job(&mut g, &job, quick(), |_| {
            seen += 1;
            match seen {
                3 => job.pause(),
                8 => job.resume(),
                _ => {}
            }
            Ok(())
        });
        assert_eq!(end, RealState::Done);
        let hold = g.written.iter().position(|b| *b == b'!').unwrap();
        let resume = g.written.iter().position(|b| *b == b'~').unwrap();
        assert!(hold < resume);
        assert_eq!(job.acked(), 60);
        assert!(!g.reset());
    }

    #[test]
    fn a_controller_that_falls_silent_during_the_job_ends_it() {
        let mut g = FakeTransport::new(128);
        // the question before the start is answered, then nothing more
        g.reports_left = 1;
        let job = RealJob::new("w11", "ana", program(400));
        let opts = StreamOptions {
            timeout: Duration::from_millis(50),
            ..quick()
        };
        let end = stream_job(&mut g, &job, opts, |_| Ok(()));
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("no status report")),
            "{end:?}"
        );
        assert!(g.written.ends_with(&ESTOP_BYTES));
    }

    #[test]
    fn a_job_handed_to_the_link_goes_to_the_controller_over_tcp_and_the_emergency_stop_reaches_it()
    {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            s.write_all(b"Grbl 1.1h ['$' for help]\r\n").unwrap();
            let mut got = Vec::new();
            let mut one = [0u8; 1];
            while let Ok(1) = s.read(&mut one) {
                got.push(one[0]);
                let answer: &[u8] = match one[0] {
                    b'?' => b"<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:X>\r\n",
                    b'\n' => b"ok\r\n",
                    _ => b"",
                };
                if s.write_all(answer).is_err() {
                    break;
                }
            }
            got
        });
        let links = GrblLinks::default();
        links.with(|l| {
            l.insert(
                "l3".into(),
                LinkState {
                    address: address.clone(),
                    running: true,
                    ..LinkState::default()
                },
            );
        });
        let job = RealJob::new("w12", "ana", program(25));
        links.submit("l3", Arc::clone(&job)).unwrap();
        // one job at a time on a controller
        assert!(links
            .submit("l3", RealJob::new("w13", "ana", program(1)))
            .is_err());
        let cfg = cfg_for(&address);
        let calls = AtomicUsize::new(0);
        let events = Mutex::new(Vec::new());
        links.run(
            "l3",
            &address,
            || (calls.fetch_add(1, Ordering::SeqCst) < 2).then(|| cfg.clone()),
            |_| {},
            |state, _| events.lock().unwrap().push(state.to_string()),
        );
        assert_eq!(job.state(), RealState::Done);
        assert_eq!(job.acked(), 25);
        assert_eq!(
            events.into_inner().unwrap(),
            ["connected", "job_started", "job_done"]
        );
        let view = links.jobs_view("l3", true, true);
        assert_eq!(view["last"]["state"], "done");
        assert_eq!(view["needs_authorization"], true);
        drop(links);
        let got = String::from_utf8_lossy(&server.join().unwrap()).to_string();
        assert!(got.contains(&format!("{}\n", program(25)[24])), "{got}");

        // the emergency stop with no link open: a connection of its own carries the feed hold and the soft reset
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            let _ = s.read_to_end(&mut got);
            got
        });
        let links = GrblLinks::default();
        let (sent, detail) = links.emergency_stop("l4", &cfg_for(&address));
        assert!(sent, "{detail}");
        assert_eq!(server.join().unwrap(), ESTOP_BYTES);
        // a machine with no link cannot be reached, and says so
        let (sent, detail) = links.emergency_stop("l4", &LaserConfig::default());
        assert!(!sent && detail.contains("grbl_link"), "{detail}");
    }

    /// [`FakeTransport`] with the reports given: each question takes the next one, and the last one stays.
    struct Reports(FakeTransport, VecDeque<&'static str>);

    impl LineTransport for Reports {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            if bytes != b"?" {
                return self.0.write_all(bytes);
            }
            self.0.written.push(b'?');
            let next = if self.1.len() > 1 {
                self.1.pop_front()
            } else {
                self.1.front().copied()
            };
            if let Some(report) = next {
                self.0.out.push_back(report.to_string());
            }
            Ok(())
        }

        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            self.0.read_line(timeout)
        }
    }

    fn from_the_origin(reports: &[&'static str]) -> (Arc<RealJob>, RealState, Vec<u8>) {
        let mut g = Reports(FakeTransport::new(128), reports.iter().copied().collect());
        let job = RealJob::checked("w14", "ana", program(3), (0.0, 0.0));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        (job, end, g.0.written)
    }

    #[test]
    fn a_job_goes_only_from_the_place_it_was_analysed_from() {
        for near in [
            "<Idle|WPos:0.000,0.000,0.000>",
            "<Idle|WPos:0.060,-0.060,0.000>",
            "<Idle|MPos:5.000,7.000,0.000|WCO:5.000,7.100,0.000>",
        ] {
            let (job, end, _) = from_the_origin(&[near]);
            assert_eq!(end, RealState::Done, "{near}");
            assert_eq!(job.found_elsewhere(), None);
        }
        for (far, found) in [
            ("<Idle|WPos:0.200,0.000,0.000>", (0.2, 0.0)),
            ("<Idle|WPos:0.080,0.080,0.000>", (0.08, 0.08)),
            (
                "<Idle|MPos:0.000,0.000,0.000|WCO:-4.000,0.000,0.000>",
                (4.0, 0.0),
            ),
        ] {
            let (job, end, written) = from_the_origin(&[far]);
            let RealState::Failed(why) = end else {
                panic!("{far}: {end:?}")
            };
            assert!(
                why.starts_with("laser_position_changed:")
                    && why.contains("no line of the job was sent"),
                "{why}"
            );
            assert_eq!(written, format!("?$$\n{MODES}\n?").into_bytes());
            assert!(!job.sent());
            assert_eq!(job.found_elsewhere(), Some(found));
        }
    }

    #[test]
    fn the_offset_of_the_work_origin_is_asked_for_until_the_controller_tells_it() {
        let bare = "<Idle|MPos:8.000,0.000,0.000>";
        let (job, end, written) = from_the_origin(&[
            bare,
            bare,
            "<Idle|MPos:8.000,0.000,0.000|WCO:8.000,0.000,0.000>",
        ]);
        assert_eq!(end, RealState::Done);
        // the question of the state, the modes, and two more until the offset is told
        assert!(
            written.starts_with(format!("?$$\n{MODES}\n??G1").as_bytes()),
            "{written:?}"
        );
        assert_eq!(job.acked(), 3);
        // a controller that never tells it gets nothing
        let (job, end, written) = from_the_origin(&[bare]);
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("work position") && w.contains("no line of the job was sent")),
            "{end:?}"
        );
        let mut asked = format!("?$$\n{MODES}\n").into_bytes();
        asked.extend_from_slice(&[b'?'; POSITION_ASKS]);
        assert_eq!(written, asked);
        assert!(!job.sent());
        // the offset once told stays for the reports that do not carry it
        let mut offset = None;
        assert_eq!(work_position(bare, &mut offset), None);
        assert_eq!(
            work_position(
                "<Idle|MPos:1.000,2.000,0.000|WCO:1.000,1.000,0.000>",
                &mut offset
            ),
            Some((0.0, 1.0))
        );
        assert_eq!(work_position(bare, &mut offset), Some((7.0, -1.0)));
    }

    /// A controller left in `G55`: it tells its work position there until it took a line that selects `G54`.
    struct TwoSystems {
        grbl: FakeTransport,
        g54: &'static str,
        g55: &'static str,
    }

    impl LineTransport for TwoSystems {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            if bytes != b"?" {
                return self.grbl.write_all(bytes);
            }
            self.grbl.written.push(b'?');
            let selected = self.grbl.lines.iter().any(|l| l.contains("G54"));
            let report = if selected { self.g54 } else { self.g55 };
            self.grbl.out.push_back(report.to_string());
            Ok(())
        }

        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            self.grbl.read_line(timeout)
        }
    }

    #[test]
    fn a_job_is_compared_in_the_work_system_it_runs_in() {
        let run = |g54, g55| {
            let mut t = TwoSystems {
                grbl: FakeTransport::new(128),
                g54,
                g55,
            };
            let job = RealJob::checked("w15", "ana", program(3), (0.0, 0.0));
            let end = stream_job(&mut t, &job, quick(), |_| Ok(()));
            (job, end, t.grbl.lines)
        };
        // at the analysed place in G55 only: the job would run displaced
        let (job, end, lines) = run(
            "<Idle|WPos:10.500,2.000,0.000>",
            "<Idle|WPos:0.000,0.000,0.000>",
        );
        assert!(
            matches!(&end, RealState::Failed(w) if w.starts_with("laser_position_changed:")),
            "{end:?}"
        );
        assert_eq!(job.found_elsewhere(), Some((10.5, 2.0)));
        assert_eq!(lines, [MODES]);
        assert!(!job.sent());
        // at the analysed place in G54, whatever G55 says: it goes
        let (job, end, lines) = run(
            "<Idle|WPos:0.000,0.000,0.000>",
            "<Idle|WPos:-10.500,-2.000,0.000>",
        );
        assert_eq!(end, RealState::Done);
        assert_eq!(lines.len(), 4);
        assert_eq!(job.acked(), 3);
    }

    #[test]
    fn a_controller_that_refuses_the_modes_gets_no_line_of_the_job() {
        let mut g = FakeTransport::new(128);
        g.fail_at = Some((1, "error:20"));
        let job = RealJob::checked("w16", "ana", program(3), (0.0, 0.0));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        assert!(
            matches!(&end, RealState::Failed(w) if w.contains("units and the modes was refused with error:20")),
            "{end:?}"
        );
        assert_eq!(g.lines, [MODES]);
        assert_eq!(job.acked(), 0);
        assert!(job.sent() && g.written.ends_with(&ESTOP_BYTES));
    }

    #[test]
    fn a_controller_that_reports_in_inches_or_lists_no_settings_gets_no_line_of_the_job() {
        type List = Option<&'static [&'static str]>;
        let cases: [(List, &str); 3] = [
            (
                Some(&["$0=10", "$13=1", "$32=1"]),
                "reports in inches ($13=1)",
            ),
            (
                Some(&["$13=1 (report inches, bool)"]),
                "reports in inches ($13=1)",
            ),
            (None, "did not list its settings"),
        ];
        for (settings, said) in cases {
            let mut g = FakeTransport::new(128);
            g.settings = settings;
            let job = RealJob::checked("w17", "ana", program(3), (0.0, 0.0));
            let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
            let RealState::Failed(why) = end else {
                panic!("{settings:?}: {end:?}")
            };
            assert!(
                why.contains(said) && why.contains("no line of the job was sent"),
                "{why}"
            );
            // only the two questions went out
            assert_eq!(g.written, b"?$$\n");
            assert!(g.lines.is_empty() && !job.sent());
            assert_eq!(job.found_elsewhere(), None);
        }
        // a list without $13 is a controller that reports in millimetres
        let origin = VecDeque::from(["<Idle|WPos:0.000,0.000,0.000>"]);
        let mut g = Reports(FakeTransport::new(128), origin);
        g.0.settings = Some(&["$0=10"]);
        let job = RealJob::checked("w18", "ana", program(3), (0.0, 0.0));
        assert_eq!(
            stream_job(&mut g, &job, quick(), |_| Ok(())),
            RealState::Done
        );
    }

    /// The line of [`FakeTransport`] cut after some lines were taken: nothing more can be written to it.
    struct Cut(FakeTransport);

    impl LineTransport for Cut {
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            if self.0.lines.len() >= 5 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "cut"));
            }
            self.0.write_all(bytes)
        }

        fn read_line(&mut self, timeout: Duration) -> io::Result<Option<String>> {
            self.0.read_line(timeout)
        }
    }

    #[test]
    fn a_stop_that_could_not_be_written_is_not_told_as_sent() {
        let mut g = Cut(FakeTransport::new(128));
        let job = RealJob::new("w9", "ana", program(40));
        let end = stream_job(&mut g, &job, quick(), |_| Ok(()));
        let RealState::Failed(why) = end else {
            panic!("{end:?}")
        };
        assert!(!why.contains("soft reset sent"), "{why}");
        assert!(why.contains("physical stop"), "{why}");
    }

    #[test]
    fn the_link_to_the_old_address_leaves_what_is_of_the_new_one() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let new = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let links = GrblLinks::default();
        links.with(|l| {
            l.entry("l1".into()).or_default().address = "new".into();
        });
        links.writers().insert("l1".into(), ("new".into(), new));
        let job = RealJob::new("w1", "ana", program(4));
        links.submit("l1", Arc::clone(&job)).unwrap();
        links.run("l1", "old", || None, |_| {}, |_, _| {});
        assert!(links.writers().contains_key("l1"));
        assert_eq!(job.state(), RealState::Waiting);
    }
}
