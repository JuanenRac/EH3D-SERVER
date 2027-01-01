// =============================================================================
// EH3D-SERVER - src/printer3d.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The 3D printers of the server: a queue of prints with the hands of a person on it, the limits of temperature of each model, the checks that go on while a printer heats and
//! prints, and an emergency stop that latches until an administrator releases it. The plugin `printer3d` (`src/plugin_printer3d.rs`) only hands the machines of the server to this
//! engine; the printer itself is behind a driver (`src/printer_drivers.rs`): the simulator that is here, Klipper through Moonraker, or OctoPrint.
//!
//! Nothing starts by itself unless the machine is set to (`auto_start_queue`, off by default). A program is read before it is accepted: a temperature over a limit refuses the
//! whole program, `M112` is refused (the emergency stop is a route, not a line of a file), a move past the bed is refused. The limits of temperature come from the profile of the
//! model (the numbers the maker gives) and a setting may only lower them or, up to a hard maximum, raise them. While a printer is polled the engine watches every heater: a reading
//! that is not a reading (a broken sensor), a heater that does not get to its target in time, one that wanders off its target or runs past its limit stops the printer and
//! latches the machine. The simulator heats and cools with a first-order model and can be made to fail in each of those ways.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::bambu::normalize_fingerprint;
use crate::bambu_mqtt::BambuTlsLink;
use crate::gcode;
use crate::latches::Latches;
use crate::plugins::{PluginError, PluginResult, PluginStatus, Prepared, WorkState};
use crate::printer_drivers::{
    moonraker_shape, octoprint_shape, DriverError, DriverResult, Heater, MoonrakerDriver,
    OctoPrintDriver, PrinterDriver, PrinterJob, PrinterState, TcpHttp,
};
use crate::printer_lan::{BambuDriver, ConnectError, MarlinDriver, SimBambu, SimSerial};
use crate::simjobs::{flag_in, known_keys, num, number_in, round2};
use crate::sync::Locked;

/// The hard maximum of each limit of temperature: no setting goes over it.
pub const HARD_MAX: [(&str, f64); 3] = [("hotend", 450.0), ("bed", 150.0), ("chamber", 100.0)];

/// The limits of temperature the makers give, by model: `(model, hotend, bed, chamber, what it is)`. A chamber of 0 is a printer with no heater for it. These are the numbers of the
/// makers' own specifications as the project knows them; a person who sells or builds with another model sets the limits in the settings.
pub const PROFILES: &[(&str, f64, f64, f64, &str)] = &[
    (
        "generic",
        260.0,
        100.0,
        60.0,
        "any printer: the conservative limits of the server",
    ),
    ("bambu_a1", 300.0, 100.0, 0.0, "Bambu Lab A1"),
    ("bambu_a1_mini", 300.0, 80.0, 0.0, "Bambu Lab A1 mini"),
    (
        "bambu_p1s",
        300.0,
        100.0,
        0.0,
        "Bambu Lab P1S (the chamber has no heater)",
    ),
];

/// The settings a printer machine may have: key and what it takes.
pub const SETTINGS_HELP: &[(&str, &str)] = &[
    ("model", "the model: generic (the default), bambu_a1, bambu_a1_mini or bambu_p1s; its profile gives the limits of temperature"),
    ("connection", "how the printer is reached: {\"kind\": \"demo\"} (the simulator, the default), {\"kind\": \"moonraker\", \"url\": \"http://host:7125\", \"api_key\": \"...\"} or {\"kind\": \"octoprint\", \"url\": ..., \"api_key\": ...}; the key is never shown again; {\"kind\": \"marlin\", \"port\": \"sim\", \"baud\": 115200} is a Marlin printer on a serial line (only the simulated line is served); {\"kind\": \"bambu_lan\", \"host\": \"sim\", \"serial\": \"...\", \"fingerprint\": \"<sha256 of the certificate>\", \"api_key\": \"<access code>\"} is a Bambu Lab printer in LAN mode, an EXPERIMENT: host \"sim\" is the simulated printer and the address of a real printer is reached only when the server allows it (bambu_lan_enabled, off by default); a certificate is never accepted unless it is the pinned one"),
    ("hotend_max_c", "the hottest the hotend may be asked, 0 to 450 (the profile of the model by default)"),
    ("bed_max_c", "the hottest the bed may be asked, 0 to 150 (the profile by default)"),
    ("chamber_max_c", "the hottest the chamber may be asked, 0 to 100 (the profile by default; 0 is a printer with no chamber heater)"),
    ("heat_timeout_s", "a heater that does not get to its target in this time stops the job, 30 to 3600 (900 by default)"),
    ("temp_deviation_c", "a heater this far from its target for deviation_s latches the machine, 1 to 50 (15 by default)"),
    ("deviation_s", "how long the deviation lasts before it latches, 1 to 120 (10 by default)"),
    ("min_temp_c", "a reading below this is a broken sensor, -50 to 50 (5 by default)"),
    ("max_feed_mm_s", "the fastest feed a program may ask, 1 to 500 (200 by default)"),
    ("max_accel_mm_s2", "the greatest acceleration a program may ask (M204, SET_VELOCITY_LIMIT), 100 to 50000 (10000 by default)"),
    ("max_jerk_mm_s", "the greatest jerk a program may ask (M205, SQUARE_CORNER_VELOCITY), 0 to 100 (20 by default)"),
    ("max_pressure_advance", "the greatest pressure advance a program may ask (M900, M572, SET_PRESSURE_ADVANCE), 0 to 10 (2 by default)"),
    ("max_filament_change_mm", "the longest filament a change of filament (M600) may pull back or load, 0 to 2000 (600 by default)"),
    ("bed_x_mm", "the bed along X, 10 to 2000: a program that goes past it is refused (not set: not checked)"),
    ("bed_y_mm", "the bed along Y, 10 to 2000 (not set: not checked)"),
    ("bed_z_mm", "the height of the printer, 10 to 2000 (not set: not checked)"),
    ("preheat_default_hotend_c", "the hotend target of a preheat that names none, 0 to 450 (200 by default)"),
    ("preheat_default_bed_c", "the bed target of a preheat that names none, 0 to 150 (60 by default)"),
    ("poll_ms", "how often the printer is asked, 200 to 10000 (1000 by default)"),
    ("auto_start_queue", "the next queued job starts by itself when the printer is free (false by default: a person starts every print)"),
    ("compat", "the answers shaped like another program's (GET .../compat/moonraker and .../compat/octoprint): off (the default), moonraker, octoprint or both"),
    ("compat_start", "a program that uses the write routes of Moonraker or OctoPrint may start a print that waits in the queue (false by default: a person starts it with the routes of the server; pausing and cancelling work for any key that may write)"),
    ("allow_extra_commands", "a program may carry numbered commands and Klipper macros that the server does not judge (false by default: only the ones it knows are taken); the ones that are always refused stay refused"),
    ("step_ms", "the milliseconds one line of a program takes in the simulator, 0 to 3600000 (20 by default)"),
    ("sim_rate", "how many times faster than real time the simulator works, 0 to 100000 (1 by default; 0 is no waiting)"),
    ("sim_fault", "makes the simulator fail: none (the default), thermal_runaway, sensor_lost or disconnect"),
];

/// The most lines of a manual command list.
pub const MAX_COMMANDS: usize = 50;
/// The slack, in degrees, within which a heater is at its target.
const AT_TARGET_C: f64 = 2.0;
/// The most samples of temperature kept.
const HISTORY: usize = 120;
/// The polls in a row that get no answer before a job is failed for it.
const MISSED_POLLS: u32 = 3;
/// After a start that got no answer, how many times and how far apart the printer is asked whether it took the job after all, before the heaters are switched off.
const SETTLE_LOOKS: u32 = 3;
const SETTLE_WAIT: Duration = Duration::from_millis(if cfg!(test) { 5 } else { 1000 });
/// The states in which a printer is known to have no job. A printer that is busy, held, in error, in emergency or offline is not one of them.
const NO_JOB_STATES: [&str; 4] = ["idle", "finished", "cancelled", "failed"];
/// The longest there may be between two looks at a hot printer: after a longer gap nothing is known of what it did meanwhile and the count starts again.
const IDLE_LOOK_GAP: Duration = Duration::from_secs(300);

/// A printer seen hot with no job.
struct IdleHot {
    since: Instant,
    seen: Instant,
    targets: Vec<(&'static str, f64)>,
    /// The order to switch off was not taken; it is said once.
    refused: bool,
}

/// What a look at a printer left hot did: the heaters it told to go off and whether every order was taken.
#[derive(Debug, Clone, PartialEq)]
pub struct IdleOff {
    pub heaters: Vec<&'static str>,
    pub sent: bool,
}

/// Whether the printer is known to have no job. A word of Klipper that the server does not know, or none at all, is not taken for idle.
fn known_to_have_no_job(cfg: &PrinterConfig, st: &PrinterState) -> bool {
    NO_JOB_STATES.contains(&st.state)
        && (!matches!(cfg.connection, Connection::Moonraker { .. })
            || matches!(st.raw.as_str(), "standby" | "complete" | "cancelled"))
}

/// How the printer is reached.
#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    Demo,
    Moonraker {
        url: String,
        api_key: Option<String>,
    },
    OctoPrint {
        url: String,
        api_key: Option<String>,
    },
    /// A Marlin printer on a serial line. Only the simulated line (`port` is `sim`) is served.
    Marlin {
        port: String,
        baud: u32,
    },
    /// A Bambu Lab printer in LAN mode (an experiment). Only the simulated printer (`host` is `sim`) is served. `access_code` is the access code of the printer (kept
    /// like the key of the API of the other printers), `fingerprint` the SHA-256 of the certificate the printer must show: with none, the connection is refused.
    BambuLan {
        host: String,
        serial: String,
        access_code: Option<String>,
        fingerprint: Option<String>,
    },
}

impl Connection {
    /// The word the settings and the detail of the machine call it by.
    pub fn name(&self) -> &'static str {
        match self {
            Connection::Demo => "demo",
            Connection::Moonraker { .. } => "moonraker",
            Connection::OctoPrint { .. } => "octoprint",
            Connection::Marlin { .. } => "marlin",
            Connection::BambuLan { .. } => "bambu_lan",
        }
    }
}

/// What the server allows for the LAN link to a real Bambu Lab printer: the switch and the numbers of `server.cfg`. It is not a setting of a machine, so a machine cannot turn it
/// on; the plugin fills it in from the server each time it reads the settings of a machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BambuLanPolicy {
    /// Off by default: only the simulated printer (`host` is `sim`) is served.
    pub enabled: bool,
    /// The port of the broker of the printer.
    pub port: u16,
    /// How long, in seconds, a connection and each answer may take.
    pub timeout_s: u64,
}

impl Default for BambuLanPolicy {
    fn default() -> Self {
        BambuLanPolicy {
            enabled: false,
            port: 8883,
            timeout_s: 5,
        }
    }
}

/// Whether orders may leave for a Klipper or OctoPrint printer on the network (`printer3d_lan_enabled`). It is shared with the policy of the server, not copied, so
/// that a change is seen at once. On as it comes.
#[derive(Debug, Clone)]
pub struct OrderSwitch(Arc<AtomicBool>);

impl OrderSwitch {
    pub fn new(on: bool) -> OrderSwitch {
        OrderSwitch(Arc::new(AtomicBool::new(on)))
    }

    pub fn set(&self, on: bool) {
        self.0.store(on, Ordering::SeqCst);
    }

    pub fn on(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

impl Default for OrderSwitch {
    fn default() -> Self {
        OrderSwitch::new(true)
    }
}

impl PartialEq for OrderSwitch {
    fn eq(&self, other: &Self) -> bool {
        self.on() == other.on()
    }
}

/// The settings of a printer machine, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct PrinterConfig {
    pub model: String,
    pub connection: Connection,
    pub limits: [f64; 3],
    pub heat_timeout_s: f64,
    pub temp_deviation_c: f64,
    pub deviation_s: f64,
    pub min_temp_c: f64,
    pub max_feed_mm_s: f64,
    pub max_accel_mm_s2: f64,
    pub max_jerk_mm_s: f64,
    pub max_pressure_advance: f64,
    pub max_filament_change_mm: f64,
    pub bed: [Option<f64>; 3],
    pub preheat_hotend_c: f64,
    pub preheat_bed_c: f64,
    pub poll_ms: f64,
    pub auto_start_queue: bool,
    pub compat: String,
    pub compat_start: bool,
    pub allow_extra_commands: bool,
    pub step_ms: f64,
    pub sim_rate: f64,
    pub sim_fault: String,
    /// What the server allows for a real Bambu Lab printer (not read from the settings of the machine).
    pub bambu_lan: BambuLanPolicy,
    /// The switch `printer_public_addresses` of `server.cfg` (not read from the settings of the machine): off, a printer is reached only on a private network,
    /// a VPN or this computer.
    pub public_addresses: bool,
    /// The switch `printer3d_lan_enabled` of the server (not read from the settings of the machine).
    pub orders: OrderSwitch,
}

impl Default for PrinterConfig {
    fn default() -> Self {
        PrinterConfig {
            model: "generic".into(),
            connection: Connection::Demo,
            limits: [260.0, 100.0, 60.0],
            heat_timeout_s: 900.0,
            temp_deviation_c: 15.0,
            deviation_s: 10.0,
            min_temp_c: 5.0,
            max_feed_mm_s: 200.0,
            max_accel_mm_s2: 10_000.0,
            max_jerk_mm_s: 20.0,
            max_pressure_advance: 2.0,
            max_filament_change_mm: 600.0,
            bed: [None; 3],
            preheat_hotend_c: 200.0,
            preheat_bed_c: 60.0,
            poll_ms: 1000.0,
            auto_start_queue: false,
            compat: "off".into(),
            compat_start: false,
            allow_extra_commands: false,
            step_ms: 20.0,
            sim_rate: 1.0,
            sim_fault: "none".into(),
            bambu_lan: BambuLanPolicy::default(),
            public_addresses: false,
            orders: OrderSwitch::default(),
        }
    }
}

fn heater_index(name: &str) -> Option<usize> {
    ["hotend", "bed", "chamber"].iter().position(|h| *h == name)
}

impl PrinterConfig {
    pub fn from_settings(settings: &Value) -> Result<PrinterConfig, String> {
        let keys: Vec<&str> = SETTINGS_HELP.iter().map(|(k, _)| *k).collect();
        known_keys(settings, &keys, "a 3D printer")?;
        let mut c = PrinterConfig::default();
        if let Some(m) = settings.get("model") {
            let name = m.as_str().ok_or("model is a text")?;
            let p = PROFILES.iter().find(|p| p.0 == name).ok_or_else(|| {
                format!(
                    "model is one of {}",
                    PROFILES.iter().map(|p| p.0).collect::<Vec<_>>().join(", ")
                )
            })?;
            c.model = name.to_string();
            c.limits = [p.1, p.2, p.3];
        }
        for (i, key) in ["hotend_max_c", "bed_max_c", "chamber_max_c"]
            .into_iter()
            .enumerate()
        {
            if let Some(n) = number_in(settings, key, 0.0, HARD_MAX[i].1)? {
                c.limits[i] = n;
            }
        }
        if let Some(n) = number_in(settings, "heat_timeout_s", 30.0, 3600.0)? {
            c.heat_timeout_s = n;
        }
        if let Some(n) = number_in(settings, "temp_deviation_c", 1.0, 50.0)? {
            c.temp_deviation_c = n;
        }
        if let Some(n) = number_in(settings, "deviation_s", 1.0, 120.0)? {
            c.deviation_s = n;
        }
        if let Some(n) = number_in(settings, "min_temp_c", -50.0, 50.0)? {
            c.min_temp_c = n;
        }
        if let Some(n) = number_in(settings, "max_feed_mm_s", 1.0, 500.0)? {
            c.max_feed_mm_s = n;
        }
        for (key, low, high, value) in [
            ("max_accel_mm_s2", 100.0, 50_000.0, &mut c.max_accel_mm_s2),
            ("max_jerk_mm_s", 0.0, 100.0, &mut c.max_jerk_mm_s),
            (
                "max_pressure_advance",
                0.0,
                10.0,
                &mut c.max_pressure_advance,
            ),
            (
                "max_filament_change_mm",
                0.0,
                2000.0,
                &mut c.max_filament_change_mm,
            ),
        ] {
            if let Some(n) = number_in(settings, key, low, high)? {
                *value = n;
            }
        }
        for (i, key) in ["bed_x_mm", "bed_y_mm", "bed_z_mm"].into_iter().enumerate() {
            c.bed[i] = number_in(settings, key, 10.0, 2000.0)?;
        }
        c.preheat_hotend_c = c.preheat_hotend_c.min(c.limits[0]);
        c.preheat_bed_c = c.preheat_bed_c.min(c.limits[1]);
        if let Some(n) = number_in(settings, "preheat_default_hotend_c", 0.0, 450.0)? {
            c.preheat_hotend_c = n;
        }
        if let Some(n) = number_in(settings, "preheat_default_bed_c", 0.0, 150.0)? {
            c.preheat_bed_c = n;
        }
        if c.preheat_hotend_c > c.limits[0] || c.preheat_bed_c > c.limits[1] {
            return Err("the default preheat is over a limit of temperature of the machine".into());
        }
        if let Some(n) = number_in(settings, "poll_ms", 200.0, 10_000.0)? {
            c.poll_ms = n;
        }
        if let Some(n) = number_in(settings, "step_ms", 0.0, 3_600_000.0)? {
            c.step_ms = n;
        }
        if let Some(n) = number_in(settings, "sim_rate", 0.0, 100_000.0)? {
            c.sim_rate = n;
        }
        if let Some(b) = flag_in(settings, "auto_start_queue")? {
            c.auto_start_queue = b;
        }
        if let Some(b) = flag_in(settings, "compat_start")? {
            c.compat_start = b;
        }
        if let Some(b) = flag_in(settings, "allow_extra_commands")? {
            c.allow_extra_commands = b;
        }
        if let Some(v) = settings.get("compat") {
            match v.as_str() {
                Some(w @ ("off" | "moonraker" | "octoprint" | "both")) => c.compat = w.to_string(),
                _ => return Err("compat is off, moonraker, octoprint or both".into()),
            }
        }
        if let Some(v) = settings.get("sim_fault") {
            match v.as_str() {
                Some(w @ ("none" | "thermal_runaway" | "sensor_lost" | "disconnect")) => {
                    c.sim_fault = w.to_string()
                }
                _ => {
                    return Err(
                        "sim_fault is none, thermal_runaway, sensor_lost or disconnect".into(),
                    )
                }
            }
        }
        if let Some(conn) = settings.get("connection") {
            let url = || -> Result<String, String> {
                let url = conn
                    .get("url")
                    .and_then(Value::as_str)
                    .ok_or("a connection to a printer has its `url`")?;
                TcpHttp::new(url, Duration::from_secs(1))?;
                Ok(url.to_string())
            };
            let key = || -> Result<Option<String>, String> {
                match conn.get("api_key") {
                    None | Some(Value::Null) => Ok(None),
                    // the key goes into a header of the request: printable ASCII with no space, nothing that ends a line
                    Some(Value::String(k))
                        if k.len() <= 200 && k.chars().all(|c| c.is_ascii_graphic()) =>
                    {
                        Ok(Some(k.clone()))
                    }
                    Some(_) => Err(
                        "api_key is a text of up to 200 printable characters with no spaces".into(),
                    ),
                }
            };
            c.connection = match conn.get("kind").and_then(Value::as_str) {
                Some("demo") => Connection::Demo,
                Some("moonraker") => Connection::Moonraker {
                    url: url()?,
                    api_key: key()?,
                },
                Some("octoprint") => Connection::OctoPrint {
                    url: url()?,
                    api_key: key()?,
                },
                Some("marlin") => {
                    let port = conn
                        .get("port")
                        .and_then(Value::as_str)
                        .ok_or("a connection to a Marlin printer has its `port`")?;
                    if port != "sim" {
                        return Err("the serial line of a real Marlin printer is not served yet: port is \"sim\", the simulated line".into());
                    }
                    let baud = match conn.get("baud") {
                        None => 115_200,
                        Some(v) => v
                            .as_u64()
                            .filter(|b| (1200..=2_000_000).contains(b))
                            .ok_or("baud is a number from 1200 to 2000000")?
                            as u32,
                    };
                    Connection::Marlin {
                        port: port.to_string(),
                        baud,
                    }
                }
                Some("bambu_lan") => {
                    let host = conn
                        .get("host")
                        .and_then(Value::as_str)
                        .ok_or("a connection to a Bambu printer has its `host`")?;
                    let address_chars = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '-';
                    if host.is_empty() || host.len() > 253 || !host.chars().all(address_chars) {
                        return Err("host is \"sim\" (the simulated printer) or the IP address or the name of a real printer: letters, digits, dots and hyphens".into());
                    }
                    let serial = conn
                        .get("serial")
                        .and_then(Value::as_str)
                        .filter(|s| {
                            (8..=32).contains(&s.len()) && s.chars().all(|c| c.is_ascii_alphanumeric())
                        })
                        .ok_or("serial is the serial number of the printer: 8 to 32 letters and digits")?;
                    let fingerprint = match conn.get("fingerprint") {
                        None | Some(Value::Null) => None,
                        Some(Value::String(f)) => Some(normalize_fingerprint(f).ok_or(
                            "fingerprint is the SHA-256 of the certificate: 64 hexadecimal digits",
                        )?),
                        Some(_) => return Err("fingerprint is a text".into()),
                    };
                    Connection::BambuLan {
                        host: host.to_string(),
                        serial: serial.to_string(),
                        access_code: key()?,
                        fingerprint,
                    }
                }
                _ => {
                    return Err(
                        "connection.kind is demo, moonraker, octoprint, marlin or bambu_lan".into(),
                    )
                }
            };
        }
        Ok(c)
    }

    pub fn limit(&self, heater: &str) -> f64 {
        heater_index(heater).map_or(0.0, |i| self.limits[i])
    }
}

/// A refusal or a fault: one of the codes of the catalog of errors and what is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct Fault {
    pub code: &'static str,
    pub detail: String,
}

impl From<Fault> for PluginError {
    fn from(e: Fault) -> PluginError {
        PluginError::Coded(e.code, e.detail)
    }
}

fn fail<T>(code: &'static str, detail: String) -> Result<T, Fault> {
    Err(Fault { code, detail })
}

// ---- the program -----------------------------------------------------------------------------------------------------------------------

/// What reading a program found.
#[derive(Debug, Clone, PartialEq)]
pub struct Scan {
    pub lines: usize,
    pub layers: u64,
    pub max_hotend_c: f64,
    pub max_bed_c: f64,
    pub max_feed_mm_s: f64,
    pub travel_mm: f64,
    pub estimate_s: f64,
    /// The first line (counted from 1) of each layer.
    pub layer_starts: Vec<usize>,
    /// The lines that call a macro of the firmware by its name (Klipper), which the server cannot judge: they are taken, and counted.
    pub macros: u64,
    /// The lines that stop the print and wait for a person: `M600` (a change of filament) and the macro `PAUSE`.
    pub pauses: usize,
    /// The program leaves the printer in relative distances or in inches, which it remembers for whatever is sent next.
    pub leaves_other_mode: bool,
}

/// The macros of Klipper that stop the printer or restart its software: not part of a program, as `M112` is not (the stop is a route).
const MACROS_REFUSED: [&str; 4] = ["EMERGENCY_STOP", "FIRMWARE_RESTART", "RESTART", "SHUTDOWN"];

/// The macros of Klipper that move the printer where the limits of the bed cannot follow, change its limits or its configuration, or run a program: they are refused as `G92`
/// of the axes is (`SET_VELOCITY_LIMIT` is not here: its `VELOCITY` is judged against the feed the machine allows).
const MACROS_UNJUDGED: [&str; 12] = [
    "SET_KINEMATIC_POSITION",
    "SET_GCODE_OFFSET",
    "FORCE_MOVE",
    "SET_STEPPER_ENABLE",
    "STEPPER_BUZZ",
    "SAVE_CONFIG",
    "RUN_SHELL_COMMAND",
    "Z_OFFSET_APPLY_PROBE",
    "Z_OFFSET_APPLY_ENDSTOP",
    "SET_TMC_CURRENT",
    "SET_TMC_FIELD",
    "SDCARD_RESET_FILE",
];

/// The codes of numbered commands that move the head with no plain line (`G5`, `G6`, `G53`, `G60`, `G61`, `G38.x`) or change what the firmware keeps (the offset of the
/// origin, the end stops of the software, the steps per millimetre, the greatest feed, the cold extrusion, the saved settings): `(letter, number)` of the command, in tenths for `G`.
fn unjudged_numbered(words: &[(char, f64)]) -> Option<String> {
    for &(letter, value) in words {
        let (tenths, whole) = ((value * 10.0).round() as i64, value.round() as i64);
        match letter {
            'G' if matches!(tenths, 50 | 60 | 530 | 600 | 610) || (380..390).contains(&tenths) => {
                return Some(format!("G{}", num(value)));
            }
            'M' if matches!(
                whole,
                92 | 203 | 206 | 211 | 302 | 428 | 500..=504 | 665 | 666 | 851
            ) =>
            {
                return Some(format!("M{whole}"));
            }
            _ => {}
        }
    }
    None
}

/// The macros of Klipper the server knows: the ones PHOENIX-3DP writes or takes in a template, the usual ones of the start, end and pause of a print, and the
/// ones it judges, the cancel, the switching off of the heaters, the clearing of the mesh and the frame of a time lapse, and the labels of the objects that slicers write (as `M486`). A macro of the printer may heat or move, so any other is refused unless the machine takes extra commands.
const MACROS_KNOWN: [&str; 22] = [
    "START_PRINT",
    "PRINT_START",
    "END_PRINT",
    "PRINT_END",
    "PAUSE",
    "RESUME",
    "SET_HEATER_TEMPERATURE",
    "PID_CALIBRATE",
    "SET_VELOCITY_LIMIT",
    "SET_PRESSURE_ADVANCE",
    "SET_PRINT_STATS_INFO",
    "BED_MESH_CALIBRATE",
    "BED_MESH_PROFILE",
    "BED_MESH_CLEAR",
    "CANCEL_PRINT",
    "TURN_OFF_HEATERS",
    "TIMELAPSE_TAKE_FRAME",
    "QUAD_GANTRY_LEVEL",
    "Z_TILT_ADJUST",
    "EXCLUDE_OBJECT_DEFINE",
    "EXCLUDE_OBJECT_START",
    "EXCLUDE_OBJECT_END",
];

/// The parameters of `PRINT_START` and `START_PRINT` that are temperatures, by heater (hotend, bed, chamber).
const START_TEMPERATURES: [(&str, usize); 10] = [
    ("EXTRUDER", 0),
    ("EXTRUDER_TEMP", 0),
    ("HOTEND", 0),
    ("HOTEND_TEMP", 0),
    ("NOZZLE", 0),
    ("NOZZLE_TEMP", 0),
    ("BED", 1),
    ("BED_TEMP", 1),
    ("CHAMBER", 2),
    ("CHAMBER_TEMP", 2),
];

