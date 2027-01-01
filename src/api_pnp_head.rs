// =============================================================================
// EH3D-SERVER - src/api_pnp_head.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The paste dispenser, the generic actuators, the check and the parked nozzles of a head node, under `/api/v1/pnp/nodes/:id`.
//!
//! Whatever switches something on (an actuator above 0, a pulse or a priming, the check, which opens the valves) needs all of this: the switch
//! `pnp_head_outputs_enabled` of `server.cfg` (off by default), a person and never a token of a program, the role `operator` and the scope `jobs:start`, from Studio
//! the password typed again (`POST /api/v1/auth/motion-unlock`), a head node that is ready when asked now, and no job running on the machine the node belongs to. A
//! phone is refused unless the switch `pnp_head_phone_outputs` is on (off by default), and then its login needs a password typed lately (the password counts for `motion_unlock_s` seconds from the moment it was typed; switching an output on does not make that time longer). Switching off and stopping are open to any valid login or token, with the switch on or off: they only make the machine safer.
//!
//! The confirmation of the parked nozzles is the word of a person who looked at the head, needed after every start of the node: the role `operator` and the scope
//! `jobs:start`, never a token of a program, a phone included, the password typed again from every application, and no job running on the machine of the node. It switches
//! nothing on, so it does not depend on `pnp_head_outputs_enabled` or `pnp_head_phone_outputs`; the node itself refuses it after a physical stop.
//!
//! The acknowledgement of a fault or of the safe state (`/api/ack` of the node) asks for the same as the parked nozzles. The node keeps a physical stop latched
//! until this is sent and refuses it while the cause is still there.

use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::node_update::Updating;
use crate::pnp_head;
use crate::pnp_nodes::{self, NodeError, NodeRecord};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/pnp/nodes/:id/outputs", get(outputs))
        .route("/api/v1/pnp/nodes/:id/actuator", post(actuator))
        .route("/api/v1/pnp/nodes/:id/dispenser", post(dispenser))
        .route("/api/v1/pnp/nodes/:id/selftest", post(selftest))
        .route("/api/v1/pnp/nodes/:id/parked", post(parked))
        .route("/api/v1/pnp/nodes/:id/ack", post(ack))
}

fn off() -> ApiError {
    ApiError::new(
        StatusCode::NOT_IMPLEMENTED,
        "pnp_head_outputs_off",
        "the dispenser, the actuators and the check of a head are off on this server (pnp_head_outputs_enabled)",
    )
}

/// The head node with this id, while the nodes are on.
fn head_node(s: &Shared, id: &str) -> Result<NodeRecord, ApiError> {
    if !s.pnp_nodes.limits.enabled {
        return Err(NodeError::Off.into());
    }
    let node = s.pnp_nodes.target(id).ok_or(NodeError::Unknown)?;
    if node.kind != "head" {
        return Err(NodeError::Bad("only a head node has a dispenser and actuators".into()).into());
    }
    if !node.enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pnp_node_disabled",
            "the node is switched off; switch it on to ask it",
        ));
    }
    Ok(node)
}

/// Everything an order that switches something on has to pass, in the order in which it is said. The node is asked its status now: what it said a while ago does not
/// open an output.
async fn may_switch_on(
    s: &Shared,
    who: &Identity,
    token: &str,
    id: &str,
) -> Result<NodeRecord, ApiError> {
    crate::api::need(who, Role::Operator)?;
    crate::api::need_scope(who, "jobs:start")?;
    if !s.cfg.pnp_head_outputs_enabled {
        return Err(off());
    }
    if who.is_token {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a person switches the outputs of a head on, never a token of a program",
        ));
    }
    let phone = crate::api_work::from_a_phone(s, who, token);
    if phone && !s.policy.get().pnp_head_phone_outputs {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "phone_start_refused",
            "a phone switches no output of a head on unless the server allows it (pnp_head_phone_outputs); switching off and stopping stay open",
        ));
    }
    let node = head_node(s, id)?;
    if phone {
        crate::api_work::need_typed_unlock(s, token)?;
    } else {
        crate::api_work::need_motion(s, token)?;
    }
    if !node.machine.is_empty() && crate::stop_all::active_job(s, &node.machine).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pnp_node_busy",
            "a job runs on the machine of this node: nothing else is switched on",
        ));
    }
    if let Some((before, after)) = crate::pnp_nodes::poll_node(s, id).await {
        if before != after {
            crate::pnp_nodes::publish_change(s, id, after);
        }
    }
    let not_ready = s
        .pnp_nodes
        .view(id, std::time::Instant::now())
        .filter(|v| v["ready"] != true);
    if let Some(view) = not_ready {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pnp_node_not_ready",
            format!(
                "the node is {}: nothing is switched on",
                view["health"].as_str().unwrap_or("not ready")
            ),
        ));
    }
    Ok(node)
}

