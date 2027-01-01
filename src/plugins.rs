// =============================================================================
// EH3D-SERVER - src/plugins.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The machine plugins: how the server talks to a kind of machine without knowing which.
//!
//! The generic queue of jobs (`/api/v1/work/jobs`, `src/work.rs`) and the stream of events do not know what a drill or a laser is: they ask the **plugin** of the machine to
//! prepare a job from a request, start it, hold it, let it go on, stop it, say how far it is and say what it can do. These plugins come with the server:
//!
//! * `bungard`: the machines the server already runs with DRILLPRO and ROUTEPRO (drilling, routing and free G-code on a node, a GRBL controller or the simulator). It
//!   is an adapter over what the server did before: the old routes (`/api/v1/machines`, `/api/v1/jobs`...) keep working as they were and a job made through the plugin is
//!   the same job in the same book.
//! * `demo`: a machine with no hardware, for the tests of the applications and of the server: a job of `steps` steps, one every `step_ms` milliseconds.
//! * `laser`, `pnp`, `pcb` and `cnc`: the machines of the laser programs, of the pick-and-place program, of the board program and of the G-code machines. They are
//!   simulators: the jobs are checked and run against a model of the machine (`src/laser.rs`, `src/pnp.rs`, `src/pcb.rs`, `src/cnc.rs`) until a real machine is connected
//!   behind the same operations.
//! * `gerber` and `cam`: workers that move nothing and make reports (`src/gerber.rs`, `src/cam.rs`): the reading and checking of Gerber and drill files, and the
//!   G-code for drilling and outlines with the report of a program.
//! * `printer3d`: 3D printers (`src/printer3d.rs`), with the simulator and the drivers `moonraker` and `octoprint`.
//! * `bambu`: Bambu Lab printers whose state the server only READS (`src/plugin_bambu.rs`): no job, no write, one route (`GET .../state`).
//!
//! A plugin is a value of a type that implements [`MachinePlugin`] and is added to [`Registry::standard`]; see `docs/MACHINE_PLUGINS.md`.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eh3d_drillpro::protocol::Transport as _;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::Identity;
use crate::jobs::{new_id, now, JobRecord, JobState};
use crate::machines::{Connection, MachineRecord};
use crate::plan::{self, JobRequest};
use crate::state::{AppState, PauseError, StartError};
use crate::stop_all::{asked, evidence, outcome, Halt};
use crate::sync::Locked;

/// Where a job of the generic queue stands.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum WorkState {
    /// Prepared and waiting for a person to start it.
    Queued,
    Running,
    /// Held by a person, or waiting at a dialog of the machine.
    Paused,
    /// A stop was asked and the machine has not confirmed it: the job stays open (the machine is still taken) and the stop is asked again at every look.
    Stopping,
    Done,
    Failed,
    Cancelled,
}

impl WorkState {
    pub fn name(self) -> &'static str {
        match self {
            WorkState::Queued => "queued",
            WorkState::Running => "running",
            WorkState::Paused => "paused",
            WorkState::Stopping => "stopping",
            WorkState::Done => "done",
            WorkState::Failed => "failed",
            WorkState::Cancelled => "cancelled",
        }
    }

    pub fn finished(self) -> bool {
        matches!(
            self,
            WorkState::Done | WorkState::Failed | WorkState::Cancelled
        )
    }

    /// The machine is taken: running, held or being stopped.
    pub fn active(self) -> bool {
        matches!(
            self,
            WorkState::Running | WorkState::Paused | WorkState::Stopping
        )
    }
}

