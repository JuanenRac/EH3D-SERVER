// =============================================================================
// EH3D-SERVER - src/bambu_source.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Where the messages of the report of a Bambu Lab printer come from, as a contract that can only read: [`MessageSource`] hands out one message at a time and has **no way to
//! send anything**, so nothing built on it can change what a printer does. Three sources exist:
//!
//! * [`SimulatedSource`]: a print from the start to its end made up by a seed, the same for the same seed (the tests and the demo). Its evidence is `simulator`.
//! * [`CaptureSource`]: the messages of a file somebody saved, read from a folder that the person who runs the server names (`EH3D_BAMBU_CAPTURE_DIR`), with the size of the
//!   file and the number of messages held to limits. Its evidence is `capture`.
//! * [`crate::bambu_net::NetworkSource`]: the real link to a printer, which only reads. Off by default. Its evidence is `network`.
//!
//! **The private data of a printer** (its address, its serial number, its access code and the fingerprint of its certificate) is read only from a file or the environment of the
//! computer the server runs on, outside the repository: [`AccessBook`] reads the file that `EH3D_BAMBU_PRINTERS_FILE` names. No value of it is ever printed, logged, put in an answer
//! of the API, kept in the settings of a machine or written in the contract: the types hold it in private fields, their `Debug` shows nothing, and the errors say what is wrong with
//! the file, never what is in it.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::Read;
use std::path::Path;

use serde_json::{json, Value};

use crate::bambu_state::{BambuState, MessageKind, ReportError, ReportLimits};

/// The environment variable that names the file with the private data of the printers (outside the repository).
pub const ENV_PRINTERS_FILE: &str = "EH3D_BAMBU_PRINTERS_FILE";
/// The environment variable that names the folder of the captures (outside the repository).
pub const ENV_CAPTURE_DIR: &str = "EH3D_BAMBU_CAPTURE_DIR";

/// The most messages one read takes from a source; a source that never ends is a mistake, not a wait.
pub const MAX_PER_READ: usize = 64;
/// The most steps of a simulated print.
pub const MAX_SIM_STEPS: usize = 1000;
/// The largest file with the private data of the printers, in bytes.
const ACCESS_FILE_MAX: u64 = 16 * 1024;
/// The most printers in that file.
const ACCESS_MAX_PRINTERS: usize = 64;

/// Why a source gave no message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceError {
    /// The link broke (a timeout, a closed connection).
    LinkLost,
    /// The certificate the printer showed is not the pinned one, or none is pinned: nothing was sent.
    Untrusted,
    /// The certificate of the printer is not the one that was remembered the first time.
    CertificateChanged,
    /// The printer refused the access code or the subscription.
    Refused,
}

impl SourceError {
    /// The stable word of the failure.
    pub fn word(self) -> &'static str {
        match self {
            SourceError::LinkLost => "bambu-link-lost",
            SourceError::Untrusted => "bambu-link-untrusted",
            SourceError::CertificateChanged => "bambu-certificate-changed",
            SourceError::Refused => "bambu-link-refused",
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.word())
    }
}

impl std::error::Error for SourceError {}

/// The source of the messages of a report: read only by its shape.
pub trait MessageSource: Send {
    /// What the messages are: `simulator`, `capture` or `network`. Nothing is ever «validated» by a source: a result with this evidence says what the server does with
    /// messages, not what a printer does.
    fn evidence(&self) -> &'static str;

    /// The next message (the bytes of one MQTT payload), `Ok(None)` when there are no more, or the failure of the link. A message is handed out once.
    fn next_message(&mut self) -> Result<Option<Vec<u8>>, SourceError>;

    /// Whether more messages may come later: for such a source `Ok(None)` means none for now, not the end.
    fn live(&self) -> bool {
        false
    }
}

/// What a read of a source found.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Drained {
    /// How many messages were taken.
    pub messages: usize,
    /// How many of them were reports that updated the state.
    pub reports: usize,
    /// The first 16 messages that could not be read: their place (from 0) and the word of the failure.
    pub failures: Vec<(usize, &'static str)>,
    /// How many messages could not be read.
    pub failure_count: usize,
    /// How many fields were dropped in all the messages that were read.
    pub rejected_fields: usize,
    /// The link failed (the word of the failure) and the read stopped there.
    pub source_error: Option<&'static str>,
    /// The source has no more messages.
    pub ended: bool,
}

/// Applies the first `most` messages of a source (never more than [`MAX_PER_READ`]) to a state. A message that cannot be read is counted and skipped, never a reason to stop.
pub fn drain(
    source: &mut dyn MessageSource,
    state: &mut BambuState,
    limits: &ReportLimits,
    most: usize,
) -> Drained {
    let most = most.min(MAX_PER_READ);
    let mut out = Drained::default();
    while out.messages < most {
        match source.next_message() {
            Ok(Some(bytes)) => {
                let at = out.messages;
                out.messages += 1;
                match state.apply_bytes(&bytes, limits) {
                    Ok(done) => {
                        if done.kind == MessageKind::Status {
                            out.reports += 1;
                        }
                        out.rejected_fields += done.rejected_count;
                    }
                    Err(e) => {
                        out.failure_count += 1;
                        if out.failures.len() < 16 {
                            out.failures.push((at, e.word()));
                        }
                    }
                }
            }
            Ok(None) => {
                out.ended = !source.live();
                break;
            }
            Err(e) => {
                out.source_error = Some(e.word());
                break;
            }
        }
    }
    out
}

