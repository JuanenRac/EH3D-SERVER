// =============================================================================
// EH3D-SERVER - src/schedules.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Jobs prepared at a time of day, off unless `job_schedule_enabled` is on. **At its time a schedule only puts a job in the queue of the generic work, held, and tells
//! its owner: it never starts a job and never moves a machine.** A person starts it, as any other job.
//!
//! The time is an instant (seconds of Unix time, UTC): the client turns the local time the person chose into it, so neither the time zone of the server nor a change of
//! the clocks in spring or autumn moves it. The name of the zone of the client is kept only to show it.
//!
//! A schedule fires at most once. It is written as `firing` before its job is made, so a server that stops in between does not make it again: it is `missed`. A schedule
//! whose time passed by more than `job_schedule_grace_min` (the server was off, the switch was off, the clock jumped) is `missed` and nothing is queued, so a server that
//! comes back does not put a pile of old jobs in the queue at once. The list is kept in `work-schedules.json` of the data folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::{Identity, Role};
use crate::feed::{FeedEvent, Visibility};
use crate::jobs::now;
use crate::state::AppState;
use crate::store;
use crate::sync::Locked;

/// How far ahead a job can be scheduled, in seconds (a year).
pub const MAX_AHEAD_S: u64 = 366 * 24 * 60 * 60;
/// The biggest request a schedule keeps, in bytes of its JSON; a bigger program is named as an artifact.
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;

/// How often the thread of the server looks at the clock.
const LOOK_EVERY: Duration = Duration::from_secs(2);

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleState {
    /// Waits for its time.
    Pending,
    /// Its job is being made now.
    Firing,
    /// Its job was put in the queue.
    Queued,
    /// Its time passed while it could not fire: nothing was queued.
    Missed,
    /// The job could not be made at its time.
    Failed,
}

