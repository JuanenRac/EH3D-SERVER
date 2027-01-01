// =============================================================================
// EH3D-SERVER - src/api_work.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The interface of the generic work of the machines: the plugins and their machines (`/api/v1/plugins`, `/api/v1/work/machines`), the queue of jobs with its history
//! (`/api/v1/work/jobs`), the stream of events (`/api/v1/events/stream`, server-sent events) and the notifications (`/api/v1/notifications`). The old routes of the machines
//! and of the jobs (`/api/v1/machines`, `/api/v1/jobs`) are not touched; the `bungard` plugin works on the same machines and the same jobs. The rules are in `src/work.rs`
//! and `src/plugins.rs`, and `docs/MACHINE_PLUGINS.md` explains them.

use std::collections::{HashSet, VecDeque};
use std::convert::Infallible;
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;

use crate::api::{identify_open, ApiError, ApiJson, ApiResult, Authed, Shared, TokenQuery};
use crate::auth::{Identity, Role};
use crate::feed::{ClientGuard, FeedEvent, Filter};
use crate::jobs::now;
use crate::machines::valid_id;
use crate::phone_files::{Client, Kind};
use crate::plugins::PluginError;
use crate::state::AppState;
use crate::sync::Locked;
use crate::work::{Fail, WError, WorkMachine};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/plugins", get(list_plugins))
        .route(
            "/api/v1/work/machines",
            get(list_machines).post(add_machine),
        )
        .route(
            "/api/v1/work/machines/:id",
            get(get_machine).put(change_machine).delete(remove_machine),
        )
        .route("/api/v1/work/machines/:id/position", get(op_position))
        .route("/api/v1/work/machines/:id/jog", post(op_jog))
        .route("/api/v1/work/machines/:id/hold", post(hold_arm))
        .route(
            "/api/v1/work/machines/:id/hold/:hold",
            axum::routing::delete(hold_release),
        )
        .route("/api/v1/work/machines/:id/hold/:hold/beat", post(hold_beat))
        .route(
            "/api/v1/work/machines/:id/emergency-stop",
            post(op_emergency_stop),
        )
        .route("/api/v1/work/machines/:id/release", post(op_release))
        .route(
            "/api/v1/work/machines/:id/laser/test-fire",
            post(op_test_fire),
        )
        .route(
            "/api/v1/work/machines/:id/laser/release",
            post(op_laser_release),
        )
        .route(
            "/api/v1/work/machines/:id/laser/inputs",
            post(op_laser_inputs),
        )
        .route(
            "/api/v1/work/machines/:id/laser/objects",
            post(op_laser_objects),
        )
        .route(
            "/api/v1/work/machines/:id/laser/objects/check",
            post(op_laser_objects_check),
        )
        .route(
            "/api/v1/work/machines/:id/laser/adjust",
            post(op_laser_adjust),
        )
        .route("/api/v1/work/machines/:id/state", get(op_state))
        .route(
            "/api/v1/work/machines/:id/phone-file",
            post(create_phone_file),
        )
        .route(
            "/api/v1/work/machines/:id/bambu/light",
            post(op_bambu_light),
        )
        .route("/api/v1/work/machines/:id/bambu/fan", post(op_bambu_fan))
        .route(
            "/api/v1/work/machines/:id/bambu/temperature",
            post(op_bambu_temperature),
        )
        .route(
            "/api/v1/work/machines/:id/bambu/print",
            post(op_bambu_print),
        )
        .route(
            "/api/v1/work/machines/:id/bambu/forget-certificate",
            post(op_bambu_forget),
        )
        .route("/api/v1/work/machines/:id/bambu/files", get(op_bambu_files))
        .route(
            "/api/v1/work/machines/:id/bambu/files/:printer_file",
            get(bambu_file),
        )
        .route("/api/v1/work/machines/:id/tools", get(op_tools))
        .route(
            "/api/v1/work/machines/:id/feeders",
            get(op_feeders).put(op_set_feeder),
        )
        .route(
            "/api/v1/work/machines/:id/temperatures",
            get(op_temperatures).put(op_set_temperature),
        )
        .route("/api/v1/work/machines/:id/layer", get(op_layer))
        .route(
            "/api/v1/work/machines/:id/compat/moonraker",
            get(op_compat_moonraker),
        )
        .route(
            "/api/v1/work/machines/:id/compat/octoprint",
            get(op_compat_octoprint),
        )
        .route(
            "/api/v1/work/machines/:id/compat/key",
            get(compat_key_state)
                .post(compat_key_issue)
                .delete(compat_key_revoke),
        )
        .route("/api/v1/work/jobs", get(list_jobs).post(create_job))
        .route("/api/v1/work/farm/jobs", post(create_farm_jobs))
        .route("/api/v1/work/jobs/:id", get(get_job).delete(remove_job))
        .route("/api/v1/work/jobs/:id/layers", get(job_layers))
        .route("/api/v1/work/jobs/:id/findings", get(job_findings))
        .route("/api/v1/work/jobs/:id/authorize", post(authorize_job))
        .route("/api/v1/work/jobs/:id/start", post(start_job))
        .route("/api/v1/work/jobs/:id/pause", post(pause_job))
        .route("/api/v1/work/jobs/:id/resume", post(resume_job))
        .route("/api/v1/work/jobs/:id/cancel", post(cancel_job))
        .route("/api/v1/events/stream", get(stream_events))
        .route("/api/v1/notifications", get(list_notifications))
        .route("/api/v1/notifications/read", post(read_notifications))
}

impl From<Fail> for ApiError {
    fn from(e: Fail) -> Self {
        let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        ApiError::new(status, e.code(), e.detail())
    }
}

impl From<WError> for ApiError {
    fn from(e: WError) -> Self {
        ApiError::from(Fail::Work(e))
    }
}

impl From<PluginError> for ApiError {
    fn from(e: PluginError) -> Self {
        ApiError::from(Fail::Plugin(e))
    }
}

/// Runs the work of the plugins off the threads that answer requests (a plan can take a while).
async fn run<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Fail> + Send + 'static,
) -> Result<T, ApiError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
        .map_err(Into::into)
}

fn bad_app() -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_app", "")
}

// ---- plugins and machines ---------------------------------------------------------------------------------------------------------------

async fn list_plugins(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let list: Vec<Value> = s
        .plugins
        .all()
        .iter()
        .map(|p| {
            json!({
                "kind": p.kind(), "title": p.title(), "capabilities": p.capabilities(),
                "manages_machines": p.manages_machines(),
            })
        })
        .collect();
    Ok(Json(json!({ "plugins": list })))
}

async fn list_machines(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    let machines = run(move || Ok(state.work_machines_view())).await?;
    Ok(Json(json!({ "machines": machines })))
}

async fn get_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    let found = run(move || Ok(state.work_machines_view())).await?;
    found
        .into_iter()
        .find(|m| m["id"] == id.as_str())
        .map(Json)
        .ok_or_else(|| WError::UnknownMachine.into())
}

#[derive(Deserialize)]
struct NewMachine {
    id: String,
    name: String,
    plugin: String,
    #[serde(default)]
    settings: Option<Value>,
}

