//! The `bambu` plugin: Bambu Lab printers whose state the server READS and nothing else. A machine of this plugin has no job, no print, no move, no heater and no light: it
//! declares `writes: none`, every operation that would change something answers `405 bambu_read_only` (or `501 not_supported` when the route does not exist for it) and the one
//! route it adds, `GET /api/v1/work/machines/{id}/state`, only reads.
//!
//! The state comes from a [`MessageSource`] (`src/bambu_source.rs`), which can only hand messages out: a **simulated** print made by a seed, a **capture** read from a folder that
//! the person who runs the server names (`EH3D_BAMBU_CAPTURE_DIR`), or the **real link** to a printer, which is pending and off (`501 bambu_network_pending`). The messages are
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
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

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
use crate::sync::Locked;

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`: one read.
const ROUTES: &[MachineRoute] = &[MachineRoute::new("GET", "state", "viewer", "machines:view")];

/// How many messages one reading takes from the source.
pub const BATCH: usize = 8;

/// The settings of a machine: key and what it takes. There is no key for an address, a serial number or an access code.
pub const SETTINGS_HELP: &[(&str, &str)] = &[
    ("enabled", "true to let the machine read the state of its printer (false by default; the switch bambu_read_enabled of the security page must be on too)"),
    ("source", "where the messages come from: simulated (the default), capture (a file of the capture folder) or network (the real link, which is pending: it answers 501)"),
    ("capture", "the name of the file of the capture folder that is replayed when the source is capture: letters, figures, _, - and ., up to 64"),
    ("seed", "the seed of the simulated print, 0 to 4294967295 (0 by default)"),
    ("steps", "how many reports the simulated print has after the whole one, 1 to 1000 (20 by default)"),
    ("min_interval_s", "the least seconds between two readings of the source, 1 to 3600 (never less than bambu_read_min_interval_s of the server)"),
    ("max_message_kb", "the largest message that is read, in kilobytes, 1 to 1024 (never more than bambu_read_max_message_kb of the server)"),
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

/// Opens the source of a machine. Nothing here connects to a printer.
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
        SourceKind::Network => Err(PluginError::Coded(
            "bambu_network_pending",
            "the real link to a printer is not built: nothing is read from a printer".into(),
        )),
    }
}

/// One machine being read: its state, its source and what the source said so far.
struct Reader {
    signature: String,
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
        let found = drain(
            self.source.as_mut(),
            &mut self.state,
            &limits,
            BATCH.min(MAX_PER_READ),
        );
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

/// The readers of the machines, one for each.
#[derive(Default)]
pub struct BambuEngine {
    readers: Mutex<HashMap<String, Reader>>,
}

impl BambuEngine {
    /// Reads a machine at the instant `now`: the first time, and each time the interval is over, the next messages of its source are taken into its state; in between, the state
    /// it already has is answered and the source is not touched. Settings that change the source start the reading again.
    pub fn read(&self, machine: &str, eff: &Effective, now: Instant) -> PluginResult<Value> {
        let signature = eff.signature();
        let mut readers = self.readers.locked();
        let same = matches!(readers.get(machine), Some(r) if r.signature == signature);
        if !same {
            let source = open_source(eff)?;
            readers.insert(machine.to_string(), Reader::new(signature, source));
        }
        let reader = readers
            .get_mut(machine)
            .ok_or(PluginError::UnknownMachine)?;
        let due = match reader.last_pull {
            None => true,
            Some(t) => now.saturating_duration_since(t) >= eff.interval,
        };
        if due {
            reader.pull(eff, now);
        }
        Ok(reader.answer(eff, now, due, eff.source))
    }

    /// Lets go of what is kept for a machine.
    pub fn forget(&self, machine: &str) {
        self.readers.locked().remove(machine);
    }
}

/// The Bambu Lab printers the server reads.
#[derive(Default)]
pub struct BambuPlugin {
    engine: BambuEngine,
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
            st.cfg.bambu_read_min_interval_s,
            st.cfg.bambu_read_max_message_kb,
            capture_dir(),
        )
    }
}

fn read_only() -> PluginError {
    PluginError::Coded(
        "bambu_read_only",
        "a machine of the plugin bambu only reads the state of its printer: it takes no job and sends the printer nothing".into(),
    )
}

impl MachinePlugin for BambuPlugin {
    fn kind(&self) -> &'static str {
        "bambu"
    }

    fn title(&self) -> &'static str {
        "Bambu Lab printers, read only: the state of a printer (heaters, job, layers, fans, lights, AMS, alerts) from a simulated print or a capture; it sends the printer nothing"
    }

    fn capabilities(&self) -> Value {
        let mut settings = Map::new();
        for (key, help) in SETTINGS_HELP {
            settings.insert((*key).to_string(), json!(help));
        }
        json!({
            "requests": [],
            "writes": "none",
            "read_only": true,
            "routes": [{"method": "GET", "path": "state", "role": "viewer", "scope": "machines:view"}],
            "pause": "none",
            "confirm": false,
            "stop": false,
            "progress": "none",
            "settings": settings,
            "sources": ["simulated", "capture", "network"],
            "network": "pending",
            "state_schema": STATE_SCHEMA,
            "limits": {"messages_per_read": BATCH, "max_simulated_steps": MAX_SIM_STEPS},
            "evidence": "simulator",
        })
    }

    fn manages_machines(&self) -> bool {
        true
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

    fn detail(&self, st: &Arc<AppState>, machine: &str) -> Value {
        let Ok(cfg) = Self::config(st, machine) else {
            return Value::Null;
        };
        let eff = Self::effective(st, &cfg);
        // only whether the private file has an entry for the machine: nothing of what is in it
        let configured = AccessBook::from_env().is_ok_and(|book| book.has(machine));
        json!({
            "read_only": true,
            "writes": "none",
            "enabled": cfg.enabled,
            "reader_on": st.policy.get().bambu_read_enabled,
            "source": cfg.source.word(),
            "network": "pending",
            "min_interval_s": eff.interval.as_secs(),
            "max_message_kb": eff.max_message_bytes / 1024,
            "access": {"configured": configured},
        })
    }

    fn routes(&self) -> &'static [MachineRoute] {
        ROUTES
    }

    fn operation(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        route: &str,
        _body: &Value,
        _by: &str,
    ) -> PluginResult<Value> {
        if route != "state" {
            return Err(PluginError::NotSupported(
                "the machine has no such operation",
            ));
        }
        let cfg = Self::config(st, machine)?;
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
        let eff = Self::effective(st, &cfg);
        let mut answer = self.engine.read(machine, &eff, Instant::now())?;
        answer["machine"] = json!(machine);
        Ok(answer)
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
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // the real link is pending
        let net = BambuConfig::from_settings(&json!({"source": "network"})).unwrap();
        let err = engine.read("m3", &eff(&net, 1, 1024), t0).unwrap_err();
        assert!(matches!(
            err,
            PluginError::Coded("bambu_network_pending", _)
        ));
        assert_eq!(err.status(), 501);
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
    fn the_plugin_takes_no_job_and_declares_no_write() {
        let plugin = BambuPlugin::default();
        let caps = plugin.capabilities();
        assert_eq!(caps["writes"], "none");
        assert_eq!(caps["requests"], json!([]));
        assert_eq!(caps["evidence"], "simulator");
        assert_eq!(caps["network"], "pending");
        assert!(plugin.routes().iter().all(|r| r.method == "GET"));
        assert_eq!(plugin.routes().len(), 1);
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
