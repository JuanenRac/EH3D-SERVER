// =============================================================================
// EH3D-SERVER - src/design.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Runs the design program on a board of a project and keeps its report as a file of the project: `POST /api/v1/apps/pcb/jobs`.
//!
//! The server does not make the design work itself: it runs the program that is installed on the computer (`phoenix`), and only when the settings say so. The run is
//! off by default (`design_run`, a switch of the security page), the program is named by its full path in `server.cfg` (`design_program`, never looked up in the search path),
//! it is started with no shell and with an empty environment, in a folder of its own that holds nothing but a copy of the board, with a time limit (`design_timeout_s`) and
//! a limit on what it may write (`design_max_output_kb`). A request that cannot be served says so with `501 design_run_unavailable`.
//!
//! The run is a job of the generic queue (plugin `phoenix`, `GET /api/v1/work/jobs/{id}`): it goes to `running` at once and ends `done` or `failed`. The report is written to the
//! project as `reports/<kind>.json` through the project store, so it has versions, quotas and the editing lock like any other file.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiJson, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::ids::{self, Kind};
use crate::jobs::now;
use crate::plugins::{PluginStatus, WorkState};
use crate::state::AppState;
use crate::sync::Locked;
use crate::work::{HistoryEntry, WorkJob};

/// The name of the plugin the jobs of this module belong to in the generic queue.
pub const PLUGIN: &str = "phoenix";

/// The application the design jobs and their reports belong to.
const APP: &str = "pcb";

/// The kinds of run, in the order the documents list them.
pub const KINDS: [&str; 4] = ["check", "bom", "fabpack", "panel"];

/// The longest stretch of the errors of the program a report keeps, in characters.
const STDERR_KEPT: usize = 4_000;

pub fn routes() -> Router<Shared> {
    Router::new().route("/api/v1/apps/pcb/jobs", post(create_job))
}

#[derive(Deserialize)]
struct NewDesignJob {
    kind: String,
    project: String,
    /// The board file of the project; it may also come as `options.file`.
    #[serde(default)]
    file: Option<String>,
    #[serde(default)]
    options: Option<Value>,
}

fn bad(detail: impl Into<String>) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "bad_design_request",
        detail,
    )
}

fn plain(text: &str, longest: usize) -> bool {
    text.chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric())
        && text.len() <= longest
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// The arguments the program gets for a kind and the options of the request, apart from the kind itself and the board. `check`, `bom` and `panel` are asked for their JSON;
/// `fabpack` is a dry run (it writes no package), and it is the only kind with options: `profile`, `lang`, `panel_boards` and `dnp`.
pub fn arguments(kind: &str, options: &Value) -> Result<Vec<String>, String> {
    if !KINDS.contains(&kind) {
        return Err(format!("kind must be one of {}", KINDS.join(", ")));
    }
    let empty = serde_json::Map::new();
    let map = match options {
        Value::Null => &empty,
        Value::Object(m) => m,
        _ => return Err("options must be an object".into()),
    };
    const OPTIONS: [&str; 4] = ["profile", "lang", "panel_boards", "dnp"];
    for key in map.keys() {
        if key == "file" {
            continue;
        }
        if kind != "fabpack" {
            return Err(format!("{kind} takes no options (not {key})"));
        }
        if !OPTIONS.contains(&key.as_str()) {
            return Err(format!("unknown option {key}"));
        }
    }
    let mut args: Vec<String> = Vec::new();
    for key in OPTIONS {
        let Some(value) = map.get(key) else {
            continue;
        };
        match key {
            "profile" | "lang" => {
                let text = value.as_str().filter(|t| plain(t, 40));
                let text = text.ok_or_else(|| format!("{key} must be a short plain name"))?;
                args.push(format!("--{key}"));
                args.push(text.to_string());
            }
            "panel_boards" => {
                let n = value.as_u64().filter(|n| (1..=1_000).contains(n));
                let n = n.ok_or("panel_boards must be a whole number from 1 to 1000")?;
                args.push("--panel-boards".into());
                args.push(n.to_string());
            }
            _ => {
                let list = value
                    .as_array()
                    .filter(|l| l.len() <= 1_000)
                    .ok_or("dnp must be a list of designators")?;
                let mut names: Vec<&str> = Vec::new();
                for item in list {
                    let name = item.as_str().filter(|t| plain(t, 24));
                    names.push(name.ok_or("a designator in dnp is not a plain name")?);
                }
                if !names.is_empty() {
                    args.push("--dnp".into());
                    args.push(names.join(","));
                }
            }
        }
    }
    let mut full: Vec<String> = Vec::new();
    if kind != "fabpack" {
        full.push("--json".into());
    }
    full.extend(args);
    Ok(full)
}

