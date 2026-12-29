// =============================================================================
// EH3D-SERVER - src/api_records.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The routes of the processes of the pick-and-place boards and of the results of the material tests of a laser (`src/records.rs`): everybody who is logged in reads, an
//! operator writes. Nothing here moves a machine or changes a limit of one.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{need, need_scope, note, ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::jobs::now;
use crate::records::{MaterialInput, ProcessInput, RecordError};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route(
            "/api/v1/pnp/processes",
            get(list_processes).post(add_process),
        )
        .route(
            "/api/v1/pnp/processes/:id",
            get(read_process).put(change_process).delete(remove_process),
        )
        .route(
            "/api/v1/laser/material-tests",
            get(list_tests).post(add_test),
        )
        .route("/api/v1/laser/material-tests/:id", delete(remove_test))
}

impl From<RecordError> for ApiError {
    fn from(e: RecordError) -> Self {
        let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        ApiError::new(status, e.code(), e.detail())
    }
}

fn reader(who: &Identity) -> Result<(), ApiError> {
    need(who, Role::Viewer)?;
    need_scope(who, "machines:view")?;
    Ok(())
}

fn writer(who: &Identity) -> Result<(), ApiError> {
    need(who, Role::Operator)?;
    need_scope(who, "jobs:prepare")?;
    Ok(())
}

async fn list_processes(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    reader(&who)?;
    Ok(Json(json!({ "processes": s.records.processes() })))
}

async fn read_process(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    reader(&who)?;
    Ok(Json(json!(s.records.process(&id)?)))
}

async fn add_process(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(input): ApiJson<ProcessInput>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    writer(&who)?;
    let made = s.records.add_process(input, &who.name, now())?;
    note(&s, "pnp_process_add", &who, &[("process", &made.id)]);
    Ok((StatusCode::CREATED, Json(json!(made))))
}

async fn change_process(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(input): ApiJson<ProcessInput>,
) -> ApiResult {
    writer(&who)?;
    let kept = s.records.change_process(&id, input, &who.name, now())?;
    note(&s, "pnp_process_change", &who, &[("process", &id)]);
    Ok(Json(json!(kept)))
}

async fn remove_process(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    writer(&who)?;
    s.records.remove_process(&id)?;
    note(&s, "pnp_process_remove", &who, &[("process", &id)]);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct TestsQuery {
    material: Option<String>,
}

async fn list_tests(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(q): Query<TestsQuery>,
) -> ApiResult {
    reader(&who)?;
    let wanted = q.material.as_deref().filter(|m| !m.trim().is_empty());
    Ok(Json(json!({ "tests": s.records.material_tests(wanted) })))
}

async fn add_test(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(input): ApiJson<MaterialInput>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    writer(&who)?;
    let made = s.records.add_material_test(input, &who.name, now())?;
    note(&s, "laser_material_test_add", &who, &[("test", &made.id)]);
    Ok((StatusCode::CREATED, Json(json!(made))))
}

async fn remove_test(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    writer(&who)?;
    s.records.remove_material_test(&id)?;
    note(&s, "laser_material_test_remove", &who, &[("test", &id)]);
    Ok(Json(json!({ "ok": true })))
}