// ---- the simulated printer ------------------------------------------------------------------------------------------------------------

/// The next number of a sequence that starts from `h` (xorshift: the same on every computer).
fn next(h: &mut u64) -> u64 {
    *h ^= *h << 13;
    *h ^= *h >> 7;
    *h ^= *h << 17;
    *h
}

/// A value between -span / 2 and span / 2.
fn jitter(h: &mut u64, span: f64) -> f64 {
    (next(h) % 1000) as f64 / 1000.0 * span - span / 2.0
}

fn tenth(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// A printer made up in memory: messages written in advance (by hand or by a seed) and handed out in order, with a way to fail on purpose.
#[derive(Debug, Clone)]
pub struct SimulatedSource {
    queue: VecDeque<Vec<u8>>,
    fail_after: Option<usize>,
    handed: usize,
}

impl SimulatedSource {
    /// A source that hands out these messages.
    pub fn from_messages<I, S>(messages: I) -> SimulatedSource
    where
        I: IntoIterator<Item = S>,
        S: Into<Vec<u8>>,
    {
        SimulatedSource {
            queue: messages.into_iter().map(Into::into).collect(),
            fail_after: None,
            handed: 0,
        }
    }

    /// Makes the link fail once `n` messages were handed out.
    pub fn failing_after(mut self, n: usize) -> SimulatedSource {
        self.fail_after = Some(n);
        self
    }

    /// How many messages are still to be handed out.
    pub fn remaining(&self) -> usize {
        self.queue.len()
    }

    /// A print from the start to its end, the same for the same seed: the whole report first, then `steps` partial reports in which the heaters come up to their target, the
    /// progress and the layers go up, the time left goes down and an error of the HMS list shows up half way and is gone a step later, and the report of the end. `steps` is
    /// kept between 1 and [`MAX_SIM_STEPS`].
    pub fn print_job(seed: u64, steps: usize) -> SimulatedSource {
        let steps = steps.clamp(1, MAX_SIM_STEPS);
        let mut h = seed ^ 0x9E37_79B9_7F4A_7C15;
        if h == 0 {
            h = 1;
        }
        let total_layers = 200u32;
        let total_minutes = 90u32;
        let mut messages: Vec<Vec<u8>> = Vec::with_capacity(steps + 1);
        let first = json!({"print": {
            "command": "push_status",
            "gcode_state": "PREPARE",
            "subtask_name": "simulated_part",
            "mc_percent": 0,
            "mc_remaining_time": total_minutes,
            "layer_num": 0,
            "total_layer_num": total_layers,
            "nozzle_temper": 24.0,
            "nozzle_target_temper": 220,
            "bed_temper": 23.5,
            "bed_target_temper": 60,
            "chamber_temper": 24,
            "nozzle_diameter": "0.4",
            "spd_lvl": 2,
            "cooling_fan_speed": "0",
            "big_fan1_speed": "0",
            "big_fan2_speed": "0",
            "wifi_signal": "-48dBm",
            "print_error": 0,
            "hms": [],
            "lights_report": [{"node": "chamber_light", "mode": "on"}],
            "ams": {
                "ams": [{"id": "0", "humidity": "4", "temp": "25.0", "tray": [
                    {"id": "0", "tray_type": "PLA", "tray_color": "FFFFFFFF", "remain": 90},
                    {"id": "1", "tray_type": "PETG", "tray_color": "1E90FFFF", "remain": 55},
                    {"id": "2"},
                    {"id": "3"}
                ]}],
                "tray_now": "0",
            },
        }});
        messages.push(first.to_string().into_bytes());
        for i in 1..=steps {
            let done = i as f64 / steps as f64;
            let nozzle = 24.0 + (220.0 - 24.0) * (done * 4.0).min(1.0) + jitter(&mut h, 0.8);
            let bed = 23.5 + (60.0 - 23.5) * (done * 3.0).min(1.0) + jitter(&mut h, 0.4);
            let layer = (done * f64::from(total_layers)).floor() as u32;
            let remaining = ((1.0 - done) * f64::from(total_minutes)).ceil() as u32;
            let last = i == steps;
            let percent = if last {
                100
            } else {
                (done * 100.0).floor() as u32
            };
            let phase = if last { "FINISH" } else { "RUNNING" };
            let mut print = json!({
                "gcode_state": phase,
                "mc_percent": percent,
                "mc_remaining_time": remaining,
                "layer_num": layer,
                "nozzle_temper": tenth(nozzle),
                "bed_temper": tenth(bed),
            });
            if i * 2 == steps || (steps == 1 && i == 1) {
                print["hms"] = json!([{"attr": 201_327_360u64, "code": 65_537u64}]);
            } else if i * 2 == steps + 2 {
                print["hms"] = json!([]);
            }
            messages.push(json!({"print": print}).to_string().into_bytes());
        }
        SimulatedSource::from_messages(messages)
    }
}

impl MessageSource for SimulatedSource {
    fn evidence(&self) -> &'static str {
        "simulator"
    }

    fn next_message(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
        if self.fail_after.is_some_and(|n| self.handed >= n) {
            return Err(SourceError::LinkLost);
        }
        let next = self.queue.pop_front();
        if next.is_some() {
            self.handed += 1;
        }
        Ok(next)
    }
}