/// How a run of the program ended.
#[derive(Debug)]
pub struct Ran {
    pub code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub truncated: bool,
}

/// Reads a pipe to its end, keeping the first `max` bytes and dropping the rest (the program is never blocked on a full pipe). Whether something was dropped.
pub(crate) fn drain<R: Read + Send + 'static>(
    pipe: Option<R>,
    max: usize,
) -> std::thread::JoinHandle<(Vec<u8>, bool)> {
    std::thread::spawn(move || {
        let mut kept = Vec::new();
        let Some(mut pipe) = pipe else {
            return (kept, false);
        };
        let _ = pipe.by_ref().take(max as u64).read_to_end(&mut kept);
        let dropped = std::io::copy(&mut pipe, &mut std::io::sink()).unwrap_or(0);
        (kept, dropped > 0)
    })
}

/// How long the reader of a pipe is waited for once the program has ended: something it started may hold the pipe open for ever.
pub(crate) const PIPE_WAIT: Duration = Duration::from_secs(2);
/// The most readers left behind (their pipe still open) before no new program is run.
const MOST_LINGERING: usize = 8;

type Reader = std::thread::JoinHandle<(Vec<u8>, bool)>;

static LINGERING: std::sync::Mutex<Vec<Reader>> = std::sync::Mutex::new(Vec::new());

/// Whether so many readers were left behind that running one more program would only add to them.
pub(crate) fn too_many_lingering() -> bool {
    let mut left = LINGERING.locked();
    left.retain(|r| !r.is_finished());
    left.len() >= MOST_LINGERING
}

/// Makes the program the leader of a group of its own, so that what it starts can be stopped with it (on Windows the job object of [`Started`] does that).
pub(crate) fn own_group(command: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(command, 0);
    #[cfg(not(unix))]
    let _ = command;
}

/// What a program that was just started is stopped with, together with what it starts: its group, or on Windows a job object, which still holds the
/// processes after the program itself has ended.
pub(crate) struct Started {
    #[cfg(unix)]
    id: u32,
    #[cfg(windows)]
    job: Option<job::Job>,
    #[cfg(windows)]
    id: u32,
}

impl Started {
    pub(crate) fn of(child: &std::process::Child) -> Started {
        Started {
            id: child.id(),
            #[cfg(windows)]
            job: job::Job::of(child),
        }
    }