/// The settings of a machine: nothing, or an object that the plugin accepts.
fn settings_of(s: &Shared, plugin: &str, settings: Option<Value>) -> Result<Value, Fail> {
    let plugin = s.plugins.get(plugin).ok_or(WError::UnknownPlugin)?;
    let settings = match settings {
        None | Some(Value::Null) => json!({}),
        Some(v) if v.is_object() => v,
        Some(_) => return Err(WError::BadSettings.into()),
    };
    plugin.check_settings(&settings)?;
    Ok(settings)
}

/// The refusal of a request that would loosen a limit of a machine of a plugin.
fn looser(found: &crate::tighten::Loosened) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "machine_limit_looser",
        found.detail("work-machines.json"),
    )
}

async fn add_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewMachine>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    if !valid_id(&b.id) {
        return Err(WError::BadId.into());
    }
    if !crate::apps::valid_label(&b.name, 80) {
        return Err(WError::BadName.into());
    }
    let plugin = s.plugins.get(&b.plugin).ok_or(WError::UnknownPlugin)?;
    if !plugin.manages_machines() {
        return Err(PluginError::NotSupported(
            "the machines of this plugin are made elsewhere (bungard: POST /api/v1/machines)",
        )
        .into());
    }
    // a machine made again with the id of a deleted one keeps what that one had, and takes what the request leaves out
    let removed = s
        .limit_memory
        .locked()
        .plugin(&b.plugin, &b.id)
        .cloned()
        .unwrap_or_default();
    let mut wanted = b.settings;
    if !removed.is_empty() {
        let mut object = match wanted.take() {
            None | Some(Value::Null) => serde_json::Map::new(),
            Some(Value::Object(object)) => object,
            Some(_) => return Err(WError::BadSettings.into()),
        };
        for (key, value) in &removed {
            let entry = object.entry(key.clone()).or_insert(Value::Null);
            if entry.is_null() {
                *entry = value.clone();
            }
        }
        wanted = Some(Value::Object(object));
    }
    let settings = settings_of(&s, &b.plugin, wanted)?;
    let state = s.clone();
    let id = b.id.clone();
    let taken = run(move || Ok(state.work_find(&id).is_some())).await?;
    if taken {
        return Err(WError::MachineExists.into());
    }
    let removed = Value::Object(removed);
    if let Some(found) = crate::tighten::machine_settings(&b.plugin, &removed, &settings) {
        return Err(looser(&found));
    }
    let machine = WorkMachine {
        id: b.id,
        name: b.name.trim().to_string(),
        plugin: b.plugin,
        settings,
        created: now(),
    };
    s.work.machines.locked().add(machine.clone())?;
    crate::api::note(
        &s,
        "work_machine_create",
        &who,
        &[("machine", &machine.id), ("plugin", &machine.plugin)],
    );
    s.announce_machine("machine.created", &machine.id, &machine.name);
    Ok((StatusCode::CREATED, Json(machine.view())))
}

#[derive(Deserialize)]
struct MachineChange {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    settings: Option<Value>,
}

async fn change_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<MachineChange>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    let current = s
        .work
        .machines
        .locked()
        .get(&id)
        .cloned()
        .ok_or(WError::UnknownMachine)?;
    let name = match b.name {
        Some(n) if crate::apps::valid_label(&n, 80) => Some(n.trim().to_string()),
        Some(_) => return Err(WError::BadName.into()),
        None => None,
    };
    let settings = match b.settings {
        Some(mut v) => {
            crate::secrets::keep_masked(&current.settings, &mut v);
            Some(settings_of(&s, &current.plugin, Some(v))?)
        }
        None => None,
    };
    // where the machine is reached does not change under a job: its stop has to get to the controller that has it
    if let Some(new) = &settings {
        let moved = ["connection", "grbl_link", "grbl_address"]
            .iter()
            .any(|key| new.get(key) != current.settings.get(key));
        let running = s
            .work
            .jobs
            .locked()
            .list()
            .iter()
            .any(|j| j.machine == id && j.state.active());
        if moved && running {
            return Err(WError::MachineBusy.into());
        }
    }
    // the comparison and the change are made under one lock, so that two changes cannot loosen a limit between them
    let machine = {
        let mut book = s.work.machines.locked();
        if let Some(new) = &settings {
            let old = &book.get(&id).ok_or(WError::UnknownMachine)?.settings;
            if let Some(found) = crate::tighten::machine_settings(&current.plugin, old, new) {
                return Err(looser(&found));
            }
        }
        book.edit(&id, name, settings)?
    };
    crate::api::note(&s, "work_machine_change", &who, &[("machine", &id)]);
    s.announce_machine("machine.changed", &machine.id, &machine.name);
    Ok(Json(machine.view()))
}

async fn remove_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    let name = s
        .work
        .machines
        .locked()
        .get(&id)
        .map(|m| m.name.clone())
        .ok_or(WError::UnknownMachine)?;
    let open = s
        .work
        .jobs
        .locked()
        .list()
        .iter()
        .any(|j| j.machine == id && !j.state.finished());
    if open {
        return Err(WError::MachineBusy.into());
    }
    {
        let mut book = s.work.machines.locked();
        let machine = book.get(&id).ok_or(WError::UnknownMachine)?;
        // written before the machine goes: if it cannot be kept, the machine stays
        let limits = crate::tighten::limits_of(&machine.plugin, &machine.settings);
        s.limit_memory
            .locked()
            .keep_plugin(&machine.plugin, &id, limits)
            .map_err(|_| WError::Storage)?;
        book.remove(&id)?;
    }
    // the key of the compatibility routes goes with the machine
    let _ = s.compat_keys.revoke(&id);
    crate::api::note(&s, "work_machine_remove", &who, &[("machine", &id)]);
    s.announce_machine("machine.removed", &id, &name);
    Ok(Json(json!({ "ok": true })))
}

// ---- what a plugin adds to its machines -------------------------------------------------------------------------------------------------

fn role_of(name: &str) -> Role {
    match name {
        "admin" => Role::Admin,
        "operator" => Role::Operator,
        _ => Role::Viewer,
    }
}

/// The operations that move a machine or fire its beam outside a job: from a phone they need a live hold-to-run (`POST .../hold`).
const HELD_OPS: [&str; 2] = ["jog", "laser/test-fire"];

/// Whether `route` orders a heater or a fan, and if so whether the order leaves it on. Only an order that says zero switches off: any other, also one that does not
/// read well, is taken to heat.
fn heater_order(method: &str, route: &str, body: &Value) -> Option<bool> {
    let key = match route {
        "temperatures" | "bambu/temperature" => "target_c",
        "bambu/fan" => "percent",
        _ => return None,
    };
    (method != "GET").then(|| body.get(key).and_then(Value::as_f64) != Some(0.0))
}

/// A jog and a test fire are taken only while `hand_motion_enabled` is on, whoever asks. Read for each order, so switching it off counts at once.
fn need_hand_motion(s: &Shared) -> Result<(), ApiError> {
    if s.policy.get().hand_motion_enabled {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "hand_motion_off",
        "moving by hand and the test fire are off: an administrator switches hand_motion_enabled on (the security page or server.cfg)",
    ))
}