impl ScheduleState {
    pub fn finished(self) -> bool {
        matches!(
            self,
            ScheduleState::Queued | ScheduleState::Missed | ScheduleState::Failed
        )
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Schedule {
    pub id: String,
    pub machine: String,
    pub name: String,
    /// The application that asked for it.
    pub app: String,
    /// The owner key of the person who asked (`Identity::owner`) and the name to show.
    pub owner: String,
    pub by: String,
    /// When, in seconds of Unix time.
    pub at: u64,
    /// The name of the time zone of the client (`Europe/Madrid`), only to show; empty when it gave none.
    #[serde(default)]
    pub zone: String,
    pub request: Value,
    pub created: u64,
    pub state: ScheduleState,
    /// The job it put in the queue.
    #[serde(default)]
    pub job: Option<String>,
    /// Why nothing was queued: `late`, `interrupted`, `owner` or the code of the refusal.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub done_at: Option<u64>,
}

impl Schedule {
    /// The schedule as the API shows it: everything but the request.
    pub fn view(&self) -> Value {
        json!({
            "id": self.id, "machine": self.machine, "name": self.name, "app": self.app, "by": self.by,
            "owner": crate::auth::display_owner(&self.owner), "at": self.at, "zone": self.zone,
            "created": self.created, "state": self.state, "job": self.job, "reason": self.reason,
            "done_at": self.done_at,
        })
    }

    /// Whether `who` may see and remove it: its owner and the administrators.
    pub fn visible_to(&self, who: &Identity) -> bool {
        who.role == Role::Admin || self.owner == who.owner()
    }
}

/// Whether a text can be the name of a time zone.
pub fn zone_ok(zone: &str) -> bool {
    zone.len() <= 64
        && zone
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_+-/".contains(&b))
}

#[derive(Debug, PartialEq, Eq)]
pub enum RemoveError {
    Unknown,
    /// Its job is being made.
    Firing,
    Storage,
}

struct Inner {
    path: PathBuf,
    list: Vec<Schedule>,
}

impl Inner {
    fn save(&self) -> io::Result<()> {
        store::write_json(&self.path, &self.list)
    }
}

/// The schedules the server holds.
pub struct ScheduleBook {
    inner: Mutex<Inner>,
    /// The ones a stop of the server cut while they fired: their owners are told when the server is up.
    interrupted: Mutex<Vec<String>>,
}

impl ScheduleBook {
    pub fn open(dir: &Path) -> io::Result<ScheduleBook> {
        let path = dir.join("work-schedules.json");
        let list: Vec<Schedule> = store::read_json(&path)?.unwrap_or_default();
        let mut inner = Inner { path, list };
        let mut interrupted = Vec::new();
        for s in inner
            .list
            .iter_mut()
            .filter(|s| s.state == ScheduleState::Firing)
        {
            s.state = ScheduleState::Missed;
            s.reason = Some("interrupted".into());
            s.done_at = Some(now());
            interrupted.push(s.id.clone());
        }
        if !interrupted.is_empty() {
            inner.save()?;
        }
        Ok(ScheduleBook {
            inner: Mutex::new(inner),
            interrupted: Mutex::new(interrupted),
        })
    }

    pub fn list(&self) -> Vec<Schedule> {
        self.inner.locked().list.clone()
    }

    pub fn get(&self, id: &str) -> Option<Schedule> {
        self.inner
            .locked()
            .list
            .iter()
            .find(|s| s.id == id)
            .cloned()
    }

    /// Adds a pending one; false when `max` of them wait already. The oldest finished ones beyond `keep` are dropped.
    pub fn add(&self, schedule: Schedule, max: usize, keep: usize) -> io::Result<bool> {
        let mut inner = self.inner.locked();
        let waiting = inner.list.iter().filter(|s| !s.state.finished()).count();
        if waiting >= max {
            return Ok(false);
        }
        let mut excess = (inner.list.len() - waiting).saturating_sub(keep);
        inner.list.retain(|s| {
            let drop = excess > 0 && s.state.finished();
            excess -= usize::from(drop);
            !drop
        });
        inner.list.push(schedule);
        if let Err(e) = inner.save() {
            inner.list.pop();
            return Err(e);
        }
        Ok(true)
    }

    pub fn remove(&self, id: &str) -> Result<(), RemoveError> {
        let mut inner = self.inner.locked();
        let at = inner
            .list
            .iter()
            .position(|s| s.id == id)
            .ok_or(RemoveError::Unknown)?;
        if inner.list[at].state == ScheduleState::Firing {
            return Err(RemoveError::Firing);
        }
        let gone = inner.list.remove(at);
        if inner.save().is_err() {
            inner.list.insert(at, gone);
            return Err(RemoveError::Storage);
        }
        Ok(())
    }

    /// Takes the pending schedules whose time has come at `at`: the late ones end as `missed`, the others are marked `firing`. Both are on disk before this answers;
    /// when they cannot be written, nothing is taken.
    fn claim(&self, at: u64, grace_s: u64) -> (Vec<Schedule>, Vec<Schedule>) {
        let mut inner = self.inner.locked();
        let before = inner.list.clone();
        let (mut due, mut missed) = (Vec::new(), Vec::new());
        for s in inner
            .list
            .iter_mut()
            .filter(|s| s.state == ScheduleState::Pending && s.at <= at)
        {
            if at - s.at > grace_s {
                s.state = ScheduleState::Missed;
                s.reason = Some("late".into());
                s.done_at = Some(at);
                missed.push(s.clone());
            } else {
                s.state = ScheduleState::Firing;
                due.push(s.clone());
            }
        }
        if due.is_empty() && missed.is_empty() {
            return (due, missed);
        }
        if let Err(e) = inner.save() {
            eprintln!("eh3d-server: the scheduled jobs could not be written ({e}): none is queued");
            inner.list = before;
            return (Vec::new(), Vec::new());
        }
        (due, missed)
    }

    fn finish(&self, id: &str, outcome: Result<String, String>, at: u64) -> Option<Schedule> {
        let mut inner = self.inner.locked();
        let s = inner.list.iter_mut().find(|s| s.id == id)?;
        match outcome {
            Ok(job) => {
                s.state = ScheduleState::Queued;
                s.job = Some(job);
            }
            Err(reason) => {
                s.state = ScheduleState::Failed;
                s.reason = Some(reason);
            }
        }
        s.done_at = Some(at);
        let done = s.clone();
        if let Err(e) = inner.save() {
            eprintln!("eh3d-server: the scheduled jobs could not be written ({e})");
        }
        Some(done)
    }
}

impl AppState {
    /// Starts the thread that looks at the clock for the scheduled jobs. It holds the state only while it works, so it ends when the server is dropped.
    pub fn start_schedule_thread(self: &Arc<Self>) {
        let interrupted = std::mem::take(&mut *self.schedules.interrupted.locked());
        for id in interrupted {
            if let Some(s) = self.schedules.get(&id) {
                self.tell_schedule(&s);
            }
        }
        let weak = Arc::downgrade(self);
        let spawned = std::thread::Builder::new()
            .name("eh3d-schedule".into())
            .spawn(move || loop {
                std::thread::sleep(LOOK_EVERY);
                match weak.upgrade() {
                    Some(state) => state.look_at_schedules(now()),
                    None => break,
                }
            });
        if let Err(e) = spawned {
            eprintln!("eh3d-server: the thread of the scheduled jobs did not start ({e}); no scheduled job is queued");
        }
    }

    /// One look at the scheduled jobs at the instant `at`, with the switch and the margin in force now. Nothing is started.
    pub fn look_at_schedules(self: &Arc<Self>, at: u64) {
        let hot = self.policy.get();
        // while an update waits to restart the server no job is made: the schedule waits, and is missed when the margin has passed
        if !hot.job_schedule_enabled || self.update_restart_pending() {
            return;
        }
        let (due, missed) = self.schedules.claim(at, hot.job_schedule_grace_min * 60);
        for s in missed {
            self.tell_schedule(&s);
        }
        for s in due {
            let outcome = self.queue_scheduled(&s);
            if let Some(done) = self.schedules.finish(&s.id, outcome, at) {
                self.tell_schedule(&done);
            }
        }
    }

    /// Makes the job of a schedule in the name of its owner, held so that no queue starts it. The text of the error is what `reason` keeps.
    fn queue_scheduled(self: &Arc<Self>, s: &Schedule) -> Result<String, String> {
        let who = self
            .auth
            .locked()
            .identity_of_owner(&s.owner)
            .filter(|w| w.role >= Role::Operator)
            .ok_or_else(|| "owner".to_string())?;
        self.work_create_with(&who, &s.machine, Some(&s.name), &s.app, &s.request, true)
            .map(|job| job.id)
            .map_err(|e| e.code().to_string())
    }

    /// The notification of the end of a schedule, for its owner, and a nudge on the stream.
    fn tell_schedule(&self, s: &Schedule) {
        let (kind, title) = match s.state {
            ScheduleState::Queued => ("schedule.queued", "A scheduled job is in the queue"),
            ScheduleState::Missed => ("schedule.missed", "A scheduled job was missed"),
            ScheduleState::Failed => ("schedule.failed", "A scheduled job could not be queued"),
            _ => return,
        };
        let data = json!({
            "schedule": s.id, "machine": s.machine, "name": s.name, "at": s.at,
            "job": s.job, "reason": s.reason,
        });
        let id = self
            .work
            .notes
            .locked()
            .add(kind, title, Some(s.owner.clone()), data.clone());
        self.feed.publish(
            FeedEvent::new(
                "notification",
                Visibility::Owner(s.owner.clone()),
                json!({ "id": id, "kind": kind, "title": title, "data": data }),
            )
            .machine(&s.machine)
            .app(&s.app),
        );
    }
}