// ---- the captures ---------------------------------------------------------------------------------------------------------------------

/// The limits of the reader of a capture file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CaptureLimits {
    /// The largest file, in bytes.
    pub max_bytes: usize,
    /// The most messages.
    pub max_messages: usize,
}

impl Default for CaptureLimits {
    fn default() -> CaptureLimits {
        CaptureLimits {
            max_bytes: 8 << 20,
            max_messages: 10_000,
        }
    }
}

/// Why a capture could not be opened. The words are fixed: no path and nothing of the file is part of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureError {
    /// The name of the file is not one of letters, figures, `_`, `-` and `.`, up to 64, with no leading dot, no `..` and no reserved name of Windows.
    BadName,
    /// The file is not there, is not a regular file or cannot be read.
    Unreadable,
    /// The file does not read as a capture.
    Report(ReportError),
}

impl CaptureError {
    /// The stable word of the failure.
    pub fn word(&self) -> &'static str {
        match self {
            CaptureError::BadName => "bambu-capture-bad-name",
            CaptureError::Unreadable => "bambu-capture-unreadable",
            CaptureError::Report(e) => e.word(),
        }
    }
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CaptureError::Report(e) => write!(f, "{e}"),
            other => write!(f, "{}", other.word()),
        }
    }
}

impl std::error::Error for CaptureError {}

/// The names that Windows keeps for devices; a file with one of them as its name (with or without an extension) is refused on every system.
const RESERVED: &[&str] = &[
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// Whether `name` can be the name of a capture: 1 to 64 characters of letters, figures, `_`, `-` and `.`, not starting with a dot, with no `..` and not a reserved name.
pub fn valid_capture_name(name: &str) -> bool {
    if name.is_empty() || name.len() > 64 || name.starts_with('.') || name.contains("..") {
        return false;
    }
    if !name
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_lowercase();
    !RESERVED.contains(&stem.as_str())
}

/// The messages of a capture, in the order they were saved.
#[derive(Debug, Clone)]
pub struct CaptureSource {
    queue: VecDeque<Vec<u8>>,
}

impl CaptureSource {
    /// Reads a capture. It is one of these, and nothing else is looked for: a JSON array of messages (each one an object, or a text that holds one), an object with a `messages`
    /// array, one message as an object, or one message in each line (JSON lines). A message in a capture is not checked here: [`drain`] tells the ones that cannot be read.
    pub fn from_text(text: &str, limits: &CaptureLimits) -> Result<CaptureSource, ReportError> {
        if text.len() > limits.max_bytes {
            return Err(ReportError::TooLarge {
                bytes: text.len(),
                max: limits.max_bytes,
            });
        }
        let trimmed = text.trim();
        let mut messages: Vec<String> = Vec::new();
        let whole: Option<Value> = if trimmed.starts_with('[') || trimmed.starts_with('{') {
            serde_json::from_str(trimmed).ok()
        } else {
            None
        };
        match whole {
            Some(Value::Array(items)) => collect(&items, limits, &mut messages)?,
            Some(Value::Object(members)) => match members.get("messages") {
                Some(Value::Array(items)) => collect(items, limits, &mut messages)?,
                Some(_) => return Err(ReportError::NotAnObject),
                None => messages.push(trimmed.to_string()),
            },
            _ => {
                for line in trimmed.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    if messages.len() >= limits.max_messages {
                        return Err(ReportError::TooManyMessages {
                            max: limits.max_messages,
                        });
                    }
                    messages.push(line.to_string());
                }
            }
        }
        if messages.is_empty() {
            return Err(ReportError::EmptyCapture);
        }
        Ok(CaptureSource {
            queue: messages.into_iter().map(String::into_bytes).collect(),
        })
    }

    /// Reads the capture `name` of the folder `dir`. The name is checked before the file is looked for, the file must be a regular file no larger than the limit, and nothing of
    /// its place or its content is part of an error.
    pub fn from_file(
        dir: &Path,
        name: &str,
        limits: &CaptureLimits,
    ) -> Result<CaptureSource, CaptureError> {
        if !valid_capture_name(name) {
            return Err(CaptureError::BadName);
        }
        let path = dir.join(name);
        let meta = std::fs::metadata(&path).map_err(|_| CaptureError::Unreadable)?;
        if !meta.is_file() {
            return Err(CaptureError::Unreadable);
        }
        if meta.len() > limits.max_bytes as u64 {
            return Err(CaptureError::Report(ReportError::TooLarge {
                bytes: usize::try_from(meta.len()).unwrap_or(usize::MAX),
                max: limits.max_bytes,
            }));
        }
        let file = std::fs::File::open(&path).map_err(|_| CaptureError::Unreadable)?;
        let mut bytes = Vec::new();
        file.take(limits.max_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| CaptureError::Unreadable)?;
        if bytes.len() > limits.max_bytes {
            return Err(CaptureError::Report(ReportError::TooLarge {
                bytes: bytes.len(),
                max: limits.max_bytes,
            }));
        }
        let text =
            String::from_utf8(bytes).map_err(|_| CaptureError::Report(ReportError::NotText))?;
        CaptureSource::from_text(&text, limits).map_err(CaptureError::Report)
    }

    /// How many messages are still to be handed out.
    pub fn remaining(&self) -> usize {
        self.queue.len()
    }
}