/// The operation, and in the audit the jog or the test fire that was refused, with the code of the refusal.
async fn machine_op(
    s: &Shared,
    who: &Identity,
    token: &str,
    id: &str,
    method: &'static str,
    route: &'static str,
    raw: &[u8],
) -> ApiResult {
    let answer = machine_op_checked(s, who, token, id, method, route, raw).await;
    if let Err(e) = &answer {
        if HELD_OPS.contains(&route) {
            refused_by_hand(s, who, id, route, e);
        }
    }
    answer
}

fn refused_by_hand(s: &Shared, who: &Identity, id: &str, op: &str, e: &ApiError) {
    crate::api::note(
        s,
        "work_machine_op_refused",
        who,
        &[("machine", id), ("op", op), ("code", e.code())],
    );
}

/// Does one of the routes a plugin adds under `/work/machines/{id}/`: the machine has to be of a plugin that has the route, and the caller has the role and the scope that
/// the plugin names for it. The body is JSON, or nothing (an emergency stop must not need a body). An emergency stop is open to any valid login or token (a stop
/// only makes the machine safer). A jog or a test fire from a phone names a live hold-to-run of its login in `hold`.
async fn machine_op_checked(
    s: &Shared,
    who: &Identity,
    token: &str,
    id: &str,
    method: &'static str,
    route: &'static str,
    raw: &[u8],
) -> ApiResult {
    let state = s.clone();
    let wanted = id.to_string();
    let plugin = run(move || {
        state
            .work_find(&wanted)
            .ok_or(Fail::Work(WError::UnknownMachine))
    })
    .await?;
    let spec = plugin
        .routes()
        .iter()
        .find(|r| r.method == method && r.path == route)
        .ok_or(PluginError::NotSupported(
            "this kind of machine has no such operation",
        ))?;
    if route != "emergency-stop" {
        crate::api::need(who, role_of(spec.role))?;
        crate::api::need_scope(who, spec.scope)?;
    }
    if HELD_OPS.contains(&route) {
        need_hand_motion(s)?;
    }
    // whatever comes with an emergency stop is not read: a body that was written wrong must not leave the machine going
    let body: Value = if route == "emergency-stop" || raw.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        serde_json::from_slice(raw).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the body is not JSON",
            )
        })?
    };
    // a write with no body is an empty object (an emergency stop does not need a body); a read has none
    let mut body = if method != "GET" && body.is_null() {
        json!({})
    } else {
        body
    };
    // jog, test fire, heaters, fan and the like set a machine going as a job does: a program token needs the scope by name. Switching a heater or a fan off does not
    if route != "emergency-stop" && s.cfg.auth_start_needs_station {
        let heat = heater_order(method, route, &body);
        if spec.scope == "jobs:start" && heat != Some(false) {
            crate::api::need_explicit_scope(who, spec.scope)?;
        }
        // a heater stays on after the order, so no button held on a phone covers it: it is switched on only where a job is started
        if heat == Some(true) && from_a_phone(s, who, token) {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "phone_start_refused",
                "a phone switches no heater or fan on: a person does it at Studio or at a panel (a login made at a registered station); switching off and stopping stay open",
            ));
        }
    }
    // a phone and a page of Studio move the machine or fire the beam only while its button is held, and only with a hold asked for apart; Studio also only while the
    // password typed for it is still fresh
    let held_op = HELD_OPS.contains(&route);
    let web = held_op && web_login(s, token);
    if web {
        need_motion(s, token)?;
    }
    let by_hand = web || (held_op && from_a_phone(s, who, token));
    let hold = if by_hand {
        let named = body
            .as_object_mut()
            .and_then(|o| o.remove("hold"))
            .and_then(|v| v.as_str().map(str::to_string))
            .ok_or_else(hold_missing)?;
        sweep_holds(s);
        s.holds
            .locked()
            .allow(&named, id, token, std::time::Instant::now())
            .map_err(|_| hold_missing())?;
        Some(named)
    } else {
        if let Some(o) = body.as_object_mut() {
            o.remove("hold");
        }
        None
    };
    let state = s.clone();
    let (machine, by) = (id.to_string(), who.name.clone());
    let answer = run(move || {
        plugin
            .operation(&state, &machine, route, &body, &by)
            .map_err(Fail::Plugin)
    })
    .await;
    if let Some(named) = &hold {
        // the move is over when the plugin answers; a hold that ended meanwhile stops the machine
        let alive = s
            .holds
            .locked()
            .alive(named, id, token, std::time::Instant::now());
        s.holds.locked().settled(named);
        if !alive {
            stop_after_hold(s, id);
        }
    }
    let answer = answer?;
    if method != "GET" {
        let mut more = vec![("machine", id), ("op", route)];
        if hold.is_some() {
            more.push(("hold", if web { "web" } else { "phone" }));
        }
        crate::api::note(s, "work_machine_op", who, &more);
    }
    Ok(Json(answer))
}

fn hold_missing() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "hold_required",
        "from a phone a jog or a test fire needs a live hold-to-run of this login and machine: POST /api/v1/work/machines/{id}/hold with {\"confirm\": true}, beat it, and name it in `hold`",
    )
}

/// Whether the login of `token` is one of Studio.
fn web_login(s: &Shared, token: &str) -> bool {
    s.auth.locked().is_web_login(token)
}

/// A login of Studio has typed its password lately; the use makes the unlock last again. Every other login passes.
pub(crate) fn need_motion(s: &Shared, token: &str) -> Result<(), ApiError> {
    if s.auth
        .locked()
        .use_motion(token, crate::jobs::now(), s.cfg.motion_unlock_s)
    {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "motion_locked",
        "type the password again to move by hand: POST /api/v1/auth/motion-unlock",
    ))
}

/// The login has typed its password lately, whatever it is (no login passes without, unlike [`need_motion`]). The order does not make the unlock last longer.
pub(crate) fn need_typed_unlock(s: &Shared, token: &str) -> Result<(), ApiError> {
    if s.auth
        .locked()
        .use_typed_unlock(token, crate::jobs::now())
    {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "motion_locked",
        "type the password again: POST /api/v1/auth/motion-unlock",
    ))
}

/// Ends every hold of the login of `token` and stops what one of them may still be moving.
pub(crate) fn drop_holds(s: &Shared, token: &str) {
    let stop = s.holds.locked().release_owner(token);
    for machine in stop {
        stop_after_hold(s, &machine);
    }
}

/// Ends the holds that stopped beating and stops each machine on which one of them allowed a move that may still be going.
fn sweep_holds(s: &Shared) {
    let lapsed = s.holds.locked().sweep(std::time::Instant::now());
    for machine in lapsed {
        stop_after_hold(s, &machine);
    }
}

