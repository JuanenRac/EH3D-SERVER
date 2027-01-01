// =============================================================================
// EH3D-SERVER - src/work.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The generic work of the machines: the machines of the plugins, the queue of jobs with its history, and the notifications.
//!
//! A **job** of the generic queue is made from a request that the plugin of the machine checked (`POST /api/v1/work/jobs`): it is `queued` until a person starts it, then
//! `running`, maybe `paused`, and ends `done`, `failed` or `cancelled`. Every change of state is kept in the **history** of the job, told on the stream of events and, when
//! it needs a person (the job ended, failed or waits at a dialog of the machine), turned into a **notification** for its owner. The state of a job that runs is read from the
//! plugin every half second by a thread of the server, and again whenever somebody asks for it.
//!
//! The jobs and the machines of the plugins are kept in the data folder (`work-jobs.json`, `work-machines.json`); the notifications are not (they are for the people who
//! are there). A job of a plugin that lives in memory (`demo`, `laser`, `pnp`, `pcb`, `cnc`, `gerber`, `cam`, `printer3d`) that was not finished when the server stopped is marked as failed.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::{Identity, Role};
use crate::config::ServerConfig;
use crate::feed::{FeedEvent, Visibility};
use crate::ids::{self, Kind};
use crate::jobs::now;
use crate::plugins::{PluginError, PluginStatus, WorkState};
use crate::state::AppState;
use crate::store;
use crate::sync::Locked;

/// The biggest artifact a job request may bring in by naming it (as text), in bytes.
const MAX_ARTIFACT_TEXT: u64 = 64 * 1024 * 1024;

/// The longest history a job keeps.
const MAX_HISTORY: usize = 200;

#[derive(Debug, PartialEq)]
pub enum WError {
    /// A job of a plugin that asks for the authorization of its hash has none (`work_require_authorization`).
    AuthorizationRequired,
    /// The hash a person authorised, or the start names, is not the hash of the job as it is.
    StaleAuthorization,
    BadId,
    BadName,
    BadSettings,
    UnknownPlugin,
    MachineExists,
    UnknownMachine,
    UnknownJob,
    NotReady,
    NotCancellable,
    JobActive,
    QueueFull,
    MachineBusy,
    NotInState,
    /// An update that restarts the server is waiting or running: a job prepared or started now would be stopped by the restart.
    UpdatePending,
    /// The artifact a job names belongs to a withdrawn revision.
    RevisionWithdrawn,
    Storage,
}

impl WError {
    pub fn code(&self) -> &'static str {
        match self {
            WError::AuthorizationRequired => "authorization_required",
            WError::StaleAuthorization => "stale_authorization",
            WError::BadId => "bad_id",
            WError::BadName => "bad_name",
            WError::BadSettings => "bad_plugin_request",
            WError::UnknownPlugin => "unknown_plugin",
            WError::MachineExists => "machine_exists",
            WError::UnknownMachine => "unknown_machine",
            WError::UnknownJob => "unknown_job",
            WError::NotReady => "not_ready",
            WError::NotCancellable => "not_cancellable",
            WError::JobActive => "job_active",
            WError::QueueFull => "queue_full",
            WError::MachineBusy => "machine_busy",
            WError::NotInState => "not_in_state",
            WError::UpdatePending => "update_pending",
            WError::RevisionWithdrawn => "revision_withdrawn",
            WError::Storage => "storage",
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            WError::BadId | WError::BadName | WError::BadSettings | WError::UnknownPlugin => 422,
            WError::UnknownMachine | WError::UnknownJob => 404,
            WError::QueueFull => 429,
            WError::Storage => 500,
            _ => 409,
        }
    }

    pub fn detail(&self) -> String {
        match self {
            WError::BadSettings => "settings is an object".into(),
            _ => String::new(),
        }
    }
}

/// Why an operation of the generic work was refused: by the server or by the plugin.
#[derive(Debug, PartialEq)]
pub enum Fail {
    Work(WError),
    Plugin(PluginError),
}

impl From<WError> for Fail {
    fn from(e: WError) -> Self {
        Fail::Work(e)
    }
}

impl From<PluginError> for Fail {
    fn from(e: PluginError) -> Self {
        Fail::Plugin(e)
    }
}

impl Fail {
    pub fn code(&self) -> &'static str {
        match self {
            Fail::Work(e) => e.code(),
            Fail::Plugin(e) => e.code(),
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            Fail::Work(e) => e.status(),
            Fail::Plugin(e) => e.status(),
        }
    }

    pub fn detail(&self) -> String {
        match self {
            Fail::Work(e) => e.detail(),
            Fail::Plugin(e) => e.detail(),
        }
    }
}

// ---- the machines of the plugins ------------------------------------------------------------------------------------------------------

/// A machine that was made through the API for a plugin that keeps its machines here (`demo`, `laser`, `pnp`, `pcb`). The machines of `bungard` are those of `/api/v1/machines`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WorkMachine {
    pub id: String,
    pub name: String,
    pub plugin: String,
    #[serde(default)]
    pub settings: Value,
    pub created: u64,
}

impl WorkMachine {
    pub fn view(&self) -> Value {
        json!({
            "id": self.id, "name": self.name, "plugin": self.plugin,
            "settings": crate::secrets::mask_settings(&self.settings), "created": self.created,
        })
    }
}

pub struct MachineBook {
    path: PathBuf,
    list: Vec<WorkMachine>,
}

impl MachineBook {
    pub fn open(dir: &Path) -> io::Result<MachineBook> {
        let path = dir.join("work-machines.json");
        let list = store::read_json(&path)?.unwrap_or_default();
        Ok(MachineBook { path, list })
    }

    fn save(&self) -> Result<(), WError> {
        store::write_json(&self.path, &self.list).map_err(|_| WError::Storage)
    }

    pub fn list(&self) -> &[WorkMachine] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&WorkMachine> {
        self.list.iter().find(|m| m.id == id)
    }

    pub fn add(&mut self, machine: WorkMachine) -> Result<(), WError> {
        if self.get(&machine.id).is_some() {
            return Err(WError::MachineExists);
        }
        self.list.push(machine);
        self.save()
    }

    pub fn edit(
        &mut self,
        id: &str,
        name: Option<String>,
        settings: Option<Value>,
    ) -> Result<WorkMachine, WError> {
        let m = self
            .list
            .iter_mut()
            .find(|m| m.id == id)
            .ok_or(WError::UnknownMachine)?;
        if let Some(name) = name {
            m.name = name;
        }
        if let Some(settings) = settings {
            m.settings = settings;
        }
        let out = m.clone();
        self.save()?;
        Ok(out)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), WError> {
        let before = self.list.len();
        self.list.retain(|m| m.id != id);
        if self.list.len() == before {
            return Err(WError::UnknownMachine);
        }
        self.save()
    }
}

// ---- the queue --------------------------------------------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct HistoryEntry {
    pub at: u64,
    pub state: WorkState,
    /// Who made the change: a person, or `machine` when the plugin said so.
    pub by: String,
    pub note: String,
}

/// The authorization of a job: who authorised it, when, and the hash they authorised.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WorkAuthorization {
    pub by: String,
    pub at: u64,
    pub toolpath_sha256: String,
}

/// The plugins whose jobs start only with an authorization while `work_require_authorization` is on: the ones that move or burn something.
pub const AUTHORIZED_PLUGINS: [&str; 3] = ["laser", "pnp", "cnc"];

/// The hash of what a job will do: SHA-256 of the plugin, the machine and the request as the server resolved it (a named artifact is already its text), with the keys of
/// every object in order, so that the same job always gives the same hash.
pub fn toolpath_hash(plugin: &str, machine: &str, request: &Value) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(plugin.as_bytes());
    h.update([0]);
    h.update(machine.as_bytes());
    h.update([0]);
    h.update(canonical(request).as_bytes());
    hex::encode(h.finalize())
}