fn collect(
    items: &[Value],
    limits: &CaptureLimits,
    out: &mut Vec<String>,
) -> Result<(), ReportError> {
    if items.len() > limits.max_messages {
        return Err(ReportError::TooManyMessages {
            max: limits.max_messages,
        });
    }
    for item in items {
        match item {
            Value::String(s) => out.push(s.clone()),
            other => out.push(other.to_string()),
        }
    }
    Ok(())
}

impl MessageSource for CaptureSource {
    fn evidence(&self) -> &'static str {
        "capture"
    }

    fn next_message(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
        Ok(self.queue.pop_front())
    }
}

// ---- the private data of the printers -------------------------------------------------------------------------------------------------

/// Why the file with the private data of the printers was not read. The words are fixed: nothing of the file is part of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessError {
    /// No file is named, or it cannot be read.
    Unreadable,
    /// The file is larger than the limit.
    TooLarge,
    /// The file is not JSON of the expected shape.
    BadShape,
    /// An entry does not fit (the id of a machine, the address, the serial number, the access code or the fingerprint).
    BadEntry,
}

impl AccessError {
    /// The stable word of the failure.
    pub fn word(self) -> &'static str {
        match self {
            AccessError::Unreadable => "bambu-access-unreadable",
            AccessError::TooLarge => "bambu-access-too-large",
            AccessError::BadShape => "bambu-access-bad-shape",
            AccessError::BadEntry => "bambu-access-bad-entry",
        }
    }
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.word())
    }
}

impl std::error::Error for AccessError {}

/// How to reach one printer. The fields are private and `Debug` shows none of them; the real link is the only reader of them, through the accessors.
#[derive(Clone, PartialEq, Eq)]
pub struct Access {
    host: String,
    serial: String,
    access_code: String,
    fingerprint: Option<String>,
    unchecked: bool,
}

impl fmt::Debug for Access {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Access { .. }")
    }
}

/// Whether a text is a plain value: not empty, no longer than `max` and with no control characters nor blanks.
fn plain(text: &str, max: usize) -> bool {
    !text.is_empty()
        && text.len() <= max
        && text.chars().all(|c| !c.is_control() && !c.is_whitespace())
}

impl Access {
    /// Reads one entry of the file. The error never says what was wrong with which value.
    fn from_json(v: &Value) -> Result<Access, AccessError> {
        let get = |key: &str| v.get(key).and_then(Value::as_str);
        let host = get("host")
            .filter(|h| plain(h, 253))
            .ok_or(AccessError::BadEntry)?;
        let serial = get("serial")
            .filter(|s| (8..=20).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric()))
            .ok_or(AccessError::BadEntry)?;
        let code = get("access_code")
            .filter(|c| plain(c, 64))
            .ok_or(AccessError::BadEntry)?;
        let fingerprint = match v.get("fingerprint") {
            None | Some(Value::Null) => None,
            Some(Value::String(f)) => {
                Some(crate::bambu::normalize_fingerprint(f).ok_or(AccessError::BadEntry)?)
            }
            Some(_) => return Err(AccessError::BadEntry),
        };
        // what is done with the certificate is said in so many words; taking any of them goes with no fingerprint
        let unchecked = match v.get("certificate") {
            None | Some(Value::Null) => false,
            Some(Value::String(word)) if word == "pinned" => false,
            Some(Value::String(word)) if word == "unchecked" && fingerprint.is_none() => true,
            Some(_) => return Err(AccessError::BadEntry),
        };
        Ok(Access {
            unchecked,
            host: host.to_string(),
            serial: serial.to_string(),
            access_code: code.to_string(),
            fingerprint,
        })
    }

    /// The address of the printer. For the real link only.
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The serial number of the printer. For the real link only.
    pub fn serial(&self) -> &str {
        &self.serial
    }

    /// The access code of the printer. For the real link only.
    pub fn access_code(&self) -> &str {
        &self.access_code
    }

    /// Whether the entry says that any certificate of the printer is taken. For the real link only.
    pub fn unchecked_certificate(&self) -> bool {
        self.unchecked
    }

    /// The fingerprint of the certificate of the printer, when one is pinned. For the real link only.
    pub fn fingerprint(&self) -> Option<&str> {
        self.fingerprint.as_deref()
    }
}