#[derive(Debug, PartialEq)]
pub enum PluginError {
    UnknownMachine,
    /// The request does not fit what the machine takes.
    Bad(String),
    Busy,
    NotInState,
    NotSupported(&'static str),
    Failed(String),
    /// A refusal that has a code of its own in the catalog of errors (`src/errors.rs`) and what is wrong.
    Coded(&'static str, String),
}

impl PluginError {
    pub fn code(&self) -> &'static str {
        match self {
            PluginError::UnknownMachine => "unknown_machine",
            PluginError::Bad(_) => "bad_plugin_request",
            PluginError::Busy => "machine_busy",
            PluginError::NotInState => "not_in_state",
            PluginError::NotSupported(_) => "not_supported",
            PluginError::Failed(_) => "plugin_failed",
            PluginError::Coded(code, _) => code,
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            PluginError::UnknownMachine => 404,
            PluginError::Bad(_) => 422,
            PluginError::Busy | PluginError::NotInState => 409,
            PluginError::NotSupported(_) => 501,
            PluginError::Failed(_) => 502,
            PluginError::Coded(code, _) => crate::errors::ALL
                .iter()
                .find(|(c, _, _)| c == code)
                .map_or(422, |(_, status, _)| *status),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            PluginError::Bad(why) | PluginError::Failed(why) | PluginError::Coded(_, why) => {
                why.clone()
            }
            PluginError::NotSupported(what) => (*what).to_string(),
            _ => String::new(),
        }
    }
}

pub type PluginResult<T> = Result<T, PluginError>;

/// What a plugin made of a request: the id the job has for the plugin and what a client draws of it.
pub struct Prepared {
    pub native_id: String,
    pub view: Value,
}

/// How a job stands, as the plugin sees it.
pub struct PluginStatus {
    pub state: WorkState,
    pub done: u64,
    pub total: u64,
    pub message: String,
}

/// One machine of a plugin.
pub struct MachineInfo {
    pub id: String,
    pub name: String,
    /// `idle` or `busy`.
    pub state: &'static str,
}

/// A route that a plugin adds under `/api/v1/work/machines/{id}/`: the verb, the path after the id, the least role and the scope it needs. The routes themselves are
/// registered in `src/api_work.rs`; the plugin only does the work (`MachinePlugin::operation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MachineRoute {
    pub method: &'static str,
    pub path: &'static str,
    /// `viewer`, `operator` or `admin`.
    pub role: &'static str,
    pub scope: &'static str,
}

impl MachineRoute {
    pub const fn new(
        method: &'static str,
        path: &'static str,
        role: &'static str,
        scope: &'static str,
    ) -> MachineRoute {
        MachineRoute {
            method,
            path,
            role,
            scope,
        }
    }
}

pub trait MachinePlugin: Send + Sync {
    /// The short name of the kind (`bungard`, `demo`): what `plugin` says in the machines and the jobs.
    fn kind(&self) -> &'static str;

    fn title(&self) -> &'static str;

    /// What the machines of this kind can do: the kinds of request they take and which operations they support.
    fn capabilities(&self) -> Value;

    /// Whether the machines of this kind are made through `/api/v1/work/machines`. `false` when the server has them from somewhere else (the machines of `bungard` are those of `/api/v1/machines`).
    fn manages_machines(&self) -> bool {
        false
    }

    /// Takes up again, when the server starts, what the plugin had left to do when it stopped.
    fn restore(&self, _st: &Arc<AppState>) -> std::io::Result<()> {
        Ok(())
    }

    /// Checks the settings of a machine of this kind that is made or changed.
    fn check_settings(&self, _settings: &Value) -> PluginResult<()> {
        Ok(())
    }

    /// The machines of this kind.
    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo>;

    /// What a client sees of a machine besides its state (for a laser: whether an emergency stop latched it, the power limits in force). `null` when there is nothing to add.
    fn detail(&self, _st: &Arc<AppState>, _machine: &str) -> Value {
        Value::Null
    }

    /// Whether what this machine does happens only in a model of it, with the connection it has now. A plugin with a link to a real machine answers `false`
    /// while the machine uses it. It says nothing of how proven the program is (that is `evidence`).
    fn simulated(&self, _st: &Arc<AppState>, _machine: &str) -> bool {
        true
    }

    /// The machines of this kind as entries of the list of the printers (`GET /api/v1/printers`), marked `"origin": "machine"`, made from what the server already has:
    /// no source is read and nothing is connected to. None for a plugin whose machines are not in that list.
    fn printer_entries(
        &self,
        _st: &Arc<AppState>,
        _now: std::time::Instant,
        _stale: std::time::Duration,
    ) -> Vec<Value> {
        Vec::new()
    }

    /// The routes under `/api/v1/work/machines/{id}/` this plugin answers besides the generic ones.
    /// Whether a job of this kind is stopped when the server stops. A printer that runs its program by itself goes on.
    fn stops_at_shutdown(&self) -> bool {
        true
    }

    /// Looks, now and then, for heaters of the machines of the kind that were left hot with no job, and switches them off after `after` (`None`: the switch
    /// is off). Nothing to do for a kind that heats nothing by itself.
    fn idle_heaters(
        &self,
        _st: &Arc<AppState>,
        _after: Option<std::time::Duration>,
        _now: std::time::Instant,
    ) {
    }

