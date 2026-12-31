// =============================================================================
// EH3D-SERVER - src/stop_all.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The stop of every machine at once (`POST /api/v1/stop-all`). **It is a stop by software, not a hardware emergency stop**: it goes through this server and the link of
//! each machine, and either of the two can fail. The button of the machine is the one to trust.
//!
//! Every machine that can move or heat is asked on a thread of its own, so that one that fails, is slow or does not answer does not hold the others back. The answer says,
//! machine by machine, what was asked and how it ended. `stopped` is only said with something read back (the controller said it stands still, the firmware of the printer
//! said it is in emergency, or the simulator stands): an order that went out and was not confirmed is `asked`. What the server can only watch (the printers of its list
//! and the nodes of the pick-and-place machines) is listed as `refused`, so that nobody takes it for stopped.
//!
//! How each kind of machine is stopped is in its plugin ([`crate::plugins::MachinePlugin::halt`]).

use std::collections::HashMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::{json, Value};

use crate::auth::Identity;
use crate::jobs::now;
use crate::plugins::{PluginResult, PluginStatus};
use crate::state::AppState;
use crate::sync::Locked;

/// How long, over the wait for a GRBL machine to stand still, an answer of a machine is waited for.
const ANSWER_MARGIN: Duration = Duration::from_secs(12);

/// What was asked of one machine.
pub mod asked {
    /// Nothing was sent.
    pub const NONE: &str = "none";
    /// The emergency stop of its plugin.
    pub const EMERGENCY_STOP: &str = "emergency_stop";
    /// The stop of the job that was active on it.
    pub const STOP_JOB: &str = "stop_job";
}

/// How the stop of one machine ended.
pub mod outcome {
    /// Something read back says that it stands.
    pub const STOPPED: &str = "stopped";
    /// The server has no job on it: nothing was sent. It may still be moved from elsewhere.
    pub const IDLE: &str = "idle";
    /// The order went out and nothing confirmed that it stands.
    pub const ASKED: &str = "asked";
    /// The order could not be delivered.
    pub const NOT_REACHED: &str = "not_reached";
    /// The server has no way, or is not allowed, to stop it.
    pub const REFUSED: &str = "refused";
    /// The stop failed in the server.
    pub const ERROR: &str = "error";
    /// No answer in time: the stop may still be on its way.
    pub const NO_ANSWER: &str = "no_answer";

    pub const ALL: [&str; 7] = [STOPPED, IDLE, ASKED, NOT_REACHED, REFUSED, ERROR, NO_ANSWER];
}

/// What the confirmation of a stop was read from.
pub mod evidence {
    pub const NONE: &str = "none";
    pub const CONTROLLER: &str = "controller";
    pub const PRINTER: &str = "printer";
    pub const SIMULATOR: &str = "simulator";
}

/// The stop of one machine.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct Halt {
    pub asked: &'static str,
    pub outcome: &'static str,
    pub evidence: &'static str,
    /// The job that was active on the machine.
    pub job: Option<String>,
    /// Whether the machine is left latched; `None` for a kind that has no latch.
    pub latched: Option<bool>,
    /// What went wrong or is not known, in English; empty when there is nothing to say.
    pub detail: String,
}

impl Halt {
    pub fn new(asked: &'static str, outcome: &'static str) -> Halt {
        Halt {
            asked,
            outcome,
            evidence: evidence::NONE,
            job: None,
            latched: None,
            detail: String::new(),
        }
    }

    pub fn read_from(mut self, from: &'static str) -> Halt {
        self.evidence = from;
        self
    }

    pub fn of_job(mut self, job: Option<String>) -> Halt {
        self.job = job;
        self
    }

    pub fn latch(mut self, latched: bool) -> Halt {
        self.latched = Some(latched);
        self
    }

    pub fn saying(mut self, detail: impl Into<String>) -> Halt {
        self.detail = detail.into();
        self
    }

    /// Whether a stop order left for the machine: it was confirmed, or it went out and waits to be.
    pub fn delivered(&self) -> bool {
        self.outcome == outcome::STOPPED || self.outcome == outcome::ASKED
    }

    /// The answer of the stop of one machine: the words a machine has in `POST /stop-all`, so that every kind says it the same way. `ok` is false when no order
    /// left for the machine, and `stopped` is true only with something read back. The fields of `more` are what the kind adds.
    pub fn answer(&self, more: Value) -> Value {
        let mut out = match more {
            Value::Object(_) => more,
            _ => json!({}),
        };
        let words = json!(self);
        for (key, value) in words.as_object().into_iter().flatten() {
            out[key.as_str()] = value.clone();
        }
        out["ok"] = json!(self.delivered());
        out["stopped"] = json!(self.outcome == outcome::STOPPED);
        out
    }
}