fn canonical(v: &Value) -> String {
    match v {
        Value::Object(m) => {
            let mut keys: Vec<&String> = m.keys().collect();
            keys.sort();
            let parts: Vec<String> = keys
                .into_iter()
                .map(|k| format!("{}:{}", Value::String(k.clone()), canonical(&m[k])))
                .collect();
            format!("{{{}}}", parts.join(","))
        }
        Value::Array(a) => format!(
            "[{}]",
            a.iter().map(canonical).collect::<Vec<_>>().join(",")
        ),
        other => other.to_string(),
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct WorkJob {
    pub id: String,
    pub machine: String,
    pub plugin: String,
    /// The application that asked for it.
    pub app: String,
    pub name: String,
    /// The owner key of the person who asked (`Identity::owner`) and the name to show.
    pub owner: String,
    pub by: String,
    pub state: WorkState,
    pub created: u64,
    pub started: Option<u64>,
    pub finished: Option<u64>,
    /// The id the plugin knows the job by.
    pub native: String,
    pub done: u64,
    pub total: u64,
    pub message: String,
    pub history: Vec<HistoryEntry>,
    /// The hash of what the job will do (the plugin, the machine and the request as the server resolved it), made when the job is prepared; what a person is shown and
    /// authorises. Empty for a job that was prepared before the hash existed.
    #[serde(default)]
    pub toolpath_sha256: String,
    /// Who authorised which hash, when somebody did.
    #[serde(default)]
    pub authorization: Option<WorkAuthorization>,
    /// The queue never starts this job by itself, whatever the machine is set to: only a person does.
    #[serde(default)]
    pub held: bool,
    /// Made from a program file of a phone: authorized, started or resumed only from the applications of `phone_files::START_APPS`.
    #[serde(default)]
    pub from_phone: bool,
    /// What the plugin drew of the job when it prepared it; kept in memory only.
    #[serde(skip)]
    pub view: Value,
    /// The tenth of the work that was last told on the stream.
    #[serde(skip)]
    pub decile: u8,
}

impl WorkJob {
    pub fn percent(&self) -> u64 {
        (self.done * 100)
            .checked_div(self.total)
            .map_or(0, |p| p.min(100))
    }

    pub fn summary(&self) -> Value {
        let mut v = json!({
            "id": self.id, "machine": self.machine, "plugin": self.plugin, "app": self.app,
            "name": self.name, "owner": crate::auth::display_owner(&self.owner), "by": self.by, "state": self.state,
            "created": self.created, "started": self.started, "finished": self.finished,
            "done": self.done, "total": self.total, "percent": self.percent(), "message": self.message,
            "toolpath_sha256": self.toolpath_sha256,
            "authorization": self.authorization,
        });
        if self.held {
            v["held"] = json!(true);
        }
        if self.from_phone {
            v["from_phone"] = json!(true);
        }
        v
    }

    pub fn full(&self) -> Value {
        let mut v = self.summary();
        v["native"] = json!(self.native);
        v["view"] = self.view.clone();
        v["history"] = json!(self.history);
        v
    }

    fn push(&mut self, at: u64, state: WorkState, by: &str, note: &str) {
        self.history.push(HistoryEntry {
            at,
            state,
            by: by.to_string(),
            note: note.chars().take(200).collect(),
        });
        if self.history.len() > MAX_HISTORY {
            let extra = self.history.len() - MAX_HISTORY;
            self.history.drain(..extra);
        }
    }
}

/// What a reading of the plugin changed in a job.
pub struct Update {
    pub job: WorkJob,
    pub state_changed: bool,
    pub progress_changed: bool,
    pub message_changed: bool,
}

pub struct WorkBook {
    path: PathBuf,
    keep: usize,
    list: Vec<WorkJob>,
}

impl WorkBook {
    pub fn open(dir: &Path, keep: usize) -> io::Result<WorkBook> {
        let path = dir.join("work-jobs.json");
        let mut list: Vec<WorkJob> = store::read_json(&path)?.unwrap_or_default();
        let at = now();
        let mut changed = false;
        for job in &mut list {
            if (crate::plugins::in_memory(&job.plugin) || job.plugin == crate::design::PLUGIN)
                && !job.state.finished()
            {
                let was_on_a_printer = job.plugin == "printer3d" && job.state.active();
                job.state = WorkState::Failed;
                job.finished = Some(at);
                job.message = if job.plugin == "demo" {
                    "the server restarted while the demo job was open".into()
                } else if was_on_a_printer {
                    "the server restarted while the job was open: the printer may still be printing it, and the server no longer follows it: look at the printer".into()
                } else {
                    "the server restarted while the job was open".into()
                };
                let note = job.message.clone();
                job.push(at, WorkState::Failed, "server", &note);
                changed = true;
            }
        }
        let book = WorkBook { path, keep, list };
        if changed {
            book.save()?;
        }
        Ok(book)
    }

    fn save(&self) -> io::Result<()> {
        store::write_json(&self.path, &self.list)
    }

    pub fn list(&self) -> &[WorkJob] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&WorkJob> {
        self.list.iter().find(|j| j.id == id)
    }

    pub fn queued_count(&self) -> usize {
        self.list
            .iter()
            .filter(|j| j.state == WorkState::Queued)
            .count()
    }

    /// The job that has the machine (running or held), if any.
    pub fn active_on(&self, machine: &str) -> Option<&WorkJob> {
        self.list
            .iter()
            .find(|j| j.machine == machine && j.state.active())
    }

    /// Whether the last job that ran on the machine did not get to its end (failed or cancelled). It is read from the book, so it is still so after a restart.
    pub fn left_unfinished(&self, machine: &str) -> bool {
        self.list
            .iter()
            .filter(|j| {
                j.machine == machine
                    && j.state.finished()
                    && j.history.iter().any(|h| h.state == WorkState::Running)
            })
            .max_by_key(|j| j.finished)
            .is_some_and(|j| matches!(j.state, WorkState::Failed | WorkState::Cancelled))
    }

    /// The place of a queued job among the queued jobs of its machine (1 is the next); 0 for a job that is not queued.
    pub fn position(&self, job: &WorkJob) -> usize {
        if job.state != WorkState::Queued {
            return 0;
        }
        let mut place = 0;
        for j in &self.list {
            if j.machine == job.machine && j.state == WorkState::Queued {
                place += 1;
                if j.id == job.id {
                    return place;
                }
            }
        }
        0
    }

    pub fn add(&mut self, job: WorkJob) -> Result<(), WError> {
        self.list.push(job);
        while self.list.len() > self.keep {
            match self.list.iter().position(|j| j.state.finished()) {
                Some(i) => {
                    self.list.remove(i);
                }
                None => break,
            }
        }
        self.save().map_err(|_| WError::Storage)
    }

    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.list.len();
        self.list.retain(|j| j.id != id);
        let removed = self.list.len() != before;
        if removed {
            let _ = self.save();
        }
        removed
    }

    /// Changes the state of a job when it is in `from`; the job as it is now, and whether it was changed.
    pub fn set_state(
        &mut self,
        id: &str,
        from: WorkState,
        to: WorkState,
        by: &str,
        note: &str,
        at: u64,
    ) -> Option<(WorkJob, bool)> {
        let job = self.list.iter_mut().find(|j| j.id == id)?;
        if job.state != from {
            return Some((job.clone(), false));
        }
        job.state = to;
        if to != WorkState::Queued && job.started.is_none() {
            job.started = Some(at);
        }
        if to.finished() {
            job.finished = Some(at);
        }
        job.push(at, to, by, note);
        let out = job.clone();
        let _ = self.save();
        Some((out, true))
    }

    /// Records that `by` authorised `hash` for a queued job. The hash must be the one of the job as it is: anything else is `StaleAuthorization`.
    pub fn authorize(
        &mut self,
        id: &str,
        hash: &str,
        by: &str,
        at: u64,
    ) -> Result<WorkJob, WError> {
        let job = self
            .list
            .iter_mut()
            .find(|j| j.id == id)
            .ok_or(WError::UnknownJob)?;
        if job.state != WorkState::Queued {
            return Err(WError::NotReady);
        }
        if job.toolpath_sha256.is_empty() || job.toolpath_sha256 != hash {
            return Err(WError::StaleAuthorization);
        }
        job.authorization = Some(WorkAuthorization {
            by: by.to_string(),
            at,
            toolpath_sha256: hash.to_string(),
        });
        job.push(at, WorkState::Queued, by, "authorized");
        let out = job.clone();
        self.save().map_err(|_| WError::Storage)?;
        Ok(out)
    }

    /// Takes a reading of the plugin into the job.
    /// The queue stops trying to start a job: it stays queued, held for a person, with the reason.
    fn hold(&mut self, id: &str, why: &str) -> Option<WorkJob> {
        let job = self
            .list
            .iter_mut()
            .find(|j| j.id == id && j.state == WorkState::Queued)?;
        job.held = true;
        job.message = why.to_string();
        let out = job.clone();
        if let Err(e) = self.save() {
            eprintln!("eh3d-server: the job list could not be saved ({e})");
        }
        Some(out)
    }

    pub fn apply_status(&mut self, id: &str, status: &PluginStatus, at: u64) -> Option<Update> {
        let job = self.list.iter_mut().find(|j| j.id == id)?;
        if job.state.finished() {
            return None;
        }
        job.done = status.done;
        job.total = status.total;
        // a job the queue gave up keeps the reason: a reading of a job that only waits says nothing of it
        let keeps_reason =
            job.held && status.state == WorkState::Queued && status.message.is_empty();
        let message_changed = !keeps_reason && job.message != status.message;
        if !keeps_reason {
            job.message = status.message.clone();
        }
        let mut state_changed = false;
        // a job the server started is not taken back to `queued` by a reading that came a moment too early
        if status.state != job.state && status.state != WorkState::Queued {
            job.state = status.state;
            state_changed = true;
            if job.started.is_none() {
                job.started = Some(at);
            }
            if status.state.finished() {
                job.finished = Some(at);
            }
            let note = status.message.clone();
            job.push(at, status.state, "machine", &note);
        }
        let decile = (job.done * 10)
            .checked_div(job.total)
            .map_or(0, |d| d.min(10) as u8);
        let progress_changed = decile != job.decile;
        job.decile = decile;
        let out = job.clone();
        if state_changed {
            let _ = self.save();
        }
        Some(Update {
            job: out,
            state_changed,
            progress_changed,
            message_changed,
        })
    }
}

// ---- the notifications ------------------------------------------------------------------------------------------------------------------

struct Note {
    id: u64,
    at: u64,
    kind: String,
    title: String,
    /// The owner key of the person it is for; `None`: everybody.
    owner: Option<String>,
    data: Value,
    read_by: Vec<String>,
}

/// The owner key of a notification for the administrators only: nobody has an empty one.
pub const ADMINS_ONLY: &str = "";

pub struct Notes {
    next: u64,
    keep: usize,
    list: VecDeque<Note>,
}

impl Notes {
    pub fn new(keep: usize) -> Notes {
        Notes {
            next: 1,
            keep,
            list: VecDeque::new(),
        }
    }

    pub fn add(&mut self, kind: &str, title: &str, owner: Option<String>, data: Value) -> u64 {
        let id = self.next;
        self.next += 1;
        self.list.push_back(Note {
            id,
            at: now(),
            kind: kind.to_string(),
            title: title.to_string(),
            owner,
            data,
            read_by: Vec::new(),
        });
        while self.list.len() > self.keep {
            self.list.pop_front();
        }
        id
    }

    fn visible(note: &Note, who: &Identity) -> bool {
        match &note.owner {
            None => true,
            Some(o) => who.role == Role::Admin || *o == who.owner(),
        }
    }

    /// The notifications for the caller, the newest first.
    pub fn for_user(&self, who: &Identity, unread_only: bool, limit: usize) -> Vec<Value> {
        let me = who.owner();
        self.list
            .iter()
            .rev()
            .filter(|n| Self::visible(n, who))
            .filter(|n| !unread_only || !n.read_by.contains(&me))
            .take(limit)
            .map(|n| {
                json!({
                    "id": n.id, "at": n.at, "kind": n.kind, "title": n.title, "data": n.data,
                    "read": n.read_by.contains(&me),
                })
            })
            .collect()
    }

    /// Marks notifications as read by the caller: the ones named, or all of those it can see. How many were marked.
    pub fn mark_read(&mut self, who: &Identity, ids: &[u64], all: bool) -> usize {
        let me = who.owner();
        let mut marked = 0;
        for note in &mut self.list {
            if !Self::visible(note, who) || note.read_by.contains(&me) {
                continue;
            }
            if all || ids.contains(&note.id) {
                note.read_by.push(me.clone());
                marked += 1;
            }
        }
        marked
    }
}

// ---- all together -----------------------------------------------------------------------------------------------------------------------

pub struct Work {
    pub machines: Mutex<MachineBook>,
    pub jobs: Mutex<WorkBook>,
    pub notes: Mutex<Notes>,
    /// The machines a thread of the last passes is still reading or starting.
    busy: Arc<Mutex<HashSet<String>>>,
    /// The jobs the queue could not start: how many times, and when it tries again.
    start_failures: Mutex<HashMap<String, (u32, Instant)>>,
}

impl Work {
    pub fn open(cfg: &ServerConfig) -> io::Result<Work> {
        Ok(Work {
            machines: Mutex::new(MachineBook::open(&cfg.data_dir)?),
            jobs: Mutex::new(WorkBook::open(&cfg.data_dir, cfg.work_keep.max(1))?),
            notes: Mutex::new(Notes::new(cfg.notifications_keep)),
            busy: Arc::default(),
            start_failures: Mutex::default(),
        })
    }
}

/// How often the thread of the server reads the state of the jobs that are open.
const REFRESH_EVERY: Duration = Duration::from_millis(500);
/// How often the printers are looked at for heaters left hot with no job.
const HEAT_LOOK_EVERY: Duration = Duration::from_secs(15);
/// How many times the queue tries to start a job before it leaves it held for a person.
const AUTO_START_TRIES: u32 = 3;

/// A queued job the queue may start: its id, its machine, the kind of the machine and the id the plugin knows it by.
type Queued = (String, String, String, String);

const LEFT_UNFINISHED: &str =
    "the job before did not get to its end: look at the machine, then start this one";

/// Runs `work` in a thread of its own, unless the one an earlier call made for the same `key` still runs.
fn apart(busy: &Arc<Mutex<HashSet<String>>>, key: String, work: impl FnOnce() + Send + 'static) {
    struct Turn(Arc<Mutex<HashSet<String>>>, String);
    impl Drop for Turn {
        fn drop(&mut self) {
            self.0.locked().remove(&self.1);
        }
    }
    if !busy.locked().insert(key.clone()) {
        return;
    }
    let turn = Turn(busy.clone(), key);
    let spawned = std::thread::Builder::new()
        .name("eh3d-work-read".into())
        .spawn(move || {
            let _turn = turn;
            work();
        });
    if let Err(e) = spawned {
        eprintln!("eh3d-server: a thread to read a machine did not start ({e})");
    }
}

impl AppState {
    /// Starts the thread that reads the jobs of the plugins every half second. It holds the state only while it works, so it ends when the server is dropped.
    pub fn start_work_thread(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("eh3d-work".into())
            .spawn(move || loop {
                std::thread::sleep(REFRESH_EVERY);
                match weak.upgrade() {
                    Some(state) => state.work_pass(),
                    None => break,
                }
            });
        if let Err(e) = spawned {
            eprintln!("eh3d-server: the thread that reads the jobs of the plugins did not start ({e}); they are read when somebody asks");
        }
    }

    /// Starts the thread that looks for heaters left hot with no job. It is not the one of the jobs: a printer that answers slowly holds back no job.
    pub fn start_heat_thread(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("eh3d-heat".into())
            .spawn(move || loop {
                std::thread::sleep(HEAT_LOOK_EVERY);
                match weak.upgrade() {
                    Some(state) => state.look_at_idle_heaters(std::time::Instant::now()),
                    None => break,
                }
            });
        if let Err(e) = spawned {
            eprintln!("eh3d-server: the thread that switches off heaters left hot did not start ({e}); no heater is switched off by itself");
        }
    }

    /// One look at every heater of the plugins, with the switch and the time in force now.
    pub fn look_at_idle_heaters(self: &Arc<Self>, now: std::time::Instant) {
        let hot = self.policy.get();
        let after = hot
            .printer_idle_heat_off
            .then(|| Duration::from_secs(hot.printer_idle_heat_off_min * 60));
        for plugin in self.plugins.all() {
            plugin.idle_heaters(self, after, now);
        }
    }

    /// The plugin that has a machine with this id.
    pub fn work_find(
        self: &Arc<Self>,
        machine: &str,
    ) -> Option<Arc<dyn crate::plugins::MachinePlugin>> {
        self.plugins
            .all()
            .iter()
            .find(|p| p.machines(self).iter().any(|m| m.id == machine))
            .cloned()
    }

    /// Every machine of every plugin, with its state, the job it has and what it can do.
    pub fn work_machines_view(self: &Arc<Self>) -> Vec<Value> {
        let mut out = Vec::new();
        for plugin in self.plugins.all() {
            let capabilities = plugin.capabilities();
            for m in plugin.machines(self) {
                let job = self
                    .work
                    .jobs
                    .locked()
                    .active_on(&m.id)
                    .map(|j| j.id.clone());
                let simulated = plugin.simulated(self, &m.id);
                let detail = mark_simulator(&capabilities, plugin.detail(self, &m.id), simulated);
                let mut view = json!({
                    "id": m.id, "name": m.name, "plugin": plugin.kind(), "state": m.state,
                    "job": job, "capabilities": capabilities,
                });
                if !detail.is_null() {
                    view["detail"] = detail;
                }
                if self.phone_file_open(plugin.as_ref(), &m.id) {
                    view["phone_file"] = json!(true);
                }
                out.push(view);
            }
        }
        out
    }

    pub fn announce_job(&self, kind: &str, job: &WorkJob) {
        self.feed.publish(
            FeedEvent::new(kind, Visibility::Everyone, job.summary())
                .machine(&job.machine)
                .job(&job.id)
                .app(&job.app),
        );
    }

    pub fn announce_machine(&self, kind: &str, id: &str, name: &str) {
        self.feed.publish(
            FeedEvent::new(
                kind,
                Visibility::Everyone,
                json!({ "id": id, "name": name }),
            )
            .machine(id),
        );
    }

    /// Makes a job ready on a machine: the plugin checks the request and prepares it; nothing moves until a person starts it.
    pub fn work_create(
        self: &Arc<Self>,
        who: &Identity,
        machine: &str,
        name: Option<&str>,
        app: &str,
        request: &Value,
    ) -> Result<WorkJob, Fail> {
        self.work_create_with(who, machine, name, app, request, false)
    }

    /// Whether `machine` takes a program file from a phone now: the switch of its kind is on, it cannot start its queue by itself and it is set so the file can be checked.
    pub fn phone_file_open(
        self: &Arc<Self>,
        plugin: &dyn crate::plugins::MachinePlugin,
        machine: &str,
    ) -> bool {
        let hot = self.policy.get();
        let on = match crate::phone_files::Kind::of(plugin.kind()) {
            Some(crate::phone_files::Kind::Cnc) => hot.phone_files_cnc_enabled,
            Some(crate::phone_files::Kind::Laser) => hot.phone_files_laser_enabled,
            None => false,
        };
        on && !plugin.auto_start(self, machine) && plugin.phone_file_ready(self, machine)
    }

    /// The job of a program file from a phone: always held and marked as from a phone. The caller checked the file.
    pub fn work_create_phone(
        self: &Arc<Self>,
        who: &Identity,
        machine: &str,
        name: &str,
        app: &str,
        text: &str,
    ) -> Result<WorkJob, Fail> {
        let request = json!({"kind": "gcode", "text": text});
        self.work_create_marked(who, machine, Some(name), app, &request, true, true)
    }

    /// As [`Self::work_create`]; with `held` the queue never starts the job by itself.
    pub fn work_create_with(
        self: &Arc<Self>,
        who: &Identity,
        machine: &str,
        name: Option<&str>,
        app: &str,
        request: &Value,
        held: bool,
    ) -> Result<WorkJob, Fail> {
        self.work_create_marked(who, machine, name, app, request, held, false)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn work_create_marked(
        self: &Arc<Self>,
        who: &Identity,
        machine: &str,
        name: Option<&str>,
        app: &str,
        request: &Value,
        held: bool,
        from_phone: bool,
    ) -> Result<WorkJob, Fail> {
        if self.update_restart_pending() {
            return Err(WError::UpdatePending.into());
        }
        let plugin = self.work_find(machine).ok_or(WError::UnknownMachine)?;
        if self.work.jobs.locked().queued_count() >= self.cfg.work_queue_max {
            return Err(WError::QueueFull.into());
        }
        let request = self.work_resolve_artifact(who, request)?;
        let mut prepared = plugin.prepare(self, machine, &request, &who.name)?;
        // whatever fails from here on, the plugin lets go of what it kept for a job that is not going to exist
        let stored = self
            .work_store_output(who, plugin.kind(), &request, &mut prepared.view)
            .and_then(|()| {
                self.work_store_result(who, plugin.kind(), &request, &mut prepared.view)
            });
        if let Err(e) = stored {
            plugin.discard(self, machine, &prepared.native_id, &who.name);
            return Err(e);
        }
        let at = now();
        let name = name
            .map(str::to_string)
            .or_else(|| {
                request
                    .get("name")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .filter(|n| crate::apps::valid_label(n, 80))
            .unwrap_or_else(|| "job".into());
        let job = WorkJob {
            id: ids::new(Kind::Work),
            machine: machine.to_string(),
            plugin: plugin.kind().to_string(),
            app: app.to_string(),
            name,
            owner: who.owner(),
            by: who.name.clone(),
            state: WorkState::Queued,
            created: at,
            started: None,
            finished: None,
            native: prepared.native_id,
            done: 0,
            total: 0,
            message: String::new(),
            history: vec![HistoryEntry {
                at,
                state: WorkState::Queued,
                by: who.name.clone(),
                note: "prepared".into(),
            }],
            toolpath_sha256: toolpath_hash(plugin.kind(), machine, &request),
            authorization: None,
            held,
            from_phone,
            view: prepared.view,
            decile: 0,
        };
        {
            // the queue is looked at again in the lock in which the job is added: jobs prepared at the same time must not pass the limit together
            let mut jobs = self.work.jobs.locked();
            if jobs.queued_count() >= self.cfg.work_queue_max {
                drop(jobs);
                plugin.discard(self, machine, &job.native, &who.name);
                return Err(WError::QueueFull.into());
            }
            if let Err(e) = jobs.add(job.clone()) {
                jobs.remove(&job.id);
                drop(jobs);
                plugin.discard(self, machine, &job.native, &who.name);
                return Err(e.into());
            }
        }
        self.announce_job("job.created", &job);
        Ok(job)
    }

    /// A `cam` request with `"output": "artifact"` keeps the program the job made as an artifact of the caller's store: the view then has `artifact` (its id, hash, size, name
    /// and format) instead of the text of the program, which is what `output: "view"` (the default) leaves in it. The name is `artifact_name` of the request, or the kind of the job
    /// and `.nc`. A job that makes no program (`verify`, `inspect`, a probe map) refuses it. Other plugins ignore `output`.
    fn work_store_output(
        &self,
        who: &Identity,
        plugin: &str,
        request: &Value,
        view: &mut Value,
    ) -> Result<(), Fail> {
        let bad = |why: &str| Fail::Plugin(PluginError::Bad(why.into()));
        let wanted = match request.get("output") {
            None => return Ok(()),
            Some(Value::String(s)) => s.as_str(),
            Some(_) => return Err(bad("output is `view` or `artifact`")),
        };
        if plugin != "cam" {
            return Ok(());
        }
        match wanted {
            "view" => return Ok(()),
            "artifact" => {}
            _ => return Err(bad("output is `view` or `artifact`")),
        }
        let Some(program) = view
            .get("gcode")
            .and_then(Value::as_str)
            .map(str::to_string)
        else {
            return Err(bad(
                "this kind of job makes no program to keep as an artifact",
            ));
        };
        let kind = view
            .get("kind")
            .and_then(Value::as_str)
            .unwrap_or("cam")
            .to_string();
        let name = request
            .get("artifact_name")
            .and_then(Value::as_str)
            .map_or_else(|| format!("{kind}.nc"), str::to_string);
        let inputs: Vec<crate::artifacts::InputRef> = request
            .get("artifact")
            .and_then(Value::as_str)
            .and_then(|id| {
                self.artifacts
                    .store
                    .locked()
                    .get(id)
                    .map(|r| crate::artifacts::InputRef {
                        artifact_id: r.artifact_id.clone(),
                        blob_sha256: r.blob_sha256.clone(),
                    })
            })
            .into_iter()
            .collect();
        let meta = crate::artifacts::NewArtifact {
            name,
            format: "text/x-gcode".into(),
            producer: Some(crate::artifacts::Producer {
                tool: "eh3d-server cam".into(),
                version: env!("CARGO_PKG_VERSION").into(),
                config_sha256: None,
            }),
            inputs,
            params: request.get("params").filter(|p| p.is_object()).cloned(),
            ..Default::default()
        };
        let record = self
            .add_artifact(who, meta, program.as_bytes())
            .map_err(|e| match e {
                crate::artifacts::ArtifactError::Bad(why) => Fail::Plugin(PluginError::Bad(why)),
                other => Fail::Plugin(PluginError::Failed(format!(
                    "the program could not be kept as an artifact: {}",
                    other.code()
                ))),
            })?;
        if let Some(map) = view.as_object_mut() {
            map.remove("gcode");
        }
        view["artifact"] = json!({
            "artifact_id": record.artifact_id, "blob_sha256": record.blob_sha256, "size": record.size,
            "name": record.name, "format": record.format,
        });
        Ok(())
    }

    /// A `vision` or `cad` request with `"output": "artifact"` keeps the result the job made as a JSON artifact of the caller's store: the view then has `artifact` (its id, hash,
    /// size, name and format) instead of the `result`, which is what `output: "view"` (the default) leaves in it. The name is `artifact_name` of the request, or the one the plugin
    /// proposes (`vision-<kind>.json`, `cad-check.json`, `cad-report.json`). Other plugins ignore `output`.
    fn work_store_result(
        &self,
        who: &Identity,
        plugin: &str,
        request: &Value,
        view: &mut Value,
    ) -> Result<(), Fail> {
        let bad = |why: &str| Fail::Plugin(PluginError::Bad(why.into()));
        if plugin != "vision" && plugin != "cad" {
            return Ok(());
        }
        match request.get("output") {
            None => return Ok(()),
            Some(Value::String(s)) if s == "view" => return Ok(()),
            Some(Value::String(s)) if s == "artifact" => {}
            Some(_) => return Err(bad("output is `view` or `artifact`")),
        }
        let Some(result) = view.get("result").cloned() else {
            return Err(bad(
                "this kind of job makes no result to keep as an artifact",
            ));
        };
        let name = request
            .get("artifact_name")
            .and_then(Value::as_str)
            .or_else(|| view.get("artifact_name").and_then(Value::as_str))
            .map_or_else(|| format!("{plugin}-result.json"), str::to_string);
        let bytes = serde_json::to_vec_pretty(&result).map_err(|_| {
            Fail::Plugin(PluginError::Failed("the result cannot be written".into()))
        })?;
        let inputs: Vec<crate::artifacts::InputRef> = request
            .get("artifact")
            .and_then(Value::as_str)
            .and_then(|id| {
                self.artifacts
                    .store
                    .locked()
                    .get(id)
                    .map(|r| crate::artifacts::InputRef {
                        artifact_id: r.artifact_id.clone(),
                        blob_sha256: r.blob_sha256.clone(),
                    })
            })
            .into_iter()
            .collect();
        let meta = crate::artifacts::NewArtifact {
            name,
            format: "application/json".into(),
            schema_version: result
                .get("schema")
                .and_then(Value::as_str)
                .map(str::to_string),
            producer: Some(crate::artifacts::Producer {
                tool: format!("eh3d-server {plugin}"),
                version: env!("CARGO_PKG_VERSION").into(),
                config_sha256: None,
            }),
            inputs,
            ..Default::default()
        };
        let record = self.add_artifact(who, meta, &bytes).map_err(|e| match e {
            crate::artifacts::ArtifactError::Bad(why) => Fail::Plugin(PluginError::Bad(why)),
            other => Fail::Plugin(PluginError::Failed(format!(
                "the result could not be kept as an artifact: {}",
                other.code()
            ))),
        })?;
        if let Some(map) = view.as_object_mut() {
            map.remove("result");
        }
        view["artifact"] = json!({
            "artifact_id": record.artifact_id, "blob_sha256": record.blob_sha256, "size": record.size,
            "name": record.name, "format": record.format,
        });
        Ok(())
    }

    /// A request that names an artifact of the store (`artifact`, or `job` in a `place` request) is given the text of that artifact in `artifact_text`, for the plugins that read
    /// a file (G-code, Gerber, Excellon, a placement list). The artifact has to be one the caller can see; a text the caller put in `artifact_text` himself is thrown away.
    fn work_resolve_artifact(&self, who: &Identity, request: &Value) -> Result<Value, Fail> {
        let mut request = request.clone();
        let Some(map) = request.as_object_mut() else {
            return Ok(request);
        };
        map.remove("artifact_text");
        let place = map.get("kind").and_then(Value::as_str) == Some("place");
        let key = if map.get("artifact").is_some_and(Value::is_string) {
            "artifact"
        } else if place && map.get("job").is_some_and(Value::is_string) {
            "job"
        } else {
            return Ok(request);
        };
        let id = map
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let bytes = {
            let store = self.artifacts.store.locked();
            let record = store
                .get(&id)
                .filter(|r| self.artifact_visible(r, who))
                .cloned()
                .ok_or_else(|| {
                    Fail::Plugin(PluginError::Bad(
                        "the artifact is not there or you cannot see it".into(),
                    ))
                })?;
            if self.artifact_withdrawn(&record) {
                return Err(Fail::Work(WError::RevisionWithdrawn));
            }
            if record.size > MAX_ARTIFACT_TEXT {
                return Err(Fail::Plugin(PluginError::Bad(format!(
                    "the artifact is bigger than {} MiB",
                    MAX_ARTIFACT_TEXT / (1024 * 1024)
                ))));
            }
            store.read_blob(&record.blob_sha256).map_err(|_| {
                Fail::Plugin(PluginError::Failed(
                    "the bytes of the artifact cannot be read".into(),
                ))
            })?
        };
        let text = String::from_utf8(bytes)
            .map_err(|_| Fail::Plugin(PluginError::Bad("the artifact is not text".into())))?;
        map.insert("artifact_text".into(), Value::String(text));
        Ok(request)
    }

    fn work_job(&self, id: &str) -> Result<WorkJob, WError> {
        self.work
            .jobs
            .locked()
            .get(id)
            .cloned()
            .ok_or(WError::UnknownJob)
    }

    fn work_plugin(&self, job: &WorkJob) -> Result<Arc<dyn crate::plugins::MachinePlugin>, Fail> {
        self.plugins
            .get(&job.plugin)
            .ok_or(Fail::Plugin(PluginError::UnknownMachine))
    }

    /// A job that had started and did not get to its end may have left its part on the machine: a queue that starts by itself starts nothing more there until a
    /// person has looked and started the next job.
    fn hold_the_queue_after(self: &Arc<Self>, ended: &WorkJob) {
        if !matches!(ended.state, WorkState::Failed | WorkState::Cancelled) {
            return;
        }
        let Some(plugin) = self.plugins.get(&ended.plugin) else {
            return;
        };
        if !plugin.auto_start(self, &ended.machine) {
            return;
        }
        let held: Vec<WorkJob> = {
            let mut book = self.work.jobs.locked();
            let waiting: Vec<String> = book
                .list()
                .iter()
                .filter(|j| j.machine == ended.machine && j.state == WorkState::Queued && !j.held)
                .map(|j| j.id.clone())
                .collect();
            waiting
                .iter()
                .filter_map(|id| book.hold(id, LEFT_UNFINISHED))
                .collect()
        };
        for job in held {
            self.announce_job("job.state", &job);
        }
    }

    fn work_moved(
        &self,
        id: &str,
        from: WorkState,
        to: WorkState,
        by: &str,
        note: &str,
    ) -> Result<WorkJob, Fail> {
        let moved = self
            .work
            .jobs
            .locked()
            .set_state(id, from, to, by, note, now());
        let (job, changed) = moved.ok_or(WError::UnknownJob)?;
        if changed {
            self.announce_job("job.state", &job);
        }
        Ok(job)
    }

    pub fn work_start(self: &Arc<Self>, id: &str, who: &Identity) -> Result<WorkJob, Fail> {
        self.work_start_checked(id, who, None)
    }

    /// A person authorises the hash of a queued job (what the job will do, as it was shown to them).
    pub fn work_authorize(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        hash: &str,
    ) -> Result<WorkJob, Fail> {
        let job = self
            .work
            .jobs
            .locked()
            .authorize(id, hash, &who.name, now())?;
        self.announce_job("job.authorized", &job);
        Ok(job)
    }

    /// Starts a queued job. With `hash` the start names what it expects to run: another hash than the job's (or than the authorized one) is `StaleAuthorization` and nothing
    /// starts. While `work_require_authorization` is on, a job of `laser`, `pnp` or `cnc` starts only with an authorization of its present hash, and so does always a job
    /// whose plugin asks for one ([`crate::plugins::MachinePlugin::start_needs_authorization`]: a laser whose jobs go to its real controller).
    pub fn work_start_checked(
        self: &Arc<Self>,
        id: &str,
        who: &Identity,
        hash: Option<&str>,
    ) -> Result<WorkJob, Fail> {
        let job = self.work_job(id)?;
        if job.state != WorkState::Queued {
            return Err(WError::NotReady.into());
        }
        if self.update_restart_pending() {
            return Err(WError::UpdatePending.into());
        }
        if self.closing() {
            return Err(WError::MachineBusy.into());
        }
        if let Some(h) = hash {
            let authorized_other = job
                .authorization
                .as_ref()
                .is_some_and(|a| a.toolpath_sha256 != h);
            if job.toolpath_sha256.is_empty() || job.toolpath_sha256 != h || authorized_other {
                return Err(WError::StaleAuthorization.into());
            }
        }
        let plugin = self.work_plugin(&job)?;
        let asked = (self.cfg.work_require_authorization
            && AUTHORIZED_PLUGINS.contains(&job.plugin.as_str()))
            || plugin.start_needs_authorization(self, &job.machine);
        if asked {
            let valid = job.authorization.as_ref().is_some_and(|a| {
                !job.toolpath_sha256.is_empty() && a.toolpath_sha256 == job.toolpath_sha256
            });
            if !valid {
                return Err(WError::AuthorizationRequired.into());
            }
        }
        // the job that has the machine may have ended (or been stopped) since the book last looked: it is asked again before a person is told the machine is busy
        let holder = self
            .work
            .jobs
            .locked()
            .active_on(&job.machine)
            .map(|j| j.id.clone());
        if let Some(holder) = holder {
            if self
                .work_refresh_one(&holder)
                .is_some_and(|j| j.state.active())
            {
                return Err(WError::MachineBusy.into());
            }
        }
        // held until the job counts as running: an update cannot take the machine in between
        let _starting = self
            .node_updates
            .starting(&job.machine)
            .map_err(|_| WError::MachineBusy)?;
        plugin.start(self, &job.machine, &job.native, &who.name)?;
        self.work_moved(
            id,
            WorkState::Queued,
            WorkState::Running,
            &who.name,
            "started",
        )
    }

    pub fn work_pause(self: &Arc<Self>, id: &str, who: &Identity) -> Result<WorkJob, Fail> {
        let job = self.work_job(id)?;
        if job.state != WorkState::Running {
            return Err(WError::NotInState.into());
        }
        let plugin = self.work_plugin(&job)?;
        plugin.pause(self, &job.machine, &job.native)?;
        // the machine still moves: the job is `paused` once its status says it holds, never before
        if plugin.holds_later(self, &job.native) {
            return Ok(self.work_job(id)?);
        }
        self.work_moved(id, WorkState::Running, WorkState::Paused, &who.name, "held")
    }

    pub fn work_resume(self: &Arc<Self>, id: &str, who: &Identity) -> Result<WorkJob, Fail> {
        let job = self.work_job(id)?;
        if job.state != WorkState::Paused {
            return Err(WError::NotInState.into());
        }
        if self.closing() {
            return Err(WError::MachineBusy.into());
        }
        let plugin = self.work_plugin(&job)?;
        plugin.resume(self, &job.machine, &job.native)?;
        self.work_moved(
            id,
            WorkState::Paused,
            WorkState::Running,
            &who.name,
            "went on",
        )
    }

    /// Cancels a queued job, or stops a running or held one.
    pub fn work_cancel(self: &Arc<Self>, id: &str, who: &Identity) -> Result<WorkJob, Fail> {
        let job = self.work_job(id)?;
        let plugin = self.work_plugin(&job)?;
        match job.state {
            WorkState::Queued => {
                plugin.discard(self, &job.machine, &job.native, &who.name);
                self.work_moved(
                    id,
                    WorkState::Queued,
                    WorkState::Cancelled,
                    &who.name,
                    "cancelled before it started",
                )
            }
            WorkState::Running | WorkState::Paused | WorkState::Stopping => {
                match plugin.stop(self, &job.machine, &job.native, &who.name) {
                    Ok(()) => {}
                    // the job ended by itself after the book last looked: it is the end that is told, not a state it was never in
                    Err(PluginError::NotInState) => {
                        let ended = self
                            .work_refresh_one(id)
                            .is_some_and(|j| j.state.finished());
                        return Err(if ended {
                            WError::NotCancellable.into()
                        } else {
                            PluginError::NotInState.into()
                        });
                    }
                    Err(e) => return Err(e.into()),
                }
                let stopped =
                    self.work_moved(id, job.state, WorkState::Cancelled, &who.name, "stopped")?;
                self.hold_the_queue_after(&stopped);
                Ok(stopped)
            }
            _ => Err(WError::NotCancellable.into()),
        }
    }

    /// Removes a finished job from the list.
    pub fn work_remove(&self, id: &str) -> Result<(), WError> {
        let mut jobs = self.work.jobs.locked();
        let state = jobs.get(id).map(|j| j.state);
        match state {
            None => Err(WError::UnknownJob),
            Some(s) if !s.finished() => Err(WError::JobActive),
            Some(_) => {
                jobs.remove(id);
                Ok(())
            }
        }
    }

    /// Reads the state of one job from its plugin, keeps it, tells the stream and the owner of what changed. The job as it is now.
    pub fn work_refresh_one(self: &Arc<Self>, id: &str) -> Option<WorkJob> {
        let job = self.work.jobs.locked().get(id).cloned()?;
        if job.state.finished() {
            return Some(job);
        }
        let Some(plugin) = self.plugins.get(&job.plugin) else {
            return Some(job);
        };
        let status = match plugin.status(self, &job.machine, &job.native) {
            Ok(status) => status,
            Err(e) => {
                let why = e.detail();
                PluginStatus {
                    state: WorkState::Failed,
                    done: job.done,
                    total: job.total,
                    message: if why.is_empty() {
                        e.code().to_string()
                    } else {
                        why
                    },
                }
            }
        };
        let update = self.work.jobs.locked().apply_status(id, &status, now());
        match update {
            Some(u) => {
                if u.state_changed {
                    // before the queue looks for its next job
                    self.hold_the_queue_after(&u.job);
                    self.announce_job("job.state", &u.job);
                    self.note_transition(&u.job);
                } else if u.progress_changed {
                    self.announce_job("job.progress", &u.job);
                }
                if u.message_changed && u.job.message.starts_with("waiting for the operator") {
                    self.notify(&u.job, "job.waiting", "A job waits for the operator");
                }
                Some(u.job)
            }
            None => self.work.jobs.locked().get(id).cloned(),
        }
    }

    pub fn work_refresh_all(self: &Arc<Self>) {
        for (_, ids) in self.open_jobs_by_machine() {
            for id in ids {
                self.work_refresh_one(&id);
            }
        }
        for next in self.queued_to_start() {
            self.start_queued(next);
        }
        self.mark_open_jobs();
    }

    /// The pass of the thread of the server. Each machine is read, and its queue started, in a thread of its own that the pass does not wait for: a printer that does
    /// not answer holds back no other machine, nor the door of a laser, nor the mark the update helper reads.
    fn work_pass(self: &Arc<Self>) {
        for (machine, ids) in self.open_jobs_by_machine() {
            let state = self.clone();
            apart(&self.work.busy, machine, move || {
                for id in ids {
                    state.work_refresh_one(&id);
                }
            });
        }
        for next in self.queued_to_start() {
            let state = self.clone();
            apart(&self.work.busy, format!("start {}", next.1), move || {
                state.start_queued(next)
            });
        }
        self.mark_open_jobs();
    }

    fn open_jobs_by_machine(&self) -> BTreeMap<String, Vec<String>> {
        let mut by_machine: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for job in self.work.jobs.locked().list() {
            if !job.state.finished() {
                by_machine
                    .entry(job.machine.clone())
                    .or_default()
                    .push(job.id.clone());
            }
        }
        by_machine
    }

    /// Tells the update helper how many jobs are open (the book of the machines and the generic queue), for its last look before it restarts the server.
    fn mark_open_jobs(&self) {
        let Some(updates) = self.updates.as_ref() else {
            return;
        };
        let old = self
            .jobs
            .locked()
            .list()
            .iter()
            .filter(|j| j.state.active())
            .count();
        let queue = self
            .work
            .jobs
            .locked()
            .list()
            .iter()
            .filter(|j| j.state.active())
            .count();
        updates.mark_jobs(old + queue);
    }

    /// The oldest queued job of each machine that is free: what the queue may start.
    fn queued_to_start(&self) -> Vec<Queued> {
        if self.closing() || self.update_restart_pending() {
            return Vec::new();
        }
        let book = self.work.jobs.locked();
        let mut seen: Vec<String> = Vec::new();
        let mut out = Vec::new();
        for j in book
            .list()
            .iter()
            .filter(|j| j.state == WorkState::Queued && !j.held)
        {
            if seen.contains(&j.machine) || book.active_on(&j.machine).is_some() {
                continue;
            }
            seen.push(j.machine.clone());
            out.push((
                j.id.clone(),
                j.machine.clone(),
                j.plugin.clone(),
                j.native.clone(),
            ));
        }
        out
    }

    /// The machines whose plugin says that the queue starts by itself (a switch of the machine, off by default) take the oldest queued job when they are free. A start
    /// that fails is tried again a little later, and after [`AUTO_START_TRIES`] the job is left held, with the reason, for a person.
    fn start_queued(self: &Arc<Self>, (id, machine, kind, native): Queued) {
        let Some(plugin) = self.plugins.get(&kind) else {
            return;
        };
        if !plugin.auto_start(self, &machine) {
            return;
        }
        // a job queued after the failure waits for a person as the ones that were waiting then do
        if self.work.jobs.locked().left_unfinished(&machine) {
            let held = self.work.jobs.locked().hold(&id, LEFT_UNFINISHED);
            if let Some(job) = held {
                self.announce_job("job.state", &job);
            }
            return;
        }
        let waits = self
            .work
            .start_failures
            .locked()
            .get(&id)
            .is_some_and(|(_, next)| Instant::now() < *next);
        if waits {
            return;
        }
        // a machine whose node is being updated keeps its job queued until the update ends
        let Ok(_starting) = self.node_updates.starting(&machine) else {
            return;
        };
        match plugin.start(self, &machine, &native, "queue") {
            Ok(()) => {
                self.work.start_failures.locked().remove(&id);
                let _ = self.work_moved(
                    &id,
                    WorkState::Queued,
                    WorkState::Running,
                    "queue",
                    "started by the queue",
                );
            }
            // somebody else is starting it, or the machine just took another job
            Err(PluginError::Busy) => {}
            Err(e) => {
                let tries = {
                    let mut failures = self.work.start_failures.locked();
                    let entry = failures.entry(id.clone()).or_insert((0, Instant::now()));
                    entry.0 += 1;
                    entry.1 = Instant::now() + Duration::from_secs(1 << entry.0);
                    entry.0
                };
                if tries < AUTO_START_TRIES {
                    return;
                }
                self.work.start_failures.locked().remove(&id);
                let why = format!("the queue could not start it: {}", e.detail());
                let held = self.work.jobs.locked().hold(&id, &why);
                if let Some(job) = held {
                    self.notify(
                        &job,
                        "job.waiting",
                        "A job of the queue could not be started",
                    );
                }
            }
        }
    }

    fn note_transition(&self, job: &WorkJob) {
        let (kind, title) = match job.state {
            WorkState::Done => ("job.done", "A job finished"),
            WorkState::Failed => ("job.failed", "A job failed"),
            WorkState::Cancelled => ("job.cancelled", "A job was stopped by the machine"),
            WorkState::Paused => ("job.paused", "A job is held"),
            _ => return,
        };
        self.notify(job, kind, title);
    }

    /// A notification for the owner of the job, and a nudge on the stream (heard by the owner and the administrators only).
    fn notify(&self, job: &WorkJob, kind: &str, title: &str) {
        let data = json!({
            "job": job.id, "machine": job.machine, "name": job.name,
            "state": job.state, "message": job.message,
        });
        let id = self
            .work
            .notes
            .locked()
            .add(kind, title, Some(job.owner.clone()), data.clone());
        self.feed.publish(
            FeedEvent::new(
                "notification",
                Visibility::Owner(job.owner.clone()),
                json!({ "id": id, "kind": kind, "title": title, "data": data }),
            )
            .job(&job.id)
            .machine(&job.machine)
            .app(&job.app),
        );
    }
}

/// What the detail of a machine of a plugin that has only run against a simulator says about itself: `evidence` is `simulator` (how proven the program is), so that
/// no client shows such a machine as proven on hardware, and `simulated` (with `simulator_only`, the name the clients read) says whether this machine is only a model
/// with the connection it has now: a client must not say that nothing moves on a machine with a real link. A plugin with other evidence (or none) keeps its detail as it was.
pub(crate) fn mark_simulator(capabilities: &Value, detail: Value, simulated: bool) -> Value {
    if capabilities.get("evidence").and_then(Value::as_str) != Some("simulator") {
        return detail;
    }
    let mut map = match detail {
        Value::Object(map) => map,
        Value::Null => serde_json::Map::new(),
        // a detail that is not an object is left alone: nothing can be added to it
        other => return other,
    };
    map.insert("evidence".into(), json!("simulator"));
    map.insert("simulated".into(), json!(simulated));
    map.insert("simulator_only".into(), json!(simulated));
    Value::Object(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_machine_that_is_slow_to_read_holds_back_no_other_and_is_not_read_twice_at_once() {
        use std::sync::mpsc::channel;
        let busy = Arc::default();
        let (release, held) = channel::<()>();
        let (told, seen) = channel::<&str>();
        let slow = told.clone();
        apart(&busy, "printer".into(), move || {
            let _ = held.recv();
            let _ = slow.send("printer");
        });
        let again = told.clone();
        apart(&busy, "printer".into(), move || {
            let _ = again.send("printer twice");
        });
        apart(&busy, "laser".into(), move || {
            let _ = told.send("laser");
        });
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)), Ok("laser"));
        release.send(()).unwrap();
        assert_eq!(seen.recv_timeout(Duration::from_secs(10)), Ok("printer"));
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("eh3d-server-work-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn the_detail_of_a_simulator_says_so_and_the_detail_of_the_others_is_left_alone() {
        let sim = json!({"evidence": "simulator"});
        let marked = mark_simulator(&sim, Value::Null, true);
        assert_eq!(
            marked,
            json!({"evidence": "simulator", "simulated": true, "simulator_only": true})
        );
        let kept = mark_simulator(&sim, json!({"online": false}), true);
        assert_eq!(kept["online"], false);
        assert_eq!(kept["simulator_only"], true);
        let real = mark_simulator(&sim, Value::Null, false);
        assert_eq!(
            real,
            json!({"evidence": "simulator", "simulated": false, "simulator_only": false})
        );
        // a plugin without that evidence keeps what it said, and nothing is added to what is not an object
        assert_eq!(mark_simulator(&json!({}), Value::Null, true), Value::Null);
        assert_eq!(
            mark_simulator(&json!({"evidence": "hardware"}), json!({"a": 1}), true),
            json!({"a": 1})
        );
        assert_eq!(mark_simulator(&sim, json!([1]), true), json!([1]));
    }

    fn person(name: &str, role: Role) -> Identity {
        Identity {
            name: name.into(),
            role,
            is_token: false,
            token_id: None,
            scopes: None,
            template: None,
            uid: None,
            expires: None,
        }
    }

    fn job(id: &str, machine: &str, state: WorkState) -> WorkJob {
        WorkJob {
            id: id.into(),
            machine: machine.into(),
            plugin: "demo".into(),
            app: "studio".into(),
            name: "job".into(),
            owner: "ana".into(),
            by: "ana".into(),
            state,
            created: 1,
            started: None,
            finished: None,
            native: format!("n-{id}"),
            done: 0,
            total: 0,
            message: String::new(),
            history: Vec::new(),
            toolpath_sha256: String::new(),
            authorization: None,
            held: false,
            from_phone: false,
            view: Value::Null,
            decile: 0,
        }
    }

    fn status(state: WorkState, done: u64, total: u64) -> PluginStatus {
        PluginStatus {
            state,
            done,
            total,
            message: String::new(),
        }
    }

    #[test]
    fn the_places_of_the_queue_are_counted_per_machine() {
        let d = dir("positions");
        let mut book = WorkBook::open(&d, 100).unwrap();
        for (id, machine, state) in [
            ("a", "m1", WorkState::Queued),
            ("b", "m2", WorkState::Queued),
            ("c", "m1", WorkState::Queued),
            ("d", "m1", WorkState::Running),
        ] {
            book.add(job(id, machine, state)).unwrap();
        }
        assert_eq!(book.queued_count(), 3);
        let place = |id: &str| book.position(book.get(id).unwrap());
        assert_eq!(
            (place("a"), place("b"), place("c"), place("d")),
            (1, 1, 2, 0)
        );
        assert_eq!(book.active_on("m1").unwrap().id, "d");
        assert!(book.active_on("m2").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_state_changes_only_from_the_state_it_was_asked_from() {
        let d = dir("moves");
        let mut book = WorkBook::open(&d, 100).unwrap();
        book.add(job("a", "m1", WorkState::Queued)).unwrap();
        let (j, changed) = book
            .set_state(
                "a",
                WorkState::Queued,
                WorkState::Running,
                "ana",
                "started",
                5,
            )
            .unwrap();
        assert!(changed);
        assert_eq!((j.state, j.started), (WorkState::Running, Some(5)));
        // a second try from the old state changes nothing
        let (_, again) = book
            .set_state(
                "a",
                WorkState::Queued,
                WorkState::Running,
                "ana",
                "started",
                6,
            )
            .unwrap();
        assert!(!again);
        let (j, _) = book
            .set_state("a", WorkState::Running, WorkState::Done, "ana", "", 9)
            .unwrap();
        assert_eq!(
            (j.state, j.finished, j.history.len()),
            (WorkState::Done, Some(9), 2)
        );
        assert!(book
            .set_state("zzz", WorkState::Queued, WorkState::Done, "x", "", 1)
            .is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_reading_of_the_plugin_moves_the_job_and_a_finished_job_is_left_alone() {
        let d = dir("readings");
        let mut book = WorkBook::open(&d, 100).unwrap();
        book.add(job("a", "m1", WorkState::Running)).unwrap();
        let u = book
            .apply_status("a", &status(WorkState::Running, 3, 10), 5)
            .unwrap();
        assert!(!u.state_changed);
        assert!(u.progress_changed);
        assert_eq!((u.job.done, u.job.total, u.job.percent()), (3, 10, 30));
        // the same tenth is not told again
        let u = book
            .apply_status("a", &status(WorkState::Running, 3, 10), 5)
            .unwrap();
        assert!(!u.progress_changed);
        // a reading that says queued does not take a started job back
        let u = book
            .apply_status("a", &status(WorkState::Queued, 0, 10), 6)
            .unwrap();
        assert!(!u.state_changed);
        let u = book
            .apply_status("a", &status(WorkState::Done, 10, 10), 7)
            .unwrap();
        assert!(u.state_changed);
        assert_eq!((u.job.state, u.job.finished), (WorkState::Done, Some(7)));
        assert_eq!(u.job.history.last().unwrap().by, "machine");
        assert!(book
            .apply_status("a", &status(WorkState::Running, 1, 10), 8)
            .is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_oldest_finished_jobs_go_when_the_list_is_longer_than_it_should_be() {
        let d = dir("keep");
        let mut book = WorkBook::open(&d, 3).unwrap();
        book.add(job("a", "m", WorkState::Done)).unwrap();
        book.add(job("b", "m", WorkState::Running)).unwrap();
        book.add(job("c", "m", WorkState::Done)).unwrap();
        book.add(job("d", "m", WorkState::Queued)).unwrap();
        let ids: Vec<&str> = book.list().iter().map(|j| j.id.as_str()).collect();
        assert_eq!(ids, vec!["b", "c", "d"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_demo_job_open_at_a_restart_is_failed_and_the_rest_is_read_again() {
        let d = dir("restart");
        {
            let mut book = WorkBook::open(&d, 100).unwrap();
            book.add(job("a", "m1", WorkState::Running)).unwrap();
            book.add(job("b", "m1", WorkState::Done)).unwrap();
        }
        let book = WorkBook::open(&d, 100).unwrap();
        let a = book.get("a").unwrap();
        assert_eq!(a.state, WorkState::Failed);
        assert!(a.message.contains("restarted"));
        assert_eq!(book.get("b").unwrap().state, WorkState::Done);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_print_open_at_a_restart_says_that_the_printer_may_go_on() {
        let d = dir("restart-print");
        {
            let mut book = WorkBook::open(&d, 100).unwrap();
            let mut running = job("a", "m1", WorkState::Running);
            running.plugin = "printer3d".into();
            book.add(running).unwrap();
            let mut queued = job("b", "m2", WorkState::Queued);
            queued.plugin = "printer3d".into();
            book.add(queued).unwrap();
        }
        let book = WorkBook::open(&d, 100).unwrap();
        assert!(book
            .get("a")
            .unwrap()
            .message
            .contains("may still be printing"));
        assert!(!book
            .get("b")
            .unwrap()
            .message
            .contains("may still be printing"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_machines_of_a_plugin_are_kept_and_not_made_twice() {
        let d = dir("machines");
        let mut book = MachineBook::open(&d).unwrap();
        let m = WorkMachine {
            id: "demo-1".into(),
            name: "Demo".into(),
            plugin: "demo".into(),
            settings: json!({"step_ms": 5}),
            created: 1,
        };
        book.add(m.clone()).unwrap();
        assert_eq!(book.add(m), Err(WError::MachineExists));
        let edited = book.edit("demo-1", Some("Other".into()), None).unwrap();
        assert_eq!(edited.name, "Other");
        assert_eq!(edited.settings["step_ms"], 5);
        assert_eq!(book.edit("nope", None, None), Err(WError::UnknownMachine));
        assert_eq!(MachineBook::open(&d).unwrap().list().len(), 1);
        book.remove("demo-1").unwrap();
        assert_eq!(book.remove("demo-1"), Err(WError::UnknownMachine));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_notification_is_for_its_owner_and_the_administrators_until_it_is_read() {
        let mut notes = Notes::new(3);
        let (ana, bob, root) = (
            person("ana", Role::Operator),
            person("bob", Role::Operator),
            person("root", Role::Admin),
        );
        let mine = notes.add("job.done", "done", Some("ana".into()), json!({}));
        notes.add("job.failed", "failed", Some("bob".into()), json!({}));
        notes.add("server.notice", "for all", None, json!({}));
        assert_eq!(notes.for_user(&ana, false, 10).len(), 2);
        assert_eq!(notes.for_user(&bob, false, 10).len(), 2);
        assert_eq!(notes.for_user(&root, false, 10).len(), 3);
        // newest first
        assert_eq!(notes.for_user(&ana, false, 10)[0]["kind"], "server.notice");
        assert_eq!(notes.mark_read(&ana, &[mine], false), 1);
        assert_eq!(notes.mark_read(&ana, &[mine], false), 0);
        assert_eq!(notes.for_user(&ana, true, 10).len(), 1);
        // the others are not marked by somebody else's reading
        assert_eq!(notes.for_user(&root, true, 10).len(), 3);
        assert_eq!(notes.mark_read(&root, &[], true), 3);
        // only the last ones are kept
        notes.add("x", "x", None, json!({}));
        assert_eq!(notes.for_user(&root, false, 10).len(), 3);
    }
}
