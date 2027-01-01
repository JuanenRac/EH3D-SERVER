// =============================================================================
// EH3D-SERVER - src/plugin_laser.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `laser` plugin: laser machines that the server runs in simulation, or, with `laser_grbl_jobs` on in `server.cfg` and `grbl_link = tcp` in the settings of the
//! machine, on its real GRBL controller. The work is in `src/laser.rs` (the reading of a G-code job against the limits of the machine, the emergency stop and its
//! latch, the simulated run) and in `src/laser_grbl.rs` (the link to the controller and the sending of a job); this file hands them the machines that were made with
//! `POST /api/v1/work/machines` for the plugin `laser`. A job for the real controller starts only with an authorization of its hash, and the emergency stop of the
//! machine (`POST .../emergency-stop`, open to any login) sends the feed hold and the soft reset to the controller at any time.

use std::sync::Arc;

use serde_json::{json, Map, Value};

use crate::auth::Identity;
use crate::laser::{LaserConfig, LaserEngine, MAX_LINES, SETTINGS_HELP};
use crate::laser_grbl::{
    moved_detail, override_steps, same_place, RealJob, RealState, Refused, MODES, RESET_OVERRIDES,
};
use crate::plugins::{
    work_machine_ids, work_machine_settings, MachineInfo, MachinePlugin, MachineRoute, PluginError,
    PluginResult, PluginStatus, Prepared, WorkState,
};
use crate::state::AppState;
use crate::stop_all::{active_job, asked, evidence, outcome, Halt};
use crate::sync::Locked;

/// The routes the plugin adds under `/api/v1/work/machines/{id}/`.
const ROUTES: &[MachineRoute] = &[
    // the emergency stop: the route lets any valid login through, whatever this role and scope say
    MachineRoute::new("POST", "emergency-stop", "operator", "jobs:cancel"),
    MachineRoute::new("POST", "laser/test-fire", "operator", "jobs:start"),
    // the node or the controller of the machine sends what its enclosure, air assist and focus inputs read (a token of an administrator with machines:manage)
    MachineRoute::new("POST", "laser/inputs", "admin", "machines:manage"),
    MachineRoute::new("POST", "laser/release", "admin", "machines:manage"),
    MachineRoute::new("POST", "laser/objects", "operator", "jobs:prepare"),
    MachineRoute::new("POST", "laser/objects/check", "operator", "jobs:prepare"),
    // the power and the speed of a job that runs or is held, inside the limits of the server and of the machine (off unless `laser_live_adjust` is on in server.cfg)
    MachineRoute::new("POST", "laser/adjust", "operator", "jobs:start"),
];

/// The laser machines of the server.
#[derive(Default)]
pub struct LaserPlugin {
    engine: Arc<LaserEngine>,
    /// The links to the GRBL controllers of the machines whose settings ask for one (`grbl_link = tcp`; off by default).
    links: Arc<crate::laser_grbl::GrblLinks>,
}

/// The id a job has in the queue of the work, for the id the engine gives it (the one the controller link and the simulator know it by).
fn work_id_of(st: &Arc<AppState>, native: &str) -> String {
    st.work
        .jobs
        .locked()
        .list()
        .iter()
        .find(|j| j.native == native)
        .map_or_else(|| native.to_string(), |j| j.id.clone())
}

impl LaserPlugin {
    /// The settings of the machine with the inputs in force (the last fresh reading the machine sent, or the settings of the simulator).
    fn config(&self, st: &Arc<AppState>, machine: &str) -> PluginResult<LaserConfig> {
        let settings =
            work_machine_settings(st, machine, "laser").ok_or(PluginError::UnknownMachine)?;
        let mut cfg = LaserConfig::from_settings(&settings).map_err(PluginError::Bad)?;
        // the switches of the server, not settings of the machine
        cfg.vector_bridges = st.cfg.laser_vector_bridges;
        cfg.vector_shape = st.cfg.laser_vector_shape;
        cfg.live_adjust = st.cfg.laser_live_adjust;
        cfg.live_power_max = st.cfg.laser_live_adjust_power_max_pct as f64;
        cfg.live_speed_min = st.cfg.laser_live_adjust_speed_min_pct as f64;
        // the link to the controller starts the first time the machine is asked about (nothing happens with grbl_link off, the default)
        self.links.ensure(st, &self.engine, machine, &cfg);
        self.engine.resolve_inputs(machine, &mut cfg);
        Ok(cfg)
    }

