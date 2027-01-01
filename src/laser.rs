// =============================================================================
// EH3D-SERVER - src/laser.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The laser machines with no hardware behind: the reading and checking of a G-code job, the limits of power, feed and bed, the latch of the emergency stop and the
//! simulated run. The plugin `laser` (`src/plugin_laser.rs`) only hands the machines of the server to this engine.
//!
//! A job never reaches a machine here, so everything that could hurt is checked when the job is prepared: the text is read word by word and written again from the
//! words it was understood from (nothing else passes), every `S` is held to the power limit of the machine (refused, or cut to the limit when the machine says
//! `clamp`), the feed to its limit, every move to the bed, and a rapid move with the beam on in constant mode (`M3`) is refused. A program that ends with the beam on gets
//! an `M5`. The emergency stop (`stop` of a job that runs or is held) ends the job at once and, unless the machine is set not to, latches the machine: nothing starts on it
//! until an administrator releases it (`POST .../laser/release`), so a person with that role has to say that the machine was looked at. The switches of the enclosure, of
//! the air assist and of the focus are inputs of the machine (settings in the simulator): a job is refused while one that is required is not in its safe position.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::latches::Latches;
use crate::plugins::{PluginError, PluginResult, PluginStatus, Prepared, WorkState};
use crate::simclock::{finished_items, SimClock};
use crate::sync::Locked;

/// The most lines of code a laser job may have.
pub const MAX_LINES: usize = 200_000;
/// The longest line, in characters.
pub const MAX_LINE_LEN: usize = 200;
/// The longest dwell (`G4`) of a job, in seconds.
pub const MAX_DWELL_S: f64 = 600.0;
/// The most points of the drawing of a job that is sent to the client.
const PREVIEW_POINTS: usize = 2000;
/// The slack on the edges of the bed, in mm (rounding of the numbers of a program).
const EDGE_EPS: f64 = 1e-6;

/// The settings a laser machine may have: key and what it takes.
pub const SETTINGS_HELP: &[(&str, &str)] = &[
    ("bed_x_mm", "width of the bed, 10 to 5000 (400 by default)"),
    ("bed_y_mm", "depth of the bed, 10 to 5000 (400 by default)"),
    ("max_s", "the value of S that is full power, 1 to 65535 (1000 by default)"),
    ("power_limit_pct", "the most power a job may ask, in percent of max_s, 1 to 100 (40 by default)"),
    ("over_limit", "`reject` (default) refuses a job that asks for more power than the limit, `clamp` cuts it to the limit"),
    ("max_feed_mm_min", "the fastest cutting feed, 1 to 100000 (6000 by default)"),
    ("rapid_mm_min", "the speed of a rapid move, 1 to 100000 (12000 by default)"),
    ("latch_on_stop", "an emergency stop latches the machine until an administrator releases it (true by default)"),
    ("test_fire_max_s", "the longest test fire, 0.01 to 10 seconds (1 by default)"),
    ("test_fire_max_pct", "the most power of a test fire, in percent of max_s, 0 to 10 (1 by default)"),
    ("require_enclosure_closed", "no job and no test fire while the enclosure input says open (true by default)"),
    ("interlock_source", "where the inputs of the enclosure, the air assist and the focus come from: `live` (default), the readings the machine sends to POST .../laser/inputs, which count as open, off and not focused when none came within interlock_max_age_s; or `simulator`, the three settings below"),
    ("interlock_max_age_s", "how old a reading of the inputs may be before it counts as missing, 0.2 to 60 seconds (2 by default)"),
    ("enclosure_closed", "with interlock_source = simulator only: the input of the enclosure, true when it is closed (true by default)"),
    ("require_air_assist", "no job and no test fire while the air assist input says off (true by default)"),
    ("air_assist_on", "with interlock_source = simulator only: the input of the air assist, true when it blows (true by default)"),
    ("focus_check", "no job while the focus input says the head is not focused (true by default; a test fire does not need it)"),
    ("focused", "with interlock_source = simulator only: the input of the focus, true when the head is focused (true by default)"),
    ("latch_on_door_open", "the enclosure opened while a job runs ends the job and latches the machine (true by default)"),
    ("pin_enclosure_closed", "with interlock_source = live: the input of the GRBL status report (its `Pn:` field) that tells the enclosure, a letter or digit of that field, `!` first when the enclosure is closed while the pin is NOT reported (`!D` for the door pin of GRBL, which is reported while the door is open); empty by default (not read from the pins, so the enclosure counts as open and the laser does not fire)"),
    ("pin_air_assist_on", "with interlock_source = live: the input of the `Pn:` field that tells the air assist (for example an auxiliary input of grblHAL), `!` first when it blows while the pin is NOT reported; empty by default (not read from the pins, so it counts as off)"),
    ("pin_focused", "with interlock_source = live: the input of the `Pn:` field that tells the focus, `!` first when the head is focused while the pin is NOT reported; empty by default (not read from the pins, so it counts as not focused)"),
    ("grbl_link", "`off` (default) or `tcp`: the server asks the GRBL controller of the machine for its status report over TCP (the real-time `?`) and reads the enclosure, the air assist and the focus from its pins by the pin_* settings; the jobs run in the simulator unless `laser_grbl_jobs` is on in server.cfg, and then they go to this controller"),
    ("grbl_address", "with grbl_link = tcp: host:port of the controller (a grblHAL board with a network port, or a serial port behind a network bridge); empty by default"),
    ("grbl_poll_ms", "with grbl_link = tcp: how often the status report is asked for, 100 to 5000 ms (250 by default); keep it well under interlock_max_age_s"),
    ("grbl_timeout_ms", "with grbl_link = tcp: how long the controller may take to connect or to answer, 100 to 10000 ms (1000 by default); a report that does not come records nothing"),
    ("grbl_rx_buffer_bytes", "with laser_grbl_jobs on in server.cfg: the bytes of the receive buffer of the controller that the lines sent and not yet answered may fill, 32 to 4096 (128 by default, the buffer of GRBL 1.1; grblHAL has more)"),
    ("m3_run_up_mm", "the run-up and run-out with the laser off of a vector job with laser_mode m3, 0.1 to 50 mm (2 by default)"),
    ("sim_rate","how many times faster than real time the simulated machine works, 0 to 100000 (1 by default; 0 is no waiting)"),
];

/// How the machine takes a program that asks for more power than its limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OverLimit {
    Reject,
    Clamp,
}

/// The settings of a laser machine, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct LaserConfig {
    pub bed_x: f64,
    pub bed_y: f64,
    pub max_s: f64,
    pub power_limit_pct: f64,
    pub over_limit: OverLimit,
    pub max_feed: f64,
    pub rapid: f64,
    pub latch_on_stop: bool,
    pub test_fire_max_s: f64,
    pub test_fire_max_pct: f64,
    pub require_enclosure_closed: bool,
    pub enclosure_closed: bool,
    pub require_air_assist: bool,
    pub air_assist_on: bool,
    pub focus_check: bool,
    pub focused: bool,
    pub latch_on_door_open: bool,
    pub m3_run_up: f64,
    /// A vector job may ask for tabs and a perforation in its cut operations (`laser_vector_bridges` in `server.cfg`, off by default; the plugin sets it from the server, it is
    /// not a setting of the machine).
    pub vector_bridges: bool,
    /// A vector job may ask for a kerf in its cuts and a hatch in its engravings (`laser_vector_shape` in `server.cfg`, off by default; set by the plugin like the one above).
    pub vector_shape: bool,
    /// A job that runs or is held may be adjusted (`laser_live_adjust` in `server.cfg`, off by default; set by the plugin, not a setting of the machine), and the most power and the
    /// least speed, in percent of the planned ones, the adjustment may ask for (`laser_live_adjust_power_max_pct`, `laser_live_adjust_speed_min_pct`).
    pub live_adjust: bool,
    pub live_power_max: f64,
    pub live_speed_min: f64,
    pub sim_rate: f64,
    /// The inputs come from the readings the machine sends (`true`, the default) or from the settings of the simulator.
    pub interlock_live: bool,
    /// How old a reading of the inputs may be, in seconds, before it counts as missing.
    pub interlock_max_age_s: f64,
    /// Where the three inputs in force were taken from: `settings`, `reading` or `missing` (no fresh reading: open, off and not focused).
    pub inputs_from: &'static str,
    /// How the three inputs are read from the pins of the GRBL status report (`Pn:`): the pin and whether the input is true while it is NOT reported.
    pub pin_enclosure_closed: Option<PinRule>,
    pub pin_air_assist_on: Option<PinRule>,
    pub pin_focused: Option<PinRule>,
    /// The server reads the status report of the GRBL controller over TCP (`grbl_link = tcp`; off by default): see `src/laser_grbl.rs`.
    pub grbl_link: bool,
    /// `host:port` of the controller.
    pub grbl_address: String,
    /// How often the status report is asked for, and how long the controller may take, in milliseconds.
    pub grbl_poll_ms: u64,
    pub grbl_timeout_ms: u64,
    /// The bytes of the receive buffer of the controller that the lines in flight of a job sent to it may fill (character counting).
    pub grbl_rx_buffer: usize,
}

/// One input read from the pins of a GRBL status report: the letter or digit of the `Pn:` field and whether the input is true while the pin is NOT
/// reported (`!D`: the enclosure is closed while the door pin is not reported).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinRule {
    pub pin: char,
    pub inverted: bool,
}

impl PinRule {
    /// Reads `D`, `!D`, `3`...; an empty text is no rule.
    pub fn parse(text: &str) -> Result<Option<PinRule>, String> {
        let t = text.trim();
        if t.is_empty() {
            return Ok(None);
        }
        let (inverted, rest) = match t.strip_prefix('!') {
            Some(r) => (true, r),
            None => (false, t),
        };
        let mut chars = rest.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_uppercase() || c.is_ascii_digit() => Ok(Some(PinRule { pin: c, inverted })),
            _ => Err("a pin is one capital letter or digit of the Pn: field of GRBL, with `!` first to read it the other way".into()),
        }
    }

    /// The value of the input for the pins reported (the text of the `Pn:` field).
    pub fn read(self, pins: &str) -> bool {
        pins.contains(self.pin) != self.inverted
    }
}

/// The text of the pins of a GRBL status report: the `Pn:` field of `<Idle|MPos:...|Pn:XD>`, or the field alone; empty when no pin is reported.
pub fn pins_of_status(text: &str) -> Result<String, String> {
    let t = text.trim();
    let field = if t.starts_with('<') {
        t.trim_start_matches('<')
            .trim_end_matches('>')
            .split('|')
            .find_map(|part| part.strip_prefix("Pn:"))
            .unwrap_or("")
    } else {
        t.strip_prefix("Pn:").unwrap_or(t)
    };
    if field.len() > 32
        || !field
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
    {
        return Err("the pins are the capital letters and digits of the Pn: field of GRBL".into());
    }
    Ok(field.to_string())
}

impl Default for LaserConfig {
    fn default() -> Self {
        LaserConfig {
            bed_x: 400.0,
            bed_y: 400.0,
            max_s: 1000.0,
            power_limit_pct: 40.0,
            over_limit: OverLimit::Reject,
            max_feed: 6000.0,
            rapid: 12000.0,
            latch_on_stop: true,
            test_fire_max_s: 1.0,
            test_fire_max_pct: 1.0,
            require_enclosure_closed: true,
            enclosure_closed: true,
            require_air_assist: true,
            air_assist_on: true,
            focus_check: true,
            focused: true,
            latch_on_door_open: true,
            m3_run_up: 2.0,
            vector_bridges: false,
            vector_shape: false,
            live_adjust: false,
            live_power_max: 100.0,
            live_speed_min: 100.0,
            sim_rate: 1.0,
            interlock_live: true,
            interlock_max_age_s: 2.0,
            inputs_from: "settings",
            pin_enclosure_closed: None,
            pin_air_assist_on: None,
            pin_focused: None,
            grbl_link: false,
            grbl_address: String::new(),
            grbl_poll_ms: 250,
            grbl_timeout_ms: 1000,
            grbl_rx_buffer: 128,
        }
    }
}

/// A reading of the inputs of a laser machine, as its node or controller sends it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Inputs {
    pub enclosure_closed: bool,
    pub air_assist_on: bool,
    pub focused: bool,
}

impl Inputs {
    /// The three inputs from the pins of a GRBL status report, by the rules of the machine; an input with no rule is not known, so it counts as open,
    /// off or not focused.
    pub fn from_pins(pins: &str, cfg: &LaserConfig) -> Inputs {
        let read = |rule: Option<PinRule>| rule.is_some_and(|r| r.read(pins));
        Inputs {
            enclosure_closed: read(cfg.pin_enclosure_closed),
            air_assist_on: read(cfg.pin_air_assist_on),
            focused: read(cfg.pin_focused),
        }
    }

    /// Reads `{"enclosure_closed": bool, "air_assist_on": bool, "focused": bool}`: all three, and nothing else.
    pub fn from_body(body: &Value) -> Result<Inputs, String> {
        const KEYS: [&str; 3] = ["enclosure_closed", "air_assist_on", "focused"];
        let map = body
            .as_object()
            .ok_or("the body is {\"enclosure_closed\", \"air_assist_on\", \"focused\"}")?;
        if let Some(other) = map.keys().find(|k| !KEYS.contains(&k.as_str())) {
            return Err(format!("{other} is not an input of a laser machine"));
        }
        let get = |key: &str| -> Result<bool, String> {
            map.get(key)
                .and_then(Value::as_bool)
                .ok_or_else(|| format!("{key} is true or false and is always sent"))
        };
        Ok(Inputs {
            enclosure_closed: get("enclosure_closed")?,
            air_assist_on: get("air_assist_on")?,
            focused: get("focused")?,
        })
    }
}

fn number_in(settings: &Value, key: &str, low: f64, high: f64) -> Result<Option<f64>, String> {
    match settings.get(key) {
        None => Ok(None),
        Some(v) => match v.as_f64() {
            Some(n) if n.is_finite() && (low..=high).contains(&n) => Ok(Some(n)),
            _ => Err(format!("{key} is a number from {low} to {high}")),
        },
    }
}

impl LaserConfig {
    /// Reads the settings of a machine: a key that is not one of [`SETTINGS_HELP`] or a value out of its range is refused.
    pub fn from_settings(settings: &Value) -> Result<LaserConfig, String> {
        let mut cfg = LaserConfig::default();
        if let Some(map) = settings.as_object() {
            for key in map.keys() {
                if !SETTINGS_HELP.iter().any(|(k, _)| k == key) {
                    return Err(format!("{key} is not a setting of a laser machine"));
                }
            }
        }
        if let Some(n) = number_in(settings, "bed_x_mm", 10.0, 5000.0)? {
            cfg.bed_x = n;
        }
        if let Some(n) = number_in(settings, "bed_y_mm", 10.0, 5000.0)? {
            cfg.bed_y = n;
        }
        if let Some(n) = number_in(settings, "max_s", 1.0, 65535.0)? {
            cfg.max_s = n;
        }
        if let Some(n) = number_in(settings, "power_limit_pct", 1.0, 100.0)? {
            cfg.power_limit_pct = n;
        }
        if let Some(n) = number_in(settings, "max_feed_mm_min", 1.0, 100_000.0)? {
            cfg.max_feed = n;
        }
        if let Some(n) = number_in(settings, "rapid_mm_min", 1.0, 100_000.0)? {
            cfg.rapid = n;
        }
        if let Some(n) = number_in(settings, "test_fire_max_s", 0.01, 10.0)? {
            cfg.test_fire_max_s = n;
        }
        if let Some(n) = number_in(settings, "test_fire_max_pct", 0.0, 10.0)? {
            cfg.test_fire_max_pct = n;
        }
        if let Some(n) = number_in(settings, "m3_run_up_mm", 0.1, 50.0)? {
            cfg.m3_run_up = n;
        }
        if let Some(n) = number_in(settings, "sim_rate", 0.0, 100_000.0)? {
            cfg.sim_rate = n;
        }
        if let Some(n) = number_in(settings, "interlock_max_age_s", 0.2, 60.0)? {
            cfg.interlock_max_age_s = n;
        }
        for (key, slot) in [
            ("pin_enclosure_closed", &mut cfg.pin_enclosure_closed),
            ("pin_air_assist_on", &mut cfg.pin_air_assist_on),
            ("pin_focused", &mut cfg.pin_focused),
        ] {
            match settings.get(key) {
                None => {}
                Some(Value::String(t)) => *slot = PinRule::parse(t).map_err(|e| format!("{key}: {e}"))?,
                Some(_) => return Err(format!("{key} is a text: a pin of the Pn: field, `!` first to read it the other way, or empty")),
            }
        }
        match settings.get("grbl_link").map(Value::as_str) {
            None | Some(Some("off")) => {}
            Some(Some("tcp")) => cfg.grbl_link = true,
            Some(_) => return Err("grbl_link is `off` or `tcp`".into()),
        }
        match settings.get("grbl_address") {
            None => {}
            Some(Value::String(a)) => {
                let a = a.trim();
                let port_ok = a
                    .rsplit_once(':')
                    .is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|n| n > 0));
                if !a.is_empty()
                    && (!port_ok
                        || a.len() > 255
                        || a.chars()
                            .any(|c| c.is_whitespace() || c.is_control() || c == '/'))
                {
                    return Err(
                        "grbl_address is host:port of the controller, with no space and no path"
                            .into(),
                    );
                }
                cfg.grbl_address = a.to_string();
            }
            Some(_) => return Err("grbl_address is a text: host:port of the controller".into()),
        }
        if let Some(n) = number_in(settings, "grbl_poll_ms", 100.0, 5000.0)? {
            cfg.grbl_poll_ms = n as u64;
        }
        if let Some(n) = number_in(settings, "grbl_timeout_ms", 100.0, 10000.0)? {
            cfg.grbl_timeout_ms = n as u64;
        }
        if let Some(n) = number_in(settings, "grbl_rx_buffer_bytes", 32.0, 4096.0)? {
            cfg.grbl_rx_buffer = n as usize;
        }
        if cfg.grbl_link && cfg.grbl_address.is_empty() {
            return Err("grbl_link = tcp needs grbl_address, host:port of the controller".into());
        }
        match settings.get("interlock_source").map(Value::as_str) {
            None => {}
            Some(Some("live")) => cfg.interlock_live = true,
            Some(Some("simulator")) => cfg.interlock_live = false,
            Some(_) => return Err("interlock_source is `live` or `simulator`".into()),
        }
        for (key, slot) in [
            (
                "require_enclosure_closed",
                &mut cfg.require_enclosure_closed,
            ),
            ("enclosure_closed", &mut cfg.enclosure_closed),
            ("require_air_assist", &mut cfg.require_air_assist),
            ("air_assist_on", &mut cfg.air_assist_on),
            ("focus_check", &mut cfg.focus_check),
            ("focused", &mut cfg.focused),
            ("latch_on_door_open", &mut cfg.latch_on_door_open),
        ] {
            match settings.get(key) {
                None => {}
                Some(Value::Bool(b)) => *slot = *b,
                Some(_) => return Err(format!("{key} is true or false")),
            }
        }
        match settings.get("over_limit").map(Value::as_str) {
            None => {}
            Some(Some("reject")) => cfg.over_limit = OverLimit::Reject,
            Some(Some("clamp")) => cfg.over_limit = OverLimit::Clamp,
            Some(_) => return Err("over_limit is `reject` or `clamp`".into()),
        }
        match settings.get("latch_on_stop") {
            None => {}
            Some(Value::Bool(b)) => cfg.latch_on_stop = *b,
            Some(_) => return Err("latch_on_stop is true or false".into()),
        }
        Ok(cfg)
    }

    /// Refuses what the inputs of the machine do not allow: the enclosure open, the air assist off and, for a job that cuts, the head not focused.
    pub fn guard(&self, focus_needed: bool) -> Result<(), LaserError> {
        let missing = self.inputs_from == "missing";
        if missing
            && (self.require_enclosure_closed
                || self.require_air_assist
                || (focus_needed && self.focus_check))
        {
            return fail(
                "enclosure_open",
                format!(
                    "no reading of the inputs of the machine came within {} s (interlock_max_age_s): the enclosure counts as open, the air assist as off and the head as not focused",
                    num(self.interlock_max_age_s)
                ),
            );
        }
        if self.require_enclosure_closed && !self.enclosure_closed {
            return fail(
                "enclosure_open",
                "the enclosure input says open: close it first".into(),
            );
        }
        if self.require_air_assist && !self.air_assist_on {
            return fail(
                "air_assist_off",
                "the air assist input says off: switch it on first".into(),
            );
        }
        if focus_needed && self.focus_check && !self.focused {
            return fail(
                "focus_not_checked",
                "the focus input says the head is not focused: focus it first".into(),
            );
        }
        Ok(())
    }

    /// The highest value of `S` a job may ask.
    pub fn limit_s(&self) -> f64 {
        self.max_s * self.power_limit_pct / 100.0
    }
}