    fn routes(&self) -> &'static [MachineRoute] {
        &[]
    }

    /// Does one of its [`routes`](MachinePlugin::routes) on a machine: `route` is the path after the id, `body` the JSON of the request (`null` for a read), `by` the name of
    /// the caller. The role and the scope were checked by the route.
    fn operation(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _route: &str,
        _body: &Value,
        _by: &str,
    ) -> PluginResult<Value> {
        Err(PluginError::NotSupported(
            "the machine has no such operation",
        ))
    }

    /// Brings one file of the storage of the machine itself into memory, read only (`GET .../bambu/files/{name}`): the answer is bytes, so it is not an
    /// [`operation`](MachinePlugin::operation). The role and the scope were checked by the route. `by` is the name of the caller.
    fn machine_file(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _name: &str,
        _by: &str,
    ) -> PluginResult<Vec<u8>> {
        Err(PluginError::NotSupported(
            "the machine has no such operation",
        ))
    }

    /// Whether the next queued job of a machine that is free starts by itself. `false` unless the machine was set to (a safety switch, off by default).
    fn auto_start(&self, _st: &Arc<AppState>, _machine: &str) -> bool {
        false
    }

    /// Whether a job of the machine starts only with an authorization of its present hash (`POST /api/v1/work/jobs/{id}/authorize`), whatever
    /// `work_require_authorization` says: a person confirms apart what goes to a real machine. `false` unless the plugin says so (a laser whose jobs go to its
    /// GRBL controller, `laser_grbl_jobs`).
    fn start_needs_authorization(&self, _st: &Arc<AppState>, _machine: &str) -> bool {
        false
    }

    /// Whether the machine is set so that a program file from a phone can be checked against it. `false` for every kind that takes none.
    fn phone_file_ready(&self, _st: &Arc<AppState>, _machine: &str) -> bool {
        false
    }

    /// What the settings of the machine add to the short list of a program file from a phone (nothing for a kind that gives the server no more to judge with).
    fn phone_file_extras(&self, _st: &Arc<AppState>, _machine: &str) -> crate::phone_files::Extras {
        crate::phone_files::Extras::default()
    }

    /// The checks of a program file from a phone that are stricter than the ones of every job of the machine.
    fn phone_file_check(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        _text: &str,
    ) -> PluginResult<()> {
        Err(PluginError::NotSupported(
            "the machine takes no file from a phone",
        ))
    }

    /// Checks a request and makes a job ready for `machine`; nothing moves.
    fn prepare(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        request: &Value,
        by: &str,
    ) -> PluginResult<Prepared>;

    fn start(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()>;

    fn pause(&self, st: &Arc<AppState>, machine: &str, native_id: &str) -> PluginResult<()>;

    /// Whether a pause this job accepted holds it only later: the queue then does not say `paused` until the machine's status does.
    fn holds_later(&self, _st: &Arc<AppState>, _native_id: &str) -> bool {
        false
    }

    fn resume(&self, st: &Arc<AppState>, machine: &str, native_id: &str) -> PluginResult<()>;

    /// Stops a running or held job at once.
    fn stop(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()>;

    fn status(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus>;

    /// A job that was prepared and will not start: the plugin lets go of what it kept for it.
    fn discard(&self, st: &Arc<AppState>, machine: &str, native_id: &str, by: &str);

    /// Whether the machines of this kind can move or heat. `false` for the stations that only read files and make reports: the stop of every machine leaves them alone.
    fn moves(&self) -> bool {
        true
    }

    /// The stop of one machine as part of the stop of every machine (`src/stop_all.rs`). This is the one of a kind with no emergency stop of its own: the active job
    /// is stopped, and it counts as stopped only when the plugin is a simulator and then says that the job is over.
    fn halt(&self, st: &Arc<AppState>, machine: &str, who: &Identity) -> Halt {
        let simulator = self.kind() == "demo" || self.capabilities()["evidence"] == "simulator";
        crate::stop_all::halt_by_job(st, machine, who, simulator, &|native| {
            self.status(st, machine, native)
        })
    }

    /// What is told of this machine when `halt` did not answer in time: what was being asked, the job that was active on it before the stop and, where it can be
    /// read without waiting, whether it is latched. It must never block: the thread that stops the machine may still hold its locks.
    fn unanswered(&self, _st: &Arc<AppState>, _machine: &str, job: Option<String>) -> Halt {
        let sent = if job.is_some() {
            crate::stop_all::asked::STOP_JOB
        } else {
            crate::stop_all::asked::NONE
        };
        Halt::new(sent, crate::stop_all::outcome::NO_ANSWER).of_job(job)
    }
}

/// The settings of a machine that was made through `/api/v1/work/machines` for the plugin `kind`.
pub(crate) fn work_machine_settings(
    st: &Arc<AppState>,
    machine: &str,
    kind: &str,
) -> Option<Value> {
    let book = st.work.machines.locked();
    book.get(machine)
        .filter(|m| m.plugin == kind)
        .map(|m| m.settings.clone())
}

/// The id and the name of every machine made for the plugin `kind`.
pub(crate) fn work_machine_ids(st: &Arc<AppState>, kind: &str) -> Vec<(String, String)> {
    st.work
        .machines
        .locked()
        .list()
        .iter()
        .filter(|m| m.plugin == kind)
        .map(|m| (m.id.clone(), m.name.clone()))
        .collect()
}

/// Whether the jobs of the plugin `kind` live in memory only: a job of such a plugin that was open when the server stopped is marked as failed.
pub fn in_memory(kind: &str) -> bool {
    matches!(
        kind,
        "demo"
            | "laser"
            | "pnp"
            | "pcb"
            | "cnc"
            | "gerber"
            | "cam"
            | "printer3d"
            | "vision"
            | "cad"
            | "bambu"
    )
}

/// The plugins of this server, by the name of their kind.
pub struct Registry {
    plugins: Vec<Arc<dyn MachinePlugin>>,
}

impl Registry {
    pub fn standard() -> Registry {
        Registry {
            plugins: vec![
                Arc::new(BungardPlugin),
                Arc::new(DemoPlugin::default()),
                Arc::new(crate::plugin_laser::LaserPlugin::default()),
                Arc::new(crate::plugin_pnp::PnpPlugin::default()),
                Arc::new(crate::plugin_pcb::PcbPlugin::default()),
                Arc::new(crate::plugin_cnc::CncPlugin::default()),
                Arc::new(crate::plugin_gerber::GerberPlugin::default()),
                Arc::new(crate::plugin_cam::CamPlugin::default()),
                Arc::new(crate::plugin_printer3d::Printer3dPlugin::default()),
                Arc::new(crate::plugin_vision::VisionPlugin::default()),
                Arc::new(crate::plugin_cad::CadPlugin::default()),
                Arc::new(crate::plugin_bambu::BambuPlugin::default()),
            ],
        }
    }

    pub fn get(&self, kind: &str) -> Option<Arc<dyn MachinePlugin>> {
        self.plugins.iter().find(|p| p.kind() == kind).cloned()
    }

    pub fn all(&self) -> &[Arc<dyn MachinePlugin>] {
        &self.plugins
    }
}

// ---- bungard ------------------------------------------------------------------------------------------------------------------------

/// The machines of DRILLPRO and ROUTEPRO: an adapter over the jobs and the machines the server already has.
pub struct BungardPlugin;

fn start_error(e: StartError) -> PluginError {
    match e {
        StartError::UnknownJob => PluginError::Bad("the job is not there".into()),
        StartError::UnknownMachine => PluginError::UnknownMachine,
        StartError::NotReady => PluginError::NotInState,
        StartError::MachineBusy | StartError::UpdatePending => PluginError::Busy,
        StartError::Plan(code, detail) => PluginError::Bad(format!("{code}: {detail}")),
    }
}

fn pause_error(e: PauseError) -> PluginError {
    match e {
        PauseError::UnknownJob => PluginError::Bad("the job is not there".into()),
        PauseError::NotPausable => {
            PluginError::NotSupported("this job cannot be held; stop it with cancel")
        }
        PauseError::NotInState => PluginError::NotInState,
    }
}

impl MachinePlugin for BungardPlugin {
    fn kind(&self) -> &'static str {
        "bungard"
    }

    fn title(&self) -> &'static str {
        "Bungard drilling and routing machines (DRILLPRO, ROUTEPRO and free G-code)"
    }

    fn capabilities(&self) -> Value {
        json!({
            "requests": ["drill", "route", "gcode"],
            // G-code where it is; a drilling or routing job at the end of a hole or path
            "pause": "all",
            "confirm": true,
            "stop": true,
            "progress": "items",
            "old_routes": "/api/v1/machines and /api/v1/jobs",
        })
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        let ids: Vec<(String, String)> = st
            .machines
            .locked()
            .list()
            .iter()
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        let jobs = st.jobs.locked();
        ids.into_iter()
            .map(|(id, name)| {
                let busy = jobs.active_on(&id).is_some();
                MachineInfo {
                    id,
                    name,
                    state: if busy { "busy" } else { "idle" },
                }
            })
            .collect()
    }

    fn prepare(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        request: &Value,
        by: &str,
    ) -> PluginResult<Prepared> {
        let record = st
            .machines
            .locked()
            .get(machine)
            .cloned()
            .ok_or(PluginError::UnknownMachine)?;
        let parsed: JobRequest =
            serde_json::from_value(request.clone()).map_err(|e| PluginError::Bad(e.to_string()))?;
        let name = parsed.name().map(str::to_string);
        let planned = plan::plan(&record, &parsed)
            .map_err(|e| PluginError::Bad(format!("{}: {}", e.code, e.detail)))?;
        let view = planned.view;
        let job = JobRecord {
            id: new_id(),
            machine: record.id.clone(),
            name: name
                .filter(|n| !n.trim().is_empty())
                .unwrap_or_else(|| "job".into()),
            kind: view.kind.clone(),
            state: JobState::Ready,
            created: now(),
            started: None,
            finished: None,
            by: by.to_string(),
            started_by: String::new(),
            stopped_by: String::new(),
            items_total: view.items,
            items_done: 0,
            holes_total: match view.kind.as_str() {
                "drill" => view.holes.len(),
                "route" => view.paths.len(),
                _ => 0,
            },
            holes_done: 0,
            line: 0,
            message: String::new(),
            pause: None,
            request: request.clone(),
            resumed_from: String::new(),
            stop: None,
            resume_at_mm: None,
            view,
        };
        let shown = job.summary();
        let native_id = job.id.clone();
        st.publish_job(&job);
        st.jobs.locked().add(job);
        Ok(Prepared {
            native_id,
            view: shown,
        })
    }

    fn start(
        &self,
        st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()> {
        st.start_job(native_id, by).map_err(start_error)
    }

    fn pause(&self, st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        st.pause_job(native_id).map_err(pause_error)
    }

    fn holds_later(&self, st: &Arc<AppState>, native_id: &str) -> bool {
        st.jobs
            .locked()
            .get(native_id)
            .is_some_and(|job| job.kind != "gcode")
    }

    fn resume(&self, st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        st.resume_job(native_id).map_err(pause_error)
    }

    fn stop(
        &self,
        st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
        by: &str,
    ) -> PluginResult<()> {
        if st.cancel_job(native_id, by) {
            Ok(())
        } else {
            Err(PluginError::NotInState)
        }
    }

    fn status(
        &self,
        st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        let jobs = st.jobs.locked();
        let job = jobs.get(native_id).ok_or_else(|| {
            PluginError::Failed("the job is no longer in the book of jobs".into())
        })?;
        let held = job.pause.as_ref().is_some_and(|p| p.kind == "hold");
        let (state, message) = match job.state {
            JobState::Ready => (WorkState::Queued, String::new()),
            JobState::Connecting | JobState::Running => (WorkState::Running, String::new()),
            JobState::WaitingOperator if held => (WorkState::Paused, "held".to_string()),
            JobState::WaitingOperator => (
                WorkState::Running,
                job.pause
                    .as_ref()
                    .map(|p| format!("waiting for the operator ({})", p.kind))
                    .unwrap_or_default(),
            ),
            JobState::Done => (WorkState::Done, String::new()),
            JobState::Cancelled => (WorkState::Cancelled, job.message.clone()),
            JobState::Failed => (WorkState::Failed, job.message.clone()),
        };
        Ok(PluginStatus {
            state,
            done: job.items_done as u64,
            total: job.items_total as u64,
            message,
        })
    }

    fn discard(&self, st: &Arc<AppState>, _machine: &str, native_id: &str, by: &str) {
        // a job that is only ready is cancelled where it stands
        let _ = st.cancel_job(native_id, by);
    }

    /// The stop of the machine (`POST /api/v1/machines/{id}/stop`), and then the job is waited for: only a GRBL controller that said it stands still, or the simulator,
    /// makes it `stopped`. A node is told and the server has nothing that says its motors stand.
    fn halt(&self, st: &Arc<AppState>, machine: &str, who: &Identity) -> Halt {
        let order = MachineStop::order(st, machine, &who.name);
        let end = Instant::now() + Duration::from_secs(st.cfg.grbl_stop_wait_s + 5);
        loop {
            if let Some(halt) = order.read(st, Instant::now() >= end) {
                return halt;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

/// A stop sent to a machine of the list of the server, and what can be read of how it ended. Sending and reading are apart so that the order leaves at once, on the
/// thread that asks, and whoever asks chooses how long to wait for the confirmation.
pub struct MachineStop {
    connection: Option<Connection>,
    /// The job that was active and whether the order could be applied to it.
    job: Option<(String, bool)>,
    /// With no job on a real machine: how the stop sent to its controller anyway ended, once it has.
    alone: Option<Receiver<Result<(), String>>>,
}

impl MachineStop {
    /// Sends the stop.
    pub fn order(st: &AppState, machine: &str, by: &str) -> MachineStop {
        let record = st.machines.locked().get(machine).cloned();
        let connection = record.as_ref().map(|m| m.connection.clone());
        let job = st.stop_machine(machine, by);
        // no job of this server does not mean that nothing turns or moves: a node and a GRBL controller are told all the same
        let alone = match record {
            Some(record) if job.is_none() && record.connection != Connection::Demo => {
                Some(send_stop_alone(record))
            }
            _ => None,
        };
        MachineStop {
            connection,
            job,
            alone,
        }
    }

    /// How the stop ended: `None` while the job has not ended and `last` is false, so that the caller looks again.
    pub fn read(&self, st: &AppState, last: bool) -> Option<Halt> {
        let Some((id, taken)) = &self.job else {
            let Some(alone) = &self.alone else {
                return Some(Halt::new(asked::NONE, outcome::IDLE));
            };
            let halt = |outcome| Halt::new(asked::EMERGENCY_STOP, outcome);
            return match alone.try_recv() {
                Ok(Ok(())) => Some(halt(outcome::ASKED).saying(
                    "this server has no job on the machine: the stop was sent to its controller and nothing was read back",
                )),
                Ok(Err(why)) => Some(halt(outcome::NOT_REACHED).saying(format!(
                    "this server has no job on the machine and its controller could not be told to stop: {why}"
                ))),
                Err(TryRecvError::Empty) if !last => None,
                Err(TryRecvError::Empty) => Some(
                    halt(outcome::NO_ANSWER)
                        .saying("no answer in time: the stop may still be on its way; look at the machine"),
                ),
                Err(TryRecvError::Disconnected) => {
                    Some(halt(outcome::ERROR).saying("the stop failed in the server: look at the machine"))
                }
            };
        };
        let job = st.jobs.locked().get(id).cloned();
        let ended = job.as_ref().is_none_or(|j| j.state.finished());
        if !ended && !*taken {
            return Some(
                Halt::new(asked::STOP_JOB, outcome::ERROR)
                    .of_job(Some(id.clone()))
                    .saying("the stop could not be applied to the job: look at the machine"),
            );
        }
        if !ended && !last {
            return None;
        }
        let halt = match job.filter(|j| j.state.finished()) {
            None => Halt::new(asked::STOP_JOB, outcome::ASKED).saying("the job has not ended yet"),
            Some(job) => match (&self.connection, job.stop) {
                (Some(Connection::Demo), _) => {
                    Halt::new(asked::STOP_JOB, outcome::STOPPED).read_from(evidence::SIMULATOR)
                }
                (Some(Connection::Grbl { .. }), Some(stop)) if stop.known => {
                    Halt::new(asked::STOP_JOB, outcome::STOPPED).read_from(evidence::CONTROLLER)
                }
                (Some(Connection::Grbl { .. }), Some(stop))
                    if stop.why.starts_with(crate::emergency::HOLD_NOT_WRITTEN) =>
                {
                    Halt::new(asked::STOP_JOB, outcome::NOT_REACHED).saying(stop.why)
                }
                (Some(Connection::Grbl { .. }), stop) => Halt::new(asked::STOP_JOB, outcome::ASKED)
                    .saying(stop.map(|s| s.why).unwrap_or(job.message)),
                _ => Halt::new(asked::STOP_JOB, outcome::ASKED).saying(job.message),
            },
        };
        Some(halt.of_job(Some(id.clone())))
    }
}

/// How long the link to a node is left open after the order, so that closing it does not throw the order away.
const ORDER_LINGER: Duration = Duration::from_millis(200);

/// Sends the stop to a machine that has no job of this server, on a thread of its own so that the caller is not held.
fn send_stop_alone(record: MachineRecord) -> Receiver<Result<(), String>> {
    let (told, heard) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("stop-alone".into())
        .spawn(move || {
            let _ = told.send(stop_alone(&record));
        });
    if let Err(e) = spawned {
        // the channel is closed with nothing in it, which the reader tells as an error
        eprintln!("eh3d-server: a thread of the stop of a machine did not start ({e})");
    }
    heard
}

fn stop_alone(record: &MachineRecord) -> Result<(), String> {
    match &record.connection {
        Connection::Demo => Ok(()),
        Connection::Node { .. } => {
            let config = record.connection_config().map_err(|e| format!("{e:?}"))?;
            let mut link = config.open().map_err(|e| e.to_string())?;
            link.abort_link().map_err(|e| e.to_string())?;
            std::thread::sleep(ORDER_LINGER);
            // what the node sent meanwhile is read, so that the link is not closed with it pending
            let _ = link.status();
            Ok(())
        }
        Connection::Grbl { port, baud } => stop_alone_grbl(port, *baud),
    }
}

/// The feed hold and the soft reset (which stops the spindle and the coolant) on the port of a GRBL controller.
#[cfg(feature = "serial")]
fn stop_alone_grbl(port: &str, baud: u32) -> Result<(), String> {
    use eh3d_controller::grbl::LineTransport;
    let mut link = eh3d_controller::serial::SerialTransport::open(port, baud)
        .map_err(|e| format!("{port}: {e}"))?;
    link.write_all(&crate::emergency::REAL_TIME_HOLD)
        .and_then(|()| link.write_all(&crate::emergency::REAL_TIME_RESET))
        .map_err(|e| format!("{port}: {e}"))
}

#[cfg(not(feature = "serial"))]
fn stop_alone_grbl(port: &str, _baud: u32) -> Result<(), String> {
    Err(format!(
        "{port}: this server was built without serial port support (build it with --features serial)"
    ))
}

// ---- demo ---------------------------------------------------------------------------------------------------------------------------

/// The longest job of the demo machine, in steps.
const DEMO_MAX_STEPS: u64 = 100_000;
/// The longest step of the demo machine, in milliseconds (an hour: a test that wants a job that does not finish).
const DEMO_MAX_STEP_MS: u64 = 3_600_000;

struct DemoJob {
    machine: String,
    steps: u64,
    step_ms: u64,
    state: WorkState,
    /// The milliseconds it ran before the last hold.
    ran_ms: u64,
    since: Option<Instant>,
}

impl DemoJob {
    fn elapsed_ms(&self) -> u64 {
        self.ran_ms
            + self.since.map_or(0, |t| {
                t.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
            })
    }

    fn done(&self) -> u64 {
        if self.state == WorkState::Queued {
            0
        } else {
            self.elapsed_ms()
                .checked_div(self.step_ms)
                .map_or(self.steps, |q| q.min(self.steps))
        }
    }
}

/// A machine with no hardware. Its jobs are `{"kind": "demo", "steps": 10}`; the machine has `step_ms` in its settings (20 by default).
#[derive(Default)]
pub struct DemoPlugin {
    jobs: Mutex<HashMap<String, DemoJob>>,
}

impl DemoPlugin {
    fn step_ms_of(st: &Arc<AppState>, machine: &str) -> Option<u64> {
        let book = st.work.machines.locked();
        let found = book.get(machine).filter(|m| m.plugin == "demo")?;
        Some(
            found
                .settings
                .get("step_ms")
                .and_then(Value::as_u64)
                .unwrap_or(20)
                .min(DEMO_MAX_STEP_MS),
        )
    }
}

impl MachinePlugin for DemoPlugin {
    fn kind(&self) -> &'static str {
        "demo"
    }

    fn title(&self) -> &'static str {
        "A machine with no hardware, for tests and demonstrations"
    }

    fn capabilities(&self) -> Value {
        json!({
            "requests": ["demo"],
            "pause": "all",
            "confirm": false,
            "stop": true,
            "progress": "steps",
            "settings": { "step_ms": "milliseconds per step, 0 to 3600000 (20 by default)" },
            "limits": { "steps": DEMO_MAX_STEPS },
        })
    }

    fn manages_machines(&self) -> bool {
        true
    }

    fn check_settings(&self, settings: &Value) -> PluginResult<()> {
        match settings.get("step_ms") {
            None => Ok(()),
            Some(v) if v.as_u64().is_some_and(|n| n <= DEMO_MAX_STEP_MS) => Ok(()),
            Some(_) => Err(PluginError::Bad(format!(
                "step_ms is a whole number from 0 to {DEMO_MAX_STEP_MS}"
            ))),
        }
    }

    fn machines(&self, st: &Arc<AppState>) -> Vec<MachineInfo> {
        let list: Vec<(String, String)> = st
            .work
            .machines
            .locked()
            .list()
            .iter()
            .filter(|m| m.plugin == "demo")
            .map(|m| (m.id.clone(), m.name.clone()))
            .collect();
        let jobs = self.jobs.locked();
        list.into_iter()
            .map(|(id, name)| {
                let busy = jobs.values().any(|j| j.machine == id && j.state.active());
                MachineInfo {
                    id,
                    name,
                    state: if busy { "busy" } else { "idle" },
                }
            })
            .collect()
    }

    fn prepare(
        &self,
        st: &Arc<AppState>,
        machine: &str,
        request: &Value,
        _by: &str,
    ) -> PluginResult<Prepared> {
        let step_ms = Self::step_ms_of(st, machine).ok_or(PluginError::UnknownMachine)?;
        if request.get("kind").and_then(Value::as_str) != Some("demo") {
            return Err(PluginError::Bad(
                "the request has to be {\"kind\": \"demo\", \"steps\": N}".into(),
            ));
        }
        let steps = match request.get("steps") {
            None => 10,
            Some(v) => v
                .as_u64()
                .filter(|n| (1..=DEMO_MAX_STEPS).contains(n))
                .ok_or_else(|| {
                    PluginError::Bad(format!(
                        "steps is a whole number from 1 to {DEMO_MAX_STEPS}"
                    ))
                })?,
        };
        let native_id = crate::ids::new(crate::ids::Kind::Work);
        self.jobs.locked().insert(
            native_id.clone(),
            DemoJob {
                machine: machine.to_string(),
                steps,
                step_ms,
                state: WorkState::Queued,
                ran_ms: 0,
                since: None,
            },
        );
        Ok(Prepared {
            native_id,
            view: json!({
                "kind": "demo", "steps": steps, "step_ms": step_ms,
                "estimate_s": (steps * step_ms) as f64 / 1000.0,
            }),
        })
    }

    fn start(
        &self,
        _st: &Arc<AppState>,
        machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        if jobs
            .values()
            .any(|j| j.machine == machine && j.state.active())
        {
            return Err(PluginError::Busy);
        }
        let job = jobs
            .get_mut(native_id)
            .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
        if job.state != WorkState::Queued {
            return Err(PluginError::NotInState);
        }
        job.state = WorkState::Running;
        job.since = Some(Instant::now());
        Ok(())
    }

    fn pause(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs
            .get_mut(native_id)
            .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
        if job.state != WorkState::Running {
            return Err(PluginError::NotInState);
        }
        job.ran_ms = job.elapsed_ms();
        job.since = None;
        job.state = WorkState::Paused;
        Ok(())
    }

    fn resume(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs
            .get_mut(native_id)
            .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
        if job.state != WorkState::Paused {
            return Err(PluginError::NotInState);
        }
        job.since = Some(Instant::now());
        job.state = WorkState::Running;
        Ok(())
    }

    fn stop(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
        _by: &str,
    ) -> PluginResult<()> {
        let mut jobs = self.jobs.locked();
        let job = jobs
            .get_mut(native_id)
            .ok_or_else(|| PluginError::Bad("the job is not there".into()))?;
        if !job.state.active() {
            return Err(PluginError::NotInState);
        }
        job.ran_ms = job.elapsed_ms();
        job.since = None;
        job.state = WorkState::Cancelled;
        Ok(())
    }

    fn status(
        &self,
        _st: &Arc<AppState>,
        _machine: &str,
        native_id: &str,
    ) -> PluginResult<PluginStatus> {
        let mut jobs = self.jobs.locked();
        let job = jobs.get_mut(native_id).ok_or_else(|| {
            PluginError::Failed("the demo machine lost the job (the server restarted)".into())
        })?;
        if job.state == WorkState::Running && job.done() >= job.steps {
            job.ran_ms = job.elapsed_ms();
            job.since = None;
            job.state = WorkState::Done;
        }
        Ok(PluginStatus {
            state: job.state,
            done: job.done(),
            total: job.steps,
            message: String::new(),
        })
    }

    fn discard(&self, _st: &Arc<AppState>, _machine: &str, native_id: &str, _by: &str) {
        self.jobs.locked().remove(native_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_demo_job_counts_its_steps_from_the_clock_and_stops_counting_while_held() {
        let mut job = DemoJob {
            machine: "m".into(),
            steps: 10,
            step_ms: 1000,
            state: WorkState::Queued,
            ran_ms: 0,
            since: None,
        };
        assert_eq!(job.done(), 0);
        job.state = WorkState::Running;
        job.ran_ms = 3500;
        assert_eq!(job.done(), 3);
        // held: the time that ran is kept, the clock is not running
        job.state = WorkState::Paused;
        assert_eq!(job.done(), 3);
        job.ran_ms = 99_000;
        assert_eq!(job.done(), 10);
        // no wait per step: it is done as soon as it runs
        job.step_ms = 0;
        job.ran_ms = 0;
        job.state = WorkState::Running;
        assert_eq!(job.done(), 10);
    }

    #[test]
    fn the_states_say_which_are_finished_and_which_hold_the_machine() {
        for (s, finished, active) in [
            (WorkState::Queued, false, false),
            (WorkState::Running, false, true),
            (WorkState::Paused, false, true),
            (WorkState::Done, true, false),
            (WorkState::Failed, true, false),
            (WorkState::Cancelled, true, false),
        ] {
            assert_eq!(
                (s.finished(), s.active()),
                (finished, active),
                "{}",
                s.name()
            );
        }
    }

    #[test]
    fn the_registry_has_the_plugins() {
        let r = Registry::standard();
        assert!(r.get("bungard").is_some());
        assert!(r.get("demo").is_some());
        for kind in [
            "laser",
            "pnp",
            "pcb",
            "cnc",
            "gerber",
            "cam",
            "printer3d",
            "vision",
            "cad",
            "bambu",
        ] {
            assert!(r.get(kind).is_some(), "{kind}");
            assert!(in_memory(kind));
            assert!(r.get(kind).unwrap().manages_machines());
        }
        assert!(!in_memory("bungard"));
        assert!(r.get("nothing").is_none());
        assert_eq!(r.all().len(), 12);
    }
}
