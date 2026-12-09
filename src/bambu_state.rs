// =============================================================================
// EH3D-SERVER - src/bambu_state.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The state of a Bambu Lab printer as the local report of its MQTT link tells it, **read only** and pure. A printer in LAN mode publishes JSON messages on
//! `device/<serial>/report`: the first one (the answer to a request for the whole state) carries everything and the following ones carry only what changed, so the state is built
//! by applying the messages one after the other. Where the messages come from is `src/bambu_source.rs`; what a client sees is the document of [`BambuState::to_json`]
//! (`eh3d.bambu.state/1`).
//!
//! The shape of the `print` object of those messages is taken from the public description of the local protocol (the names of the fields and what each means): `gcode_state`,
//! `nozzle_temper`, `nozzle_target_temper`, `bed_temper`, `bed_target_temper`, `chamber_temper`, `mc_percent`, `mc_remaining_time` (minutes), `layer_num`, `total_layer_num`,
//! `subtask_name`, `spd_lvl`, the fan steps (`cooling_fan_speed`, `big_fan1_speed`, `big_fan2_speed`, 0 to 15), `wifi_signal` (like `-45dBm`), `lights_report`, `print_error`,
//! `hms` (pairs `attr` and `code`) and the `ams` object (units, trays and `tray_now`). Several numbers come as text and are accepted both ways.
//!
//! The other end may be damaged or hostile, so the reader is held to hard limits (the size of a message, the number of values, the depth, the length of a text, the units, trays
//! and errors it keeps), never panics, gives every failure a stable code, ignores the fields it does not know (and counts them) and drops a value that is out of range or of the
//! wrong kind (and says which one) instead of cutting it down. A message that cannot be read changes nothing. Nothing here has read a message of a real printer: the tests use
//! messages written by hand.

use serde_json::{json, Value};

/// The name and version of the document a client reads.
pub const STATE_SCHEMA: &str = "eh3d.bambu.state/1";

/// What a printer is doing, in the words of the document (the same words as the status of the printers list).
pub const STATE_WORDS: &[&str] = &[
    "unknown",
    "idle",
    "preparing",
    "printing",
    "paused",
    "finished",
    "failed",
];

/// The largest message any setting may allow, in bytes: a setting can lower the limit, never raise it past this.
pub const HARD_MAX_MESSAGE_BYTES: usize = 1 << 20;

/// The lowest and the highest temperature a heater may report, in degrees; a figure outside is a damaged message, not a reading.
const TEMP_MIN: f64 = -50.0;
const TEMP_MAX: f64 = 700.0;
/// The longest remaining time, in minutes (a year).
const REMAINING_MAX_MIN: f64 = 525_600.0;
/// The most layers a print may say.
const LAYERS_MAX: f64 = 1_000_000.0;
/// The longest text of a number written as text (`"22.3"`, `"-45dBm"`).
const NUMBER_TEXT_MAX: usize = 32;

/// The hard limits of the reader of one message. Each default is conservative: a report of a printer with four AMS units is a few kilobytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReportLimits {
    /// The largest message, in bytes.
    pub max_message_bytes: usize,
    /// The most JSON values (numbers, texts, arrays, objects) in a message.
    pub max_values: usize,
    /// The deepest nesting.
    pub max_depth: usize,
    /// The longest text that is kept, in bytes.
    pub max_text_bytes: usize,
    /// The most AMS units that are kept.
    pub max_ams_units: usize,
    /// The most trays of one unit.
    pub max_trays: usize,
    /// The most errors of the HMS list that are accepted in one message.
    pub max_hms: usize,
    /// The most lights that are accepted in one message.
    pub max_lights: usize,
}

impl Default for ReportLimits {
    fn default() -> ReportLimits {
        ReportLimits {
            max_message_bytes: 256 << 10,
            max_values: 4096,
            max_depth: 12,
            max_text_bytes: 128,
            max_ams_units: 8,
            max_trays: 4,
            max_hms: 32,
            max_lights: 8,
        }
    }
}

impl ReportLimits {
    /// The same limits with another size of message, held between 1 byte and [`HARD_MAX_MESSAGE_BYTES`]: a setting can tighten the size, it cannot open it.
    pub fn with_message_bytes(self, bytes: usize) -> ReportLimits {
        ReportLimits {
            max_message_bytes: bytes.clamp(1, HARD_MAX_MESSAGE_BYTES),
            ..self
        }
    }
}

/// Why a message or a capture was not read. The words are stable: they are shown, counted and tested, and never translated; nothing a printer sent is part of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportError {
    /// The message is longer than the limit.
    TooLarge { bytes: usize, max: usize },
    /// The message is not valid UTF-8 text.
    NotText,
    /// The message is not JSON.
    NotJson,
    /// The message is JSON but not an object.
    NotAnObject,
    /// The message nests deeper than the limit.
    TooDeep { max: usize },
    /// The message has more values than the limit.
    TooManyValues { max: usize },
    /// The `print` member is there and is not an object.
    BadPrint,
    /// A capture holds more messages than the limit.
    TooManyMessages { max: usize },
    /// A capture holds no message.
    EmptyCapture,
}

impl ReportError {
    /// The stable word of the failure.
    pub fn word(&self) -> &'static str {
        match self {
            ReportError::TooLarge { .. } => "bambu-report-too-large",
            ReportError::NotText => "bambu-report-not-text",
            ReportError::NotJson => "bambu-report-not-json",
            ReportError::NotAnObject => "bambu-report-not-object",
            ReportError::TooDeep { .. } => "bambu-report-too-deep",
            ReportError::TooManyValues { .. } => "bambu-report-too-many-values",
            ReportError::BadPrint => "bambu-report-bad-print",
            ReportError::TooManyMessages { .. } => "bambu-capture-too-many-messages",
            ReportError::EmptyCapture => "bambu-capture-empty",
        }
    }
}

impl std::fmt::Display for ReportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let word = self.word();
        match self {
            ReportError::TooLarge { bytes, max } => {
                write!(f, "{word}: the message is {bytes} bytes, more than {max}")
            }
            ReportError::TooDeep { max } => {
                write!(f, "{word}: the message nests deeper than {max} levels")
            }
            ReportError::TooManyValues { max } => {
                write!(f, "{word}: the message has more than {max} values")
            }
            ReportError::TooManyMessages { max } => {
                write!(f, "{word}: the capture has more than {max} messages")
            }
            _ => write!(f, "{word}"),
        }
    }
}