/// A refusal of the reading of a job: one of the codes of the catalog of errors and what is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct LaserError {
    pub code: &'static str,
    pub detail: String,
}

fn fail<T>(code: &'static str, detail: String) -> Result<T, LaserError> {
    Err(LaserError { code, detail })
}

impl From<LaserError> for PluginError {
    fn from(e: LaserError) -> PluginError {
        PluginError::Coded(e.code, e.detail)
    }
}

/// What a line of the program leaves behind: where the head is, the power in force, whether the beam is on and the seconds since the start.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub x: f64,
    pub y: f64,
    pub s: f64,
    pub beam: bool,
    pub t: f64,
}

/// A program that was read and is inside every limit.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// The lines that would be sent, written again from the words that were understood.
    pub lines: Vec<String>,
    /// One step per line.
    pub steps: Vec<Step>,
    pub total_s: f64,
    pub length_mm: f64,
    pub cut_mm: f64,
    pub max_s_seen: f64,
    /// The highest feed the program asks, in mm/min (0 when it asks none).
    pub max_feed_seen: f64,
    pub clamped: usize,
    pub beam_off_added: bool,
    /// The box of the moves with the beam on: `(min_x, min_y, max_x, max_y)`.
    pub cut_box: Option<(f64, f64, f64, f64)>,
}

/// The limits a program is read against.
#[derive(Debug, Clone, PartialEq)]
pub struct Limits {
    pub bed_x: f64,
    pub bed_y: f64,
    pub limit_s: f64,
    pub max_s: f64,
    pub max_feed: f64,
    pub rapid: f64,
    pub clamp: bool,
}

impl Limits {
    pub fn of(cfg: &LaserConfig) -> Limits {
        Limits {
            bed_x: cfg.bed_x,
            bed_y: cfg.bed_y,
            limit_s: cfg.limit_s(),
            max_s: cfg.max_s,
            max_feed: cfg.max_feed,
            rapid: cfg.rapid,
            clamp: cfg.over_limit == OverLimit::Clamp,
        }
    }

    fn inside(&self, x: f64, y: f64) -> bool {
        (-EDGE_EPS..=self.bed_x + EDGE_EPS).contains(&x)
            && (-EDGE_EPS..=self.bed_y + EDGE_EPS).contains(&y)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Beam {
    Off,
    Constant,
    Dynamic,
}

/// The code of a line: comments in parentheses and after `;` removed.
fn strip(line: &str) -> String {
    let mut out = String::new();
    let mut in_comment = false;
    for c in line.chars() {
        match c {
            ';' if !in_comment => break,
            '(' if !in_comment => in_comment = true,
            ')' if in_comment => in_comment = false,
            _ if in_comment => {}
            c => out.push(c),
        }
    }
    out.trim().to_string()
}

/// The words of a line: a letter and a number each.
fn parse_words(code: &str) -> Result<Vec<(char, f64)>, String> {
    let chars: Vec<char> = code.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if !c.is_ascii_alphabetic() {
            return Err(format!("`{c}` is not part of a word of G-code"));
        }
        let letter = c.to_ascii_uppercase();
        i += 1;
        let start = i;
        while i < chars.len() && (chars[i].is_ascii_digit() || matches!(chars[i], '+' | '-' | '.'))
        {
            i += 1;
        }
        let text: String = chars[start..i].iter().collect();
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() => out.push((letter, v)),
            _ => return Err(format!("the word {letter} has no number")),
        }
    }
    Ok(out)
}

/// A number as short as it can be written.
pub(crate) fn num(v: f64) -> String {
    let text = format!("{v:.4}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text.is_empty() || text == "-0" {
        "0".to_string()
    } else {
        text.to_string()
    }
}

fn whole(v: f64) -> Option<i32> {
    (v.fract() == 0.0 && v.abs() < 1000.0).then_some(v as i32)
}

struct Reader<'a> {
    lim: &'a Limits,
    x: f64,
    y: f64,
    absolute: bool,
    inch: bool,
    motion: Option<i32>,
    feed: f64,
    s: f64,
    beam: Beam,
    time: f64,
    length: f64,
    cut: f64,
    cut_box: Option<(f64, f64, f64, f64)>,
}

impl Reader<'_> {
    fn unit(&self) -> f64 {
        if self.inch {
            25.4
        } else {
            1.0
        }
    }

    fn firing(&self) -> bool {
        self.beam != Beam::Off && self.s > 0.0
    }

    fn add_cut_point(&mut self, x: f64, y: f64) {
        self.cut_box = Some(match self.cut_box {
            None => (x, y, x, y),
            Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x), d.max(y)),
        });
    }

    /// One move to `(tx, ty)`; `arc` is the center and the way round for `G2` and `G3`.
    fn travel(
        &mut self,
        n: usize,
        motion: i32,
        target: (f64, f64),
        arc: Option<(f64, f64)>,
    ) -> Result<(), LaserError> {
        let (tx, ty) = target;
        if !self.lim.inside(tx, ty) {
            return fail(
                "outside_course",
                format!(
                    "line {n}: the move goes to X{} Y{}, outside the bed of {} by {} mm",
                    num(tx),
                    num(ty),
                    num(self.lim.bed_x),
                    num(self.lim.bed_y)
                ),
            );
        }
        let firing = motion != 0 && self.firing();
        let (length, points) = match arc {
            None => (
                ((tx - self.x).powi(2) + (ty - self.y).powi(2)).sqrt(),
                vec![(self.x, self.y), (tx, ty)],
            ),
            Some((cx, cy)) => {
                let r0 = (self.x - cx).hypot(self.y - cy);
                let r1 = (tx - cx).hypot(ty - cy);
                if r0 < 1e-9 {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: an arc needs a center that is not its start"),
                    );
                }
                if (r0 - r1).abs() > 0.5 {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: the end of the arc is not on its circle"),
                    );
                }
                let a0 = (self.y - cy).atan2(self.x - cx);
                let a1 = (ty - cy).atan2(tx - cx);
                let tau = std::f64::consts::TAU;
                let mut sweep = if motion == 2 { a0 - a1 } else { a1 - a0 };
                while sweep <= 1e-12 {
                    sweep += tau;
                }
                while sweep > tau + 1e-12 {
                    sweep -= tau;
                }
                let signed = if motion == 2 { -sweep } else { sweep };
                let mut pts = Vec::with_capacity(33);
                for k in 0..=32 {
                    let f = f64::from(k) / 32.0;
                    let a = a0 + signed * f;
                    let r = r0 + (r1 - r0) * f;
                    pts.push((cx + r * a.cos(), cy + r * a.sin()));
                }
                for (px, py) in &pts {
                    if !self.lim.inside(*px, *py) {
                        return fail(
                            "outside_course",
                            format!("line {n}: the arc goes outside the bed"),
                        );
                    }
                }
                (r0.max(r1) * sweep, pts)
            }
        };
        let speed = if motion == 0 {
            self.lim.rapid
        } else {
            self.feed
        };
        self.time += length / (speed / 60.0);
        self.length += length;
        if firing {
            self.cut += length;
            for (px, py) in points {
                self.add_cut_point(px, py);
            }
        }
        self.x = tx;
        self.y = ty;
        Ok(())
    }
}

/// Reads a program against the limits of the machine. `start` is where the head is when the job starts, `scale_pct` (1 to 100) lowers every `S`.
pub fn analyze(
    text: &str,
    lim: &Limits,
    start: (f64, f64),
    scale_pct: f64,
) -> Result<Analysis, LaserError> {
    analyze_with(text, lim, start, scale_pct, false)
}

/// The program of a test fire: the one place where the beam may be on while the head waits (`M3`, `G4`, `M5`), under the limits of the test fire that the caller checks.
fn analyze_test_fire(text: &str, lim: &Limits, start: (f64, f64)) -> Result<Analysis, LaserError> {
    analyze_with(text, lim, start, 100.0, true)
}

/// `still_beam` lets a dwell (`G4`) run with the beam on, which only the test fire does. In a job, a dwell or a pause with the beam on (`M3` or `M4` with `S` above 0) is
/// refused: a head that stands still would burn the same place for as long as the dwell lasts, and the limits of the test fire do not apply to a job.
fn analyze_with(
    text: &str,
    lim: &Limits,
    start: (f64, f64),
    scale_pct: f64,
    still_beam: bool,
) -> Result<Analysis, LaserError> {
    let raw: Vec<&str> = text.lines().collect();
    if raw.len() > MAX_LINES {
        return fail(
            "too_big",
            format!("a laser job may have {MAX_LINES} lines at the most"),
        );
    }
    let scale = scale_pct / 100.0;
    let mut rd = Reader {
        lim,
        x: start.0,
        y: start.1,
        absolute: true,
        inch: false,
        motion: None,
        feed: 0.0,
        s: 0.0,
        beam: Beam::Off,
        time: 0.0,
        length: 0.0,
        cut: 0.0,
        cut_box: None,
    };
    let mut lines: Vec<String> = Vec::new();
    let mut steps: Vec<Step> = Vec::new();
    let (mut max_seen, mut clamped) = (0.0f64, 0usize);
    let mut max_feed_seen = 0.0f64;
    // a work system other than the first (`G55` to `G59`) is on: the server does not know where its origin is, so it cannot say where a burning move goes
    let mut shifted = false;
    // the line where the program ends (M2, M30)
    let mut ended: Option<usize> = None;
    for (index, line) in raw.iter().enumerate() {
        let n = index + 1;
        let line = match crate::gcode::whole_line(index, line) {
            Ok(line) => line,
            Err(e) => return fail("bad_gcode", e.detail),
        };
        if crate::gcode::comment_left_open(line) {
            return fail(
                "bad_gcode",
                format!("line {n}: a comment in parentheses is not closed"),
            );
        }
        let code = strip(line);
        if code.is_empty() || code == "%" {
            continue;
        }
        if let Some(end) = ended {
            return fail(
                "bad_gcode",
                format!("line {n}: code after the end of the program (line {end})"),
            );
        }
        if code.chars().any(char::is_control) {
            return fail(
                "bad_gcode",
                format!("line {n}: control characters are not G-code"),
            );
        }
        if code.starts_with(['$', '!', '~', '?']) {
            return fail(
                "bad_gcode",
                format!("line {n}: a settings or real-time command of the controller is not part of a job"),
            );
        }
        if code.chars().count() > MAX_LINE_LEN {
            return fail(
                "bad_gcode",
                format!("line {n}: longer than {MAX_LINE_LEN} characters"),
            );
        }
        let words = parse_words(&code).or_else(|e| fail("bad_gcode", format!("line {n}: {e}")))?;
        let (mut gs, mut ms) = (Vec::new(), Vec::new());
        let (mut ax, mut ay, mut ai, mut aj) = (None, None, None, None);
        let (mut af, mut asv, mut ap) = (None, None, None);
        for (letter, v) in &words {
            match letter {
                'G' | 'M' => {
                    let Some(k) = whole(*v) else {
                        return fail(
                            "bad_gcode",
                            format!(
                                "line {n}: {letter}{} is not a code this machine takes",
                                num(*v)
                            ),
                        );
                    };
                    if *letter == 'G' {
                        gs.push(k);
                    } else {
                        ms.push(k);
                    }
                }
                'X' => ax = Some(*v),
                'Y' => ay = Some(*v),
                'I' => ai = Some(*v),
                'J' => aj = Some(*v),
                'F' => af = Some(*v),
                'S' => asv = Some(*v),
                'P' => ap = Some(*v),
                // a laser machine declares no travel of Z: a move of Z would take the head somewhere nothing has checked
                'Z' if *v != 0.0 => {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: Z{} moves the head of a laser and the machine declares no travel of Z; only Z0 is taken", num(*v)),
                    )
                }
                'Z' | 'N' => {}
                other => {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: the word {other} is not taken by a laser machine"),
                    )
                }
            }
        }
        let twice = words
            .iter()
            .enumerate()
            .any(|(i, (l, _))| !matches!(l, 'G' | 'M') && words[..i].iter().any(|w| w.0 == *l));
        if twice
            || gs.iter().filter(|g| (0..=3).contains(*g)).count() > 1
            || ms.iter().filter(|m| (3..=5).contains(*m)).count() > 1
        {
            return fail(
                "bad_gcode",
                format!("line {n}: a word, or two codes of one group, written twice"),
            );
        }
        let mut dwell = false;
        for g in gs {
            match g {
                20 => rd.inch = true,
                21 => rd.inch = false,
                90 => rd.absolute = true,
                91 => rd.absolute = false,
                17 | 94 => {}
                54 => shifted = false,
                55..=59 => shifted = true,
                0..=3 => rd.motion = Some(g),
                4 => dwell = true,
                _ => {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: G{g} is not taken by a laser machine"),
                    )
                }
            }
        }
        for m in ms {
            match m {
                3 => rd.beam = Beam::Constant,
                4 => rd.beam = Beam::Dynamic,
                5 => rd.beam = Beam::Off,
                // the air of the machine: mist (M7), flood (M8) and off (M9) are taken alike
                7..=9 => {}
                2 | 30 => ended = Some(n),
                _ => {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: M{m} is not taken by a laser machine"),
                    )
                }
            }
        }
        let unit = rd.unit();
        if let Some(f) = af {
            let mm = f * unit;
            if mm <= 0.0 {
                return fail(
                    "bad_gcode",
                    format!("line {n}: the feed has to be above zero"),
                );
            }
            if mm > lim.max_feed + 1e-9 {
                return fail(
                    "laser_feed_limit",
                    format!(
                        "line {n}: the feed {} mm/min is over the limit of {} mm/min",
                        num(mm),
                        num(lim.max_feed)
                    ),
                );
            }
            rd.feed = mm;
            max_feed_seen = max_feed_seen.max(mm);
        }
        let mut power_word = None;
        if let Some(sv) = asv {
            if sv < 0.0 {
                return fail("bad_gcode", format!("line {n}: S cannot be negative"));
            }
            let mut v = sv * scale;
            if v > lim.limit_s + 1e-9 {
                if lim.clamp {
                    v = lim.limit_s;
                    clamped += 1;
                } else {
                    return fail(
                        "laser_power_limit",
                        format!(
                            "line {n}: S{} is over the limit of S{} ({}% of full power S{})",
                            num(v),
                            num(lim.limit_s),
                            num(lim.limit_s / lim.max_s * 100.0),
                            num(lim.max_s)
                        ),
                    );
                }
            }
            rd.s = v;
            max_seen = max_seen.max(v);
            power_word = Some(v);
        }
        if dwell {
            let Some(p) = ap else {
                return fail("bad_gcode", format!("line {n}: G4 needs P, the seconds"));
            };
            if !(0.0..=MAX_DWELL_S).contains(&p) {
                return fail(
                    "bad_gcode",
                    format!("line {n}: a dwell is from 0 to {MAX_DWELL_S} seconds"),
                );
            }
            if !still_beam && rd.beam != Beam::Off && rd.s > 0.0 {
                return fail(
                    "bad_gcode",
                    format!("line {n}: a dwell with the beam on (M3 or M4 with S above 0) would burn one place; switch the beam off first"),
                );
            }
            rd.time += p;
        } else if ax.is_some() || ay.is_some() {
            let Some(motion) = rd.motion else {
                return fail(
                    "bad_gcode",
                    format!("line {n}: a move before any of G0, G1, G2 or G3"),
                );
            };
            let tx = ax.map_or(rd.x, |v| {
                if rd.absolute {
                    v * unit
                } else {
                    rd.x + v * unit
                }
            });
            let ty = ay.map_or(rd.y, |v| {
                if rd.absolute {
                    v * unit
                } else {
                    rd.y + v * unit
                }
            });
            if motion == 0 {
                if rd.beam == Beam::Constant && rd.s > 0.0 {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: a rapid move with the beam on in constant mode (M3); use M4 or switch the beam off first"),
                    );
                }
            } else if rd.feed <= 0.0 {
                return fail(
                    "bad_gcode",
                    format!("line {n}: a cutting move before any feed (F)"),
                );
            }
            if motion != 0 && shifted && rd.beam != Beam::Off && rd.s > 0.0 {
                return fail(
                    "bad_gcode",
                    format!("line {n}: a burning move in a work system other than G54: the server does not know its origin, so it cannot keep the move inside the bed and the zones"),
                );
            }
            let arc = if motion >= 2 {
                if ai.is_none() && aj.is_none() {
                    return fail(
                        "bad_gcode",
                        format!("line {n}: an arc needs the center as I and J"),
                    );
                }
                Some((
                    rd.x + ai.unwrap_or(0.0) * unit,
                    rd.y + aj.unwrap_or(0.0) * unit,
                ))
            } else {
                None
            };
            rd.travel(n, motion, (tx, ty), arc)?;
        }
        // the line as it is sent: from the words that were understood, with the power as it was held
        let mut out: Vec<String> = Vec::with_capacity(words.len());
        for (letter, v) in &words {
            if *letter == 'N' {
                continue;
            }
            let value = match (*letter, power_word) {
                ('S', Some(p)) => p,
                _ => *v,
            };
            out.push(format!("{letter}{}", num(value)));
        }
        lines.push(out.join(" "));
        steps.push(Step {
            x: rd.x,
            y: rd.y,
            s: rd.s,
            beam: rd.firing(),
            t: rd.time,
        });
    }
    if lines.is_empty() {
        return fail("no_work", "the program has no line of code to send".into());
    }
    let beam_off_added = rd.beam != Beam::Off;
    if beam_off_added {
        lines.push("M5".into());
        steps.push(Step {
            x: rd.x,
            y: rd.y,
            s: rd.s,
            beam: false,
            t: rd.time,
        });
    }
    Ok(Analysis {
        lines,
        steps,
        total_s: rd.time,
        length_mm: rd.length,
        cut_mm: rd.cut,
        max_s_seen: max_seen,
        max_feed_seen,
        clamped,
        beam_off_added,
        cut_box: rd.cut_box,
    })
}

/// The most points a vector job may have.
pub const MAX_POINTS: usize = 100_000;

/// The members of an operation of a vector job that the server applies.
const OPERATION_MEMBERS: [&str; 5] = ["layer", "mode", "power_pct", "speed", "passes"];

/// What PHOENIX-LASER can do to a layer and the server does not: a vector request that asks for one of these is refused, never cut without it.
const NOT_APPLIED: [&str; 14] = [
    "kerf",
    "kerf_mm",
    "tabs",
    "tab_width",
    "tab_width_mm",
    "bridges",
    "bridge_mm",
    "perforation",
    "perf_cut",
    "perf_cut_mm",
    "hatch_spacing",
    "hatch_spacing_mm",
    "sublayers",
    "overscan_mm",
];