    /// Stops the group or the job. `ended` says that the program itself is over: without a job object its tree cannot be found then, and its number may
    /// be of another process by now.
    fn stop(&self, ended: bool) {
        #[cfg(unix)]
        {
            let _ = ended;
            run_stopper(Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", self.id)]));
        }
        #[cfg(windows)]
        {
            if let Some(job) = &self.job {
                job.stop();
            }
            if !ended {
                let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
                let taskkill = Path::new(&root).join("System32").join("taskkill.exe");
                run_stopper(Command::new(taskkill).args([
                    "/T",
                    "/F",
                    "/PID",
                    &self.id.to_string(),
                ]));
            }
        }
    }
}

fn run_stopper(command: &mut Command) {
    let _ = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

#[cfg(windows)]
mod job {
    // calls of Windows that have no safe form in the standard library; each gets a handle that is owned here or by the child
    #![allow(unsafe_code)]

    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };

    /// A job object with one program in it; closing it stops nothing.
    pub(crate) struct Job(HANDLE);

    // a handle of a job may be used from any thread
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub(crate) fn of(child: &std::process::Child) -> Option<Job> {
            // SAFETY: no attributes and no name; the handle is closed when the value is dropped
            let handle = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Job(handle);
            // SAFETY: both handles are open: ours, and the one the child holds while it is borrowed
            let put = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle() as HANDLE) };
            (put != 0).then_some(job)
        }

        pub(crate) fn stop(&self) {
            // SAFETY: the handle is open until the value is dropped
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle was opened by `of` and is closed once
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

/// Stops the program and what it started.
pub(crate) fn kill_tree(child: &mut std::process::Child, started: &Started) {
    started.stop(false);
    let _ = child.kill();
}

/// What a reader read, waiting no longer than `wait`. When the pipe is still held by something the program started, that is stopped where it can be; a reader that
/// still does not end is left behind and `None` is given.
pub(crate) fn collect(
    reader: Reader,
    started: &Started,
    wait: Duration,
) -> Option<(Vec<u8>, bool)> {
    let done = |reader: &Reader, wait: Duration| {
        let started = Instant::now();
        while !reader.is_finished() && started.elapsed() < wait {
            std::thread::sleep(Duration::from_millis(10));
        }
        reader.is_finished()
    };
    if !done(&reader, wait) {
        // the group and the job outlive the program
        started.stop(true);
        if !done(&reader, Duration::from_millis(500)) {
            LINGERING.locked().push(reader);
            return None;
        }
    }
    reader.join().ok()
}

/// Runs `program` with `args` in `dir`: no shell, an empty environment, no input, and stopped when it takes longer than `timeout` or writes more than `max` bytes to either
/// output (the rest is dropped). The error is the reason it did not start.
pub fn run_limited(
    program: &Path,
    args: &[String],
    dir: &Path,
    timeout: Duration,
    max: usize,
) -> Result<Ran, String> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(dir)
        .env_clear()
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
    }
    if too_many_lingering() {
        return Err(
            "earlier runs of the design program left something running: look at the computer"
                .into(),
        );
    }
    own_group(&mut command);
    let mut child = command
        .spawn()
        .map_err(|e| format!("the design program did not start ({:?})", e.kind()))?;
    let group = Started::of(&child);
    let out = drain(child.stdout.take(), max);
    let err = drain(child.stderr.take(), max);
    let started = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                if started.elapsed() >= timeout {
                    timed_out = true;
                    kill_tree(&mut child, &group);
                    break child.wait().ok();
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(_) => {
                kill_tree(&mut child, &group);
                break child.wait().ok();
            }
        }
    };
    let out = collect(out, &group, PIPE_WAIT);
    let err = collect(err, &group, PIPE_WAIT);
    // an output that never ends is a run that did not end in time
    let timed_out = timed_out || out.is_none() || err.is_none();
    let (stdout, cut_out) = out.unwrap_or_default();
    let (stderr, cut_err) = err.unwrap_or_default();
    Ok(Ran {
        code: status.and_then(|s| s.code()),
        stdout,
        stderr,
        timed_out,
        truncated: cut_out || cut_err,
    })
}

/// The report as it is written to the project.
pub fn report(kind: &str, file: &str, ran: &Ran) -> Value {
    let parsed: Option<Value> = if kind == "fabpack" {
        None
    } else {
        serde_json::from_slice(&ran.stdout).ok()
    };
    let text = if parsed.is_none() {
        Some(String::from_utf8_lossy(&ran.stdout).to_string())
    } else {
        None
    };
    let stderr: String = String::from_utf8_lossy(&ran.stderr)
        .chars()
        .take(STDERR_KEPT)
        .collect();
    json!({
        "kind": kind,
        "file": file,
        "ok": ran.code == Some(0) && !ran.timed_out,
        "exit_code": ran.code,
        "timed_out": ran.timed_out,
        "truncated": ran.truncated,
        "report": parsed,
        "text": text,
        "stderr": stderr,
    })
}

