// =============================================================================
// EH3D-SERVER - src/plugin_printer3d.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `printer3d` plugin: 3D printers behind the queue of the server, each with the limits of temperature of its model, a print that a person starts, an emergency stop that
//! latches and, optionally, answers shaped like Moonraker's or OctoPrint's. The work is in `src/printer3d.rs`; the printers themselves (the simulator, Klipper through
//! Moonraker, OctoPrint) are in `src/printer_drivers.rs`. This file hands the engine the machines that were made with `POST /api/v1/work/machines` for the plugin `printer3d`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};

use crate::auth::Identity;
use crate::feed::{FeedEvent, Visibility};
use crate::plugins::{
    work_machine_ids, work_machine_settings, MachineInfo, MachinePlugin, MachineRoute, PluginError,
    PluginResult, PluginStatus, Prepared,
};
use crate::printer3d::{
    BambuLanPolicy, Printer3dEngine, PrinterConfig, MAX_COMMANDS, PROFILES, SETTINGS_HELP,
};
use crate::state::AppState;
use crate::stop_all::{active_job, asked, outcome, Halt};
use crate::sync::Locked;

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`.
const ROUTES: &[MachineRoute] = &[
    MachineRoute::new("GET", "temperatures", "viewer", "machines:view"),
    MachineRoute::new("PUT", "temperatures", "operator", "jobs:start"),
    MachineRoute::new("GET", "layer", "viewer", "machines:view"),
    MachineRoute::new("POST", "emergency-stop", "operator", "jobs:cancel"),
    MachineRoute::new("POST", "release", "admin", "machines:manage"),
    MachineRoute::new("GET", "compat/moonraker", "viewer", "machines:view"),
    MachineRoute::new("GET", "compat/octoprint", "viewer", "machines:view"),
];

/// The notice that heaters left on were switched off (or that the printer did not take the order), for everybody: the list of notifications and the stream.
fn tell_heaters_off(st: &AppState, machine: &str, heaters: &[&str], after: Duration, sent: bool) {
    let kind = "printer.heaters_off";
    let title = if sent {
        "A heater left on was switched off"
    } else {
        "A heater left on could not be switched off"
    };
    let data = json!({"machine": machine, "heaters": heaters, "minutes": after.as_secs() / 60, "sent": sent});
    let id = st.work.notes.locked().add(kind, title, None, data.clone());
    st.feed.publish(
        FeedEvent::new(
            "notification",
            Visibility::Everyone,
            json!({ "id": id, "kind": kind, "title": title, "data": data }),
        )
        .machine(machine),
    );
}

/// The machines of the kind `printer3d`.
#[derive(Default)]
pub struct Printer3dPlugin {
    engine: Printer3dEngine,
}

impl Printer3dPlugin {
    fn config(st: &Arc<AppState>, machine: &str) -> PluginResult<PrinterConfig> {
        let settings =
            work_machine_settings(st, machine, "printer3d").ok_or(PluginError::UnknownMachine)?;
        let mut cfg = PrinterConfig::from_settings(&settings).map_err(PluginError::Bad)?;
        // what the server allows for a real Bambu Lab printer: the switch (changed while the server runs) and the numbers of server.cfg
        cfg.bambu_lan = BambuLanPolicy {
            enabled: st.policy.get().bambu_lan_enabled,
            port: st.cfg.bambu_lan_port,
            timeout_s: st.cfg.bambu_lan_timeout_s,
        };
        cfg.public_addresses = st.cfg.printer_public_addresses;
        cfg.orders = st.policy.printer_orders();
        Ok(cfg)
    }
}

impl Printer3dPlugin {
    /// The emergency stop of the printer and how it ended, for `POST /stop-all` and for the route of the machine; with it, what the engine answered.
    fn stop_now(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        cfg: &PrinterConfig,
    ) -> PluginResult<(Halt, Value)> {
        let job = active_job(st, machine);
        let done = self.engine.emergency_stop(machine, cfg);
        if let Some(id) = &job {
            st.work_refresh_one(id);
        }
        let done = done?;
        let halt = if done["printer_reached"] != true {
            // any login reads this answer: the reason of the link could name an address
            Halt::new(asked::EMERGENCY_STOP, outcome::NOT_REACHED)
                .saying("the printer could not be reached: look at the machine")
        } else {
            match self.engine.confirmed_stop(machine, cfg) {
                Some(from) => Halt::new(asked::EMERGENCY_STOP, outcome::STOPPED).read_from(from),
                None => Halt::new(asked::EMERGENCY_STOP, outcome::ASKED),
            }
        };
        let latched = self.engine.latched(machine).is_some();
        Ok((halt.of_job(job).latch(latched), done))
    }
}

impl MachinePlugin for Printer3dPlugin {
    fn kind(&self) -> &'static str {
        "printer3d"
    }

    fn restore(&self, st: &Arc<AppState>) -> std::io::Result<()> {
        self.engine.restore_latches(&st.cfg.data_dir)
    }

    fn stops_at_shutdown(&self) -> bool {
        false
    }

    fn title(&self) -> &'static str {
        "3D printers: prints that a person starts, limits of temperature by model, watched heaters and an emergency stop that latches (simulator, Moonraker, OctoPrint)"
    }

    fn capabilities(&self) -> Value {
        let mut settings = Map::new();
        for (key, help) in SETTINGS_HELP {
            settings.insert((*key).to_string(), json!(help));
        }
        let models: Vec<Value> = PROFILES
            .iter()
            .map(|p| json!({"model": p.0, "hotend_max_c": p.1, "bed_max_c": p.2, "chamber_max_c": p.3, "what": p.4}))
            .collect();
        json!({
            "requests": ["print", "preheat", "gcode"],
            "pause": "print",
            "confirm": true,
            "confirm_is": "a person starts every job; the queue only starts by itself when the machine has auto_start_queue",
            "stop": true,
            "stop_is": "the print is cancelled and the heaters go off; the emergency stop (POST .../emergency-stop) also latches the machine until an administrator releases it",
            "progress": "percent",
            "settings": settings,
            "models": models,
            "connections": ["demo", "moonraker", "octoprint"],
            "limits": { "commands": MAX_COMMANDS },
            "evidence": "simulator",
        })
    }

    fn idle_heaters(&self, st: &Arc<AppState>, after: Option<Duration>, now: Instant) {
        if after.is_none() {
            self.engine.forget_idle_heaters();
        }
        for (machine, _) in work_machine_ids(st, "printer3d") {
            let Ok(cfg) = Self::config(st, &machine) else {
                continue;
            };
            // an emergency stop owed to a printer with no job is sent from here, whatever the switch of the heaters says
            self.engine.send_owed_stop(&machine, &cfg);
            let Some(after) = after else {
                continue;
            };
            let Some(done) = self
                .engine
                .switch_off_idle_heaters(&machine, &cfg, after, now)
            else {
                continue;
            };
            st.audit.event(
                "printer_heat_idle_off",
                &[
                    ("machine", &machine),
                    ("heaters", &done.heaters.join(",")),
                    ("minutes", &(after.as_secs() / 60).to_string()),
                    ("result", if done.sent { "sent" } else { "failed" }),
                ],
            );
            tell_heaters_off(st, &machine, &done.heaters, after, done.sent);
        }
    }

    fn routes(&self) -> &'static [MachineRoute] {
        ROUTES
    }

    fn manages_machines(&self) -> bool {
        true
    }

    fn check_settings(&self, settings: &Value) -> PluginResult<()> {
        PrinterConfig::from_settings(settings)
            .map(|_| ())
            .map_err(PluginError::Bad)
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        work_machine_ids(st, "printer3d")
            .into_iter()
            .map(|(id, name)| {
                let state = if self.engine.busy(&id) || self.engine.latched(&id).is_some() {
                    "busy"
                } else {
                    "idle"
                };
                MachineInfo { id, name, state }
            })
            .collect()
    }

    fn simulated(&self, st: &Arc<AppState>, machine: &str) -> bool {
        Self::config(st, machine)
            .is_ok_and(|cfg| matches!(cfg.connection, crate::printer3d::Connection::Demo))
    }

    fn detail(&self, st: &Arc<AppState>, machine: &str) -> Value {
        match Self::config(st, machine) {
            Ok(cfg) => self.engine.detail(machine, &cfg),
            Err(_) => Value::Null,
        }
    }

    fn auto_start(&self, st: &Arc<AppState>, machine: &str) -> bool {
        Self::config(st, machine).is_ok_and(|c| c.auto_start_queue)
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
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        let cfg = Self::config(st, machine)?;
        self.engine.start(machine, &cfg, native_id)
    }

    fn pause(&self, st: &Arc<AppState>, machine: &str, native_id: &str) -> PluginResult<()> {
        let cfg = Self::config(st, machine)?;
        self.engine.pause(machine, &cfg, native_id)
    }

    fn resume(&self, st: &Arc<AppState>, machine: &str, native_id: &str) -> PluginResult<()> {
        let cfg = Self::config(st, machine)?;
        self.engine.resume(machine, &cfg, native_id)
    }

    fn stop(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        let cfg = Self::config(st, machine)?;
        self.engine.stop(machine, &cfg, native_id)
    }

    fn status(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        let cfg = Self::config(st, machine)?;
        self.engine.status(machine, &cfg, native_id)
    }

    fn discard(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str, _by: &str) {
        self.engine.discard(native_id);
    }

    /// The emergency stop of the printer. A printer that took the order is `asked`; it is `stopped` only when it then says that it is in emergency (Moonraker, or the
    /// simulator).
    fn halt(&self, st: &Arc<AppState>, machine: &str, _who: &Identity) -> Halt {
        let job = active_job(st, machine);
        let cfg = match Self::config(st, machine) {
            Ok(cfg) => cfg,
            Err(e) => {
                return Halt::new(asked::NONE, outcome::ERROR)
                    .of_job(job)
                    .saying(format!(
                        "the settings of the printer cannot be read: {}",
                        e.detail()
                    ))
            }
        };
        match self.stop_now(st, machine, &cfg) {
            Ok((halt, _)) => halt,
            Err(e) => Halt::new(asked::EMERGENCY_STOP, outcome::ERROR)
                .saying(e.detail())
                .of_job(job)
                .latch(self.engine.latched(machine).is_some()),
        }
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
        // an emergency stop is answered as a stop also when the settings cannot be read: it says that nothing was sent, and does not come back as a refused request
        if route == "emergency-stop" && Self::config(st, machine).is_err() {
            let job = active_job(st, machine);
            return Ok(Halt::new(asked::NONE, outcome::ERROR)
                .of_job(job)
                .saying("the settings of the printer cannot be read: use the physical stop")
                .answer(json!({})));
        }
        let cfg = Self::config(st, machine)?;
        match route {
            "temperatures" if body.is_null() => self.engine.temperatures(machine, &cfg),
            "temperatures" => self.engine.set_temperature(machine, &cfg, body),
            "layer" => self.engine.layer(machine, &cfg),
            "emergency-stop" => self
                .stop_now(st, machine, &cfg)
                .map(|(halt, done)| halt.answer(done)),
            "release" => Ok(self.engine.release(machine, &cfg)),
            "compat/moonraker" => self.engine.compat(machine, &cfg, "moonraker"),
            "compat/octoprint" => self.engine.compat(machine, &cfg, "octoprint"),
            _ => Err(PluginError::NotSupported(
                "the machine has no such operation",
            )),
        }
    }
}