/// Whether a member asks for something: `null`, `false`, zero and an empty text, list or object do not.
fn asks(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

fn not_applied(name: &str) -> LaserError {
    let hint = if crate::laser_bridges::MEMBERS.contains(&name) {
        " (tabs and a perforation in a cut operation are taken when laser_vector_bridges is on in server.cfg)"
    } else if crate::laser_shape::MEMBERS.contains(&name) {
        " (a kerf in a cut and a hatch in an engraving are taken when laser_vector_shape is on in server.cfg)"
    } else if name == "sublayers" {
        " (send each sub-layer as one more operation on its layer)"
    } else {
        ""
    };
    LaserError {
        code: "bad_operation",
        detail: format!(
            "`{name}` is not applied by the server to a vector job: write the program with it and send it as a gcode job{hint}"
        ),
    }
}

/// Whether an operation may carry the member: the ones the server applies and, with `laser_vector_bridges` on, the tabs and the perforation of a cut.
fn operation_takes(name: &str, cfg: &LaserConfig) -> bool {
    OPERATION_MEMBERS.contains(&name)
        || (cfg.vector_bridges && crate::laser_bridges::MEMBERS.contains(&name))
        || (cfg.vector_shape && crate::laser_shape::MEMBERS.contains(&name))
}

/// Refuses the request, a path or an operation that asks for something that would be left out in silence.
fn nothing_left_out(
    levels: &[&Value],
    paths: &[Value],
    operations: &[Value],
    cfg: &LaserConfig,
) -> Result<(), LaserError> {
    for object in levels.iter().copied().chain(paths) {
        for name in NOT_APPLIED {
            if object.get(name).is_some_and(asks) {
                return Err(not_applied(name));
            }
        }
    }
    // an operation may ask for what the server applies; the rest of the list is refused, and `perf_gap_mm` with it when the bridges are off
    for object in operations {
        for name in NOT_APPLIED {
            if operation_takes(name, cfg) {
                continue;
            }
            if object.get(name).is_some_and(asks) {
                return Err(not_applied(name));
            }
        }
    }
    // the settings of single objects are of the job: written in a path or in an operation they would be left out
    for object in paths.iter().chain(operations) {
        if object.get("overrides").is_some_and(asks) {
            return Err(not_applied("overrides"));
        }
    }
    for operation in operations.iter().filter_map(Value::as_object) {
        for (name, value) in operation {
            if !operation_takes(name, cfg) && asks(value) {
                return Err(not_applied(name));
            }
        }
    }
    Ok(())
}

/// The settings of single objects that a vector job carries, checked against its drawing, its layers and the limits of the machine.
struct PerObject {
    /// For each path, what is changed for its object.
    paths: Vec<Option<crate::objects::Override>>,
    notes: Vec<Value>,
    count: usize,
    skipped: usize,
}

/// The `overrides` of the request or of its artifact (`None` when neither asks for any), held to the rules of `src/objects.rs`: what the rules refuse refuses the job.
fn per_object(
    levels: &[&Value],
    paths: &[Value],
    operations: &[Value],
    cfg: &LaserConfig,
) -> Result<Option<PerObject>, LaserError> {
    use crate::objects;
    let refused = |detail: String| LaserError {
        code: "bad_objects",
        detail,
    };
    let given = |name: &str| -> Result<Option<&Value>, LaserError> {
        let mut found = levels
            .iter()
            .filter_map(|l| l.get(name))
            .filter(|v| asks(v));
        let first = found.next();
        if found.any(|other| Some(other) != first) {
            return Err(refused(format!(
                "the request and its artifact name different values of {name}"
            )));
        }
        Ok(first)
    };
    let Some(overrides) = given("overrides")? else {
        return Ok(None);
    };
    let mut body = serde_json::Map::new();
    body.insert("overrides".to_string(), overrides.clone());
    for name in ["on_excess", "max_overrides"] {
        if let Some(value) = given(name)? {
            body.insert(name.to_string(), value.clone());
        }
    }
    let limits = objects::Limits::of(cfg);
    let asked = objects::parse_request(&Value::Object(body), limits.may_clamp)
        .map_err(|e| refused(e.message()))?;
    if paths.len() > objects::MAX_PATHS {
        return Err(refused(format!(
            "paths is a list of 1 to {} paths",
            objects::MAX_PATHS
        )));
    }
    let (list, places) = objects::list_with_places(paths);
    if let Some(digest) = given("digest")? {
        if digest.as_str() != Some(objects::digest(&list).as_str()) {
            return Err(refused(
                "the digest is not the one of this drawing: the overrides were made for another list of objects".to_string(),
            ));
        }
    }
    let outcome = objects::resolve(&asked, &list, &objects::layers(operations), &limits)
        .map_err(|e| refused(e.message()))?;
    let by_id: std::collections::HashMap<&str, &objects::Override> = outcome
        .overrides
        .iter()
        .map(|o| (o.id.as_str(), o))
        .collect();
    Ok(Some(PerObject {
        paths: places
            .iter()
            .map(|&at| by_id.get(list[at].id.as_str()).map(|o| (*o).clone()))
            .collect(),
        notes: outcome.notes.iter().map(objects::Note::to_json).collect(),
        count: outcome.overrides.len(),
        skipped: outcome
            .overrides
            .iter()
            .filter(|o| o.mode == Some("skip"))
            .count(),
    }))
}

/// The cosine under which two moves one after the other turn back on themselves.
const TURNS_BACK: f64 = -0.99;
/// Points closer than this (mm) are one point: the way between them has no direction.
const SAME_POINT_MM: f64 = 1e-3;

/// One pass over a path in constant power (`M3`): the beam is at `S0` before the rapid move and before every stop, with a run-up and a run-out with the laser off, `lead` mm
/// long, before and after the burn and where the path turns back on itself. The corners inside the path are left as they are: the head slows there and burns more.
fn constant_pass(
    text: &mut String,
    points: &[(f64, f64)],
    closed: bool,
    power: f64,
    speed: f64,
    cfg: &LaserConfig,
) -> Result<(), LaserError> {
    let wrong = |code: &'static str, detail: String| LaserError { code, detail };
    let mut way: Vec<(f64, f64)> = Vec::with_capacity(points.len() + 1);
    for &(x, y) in points.iter().chain(points.first().filter(|_| closed)) {
        if way
            .last()
            .is_none_or(|&(a, b)| (x - a).hypot(y - b) >= SAME_POINT_MM)
        {
            way.push((x, y));
        }
    }
    if way.len() < 2 {
        return Err(wrong(
            "bad_operation",
            "a path of no length cannot be burnt with laser_mode m3".to_string(),
        ));
    }
    let lead = cfg.m3_run_up;
    let direction = |i: usize| {
        let (dx, dy) = (way[i + 1].0 - way[i].0, way[i + 1].1 - way[i].1);
        let l = dx.hypot(dy);
        (dx / l, dy / l)
    };
    let beside = |p: (f64, f64), d: (f64, f64), mm: f64| {
        let q = (p.0 + d.0 * mm, p.1 + d.1 * mm);
        if cfg_inside(cfg, q) {
            Ok(q)
        } else {
            Err(wrong(
                "outside_course",
                format!(
                    "laser_mode m3 needs a run-up of {} mm with the laser off (m3_run_up_mm) and it leaves the bed: move the drawing inwards or use m4",
                    num(lead)
                ),
            ))
        }
    };
    let xy = |p: (f64, f64)| format!("X{} Y{}", num(p.0), num(p.1));
    let first = way[0];
    let start = beside(first, direction(0), -lead)?;
    text.push_str(&format!(
        "G0 {}\nM3 S0\nG1 {} S0 F{}\n",
        xy(start),
        xy(first),
        num(speed)
    ));
    let last = way.len() - 2;
    let mut burning = false;
    for i in 0..=last {
        let end = way[i + 1];
        text.push_str(&format!("G1 {}", xy(end)));
        if !burning {
            text.push_str(&format!(" S{}", num(power)));
            burning = true;
        }
        text.push('\n');
        let d = direction(i);
        if i == last {
            text.push_str(&format!("G1 {} S0\n", xy(beside(end, d, lead)?)));
        } else {
            let next = direction(i + 1);
            if d.0 * next.0 + d.1 * next.1 < TURNS_BACK {
                let out = xy(beside(end, d, lead)?);
                let back = xy(beside(end, next, -lead)?);
                text.push_str(&format!("G1 {out} S0\n"));
                if back != out {
                    text.push_str(&format!("G1 {back} S0\n"));
                }
                text.push_str(&format!("G1 {} S0\n", xy(end)));
                burning = false;
            }
        }
    }
    text.push_str("M5\n");
    Ok(())
}

fn cfg_inside(cfg: &LaserConfig, point: (f64, f64)) -> bool {
    Limits::of(cfg).inside(point.0, point.1)
}

/// G-code from the paths and the operations of a vector request: `paths` are `{layer, points: [[x, y], ...], closed}` and each operation is `{layer, mode: cut|engrave,
/// power_pct, speed (mm/min), passes}`. The paths come in the request or, as the same JSON, in the text of the artifact it names. `laser_mode` is `m4` (the default,
/// dynamic power) or `m3` (constant power); any other value is refused. The tabs and the perforation of a cut are taken only with `vector_bridges`, the kerf and the
/// hatch only with `vector_shape` (`src/laser_shape.rs`), and a sub-layer is one more operation on its layer; anything else that would be left out is refused. The program
/// goes through the same reading as any other (the power limit, the feed limit, the bed), so a vector job is never looser than a G-code one.
///
/// `overrides` (with `on_excess`, `max_overrides` and `digest`) change the settings of single objects (`src/objects.rs`): an object is never given more power or less
/// speed than the operation that works it, whatever its override says.
pub fn vector_program(request: &Value, cfg: &LaserConfig) -> Result<String, LaserError> {
    vector_job(request, cfg).map(|made| made.text)
}

/// What a vector job made: the program, what was done with the settings of single objects when the request had them, what was done with the tabs and the perforation
/// and what with the kerf and the hatch when an operation asked for them.
struct Made {
    text: String,
    objects: Option<Value>,
    bridges: Option<Value>,
    shape: Option<Value>,
}

/// A path an operation works, with the settings it is worked with.
struct Worked {
    points: Vec<(f64, f64)>,
    closed: bool,
    pct: f64,
    speed: f64,
    passes: usize,
}

/// What was done with the kerf and the hatch of a vector job.
#[derive(Default)]
struct ShapeCount {
    asked: bool,
    kerfed: usize,
    open_on_line: usize,
    hatch_lines: usize,
    /// The points of the contours a kerf has moved.
    kerf_points: usize,
}

fn count_points(points: &mut usize, more: usize) -> Result<(), LaserError> {
    *points = points.saturating_add(more);
    if *points > MAX_POINTS {
        return Err(LaserError {
            code: "too_big",
            detail: "a vector job may have 100000 points at the most".to_string(),
        });
    }
    Ok(())
}

/// The lines of one fill of the closed paths that are worked with the same settings: a zigzag with the laser off between the runs, before the first one and after the
/// last one of each line, and no rapid move with the beam on in either mode.
#[allow(clippy::too_many_arguments)]
fn hatched(
    text: &mut String,
    rings: &[Vec<(f64, f64)>],
    hatch: crate::laser_shape::Hatch,
    constant: bool,
    like: &Worked,
    cfg: &LaserConfig,
    points: &mut usize,
    counted: &mut ShapeCount,
) -> Result<(), LaserError> {
    let mut sets = vec![hatch.angle];
    if hatch.cross {
        sets.push(hatch.angle + 90.0);
    }
    let lead = if constant {
        hatch.overscan.max(cfg.m3_run_up)
    } else {
        hatch.overscan
    };
    let power = num(cfg.max_s * like.pct / 100.0);
    let mode = if constant { "M3" } else { "M4" };
    let mut filled = Vec::new();
    for angle in sets {
        let lines = crate::laser_shape::hatch_lines(rings, angle, hatch.spacing)?;
        let runs: usize = lines.iter().map(Vec::len).sum();
        count_points(points, runs.saturating_mul(2).saturating_mul(like.passes))?;
        counted.hatch_lines += lines.len();
        filled.push((angle, lines));
    }
    // a shape thinner than the spacing gets no line: it is not left out in silence
    if filled.iter().all(|(_, lines)| lines.is_empty()) {
        return Err(LaserError {
            code: "bad_operation",
            detail: "hatch_spacing_mm is wider than the shapes: no line would fill them"
                .to_string(),
        });
    }
    for _ in 0..like.passes {
        for (angle, lines) in &filled {
            let (sin, cos) = angle.to_radians().sin_cos();
            for (k, runs) in lines.iter().enumerate() {
                let backwards = k % 2 == 1;
                let ordered: Vec<((f64, f64), (f64, f64))> = if backwards {
                    runs.iter().rev().map(|&(a, b)| (b, a)).collect()
                } else {
                    runs.clone()
                };
                let (Some(&(first, _)), Some(&(_, last))) = (ordered.first(), ordered.last())
                else {
                    continue;
                };
                let way = if backwards { (-cos, -sin) } else { (cos, sin) };
                let beside = |p: (f64, f64), mm: f64| {
                    let q = (p.0 + way.0 * mm, p.1 + way.1 * mm);
                    if cfg_inside(cfg, q) {
                        Ok(q)
                    } else {
                        Err(LaserError {
                            code: "outside_course",
                            detail: format!(
                                "the hatch needs {} mm with the laser off beside each line (overscan_mm, or m3_run_up_mm with m3) and it leaves the bed: move the drawing inwards",
                                num(lead)
                            ),
                        })
                    }
                };
                let xy = |p: (f64, f64)| format!("X{} Y{}", num(p.0), num(p.1));
                let start = beside(first, -lead)?;
                text.push_str(&format!("G0 {}\n{mode} S0\n", xy(start)));
                let mut feed = format!(" F{}", num(like.speed));
                let mut here = start;
                for &(from, to) in &ordered {
                    if (from.0 - here.0).hypot(from.1 - here.1) > 1e-9 {
                        text.push_str(&format!("G1 {} S0{feed}\n", xy(from)));
                        feed.clear();
                    }
                    text.push_str(&format!("G1 {} S{power}{feed}\n", xy(to)));
                    feed.clear();
                    here = to;
                }
                if lead > 0.0 {
                    text.push_str(&format!("G1 {} S0\n", xy(beside(last, lead)?)));
                }
                text.push_str("M5\n");
            }
        }
    }
    Ok(())
}

/// How many paths the tabs and the perforation of a vector job were applied to, and in how many pieces.
#[derive(Default)]
struct BridgeCount {
    asked: bool,
    paths: usize,
    whole: usize,
    pieces: usize,
}

/// One burnt part of a path, as the lines of the program: dynamic power (`M4`) or constant power (`M3`) with its run-up.
fn burn_piece(
    text: &mut String,
    pts: &[(f64, f64)],
    closed: bool,
    constant: bool,
    pct: f64,
    speed: f64,
    cfg: &LaserConfig,
) -> Result<(), LaserError> {
    if constant {
        let power = cfg.max_s * pct / 100.0;
        return constant_pass(text, pts, closed, power, speed, cfg);
    }
    text.push_str(&format!(
        "G0 X{} Y{}\nM4 S{}\n",
        num(pts[0].0),
        num(pts[0].1),
        num(cfg.max_s * pct / 100.0)
    ));
    for (i, (x, y)) in pts.iter().enumerate().skip(1) {
        if i == 1 {
            text.push_str(&format!("G1 X{} Y{} F{}\n", num(*x), num(*y), num(speed)));
        } else {
            text.push_str(&format!("G1 X{} Y{}\n", num(*x), num(*y)));
        }
    }
    if closed {
        text.push_str(&format!("G1 X{} Y{}\n", num(pts[0].0), num(pts[0].1)));
    }
    text.push_str("M5\n");
    Ok(())
}

/// [`vector_program`], and what was done with the settings of single objects and with the bridges when the request had them.
fn vector_job(request: &Value, cfg: &LaserConfig) -> Result<Made, LaserError> {
    let wrong = |code: &'static str, why: &str| LaserError {
        code,
        detail: why.to_string(),
    };
    let from_artifact: Option<Value> = request
        .get("artifact_text")
        .and_then(Value::as_str)
        .map(|t| {
            serde_json::from_str(t).map_err(|_| {
                wrong(
                    "bad_operation",
                    "the artifact is not the JSON of a vector job",
                )
            })
        })
        .transpose()?;
    let paths = request
        .get("paths")
        .or_else(|| from_artifact.as_ref().and_then(|a| a.get("paths")))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            wrong(
                "bad_operation",
                "a vector request has `paths` (or names an artifact that has them)",
            )
        })?;
    let operations = request
        .get("operations")
        .or_else(|| from_artifact.as_ref().and_then(|a| a.get("operations")))
        .and_then(Value::as_array)
        .filter(|o| !o.is_empty() && o.len() <= 64)
        .ok_or_else(|| {
            wrong(
                "bad_operation",
                "operations is a list of 1 to 64 operations",
            )
        })?;
    let in_artifact = from_artifact.as_ref();
    let asked = request.get("laser_mode");
    let kept = in_artifact.and_then(|a| a.get("laser_mode"));
    if asked.zip(kept).is_some_and(|(a, b)| a != b) {
        return Err(wrong(
            "bad_operation",
            "the request and its artifact name different values of laser_mode",
        ));
    }
    let constant = match asked.or(kept).map(Value::as_str) {
        None | Some(Some("m4")) => false,
        Some(Some("m3")) => true,
        Some(_) => return Err(wrong("bad_operation", "laser_mode is `m4` or `m3`")),
    };
    let levels: Vec<&Value> = std::iter::once(request).chain(in_artifact).collect();
    nothing_left_out(&levels, paths, operations, cfg)?;
    let objects = per_object(&levels, paths, operations, cfg)?;
    let mut counted = BridgeCount::default();
    let mut shaped = ShapeCount::default();
    let of = |place: usize| {
        objects
            .as_ref()
            .and_then(|o| o.paths.get(place))
            .and_then(Option::as_ref)
    };
    // the paths whose settings were taken up by an operation
    let mut worked = vec![false; paths.len()];
    let mut text = String::from("G21\nG90\n");
    let mut points = 0usize;
    for op in operations {
        let layer = op
            .get("layer")
            .and_then(Value::as_str)
            .ok_or_else(|| wrong("bad_operation", "an operation has the `layer` it works on"))?;
        match op.get("mode").and_then(Value::as_str) {
            Some("cut" | "engrave") => {}
            _ => return Err(wrong("bad_operation", "mode is `cut` or `engrave`")),
        }
        let pct = op
            .get("power_pct")
            .and_then(Value::as_f64)
            .filter(|p| *p > 0.0 && *p <= 100.0)
            .ok_or_else(|| {
                wrong(
                    "bad_operation",
                    "power_pct is a number above 0 and up to 100",
                )
            })?;
        let speed = op
            .get("speed")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0 && s.is_finite())
            .ok_or_else(|| wrong("bad_operation", "speed is a number of mm/min above 0"))?;
        let passes = match op.get("passes") {
            None => 1,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=100).contains(n))
                .ok_or_else(|| wrong("bad_operation", "passes is a whole number from 1 to 100"))?
                as usize,
        };
        // the tabs or the perforation of a cut (refused above while `laser_vector_bridges` is off)
        let bridges = crate::laser_bridges::Spec::of(
            op,
            op.get("mode").and_then(Value::as_str) == Some("cut"),
        )?;
        counted.asked |= bridges.is_some();
        // the kerf or the hatch (refused above while `laser_vector_shape` is off)
        let shape = crate::laser_shape::Shape::of(
            op,
            op.get("mode").and_then(Value::as_str) == Some("cut"),
        )?;
        shaped.asked |= shape.kerf.is_some() || shape.hatch.is_some();
        let mut work: Vec<Worked> = Vec::new();
        let mut used = 0usize;
        let wanted = layer.trim().to_lowercase();
        for (place, path) in paths.iter().enumerate() {
            let change = of(place);
            // an object moved to another layer is worked by the operations of that one only
            let here = match change.and_then(|c| c.layer.as_deref()) {
                Some(moved) => moved == wanted,
                None => path.get("layer").and_then(Value::as_str) == Some(layer),
            };
            if !here {
                continue;
            }
            let pts: Vec<(f64, f64)> = path
                .get("points")
                .and_then(Value::as_array)
                .and_then(|list| {
                    list.iter()
                        .map(|p| {
                            let a = p.as_array()?;
                            Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
                        })
                        .collect::<Option<Vec<_>>>()
                })
                .filter(|v| v.len() >= 2 && v.iter().all(|(x, y)| x.is_finite() && y.is_finite()))
                .ok_or_else(|| {
                    wrong(
                        "bad_operation",
                        "the points of a path are two or more [x, y] pairs",
                    )
                })?;
            let closed = path.get("closed").and_then(Value::as_bool).unwrap_or(false);
            used += 1;
            worked[place] = true;
            if change.is_some_and(|c| c.mode == Some("skip")) {
                continue;
            }
            // never more power nor less speed than the operation, also for a stroke that lies on another layer than the first of its object
            let pct = change.and_then(|c| c.power).map_or(pct, |w| w.min(pct));
            let speed = change.and_then(|c| c.speed).map_or(speed, |v| v.max(speed));
            let passes = change
                .and_then(|c| c.passes)
                .map_or(passes, |n| n.min(100) as usize);
            work.push(Worked {
                points: pts,
                closed,
                pct,
                speed,
                passes,
            });
        }
        // the engraving fills the closed shapes first, each set of the same settings on its own, and then follows the open paths
        if let Some(hatch) = shape.hatch {
            let mut done: Vec<(u64, u64, usize)> = Vec::new();
            for like in work.iter().filter(|w| w.closed) {
                let key = (like.pct.to_bits(), like.speed.to_bits(), like.passes);
                if done.contains(&key) {
                    continue;
                }
                done.push(key);
                let rings: Vec<Vec<(f64, f64)>> = work
                    .iter()
                    .filter(|w| w.closed)
                    .filter(|w| (w.pct.to_bits(), w.speed.to_bits(), w.passes) == key)
                    .map(|w| w.points.clone())
                    .collect();
                hatched(
                    &mut text,
                    &rings,
                    hatch,
                    constant,
                    like,
                    cfg,
                    &mut points,
                    &mut shaped,
                )?;
            }
            work.retain(|w| !w.closed);
        }
        // the kerf moves the closed contours of a cut; an open path is cut on the line
        if let Some(kerf) = shape.kerf {
            shaped.open_on_line += work.iter().filter(|w| !w.closed).count();
            let contours: Vec<Vec<(f64, f64)>> = work
                .iter()
                .filter(|w| w.closed)
                .map(|w| w.points.clone())
                .collect();
            let moved = crate::laser_shape::compensate(&contours, kerf, &mut shaped.kerf_points)?;
            shaped.kerfed += moved.len();
            let mut moved = moved.into_iter();
            let mut kept = Vec::with_capacity(work.len());
            for w in work {
                if !w.closed {
                    kept.push(w);
                    continue;
                }
                for points in moved.next().unwrap_or_default() {
                    kept.push(Worked {
                        points,
                        closed: true,
                        pct: w.pct,
                        speed: w.speed,
                        passes: w.passes,
                    });
                }
            }
            work = kept;
        }
        for Worked {
            points: pts,
            closed,
            pct,
            speed,
            passes,
        } in work
        {
            // the parts of the path that are burnt: the whole path, or the pieces the tabs or the perforation leave (a tab asked of an open path is cut whole)
            let parts: Vec<(Vec<(f64, f64)>, bool)> = match &bridges {
                Some(spec) if spec.takes(closed) => {
                    let pieces = crate::laser_bridges::split(&pts, closed, spec)?;
                    counted.paths += 1;
                    counted.pieces += pieces.len();
                    pieces.into_iter().map(|p| (p.points, p.closed)).collect()
                }
                Some(_) => {
                    counted.whole += 1;
                    vec![(pts, closed)]
                }
                None => vec![(pts, closed)],
            };
            count_points(
                &mut points,
                parts.iter().map(|(p, _)| p.len()).sum::<usize>() * passes,
            )?;
            for _ in 0..passes {
                for (piece, piece_closed) in &parts {
                    burn_piece(&mut text, piece, *piece_closed, constant, pct, speed, cfg)?;
                }
            }
        }
        // a layer whose objects were all moved away has nothing to do, which is not a mistake
        let moved_away = paths.iter().enumerate().any(|(place, p)| {
            p.get("layer").and_then(Value::as_str) == Some(layer)
                && of(place).is_some_and(|c| c.layer.is_some())
        });
        if used == 0 && !moved_away {
            return Err(wrong(
                "bad_operation",
                "no path is on the layer of an operation",
            ));
        }
    }
    let bridges = counted.asked.then(|| {
        serde_json::json!({
            "paths": counted.paths,
            "whole_paths": counted.whole,
            "pieces": counted.pieces,
        })
    });
    let shape = shaped.asked.then(|| {
        serde_json::json!({
            "kerfed_contours": shaped.kerfed,
            "open_paths_on_the_line": shaped.open_on_line,
            "hatch_lines": shaped.hatch_lines,
        })
    });
    let Some(objects) = objects else {
        return Ok(Made {
            text,
            objects: None,
            bridges,
            shape,
        });
    };
    // an override that no operation took up would be left out in silence
    if objects
        .paths
        .iter()
        .zip(&worked)
        .any(|(change, done)| !done && change.as_ref().is_some_and(|c| c.mode != Some("skip")))
    {
        return Err(wrong(
            "bad_operation",
            "an object with overrides is on a layer that no operation works",
        ));
    }
    if !text.contains("\nG1 ") {
        return Err(wrong(
            "bad_operation",
            "the overrides leave nothing to burn",
        ));
    }
    let applied = serde_json::json!({
        "applied": objects.count,
        "skipped": objects.skipped,
        "notes": objects.notes,
    });
    Ok(Made {
        text,
        objects: Some(applied),
        bridges,
        shape,
    })
}