/// The most junction deviation of `M205 J`, in millimetres (the greatest Marlin takes).
const MAX_JUNCTION_MM: f64 = 0.3;
/// The highest a change of filament may lift the head, in millimetres.
const MAX_CHANGE_LIFT_MM: f64 = 100.0;

/// The numbered commands whose values are judged: acceleration, jerk, pressure advance and the change of filament.
const VALUE_COMMANDS: [i32; 5] = [204, 205, 572, 900, 600];

/// Judges the values of `M204`, `M205`, `M572`, `M900` and `M600` against the limits of the machine. `strict` (the machine takes no extra commands) also refuses a
/// word the command is not known to take and another command on the same line. `Err` is the code of the refusal and why.
fn judge_values(
    words: &[(char, f64)],
    cfg: &PrinterConfig,
    strict: bool,
) -> Result<(), (&'static str, String)> {
    let commands = words.iter().filter(|w| matches!(w.0, 'G' | 'M')).count();
    let Some(m) = words
        .iter()
        .filter(|w| w.0 == 'M')
        .find_map(|w| VALUE_COMMANDS.into_iter().find(|&m| f64::from(m) == w.1))
    else {
        return Ok(());
    };
    if strict && commands > 1 {
        return Err((
            "bad_gcode",
            format!("M{m} shares its line with another command"),
        ));
    }
    let bed = |axis: usize| cfg.bed[axis].unwrap_or(f64::MAX);
    let lowest = |axis: usize| {
        if cfg.bed[axis].is_some() {
            0.0
        } else {
            f64::MIN
        }
    };
    let (change, accel, jerk, advance) = (
        cfg.max_filament_change_mm,
        cfg.max_accel_mm_s2,
        cfg.max_jerk_mm_s,
        cfg.max_pressure_advance,
    );
    for &(letter, value) in words.iter().filter(|w| !matches!(w.0, 'G' | 'M' | 'N')) {
        let range = match (m, letter) {
            (204, 'S' | 'P' | 'R' | 'T') => Some((0.0, accel)),
            (205, 'X' | 'Y' | 'Z' | 'E') => Some((0.0, jerk)),
            (205, 'J') => Some((0.0, MAX_JUNCTION_MM)),
            (205, 'S' | 'T') => Some((0.0, cfg.max_feed_mm_s)),
            (205, 'B') => Some((0.0, 1_000_000.0)),
            (572, 'D') => Some((0.0, 15.0)),
            (572, 'S') => Some((0.0, advance)),
            (900, 'K' | 'L') => Some((0.0, advance)),
            (900, 'S' | 'T') => Some((0.0, 15.0)),
            (600, 'X') => Some((lowest(0), bed(0))),
            (600, 'Y') => Some((lowest(1), bed(1))),
            (600, 'Z') => Some((0.0, MAX_CHANGE_LIFT_MM.min(bed(2)))),
            // a retraction is written below zero
            (600, 'E') => Some((-change, change)),
            (600, 'U' | 'L') => Some((-change, change)),
            (600, 'B') => Some((0.0, 100.0)),
            (600, 'T') => Some((0.0, 15.0)),
            (600, 'R') => Some((0.0, cfg.limits[0])),
            _ => None,
        };
        match range {
            Some((low, high)) if value.is_finite() && value >= low && value <= high => {}
            Some((low, high)) => {
                let why = if value > high {
                    format!("over the {} the machine allows", num(high))
                } else {
                    format!("under {}", num(low))
                };
                return Err((
                    "program_over_limit",
                    format!("M{m} {letter}{} is {why}", num(value)),
                ));
            }
            None if strict => {
                return Err((
                    "bad_gcode",
                    format!("M{m} has the word {letter}, which the server does not judge"),
                ))
            }
            None => {}
        }
    }
    Ok(())
}

/// Judges the numbers in the parameters of a macro the server knows: temperatures of the start of a print, acceleration, jerk and pressure advance.
fn judge_macro(name: &str, rest: &str, cfg: &PrinterConfig) -> Result<(), (&'static str, String)> {
    let limited: Vec<(&str, f64)> = match name {
        "PRINT_START" | "START_PRINT" => START_TEMPERATURES
            .iter()
            .map(|&(key, heater)| (key, cfg.limits[heater]))
            .collect(),
        "SET_VELOCITY_LIMIT" => vec![
            ("ACCEL", cfg.max_accel_mm_s2),
            ("ACCEL_TO_DECEL", cfg.max_accel_mm_s2),
            ("SQUARE_CORNER_VELOCITY", cfg.max_jerk_mm_s),
        ],
        "SET_PRESSURE_ADVANCE" => vec![("ADVANCE", cfg.max_pressure_advance)],
        _ => Vec::new(),
    };
    for (key, limit) in limited {
        let Some(text) = macro_param(rest, key) else {
            continue;
        };
        match text.parse::<f64>() {
            Ok(v) if v.is_finite() && v <= limit => {}
            Ok(v) if v.is_finite() => {
                return Err((
                    "program_over_limit",
                    format!(
                        "the {key} of {name} is {}, over the {} the machine allows",
                        num(v),
                        num(limit)
                    ),
                ))
            }
            _ => return Err(("bad_gcode", format!("the {key} of {name} is not a number"))),
        }
    }
    Ok(())
}

/// Whether a numbered command is one the server judges or knows to change nothing that matters: moves and their modes, homing, the temperatures, the fans, the
/// motors on and off, texts, progress, pauses and the labels of objects.
fn known_command(letter: char, value: f64) -> bool {
    let tenths = (value * 10.0).round() as i64;
    let (whole, exact) = (tenths / 10, tenths % 10 == 0);
    match letter {
        'G' => exact && matches!(whole, 0..=4 | 17..=21 | 28 | 90..=92),
        // M862.x is the check of the printer that a program was made for
        'M' => {
            whole == 862
                || (exact
                    && matches!(
                        whole,
                        0..=2
                            | 17
                            | 18
                            | 73
                            | 82..=84
                            | 204
                            | 205
                            | 572
                            | 600
                            | 900
                            | 104..=107
                            | 109
                            | 114
                            | 115
                            | 117
                            | 118
                            | 140
                            | 141
                            | 190
                            | 191
                            | 220
                            | 221
                            | 300
                            | 303
                            | 400
                            | 486
                    ))
        }
        'T' => tenths == 0,
        _ => false,
    }
}

/// Why a numbered line is not one the server takes from a machine that does not take extra commands.
fn extra_command(words: &[(char, f64)]) -> Option<String> {
    let mut line = words.iter().filter(|w| w.0 != 'N');
    let &(first, number) = line.next()?;
    // `T` is a command where it starts the line; after that it is a parameter
    let commands: Vec<(char, f64)> = words
        .iter()
        .filter(|w| matches!(w.0, 'G' | 'M') || (first == 'T' && w.0 == 'T'))
        .copied()
        .collect();
    if commands.is_empty() {
        return (!words.iter().all(|w| matches!(w.0, 'F' | 'N')))
            .then(|| "a line with no command (a G or M word)".into());
    }
    // the rest of these lines is a name, not commands
    if first == 'M' && ((number.trunc() - 862.0).abs() < 0.5 || (number - 486.0).abs() < 0.05) {
        return None;
    }
    // the levelling of the bed and the retraction of the firmware only with nothing else on the line: their words move the head where nothing judges it
    let alone = line.next().is_none();
    for &(letter, value) in &commands {
        let bare = alone
            && letter == 'G'
            && [10.0, 11.0, 29.0, 80.0]
                .iter()
                .any(|b| (value - b).abs() < 0.05);
        if !bare && !known_command(letter, value) {
            return Some(format!("{letter}{}", num(value)));
        }
    }
    let speed = words.iter().find(|w| w.0 == 'S').map_or(0.0, |w| w.1);
    for &(letter, value) in &commands {
        if letter == 'M' && (value - 220.0).abs() < 0.05 && speed > 100.0 {
            return Some("M220 over 100 % (it speeds up every feed past the limit)".into());
        }
        if letter == 'M' && (value - 221.0).abs() < 0.05 && speed > 150.0 {
            return Some("M221 over 150 %".into());
        }
    }
    None
}

/// The first parameter of a macro that is written twice (the key in capitals), if any: the server reads the first one and Klipper takes the last.
fn repeated_param(rest: &str) -> Option<String> {
    let mut seen: Vec<String> = Vec::new();
    for p in rest.split_whitespace() {
        if let Some((k, _)) = p.split_once('=') {
            let k = k.to_ascii_uppercase();
            if seen.contains(&k) {
                return Some(k);
            }
            seen.push(k);
        }
    }
    None
}

/// The name of the macro a line calls (`SET_PRESSURE_ADVANCE ADVANCE=0.04`), and the rest of the line; `None` for a line of numbered codes (`G1 X1`, `M104 S200`).
fn macro_call(code: &str) -> Option<(String, &str)> {
    let (first, rest) = match code.split_once(char::is_whitespace) {
        Some((first, rest)) => (first, rest.trim()),
        None => (code, ""),
    };
    // `T0_LOAD` is a name too: Klipper takes the whole word, not `T0`
    let named = first.len() >= 3
        && first.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && (first.contains('_') || first.chars().take(2).all(|c| c.is_ascii_alphabetic()));
    named.then(|| (first.to_ascii_uppercase(), rest))
}

/// The line without the number some programs put first (`N12 PAUSE`).
fn without_line_number(code: &str) -> &str {
    match code.split_once(char::is_whitespace) {
        Some((n, rest))
            if n.len() > 1
                && n.starts_with(['N', 'n'])
                && n[1..].bytes().all(|b| b.is_ascii_digit()) =>
        {
            rest.trim_start()
        }
        _ => code,
    }
}

/// The value of `KEY=value` in the parameters of a macro (the key is read in capitals or not).
fn macro_param<'a>(rest: &'a str, key: &str) -> Option<&'a str> {
    rest.split_whitespace().find_map(|p| {
        let (k, v) = p.split_once('=')?;
        k.eq_ignore_ascii_case(key).then_some(v)
    })
}

/// The commands whose argument is a text: what stands in it asks nothing of the printer.
const TEXT_COMMANDS: [i32; 8] = [23, 28, 29, 32, 117, 118, 550, 551];

/// The commands that set a temperature.
const HEAT_COMMANDS: [i32; 7] = [104, 109, 140, 190, 141, 191, 303];

/// Whether words ask for a move, a temperature or a speed: what the limits of the machine are about.
fn asks_something_limited(words: &[(char, f64)]) -> bool {
    let has_m = words.iter().any(|w| w.0 == 'M');
    words.iter().any(|&(l, v)| match l {
        'G' => [0.0, 1.0, 2.0, 3.0].contains(&v),
        'M' => HEAT_COMMANDS
            .iter()
            .chain(VALUE_COMMANDS.iter())
            .any(|&m| f64::from(m) == v),
        'F' => !has_m,
        _ => false,
    })
}

/// A number glued to a letter that one firmware takes as part of the number and the server takes as the next word: `0x118` is 280 to a `strtof` that reads
/// hexadecimal, and `1e2` is 100 to one that reads exponents. Gives the text as it is written.
fn glued_number(code: &str) -> Option<String> {
    let chars: Vec<char> = code.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if !chars[i].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let letter = i;
        i += 1;
        while chars.get(i).is_some_and(|c| c.is_whitespace()) {
            i += 1;
        }
        let start = i;
        while chars
            .get(i)
            .is_some_and(|&c| c.is_ascii_digit() || matches!(c, '.' | '+' | '-'))
        {
            i += 1;
        }
        let number: String = chars[start..i].iter().collect();
        let (Some(&next), Some(&after)) = (chars.get(i), chars.get(i + 1)) else {
            continue;
        };
        let hex = matches!(next, 'x' | 'X')
            && number.trim_start_matches(['+', '-']) == "0"
            && (after.is_ascii_hexdigit() || after == '.');
        let exponent = matches!(next, 'e' | 'E')
            && number.chars().any(|c| c.is_ascii_digit())
            && (after.is_ascii_digit()
                || (matches!(after, '+' | '-')
                    && chars.get(i + 2).is_some_and(char::is_ascii_digit)));
        if hex || exponent {
            return Some(chars[letter..=i + 1].iter().collect());
        }
    }
    None
}

/// The words of a line as the firmware of a printer reads them. A line that moves, heats or sets a speed is refused, with the reason, when it cannot be
/// read whole, when it says a word twice or when it has parentheses (a firmware need not take them for a comment, and the program is given to the
/// printer as it is). Other lines (texts, commands of one firmware with names and strings) are taken as they are.
fn printer_words(written: &str, code: &str) -> Result<Vec<(char, f64)>, String> {
    let program = eh3d_parser_gcode::parse(code, eh3d_parser_gcode::Dialect::Marlin);
    let words: Vec<(char, f64)> = program
        .blocks
        .first()
        .map(|b| b.words.iter().map(|w| (w.letter, w.value)).collect())
        .unwrap_or_default();
    // `G1`, `M 104`, `X10`: a letter and its number; a command with a name of its own is not one
    let mut chars = code.chars();
    let classic = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars
            .find(|c| !c.is_whitespace())
            .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.'));
    // only the command of the line: an `M117` after a move is one more word of the move
    let command = words.iter().find(|w| w.0 != 'N');
    let text_command =
        command.is_some_and(|w| w.0 == 'M' && TEXT_COMMANDS.iter().any(|&m| f64::from(m) == w.1));
    if !classic || text_command {
        return Ok(words);
    }
    if let Some(what) = glued_number(code) {
        return Err(format!("`{what}...` can be read as one number (hexadecimal or with an exponent) or as two words: write a space between them"));
    }
    // the factors of feed and flow are bounded: their `S` is read for certain too (`M220 B` and `M220 R` have none)
    let factor = words
        .iter()
        .any(|w| w.0 == 'M' && (w.1 == 220.0 || w.1 == 221.0));
    let parentheses = written.split(';').next().unwrap_or("").contains(['(', ')']);
    if !asks_something_limited(&words)
        && !asks_something_limited(&gcode::words(code))
        && !(factor && (parentheses || code.contains(['S', 's'])))
    {
        return Ok(words);
    }
    if let Some(d) = program
        .diagnostics
        .iter()
        .find(|d| d.severity >= eh3d_parser_gcode::Severity::Error)
    {
        return Err(format!("{}: {}", d.code, d.message));
    }
    if parentheses {
        return Err("parentheses in a line that moves, heats or sets a factor: the firmware need not take them for a comment".into());
    }
    for (i, (letter, _)) in words.iter().enumerate() {
        if !matches!(letter, 'G' | 'M') && words[..i].iter().any(|w| w.0 == *letter) {
            return Err(format!("the word {letter} is written twice"));
        }
    }
    Ok(words)
}

/// Reads a program against the limits of the machine. A temperature over a limit, `M112`, a feed over the limit or a move past the bed refuses the whole program,
/// as do a line that moves or heats and cannot be read for certain and the commands that write or start a file of the card (`M23`, `M28`, `M29`, `M32`).
pub fn scan_program(text: &str, cfg: &PrinterConfig) -> Result<Scan, Fault> {
    let entries = gcode::parse_printer(text).map_err(|e| Fault {
        code: e.code,
        detail: e.detail,
    })?;
    let written: Vec<&str> = text.lines().collect();
    // a line that looks like the boundary or a header of a form of an upload is no G-code: the program travels inside such a form
    for (n, l) in written.iter().enumerate() {
        let t = l.trim_start();
        if t.starts_with("--")
            || t.get(..8)
                .is_some_and(|h| h.eq_ignore_ascii_case("content-"))
        {
            return fail(
                "bad_gcode",
                format!("line {}: a line that begins with -- or with Content- looks like a part of a form of an upload and is not accepted in a program", n + 1),
            );
        }
    }
    let layers_marked: Vec<usize> = text
        .lines()
        .enumerate()
        .filter(|(_, l)| {
            let t = l.trim();
            t.starts_with(";LAYER_CHANGE") || t.starts_with(";LAYER:")
        })
        .map(|(n, _)| n + 1)
        .collect();
    let mut scan = Scan {
        lines: entries.len(),
        layers: layers_marked.len() as u64,
        max_hotend_c: 0.0,
        max_bed_c: 0.0,
        max_feed_mm_s: 0.0,
        travel_mm: 0.0,
        estimate_s: 0.0,
        layer_starts: Vec::new(),
        macros: 0,
        pauses: 0,
        leaves_other_mode: false,
    };
    let (mut pos, mut absolute, mut scale, mut feed) = ([0.0f64; 3], true, 1.0f64, 0.0f64);
    // the plane of the arcs (G17, G18, G19)
    let mut plane = 17;
    let mut next_layer = 0usize;
    for (index, e) in entries.iter().enumerate() {
        while next_layer < layers_marked.len() && layers_marked[next_layer] <= e.raw + 1 {
            scan.layer_starts.push(index);
            next_layer += 1;
        }
        let line = e.raw + 1;
        if let Some((name, rest)) = macro_call(without_line_number(&e.text)) {
            if MACROS_REFUSED.contains(&name.as_str()) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: {name} stops the printer or restarts its software and is not accepted in a program: the stop is a route"),
                );
            }
            if let Some(key) = repeated_param(rest) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: {name} says {key} twice: the server reads the first and the firmware takes the last"),
                );
            }
            if MACROS_UNJUDGED.contains(&name.as_str()) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: {name} moves the printer, changes its limits or its settings, or runs a program, which the server cannot judge"),
                );
            }
            if !cfg.allow_extra_commands && !MACROS_KNOWN.contains(&name.as_str()) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: {name} is not a macro the server knows: it is taken only with the setting allow_extra_commands of the machine"),
                );
            }
            if let Err((code, why)) = judge_macro(&name, rest, cfg) {
                return fail(code, format!("line {line}: {why}"));
            }
            if name == "PAUSE" {
                scan.pauses += 1;
            }
            if name == "SET_VELOCITY_LIMIT" {
                if let Some(v) = macro_param(rest, "VELOCITY") {
                    match v.parse::<f64>() {
                        Ok(v) if v.is_finite() && v <= cfg.max_feed_mm_s => {
                            scan.max_feed_mm_s = scan.max_feed_mm_s.max(v);
                        }
                        Ok(v) if v.is_finite() => {
                            return fail(
                                "program_over_limit",
                                format!(
                                    "line {line}: the VELOCITY of {name} is {} mm/s, over the {} mm/s the machine allows",
                                    num(v),
                                    num(cfg.max_feed_mm_s)
                                ),
                            )
                        }
                        _ => {
                            return fail(
                                "bad_gcode",
                                format!("line {line}: the VELOCITY of {name} is not a number"),
                            )
                        }
                    }
                }
            }
            // PID_CALIBRATE heats the heater to its TARGET too
            if name == "SET_HEATER_TEMPERATURE" || name == "PID_CALIBRATE" {
                let heater = macro_param(rest, "HEATER")
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let target = match macro_param(rest, "TARGET") {
                    None => 0.0,
                    Some(t) => match t.parse::<f64>() {
                        Ok(v) if v.is_finite() => v,
                        _ => {
                            return fail(
                                "bad_gcode",
                                format!("line {line}: the TARGET of {name} is not a number"),
                            )
                        }
                    },
                };
                let index = if heater.starts_with("extruder") {
                    Some(0)
                } else if heater == "heater_bed" {
                    Some(1)
                } else if heater.contains("chamber") {
                    Some(2)
                } else {
                    None
                };
                match index {
                    Some(i) if target > cfg.limits[i] => {
                        return fail(
                            "program_over_limit",
                            format!(
                                "line {line}: {name} asks the heater {heater} for more than its limit of {} C",
                                num(cfg.limits[i])
                            ),
                        )
                    }
                    Some(0) => scan.max_hotend_c = scan.max_hotend_c.max(target),
                    Some(1) => scan.max_bed_c = scan.max_bed_c.max(target),
                    Some(_) => {}
                    None if target > 0.0 => {
                        return fail(
                            "bad_gcode",
                            format!("line {line}: {name} heats a heater (`{heater}`) for which the machine has no limit"),
                        )
                    }
                    None => {}
                }
            }
            scan.macros += 1;
            continue;
        }
        let words = match printer_words(written.get(e.raw).copied().unwrap_or(""), &e.text) {
            Ok(words) => words,
            Err(why) => return fail("bad_gcode", format!("line {line}: {why}")),
        };
        let code = |letter: char| words.iter().find(|w| w.0 == letter).map(|w| w.1);
        let g = code('G').map(|v| (v * 10.0).round() as i32);
        let m = code('M').map(|v| v as i32);
        if m == Some(112) {
            return fail(
                "bad_gcode",
                format!("line {line}: M112 is the emergency stop of the printer and is not accepted in a program: the stop is a route"),
            );
        }
        // the commands of the card, wherever they stand in the line: the firmware reads the first and what follows runs live
        if let Some(m) = words
            .iter()
            .filter(|w| w.0 == 'M')
            .map(|w| w.1 as i32)
            .find(|m| matches!(m, 23 | 28 | 29 | 32))
        {
            return fail(
                "bad_gcode",
                format!("line {line}: M{m} writes or starts a file of the card of the printer, which the server cannot judge"),
            );
        }
        if let Some(what) = unjudged_numbered(&words) {
            return fail(
                "bad_gcode",
                format!("line {line}: {what} moves the head where the limits cannot follow it or changes what the firmware keeps, which the server cannot judge"),
            );
        }
        if let Err((code, why)) = judge_values(&words, cfg, !cfg.allow_extra_commands) {
            return fail(code, format!("line {line}: {why}"));
        }
        if m == Some(600) {
            scan.pauses += 1;
        }
        if !cfg.allow_extra_commands {
            // a name the printer may know and the server read no word of (`UP`)
            if words.is_empty() && e.text.starts_with(|c: char| c.is_ascii_alphabetic()) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: a name the server does not know is taken only with the setting allow_extra_commands of the machine"),
                );
            }
            if let Some(what) = extra_command(&words) {
                return fail(
                    "bad_gcode",
                    format!("line {line}: {what} is not taken: the server takes only the commands it judges, unless the setting allow_extra_commands of the machine is on"),
                );
            }
        }
        // `R` of M109, M190 and M191 is a temperature too (wait until it is there, also when cooling)
        let asked = code('S')
            .into_iter()
            .chain(code('R').filter(|_| matches!(m, Some(109 | 190 | 191))));
        for s in asked {
            let Some(m) = m else { break };
            let (heater, name) = match m {
                104 | 109 => (0, "hotend"),
                140 | 190 => (1, "bed"),
                141 | 191 => (2, "chamber"),
                // the tuning of a heater (M303) heats it: `E-1` is the bed
                303 if code('E').is_some_and(|e| e < 0.0) => (1, "bed"),
                303 => (0, "hotend"),
                _ => (9, ""),
            };
            if heater < 3 {
                if s > cfg.limits[heater] {
                    return fail(
                        "program_over_limit",
                        format!(
                            "line {line}: M{m} S{} asks the {name} for more than its limit of {} C",
                            num(s),
                            num(cfg.limits[heater])
                        ),
                    );
                }
                if heater == 0 {
                    scan.max_hotend_c = scan.max_hotend_c.max(s);
                } else if heater == 1 {
                    scan.max_bed_c = scan.max_bed_c.max(s);
                }
            }
        }
        match g {
            Some(170) => plane = 17,
            Some(180) => plane = 18,
            Some(190) => plane = 19,
            // a position set to a new value shifts the frame of the bed for the moves after it, which the reading of the limits cannot follow; the extruder (`G92 E0`) is no axis of it
            Some(920) if words.iter().all(|w| !matches!(w.0, 'X' | 'Y' | 'Z')) && words.iter().any(|w| w.0 == 'E') => {}
            Some(920) => {
                return fail(
                    "bad_gcode",
                    format!("line {line}: G92 sets a position of the axes X, Y or Z, which moves the zero where the limits of the bed cannot be followed"),
                )
            }
            Some(200) => scale = 25.4,
            Some(210) => scale = 1.0,
            Some(900) => absolute = true,
            Some(910) => absolute = false,
            Some(280) => {
                // homing: the axes named (or all of them) go to zero
                let named: Vec<char> = words
                    .iter()
                    .map(|w| w.0)
                    .filter(|c| matches!(c, 'X' | 'Y' | 'Z'))
                    .collect();
                for (i, axis) in ['X', 'Y', 'Z'].into_iter().enumerate() {
                    if named.is_empty() || named.contains(&axis) {
                        pos[i] = 0.0;
                    }
                }
                continue;
            }
            _ => {}
        }
        if let Some(f) = code('F') {
            feed = f * scale / 60.0;
            // the feed stays in force for the moves after it, also when the line that sets it moves nothing
            if m.is_none() && matches!(g, None | Some(0 | 10 | 20 | 30)) && feed > cfg.max_feed_mm_s
            {
                return fail(
                    "program_over_limit",
                    format!(
                        "line {line}: the feed of {} mm/s is over the {} mm/s the machine allows",
                        num(feed),
                        num(cfg.max_feed_mm_s)
                    ),
                );
            }
            scan.max_feed_mm_s = scan.max_feed_mm_s.max(feed);
        }
        if !matches!(g, Some(0 | 10 | 20 | 30)) {
            continue;
        }
        let from = pos;
        let arc = matches!(g, Some(20 | 30));
        if arc && plane != 17 {
            return fail(
                "bad_gcode",
                format!("line {line}: an arc outside the plane of X and Y (after G18 or G19) is not judged by the server"),
            );
        }
        let mut to = pos;
        for (i, axis) in ['X', 'Y', 'Z'].into_iter().enumerate() {
            if let Some(v) = code(axis) {
                to[i] = if absolute {
                    v * scale
                } else {
                    pos[i] + v * scale
                };
                if let Some(limit) = cfg.bed[i] {
                    if to[i] < -1e-6 || to[i] > limit + 1e-6 {
                        return fail(
                            "out_of_travel",
                            format!(
                                "line {line}: the move goes to {axis}{} mm, outside 0 to {} mm",
                                num(to[i]),
                                num(limit)
                            ),
                        );
                    }
                }
            }
        }
        // an arc swings out of the line between its ends: the farthest points it reaches are inside the bed too
        if arc && cfg.bed[0].is_some() && cfg.bed[1].is_some() {
            let clockwise = g == Some(20);
            let centre = match (code('I'), code('J'), code('R')) {
                (None, None, Some(r)) => {
                    crate::cnc::center_from_radius(from, to, r * scale, clockwise)
                        .map_err(|why| Fault {
                            code: "bad_gcode",
                            detail: format!("line {line}: {why}"),
                        })?
                        .into()
                }
                (None, None, None) => None,
                (i, j, _) => Some((
                    from[0] + i.unwrap_or(0.0) * scale,
                    from[1] + j.unwrap_or(0.0) * scale,
                )),
            };
            if let Some(centre) = centre {
                for (x, y) in crate::cnc::arc_extremes(from, to, centre, clockwise) {
                    for (i, v) in [x, y].into_iter().enumerate() {
                        let limit = cfg.bed[i].unwrap_or(f64::MAX);
                        if v < -1e-6 || v > limit + 1e-6 {
                            return fail(
                                "out_of_travel",
                                format!(
                                    "line {line}: the arc reaches {}{} mm, outside 0 to {} mm",
                                    ['X', 'Y'][i],
                                    num(v),
                                    num(limit)
                                ),
                            );
                        }
                    }
                }
            }
        }
        let d = ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2) + (to[2] - from[2]).powi(2))
            .sqrt();
        scan.travel_mm += d;
        let speed = if g == Some(0) {
            200.0
        } else if feed > 0.0 {
            feed
        } else {
            50.0
        };
        scan.estimate_s += d / speed;
        pos = to;
    }
    scan.leaves_other_mode = !absolute || scale != 1.0;
    Ok(scan)
}

