// =============================================================================
// EH3D-SERVER - src/plugin_cnc.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `cnc` plugin: routers, mills and engravers driven by G-code, run in simulation until a real machine is connected behind the same operations. The work is in
//! `src/cnc.rs` (the reading of a program against the travel of the machine, the jog, the emergency stop and its latch, the simulated run); this file hands it the machines
//! that were made with `POST /api/v1/work/machines` for the plugin `cnc`.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::auth::Identity;
use crate::cnc::{CncConfig, CncEngine, MAX_LINES, SETTINGS_HELP};
use crate::plugins::{
    work_machine_ids, work_machine_settings, MachineInfo, MachinePlugin, MachineRoute, PluginError,
    PluginResult, PluginStatus, Prepared,
};
use crate::state::AppState;
use crate::stop_all::{active_job, asked, evidence, outcome, Halt};

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`.
const ROUTES: &[MachineRoute] = &[
    MachineRoute::new("GET", "position", "viewer", "machines:view"),
    MachineRoute::new("POST", "jog", "operator", "jobs:start"),
    MachineRoute::new("POST", "emergency-stop", "operator", "jobs:cancel"),
    MachineRoute::new("POST", "release", "admin", "machines:manage"),
];

/// The machines of the kind `cnc`.
#[derive(Default)]
pub struct CncPlugin {
    engine: CncEngine,
}

impl CncPlugin {
    fn config(st: &Arc<AppState>, machine: &str) -> PluginResult<CncConfig> {
        let settings =
            work_machine_settings(st, machine, "cnc").ok_or(PluginError::UnknownMachine)?;
        CncConfig::from_settings(&settings).map_err(PluginError::Bad)
    }
}

impl CncPlugin {
    /// The emergency stop of the machine and how it ended, for `POST /stop-all` and for the route of the machine.
    fn stop_now(&self, st: &Arc<AppState>, machine: &str, cfg: &CncConfig) -> Halt {
        let job = active_job(st, machine);
        let done = self.engine.emergency_stop(machine, cfg);
        if let Some(id) = &job {
            st.work_refresh_one(id);
        }
        let halt = if self.engine.busy(machine) {
            Halt::new(asked::EMERGENCY_STOP, outcome::ASKED)
        } else {
            Halt::new(asked::EMERGENCY_STOP, outcome::STOPPED).read_from(evidence::SIMULATOR)
        };
        halt.of_job(job).latch(done["latched"] == true)
    }
}

impl MachinePlugin for CncPlugin {
    fn kind(&self) -> &'static str {
        "cnc"
    }

    fn restore(&self, st: &Arc<AppState>) -> std::io::Result<()> {
        self.engine.restore_latches(&st.cfg.data_dir)
    }

    fn title(&self) -> &'static str {
        "CNC machines: G-code jobs held to the travel and the spindle of the machine, a jog with limits and an emergency stop that latches (simulation)"
    }

    fn capabilities(&self) -> Value {
        let mut settings = Map::new();
        for (key, help) in SETTINGS_HELP {
            settings.insert((*key).to_string(), json!(help));
        }
        json!({
            "requests": ["gcode", "file"],
            "pause": "all",
            "confirm": false,
            "stop": true,
            "stop_is": "feed hold and reset: the job ends; the emergency stop of the machine (POST .../emergency-stop) also latches it until an administrator releases it",
            "progress": "lines",
            "settings": settings,
            "limits": { "lines": MAX_LINES },
            "connections": ["demo"],
            "evidence": "simulator",
        })
    }

    fn routes(&self) -> &'static [MachineRoute] {
        ROUTES
    }

    fn manages_machines(&self) -> bool {
        true
    }

    fn check_settings(&self, settings: &Value) -> PluginResult<()> {
        CncConfig::from_settings(settings)
            .map(|_| ())
            .map_err(PluginError::Bad)
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        work_machine_ids(st, "cnc")
            .into_iter()
            .map(|(id, name)| {
                let state = if self.engine.busy(&id) || self.engine.latched(&id) {
                    "busy"
                } else {
                    "idle"
                };
                MachineInfo { id, name, state }
            })
            .collect()
    }

    fn detail(&self, st: &Arc<AppState>, machine: &str) -> Value {
        match Self::config(st, machine) {
            Ok(cfg) => self.engine.detail(machine, &cfg),
            Err(_) => Value::Null,
        }
    }

    fn phone_file_ready(&self, st: &Arc<AppState>, machine: &str) -> bool {
        // without the three travels the moves of a file cannot be checked
        Self::config(st, machine)
            .is_ok_and(|c| c.reject_out_of_travel && c.travel.iter().all(Option::is_some))
    }

    fn phone_file_extras(&self, st: &Arc<AppState>, machine: &str) -> crate::phone_files::Extras {
        Self::config(st, machine).map_or_else(|_| Default::default(), |c| c.phone_extras())
    }

    fn phone_file_check(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _text: &str,
    ) -> PluginResult<()> {
        // travel, spindle and the reading of each line are the checks of every job, made when it is prepared
        Ok(())
    }

    fn prepare(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        request: &Value,
        _by: &str,
    ) -> PluginResult<Prepared> {
        let cfg = Self::config(st, machine)?;
        self.engine.prepare(machine, &cfg, request)
    }

    fn start(
        &self,
        _st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        self.engine.start(machine, native_id)
    }

    fn pause(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        self.engine.pause(native_id)
    }

    fn resume(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        self.engine.resume(native_id)
    }

    fn stop(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        self.engine.stop(native_id)
    }

    fn status(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        self.engine.status(native_id)
    }

    fn discard(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str, _by: &str) {
        self.engine.discard(native_id);
    }

    fn halt(&self, st: &Arc<AppState>, machine: &str, _who: &Identity) -> Halt {
        // settings that cannot be read never keep the machine from being stopped and latched
        let cfg = Self::config(st, machine).unwrap_or_default();
        self.stop_now(st, machine, &cfg)
    }

    fn unanswered(&self, _st: &Arc<AppState>, machine: &str, job: Option<String>) -> Halt {
        let mut halt = Halt::new(asked::EMERGENCY_STOP, outcome::NO_ANSWER).of_job(job);
        halt.latched = self.engine.try_latched(machine);
        halt
    }

    fn operation(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        route: &str,
        body: &Value,
        _by: &str,
    ) -> PluginResult<Value> {
        if route == "emergency-stop" {
            // as in `halt`: settings that cannot be read never keep the machine from being stopped and latched
            let cfg = Self::config(st, machine).unwrap_or_default();
            return Ok(self.stop_now(st, machine, &cfg).answer(json!({})));
        }
        let cfg = Self::config(st, machine)?;
        match route {
            "position" => Ok(self.engine.position(machine)),
            "jog" => self.engine.jog(machine, &cfg, body),
            "release" => Ok(self.engine.release(machine)),
            _ => Err(PluginError::NotSupported(
                "the machine has no such operation",
            )),
        }
    }
}