/// The private data of the printers, by the id of their machine. It is only in memory: no part of it is written anywhere by the server.
#[derive(Default)]
pub struct AccessBook {
    entries: HashMap<String, Access>,
}

impl fmt::Debug for AccessBook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AccessBook {{ printers: {} }}", self.entries.len())
    }
}

impl AccessBook {
    /// Reads the file named by [`ENV_PRINTERS_FILE`]; a book with no printer when the variable is not set. The file is
    /// `{"printers": {"<id of the machine>": {"host", "serial", "access_code", "fingerprint"}}}`, up to 16 KiB and 64 printers.
    pub fn from_env() -> Result<AccessBook, AccessError> {
        match std::env::var_os(ENV_PRINTERS_FILE) {
            Some(path) if !path.is_empty() => AccessBook::load(Path::new(&path)),
            _ => Ok(AccessBook::default()),
        }
    }

    /// Reads a file with the private data.
    pub fn load(path: &Path) -> Result<AccessBook, AccessError> {
        let meta = std::fs::metadata(path).map_err(|_| AccessError::Unreadable)?;
        if !meta.is_file() {
            return Err(AccessError::Unreadable);
        }
        if meta.len() > ACCESS_FILE_MAX {
            return Err(AccessError::TooLarge);
        }
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| AccessError::Unreadable)?
            .take(ACCESS_FILE_MAX + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| AccessError::Unreadable)?;
        if bytes.len() as u64 > ACCESS_FILE_MAX {
            return Err(AccessError::TooLarge);
        }
        AccessBook::from_bytes(&bytes)
    }

    /// Reads the text of such a file.
    pub fn from_bytes(bytes: &[u8]) -> Result<AccessBook, AccessError> {
        let doc: Value = serde_json::from_slice(bytes).map_err(|_| AccessError::BadShape)?;
        let printers = doc
            .get("printers")
            .and_then(Value::as_object)
            .ok_or(AccessError::BadShape)?;
        if printers.len() > ACCESS_MAX_PRINTERS {
            return Err(AccessError::BadShape);
        }
        let mut entries = HashMap::new();
        for (id, entry) in printers {
            if !crate::machines::valid_id(id) {
                return Err(AccessError::BadEntry);
            }
            entries.insert(id.clone(), Access::from_json(entry)?);
        }
        Ok(AccessBook { entries })
    }

    /// Whether the machine has its private data. The only thing the API says of it.
    pub fn has(&self, machine: &str) -> bool {
        self.entries.contains_key(machine)
    }

    /// The private data of a machine, for the real link.
    pub fn get(&self, machine: &str) -> Option<&Access> {
        self.entries.get(machine)
    }

    /// How many printers the book has.
    pub fn count(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limits() -> ReportLimits {
        ReportLimits::default()
    }

    fn all(source: &mut dyn MessageSource, state: &mut BambuState) -> Drained {
        drain(source, state, &limits(), MAX_PER_READ)
    }

    #[test]
    fn a_simulated_print_is_the_same_for_the_same_seed_and_differs_for_another() {
        let a = SimulatedSource::print_job(7, 20);
        let b = SimulatedSource::print_job(7, 20);
        let c = SimulatedSource::print_job(8, 20);
        assert_eq!(a.remaining(), 21);
        let take = |mut s: SimulatedSource| {
            let mut v = Vec::new();
            while let Some(m) = s.next_message().unwrap() {
                v.push(m);
            }
            v
        };
        let (a, b, c) = (take(a), take(b), take(c));
        assert_eq!(a, b);
        assert_ne!(a, c);
        // the whole report is the same whatever the seed, the partial ones carry the jitter
        assert_eq!(a[0], c[0]);
    }

    #[test]
    fn a_simulated_print_goes_from_prepare_to_finish_with_an_error_that_comes_and_goes() {
        let mut source = SimulatedSource::print_job(1, 10);
        assert_eq!(source.evidence(), "simulator");
        let mut state = BambuState::new();
        let first = drain(&mut source, &mut state, &limits(), 1);
        assert_eq!(
            (first.messages, first.reports, first.failure_count),
            (1, 1, 0)
        );
        assert_eq!(state.state_word(), "preparing");
        assert_eq!(state.total_layers, Some(200));
        assert_eq!(state.ams[0].trays[0].material.as_deref(), Some("PLA"));
        let mut saw_error = false;
        let mut states = Vec::new();
        for _ in 0..10 {
            let d = drain(&mut source, &mut state, &limits(), 1);
            assert_eq!(d.reports, 1);
            saw_error |= !state.hms.is_empty();
            states.push(state.state_word());
        }
        assert!(saw_error, "the error of the HMS list shows up");
        assert!(state.hms.is_empty(), "and is gone before the end");
        assert_eq!(states[0], "printing");
        assert_eq!(*states.last().unwrap(), "finished");
        assert_eq!(state.progress_pct, Some(100.0));
        assert_eq!(state.layer, Some(200));
        assert_eq!(state.remaining_s, Some(0));
        let end = drain(&mut source, &mut state, &limits(), 5);
        assert!(end.ended);
        assert_eq!(end.messages, 0);
    }

    #[test]
    fn the_steps_of_a_simulated_print_are_held_between_one_and_the_most() {
        assert_eq!(SimulatedSource::print_job(0, 0).remaining(), 2);
        assert_eq!(
            SimulatedSource::print_job(0, 5000).remaining(),
            MAX_SIM_STEPS + 1
        );
        // a print of one step still has its error and its end
        let mut source = SimulatedSource::print_job(0, 1);
        let mut state = BambuState::new();
        let d = all(&mut source, &mut state);
        assert_eq!((d.messages, d.failure_count, d.ended), (2, 0, true));
        assert_eq!(state.state_word(), "finished");
        // a seed of 0 and a seed that makes the start 0 do not stop the sequence
        let _ = SimulatedSource::print_job(0x9E37_79B9_7F4A_7C15, 3);
    }

    #[test]
    fn a_link_that_fails_is_told_and_stops_the_read_without_losing_what_was_read() {
        let mut source = SimulatedSource::print_job(3, 10).failing_after(4);
        let mut state = BambuState::new();
        let d = all(&mut source, &mut state);
        assert_eq!(d.messages, 4);
        assert_eq!(d.source_error, Some("bambu-link-lost"));
        assert!(!d.ended);
        assert_eq!(state.reports, 4);
        // it keeps failing
        let again = drain(&mut source, &mut state, &limits(), 1);
        assert_eq!(again.source_error, Some("bambu-link-lost"));
    }

    #[test]
    fn a_read_takes_at_most_the_batch_and_the_rest_waits() {
        let mut source = SimulatedSource::print_job(3, 200);
        let mut state = BambuState::new();
        let d = drain(&mut source, &mut state, &limits(), 1_000_000);
        assert_eq!(d.messages, MAX_PER_READ);
        assert!(!d.ended);
        assert_eq!(source.remaining(), 201 - MAX_PER_READ);
    }

    #[test]
    fn a_message_that_cannot_be_read_is_counted_and_the_rest_goes_on() {
        let mut source = SimulatedSource::from_messages([
            r#"{"print":{"gcode_state":"RUNNING","mc_percent":10}}"#,
            "garbage",
            r#"{"print":{"mc_percent":999}}"#,
            r#"{"info":{"x":1}}"#,
            r#"{"print":{"mc_percent":20}}"#,
        ]);
        let mut state = BambuState::new();
        let d = all(&mut source, &mut state);
        assert_eq!(d.messages, 5);
        assert_eq!(d.reports, 3);
        assert_eq!(d.failure_count, 1);
        assert_eq!(d.failures, vec![(1, "bambu-report-not-json")]);
        assert_eq!(d.rejected_fields, 1);
        assert!(d.ended);
        assert_eq!(state.progress_pct, Some(20.0));
    }

    #[test]
    fn a_capture_can_be_an_array_an_object_with_messages_one_object_or_json_lines() {
        let l = CaptureLimits::default();
        let one = r#"{"print":{"mc_percent":5}}"#;
        let two = r#"{"print":{"mc_percent":6}}"#;
        for text in [
            format!("[{one},{two}]"),
            format!(r#"{{"messages":[{one},{two}]}}"#),
            format!("{one}\n\n  {two}\n"),
            // a message that is a text holding the JSON
            serde_json::to_string(&json!([one, two])).unwrap(),
        ] {
            let mut source = CaptureSource::from_text(&text, &l).unwrap();
            assert_eq!(source.remaining(), 2, "{text}");
            assert_eq!(source.evidence(), "capture");
            let mut state = BambuState::new();
            let d = all(&mut source, &mut state);
            assert_eq!((d.reports, d.failure_count), (2, 0), "{text}");
            assert_eq!(state.progress_pct, Some(6.0));
        }
        let single = CaptureSource::from_text(one, &l).unwrap();
        assert_eq!(single.remaining(), 1);
    }

    #[test]
    fn a_capture_that_is_empty_cut_or_too_big_is_refused_or_counted() {
        let l = CaptureLimits {
            max_bytes: 200,
            max_messages: 3,
        };
        assert_eq!(
            CaptureSource::from_text("  \n ", &l).unwrap_err(),
            ReportError::EmptyCapture
        );
        assert_eq!(
            CaptureSource::from_text("[]", &l).unwrap_err(),
            ReportError::EmptyCapture
        );
        assert!(matches!(
            CaptureSource::from_text(&"x".repeat(201), &l),
            Err(ReportError::TooLarge { .. })
        ));
        assert!(matches!(
            CaptureSource::from_text("[{},{},{},{}]", &l),
            Err(ReportError::TooManyMessages { max: 3 })
        ));
        assert!(matches!(
            CaptureSource::from_text("{}\n{}\n{}\n{}", &l),
            Err(ReportError::TooManyMessages { max: 3 })
        ));
        assert_eq!(
            CaptureSource::from_text(r#"{"messages":5}"#, &l).unwrap_err(),
            ReportError::NotAnObject
        );
        // a capture that was cut in the middle is one text that cannot be read: it is counted as a message that failed
        let cut = "[{\"print\":{\"mc_percent\":5}},{\"print\":{\"mc_per";
        let mut source = CaptureSource::from_text(cut, &CaptureLimits::default()).unwrap();
        let mut state = BambuState::new();
        let d = all(&mut source, &mut state);
        assert_eq!((d.messages, d.reports, d.failure_count), (1, 0, 1));
    }

    #[test]
    fn the_name_of_a_capture_cannot_leave_the_folder_nor_be_a_device() {
        for good in ["a.json", "print-1_run.jsonl", "A", "x.y.z", "capture01"] {
            assert!(valid_capture_name(good), "{good}");
        }
        let too_long = "a".repeat(65);
        for bad in [
            "",
            ".hidden",
            "..",
            "a..b",
            "../a",
            "a/b",
            "a\\b",
            "C:x",
            "a b",
            "a\u{e9}.json",
            "CON",
            "con.json",
            "Nul.txt",
            "lpt1.log",
            "COM9",
            too_long.as_str(),
        ] {
            assert!(!valid_capture_name(bad), "{bad}");
        }
        assert!(valid_capture_name(&"a".repeat(64)));
        let dir = std::env::temp_dir();
        assert_eq!(
            CaptureSource::from_file(&dir, "../x", &CaptureLimits::default()).unwrap_err(),
            CaptureError::BadName
        );
    }

    #[test]
    fn a_capture_file_is_read_from_the_folder_with_its_limits() {
        let dir = std::env::temp_dir().join(format!("eh3d-bambu-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("run.jsonl"),
            "{\"print\":{\"gcode_state\":\"RUNNING\",\"mc_percent\":30}}\n{\"print\":{\"mc_percent\":31}}\n",
        )
        .unwrap();
        std::fs::write(dir.join("big.json"), "x".repeat(500)).unwrap();
        std::fs::write(dir.join("bytes.json"), [0xffu8, 0xfe, 0xfd]).unwrap();
        std::fs::create_dir_all(dir.join("folder.json")).unwrap();
        let l = CaptureLimits {
            max_bytes: 400,
            max_messages: 10,
        };
        let mut source = CaptureSource::from_file(&dir, "run.jsonl", &l).unwrap();
        let mut state = BambuState::new();
        let d = all(&mut source, &mut state);
        assert_eq!((d.reports, d.ended), (2, true));
        assert_eq!(state.progress_pct, Some(31.0));
        assert!(matches!(
            CaptureSource::from_file(&dir, "big.json", &l),
            Err(CaptureError::Report(ReportError::TooLarge { .. }))
        ));
        assert_eq!(
            CaptureSource::from_file(&dir, "bytes.json", &l).unwrap_err(),
            CaptureError::Report(ReportError::NotText)
        );
        assert_eq!(
            CaptureSource::from_file(&dir, "missing.json", &l).unwrap_err(),
            CaptureError::Unreadable
        );
        assert_eq!(
            CaptureSource::from_file(&dir, "folder.json", &l).unwrap_err(),
            CaptureError::Unreadable
        );
        // the words of the errors carry neither the folder nor the name
        let text = CaptureSource::from_file(&dir, "missing.json", &l)
            .unwrap_err()
            .to_string();
        assert_eq!(text, "bambu-capture-unreadable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn what_to_do_with_the_certificate_is_said_in_so_many_words() {
        let entry = |extra: &str| {
            let text = format!(
                r#"{{"printers":{{"a1":{{"host":"printer.invalid","serial":"TESTSERIAL001","access_code":"test-only-code"{extra}}}}}}}"#
            );
            AccessBook::from_bytes(text.as_bytes()).map(|b| b.get("a1").unwrap().clone())
        };
        assert!(!entry("").unwrap().unchecked_certificate());
        assert!(!entry(r#","certificate":"pinned""#)
            .unwrap()
            .unchecked_certificate());
        assert!(entry(r#","certificate":"unchecked""#)
            .unwrap()
            .unchecked_certificate());
        let both = format!(
            r#","certificate":"unchecked","fingerprint":"{}""#,
            "a".repeat(64)
        );
        for bad in [
            r#","certificate":"none""#,
            r#","certificate":false"#,
            both.as_str(),
        ] {
            assert_eq!(entry(bad).unwrap_err(), AccessError::BadEntry, "{bad}");
        }
        assert_eq!(SourceError::LinkLost.to_string(), "bambu-link-lost");
        assert_eq!(SourceError::Untrusted.word(), "bambu-link-untrusted");
        assert_eq!(SourceError::Refused.word(), "bambu-link-refused");
    }

    #[test]
    fn the_private_data_is_read_checked_and_never_shown() {
        let fingerprint = "AB:".repeat(31) + "AB";
        let text = format!(
            r#"{{"printers":{{"a1-yecla":{{"host":"printer.invalid","serial":"TESTSERIAL001","access_code":"test-only-code","fingerprint":"{fingerprint}"}},
                "p1s":{{"host":"192.0.2.1:8883","serial":"TESTSERIAL002","access_code":"other-test-code"}}}}}}"#
        );
        let book = AccessBook::from_bytes(text.as_bytes()).unwrap();
        assert_eq!(book.count(), 2);
        assert!(book.has("a1-yecla") && book.has("p1s") && !book.has("nope"));
        let a = book.get("a1-yecla").unwrap();
        assert_eq!(a.host(), "printer.invalid");
        assert_eq!(a.serial(), "TESTSERIAL001");
        assert_eq!(a.access_code(), "test-only-code");
        assert_eq!(a.fingerprint().map(str::len), Some(64));
        assert_eq!(book.get("p1s").unwrap().fingerprint(), None);
        // nothing of it is in what a type shows of itself
        let shown = format!("{book:?} {a:?} {:?}", book.get("p1s").unwrap());
        for secret in [
            "printer.invalid",
            "TESTSERIAL",
            "test-only-code",
            "other-test-code",
            "192.0.2.1",
        ] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
        assert!(shown.contains("printers: 2"));
    }

    #[test]
    fn a_file_of_private_data_that_does_not_fit_is_refused_without_saying_what_was_in_it() {
        let ok =
            r#"{"host":"printer.invalid","serial":"TESTSERIAL001","access_code":"test-only-code"}"#;
        let with = |entry: &str| format!(r#"{{"printers":{{"a1":{entry}}}}}"#);
        assert!(AccessBook::from_bytes(with(ok).as_bytes()).is_ok());
        for bad in [
            r#"{"host":"","serial":"TESTSERIAL001","access_code":"x"}"#,
            r#"{"host":"has space","serial":"TESTSERIAL001","access_code":"x"}"#,
            r#"{"host":"h","serial":"short","access_code":"x"}"#,
            r#"{"host":"h","serial":"TEST-SERIAL-001","access_code":"x"}"#,
            r#"{"host":"h","serial":"TESTSERIAL001","access_code":""}"#,
            r#"{"host":"h","serial":"TESTSERIAL001"}"#,
            r#"{"host":"h","serial":"TESTSERIAL001","access_code":"x","fingerprint":"zz"}"#,
            r#"{"host":"h","serial":"TESTSERIAL001","access_code":"x","fingerprint":5}"#,
            r#"{"host":5,"serial":"TESTSERIAL001","access_code":"x"}"#,
            r#"[1]"#,
        ] {
            let e = AccessBook::from_bytes(with(bad).as_bytes()).unwrap_err();
            assert_eq!(e, AccessError::BadEntry, "{bad}");
            assert!(!e.to_string().contains("TESTSERIAL"));
        }
        assert_eq!(
            AccessBook::from_bytes(br#"{"printers":{"Bad_Id":{}}}"#).unwrap_err(),
            AccessError::BadEntry
        );
        let shapes: [&[u8]; 5] = [b"not json", br#"{"printers":[]}"#, br#"{}"#, br#"[]"#, b""];
        for bad in shapes {
            assert_eq!(
                AccessBook::from_bytes(bad).unwrap_err(),
                AccessError::BadShape
            );
        }
        let many: Vec<String> = (0..65).map(|i| format!(r#""m{i}":{ok}"#)).collect();
        let text = format!(r#"{{"printers":{{{}}}}}"#, many.join(","));
        assert_eq!(
            AccessBook::from_bytes(text.as_bytes()).unwrap_err(),
            AccessError::BadShape
        );
    }

    #[test]
    fn the_file_of_private_data_has_a_size_limit_and_a_missing_one_is_unreadable() {
        let dir = std::env::temp_dir().join(format!("eh3d-bambu-access-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = dir.join("big.json");
        std::fs::write(&big, " ".repeat(ACCESS_FILE_MAX as usize + 1)).unwrap();
        assert_eq!(AccessBook::load(&big).unwrap_err(), AccessError::TooLarge);
        assert_eq!(
            AccessBook::load(&dir.join("none.json")).unwrap_err(),
            AccessError::Unreadable
        );
        assert_eq!(AccessBook::load(&dir).unwrap_err(), AccessError::Unreadable);
        let good = dir.join("good.json");
        std::fs::write(
            &good,
            r#"{"printers":{"a1":{"host":"h","serial":"TESTSERIAL001","access_code":"x"}}}"#,
        )
        .unwrap();
        assert!(AccessBook::load(&good).unwrap().has("a1"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