    /// Whether the jobs of the machine go to its real controller: the switch of the server and a link to the controller.
    fn real(st: &Arc<AppState>, cfg: &LaserConfig) -> bool {
        st.cfg.laser_grbl_jobs && cfg.grbl_link
    }

    /// Brings the state of a job on the real controller into the engine.
    fn follow(&self, native_id: &str) {
        let Some(job) = self.links.job(native_id) else {
            return;
        };
        let state = job.state();
        // not sent because the head is elsewhere: the server takes where it is before the job is told as ended
        if let Some(found) = job.found_elsewhere() {
            self.engine.adopt_for(native_id, found);
        }
        let end = match &state {
            RealState::Done => Some((WorkState::Done, String::new())),
            RealState::Stopped(m) => Some((WorkState::Cancelled, m.clone())),
            RealState::Failed(m) => Some((WorkState::Failed, m.clone())),
            _ => None,
        };
        self.engine
            .follow_real(native_id, job.acked(), end.map(|(s, m)| (s, m, job.sent())));
    }

    /// `POST .../laser/adjust`: the engine decides what is allowed (see `LaserEngine::adjust`); a job on a real controller has the change sent to it as the real-time
    /// overrides of GRBL, and when they cannot be sent the job stays as it was and the answer is a failure.
    fn adjust(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        cfg: &LaserConfig,
        body: &Value,
        by: &str,
    ) -> PluginResult<Value> {
        let mut done = self.engine.adjust(machine, cfg, body)?;
        let native = std::mem::take(&mut done.job);
        done.job = work_id_of(st, &native);
        let (applied_to, sent, detail) = if done.real {
            let mut bytes = override_steps(true, done.from_power_pct, done.power_pct);
            bytes.extend(override_steps(false, done.from_speed_pct, done.speed_pct));
            match self.links.send_realtime(machine, &bytes) {
                Ok(()) => (
                    "controller",
                    true,
                    "the overrides went to the controller".to_string(),
                ),
                Err(why) => {
                    self.engine
                        .restore_adjust(&native, done.from_power_pct, done.from_speed_pct);
                    return Err(PluginError::Failed(format!(
                        "the adjustment did not reach the controller and was not made: {why}"
                    )));
                }
            }
        } else {
            (
                "simulator",
                false,
                "the machine is simulated: nothing went to a controller".to_string(),
            )
        };
        let (power, speed) = (done.power_pct.to_string(), done.speed_pct.to_string());
        st.audit.event(
            "laser_live_adjust",
            &[
                ("machine", machine),
                ("by", by),
                ("job", done.job.as_str()),
                ("power_pct", power.as_str()),
                ("speed_pct", speed.as_str()),
                ("applied_to", applied_to),
            ],
        );
        Ok(json!({
            "job": done.job,
            "power_pct": done.power_pct,
            "speed_pct": done.speed_pct,
            "was": { "power_pct": done.from_power_pct, "speed_pct": done.from_speed_pct },
            "applied_to": applied_to,
            "controller": { "sent": sent, "detail": detail },
            "bounds": done.bounds.to_json(),
        }))
    }

