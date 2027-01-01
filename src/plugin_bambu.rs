// =============================================================================
// EH3D-SERVER - src/plugin_bambu.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `bambu` plugin: Bambu Lab printers whose state the server reads (`GET /api/v1/work/machines/{id}/state`) and to which it may send a few orders and only those
//! (`POST .../bambu/light`, `fan`, `temperature` and `print`; `src/bambu_command.rs`). A machine has no job of the queue: everything of a job is `405 bambu_read_only`, and
//! the routes of the other plugins are `501 not_supported`. The orders are **off by default**: they need the general switch `bambu_write_enabled`, the switch of the group,
//! the settings `enabled` and `write` of the machine and `"confirm": true` in the request. Only the simulated printer takes them: the link to a real printer only reads.
//!
//! The state comes from a [`MessageSource`] (`src/bambu_source.rs`), which can only hand messages out: a **simulated** print made by a seed, a **capture** read from a folder that
//! the person who runs the server names (`EH3D_BAMBU_CAPTURE_DIR`), or the **real link** to a printer (`src/bambu_net.rs`), which only reads and is off by default (the switch `bambu_lan_enabled`). The messages are
//! applied to a [`BambuState`] (`src/bambu_state.rs`), held to hard limits, and the answer is its normalized document (`eh3d.bambu.state/1`).
//!
//! Three things bound the reading and none of them can be loosened from a client: the switch `bambu_read_enabled` of the security page (off by default), the setting `enabled` of
//! the machine (off by default) and the limits `bambu_read_min_interval_s` and `bambu_read_max_message_kb` of `server.cfg`, which a machine can only make stricter. A read that
//! comes before the interval is over is answered with the state the machine already has (`fresh: false`) and does not touch the source.
//!
//! **Private data.** The address, the serial number and the access code of a printer are read only from the file named by `EH3D_BAMBU_PRINTERS_FILE` (`AccessBook`), never from
//! the settings of a machine, and no answer, log or contract has them: the detail of a machine says only whether the file has an entry for it. Nothing here has read a real
//! printer: the machine says `evidence: simulator`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::auth::Identity;
use crate::bambu_command::{
    CommandSink, Group, HeatLimits, Heater, Order, Refusal, SimulatedSink, HARD_BED_MAX_C,
    HARD_HEAT_MAX_S, HARD_NOZZLE_MAX_C,
};
use crate::bambu_files::{self, FilesError, Target};
use crate::bambu_net::{CertificateStore, Memory, NetTarget, NetworkSource, CERTIFICATES_FILE};
use crate::bambu_source::{
    drain, valid_capture_name, AccessBook, CaptureLimits, CaptureSource, MessageSource,
    SimulatedSource, ENV_CAPTURE_DIR, MAX_PER_READ, MAX_SIM_STEPS,
};
use crate::bambu_state::{BambuState, ReportLimits, STATE_SCHEMA};
use crate::plugins::{
    work_machine_ids, work_machine_settings, MachineInfo, MachinePlugin, MachineRoute, PluginError,
    PluginResult, PluginStatus, Prepared,
};
use crate::simjobs::{flag_in, known_keys};
use crate::state::AppState;
use crate::stop_all::{asked, outcome, Halt};
use crate::sync::Locked;

/// The route with which an administrator makes the server forget the certificate it remembered for a printer.
const FORGET_ROUTE: &str = "bambu/forget-certificate";