impl std::error::Error for ReportError {}

/// What kind of message was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    /// A report with a `print` object: the state was updated with it.
    Status,
    /// Another message of the printer (a reply, the versions, the system): nothing was updated.
    Other,
}

/// What applying one message did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub kind: MessageKind,
    /// The fields that were read into the state.
    pub applied: usize,
    /// The fields that are not part of the model (they are ignored, never an error).
    pub ignored: usize,
    /// The names of the fields that were dropped for being out of range or of the wrong kind (the first 16).
    pub rejected: Vec<String>,
    /// How many fields were dropped.
    pub rejected_count: usize,
}

impl ApplyOutcome {
    fn new(kind: MessageKind) -> ApplyOutcome {
        ApplyOutcome {
            kind,
            applied: 0,
            ignored: 0,
            rejected: Vec::new(),
            rejected_count: 0,
        }
    }

    fn reject(&mut self, name: &str) {
        self.rejected_count += 1;
        if self.rejected.len() < 16 {
            self.rejected.push(clean(name, 48));
        }
    }
}

/// The temperatures of one heater, each one known only after the printer said it.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Heater {
    pub actual: Option<f64>,
    pub target: Option<f64>,
}

/// What a light of the printer is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightMode {
    On,
    Off,
    Flashing,
    /// A mode this server does not know.
    Other,
}

impl LightMode {
    /// The word of the mode.
    pub fn word(self) -> &'static str {
        match self {
            LightMode::On => "on",
            LightMode::Off => "off",
            LightMode::Flashing => "flashing",
            LightMode::Other => "other",
        }
    }
}

/// A light of the printer (`chamber_light`, `work_light`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Light {
    pub node: String,
    pub mode: LightMode,
}

/// The tray of the AMS that is feeding the nozzle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveTray {
    /// None is loaded.
    None,
    /// The spool outside the AMS.
    External,
    /// A tray of a unit.
    Slot { unit: u8, slot: u8 },
}

/// One tray of an AMS unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tray {
    pub id: u8,
    /// The material the tray says (`PLA`, `PETG`...), if it says one.
    pub material: Option<String>,
    /// The colour as `RRGGBB` or `RRGGBBAA`, upper case.
    pub color: Option<String>,
    /// What is left of the spool, 0 to 100; `None` when the printer does not know (it says -1).
    pub remain_pct: Option<u8>,
    pub brand: Option<String>,
}

/// One AMS unit.
#[derive(Debug, Clone, PartialEq)]
pub struct AmsUnit {
    pub id: u8,
    /// The humidity level the unit shows, 1 (wet) to 5 (dry).
    pub humidity_level: Option<u8>,
    /// The humidity in percent, when the unit says it.
    pub humidity_pct: Option<f64>,
    pub temp_c: Option<f64>,
    pub trays: Vec<Tray>,
}

/// An entry of the list of errors of the printer (HMS): the two numbers it publishes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hms {
    pub attr: u32,
    pub code: u32,
}

impl Hms {
    /// The code as the printer shows it, `HMS_AAAA_BBBB_CCCC_DDDD`, upper case.
    pub fn code_text(&self) -> String {
        format!(
            "HMS_{:04X}_{:04X}_{:04X}_{:04X}",
            self.attr >> 16,
            self.attr & 0xFFFF,
            self.code >> 16,
            self.code & 0xFFFF
        )
    }

    /// The severity, from the high half of the code (1 and 2 are errors, 4 information, anything else a warning).
    pub fn severity(&self) -> &'static str {
        match self.code >> 16 {
            1 | 2 => "error",
            4 => "info",
            _ => "warning",
        }
    }
}

/// The word of a `gcode_state` of the printer in the words of the document; what is not known is `unknown`.
pub fn state_word(raw: &str) -> &'static str {
    match raw {
        "IDLE" => "idle",
        "PREPARE" | "SLICING" => "preparing",
        "RUNNING" => "printing",
        "PAUSE" => "paused",
        "FINISH" => "finished",
        "FAILED" => "failed",
        _ => "unknown",
    }
}

/// The state of one Bambu printer, built from the messages of its report. A field that no message has said is `None` (or empty), so a screen can tell «unknown» from «zero».
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BambuState {
    /// What the printer said in `gcode_state`, as it said it (upper case).
    pub raw_state: Option<String>,
    /// That state in the words of the document (one of [`STATE_WORDS`]).
    pub state: Option<&'static str>,
    pub nozzle: Heater,
    pub bed: Heater,
    pub chamber: Heater,
    /// The diameter of the nozzle in millimetres.
    pub nozzle_diameter_mm: Option<f64>,
    /// The name of the job that is under way or was the last.
    pub file: Option<String>,
    pub progress_pct: Option<f64>,
    pub layer: Option<u32>,
    pub total_layers: Option<u32>,
    pub remaining_s: Option<u64>,
    /// 1 silent, 2 standard, 3 sport, 4 ludicrous.
    pub speed_level: Option<u8>,
    pub part_fan_pct: Option<u8>,
    pub aux_fan_pct: Option<u8>,
    pub chamber_fan_pct: Option<u8>,
    /// The strength of the wifi in dBm (negative).
    pub wifi_dbm: Option<i32>,
    pub lights: Vec<Light>,
    pub ams: Vec<AmsUnit>,
    pub active_tray: Option<ActiveTray>,
    /// The code of the error of the print; 0 is none.
    pub print_error: Option<u32>,
    pub hms: Vec<Hms>,
    /// How many reports were applied.
    pub reports: u64,
}

/// What happened to one field of a message.
enum Field {
    Applied,
    Ignored,
    Rejected,
}

/// The text without control characters nor characters that turn the reading order around, cut to `max` bytes at a character boundary.
fn clean(s: &str, max: usize) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_control()
            || matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
}

/// A number that comes as a number or as text (`"22.3"`, `"-45dBm"`); never one that is not finite.
fn num(v: &Value) -> Option<f64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|x| x.is_finite()),
        Value::String(s) if s.len() <= NUMBER_TEXT_MAX => {
            let t = s.trim();
            let t = t.strip_suffix("dBm").unwrap_or(t).trim();
            t.parse::<f64>().ok().filter(|x| x.is_finite())
        }
        _ => None,
    }
}