    /// The emergency stop of the machine: the job that runs ends and latches the machine (when its settings say so) and, with a link to the controller, the
    /// feed hold and the soft reset go to it at once, with or without a job.
    fn emergency_stop(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        cfg: &LaserConfig,
        by: &str,
    ) -> Value {
        let job = self.engine.active_on(machine);
        if let Some(id) = &job {
            let _ = self.engine.stop(id);
        }
        // also with no job: whoever stops a laser does not want the next one to begin
        if cfg.latch_on_stop {
            self.engine.latch(machine);
        }
        // whatever the settings say now, a job that waits for the link must not be sent after a stop
        self.links.stop_job(machine);
        let (sent, detail) = if cfg.grbl_link {
            self.links.emergency_stop(machine, cfg)
        } else {
            (
                false,
                "the machine has no link to a controller (simulation)".to_string(),
            )
        };
        st.audit.event(
            "laser_emergency_stop",
            &[
                ("machine", machine),
                ("by", by),
                ("job", job.as_deref().unwrap_or("")),
                ("controller", if sent { "sent" } else { "not_sent" }),
                ("detail", &detail),
            ],
        );
        json!({
            "stopped_job": job,
            "estop_latched": self.engine.latched(machine),
            "controller": { "sent": sent, "detail": detail },
        })
    }
}

impl LaserPlugin {
    /// The emergency stop of the machine and how it ended, for `POST /stop-all` and for the route of the machine. With a controller, the bytes that went out confirm
    /// nothing: `asked`, never `stopped`.
    fn stop_now(&self, st: &Arc<AppState>, machine: &str, by: &str) -> (Halt, Value) {
        let job = active_job(st, machine);
        // the stop never fails on the settings: a machine whose settings cannot be read still has its job stopped
        let read = self.config(st, machine);
        let readable = read.is_ok();
        let cfg = read.unwrap_or_default();
        let done = self.emergency_stop(st, machine, &cfg, by);
        if let Some(id) = &job {
            st.work_refresh_one(id);
        }
        // any login reads this answer and the words of the link could name the address of the controller: they stay in the audit
        let halt = if done["controller"]["sent"] == true {
            Halt::new(asked::EMERGENCY_STOP, outcome::ASKED)
                .saying("the stop was sent to the controller")
        } else if !readable {
            Halt::new(asked::EMERGENCY_STOP, outcome::ERROR).saying(
                "the settings of the machine cannot be read: it is not known that its controller was told",
            )
        } else if cfg.grbl_link {
            Halt::new(asked::EMERGENCY_STOP, outcome::NOT_REACHED)
                .saying("the controller could not be reached: look at the machine")
        } else if self.engine.busy(machine) {
            Halt::new(asked::EMERGENCY_STOP, outcome::ASKED)
        } else {
            Halt::new(asked::EMERGENCY_STOP, outcome::STOPPED).read_from(evidence::SIMULATOR)
        };
        (halt.of_job(job).latch(self.engine.latched(machine)), done)
    }
}