// ---- the simulator ---------------------------------------------------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct Therm {
    current: f64,
    target: f64,
    power: f64,
    max_rate: f64,
    tau: f64,
}

impl Therm {
    fn new(ambient: f64, max_rate: f64, tau: f64) -> Therm {
        Therm {
            current: ambient,
            target: 0.0,
            power: 0.0,
            max_rate,
            tau,
        }
    }

    fn step(&mut self, dt: f64, ambient: f64, runaway: bool) {
        if runaway {
            self.current += 5.0 * dt;
            self.power = 100.0;
            return;
        }
        let goal = if self.target > 0.0 {
            self.target
        } else {
            ambient
        };
        let want = (goal - self.current) * (1.0 - (-dt / self.tau).exp());
        let delta = want.clamp(-self.max_rate * dt, self.max_rate * dt);
        self.current += delta;
        self.power = if self.target > 0.0 && dt > 0.0 {
            (100.0 * (delta.max(0.0) / (self.max_rate * dt))).clamp(0.0, 100.0)
        } else {
            0.0
        };
    }
}

#[derive(Debug, Clone)]
struct SimPrint {
    name: String,
    lines: usize,
    step_s: f64,
    done_s: f64,
    layer_starts: Vec<usize>,
}

/// A printer that lives in memory: three heaters with a first-order model and a print that goes on as the clock does.
#[derive(Debug, Clone)]
pub struct SimPrinter {
    t: f64,
    ambient: f64,
    heaters: [Therm; 3],
    has_chamber: bool,
    state: &'static str,
    print: Option<SimPrint>,
    fault: &'static str,
}

impl SimPrinter {
    pub fn new(has_chamber: bool) -> SimPrinter {
        let ambient = 22.0;
        SimPrinter {
            t: 0.0,
            ambient,
            heaters: [
                Therm::new(ambient, 6.0, 15.0),
                Therm::new(ambient, 1.5, 90.0),
                Therm::new(ambient, 0.3, 200.0),
            ],
            has_chamber,
            state: "idle",
            print: None,
            fault: "none",
        }
    }

    /// The clock goes on by `dt` seconds: the heaters move and the print gets on.
    pub fn advance(&mut self, dt: f64) {
        let mut left = dt.max(0.0);
        while left > 0.0 {
            let step = if left > 100.0 { 10.0 } else { left.min(1.0) };
            for (i, h) in self.heaters.iter_mut().enumerate() {
                h.step(
                    step,
                    self.ambient,
                    i == 0 && self.fault == "thermal_runaway",
                );
            }
            if self.state == "printing" {
                if let Some(p) = &mut self.print {
                    p.done_s += step;
                    if p.done_s >= p.lines as f64 * p.step_s {
                        self.state = "finished";
                        for h in &mut self.heaters {
                            h.target = 0.0;
                        }
                    }
                }
            }
            self.t += step;
            left -= step;
        }
    }

    pub fn set_fault(&mut self, fault: &str) {
        self.fault = match fault {
            "thermal_runaway" => "thermal_runaway",
            "sensor_lost" => "sensor_lost",
            "disconnect" => "disconnect",
            _ => "none",
        };
    }

    pub fn disconnected(&self) -> bool {
        self.fault == "disconnect"
    }

    pub fn start_print(&mut self, name: &str, lines: usize, step_s: f64, layer_starts: Vec<usize>) {
        self.print = Some(SimPrint {
            name: name.to_string(),
            lines,
            step_s,
            done_s: 0.0,
            layer_starts,
        });
        self.state = "printing";
    }

    pub fn pause(&mut self) -> bool {
        if self.state == "printing" {
            self.state = "paused";
            return true;
        }
        false
    }

    pub fn resume(&mut self) -> bool {
        if self.state == "paused" {
            self.state = "printing";
            return true;
        }
        false
    }

    pub fn cancel(&mut self) {
        if matches!(self.state, "printing" | "paused") {
            self.state = "cancelled";
        }
        for h in &mut self.heaters {
            h.target = 0.0;
        }
    }

    pub fn set_target(&mut self, heater: &str, target: f64) -> bool {
        match heater_index(heater) {
            Some(2) if !self.has_chamber => false,
            Some(i) => {
                self.heaters[i].target = target;
                true
            }
            None => false,
        }
    }

    pub fn emergency_stop(&mut self) {
        self.state = "emergency";
        for h in &mut self.heaters {
            h.target = 0.0;
        }
    }

    /// The printer is brought back from an emergency stop.
    pub fn reset(&mut self) {
        if self.state == "emergency" {
            self.state = "idle";
            self.print = None;
        }
    }

    pub fn state(&self) -> PrinterState {
        let mut heaters = Vec::new();
        for (i, name) in ["hotend", "bed", "chamber"].into_iter().enumerate() {
            if i == 2 && !self.has_chamber {
                continue;
            }
            let h = &self.heaters[i];
            let lost = i == 0 && self.fault == "sensor_lost";
            heaters.push(Heater {
                name,
                current_c: if lost {
                    -1.0
                } else {
                    (h.current * 10.0).round() / 10.0
                },
                target_c: h.target,
                power_pct: (h.power * 10.0).round() / 10.0,
            });
        }
        let mut job = PrinterJob::default();
        if let Some(p) = &self.print {
            let total = p.lines as f64 * p.step_s;
            let fraction = if total > 0.0 {
                (p.done_s / total).min(1.0)
            } else {
                1.0
            };
            let line = (fraction * p.lines as f64) as usize;
            job.name = p.name.clone();
            job.progress_pct = (fraction * 1000.0).round() / 10.0;
            job.elapsed_s = p.done_s.min(total);
            if !p.layer_starts.is_empty() {
                job.layers = Some(p.layer_starts.len() as u64);
                job.layer = Some(p.layer_starts.iter().filter(|s| **s <= line).count() as u64);
            }
            job.z_mm = job.layer.map(|l| l as f64 * 0.2);
        }
        PrinterState {
            state: self.state,
            raw: self.state.to_string(),
            heaters,
            job,
            t_s: self.t,
        }
    }
}

/// The simulator as a driver: the clock goes on by the time that passed since the last call, times the rate (a rate of 0 is no waiting).
pub struct SimDriver {
    inner: Mutex<(SimPrinter, Instant)>,
    rate: f64,
    step_s: f64,
}

impl SimDriver {
    pub fn new(cfg: &PrinterConfig) -> SimDriver {
        SimDriver {
            inner: Mutex::new((SimPrinter::new(cfg.limits[2] > 0.0), Instant::now())),
            rate: cfg.sim_rate,
            step_s: cfg.step_ms / 1000.0,
        }
    }

    fn tick(&self) -> std::sync::MutexGuard<'_, (SimPrinter, Instant)> {
        let mut g = self.inner.locked();
        let real = g.1.elapsed().as_secs_f64();
        g.1 = Instant::now();
        let dt = if self.rate <= 0.0 {
            1.0e6
        } else {
            real * self.rate
        };
        g.0.advance(dt);
        g
    }
}

impl PrinterDriver for SimDriver {
    fn state(&self) -> DriverResult<PrinterState> {
        let g = self.tick();
        if g.0.disconnected() {
            return Err(DriverError::Disconnected(
                "the simulated printer does not answer".into(),
            ));
        }
        Ok(g.0.state())
    }

    fn start_print(&self, name: &str, text: &str) -> DriverResult<()> {
        let mut g = self.tick();
        if g.0.disconnected() {
            return Err(DriverError::Disconnected(
                "the simulated printer does not answer".into(),
            ));
        }
        if matches!(g.0.state, "printing" | "paused" | "emergency") {
            return Err(DriverError::Refused("the printer is busy".into()));
        }
        let entries = gcode::parse_printer(text).map_err(|e| DriverError::Refused(e.detail))?;
        let starts: Vec<usize> = {
            let marks: Vec<usize> = text
                .lines()
                .enumerate()
                .filter(|(_, l)| {
                    l.trim().starts_with(";LAYER_CHANGE") || l.trim().starts_with(";LAYER:")
                })
                .map(|(n, _)| n + 1)
                .collect();
            marks
                .iter()
                .map(|m| {
                    entries
                        .iter()
                        .position(|e| e.raw + 1 >= *m)
                        .unwrap_or(entries.len())
                })
                .collect()
        };
        g.0.start_print(name, entries.len(), self.step_s, starts);
        Ok(())
    }

    fn pause(&self) -> DriverResult<()> {
        let mut g = self.tick();
        g.0.pause()
            .then_some(())
            .ok_or_else(|| DriverError::Refused("the printer is not printing".into()))
    }

    fn resume(&self) -> DriverResult<()> {
        let mut g = self.tick();
        g.0.resume()
            .then_some(())
            .ok_or_else(|| DriverError::Refused("the printer is not held".into()))
    }

    fn cancel(&self) -> DriverResult<()> {
        self.tick().0.cancel();
        Ok(())
    }

    fn set_target(&self, heater: &str, target_c: f64) -> DriverResult<()> {
        let mut g = self.tick();
        g.0.set_target(heater, target_c)
            .then_some(())
            .ok_or_else(|| DriverError::Refused("the printer has no such heater".into()))
    }

    fn emergency_stop(&self) -> DriverResult<()> {
        self.tick().0.emergency_stop();
        Ok(())
    }

    fn gcode(&self, line: &str) -> DriverResult<()> {
        let words = gcode::words(&gcode::strip(line));
        let m = words.iter().find(|w| w.0 == 'M').map(|w| w.1 as i32);
        let s = words.iter().find(|w| w.0 == 'S').map(|w| w.1);
        if let (Some(m), Some(s)) = (m, s) {
            let heater = match m {
                104 | 109 => "hotend",
                140 | 190 => "bed",
                141 | 191 => "chamber",
                _ => return Ok(()),
            };
            return self.set_target(heater, s);
        }
        Ok(())
    }

    fn simulate(&self, fault: &str) {
        self.inner.locked().0.set_fault(fault);
    }

    fn reset(&self) -> DriverResult<()> {
        self.tick().0.reset();
        Ok(())
    }
}

// ---- the switch of the orders ----------------------------------------------------------------------------------------------------------

/// A Klipper or OctoPrint printer behind the switch `printer3d_lan_enabled`: off, it is read and it takes only what stops it (pause, cancel, a heater off and the
/// emergency stop). The switch is looked at for every order, so turning it off also holds back what is left of a job that is being sent.
struct Switched {
    inner: Arc<dyn PrinterDriver>,
    orders: OrderSwitch,
}

impl Switched {
    fn allowed(&self) -> DriverResult<()> {
        if self.orders.on() {
            return Ok(());
        }
        Err(DriverError::Refused(
            "the orders to this printer are switched off (printer3d_lan_enabled)".into(),
        ))
    }
}

impl PrinterDriver for Switched {
    fn state(&self) -> DriverResult<PrinterState> {
        self.inner.state()
    }

    fn emergency_stop(&self) -> DriverResult<()> {
        self.inner.emergency_stop()
    }

    fn start_print(&self, name: &str, gcode: &str) -> DriverResult<()> {
        self.allowed()?;
        self.inner.start_print(name, gcode)
    }

    fn pause(&self) -> DriverResult<()> {
        self.inner.pause()
    }

    fn resume(&self) -> DriverResult<()> {
        self.allowed()?;
        self.inner.resume()
    }

    fn cancel(&self) -> DriverResult<()> {
        self.inner.cancel()
    }

    fn set_target(&self, heater: &str, target_c: f64) -> DriverResult<()> {
        if target_c != 0.0 {
            self.allowed()?;
        }
        self.inner.set_target(heater, target_c)
    }

    fn gcode(&self, line: &str) -> DriverResult<()> {
        self.allowed()?;
        self.inner.gcode(line)
    }

    fn reset(&self) -> DriverResult<()> {
        self.allowed()?;
        self.inner.reset()
    }

    fn simulate(&self, fault: &str) {
        self.inner.simulate(fault)
    }
}

/// Whether the printer is one of Klipper or OctoPrint on the network and the switch holds its orders back.
fn switched_off(cfg: &PrinterConfig) -> bool {
    matches!(
        cfg.connection,
        Connection::Moonraker { .. } | Connection::OctoPrint { .. }
    ) && !cfg.orders.on()
}

/// Said to whoever asks for an order while the switch is off.
fn orders_allowed(cfg: &PrinterConfig) -> PluginResult<()> {
    if switched_off(cfg) {
        return Err(PluginError::Coded(
            "printer_lan_off",
            "the orders to Klipper and OctoPrint printers are off on this server (the switch printer3d_lan_enabled): only pause, cancel, heaters off and the emergency stop are sent".into(),
        ));
    }
    Ok(())
}

// ---- the engine ------------------------------------------------------------------------------------------------------------------------

/// How a driver is made for a machine: the engine asks for one per machine and keeps it.
pub type DriverFactory =
    Box<dyn Fn(&PrinterConfig) -> PluginResult<Arc<dyn PrinterDriver>> + Send + Sync>;

fn real_driver(cfg: &PrinterConfig) -> PluginResult<Arc<dyn PrinterDriver>> {
    let timeout = Duration::from_millis((cfg.poll_ms as u64).clamp(500, 5000));
    Ok(match &cfg.connection {
        Connection::Demo => Arc::new(SimDriver::new(cfg)),
        Connection::Moonraker { url, api_key } => Arc::new(MoonrakerDriver::new(
            TcpHttp::new(url, timeout)
                .map_err(PluginError::Bad)?
                .public_addresses(cfg.public_addresses),
            api_key.clone(),
        )),
        Connection::OctoPrint { url, api_key } => Arc::new(OctoPrintDriver::new(
            TcpHttp::new(url, timeout)
                .map_err(PluginError::Bad)?
                .public_addresses(cfg.public_addresses),
            api_key.clone(),
        )),
        Connection::Marlin { .. } => Arc::new(MarlinDriver::new(SimSerial::new(
            (cfg.limits[0] + 15.0).min(450.0),
            (cfg.limits[1] + 10.0).min(150.0),
            cfg.step_ms / 1000.0,
            cfg.sim_rate,
        ))),
        Connection::BambuLan {
            host,
            serial,
            access_code,
            fingerprint,
        } => {
            let refused = |e: ConnectError| match e {
                ConnectError::Untrusted(why) => PluginError::Coded("printer_untrusted", why.text()),
                ConnectError::Down(text) => disconnected(&text),
            };
            if host == "sim" {
                // a layer takes a hundred steps in the simulation
                let link = SimBambu::new(
                    serial,
                    cfg.limits[0],
                    cfg.limits[1],
                    cfg.step_ms / 10.0,
                    cfg.sim_rate,
                );
                Arc::new(BambuDriver::connect(link, fingerprint.as_deref()).map_err(refused)?)
                    as Arc<dyn PrinterDriver>
            } else {
                if !cfg.bambu_lan.enabled {
                    return Err(PluginError::Coded(
                        "bambu_lan_off",
                        "the LAN link to a real Bambu printer is off on this server (the switch bambu_lan_enabled): only the simulated printer, host \"sim\", is reached".into(),
                    ));
                }
                let link = BambuTlsLink::new(
                    host,
                    cfg.bambu_lan.port,
                    serial,
                    access_code.as_deref(),
                    fingerprint.as_deref(),
                    Duration::from_secs(cfg.bambu_lan.timeout_s),
                );
                Arc::new(BambuDriver::connect(link, fingerprint.as_deref()).map_err(refused)?)
                    as Arc<dyn PrinterDriver>
            }
        }
    })
}

/// What the engine remembers of one heater to tell a heater that works from one that does not.
#[derive(Debug, Clone, Default)]
struct Watch {
    reached: bool,
    out_since: Option<f64>,
    heating_since: Option<f64>,
    last_target: f64,
}

#[derive(Default)]
struct MachineRt {
    driver: Option<(String, Arc<dyn PrinterDriver>)>,
    /// Why the machine is latched, when it is.
    latched: Option<String>,
    /// An emergency stop did not reach the printer: it is sent again until it is taken or the machine is released.
    estop_owed: bool,
    watch: HashMap<&'static str, Watch>,
    history: VecDeque<(f64, f64, f64)>,
    /// What the last poll found: the state, or nothing when the printer did not answer.
    last: Option<PrinterState>,
    /// When the printer was last asked.
    polled: Option<Instant>,
    /// Held while a job is started, a target is set or a printer left hot is switched off, so that the last never crosses the others.
    orders: Arc<Mutex<()>>,
    idle_hot: Option<IdleHot>,
    /// A print sent to the machine ends in relative distances or in inches: the next manual list sets the modes first.
    other_mode_left: bool,
}

struct PJob {
    machine: String,
    kind: &'static str,
    name: String,
    program: Option<String>,
    commands: Vec<String>,
    preheat: Vec<(&'static str, f64)>,
    state: WorkState,
    message: String,
    started: Option<Instant>,
    seen_printing: bool,
    missed: u32,
    /// A stop was asked and the printer did not take it (it did not answer): it is asked again at every look until it does. The job is `Stopping` meanwhile.
    stop_pending: bool,
    /// The job was taken to be started and the printer is being told: the machine counts as taken, so that two requests at once cannot both start.
    starting: bool,
    done: u64,
    total: u64,
}

/// What `start` took from a job to start it, while the job is claimed.
struct Claim {
    kind: &'static str,
    name: String,
    program: Option<String>,
    commands: Vec<String>,
    preheat: Vec<(&'static str, f64)>,
}

/// The 3D printer machines of the server.
pub struct Printer3dEngine {
    jobs: Mutex<HashMap<String, PJob>>,
    rt: Mutex<HashMap<String, MachineRt>>,
    factory: DriverFactory,
    /// The latched machines on the disk.
    latches: Latches,
}

impl Default for Printer3dEngine {
    fn default() -> Self {
        Printer3dEngine::with_factory(Box::new(real_driver))
    }
}

fn disconnected(text: &str) -> PluginError {
    Fault {
        code: "printer_disconnected",
        detail: format!("the printer does not answer: {text}"),
    }
    .into()
}

/// What is known of the heaters after a start that failed.
enum Heaters {
    Off,
    Printing,
    Unknown,
}

fn latched_error(why: &str) -> PluginError {
    Fault {
        code: "printer_latched",
        detail: format!("the machine is latched ({why}): an administrator has to release it"),
    }
    .into()
}

fn from_driver(e: DriverError) -> PluginError {
    match e {
        DriverError::Disconnected(t) => disconnected(&t),
        DriverError::Refused(t) => PluginError::Failed(format!("the printer refused: {t}")),
    }
}

impl Printer3dEngine {
    pub fn with_factory(factory: DriverFactory) -> Printer3dEngine {
        Printer3dEngine {
            jobs: Mutex::new(HashMap::new()),
            rt: Mutex::new(HashMap::new()),
            factory,
            latches: Latches::default(),
        }
    }

    /// Takes up the latches kept by the server that ran before, and keeps them from now on.
    pub fn restore_latches(&self, data_dir: &std::path::Path) -> std::io::Result<()> {
        for (machine, why) in self.latches.open(data_dir, "printer3d")? {
            self.rt.locked().entry(machine).or_default().latched = Some(why);
        }
        Ok(())
    }

    fn keep_latches(&self) {
        self.latches.keep(|| {
            self.rt
                .locked()
                .iter()
                .filter_map(|(id, m)| m.latched.clone().map(|why| (id.clone(), why)))
                .collect()
        });
    }

    fn connection_key(cfg: &PrinterConfig) -> String {
        format!(
            "{:?}|{}|{}|{}|{:?}",
            cfg.connection,
            cfg.step_ms,
            cfg.sim_rate,
            cfg.limits[2] > 0.0,
            cfg.bambu_lan
        )
    }

    fn driver(&self, machine: &str, cfg: &PrinterConfig) -> PluginResult<Arc<dyn PrinterDriver>> {
        let key = Self::connection_key(cfg);
        {
            let rt = self.rt.locked();
            if let Some((k, d)) = rt.get(machine).and_then(|m| m.driver.as_ref()) {
                if *k == key {
                    return Ok(d.clone());
                }
            }
        }
        let mut d = (self.factory)(cfg)?;
        if matches!(
            cfg.connection,
            Connection::Moonraker { .. } | Connection::OctoPrint { .. }
        ) {
            d = Arc::new(Switched {
                inner: d,
                orders: cfg.orders.clone(),
            });
        }
        self.rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .driver = Some((key, d.clone()));
        Ok(d)
    }

    pub fn busy(&self, machine: &str) -> bool {
        self.jobs
            .locked()
            .values()
            .any(|j| j.machine == machine && (j.state.active() || j.starting))
    }

    fn orders(&self, machine: &str) -> Arc<Mutex<()>> {
        self.rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .orders
            .clone()
    }

    /// The count of a printer left hot starts again: an order came, it has a job or nothing is known of it.
    fn not_idle(&self, machine: &str) {
        if let Some(m) = self.rt.locked().get_mut(machine) {
            m.idle_hot = None;
        }
    }

    /// Every count starts again (the switch is off).
    pub fn forget_idle_heaters(&self) {
        for m in self.rt.locked().values_mut() {
            m.idle_hot = None;
        }
    }

