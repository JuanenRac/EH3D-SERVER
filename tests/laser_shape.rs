// =============================================================================
// EH3D-SERVER - tests/laser_shape.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The kerf, the hatch and the sub-layers of a vector job, end to end through the real router: the kerf and the hatch are off until `server.cfg` says so, what is asked
//! for and cannot be done is refused, and neither of them loosens the power limit or the bed of the machine. The machine is a simulator; nothing here was tried on a laser.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, server_with, user, Server};
use serde_json::{json, Value};

async fn laser(s: &Server, boss: &str) {
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({
            "id": "l1", "name": "l1", "plugin": "laser",
            "settings": {"sim_rate": 1, "interlock_source": "simulator"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn prepare(s: &Server, token: &str, request: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(token),
        Some(json!({"machine": "l1", "request": request, "name": "run", "app": "studio"})),
    )
    .await
}

async fn ready(name: &str, shape: bool) -> (Server, String) {
    let s = server_with(name, |c| c.laser_vector_shape = shape);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    laser(&s, &boss).await;
    (s, operator)
}

async fn shape_switch(s: &Server, token: &str) -> Value {
    let (status, body) = call(
        s,
        Method::GET,
        "/api/v1/work/machines/l1",
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["detail"]["vector_shape"].clone()
}

/// A square from `low` to `high` on the layer `a`, worked by one operation with the members of `extra`.
fn square(low: f64, high: f64, mode: &str, extra: Value) -> Value {
    let mut operation = json!({"layer": "a", "mode": mode, "power_pct": 10, "speed": 600});
    for (key, value) in extra.as_object().unwrap() {
        operation[key.as_str()] = value.clone();
    }
    json!({
        "kind": "vector",
        "paths": [{"layer": "a", "points": [[low, low], [high, low], [high, high], [low, high]], "closed": true}],
        "operations": [operation],
    })
}

fn cut_mm(job: &Value) -> f64 {
    job["view"]["cut_mm"].as_f64().unwrap()
}

#[tokio::test]
async fn a_kerf_and_a_hatch_are_refused_until_the_file_allows_them() {
    let (s, operator) = ready("laser-shape-off", false).await;
    assert_eq!(shape_switch(&s, &operator).await, json!(false));
    for (mode, extra) in [
        ("cut", json!({"kerf_mm": 0.2})),
        ("engrave", json!({"hatch_spacing_mm": 1})),
        ("engrave", json!({"overscan_mm": 1})),
    ] {
        let (status, body) = prepare(&s, &operator, square(10.0, 50.0, mode, extra.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra} {body}");
        assert_eq!(body["error"], "bad_operation", "{extra}");
    }
}

#[tokio::test]
async fn a_kerf_moves_the_cut_and_never_takes_it_off_the_bed() {
    let (s, operator) = ready("laser-shape-kerf", true).await;
    assert_eq!(shape_switch(&s, &operator).await, json!(true));
    let extra = json!({"kerf_mm": 1, "kerf_side": "inside"});
    let (status, job) = prepare(&s, &operator, square(10.0, 50.0, "cut", extra)).await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    assert_eq!(job["view"]["shape"]["kerfed_contours"], 1);
    // a square of 39 mm
    assert!((cut_mm(&job) - 156.0).abs() < 0.05, "{job}");
    let (status, job) = prepare(
        &s,
        &operator,
        square(10.0, 50.0, "cut", json!({"kerf_mm": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    // the four sides and, round the corners, a circle of 0.5 mm
    assert!((cut_mm(&job) - 163.14).abs() < 0.1, "{job}");
    // the drawing fits on the bed and its kerf does not
    let (status, body) = prepare(
        &s,
        &operator,
        square(0.1, 40.0, "cut", json!({"kerf_mm": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "outside_course");
}

#[tokio::test]
async fn a_hatch_fills_the_shape_within_the_limits_of_the_machine() {
    let (s, operator) = ready("laser-shape-hatch", true).await;
    for mode in ["m4", "m3"] {
        let mut request = square(10.0, 50.0, "engrave", json!({"hatch_spacing_mm": 5}));
        request["laser_mode"] = json!(mode);
        let (status, job) = prepare(&s, &operator, request).await;
        assert_eq!(status, StatusCode::CREATED, "{mode} {job}");
        assert_eq!(job["view"]["shape"]["hatch_lines"], 8, "{mode}");
    }
    // the run beside a line leaves the bed
    let extra = json!({"hatch_spacing_mm": 1, "overscan_mm": 2});
    let (status, body) = prepare(&s, &operator, square(1.0, 11.0, "engrave", extra)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "outside_course");
    // the power limit of the machine (40 %) holds for a filled shape as for any other
    let extra = json!({"hatch_spacing_mm": 1, "power_pct": 90});
    let (status, body) = prepare(&s, &operator, square(10.0, 50.0, "engrave", extra)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
}

#[tokio::test]
async fn sub_layers_are_more_operations_on_the_same_layer() {
    let (s, operator) = ready("laser-shape-sub", false).await;
    let mut request = square(10.0, 50.0, "engrave", json!({}));
    let cut = json!({"layer": "a", "mode": "cut", "power_pct": 20, "speed": 300});
    request["operations"].as_array_mut().unwrap().push(cut);
    let (status, job) = prepare(&s, &operator, request).await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    // both operations work the square of 160 mm
    assert!((cut_mm(&job) - 320.0).abs() < 1e-6, "{job}");
}