impl MachinePlugin for LaserPlugin {
    fn kind(&self) -> &'static str {
        "laser"
    }

    fn restore(&self, st: &Arc<AppState>) -> std::io::Result<()> {
        self.engine.restore_latches(&st.cfg.data_dir)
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
            "stop_is": "emergency stop: the job ends at once and the machine is latched until an administrator releases it (POST .../laser/release); on a real controller the feed hold and the soft reset go to it",
            "real_controller": "with laser_grbl_jobs on in server.cfg and grbl_link = tcp, the jobs go to the GRBL controller of the machine: nothing is sent while it is in alarm, not idle or its head is more than 0.1 mm from where the job was analysed (laser_position_changed), the lines go with its receive buffer counted (grbl_rx_buffer_bytes), the first error or alarm ends the job with a feed hold and a soft reset, and every such job starts only with an authorization of its hash; POST .../emergency-stop sends the feed hold and the soft reset at any time",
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

    fn simulated(&self, st: &Arc<AppState>, machine: &str) -> bool {
        // a link to a controller is a real machine, also with the jobs off: the stop and the state go there
        self.config(st, machine).is_ok_and(|cfg| !cfg.grbl_link)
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
                    let mut live = self.engine.adjust_view(machine, &cfg);
                    // the clients know the job by its place in the queue, not by the name the simulator or the controller link gives it
                    if let Some(native) = live["job"].as_str().map(str::to_string) {
                        live["job"] = json!(work_id_of(st, &native));
                    }
                    map.insert("live_adjust".into(), live);
                    map.insert("vector_bridges".into(), json!(cfg.vector_bridges));
                    map.insert("vector_shape".into(), json!(cfg.vector_shape));
                    map.insert(
                        "grbl_jobs".into(),
                        self.links
                            .jobs_view(machine, Self::real(st, &cfg), st.cfg.laser_grbl_jobs),
                    );
                }
                detail
            }
            Err(_) => Value::Null,
        }
    }

    fn start_needs_authorization(&self, st: &Arc<AppState>, machine: &str) -> bool {
        // a machine whose settings cannot be read is not started anyway; asking for the authorization then costs nothing
        self.config(st, machine)
            .map_or(st.cfg.laser_grbl_jobs, |cfg| Self::real(st, &cfg))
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
        let mut prepared = self.engine.prepare(machine, &cfg, request)?;
        if Self::real(st, &cfg) {
            // what goes to the controller before the first line of the job, said in its summary
            prepared.view["modes_set_first"] = json!(MODES);
        }
        Ok(prepared)
    }

    fn start(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()> {
        let cfg = self.config(st, machine)?;
        self.engine.check_start(native_id, &cfg)?;
        if !Self::real(st, &cfg) {
            return self.engine.start(machine, native_id);
        }
        // a job analysed from elsewhere than where the controller says its head is does not go: the server takes that place and the job is prepared again. The link
        // looks again before the first byte, so a head moved after the last report does not get the job either
        let analysed = self.engine.analysed_from(native_id).unwrap_or_default();
        let found = self.links.idle_position(machine, &cfg);
        if let Some(found) = found.filter(|f| !same_place(analysed, *f)) {
            if !self.engine.latched(machine) {
                self.engine.adopt_position(machine, found);
                st.audit.event(
                    "laser_grbl_job",
                    &[
                        ("machine", machine),
                        ("state", "job_refused_position"),
                        ("detail", &moved_detail(analysed, found)),
                    ],
                );
                return Err(crate::laser::position_changed(moved_detail(
                    analysed, found,
                )));
            }
        }
        // the job goes to the real controller: the link sends it at its next turn and the engine follows the lines it answers. The engine takes it first: it is who
        // looks at the latch of an emergency stop, and nothing is handed to the link before it said yes
        let lines = self.engine.start_real(machine, native_id)?;
        if cfg.live_adjust {
            // an override left on the controller from before must not change the power of this job: it starts at 100 percent (nothing is lost when the link is not up yet)
            let _ = self.links.send_realtime(machine, &RESET_OVERRIDES);
        }
        let total = lines.len().to_string();
        // asked again with the jobs of the link in hand: a stop that arrived meanwhile has either latched the machine by now or finds the job there
        let handed = self.links.submit_if(
            machine,
            RealJob::checked(native_id, by, lines, analysed),
            || self.engine.may_send(native_id),
        );
        if let Err(why) = handed {
            self.engine.not_sent(native_id);
            return Err(match why {
                Refused::Busy => PluginError::Busy,
                Refused::Stopped => crate::laser::estop_latched(),
            });
        }
        st.audit.event(
            "laser_grbl_job",
            &[
                ("machine", machine),
                ("state", "job_submitted"),
                ("detail", &format!("{native_id} ({total} lines, by {by})")),
            ],
        );
        Ok(())
    }

    fn pause(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        self.engine.pause(native_id)?;
        if let Some(job) = self.links.job(native_id) {
            job.pause();
        }
        Ok(())
    }

    fn resume(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        self.engine.resume(native_id)?;
        if let Some(job) = self.links.job(native_id) {
            job.resume();
        }
        Ok(())
    }

    fn stop(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()> {
        let on_controller = self
            .links
            .job(native_id)
            .is_some_and(|j| !j.state().finished());
        if !on_controller {
            return self.engine.stop(native_id);
        }
        // the feed hold and the soft reset go to the controller now, not at the next turn of the link; settings that cannot be read do not hold them back
        let cfg = self.config(st, machine).unwrap_or_default();
        let (sent, detail) = self.links.emergency_stop(machine, &cfg);
        self.engine.stop(native_id)?;
        if !sent {
            st.audit.event(
                "laser_emergency_stop",
                &[
                    ("machine", machine),
                    ("by", by),
                    ("job", native_id),
                    ("controller", "not_sent"),
                    ("detail", &detail),
                ],
            );
            return Err(PluginError::Failed(
                "the stop did not reach the controller: use the physical stop".into(),
            ));
        }
        Ok(())
    }

    fn status(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        if let Ok(cfg) = self.config(st, machine) {
            if self.engine.door_opened(native_id, &cfg) && self.links.job(native_id).is_some() {
                self.links.emergency_stop(machine, &cfg);
            }
        }
        self.follow(native_id);
        let status = self.engine.status(native_id);
        // a job that moved the overrides of the controller has ended: they go back to 100 percent
        if self.engine.take_override_reset(native_id) {
            let _ = self.links.send_realtime(machine, &RESET_OVERRIDES);
        }
        status
    }

    fn discard(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str, _by: &str) {
        self.engine.discard(native_id);
    }

    /// The emergency stop of the machine. With a controller, the bytes that went out confirm nothing: `asked`, never `stopped`.
    fn halt(&self, st: &Arc<AppState>, machine: &str, who: &Identity) -> Halt {
        self.stop_now(st, machine, &who.name).0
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
        by: &str,
    ) -> PluginResult<Value> {
        if route == "emergency-stop" {
            // the stop never fails on the settings: it reads them by itself
            let (halt, done) = self.stop_now(st, machine, by);
            return Ok(halt.answer(done));
        }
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
            // a pulse outside a job is a simulation: on a real controller the test fire goes as a job (kind test_fire), checked and authorised like the others
            "laser/test-fire" if Self::real(st, &cfg) => Err(PluginError::Bad(
                "the jobs of this machine go to its real controller: a test fire goes as a job ({\"kind\": \"test_fire\"})".into(),
            )),
            "laser/test-fire" => self.engine.test_fire(machine, &cfg, body),
            "laser/release" => Ok(self.engine.release(machine)),
            "laser/objects" => crate::objects::describe(body, &cfg),
            "laser/objects/check" => crate::objects::check(body, &cfg),
            "laser/adjust" => self.adjust(st, machine, &cfg, body, by),
            _ => Err(PluginError::NotSupported(
                "the machine has no such operation",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ServerConfig;

    #[test]
    fn a_stop_that_cannot_reach_the_controller_is_not_told_as_done() {
        let dir =
            std::env::temp_dir().join(format!("eh3d-server-laser-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let st = AppState::open(ServerConfig {
            data_dir: dir.clone(),
            ..ServerConfig::default()
        })
        .unwrap();
        let plugin = LaserPlugin::default();
        // no link to a controller: the feed hold and the soft reset have nowhere to go
        let cfg = LaserConfig::from_settings(&json!({"interlock_source": "simulator"})).unwrap();
        let prepared = plugin
            .engine
            .prepare(
                "l1",
                &cfg,
                &json!({"kind": "gcode", "text": "M4 S100\nG1 X10 F600\nM5"}),
            )
            .unwrap();
        let lines = plugin.engine.start_real("l1", &prepared.native_id).unwrap();
        plugin
            .links
            .submit("l1", RealJob::new(&prepared.native_id, "juan", lines))
            .unwrap();
        let stopped = plugin.stop(&st, "l1", &prepared.native_id, "juan");
        assert!(stopped.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