/// The job of the queue that is active on a machine, if any.
pub fn active_job(st: &Arc<AppState>, machine: &str) -> Option<String> {
    st.work
        .jobs
        .locked()
        .active_on(machine)
        .map(|j| j.id.clone())
}

/// For the end of the server: the stop of every machine that has a job of the queue running or held, except the ones that go on by themselves (a 3D printer runs
/// its program). Each on a thread of its own, and no longer than `limit` is waited for them.
pub fn halt_running(st: &Arc<AppState>, limit: Duration) {
    let who = Identity {
        name: "server".into(),
        role: crate::auth::Role::Admin,
        is_token: false,
        token_id: None,
        scopes: None,
        template: None,
        uid: None,
        expires: None,
    };
    let (told, heard) = mpsc::channel::<()>();
    let mut asked_of = 0usize;
    for plugin in st.plugins.all() {
        if !plugin.moves() || !plugin.stops_at_shutdown() {
            continue;
        }
        for m in plugin.machines(st) {
            if active_job(st, &m.id).is_none() {
                continue;
            }
            let (st, plugin, who, told) = (st.clone(), plugin.clone(), who.clone(), told.clone());
            let spawned = std::thread::Builder::new()
                .name("shutdown-stop".into())
                .spawn(move || {
                    let _ = catch_unwind(AssertUnwindSafe(|| plugin.halt(&st, &m.id, &who)));
                    let _ = told.send(());
                });
            match spawned {
                Ok(_) => asked_of += 1,
                Err(e) => {
                    eprintln!("eh3d-server: a thread of the stop at the end did not start ({e})")
                }
            }
        }
    }
    drop(told);
    let end = Instant::now() + limit;
    for _ in 0..asked_of {
        if heard
            .recv_timeout(end.saturating_duration_since(Instant::now()))
            .is_err()
        {
            break;
        }
    }
}

/// The stop of a machine with no emergency stop of its own: the job of the queue that is active on it is stopped, and the plugin is read again.
pub fn halt_by_job(
    st: &Arc<AppState>,
    machine: &str,
    who: &Identity,
    simulator: bool,
    status: &dyn Fn(&str) -> PluginResult<PluginStatus>,
) -> Halt {
    let found = st
        .work
        .jobs
        .locked()
        .active_on(machine)
        .map(|j| (j.id.clone(), j.native.clone()));
    let Some((id, native)) = found else {
        return Halt::new(asked::NONE, outcome::IDLE);
    };
    let halt = match st.work_cancel(&id, who) {
        // the job ended by itself after the book last looked
        Err(e) if e.code() == "not_cancellable" => Halt::new(asked::NONE, outcome::IDLE),
        Err(e) => Halt::new(asked::STOP_JOB, outcome::ERROR)
            .saying(format!("{} {}", e.code(), e.detail()).trim().to_string()),
        Ok(_) if simulator && status(&native).is_ok_and(|s| !s.state.active()) => {
            Halt::new(asked::STOP_JOB, outcome::STOPPED).read_from(evidence::SIMULATOR)
        }
        Ok(_) => Halt::new(asked::STOP_JOB, outcome::ASKED),
    };
    halt.of_job(Some(id))
}

/// A machine the server only reads.
fn watched(id: &str, name: &str, kind: &str, why: &str) -> Value {
    entry(
        id,
        name,
        kind,
        &Halt::new(asked::NONE, outcome::REFUSED).saying(why),
    )
}

fn entry(id: &str, name: &str, kind: &str, halt: &Halt) -> Value {
    let mut out = json!(halt);
    out["id"] = json!(id);
    out["name"] = json!(name);
    out["kind"] = json!(kind);
    out
}

/// Stops every machine of every plugin, each on its own thread, and tells what became of each.
pub fn stop_everything(st: &Arc<AppState>, who: &Identity) -> Value {
    let limit = Duration::from_secs(st.cfg.grbl_stop_wait_s) + ANSWER_MARGIN;
    stop_within(st, who, limit)
}