// ---- the machines and their jobs -----------------------------------------------------------------------------------------------------

/// What a laser machine is at the moment.
#[derive(Debug, Clone, Default)]
struct MachineNow {
    latched: bool,
    x: f64,
    y: f64,
    s: f64,
    beam: bool,
}

struct LaserJob {
    machine: String,
    /// Where the head was taken to be when the job was analysed.
    start: (f64, f64),
    kind: &'static str,
    steps: Vec<Step>,
    cumulative: Vec<f64>,
    state: WorkState,
    clock: SimClock,
    rate: f64,
    latch_on_stop: bool,
    message: String,
    /// The lines that would be sent, as the job was checked.
    lines: Vec<String>,
    /// The job went to the real controller of the machine (`laser_grbl_jobs`): its progress is the lines the controller answered, not the clock.
    real: bool,
    real_done: usize,
    /// The highest `S` and the highest feed (mm/min) of the program as it was checked: what a live adjustment is measured against.
    planned_max_s: f64,
    planned_max_f: f64,
    /// What a live adjustment set, in percent of the planned power and speed (100 and 100 as planned).
    power_pct: f64,
    speed_pct: f64,
    /// The seconds of work done before the last change of speed (the simulated run goes on from there at the new speed).
    work_base: f64,
    /// The overrides of a real controller were moved away from 100: they go back to 100 when the job ends.
    reset_due: bool,
}

impl LaserJob {
    fn work_s(&self) -> f64 {
        self.work_base + self.clock.work_s(self.rate * self.speed_pct / 100.0)
    }

    fn done(&self) -> usize {
        match self.state {
            WorkState::Queued => 0,
            WorkState::Done => self.steps.len(),
            _ if self.real => self.real_done.min(self.steps.len()),
            _ => finished_items(&self.cumulative, self.work_s()),
        }
    }
}

/// The least percent a live adjustment may ask for, and the most (the real-time overrides of GRBL go from 10 to 200 percent).
pub const ADJUST_FLOOR_PCT: f64 = 10.0;
pub const ADJUST_CEIL_PCT: f64 = 200.0;

/// Where a live adjustment may go, in percent of the planned power and speed of the job.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdjustBounds {
    pub power_min: f64,
    pub power_max: f64,
    pub speed_min: f64,
    pub speed_max: f64,
}

impl AdjustBounds {
    pub fn to_json(&self) -> Value {
        json!({
            "power_pct": {"min": self.power_min, "max": self.power_max},
            "speed_pct": {"min": self.speed_min, "max": self.speed_max},
        })
    }
}

/// The bounds of a live adjustment of a job whose program asks `planned_max_s` of power and `planned_max_f` mm/min of feed at the most. The power never goes over what the
/// server allows (`live_power_max`, 100 by default: it only lowers) nor over the power limit of the machine, whatever the job planned; the speed never goes under what the server
/// allows (`live_speed_min`, 100 by default: it only raises, because a slower head burns more) nor over the feed limit of the machine.
pub fn adjust_bounds(cfg: &LaserConfig, planned_max_s: f64, planned_max_f: f64) -> AdjustBounds {
    let by_power = if planned_max_s > 0.0 {
        cfg.limit_s() / planned_max_s * 100.0
    } else {
        100.0
    };
    let by_feed = if planned_max_f > 0.0 {
        cfg.max_feed / planned_max_f * 100.0
    } else {
        100.0
    };
    let whole = |v: f64| (v + 1e-6).floor();
    AdjustBounds {
        power_min: ADJUST_FLOOR_PCT,
        power_max: whole(cfg.live_power_max.min(by_power).min(ADJUST_CEIL_PCT))
            .max(ADJUST_FLOOR_PCT),
        speed_min: cfg.live_speed_min.clamp(ADJUST_FLOOR_PCT, 100.0),
        speed_max: whole(by_feed.min(ADJUST_CEIL_PCT)).max(ADJUST_FLOOR_PCT),
    }
}

/// Reads `{"power_pct": n, "speed_pct": n}`: whole percents of what the job was planned with, one of them or both, and nothing else.
fn read_adjust(body: &Value) -> PluginResult<(Option<f64>, Option<f64>)> {
    let map = body.as_object().ok_or_else(|| {
        PluginError::Bad(
            "the body is {\"power_pct\", \"speed_pct\"}: percent of what the job was planned with"
                .into(),
        )
    })?;
    if let Some(other) = map
        .keys()
        .find(|k| !matches!(k.as_str(), "power_pct" | "speed_pct"))
    {
        return Err(PluginError::Bad(format!(
            "{other} is not part of an adjustment: it has power_pct and speed_pct"
        )));
    }
    let get = |key: &str| -> PluginResult<Option<f64>> {
        match map.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(v) => v
                .as_f64()
                .filter(|n| n.is_finite() && n.fract() == 0.0)
                .map(Some)
                .ok_or_else(|| {
                    PluginError::Bad(format!(
                        "{key} is a whole number of percent of what the job was planned with"
                    ))
                }),
        }
    };
    let (power, speed) = (get("power_pct")?, get("speed_pct")?);
    if power.is_none() && speed.is_none() {
        return Err(PluginError::Bad(
            "an adjustment has power_pct, speed_pct or both".into(),
        ));
    }
    Ok((power, speed))
}

/// What a live adjustment did.
#[derive(Debug, Clone, PartialEq)]
pub struct Adjusted {
    pub job: String,
    pub power_pct: f64,
    pub speed_pct: f64,
    /// What they were before.
    pub from_power_pct: f64,
    pub from_speed_pct: f64,
    /// The job is on a real controller: the change has to go to it as real-time overrides.
    pub real: bool,
    pub bounds: AdjustBounds,
}

fn adjust_off() -> PluginError {
    PluginError::Coded(
        "laser_adjust_off",
        "the adjustment of a job that runs is off: set laser_live_adjust = true in server.cfg"
            .into(),
    )
}

/// `kind` is `most` or `least`: the bound of the adjustment that the asked value is past.
fn adjust_limit(what: &str, asked: f64, kind: &str, bound: f64) -> PluginError {
    PluginError::Coded(
        "laser_adjust_limit",
        format!(
            "{what} of {} percent is not allowed: the {kind} for this job is {} percent of what it was planned with (the limits of the server and of the machine)",
            num(asked),
            num(bound)
        ),
    )
}

/// The laser machines of the server: their jobs and what each one is now.
#[derive(Default)]
pub struct LaserEngine {
    jobs: Mutex<HashMap<String, LaserJob>>,
    now: Mutex<HashMap<String, MachineNow>>,
    /// The last reading of the inputs each machine sent, and when it came.
    readings: Mutex<HashMap<String, (Inputs, std::time::Instant)>>,
    /// The latched machines on the disk.
    latches: Latches,
}

/// The refusal of a job on a machine that an emergency stop latched.
pub(crate) fn estop_latched() -> PluginError {
    PluginError::from(LaserError {
        code: "laser_estop_latched",
        detail: "an emergency stop latched the machine: an administrator has to release it (POST .../laser/release)".into(),
    })
}

/// The refusal of a job whose machine has its head elsewhere than where the job was analysed from.
pub(crate) fn position_changed(detail: String) -> PluginError {
    PluginError::from(LaserError {
        code: "laser_position_changed",
        detail,
    })
}

fn lost() -> PluginError {
    PluginError::Failed("the laser machine lost the job (the server restarted)".into())
}

fn missing() -> PluginError {
    PluginError::Bad("the job is not there".into())
}

fn text_of(request: &Value) -> PluginResult<String> {
    request
        .get("text")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| PluginError::Bad("a gcode request has the program in `text`".into()))
}

impl LaserEngine {
    /// Takes up the latches kept by the server that ran before, and keeps them from now on.
    pub fn restore_latches(&self, data_dir: &std::path::Path) -> std::io::Result<()> {
        for machine in self.latches.open(data_dir, "laser")?.into_keys() {
            self.now.locked().entry(machine).or_default().latched = true;
        }
        Ok(())
    }

    fn keep_latches(&self) {
        self.latches.keep(|| {
            self.now
                .locked()
                .iter()
                .filter(|(_, m)| m.latched)
                .map(|(id, _)| (id.clone(), "emergency stop".to_string()))
                .collect()
        });
    }

    /// Whether a job is running or held on the machine.
    pub fn busy(&self, machine: &str) -> bool {
        self.jobs
            .locked()
            .values()
            .any(|j| j.machine == machine && j.state.active())
    }

    /// [`Self::latched`] without waiting: `None` when another thread holds the lock.
    pub fn try_latched(&self, machine: &str) -> Option<bool> {
        let held = match self.now.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        Some(held.get(machine).is_some_and(|m| m.latched))
    }

    /// Where the head was taken to be when the job was analysed.
    pub fn analysed_from(&self, native_id: &str) -> Option<(f64, f64)> {
        self.jobs.locked().get(native_id).map(|j| j.start)
    }

    /// Takes the position the controller of the machine reports for where its head is: the next job is analysed from there.
    pub fn adopt_position(&self, machine: &str, (x, y): (f64, f64)) {
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        rt.x = x;
        rt.y = y;
    }

    /// [`Self::adopt_position`] for a job on the controller that was not sent because the head was elsewhere; only once, before the job is taken as ended.
    pub fn adopt_for(&self, native_id: &str, found: (f64, f64)) {
        let machine = self
            .jobs
            .locked()
            .get(native_id)
            .filter(|j| !j.state.finished())
            .map(|j| j.machine.clone());
        if let Some(machine) = machine {
            self.adopt_position(&machine, found);
        }
    }

    /// Whether the machine is latched by an emergency stop.
    /// Latches the machine until it is released: an emergency stop does it with or without a job.
    pub fn latch(&self, machine: &str) {
        self.now
            .locked()
            .entry(machine.to_string())
            .or_default()
            .latched = true;
        self.keep_latches();
    }

    pub fn latched(&self, machine: &str) -> bool {
        self.now.locked().get(machine).is_some_and(|m| m.latched)
    }

    /// Keeps a reading of the inputs the machine sent (its node or controller): the enclosure, the air assist and the focus as they are now.
    pub fn record_inputs(&self, machine: &str, inputs: Inputs) -> Value {
        self.readings
            .locked()
            .insert(machine.to_string(), (inputs, std::time::Instant::now()));
        json!({
            "enclosure_closed": inputs.enclosure_closed, "air_assist_on": inputs.air_assist_on, "focused": inputs.focused,
        })
    }

    /// Puts in `cfg` the inputs in force: with `interlock_source = live` the last reading if it is not older than `interlock_max_age_s`, and otherwise the enclosure
    /// open, the air assist off and the head not focused (no reading is no permission); with `simulator`, the settings as they are.
    pub fn resolve_inputs(&self, machine: &str, cfg: &mut LaserConfig) {
        self.resolve_inputs_at(machine, cfg, std::time::Instant::now());
    }

    fn resolve_inputs_at(&self, machine: &str, cfg: &mut LaserConfig, now: std::time::Instant) {
        if !cfg.interlock_live {
            cfg.inputs_from = "settings";
            return;
        }
        let fresh = self.readings.locked().get(machine).and_then(|(r, at)| {
            (now.saturating_duration_since(*at).as_secs_f64() <= cfg.interlock_max_age_s)
                .then_some(*r)
        });
        match fresh {
            Some(r) => {
                cfg.enclosure_closed = r.enclosure_closed;
                cfg.air_assist_on = r.air_assist_on;
                cfg.focused = r.focused;
                cfg.inputs_from = "reading";
            }
            None => {
                cfg.enclosure_closed = false;
                cfg.air_assist_on = false;
                cfg.focused = false;
                cfg.inputs_from = "missing";
            }
        }
    }

    /// What a client sees of the machine besides its state: the latch, where the head and the beam are, and the limits in force.
    pub fn detail(&self, machine: &str, cfg: &LaserConfig) -> Value {
        let now = self.now.locked().get(machine).cloned().unwrap_or_default();
        json!({
            "inputs": {
                "source": if cfg.interlock_live { "live" } else { "simulator" },
                "from": cfg.inputs_from,
                "enclosure_closed": cfg.enclosure_closed, "air_assist_on": cfg.air_assist_on, "focused": cfg.focused,
                "max_age_s": cfg.interlock_max_age_s,
            },
            "estop_latched": now.latched,
            "position_mm": { "x": now.x, "y": now.y },
            "beam_on": now.beam,
            "power": {
                "s": now.s, "max_s": cfg.max_s, "limit_s": cfg.limit_s(),
                "limit_pct": cfg.power_limit_pct,
                "over_limit": if cfg.over_limit == OverLimit::Clamp { "clamp" } else { "reject" },
            },
            "bed_mm": { "x": cfg.bed_x, "y": cfg.bed_y },
            "max_feed_mm_min": cfg.max_feed,
            "latch_on_stop": cfg.latch_on_stop,
        })
    }