/// How many runs of the design program are going on for each server (told apart by its data folder, so two servers in one process do not count each other).
static RUNNING: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());

/// A place among the runs that may go on at the same time; it is given back when it is dropped, however the run ends.
struct Slot(PathBuf);

impl Slot {
    fn take(server: &Path, most: usize) -> Result<Slot, ApiError> {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        let at = match running.iter().position(|(p, _)| p == server) {
            Some(i) => i,
            None => {
                running.push((server.to_path_buf(), 0));
                running.len() - 1
            }
        };
        if running[at].1 >= most.max(1) {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "queue_full",
                "the design program is already running as many times as design_max_parallel allows; try again when one has finished",
            ));
        }
        running[at].1 += 1;
        Ok(Slot(server.to_path_buf()))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = running.iter_mut().find(|(p, _)| *p == self.0) {
            entry.1 = entry.1.saturating_sub(1);
        }
    }
}

fn available(s: &Shared) -> Result<(PathBuf, Duration, usize), ApiError> {
    let program = s.cfg.design_program.clone();
    match program {
        Some(path) if s.policy.get().design_run => Ok((
            path,
            Duration::from_secs(s.cfg.design_timeout_s),
            (s.cfg.design_max_output_kb as usize).saturating_mul(1024),
        )),
        _ => Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "design_run_unavailable",
            "the server is not set up to run the design program (design_run and design_program)",
        )),
    }
}