/// A hold-to-run ended while a move it allowed may still be going: the machine gets its emergency stop when its plugin has one. The simulated machines finish a
/// jog or a test fire before they answer, so this only acts on a machine that answers before it is done.
fn stop_after_hold(s: &Shared, machine: &str) {
    let Some(plugin) = s.work_find(machine) else {
        return;
    };
    if plugin
        .routes()
        .iter()
        .any(|r| r.method == "POST" && r.path == "emergency-stop")
    {
        let _ = plugin.operation(s, machine, "emergency-stop", &json!({}), "hold-to-run");
    }
    s.audit.event(
        "hold_lapsed_stop",
        &[("machine", machine), ("by", "server")],
    );
}

macro_rules! machine_op {
    ($name:ident, $method:literal, $route:literal) => {
        async fn $name(
            State(s): State<Shared>,
            Authed(who, token): Authed,
            Path(id): Path<String>,
            body: axum::body::Bytes,
        ) -> ApiResult {
            machine_op(&s, &who, &token, &id, $method, $route, &body).await
        }
    };
}

/// One file of the storage of a machine, as bytes: the role and the scope are those of the list (`GET .../bambu/files`), and the plugin checks its switches.
async fn bambu_file(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((id, name)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let (state, wanted) = (s.clone(), id.clone());
    let plugin = run(move || {
        state
            .work_find(&wanted)
            .ok_or(Fail::Work(WError::UnknownMachine))
    })
    .await?;
    let spec = plugin
        .routes()
        .iter()
        .find(|r| r.method == "GET" && r.path == "bambu/files")
        .ok_or(PluginError::NotSupported(
            "this kind of machine has no such operation",
        ))?;
    crate::api::need(&who, role_of(spec.role))?;
    crate::api::need_scope(&who, spec.scope)?;
    // the name came from the path: what goes into the header of the answer is held to plain characters
    let shown: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || " ._-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    let (state, by) = (s.clone(), who.name.clone());
    let bytes = run(move || {
        plugin
            .machine_file(&state, &id, &name, &by)
            .map_err(Fail::Plugin)
    })
    .await?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/octet-stream".to_string()),
            (header::CACHE_CONTROL, "no-store".to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{shown}\""),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HoldAsk {
    /// The person confirmed apart, on the phone, that the machine may move or fire while the button is held.
    confirm: bool,
}

/// The machine has an operation that needs the hold-to-run from a phone.
async fn holdable(s: &Shared, id: &str) -> Result<(), ApiError> {
    let (state, wanted) = (s.clone(), id.to_string());
    let plugin = run(move || {
        state
            .work_find(&wanted)
            .ok_or(Fail::Work(WError::UnknownMachine))
    })
    .await?;
    if plugin.routes().iter().any(|r| HELD_OPS.contains(&r.path)) {
        Ok(())
    } else {
        Err(PluginError::NotSupported("this kind of machine has no jog and no test fire").into())
    }
}

/// Gives a hold-to-run of a machine to the login that asks, after the person confirmed apart: it lives while the phone beats it (`.../beat`) at least every
/// `phone_deadman_ms`, and `phone_hold_max_s` at the most.
async fn hold_arm(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<HoldAsk>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:start")?;
    if who.is_token {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a hold-to-run is held by a person",
        ));
    }
    if !b.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            "the person confirms apart that the machine may move: {\"confirm\": true}",
        ));
    }
    holdable(&s, &id).await?;
    if let Err(e) = need_hand_motion(&s) {
        refused_by_hand(&s, &who, &id, "hold", &e);
        return Err(e);
    }
    need_motion(&s, &token)?;
    sweep_holds(&s);
    let beat = Duration::from_millis(s.cfg.phone_deadman_ms);
    let longest = Duration::from_secs(s.cfg.phone_hold_max_s);
    let hold = s
        .holds
        .locked()
        .arm(&id, &token, beat, longest, std::time::Instant::now())
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::TOO_MANY_REQUESTS,
                "queue_full",
                "too many hold-to-run buttons are held at once",
            )
        })?;
    // a watcher of the holds runs while there are any, so a button that stops beating stops the machine even when the phone sends nothing more
    if s.holds.locked().start_watch() {
        let st = s.clone();
        let every = (beat / 4).max(Duration::from_millis(25));
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(every).await;
                sweep_holds(&st);
                if st.holds.locked().stop_watch_if_idle() {
                    break;
                }
            }
        });
    }
    crate::api::note(&s, "hold_arm", &who, &[("machine", &id)]);
    Ok(Json(json!({
        "hold": hold, "beat_ms": s.cfg.phone_deadman_ms, "max_s": s.cfg.phone_hold_max_s,
    })))
}

/// A beat of the hold-to-run button: the hold lives `phone_deadman_ms` longer.
async fn hold_beat(
    State(s): State<Shared>,
    Authed(_, token): Authed,
    Path((id, hold)): Path<(String, String)>,
) -> ApiResult {
    // switched off, or a locked login: no button is kept alive, so the hold lapses and what it moves is stopped
    need_hand_motion(&s)?;
    need_motion(&s, &token)?;
    sweep_holds(&s);
    let beat = Duration::from_millis(s.cfg.phone_deadman_ms);
    s.holds
        .locked()
        .beat(&hold, &id, &token, beat, std::time::Instant::now())
        .map_err(|_| hold_missing())?;
    Ok(Json(
        json!({ "ok": true, "beat_ms": s.cfg.phone_deadman_ms }),
    ))
}

/// The finger left the button: the hold ends, and a move it allowed that may still be going is stopped.
async fn hold_release(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path((id, hold)): Path<(String, String)>,
) -> ApiResult {
    let moving = s
        .holds
        .locked()
        .release(&hold, &id, &token)
        .map_err(|_| hold_missing())?;
    if moving {
        stop_after_hold(&s, &id);
    }
    crate::api::note(&s, "hold_release", &who, &[("machine", &id)]);
    Ok(Json(json!({ "ok": true, "stopped": moving })))
}

machine_op!(op_position, "GET", "position");
machine_op!(op_jog, "POST", "jog");
machine_op!(op_emergency_stop, "POST", "emergency-stop");
machine_op!(op_release, "POST", "release");
machine_op!(op_test_fire, "POST", "laser/test-fire");
machine_op!(op_laser_inputs, "POST", "laser/inputs");
machine_op!(op_laser_release, "POST", "laser/release");
machine_op!(op_laser_objects, "POST", "laser/objects");
machine_op!(op_laser_objects_check, "POST", "laser/objects/check");
machine_op!(op_laser_adjust, "POST", "laser/adjust");
machine_op!(op_state, "GET", "state");
machine_op!(op_bambu_light, "POST", "bambu/light");
machine_op!(op_bambu_fan, "POST", "bambu/fan");
machine_op!(op_bambu_temperature, "POST", "bambu/temperature");
machine_op!(op_bambu_print, "POST", "bambu/print");
machine_op!(op_bambu_forget, "POST", "bambu/forget-certificate");
machine_op!(op_bambu_files, "GET", "bambu/files");
machine_op!(op_tools, "GET", "tools");
machine_op!(op_feeders, "GET", "feeders");
machine_op!(op_set_feeder, "PUT", "feeders");
machine_op!(op_temperatures, "GET", "temperatures");
machine_op!(op_set_temperature, "PUT", "temperatures");
machine_op!(op_layer, "GET", "layer");
machine_op!(op_compat_moonraker, "GET", "compat/moonraker");
machine_op!(op_compat_octoprint, "GET", "compat/octoprint");