/// Takes the machine of the node while something is being switched on: no job starts on it until the order ends. The job is looked at again with the machine taken,
/// because the node was asked its status in between.
fn reserve<'a>(s: &'a Shared, node: &NodeRecord) -> Result<Option<Updating<'a>>, ApiError> {
    if node.machine.is_empty() {
        return Ok(None);
    }
    let busy = || {
        ApiError::new(
            StatusCode::CONFLICT,
            "pnp_node_busy",
            "the machine of this node is in use: nothing else is switched on",
        )
    };
    let held = s.node_updates.hold(&node.machine).map_err(|_| busy())?;
    if crate::stop_all::active_job(s, &node.machine).is_some() {
        return Err(busy());
    }
    Ok(Some(held))
}

/// What an order of switching off asks for: any valid login or token, and a registered head node. It goes also to a node that is switched off here, and with the nodes off:
/// what was left switched on has to be switched off from the server too.
fn may_switch_off(s: &Shared, id: &str) -> Result<NodeRecord, ApiError> {
    let node = s.pnp_nodes.target(id).ok_or(NodeError::Unknown)?;
    if node.kind != "head" {
        return Err(NodeError::Bad("only a head node has a dispenser and actuators".into()).into());
    }
    Ok(node)
}

fn unreachable() -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        "pnp_node_unreachable",
        "the node did not answer: look at the machine",
    )
}

fn refused(why: &str) -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "pnp_node_refused",
        format!("the node refused: {why}"),
    )
}

/// One request to the node with its token: the body of a `200` as JSON. A refusal is said with the word the node gave.
async fn ask(
    node: &NodeRecord,
    method: &str,
    path: &str,
    wait: Duration,
) -> Result<Value, ApiError> {
    let (status, body) = pnp_nodes::request(node, method, path, wait)
        .await
        .ok_or_else(unreachable)?;
    let v: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    match status {
        200 => Ok(v),
        401 | 403 => Err(refused("token_rejected")),
        404 => Err(refused("not_supported_by_its_firmware")),
        _ => {
            let why: String = ["why", "error"]
                .iter()
                .find_map(|k| v[*k].as_str())
                .unwrap_or("unknown")
                .chars()
                .filter(|c| c.is_ascii_lowercase() || *c == '_')
                .take(40)
                .collect();
            Err(refused(&why))
        }
    }
}

fn bad_answer() -> ApiError {
    refused("bad_answer")
}

fn wait_of(s: &Shared) -> Duration {
    Duration::from_secs(s.pnp_nodes.limits.timeout_s)
}

/// Writes down in the audit what was ordered and how it ended.
fn audit(s: &Shared, who: &Identity, event: &str, id: &str, what: &str, e: Option<&ApiError>) {
    let code = e.map_or("ok", ApiError::code);
    crate::api::note(
        s,
        event,
        who,
        &[("node", id), ("what", what), ("code", code)],
    );
}

