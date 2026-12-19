// =============================================================================
// EH3D-SERVER - tests/laser_adjust.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The adjustment of a laser job that runs (`POST /work/machines/{id}/laser/adjust`) and the tabs and the perforation of a vector job, end to end through the real router:
//! both are off until `server.cfg` says so, the server decides how far a person may go (never over the limits of the machine, and by default only lowering the power and only
//! raising the speed), and what it refuses leaves the job as it was. The machines are simulators and nothing here was tried on a laser.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, server_with, user, Server};
use serde_json::{json, Value};

async fn laser(s: &Server, boss: &str, id: &str) {
    // real time: a job of 100 seconds is still running while the test looks at it; the inputs are the settings of the simulator
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({
            "id": id, "name": id, "plugin": "laser",
            "settings": {"sim_rate": 1, "interlock_source": "simulator"},
        })),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn prepare(s: &Server, token: &str, machine: &str, request: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(token),
        Some(json!({"machine": machine, "request": request, "name": "run", "app": "studio"})),
    )
    .await
}

/// Prepares and starts a job of 100 seconds and gives its id.
async fn running(s: &Server, token: &str, machine: &str) -> String {
    let (status, job) = prepare(
        s,
        token,
        machine,
        json!({"kind": "gcode", "text": "M4 S100\nG1 X100 F60\nM5"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let (status, started) = call(
        s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    id
}

async fn adjust(s: &Server, token: &str, machine: &str, body: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{machine}/laser/adjust"),
        Some(token),
        Some(body),
    )
    .await
}

async fn detail(s: &Server, token: &str, machine: &str) -> Value {
    let (status, body) = call(
        s,
        Method::GET,
        &format!("/api/v1/work/machines/{machine}"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["detail"].clone()
}

#[tokio::test]
async fn the_adjustment_is_off_until_the_file_says_so() {
    let s = common::server("laser-adjust-off");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    laser(&s, &boss, "l1").await;
    running(&s, &operator, "l1").await;
    let (status, body) = adjust(&s, &operator, "l1", json!({"power_pct": 80})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "laser_adjust_off");
    let live = detail(&s, &operator, "l1").await["live_adjust"].clone();
    assert_eq!(live["enabled"], false);
    assert_eq!(detail(&s, &operator, "l1").await["vector_bridges"], false);
}

#[tokio::test]
async fn the_server_decides_how_far_a_job_that_runs_may_be_adjusted() {
    let s = server_with("laser-adjust-on", |c| c.laser_live_adjust = true);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let watcher = user(&s, &boss, "watch1", "viewer").await;
    laser(&s, &boss, "l1").await;
    // nothing runs: nothing to adjust
    let (status, body) = adjust(&s, &operator, "l1", json!({"power_pct": 80})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "not_in_state");
    let id = running(&s, &operator, "l1").await;
    // a viewer cannot
    let (status, body) = adjust(&s, &watcher, "l1", json!({"power_pct": 80})).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    // by default the power is only lowered and the speed only raised
    let (status, body) = adjust(&s, &operator, "l1", json!({"power_pct": 80})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["job"], id.as_str());
    assert_eq!(body["power_pct"], 80.0);
    assert_eq!(body["speed_pct"], 100.0);
    assert_eq!(body["was"]["power_pct"], 100.0);
    assert_eq!(body["applied_to"], "simulator");
    assert_eq!(body["bounds"]["power_pct"]["max"], 100.0);
    assert_eq!(body["bounds"]["speed_pct"]["min"], 100.0);
    for bad in [
        json!({"power_pct": 101}),
        json!({"speed_pct": 99}),
        json!({"speed_pct": 201}),
    ] {
        let (status, body) = adjust(&s, &operator, "l1", bad.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad} {body}");
        assert_eq!(body["error"], "laser_adjust_limit", "{bad}");
    }
    for bad in [
        json!({"power_pct": 80.5}),
        json!({"power_pct": 5}),
        json!({"colour": 1}),
        json!({}),
    ] {
        let (status, body) = adjust(&s, &operator, "l1", bad.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad} {body}");
        assert_eq!(body["error"], "bad_plugin_request", "{bad}");
    }
    let (status, body) = adjust(&s, &operator, "l1", json!({"speed_pct": 150})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["power_pct"].clone(), body["speed_pct"].clone()),
        (json!(80.0), json!(150.0))
    );
    // the machine says what it is set to
    let live = detail(&s, &operator, "l1").await["live_adjust"].clone();
    assert_eq!(live["enabled"], true);
    assert_eq!(live["job"], id.as_str());
    assert_eq!(live["now"]["power_pct"], 80.0);
    assert_eq!(live["now"]["speed_pct"], 150.0);
    // the emergency stop latches the machine, and a latched machine is not adjusted
    let (status, _) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/cancel"),
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = adjust(&s, &operator, "l1", json!({"power_pct": 50})).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "laser_estop_latched");
}

#[tokio::test]
async fn what_the_file_raises_is_still_held_to_the_limits_of_the_machine() {
    let s = server_with("laser-adjust-wide", |c| {
        c.laser_live_adjust = true;
        c.laser_live_adjust_power_max_pct = 150;
        c.laser_live_adjust_speed_min_pct = 50;
    });
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    laser(&s, &boss, "l1").await;
    running(&s, &operator, "l1").await;
    // the job asks S100 of a limit of S400: up to 150 percent and down to 50 percent
    let (status, body) = adjust(
        &s,
        &operator,
        "l1",
        json!({"power_pct": 150, "speed_pct": 50}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for bad in [json!({"power_pct": 151}), json!({"speed_pct": 49})] {
        let (status, body) = adjust(&s, &operator, "l1", bad.clone()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad} {body}");
        assert_eq!(body["error"], "laser_adjust_limit", "{bad}");
    }
    // a job that already asks the limit of the machine (40 percent: S400) cannot be raised at all
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/emergency-stop",
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, freed) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/release",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{freed}");
    let (status, job) = prepare(
        &s,
        &operator,
        "l1",
        json!({"kind": "gcode", "text": "M4 S400\nG1 X100 F6000\nM5"}),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap();
    let (status, started) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{started}");
    let (status, body) = adjust(&s, &operator, "l1", json!({"power_pct": 101})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "laser_adjust_limit");
    let (status, body) = adjust(&s, &operator, "l1", json!({"speed_pct": 101})).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "laser_adjust_limit");
}

fn tabbed(extra: Value) -> Value {
    let mut operation = json!({"layer": "cut", "mode": "cut", "power_pct": 10, "speed": 600});
    for (key, value) in extra.as_object().unwrap() {
        operation[key.as_str()] = value.clone();
    }
    json!({
        "kind": "vector",
        "paths": [{"layer": "cut", "points": [[10, 10], [50, 10], [50, 50], [10, 50]], "closed": true}],
        "operations": [operation],
    })
}

#[tokio::test]
async fn tabs_and_a_perforation_are_refused_until_the_file_allows_them() {
    let off = common::server("laser-bridges-off");
    let boss = admin(&off).await;
    let operator = user(&off, &boss, "oper1", "operator").await;
    laser(&off, &boss, "l1").await;
    for extra in [
        json!({"tabs": 2}),
        json!({"perf_cut_mm": 2, "perf_gap_mm": 2}),
    ] {
        let (status, body) = prepare(&off, &operator, "l1", tabbed(extra.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{extra} {body}");
        assert_eq!(body["error"], "bad_operation", "{extra}");
    }

    let on = server_with("laser-bridges-on", |c| c.laser_vector_bridges = true);
    let boss = admin(&on).await;
    let operator = user(&on, &boss, "oper1", "operator").await;
    laser(&on, &boss, "l1").await;
    assert_eq!(detail(&on, &operator, "l1").await["vector_bridges"], true);
    let (status, job) = prepare(
        &on,
        &operator,
        "l1",
        tabbed(json!({"tabs": 2, "tab_width_mm": 4})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    assert_eq!(job["view"]["bridges"]["pieces"], 2);
    assert_eq!(job["view"]["bridges"]["paths"], 1);
    // 160 mm of ring less two tabs of 4 mm
    assert_eq!(job["view"]["cut_mm"], 152.0);
    let (status, job) = prepare(
        &on,
        &operator,
        "l1",
        tabbed(json!({"perf_cut_mm": 4, "perf_gap_mm": 6})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    assert_eq!(job["view"]["bridges"]["pieces"], 16);
    assert_eq!(job["view"]["cut_mm"], 64.0);
    // what cannot be done is refused, never left out
    for bad in [
        json!({"tabs": 2, "perf_cut_mm": 2, "perf_gap_mm": 2}),
        json!({"tabs": 40, "tab_width_mm": 20}),
        json!({"perf_cut_mm": 2}),
    ] {
        let (status, body) = prepare(&on, &operator, "l1", tabbed(bad.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad} {body}");
        assert_eq!(body["error"], "bad_operation", "{bad}");
    }
}