/// The machine of the plugin `printer3d` whose compatibility key a route reads or changes.
fn printer_for_key(s: &Shared, id: &str) -> Result<(), ApiError> {
    let plugin = s
        .work
        .machines
        .locked()
        .get(id)
        .map(|m| m.plugin.clone())
        .ok_or(WError::UnknownMachine)?;
    if plugin != "printer3d" {
        return Err(PluginError::NotSupported(
            "only a machine of the plugin printer3d has a key for the compatibility routes",
        )
        .into());
    }
    Ok(())
}

/// Whether the machine has a key for the routes of Moonraker and OctoPrint at the root of the address (the key itself is never shown again).
async fn compat_key_state(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    printer_for_key(&s, &id)?;
    Ok(Json(
        json!({ "machine": id, "set": s.compat_keys.has(&id), "write": s.compat_keys.can_write(&id) }),
    ))
}

/// Makes a key for the machine and shows it this once; a key it had stops working. The body is optional: `{"write": true}` makes a key that may also write through the
/// routes of Moonraker and OctoPrint (start, pause and cancel a print, upload a file), which still need the switch `compat_write`.
async fn compat_key_issue(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    printer_for_key(&s, &id)?;
    let write = if body.iter().all(u8::is_ascii_whitespace) {
        false
    } else {
        let asked: Value = serde_json::from_slice(&body).map_err(|_| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the body is a JSON object, or empty",
            )
        })?;
        if !asked.is_object() {
            return Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the body is a JSON object, or empty",
            ));
        }
        match asked.get("write") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => {
                return Err(ApiError::new(
                    StatusCode::BAD_REQUEST,
                    "bad_request",
                    "write is true or false",
                ))
            }
        }
    };
    // a key of a machine never expires and, made to write, starts, stops and feeds prints: it is not made with more than the caller has
    let needed: &[&str] = if write {
        &["machines:view", "jobs:prepare", "jobs:start", "jobs:cancel"]
    } else {
        &["machines:view"]
    };
    if who.expires.is_some() || !needed.iter().all(|scope| who.allows(scope)) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden_scope",
            format!(
                "a key of a machine needs a caller that does not expire and carries {}",
                needed.join(", ")
            ),
        ));
    }
    let key = s
        .compat_keys
        .issue(&id, write)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", ""))?;
    crate::api::note(
        &s,
        "compat_key_issue",
        &who,
        &[
            ("machine", &id),
            ("write", if write { "true" } else { "false" }),
        ],
    );
    Ok(Json(
        json!({ "machine": id, "key": key, "header": "X-Api-Key", "write": write }),
    ))
}

/// Takes the key of the machine away.
async fn compat_key_revoke(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    printer_for_key(&s, &id)?;
    let revoked = s
        .compat_keys
        .revoke(&id)
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", ""))?;
    crate::api::note(&s, "compat_key_revoke", &who, &[("machine", &id)]);
    Ok(Json(json!({ "machine": id, "revoked": revoked })))
}

// ---- the queue --------------------------------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct NewJob {
    machine: String,
    request: Value,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    app: Option<String>,
    /// The queue must not start this job by itself, also on a machine set to do so (a file chosen on a phone).
    #[serde(default)]
    hold: bool,
}

fn job_view(s: &AppState, job: &crate::work::WorkJob, full: bool) -> Value {
    let position = s.work.jobs.locked().position(job);
    let mut v = if full { job.full() } else { job.summary() };
    v["position"] = json!(position);
    v
}

async fn create_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<NewJob>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:prepare")?;
    // the application that asks: the one it says, else the one of its login
    let app = match b.app {
        Some(a) if crate::apps::allowed(&s.cfg, &a) => a,
        Some(_) => return Err(bad_app()),
        None => s.auth.locked().app_of(&token).unwrap_or_default(),
    };
    refuse_phone_generic(&s, &who, &token, &b.machine).await?;
    // a Bungard job asked by a phone waits, held and marked, for a person at Studio or at a panel
    let from_phone = phone_bungard(&s, &who, &token, &b.machine).await?;
    let state = s.clone();
    let b_machine = b.machine.clone();
    let (machine, name, request, by) = (b.machine, b.name, b.request, who.clone());
    let hold = b.hold || from_phone || heats_on_its_own(&s, &who, &token, &b_machine).await?;
    let created = {
        let app = app.clone();
        run(move || {
            state.work_create_marked(
                &by,
                &machine,
                name.as_deref(),
                &app,
                &request,
                hold,
                from_phone,
            )
        })
        .await?
    };
    crate::api::note(
        &s,
        "work_job_create",
        &who,
        &[("job", &created.id), ("machine", &created.machine)],
    );
    Ok((StatusCode::CREATED, Json(job_view(&s, &created, true))))
}

// ---- program files from a phone (src/phone_files.rs) ------------------------------------------------------------------------------------

/// Whether the request comes from a phone, as the server knows it (see [`Client::is_phone`]).
pub(crate) fn from_a_phone(s: &Shared, who: &Identity, token: &str) -> bool {
    Client::of(&s.auth.locked(), who, token).is_phone(s.cfg.auth_start_needs_station)
}

/// A login of a phone makes no job of a CNC or a laser machine through the generic route: its files go through `phone-file`, which keeps them held.
async fn refuse_phone_generic(
    s: &Shared,
    who: &Identity,
    token: &str,
    machine: &str,
) -> Result<(), ApiError> {
    if !from_a_phone(s, who, token) {
        return Ok(());
    }
    let (state, wanted) = (s.clone(), machine.to_string());
    let kind = run(move || Ok(state.work_find(&wanted).and_then(|p| Kind::of(p.kind())))).await?;
    if kind.is_some() {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "phone_start_refused",
            "a phone sends a CNC or laser program with POST /api/v1/work/machines/{id}/phone-file",
        ));
    }
    Ok(())
}

/// Whether a login of a phone is asking for a job of a Bungard machine.
async fn phone_bungard(
    s: &Shared,
    who: &Identity,
    token: &str,
    machine: &str,
) -> Result<bool, ApiError> {
    if !from_a_phone(s, who, token) {
        return Ok(false);
    }
    let (state, wanted) = (s.clone(), machine.to_string());
    run(move || {
        Ok(state
            .work_find(&wanted)
            .is_some_and(|p| p.kind() == "bungard"))
    })
    .await
}

/// Whether a job asked for `machine` must be held so that the queue does not heat a printer by itself: with `auth_start_needs_station` on, a job of a 3D printer
/// asked by a phone, or by a program token that does not name `jobs:start`, waits for someone who may start it.
async fn heats_on_its_own(
    s: &Shared,
    who: &Identity,
    token: &str,
    machine: &str,
) -> Result<bool, ApiError> {
    if !s.cfg.auth_start_needs_station
        || (!from_a_phone(s, who, token) && crate::phone_files::explicit_scope(who, "jobs:start"))
    {
        return Ok(false);
    }
    let (state, wanted) = (s.clone(), machine.to_string());
    run(move || {
        Ok(state
            .work_find(&wanted)
            .is_some_and(|p| p.kind() == "printer3d"))
    })
    .await
}