/// Checks the request, copies the board out of the project and makes the job; the run goes on in a thread of its own.
fn prepare(s: &Shared, who: &Identity, b: NewDesignJob) -> Result<WorkJob, ApiError> {
    let (program, timeout, max) = available(s)?;
    let slot = Slot::take(&s.cfg.data_dir, s.cfg.design_max_parallel as usize)?;
    if !KINDS.contains(&b.kind.as_str()) {
        return Err(bad(format!("kind must be one of {}", KINDS.join(", "))));
    }
    let options = b.options.clone().unwrap_or(Value::Null);
    let args = arguments(&b.kind, &options).map_err(bad)?;
    let file = b
        .file
        .clone()
        .or_else(|| {
            options
                .get("file")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .ok_or_else(|| bad("give the board file of the project in file"))?;
    crate::pstore::check_file_name(&file)?;
    let bytes = {
        let book = s.pstore.book.locked();
        let (version, path) = book.locate(APP, &b.project, who, &file, None)?;
        crate::pstore::read_verified(&path, &version)?
    };
    if s.work.jobs.locked().queued_count() >= s.cfg.work_queue_max {
        return Err(ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "queue_full",
            "",
        ));
    }
    let at = now();
    let job = WorkJob {
        id: ids::new(Kind::Work),
        machine: String::new(),
        plugin: PLUGIN.to_string(),
        app: APP.to_string(),
        name: format!("{} {}", b.kind, b.project)
            .chars()
            .take(80)
            .collect(),
        owner: who.owner(),
        by: who.name.clone(),
        state: WorkState::Running,
        created: at,
        started: Some(at),
        finished: None,
        native: String::new(),
        toolpath_sha256: String::new(),
        authorization: None,
        held: false,
        from_phone: false,
        done: 0,
        total: 1,
        message: String::new(),
        history: vec![HistoryEntry {
            at,
            state: WorkState::Running,
            by: who.name.clone(),
            note: "started".into(),
        }],
        view: json!({
            "kind": b.kind, "project": b.project, "file": file,
            "report": format!("reports/{}.json", b.kind),
        }),
        decile: 0,
    };
    s.work.jobs.locked().add(job.clone())?;
    s.announce_job("job.created", &job);
    let run = Run {
        state: s.clone(),
        job: job.id.clone(),
        who: who.clone(),
        kind: b.kind,
        project: b.project,
        file,
        bytes,
        args,
        program,
        timeout,
        max,
        _slot: slot,
    };
    let spawned = std::thread::Builder::new()
        .name("eh3d-design".into())
        .spawn(move || run.go());
    if spawned.is_err() {
        finish(
            s,
            &job.id,
            WorkState::Failed,
            "the run could not be started",
        );
    }
    Ok(s.work.jobs.locked().get(&job.id).cloned().unwrap_or(job))
}

/// What a run needs; it owns all of it because it goes on in a thread of its own.
struct Run {
    state: Arc<AppState>,
    job: String,
    who: Identity,
    kind: String,
    project: String,
    file: String,
    bytes: Vec<u8>,
    args: Vec<String>,
    program: PathBuf,
    timeout: Duration,
    max: usize,
    /// The place of this run among the ones allowed at the same time; given back when the run ends.
    _slot: Slot,
}

/// Ends the job and tells the stream.
fn finish(s: &AppState, job: &str, state: WorkState, message: &str) {
    let status = PluginStatus {
        state,
        done: 1,
        total: 1,
        message: message.chars().take(200).collect(),
    };
    let update = s.work.jobs.locked().apply_status(job, &status, now());
    if let Some(u) = update {
        if u.state_changed {
            s.announce_job("job.state", &u.job);
        }
    }
}

/// The extension of the board file for the copy the program reads (the program tells the format from it).
fn extension_of(file: &str) -> String {
    let name = file.rsplit('/').next().unwrap_or(file);
    match name.rsplit_once('.') {
        Some((_, ext)) if plain(ext, 12) => format!(".{}", ext.to_ascii_lowercase()),
        _ => String::new(),
    }
}

impl Run {
    fn go(self) {
        let started = Instant::now();
        let scratch = self
            .state
            .cfg
            .data_dir
            .join("design-scratch")
            .join(&self.job);
        let board = format!("board{}", extension_of(&self.file));
        let outcome = self.work_in(&scratch, &board);
        let _ = std::fs::remove_dir_all(&scratch);
        let (state, message) = match outcome {
            Ok((state, message)) => (state, message),
            Err(message) => (WorkState::Failed, message),
        };
        self.state.audit.event(
            "design_run",
            &[
                ("who", self.who.name.as_str()),
                ("project", self.project.as_str()),
                ("kind", self.kind.as_str()),
                ("result", state.name()),
                ("ms", &started.elapsed().as_millis().to_string()),
            ],
        );
        // the place is given back before the job is told to be over, so a client that starts the next run as soon as it sees this one end is not refused
        drop(self._slot);
        finish(&self.state, &self.job, state, &message);
    }

    /// Runs the program on a copy of the board and writes the report to the project. The error is the reason the report could not be made.
    fn work_in(&self, scratch: &Path, board: &str) -> Result<(WorkState, String), String> {
        std::fs::create_dir_all(scratch).map_err(|_| "the work folder could not be made")?;
        std::fs::write(scratch.join(board), &self.bytes)
            .map_err(|_| "the board could not be copied")?;
        let mut args = vec![self.kind.clone()];
        args.extend(self.args.iter().cloned());
        args.push(board.to_string());
        let ran = run_limited(&self.program, &args, scratch, self.timeout, self.max)?;
        let text = serde_json::to_vec_pretty(&report(&self.kind, &self.file, &ran))
            .map_err(|_| "the report could not be written")?;
        let name = format!("reports/{}.json", self.kind);
        let mut book = self.state.pstore.book.locked();
        let current = book
            .locate(APP, &self.project, &self.who, &name, None)
            .ok()
            .map(|(version, _)| version.sha256);
        let put = book.put_file(
            APP,
            &self.project,
            &self.who,
            &name,
            &text,
            current.as_deref(),
            &format!("phoenix {}", self.kind),
            now(),
        );
        if let Err(e) = put {
            return Err(format!("the report was not kept ({})", e.code()));
        }
        drop(book);
        if ran.timed_out {
            return Ok((
                WorkState::Failed,
                format!("stopped after {} s", self.timeout.as_secs()),
            ));
        }
        match ran.code {
            Some(0) => Ok((WorkState::Done, format!("{name} written"))),
            Some(code) => Ok((
                WorkState::Failed,
                format!("the program ended with code {code}; {name} written"),
            )),
            None => Ok((
                WorkState::Failed,
                format!("the program was stopped; {name} written"),
            )),
        }
    }
}

async fn create_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewDesignJob>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:prepare")?;
    crate::api::need_scope(&who, "projects:write")?;
    let state = s.clone();
    let by = who.clone();
    let (kind, project) = (b.kind.clone(), b.project.clone());
    let job = tokio::task::spawn_blocking(move || prepare(&state, &by, b))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))??;
    crate::api::note(
        &s,
        "design_job_create",
        &who,
        &[("job", &job.id), ("project", &project), ("kind", &kind)],
    );
    Ok((StatusCode::CREATED, Json(job.full())))
}