/// The actuators and the dispenser of a head, read now.
async fn outputs(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    if !s.cfg.pnp_head_outputs_enabled {
        return Err(off());
    }
    let node = head_node(&s, &id)?;
    let mut actuators = Vec::new();
    for n in 1..=pnp_head::ACTUATORS {
        let v = ask(&node, "GET", &format!("/api/actuator?id={n}"), wait_of(&s)).await?;
        actuators.push(pnp_head::parse_actuator(&v).ok_or_else(bad_answer)?);
    }
    let v = ask(&node, "GET", "/api/dispenser", wait_of(&s)).await?;
    let dispenser = pnp_head::parse_dispenser(&v).ok_or_else(bad_answer)?;
    Ok(axum::Json(json!({
        "actuators": actuators, "dispenser": dispenser, "evidence": "simulator", "simulator_only": true,
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ActuatorOrder {
    actuator: u8,
    percent: u8,
}

async fn actuator(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<ActuatorOrder>,
) -> ApiResult {
    if !(1..=pnp_head::ACTUATORS).contains(&b.actuator) || b.percent > 100 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            "actuator is 1 to 4 and percent 0 to 100",
        ));
    }
    let what = format!("actuator {} {}", b.actuator, b.percent);
    let order = async {
        let node = if b.percent == 0 {
            may_switch_off(&s, &id)?
        } else {
            may_switch_on(&s, &who, &token, &id).await?
        };
        let _held = if b.percent == 0 {
            None
        } else {
            reserve(&s, &node)?
        };
        let path = format!("/api/actuator?id={}&percent={}", b.actuator, b.percent);
        let v = ask(&node, "POST", &path, wait_of(&s)).await?;
        pnp_head::parse_actuator(&v["actuator"]).ok_or_else(bad_answer)
    }
    .await;
    audit(
        &s,
        &who,
        "pnp_head_actuator",
        &id,
        &what,
        order.as_ref().err(),
    );
    Ok(axum::Json(json!({ "ok": true, "actuator": order? })))
}

#[derive(Deserialize, Clone, Copy)]
#[serde(rename_all = "lowercase")]
enum Dispense {
    Pulse,
    Prime,
    Stop,
}

impl Dispense {
    fn word(self) -> &'static str {
        match self {
            Dispense::Pulse => "pulse",
            Dispense::Prime => "prime",
            Dispense::Stop => "stop",
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DispenserOrder {
    action: Dispense,
}

async fn dispenser(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<DispenserOrder>,
) -> ApiResult {
    let action = b.action.word();
    let order = async {
        let node = if matches!(b.action, Dispense::Stop) {
            may_switch_off(&s, &id)?
        } else {
            may_switch_on(&s, &who, &token, &id).await?
        };
        let _held = if matches!(b.action, Dispense::Stop) {
            None
        } else {
            reserve(&s, &node)?
        };
        let v = ask(
            &node,
            "POST",
            &format!("/api/dispenser/{action}"),
            wait_of(&s),
        )
        .await?;
        pnp_head::parse_dispenser(&v["dispenser"]).ok_or_else(bad_answer)
    }
    .await;
    audit(
        &s,
        &who,
        "pnp_head_dispenser",
        &id,
        action,
        order.as_ref().err(),
    );
    Ok(axum::Json(json!({ "ok": true, "dispenser": order? })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ParkedOrder {
    confirm: bool,
}

/// What the word of a person about a head (the parked nozzles, an acknowledgement) has to pass before the node is asked: a person, the password of the login typed
/// again, no job on the machine.
fn may_vouch_for_head(
    s: &Shared,
    who: &Identity,
    token: &str,
    id: &str,
) -> Result<NodeRecord, ApiError> {
    crate::api::need(who, Role::Operator)?;
    crate::api::need_scope(who, "jobs:start")?;
    if who.is_token {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a person speaks for a head (parked nozzles, acknowledgement), never a token of a program",
        ));
    }
    let node = head_node(s, id)?;
    crate::api_work::need_typed_unlock(s, token)?;
    if !node.machine.is_empty() && crate::stop_all::active_job(s, &node.machine).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "pnp_node_busy",
            "a job runs on the machine of this node: stop it first",
        ));
    }
    Ok(node)
}

/// A person says that every nozzle is at the top and every rotation at zero. The server cannot check it, and never says it by itself.
async fn parked(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<ParkedOrder>,
) -> ApiResult {
    if !b.confirm {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            "confirm is true when a person has looked at the head",
        ));
    }
    let order = async {
        let node = may_vouch_for_head(&s, &who, &token, &id)?;
        let v = ask(&node, "POST", "/api/parked", wait_of(&s)).await?;
        if v["ok"] != true {
            return Err(bad_answer());
        }
        Ok(())
    }
    .await;
    audit(
        &s,
        &who,
        "pnp_head_parked",
        &id,
        "parked",
        order.as_ref().err(),
    );
    order?;
    Ok(axum::Json(
        json!({ "ok": true, "parked": true, "evidence": "simulator", "simulator_only": true }),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AckOrder {
    confirm: bool,
    /// The nozzle whose fault is cleared; without it the safe state of the head.
    nozzle: Option<u8>,
}

/// A person acknowledges a fault of a nozzle, or (without a nozzle) the safe state of the head, a latched physical stop included. The node decides whether the cause
/// is gone; the server never sends it by itself. It does not change how anything is stopped.
async fn ack(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<AckOrder>,
) -> ApiResult {
    if !b.confirm || b.nozzle.is_some_and(|n| !(1..=16).contains(&n)) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            "confirm is true when a person has looked at the head, and a nozzle is 1 to 16",
        ));
    }
    let (path, what) = match b.nozzle {
        Some(n) => (format!("/api/ack?n={n}"), format!("ack nozzle {n}")),
        None => ("/api/ack".to_string(), "ack safe state".to_string()),
    };
    let order = async {
        let node = may_vouch_for_head(&s, &who, &token, &id)?;
        let v = ask(&node, "POST", &path, wait_of(&s)).await?;
        if v["ok"] != true {
            return Err(bad_answer());
        }
        Ok(())
    }
    .await;
    audit(&s, &who, "pnp_head_ack", &id, &what, order.as_ref().err());
    order?;
    Ok(axum::Json(
        json!({ "ok": true, "acknowledged": true, "evidence": "simulator", "simulator_only": true }),
    ))
}

/// The check of the head on itself, on the order of a person: it opens each valve, so it is never run by the server on its own.
async fn selftest(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    let order = async {
        let node = may_switch_on(&s, &who, &token, &id).await?;
        let _held = reserve(&s, &node)?;
        let v = ask(&node, "POST", "/api/selftest", pnp_head::SELFTEST_WAIT)
            .await
            // a check that could not be run leaves no earlier one standing
            .inspect_err(|_| s.pnp_nodes.forget_selftest(&id))?;
        pnp_head::parse_selftest(&v).ok_or_else(bad_answer)
    }
    .await;
    audit(
        &s,
        &who,
        "pnp_head_selftest",
        &id,
        "selftest",
        order.as_ref().err(),
    );
    let result = order?;
    s.pnp_nodes.note_selftest(&id, result.clone());
    Ok(axum::Json(
        json!({ "selftest": result, "evidence": "simulator", "simulator_only": true }),
    ))
}