fn ranged(v: &Value, lo: f64, hi: f64) -> Option<f64> {
    num(v).filter(|n| (lo..=hi).contains(n))
}

/// A whole number in a range.
fn whole(v: &Value, lo: f64, hi: f64) -> Option<u64> {
    ranged(v, lo.max(0.0), hi)
        .filter(|n| n.fract() == 0.0)
        .map(|n| n as u64)
}

/// A text that is not longer than the limit, without control characters.
fn text(v: &Value, max: usize) -> Option<String> {
    let s = v.as_str()?;
    if s.len() > max {
        return None;
    }
    Some(clean(s, max))
}

fn set_ranged(slot: &mut Option<f64>, v: &Value, lo: f64, hi: f64) -> bool {
    match ranged(v, lo, hi) {
        Some(n) => {
            *slot = Some(n);
            true
        }
        None => false,
    }
}

/// A fan step of the printer (0 to 15) as a percentage.
fn fan_pct(v: &Value) -> Option<u8> {
    let step = ranged(v, 0.0, 15.0)?.round();
    Some(((step * 100.0) / 15.0).round() as u8)
}

fn set_fan(slot: &mut Option<u8>, v: &Value) -> bool {
    match fan_pct(v) {
        Some(p) => {
            *slot = Some(p);
            true
        }
        None => false,
    }
}

/// A colour as 6 or 8 hexadecimal digits, upper case.
fn colour(v: &Value) -> Option<String> {
    let s = v.as_str()?;
    if (s.len() == 6 || s.len() == 8) && s.bytes().all(|b| b.is_ascii_hexdigit()) {
        Some(s.to_ascii_uppercase())
    } else {
        None
    }
}