/// [`stop_everything`] with the time the machines have to answer.
pub fn stop_within(st: &Arc<AppState>, who: &Identity, limit: Duration) -> Value {
    let (told, heard) = mpsc::channel::<(usize, Halt)>();
    let mut targets = Vec::new();
    for plugin in st.plugins.all() {
        if !plugin.moves() {
            continue;
        }
        for m in plugin.machines(st) {
            let n = targets.len();
            // the job is read before the stop: it may be ended by the time an answer is given up
            let job = active_job(st, &m.id);
            targets.push((m.id.clone(), m.name, plugin.clone(), job));
            let (st, plugin, who, told) = (st.clone(), plugin.clone(), who.clone(), told.clone());
            let id = m.id;
            let spawned = std::thread::Builder::new()
                .name("stop-all".into())
                .spawn(move || {
                    let halt = catch_unwind(AssertUnwindSafe(|| plugin.halt(&st, &id, &who)))
                        .unwrap_or_else(|_| {
                            Halt::new(asked::NONE, outcome::ERROR)
                                .saying("the stop of this machine failed in the server")
                        });
                    let _ = told.send((n, halt));
                });
            if let Err(e) = spawned {
                // nobody will answer for this machine: it is told as `no_answer`
                eprintln!("eh3d-server: a thread of the stop of every machine did not start ({e})");
            }
        }
    }
    drop(told);
    // the head nodes whose outputs this server may have switched on are switched off, each on its own thread too
    let outputs = st.cfg.pnp_head_outputs_enabled;
    let (head_told, head_heard) = mpsc::channel::<(String, bool)>();
    let mut heads = 0usize;
    if outputs && st.pnp_nodes.limits.enabled {
        for node in st.pnp_nodes.targets() {
            if node.kind != "head" {
                continue;
            }
            let told = head_told.clone();
            let spawned = std::thread::Builder::new()
                .name("stop-head".into())
                .spawn(move || {
                    let off = crate::pnp_head::switch_all_off(&node.address, &node.token);
                    let _ = told.send((node.id, off));
                });
            match spawned {
                Ok(_) => heads += 1,
                Err(e) => {
                    eprintln!("eh3d-server: a thread of the stop of a head did not start ({e})")
                }
            }
        }
    }
    drop(head_told);
    let end = Instant::now() + limit;
    let mut done: HashMap<usize, Halt> = HashMap::new();
    while done.len() < targets.len() {
        match heard.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok((n, halt)) => {
                done.insert(n, halt);
            }
            Err(_) => break,
        }
    }
    let mut machines: Vec<Value> = targets
        .iter()
        .enumerate()
        .map(|(n, (id, name, plugin, job))| {
            let halt = done.remove(&n).unwrap_or_else(|| {
                let halt = plugin.unanswered(st, id, job.clone());
                let said = if halt.asked == asked::NONE {
                    "no answer in time: look at the machine"
                } else {
                    "no answer in time: the stop was asked and may still be on its way; look at the machine"
                };
                halt.saying(said)
            });
            entry(id, name, plugin.kind(), &halt)
        })
        .collect();
    let now_is = Instant::now();
    for p in st.printers.list_views(false, now_is) {
        if p["enabled"] == true {
            machines.push(watched(
                p["id"].as_str().unwrap_or(""),
                p["name"].as_str().unwrap_or(""),
                "watched_printer",
                "the server only reads this printer and cannot stop it",
            ));
        }
    }
    let mut switched: HashMap<String, bool> = HashMap::new();
    while switched.len() < heads {
        match head_heard.recv_timeout(end.saturating_duration_since(Instant::now())) {
            Ok((id, off)) => {
                switched.insert(id, off);
            }
            Err(_) => break,
        }
    }
    for p in st.pnp_nodes.list_views(now_is) {
        if p["enabled"] != true {
            continue;
        }
        let (id, name) = (
            p["id"].as_str().unwrap_or(""),
            p["name"].as_str().unwrap_or(""),
        );
        if !outputs || p["kind"] != "head" {
            let why = "the server has no stop order for this node";
            machines.push(watched(id, name, "pnp_node", why));
            continue;
        }
        let halt = match switched.get(id) {
            Some(true) => Halt::new(asked::EMERGENCY_STOP, outcome::ASKED).saying(
                "the head was asked to stop and to switch its dispenser and actuators off; the axes of the machine are stopped by the machine",
            ),
            Some(false) => Halt::new(asked::EMERGENCY_STOP, outcome::NOT_REACHED)
                .saying("the head did not take every order: look at the machine"),
            None => Halt::new(asked::EMERGENCY_STOP, outcome::NO_ANSWER)
                .saying("no answer in time: look at the machine"),
        };
        machines.push(entry(id, name, "pnp_node", &halt));
    }
    let mut counts = serde_json::Map::new();
    for word in outcome::ALL {
        let n = machines.iter().filter(|m| m["outcome"] == word).count();
        counts.insert(word.to_string(), json!(n));
    }
    let needs_attention = machines
        .iter()
        .any(|m| m["outcome"] != outcome::STOPPED && m["outcome"] != outcome::IDLE);
    json!({
        "at_unix": now(),
        "hardware_emergency_stop": false,
        "needs_attention": needs_attention,
        "counts": counts,
        "machines": machines,
    })
}