    pub fn prepare(
        &self,
        machine: &str,
        cfg: &LaserConfig,
        request: &Value,
    ) -> PluginResult<Prepared> {
        let kind = request.get("kind").and_then(Value::as_str).unwrap_or("");
        let limits = Limits::of(cfg);
        let latched = self.latched(machine);
        let start = {
            let now = self.now.locked();
            now.get(machine).map_or((0.0, 0.0), |m| (m.x, m.y))
        };
        if latched {
            return Err(estop_latched());
        }
        cfg.guard(kind != "test_fire")?;
        let mut objects: Option<Value> = None;
        let mut bridges: Option<Value> = None;
        let mut shape: Option<Value> = None;
        let (kind_name, analysis): (&'static str, Analysis) =
            match kind {
                "gcode" => {
                    let scale = match request.get("power_scale_pct") {
                        None => 100.0,
                        Some(v) => v
                            .as_f64()
                            .filter(|p| (1.0..=100.0).contains(p))
                            .ok_or_else(|| {
                                PluginError::Bad("power_scale_pct is a number from 1 to 100".into())
                            })?,
                    };
                    ("gcode", analyze(&text_of(request)?, &limits, start, scale)?)
                }
                "test_fire" => {
                    let pct = request
                        .get("power_pct")
                        .and_then(Value::as_f64)
                        .filter(|p| *p > 0.0 && *p <= 100.0)
                        .ok_or_else(|| {
                            PluginError::Bad("power_pct is a number above 0 and up to 100".into())
                        })?;
                    let seconds = request
                        .get("seconds")
                        .and_then(Value::as_f64)
                        .filter(|s| (0.01..=cfg.test_fire_max_s).contains(s))
                        .ok_or_else(|| {
                            PluginError::Bad(format!(
                                "seconds is a number from 0.01 to {} (test_fire_max_s)",
                                num(cfg.test_fire_max_s)
                            ))
                        })?;
                    let program = format!(
                        "G21\nG90\nM3 S{}\nG4 P{}\nM5\n",
                        num(cfg.max_s * pct / 100.0),
                        num(seconds)
                    );
                    let made = analyze_test_fire(&program, &limits, start)?;
                    if pct > cfg.test_fire_max_pct {
                        return Err(LaserError {
                            code: "test_fire_refused",
                            detail: format!(
                                "a test fire may use {} percent at the most (test_fire_max_pct)",
                                num(cfg.test_fire_max_pct)
                            ),
                        }
                        .into());
                    }
                    ("test_fire", made)
                }
                "vector" => {
                    let made = vector_job(request, cfg)?;
                    objects = made.objects;
                    bridges = made.bridges;
                    shape = made.shape;
                    ("vector", analyze(&made.text, &limits, start, 100.0)?)
                }
                "rearm" => {
                    return Err(PluginError::Bad(
                        "the latch of an emergency stop is released with POST .../laser/release (administrator)".into(),
                    ))
                }
                _ => return Err(PluginError::Bad(
                    "the request has to be {\"kind\": \"gcode\" | \"vector\" | \"test_fire\", ...}"
                        .into(),
                )),
            };
        let native_id = crate::ids::new(crate::ids::Kind::Work);
        let mut view = view_of(kind_name, &analysis, &limits);
        if let Some(applied) = objects {
            view["objects"] = applied;
        }
        if let Some(done) = bridges {
            view["bridges"] = done;
        }
        if let Some(done) = shape {
            view["shape"] = done;
        }
        let cumulative: Vec<f64> = analysis.steps.iter().map(|s| s.t).collect();
        self.jobs.locked().insert(
            native_id.clone(),
            LaserJob {
                machine: machine.to_string(),
                start,
                kind: kind_name,
                steps: analysis.steps,
                cumulative,
                state: WorkState::Queued,
                clock: SimClock::new(),
                rate: cfg.sim_rate,
                latch_on_stop: cfg.latch_on_stop,
                message: String::new(),
                lines: analysis.lines,
                real: false,
                real_done: 0,
                planned_max_s: analysis.max_s_seen,
                planned_max_f: analysis.max_feed_seen,
                power_pct: 100.0,
                speed_pct: 100.0,
                work_base: 0.0,
                reset_due: false,
            },
        );
        Ok(Prepared { native_id, view })
    }

    /// Reads a program as a job would, but refuses power over the limit also on a machine set to `clamp`: a file from a phone is never changed to fit.
    pub fn check_unclamped(
        &self,
        machine: &str,
        cfg: &LaserConfig,
        text: &str,
    ) -> PluginResult<()> {
        let start = self
            .now
            .locked()
            .get(machine)
            .map_or((0.0, 0.0), |m| (m.x, m.y));
        let limits = Limits {
            clamp: false,
            ..Limits::of(cfg)
        };
        analyze(text, &limits, start, 100.0)?;
        Ok(())
    }

    pub fn start(&self, machine: &str, native_id: &str) -> PluginResult<()> {
        self.begin(machine, native_id, false).map(drop)
    }

    /// Starts a job that goes to the real controller: as [`Self::start`], and gives its lines, as they were checked. Refused on a latched machine, and then nothing of
    /// the job changes.
    pub fn start_real(&self, machine: &str, native_id: &str) -> PluginResult<Vec<String>> {
        self.begin(machine, native_id, true)
    }

    /// The start of a job; the lines it gives are the ones of a job that goes to the controller.
    fn begin(&self, machine: &str, native_id: &str, real: bool) -> PluginResult<Vec<String>> {
        let mut jobs = self.jobs.locked();
        if jobs
            .values()
            .any(|j| j.machine == machine && j.state.active())
        {
            return Err(PluginError::Busy);
        }
        let job = jobs.get_mut(native_id).ok_or_else(missing)?;
        if job.state != WorkState::Queued {
            return Err(PluginError::NotInState);
        }
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        if rt.latched {
            return Err(estop_latched());
        }
        job.state = WorkState::Running;
        job.real = real;
        job.clock.run();
        Ok(if real { job.lines.clone() } else { Vec::new() })
    }

    /// Whether a job started by [`Self::start_real`] may still be handed to the link: no stop ended it and its machine is not latched.
    pub fn may_send(&self, native_id: &str) -> bool {
        let jobs = self.jobs.locked();
        let Some(job) = jobs.get(native_id) else {
            return false;
        };
        job.state == WorkState::Running && !self.latched(&job.machine)
    }

    /// Puts back in the queue a job started by [`Self::start_real`] that the link did not take; a job that a stop ended stays ended.
    pub fn not_sent(&self, native_id: &str) {
        let mut jobs = self.jobs.locked();
        if let Some(job) = jobs.get_mut(native_id) {
            if job.state == WorkState::Running {
                job.clock.hold();
                job.state = WorkState::Queued;
                job.real = false;
            }
        }
    }

    pub fn pause(&self, native_id: &str) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs.get_mut(native_id).ok_or_else(missing)?;
        if job.state != WorkState::Running {
            return Err(PluginError::NotInState);
        }
        job.clock.hold();
        job.state = WorkState::Paused;
        let mut now = self.now.locked();
        if let Some(rt) = now.get_mut(&job.machine) {
            rt.beam = false;
        }
        Ok(())
    }

    pub fn resume(&self, native_id: &str) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs.get_mut(native_id).ok_or_else(missing)?;
        if job.state != WorkState::Paused {
            return Err(PluginError::NotInState);
        }
        job.clock.run();
        job.state = WorkState::Running;
        Ok(())
    }

    /// The emergency stop: the job ends at once, the beam goes off and the machine is latched when its settings say so.
    pub fn stop(&self, native_id: &str) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs.get_mut(native_id).ok_or_else(missing)?;
        if !job.state.active() {
            return Err(PluginError::NotInState);
        }
        let done = job.done();
        job.clock.hold();
        job.state = WorkState::Cancelled;
        let latch = job.latch_on_stop;
        job.message = if latch {
            "emergency stop: the machine is latched until an administrator releases it".into()
        } else {
            "stopped".into()
        };
        let mut now = self.now.locked();
        let rt = now.entry(job.machine.clone()).or_default();
        if done > 0 {
            if let Some(step) = job.steps.get(done - 1) {
                rt.x = step.x;
                rt.y = step.y;
            }
        }
        rt.s = 0.0;
        rt.beam = false;
        if latch {
            rt.latched = true;
        }
        drop(now);
        drop(jobs);
        self.keep_latches();
        Ok(())
    }

    /// Whether the inputs of the machine let the job start now (the enclosure may have been opened since it was prepared).
    pub fn check_start(&self, native_id: &str, cfg: &LaserConfig) -> PluginResult<()> {
        let kind = self.jobs.locked().get(native_id).map(|j| j.kind);
        match kind {
            Some(kind) => cfg.guard(kind != "test_fire").map_err(PluginError::from),
            None => Ok(()),
        }
    }

    /// The enclosure opened while the job runs: when the machine says so, the job ends at once and the machine is latched. With live inputs a reading that stopped
    /// coming counts as an open enclosure.
    pub fn door_opened(&self, native_id: &str, cfg: &LaserConfig) -> bool {
        if !(cfg.latch_on_door_open && cfg.require_enclosure_closed && !cfg.enclosure_closed) {
            return false;
        }
        let mut jobs = self.jobs.locked();
        let Some(job) = jobs.get_mut(native_id) else {
            return false;
        };
        if !job.state.active() {
            return false;
        }
        job.clock.hold();
        job.state = WorkState::Cancelled;
        job.message =
            "the enclosure was opened: the machine is latched until an administrator releases it"
                .into();
        let mut now = self.now.locked();
        let rt = now.entry(job.machine.clone()).or_default();
        rt.s = 0.0;
        rt.beam = false;
        rt.latched = true;
        drop(now);
        drop(jobs);
        self.keep_latches();
        true
    }

    /// Changes the power and the speed of the job that runs or is held on the machine, in whole percents of what the job was planned with. It is refused while the server does
    /// not allow it (`laser_adjust_off`), while the machine is latched, when no job runs or is held (`not_in_state`) and when a value is past what the server allows or past
    /// what the machine can take (`laser_adjust_limit`, see [`adjust_bounds`]). A value that is not asked stays as it is. The simulated run goes on at the new speed from where
    /// it was; a job on a real controller has the change sent to it by the plugin as real-time overrides.
    pub fn adjust(&self, machine: &str, cfg: &LaserConfig, body: &Value) -> PluginResult<Adjusted> {
        if !cfg.live_adjust {
            return Err(adjust_off());
        }
        if self.latched(machine) {
            return Err(estop_latched());
        }
        let (want_power, want_speed) = read_adjust(body)?;
        let mut jobs = self.jobs.locked();
        let Some((id, job)) = jobs
            .iter_mut()
            .find(|(_, j)| j.machine == machine && j.state.active())
        else {
            return Err(PluginError::NotInState);
        };
        let id = id.clone();
        let bounds = adjust_bounds(cfg, job.planned_max_s, job.planned_max_f);
        for (what, asked) in [("power_pct", want_power), ("speed_pct", want_speed)] {
            if asked.is_some_and(|v| v < ADJUST_FLOOR_PCT) {
                return Err(PluginError::Bad(format!(
                    "{what} is from {} percent: to stop a job use the pause or the emergency stop",
                    num(ADJUST_FLOOR_PCT)
                )));
            }
        }
        let power = want_power.unwrap_or(job.power_pct);
        let speed = want_speed.unwrap_or(job.speed_pct);
        if want_power.is_some() && power > bounds.power_max {
            return Err(adjust_limit("power_pct", power, "most", bounds.power_max));
        }
        if want_speed.is_some() && speed > bounds.speed_max {
            return Err(adjust_limit("speed_pct", speed, "most", bounds.speed_max));
        }
        if want_speed.is_some() && speed < bounds.speed_min {
            return Err(adjust_limit("speed_pct", speed, "least", bounds.speed_min));
        }
        let (from_power_pct, from_speed_pct) = (job.power_pct, job.speed_pct);
        if !job.real && (speed - job.speed_pct).abs() > 1e-9 {
            // the work done so far is kept and the rest goes at the new speed
            let running = job.clock.running();
            job.work_base = job.work_s();
            job.clock = SimClock::new();
            if running {
                job.clock.run();
            }
        }
        job.power_pct = power;
        job.speed_pct = speed;
        if job.real && ((power - 100.0).abs() > 1e-9 || (speed - 100.0).abs() > 1e-9) {
            job.reset_due = true;
        }
        Ok(Adjusted {
            job: id,
            power_pct: power,
            speed_pct: speed,
            from_power_pct,
            from_speed_pct,
            real: job.real,
            bounds,
        })
    }

    /// Puts a job back where its adjustment was (the change could not be sent to the real controller, so the job is as it was).
    pub fn restore_adjust(&self, native_id: &str, power_pct: f64, speed_pct: f64) {
        if let Some(job) = self.jobs.locked().get_mut(native_id) {
            job.power_pct = power_pct;
            job.speed_pct = speed_pct;
        }
    }

    /// Whether the overrides of the real controller have to go back to 100 percent now: the job ended and had moved them. Said once.
    pub fn take_override_reset(&self, native_id: &str) -> bool {
        let mut jobs = self.jobs.locked();
        match jobs.get_mut(native_id) {
            Some(job) if job.reset_due && job.state.finished() => {
                job.reset_due = false;
                true
            }
            _ => false,
        }
    }

    /// What a live adjustment may be for the machine now, for the detail of the machine: whether it is on and the bounds of the job that runs or is held.
    pub fn adjust_view(&self, machine: &str, cfg: &LaserConfig) -> Value {
        let jobs = self.jobs.locked();
        let active = jobs
            .iter()
            .find(|(_, j)| j.machine == machine && j.state.active());
        let (job, now, bounds) = match active {
            Some((id, j)) => (
                Some(id.clone()),
                json!({"power_pct": j.power_pct, "speed_pct": j.speed_pct}),
                Some(adjust_bounds(cfg, j.planned_max_s, j.planned_max_f)),
            ),
            None => (None, Value::Null, None),
        };
        json!({
            "enabled": cfg.live_adjust,
            "job": job,
            "now": now,
            "bounds": bounds.map(|b| b.to_json()),
        })
    }

    /// An administrator looked at the machine: the latch of the emergency stop is released.
    pub fn release(&self, machine: &str) -> Value {
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        let was = rt.latched;
        rt.latched = false;
        drop(now);
        self.keep_latches();
        json!({ "released": was, "estop_latched": false })
    }

    /// A short pulse at `power_pct` for `seconds`, to focus: refused while a job runs or the machine is latched, with the same limits as a test fire job. Nothing is left
    /// behind: the pulse is over when the answer comes.
    pub fn test_fire(&self, machine: &str, cfg: &LaserConfig, body: &Value) -> PluginResult<Value> {
        if self.latched(machine) {
            return Err(estop_latched());
        }
        if self.busy(machine) {
            return Err(PluginError::Busy);
        }
        cfg.guard(false)?;
        let pct = body
            .get("power_pct")
            .and_then(Value::as_f64)
            .filter(|p| *p > 0.0 && *p <= 100.0)
            .ok_or_else(|| {
                PluginError::Bad("power_pct is a number above 0 and up to 100".into())
            })?;
        let seconds = match body.get("seconds") {
            None => 0.05_f64.min(cfg.test_fire_max_s),
            Some(v) => v
                .as_f64()
                .filter(|s| (0.01..=cfg.test_fire_max_s).contains(s))
                .ok_or_else(|| {
                    PluginError::Bad(format!(
                        "seconds is a number from 0.01 to {} (test_fire_max_s)",
                        num(cfg.test_fire_max_s)
                    ))
                })?,
        };
        if pct > cfg.power_limit_pct {
            return Err(LaserError {
                code: "laser_power_limit",
                detail: format!(
                    "{} percent is over the limit of the machine ({})",
                    num(pct),
                    num(cfg.power_limit_pct)
                ),
            }
            .into());
        }
        if pct > cfg.test_fire_max_pct {
            return Err(LaserError {
                code: "test_fire_refused",
                detail: format!(
                    "a test fire may use {} percent at the most (test_fire_max_pct)",
                    num(cfg.test_fire_max_pct)
                ),
            }
            .into());
        }
        Ok(
            json!({ "fired": true, "power_pct": pct, "seconds": seconds, "s": cfg.max_s * pct / 100.0 }),
        )
    }

    pub fn status(&self, native_id: &str) -> PluginResult<PluginStatus> {
        let mut jobs = self.jobs.locked();
        let job = jobs.get_mut(native_id).ok_or_else(lost)?;
        if job.state == WorkState::Running && !job.real && job.done() >= job.steps.len() {
            job.clock.hold();
            job.state = WorkState::Done;
        }
        let done = job.done();
        if job.state.active() || job.state == WorkState::Done {
            let mut now = self.now.locked();
            let rt = now.entry(job.machine.clone()).or_default();
            if let Some(step) = done.checked_sub(1).and_then(|i| job.steps.get(i)) {
                rt.x = step.x;
                rt.y = step.y;
                // the power a live adjustment set is the one the head shows (never above the planned one unless the server allowed it, and never above the limit)
                rt.s = step.s * job.power_pct / 100.0;
                rt.beam = step.beam && job.state == WorkState::Running;
            }
            if job.state == WorkState::Done {
                rt.s = 0.0;
                rt.beam = false;
            }
        }
        Ok(PluginStatus {
            state: job.state,
            done: done as u64,
            total: job.steps.len() as u64,
            message: job.message.clone(),
        })
    }

    /// The job that runs or is held on the machine, if there is one.
    pub fn active_on(&self, machine: &str) -> Option<String> {
        self.jobs
            .locked()
            .iter()
            .find(|(_, j)| j.machine == machine && j.state.active())
            .map(|(id, _)| id.clone())
    }

    /// Follows a job on the real controller: the lines it answered and, once it ended, how. A job that failed after something was sent latches the machine
    /// when its settings say so, as an emergency stop does.
    pub fn follow_real(
        &self,
        native_id: &str,
        acked: usize,
        end: Option<(WorkState, String, bool)>,
    ) {
        let mut jobs = self.jobs.locked();
        let Some(job) = jobs.get_mut(native_id) else {
            return;
        };
        if !job.real || job.state.finished() {
            return;
        }
        job.real_done = acked;
        let Some((state, message, sent)) = end else {
            return;
        };
        job.state = state;
        job.message = message;
        job.clock.hold();
        let mut now = self.now.locked();
        let rt = now.entry(job.machine.clone()).or_default();
        rt.s = 0.0;
        rt.beam = false;
        if state == WorkState::Failed && sent && job.latch_on_stop {
            rt.latched = true;
        }
        drop(now);
        drop(jobs);
        self.keep_latches();
    }

    pub fn discard(&self, native_id: &str) {
        self.jobs.locked().remove(native_id);
    }
}

/// What a client draws and reads of a job that was prepared.
fn view_of(kind: &str, a: &Analysis, lim: &Limits) -> Value {
    let stride = a.steps.len().div_ceil(PREVIEW_POINTS).max(1);
    let path: Vec<Value> = a
        .steps
        .iter()
        .step_by(stride)
        .map(|s| json!([round2(s.x), round2(s.y), u8::from(s.beam)]))
        .collect();
    let cut_box = a
        .cut_box
        .map(|(x0, y0, x1, y1)| json!({"min_x": x0, "min_y": y0, "max_x": x1, "max_y": y1}));
    json!({
        "kind": kind,
        "lines": a.lines.len(),
        "length_mm": round2(a.length_mm),
        "cut_mm": round2(a.cut_mm),
        "estimate_s": round2(a.total_s),
        "max_s": a.max_s_seen,
        "limit_s": lim.limit_s,
        "clamped": a.clamped,
        "beam_off_added": a.beam_off_added,
        "cut_box": cut_box,
        "path": path,
    })
}

