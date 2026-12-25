// =============================================================================
// EH3D-SERVER - src/api_schedules.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The routes of the scheduled jobs (`src/schedules.rs`). A person schedules them, never a token of a program nor a phone; what they make waits in the queue, held, for a
//! person to start it.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{need, need_scope, note, ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::ids::{self, Kind};
use crate::jobs::now;
use crate::schedules::{
    zone_ok, RemoveError, Schedule, ScheduleState, MAX_AHEAD_S, MAX_REQUEST_BYTES,
};
use crate::sync::Locked;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/work/schedules", get(list).post(create))
        .route("/api/v1/work/schedules/:id", delete(remove))
}

fn bad_time(detail: &str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "bad_schedule_time",
        detail,
    )
}

/// The waiting ones first, by their time; then the finished ones, the newest first.
async fn list(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let mut all: Vec<Schedule> = s
        .schedules
        .list()
        .into_iter()
        .filter(|x| x.visible_to(&who))
        .collect();
    all.sort_by_key(|x| {
        let done = x.state.finished();
        (done, if done { u64::MAX - x.at } else { x.at })
    });
    let hot = s.policy.get();
    Ok(Json(json!({
        "enabled": hot.job_schedule_enabled,
        "grace_min": hot.job_schedule_grace_min,
        "now": now(),
        "items": all.iter().map(Schedule::view).collect::<Vec<Value>>(),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewSchedule {
    machine: String,
    request: Value,
    /// Seconds of Unix time.
    at: u64,
    #[serde(default)]
    zone: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    app: Option<String>,
}

fn person(who: &Identity) -> Result<(), ApiError> {
    if who.is_token {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a token of a program schedules no job: log in as a person",
        ))
    } else {
        Ok(())
    }
}

async fn create(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<NewSchedule>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    person(&who)?;
    if crate::api_work::from_a_phone(&s, &who, &token) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "phone_start_refused",
            "a phone schedules no job: do it at Studio",
        ));
    }
    if !s.policy.get().job_schedule_enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "schedule_off",
            "scheduled jobs are off: an administrator switches them on (job_schedule_enabled)",
        ));
    }
    let at_now = now();
    if b.at <= at_now || b.at - at_now > MAX_AHEAD_S {
        return Err(bad_time("the time is in the future, at most a year ahead"));
    }
    let zone = b.zone.unwrap_or_default();
    if !zone_ok(&zone) {
        return Err(bad_time("the name of the time zone is not one"));
    }
    let app = match b.app {
        Some(a) if crate::apps::allowed(&s.cfg, &a) => a,
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_app",
                "the name of the application is not one this server accepts",
            ))
        }
        None => s.auth.locked().app_of(&token).unwrap_or_default(),
    };
    let name = b.name.unwrap_or_else(|| "job".into());
    if !crate::apps::valid_label(&name, 80) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_name",
            "the name is empty, too long or has characters that are not allowed",
        ));
    }
    let size = serde_json::to_vec(&b.request).map_or(usize::MAX, |v| v.len());
    if !b.request.is_object() || size > MAX_REQUEST_BYTES {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_plugin_request",
            "the request is an object of at most 1 MiB: name a bigger program as an artifact",
        ));
    }
    let (state, machine) = (s.clone(), b.machine.clone());
    let found = tokio::task::spawn_blocking(move || state.work_find(&machine).is_some())
        .await
        .unwrap_or(false);
    if !found {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "unknown_machine", ""));
    }
    let schedule = Schedule {
        id: ids::new(Kind::Schedule),
        machine: b.machine,
        name,
        app,
        owner: who.owner(),
        by: who.name.clone(),
        at: b.at,
        zone,
        request: b.request,
        created: at_now,
        state: ScheduleState::Pending,
        job: None,
        reason: None,
        done_at: None,
    };
    let view = schedule.view();
    let (id, machine) = (schedule.id.clone(), schedule.machine.clone());
    match s
        .schedules
        .add(schedule, s.cfg.work_queue_max, s.cfg.work_keep)
    {
        Ok(true) => {}
        Ok(false) => {
            return Err(ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "queue_full",
                "too many scheduled jobs wait already",
            ))
        }
        Err(_) => {
            return Err(ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "storage",
                "",
            ))
        }
    }
    note(
        &s,
        "work_schedule_create",
        &who,
        &[("schedule", &id), ("machine", &machine)],
    );
    Ok((StatusCode::CREATED, Json(view)))
}

/// Takes a scheduled job away (a finished one: its record). The job it already queued stays.
async fn remove(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:cancel")?;
    let unknown = || ApiError::new(StatusCode::NOT_FOUND, "unknown_schedule", "");
    // somebody else's one is not told apart from one that is not there
    if !s.schedules.get(&id).is_some_and(|x| x.visible_to(&who)) {
        return Err(unknown());
    }
    s.schedules.remove(&id).map_err(|e| match e {
        RemoveError::Unknown => unknown(),
        RemoveError::Firing => ApiError::new(StatusCode::CONFLICT, "not_in_state", ""),
        RemoveError::Storage => ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", ""),
    })?;
    note(&s, "work_schedule_remove", &who, &[("schedule", &id)]);
    Ok(Json(json!({ "ok": true })))
}