    /// Looks at a printer and switches its heaters off when they have been hot for `after` with no job and no new order. It does nothing to a printer that has a
    /// job, running or held, one that does not answer or one whose state is not known to be free. `None` when nothing was told to the printer.
    pub fn switch_off_idle_heaters(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        after: Duration,
        now: Instant,
    ) -> Option<IdleOff> {
        let orders = self.orders(machine);
        // an order on its way to the printer: it is not idle
        let Ok(_held) = orders.try_lock() else {
            self.not_idle(machine);
            return None;
        };
        // the switch of the orders does not hold this back: a heater off is a stop
        if self.busy(machine) {
            self.not_idle(machine);
            return None;
        }
        let looked = self.driver(machine, cfg).ok().and_then(|driver| {
            driver.simulate(&cfg.sim_fault);
            driver.state().ok().map(|state| (driver, state))
        });
        let Some((driver, state)) = looked else {
            self.not_idle(machine);
            return None;
        };
        let hot: Vec<(&'static str, f64)> = state
            .heaters
            .iter()
            .filter(|h| h.target_c > 0.0)
            .map(|h| (h.name, h.target_c))
            .collect();
        if hot.is_empty() || !known_to_have_no_job(cfg, &state) {
            self.not_idle(machine);
            return None;
        }
        {
            let mut rt = self.rt.locked();
            let m = rt.entry(machine.to_string()).or_default();
            let since = match &mut m.idle_hot {
                // a target that changed is a new order, from here or from the panel of the printer
                Some(w) if w.targets == hot && now.duration_since(w.seen) <= IDLE_LOOK_GAP => {
                    w.seen = now;
                    w.since
                }
                slot => {
                    *slot = Some(IdleHot {
                        since: now,
                        seen: now,
                        targets: hot.clone(),
                        refused: false,
                    });
                    now
                }
            };
            if now.duration_since(since) < after {
                return None;
            }
        }
        let mut sent = true;
        for (heater, _) in &hot {
            sent &= driver.set_target(heater, 0.0).is_ok();
        }
        let mut rt = self.rt.locked();
        let m = rt.entry(machine.to_string()).or_default();
        if sent {
            m.idle_hot = None;
        } else if let Some(w) = &mut m.idle_hot {
            // asked again at every look; said the first time only
            if std::mem::replace(&mut w.refused, true) {
                return None;
            }
        }
        Some(IdleOff {
            heaters: hot.iter().map(|h| h.0).collect(),
            sent,
        })
    }

    /// [`Self::latched`] without waiting: `None` when another thread holds the lock.
    pub fn try_latched(&self, machine: &str) -> Option<bool> {
        let held = match self.rt.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        Some(held.get(machine).is_some_and(|m| m.latched.is_some()))
    }

    pub fn latched(&self, machine: &str) -> Option<String> {
        self.rt
            .locked()
            .get(machine)
            .and_then(|m| m.latched.clone())
    }

    /// Latches the machine, stops the printer and fails the job that was open on it.
    fn latch(&self, machine: &str, driver: &Arc<dyn PrinterDriver>, fault: &Fault) {
        // latched before the printer is talked to: nothing starts or heats it while the stop is on its way
        self.rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .latched = Some(format!("{}: {}", fault.code, fault.detail));
        self.keep_latches();
        // the latch says when the printer did not get the stop: it is not told it is stopped when it is not known
        let reached = match driver.emergency_stop() {
            Ok(()) => String::new(),
            Err(e) => format!(
                " (printer_not_reached: the printer did not take the stop, {}: look at it by hand)",
                e.text()
            ),
        };
        // an administrator may have released it meanwhile: a latch that was taken away is not put back
        if let Some(latch) = self
            .rt
            .locked()
            .get_mut(machine)
            .and_then(|m| m.latched.as_mut())
        {
            latch.push_str(&reached);
        }
        self.keep_latches();
        for j in self
            .jobs
            .locked()
            .values_mut()
            .filter(|j| j.machine == machine && (j.state.active() || j.starting))
        {
            j.state = WorkState::Failed;
            j.message = format!("{}: {}", fault.code, fault.detail);
        }
    }

    /// Asks the printer and looks at what it says. A printer that cannot be reached is an `Err`; a heater that is not as it should be stops the printer and latches the machine.
    fn poll(&self, machine: &str, cfg: &PrinterConfig) -> PluginResult<PrinterState> {
        let driver = self.driver(machine, cfg)?;
        driver.simulate(&cfg.sim_fault);
        let state = match driver.state() {
            Ok(state) => state,
            Err(e) => {
                let mut rt = self.rt.locked();
                let m = rt.entry(machine.to_string()).or_default();
                m.last = None;
                m.polled = Some(Instant::now());
                return Err(from_driver(e));
            }
        };
        let found = self.watch(machine, cfg, &state);
        {
            let mut rt = self.rt.locked();
            let m = rt.entry(machine.to_string()).or_default();
            let at = |n: &str| state.heater(n).map_or(0.0, |h| h.current_c);
            if m.history
                .back()
                .is_none_or(|(t, _, _)| *t + 0.5 <= state.t_s)
            {
                m.history.push_back((state.t_s, at("hotend"), at("bed")));
                while m.history.len() > HISTORY {
                    m.history.pop_front();
                }
            }
            m.last = Some(state.clone());
            m.polled = Some(Instant::now());
        }
        if let Some((fault, latch)) = found {
            if latch {
                self.latch(machine, &driver, &fault);
                // a target set past the limit is also switched off by name; no lock is held while the printer is told
                for h in &state.heaters {
                    if h.target_c > cfg.limit(h.name) {
                        let _ = driver.set_target(h.name, 0.0);
                    }
                }
            } else {
                for h in &state.heaters {
                    let _ = driver.set_target(h.name, 0.0);
                }
                for j in self
                    .jobs
                    .locked()
                    .values_mut()
                    .filter(|j| j.machine == machine && j.state.active())
                {
                    j.state = WorkState::Failed;
                    j.message = format!("{}: {}", fault.code, fault.detail);
                }
            }
        }
        Ok(state)
    }

    /// The checks of the heaters. Gives the fault and whether it latches the machine. It holds the lock of all the machines, so it never talks to a printer: a slow
    /// one would hold back the stop of another.
    fn watch(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        st: &PrinterState,
    ) -> Option<(Fault, bool)> {
        let mut rt = self.rt.locked();
        let m = rt.entry(machine.to_string()).or_default();
        for h in &st.heaters {
            let limit = cfg.limit(h.name);
            let w = m.watch.entry(h.name).or_default();
            if h.current_c < cfg.min_temp_c {
                return Some((
                    Fault {
                        code: "sensor_fault",
                        detail: format!(
                            "the {} reads {} C: the sensor is broken or unplugged",
                            h.name,
                            num(h.current_c)
                        ),
                    },
                    true,
                ));
            }
            if h.target_c > limit {
                return Some((
                    Fault { code: "temperature_over_limit", detail: format!("the {} was set to {} C past its limit of {} C by something outside the server", h.name, num(h.target_c), num(limit)) },
                    true,
                ));
            }
            if limit > 0.0 && h.current_c > limit + 10.0 {
                return Some((
                    Fault {
                        code: "thermal_runaway",
                        detail: format!(
                            "the {} reads {} C, past its limit of {} C",
                            h.name,
                            num(h.current_c),
                            num(limit)
                        ),
                    },
                    true,
                ));
            }
            if h.target_c > 0.0 {
                if (h.target_c - w.last_target).abs() > 1e-9 {
                    *w = Watch {
                        last_target: h.target_c,
                        heating_since: Some(st.t_s),
                        ..Watch::default()
                    };
                }
                let off = (h.current_c - h.target_c).abs();
                if off <= AT_TARGET_C {
                    w.reached = true;
                    w.out_since = None;
                    w.heating_since = None;
                } else if w.reached {
                    if off > cfg.temp_deviation_c {
                        let since = *w.out_since.get_or_insert(st.t_s);
                        if st.t_s - since >= cfg.deviation_s {
                            return Some((
                                Fault {
                                    code: "thermal_runaway",
                                    detail: format!(
                                        "the {} is {} C from its target of {} C for {} s",
                                        h.name,
                                        num(off),
                                        num(h.target_c),
                                        num(cfg.deviation_s)
                                    ),
                                },
                                true,
                            ));
                        }
                    } else {
                        w.out_since = None;
                    }
                } else if let Some(since) = w.heating_since {
                    if st.t_s - since > cfg.heat_timeout_s {
                        return Some((
                            Fault {
                                code: "heater_timeout",
                                detail: format!(
                                    "the {} did not get to {} C in {} s",
                                    h.name,
                                    num(h.target_c),
                                    num(cfg.heat_timeout_s)
                                ),
                            },
                            false,
                        ));
                    }
                }
            } else {
                *w = Watch::default();
            }
        }
        None
    }

    /// What a client sees of the machine besides its state.
    pub fn detail(&self, machine: &str, cfg: &PrinterConfig) -> Value {
        // the list of machines asks for this often: a printer that was asked less than `poll_ms` ago is not asked again
        let cached = {
            let rt = self.rt.locked();
            rt.get(machine).and_then(|m| match m.polled {
                Some(at) if at.elapsed() < Duration::from_millis(cfg.poll_ms as u64) => {
                    Some(m.last.clone())
                }
                _ => None,
            })
        };
        let state = match cached {
            Some(Some(s)) => Ok(s),
            Some(None) => Err(disconnected("no answer at the last poll")),
            None => self.poll(machine, cfg),
        };
        let reachable = state.is_ok();
        let latched = self.latched(machine);
        let mut v = json!({
            "model": cfg.model,
            "connection": cfg.connection.name(),
            "online": reachable,
            "latched": latched.is_some(),
            "latched_by": latched,
            "limits_c": { "hotend": cfg.limits[0], "bed": cfg.limits[1], "chamber": cfg.limits[2] },
            "auto_start_queue": cfg.auto_start_queue,
            "compat": cfg.compat,
            "compat_start": cfg.compat_start,
        });
        if let Connection::BambuLan {
            host, fingerprint, ..
        } = &cfg.connection
        {
            v["bambu_lan"] = json!({
                "experimental": true, "fingerprint_pinned": fingerprint.is_some(),
                "real_printer": host != "sim", "lan_enabled": cfg.bambu_lan.enabled,
            });
        }
        if let Ok(s) = state {
            v["state"] = json!(s.state);
            v["temperatures"] = json!(s
                .heaters
                .iter()
                .map(|h| json!({"name": h.name, "current_c": h.current_c, "target_c": h.target_c}))
                .collect::<Vec<_>>());
            v["job"] = json!({"name": s.job.name, "progress_pct": s.job.progress_pct, "layer": s.job.layer, "layers": s.job.layers});
        }
        v
    }

    pub fn prepare(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        request: &Value,
    ) -> PluginResult<Prepared> {
        if let Some(why) = self.latched(machine) {
            return Err(latched_error(&why));
        }
        let kind = request.get("kind").and_then(Value::as_str).unwrap_or("");
        let mut job = PJob {
            machine: machine.to_string(),
            kind: "print",
            name: request
                .get("name")
                .and_then(Value::as_str)
                .filter(|n| !n.is_empty() && n.len() <= 80)
                .unwrap_or("part")
                .to_string(),
            program: None,
            commands: Vec::new(),
            preheat: Vec::new(),
            state: WorkState::Queued,
            message: String::new(),
            started: None,
            seen_printing: false,
            missed: 0,
            stop_pending: false,
            starting: false,
            done: 0,
            total: 100,
        };
        let view = match kind {
            "print" => {
                let text = request
                    .get("artifact_text")
                    .and_then(Value::as_str)
                    .or_else(|| request.get("text").and_then(Value::as_str))
                    .ok_or_else(|| PluginError::Bad("a print request brings the program in `text` or names a G-code artifact in `artifact`".into()))?;
                let scan = scan_program(text, cfg)?;
                if let Some(a) = request.get("artifact").and_then(Value::as_str) {
                    job.name = format!("{a}.gcode");
                } else if !job.name.ends_with(".gcode") {
                    job.name.push_str(".gcode");
                }
                job.program = Some(text.to_string());
                if request
                    .get("preheat")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    job.preheat = vec![
                        (
                            "hotend",
                            scan.max_hotend_c
                                .max(cfg.preheat_hotend_c)
                                .min(cfg.limits[0]),
                        ),
                        (
                            "bed",
                            scan.max_bed_c.max(cfg.preheat_bed_c).min(cfg.limits[1]),
                        ),
                    ];
                }
                // a program is judged only against the sides of the bed somebody wrote: the answer says how much of it was
                let bed_check = match cfg.bed.iter().filter(|side| side.is_some()).count() {
                    0 => "off",
                    3 => "on",
                    _ => "partial",
                };
                json!({
                    "bed_check": bed_check,
                    "kind": "print", "name": job.name, "lines": scan.lines, "layers": scan.layers, "max_hotend_c": scan.max_hotend_c,
                    "max_bed_c": scan.max_bed_c, "max_feed_mm_s": scan.max_feed_mm_s, "travel_mm": round2(scan.travel_mm), "macros": scan.macros, "pauses": scan.pauses,
                    "estimate_s": round2(scan.estimate_s), "preheat": request.get("preheat").and_then(Value::as_bool).unwrap_or(false),
                })
            }
            "preheat" => {
                job.kind = "preheat";
                for (name, key, default) in [
                    ("hotend", "hotend_c", cfg.preheat_hotend_c),
                    ("bed", "bed_c", cfg.preheat_bed_c),
                ] {
                    let asked = request.get(key);
                    let value = match asked {
                        None | Some(Value::Null) => {
                            if request.get("hotend_c").is_none() && request.get("bed_c").is_none() {
                                default
                            } else {
                                continue;
                            }
                        }
                        Some(v) => v
                            .as_f64()
                            .filter(|n| n.is_finite() && *n >= 0.0)
                            .ok_or_else(|| {
                                PluginError::Bad(format!("{key} is a number of degrees"))
                            })?,
                    };
                    if value > cfg.limit(name) {
                        return Err(Fault {
                            code: "temperature_over_limit",
                            detail: format!(
                                "{key} {} is over the limit of the machine ({} C)",
                                num(value),
                                num(cfg.limit(name))
                            ),
                        }
                        .into());
                    }
                    job.preheat.push((name, value));
                }
                if job.preheat.is_empty() {
                    return Err(PluginError::Bad(
                        "a preheat has hotend_c, bed_c or both".into(),
                    ));
                }
                json!({"kind": "preheat", "targets_c": job.preheat.iter().map(|(n, v)| json!({"heater": n, "target_c": v})).collect::<Vec<_>>()})
            }
            "gcode" => {
                job.kind = "gcode";
                let text = request.get("text").and_then(Value::as_str).ok_or_else(|| {
                    PluginError::Bad("a gcode request has the commands in `text`".into())
                })?;
                let lines: Vec<String> = text
                    .lines()
                    .map(gcode::strip)
                    .filter(|l| !l.is_empty())
                    .collect();
                if lines.is_empty() || lines.len() > MAX_COMMANDS {
                    return Err(PluginError::Bad(format!(
                        "a manual list has 1 to {MAX_COMMANDS} commands"
                    )));
                }
                // the next list is judged from absolute millimetres: one that leaves another mode would have it read wrong
                if scan_program(&lines.join("\n"), cfg)?.leaves_other_mode {
                    return Err(Fault {
                        code: "bad_gcode",
                        detail: "a manual list ends in absolute millimetres: put G90 after a G91 and G21 after a G20".into(),
                    }
                    .into());
                }
                job.commands = lines;
                json!({"kind": "gcode", "commands": job.commands.len()})
            }
            _ => {
                return Err(PluginError::Bad(
                    "the request has to be {\"kind\": \"print\" | \"preheat\" | \"gcode\", ...}"
                        .into(),
                ))
            }
        };
        let native_id = crate::ids::new(crate::ids::Kind::Work);
        self.jobs.locked().insert(native_id.clone(), job);
        Ok(Prepared { native_id, view })
    }

    pub fn start(&self, machine: &str, cfg: &PrinterConfig, native_id: &str) -> PluginResult<()> {
        if let Some(why) = self.latched(machine) {
            return Err(latched_error(&why));
        }
        orders_allowed(cfg)?;
        let orders = self.orders(machine);
        let _held = orders.locked();
        self.not_idle(machine);
        // the look at the other jobs and the claim of this one are one step under one lock: two requests at once cannot both pass it
        let claim = {
            let mut jobs = self.jobs.locked();
            if jobs
                .values()
                .any(|j| j.machine == machine && (j.state.active() || j.starting))
            {
                return Err(PluginError::Busy);
            }
            let job = jobs
                .get_mut(native_id)
                .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
            if job.state != WorkState::Queued {
                return Err(PluginError::NotInState);
            }
            job.starting = true;
            Claim {
                kind: job.kind,
                name: job.name.clone(),
                program: job.program.clone(),
                commands: job.commands.clone(),
                preheat: job.preheat.clone(),
            }
        };
        let result = self.begin(machine, cfg, native_id, claim);
        if let Some(job) = self.jobs.locked().get_mut(native_id) {
            job.starting = false;
        }
        result
    }

    /// Tells the printer to start the job that `start` claimed. The program is judged again with the limits of this moment (they may have been lowered since it was
    /// prepared), and the job goes back to waiting when the printer does not start it.
    fn begin(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        native_id: &str,
        claim: Claim,
    ) -> PluginResult<()> {
        let Claim {
            kind,
            name,
            program,
            commands,
            preheat,
        } = claim;
        let mut leaves_other_mode = false;
        match kind {
            "print" => {
                leaves_other_mode =
                    scan_program(program.as_deref().unwrap_or(""), cfg)?.leaves_other_mode;
            }
            "gcode" => {
                scan_program(&commands.join("\n"), cfg)?;
            }
            _ => {}
        }
        for (heater, target) in &preheat {
            if *target > cfg.limit(heater) {
                return Err(Fault {
                    code: "temperature_over_limit",
                    detail: format!(
                        "the {heater} target {} is over the limit of the machine ({} C) now",
                        num(*target),
                        num(cfg.limit(heater))
                    ),
                }
                .into());
            }
        }
        let driver = self.driver(machine, cfg)?;
        let current = driver.state().map_err(from_driver)?;
        if matches!(
            current.state,
            "printing" | "paused" | "preparing" | "emergency"
        ) {
            return Err(PluginError::Busy);
        }
        // nothing more is sent once an emergency stop or a fault has latched the machine
        let tell = || -> DriverResult<()> {
            for (heater, target) in &preheat {
                if self.latched(machine).is_some() {
                    return Ok(());
                }
                driver.set_target(heater, *target)?;
            }
            match kind {
                "print" if self.latched(machine).is_none() => {
                    // noted before it is sent: a print that started without answering leaves its mode all the same
                    self.rt
                        .locked()
                        .entry(machine.to_string())
                        .or_default()
                        .other_mode_left = leaves_other_mode;
                    driver.start_print(&name, program.as_deref().unwrap_or(""))?
                }
                "gcode" => {
                    // the list was judged from absolute millimetres: they are set again after a print that ends otherwise
                    let set_modes = self
                        .rt
                        .locked()
                        .get(machine)
                        .is_some_and(|m| m.other_mode_left);
                    if set_modes && self.latched(machine).is_none() {
                        driver.gcode("G90")?;
                        driver.gcode("G21")?;
                    }
                    for line in &commands {
                        if self.latched(machine).is_some() {
                            break;
                        }
                        driver.gcode(line)?;
                    }
                }
                _ => {}
            }
            Ok(())
        };
        if let Err(e) = tell() {
            let unanswered = matches!(e, DriverError::Disconnected(_));
            let heaters = Self::cool_after_failed_start(&driver, unanswered);
            // an emergency stop that came meanwhile: it is stopped again, after what was sent
            if self.latched(machine).is_some() {
                let _ = driver.emergency_stop();
            } else if let Some(job) = self.jobs.locked().get_mut(native_id) {
                job.message = match heaters {
                    Heaters::Off => "start_failed: the heaters were switched off; if the printer took the job after all, look at it",
                    Heaters::Printing => "start_failed: the printer is printing, its heaters were left on: look at it",
                    Heaters::Unknown => "start_failed: the heaters could not be switched off: look at the printer",
                }
                .into();
            }
            return Err(from_driver(e));
        }
        // the look at the latch and the change of the job are one step under the lock of the jobs: a stop that comes now is seen here, or finds the job running
        let (why, ended) = {
            let mut jobs = self.jobs.locked();
            let why = self.latched(machine);
            let mut ended = false;
            if let Some(job) = jobs.get_mut(native_id) {
                if job.state != WorkState::Queued {
                    // a stop or a fault ended it while the printer was being told
                    ended = true;
                } else if why.is_some() {
                    job.state = WorkState::Cancelled;
                    job.message =
                        "emergency stop: the machine is latched until an administrator releases it"
                            .into();
                } else {
                    job.state = WorkState::Running;
                    job.started = Some(Instant::now());
                    job.program = None;
                    job.message.clear();
                    if kind == "gcode" {
                        job.state = WorkState::Done;
                        job.done = job.total;
                    }
                }
            }
            (why, ended)
        };
        // an emergency stop that came while the printer was being told: it is stopped again, after what was sent
        if let Some(why) = why {
            let _ = driver.emergency_stop();
            return Err(latched_error(&why));
        }
        if ended {
            // ended, and the latch already released: what was sent after the stop is cancelled
            let _ = Self::stop_printer(&driver);
            return Err(PluginError::NotInState);
        }
        Ok(())
    }

    /// A start that failed half way leaves no heater on with no job: unless the printer is printing (another one started it, or ours did after all), they go off.
    /// A start that got no answer may still be taken by the printer, which says it is idle for a moment: it is looked at a few times before. Gives what is known
    /// of the heaters: an order that was lost, or refused with a target still shown, does not count as off.
    fn cool_after_failed_start(driver: &Arc<dyn PrinterDriver>, unanswered: bool) -> Heaters {
        let printing = || {
            driver.state().is_ok_and(|s| {
                matches!(
                    s.state,
                    "printing" | "paused" | "preparing" | "pausing" | "finishing"
                )
            })
        };
        let mut running = printing();
        for _ in 0..if unanswered { SETTLE_LOOKS } else { 0 } {
            if running {
                break;
            }
            std::thread::sleep(SETTLE_WAIT);
            running = printing();
        }
        if running {
            return Heaters::Printing;
        }
        let (mut lost, mut refused) = (false, false);
        for h in ["hotend", "bed", "chamber"] {
            match driver.set_target(h, 0.0) {
                Ok(()) => {}
                Err(DriverError::Disconnected(_)) => lost = true,
                Err(DriverError::Refused(_)) => refused = true,
            }
        }
        // a printer with no chamber refuses the order for it: what it shows then says whether anything is still set
        let off = !lost
            && (!refused
                || driver
                    .state()
                    .is_ok_and(|s| s.heaters.iter().all(|h| h.target_c <= 0.0)));
        if off {
            Heaters::Off
        } else {
            Heaters::Unknown
        }
    }

    pub fn pause(&self, machine: &str, cfg: &PrinterConfig, native_id: &str) -> PluginResult<()> {
        self.hold(machine, cfg, native_id, true)
    }

    pub fn resume(&self, machine: &str, cfg: &PrinterConfig, native_id: &str) -> PluginResult<()> {
        self.hold(machine, cfg, native_id, false)
    }

    fn hold(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        native_id: &str,
        pause: bool,
    ) -> PluginResult<()> {
        let (kind, state) = {
            let jobs = self.jobs.locked();
            let j = jobs
                .get(native_id)
                .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
            (j.kind, j.state)
        };
        if kind != "print" {
            return Err(PluginError::NotSupported("only a print can be held"));
        }
        if state
            != if pause {
                WorkState::Running
            } else {
                WorkState::Paused
            }
        {
            return Err(PluginError::NotInState);
        }
        if !pause {
            if let Some(why) = self.latched(machine) {
                return Err(latched_error(&why));
            }
        }
        if !pause {
            orders_allowed(cfg)?;
        }
        let driver = self.driver(machine, cfg)?;
        let sent = if pause {
            driver.pause()
        } else {
            driver.resume()
        };
        // an emergency stop that came while the printer was being told: a resume that was on its way is followed by the stop again, answered or not
        if let Some(why) = self.latched(machine) {
            if !pause {
                let _ = driver.emergency_stop();
            }
            return Err(latched_error(&why));
        }
        sent.map_err(from_driver)?;
        // a job that a stop ended meanwhile is not brought back
        let ended = match self.jobs.locked().get_mut(native_id) {
            Some(j)
                if matches!(
                    j.state,
                    WorkState::Cancelled | WorkState::Failed | WorkState::Stopping
                ) =>
            {
                true
            }
            Some(j) => {
                j.state = if pause {
                    WorkState::Paused
                } else {
                    WorkState::Running
                };
                false
            }
            None => false,
        };
        if ended {
            if !pause {
                let _ = Self::stop_printer(&driver);
            }
            return Err(PluginError::NotInState);
        }
        Ok(())
    }

    /// Stops a running or held job: the print is cancelled and the heaters go off. Not a latch (that is the emergency stop).
    pub fn stop(&self, machine: &str, cfg: &PrinterConfig, native_id: &str) -> PluginResult<()> {
        {
            let jobs = self.jobs.locked();
            let j = jobs
                .get(native_id)
                .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
            if !j.state.active() {
                return Err(PluginError::NotInState);
            }
        }
        let driver = self.driver(machine, cfg)?;
        let (result, confirmed) = Self::stop_printer(&driver);
        if let Some(j) = self.jobs.locked().get_mut(native_id) {
            if confirmed {
                j.state = WorkState::Cancelled;
                j.stop_pending = false;
                j.message = "stopped".into();
            } else {
                // the printer is not known to be stopped: the job is `stopping`, stays open and the stop is asked again at every look
                j.state = WorkState::Stopping;
                j.stop_pending = true;
                j.message =
                    "stop_not_confirmed: the printer did not confirm the stop: it is asked again"
                        .into();
            }
        }
        // a stop that is not confirmed is never told as done, whatever the cancel answered
        if !confirmed && result.is_ok() {
            return Err(PluginError::Failed(
                "the printer did not confirm the stop".into(),
            ));
        }
        result.map_err(from_driver)
    }

    /// Cancels the print and switches the heaters off. Gives the answer to the cancel and whether the stop is confirmed: every order was taken, or one was refused
    /// (no print to cancel, no such heater, a wrong key, a firmware that is down) and the printer then shows no print and no target. A printer that does not answer,
    /// or that cannot be read after a refusal, leaves the stop unconfirmed.
    fn stop_printer(driver: &Arc<dyn PrinterDriver>) -> (Result<(), DriverError>, bool) {
        let cancel = driver.cancel();
        let mut lost = matches!(cancel, Err(DriverError::Disconnected(_)));
        let mut refused = matches!(cancel, Err(DriverError::Refused(_)));
        for h in ["hotend", "bed", "chamber"] {
            match driver.set_target(h, 0.0) {
                Ok(()) => {}
                Err(DriverError::Disconnected(_)) => lost = true,
                Err(DriverError::Refused(_)) => refused = true,
            }
        }
        let confirmed = !lost
            && (!refused
                || driver.state().is_ok_and(|s| {
                    matches!(
                        s.state,
                        "idle" | "finished" | "failed" | "cancelled" | "emergency"
                    ) && s.heaters.iter().all(|h| h.target_c <= 0.0)
                }));
        (cancel, confirmed)
    }

    pub fn discard(&self, native_id: &str) {
        let mut jobs = self.jobs.locked();
        match jobs.get_mut(native_id) {
            // the printer is being told to print it: the job stays, ended, so that the start finds it and cancels it on the printer
            Some(j) if j.starting => {
                j.state = WorkState::Cancelled;
                j.message = "thrown away while it was being started".into();
            }
            _ => {
                jobs.remove(native_id);
            }
        }
    }

    pub fn status(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        let (state, kind, preheat, started, stop_pending) = {
            let jobs = self.jobs.locked();
            let j = jobs.get(native_id).ok_or_else(|| {
                PluginError::Failed("the printer lost the job (the server restarted)".into())
            })?;
            (
                j.state,
                j.kind,
                j.preheat.clone(),
                j.started,
                j.stop_pending,
            )
        };
        // a stop that the printer did not take is asked again before anything else
        if self.stop_owed(machine) {
            self.send_owed_stop(machine, cfg);
        } else if state.active() && stop_pending {
            let taken = self
                .driver(machine, cfg)
                .is_ok_and(|d| Self::stop_printer(&d).1);
            if taken {
                if let Some(j) = self.jobs.locked().get_mut(native_id) {
                    j.state = WorkState::Cancelled;
                    j.stop_pending = false;
                    j.message = "stopped".into();
                }
            }
        }
        let state = self.jobs.locked().get(native_id).map_or(state, |j| j.state);
        // while an emergency stop is owed, nothing the printer says ends the job
        if state.active() && !self.stop_owed(machine) {
            // a printer that says it is offline has told nothing about the print
            let looked = self
                .poll(machine, cfg)
                .ok()
                .filter(|st| !(kind == "print" && st.state == "offline"));
            match looked {
                None => {
                    let give_up = {
                        let mut jobs = self.jobs.locked();
                        match jobs.get_mut(native_id) {
                            Some(j) => {
                                j.missed += 1;
                                j.message = "no answer from the printer".into();
                                j.missed >= MISSED_POLLS && j.state.active()
                            }
                            None => false,
                        }
                    };
                    if give_up {
                        // the job is given up, and the printer is told to stop once more: the answer says whether it heard
                        let heard = self
                            .driver(machine, cfg)
                            .is_ok_and(|d| Self::stop_printer(&d).1);
                        if let Some(j) = self.jobs.locked().get_mut(native_id) {
                            if j.state.active() {
                                j.state = WorkState::Failed;
                                j.message = if heard {
                                    "printer_disconnected: the printer stopped answering".into()
                                } else {
                                    "printer_disconnected: the printer stopped answering and the stop did not reach it: look at the printer".into()
                                };
                            }
                        }
                    }
                }
                Some(st) => {
                    let mut jobs = self.jobs.locked();
                    if let Some(j) = jobs.get_mut(native_id) {
                        j.missed = 0;
                        // a stop that the printer has not taken is not overwritten by what it says: the job stays `stopping`
                        if j.state.active() && !j.stop_pending {
                            apply_state(j, kind, &preheat, &st, started);
                        }
                    }
                }
            }
        }
        let jobs = self.jobs.locked();
        let j = jobs
            .get(native_id)
            .ok_or_else(|| PluginError::Failed("the printer lost the job".into()))?;
        Ok(PluginStatus {
            state: j.state,
            done: j.done,
            total: j.total,
            message: j.message.clone(),
        })
    }

    // ---- the operations that are not a job ----

    pub fn temperatures(&self, machine: &str, cfg: &PrinterConfig) -> PluginResult<Value> {
        let st = self.poll(machine, cfg)?;
        let heaters: Vec<Value> = st
            .heaters
            .iter()
            .map(|h| json!({"name": h.name, "current_c": h.current_c, "target_c": h.target_c, "power_pct": h.power_pct, "limit_c": cfg.limit(h.name)}))
            .collect();
        let history: Vec<Value> = self
            .rt
            .locked()
            .get(machine)
            .map(|m| {
                m.history
                    .iter()
                    .map(|(t, hot, bed)| json!({"t_s": round2(*t), "hotend_c": hot, "bed_c": bed}))
                    .collect()
            })
            .unwrap_or_default();
        Ok(json!({"heaters": heaters, "history": history, "t_s": st.t_s}))
    }

