// =============================================================================
// EH3D-SERVER - tests/safety_stops.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What has to stay true around a stop and a restart, through the real router and with the simulators only: a latch outlives the server, a stop of the server
//! leaves nothing that starts afterwards, and a file that cannot be read or written is said and not hidden.

mod common;

use axum::http::{Method, StatusCode};
use base64::Engine as _;
use common::{admin, call, Server};
use eh3d_server::api::router;
use eh3d_server::config::ServerConfig;
use eh3d_server::state::AppState;
use serde_json::{json, Value};

async fn make_machine(s: &Server, boss: &str, id: &str, plugin: &str, settings: Value) {
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": plugin, "settings": settings})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

/// A second server on the data of `s`, as after a restart, and the token of a new login of the administrator.
async fn restarted(s: &Server) -> (Server, String) {
    let state = AppState::open(ServerConfig {
        data_dir: s.dir.clone(),
        auth_start_needs_station: false,
        ..ServerConfig::default()
    })
    .unwrap();
    let again = Server {
        app: router(state.clone()),
        state,
        dir: s.dir.clone(),
    };
    let (status, body) = call(
        &again,
        Method::POST,
        "/api/v1/login",
        None,
        Some(json!({"name": "juan", "password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let token = body["token"].as_str().unwrap().to_string();
    (again, token)
}

async fn machine_detail(s: &Server, token: &str, id: &str) -> Value {
    let (status, body) = call(
        s,
        Method::GET,
        &format!("/api/v1/work/machines/{id}"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["detail"].clone()
}

async fn emergency_stop(s: &Server, token: &str, id: &str) {
    let (status, body) = call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{id}/emergency-stop"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Gives every `bed_x_mm` of a file a value the printer does not take.
fn spoil(value: &mut Value) {
    match value {
        Value::Object(map) => {
            for (key, value) in map.iter_mut() {
                if key == "bed_x_mm" {
                    *value = json!(5);
                } else {
                    spoil(value);
                }
            }
        }
        Value::Array(list) => list.iter_mut().for_each(spoil),
        _ => {}
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_emergency_stop_of_a_printer_whose_settings_cannot_be_read_is_answered_as_a_stop() {
    let s = common::server("safety-bad-settings");
    let boss = admin(&s).await;
    make_machine(&s, &boss, "p1", "printer3d", json!({"bed_x_mm": 200})).await;
    // a value the server would not have taken, as a file written by hand or by another version may hold
    let path = s.dir.join("work-machines.json");
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    spoil(&mut kept);
    std::fs::write(&path, serde_json::to_vec(&kept).unwrap()).unwrap();
    let (again, boss) = restarted(&s).await;
    let (status, body) = call(
        &again,
        Method::POST,
        "/api/v1/work/machines/p1/emergency-stop",
        Some(&boss),
        None,
    )
    .await;
    // not a refused request: the answer of a stop, which says that nothing was sent
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["stopped"], false, "{body}");
    assert!(body.to_string().contains("physical stop"), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_emergency_stop_latches_a_laser_that_has_no_job() {
    let s = common::server("safety-laser-latch");
    let boss = admin(&s).await;
    make_machine(
        &s,
        &boss,
        "l1",
        "laser",
        json!({"interlock_source": "simulator"}),
    )
    .await;
    emergency_stop(&s, &boss, "l1").await;
    let detail = machine_detail(&s, &boss, "l1").await;
    assert_eq!(detail["estop_latched"], true, "{detail}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_latch_of_an_emergency_stop_is_still_there_after_the_server_starts_again() {
    let s = common::server("safety-latches");
    let boss = admin(&s).await;
    make_machine(&s, &boss, "c1", "cnc", json!({})).await;
    make_machine(
        &s,
        &boss,
        "l1",
        "laser",
        json!({"interlock_source": "simulator"}),
    )
    .await;
    make_machine(&s, &boss, "p1", "printer3d", json!({})).await;
    for id in ["c1", "l1", "p1"] {
        emergency_stop(&s, &boss, id).await;
    }
    let (again, boss) = restarted(&s).await;
    let cnc = machine_detail(&again, &boss, "c1").await;
    assert_eq!(cnc["latched"], true, "{cnc}");
    let laser = machine_detail(&again, &boss, "l1").await;
    assert_eq!(laser["estop_latched"], true, "{laser}");
    let printer = machine_detail(&again, &boss, "p1").await;
    assert!(
        printer["latched"]
            .as_str()
            .is_some_and(|why| !why.is_empty())
            || printer["latched"] == true,
        "{printer}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn once_the_server_is_stopping_no_job_is_started() {
    let s = common::server("safety-closing");
    let boss = admin(&s).await;
    make_machine(&s, &boss, "d1", "demo", json!({"step_ms": 100})).await;
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "d1", "request": {"kind": "demo", "steps": 500}, "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    s.state.stop_all();
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("machine_busy")),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_of_the_server_stops_the_machines_of_the_plugins_that_are_working() {
    let s = common::server("safety-end-plugins");
    let boss = admin(&s).await;
    // a line of the CNC machine takes an hour and the move of the laser 100 s: both are still at it when the server stops
    make_machine(&s, &boss, "c1", "cnc", json!({"step_ms": 3600000})).await;
    make_machine(
        &s,
        &boss,
        "l1",
        "laser",
        json!({"interlock_source": "simulator"}),
    )
    .await;
    for (machine, text) in [
        ("c1", "G21 G90\nG1 X10 F600\nG1 X20\n"),
        ("l1", "M4 S100\nG1 X100 F60\nM5"),
    ] {
        let (status, job) = call(
            &s,
            Method::POST,
            "/api/v1/work/jobs",
            Some(&boss),
            Some(json!({"machine": machine, "request": {"kind": "gcode", "text": text}, "name": "run", "app": "studio"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        let id = job["id"].as_str().unwrap();
        let (status, started) = call(
            &s,
            Method::POST,
            &format!("/api/v1/work/jobs/{id}/start"),
            Some(&boss),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{started}");
    }
    s.state.stop_all();
    let cnc = machine_detail(&s, &boss, "c1").await;
    assert_eq!(cnc["latched"], true, "{cnc}");
    let laser = machine_detail(&s, &boss, "l1").await;
    assert_eq!(laser["estop_latched"], true, "{laser}");
}

#[tokio::test]
async fn a_retention_that_an_administrator_set_is_still_there_after_the_server_starts_again() {
    let s = common::server("safety-retention");
    let boss = admin(&s).await;
    let data = base64::engine::general_purpose::STANDARD.encode(b"keep me");
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/artifacts",
        Some(&boss),
        Some(json!({"name": "a", "format": "text/plain", "data_base64": data})),
    )
    .await;
    assert!(status.is_success(), "{made}");
    let id = made["artifact_id"].as_str().unwrap().to_string();
    let (status, body) = call(
        &s,
        Method::PUT,
        &format!("/api/v1/artifacts/{id}/retention"),
        Some(&boss),
        Some(json!({"retention": "pinned"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (again, boss) = restarted(&s).await;
    let (status, meta) = call(
        &again,
        Method::GET,
        &format!("/api/v1/artifacts/{id}/meta"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{meta}");
    assert_eq!(meta["retention"], "pinned", "{meta}");
}

#[tokio::test]
async fn a_damaged_inspection_profile_is_said_and_not_taken_for_the_standard_one() {
    let s = common::server("safety-profile");
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(
            json!({"id": "cam", "name": "Cam", "model": "ccd-mtc", "connection": {"kind": "demo"}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    std::fs::create_dir_all(s.dir.join("inspect")).unwrap();
    std::fs::write(s.dir.join("inspect").join("cam.json"), "{").unwrap();
    let (status, body) = call(
        &s,
        Method::GET,
        "/api/v1/machines/cam/head/inspect/profile",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{body}");
}