/// Counts the values and the depth of a message; it stops at the first limit that is passed.
fn measure(
    v: &Value,
    depth: usize,
    values: &mut usize,
    limits: &ReportLimits,
) -> Result<(), ReportError> {
    *values += 1;
    if *values > limits.max_values {
        return Err(ReportError::TooManyValues {
            max: limits.max_values,
        });
    }
    if depth > limits.max_depth {
        return Err(ReportError::TooDeep {
            max: limits.max_depth,
        });
    }
    match v {
        Value::Array(items) => {
            for item in items {
                measure(item, depth + 1, values, limits)?;
            }
        }
        Value::Object(members) => {
            for item in members.values() {
                measure(item, depth + 1, values, limits)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Reads a message into a JSON value, held to the limits. Nothing is kept of a message that fails. The size is looked at before anything is parsed.
pub fn read_message(bytes: &[u8], limits: &ReportLimits) -> Result<Value, ReportError> {
    let max = limits.max_message_bytes.min(HARD_MAX_MESSAGE_BYTES);
    if bytes.len() > max {
        return Err(ReportError::TooLarge {
            bytes: bytes.len(),
            max,
        });
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ReportError::NotText)?;
    let value: Value = serde_json::from_str(text).map_err(|_| ReportError::NotJson)?;
    if !value.is_object() {
        return Err(ReportError::NotAnObject);
    }
    let mut values = 0;
    measure(&value, 0, &mut values, limits)?;
    Ok(value)
}

impl BambuState {
    /// A state that knows nothing yet.
    pub fn new() -> BambuState {
        BambuState::default()
    }

    /// Reads one message (the bytes of an MQTT payload) and applies it. A message that cannot be read is an error and changes nothing; the fields of a readable message that
    /// are out of range are dropped one by one and named in the outcome.
    pub fn apply_bytes(
        &mut self,
        bytes: &[u8],
        limits: &ReportLimits,
    ) -> Result<ApplyOutcome, ReportError> {
        let value = read_message(bytes, limits)?;
        self.apply_value(&value, limits)
    }

    /// The same for a message that is text already.
    pub fn apply_text(
        &mut self,
        text: &str,
        limits: &ReportLimits,
    ) -> Result<ApplyOutcome, ReportError> {
        self.apply_bytes(text.as_bytes(), limits)
    }

    /// Applies a message that was read and measured by [`read_message`].
    pub fn apply_value(
        &mut self,
        message: &Value,
        limits: &ReportLimits,
    ) -> Result<ApplyOutcome, ReportError> {
        if !message.is_object() {
            return Err(ReportError::NotAnObject);
        }
        let Some(print) = message.get("print") else {
            return Ok(ApplyOutcome::new(MessageKind::Other));
        };
        let Some(members) = print.as_object() else {
            return Err(ReportError::BadPrint);
        };
        let mut out = ApplyOutcome::new(MessageKind::Status);
        for (key, val) in members {
            match self.apply_field(key, val, limits) {
                Field::Applied => out.applied += 1,
                Field::Ignored => out.ignored += 1,
                Field::Rejected => out.reject(key),
            }
        }
        self.reports += 1;
        Ok(out)
    }

    fn apply_field(&mut self, key: &str, v: &Value, limits: &ReportLimits) -> Field {
        let ok = match key {
            "gcode_state" => match text(v, 32) {
                Some(raw) if !raw.is_empty() => {
                    let raw = raw.to_ascii_uppercase();
                    self.state = Some(state_word(&raw));
                    self.raw_state = Some(raw);
                    true
                }
                _ => false,
            },
            "nozzle_temper" => set_ranged(&mut self.nozzle.actual, v, TEMP_MIN, TEMP_MAX),
            "nozzle_target_temper" => set_ranged(&mut self.nozzle.target, v, 0.0, TEMP_MAX),
            "bed_temper" => set_ranged(&mut self.bed.actual, v, TEMP_MIN, TEMP_MAX),
            "bed_target_temper" => set_ranged(&mut self.bed.target, v, 0.0, TEMP_MAX),
            "chamber_temper" => set_ranged(&mut self.chamber.actual, v, TEMP_MIN, TEMP_MAX),
            "nozzle_diameter" => set_ranged(&mut self.nozzle_diameter_mm, v, 0.1, 2.0),
            "subtask_name" => match text(v, limits.max_text_bytes) {
                Some(name) => {
                    self.file = if name.is_empty() { None } else { Some(name) };
                    true
                }
                None => false,
            },
            "mc_percent" => set_ranged(&mut self.progress_pct, v, 0.0, 100.0),
            "layer_num" => match whole(v, 0.0, LAYERS_MAX) {
                Some(n) => {
                    self.layer = Some(n as u32);
                    true
                }
                None => false,
            },
            "total_layer_num" => match whole(v, 0.0, LAYERS_MAX) {
                Some(n) => {
                    self.total_layers = Some(n as u32);
                    true
                }
                None => false,
            },
            "mc_remaining_time" => match ranged(v, 0.0, REMAINING_MAX_MIN) {
                Some(minutes) => {
                    self.remaining_s = Some((minutes * 60.0).round() as u64);
                    true
                }
                None => false,
            },
            "spd_lvl" => match whole(v, 1.0, 4.0) {
                Some(n) => {
                    self.speed_level = Some(n as u8);
                    true
                }
                None => false,
            },
            "cooling_fan_speed" => set_fan(&mut self.part_fan_pct, v),
            "big_fan1_speed" => set_fan(&mut self.aux_fan_pct, v),
            "big_fan2_speed" => set_fan(&mut self.chamber_fan_pct, v),
            "wifi_signal" => match ranged(v, -127.0, 0.0) {
                Some(n) => {
                    self.wifi_dbm = Some(n.round() as i32);
                    true
                }
                None => false,
            },
            "print_error" => match whole(v, 0.0, f64::from(u32::MAX)) {
                Some(n) => {
                    self.print_error = Some(n as u32);
                    true
                }
                None => false,
            },
            "lights_report" => self.set_lights(v, limits),
            "hms" => self.set_hms(v, limits),
            "ams" => self.set_ams(v, limits),
            _ => return Field::Ignored,
        };
        if ok {
            Field::Applied
        } else {
            Field::Rejected
        }
    }

    fn set_lights(&mut self, v: &Value, limits: &ReportLimits) -> bool {
        let Some(items) = v.as_array() else {
            return false;
        };
        if items.len() > limits.max_lights {
            return false;
        }
        let mut lights = Vec::new();
        for item in items {
            let node = item.get("node").and_then(|n| text(n, 32));
            let mode = item.get("mode").and_then(|m| text(m, 16));
            let (Some(node), Some(mode)) = (node, mode) else {
                return false;
            };
            let mode = match mode.to_ascii_lowercase().as_str() {
                "on" => LightMode::On,
                "off" => LightMode::Off,
                "flashing" => LightMode::Flashing,
                _ => LightMode::Other,
            };
            lights.push(Light { node, mode });
        }
        self.lights = lights;
        true
    }

    fn set_hms(&mut self, v: &Value, limits: &ReportLimits) -> bool {
        let Some(items) = v.as_array() else {
            return false;
        };
        if items.len() > limits.max_hms {
            return false;
        }
        let mut list = Vec::new();
        let mut whole_list = true;
        for item in items {
            let attr = item
                .get("attr")
                .and_then(|a| whole(a, 0.0, f64::from(u32::MAX)));
            let code = item
                .get("code")
                .and_then(|c| whole(c, 0.0, f64::from(u32::MAX)));
            match (attr, code) {
                (Some(attr), Some(code)) => list.push(Hms {
                    attr: attr as u32,
                    code: code as u32,
                }),
                _ => whole_list = false,
            }
        }
        // the entries that can be read are kept even when one of them cannot
        self.hms = list;
        whole_list
    }

    fn set_ams(&mut self, v: &Value, limits: &ReportLimits) -> bool {
        if !v.is_object() {
            return false;
        }
        let mut ok = true;
        if let Some(units) = v.get("ams") {
            match units.as_array() {
                Some(items) => {
                    for item in items {
                        if !self.set_unit(item, limits) {
                            ok = false;
                        }
                    }
                }
                None => ok = false,
            }
        }
        if let Some(now) = v.get("tray_now") {
            match whole(now, 0.0, 255.0) {
                Some(255) => self.active_tray = Some(ActiveTray::None),
                Some(254) => self.active_tray = Some(ActiveTray::External),
                Some(n) if n < 16 => {
                    self.active_tray = Some(ActiveTray::Slot {
                        unit: (n / 4) as u8,
                        slot: (n % 4) as u8,
                    });
                }
                _ => ok = false,
            }
        }
        ok
    }

    fn set_unit(&mut self, item: &Value, limits: &ReportLimits) -> bool {
        let Some(id) = item.get("id").and_then(|i| whole(i, 0.0, 255.0)) else {
            return false;
        };
        let id = id as u8;
        let at = match self.ams.iter().position(|u| u.id == id) {
            Some(at) => at,
            None => {
                if self.ams.len() >= limits.max_ams_units {
                    return false;
                }
                self.ams.push(AmsUnit {
                    id,
                    humidity_level: None,
                    humidity_pct: None,
                    temp_c: None,
                    trays: Vec::new(),
                });
                self.ams.len() - 1
            }
        };
        let mut ok = true;
        let unit = &mut self.ams[at];
        if let Some(h) = item.get("humidity") {
            match whole(h, 1.0, 5.0) {
                Some(n) => unit.humidity_level = Some(n as u8),
                None => ok = false,
            }
        }
        if let Some(h) = item.get("humidity_raw") {
            if !set_ranged(&mut unit.humidity_pct, h, 0.0, 100.0) {
                ok = false;
            }
        }
        if let Some(t) = item.get("temp") {
            if !set_ranged(&mut unit.temp_c, t, TEMP_MIN, TEMP_MAX) {
                ok = false;
            }
        }
        if let Some(trays) = item.get("tray") {
            match trays.as_array() {
                Some(list) => {
                    for tray in list {
                        if !set_tray(unit, tray, limits) {
                            ok = false;
                        }
                    }
                }
                None => ok = false,
            }
        }
        ok
    }

    /// The word of the state: `unknown` until a report says it.
    pub fn state_word(&self) -> &'static str {
        self.state.unwrap_or("unknown")
    }

    /// The alerts: the error of the print, when there is one, and the entries of the HMS list, each with its code, its severity and where it comes from.
    pub fn alerts(&self) -> Vec<Value> {
        let mut out = Vec::new();
        if let Some(error) = self.print_error.filter(|c| *c > 0) {
            out.push(json!({
                "source": "print",
                "severity": "error",
                "code": format!("{:04X}_{:04X}", error >> 16, error & 0xFFFF),
                "message": "",
            }));
        }
        for h in &self.hms {
            out.push(json!({
                "source": "hms",
                "severity": h.severity(),
                "code": h.code_text(),
                "message": "",
            }));
        }
        out
    }

    /// The document a client reads (`eh3d.bambu.state/1`): what the printer is doing, its heaters, the job, the fans, the lights, the AMS and the alerts. What the printer did
    /// not say is `null`, never zero. Nothing in it can be used to reach the printer.
    pub fn to_json(&self) -> Value {
        let state = self.state_word();
        let mut temperatures = Vec::new();
        for (name, heater) in [
            ("nozzle", &self.nozzle),
            ("bed", &self.bed),
            ("chamber", &self.chamber),
        ] {
            if heater.actual.is_some() || heater.target.is_some() {
                temperatures.push(json!({
                    "name": name,
                    "current_c": heater.actual,
                    "target_c": heater.target,
                }));
            }
        }
        // the numbers of a print are those of the job in hand: a printer that is idle has none
        let has_job = !matches!(state, "idle" | "unknown") || self.file.is_some();
        let job = if has_job {
            json!({
                "name": self.file,
                "progress_pct": self.progress_pct,
                "layer": self.layer,
                "layers": self.total_layers,
                "remaining_s": self.remaining_s,
            })
        } else {
            Value::Null
        };
        let lights: Vec<Value> = self
            .lights
            .iter()
            .map(|l| json!({"node": l.node, "mode": l.mode.word()}))
            .collect();
        let units: Vec<Value> = self
            .ams
            .iter()
            .map(|u| {
                let trays: Vec<Value> = u
                    .trays
                    .iter()
                    .map(|t| {
                        json!({
                            "id": t.id,
                            "material": t.material,
                            "brand": t.brand,
                            "color": t.color,
                            "remain_pct": t.remain_pct,
                        })
                    })
                    .collect();
                json!({
                    "id": u.id,
                    "humidity_level": u.humidity_level,
                    "humidity_pct": u.humidity_pct,
                    "temp_c": u.temp_c,
                    "trays": trays,
                })
            })
            .collect();
        let active = match self.active_tray {
            None => Value::Null,
            Some(ActiveTray::None) => json!({"kind": "none"}),
            Some(ActiveTray::External) => json!({"kind": "external"}),
            Some(ActiveTray::Slot { unit, slot }) => {
                json!({"kind": "slot", "unit": unit, "slot": slot})
            }
        };
        json!({
            "schema": STATE_SCHEMA,
            "state": state,
            "raw_state": self.raw_state,
            "temperatures": temperatures,
            "job": job,
            "nozzle_diameter_mm": self.nozzle_diameter_mm,
            "speed_level": self.speed_level,
            "fans": {
                "part_pct": self.part_fan_pct,
                "aux_pct": self.aux_fan_pct,
                "chamber_pct": self.chamber_fan_pct,
            },
            "wifi_dbm": self.wifi_dbm,
            "lights": lights,
            "ams": {"units": units, "active_tray": active},
            "alerts": self.alerts(),
            "reports": self.reports,
        })
    }
}

fn set_tray(unit: &mut AmsUnit, tray: &Value, limits: &ReportLimits) -> bool {
    let max_id = (limits.max_trays.max(1) - 1) as f64;
    let Some(id) = tray.get("id").and_then(|i| whole(i, 0.0, max_id)) else {
        return false;
    };
    let id = id as u8;
    let at = match unit.trays.iter().position(|t| t.id == id) {
        Some(at) => at,
        None => {
            unit.trays.push(Tray {
                id,
                material: None,
                color: None,
                remain_pct: None,
                brand: None,
            });
            unit.trays.len() - 1
        }
    };
    let mut ok = true;
    let t = &mut unit.trays[at];
    if let Some(m) = tray.get("tray_type") {
        match text(m, 32) {
            Some(s) => t.material = if s.is_empty() { None } else { Some(s) },
            None => ok = false,
        }
    }
    if let Some(b) = tray.get("tray_sub_brands") {
        match text(b, 48) {
            Some(s) => t.brand = if s.is_empty() { None } else { Some(s) },
            None => ok = false,
        }
    }
    if let Some(c) = tray.get("tray_color") {
        match colour(c) {
            Some(s) => t.color = Some(s),
            None => ok = false,
        }
    }
    if let Some(r) = tray.get("remain") {
        match ranged(r, -1.0, 100.0).filter(|n| n.fract() == 0.0) {
            Some(n) if n < 0.0 => t.remain_pct = None,
            Some(n) => t.remain_pct = Some(n as u8),
            None => ok = false,
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A complete report as the printer sends it after the request for the whole state, written by hand.
    const FULL: &str = r#"{"print":{"command":"push_status","msg":0,"sequence_id":"2014",
        "gcode_state":"RUNNING","subtask_name":"cube_20mm","mc_percent":42,"mc_remaining_time":37,
        "layer_num":120,"total_layer_num":300,"nozzle_temper":219.8,"nozzle_target_temper":220,
        "bed_temper":59.9,"bed_target_temper":60,"chamber_temper":31,"nozzle_diameter":"0.4",
        "spd_lvl":2,"cooling_fan_speed":"15","big_fan1_speed":"7","big_fan2_speed":"0",
        "wifi_signal":"-52dBm","print_error":0,
        "lights_report":[{"node":"chamber_light","mode":"on"},{"node":"work_light","mode":"flashing"}],
        "hms":[{"attr":201327360,"code":196609}],
        "ams":{"ams":[{"id":"0","humidity":"4","temp":"24.5","tray":[
            {"id":"0","tray_type":"PLA","tray_color":"ff8800ff","remain":80,"tray_sub_brands":"PLA Basic"},
            {"id":"1","tray_type":"PETG","tray_color":"00FF00","remain":-1},
            {"id":"2"},{"id":"3","tray_type":"","remain":0}]}],"tray_now":"1"},
        "some_new_field":{"deep":[1,2,3]},"another":true}}"#;

    fn limits() -> ReportLimits {
        ReportLimits::default()
    }

    fn apply(state: &mut BambuState, text: &str) -> ApplyOutcome {
        state.apply_text(text, &limits()).unwrap()
    }

    #[test]
    fn a_complete_report_fills_the_whole_state() {
        let mut s = BambuState::new();
        let out = apply(&mut s, FULL);
        assert_eq!(out.kind, MessageKind::Status);
        assert_eq!(out.rejected_count, 0, "{:?}", out.rejected);
        // command, msg, sequence_id, some_new_field and another are not part of the model
        assert_eq!(out.ignored, 5);
        assert_eq!(s.state, Some("printing"));
        assert_eq!(s.raw_state.as_deref(), Some("RUNNING"));
        assert_eq!(s.file.as_deref(), Some("cube_20mm"));
        assert_eq!(s.progress_pct, Some(42.0));
        assert_eq!(s.remaining_s, Some(37 * 60));
        assert_eq!((s.layer, s.total_layers), (Some(120), Some(300)));
        assert_eq!(s.nozzle.actual, Some(219.8));
        assert_eq!(s.nozzle.target, Some(220.0));
        assert_eq!(s.bed.target, Some(60.0));
        assert_eq!(s.chamber.actual, Some(31.0));
        assert_eq!(s.nozzle_diameter_mm, Some(0.4));
        assert_eq!(s.speed_level, Some(2));
        assert_eq!(s.part_fan_pct, Some(100));
        assert_eq!(s.aux_fan_pct, Some(47));
        assert_eq!(s.chamber_fan_pct, Some(0));
        assert_eq!(s.wifi_dbm, Some(-52));
        assert_eq!(s.lights.len(), 2);
        assert_eq!(s.lights[1].mode, LightMode::Flashing);
        assert_eq!(s.hms.len(), 1);
        assert_eq!(s.hms[0].code_text(), "HMS_0C00_0300_0003_0001");
        assert_eq!(s.ams.len(), 1);
        assert_eq!(s.ams[0].humidity_level, Some(4));
        assert_eq!(s.ams[0].temp_c, Some(24.5));
        assert_eq!(s.ams[0].trays.len(), 4);
        assert_eq!(s.ams[0].trays[0].color.as_deref(), Some("FF8800FF"));
        assert_eq!(s.ams[0].trays[0].remain_pct, Some(80));
        assert_eq!(s.ams[0].trays[1].remain_pct, None);
        assert_eq!(s.ams[0].trays[3].material, None);
        assert_eq!(s.active_tray, Some(ActiveTray::Slot { unit: 0, slot: 1 }));
        assert_eq!(s.reports, 1);
    }

    #[test]
    fn a_partial_report_changes_only_what_it_says() {
        let mut s = BambuState::new();
        apply(&mut s, FULL);
        let out = apply(
            &mut s,
            r#"{"print":{"mc_percent":43,"layer_num":125,"nozzle_temper":220.1}}"#,
        );
        assert_eq!((out.applied, out.ignored, out.rejected_count), (3, 0, 0));
        assert_eq!(s.progress_pct, Some(43.0));
        assert_eq!(s.layer, Some(125));
        assert_eq!(s.nozzle.actual, Some(220.1));
        // what it did not say is as it was
        assert_eq!(s.file.as_deref(), Some("cube_20mm"));
        assert_eq!(s.total_layers, Some(300));
        assert_eq!(s.bed.target, Some(60.0));
        assert_eq!(s.reports, 2);
    }

    #[test]
    fn a_state_that_knows_nothing_says_unknown_and_not_zero() {
        let s = BambuState::new();
        let doc = s.to_json();
        assert_eq!(doc["schema"], STATE_SCHEMA);
        assert_eq!(doc["state"], "unknown");
        assert!(doc["raw_state"].is_null());
        assert!(doc["job"].is_null());
        assert!(doc["nozzle_diameter_mm"].is_null());
        assert!(doc["wifi_dbm"].is_null());
        assert_eq!(doc["temperatures"], json!([]));
        assert_eq!(doc["alerts"], json!([]));
        assert_eq!(doc["reports"], 0);
    }

    #[test]
    fn the_document_of_a_full_report_has_the_job_the_alerts_and_the_ams() {
        let mut s = BambuState::new();
        apply(&mut s, FULL);
        let doc = s.to_json();
        assert_eq!(doc["state"], "printing");
        assert_eq!(doc["job"]["name"], "cube_20mm");
        assert_eq!(doc["job"]["progress_pct"], 42.0);
        assert_eq!(doc["job"]["layers"], 300);
        assert_eq!(doc["job"]["remaining_s"], 2220);
        assert_eq!(doc["temperatures"][0]["name"], "nozzle");
        assert_eq!(doc["temperatures"][0]["target_c"], 220.0);
        assert_eq!(doc["temperatures"][2]["name"], "chamber");
        assert!(doc["temperatures"][2]["target_c"].is_null());
        assert_eq!(doc["alerts"][0]["source"], "hms");
        assert_eq!(doc["alerts"][0]["code"], "HMS_0C00_0300_0003_0001");
        assert_eq!(doc["alerts"][0]["severity"], "warning");
        assert_eq!(doc["ams"]["units"][0]["trays"][0]["material"], "PLA");
        assert_eq!(doc["ams"]["active_tray"]["kind"], "slot");
        assert_eq!(doc["ams"]["active_tray"]["slot"], 1);
        assert_eq!(doc["fans"]["part_pct"], 100);
        assert_eq!(doc["lights"][0]["mode"], "on");
    }

    #[test]
    fn an_idle_printer_has_no_job_numbers() {
        let mut s = BambuState::new();
        apply(
            &mut s,
            r#"{"print":{"gcode_state":"IDLE","nozzle_temper":25}}"#,
        );
        let doc = s.to_json();
        assert_eq!(doc["state"], "idle");
        assert!(doc["job"].is_null());
        assert_eq!(doc["temperatures"][0]["current_c"], 25.0);
    }

    #[test]
    fn the_states_of_the_printer_are_mapped_and_what_is_not_known_is_unknown() {
        for (raw, word) in [
            ("IDLE", "idle"),
            ("PREPARE", "preparing"),
            ("SLICING", "preparing"),
            ("RUNNING", "printing"),
            ("PAUSE", "paused"),
            ("FINISH", "finished"),
            ("FAILED", "failed"),
            ("SOMETHING_NEW", "unknown"),
        ] {
            assert_eq!(state_word(raw), word, "{raw}");
            assert!(STATE_WORDS.contains(&word));
        }
        let mut s = BambuState::new();
        apply(&mut s, r#"{"print":{"gcode_state":"running"}}"#);
        assert_eq!(s.raw_state.as_deref(), Some("RUNNING"));
        assert_eq!(s.state, Some("printing"));
    }

    #[test]
    fn values_out_of_range_or_of_the_wrong_kind_are_dropped_one_by_one_and_named() {
        let mut s = BambuState::new();
        apply(&mut s, r#"{"print":{"nozzle_temper":200,"mc_percent":50}}"#);
        let out = apply(
            &mut s,
            r#"{"print":{"nozzle_temper":9999,"bed_temper":"hot","mc_percent":101,"layer_num":-3,
                "total_layer_num":1.5,"spd_lvl":9,"wifi_signal":12,"nozzle_diameter":50,
                "cooling_fan_speed":16,"mc_remaining_time":-1,"gcode_state":"","subtask_name":7,
                "print_error":-1,"bed_target_temper":701,"chamber_temper":true}}"#,
        );
        assert_eq!(out.applied, 0);
        assert_eq!(out.rejected_count, 15);
        assert_eq!(out.rejected.len(), 15);
        assert!(out.rejected.contains(&"nozzle_temper".to_string()));
        // nothing that was known changed
        assert_eq!(s.nozzle.actual, Some(200.0));
        assert_eq!(s.progress_pct, Some(50.0));
        assert_eq!(s.bed.actual, None);
        assert_eq!(s.part_fan_pct, None);
        assert_eq!(s.state, None);
    }

    #[test]
    fn a_number_that_is_not_finite_or_is_a_long_text_is_not_a_number() {
        let mut s = BambuState::new();
        let out = apply(
            &mut s,
            r#"{"print":{"nozzle_temper":"NaN","bed_temper":"inf","chamber_temper":"1e999",
                "nozzle_target_temper":"22222222222222222222222222222222222.5"}}"#,
        );
        assert_eq!(out.applied, 0);
        assert_eq!(out.rejected_count, 4);
        assert_eq!(s.nozzle, Heater::default());
    }

    #[test]
    fn the_fan_steps_are_percentages() {
        let mut s = BambuState::new();
        apply(
            &mut s,
            r#"{"print":{"cooling_fan_speed":"0","big_fan1_speed":15,"big_fan2_speed":"8"}}"#,
        );
        assert_eq!(s.part_fan_pct, Some(0));
        assert_eq!(s.aux_fan_pct, Some(100));
        assert_eq!(s.chamber_fan_pct, Some(53));
    }

    #[test]
    fn a_message_that_is_not_a_report_changes_nothing() {
        let mut s = BambuState::new();
        let out = apply(&mut s, r#"{"info":{"command":"get_version","module":[]}}"#);
        assert_eq!(out.kind, MessageKind::Other);
        assert_eq!(s.reports, 0);
        assert_eq!(s, BambuState::new());
    }

    #[test]
    fn a_message_that_cannot_be_read_is_an_error_with_a_stable_word_and_changes_nothing() {
        let mut s = BambuState::new();
        apply(&mut s, FULL);
        let before = s.clone();
        let l = limits();
        for (bytes, word) in [
            (&b"not json at all"[..], "bambu-report-not-json"),
            (&b"[1,2,3]"[..], "bambu-report-not-object"),
            (&b"\"text\""[..], "bambu-report-not-object"),
            (&b"{\"print\": 5}"[..], "bambu-report-bad-print"),
            (&b"{\"print\": [1]}"[..], "bambu-report-bad-print"),
            (&[0xff, 0xfe, 0x7b][..], "bambu-report-not-text"),
            (&b""[..], "bambu-report-not-json"),
            (
                &b"{\"print\":{\"gcode_state\":\"RUN"[..],
                "bambu-report-not-json",
            ),
        ] {
            let e = s.apply_bytes(bytes, &l).unwrap_err();
            assert_eq!(e.word(), word, "{bytes:?}");
        }
        assert_eq!(s, before);
    }

    #[test]
    fn a_message_over_the_size_limit_is_refused_before_it_is_read() {
        let mut s = BambuState::new();
        let small = ReportLimits::default().with_message_bytes(64);
        let big = format!(r#"{{"print":{{"subtask_name":"{}"}}}}"#, "a".repeat(100));
        let e = s.apply_text(&big, &small).unwrap_err();
        assert_eq!(e.word(), "bambu-report-too-large");
        assert!(e.to_string().starts_with("bambu-report-too-large"));
        assert_eq!(s.reports, 0);
        // a size above the hard maximum is brought back to it
        let wide = ReportLimits::default().with_message_bytes(usize::MAX);
        assert_eq!(wide.max_message_bytes, HARD_MAX_MESSAGE_BYTES);
        let over = vec![b' '; HARD_MAX_MESSAGE_BYTES + 1];
        assert!(matches!(
            read_message(&over, &wide),
            Err(ReportError::TooLarge { .. })
        ));
        // and a size of zero is a size of one
        assert_eq!(
            ReportLimits::default()
                .with_message_bytes(0)
                .max_message_bytes,
            1
        );
    }

    #[test]
    fn a_message_nested_too_deep_or_with_too_many_values_is_refused() {
        let mut s = BambuState::new();
        let l = limits();
        let mut deep = String::from(r#"{"print":{"x":"#);
        for _ in 0..20 {
            deep.push('[');
        }
        for _ in 0..20 {
            deep.push(']');
        }
        deep.push_str("}}");
        let e = s.apply_text(&deep, &l).unwrap_err();
        assert_eq!(e.word(), "bambu-report-too-deep");
        // far deeper than the parser itself allows: still an error, never a panic
        let mut abyss = String::new();
        for _ in 0..5000 {
            abyss.push('[');
        }
        for _ in 0..5000 {
            abyss.push(']');
        }
        assert!(s.apply_text(&abyss, &l).is_err());
        let many = format!(r#"{{"print":{{"x":[{}]}}}}"#, "1,".repeat(5000) + "1");
        let e = s.apply_text(&many, &l).unwrap_err();
        assert_eq!(e.word(), "bambu-report-too-many-values");
        assert_eq!(s.reports, 0);
    }

    #[test]
    fn the_lists_are_held_to_their_limits() {
        let mut s = BambuState::new();
        let hms: Vec<String> = (0..40)
            .map(|i| format!(r#"{{"attr":{i},"code":65537}}"#))
            .collect();
        let out = apply(
            &mut s,
            &format!(r#"{{"print":{{"hms":[{}]}}}}"#, hms.join(",")),
        );
        assert_eq!(out.rejected, vec!["hms".to_string()]);
        assert!(s.hms.is_empty());
        let units: Vec<String> = (0..10)
            .map(|i| format!(r#"{{"id":"{i}","humidity":"3"}}"#))
            .collect();
        let out = apply(
            &mut s,
            &format!(r#"{{"print":{{"ams":{{"ams":[{}]}}}}}}"#, units.join(",")),
        );
        assert_eq!(out.rejected, vec!["ams".to_string()]);
        // the units that fit are kept
        assert_eq!(s.ams.len(), 8);
        let out = apply(
            &mut s,
            r#"{"print":{"ams":{"ams":[{"id":"0","tray":[{"id":"4","tray_type":"PLA"}]}]}}}"#,
        );
        assert_eq!(out.rejected, vec!["ams".to_string()]);
        assert!(s.ams[0].trays.is_empty());
        let lights: Vec<String> = (0..9)
            .map(|_| r#"{"node":"chamber_light","mode":"on"}"#.to_string())
            .collect();
        let out = apply(
            &mut s,
            &format!(r#"{{"print":{{"lights_report":[{}]}}}}"#, lights.join(",")),
        );
        assert_eq!(out.rejected, vec!["lights_report".to_string()]);
        assert!(s.lights.is_empty());
    }

    #[test]
    fn a_text_is_cleaned_and_one_that_is_too_long_is_dropped() {
        let mut s = BambuState::new();
        apply(
            &mut s,
            "{\"print\":{\"subtask_name\":\"a\\u0007b\\u202ec\\u200bd\"}}",
        );
        assert_eq!(s.file.as_deref(), Some("abcd"));
        let long = format!(r#"{{"print":{{"subtask_name":"{}"}}}}"#, "x".repeat(129));
        let out = apply(&mut s, &long);
        assert_eq!(out.rejected, vec!["subtask_name".to_string()]);
        assert_eq!(s.file.as_deref(), Some("abcd"));
        // a name made of control characters only is no name
        apply(&mut s, "{\"print\":{\"subtask_name\":\"\\u0001\\u0002\"}}");
        assert_eq!(s.file, None);
    }

    #[test]
    fn the_error_of_the_print_and_the_hms_list_become_alerts() {
        let mut s = BambuState::new();
        apply(
            &mut s,
            r#"{"print":{"gcode_state":"FAILED","print_error":65541,
                "hms":[{"attr":201327360,"code":65537},{"attr":0,"code":131073},{"attr":1,"code":262145},{"attr":2,"code":196609},{"attr":3,"code":"x"}]}}"#,
        );
        let doc = s.to_json();
        let alerts = doc["alerts"].as_array().unwrap();
        // the error of the print and the four entries that can be read; the fifth is dropped
        assert_eq!(alerts.len(), 5);
        assert_eq!(alerts[0]["source"], "print");
        assert_eq!(alerts[0]["code"], "0001_0005");
        assert_eq!(alerts[1]["code"], "HMS_0C00_0300_0001_0001");
        assert_eq!(alerts[1]["severity"], "error");
        assert_eq!(alerts[2]["severity"], "error");
        assert_eq!(alerts[3]["severity"], "info");
        assert_eq!(alerts[4]["severity"], "warning");
        assert_eq!(doc["state"], "failed");
        // the list is replaced as a whole by the next one
        apply(&mut s, r#"{"print":{"hms":[],"print_error":0}}"#);
        assert!(s.to_json()["alerts"].as_array().unwrap().is_empty());
    }

    #[test]
    fn the_tray_in_use_has_its_three_kinds() {
        let mut s = BambuState::new();
        apply(&mut s, r#"{"print":{"ams":{"tray_now":"255"}}}"#);
        assert_eq!(s.to_json()["ams"]["active_tray"]["kind"], "none");
        apply(&mut s, r#"{"print":{"ams":{"tray_now":254}}}"#);
        assert_eq!(s.to_json()["ams"]["active_tray"]["kind"], "external");
        apply(&mut s, r#"{"print":{"ams":{"tray_now":"6"}}}"#);
        let doc = s.to_json();
        assert_eq!(doc["ams"]["active_tray"]["unit"], 1);
        assert_eq!(doc["ams"]["active_tray"]["slot"], 2);
        let out = apply(&mut s, r#"{"print":{"ams":{"tray_now":"99"}}}"#);
        assert_eq!(out.rejected, vec!["ams".to_string()]);
    }

    #[test]
    fn nothing_a_message_says_can_make_the_reader_panic() {
        let mut s = BambuState::new();
        let l = limits();
        let samples: [&[u8]; 12] = [
            br#"{"print":{"ams":{"ams":[null,1,"x",{"id":null},{"id":"0","tray":[null,{"id":"x"}]}]}}}"#,
            br#"{"print":{"hms":[null,1,{"attr":"x"},{"attr":1,"code":null}]}}"#,
            br#"{"print":{"lights_report":[{},{"node":1,"mode":2},null]}}"#,
            br#"{"print":null}"#,
            br#"{"print":{"gcode_state":null,"nozzle_temper":null,"layer_num":null}}"#,
            br#"{"print":{"mc_remaining_time":1e308,"layer_num":1e308,"print_error":1e308}}"#,
            br#"{"print":{"wifi_signal":"dBm","nozzle_diameter":"","mc_percent":" "}}"#,
            br#"{"print":{"ams":{"ams":"x","tray_now":[1]}}}"#,
            br#"{"print":{"ams":[1,2,3]}}"#,
            br#"{"":{"":""},"print":{"":0}}"#,
            b"\x00\x00\x00",
            b"{{{{{{{{",
        ];
        for sample in samples {
            let _ = s.apply_bytes(sample, &l);
            let _ = s.to_json();
        }
        // and the state is still the one of a printer that can be shown
        assert!(s.to_json()["schema"] == STATE_SCHEMA);
    }
}