    /// Sets the target of a heater: refused above the limit of the machine, whoever asks. A target of 0 switches the heater off and, like a stop, is
    /// sent always: also with the orders switched off and to a latched machine.
    pub fn set_temperature(
        &self,
        machine: &str,
        cfg: &PrinterConfig,
        body: &Value,
    ) -> PluginResult<Value> {
        let heater = body
            .get("heater")
            .and_then(Value::as_str)
            .filter(|h| heater_index(h).is_some())
            .ok_or_else(|| {
                PluginError::from(Fault {
                    code: "bad_heater",
                    detail: "heater is hotend, bed or chamber".into(),
                })
            })?;
        let target = body
            .get("target_c")
            .and_then(Value::as_f64)
            .filter(|t| t.is_finite() && *t >= 0.0)
            .ok_or_else(|| PluginError::Bad("target_c is a number of degrees, 0 or more".into()))?;
        let limit = cfg.limit(heater);
        if target > limit {
            return Err(Fault {
                code: "temperature_over_limit",
                detail: format!(
                    "{} C is over the limit of the {} ({} C)",
                    num(target),
                    heater,
                    num(limit)
                ),
            }
            .into());
        }
        let heating = target > 0.0;
        if heating {
            if let Some(why) = self.latched(machine) {
                return Err(latched_error(&why));
            }
            orders_allowed(cfg)?;
        }
        let driver = self.driver(machine, cfg)?;
        let orders = self.orders(machine);
        let _held = orders.locked();
        self.not_idle(machine);
        let sent = driver.set_target(heater, target);
        // also with no answer: the printer may have taken the target after the stop
        if let Some(why) = self.latched(machine).filter(|_| heating) {
            let _ = driver.set_target(heater, 0.0);
            return Err(latched_error(&why));
        }
        sent.map_err(from_driver)?;
        Ok(json!({"heater": heater, "target_c": target, "limit_c": limit}))
    }

    pub fn layer(&self, machine: &str, cfg: &PrinterConfig) -> PluginResult<Value> {
        let st = self.poll(machine, cfg)?;
        let eta = if st.job.progress_pct > 0.5 && st.job.progress_pct < 100.0 {
            Some(round2(
                st.job.elapsed_s * (100.0 - st.job.progress_pct) / st.job.progress_pct,
            ))
        } else {
            None
        };
        Ok(
            json!({"layer": st.job.layer, "layers": st.job.layers, "z_mm": st.job.z_mm, "progress_pct": st.job.progress_pct, "eta_s": eta}),
        )
    }

    /// The emergency stop: heaters off and motors released at once, the job that was open ends, the machine is latched until an administrator releases it.
    pub fn emergency_stop(&self, machine: &str, cfg: &PrinterConfig) -> PluginResult<Value> {
        // the machine is latched and the jobs end before the printer is talked to, so that nothing starts or heats it while the stop is on its way, and whatever
        // happens to the link: a driver that cannot be made (the address, the certificate) is a printer not reached
        self.rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .latched = Some("emergency stop".into());
        self.keep_latches();
        let mut stopped = false;
        // the jobs that were running or held on the printer (not one that is still being told: its start stops it again)
        let mut ended = Vec::new();
        for (id, j) in self
            .jobs
            .locked()
            .iter_mut()
            .filter(|(_, j)| j.machine == machine && (j.state.active() || j.starting))
        {
            if !j.starting {
                ended.push(id.clone());
            }
            j.state = WorkState::Cancelled;
            j.message =
                "emergency stop: the machine is latched until an administrator releases it".into();
            stopped = true;
        }
        let reached: Result<(), String> = match self.driver(machine, cfg) {
            Ok(driver) => driver.emergency_stop().map_err(|e| e.text().to_string()),
            Err(e) => Err(e.detail()),
        };
        match reached {
            Ok(()) => {
                self.owe_stop(machine, false);
                Ok(json!({"stopped": stopped, "latched": true, "printer_reached": true}))
            }
            Err(why) => {
                // the printer may go on: the stop is owed, and the job that was on it stays open until it is taken
                self.owe_stop(machine, true);
                let mut jobs = self.jobs.locked();
                for id in &ended {
                    if let Some(j) = jobs.get_mut(id) {
                        j.state = WorkState::Stopping;
                        j.stop_pending = true;
                        j.message =
                            "stop_not_delivered: the emergency stop did not reach the printer: it is sent again".into();
                    }
                }
                drop(jobs);
                Ok(
                    json!({"stopped": stopped, "latched": true, "printer_reached": false, "why": why}),
                )
            }
        }
    }

    fn owe_stop(&self, machine: &str, owed: bool) {
        self.rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .estop_owed = owed;
    }

    fn stop_owed(&self, machine: &str) -> bool {
        self.rt.locked().get(machine).is_some_and(|m| m.estop_owed)
    }

    /// Sends the emergency stop that the printer did not take; once it takes it, the jobs that waited for it end. It is also looked at with no job: a printer that
    /// had none when the stop did not reach it may still be hot or moving.
    pub fn send_owed_stop(&self, machine: &str, cfg: &PrinterConfig) {
        if !self.stop_owed(machine) {
            return;
        }
        if !self
            .driver(machine, cfg)
            .is_ok_and(|d| d.emergency_stop().is_ok())
        {
            return;
        }
        self.owe_stop(machine, false);
        self.end_waiting_for_stop(machine);
    }

    fn end_waiting_for_stop(&self, machine: &str) {
        for j in
            self.jobs.locked().values_mut().filter(|j| {
                j.machine == machine && j.state == WorkState::Stopping && j.stop_pending
            })
        {
            j.state = WorkState::Cancelled;
            j.stop_pending = false;
            j.message =
                "emergency stop: the machine is latched until an administrator releases it".into();
        }
    }

    /// Where the confirmation of an emergency stop comes from: a new reading in which the printer says it is in emergency, from Moonraker or from the simulator. The
    /// other links keep part of the state themselves, so what they say is not taken as a confirmation.
    pub fn confirmed_stop(&self, machine: &str, cfg: &PrinterConfig) -> Option<&'static str> {
        let from = match cfg.connection {
            Connection::Demo => crate::stop_all::evidence::SIMULATOR,
            Connection::Moonraker { .. } => crate::stop_all::evidence::PRINTER,
            _ => return None,
        };
        let state = self.driver(machine, cfg).ok()?.state().ok()?;
        (state.state == "emergency").then_some(from)
    }

    /// An administrator looked at the machine: the latch is released and the printer is told to start again from the emergency stop. A printer that cannot be reached is
    /// released all the same, and the answer says that it was not reset.
    pub fn release(&self, machine: &str, cfg: &PrinterConfig) -> Value {
        let was = self
            .rt
            .locked()
            .entry(machine.to_string())
            .or_default()
            .latched
            .take();
        self.keep_latches();
        // an administrator looked at the machine: a stop that never arrived is not sent any more
        self.owe_stop(machine, false);
        self.end_waiting_for_stop(machine);
        let reset = self
            .driver(machine, cfg)
            .map_err(|e| e.detail())
            .and_then(|d| d.reset().map_err(|e| e.text().to_string()));
        match reset {
            Ok(()) => json!({"released": was.is_some(), "latched": false, "printer_reset": true}),
            Err(why) => {
                json!({"released": was.is_some(), "latched": false, "printer_reset": false, "why": why})
            }
        }
    }

    /// The state of the printer in the shape of another program (`moonraker` or `octoprint`), when the machine is set to give it.
    pub fn compat(&self, machine: &str, cfg: &PrinterConfig, flavor: &str) -> PluginResult<Value> {
        let allowed = cfg.compat == flavor || cfg.compat == "both";
        if !allowed {
            return Err(PluginError::NotSupported(
                "the compatibility answer of this kind is off for the machine (setting compat)",
            ));
        }
        let st = self.poll(machine, cfg)?;
        Ok(if flavor == "moonraker" {
            moonraker_shape(&st)
        } else {
            octoprint_shape(&st)
        })
    }
}

/// Brings a job up to what the printer says.
fn apply_state(
    j: &mut PJob,
    kind: &str,
    preheat: &[(&'static str, f64)],
    st: &PrinterState,
    started: Option<Instant>,
) {
    match kind {
        "preheat" => {
            let mut fraction = 1.0f64;
            let mut all = true;
            for (heater, target) in preheat {
                let Some(h) = st.heater(heater) else { continue };
                if (h.current_c - target).abs() > AT_TARGET_C && *target > 0.0 {
                    all = false;
                    let span = (target - 22.0).max(1.0);
                    fraction = fraction.min(((h.current_c - 22.0) / span).clamp(0.0, 1.0));
                }
            }
            j.done = if all { 100 } else { (fraction * 100.0) as u64 };
            if all {
                j.state = WorkState::Done;
            }
        }
        "print" => {
            let before = j.done;
            j.done = st.job.progress_pct.clamp(0.0, 100.0) as u64;
            match st.state {
                "printing" | "preparing" | "pausing" | "finishing" => {
                    j.seen_printing = true;
                    j.state = WorkState::Running;
                }
                "paused" => {
                    j.seen_printing = true;
                    j.state = WorkState::Paused;
                }
                "finished" => {
                    j.state = WorkState::Done;
                    j.done = 100;
                }
                "cancelled" | "cancelling" => {
                    j.state = WorkState::Cancelled;
                    j.message = "the printer cancelled the print".into();
                }
                "failed" | "error" => {
                    j.state = WorkState::Failed;
                    j.message = format!("the printer reports an error ({})", st.raw);
                }
                "emergency" => {
                    j.state = WorkState::Cancelled;
                    j.message = "the printer is in emergency".into();
                }
                "idle" => {
                    if j.seen_printing && (st.job.progress_pct >= 99.5 || before >= 99) {
                        j.state = WorkState::Done;
                        j.done = 100;
                    } else if j.seen_printing {
                        // switched off and on, or reset: the print did not get to its end and nobody said why
                        j.state = WorkState::Failed;
                        j.done = before;
                        j.message = "the printer left the job before its end: look at it".into();
                    } else if started.is_some_and(|s| s.elapsed() > Duration::from_secs(30)) {
                        j.state = WorkState::Failed;
                        j.message = "the printer did not start the print".into();
                    }
                }
                _ => {}
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer_drivers::fakes::FakePrinter;
    use crate::printer_drivers::{Http, HttpRequest, HttpResponse};

    const PART: &str = "G28\nM104 S200\nM140 S60\n;LAYER_CHANGE\nG1 X10 Y10 Z0.2 F3000\nG1 X20 Y10\n;LAYER_CHANGE\nG1 X20 Y20 Z0.4\nG1 X10 Y20\n;LAYER_CHANGE\nG1 X10 Y10 Z0.6\nM104 S0\nM140 S0\n";

    fn quick() -> PrinterConfig {
        PrinterConfig {
            sim_rate: 0.0,
            step_ms: 20.0,
            ..PrinterConfig::default()
        }
    }

    fn engine() -> Printer3dEngine {
        Printer3dEngine::default()
    }

    fn print(text: &str) -> Value {
        json!({"kind": "print", "text": text, "name": "part"})
    }

    /// Looks every minute from `from` for `minutes` and gives what was told to the printer.
    fn looks(
        e: &Printer3dEngine,
        cfg: &PrinterConfig,
        from: Instant,
        minutes: u64,
    ) -> Vec<IdleOff> {
        (0..=minutes)
            .filter_map(|m| {
                let now = from + Duration::from_secs(m * 60);
                e.switch_off_idle_heaters("p1", cfg, Duration::from_secs(30 * 60), now)
            })
            .collect()
    }

    fn targets(e: &Printer3dEngine, cfg: &PrinterConfig) -> Vec<f64> {
        let t = e.temperatures("p1", cfg).unwrap();
        ["hotend", "bed"]
            .iter()
            .map(|n| {
                let all = t["heaters"].as_array().unwrap();
                let h = all.iter().find(|h| h["name"] == *n).unwrap();
                h["target_c"].as_f64().unwrap()
            })
            .collect()
    }

    fn heat(e: &Printer3dEngine, cfg: &PrinterConfig, heater: &str, target: f64) {
        e.set_temperature("p1", cfg, &json!({"heater": heater, "target_c": target}))
            .unwrap();
    }

    #[test]
    fn a_printer_left_hot_with_no_job_is_switched_off_after_the_time() {
        let (e, cfg) = (engine(), quick());
        let start = Instant::now();
        heat(&e, &cfg, "hotend", 200.0);
        assert!(looks(&e, &cfg, start, 29).is_empty());
        assert_eq!(targets(&e, &cfg), [200.0, 0.0]);
        let done = e.switch_off_idle_heaters(
            "p1",
            &cfg,
            Duration::from_secs(30 * 60),
            start + Duration::from_secs(30 * 60),
        );
        assert_eq!(
            done,
            Some(IdleOff {
                heaters: vec!["hotend"],
                sent: true
            })
        );
        assert_eq!(targets(&e, &cfg), [0.0, 0.0]);
        assert!(e.latched("p1").is_none());
    }

    #[test]
    fn a_new_order_a_changed_target_and_a_long_gap_start_the_count_again() {
        let (e, cfg) = (engine(), quick());
        let start = Instant::now();
        let at = |m: u64| start + Duration::from_secs(m * 60);
        heat(&e, &cfg, "bed", 60.0);
        assert!(looks(&e, &cfg, start, 20).is_empty());
        // the same target ordered again is a new order
        heat(&e, &cfg, "bed", 60.0);
        assert!(looks(&e, &cfg, at(21), 20).is_empty());
        // a target set at the panel of the printer
        e.driver("p1", &cfg)
            .unwrap()
            .set_target("bed", 70.0)
            .unwrap();
        assert!(looks(&e, &cfg, at(42), 29).is_empty());
        // nothing is known of an hour with no look
        assert!(looks(&e, &cfg, at(131), 29).is_empty());
        assert_eq!(targets(&e, &cfg), [0.0, 70.0]);
        assert_eq!(looks(&e, &cfg, at(160), 1).len(), 1);
    }

    #[test]
    fn a_printer_with_a_job_running_or_held_is_left_alone() {
        let e = engine();
        let slow = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 3_600_000.0,
            ..PrinterConfig::default()
        };
        let a = e.prepare("p1", &slow, &print(PART)).unwrap();
        e.start("p1", &slow, &a.native_id).unwrap();
        heat(&e, &slow, "hotend", 200.0);
        let start = Instant::now();
        assert!(looks(&e, &slow, start, 120).is_empty());
        e.pause("p1", &slow, &a.native_id).unwrap();
        assert!(looks(&e, &slow, start, 120).is_empty());
        assert_eq!(targets(&e, &slow)[0], 200.0);
        // a print that the printer runs and the server does not know of
        let other = engine();
        let driver = other.driver("p1", &slow).unwrap();
        driver.start_print("x.gcode", PART).unwrap();
        driver.set_target("bed", 60.0).unwrap();
        assert!(looks(&other, &slow, start, 120).is_empty());
        driver.pause().unwrap();
        assert!(looks(&other, &slow, start, 120).is_empty());
        assert_eq!(targets(&other, &slow)[1], 60.0);
    }

    #[test]
    fn a_printer_whose_state_is_not_known_is_left_alone() {
        let (e, cfg) = (engine(), quick());
        heat(&e, &cfg, "hotend", 200.0);
        let gone = PrinterConfig {
            sim_fault: "disconnect".into(),
            ..cfg.clone()
        };
        let start = Instant::now();
        assert!(looks(&e, &cfg, start, 20).is_empty());
        assert!(looks(&e, &gone, start + Duration::from_secs(21 * 60), 60).is_empty());
        // back: the count starts again
        assert!(looks(&e, &cfg, start + Duration::from_secs(82 * 60), 29).is_empty());
        assert_eq!(targets(&e, &cfg)[0], 200.0);
    }

    #[test]
    fn moonraker_is_switched_off_only_when_it_says_it_is_free() {
        struct Shared(Arc<FakePrinter>);
        impl Http for Shared {
            fn send(&self, r: &HttpRequest) -> Result<HttpResponse, String> {
                self.0.send(r)
            }
        }
        let fake = Arc::new(FakePrinter::new("moonraker"));
        let driver: Arc<dyn PrinterDriver> =
            Arc::new(MoonrakerDriver::new(Shared(fake.clone()), None));
        let e = Printer3dEngine::with_factory(Box::new(move |_| Ok(driver.clone())));
        let cfg = PrinterConfig {
            connection: Connection::Moonraker {
                url: "http://192.168.0.9:7125".into(),
                api_key: None,
            },
            ..PrinterConfig::default()
        };
        fake.inner.lock().unwrap().hot = (200.0, 200.0);
        let start = Instant::now();
        for word in ["printing", "paused", "error", "something new"] {
            fake.inner.lock().unwrap().state = word.into();
            assert!(looks(&e, &cfg, start, 60).is_empty(), "{word}");
        }
        {
            let mut f = fake.inner.lock().unwrap();
            // at work with no print of its own, before and after one
            f.state = "standby".into();
            f.working = true;
        }
        assert!(looks(&e, &cfg, start, 60).is_empty());
        fake.inner.lock().unwrap().state = "complete".into();
        assert!(looks(&e, &cfg, start, 60).is_empty());
        {
            let mut f = fake.inner.lock().unwrap();
            f.state = "standby".into();
            f.working = false;
            f.down = true;
        }
        assert!(looks(&e, &cfg, start, 60).is_empty());
        assert_eq!(fake.inner.lock().unwrap().hot.1, 200.0);
        fake.inner.lock().unwrap().down = false;
        assert_eq!(looks(&e, &cfg, start, 30).len(), 1);
        assert_eq!(fake.inner.lock().unwrap().hot.1, 0.0);
    }

    #[test]
    fn the_profile_of_the_model_gives_the_limits_and_a_setting_changes_them_inside_the_hard_maximum(
    ) {
        let g = PrinterConfig::from_settings(&json!({})).unwrap();
        assert_eq!(
            (g.model.as_str(), g.limits),
            ("generic", [260.0, 100.0, 60.0])
        );
        assert_eq!(g, PrinterConfig::default());
        assert!(!g.auto_start_queue && g.compat == "off" && g.connection == Connection::Demo);
        let a1 = PrinterConfig::from_settings(&json!({"model": "bambu_a1"})).unwrap();
        assert_eq!(a1.limits, [300.0, 100.0, 0.0]);
        let p1s =
            PrinterConfig::from_settings(&json!({"model": "bambu_p1s", "bed_max_c": 90})).unwrap();
        assert_eq!(p1s.limits, [300.0, 90.0, 0.0]);
        assert_eq!(
            PrinterConfig::from_settings(&json!({"model": "bambu_a1_mini"}))
                .unwrap()
                .limits[1],
            80.0
        );
        assert_eq!(p1s.limit("bed"), 90.0);
        assert_eq!(p1s.limit("nothing"), 0.0);
        for bad in [
            json!({"model": "mystery"}),
            json!({"model": 5}),
            json!({"hotend_max_c": 451}),
            json!({"bed_max_c": 151}),
            json!({"chamber_max_c": 101}),
            json!({"heat_timeout_s": 10}),
            json!({"temp_deviation_c": 0}),
            json!({"deviation_s": 500}),
            json!({"min_temp_c": 80}),
            json!({"max_feed_mm_s": 0}),
            json!({"bed_x_mm": 5}),
            json!({"poll_ms": 10}),
            json!({"auto_start_queue": "yes"}),
            json!({"compat": "all"}),
            json!({"sim_fault": "fire"}),
            json!({"preheat_default_hotend_c": 300}),
            json!({"zzz": 1}),
            json!({"connection": {"kind": "bambu_lan", "url": "http://x"}}),
            json!({"connection": {"kind": "moonraker"}}),
            json!({"connection": {"kind": "moonraker", "url": "https://x:7125"}}),
            json!({"connection": {"kind": "octoprint", "url": "http://x", "api_key": 5}}),
            json!({"connection": {"kind": "usb"}}),
            json!({"connection": 5}),
        ] {
            assert!(PrinterConfig::from_settings(&bad).is_err(), "{bad}");
        }
        let moon = PrinterConfig::from_settings(&json!({"connection": {"kind": "moonraker", "url": "http://192.168.1.50:7125", "api_key": "k"}, "compat": "both"})).unwrap();
        assert_eq!(
            moon.connection,
            Connection::Moonraker {
                url: "http://192.168.1.50:7125".into(),
                api_key: Some("k".into())
            }
        );
        assert_eq!(SETTINGS_HELP.len(), 27);
    }

    #[test]
    fn a_program_is_read_before_it_is_accepted() {
        let cfg = PrinterConfig {
            bed: [Some(220.0), Some(220.0), Some(250.0)],
            ..PrinterConfig::default()
        };
        let scan = scan_program(PART, &cfg).unwrap();
        assert_eq!(
            (scan.layers, scan.max_hotend_c, scan.max_bed_c),
            (3, 200.0, 60.0)
        );
        assert_eq!(scan.layer_starts.len(), 3);
        assert!(scan.travel_mm > 20.0 && scan.estimate_s > 0.0);
        assert_eq!(scan.max_feed_mm_s, 50.0);
        for (text, code) in [
            ("M104 S270\n", "program_over_limit"),
            ("M109 S300\n", "program_over_limit"),
            ("M140 S101\n", "program_over_limit"),
            ("M190 S120\n", "program_over_limit"),
            ("M141 S61\n", "program_over_limit"),
            ("M191 S99\n", "program_over_limit"),
            ("G1 X10 F20000\n", "program_over_limit"),
            ("M112\n", "bad_gcode"),
            ("G1 X300 F600\n", "out_of_travel"),
            ("G1 Z-1 F600\n", "out_of_travel"),
            ("$H\n", "bad_gcode"),
            ("(nothing)\n", "no_work"),
        ] {
            let e = scan_program(text, &cfg).unwrap_err();
            assert_eq!(e.code, code, "{text}");
        }
        assert!(
            scan_program("M104 S260\nM140 S100\nM141 S60\n", &cfg).is_ok(),
            "the limits themselves are allowed"
        );
        // homing puts the axes back to zero and a relative move adds up
        assert!(scan_program("G1 X200 F600\nG28 X\nG91\nG1 X200 F600\n", &cfg).is_ok());
        assert_eq!(
            scan_program("G1 X200 F600\nG91\nG1 X30 F600\n", &cfg)
                .unwrap_err()
                .code,
            "out_of_travel"
        );
        let inches = scan_program("G20\nG1 X1 F60\n", &cfg).unwrap();
        assert!((inches.travel_mm - 25.4).abs() < 1e-9);
    }

    #[test]
    fn the_simulated_heater_follows_a_first_order_curve_and_cools_down() {
        let mut p = SimPrinter::new(true);
        assert_eq!(p.state().heater("hotend").unwrap().current_c, 22.0);
        assert!(p.set_target("hotend", 200.0));
        p.advance(5.0);
        let a = p.state().heater("hotend").unwrap().current_c;
        assert!(a > 22.0 && a < 200.0, "{a}");
        p.advance(300.0);
        let b = p.state().heater("hotend").unwrap().current_c;
        assert!((b - 200.0).abs() < 1.0, "{b}");
        assert!(
            p.state().heater("hotend").unwrap().power_pct < 5.0,
            "at its target the heater barely works"
        );
        p.set_target("hotend", 0.0);
        p.advance(30.0);
        let c = p.state().heater("hotend").unwrap().current_c;
        assert!(c < b - 30.0, "it cools: {c}");
        p.advance(2000.0);
        assert!((p.state().heater("hotend").unwrap().current_c - 22.0).abs() < 1.0);
        // the bed is slower than the hotend
        p.set_target("bed", 60.0);
        p.advance(20.0);
        assert!(p.state().heater("bed").unwrap().current_c < 40.0);
        p.advance(1000.0);
        assert!((p.state().heater("bed").unwrap().current_c - 60.0).abs() < 1.0);
        assert!(!p.set_target("nozzle", 1.0));
        let none = SimPrinter::new(false);
        assert!(none.state().heater("chamber").is_none());
        let mut no_chamber = none.clone();
        assert!(!no_chamber.set_target("chamber", 30.0));
    }

    #[test]
    fn the_simulated_faults_show_in_the_readings() {
        let mut p = SimPrinter::new(true);
        p.set_target("hotend", 200.0);
        p.set_fault("thermal_runaway");
        p.advance(100.0);
        assert!(
            p.state().heater("hotend").unwrap().current_c > 300.0,
            "the heater ignores its target"
        );
        let mut q = SimPrinter::new(true);
        q.set_fault("sensor_lost");
        assert_eq!(q.state().heater("hotend").unwrap().current_c, -1.0);
        q.set_fault("disconnect");
        assert!(q.disconnected());
        q.set_fault("whatever");
        assert!(!q.disconnected());
    }

    #[test]
    fn the_simulated_print_counts_layers_and_ends_when_its_lines_are_done() {
        let mut p = SimPrinter::new(true);
        p.set_target("hotend", 200.0);
        p.start_print("part.gcode", 100, 1.0, vec![0, 40, 80]);
        assert_eq!(p.state().state, "printing");
        p.advance(50.0);
        let s = p.state();
        assert_eq!(
            (s.job.progress_pct, s.job.layer, s.job.layers),
            (50.0, Some(2), Some(3))
        );
        assert!(p.pause());
        assert!(!p.pause());
        p.advance(500.0);
        assert_eq!(
            p.state().job.progress_pct,
            50.0,
            "a held print does not go on"
        );
        assert!(p.resume());
        assert!(!p.resume());
        p.advance(60.0);
        let done = p.state();
        assert_eq!((done.state, done.job.progress_pct), ("finished", 100.0));
        assert_eq!(
            done.heater("hotend").unwrap().target_c,
            0.0,
            "the heaters go off when the print ends"
        );
        let mut c = SimPrinter::new(true);
        c.start_print("x", 10, 1.0, Vec::new());
        c.cancel();
        assert_eq!(c.state().state, "cancelled");
        let mut e = SimPrinter::new(true);
        e.start_print("x", 10, 1.0, Vec::new());
        e.set_target("bed", 60.0);
        e.emergency_stop();
        assert_eq!(e.state().state, "emergency");
        assert_eq!(e.state().heater("bed").unwrap().target_c, 0.0);
    }

    #[test]
    fn a_print_says_how_much_of_the_bed_it_was_checked_against() {
        let e = engine();
        let mut cfg = quick();
        for (bed, said) in [
            ([None, None, None], "off"),
            ([Some(2000.0), Some(2000.0), None], "partial"),
            ([Some(2000.0), Some(2000.0), Some(2000.0)], "on"),
        ] {
            cfg.bed = bed;
            let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
            assert_eq!(p.view["bed_check"], said, "{bed:?}");
        }
    }

    #[test]
    fn a_print_waits_for_a_person_and_runs_to_the_end_on_the_simulator() {
        let e = engine();
        let cfg = quick();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        assert_eq!(p.view["layers"], 3);
        assert_eq!(p.view["max_hotend_c"], 200.0);
        assert_eq!(
            e.status("p1", &cfg, &p.native_id).unwrap().state,
            WorkState::Queued
        );
        e.start("p1", &cfg, &p.native_id).unwrap();
        assert!(e.busy("p1"));
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!((st.state, st.done, st.total), (WorkState::Done, 100, 100));
        assert!(!e.busy("p1"));
        assert!(e.detail("p1", &cfg)["temperatures"].is_array());
        e.discard(&p.native_id);
        assert!(e.status("p1", &cfg, &p.native_id).is_err());
    }

    #[test]
    fn one_print_at_a_time_and_a_print_can_be_held_and_stopped() {
        let e = engine();
        let slow = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 3_600_000.0,
            ..PrinterConfig::default()
        };
        let a = e.prepare("p1", &slow, &print(PART)).unwrap();
        let b = e.prepare("p1", &slow, &print(PART)).unwrap();
        e.start("p1", &slow, &a.native_id).unwrap();
        assert_eq!(
            e.start("p1", &slow, &b.native_id).unwrap_err(),
            PluginError::Busy
        );
        assert_eq!(
            e.start("p1", &slow, &a.native_id).unwrap_err(),
            PluginError::Busy
        );
        assert_eq!(
            e.status("p1", &slow, &a.native_id).unwrap().state,
            WorkState::Running
        );
        e.pause("p1", &slow, &a.native_id).unwrap();
        assert_eq!(
            e.status("p1", &slow, &a.native_id).unwrap().state,
            WorkState::Paused
        );
        assert_eq!(
            e.pause("p1", &slow, &a.native_id).unwrap_err(),
            PluginError::NotInState
        );
        e.resume("p1", &slow, &a.native_id).unwrap();
        assert_eq!(
            e.resume("p1", &slow, &a.native_id).unwrap_err(),
            PluginError::NotInState
        );
        e.stop("p1", &slow, &a.native_id).unwrap();
        let st = e.status("p1", &slow, &a.native_id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled);
        assert!(e.latched("p1").is_none(), "a stop is not an emergency stop");
        assert_eq!(
            e.stop("p1", &slow, &a.native_id).unwrap_err(),
            PluginError::NotInState
        );
        e.start("p1", &slow, &b.native_id).unwrap();
    }

    #[test]
    fn the_emergency_stop_ends_the_job_latches_the_machine_and_only_a_release_frees_it() {
        let e = engine();
        let slow = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 3_600_000.0,
            ..PrinterConfig::default()
        };
        let a = e.prepare("p1", &slow, &print(PART)).unwrap();
        let queued = e.prepare("p1", &slow, &print(PART)).unwrap();
        e.start("p1", &slow, &a.native_id).unwrap();
        e.set_temperature("p1", &slow, &json!({"heater": "bed", "target_c": 60}))
            .unwrap();
        let out = e.emergency_stop("p1", &slow).unwrap();
        assert_eq!(
            out,
            json!({"stopped": true, "latched": true, "printer_reached": true})
        );
        assert_eq!(
            e.status("p1", &slow, &a.native_id).unwrap().state,
            WorkState::Cancelled
        );
        assert!(e.latched("p1").is_some());
        for refused in [
            e.prepare("p1", &slow, &print(PART)).err().unwrap(),
            e.start("p1", &slow, &queued.native_id).unwrap_err(),
            e.set_temperature("p1", &slow, &json!({"heater": "bed", "target_c": 10}))
                .unwrap_err(),
        ] {
            assert_eq!(refused.code(), "printer_latched");
            assert_eq!(refused.status(), 409);
        }
        assert_eq!(e.detail("p1", &slow)["latched"], true);
        assert_eq!(
            e.release("p1", &slow),
            json!({"released": true, "latched": false, "printer_reset": true})
        );
        assert_eq!(
            e.release("p1", &slow),
            json!({"released": false, "latched": false, "printer_reset": true})
        );
        let again = e.prepare("p1", &slow, &print(PART)).unwrap();
        e.start("p1", &slow, &again.native_id).unwrap();
        // another machine was never latched
        assert!(e.prepare("p2", &slow, &print(PART)).is_ok());
    }

    #[test]
    fn a_target_over_the_limit_of_the_model_is_refused_whoever_asks() {
        let e = engine();
        let cfg = PrinterConfig::from_settings(&json!({"model": "bambu_a1"})).unwrap();
        let ok = e
            .set_temperature("p1", &cfg, &json!({"heater": "hotend", "target_c": 300}))
            .unwrap();
        assert_eq!(
            (ok["target_c"].clone(), ok["limit_c"].clone()),
            (json!(300.0), json!(300.0))
        );
        for (body, code) in [
            (
                json!({"heater": "hotend", "target_c": 301}),
                "temperature_over_limit",
            ),
            (
                json!({"heater": "bed", "target_c": 101}),
                "temperature_over_limit",
            ),
            (
                json!({"heater": "chamber", "target_c": 30}),
                "temperature_over_limit",
            ),
            (json!({"heater": "nozzle", "target_c": 30}), "bad_heater"),
            (json!({"target_c": 30}), "bad_heater"),
            (json!({"heater": "bed"}), "bad_plugin_request"),
            (
                json!({"heater": "bed", "target_c": -5}),
                "bad_plugin_request",
            ),
            (
                json!({"heater": "bed", "target_c": "hot"}),
                "bad_plugin_request",
            ),
        ] {
            assert_eq!(
                e.set_temperature("p1", &cfg, &body).unwrap_err().code(),
                code,
                "{body}"
            );
        }
        let t = e.temperatures("p1", &cfg).unwrap();
        assert_eq!(t["heaters"][0]["limit_c"], 300.0);
        assert!(t["history"].as_array().is_some());
    }

    #[test]
    fn a_preheat_job_heats_to_its_targets_and_ends_there() {
        let e = engine();
        let cfg = quick();
        let p = e
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "preheat", "hotend_c": 180, "bed_c": 50}),
            )
            .unwrap();
        assert_eq!(p.view["targets_c"].as_array().unwrap().len(), 2);
        e.start("p1", &cfg, &p.native_id).unwrap();
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(
            st.state,
            WorkState::Done,
            "with no waiting the heaters are at their targets at once"
        );
        let defaults = e.prepare("p1", &cfg, &json!({"kind": "preheat"})).unwrap();
        assert_eq!(defaults.view["targets_c"][0]["target_c"], 200.0);
        assert_eq!(defaults.view["targets_c"][1]["target_c"], 60.0);
        let only = e
            .prepare("p1", &cfg, &json!({"kind": "preheat", "bed_c": 40}))
            .unwrap();
        assert_eq!(only.view["targets_c"].as_array().unwrap().len(), 1);
        let hot = e
            .prepare("p1", &cfg, &json!({"kind": "preheat", "hotend_c": 300}))
            .err()
            .unwrap();
        assert_eq!(hot.code(), "temperature_over_limit");
        assert_eq!(
            e.prepare("p1", &cfg, &json!({"kind": "preheat", "hotend_c": "x"}))
                .err()
                .unwrap()
                .code(),
            "bad_plugin_request"
        );
        let slow = PrinterConfig {
            sim_rate: 1.0,
            ..PrinterConfig::default()
        };
        let q = e
            .prepare("p3", &slow, &json!({"kind": "preheat", "hotend_c": 200}))
            .unwrap();
        e.start("p3", &slow, &q.native_id).unwrap();
        let st = e.status("p3", &slow, &q.native_id).unwrap();
        assert_eq!(
            st.state,
            WorkState::Running,
            "a real second is not enough to heat a hotend"
        );
        assert!(st.done < 100);
    }