/// A job of a machine that moves (Bungard, CNC, laser; with `auth_start_needs_station` on, also a 3D printer, whose jobs heat it) is not authorized, started or resumed from a phone, nor, with `auth_start_needs_station` on, by a program
/// token whose own list does not name the scope; a job that came from a phone is authorized, started or resumed only by a person at Studio or at a panel (`START_APPS`, at a registered station when
/// `auth_start_needs_station` is on).
fn refuse_phone_release(
    s: &Shared,
    who: &Identity,
    token: &str,
    id: &str,
    scope: &str,
) -> Result<(), ApiError> {
    let (from_phone, plugin) = s
        .work
        .jobs
        .locked()
        .get(id)
        .map_or((false, String::new()), |j| (j.from_phone, j.plugin.clone()));
    let client = Client::of(&s.auth.locked(), who, token);
    let needs_station = s.cfg.auth_start_needs_station;
    let moves = plugin == "bungard"
        || Kind::of(&plugin).is_some()
        || (needs_station && plugin == "printer3d");
    // no phone sets a machine that moves going, whoever prepared the job
    if moves {
        if client.is_phone(needs_station) {
            return Err(crate::api::phone_run_refused());
        }
        if needs_station {
            crate::api::need_explicit_scope(who, scope)?;
        }
    }
    if !from_phone || client.may_release(needs_station) {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::FORBIDDEN,
        "phone_start_refused",
        "the job came from a phone: a person starts it at Studio or at a panel",
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PhoneFile {
    name: String,
    text: String,
}

/// Queues a program file chosen on a phone for a CNC or a laser machine: checked, held and marked as from a phone. Nothing is started and the body cannot ask for it.
async fn create_phone_file(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(machine): Path<String>,
    ApiJson(b): ApiJson<PhoneFile>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:prepare")?;
    let app = s.auth.locked().app_of(&token).unwrap_or_default();
    let (state, wanted) = (s.clone(), machine.clone());
    let plugin = run(move || {
        state
            .work_find(&wanted)
            .ok_or(Fail::Work(WError::UnknownMachine))
    })
    .await?;
    let off = || {
        ApiError::new(
            StatusCode::CONFLICT,
            "phone_file_off",
            "the machine takes no file from a phone now",
        )
    };
    let kind = Kind::of(plugin.kind()).ok_or_else(off)?;
    if !s.phone_file_open(plugin.as_ref(), &machine) {
        return Err(off());
    }
    let (state, by, from) = (s.clone(), who.clone(), app);
    let PhoneFile { name, text } = b;
    let target = machine.clone();
    let created = run(move || {
        let extras = plugin.phone_file_extras(&state, &target);
        if let Err(why) = crate::phone_files::check_with(kind, &name, &text, &extras) {
            return Ok(Err(why));
        }
        plugin.phone_file_check(&state, &target, &text)?;
        state
            .work_create_phone(&by, &target, &name, &from, &text)
            .map(Ok)
    })
    .await?
    .map_err(|why| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "phone_file_refused", why))?;
    crate::api::note(
        &s,
        "work_job_phone_file",
        &who,
        &[("job", &created.id), ("machine", &created.machine)],
    );
    Ok((StatusCode::CREATED, Json(job_view(&s, &created, true))))
}

#[derive(Deserialize)]
struct FarmJob {
    request: Value,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    app: Option<String>,
    /// The 3D printers to choose among, in the order to try them; none: all of them, in the order of the list.
    #[serde(default)]
    machines: Option<Vec<String>>,
    /// How many copies, each on a printer of its own (1 to 16, 1 by default).
    #[serde(default)]
    copies: Option<u32>,
}

/// The 3D printers that are free, in the order to try them: not running or held, not latched and with no job waiting for a person. The list narrows the choice and sets the order.
fn free_printers(s: &Shared, only: Option<&[String]>) -> Result<Vec<String>, Fail> {
    let plugin = s
        .plugins
        .get("printer3d")
        .ok_or(PluginError::NotSupported("this server has no 3D printers"))?;
    let waiting: HashSet<String> = s
        .work
        .jobs
        .locked()
        .list()
        .iter()
        .filter(|j| j.plugin == "printer3d" && j.state == crate::plugins::WorkState::Queued)
        .map(|j| j.machine.clone())
        .collect();
    let listed = plugin.machines(s);
    let order: Vec<String> = match only {
        Some(ids) => {
            for id in ids {
                if !listed.iter().any(|m| &m.id == id) {
                    return Err(PluginError::UnknownMachine.into());
                }
            }
            ids.to_vec()
        }
        None => listed.iter().map(|m| m.id.clone()).collect(),
    };
    Ok(order
        .into_iter()
        .filter(|id| {
            listed.iter().any(|m| &m.id == id && m.state == "idle") && !waiting.contains(id)
        })
        .collect())
}

/// Shares a print among the 3D printers that are free: each copy goes to the first free printer that accepts it (the limits of its model hold) and WAITS there in the queue
/// for a person to start it; nothing starts by itself. The answer says where each copy went and why a printer refused.
async fn create_farm_jobs(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<FarmJob>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:prepare")?;
    let app = match b.app {
        Some(a) if crate::apps::allowed(&s.cfg, &a) => a,
        Some(_) => return Err(bad_app()),
        None => s.auth.locked().app_of(&token).unwrap_or_default(),
    };
    let copies = b.copies.unwrap_or(1);
    if !(1..=16).contains(&copies) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_plugin_request",
            "copies is from 1 to 16",
        ));
    }
    let (state, by) = (s.clone(), who.clone());
    let (request, name, only) = (b.request, b.name, b.machines);
    // the farm places jobs on 3D printers only
    let held = s.cfg.auth_start_needs_station
        && (from_a_phone(&s, &who, &token)
            || !crate::phone_files::explicit_scope(&who, "jobs:start"));
    let (placed, tried, free_count) = run(move || {
        let mut free = free_printers(&state, only.as_deref())?.into_iter();
        let free_count = free.len();
        let (mut placed, mut tried): (Vec<Value>, Vec<Value>) = (Vec::new(), Vec::new());
        'copies: for _ in 0..copies {
            loop {
                let Some(machine) = free.next() else {
                    break 'copies;
                };
                match state.work_create_with(&by, &machine, name.as_deref(), &app, &request, held) {
                    Ok(job) => {
                        placed.push(job_view(&state, &job, true));
                        break;
                    }
                    Err(e) => tried
                        .push(json!({"machine": machine, "error": e.code(), "detail": e.detail()})),
                }
            }
        }
        Ok((placed, tried, free_count))
    })
    .await?;
    if placed.is_empty() {
        let why = if free_count == 0 {
            "no 3D printer is free: each one is busy, latched or has a job waiting for a person"
                .to_string()
        } else {
            format!("no free printer took the job: {}", Value::Array(tried))
        };
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "farm_no_free_printer",
            why,
        ));
    }
    for job in &placed {
        let (id, machine) = (
            job["id"].as_str().unwrap_or(""),
            job["machine"].as_str().unwrap_or(""),
        );
        crate::api::note(
            &s,
            "work_farm_job",
            &who,
            &[("job", id), ("machine", machine)],
        );
    }
    let unplaced = copies as usize - placed.len();
    Ok((
        StatusCode::CREATED,
        Json(json!({
            "jobs": placed,
            "unplaced": unplaced,
            "tried": tried,
            "confirm": "each job waits in the queue of its printer: a person starts it with POST /api/v1/work/jobs/{id}/start",
        })),
    ))
}