/// The route of the list of the files of the printer; `{name}` under it brings one (`src/api_work.rs`).
const FILES_ROUTE: &str = "bambu/files";

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`.
const ROUTES: &[MachineRoute] = &[
    MachineRoute::new("GET", "state", "viewer", "machines:view"),
    MachineRoute::new("GET", FILES_ROUTE, "operator", "machines:view"),
    MachineRoute::new("POST", "bambu/light", "operator", "jobs:start"),
    MachineRoute::new("POST", "bambu/fan", "operator", "jobs:start"),
    MachineRoute::new("POST", "bambu/temperature", "operator", "jobs:start"),
    MachineRoute::new("POST", "bambu/print", "operator", "jobs:cancel"),
    MachineRoute::new("POST", FORGET_ROUTE, "admin", "machines:manage"),
];

/// How often the heaters that wait to be switched off are looked at.
const WATCH_EVERY: Duration = Duration::from_millis(200);
/// How long after a switch off that failed it is tried again.
const RETRY_OFF: Duration = Duration::from_secs(5);

/// How many messages one reading takes from the source.
pub const BATCH: usize = 8;

/// The settings of a machine: key and what it takes. There is no key for an address, a serial number or an access code.
pub const SETTINGS_HELP: &[(&str, &str)] = &[
    ("enabled", "true to let the machine read the state of its printer (false by default; the switch bambu_read_enabled of the security page must be on too)"),
    ("source", "where the messages come from: simulated (the default), capture (a file of the capture folder) or network (the real link, which only reads; it needs the switch bambu_lan_enabled and the private file)"),
    ("capture", "the name of the file of the capture folder that is replayed when the source is capture: letters, figures, _, - and ., up to 64"),
    ("seed", "the seed of the simulated print, 0 to 4294967295 (0 by default)"),
    ("steps", "how many reports the simulated print has after the whole one, 1 to 1000 (20 by default)"),
    ("min_interval_s", "the least seconds between two readings of the source, 1 to 3600 (never less than bambu_read_min_interval_s of the server)"),
    ("max_message_kb", "the largest message that is read, in kilobytes, 1 to 1024 (never more than bambu_read_max_message_kb of the server)"),
    ("write", "true to let the machine send its orders to the printer (false by default; the switches of the security page must be on too)"),
    ("nozzle_max_c", "the hottest the nozzle may be asked, 1 to 300 (never more than bambu_write_nozzle_max_c of the server)"),
    ("bed_max_c", "the hottest the bed may be asked, 1 to 100 (never more than bambu_write_bed_max_c of the server)"),
    ("heat_max_s", "the longest a heater is left on, 1 to 3600 seconds (never more than bambu_write_heat_max_s of the server)"),
];

/// Where the messages of a machine come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    Simulated,
    Capture,
    Network,
}

impl SourceKind {
    pub fn word(self) -> &'static str {
        match self {
            SourceKind::Simulated => "simulated",
            SourceKind::Capture => "capture",
            SourceKind::Network => "network",
        }
    }

    fn parse(word: &str) -> Option<SourceKind> {
        match word {
            "simulated" => Some(SourceKind::Simulated),
            "capture" => Some(SourceKind::Capture),
            "network" => Some(SourceKind::Network),
            _ => None,
        }
    }
}

/// The settings of a machine, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct BambuConfig {
    pub enabled: bool,
    pub source: SourceKind,
    pub capture: Option<String>,
    pub seed: u64,
    pub steps: usize,
    pub min_interval_s: u64,
    pub max_message_kb: u64,
    pub write: bool,
    /// The limits of the machine over the heaters; the hard ceilings when it names none.
    pub heat: HeatLimits,
}

impl Default for BambuConfig {
    fn default() -> Self {
        BambuConfig {
            enabled: false,
            source: SourceKind::Simulated,
            capture: None,
            seed: 0,
            steps: 20,
            min_interval_s: 1,
            max_message_kb: 1024,
            write: false,
            heat: HeatLimits {
                nozzle_max_c: HARD_NOZZLE_MAX_C,
                bed_max_c: HARD_BED_MAX_C,
                heat_max_s: HARD_HEAT_MAX_S,
            },
        }
    }
}

/// A whole number setting in a range, or `None` when the key is not there.
fn whole_in(settings: &Value, key: &str, low: u64, high: u64) -> Result<Option<u64>, String> {
    match settings.get(key) {
        None => Ok(None),
        Some(v) => match v.as_u64() {
            Some(n) if (low..=high).contains(&n) => Ok(Some(n)),
            _ => Err(format!("{key} is a whole number from {low} to {high}")),
        },
    }
}

impl BambuConfig {
    pub fn from_settings(settings: &Value) -> Result<BambuConfig, String> {
        let keys: Vec<&str> = SETTINGS_HELP.iter().map(|(k, _)| *k).collect();
        known_keys(settings, &keys, "a bambu machine")?;
        let mut c = BambuConfig::default();
        if let Some(b) = flag_in(settings, "enabled")? {
            c.enabled = b;
        }
        if let Some(v) = settings.get("source") {
            c.source = v
                .as_str()
                .and_then(SourceKind::parse)
                .ok_or("source is simulated, capture or network")?;
        }
        if let Some(v) = settings.get("capture") {
            let name = v.as_str().filter(|n| valid_capture_name(n)).ok_or(
                "capture is a file name of letters, figures, _, - and . (up to 64, no leading dot)",
            )?;
            c.capture = Some(name.to_string());
        }
        if c.source == SourceKind::Capture && c.capture.is_none() {
            return Err(
                "capture names the file of the capture folder when the source is capture".into(),
            );
        }
        if let Some(n) = whole_in(settings, "seed", 0, u64::from(u32::MAX))? {
            c.seed = n;
        }
        if let Some(n) = whole_in(settings, "steps", 1, MAX_SIM_STEPS as u64)? {
            c.steps = n as usize;
        }
        if let Some(n) = whole_in(settings, "min_interval_s", 1, 3_600)? {
            c.min_interval_s = n;
        }
        if let Some(n) = whole_in(settings, "max_message_kb", 1, 1_024)? {
            c.max_message_kb = n;
        }
        if let Some(b) = flag_in(settings, "write")? {
            c.write = b;
        }
        if let Some(n) = whole_in(settings, "nozzle_max_c", 1, HARD_NOZZLE_MAX_C)? {
            c.heat.nozzle_max_c = n;
        }
        if let Some(n) = whole_in(settings, "bed_max_c", 1, HARD_BED_MAX_C)? {
            c.heat.bed_max_c = n;
        }
        if let Some(n) = whole_in(settings, "heat_max_s", 1, HARD_HEAT_MAX_S)? {
            c.heat.heat_max_s = n;
        }
        Ok(c)
    }
}

/// What a reading is held to: the settings of the machine with the limits of the server over them. The interval can only be longer and the message only smaller than the server
/// says.
#[derive(Debug, Clone, PartialEq)]
pub struct Effective {
    pub source: SourceKind,
    pub capture: Option<String>,
    pub capture_dir: Option<PathBuf>,
    pub seed: u64,
    pub steps: usize,
    pub interval: Duration,
    pub max_message_bytes: usize,
    /// The printer of the real link, when the source is the network and all that it needs is there.
    pub net: Option<NetTarget>,
}

impl Effective {
    /// The settings of a machine with the floor of the interval and the ceiling of the size of a message of the server (`bambu_read_min_interval_s` and
    /// `bambu_read_max_message_kb`).
    pub fn new(
        cfg: &BambuConfig,
        floor_s: u64,
        ceiling_kb: u64,
        capture_dir: Option<PathBuf>,
    ) -> Effective {
        let seconds = cfg.min_interval_s.max(floor_s).max(1);
        let kb = cfg.max_message_kb.min(ceiling_kb).max(1);
        Effective {
            source: cfg.source,
            capture: cfg.capture.clone(),
            capture_dir,
            seed: cfg.seed,
            steps: cfg.steps,
            interval: Duration::from_secs(seconds),
            max_message_bytes: (kb as usize) * 1024,
            net: None,
        }
    }

    /// What makes the source of a reader another one: when it changes the reader starts again from the first message.
    fn signature(&self) -> String {
        format!(
            "{}|{}|{}|{}",
            self.source.word(),
            self.capture.as_deref().unwrap_or(""),
            self.seed,
            self.steps
        )
    }
}

/// The folder of the captures: the one the environment variable names, if it names one.
pub fn capture_dir() -> Option<PathBuf> {
    std::env::var_os(ENV_CAPTURE_DIR)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Opens the source of a machine. Nothing is connected until a message is asked for.
fn open_source(eff: &Effective) -> PluginResult<Box<dyn MessageSource>> {
    match eff.source {
        SourceKind::Simulated => Ok(Box::new(SimulatedSource::print_job(eff.seed, eff.steps))),
        SourceKind::Capture => {
            let dir = eff.capture_dir.as_deref().ok_or_else(|| {
                PluginError::Coded(
                    "bambu_source",
                    "no capture folder is set on this computer".into(),
                )
            })?;
            let name = eff.capture.as_deref().unwrap_or("");
            let source = CaptureSource::from_file(dir, name, &CaptureLimits::default())
                .map_err(|e| PluginError::Coded("bambu_source", e.to_string()))?;
            Ok(Box::new(source))
        }
        SourceKind::Network => match &eff.net {
            Some(target) => Ok(Box::new(NetworkSource::new(target.clone()))),
            None => Err(PluginError::Coded(
                "bambu_source",
                "the private data of the printer of this machine is not there".into(),
            )),
        },
    }
}

/// One machine being read: its state, its source and what the source said so far.
struct Reader {
    signature: String,
    net: Option<NetTarget>,
    evidence: &'static str,
    state: BambuState,
    source: Box<dyn MessageSource>,
    last_pull: Option<Instant>,
    last_report: Option<Instant>,
    pulls: u64,
    messages: u64,
    reports: u64,
    failures: u64,
    rejected_fields: u64,
    last_failures: Vec<Value>,
    source_error: Option<&'static str>,
    ended: bool,
}

impl Reader {
    fn new(signature: String, source: Box<dyn MessageSource>) -> Reader {
        Reader {
            signature,
            net: None,
            evidence: source.evidence(),
            state: BambuState::new(),
            source,
            last_pull: None,
            last_report: None,
            pulls: 0,
            messages: 0,
            reports: 0,
            failures: 0,
            rejected_fields: 0,
            last_failures: Vec::new(),
            source_error: None,
            ended: false,
        }
    }

    /// Takes the next messages of the source into the state.
    fn pull(&mut self, eff: &Effective, now: Instant) {
        let limits = ReportLimits::default().with_message_bytes(eff.max_message_bytes);
        // a real printer keeps talking between two readings: all that waits is taken, so that the state is not old
        let most = if self.source.live() {
            MAX_PER_READ
        } else {
            BATCH.min(MAX_PER_READ)
        };
        let found = drain(self.source.as_mut(), &mut self.state, &limits, most);
        self.pulls += 1;
        self.last_pull = Some(now);
        self.messages += found.messages as u64;
        self.reports += found.reports as u64;
        self.failures += found.failure_count as u64;
        self.rejected_fields += found.rejected_fields as u64;
        self.last_failures = found
            .failures
            .iter()
            .map(|(at, word)| json!({"index": at, "word": word}))
            .collect();
        self.source_error = found.source_error;
        if found.reports > 0 {
            self.last_report = Some(now);
        }
        if found.ended {
            self.ended = true;
        }
    }

    fn health(&self) -> &'static str {
        if self.source_error.is_some() {
            "source_error"
        } else if self.reports == 0 {
            "no_report"
        } else if self.ended {
            "ended"
        } else {
            "ok"
        }
    }

    /// What a client reads: the state with how fresh it is and what the source said.
    fn answer(&self, eff: &Effective, now: Instant, fresh: bool, source: SourceKind) -> Value {
        let elapsed = self
            .last_pull
            .map(|t| now.saturating_duration_since(t))
            .unwrap_or_default();
        let wait = eff.interval.saturating_sub(elapsed);
        let next_read_in_s = wait.as_secs() + u64::from(wait.subsec_nanos() > 0);
        let age_s = self
            .last_report
            .map(|t| now.saturating_duration_since(t).as_secs());
        json!({
            "read_only": true,
            "writes": "none",
            "evidence": self.evidence,
            "source": source.word(),
            "fresh": fresh,
            "health": self.health(),
            "next_read_in_s": next_read_in_s,
            "age_s": age_s,
            "read": {
                "pulls": self.pulls,
                "messages": self.messages,
                "reports": self.reports,
                "failed": self.failures,
                "dropped_fields": self.rejected_fields,
                "last_failures": self.last_failures,
                "source_error": self.source_error,
                "ended": self.ended,
            },
            "state": self.state.to_json(),
        })
    }
}

/// What was last read of a machine.
struct Peek {
    age: Option<Duration>,
    source_error: Option<&'static str>,
    reports: u64,
    failures: u64,
    state: Value,
}

/// The state of a machine (`eh3d.bambu.state/1`) in the words of the status of the list of the printers (`eh3d.printers.status/1`).
fn list_status(state: &Value) -> Value {
    let job = &state["job"];
    json!({
        "state": state["state"],
        "raw": state["raw_state"].as_str().unwrap_or(""),
        "temperatures": state["temperatures"],
        "progress_pct": job["progress_pct"],
        "remaining_s": job["remaining_s"],
        "remaining_estimated": false,
        "layer": job["layer"],
        "layers": job["layers"],
        "job_name": job["name"].as_str().unwrap_or(""),
        "alerts": if state["alerts"].is_array() { state["alerts"].clone() } else { json!([]) },
        "camera": Value::Null,
    })
}

/// The entry of a machine in the list of the printers. It has no address, serial number, access code nor fingerprint: those are never taken from the private file for it.
fn list_entry(
    id: &str,
    name: &str,
    cfg: &BambuConfig,
    off: Option<&'static str>,
    peek: Option<Peek>,
    stale: Duration,
) -> Value {
    let peek = peek.filter(|_| cfg.enabled && off.is_none());
    let health = if !cfg.enabled {
        "disabled"
    } else if off.is_some() {
        "off"
    } else {
        match &peek {
            None => "unknown",
            Some(p) => match p.source_error {
                Some("bambu-link-untrusted" | "bambu-certificate-changed") => "untrusted",
                Some("bambu-link-refused") => "refused",
                Some(_) => "offline",
                None if p.reports == 0 => "unknown",
                None if p.age.is_some_and(|a| a <= stale) => "online",
                None => "stale",
            },
        }
    };
    let said = peek
        .as_ref()
        .filter(|_| matches!(health, "online" | "stale"));
    let status = said.map(|p| list_status(&p.state));
    let capabilities: &[&str] = if status.is_some() {
        &["state", "alerts"]
    } else {
        &[]
    };
    let real = cfg.source == SourceKind::Network;
    json!({
        "id": id, "name": name, "family": "bambu_lan", "link": if real { "lan" } else { "sim" },
        "origin": "machine", "machine": id,
        "address": "", "serial": "", "fingerprint": "", "secret": "",
        "enabled": cfg.enabled,
        "health": health,
        "current": health == "online",
        "status": status,
        "capabilities": capabilities,
        "control": false,
        "age_s": said.and_then(|p| p.age).map(|a| a.as_secs()),
        "polls": {
            "ok": peek.as_ref().map_or(0, |p| p.reports),
            "failed": peek.as_ref().map_or(0, |p| p.failures),
        },
        "last_error": off.or_else(|| peek.as_ref().and_then(|p| p.source_error)).unwrap_or(""),
        "certificate_seen": "",
        "evidence": if real { "unvalidated" } else { "simulator" },
        "simulator_only": !real,
    })
}

/// The readers of the machines, one for each: a printer that is slow to answer holds up its own machine and no other.
#[derive(Default)]
pub struct BambuEngine {
    readers: Mutex<HashMap<String, Arc<Mutex<Reader>>>>,
}

impl BambuEngine {
    /// Reads a machine at the instant `now`: the first time, and each time the interval is over, the next messages of its source are taken into its state; in between, the state
    /// it already has is answered and the source is not touched. Settings that change the source start the reading again.
    pub fn read(&self, machine: &str, eff: &Effective, now: Instant) -> PluginResult<Value> {
        let signature = eff.signature();
        let reader = {
            let mut readers = self.readers.locked();
            // a reader that is busy being read is the one asked for before: it is not waited for here
            let same = readers.get(machine).is_some_and(|r| match r.try_lock() {
                Ok(r) => r.signature == signature && r.net == eff.net,
                Err(_) => true,
            });
            if !same {
                let mut made = Reader::new(signature, open_source(eff)?);
                made.net = eff.net.clone();
                readers.insert(machine.to_string(), Arc::new(Mutex::new(made)));
            }
            readers
                .get(machine)
                .cloned()
                .ok_or(PluginError::UnknownMachine)?
        };
        let mut reader = reader.locked();
        let due = match reader.last_pull {
            None => true,
            Some(t) => now.saturating_duration_since(t) >= eff.interval,
        };
        if due {
            reader.pull(eff, now);
        }
        Ok(reader.answer(eff, now, due, eff.source))
    }

    /// What was last read of a machine, without touching its source. `None` when it was never read, when the settings now name another source, or while it is being read.
    fn peek(&self, machine: &str, eff: &Effective, now: Instant) -> Option<Peek> {
        let reader = self.readers.locked().get(machine).cloned()?;
        let reader = reader.try_lock().ok()?;
        if reader.signature != eff.signature() {
            return None;
        }
        reader.last_pull?;
        Some(Peek {
            age: reader.last_report.map(|t| now.saturating_duration_since(t)),
            source_error: reader.source_error,
            reports: reader.reports,
            failures: reader.failures,
            state: reader.state.to_json(),
        })
    }

    /// Lets go of what is kept for a machine.
    pub fn forget(&self, machine: &str) {
        self.readers.locked().remove(machine);
    }
}

/// The file of the data folder that keeps the heaters that wait to be switched off, so that a restart of the server does not forget one.
pub const HEAT_OFF_FILE: &str = "bambu-heat-off.json";

/// When a heater is switched off: by the clock of this run, and by the clock of the computer for the next one.
#[derive(Debug, Clone, Copy)]
struct Wait {
    at: Instant,
    due_unix: u64,
    seconds: u32,
}

/// One heater that waits, as it is written in [`HEAT_OFF_FILE`].
#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    machine: String,
    heater: String,
    seconds: u32,
    due_unix: u64,
}

/// The orders given to one machine: its simulated printer and the heaters that wait to be switched off.
struct Link {
    sink: Arc<SimulatedSink>,
    off: HashMap<Heater, Wait>,
}

impl Link {
    fn new() -> Link {
        Link {
            sink: SimulatedSink::new(),
            off: HashMap::new(),
        }
    }
}

#[derive(Default)]
struct Links {
    machines: HashMap<String, Link>,
    watching: bool,
    /// Where what waits is written; none until [`Orders::restore`] names it.
    file: Option<PathBuf>,
}

impl Links {
    /// Writes what waits.
    fn keep(&self) -> std::io::Result<()> {
        let Some(file) = &self.file else {
            return Ok(());
        };
        let mut pending: Vec<Pending> = self
            .machines
            .iter()
            .flat_map(|(machine, link)| {
                link.off.iter().map(move |(heater, wait)| Pending {
                    machine: machine.clone(),
                    heater: heater.word().to_string(),
                    seconds: wait.seconds,
                    due_unix: wait.due_unix,
                })
            })
            .collect();
        pending.sort_by(|a, b| (&a.machine, &a.heater).cmp(&(&b.machine, &b.heater)));
        crate::store::write_json(file, &pending)
    }
}

/// Gives the orders to the printers and sets a heater back to 0 when its time is over. What waits is written in the data folder before the heater is turned on.
#[derive(Default)]
pub struct Orders {
    links: Mutex<Links>,
    sequence: AtomicU64,
}

impl Orders {
    fn next(&self) -> u64 {
        self.sequence.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Reads what was waiting when the server stopped and keeps writing it there. A heater keeps the time it had left, never more than the order gave it (a clock that went
    /// back does not make it longer); one whose time passed is due at once.
    pub fn restore(&self, file: PathBuf, now: Instant, unix_now: u64) -> std::io::Result<()> {
        let pending: Vec<Pending> = crate::store::read_json(&file)?.unwrap_or_default();
        let mut links = self.links.locked();
        links.file = Some(file);
        for p in pending {
            let heater = match p.heater.as_str() {
                "nozzle" => Heater::Nozzle,
                "bed" => Heater::Bed,
                _ => continue,
            };
            let left = p
                .due_unix
                .saturating_sub(unix_now)
                .min(u64::from(p.seconds))
                .min(HARD_HEAT_MAX_S);
            links
                .machines
                .entry(p.machine)
                .or_insert_with(Link::new)
                .off
                .insert(
                    heater,
                    Wait {
                        at: now + Duration::from_secs(left),
                        due_unix: p.due_unix,
                        seconds: p.seconds,
                    },
                );
        }
        Ok(())
    }

    /// Gives one order to the machine at the instant `now`. A heater that is turned on is written down to be switched off **before** the message is given, and stays so even
    /// when the message failed, since part of it may have arrived. When it cannot be written down, nothing is given.
    pub fn give(&self, machine: &str, order: Order, now: Instant) -> Result<Value, Value> {
        let message = order.message(self.next());
        // the wait the heater had before, to be kept when it is shorter and the new order fails
        let mut earlier = None;
        let mut links = self.links.locked();
        links
            .machines
            .entry(machine.to_string())
            .or_insert_with(Link::new);
        if let Order::Temperature {
            heater,
            target_c,
            seconds,
        } = order
        {
            if target_c > 0 {
                let wait = Wait {
                    at: now + Duration::from_secs(u64::from(seconds)),
                    due_unix: crate::jobs::now().saturating_add(u64::from(seconds)),
                    seconds,
                };
                let before = links
                    .machines
                    .get_mut(machine)
                    .and_then(|l| l.off.insert(heater, wait));
                earlier = before
                    .filter(|old| old.at < wait.at)
                    .map(|old| (heater, old));
                if links.keep().is_err() {
                    if let Some(link) = links.machines.get_mut(machine) {
                        match before {
                            Some(old) => link.off.insert(heater, old),
                            None => link.off.remove(&heater),
                        };
                    }
                    return Err(message);
                }
            }
        }
        let Some(link) = links.machines.get_mut(machine) else {
            return Err(message);
        };
        let sent = link.sink.send(&message);
        // the heater may still be on with the earlier order: a failed one never makes it wait longer to be switched off
        if let (Err(_), Some((heater, old))) = (&sent, earlier) {
            link.off.insert(heater, old);
            // an older file only switches the heater off once more, or later than asked: the memory has the earlier time
            let _ = links.keep();
            return Err(message);
        }
        if let Order::Temperature {
            heater,
            target_c: 0,
            ..
        } = order
        {
            if sent.is_ok() && link.off.remove(&heater).is_some() {
                // a heater that stays written down is only switched off once more
                let _ = links.keep();
            }
        }
        match sent {
            Ok(()) => Ok(message),
            Err(_) => Err(message),
        }
    }

    /// Switches off every heater whose time is over: the machine, the heater and whether the message was given. One that failed is tried again later.
    pub fn expire(&self, now: Instant) -> Vec<(String, Heater, bool)> {
        let mut done = Vec::new();
        let mut links = self.links.locked();
        for (machine, link) in links.machines.iter_mut() {
            let due: Vec<(Heater, Wait)> = link
                .off
                .iter()
                .filter(|(_, wait)| wait.at <= now)
                .map(|(heater, wait)| (*heater, *wait))
                .collect();
            for (heater, wait) in due {
                let off = Order::Temperature {
                    heater,
                    target_c: 0,
                    seconds: 0,
                };
                let sent = link.sink.send(&off.message(self.next())).is_ok();
                if sent {
                    link.off.remove(&heater);
                } else {
                    link.off.insert(
                        heater,
                        Wait {
                            at: now + RETRY_OFF,
                            ..wait
                        },
                    );
                }
                done.push((machine.clone(), heater, sent));
            }
        }
        if done.iter().any(|(_, _, sent)| *sent) {
            let _ = links.keep();
        }
        done
    }

    /// Starts the thread that switches the heaters off, when one waits and none runs. It ends when nothing waits or the server is gone.
    fn watch(self: &Arc<Self>, st: Weak<AppState>) {
        {
            let mut links = self.links.locked();
            if links.watching || links.machines.values().all(|l| l.off.is_empty()) {
                return;
            }
            links.watching = true;
        }
        let orders = Arc::clone(self);
        std::thread::spawn(move || loop {
            std::thread::sleep(WATCH_EVERY);
            let Some(st) = st.upgrade() else {
                orders.links.locked().watching = false;
                return;
            };
            for (machine, heater, sent) in orders.expire(Instant::now()) {
                st.audit.event(
                    "bambu_heat_off",
                    &[
                        ("machine", &machine),
                        ("heater", heater.word()),
                        ("result", if sent { "sent" } else { "failed" }),
                    ],
                );
            }
            let mut links = orders.links.locked();
            if links.machines.values().all(|l| l.off.is_empty()) {
                links.watching = false;
                return;
            }
        });
    }

    /// What a client reads of the orders of a machine: how many are kept by the simulated printer, the last one and the heaters that wait.
    pub fn view(&self, machine: &str, now: Instant) -> Value {
        let links = self.links.locked();
        let Some(link) = links.machines.get(machine) else {
            return json!({"messages": 0, "last_message": null, "heat_off_pending": []});
        };
        let sent = link.sink.sent();
        let pending: Vec<Value> = [Heater::Nozzle, Heater::Bed]
            .iter()
            .filter_map(|heater| {
                link.off.get(heater).map(|wait| {
                    json!({"heater": heater.word(), "in_s": wait.at.saturating_duration_since(now).as_secs()})
                })
            })
            .collect();
        json!({"messages": sent.len(), "last_message": sent.last(), "heat_off_pending": pending})
    }
}

/// The Bambu Lab printers of the server.
#[derive(Default)]
pub struct BambuPlugin {
    engine: BambuEngine,
    orders: Arc<Orders>,
    certificates: Arc<CertificateStore>,
    /// Set while a list or a file of a printer is being brought: one at a time in the whole server.
    files_busy: AtomicBool,
}

/// Holds [`BambuPlugin::files_busy`] and frees it however the transfer ends.
struct FilesTurn<'a>(&'a AtomicBool);

impl<'a> FilesTurn<'a> {
    fn take(busy: &'a AtomicBool) -> PluginResult<Self> {
        if busy.swap(true, Ordering::SeqCst) {
            return Err(PluginError::Coded(
                "bambu_files_busy",
                "another list or file of a printer is being brought now".into(),
            ));
        }
        Ok(Self(busy))
    }
}

impl Drop for FilesTurn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl BambuPlugin {
    fn config(st: &Arc<AppState>, machine: &str) -> PluginResult<BambuConfig> {
        let settings =
            work_machine_settings(st, machine, "bambu").ok_or(PluginError::UnknownMachine)?;
        BambuConfig::from_settings(&settings).map_err(PluginError::Bad)
    }

    fn effective(st: &Arc<AppState>, cfg: &BambuConfig) -> Effective {
        Effective::new(
            cfg,
            st.cfg
                .bambu_read_min_interval_s
                .max(crate::config::BAMBU_READ_FLOOR_S),
            st.cfg.bambu_read_max_message_kb,
            capture_dir(),
        )
    }

    /// The groups of orders that the switches and the machine let through now. Only the simulated printer takes orders.
    fn open_groups(st: &Arc<AppState>, cfg: &BambuConfig) -> Vec<&'static str> {
        let hot = st.policy.get();
        if !hot.bambu_write_enabled
            || !cfg.enabled
            || !cfg.write
            || cfg.source != SourceKind::Simulated
        {
            return Vec::new();
        }
        [
            ("light_fan", hot.bambu_write_light_fan_enabled),
            ("temperature", hot.bambu_write_temperature_enabled),
            ("print_control", hot.bambu_write_print_enabled),
        ]
        .into_iter()
        .filter_map(|(word, on)| on.then_some(word))
        .collect()
    }

    /// Forgets the certificate remembered for the printer of a machine, so that the next one it shows is remembered instead.
    fn forget_certificate(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        body: &Value,
        by: &str,
    ) -> PluginResult<Value> {
        Self::config(st, machine)?;
        if body.get("confirm") != Some(&Value::Bool(true)) {
            return Err(PluginError::Coded(
                "bambu_confirm_required",
                "say \"confirm\": true to forget the certificate of the printer".into(),
            ));
        }
        let forgotten = self.certificates.forget(machine).map_err(|_| {
            PluginError::Failed(
                "the data folder cannot be written: the certificate is still remembered".into(),
            )
        })?;
        // the line that is open, if any, is let go of
        self.engine.forget(machine);
        st.audit.event(
            "bambu_certificate_forgotten",
            &[
                ("machine", machine),
                ("by", by),
                ("result", if forgotten { "forgotten" } else { "none" }),
            ],
        );
        Ok(json!({"machine": machine, "forgotten": forgotten}))
    }

    /// What the real link needs for this machine: the switch of the LAN link and the entry of the private file, which says what to do with the certificate.
    fn net_target(&self, st: &Arc<AppState>, machine: &str) -> PluginResult<NetTarget> {
        if !st.policy.get().bambu_lan_enabled {
            return Err(PluginError::Coded(
                "bambu_lan_off",
                "the LAN link to a real printer is off on this server (the switch bambu_lan_enabled of the security page)".into(),
            ));
        }
        let missing = |why: &str| PluginError::Coded("bambu_source", why.to_string());
        let book = AccessBook::from_env()
            .map_err(|e| PluginError::Coded("bambu_source", e.word().to_string()))?;
        let access = book.get(machine).ok_or_else(|| {
            missing("the private file of the printers has no entry for this machine")
        })?;
        let memory = st.policy.get().bambu_remember_certificate.then(|| Memory {
            store: self.certificates.clone(),
            machine: machine.to_string(),
        });
        if memory.is_none() && !access.unchecked_certificate() && access.fingerprint().is_none() {
            return Err(missing(
                "the entry of this machine pins no certificate: give its fingerprint, say \"certificate\": \"unchecked\", or turn on the switch bambu_remember_certificate",
            ));
        }
        Ok(NetTarget {
            access: access.clone(),
            port: st.cfg.bambu_lan_port,
            timeout: Duration::from_secs(st.cfg.bambu_lan_timeout_s),
            memory,
        })
    }

    /// What reading the files of the printer of a machine needs, and whether its certificate is the remembered one. Every switch has to say yes, and the certificate has to
    /// be known: there is no first use and no unchecked certificate here.
    fn files_target(&self, st: &Arc<AppState>, machine: &str) -> PluginResult<(Target, bool)> {
        let cfg = Self::config(st, machine)?;
        let hot = st.policy.get();
        if !hot.bambu_allow_files_read
            || !hot.bambu_read_enabled
            || !cfg.enabled
            || cfg.source != SourceKind::Network
        {
            return Err(PluginError::Coded(
                "bambu_files_off",
                "the files of this printer are not read: it needs the switches bambu_allow_files_read and bambu_read_enabled and a machine that is enabled with the source network".into(),
            ));
        }
        if !hot.bambu_lan_enabled {
            return Err(PluginError::Coded(
                "bambu_lan_off",
                "the LAN link to a real printer is off on this server (the switch bambu_lan_enabled of the security page)".into(),
            ));
        }
        let book = AccessBook::from_env()
            .map_err(|e| PluginError::Coded("bambu_source", e.word().to_string()))?;
        let access = book.get(machine).ok_or_else(|| {
            PluginError::Coded(
                "bambu_source",
                "the private file of the printers has no entry for this machine".into(),
            )
        })?;
        let (fingerprint, remembered) = match access.fingerprint() {
            Some(pin) => (Some(pin.to_string()), false),
            None if hot.bambu_remember_certificate => (self.certificates.get(machine), true),
            None => (None, false),
        };
        let fingerprint = fingerprint.ok_or_else(|| {
            PluginError::Coded(
                "bambu_source",
                "the files are read only with a known certificate: give its fingerprint in the entry of this machine, or turn on the switch bambu_remember_certificate and read the state of the printer first".into(),
            )
        })?;
        Ok((
            Target {
                host: access.host().to_string(),
                port: st.cfg.bambu_files_port,
                access_code: access.access_code().to_string(),
                fingerprint,
                step: Duration::from_secs(st.cfg.bambu_lan_timeout_s),
                total: Duration::from_secs(st.cfg.bambu_files_timeout_s),
            },
            remembered,
        ))
    }

    /// The list of the files, or one of them: the gate, the turn, the transfer and the line of the audit, done or refused.
    fn files<T>(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        by: &str,
        what: &str,
        transfer: impl FnOnce(&Target) -> Result<T, FilesError>,
    ) -> PluginResult<T> {
        let done = self
            .files_target(st, machine)
            .and_then(|(target, remembered)| {
                let _turn = FilesTurn::take(&self.files_busy)?;
                transfer(&target).map_err(|e| files_refusal(e, remembered))
            });
        let result = match &done {
            Ok(_) => "done",
            Err(e) => e.code(),
        };
        st.audit.event(
            "bambu_files",
            &[
                ("machine", machine),
                ("by", by),
                ("what", what),
                ("result", result),
            ],
        );
        done
    }

    /// The limits in force over the heaters of a machine: nothing a machine says raises one of the server.
    fn heat_limits(st: &Arc<AppState>, cfg: &BambuConfig) -> HeatLimits {
        cfg.heat.stricter(HeatLimits {
            nozzle_max_c: st.cfg.bambu_write_nozzle_max_c,
            bed_max_c: st.cfg.bambu_write_bed_max_c,
            heat_max_s: st.cfg.bambu_write_heat_max_s,
        })
    }

    /// Checks one order and gives it: the switches, the machine, the body and the source, in that order.
    fn check_order(
        st: &Arc<AppState>,
        cfg: &BambuConfig,
        route: &str,
        body: &Value,
    ) -> PluginResult<Order> {
        let off = |why: &str| Err(PluginError::Coded("bambu_write_off", why.to_string()));
        let hot = st.policy.get();
        let group = match route {
            "bambu/light" | "bambu/fan" => Group::LightFan,
            "bambu/temperature" => Group::Temperature,
            "bambu/print" => Group::PrintControl,
            _ => {
                return Err(PluginError::NotSupported(
                    "the machine has no such operation",
                ))
            }
        };
        if !hot.bambu_write_enabled {
            return off("the orders to Bambu printers are off on this server (the switch bambu_write_enabled of the security page)");
        }
        let (on, switch) = match group {
            Group::LightFan => (
                hot.bambu_write_light_fan_enabled,
                "bambu_write_light_fan_enabled",
            ),
            Group::Temperature => (
                hot.bambu_write_temperature_enabled,
                "bambu_write_temperature_enabled",
            ),
            Group::PrintControl => (hot.bambu_write_print_enabled, "bambu_write_print_enabled"),
        };
        if !on {
            return off(&format!("the switch {switch} of the security page is off"));
        }
        if !cfg.enabled || !cfg.write {
            return off(
                "the machine takes no order (its settings enabled and write must both be true)",
            );
        }
        let order = match route {
            "bambu/light" => Order::light(body),
            "bambu/fan" => Order::fan(body),
            "bambu/temperature" => Order::temperature(body, Self::heat_limits(st, cfg)),
            _ => Order::print_control(body),
        }
        .map_err(|refusal| match refusal {
            Refusal::Bad(why) => PluginError::Bad(why),
            Refusal::NotConfirmed => PluginError::Coded(
                "bambu_confirm_required",
                "say \"confirm\": true to send the order".into(),
            ),
            Refusal::OverTemperature(why) => PluginError::Coded("temperature_over_limit", why),
            Refusal::HeatTooLong(why) => PluginError::Coded("bambu_heat_too_long", why),
        })?;
        match cfg.source {
            SourceKind::Simulated => Ok(order),
            SourceKind::Capture => Err(PluginError::Coded(
                "bambu_write_no_link",
                "a capture is only read: there is no printer to give an order to".into(),
            )),
            SourceKind::Network => Err(PluginError::Coded(
                "bambu_network_pending",
                "orders to a real printer are not built: the link only reads and nothing is sent"
                    .into(),
            )),
        }
    }

    /// Does one order and writes it in the audit, given or refused.
    fn order(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        route: &str,
        body: &Value,
        by: &str,
    ) -> PluginResult<Value> {
        let cfg = Self::config(st, machine)?;
        let audit = |what: &str, result: &str| {
            st.audit.event(
                "bambu_order",
                &[
                    ("machine", machine),
                    ("by", by),
                    ("route", route),
                    ("order", what),
                    ("result", result),
                ],
            );
        };
        let order = match Self::check_order(st, &cfg, route, body) {
            Ok(order) => order,
            Err(e) => {
                audit("", e.code());
                return Err(e);
            }
        };
        let given = self.orders.give(machine, order, Instant::now());
        self.orders.watch(Arc::downgrade(st));
        match given {
            Ok(message) => {
                audit(&order.describe(), "sent");
                Ok(json!({
                    "machine": machine,
                    "sent": true,
                    "evidence": "simulator",
                    "message": message,
                    "orders": self.orders.view(machine, Instant::now()),
                }))
            }
            Err(_) => {
                audit(&order.describe(), "bambu_write_failed");
                Err(PluginError::Coded(
                    "bambu_write_failed",
                    "the order could not be given to the printer".into(),
                ))
            }
        }
    }
}

/// The refusal of the API for a transfer that did not happen; `remembered` says where the certificate that was not shown came from.
fn files_refusal(e: FilesError, remembered: bool) -> PluginError {
    match e {
        FilesError::BadName => PluginError::Bad(
            "not a plain name of a .3mf file (no folder, at most 128 bytes)".into(),
        ),
        FilesError::NotFound => PluginError::Coded(
            "bambu_file_not_found",
            "the printer has no file of that name".into(),
        ),
        FilesError::TooLarge => PluginError::Coded(
            "bambu_file_too_large",
            "it is larger than the server brings (bambu_files_max_mb)".into(),
        ),
        FilesError::Untrusted if remembered => PluginError::Coded(
            "bambu_certificate_changed",
            "the printer shows another certificate than the one that was remembered, so nothing was sent to it".into(),
        ),
        FilesError::Untrusted => PluginError::Coded(
            "bambu_source",
            "the printer shows another certificate than the one of its entry, so nothing was sent to it".into(),
        ),
        other => PluginError::Coded("bambu_files_failed", other.word().to_string()),
    }
}

fn read_only() -> PluginError {
    PluginError::Coded(
        "bambu_read_only",
        "a machine of the plugin bambu takes no job: it starts, resumes and uploads nothing".into(),
    )
}

impl MachinePlugin for BambuPlugin {
    fn kind(&self) -> &'static str {
        "bambu"
    }

    fn stops_at_shutdown(&self) -> bool {
        false
    }

    fn title(&self) -> &'static str {
        "Bambu Lab printers: the state of a printer (heaters, job, layers, fans, lights, AMS, alerts) from a simulated print or a capture, and a few orders that are off by default (light, fan, temperatures, hold, stop)"
    }

    fn capabilities(&self) -> Value {
        let mut settings = Map::new();
        for (key, help) in SETTINGS_HELP {
            settings.insert((*key).to_string(), json!(help));
        }
        json!({
            "requests": [],
            "writes": "limited",
            "writes_default": "off",
            "read_only": false,
            "orders": ["light", "fan", "temperature", "pause", "stop"],
            "routes": ROUTES
                .iter()
                .map(|r| json!({"method": r.method, "path": r.path, "role": r.role, "scope": r.scope}))
                .collect::<Vec<_>>(),
            "pause": "none",
            "confirm": false,
            "stop": false,
            "progress": "none",
            "settings": settings,
            "sources": ["simulated", "capture", "network"],
            "network": "read_only",
            "state_schema": STATE_SCHEMA,
            "limits": {"messages_per_read": BATCH, "max_simulated_steps": MAX_SIM_STEPS},
            "evidence": "simulator",
        })
    }

    fn manages_machines(&self) -> bool {
        true
    }

    fn restore(&self, st: &Arc<AppState>) -> std::io::Result<()> {
        self.certificates
            .restore(st.cfg.data_dir.join(CERTIFICATES_FILE))?;
        self.orders.restore(
            st.cfg.data_dir.join(HEAT_OFF_FILE),
            Instant::now(),
            crate::jobs::now(),
        )?;
        self.orders.watch(Arc::downgrade(st));
        Ok(())
    }

    fn check_settings(&self, settings: &Value) -> PluginResult<()> {
        BambuConfig::from_settings(settings)
            .map(|_| ())
            .map_err(PluginError::Bad)
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        work_machine_ids(st, "bambu")
            .into_iter()
            .map(|(id, name)| MachineInfo {
                id,
                name,
                state: "idle",
            })
            .collect()
    }

    fn simulated(&self, st: &Arc<AppState>, machine: &str) -> bool {
        Self::config(st, machine).is_ok_and(|cfg| cfg.source != SourceKind::Network)
    }

    fn detail(&self, st: &Arc<AppState>, machine: &str) -> Value {
        let Ok(cfg) = Self::config(st, machine) else {
            return Value::Null;
        };
        let eff = Self::effective(st, &cfg);
        // only whether the private file has an entry for the machine: nothing of what is in it
        let configured = AccessBook::from_env().is_ok_and(|book| book.has(machine));
        let mut access = json!({"configured": configured});
        // said only when there is one to forget; the certificate itself is never shown
        if self.certificates.get(machine).is_some() {
            access["certificate_remembered"] = json!(true);
        }
        let open = Self::open_groups(st, &cfg);
        let limits = Self::heat_limits(st, &cfg);
        json!({
            "read_only": open.is_empty(),
            "writes": if open.is_empty() { "none" } else { "limited" },
            "write": cfg.write,
            "open_groups": open,
            "limits": {
                "nozzle_max_c": limits.nozzle_max_c,
                "bed_max_c": limits.bed_max_c,
                "heat_max_s": limits.heat_max_s,
            },
            "orders": self.orders.view(machine, Instant::now()),
            "enabled": cfg.enabled,
            "reader_on": st.policy.get().bambu_read_enabled,
            "source": cfg.source.word(),
            "network": if st.policy.get().bambu_lan_enabled { "read_only" } else { "off" },
            "min_interval_s": eff.interval.as_secs(),
            "max_message_kb": eff.max_message_bytes / 1024,
            "access": access,
        })
    }

    fn printer_entries(&self, st: &Arc<AppState>, now: Instant, stale: Duration) -> Vec<Value> {
        let policy = st.policy.get();
        work_machine_ids(st, "bambu")
            .into_iter()
            .map(|(id, name)| {
                let cfg = Self::config(st, &id).unwrap_or_default();
                let off = if !policy.bambu_read_enabled {
                    Some("bambu_off")
                } else if cfg.source == SourceKind::Network && !policy.bambu_lan_enabled {
                    Some("bambu_lan_off")
                } else {
                    None
                };
                let peek = self.engine.peek(&id, &Self::effective(st, &cfg), now);
                list_entry(&id, &name, &cfg, off, peek, stale)
            })
            .collect()
    }

    fn routes(&self) -> &'static [MachineRoute] {
        ROUTES
    }

    fn operation(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        route: &str,
        body: &Value,
        by: &str,
    ) -> PluginResult<Value> {
        if route == FORGET_ROUTE {
            return self.forget_certificate(st, machine, body, by);
        }
        if route == FILES_ROUTE {
            let listing = self.files(st, machine, by, "list", bambu_files::list)?;
            let files: Vec<Value> = listing
                .files
                .iter()
                .map(|f| json!({"name": f.name, "bytes": f.bytes}))
                .collect();
            return Ok(json!({
                "machine": machine,
                "files": files,
                "skipped": listing.skipped,
                "max_bytes": st.cfg.bambu_files_max_mb * 1024 * 1024,
            }));
        }
        if route != "state" {
            return self.order(st, machine, route, body, by);
        }
        let cfg = Self::config(st, machine)?;
        // a line to a printer is let go of as soon as a switch says no
        if !st.policy.get().bambu_read_enabled || !cfg.enabled {
            self.engine.forget(machine);
        }
        if !st.policy.get().bambu_read_enabled {
            return Err(PluginError::Coded(
                "bambu_off",
                "the reading of Bambu printers is off on this server (the switch bambu_read_enabled of the security page)".into(),
            ));
        }
        if !cfg.enabled {
            return Err(PluginError::Coded(
                "bambu_off",
                "the machine is not enabled to read (its setting enabled is false)".into(),
            ));
        }
        let mut eff = Self::effective(st, &cfg);
        if cfg.source == SourceKind::Network {
            eff.net = Some(self.net_target(st, machine).inspect_err(|_| {
                self.engine.forget(machine);
            })?);
        }
        let mut answer = self.engine.read(machine, &eff, Instant::now())?;
        // a printer that shows another certificate than the remembered one is not a state to show: it is said as a refusal of its own
        if certificate_changed(&answer) {
            return Err(PluginError::Coded(
                "bambu_certificate_changed",
                "the printer shows another certificate than the one that was remembered, so nothing was sent to it; if it was changed or reset on purpose, an administrator forgets the old one".into(),
            ));
        }
        answer["machine"] = json!(machine);
        if !Self::open_groups(st, &cfg).is_empty() {
            answer["read_only"] = json!(false);
            answer["writes"] = json!("limited");
        }
        Ok(answer)
    }

    fn machine_file(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        name: &str,
        by: &str,
    ) -> PluginResult<Vec<u8>> {
        let max = st.cfg.bambu_files_max_mb * 1024 * 1024;
        self.files(st, machine, by, "read", |target| {
            bambu_files::read(target, name, max)
        })
    }

    fn prepare(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _request: &Value,
        _by: &str,
    ) -> PluginResult<Prepared> {
        Err(read_only())
    }

    fn start(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        Err(read_only())
    }

    fn pause(&self, _st: &Arc<AppState>, _machine: &str, _native_id: &str) -> PluginResult<()> {
        Err(read_only())
    }

    fn resume(&self, _st: &Arc<AppState>, _machine: &str, _native_id: &str) -> PluginResult<()> {
        Err(read_only())
    }

    fn stop(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        Err(read_only())
    }

    fn status(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _native_id: &str,
    ) -> PluginResult<PluginStatus> {
        Err(read_only())
    }

    fn discard(&self, _st: &Arc<AppState>, machine: &str, _native_id: &str, _by: &str) {
        self.engine.forget(machine);
    }

    /// The stop of a print is an order like any other: it goes only when the switches allow it, and only to the simulated printer (the link to a real one only reads).
    fn halt(&self, st: &Arc<AppState>, machine: &str, who: &Identity) -> Halt {
        let order = json!({"action": "stop", "confirm": true});
        let print = self.order(st, machine, "bambu/print", &order, &who.name);
        // a heater set by an order of this server stays on with no print to stop: both are told to go off, whatever became of the print
        let mut off = 0;
        let mut unsaid = Vec::new();
        for heater in ["nozzle", "bed"] {
            let order = json!({"heater": heater, "target_c": 0, "confirm": true});
            match self.order(st, machine, "bambu/temperature", &order, &who.name) {
                Ok(_) => off += 1,
                Err(e) => unsaid.push(e.detail().to_string()),
            }
        }
        unsaid.dedup();
        let heaters = if off == 2 {
            "the heaters were told to go off".to_string()
        } else {
            format!("the heaters were not told to go off: {}", unsaid.join("; "))
        };
        match print {
            Ok(_) if off == 2 => Halt::new(asked::STOP_JOB, outcome::ASKED),
            Ok(_) => Halt::new(asked::STOP_JOB, outcome::ASKED).saying(heaters),
            Err(e) if e.code() == "bambu_write_failed" => {
                Halt::new(asked::STOP_JOB, outcome::NOT_REACHED)
                    .saying(format!("{}; {heaters}", e.detail()))
            }
            Err(e) => {
                let sent = if off > 0 {
                    asked::STOP_JOB
                } else {
                    asked::NONE
                };
                Halt::new(sent, outcome::REFUSED).saying(format!("{}; {heaters}", e.detail()))
            }
        }
    }

    fn unanswered(&self, _st: &Arc<AppState>, _machine: &str, job: Option<String>) -> Halt {
        Halt::new(asked::STOP_JOB, outcome::NO_ANSWER).of_job(job)
    }
}

/// Whether the answer of a read says that the printer showed another certificate than the remembered one.
/// The word lives in the `read` block of the answer, not at its top.
fn certificate_changed(answer: &Value) -> bool {
    answer["read"]["source_error"] == "bambu-certificate-changed"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_changed_certificate_is_found_where_the_read_block_keeps_it() {
        let changed = json!({"read": {"source_error": "bambu-certificate-changed"}});
        assert!(certificate_changed(&changed));
        // the word at the top of the answer is not where it is kept
        let top = json!({"source_error": "bambu-certificate-changed", "read": {}});
        assert!(!certificate_changed(&top));
        let other = json!({"read": {"source_error": "bambu-link-untrusted"}});
        assert!(!certificate_changed(&other));
        let none = json!({"read": {"source_error": null}});
        assert!(!certificate_changed(&none));
        assert!(!certificate_changed(&json!({})));
    }

    #[test]
    fn a_heater_is_switched_off_when_its_time_is_over_and_a_new_order_moves_the_time() {
        let orders = Orders::default();
        let t0 = Instant::now();
        let bed = |target_c, seconds| Order::Temperature {
            heater: Heater::Bed,
            target_c,
            seconds,
        };
        orders.give("m", bed(60, 10), t0).unwrap();
        assert!(orders.expire(t0 + Duration::from_secs(9)).is_empty());
        orders
            .give("m", bed(50, 10), t0 + Duration::from_secs(8))
            .unwrap();
        assert!(orders.expire(t0 + Duration::from_secs(17)).is_empty());
        assert_eq!(
            orders.expire(t0 + Duration::from_secs(18)),
            vec![("m".to_string(), Heater::Bed, true)]
        );
        let view = orders.view("m", t0);
        assert_eq!(view["last_message"]["print"]["param"], "M140 S0\n");
        assert_eq!(view["heat_off_pending"], json!([]));
        // a target of 0 takes the wait away
        orders.give("m", bed(60, 10), t0).unwrap();
        orders.give("m", bed(0, 0), t0).unwrap();
        assert!(orders.expire(t0 + Duration::from_secs(100)).is_empty());
    }

    #[test]
    fn a_switch_off_that_fails_is_tried_again() {
        let orders = Orders::default();
        let t0 = Instant::now();
        let order = Order::Temperature {
            heater: Heater::Nozzle,
            target_c: 200,
            seconds: 1,
        };
        orders.give("m", order, t0).unwrap();
        orders.links.locked().machines["m"].sink.break_link();
        let later = t0 + Duration::from_secs(1);
        assert_eq!(
            orders.expire(later),
            vec![("m".to_string(), Heater::Nozzle, false)]
        );
        assert!(orders.expire(later).is_empty());
        assert_eq!(orders.expire(later + RETRY_OFF).len(), 1);
    }

    #[test]
    fn an_order_that_fails_keeps_the_earlier_switch_off_and_never_a_later_one() {
        let orders = Orders::default();
        let t0 = Instant::now();
        orders.give("m", nozzle(10), t0).unwrap();
        orders.links.locked().machines["m"].sink.break_link();
        // a longer time that fails does not replace the shorter one
        assert!(orders.give("m", nozzle(600), t0).is_err());
        assert_eq!(orders.expire(t0 + Duration::from_secs(10)).len(), 1);
        // a shorter time that fails is kept: the heater may have got the order
        let orders = Orders::default();
        orders.give("m", nozzle(600), t0).unwrap();
        orders.links.locked().machines["m"].sink.break_link();
        assert!(orders.give("m", nozzle(10), t0).is_err());
        assert_eq!(orders.expire(t0 + Duration::from_secs(10)).len(), 1);
    }

    fn heat_file(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("eh3d-bambu-heat-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(HEAT_OFF_FILE)
    }

    fn nozzle(seconds: u32) -> Order {
        Order::Temperature {
            heater: Heater::Nozzle,
            target_c: 200,
            seconds,
        }
    }

    #[test]
    fn a_heater_that_waits_survives_a_restart_with_the_time_it_had_left() {
        let file = heat_file("left");
        let t0 = Instant::now();
        let first = Orders::default();
        first.restore(file.clone(), t0, 0).unwrap();
        let unix = crate::jobs::now();
        first.give("m", nozzle(600), t0).unwrap();
        drop(first);
        // 100 s later another run finds it
        let second = Orders::default();
        second.restore(file.clone(), t0, unix + 100).unwrap();
        assert_eq!(
            second.view("m", t0)["heat_off_pending"][0]["heater"],
            "nozzle"
        );
        assert!(second.expire(t0 + Duration::from_secs(490)).is_empty());
        assert_eq!(
            second.expire(t0 + Duration::from_secs(501)),
            vec![("m".to_string(), Heater::Nozzle, true)]
        );
        // once switched off it is not written any more
        let third = Orders::default();
        third.restore(file.clone(), t0, unix).unwrap();
        assert_eq!(third.view("m", t0)["heat_off_pending"], json!([]));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn after_a_restart_a_late_heater_is_due_at_once_and_a_clock_that_went_back_makes_none_longer() {
        let file = heat_file("late");
        let t0 = Instant::now();
        let first = Orders::default();
        first.restore(file.clone(), t0, 0).unwrap();
        let unix = crate::jobs::now();
        first.give("m", nozzle(60), t0).unwrap();
        let late = Orders::default();
        late.restore(file.clone(), t0, unix + 10_000).unwrap();
        assert_eq!(late.expire(t0).len(), 1);
        first.give("m", nozzle(60), t0).unwrap();
        let back = Orders::default();
        back.restore(file.clone(), t0, 0).unwrap();
        assert_eq!(back.expire(t0 + Duration::from_secs(60)).len(), 1);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_heater_that_cannot_be_written_down_is_not_turned_on() {
        let file = heat_file("unwritable");
        let t0 = Instant::now();
        let orders = Orders::default();
        // the folder of the file is a file: nothing can be written there
        std::fs::write(file.parent().unwrap().join("taken"), b"x").unwrap();
        orders
            .restore(
                file.parent().unwrap().join("taken").join(HEAT_OFF_FILE),
                t0,
                0,
            )
            .ok();
        orders.links.locked().file = Some(file.parent().unwrap().join("taken").join(HEAT_OFF_FILE));
        assert!(orders.give("m", nozzle(60), t0).is_err());
        assert_eq!(orders.view("m", t0)["messages"], 0);
        assert_eq!(orders.view("m", t0)["heat_off_pending"], json!([]));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    fn eff(cfg: &BambuConfig, floor: u64, ceiling_kb: u64) -> Effective {
        Effective::new(cfg, floor, ceiling_kb, None)
    }

    #[test]
    fn the_settings_are_checked_and_what_does_not_belong_is_refused() {
        assert_eq!(
            BambuConfig::from_settings(&json!({})).unwrap(),
            BambuConfig::default()
        );
        assert!(!BambuConfig::default().enabled);
        let c = BambuConfig::from_settings(&json!({
            "enabled": true, "source": "capture", "capture": "run.jsonl", "seed": 9,
            "steps": 5, "min_interval_s": 30, "max_message_kb": 8
        }))
        .unwrap();
        assert!(c.enabled);
        assert_eq!(c.source, SourceKind::Capture);
        assert_eq!(c.capture.as_deref(), Some("run.jsonl"));
        assert_eq!(
            (c.seed, c.steps, c.min_interval_s, c.max_message_kb),
            (9, 5, 30, 8)
        );
        for bad in [
            json!({"enabled": "yes"}),
            json!({"source": "usb"}),
            json!({"source": 3}),
            json!({"source": "capture"}),
            json!({"capture": "../x"}),
            json!({"capture": "a/b"}),
            json!({"capture": 5}),
            json!({"seed": -1}),
            json!({"seed": 4294967296u64}),
            json!({"seed": 1.5}),
            json!({"steps": 0}),
            json!({"steps": 1001}),
            json!({"min_interval_s": 0}),
            json!({"min_interval_s": 3601}),
            json!({"max_message_kb": 0}),
            json!({"max_message_kb": 1025}),
            // an address, a serial number or an access code is not a setting
            json!({"host": "printer.invalid"}),
            json!({"serial": "TESTSERIAL001"}),
            json!({"access_code": "test-only-code"}),
            json!({"api_key": "x"}),
            json!({"connection": {"kind": "bambu_lan"}}),
            json!({"fingerprint": "ab"}),
        ] {
            assert!(BambuConfig::from_settings(&bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_server_can_only_make_the_limits_of_a_machine_stricter() {
        let loose =
            BambuConfig::from_settings(&json!({"min_interval_s": 1, "max_message_kb": 1024}))
                .unwrap();
        let e = eff(&loose, 5, 256);
        assert_eq!(e.interval, Duration::from_secs(5));
        assert_eq!(e.max_message_bytes, 256 * 1024);
        let strict =
            BambuConfig::from_settings(&json!({"min_interval_s": 60, "max_message_kb": 4}))
                .unwrap();
        let e = eff(&strict, 5, 256);
        assert_eq!(e.interval, Duration::from_secs(60));
        assert_eq!(e.max_message_bytes, 4 * 1024);
        // the extremes
        let e = eff(&strict, 3600, 1);
        assert_eq!(e.interval, Duration::from_secs(3600));
        assert_eq!(e.max_message_bytes, 1024);
    }

    #[test]
    fn a_reading_before_the_interval_is_over_answers_the_state_it_has_and_does_not_touch_the_source(
    ) {
        let engine = BambuEngine::default();
        let cfg = BambuConfig::from_settings(&json!({"steps": 20, "min_interval_s": 10})).unwrap();
        let e = eff(&cfg, 1, 1024);
        let t0 = Instant::now();
        let first = engine.read("m1", &e, t0).unwrap();
        assert_eq!(first["fresh"], true);
        assert_eq!(first["read"]["pulls"], 1);
        assert_eq!(first["read"]["messages"], BATCH);
        assert_eq!(first["state"]["reports"], BATCH);
        assert_eq!(first["next_read_in_s"], 10);
        // three seconds later: the same state, nothing was taken
        let again = engine.read("m1", &e, t0 + Duration::from_secs(3)).unwrap();
        assert_eq!(again["fresh"], false);
        assert_eq!(again["read"]["pulls"], 1);
        assert_eq!(again["state"], first["state"]);
        assert_eq!(again["next_read_in_s"], 7);
        assert_eq!(again["age_s"], 3);
        // a fraction of a second is rounded up
        let late = engine
            .read("m1", &e, t0 + Duration::from_millis(9_500))
            .unwrap();
        assert_eq!(late["next_read_in_s"], 1);
        assert_eq!(late["fresh"], false);
        // when the interval is over the next messages are taken
        let next = engine.read("m1", &e, t0 + Duration::from_secs(10)).unwrap();
        assert_eq!(next["fresh"], true);
        assert_eq!(next["read"]["pulls"], 2);
        assert_eq!(next["read"]["messages"], 2 * BATCH);
        assert_ne!(next["state"], first["state"]);
    }

    #[test]
    fn the_simulated_print_is_read_to_its_end_and_then_says_so() {
        let engine = BambuEngine::default();
        let cfg = BambuConfig::from_settings(&json!({"steps": 10, "seed": 4})).unwrap();
        let e = eff(&cfg, 1, 1024);
        let t0 = Instant::now();
        let mut last = json!(null);
        for i in 0..3u64 {
            last = engine
                .read("m1", &e, t0 + Duration::from_secs(i * 100))
                .unwrap();
        }
        // 11 messages, 8 at a time: the second reading ends the print
        assert_eq!(last["read"]["ended"], true);
        assert_eq!(last["health"], "ended");
        assert_eq!(last["read"]["messages"], 11);
        assert_eq!(last["state"]["state"], "finished");
        assert_eq!(last["state"]["job"]["progress_pct"], 100.0);
        assert_eq!(last["evidence"], "simulator");
        assert_eq!(last["source"], "simulated");
        assert_eq!(last["writes"], "none");
        assert_eq!(last["read_only"], true);
    }

    #[test]
    fn a_change_of_the_source_starts_the_reading_again_and_a_missing_capture_is_an_error() {
        let engine = BambuEngine::default();
        let t0 = Instant::now();
        let a = eff(
            &BambuConfig::from_settings(&json!({"seed": 1})).unwrap(),
            1,
            1024,
        );
        let b = eff(
            &BambuConfig::from_settings(&json!({"seed": 2})).unwrap(),
            1,
            1024,
        );
        let first = engine.read("m1", &a, t0).unwrap();
        let second = engine.read("m1", &b, t0).unwrap();
        // another seed: a new reader, which reads at once (it has never been read)
        assert_eq!(second["fresh"], true);
        assert_eq!(second["read"]["pulls"], 1);
        assert_ne!(first["state"], second["state"]);
        // a capture with no folder, or a folder with no such file
        let cap = BambuConfig::from_settings(&json!({"source": "capture", "capture": "none.json"}))
            .unwrap();
        let e = Effective::new(&cap, 1, 1024, None);
        assert!(matches!(
            engine.read("m2", &e, t0),
            Err(PluginError::Coded("bambu_source", _))
        ));
        let e = Effective::new(
            &cap,
            1,
            1024,
            Some(std::env::temp_dir().join("eh3d-bambu-no-such-folder")),
        );
        let err = engine.read("m2", &e, t0).unwrap_err();
        assert!(matches!(err, PluginError::Coded("bambu_source", _)));
        assert!(!err.detail().contains("eh3d-bambu-no-such-folder"));
        // the real link with no private data opens nothing
        let net = BambuConfig::from_settings(&json!({"source": "network"})).unwrap();
        let err = engine.read("m3", &eff(&net, 1, 1024), t0).unwrap_err();
        assert!(matches!(err, PluginError::Coded("bambu_source", _)));
    }

    #[test]
    fn a_printer_on_the_network_is_read_into_the_state() {
        use crate::bambu_net::tests::{broker, target, Seen};
        let seen = Seen::default();
        let server = broker(1, seen.clone());
        let pin = format!(r#","fingerprint":"{}""#, server.fingerprint);
        let net = BambuConfig::from_settings(&json!({"source": "network"})).unwrap();
        let mut e = eff(&net, 1, 1024);
        e.net = Some(target(&server, "test-code", &pin));
        let engine = BambuEngine::default();
        let t0 = Instant::now();
        let answer = engine.read("p1", &e, t0).unwrap();
        assert_eq!(answer["evidence"], "network");
        assert_eq!(answer["health"], "ok");
        assert_eq!(answer["read"]["ended"], false);
        assert_eq!(answer["state"]["job"]["progress_pct"], 42.0);
        let later = engine.read("p1", &e, t0 + Duration::from_secs(2)).unwrap();
        assert_eq!(later["read"]["pulls"], 2);
        assert_eq!(later["health"], "ok");
        for private in [
            "test-code",
            "TESTSERIAL001",
            "127.0.0.1",
            &server.fingerprint,
        ] {
            assert!(!answer.to_string().contains(private), "{private}");
        }
        assert_eq!(seen.locked().len(), 1);
    }

    #[test]
    fn a_capture_is_read_with_the_limit_of_the_size_of_a_message() {
        let dir = std::env::temp_dir().join(format!("eh3d-bambu-plugin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let big = format!(r#"{{"print":{{"subtask_name":"{}"}}}}"#, "n".repeat(100));
        let text = format!(
            "{{\"print\":{{\"gcode_state\":\"RUNNING\",\"mc_percent\":40}}}}\n{big}\n{{\"print\":{{\"mc_percent\":41}}}}\n"
        );
        std::fs::write(dir.join("c.jsonl"), text).unwrap();
        let cfg = BambuConfig::from_settings(
            &json!({"source": "capture", "capture": "c.jsonl", "max_message_kb": 1}),
        )
        .unwrap();
        // a ceiling of one kilobyte lets all of them through (the big one is 100 bytes of name)
        let e = Effective::new(&cfg, 1, 1024, Some(dir.clone()));
        let engine = BambuEngine::default();
        let answer = engine.read("m1", &e, Instant::now()).unwrap();
        assert_eq!(answer["evidence"], "capture");
        assert_eq!(answer["read"]["messages"], 3);
        assert_eq!(answer["read"]["failed"], 0);
        assert_eq!(answer["state"]["job"]["progress_pct"], 41.0);
        // a limit under the size of that message refuses it and the other two are read
        let mut tight = e.clone();
        tight.max_message_bytes = 80;
        let engine = BambuEngine::default();
        let answer = engine.read("m1", &tight, Instant::now()).unwrap();
        assert_eq!(answer["read"]["failed"], 1);
        assert_eq!(answer["read"]["reports"], 2);
        assert_eq!(
            answer["read"]["last_failures"][0]["word"],
            "bambu-report-too-large"
        );
        assert_eq!(answer["read"]["last_failures"][0]["index"], 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_plugin_takes_no_job_and_declares_its_few_orders() {
        let plugin = BambuPlugin::default();
        let caps = plugin.capabilities();
        assert_eq!(caps["writes"], "limited");
        assert_eq!(caps["writes_default"], "off");
        assert_eq!(
            caps["orders"],
            json!(["light", "fan", "temperature", "pause", "stop"])
        );
        assert_eq!(caps["requests"], json!([]));
        assert_eq!(caps["evidence"], "simulator");
        assert_eq!(caps["network"], "read_only");
        assert!(plugin
            .routes()
            .iter()
            .all(|r| (r.method == "GET") == ["state", FILES_ROUTE].contains(&r.path)));
        assert_eq!(plugin.routes().len(), 7);
        assert!(plugin.manages_machines());
        for (key, _) in SETTINGS_HELP {
            assert!(
                !["host", "serial", "access_code", "password", "key", "token"]
                    .iter()
                    .any(|secret| key.contains(secret)),
                "{key}"
            );
        }
        let e = read_only();
        assert_eq!((e.code(), e.status()), ("bambu_read_only", 405));
    }
}