fn round2(v: f64) -> f64 {
    (v * 100.0).round() / 100.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lim() -> Limits {
        Limits::of(&LaserConfig::default())
    }

    fn ok(text: &str) -> Analysis {
        analyze(text, &lim(), (0.0, 0.0), 100.0).unwrap()
    }

    fn err(text: &str) -> LaserError {
        analyze(text, &lim(), (0.0, 0.0), 100.0).unwrap_err()
    }

    #[test]
    fn a_square_is_read_with_its_length_its_time_and_its_box() {
        let a = ok("G21 G90\nM4 S300\nG0 X10 Y10\nG1 X30 Y10 F600\nG1 X30 Y30\nG1 X10 Y30\nG1 X10 Y10\nM5\n");
        assert_eq!(a.lines.len(), 8);
        assert!((a.cut_mm - 80.0).abs() < 1e-6, "{}", a.cut_mm);
        assert!((a.length_mm - (200.0f64.sqrt() + 80.0)).abs() < 1e-6);
        // 80 mm at 10 mm/s and the rapid move at 200 mm/s
        assert!((a.total_s - (8.0 + 200.0f64.sqrt() / 200.0)).abs() < 1e-6);
        assert_eq!(a.cut_box, Some((10.0, 10.0, 30.0, 30.0)));
        assert!(!a.beam_off_added);
        assert_eq!(a.max_s_seen, 300.0);
        assert_eq!(a.steps.len(), a.lines.len());
        assert!(a.steps.windows(2).all(|w| w[0].t <= w[1].t));
    }

    #[test]
    fn the_lines_are_written_again_from_the_words_and_the_comments_go() {
        let a = ok("; header\n(note) g1 x1.50 y2 f100 ; tail\n%\nN10 G1 X3\n");
        assert_eq!(a.lines, vec!["G1 X1.5 Y2 F100", "G1 X3"]);
    }

    #[test]
    fn power_over_the_limit_is_refused_by_default_with_its_own_code() {
        // the default limit is 40 percent of S1000
        assert!(analyze("M4 S400\nG1 X1 F100", &lim(), (0.0, 0.0), 100.0).is_ok());
        let e = err("M4 S401\nG1 X1 F100");
        assert_eq!(e.code, "laser_power_limit");
        assert!(e.detail.contains("line 1"), "{}", e.detail);
        // S on its own line, before the beam is on, counts too
        assert_eq!(err("G1 F100\nS900\nM3").code, "laser_power_limit");
    }

    #[test]
    fn a_machine_set_to_clamp_cuts_the_power_to_the_limit_and_counts_it() {
        let mut l = lim();
        l.clamp = true;
        let a = analyze("M4 S900\nG1 X5 F100\nS100\nG1 X6", &l, (0.0, 0.0), 100.0).unwrap();
        assert_eq!(a.lines[0], "M4 S400");
        assert_eq!(a.clamped, 1);
        assert_eq!(a.max_s_seen, 400.0);
    }

    #[test]
    fn the_scale_of_power_lowers_every_s_and_never_raises_it() {
        let a = analyze("M4 S200\nG1 X5 F100", &lim(), (0.0, 0.0), 50.0).unwrap();
        assert_eq!(a.lines[0], "M4 S100");
        // the scale is applied before the limit: S900 at 50 percent is S450, still over
        let e = analyze("M4 S900\nG1 X5 F100", &lim(), (0.0, 0.0), 50.0).unwrap_err();
        assert_eq!(e.code, "laser_power_limit");
        assert!(analyze("M4 S900\nG1 X5 F100", &lim(), (0.0, 0.0), 40.0).is_ok());
    }

    #[test]
    fn the_feed_has_a_limit_and_inches_are_converted_before_it_is_checked() {
        assert_eq!(err("G1 X1 F6001").code, "laser_feed_limit");
        assert!(analyze("G1 X1 F6000", &lim(), (0.0, 0.0), 100.0).is_ok());
        // 300 in/min is 7620 mm/min
        assert_eq!(err("G20\nG1 X0.1 F300").code, "laser_feed_limit");
        assert_eq!(err("G1 X1 F0").code, "bad_gcode");
        assert_eq!(err("G1 X1").code, "bad_gcode");
    }

    #[test]
    fn a_move_outside_the_bed_is_refused_also_in_relative_mode_and_for_an_arc() {
        assert_eq!(err("G0 X401 Y0").code, "outside_course");
        assert_eq!(err("G0 Y-0.1").code, "outside_course");
        assert!(analyze("G0 X400 Y400", &lim(), (0.0, 0.0), 100.0).is_ok());
        assert_eq!(err("G91\nG0 X300\nG0 X101").code, "outside_course");
        // a half circle of radius 20 from (10,100) to (50,100) bulges up to y = 120 and, going the other way, down to y = 80: both fit; one that starts near the edge does not
        assert!(analyze(
            "G0 X10 Y100\nG2 X50 Y100 I20 J0 F100",
            &lim(),
            (0.0, 0.0),
            100.0
        )
        .is_ok());
        assert_eq!(
            err("G0 X10 Y5\nG3 X50 Y5 I20 J0 F100").code,
            "outside_course"
        );
    }

    #[test]
    fn a_rapid_move_with_the_beam_on_in_constant_mode_is_refused() {
        assert_eq!(err("M3 S100\nG0 X10").code, "bad_gcode");
        // dynamic mode switches the beam off in a rapid move, and S0 does not fire
        assert!(analyze("M4 S100\nG0 X10", &lim(), (0.0, 0.0), 100.0).is_ok());
        assert!(analyze("M3 S0\nG0 X10", &lim(), (0.0, 0.0), 100.0).is_ok());
    }

    #[test]
    fn a_program_that_ends_with_the_beam_on_gets_an_m5_and_m2_ends_the_reading() {
        let a = ok("M4 S100\nG1 X10 F600");
        assert!(a.beam_off_added);
        assert_eq!(a.lines.last().unwrap(), "M5");
        assert!(!a.steps.last().unwrap().beam);
        let b = ok("M4 S100\nG1 X10 F600\nM2\n(done)\n");
        assert_eq!(b.lines, vec!["M4 S100", "G1 X10 F600", "M2", "M5"]);
        // nothing is left out in silence
        assert_eq!(err("M4 S100\nG1 X10 F600\nM2\nG1 X20").code, "bad_gcode");
    }

    #[test]
    fn what_is_not_g_code_or_not_for_a_laser_is_refused() {
        for bad in [
            "$H",
            "!",
            "G28",
            "G92 X0",
            "M6",
            "M0",
            "T1",
            "G1 X#1",
            "G1.1 X1",
            "G 1",
            "G1 X",
            "G1 R5 X1 F100",
            "G2 X10 Y10 F100",
        ] {
            assert_eq!(err(bad).code, "bad_gcode", "{bad}");
        }
        assert_eq!(err("(only a comment)\n").code, "no_work");
        assert_eq!(err("").code, "no_work");
        assert_eq!(err("G4").code, "bad_gcode");
        assert_eq!(err("G4 P601").code, "bad_gcode");
        assert_eq!(err("M3 S-1").code, "bad_gcode");
        assert_eq!(err("G1 X1\u{7} F10").code, "bad_gcode");
        assert_eq!(
            err(&format!("G1 X1 F10 {}", "X1 ".repeat(100))).code,
            "bad_gcode"
        );
    }

    #[test]
    fn a_dwell_with_the_beam_on_is_refused_in_a_job_and_the_test_fire_keeps_its_own_way() {
        let l = lim();
        for program in [
            "G21\nG90\nM3 S100\nG4 P5\nM5\n",
            "M4 S100\nG4 P0.1\nM5\n",
            "M3 S100 G4 P1\nM5\n",
            "M3 S50\nG4 P1\nM5\n",
        ] {
            let e = analyze(program, &l, (0.0, 0.0), 100.0).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{program}");
            assert!(e.detail.contains("dwell with the beam on"), "{}", e.detail);
        }
        // a dwell with the beam off, or with the power at 0, is still taken
        assert!(analyze("M3 S0\nG4 P5\nM5\n", &l, (0.0, 0.0), 100.0).is_ok());
        assert!(analyze("M5\nG4 P5\n", &l, (0.0, 0.0), 100.0).is_ok());
        // the pauses of the program are not taken at all
        for pause in ["M0", "M1", "M3 S100\nM0\nM5"] {
            assert_eq!(
                analyze(pause, &l, (0.0, 0.0), 100.0).unwrap_err().code,
                "bad_gcode",
                "{pause}"
            );
        }
        // the program of a test fire is the one way a still beam is made
        assert!(analyze_test_fire("G21\nG90\nM3 S10\nG4 P0.5\nM5\n", &l, (0.0, 0.0)).is_ok());
    }

    #[test]
    fn the_air_of_m7_is_taken_like_the_air_of_m8() {
        let l = lim();
        let job = |air: &str| {
            let text = format!("G21\nG90\n{air}\nM4 S100\nG1 X10 F600\nM5\nM9\n");
            analyze(&text, &l, (0.0, 0.0), 100.0).unwrap()
        };
        let (mist, flood) = (job("M7"), job("M8"));
        assert!((mist.cut_mm - flood.cut_mm).abs() < 1e-9);
        assert!((mist.total_s - flood.total_s).abs() < 1e-9);
        // the codes beside them are still refused
        for other in ["M6", "M10"] {
            let e = analyze(other, &l, (0.0, 0.0), 100.0).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{other}");
        }
    }

    #[test]
    fn a_burning_move_in_another_work_system_is_refused_and_g54_brings_the_first_back() {
        let l = lim();
        let go = |text: &str| analyze(text, &l, (0.0, 0.0), 100.0);
        for program in [
            "G55\nM4 S100\nG1 X10 F600\nM5\n",
            "M4 S100\nG59\nG1 X10 F600\nM5\n",
            "G56\nG1 X10 F600\nM4 S100\nG1 X20\nM5\n",
        ] {
            let e = go(program).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{program}");
            assert!(e.detail.contains("work system"), "{}", e.detail);
        }
        // with the beam off, a rapid or a move at no power does not burn
        assert!(go("G55\nG0 X10\nM5\n").is_ok());
        assert!(go("G55\nM4 S0\nG1 X10 F600\nM5\n").is_ok());
        // G54 is the first system again, and G54 alone was always taken
        assert!(go("G55\nG54\nM4 S100\nG1 X10 F600\nM5\n").is_ok());
        assert!(go("G54\nM4 S100\nG1 X10 F600\nM5\n").is_ok());
    }

    #[test]
    fn a_dwell_adds_its_seconds_and_a_full_circle_has_the_length_of_the_circle() {
        let a = ok("G4 P2.5");
        assert!((a.total_s - 2.5).abs() < 1e-9);
        let c = ok("G0 X100 Y100\nG2 X100 Y100 I10 J0 F600");
        let want = 2.0 * std::f64::consts::PI * 10.0;
        // no S: the beam is off, so the circle is not a cut, but it is a move with its time
        assert_eq!(c.cut_mm, 0.0);
        assert!((c.length_mm - 100.0 * 2.0f64.sqrt() - want).abs() < 1e-6);
    }

    #[test]
    fn the_start_of_the_head_is_where_a_relative_program_begins() {
        let e = analyze("G91\nG0 X10", &lim(), (395.0, 0.0), 100.0).unwrap_err();
        assert_eq!(e.code, "outside_course");
        assert!(analyze("G91\nG0 X-10", &lim(), (395.0, 0.0), 100.0).is_ok());
    }

    #[test]
    fn the_settings_are_checked_and_a_typo_is_refused() {
        let cfg = LaserConfig::from_settings(&json!({})).unwrap();
        assert_eq!(cfg, LaserConfig::default());
        assert!((cfg.limit_s() - 400.0).abs() < 1e-9);
        let cfg = LaserConfig::from_settings(&json!({
            "bed_x_mm": 300, "power_limit_pct": 100, "over_limit": "clamp",
            "latch_on_stop": false, "sim_rate": 0, "max_s": 255,
        }))
        .unwrap();
        assert_eq!(cfg.bed_x, 300.0);
        assert_eq!(cfg.over_limit, OverLimit::Clamp);
        assert!(!cfg.latch_on_stop);
        assert_eq!(cfg.limit_s(), 255.0);
        for bad in [
            json!({"bed_z_mm": 1}),
            json!({"bed_x_mm": 5}),
            json!({"bed_x_mm": "400"}),
            json!({"power_limit_pct": 0}),
            json!({"power_limit_pct": 101}),
            json!({"over_limit": "ignore"}),
            json!({"latch_on_stop": 1}),
            json!({"sim_rate": -1}),
            json!({"test_fire_max_s": 11}),
            json!({"test_fire_max_pct": 11}),
            json!({"enclosure_closed": "yes"}),
            json!({"focus_check": 1}),
        ] {
            assert!(LaserConfig::from_settings(&bad).is_err(), "{bad}");
        }
    }

    fn engine_cfg() -> LaserConfig {
        LaserConfig {
            sim_rate: 0.0,
            ..LaserConfig::default()
        }
    }

    fn job(e: &LaserEngine, cfg: &LaserConfig, request: Value) -> String {
        e.prepare("l1", cfg, &request).unwrap().native_id
    }

    #[test]
    fn a_job_runs_to_the_end_in_the_simulator_and_the_machine_is_left_where_it_ended() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let id = job(
            &e,
            &cfg,
            json!({"kind": "gcode", "text": "M4 S100\nG1 X10 Y20 F600\nM5"}),
        );
        assert_eq!(e.status(&id).unwrap().state, WorkState::Queued);
        e.start("l1", &id).unwrap();
        assert!(e.busy("l1"));
        let st = e.status(&id).unwrap();
        assert_eq!((st.state, st.done, st.total), (WorkState::Done, 3, 3));
        assert!(!e.busy("l1"));
        let d = e.detail("l1", &cfg);
        assert_eq!(d["position_mm"]["x"], 10.0);
        assert_eq!(d["position_mm"]["y"], 20.0);
        assert_eq!(d["beam_on"], false);
        assert_eq!(d["estop_latched"], false);
    }

    #[test]
    fn one_job_at_a_time_and_another_machine_is_free() {
        let e = LaserEngine::default();
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let a = job(&e, &slow, json!({"kind": "gcode", "text": "G1 X100 F60"}));
        let b = job(&e, &slow, json!({"kind": "gcode", "text": "G1 X10 F60"}));
        e.start("l1", &a).unwrap();
        assert_eq!(e.start("l1", &b), Err(PluginError::Busy));
        let other = e
            .prepare("l2", &slow, &json!({"kind": "gcode", "text": "G1 X10 F60"}))
            .unwrap()
            .native_id;
        assert!(e.start("l2", &other).is_ok());
    }

    #[test]
    fn a_held_job_stops_counting_and_goes_on() {
        let e = LaserEngine::default();
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let id = job(
            &e,
            &slow,
            json!({"kind": "gcode", "text": "G1 X100 F60\nG1 X0"}),
        );
        assert_eq!(e.pause(&id), Err(PluginError::NotInState));
        e.start("l1", &id).unwrap();
        e.pause(&id).unwrap();
        assert_eq!(e.status(&id).unwrap().state, WorkState::Paused);
        assert_eq!(e.pause(&id), Err(PluginError::NotInState));
        e.resume(&id).unwrap();
        assert_eq!(e.status(&id).unwrap().state, WorkState::Running);
        assert_eq!(e.resume(&id), Err(PluginError::NotInState));
    }

    #[test]
    fn the_emergency_stop_latches_the_machine_until_an_administrator_releases_it() {
        let e = LaserEngine::default();
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let id = job(
            &e,
            &slow,
            json!({"kind": "gcode", "text": "M4 S100\nG1 X100 F60"}),
        );
        e.start("l1", &id).unwrap();
        e.stop(&id).unwrap();
        let st = e.status(&id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled);
        assert!(st.message.contains("latched"), "{}", st.message);
        assert!(e.latched("l1"));
        assert_eq!(e.detail("l1", &slow)["estop_latched"], true);
        assert_eq!(e.detail("l1", &slow)["beam_on"], false);
        // nothing else is prepared on it, and what was prepared before cannot start
        let late = e.prepare("l1", &slow, &json!({"kind": "gcode", "text": "G1 X1 F60"}));
        assert!(matches!(
            late,
            Err(PluginError::Coded("laser_estop_latched", _))
        ));
        // another machine is not latched
        assert!(e
            .prepare("l2", &slow, &json!({"kind": "gcode", "text": "G1 X1 F60"}))
            .is_ok());
        // the old way of releasing it, a job of the kind rearm, is gone: only the release (an administrator's route) does it
        let old = e.prepare("l1", &slow, &json!({"kind": "rearm"}));
        assert!(matches!(
            old,
            Err(PluginError::Coded("laser_estop_latched", _))
        ));
        assert_eq!(
            e.release("l1"),
            json!({"released": true, "estop_latched": false})
        );
        assert!(!e.latched("l1"));
        assert_eq!(
            e.release("l1"),
            json!({"released": false, "estop_latched": false})
        );
        let again = e.prepare("l1", &slow, &json!({"kind": "rearm"}));
        assert!(matches!(again, Err(PluginError::Bad(_))));
        assert!(e
            .prepare("l1", &slow, &json!({"kind": "gcode", "text": "G1 X1 F60"}))
            .is_ok());
    }

    #[test]
    fn the_switches_of_the_enclosure_the_air_and_the_focus_refuse_a_job_that_needs_them() {
        let e = LaserEngine::default();
        let gcode = json!({"kind": "gcode", "text": "G1 X1 F60"});
        let open = LaserConfig {
            enclosure_closed: false,
            ..engine_cfg()
        };
        let r = e.prepare("l1", &open, &gcode);
        assert!(matches!(r, Err(PluginError::Coded("enclosure_open", _))));
        let no_air = LaserConfig {
            air_assist_on: false,
            ..engine_cfg()
        };
        assert!(matches!(
            e.prepare("l1", &no_air, &gcode),
            Err(PluginError::Coded("air_assist_off", _))
        ));
        let blurred = LaserConfig {
            focused: false,
            ..engine_cfg()
        };
        assert!(matches!(
            e.prepare("l1", &blurred, &gcode),
            Err(PluginError::Coded("focus_not_checked", _))
        ));
        // a test fire is what one focuses with: it does not need the focus, but it needs the enclosure and the air
        let fire = json!({"kind": "test_fire", "power_pct": 1, "seconds": 0.1});
        assert!(e.prepare("l1", &blurred, &fire).is_ok());
        assert!(matches!(
            e.prepare("l1", &open, &fire),
            Err(PluginError::Coded("enclosure_open", _))
        ));
        // a requirement that is switched off lets the job in
        let loose = LaserConfig {
            enclosure_closed: false,
            require_enclosure_closed: false,
            ..engine_cfg()
        };
        assert!(e.prepare("l1", &loose, &gcode).is_ok());
        // a job prepared with the door shut does not start with the door open
        let id = job(&e, &engine_cfg(), gcode.clone());
        assert!(matches!(
            e.check_start(&id, &open),
            Err(PluginError::Coded("enclosure_open", _))
        ));
        assert!(e.check_start(&id, &engine_cfg()).is_ok());
        assert!(e.check_start("nope", &open).is_ok());
    }

    #[test]
    fn the_door_opened_during_a_job_ends_it_and_latches_the_machine() {
        let e = LaserEngine::default();
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let id = job(
            &e,
            &slow,
            json!({"kind": "gcode", "text": "M4 S100\nG1 X100 F60"}),
        );
        e.start("l1", &id).unwrap();
        let open = LaserConfig {
            enclosure_closed: false,
            ..slow.clone()
        };
        let stays = LaserConfig {
            latch_on_door_open: false,
            ..open.clone()
        };
        assert!(!e.door_opened(&id, &stays));
        assert!(!e.door_opened(&id, &slow));
        assert!(e.door_opened(&id, &open));
        let st = e.status(&id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled);
        assert!(st.message.contains("enclosure"));
        assert!(e.latched("l1"));
        assert!(
            !e.door_opened(&id, &open),
            "a job that has ended is not stopped twice"
        );
        assert!(!e.door_opened("nope", &open));
    }

    #[test]
    fn a_test_fire_pulse_has_the_limits_of_the_job_and_never_runs_beside_a_job() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let ok = e
            .test_fire("l1", &cfg, &json!({"power_pct": 1, "seconds": 0.2}))
            .unwrap();
        assert_eq!(
            (
                ok["fired"].clone(),
                ok["power_pct"].clone(),
                ok["s"].clone()
            ),
            (json!(true), json!(1.0), json!(10.0))
        );
        assert_eq!(
            e.test_fire("l1", &cfg, &json!({"power_pct": 1})).unwrap()["seconds"],
            0.05
        );
        let refused = |body: Value| e.test_fire("l1", &cfg, &body).unwrap_err();
        assert_eq!(refused(json!({"power_pct": 5})).code(), "test_fire_refused");
        assert_eq!(
            refused(json!({"power_pct": 50})).code(),
            "laser_power_limit"
        );
        assert_eq!(
            refused(json!({"power_pct": 0})).code(),
            "bad_plugin_request"
        );
        assert_eq!(
            refused(json!({"power_pct": 1, "seconds": 5})).code(),
            "bad_plugin_request"
        );
        assert_eq!(refused(json!({})).code(), "bad_plugin_request");
        let open = LaserConfig {
            enclosure_closed: false,
            ..engine_cfg()
        };
        assert_eq!(
            e.test_fire("l1", &open, &json!({"power_pct": 1}))
                .unwrap_err()
                .code(),
            "enclosure_open"
        );
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let id = job(&e, &slow, json!({"kind": "gcode", "text": "G1 X100 F60"}));
        e.start("l1", &id).unwrap();
        assert_eq!(
            e.test_fire("l1", &slow, &json!({"power_pct": 1}))
                .unwrap_err(),
            PluginError::Busy
        );
        e.stop(&id).unwrap();
        assert_eq!(
            e.test_fire("l1", &slow, &json!({"power_pct": 1}))
                .unwrap_err()
                .code(),
            "laser_estop_latched"
        );
    }

    #[test]
    fn a_vector_job_becomes_a_program_held_to_the_same_limits() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let request = json!({
            "kind": "vector",
            "paths": [
                {"layer": "cut", "points": [[10, 10], [30, 10], [30, 30]], "closed": true},
                {"layer": "mark", "points": [[5, 5], [6, 5]]},
            ],
            "operations": [
                {"layer": "mark", "mode": "engrave", "power_pct": 10, "speed": 3000},
                {"layer": "cut", "mode": "cut", "power_pct": 40, "speed": 600, "passes": 2},
            ],
        });
        let p = e.prepare("l1", &cfg, &request).unwrap();
        assert_eq!(p.view["kind"], "vector");
        assert_eq!(p.view["max_s"], 400.0);
        // the cut layer twice round: 20 + 20 + 28.28 mm of closed triangle, each time
        assert!(
            (p.view["cut_mm"].as_f64().unwrap() - (1.0 + 2.0 * (20.0 + 20.0 + 800.0f64.sqrt())))
                .abs()
                < 0.05,
            "{}",
            p.view["cut_mm"]
        );
        let program = vector_program(&request, &cfg).unwrap();
        assert!(
            program.starts_with("G21\nG90\nG0 X5 Y5\nM4 S100\nG1 X6 Y5 F3000\nM5\n"),
            "{program}"
        );
        assert_eq!(program.matches("M4 S400").count(), 2);
        // more power than the limit is refused like in a G-code job, and so is a path off the bed
        let mut hot = request.clone();
        hot["operations"][1]["power_pct"] = json!(41);
        assert!(matches!(
            e.prepare("l1", &cfg, &hot),
            Err(PluginError::Coded("laser_power_limit", _))
        ));
        let mut far = request.clone();
        far["paths"][0]["points"][1] = json!([500, 10]);
        assert!(matches!(
            e.prepare("l1", &cfg, &far),
            Err(PluginError::Coded("outside_course", _))
        ));
    }

    #[test]
    fn a_vector_job_that_does_not_fit_is_refused_with_the_code_of_the_operation() {
        let cfg = engine_cfg();
        let path = json!([{"layer": "a", "points": [[1, 1], [2, 2]]}]);
        let op = |o: Value| json!({"kind": "vector", "paths": path.clone(), "operations": [o]});
        let good = json!({"layer": "a", "mode": "cut", "power_pct": 10, "speed": 600});
        assert!(vector_program(&op(good.clone()), &cfg).is_ok());
        for (field, value) in [
            ("mode", json!("burn")),
            ("power_pct", json!(0)),
            ("power_pct", json!("x")),
            ("speed", json!(0)),
            ("passes", json!(0)),
            ("passes", json!(101)),
            ("layer", json!("zzz")),
        ] {
            let mut o = good.clone();
            o[field] = value.clone();
            let e = vector_program(&op(o), &cfg).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{field} {value}");
        }
        for bad in [
            json!({"kind": "vector", "operations": [good.clone()]}),
            json!({"kind": "vector", "paths": path.clone(), "operations": []}),
            json!({"kind": "vector", "paths": [{"layer": "a", "points": [[1, 1]]}], "operations": [good.clone()]}),
            json!({"kind": "vector", "paths": [{"layer": "a", "points": [[1, "x"], [2, 2]]}], "operations": [good.clone()]}),
        ] {
            assert_eq!(
                vector_program(&bad, &cfg).unwrap_err().code,
                "bad_operation",
                "{bad}"
            );
        }
        // the paths may come from the artifact, as the same JSON
        let artifact = json!({"kind": "vector", "artifact_text": json!({"paths": path.clone(), "operations": [good.clone()]}).to_string()});
        assert!(vector_program(&artifact, &cfg).is_ok());
        let junk = json!({"kind": "vector", "artifact_text": "not json"});
        assert_eq!(
            vector_program(&junk, &cfg).unwrap_err().code,
            "bad_operation"
        );
    }

    /// A vector request of one path with one cut at 10 % and 600 mm/min.
    fn one_cut(points: Value, closed: bool, mode: &str) -> Value {
        json!({
            "kind": "vector",
            "laser_mode": mode,
            "paths": [{"layer": "a", "points": points, "closed": closed}],
            "operations": [{"layer": "a", "mode": "cut", "power_pct": 10, "speed": 600}],
        })
    }

    #[test]
    fn m4_is_the_default_and_m3_runs_up_and_out_with_the_laser_off() {
        let cfg = engine_cfg();
        let line = json!([[10, 10], [20, 10], [20, 20]]);
        let dynamic = vector_program(&one_cut(line.clone(), false, "m4"), &cfg).unwrap();
        let mut unsaid = one_cut(line.clone(), false, "m4");
        unsaid.as_object_mut().unwrap().remove("laser_mode");
        assert_eq!(vector_program(&unsaid, &cfg).unwrap(), dynamic);
        assert!(dynamic.contains("M4 S100\n"), "{dynamic}");
        let constant = vector_program(&one_cut(line, false, "m3"), &cfg).unwrap();
        assert_eq!(
            constant,
            "G21\nG90\nG0 X8 Y10\nM3 S0\nG1 X10 Y10 S0 F600\nG1 X20 Y10 S100\nG1 X20 Y20\nG1 X20 Y22 S0\nM5\n"
        );
        // the program passes the reading of any job and burns the length of the path only
        let read = analyze(&constant, &Limits::of(&cfg), (0.0, 0.0), 100.0).unwrap();
        assert!((read.cut_mm - 20.0).abs() < 1e-6, "{}", read.cut_mm);
    }

    #[test]
    fn m3_puts_the_beam_out_between_passes_and_where_a_path_turns_back() {
        let cfg = LaserConfig {
            m3_run_up: 3.0,
            ..engine_cfg()
        };
        let mut back = one_cut(json!([[10, 10], [20, 10], [20, 10], [10, 10]]), false, "m3");
        back["operations"][0]["passes"] = json!(2);
        let program = vector_program(&back, &cfg).unwrap();
        let pass = "G0 X7 Y10\nM3 S0\nG1 X10 Y10 S0 F600\nG1 X20 Y10 S100\nG1 X23 Y10 S0\nG1 X20 Y10 S0\nG1 X10 Y10 S100\nG1 X7 Y10 S0\nM5\n";
        assert_eq!(program, format!("G21\nG90\n{pass}{pass}"));
        // a closed path comes back to its start and runs out past it
        let square = json!([[10, 10], [20, 10], [20, 20], [10, 20]]);
        let closed = vector_program(&one_cut(square, true, "m3"), &cfg).unwrap();
        assert!(
            closed.ends_with("G1 X10 Y20\nG1 X10 Y10\nG1 X10 Y7 S0\nM5\n"),
            "{closed}"
        );
    }

    #[test]
    fn m3_that_cannot_be_written_and_a_laser_mode_that_is_not_known_are_refused() {
        let cfg = engine_cfg();
        // no room on the bed for the run-up, though the drawing itself fits
        let edge = json!([[0, 10], [20, 10]]);
        assert!(vector_program(&one_cut(edge.clone(), false, "m4"), &cfg).is_ok());
        let e = vector_program(&one_cut(edge, false, "m3"), &cfg).unwrap_err();
        assert_eq!(e.code, "outside_course", "{}", e.detail);
        let dot = json!([[5, 5], [5, 5]]);
        let e = vector_program(&one_cut(dot, false, "m3"), &cfg).unwrap_err();
        assert_eq!(e.code, "bad_operation");
        for value in [json!("m5"), json!("M3"), json!(""), json!(3), Value::Null] {
            let mut r = one_cut(json!([[10, 10], [20, 10]]), false, "m4");
            r["laser_mode"] = value.clone();
            let e = vector_program(&r, &cfg).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{value}");
        }
        // an artifact may name the mode; it may not contradict the request
        let kept = one_cut(json!([[10, 10], [20, 10]]), false, "m3").to_string();
        let from = json!({"kind": "vector", "artifact_text": kept});
        assert!(vector_program(&from, &cfg).unwrap().contains("M3 S0\n"));
        let both = json!({"kind": "vector", "laser_mode": "m4", "artifact_text": kept});
        assert_eq!(
            vector_program(&both, &cfg).unwrap_err().code,
            "bad_operation"
        );
    }

    fn two_objects() -> Value {
        json!({
            "kind": "vector",
            "paths": [
                {"id": "logo", "layer": "cut", "points": [[1, 1], [11, 1]]},
                {"id": "text", "layer": "cut", "points": [[1, 5], [11, 5]]},
                {"id": "frame", "layer": "mark", "points": [[1, 9], [11, 9]]},
            ],
            "operations": [
                {"layer": "cut", "mode": "cut", "power_pct": 40, "speed": 600},
                {"layer": "mark", "mode": "engrave", "power_pct": 10, "speed": 3000},
            ],
        })
    }

    #[test]
    fn the_settings_of_one_object_change_only_that_object() {
        let cfg = engine_cfg();
        let plain = vector_program(&two_objects(), &cfg).unwrap();
        let mut r = two_objects();
        r["overrides"] = json!([{"id": "logo", "power": 20, "speed": 900, "passes": 3}]);
        let text = vector_program(&r, &cfg).unwrap();
        let burns = |t: &str, w: &str| t.matches(w).count();
        let full = format!("M4 S{}\n", num(cfg.max_s * 40.0 / 100.0));
        let half = format!("M4 S{}\n", num(cfg.max_s * 20.0 / 100.0));
        assert_eq!((burns(&plain, &full), burns(&plain, &half)), (2, 0));
        assert_eq!((burns(&text, &full), burns(&text, &half)), (1, 3));
        assert_eq!((burns(&text, "F900"), burns(&text, "F600")), (3, 1));
        // moved to another layer it is worked with the settings of that one; skipped it is not burnt
        r["overrides"] = json!([{"id": "logo", "layer": "mark"}, {"id": "text", "mode": "skip"}]);
        let moved = vector_program(&r, &cfg).unwrap();
        assert_eq!((burns(&moved, "F3000"), burns(&moved, "F600")), (2, 0));
        assert_eq!(burns(&moved, "M4 S"), 2);
    }

    #[test]
    fn the_settings_of_one_object_never_pass_the_layer_or_the_machine() {
        let cfg = engine_cfg();
        for overrides in [
            json!([{"id": "logo", "power": 41}]),
            json!([{"id": "logo", "speed": 599}]),
            json!([{"id": "logo", "passes": 101}]),
            json!([{"id": "nothing", "power": 1}]),
            json!([{"id": "logo", "gain": 1}]),
        ] {
            let mut r = two_objects();
            r["overrides"] = overrides.clone();
            let e = vector_program(&r, &cfg).unwrap_err();
            assert_eq!(e.code, "bad_objects", "{overrides}");
        }
        let mut r = two_objects();
        r["overrides"] = json!([{"id": "logo", "power": 5}]);
        r["digest"] = json!("0".repeat(64));
        assert_eq!(vector_program(&r, &cfg).unwrap_err().code, "bad_objects");
        // a later stroke of an object on a weaker layer keeps the power of that layer
        let mut r = two_objects();
        r["paths"][1] =
            json!({"id": "logo", "part": 1, "layer": "mark", "points": [[1, 5], [11, 5]]});
        r["overrides"] = json!([{"id": "logo", "power": 30}]);
        let text = vector_program(&r, &cfg).unwrap();
        assert!(text.contains(&format!("M4 S{}\n", num(cfg.max_s * 10.0 / 100.0))));
        assert!(text.contains(&format!("M4 S{}\n", num(cfg.max_s * 30.0 / 100.0))));
        // all skipped leaves nothing to burn
        let mut r = two_objects();
        r["overrides"] = json!([{"id": "logo", "mode": "skip"}, {"id": "text", "mode": "skip"}, {"id": "frame", "mode": "skip"}]);
        assert_eq!(vector_program(&r, &cfg).unwrap_err().code, "bad_operation");
        // written in a path or an operation they are refused, not left out
        let mut r = two_objects();
        r["paths"][0]["overrides"] = json!([{"id": "logo", "power": 5}]);
        assert_eq!(vector_program(&r, &cfg).unwrap_err().code, "bad_operation");
    }

    #[test]
    fn kerf_bridges_and_perforation_are_refused_and_never_left_out() {
        let cfg = engine_cfg();
        let plain = one_cut(json!([[10, 10], [20, 10]]), false, "m4");
        for (place, name, value) in [
            ("op", "kerf_mm", json!(0.2)),
            ("op", "tabs", json!(2)),
            ("op", "perf_cut_mm", json!(1)),
            ("op", "something_else", json!("x")),
            ("path", "bridges", json!([[1, 1]])),
            ("request", "kerf", json!(0.1)),
            ("request", "perforation", json!(true)),
        ] {
            let mut r = plain.clone();
            match place {
                "op" => r["operations"][0][name] = value,
                "path" => r["paths"][0][name] = value,
                _ => r[name] = value,
            }
            let e = vector_program(&r, &cfg).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{place} {name}");
            assert!(e.detail.contains(name), "{}", e.detail);
        }
        // a member that asks for nothing is no request
        let mut none = plain.clone();
        none["operations"][0]["kerf_mm"] = json!(0);
        none["operations"][0]["tabs"] = json!(0);
        none["kerf"] = Value::Null;
        assert_eq!(
            vector_program(&none, &cfg).unwrap(),
            vector_program(&plain, &cfg).unwrap()
        );
    }

    /// The machine of the tests of the bridges: they are on.
    fn bridging() -> LaserConfig {
        LaserConfig {
            vector_bridges: true,
            ..engine_cfg()
        }
    }

    /// A vector request with one closed square of `side` mm from (10, 10), cut at 10 % and 600 mm/min with what `extra` adds to its operation.
    fn square_cut(side: f64, mode: &str, extra: Value) -> Value {
        let (a, b) = (10.0, 10.0 + side);
        let mut op = json!({"layer": "a", "mode": "cut", "power_pct": 10, "speed": 600});
        for (key, value) in extra.as_object().unwrap() {
            op[key.as_str()] = value.clone();
        }
        json!({
            "kind": "vector",
            "laser_mode": mode,
            "paths": [{"layer": "a", "points": [[a, a], [b, a], [b, b], [a, b]], "closed": true}],
            "operations": [op],
        })
    }

    #[test]
    fn tabs_and_a_perforation_are_taken_only_when_the_server_allows_them() {
        let off = engine_cfg();
        for extra in [
            json!({"tabs": 2}),
            json!({"tabs": 2, "tab_width_mm": 3}),
            json!({"perf_cut_mm": 2, "perf_gap_mm": 2}),
            json!({"perf_gap_mm": 2}),
        ] {
            let e = vector_program(&square_cut(40.0, "m4", extra.clone()), &off).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{extra}");
            assert!(e.detail.contains("laser_vector_bridges"), "{}", e.detail);
        }
        // with them on, the same request is a program with its places left whole
        let on = bridging();
        let whole = vector_program(&square_cut(40.0, "m4", json!({})), &on).unwrap();
        assert_eq!(whole.matches("M4 S100\n").count(), 1);
        let tabbed = vector_program(
            &square_cut(40.0, "m4", json!({"tabs": 2, "tab_width_mm": 4})),
            &on,
        )
        .unwrap();
        assert_eq!(tabbed.matches("M4 S100\n").count(), 2, "{tabbed}");
        assert_eq!(tabbed.matches("M5\n").count(), 2);
        // the program is read like any other and burns the perimeter less the tabs: 160 - 2 * 4
        let read = analyze(&tabbed, &Limits::of(&on), (0.0, 0.0), 100.0).unwrap();
        assert!((read.cut_mm - 152.0).abs() < 1e-6, "{}", read.cut_mm);
        // the names that were never taken are still refused
        for name in [
            "tab_width",
            "bridges",
            "bridge_mm",
            "perf_cut",
            "perforation",
        ] {
            let mut r = square_cut(40.0, "m4", json!({}));
            r["operations"][0][name] = json!(1);
            let e = vector_program(&r, &on).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{name}");
            assert!(e.detail.contains(name), "{}", e.detail);
        }
        // and they stay refused on the request and on a path
        let mut at_request = square_cut(40.0, "m4", json!({}));
        at_request["tabs"] = json!(2);
        assert!(vector_program(&at_request, &on).is_err());
        let mut at_path = square_cut(40.0, "m4", json!({}));
        at_path["paths"][0]["tabs"] = json!(2);
        assert!(vector_program(&at_path, &on).is_err());
    }

    #[test]
    fn a_perforation_cuts_dashes_in_constant_power_with_the_laser_off_between_them() {
        let on = bridging();
        let request = square_cut(40.0, "m3", json!({"perf_cut_mm": 4, "perf_gap_mm": 6}));
        let program = vector_program(&request, &on).unwrap();
        // 160 mm of ring in periods of 10 mm: 16 dashes, each with its run-up and run-out with the laser off
        assert_eq!(program.matches("M3 S0\n").count(), 16, "{program}");
        let read = analyze(&program, &Limits::of(&on), (0.0, 0.0), 100.0).unwrap();
        assert!((read.cut_mm - 64.0).abs() < 1e-6, "{}", read.cut_mm);
        // two passes burn each dash twice
        let mut twice = request.clone();
        twice["operations"][0]["passes"] = json!(2);
        assert_eq!(
            vector_program(&twice, &on)
                .unwrap()
                .matches("M3 S0\n")
                .count(),
            32
        );
    }

    #[test]
    fn what_a_bridge_cannot_do_is_refused_and_an_open_path_with_tabs_is_cut_whole() {
        let on = bridging();
        // on an engraving, with both, too short, a tab without its width
        let mut engrave = square_cut(40.0, "m4", json!({"tabs": 2}));
        engrave["operations"][0]["mode"] = json!("engrave");
        let mut both = square_cut(
            40.0,
            "m4",
            json!({"tabs": 2, "perf_cut_mm": 2, "perf_gap_mm": 2}),
        );
        both["laser_mode"] = json!("m4");
        for bad in [
            engrave,
            both,
            square_cut(2.0, "m4", json!({"tabs": 3, "tab_width_mm": 2})),
            square_cut(40.0, "m4", json!({"tabs": 2, "tab_width_mm": 0})),
            square_cut(40.0, "m4", json!({"perf_cut_mm": 2})),
            square_cut(1.0, "m4", json!({"perf_cut_mm": 5, "perf_gap_mm": 5})),
        ] {
            let e = vector_program(&bad, &on).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{bad}: {}", e.detail);
        }
        // an open path is cut whole by tabs and counted in the view
        let e = LaserEngine::default();
        let mut open = one_cut(json!([[10, 10], [60, 10], [60, 40]]), false, "m4");
        open["operations"][0]["tabs"] = json!(2);
        let p = e.prepare("l1", &on, &open).unwrap();
        assert_eq!(p.view["bridges"]["whole_paths"], 1);
        assert_eq!(p.view["bridges"]["paths"], 0);
        assert!((p.view["cut_mm"].as_f64().unwrap() - 80.0).abs() < 1e-6);
        // a closed one is counted by its pieces; a job with no bridge has no `bridges` in its view
        let tabbed = e
            .prepare(
                "l1",
                &on,
                &square_cut(40.0, "m4", json!({"tabs": 3, "tab_width_mm": 2})),
            )
            .unwrap();
        assert_eq!(tabbed.view["bridges"]["pieces"], 3);
        assert_eq!(tabbed.view["bridges"]["paths"], 1);
        let plain = e
            .prepare(
                "l1",
                &on,
                &one_cut(json!([[10, 10], [20, 10]]), false, "m4"),
            )
            .unwrap();
        assert!(plain.view.get("bridges").is_none());
    }

    #[test]
    fn the_bridges_go_through_the_same_limits_as_every_program() {
        // a bridge never lifts a limit: the power is the one of the operation, held to the limit of the machine, and a piece is held to the bed
        let on = bridging();
        let mut loud = square_cut(40.0, "m4", json!({"tabs": 2, "tab_width_mm": 4}));
        loud["operations"][0]["power_pct"] = json!(50);
        let e = LaserEngine::default()
            .prepare("l1", &on, &loud)
            .err()
            .unwrap();
        assert!(
            matches!(e, PluginError::Coded("laser_power_limit", _)),
            "{e:?}"
        );
        let mut off_bed = square_cut(40.0, "m4", json!({"perf_cut_mm": 2, "perf_gap_mm": 2}));
        off_bed["paths"][0]["points"][1] = json!([500, 10]);
        let e = LaserEngine::default()
            .prepare("l1", &on, &off_bed)
            .err()
            .unwrap();
        assert!(
            matches!(e, PluginError::Coded("outside_course", _)),
            "{e:?}"
        );
    }

    #[test]
    fn the_overrides_of_one_object_are_never_over_what_its_operation_has_and_bridges_do_not_change_that(
    ) {
        let on = bridging();
        let mut r = square_cut(40.0, "m4", json!({"tabs": 2, "tab_width_mm": 4}));
        r["paths"][0]["id"] = json!("logo");
        // more power than the operation (10 %) is refused, and less power is taken down to the object
        r["overrides"] = json!([{"id": "logo", "power": 30}]);
        assert_eq!(vector_program(&r, &on).unwrap_err().code, "bad_objects");
        r["overrides"] = json!([{"id": "logo", "power": 5, "speed": 900, "passes": 2}]);
        let program = vector_program(&r, &on).unwrap();
        assert!(
            program.contains("M4 S50\n") && !program.contains("M4 S100\n"),
            "{program}"
        );
        assert!(program.contains(" F900\n"), "{program}");
        // two passes of two pieces
        assert_eq!(program.matches("M4 S50\n").count(), 4);
        // an object that is left out burns nothing, and a job that is left with nothing is refused
        r["overrides"] = json!([{"id": "logo", "mode": "skip"}]);
        assert_eq!(vector_program(&r, &on).unwrap_err().code, "bad_operation");
    }

    fn running_job(e: &LaserEngine, cfg: &LaserConfig, program: &str) -> String {
        let id = job(e, cfg, json!({"kind": "gcode", "text": program}));
        e.start("l1", &id).unwrap();
        id
    }

    /// A machine that takes the adjustment, at the speed of real time so that a job of 100 s is still running.
    fn adjustable() -> LaserConfig {
        LaserConfig {
            live_adjust: true,
            sim_rate: 1.0,
            ..LaserConfig::default()
        }
    }

    #[test]
    fn a_job_is_adjusted_only_when_the_server_allows_it_and_one_runs() {
        let e = LaserEngine::default();
        let plain = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let id = running_job(&e, &plain, "M4 S100\nG1 X100 F60\nM5");
        let off = e.adjust("l1", &plain, &json!({"power_pct": 50}));
        assert!(
            matches!(off, Err(PluginError::Coded("laser_adjust_off", _))),
            "{off:?}"
        );
        e.stop(&id).unwrap();
        e.release("l1");
        let on = adjustable();
        // nothing runs: nothing is adjusted
        assert_eq!(
            e.adjust("l1", &on, &json!({"power_pct": 50})),
            Err(PluginError::NotInState)
        );
        // a machine that an emergency stop latched is not adjusted either
        let id = running_job(&e, &on, "M4 S100\nG1 X100 F60\nM5");
        e.stop(&id).unwrap();
        assert!(matches!(
            e.adjust("l1", &on, &json!({"power_pct": 50})),
            Err(PluginError::Coded("laser_estop_latched", _))
        ));
    }

    #[test]
    fn the_adjustment_by_default_only_lowers_the_power_and_only_raises_the_speed() {
        let e = LaserEngine::default();
        let cfg = adjustable();
        running_job(&e, &cfg, "M4 S100\nG1 X100 F60\nM5");
        let lowered = e.adjust("l1", &cfg, &json!({"power_pct": 80})).unwrap();
        assert_eq!((lowered.power_pct, lowered.speed_pct), (80.0, 100.0));
        assert_eq!(
            (lowered.from_power_pct, lowered.from_speed_pct),
            (100.0, 100.0)
        );
        assert!(!lowered.real);
        // more power than planned, a slower head and a speed past the feed limit are `laser_adjust_limit`, and the job stays as it was
        for bad in [
            json!({"power_pct": 101}),
            json!({"speed_pct": 99}),
            json!({"speed_pct": 201}),
            json!({"power_pct": 50, "speed_pct": 50}),
        ] {
            let r = e.adjust("l1", &cfg, &bad);
            assert!(
                matches!(r, Err(PluginError::Coded("laser_adjust_limit", _))),
                "{bad}: {r:?}"
            );
        }
        let kept = e.adjust("l1", &cfg, &json!({"speed_pct": 150})).unwrap();
        assert_eq!((kept.power_pct, kept.speed_pct), (80.0, 150.0));
        assert_eq!((kept.from_power_pct, kept.from_speed_pct), (80.0, 100.0));
        // what is not a whole percent, below 10, unknown or empty is not a request
        for bad in [
            json!({"power_pct": 80.5}),
            json!({"power_pct": 9}),
            json!({"speed_pct": 0}),
            json!({"power_pct": -5}),
            json!({"power_pct": "80"}),
            json!({"power_pct": 80, "colour": 1}),
            json!({}),
            json!([80]),
            Value::Null,
        ] {
            let r = e.adjust("l1", &cfg, &bad);
            assert!(matches!(r, Err(PluginError::Bad(_))), "{bad}: {r:?}");
        }
        // the failed ones changed nothing
        let same = e.adjust("l1", &cfg, &json!({"power_pct": 80})).unwrap();
        assert_eq!((same.from_power_pct, same.from_speed_pct), (80.0, 150.0));
    }

    #[test]
    fn what_the_server_raises_is_still_held_to_the_limits_of_the_machine() {
        let e = LaserEngine::default();
        let wide = LaserConfig {
            live_power_max: 150.0,
            live_speed_min: 50.0,
            ..adjustable()
        };
        // the program asks S100 of a limit of S400: the power may go up to 150 percent, not to 151, and the head may go down to 50 percent
        running_job(&e, &wide, "M4 S100\nG1 X100 F60\nM5");
        assert!(e
            .adjust("l1", &wide, &json!({"power_pct": 150, "speed_pct": 50}))
            .is_ok());
        let over = e.adjust("l1", &wide, &json!({"power_pct": 151}));
        assert!(
            matches!(over, Err(PluginError::Coded("laser_adjust_limit", _))),
            "{over:?}"
        );
        let slow = e.adjust("l1", &wide, &json!({"speed_pct": 49}));
        assert!(
            matches!(slow, Err(PluginError::Coded("laser_adjust_limit", _))),
            "{slow:?}"
        );
        // a job that already asks the limit of the machine (S400, 40 percent) cannot be raised at all, whatever the server says; the same for the feed limit
        let e2 = LaserEngine::default();
        let loose = LaserConfig {
            live_power_max: 200.0,
            ..adjustable()
        };
        running_job(&e2, &loose, "M4 S400\nG1 X100 F6000\nM5");
        for bad in [json!({"power_pct": 101}), json!({"speed_pct": 101})] {
            let r = e2.adjust("l1", &loose, &bad);
            assert!(
                matches!(r, Err(PluginError::Coded("laser_adjust_limit", _))),
                "{bad}: {r:?}"
            );
        }
        assert!(e2
            .adjust("l1", &loose, &json!({"power_pct": 100, "speed_pct": 100}))
            .is_ok());
    }

    #[test]
    fn the_bounds_of_an_adjustment_come_from_the_server_the_machine_and_the_program() {
        let cfg = LaserConfig {
            live_power_max: 150.0,
            live_speed_min: 60.0,
            ..adjustable()
        };
        // S100 of a limit of S400: the server says 150, the machine would allow 400
        let b = adjust_bounds(&cfg, 100.0, 60.0);
        assert_eq!((b.power_min, b.power_max), (10.0, 150.0));
        assert_eq!((b.speed_min, b.speed_max), (60.0, 200.0));
        // S300: the machine allows 133 percent of it, which is less than the server says
        let b = adjust_bounds(&cfg, 300.0, 4000.0);
        assert_eq!(b.power_max, 133.0);
        assert_eq!(b.speed_max, 150.0);
        // the limit itself leaves no room, and nothing to burn or to move keeps the planned value as the most
        let b = adjust_bounds(&cfg, 400.0, 6000.0);
        assert_eq!((b.power_max, b.speed_max), (100.0, 100.0));
        let b = adjust_bounds(&cfg, 0.0, 0.0);
        assert_eq!((b.power_max, b.speed_max), (100.0, 100.0));
        // the defaults of the server only lower and only raise
        let b = adjust_bounds(&adjustable(), 100.0, 60.0);
        assert_eq!((b.power_max, b.speed_min), (100.0, 100.0));
    }

    #[test]
    fn a_simulated_job_goes_on_at_the_new_speed_from_where_it_was_and_shows_the_new_power() {
        let e = LaserEngine::default();
        let cfg = adjustable();
        let id = running_job(&e, &cfg, "M4 S100\nG1 X100 F60\nM5");
        // 10 s of work were done
        e.jobs.locked().get_mut(&id).unwrap().clock.set_ran_s(10.0);
        let first = e.jobs.locked().get(&id).unwrap().work_s();
        assert!((first - 10.0).abs() < 1e-9, "{first}");
        e.adjust("l1", &cfg, &json!({"speed_pct": 200})).unwrap();
        let kept = e.jobs.locked().get(&id).unwrap().work_s();
        assert!((kept - 10.0).abs() < 1e-9, "the work done is kept: {kept}");
        // 5 more seconds at twice the speed are 10 seconds of work
        e.jobs.locked().get_mut(&id).unwrap().clock.set_ran_s(5.0);
        let later = e.jobs.locked().get(&id).unwrap().work_s();
        assert!((later - 20.0).abs() < 1e-9, "{later}");
        // the power the head shows is the adjusted one
        let planned = e.jobs.locked().get(&id).unwrap().steps[0].s;
        e.adjust("l1", &cfg, &json!({"power_pct": 50})).unwrap();
        e.status(&id).unwrap();
        let shown = e.detail("l1", &cfg)["power"]["s"].as_f64().unwrap();
        assert!((shown - planned * 0.5).abs() < 1e-9, "{shown} {planned}");
        // the detail of the adjustment says what is allowed and what is set
        let view = e.adjust_view("l1", &cfg);
        assert_eq!(view["enabled"], true);
        assert_eq!(view["job"], id.as_str());
        assert_eq!(view["now"]["power_pct"], 50.0);
        assert_eq!(view["bounds"]["power_pct"]["max"], 100.0);
        assert_eq!(view["bounds"]["speed_pct"]["min"], 100.0);
    }

    #[test]
    fn the_overrides_of_a_real_controller_go_back_to_100_when_the_job_ends_and_only_once() {
        let e = LaserEngine::default();
        let cfg = adjustable();
        let id = job(
            &e,
            &cfg,
            json!({"kind": "gcode", "text": "M4 S100\nG1 X100 F60\nM5"}),
        );
        e.start_real("l1", &id).unwrap();
        // 100 and 100 move nothing
        let same = e.adjust("l1", &cfg, &json!({"power_pct": 100})).unwrap();
        assert!(same.real);
        assert!(!e.take_override_reset(&id));
        let moved = e
            .adjust("l1", &cfg, &json!({"power_pct": 80, "speed_pct": 120}))
            .unwrap();
        assert_eq!((moved.from_power_pct, moved.power_pct), (100.0, 80.0));
        // it runs: nothing goes back yet
        assert!(!e.take_override_reset(&id));
        // a change that could not be sent is put back
        e.restore_adjust(&id, moved.from_power_pct, moved.from_speed_pct);
        let back = e.adjust("l1", &cfg, &json!({"power_pct": 90})).unwrap();
        assert_eq!((back.from_power_pct, back.from_speed_pct), (100.0, 100.0));
        e.stop(&id).unwrap();
        assert!(e.take_override_reset(&id));
        assert!(!e.take_override_reset(&id));
        assert!(!e.take_override_reset("no-such-job"));
    }

    #[test]
    fn a_job_prepared_before_the_stop_cannot_start_on_the_latched_machine() {
        let e = LaserEngine::default();
        let slow = LaserConfig {
            sim_rate: 1.0,
            ..LaserConfig::default()
        };
        let running = job(&e, &slow, json!({"kind": "gcode", "text": "G1 X100 F60"}));
        let waiting = job(&e, &slow, json!({"kind": "gcode", "text": "G1 X10 F60"}));
        e.start("l1", &running).unwrap();
        e.stop(&running).unwrap();
        let r = e.start("l1", &waiting);
        assert!(matches!(
            r,
            Err(PluginError::Coded("laser_estop_latched", _))
        ));
        assert_eq!(e.status(&waiting).unwrap().state, WorkState::Queued);
    }

    #[test]
    fn a_machine_set_not_to_latch_goes_on_after_a_stop() {
        let e = LaserEngine::default();
        let cfg = LaserConfig {
            sim_rate: 1.0,
            latch_on_stop: false,
            ..LaserConfig::default()
        };
        let id = job(&e, &cfg, json!({"kind": "gcode", "text": "G1 X100 F60"}));
        e.start("l1", &id).unwrap();
        e.stop(&id).unwrap();
        assert!(!e.latched("l1"));
        assert_eq!(e.stop(&id), Err(PluginError::NotInState));
    }

    #[test]
    fn a_test_fire_is_held_to_the_limits_and_makes_a_short_job() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let r = |req: Value| e.prepare("l1", &cfg, &req);
        assert!(r(json!({"kind": "test_fire", "power_pct": 1, "seconds": 0.5})).is_ok());
        assert!(matches!(
            r(json!({"kind": "test_fire", "power_pct": 10, "seconds": 0.5})),
            Err(PluginError::Coded("test_fire_refused", _))
        ));
        assert!(matches!(
            r(json!({"kind": "test_fire", "power_pct": 41, "seconds": 0.5})),
            Err(PluginError::Coded("laser_power_limit", _))
        ));
        for bad in [
            json!({"kind": "test_fire", "power_pct": 1, "seconds": 1.5}),
            json!({"kind": "test_fire", "power_pct": 0, "seconds": 0.5}),
            json!({"kind": "test_fire", "seconds": 0.5}),
            json!({"kind": "test_fire", "power_pct": 1}),
            json!({"kind": "burn"}),
            json!({"text": "G1 X1"}),
            json!({"kind": "gcode"}),
            json!({"kind": "gcode", "text": "G1 X1 F10", "power_scale_pct": 0}),
        ] {
            assert!(matches!(r(bad.clone()), Err(PluginError::Bad(_))), "{bad}");
        }
    }

    #[test]
    fn the_view_has_the_numbers_and_a_drawing_of_at_most_two_thousand_points() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let mut text = String::from("M4 S100\n");
        for i in 0..5000 {
            text.push_str(&format!("G1 X{} Y{} F600\n", i % 300, (i / 300) % 300));
        }
        let p = e
            .prepare("l1", &cfg, &json!({"kind": "gcode", "text": text}))
            .unwrap();
        assert_eq!(p.view["lines"], 5002);
        assert_eq!(p.view["beam_off_added"], true);
        assert!(p.view["path"].as_array().unwrap().len() <= 2000);
        assert!(p.view["estimate_s"].as_f64().unwrap() > 0.0);
        assert_eq!(p.view["limit_s"], 400.0);
    }

    #[test]
    fn a_discarded_job_is_lost_and_an_unknown_one_is_refused() {
        let e = LaserEngine::default();
        let cfg = engine_cfg();
        let id = job(&e, &cfg, json!({"kind": "gcode", "text": "G1 X1 F60"}));
        e.discard(&id);
        assert!(matches!(e.status(&id), Err(PluginError::Failed(_))));
        assert!(matches!(e.start("l1", &id), Err(PluginError::Bad(_))));
        assert!(matches!(e.stop("nope"), Err(PluginError::Bad(_))));
    }

    #[test]
    fn the_inputs_are_read_from_the_pins_of_the_grbl_status_by_the_rules_of_the_machine() {
        let d = LaserConfig::default();
        // no pin is set by default: the enclosure counts as open, the air as off and the head as not focused, whatever the pins say
        assert_eq!(
            (d.pin_enclosure_closed, d.pin_air_assist_on, d.pin_focused),
            (None, None, None)
        );
        for pins in ["", "D", "XD", "3P"] {
            assert_eq!(
                Inputs::from_pins(pins, &d),
                Inputs {
                    enclosure_closed: false,
                    air_assist_on: false,
                    focused: false
                },
                "{pins}"
            );
        }
        // with the door pin of GRBL set (reported while the door is open), the enclosure is closed while the pin is not reported
        let door = LaserConfig::from_settings(&json!({"pin_enclosure_closed": "!D"})).unwrap();
        assert!(Inputs::from_pins("", &door).enclosure_closed);
        assert!(!Inputs::from_pins("XD", &door).enclosure_closed);
        let cfg = LaserConfig::from_settings(
            &json!({"pin_enclosure_closed": "!D", "pin_air_assist_on": "3", "pin_focused": "!P"}),
        )
        .unwrap();
        assert_eq!(
            Inputs::from_pins("3", &cfg),
            Inputs {
                enclosure_closed: true,
                air_assist_on: true,
                focused: true
            }
        );
        assert_eq!(
            Inputs::from_pins("DP", &cfg),
            Inputs {
                enclosure_closed: false,
                air_assist_on: false,
                focused: false
            }
        );
        let none = LaserConfig::from_settings(&json!({"pin_enclosure_closed": ""})).unwrap();
        assert!(
            !Inputs::from_pins("", &none).enclosure_closed,
            "no rule: the enclosure counts as open"
        );
        for bad in [
            json!({"pin_focused": "dd"}),
            json!({"pin_focused": "d"}),
            json!({"pin_air_assist_on": 3}),
        ] {
            assert!(LaserConfig::from_settings(&bad).is_err(), "{bad}");
        }
        assert_eq!(
            pins_of_status("<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:XD>").unwrap(),
            "XD"
        );
        assert_eq!(
            pins_of_status("<Idle|MPos:0.000,0.000,0.000|FS:0,0>").unwrap(),
            ""
        );
        assert_eq!(pins_of_status("Pn:D").unwrap(), "D");
        assert!(pins_of_status("Pn:d;rm").is_err());
        // a reading made from the pins is the reading in force
        let e = LaserEngine::default();
        e.record_inputs("l1", Inputs::from_pins("D", &door));
        let mut live = LaserConfig::default();
        e.resolve_inputs("l1", &mut live);
        assert_eq!(
            (live.inputs_from, live.enclosure_closed),
            ("reading", false)
        );
        // with no pin set, a fresh reading still keeps the laser from firing: the enclosure counts as open
        e.record_inputs("l2", Inputs::from_pins("", &d));
        let mut unset = LaserConfig::default();
        e.resolve_inputs("l2", &mut unset);
        assert_eq!(
            (unset.inputs_from, unset.enclosure_closed),
            ("reading", false)
        );
    }

    #[test]
    fn a_move_of_z_is_refused_with_the_beam_off_and_on() {
        assert_eq!(err("G0 Z-50").code, "bad_gcode");
        assert_eq!(err("M3 S100\nG1 Z-1 F10").code, "bad_gcode");
        assert!(analyze("G0 Z0 X1", &lim(), (0.0, 0.0), 100.0).is_ok());
    }
}