#[derive(Deserialize)]
struct JobFilter {
    machine: Option<String>,
    state: Option<String>,
    app: Option<String>,
    mine: Option<bool>,
    limit: Option<usize>,
    offset: Option<usize>,
}

async fn list_jobs(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(f): Query<JobFilter>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    run(move || {
        state.work_refresh_all();
        Ok(())
    })
    .await?;
    let limit = f.limit.unwrap_or(50).clamp(1, 500);
    let offset = f.offset.unwrap_or(0);
    let me = who.owner();
    let book = s.work.jobs.locked();
    let found: Vec<&crate::work::WorkJob> = book
        .list()
        .iter()
        .rev()
        .filter(|j| f.machine.as_deref().is_none_or(|m| j.machine == m))
        .filter(|j| f.state.as_deref().is_none_or(|st| j.state.name() == st))
        .filter(|j| f.app.as_deref().is_none_or(|a| j.app == a))
        .filter(|j| !f.mine.unwrap_or(false) || j.owner == me)
        .collect();
    let total = found.len();
    let items: Vec<Value> = found
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|j| {
            let mut v = j.summary();
            v["position"] = json!(book.position(j));
            v
        })
        .collect();
    Ok(Json(
        json!({ "total": total, "offset": offset, "limit": limit, "items": items }),
    ))
}

async fn get_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    let wanted = id.clone();
    let job = run(move || {
        state
            .work_refresh_one(&wanted)
            .ok_or(Fail::Work(WError::UnknownJob))
    })
    .await?;
    Ok(Json(job_view(&s, &job, true)))
}

/// The job of a gerber machine whose result the route reads: the job must exist and belong to a machine of the plugin `gerber`.
fn gerber_job(state: &std::sync::Arc<AppState>, id: &str) -> Result<crate::work::WorkJob, Fail> {
    let job = state
        .work_refresh_one(id)
        .ok_or(Fail::Work(WError::UnknownJob))?;
    if job.plugin != "gerber" {
        return Err(Fail::Plugin(PluginError::NotSupported(
            "only the jobs of a gerber machine have layers and findings",
        )));
    }
    Ok(job)
}

/// The layers of a job of a gerber machine (`load`, `drc` and `report` list them): the function, the units, the box and the counts of each file read.
async fn job_layers(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    let job = run(move || gerber_job(&state, &id)).await?;
    Ok(Json(json!({
        "job": job.id,
        "kind": job.view["kind"],
        "layers": job.view["layers"],
        "board": job.view["board"],
    })))
}

#[derive(Deserialize)]
struct FindingsFilter {
    severity: Option<String>,
    rule: Option<String>,
    layer: Option<String>,
    limit: Option<usize>,
    offset: Option<usize>,
}

/// The findings of a job of a gerber machine that checked the board (`drc` and `report`), a page at a time and filtered by `severity`, `rule` and `layer`. A `load` job has
/// no checks: `409 not_in_state`.
async fn job_findings(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(f): Query<FindingsFilter>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let state = s.clone();
    let job = run(move || gerber_job(&state, &id)).await?;
    if job.view.get("findings").is_none() {
        return Err(Fail::Plugin(PluginError::NotInState).into());
    }
    let mut page = crate::gerber::findings_page(
        &job.view["findings"],
        f.severity.as_deref(),
        f.rule.as_deref(),
        f.layer.as_deref(),
        f.offset.unwrap_or(0),
        f.limit.unwrap_or(200),
    );
    page["job"] = json!(job.id);
    page["verdict"] = job.view["verdict"].clone();
    page["findings_total"] = job.view["findings_total"].clone();
    page["truncated"] = job.view["truncated"].clone();
    Ok(Json(page))
}

/// The body of a start or an authorization: the hash of what the person was shown. A start may have no body at all.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct HashBody {
    toolpath_sha256: Option<String>,
}

/// The hash named by the body of a request, if it has a body; a body that does not read is refused, never ignored.
fn named_hash(body: &axum::body::Bytes) -> Result<Option<String>, ApiError> {
    if body.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    let parsed: HashBody = serde_json::from_slice(body).map_err(|e| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            format!("the body is {{\"toolpath_sha256\": \"...\"}}: {e}"),
        )
    })?;
    match parsed.toolpath_sha256 {
        Some(h) if h.len() != 64 || !h.bytes().all(|b| b.is_ascii_hexdigit()) => {
            Err(ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "toolpath_sha256 is 64 hexadecimal digits",
            ))
        }
        other => Ok(other.map(|h| h.to_ascii_lowercase())),
    }
}

async fn authorize_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:authorize")?;
    refuse_phone_release(&s, &who, &token, &id, "jobs:authorize")?;
    let hash = named_hash(&body)?.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the body is {\"toolpath_sha256\": \"...\"}: the hash of the job as it was shown",
        )
    })?;
    let state = s.clone();
    let (wanted, by, h) = (id.clone(), who.clone(), hash.clone());
    let job = run(move || state.work_authorize(&wanted, &by, &h)).await?;
    crate::api::note(
        &s,
        "work_job_authorize",
        &who,
        &[("job", &id), ("toolpath_sha256", &hash)],
    );
    Ok(Json(job_view(&s, &job, true)))
}

async fn start_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:start")?;
    refuse_phone_release(&s, &who, &token, &id, "jobs:start")?;
    let hash = named_hash(&body)?;
    let state = s.clone();
    let (wanted, by) = (id.clone(), who.clone());
    let job = run(move || state.work_start_checked(&wanted, &by, hash.as_deref())).await?;
    crate::api::note(&s, "work_job_start", &who, &[("job", &id)]);
    Ok(Json(job_view(&s, &job, true)))
}

async fn pause_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:start")?;
    let state = s.clone();
    let (wanted, by) = (id.clone(), who.clone());
    let job = run(move || state.work_pause(&wanted, &by)).await?;
    crate::api::note(&s, "work_job_pause", &who, &[("job", &id)]);
    Ok(Json(job_view(&s, &job, true)))
}

async fn resume_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:start")?;
    refuse_phone_release(&s, &who, &token, &id, "jobs:start")?;
    let state = s.clone();
    let (wanted, by) = (id.clone(), who.clone());
    let job = run(move || state.work_resume(&wanted, &by)).await?;
    crate::api::note(&s, "work_job_resume", &who, &[("job", &id)]);
    Ok(Json(job_view(&s, &job, true)))
}

