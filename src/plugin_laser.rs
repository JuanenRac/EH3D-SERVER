// =============================================================================
// EH3D-SERVER - src/plugin_laser.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `laser` plugin: laser machines that the server runs in simulation until a real machine is connected behind the same operations. The work is in `src/laser.rs`
//! (the reading of a G-code job against the limits of the machine, the emergency stop and its latch, the simulated run); this file hands it the machines that were made
//! with `POST /api/v1/work/machines` for the plugin `laser`.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::laser::{LaserConfig, LaserEngine, MAX_LINES, SETTINGS_HELP};
use crate::plugins::{
    work_machine_ids, work_machine_settings, MachineInfo, MachinePlugin, MachineRoute, PluginError,
    PluginResult, PluginStatus, Prepared,
};
use crate::state::AppState;

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`.
const ROUTES: &[MachineRoute] = &[
    MachineRoute::new("POST", "laser/test-fire", "operator", "jobs:start"),
    // the node or the controller of the machine sends what its enclosure, air assist and focus inputs read (a token of an administrator with machines:manage)
    MachineRoute::new("POST", "laser/inputs", "admin", "machines:manage"),
    MachineRoute::new("POST", "laser/release", "admin", "machines:manage"),
    MachineRoute::new("POST", "laser/objects", "operator", "jobs:prepare"),
    MachineRoute::new("POST", "laser/objects/check", "operator", "jobs:prepare"),
];

/// The laser machines of the server.
#[derive(Default)]
pub struct LaserPlugin {
    engine: Arc<LaserEngine>,
    /// The links to the GRBL controllers of the machines whose settings ask for one (`grbl_link = tcp`; off by default).
    links: Arc<crate::laser_grbl::GrblLinks>,
}

impl LaserPlugin {
    /// The settings of the machine with the inputs in force (the last fresh reading the machine sent, or the settings of the simulator).
    fn config(&self, st: &Arc<AppState>, machine: &str) -> PluginResult<LaserConfig> {
        let settings =
            work_machine_settings(st, machine, "laser").ok_or(PluginError::UnknownMachine)?;
        let mut cfg = LaserConfig::from_settings(&settings).map_err(PluginError::Bad)?;
        // the link to the controller starts the first time the machine is asked about (nothing happens with grbl_link off, the default)
        self.links.ensure(st, &self.engine, machine, &cfg);
        self.engine.resolve_inputs(machine, &mut cfg);
        Ok(cfg)
    }
}

impl MachinePlugin for LaserPlugin {
    fn kind(&self) -> &'static str {
        "laser"
    }

    fn title(&self) -> &'static str {
        "Laser machines: G-code jobs held to the limits of power, feed and bed, with an emergency stop that latches (simulation)"
    }

    fn capabilities(&self) -> Value {
        let mut settings = Map::new();
        for (key, help) in SETTINGS_HELP {
            settings.insert((*key).to_string(), json!(help));
        }
        json!({
            "requests": ["gcode", "vector", "test_fire"],
            "pause": "all",
            "confirm": false,
            "stop": true,
            "stop_is": "emergency stop: the job ends at once and the machine is latched until an administrator releases it (POST .../laser/release)",
            "progress": "lines",
            "settings": settings,
            "limits": { "lines": MAX_LINES },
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
        LaserConfig::from_settings(settings)
            .map(|_| ())
            .map_err(PluginError::Bad)
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        work_machine_ids(st, "laser")
            .into_iter()
            .map(|(id, name)| {
                let state = if self.engine.busy(&id) {
                    "busy"
                } else {
                    "idle"
                };
                MachineInfo { id, name, state }
            })
            .collect()
    }

    fn detail(&self, st: &Arc<AppState>, machine: &str) -> Value {
        match self.config(st, machine) {
            Ok(cfg) => {
                let mut detail = self.engine.detail(machine, &cfg);
                if let Value::Object(map) = &mut detail {
                    map.insert("grbl_link".into(), self.links.view(machine, &cfg));
                }
                detail
            }
            Err(_) => Value::Null,
        }
    }

    fn phone_file_ready(&self, st: &Arc<AppState>, machine: &str) -> bool {
        self.config(st, machine).is_ok()
    }

    fn phone_file_check(&self, st: &Arc<AppState>, machine: &str, text: &str) -> PluginResult<()> {
        let cfg = self.config(st, machine)?;
        self.engine.check_unclamped(machine, &cfg, text)
    }

    fn prepare(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        request: &Value,
        _by: &str,
    ) -> PluginResult<Prepared> {
        let cfg = self.config(st, machine)?;
        self.engine.prepare(machine, &cfg, request)
    }

    fn start(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        let cfg = self.config(st, machine)?;
        self.engine.check_start(native_id, &cfg)?;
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
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        if let Ok(cfg) = self.config(st, machine) {
            self.engine.door_opened(native_id, &cfg);
        }
        self.engine.status(native_id)
    }

    fn discard(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str, _by: &str) {
        self.engine.discard(native_id);
    }

    fn operation(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        route: &str,
        body: &Value,
        _by: &str,
    ) -> PluginResult<Value> {
        let cfg = self.config(st, machine)?;
        match route {
            "laser/inputs" => {
                // the controller may send the pins of its status report (`{"pins": "<Idle|...|Pn:D>"}` or the Pn field alone): they are read by the rules of the machine
                let inputs = match body.get("pins") {
                    Some(p) if body.as_object().is_some_and(|m| m.len() == 1) => {
                        let text = p.as_str().ok_or_else(|| {
                            PluginError::Bad("pins is the text of the Pn: field of GRBL".into())
                        })?;
                        let pins = crate::laser::pins_of_status(text).map_err(PluginError::Bad)?;
                        crate::laser::Inputs::from_pins(&pins, &cfg)
                    }
                    _ => crate::laser::Inputs::from_body(body).map_err(PluginError::Bad)?,
                };
                Ok(self.engine.record_inputs(machine, inputs))
            }
            "laser/test-fire" => self.engine.test_fire(machine, &cfg, body),
            "laser/release" => Ok(self.engine.release(machine)),
            "laser/objects" => crate::objects::describe(body, &cfg),
            "laser/objects/check" => crate::objects::check(body, &cfg),
            _ => Err(PluginError::NotSupported(
                "the machine has no such operation",
            )),
        }
    }
}