#[cfg(test)]
mod tests {
    /// A pipe that something else holds open: it gives nothing and does not end until it is told to.
    struct Held(std::sync::mpsc::Receiver<()>);

    impl std::io::Read for Held {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            let _ = self.0.recv();
            Ok(0)
        }
    }

    #[test]
    fn a_pipe_that_never_ends_is_left_behind_and_not_waited_for() {
        let (end, held) = std::sync::mpsc::channel();
        let reader = super::drain(Some(Held(held)), 16);
        // no process has this number: nothing is stopped
        let none = super::Started {
            id: u32::MAX - 1,
            #[cfg(windows)]
            job: None,
        };
        let got = super::collect(reader, &none, std::time::Duration::from_millis(100));
        assert!(got.is_none());
        drop(end);
        let (end, held) = std::sync::mpsc::channel::<()>();
        drop(end);
        let reader = super::drain(Some(Held(held)), 16);
        let got = super::collect(reader, &none, std::time::Duration::from_secs(10));
        assert_eq!(got, Some((Vec::new(), false)));
    }

    use super::*;

    /// The program ends at once and leaves a child of its own holding its output: the job object still finds it.
    #[cfg(windows)]
    #[test]
    fn what_an_ended_program_left_behind_is_stopped_on_windows() {
        let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
        let system = Path::new(&root).join("System32");
        let ping = system.join("ping.exe");
        let mut child = Command::new(system.join("cmd.exe"))
            .args(["/d", "/c", "start", "/b"])
            .arg(&ping)
            .args(["-n", "60", "127.0.0.1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let group = super::Started::of(&child);
        let reader = super::drain(child.stdout.take(), 4096);
        assert!(child.wait().unwrap().success());
        let started = Instant::now();
        let got = super::collect(reader, &group, Duration::from_millis(500));
        assert!(got.is_some(), "the reader of the pipe ended");
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    fn running(server: &Path) -> usize {
        let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        running
            .iter()
            .find(|(p, _)| p == server)
            .map_or(0, |(_, n)| *n)
    }

    #[test]
    fn a_run_over_the_limit_is_refused_and_a_finished_one_gives_its_place_back() {
        let server = PathBuf::from("a-server-of-the-limit-test");
        let other = PathBuf::from("another-server-of-the-limit-test");
        let first = Slot::take(&server, 2).map_err(|_| "busy").unwrap();
        let second = Slot::take(&server, 2).map_err(|_| "busy").unwrap();
        assert!(
            Slot::take(&server, 2).is_err(),
            "the third is over the limit"
        );
        // another server in the same process has its own count
        let apart = Slot::take(&other, 1).map_err(|_| "busy").unwrap();
        drop(first);
        let again = Slot::take(&server, 2).map_err(|_| "busy").unwrap();
        drop(second);
        drop(again);
        drop(apart);
        assert_eq!((running(&server), running(&other)), (0, 0));
    }

    #[test]
    fn only_fabpack_takes_options_and_the_other_kinds_ask_for_json() {
        assert_eq!(
            arguments("check", &Value::Null).unwrap(),
            vec!["--json".to_string()]
        );
        assert_eq!(
            arguments("bom", &json!({"file": "a.json"})).unwrap(),
            vec!["--json".to_string()]
        );
        assert!(arguments("panel", &json!({"profile": "x"})).is_err());
        let args = arguments(
            "fabpack",
            &json!({"profile": "jlc", "panel_boards": 4, "dnp": ["R1", "C2"]}),
        )
        .unwrap();
        assert_eq!(
            args,
            vec!["--profile", "jlc", "--panel-boards", "4", "--dnp", "R1,C2"]
        );
        assert!(arguments("fabpack", &Value::Null).unwrap().is_empty());
    }

    #[test]
    fn what_could_become_another_argument_or_a_path_is_refused() {
        assert!(arguments("fabpack", &json!({"profile": "--out"})).is_err());
        assert!(arguments("fabpack", &json!({"profile": "a b"})).is_err());
        assert!(arguments("fabpack", &json!({"profile": "../x"})).is_err());
        assert!(arguments("fabpack", &json!({"lang": ""})).is_err());
        assert!(arguments("fabpack", &json!({"panel_boards": 0})).is_err());
        assert!(arguments("fabpack", &json!({"panel_boards": 1001})).is_err());
        assert!(arguments("fabpack", &json!({"dnp": ["R1;rm"]})).is_err());
        assert!(arguments("fabpack", &json!({"out": "x.zip"})).is_err());
        assert!(arguments("fabpack", &json!(["a"])).is_err());
        assert!(arguments("route", &Value::Null).is_err());
    }

    #[test]
    fn the_copy_of_the_board_keeps_a_plain_extension_only() {
        assert_eq!(extension_of("boards/Main.KiCad_PCB"), ".kicad_pcb");
        assert_eq!(extension_of("a/b.json"), ".json");
        assert_eq!(extension_of("noext"), "");
        assert_eq!(extension_of("dir.x/noext"), "");
        assert_eq!(extension_of("odd.e xt"), "");
    }

    #[test]
    fn the_report_holds_the_json_of_the_program_or_its_text() {
        let ran = Ran {
            code: Some(0),
            stdout: br#"{"violations":[]}"#.to_vec(),
            stderr: Vec::new(),
            timed_out: false,
            truncated: false,
        };
        let r = report("check", "a.json", &ran);
        assert_eq!(r["ok"], true);
        assert_eq!(r["report"]["violations"], json!([]));
        assert!(r["text"].is_null());
        let dry = Ran {
            code: Some(2),
            stdout: b"dry run".to_vec(),
            stderr: b"oops".to_vec(),
            timed_out: false,
            truncated: false,
        };
        let r = report("fabpack", "a.json", &dry);
        assert_eq!(r["ok"], false);
        assert!(r["report"].is_null());
        assert_eq!(r["text"], "dry run");
        assert_eq!(r["stderr"], "oops");
        assert_eq!(r["exit_code"], 2);
    }

    #[test]
    fn a_program_that_is_not_there_does_not_start() {
        let missing = std::env::temp_dir().join("eh3d-no-such-program-here");
        let err = run_limited(
            &missing,
            &[],
            &std::env::temp_dir(),
            Duration::from_secs(5),
            1024,
        )
        .unwrap_err();
        assert!(err.contains("did not start"), "{err}");
    }
}