    #[test]
    fn a_manual_command_list_sets_temperatures_within_the_limits() {
        let e = engine();
        let cfg = quick();
        let p = e
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "gcode", "text": "M104 S150\nM140 S50 ; bed\n"}),
            )
            .unwrap();
        assert_eq!(p.view["commands"], 2);
        e.start("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(
            e.status("p1", &cfg, &p.native_id).unwrap().state,
            WorkState::Done
        );
        let t = e.temperatures("p1", &cfg).unwrap();
        assert_eq!(t["heaters"][0]["target_c"], 150.0);
        for (text, code) in [("M104 S999", "program_over_limit"), ("M112", "bad_gcode")] {
            assert_eq!(
                e.prepare("p1", &cfg, &json!({"kind": "gcode", "text": text}))
                    .err()
                    .unwrap()
                    .code(),
                code
            );
        }
        let many = "M105\n".repeat(51);
        assert_eq!(
            e.prepare("p1", &cfg, &json!({"kind": "gcode", "text": many}))
                .err()
                .unwrap()
                .code(),
            "bad_plugin_request"
        );
        assert_eq!(
            e.prepare("p1", &cfg, &json!({"kind": "gcode", "text": ""}))
                .err()
                .unwrap()
                .code(),
            "bad_plugin_request"
        );
        assert_eq!(
            e.prepare("p1", &cfg, &json!({"kind": "weld"}))
                .err()
                .unwrap()
                .code(),
            "bad_plugin_request"
        );
        assert_eq!(
            e.prepare("p1", &cfg, &json!({"kind": "print"}))
                .err()
                .unwrap()
                .code(),
            "bad_plugin_request"
        );
        let held = e
            .prepare("p1", &cfg, &json!({"kind": "gcode", "text": "M104 S10"}))
            .unwrap();
        assert_eq!(
            e.pause("p1", &cfg, &held.native_id).unwrap_err().code(),
            "not_supported"
        );
    }

    #[test]
    fn a_program_over_a_limit_is_refused_when_it_is_prepared() {
        let e = engine();
        let cfg = quick();
        let r = e
            .prepare("p1", &cfg, &print("M104 S280\nG1 X1 F600\n"))
            .err()
            .unwrap();
        assert_eq!((r.code(), r.status()), ("program_over_limit", 422));
        let artifact = e
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "print", "artifact": "a-1", "artifact_text": PART}),
            )
            .unwrap();
        assert_eq!(artifact.view["name"], "a-1.gcode");
    }

    #[test]
    fn a_broken_sensor_latches_the_machine_and_fails_the_job() {
        let e = engine();
        let ok = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 3_600_000.0,
            ..PrinterConfig::default()
        };
        let p = e.prepare("p1", &ok, &print(PART)).unwrap();
        e.start("p1", &ok, &p.native_id).unwrap();
        let broken = PrinterConfig {
            sim_fault: "sensor_lost".into(),
            ..ok.clone()
        };
        let st = e.status("p1", &broken, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Failed);
        assert!(st.message.starts_with("sensor_fault:"), "{}", st.message);
        assert!(e.latched("p1").unwrap().starts_with("sensor_fault"));
        assert_eq!(
            e.prepare("p1", &broken, &print(PART)).err().unwrap().code(),
            "printer_latched"
        );
    }

    #[test]
    fn a_heater_that_runs_away_past_its_limit_latches_the_machine() {
        let e = engine();
        let cfg = PrinterConfig {
            sim_rate: 100_000.0,
            sim_fault: "thermal_runaway".into(),
            ..PrinterConfig::default()
        };
        e.set_temperature("p2", &cfg, &json!({"heater": "hotend", "target_c": 200}))
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert!(e.temperatures("p2", &cfg).is_ok());
        let why = e
            .latched("p2")
            .expect("past its limit by more than 10 degrees: latched");
        assert!(why.starts_with("thermal_runaway"), "{why}");
        assert_eq!(
            e.prepare("p2", &cfg, &print(PART)).err().unwrap().code(),
            "printer_latched"
        );
    }

    type Readings = (f64, f64, f64, bool);

    /// A printer whose readings the test moves by hand: `(current, target, clock, printing)`.
    struct Scripted(Arc<Mutex<Readings>>);

    impl PrinterDriver for Scripted {
        fn state(&self) -> DriverResult<PrinterState> {
            let g = self.0.lock().unwrap();
            Ok(PrinterState {
                state: if g.3 { "printing" } else { "idle" },
                raw: "scripted".into(),
                heaters: vec![Heater {
                    name: "hotend",
                    current_c: g.0,
                    target_c: g.1,
                    power_pct: 0.0,
                }],
                job: PrinterJob::default(),
                t_s: g.2,
            })
        }

        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            self.0.lock().unwrap().3 = true;
            Ok(())
        }

        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }

        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }

        fn cancel(&self) -> DriverResult<()> {
            Ok(())
        }

        fn set_target(&self, _: &str, t: f64) -> DriverResult<()> {
            self.0.lock().unwrap().1 = t;
            Ok(())
        }

        fn emergency_stop(&self) -> DriverResult<()> {
            Ok(())
        }

        fn gcode(&self, _: &str) -> DriverResult<()> {
            Ok(())
        }
    }

    fn scripted(state: Readings) -> (Printer3dEngine, Arc<Mutex<Readings>>) {
        let shared = Arc::new(Mutex::new(state));
        let inner = shared.clone();
        (
            Printer3dEngine::with_factory(Box::new(move |_| {
                Ok(Arc::new(Scripted(inner.clone())) as Arc<dyn PrinterDriver>)
            })),
            shared,
        )
    }

    #[test]
    fn a_number_that_a_firmware_may_read_as_hexadecimal_or_with_an_exponent_is_refused() {
        let cfg = PrinterConfig::default();
        for hostile in [
            "M104 S0x118",
            "M104 S0X118",
            "M109 R0x118",
            "M104 S 0x118",
            "M140 S1e2",
            "M104 S2.9e2",
            "M104 S2.9E+2",
            "M104 S2900e-1",
            "G1 X10 F1e6",
            "M220 S0x1F4",
            "G1 Y0X10",
        ] {
            assert_eq!(
                scan_program(hostile, &cfg).unwrap_err().code,
                "bad_gcode",
                "{hostile}"
            );
        }
        for plain in [
            "M104 S200",
            "G0 X0 Y0",
            "G1 X10 E2.5 F600",
            "G1X10Y0E.5",
            "G92 E0",
            "M117 0x1e2 done",
        ] {
            assert!(scan_program(plain, &cfg).is_ok(), "{plain}");
        }
    }

    /// A printer whose hotend says a target past the limit and that takes its time to be told anything about a heater, or (`at_stop`) to be stopped.
    struct SlowToHear {
        start_fails: bool,
        at_stop: bool,
        told: std::sync::mpsc::Sender<f64>,
        go: Mutex<std::sync::mpsc::Receiver<()>>,
    }

    impl PrinterDriver for SlowToHear {
        fn state(&self) -> DriverResult<PrinterState> {
            Ok(PrinterState {
                state: "idle",
                raw: "slow".into(),
                heaters: vec![Heater {
                    name: "hotend",
                    current_c: 25.0,
                    target_c: 400.0,
                    power_pct: 0.0,
                }],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }

        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            if self.start_fails {
                return Err(DriverError::Refused("no room for the file".into()));
            }
            Ok(())
        }

        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }

        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }

        fn cancel(&self) -> DriverResult<()> {
            Ok(())
        }

        fn set_target(&self, _: &str, t: f64) -> DriverResult<()> {
            let _ = self.told.send(t);
            if !self.at_stop {
                self.wait();
            }
            Ok(())
        }

        fn emergency_stop(&self) -> DriverResult<()> {
            if self.at_stop {
                let _ = self.told.send(-1.0);
                self.wait();
            }
            Ok(())
        }

        fn gcode(&self, _: &str) -> DriverResult<()> {
            Ok(())
        }
    }

    #[test]
    fn a_slow_printer_does_not_hold_back_the_others_while_it_is_told_to_cool() {
        let (told, asked) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(Some(wait));
        let engine = Arc::new(Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(SlowToHear {
                start_fails: false,
                at_stop: false,
                told: told.clone(),
                go: Mutex::new(wait.lock().unwrap().take().expect("one driver")),
            }) as Arc<dyn PrinterDriver>)
        })));
        let polled = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                engine
                    .temperatures("slow", &PrinterConfig::default())
                    .unwrap();
            })
        };
        assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap(), 0.0);
        // the printer has not answered yet: the machine is already latched and the other machines are not held back
        let (done, seen) = std::sync::mpsc::channel();
        let other = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let _ = done.send((engine.latched("slow"), engine.latched("other")));
            })
        };
        let (slow, free) = seen
            .recv_timeout(Duration::from_secs(10))
            .expect("not held back");
        assert!(slow.unwrap().starts_with("temperature_over_limit"));
        assert!(free.is_none());
        go.send(()).unwrap();
        polled.join().unwrap();
        other.join().unwrap();
    }

    #[test]
    fn only_the_commands_the_server_knows_are_taken_unless_the_machine_takes_extra_ones() {
        let cfg = PrinterConfig::default();
        let extra = PrinterConfig::from_settings(&json!({"allow_extra_commands": true})).unwrap();
        for other in [
            "M42 P4 S255 I1",
            "M290 Z-1",
            "M30 part.gco",
            "M906 X2000",
            "M220 S500",
            "M221 S400",
            "M201 X9000",
            "M997",
            "M575 B9600",
            "G30 X10 Y10",
            "G29 L500",
            "G12",
            "T1",
            "X500 Y10",
            "G1 X1 M42 P4",
            "SET_PIN PIN=heater VALUE=1",
            "MPC_CALIBRATE HEATER=extruder",
            "SET_TEMPERATURE_FAN_TARGET TEMPERATURE_FAN=a TARGET=90",
        ] {
            assert_eq!(
                scan_program(other, &cfg).unwrap_err().code,
                "bad_gcode",
                "{other}"
            );
            assert!(scan_program(other, &extra).is_ok(), "{other}");
        }
        for plain in [
            "G28\nG29\nG90\nG21\nM82\nM83\nG92 E0\nT0",
            "M73 P10 R5\nM106 S255\nM107\nM400\nM84\nM117 M42 is a text\nM486 S0\nG10\nG11",
            "M862.3 P \"MK3S\"\nM220 S100\nM221 S95\nF1800\nN4 G1 X1 T0",
            "PRINT_START BED=60\nSET_PRESSURE_ADVANCE ADVANCE=0.04\nPID_CALIBRATE HEATER=extruder TARGET=210",
        ] {
            let scan = scan_program(plain, &cfg);
            assert!(scan.is_ok(), "{plain}: {scan:?}");
        }
        // a calibration past the limit is refused whatever the machine takes
        for over in [&cfg, &extra] {
            assert_eq!(
                scan_program("PID_CALIBRATE HEATER=extruder TARGET=500", over)
                    .unwrap_err()
                    .code,
                "program_over_limit"
            );
        }
    }

    #[test]
    fn a_macro_of_the_printer_the_server_does_not_know_is_refused() {
        let cfg = PrinterConfig::default();
        let extra = PrinterConfig::from_settings(&json!({"allow_extra_commands": true})).unwrap();
        for other in [
            "MY_HEAT_SOAK",
            "PARK_HEAD X=0",
            "N5 MY_HEAT_SOAK",
            "T0_LOAD",
            "M600_CUSTOM",
            "G1_PARK",
            "UP",
        ] {
            assert_eq!(
                scan_program(other, &cfg).unwrap_err().code,
                "bad_gcode",
                "{other}"
            );
            assert!(scan_program(other, &extra).is_ok(), "{other}");
        }
        for known in [
            "START_PRINT BED_TEMP=60 EXTRUDER_TEMP=210\nPAUSE\nRESUME\nEND_PRINT",
            "PRINT_START BED=60 EXTRUDER=215\nPRINT_END",
            "BED_MESH_PROFILE LOAD=default\nQUAD_GANTRY_LEVEL\nZ_TILT_ADJUST\nN3 PAUSE",
            "BED_MESH_CLEAR\nTIMELAPSE_TAKE_FRAME\nCANCEL_PRINT\nTURN_OFF_HEATERS",
        ] {
            let scan = scan_program(known, &cfg);
            assert!(scan.is_ok(), "{known}: {scan:?}");
        }
        // the temperatures of the start of a print are held to the limits, whatever the machine takes
        for over in [&cfg, &extra] {
            for text in [
                "PRINT_START BED=130 EXTRUDER=200",
                "START_PRINT HOTEND=999",
                "PRINT_START CHAMBER_TEMP=90",
            ] {
                assert_eq!(
                    scan_program(text, over).unwrap_err().code,
                    "program_over_limit",
                    "{text}"
                );
            }
            assert_eq!(
                scan_program("PRINT_START BED={bed}", over)
                    .unwrap_err()
                    .code,
                "bad_gcode"
            );
        }
    }

    #[test]
    fn acceleration_jerk_pressure_advance_and_a_change_of_filament_are_taken_inside_the_limits() {
        let cfg = PrinterConfig::default();
        let extra = PrinterConfig::from_settings(&json!({"allow_extra_commands": true})).unwrap();
        for plain in [
            "M204 S3000",
            "M204 P10000 R1500 T8000",
            "M205 X9 Y9 Z0.4 E2.5",
            "M205 J0.02 S0 T0 B20000",
            "M900 K0.04",
            "M900 T0 K2",
            "M572 D0 S0.05",
            "M600",
            "M600 X10 Y10 Z5 E-2 U450 L400 B3 R210",
            "SET_VELOCITY_LIMIT ACCEL=5000 SQUARE_CORNER_VELOCITY=5",
            "SET_PRESSURE_ADVANCE ADVANCE=0.6",
        ] {
            let scan = scan_program(plain, &cfg);
            assert!(scan.is_ok(), "{plain}: {scan:?}");
        }
        for over in [
            "M204 S10001",
            "M204 T999999",
            "M204 S-1",
            "M205 X21",
            "M205 J0.5",
            "M900 K2.5",
            "M572 D0 S9",
            "M600 U9999",
            "M600 E-601",
            "M600 Z200",
            "M600 R400",
            "SET_VELOCITY_LIMIT ACCEL=100000",
            "SET_VELOCITY_LIMIT SQUARE_CORNER_VELOCITY=50",
            "SET_PRESSURE_ADVANCE ADVANCE=3",
        ] {
            for c in [&cfg, &extra] {
                assert_eq!(
                    scan_program(over, c).unwrap_err().code,
                    "program_over_limit",
                    "{over}"
                );
            }
        }
        for odd in [
            "M204 Q5",
            "M900 M10 K0.02",
            "M104 S200 M204 S500",
            "M600 I1",
            "M204 S1e9",
            "M204 S100 S99999",
        ] {
            assert!(scan_program(odd, &cfg).is_err(), "{odd}");
        }
        assert_eq!(scan_program("G28\nM600\nPAUSE\n", &cfg).unwrap().pauses, 2);
        let strict = PrinterConfig::from_settings(
            &json!({"max_accel_mm_s2": 3000, "max_jerk_mm_s": 8, "max_pressure_advance": 0.1, "max_filament_change_mm": 100}),
        )
        .unwrap();
        for text in ["M204 S3001", "M205 X9", "M900 K0.2", "M600 U101"] {
            assert!(scan_program(text, &strict).is_err(), "{text}");
        }
        // with a bed, the head is parked on it
        let bed = PrinterConfig::from_settings(&json!({"bed_x_mm": 200, "bed_y_mm": 200})).unwrap();
        assert!(scan_program("M600 X201", &bed).is_err());
        assert!(scan_program("M600 X-1", &bed).is_err());
    }

    impl SlowToHear {
        fn wait(&self) {
            let _ = self
                .go
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(30));
        }
    }

    #[test]
    fn a_machine_is_latched_before_a_slow_printer_has_heard_the_emergency_stop() {
        let (told, asked) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let wait = Mutex::new(Some(wait));
        let engine = Arc::new(Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(SlowToHear {
                start_fails: false,
                at_stop: true,
                told: told.clone(),
                go: Mutex::new(wait.lock().unwrap().take().expect("one driver")),
            }) as Arc<dyn PrinterDriver>)
        })));
        let stopping = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                engine
                    .emergency_stop("slow", &PrinterConfig::default())
                    .unwrap();
            })
        };
        assert_eq!(asked.recv_timeout(Duration::from_secs(10)).unwrap(), -1.0);
        assert!(engine.latched("slow").is_some());
        let refused = engine
            .set_temperature(
                "slow",
                &PrinterConfig::default(),
                &json!({"heater": "hotend", "target_c": 200}),
            )
            .unwrap_err();
        assert_eq!(refused.code(), "printer_latched");
        go.send(()).unwrap();
        stopping.join().unwrap();
    }

    #[test]
    fn a_print_that_does_not_start_leaves_no_heater_on() {
        let (told, asked) = std::sync::mpsc::channel();
        let engine = Printer3dEngine::with_factory(Box::new(move |_| {
            // nobody holds the other end: the printer does not make anybody wait
            let (_, wait) = std::sync::mpsc::channel();
            Ok(Arc::new(SlowToHear {
                start_fails: true,
                at_stop: false,
                told: told.clone(),
                go: Mutex::new(wait),
            }) as Arc<dyn PrinterDriver>)
        }));
        let cfg = PrinterConfig::default();
        let job = engine
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "print", "text": PART, "preheat": true}),
            )
            .unwrap();
        assert!(engine.start("p1", &cfg, &job.native_id).is_err());
        let targets: Vec<f64> = asked.try_iter().collect();
        assert!(targets.iter().any(|t| *t > 0.0), "{targets:?}");
        assert_eq!(targets[targets.len() - 3..], [0.0, 0.0, 0.0]);
    }

    /// A printer that has the emergency stop pressed while it is being told one thing (`at`), and can lose the orders to a heater or refuse a print.
    struct StopsMeanwhile {
        engine: Arc<std::sync::OnceLock<std::sync::Weak<Printer3dEngine>>>,
        at: &'static str,
        heaters_lost: bool,
        start_refused: bool,
        told: Arc<Mutex<Vec<String>>>,
    }

    impl StopsMeanwhile {
        fn tell(&self, what: &str) {
            self.told.lock().unwrap().push(what.to_string());
            if what.split(' ').next() == Some(self.at) {
                let engine = self
                    .engine
                    .get()
                    .and_then(std::sync::Weak::upgrade)
                    .unwrap();
                engine
                    .emergency_stop("p1", &PrinterConfig::default())
                    .unwrap();
            }
        }
    }

    impl PrinterDriver for StopsMeanwhile {
        fn state(&self) -> DriverResult<PrinterState> {
            Ok(PrinterState {
                state: "idle",
                raw: "scripted".into(),
                heaters: Vec::new(),
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }

        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            self.tell("print");
            if self.start_refused {
                return Err(DriverError::Refused("no room for the file".into()));
            }
            Ok(())
        }

        fn pause(&self) -> DriverResult<()> {
            self.tell("pause");
            Ok(())
        }

        fn resume(&self) -> DriverResult<()> {
            self.tell("resume");
            Ok(())
        }

        fn cancel(&self) -> DriverResult<()> {
            self.tell("cancel");
            Ok(())
        }

        fn set_target(&self, _: &str, t: f64) -> DriverResult<()> {
            self.tell(&format!("heat {t}"));
            if self.heaters_lost {
                return Err(DriverError::Disconnected("the link is down".into()));
            }
            Ok(())
        }

        fn emergency_stop(&self) -> DriverResult<()> {
            self.tell("stop");
            Ok(())
        }

        fn gcode(&self, _: &str) -> DriverResult<()> {
            self.tell("gcode");
            Ok(())
        }
    }

    fn stops_meanwhile(
        at: &'static str,
        heaters_lost: bool,
        start_refused: bool,
    ) -> (Arc<Printer3dEngine>, Arc<Mutex<Vec<String>>>) {
        let slot = Arc::new(std::sync::OnceLock::new());
        let told = Arc::new(Mutex::new(Vec::new()));
        let (engine_slot, log) = (slot.clone(), told.clone());
        let engine = Arc::new(Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(StopsMeanwhile {
                engine: engine_slot.clone(),
                at,
                heaters_lost,
                start_refused,
                told: log.clone(),
            }) as Arc<dyn PrinterDriver>)
        })));
        slot.set(Arc::downgrade(&engine)).unwrap();
        (engine, told)
    }

    #[test]
    fn an_emergency_stop_while_a_print_is_resumed_stops_the_printer_again() {
        let (engine, told) = stops_meanwhile("resume", false, false);
        let cfg = PrinterConfig::default();
        let job = engine.prepare("p1", &cfg, &print(PART)).unwrap();
        engine.start("p1", &cfg, &job.native_id).unwrap();
        engine.pause("p1", &cfg, &job.native_id).unwrap();
        let refused = engine.resume("p1", &cfg, &job.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_latched");
        assert_eq!(told.lock().unwrap().last().unwrap(), "stop");
        let status = engine.status("p1", &cfg, &job.native_id).unwrap();
        assert_eq!(status.state, WorkState::Cancelled);
    }

    #[test]
    fn nothing_more_of_a_job_is_sent_after_an_emergency_stop() {
        let cfg = PrinterConfig::default();
        let (engine, told) = stops_meanwhile("heat", false, false);
        let job = engine
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "print", "text": PART, "preheat": true}),
            )
            .unwrap();
        assert_eq!(
            engine.start("p1", &cfg, &job.native_id).unwrap_err().code(),
            "printer_latched"
        );
        let sent = told.lock().unwrap().clone();
        assert!(!sent.iter().any(|t| t == "print"), "{sent:?}");
        assert_eq!(
            sent.iter().filter(|t| t.starts_with("heat ")).count(),
            1,
            "{sent:?}"
        );
        let (engine, told) = stops_meanwhile("gcode", false, false);
        let job = engine
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "gcode", "text": "M104 S200\nM140 S60\nM106 S255"}),
            )
            .unwrap();
        assert!(engine.start("p1", &cfg, &job.native_id).is_err());
        let sent = told.lock().unwrap().clone();
        assert_eq!(sent.iter().filter(|t| *t == "gcode").count(), 1, "{sent:?}");
    }

    #[test]
    fn a_target_with_no_answer_is_switched_off_when_a_stop_came_meanwhile() {
        let (engine, told) = stops_meanwhile("heat", true, false);
        let refused = engine
            .set_temperature(
                "p1",
                &PrinterConfig::default(),
                &json!({"heater": "hotend", "target_c": 200}),
            )
            .unwrap_err();
        assert_eq!(refused.code(), "printer_latched");
        assert!(told.lock().unwrap().iter().any(|t| t == "heat 0"));
    }

    #[test]
    fn a_failed_start_does_not_say_the_heaters_are_off_when_the_order_was_lost() {
        let cfg = PrinterConfig::default();
        let (engine, _) = stops_meanwhile("never", true, false);
        let job = engine
            .prepare(
                "p1",
                &cfg,
                &json!({"kind": "preheat", "hotend_c": 200, "bed_c": 60}),
            )
            .unwrap();
        assert!(engine.start("p1", &cfg, &job.native_id).is_err());
        let status = engine.status("p1", &cfg, &job.native_id).unwrap();
        assert!(
            status.message.contains("could not be switched off"),
            "{}",
            status.message
        );
    }

    #[test]
    fn feed_and_flow_factors_and_lines_with_a_text_word_are_judged_whole() {
        let cfg = PrinterConfig::default();
        for hostile in [
            "M220 S50 S500",
            "M221 S100 S999",
            "M220 S 500",
            "M220 S50 (S500)",
            "M221 (S999)",
            "G1 X10 X9999 M117",
            "G1 F100 F999999 M117",
            "G1 X0x64 M117",
            "G1 X10 (X9999) M117",
        ] {
            assert_eq!(
                scan_program(hostile, &cfg).unwrap_err().code,
                "bad_gcode",
                "{hostile}"
            );
        }
        for plain in [
            "M220 S100",
            "M220 B",
            "M220 R",
            "M221 S95",
            "M117 G1 X1 X2 (layer 2)",
            "N5 M117 0x1e2",
        ] {
            assert!(scan_program(plain, &cfg).is_ok(), "{plain}");
        }
    }

    #[test]
    fn a_heater_that_drifts_off_its_target_latches_after_the_time_of_the_deviation() {
        let (eng, hand) = scripted((200.0, 200.0, 0.0, false));
        let cfg = PrinterConfig::default();
        let p = eng.prepare("h1", &cfg, &print(PART)).unwrap();
        eng.start("h1", &cfg, &p.native_id).unwrap();
        eng.status("h1", &cfg, &p.native_id).unwrap();
        let at = |cur: f64, t: f64| {
            let mut g = hand.lock().unwrap();
            g.0 = cur;
            g.2 = t;
        };
        // 20 degrees off for less than 10 seconds: nothing
        at(180.0, 5.0);
        eng.status("h1", &cfg, &p.native_id).unwrap();
        at(180.0, 9.0);
        assert_eq!(
            eng.status("h1", &cfg, &p.native_id).unwrap().state,
            WorkState::Running
        );
        // back inside for a moment: the count starts again
        at(199.0, 10.0);
        eng.status("h1", &cfg, &p.native_id).unwrap();
        at(150.0, 12.0);
        eng.status("h1", &cfg, &p.native_id).unwrap();
        assert!(eng.latched("h1").is_none());
        at(150.0, 23.0);
        let st = eng.status("h1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Failed);
        assert!(st.message.starts_with("thermal_runaway:"), "{}", st.message);
        assert!(eng.latched("h1").is_some());
    }

    #[test]
    fn a_heater_that_does_not_get_to_its_target_stops_the_job_without_latching() {
        let (eng, cold) = scripted((22.0, 200.0, 0.0, false));
        let cfg = PrinterConfig {
            heat_timeout_s: 60.0,
            ..PrinterConfig::default()
        };
        let p = eng.prepare("c1", &cfg, &print(PART)).unwrap();
        eng.start("c1", &cfg, &p.native_id).unwrap();
        eng.status("c1", &cfg, &p.native_id).unwrap();
        cold.lock().unwrap().2 = 59.0;
        assert_eq!(
            eng.status("c1", &cfg, &p.native_id).unwrap().state,
            WorkState::Running
        );
        cold.lock().unwrap().2 = 61.0;
        let st = eng.status("c1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Failed);
        assert!(st.message.starts_with("heater_timeout:"), "{}", st.message);
        assert!(
            eng.latched("c1").is_none(),
            "a heater that is slow is not a fire"
        );
        assert_eq!(cold.lock().unwrap().1, 0.0, "the heater was switched off");
    }

    #[test]
    fn a_target_set_past_the_limit_from_outside_is_switched_off_and_latches() {
        let (eng, outside) = scripted((200.0, 290.0, 0.0, false));
        let cfg = PrinterConfig::default();
        assert!(eng.temperatures("o1", &cfg).is_ok());
        assert_eq!(
            outside.lock().unwrap().1,
            0.0,
            "the target was put back to zero"
        );
        assert!(eng
            .latched("o1")
            .unwrap()
            .starts_with("temperature_over_limit"));
    }

    #[test]
    fn a_printer_that_stops_answering_fails_the_job_after_three_polls() {
        let e = engine();
        let ok = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 3_600_000.0,
            ..PrinterConfig::default()
        };
        let p = e.prepare("p1", &ok, &print(PART)).unwrap();
        e.start("p1", &ok, &p.native_id).unwrap();
        let gone = PrinterConfig {
            sim_fault: "disconnect".into(),
            ..ok.clone()
        };
        for n in 1..=2 {
            let st = e.status("p1", &gone, &p.native_id).unwrap();
            assert_eq!(st.state, WorkState::Running, "poll {n}");
            assert_eq!(st.message, "no answer from the printer");
        }
        let st = e.status("p1", &gone, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Failed);
        assert!(st.message.starts_with("printer_disconnected:"));
        assert_eq!(
            e.temperatures("p1", &gone).unwrap_err().code(),
            "printer_disconnected"
        );
        assert_eq!(e.detail("p1", &gone)["online"], false);
        assert!(e.latched("p1").is_none());
    }

    struct Wire(Arc<FakePrinter>);

    impl Http for Wire {
        fn send(&self, r: &HttpRequest) -> Result<HttpResponse, String> {
            self.0.send(r)
        }
    }

    /// An engine whose printer of Klipper or OctoPrint is in memory, its settings and the printer.
    fn wired(kind: &'static str) -> (Printer3dEngine, PrinterConfig, Arc<FakePrinter>) {
        let fake = Arc::new(FakePrinter::new(kind));
        let f2 = fake.clone();
        let e = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(if kind == "moonraker" {
                Arc::new(MoonrakerDriver::new(Wire(f2.clone()), None)) as Arc<dyn PrinterDriver>
            } else {
                Arc::new(OctoPrintDriver::new(Wire(f2.clone()), None))
            })
        }));
        let cfg = PrinterConfig::from_settings(
            &json!({"connection": {"kind": kind, "url": "http://printer"}}),
        )
        .unwrap();
        (e, cfg, fake)
    }

    /// What the printer was told, reads apart.
    fn posts(fake: &FakePrinter) -> Vec<String> {
        let calls = fake.inner.lock().unwrap().calls.clone();
        calls
            .into_iter()
            .filter(|c| !c.starts_with("GET "))
            .collect()
    }

    #[test]
    fn with_the_orders_off_klipper_and_octoprint_take_only_what_stops_them() {
        for kind in ["moonraker", "octoprint"] {
            let (e, cfg, fake) = wired(kind);
            let driver = e.driver("p1", &cfg).unwrap();
            // turned off with the driver already made
            cfg.orders.set(false);
            for refused in [
                driver.start_print("a.gcode", "G28"),
                driver.resume(),
                driver.set_target("bed", 60.0),
                driver.gcode("G28"),
                driver.reset(),
            ] {
                assert!(
                    matches!(refused, Err(DriverError::Refused(_))),
                    "{kind}: {refused:?}"
                );
            }
            assert!(driver.state().is_ok(), "{kind}: the state is still read");
            assert_eq!(posts(&fake), Vec::<String>::new(), "{kind}");
            let mut sent = 0;
            for stops in ["pause", "cancel", "heater off"] {
                match stops {
                    "pause" => driver.pause(),
                    "cancel" => driver.cancel(),
                    _ => driver.set_target("bed", 0.0),
                }
                .unwrap_or_else(|e| panic!("{kind} {stops}: {e:?}"));
                assert!(posts(&fake).len() > sent, "{kind}: {stops} goes");
                sent = posts(&fake).len();
            }
            let done = e.emergency_stop("p1", &cfg).unwrap();
            assert_eq!(done["printer_reached"], true, "{kind}: {done}");
            assert!(posts(&fake).len() > sent, "{kind}: the emergency stop goes");
        }
    }

    #[test]
    fn with_the_orders_off_a_print_can_be_held_and_cancelled_and_not_resumed() {
        let (e, cfg, fake) = wired("moonraker");
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        e.start("p1", &cfg, &p.native_id).unwrap();
        cfg.orders.set(false);
        e.pause("p1", &cfg, &p.native_id).unwrap();
        let refused = e.resume("p1", &cfg, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_lan_off");
        e.stop("p1", &cfg, &p.native_id).unwrap();
        let sent = posts(&fake);
        assert!(
            sent.iter().any(|c| c == "POST /printer/print/pause"),
            "{sent:?}"
        );
        assert!(
            sent.iter().any(|c| c == "POST /printer/print/cancel"),
            "{sent:?}"
        );
        assert!(
            !sent.iter().any(|c| c == "POST /printer/print/resume"),
            "{sent:?}"
        );
    }

    #[test]
    fn with_the_orders_off_a_heater_fault_switches_the_heaters_off_and_does_not_latch() {
        let (e, mut cfg, fake) = wired("moonraker");
        cfg.orders.set(false);
        cfg.heat_timeout_s = 0.0;
        fake.inner.lock().unwrap().hot = (22.0, 200.0);
        e.poll("p1", &cfg).unwrap();
        std::thread::sleep(Duration::from_millis(20));
        e.poll("p1", &cfg).unwrap();
        let sent = posts(&fake);
        assert!(
            sent.iter()
                .any(|c| c == "POST /printer/gcode/script?script=M104%20S0"),
            "{sent:?}"
        );
        assert!(
            !sent.iter().any(|c| c == "POST /printer/emergency_stop"),
            "{sent:?}"
        );
        assert!(e.latched("p1").is_none());
    }

    #[test]
    fn with_the_orders_off_a_target_of_zero_is_sent_and_one_over_zero_is_not() {
        for kind in ["moonraker", "octoprint"] {
            let (e, cfg, fake) = wired(kind);
            cfg.orders.set(false);
            for heater in ["hotend", "bed"] {
                let sent = posts(&fake).len();
                e.set_temperature("p1", &cfg, &json!({"heater": heater, "target_c": 0}))
                    .unwrap_or_else(|why| panic!("{kind} {heater}: {}", why.code()));
                assert!(posts(&fake).len() > sent, "{kind}: {heater} off goes");
                let sent = posts(&fake).len();
                let refused = e
                    .set_temperature("p1", &cfg, &json!({"heater": heater, "target_c": 0.5}))
                    .unwrap_err();
                assert_eq!(refused.code(), "printer_lan_off", "{kind} {heater}");
                assert_eq!(posts(&fake).len(), sent, "{kind}: {heater} is not heated");
            }
        }
    }

    #[test]
    fn a_latched_machine_takes_a_heater_off_and_no_heating() {
        let (e, cfg, fake) = wired("moonraker");
        e.emergency_stop("p1", &cfg).unwrap();
        let sent = posts(&fake).len();
        e.set_temperature("p1", &cfg, &json!({"heater": "hotend", "target_c": 0}))
            .unwrap();
        assert!(posts(&fake).len() > sent, "the heater off goes");
        let refused = e
            .set_temperature("p1", &cfg, &json!({"heater": "hotend", "target_c": 30}))
            .unwrap_err();
        assert_eq!(refused.code(), "printer_latched");
        assert!(e.latched("p1").is_some(), "a heater off releases nothing");
    }

    #[test]
    fn with_the_orders_off_a_printer_left_hot_is_still_switched_off() {
        let (e, cfg, fake) = wired("moonraker");
        cfg.orders.set(false);
        {
            let mut f = fake.inner.lock().unwrap();
            f.state = "standby".into();
            f.working = false;
            f.hot = (200.0, 200.0);
        }
        assert_eq!(looks(&e, &cfg, Instant::now(), 30).len(), 1);
        assert_eq!(fake.inner.lock().unwrap().hot.1, 0.0);
    }

    #[test]
    fn the_compatibility_answers_are_off_until_the_machine_asks_for_them() {
        let e = engine();
        let off = quick();
        assert_eq!(
            e.compat("p1", &off, "moonraker").unwrap_err().code(),
            "not_supported"
        );
        let moon = PrinterConfig {
            compat: "moonraker".into(),
            ..quick()
        };
        let m = e.compat("p1", &moon, "moonraker").unwrap();
        assert_eq!(m["result"]["status"]["print_stats"]["state"], "standby");
        assert_eq!(
            e.compat("p1", &moon, "octoprint").unwrap_err().code(),
            "not_supported"
        );
        let both = PrinterConfig {
            compat: "both".into(),
            ..quick()
        };
        assert_eq!(
            e.compat("p1", &both, "octoprint").unwrap()["printer"]["state"]["flags"]["operational"],
            true
        );
    }

    #[test]
    fn the_layer_and_the_estimate_come_from_the_printer() {
        let e = engine();
        let slow = PrinterConfig {
            sim_rate: 1.0,
            step_ms: 1000.0,
            ..PrinterConfig::default()
        };
        let idle = e.layer("p1", &slow).unwrap();
        assert!(idle["layer"].is_null() && idle["eta_s"].is_null());
        let p = e.prepare("p1", &slow, &print(PART)).unwrap();
        e.start("p1", &slow, &p.native_id).unwrap();
        let l = e.layer("p1", &slow).unwrap();
        assert_eq!(l["layers"], 3);
    }

    #[test]
    fn a_moonraker_machine_runs_a_print_against_a_server_in_memory() {
        struct Shared(Arc<FakePrinter>);
        impl Http for Shared {
            fn send(&self, r: &HttpRequest) -> Result<HttpResponse, String> {
                self.0.send(r)
            }
        }
        let fake = Arc::new(FakePrinter::new("moonraker"));
        let f2 = fake.clone();
        let eng = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(
                Arc::new(MoonrakerDriver::new(Shared(f2.clone()), Some("k".into())))
                    as Arc<dyn PrinterDriver>,
            )
        }));
        let cfg = PrinterConfig::from_settings(
            &json!({"connection": {"kind": "moonraker", "url": "http://printer:7125"}}),
        )
        .unwrap();
        let p = eng.prepare("m1", &cfg, &print(PART)).unwrap();
        eng.start("m1", &cfg, &p.native_id).unwrap();
        assert_eq!(fake.inner.lock().unwrap().uploaded.len(), 1);
        let st = eng.status("m1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Running);
        eng.pause("m1", &cfg, &p.native_id).unwrap();
        assert_eq!(fake.inner.lock().unwrap().state, "paused");
        eng.resume("m1", &cfg, &p.native_id).unwrap();
        fake.inner.lock().unwrap().state = "complete".into();
        assert_eq!(
            eng.status("m1", &cfg, &p.native_id).unwrap().state,
            WorkState::Done
        );
        // the emergency stop reaches the printer
        let q = eng.prepare("m1", &cfg, &print(PART)).unwrap();
        fake.inner.lock().unwrap().state = "standby".into();
        eng.start("m1", &cfg, &q.native_id).unwrap();
        let out = eng.emergency_stop("m1", &cfg).unwrap();
        assert_eq!(out["printer_reached"], true);
        assert!(fake.inner.lock().unwrap().shutdown);
        // a printer that is down: the answer says it was not reached, and the machine is latched all the same
        fake.inner.lock().unwrap().down = true;
        let out = eng.emergency_stop("m1", &cfg).unwrap();
        assert_eq!(
            (out["printer_reached"].clone(), out["latched"].clone()),
            (json!(false), json!(true))
        );
        assert!(eng.latched("m1").is_some());
    }

    #[test]
    fn an_octoprint_machine_runs_a_print_against_a_server_in_memory() {
        struct Shared(Arc<FakePrinter>);
        impl Http for Shared {
            fn send(&self, r: &HttpRequest) -> Result<HttpResponse, String> {
                self.0.send(r)
            }
        }
        let fake = Arc::new(FakePrinter::new("octoprint"));
        let f2 = fake.clone();
        let eng = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(OctoPrintDriver::new(Shared(f2.clone()), None)) as Arc<dyn PrinterDriver>)
        }));
        let cfg = PrinterConfig::from_settings(&json!({"connection": {"kind": "octoprint", "url": "http://octopi.local", "api_key": "abc"}})).unwrap();
        let p = eng.prepare("o1", &cfg, &print(PART)).unwrap();
        eng.start("o1", &cfg, &p.native_id).unwrap();
        assert_eq!(
            eng.status("o1", &cfg, &p.native_id).unwrap().state,
            WorkState::Running
        );
        eng.pause("o1", &cfg, &p.native_id).unwrap();
        assert_eq!(
            eng.status("o1", &cfg, &p.native_id).unwrap().state,
            WorkState::Paused
        );
        eng.resume("o1", &cfg, &p.native_id).unwrap();
        fake.inner.lock().unwrap().progress = 100.0;
        fake.inner.lock().unwrap().state = "operational".into();
        let done = eng.status("o1", &cfg, &p.native_id).unwrap();
        assert_eq!(done.state, WorkState::Done);
        let t = eng
            .set_temperature("o1", &cfg, &json!({"heater": "bed", "target_c": 55}))
            .unwrap();
        assert_eq!(t["target_c"], 55.0);
        assert_eq!(fake.inner.lock().unwrap().bed.1, 55.0);
    }

    #[test]
    fn a_printer_that_goes_idle_before_it_started_is_given_time_and_the_driver_is_kept_per_machine()
    {
        let e = engine();
        let cfg = quick();
        let a = e.driver("p1", &cfg).unwrap();
        let b = e.driver("p1", &cfg).unwrap();
        assert!(
            Arc::ptr_eq(&a, &b),
            "the same driver while the connection is the same"
        );
        let other = PrinterConfig {
            step_ms: 5.0,
            ..quick()
        };
        let c = e.driver("p1", &other).unwrap();
        assert!(
            !Arc::ptr_eq(&a, &c),
            "a new driver when the connection changed"
        );
        let mut job = PJob {
            machine: "p1".into(),
            kind: "print",
            name: "x".into(),
            program: None,
            commands: Vec::new(),
            preheat: Vec::new(),
            state: WorkState::Running,
            message: String::new(),
            started: Some(Instant::now()),
            seen_printing: false,
            missed: 0,
            stop_pending: false,
            starting: false,
            done: 0,
            total: 100,
        };
        let idle = PrinterState {
            state: "idle",
            raw: "idle".into(),
            heaters: Vec::new(),
            job: PrinterJob::default(),
            t_s: 0.0,
        };
        let started = job.started;
        apply_state(&mut job, "print", &[], &idle, started);
        assert_eq!(
            job.state,
            WorkState::Running,
            "just started: the printer may not have woken yet"
        );
        apply_state(
            &mut job,
            "print",
            &[],
            &idle,
            Some(Instant::now() - Duration::from_secs(60)),
        );
        assert_eq!(job.state, WorkState::Failed);
        let mut seen = PJob {
            seen_printing: true,
            state: WorkState::Running,
            ..job
        };
        apply_state(&mut seen, "print", &[], &idle, None);
        // it was seen printing and nothing says it got to its end
        assert_eq!(seen.state, WorkState::Failed);
    }

    #[test]
    fn the_marlin_and_bambu_connections_are_checked_and_only_the_simulated_ones_are_served() {
        let marlin = PrinterConfig::from_settings(
            &json!({"connection": {"kind": "marlin", "port": "sim", "baud": 250000}}),
        )
        .unwrap();
        assert_eq!(
            marlin.connection,
            Connection::Marlin {
                port: "sim".into(),
                baud: 250_000
            }
        );
        assert_eq!(marlin.connection.name(), "marlin");
        let default_baud =
            PrinterConfig::from_settings(&json!({"connection": {"kind": "marlin", "port": "sim"}}))
                .unwrap();
        assert!(matches!(
            default_baud.connection,
            Connection::Marlin { baud: 115_200, .. }
        ));
        let colons = vec!["AB"; 32].join(":");
        let bambu = PrinterConfig::from_settings(&json!({"model": "bambu_p1s", "connection": {
            "kind": "bambu_lan", "host": "sim", "serial": "01P00A111111111", "api_key": "12345678", "fingerprint": colons}}))
        .unwrap();
        assert_eq!(
            bambu.connection,
            Connection::BambuLan {
                host: "sim".into(),
                serial: "01P00A111111111".into(),
                access_code: Some("12345678".into()),
                fingerprint: Some("ab".repeat(32))
            }
        );
        assert_eq!(
            (bambu.model.as_str(), bambu.limits),
            ("bambu_p1s", [300.0, 100.0, 0.0])
        );
        // the address of a real printer is accepted as a setting; whether it is reached is up to the switch of the server
        let real = PrinterConfig::from_settings(&json!({"connection": {
            "kind": "bambu_lan", "host": "192.168.1.9", "serial": "01P00A111111111", "api_key": "12345678"}}))
        .unwrap();
        assert!(
            matches!(&real.connection, Connection::BambuLan { host, .. } if host == "192.168.1.9")
        );
        assert!(!real.bambu_lan.enabled);
        for bad in [
            json!({"connection": {"kind": "marlin"}}),
            json!({"connection": {"kind": "marlin", "port": "COM3"}}),
            json!({"connection": {"kind": "marlin", "port": "sim", "baud": 5}}),
            json!({"connection": {"kind": "bambu_lan", "serial": "01P00A111111111"}}),
            json!({"connection": {"kind": "bambu_lan", "host": "192.168.1.9/x", "serial": "01P00A111111111"}}),
            json!({"connection": {"kind": "bambu_lan", "host": "", "serial": "01P00A111111111"}}),
            json!({"connection": {"kind": "bambu_lan", "host": "sim", "serial": "short"}}),
            json!({"connection": {"kind": "bambu_lan", "host": "sim", "serial": "01P00A111111111", "fingerprint": "abc"}}),
            json!({"connection": {"kind": "bambu_lan", "host": "sim", "serial": "01P00A111111111", "fingerprint": 5}}),
        ] {
            assert!(PrinterConfig::from_settings(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_marlin_machine_runs_a_print_on_its_simulated_line_inside_its_limits() {
        let e = engine();
        let cfg = PrinterConfig {
            connection: Connection::Marlin {
                port: "sim".into(),
                baud: 115_200,
            },
            ..quick()
        };
        let p = e.prepare("m1", &cfg, &print(PART)).unwrap();
        e.start("m1", &cfg, &p.native_id).unwrap();
        let st = e.status("m1", &cfg, &p.native_id).unwrap();
        assert_eq!((st.state, st.done), (WorkState::Done, 100));
        assert_eq!(e.detail("m1", &cfg)["connection"], "marlin");
        // a target over the limit of the model is refused before the line is touched
        let over = json!({"heater": "hotend", "target_c": 270});
        assert!(e.set_temperature("m1", &cfg, &over).is_err());
        let ok = json!({"heater": "hotend", "target_c": 200});
        assert!(e.set_temperature("m1", &cfg, &ok).is_ok());
    }

    #[test]
    fn a_bambu_machine_is_refused_until_the_certificate_is_pinned_and_then_prints_on_the_simulator()
    {
        let e = engine();
        let serial = "01P00A111111111";
        let conn = |fingerprint: Option<String>| Connection::BambuLan {
            host: "sim".into(),
            serial: serial.into(),
            access_code: Some("12345678".into()),
            fingerprint,
        };
        let model = |connection| PrinterConfig {
            model: "bambu_a1".into(),
            limits: [300.0, 100.0, 0.0],
            connection,
            ..quick()
        };
        // no fingerprint pinned: nothing is sent, and the refusal says what the printer showed
        let open = model(conn(None));
        let p = e.prepare("b1", &open, &print(PART)).unwrap();
        let refused = e.start("b1", &open, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_untrusted");
        assert!(
            refused
                .detail()
                .contains(&crate::printer_lan::sim_fingerprint(serial)),
            "{}",
            refused.detail()
        );
        // another certificate than the pinned one
        let wrong = model(conn(Some(crate::printer_lan::sim_fingerprint("other"))));
        let refused = e.start("b1", &wrong, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_untrusted");
        assert!(refused.detail().contains("not the pinned one"));
        // the pinned one
        let pinned = model(conn(Some(crate::printer_lan::sim_fingerprint(serial))));
        e.start("b1", &pinned, &p.native_id).unwrap();
        // every question to the simulated printer lets a whole print go by (no waiting): the first one ends the heating, the next one the layers
        let mut st = e.status("b1", &pinned, &p.native_id).unwrap();
        for _ in 0..4 {
            if st.state != WorkState::Running {
                break;
            }
            st = e.status("b1", &pinned, &p.native_id).unwrap();
        }
        assert_eq!((st.state, st.done), (WorkState::Done, 100));
        let detail = e.detail("b1", &pinned);
        assert_eq!(detail["connection"], "bambu_lan");
        assert_eq!(detail["bambu_lan"]["experimental"], true);
        assert_eq!(detail["bambu_lan"]["fingerprint_pinned"], true);
    }

    #[test]
    fn a_real_bambu_printer_is_not_reached_while_the_switch_of_the_server_is_off() {
        let e = engine();
        let real = |enabled: bool, fingerprint: Option<String>| PrinterConfig {
            model: "bambu_a1".into(),
            limits: [300.0, 100.0, 0.0],
            connection: Connection::BambuLan {
                host: "127.0.0.1".into(),
                serial: "01P00A111111111".into(),
                access_code: Some("12345678".into()),
                fingerprint,
            },
            bambu_lan: BambuLanPolicy {
                enabled,
                port: 9,
                timeout_s: 1,
            },
            ..quick()
        };
        // off: a named refusal, before any address is touched
        let off = real(false, Some("ab".repeat(32)));
        let p = e.prepare("r1", &off, &print(PART)).unwrap();
        let refused = e.start("r1", &off, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "bambu_lan_off");
        assert!(refused.detail().contains("bambu_lan_enabled"));
        // on, but nothing listens on the port: the printer does not answer (and nothing is trusted or sent)
        let on = real(true, Some("ab".repeat(32)));
        let refused = e.start("r1", &on, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_disconnected");
    }

    #[test]
    fn the_models_of_bambu_keep_their_limits_and_the_a1_mini_bed_can_be_raised_by_hand() {
        let limits = |settings: Value| PrinterConfig::from_settings(&settings).unwrap().limits;
        assert_eq!(
            limits(json!({"model": "bambu_a1_mini"})),
            [300.0, 80.0, 0.0]
        );
        assert_eq!(limits(json!({"model": "bambu_a1"})), [300.0, 100.0, 0.0]);
        assert_eq!(limits(json!({"model": "bambu_p1s"})), [300.0, 100.0, 0.0]);
        // the person who owns the printer can set another limit, up to the hard maximum
        assert_eq!(
            limits(json!({"model": "bambu_a1_mini", "bed_max_c": 100}))[1],
            100.0
        );
        assert!(
            PrinterConfig::from_settings(&json!({"model": "bambu_a1_mini", "bed_max_c": 151}))
                .is_err()
        );
    }

    // ---- hostile programs and a printer that does not hear the stop ----

    fn judged(text: &str) -> Result<Scan, Fault> {
        scan_program(text, &PrinterConfig::default())
    }

    #[test]
    fn a_macro_that_says_a_parameter_twice_is_refused_whatever_the_order() {
        for text in [
            "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=0 TARGET=999\n",
            "SET_HEATER_TEMPERATURE HEATER=extruder TARGET=999 target=0\n",
            "SET_HEATER_TEMPERATURE HEATER=extruder HEATER=heater_bed TARGET=60\n",
            "SET_PRESSURE_ADVANCE ADVANCE=0.04 ADVANCE=0.5\n",
        ] {
            let e = judged(text).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text}");
            assert!(e.detail.contains("twice"), "{}", e.detail);
        }
        assert!(judged("SET_HEATER_TEMPERATURE HEATER=extruder TARGET=200\nG1 X10 F600\n").is_ok());
    }

    #[test]
    fn the_commands_that_move_or_change_limits_or_settings_are_refused() {
        for text in [
            "SET_KINEMATIC_POSITION X=0 Y=0 Z=0\n",
            "SET_GCODE_OFFSET Z=-5\n",
            "FORCE_MOVE STEPPER=stepper_x DISTANCE=500 VELOCITY=50\n",
            "SET_STEPPER_ENABLE STEPPER=stepper_x ENABLE=0\n",
            "SAVE_CONFIG\n",
            "RUN_SHELL_COMMAND CMD=anything\n",
            "set_gcode_offset z=1\n",
            "G5 X10 Y10 I1 J1 P1 Q1\n",
            "G6 X10\n",
            "G53 G0 X10\n",
            "G61 X1\n",
            "G38.2 Z-10 F100\n",
            "M92 X1000\n",
            "M203 X99999\n",
            "M206 X-500\n",
            "M211 S0\n",
            "M302 S1\n",
            "M500\n",
            "M502\n",
            "M851 Z-10\n",
            // the first word does not hide the second
            "G91 G5 X10 Y10\n",
            "G1 X10 F600 M211 S0\n",
        ] {
            let e = judged(text).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text}");
        }
        // the card commands are refused wherever they stand in the line
        for text in ["M29 G1 X1\n", "G1 X1 M28 a.gco\n", "M23 a.gco M24\n"] {
            assert_eq!(judged(text).unwrap_err().code, "bad_gcode", "{text}");
        }
    }

    #[test]
    fn the_velocity_limit_of_klipper_is_judged_against_the_feed_of_the_machine() {
        let cfg = PrinterConfig::default();
        let over = scan_program("SET_VELOCITY_LIMIT VELOCITY=100000\n", &cfg).unwrap_err();
        assert_eq!(over.code, "program_over_limit");
        assert_eq!(
            scan_program("SET_VELOCITY_LIMIT VELOCITY=abc\n", &cfg)
                .unwrap_err()
                .code,
            "bad_gcode"
        );
        let ok = scan_program(
            "SET_VELOCITY_LIMIT VELOCITY=100 ACCEL=3000\nG1 X10 F600\n",
            &cfg,
        )
        .unwrap();
        assert!(ok.max_feed_mm_s >= 100.0 - 1e-9);
        // the acceleration alone asks nothing that is limited
        assert!(scan_program("SET_VELOCITY_LIMIT ACCEL=3000\nG1 X10 F600\n", &cfg).is_ok());
    }

    #[test]
    fn a_line_that_imitates_the_boundary_or_a_header_of_a_form_is_no_program() {
        for text in [
            "G28\r\n------eh3dserver7e5c1b0a\r\nG1 X1 F600\r\n",
            "G28\n--boundary\nG1 X1 F600\n",
            "G28\nContent-Disposition: form-data; name=\"root\"\nG1 X1 F600\n",
            "G28\n  content-type: text/plain\nG1 X1 F600\n",
        ] {
            let e = judged(text).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text:?}");
        }
        assert!(judged("; -- a comment\nG28\nG1 X1 F600\n").is_ok());
    }

    /// A printer that takes everything until `deaf` is set, and then answers nothing.
    struct Deaf(
        Arc<std::sync::atomic::AtomicBool>,
        Arc<Mutex<u32>>,
        std::sync::atomic::AtomicBool,
    );

    impl Deaf {
        fn gone(&self) -> DriverResult<()> {
            if self.0.load(std::sync::atomic::Ordering::SeqCst) {
                *self.1.lock().unwrap() += 1;
                Err(DriverError::Disconnected("no answer".into()))
            } else {
                Ok(())
            }
        }
    }

    impl PrinterDriver for Deaf {
        fn state(&self) -> DriverResult<PrinterState> {
            self.gone()?;
            Ok(PrinterState {
                state: if self.2.load(std::sync::atomic::Ordering::SeqCst) {
                    "printing"
                } else {
                    "idle"
                },
                raw: "deaf".into(),
                heaters: vec![],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }
        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            self.gone()?;
            self.2.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn pause(&self) -> DriverResult<()> {
            self.gone()
        }
        fn resume(&self) -> DriverResult<()> {
            self.gone()
        }
        fn cancel(&self) -> DriverResult<()> {
            self.gone()
        }
        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            self.gone()
        }
        fn emergency_stop(&self) -> DriverResult<()> {
            self.gone()
        }
        fn gcode(&self, _: &str) -> DriverResult<()> {
            self.gone()
        }
    }

    fn deaf_engine() -> (
        Printer3dEngine,
        Arc<std::sync::atomic::AtomicBool>,
        Arc<Mutex<u32>>,
    ) {
        let flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let asked = Arc::new(Mutex::new(0u32));
        let (f, a) = (flag.clone(), asked.clone());
        (
            Printer3dEngine::with_factory(Box::new(move |_| {
                Ok(Arc::new(Deaf(
                    f.clone(),
                    a.clone(),
                    std::sync::atomic::AtomicBool::new(false),
                )) as Arc<dyn PrinterDriver>)
            })),
            flag,
            asked,
        )
    }

    /// A printer that refuses every order (a wrong key, a firmware that is down) and says what `seen` holds, or cannot be read.
    struct Rejecting(Arc<Mutex<Option<(&'static str, f64)>>>);

    impl PrinterDriver for Rejecting {
        fn state(&self) -> DriverResult<PrinterState> {
            let (state, target_c) = self
                .0
                .lock()
                .unwrap()
                .ok_or_else(|| DriverError::Refused("forbidden".into()))?;
            Ok(PrinterState {
                state,
                raw: state.into(),
                heaters: vec![Heater {
                    name: "hotend",
                    current_c: 20.0,
                    target_c,
                    power_pct: 0.0,
                }],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }
        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            Ok(())
        }
        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }
        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }
        fn cancel(&self) -> DriverResult<()> {
            Err(DriverError::Refused("forbidden".into()))
        }
        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            Err(DriverError::Refused("forbidden".into()))
        }
        fn emergency_stop(&self) -> DriverResult<()> {
            Ok(())
        }
        fn gcode(&self, _: &str) -> DriverResult<()> {
            Ok(())
        }
    }

    #[test]
    fn a_refused_stop_is_confirmed_only_by_what_the_printer_then_shows() {
        let seen = Arc::new(Mutex::new(Some(("idle", 0.0))));
        let for_driver = seen.clone();
        let e = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(Rejecting(for_driver.clone())) as Arc<dyn PrinterDriver>)
        }));
        let cfg = PrinterConfig::default();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        e.start("p1", &cfg, &p.native_id).unwrap();
        // it cannot be read, it still prints, or it is still heating: the job is not told to be stopped
        for now in [None, Some(("printing", 0.0)), Some(("idle", 210.0))] {
            *seen.lock().unwrap() = now;
            assert!(e.stop("p1", &cfg, &p.native_id).is_err(), "{now:?}");
            assert_eq!(
                e.status("p1", &cfg, &p.native_id).unwrap().state,
                WorkState::Stopping,
                "{now:?}"
            );
            assert!(e.busy("p1"), "{now:?}");
        }
        // nothing is printing and nothing is heating: the refusal had nothing left to stop
        *seen.lock().unwrap() = Some(("idle", 0.0));
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled, "{}", st.message);
        assert!(!e.busy("p1"));
    }

    #[test]
    fn a_stop_the_printer_did_not_hear_leaves_the_job_open_and_is_asked_again() {
        let (e, deaf, _) = deaf_engine();
        let cfg = PrinterConfig::default();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        e.start("p1", &cfg, &p.native_id).unwrap();
        deaf.store(true, std::sync::atomic::Ordering::SeqCst);
        // the stop does not reach the printer: an error, the job is not told to be stopped and the machine stays busy
        assert!(e.stop("p1", &cfg, &p.native_id).is_err());
        assert!(e.busy("p1"));
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Stopping, "{}", st.message);
        assert!(st.state.active() && !st.state.finished());
        // a job that is stopping is neither held nor started again, and another stop is asked again at once
        assert_eq!(
            e.pause("p1", &cfg, &p.native_id).unwrap_err(),
            PluginError::NotInState
        );
        assert!(e.stop("p1", &cfg, &p.native_id).is_err());
        assert_eq!(
            e.status("p1", &cfg, &p.native_id).unwrap().state,
            WorkState::Stopping
        );
        // the printer hears again: the next look asks for the stop again, and now it is stopped
        deaf.store(false, std::sync::atomic::Ordering::SeqCst);
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled, "{}", st.message);
        assert_eq!(st.message, "stopped");
        assert!(!e.busy("p1"));
    }

    /// A printer that does something in the middle of being told to start: `stop` runs the emergency stop of the engine, `late` gives no answer and takes the job a moment later.
    struct MidStart {
        engine: Arc<std::sync::OnceLock<std::sync::Weak<Printer3dEngine>>>,
        stop: bool,
        looks: Mutex<Option<u32>>,
        cooled: Arc<std::sync::atomic::AtomicUsize>,
    }

    impl PrinterDriver for MidStart {
        fn state(&self) -> DriverResult<PrinterState> {
            let mut looks = self.looks.lock().unwrap();
            let printing = match looks.as_mut() {
                Some(0) => true,
                Some(n) => {
                    *n -= 1;
                    false
                }
                None => false,
            };
            Ok(PrinterState {
                state: if printing { "printing" } else { "idle" },
                raw: "mid".into(),
                heaters: vec![],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }
        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            if self.stop {
                let engine = self
                    .engine
                    .get()
                    .and_then(std::sync::Weak::upgrade)
                    .unwrap();
                engine
                    .emergency_stop("p1", &PrinterConfig::default())
                    .unwrap();
                return Ok(());
            }
            *self.looks.lock().unwrap() = Some(2);
            Err(DriverError::Disconnected("no answer in time".into()))
        }
        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }
        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }
        fn cancel(&self) -> DriverResult<()> {
            Ok(())
        }
        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            self.cooled
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
        fn emergency_stop(&self) -> DriverResult<()> {
            Ok(())
        }
        fn gcode(&self, _: &str) -> DriverResult<()> {
            Ok(())
        }
    }

    fn mid_start(stop: bool) -> (Arc<Printer3dEngine>, Arc<std::sync::atomic::AtomicUsize>) {
        let slot = Arc::new(std::sync::OnceLock::new());
        let cooled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let (s, c) = (slot.clone(), cooled.clone());
        let engine = Arc::new(Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(MidStart {
                engine: s.clone(),
                stop,
                looks: Mutex::new(None),
                cooled: c.clone(),
            }) as Arc<dyn PrinterDriver>)
        })));
        let _ = slot.set(Arc::downgrade(&engine));
        (engine, cooled)
    }

    #[test]
    fn an_emergency_stop_while_a_job_starts_cancels_it() {
        let (e, _) = mid_start(true);
        let cfg = PrinterConfig::default();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        let refused = e.start("p1", &cfg, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "printer_latched");
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Cancelled, "{}", st.message);
        assert!(!e.busy("p1"));
    }

    #[test]
    fn a_start_with_no_answer_that_the_printer_takes_late_keeps_its_heaters() {
        let (e, cooled) = mid_start(false);
        let cfg = PrinterConfig::default();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        assert!(e.start("p1", &cfg, &p.native_id).is_err());
        assert_eq!(cooled.load(std::sync::atomic::Ordering::SeqCst), 0);
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert!(st.message.contains("left on"), "{}", st.message);
    }

    /// A printer that counts the lines of G-code it is given, slowly, so that requests at once can meet.
    struct Counting(Arc<std::sync::atomic::AtomicUsize>);

    impl PrinterDriver for Counting {
        fn state(&self) -> DriverResult<PrinterState> {
            Ok(PrinterState {
                state: "idle",
                raw: "idle".into(),
                heaters: vec![],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }
        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            Ok(())
        }
        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }
        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }
        fn cancel(&self) -> DriverResult<()> {
            Ok(())
        }
        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            Ok(())
        }
        fn emergency_stop(&self) -> DriverResult<()> {
            Ok(())
        }
        fn gcode(&self, _: &str) -> DriverResult<()> {
            std::thread::sleep(Duration::from_millis(150));
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }
    }

    #[test]
    fn requests_at_once_start_a_job_only_once() {
        let sent = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let for_driver = sent.clone();
        let e = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(Counting(for_driver.clone())) as Arc<dyn PrinterDriver>)
        }));
        let cfg = PrinterConfig::default();
        let p = e
            .prepare("p1", &cfg, &json!({"kind": "gcode", "text": "G28"}))
            .unwrap();
        let results: Vec<PluginResult<()>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| s.spawn(|| e.start("p1", &cfg, &p.native_id)))
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        assert_eq!(
            sent.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the list of commands went to the printer once"
        );
        for refused in results.iter().filter_map(|r| r.as_ref().err()) {
            assert!(
                matches!(refused, PluginError::Busy | PluginError::NotInState),
                "{refused:?}"
            );
        }
        assert!(!e.busy("p1"), "nothing stays claimed");
    }

    #[test]
    fn a_program_is_judged_again_with_the_limits_of_the_moment_it_starts() {
        let e = engine();
        let cfg = quick();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        // the limit of the hotend is lowered after the program was prepared: the start judges it with the new one
        let lower = PrinterConfig {
            limits: [150.0, cfg.limits[1], cfg.limits[2]],
            ..cfg.clone()
        };
        let refused = e.start("p1", &lower, &p.native_id).unwrap_err();
        assert_eq!(refused.code(), "program_over_limit", "{refused:?}");
        assert!(!e.busy("p1"), "a refused start claims nothing");
        assert_eq!(
            e.status("p1", &cfg, &p.native_id).unwrap().state,
            WorkState::Queued
        );
        // with the limits it was prepared for it starts
        e.start("p1", &cfg, &p.native_id).unwrap();
        // a preheat is judged the same way
        let q = engine();
        let hot = q
            .prepare("p2", &cfg, &json!({"kind": "preheat", "hotend_c": 200.0}))
            .unwrap();
        let refused = q.start("p2", &lower, &hot.native_id).unwrap_err();
        assert_eq!(refused.code(), "temperature_over_limit", "{refused:?}");
        assert!(!q.busy("p2"));
    }

    #[test]
    fn a_job_given_up_for_silence_says_when_the_stop_did_not_reach_the_printer() {
        let (e, deaf, asked) = deaf_engine();
        let cfg = PrinterConfig::default();
        let p = e.prepare("p1", &cfg, &print(PART)).unwrap();
        e.start("p1", &cfg, &p.native_id).unwrap();
        deaf.store(true, std::sync::atomic::Ordering::SeqCst);
        for _ in 0..2 {
            e.status("p1", &cfg, &p.native_id).unwrap();
        }
        let st = e.status("p1", &cfg, &p.native_id).unwrap();
        assert_eq!(st.state, WorkState::Failed);
        assert!(
            st.message.contains("the stop did not reach it"),
            "{}",
            st.message
        );
        assert!(
            *asked.lock().unwrap() > 0,
            "the printer was told to stop once more"
        );
    }

    #[test]
    fn the_emergency_stop_latches_the_machine_when_the_driver_cannot_be_made_or_does_not_answer() {
        let e = Printer3dEngine::with_factory(Box::new(|_| {
            Err(PluginError::Failed(
                "the certificate no longer matches".into(),
            ))
        }));
        let cfg = PrinterConfig::default();
        let out = e.emergency_stop("p1", &cfg).unwrap();
        assert_eq!(
            (out["latched"].clone(), out["printer_reached"].clone()),
            (json!(true), json!(false)),
            "{out}"
        );
        assert!(out["why"].as_str().unwrap().contains("certificate"));
        assert!(e.latched("p1").is_some());
        // and a latch that the printer did not hear says so
        let (e, deaf, _) = deaf_engine();
        let p = e.prepare("p2", &cfg, &print(PART)).unwrap();
        e.start("p2", &cfg, &p.native_id).unwrap();
        deaf.store(true, std::sync::atomic::Ordering::SeqCst);
        let driver = e.driver("p2", &cfg).unwrap();
        e.latch(
            "p2",
            &driver,
            &Fault {
                code: "thermal_runaway",
                detail: "x".into(),
            },
        );
        assert!(e.latched("p2").unwrap().contains("printer_not_reached"));
    }

    #[test]
    fn a_key_with_a_line_break_or_a_space_is_no_api_key() {
        for key in ["abc\r\nX-Evil: 1", "a b", "k\n", "tab\tkey", "ñandú"] {
            let r = PrinterConfig::from_settings(
                &json!({"connection": {"kind": "moonraker", "url": "http://printer:7125", "api_key": key}}),
            );
            assert!(r.is_err(), "{key:?}");
        }
        assert!(PrinterConfig::from_settings(
            &json!({"connection": {"kind": "moonraker", "url": "http://printer:7125", "api_key": "AbC123-_.xyz"}})
        )
        .is_ok());
    }

    /// A printer that says what the test sets, loses the first `deaf` emergency stops and, with a gate, waits before it takes a print.
    struct Double {
        says: Arc<Mutex<(&'static str, f64)>>,
        stops: Arc<std::sync::atomic::AtomicUsize>,
        deaf: usize,
        cancels: Arc<std::sync::atomic::AtomicUsize>,
        gate: Option<(
            std::sync::mpsc::Sender<()>,
            Mutex<std::sync::mpsc::Receiver<()>>,
        )>,
    }

    impl PrinterDriver for Double {
        fn state(&self) -> DriverResult<PrinterState> {
            let (state, progress_pct) = *self.says.lock().unwrap();
            Ok(PrinterState {
                state,
                raw: "double".into(),
                heaters: Vec::new(),
                job: PrinterJob {
                    progress_pct,
                    ..PrinterJob::default()
                },
                t_s: 0.0,
            })
        }

        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            if let Some((told, go)) = &self.gate {
                let _ = told.send(());
                let _ = go.lock().unwrap().recv_timeout(Duration::from_secs(10));
            }
            *self.says.lock().unwrap() = ("printing", 0.0);
            Ok(())
        }

        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }

        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }

        fn cancel(&self) -> DriverResult<()> {
            self.cancels
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        }

        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            Ok(())
        }

        fn emergency_stop(&self) -> DriverResult<()> {
            let before = self.stops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if before < self.deaf {
                return Err(DriverError::Disconnected("the link is cut".into()));
            }
            Ok(())
        }

        fn gcode(&self, _: &str) -> DriverResult<()> {
            Ok(())
        }
    }

    fn with_double(double: Double) -> Printer3dEngine {
        let double = Arc::new(double);
        Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(double.clone() as Arc<dyn PrinterDriver>)
        }))
    }

    fn quiet_double() -> Double {
        Double {
            says: Arc::new(Mutex::new(("idle", 0.0))),
            stops: Arc::default(),
            deaf: 0,
            cancels: Arc::default(),
            gate: None,
        }
    }

    #[test]
    fn an_emergency_stop_that_did_not_reach_the_printer_is_sent_again() {
        let double = Double {
            deaf: 1,
            ..quiet_double()
        };
        let stops = double.stops.clone();
        let e = with_double(double);
        let cfg = quick();
        let p = e.prepare("m1", &cfg, &print(PART)).unwrap();
        e.start("m1", &cfg, &p.native_id).unwrap();
        let told = e.emergency_stop("m1", &cfg).unwrap();
        assert_eq!(told["printer_reached"], false, "{told}");
        let st = e.status("m1", &cfg, &p.native_id).unwrap();
        assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 2);
        assert_eq!(st.state, WorkState::Cancelled, "{}", st.message);
    }

    #[test]
    fn an_emergency_stop_owed_to_a_printer_with_no_job_is_sent_again() {
        let double = Double {
            deaf: 1,
            ..quiet_double()
        };
        let stops = double.stops.clone();
        let e = with_double(double);
        let cfg = quick();
        let told = e.emergency_stop("m1", &cfg).unwrap();
        assert_eq!(told["printer_reached"], false, "{told}");
        e.send_owed_stop("m1", &cfg);
        assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 2);
        // taken once: it is not sent again
        e.send_owed_stop("m1", &cfg);
        assert_eq!(stops.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[test]
    fn a_print_the_printer_left_before_its_end_is_not_told_as_done() {
        for left in ["idle", "offline"] {
            let double = quiet_double();
            let says = double.says.clone();
            let e = with_double(double);
            let cfg = quick();
            let p = e.prepare("m1", &cfg, &print(PART)).unwrap();
            e.start("m1", &cfg, &p.native_id).unwrap();
            *says.lock().unwrap() = ("printing", 30.0);
            let st = e.status("m1", &cfg, &p.native_id).unwrap();
            assert_eq!(st.state, WorkState::Running);
            *says.lock().unwrap() = (left, 0.0);
            let st = e.status("m1", &cfg, &p.native_id).unwrap();
            assert_ne!(st.state, WorkState::Done, "{left}: {}", st.message);
        }
    }

    #[test]
    fn a_job_thrown_away_while_the_printer_takes_it_is_cancelled_on_the_printer() {
        let (told, asked) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel();
        let double = Double {
            gate: Some((told, Mutex::new(wait))),
            ..quiet_double()
        };
        let cancels = double.cancels.clone();
        let e = Arc::new(with_double(double));
        let p = e.prepare("m1", &quick(), &print(PART)).unwrap();
        let starting = {
            let (e, id) = (e.clone(), p.native_id.clone());
            std::thread::spawn(move || e.start("m1", &quick(), &id))
        };
        asked.recv_timeout(Duration::from_secs(10)).unwrap();
        e.discard(&p.native_id);
        go.send(()).unwrap();
        assert!(starting.join().unwrap().is_err());
        assert!(cancels.load(std::sync::atomic::Ordering::SeqCst) >= 1);
    }

    /// A printer that keeps the lines of G-code it is given.
    struct Recording(Arc<Mutex<Vec<String>>>);

    impl PrinterDriver for Recording {
        fn state(&self) -> DriverResult<PrinterState> {
            Ok(PrinterState {
                state: "idle",
                raw: "idle".into(),
                heaters: vec![],
                job: PrinterJob::default(),
                t_s: 0.0,
            })
        }
        fn start_print(&self, _: &str, _: &str) -> DriverResult<()> {
            Ok(())
        }
        fn pause(&self) -> DriverResult<()> {
            Ok(())
        }
        fn resume(&self) -> DriverResult<()> {
            Ok(())
        }
        fn cancel(&self) -> DriverResult<()> {
            Ok(())
        }
        fn set_target(&self, _: &str, _: f64) -> DriverResult<()> {
            Ok(())
        }
        fn emergency_stop(&self) -> DriverResult<()> {
            Ok(())
        }
        fn gcode(&self, line: &str) -> DriverResult<()> {
            self.0.lock().unwrap().push(line.to_string());
            Ok(())
        }
    }

    #[test]
    fn the_list_after_a_print_that_ends_in_relative_distances_sets_the_modes_first() {
        let sent = Arc::new(Mutex::new(Vec::new()));
        let for_driver = sent.clone();
        let e = Printer3dEngine::with_factory(Box::new(move |_| {
            Ok(Arc::new(Recording(for_driver.clone())) as Arc<dyn PrinterDriver>)
        }));
        let cfg = PrinterConfig::default();
        let print = json!({"kind": "print", "text": format!("{PART}\nG91\n")});
        let p = e.prepare("p1", &cfg, &print).unwrap();
        e.start("p1", &cfg, &p.native_id).unwrap();
        e.discard(&p.native_id);
        let list = json!({"kind": "gcode", "text": "G1 X1 F60"});
        let l = e.prepare("p1", &cfg, &list).unwrap();
        e.start("p1", &cfg, &l.native_id).unwrap();
        assert_eq!(*sent.lock().unwrap(), ["G90", "G21", "G1 X1 F60"]);
    }

    #[test]
    fn a_manual_list_that_leaves_the_printer_in_another_mode_is_refused() {
        let (e, _) = scripted(Readings::default());
        let cfg = PrinterConfig::default();
        let ask = |text: &str| e.prepare("p1", &cfg, &json!({"kind": "gcode", "text": text}));
        for left in ["G91\nG1 X10 F600", "G20\nG1 X1 F60", "G91"] {
            assert!(ask(left).is_err(), "{left}");
        }
        assert!(ask("G91\nG1 X10 F600\nG90").is_ok());
    }
}