async fn cancel_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:cancel")?;
    let state = s.clone();
    let (wanted, by) = (id.clone(), who.clone());
    let job = run(move || state.work_cancel(&wanted, &by)).await?;
    crate::api::note(&s, "work_job_cancel", &who, &[("job", &id)]);
    Ok(Json(job_view(&s, &job, true)))
}

async fn remove_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:cancel")?;
    s.work_remove(&id)?;
    crate::api::note(&s, "work_job_remove", &who, &[("job", &id)]);
    Ok(Json(json!({ "ok": true })))
}

// ---- the stream of events ---------------------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct StreamQuery {
    token: Option<String>,
    ticket: Option<String>,
    machine: Option<String>,
    project: Option<String>,
    job: Option<String>,
    app: Option<String>,
    /// Kinds separated by commas; `job` also matches `job.state`.
    kinds: Option<String>,
    last_event_id: Option<u64>,
}

/// How long the stream waits in silence before it asks whether the login is still good.
const RECHECK: Duration = Duration::from_secs(30);

/// How long is left before the login has to be asked about again: the time of the stream is counted from the last check, not from the last event, so that a server that is
/// never quiet is asked as often as a quiet one.
fn recheck_wait(since_check: Duration) -> Duration {
    RECHECK.saturating_sub(since_check)
}

struct Live {
    /// When the login was last asked about.
    checked: tokio::time::Instant,
    rx: broadcast::Receiver<FeedEvent>,
    backlog: VecDeque<FeedEvent>,
    /// The number of the last event sent: the ones at or below it are not sent twice.
    high: u64,
    hello: Option<String>,
    who: Identity,
    token: String,
    filter: Filter,
    state: Shared,
    _place: ClientGuard,
}

impl Live {
    /// Asks again whether the login is good and takes the identity as it is now (a role that was lowered, a token that was narrowed). False when it is not good any more.
    fn still_logged_in(&mut self) -> bool {
        self.checked = tokio::time::Instant::now();
        let current = self.state.auth.locked().identify(&self.token, now());
        match current {
            Some(who) => {
                self.who = who;
                true
            }
            None => false,
        }
    }

    fn allowed(&self, e: &FeedEvent) -> bool {
        self.filter.passes(e)
            && e.visible_to(&self.who)
            && e.scope().is_none_or(|scope| self.who.allows(scope))
    }
}

fn sse_event(e: &FeedEvent) -> Event {
    Event::default()
        .id(e.id.to_string())
        .event(e.kind.clone())
        .data(e.text())
}

async fn stream_events(
    State(s): State<Shared>,
    parts: Parts,
    Query(q): Query<StreamQuery>,
) -> Result<Response, ApiError> {
    let (who, token) = identify_open(
        &s,
        &parts,
        &TokenQuery {
            token: q.token.clone(),
            ticket: q.ticket.clone(),
        },
    )?;
    let place = s.feed.join().ok_or_else(|| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_clients",
            "as many clients listen as events_clients_max allows",
        )
    })?;
    let last = parts
        .headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .or(q.last_event_id);
    let filter = Filter {
        machine: q.machine,
        project: q.project,
        job: q.job,
        app: q.app,
        kinds: q
            .kinds
            .as_deref()
            .unwrap_or("")
            .split(',')
            .map(str::trim)
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .collect(),
    };
    // listen first, then ask for what was missed: nothing falls between the two, and the number of the last event sent keeps a repeat out
    let rx = s.feed.subscribe();
    let newest = s.feed.last_id();
    let mut live = Live {
        checked: tokio::time::Instant::now(),
        rx,
        backlog: VecDeque::new(),
        high: last.map_or(newest, |last| last.min(newest)),
        hello: None,
        who,
        token,
        filter,
        state: s.clone(),
        _place: place,
    };
    let mut gap = false;
    if let Some(last) = last {
        let kept = s.feed.since(last);
        // a number past the newest one is from before a restart, which began the numbers again
        gap = last > newest || (last < newest && kept.first().is_none_or(|e| e.id > last + 1));
        for e in kept {
            if live.allowed(&e) {
                live.backlog.push_back(e);
            }
        }
    }
    live.hello = Some(
        json!({
            "last_id": newest, "resumed": last.is_some(), "resync": gap,
            "clients": s.feed.clients(),
        })
        .to_string(),
    );
    let stream = futures_util::stream::unfold(live, |mut live| async move {
        loop {
            if let Some(text) = live.hello.take() {
                let event = Event::default().event("hello").data(text);
                return Some((Ok::<Event, Infallible>(event), live));
            }
            if recheck_wait(live.checked.elapsed()).is_zero() && !live.still_logged_in() {
                return None;
            }
            if let Some(e) = live.backlog.pop_front() {
                live.high = live.high.max(e.id);
                return Some((Ok(sse_event(&e)), live));
            }
            match tokio::time::timeout(recheck_wait(live.checked.elapsed()), live.rx.recv()).await {
                // the time to ask whether the login is still good has come (the next turn of the loop does it)
                Err(_) => {}
                Ok(Ok(e)) => {
                    if e.id > live.high && live.allowed(&e) {
                        live.high = e.id;
                        return Some((Ok(sse_event(&e)), live));
                    }
                }
                Ok(Err(RecvError::Lagged(missed))) => {
                    let event = Event::default()
                        .event("resync")
                        .data(json!({ "missed": missed }).to_string());
                    return Some((Ok(event), live));
                }
                Ok(Err(RecvError::Closed)) => return None,
            }
        }
    });
    let keep_alive = KeepAlive::new()
        .interval(Duration::from_secs(s.cfg.events_ping_s))
        .text("ping");
    Ok(Sse::new(stream).keep_alive(keep_alive).into_response())
}

// ---- the notifications ------------------------------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct NoteQuery {
    unread: Option<bool>,
    limit: Option<usize>,
}

async fn list_notifications(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(q): Query<NoteQuery>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let limit = q.limit.unwrap_or(50).clamp(1, 500);
    let list = s
        .work
        .notes
        .locked()
        .for_user(&who, q.unread.unwrap_or(false), limit);
    Ok(Json(json!({ "notifications": list })))
}

#[derive(Deserialize)]
struct ReadBody {
    #[serde(default)]
    ids: Vec<u64>,
    #[serde(default)]
    all: bool,
}

async fn read_notifications(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ReadBody>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    let marked = s.work.notes.locked().mark_read(&who, &b.ids, b.all);
    Ok(Json(json!({ "marked": marked })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_login_is_asked_about_by_the_clock_and_not_by_the_silence() {
        assert_eq!(recheck_wait(Duration::ZERO), RECHECK);
        assert_eq!(
            recheck_wait(Duration::from_secs(10)),
            Duration::from_secs(20)
        );
        assert!(recheck_wait(RECHECK).is_zero());
        assert!(recheck_wait(RECHECK + Duration::from_secs(5)).is_zero());
    }
}
