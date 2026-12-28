// =============================================================================
// EH3D-SERVER - tests/hand_motion.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Moving a CNC machine by hand and the test fire of a laser are off until `hand_motion_enabled` is switched on, and then keep their other safeguards: the password
//! typed again, the button held, the travel, the latch, a job that runs and the limits of a test fire. Simulators only.

mod common;

use axum::http::{Method, StatusCode};
use common::{
    add_user, admin, call, call_as_the_file, scoped_token, server, server_with, Server, PASSWORD,
};
use serde_json::{json, Value};

const POLICY: &str = "/api/v1/auth/policy";
const JOG: &str = "/api/v1/work/machines/c1/jog";
const FIRE: &str = "/api/v1/work/machines/l1/laser/test-fire";

async fn machines(s: &Server, boss: &str) {
    for (id, plugin, settings) in [
        (
            "c1",
            "cnc",
            json!({"travel_x_mm": 100, "travel_y_mm": 100, "travel_z_mm": 20, "step_ms": 0}),
        ),
        (
            "l1",
            "laser",
            json!({"interlock_source": "simulator", "sim_rate": 0}),
        ),
    ] {
        let (status, body) = call_as_the_file(
            s,
            Method::POST,
            "/api/v1/work/machines",
            Some(boss),
            Some(json!({"id": id, "name": id, "plugin": plugin, "settings": settings})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
}

/// A login of Studio of an operator.
async fn studio(s: &Server, boss: &str) -> String {
    add_user(s, boss, "oper1", "operator").await;
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({"name": "oper1", "password": PASSWORD, "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn post(s: &Server, token: &str, path: &str, body: Value) -> (StatusCode, String) {
    let (status, answer) = call(s, Method::POST, path, Some(token), Some(body)).await;
    (status, answer["error"].as_str().unwrap_or("").to_string())
}

fn jog(x: f64, hold: Option<&str>) -> Value {
    let mut body = json!({"axis": "x", "distance_mm": x, "feed": 100});
    if let Some(h) = hold {
        body["hold"] = json!(h);
    }
    body
}

fn fire(pct: f64, seconds: f64, hold: Option<&str>) -> Value {
    let mut body = json!({"power_pct": pct, "seconds": seconds});
    if let Some(h) = hold {
        body["hold"] = json!(h);
    }
    body
}

async fn arm(s: &Server, token: &str, machine: &str) -> String {
    let path = format!("/api/v1/work/machines/{machine}/hold");
    let (status, body) = call(
        s,
        Method::POST,
        &path,
        Some(token),
        Some(json!({"confirm": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["hold"].as_str().unwrap().to_string()
}

async fn switch(s: &Server, token: &str, on: bool, confirm: bool) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        POLICY,
        Some(token),
        Some(json!({"key": "hand_motion_enabled", "value": on, "confirm_weak": confirm, "account_password": "una-clave-larga"})),
    )
    .await
}

fn refused(status: StatusCode, code: &str) -> (StatusCode, String) {
    (status, code.to_string())
}

#[tokio::test]
async fn off_by_default_nobody_moves_or_fires_and_stopping_stays_open() {
    let s = server("hand-off");
    let boss = admin(&s).await;
    machines(&s, &boss).await;
    let studio = studio(&s, &boss).await;
    let program = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    let off = refused(StatusCode::CONFLICT, "hand_motion_off");
    for token in [&boss, &studio, &program] {
        assert_eq!(post(&s, token, JOG, jog(1.0, None)).await, off);
        assert_eq!(post(&s, token, FIRE, fire(1.0, 0.1, None)).await, off);
    }
    for machine in ["c1", "l1"] {
        let path = format!("/api/v1/work/machines/{machine}/hold");
        assert_eq!(
            post(&s, &studio, &path, json!({"confirm": true})).await,
            off
        );
    }
    let (status, body) = call(
        &s,
        Method::GET,
        "/api/v1/auth/motion-unlock",
        Some(&studio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], false);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/emergency-stop",
        Some(&studio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn only_an_administrator_in_person_switches_it_on_and_confirms_it() {
    let s = server("hand-switch");
    let boss = admin(&s).await;
    let operator = studio(&s, &boss).await;
    let (status, _) = switch(&s, &operator, true, true).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = switch(&s, &boss, true, false).await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("weak_confirm_required"))
    );
    let program = scoped_token(&s, &boss, "admin", &["admin:policy"]).await;
    let (status, body) = switch(&s, &program, true, true).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert!(!s.state.policy.get().hand_motion_enabled);
    let (status, body) = switch(&s, &boss, true, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = switch(&s, &program, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(!s.state.policy.get().hand_motion_enabled);
}

#[tokio::test]
async fn switched_on_it_keeps_the_password_the_button_the_travel_the_latch_and_the_limits() {
    let s = server_with("hand-on", |c| c.hand_motion_enabled = true);
    let boss = admin(&s).await;
    machines(&s, &boss).await;
    let studio = studio(&s, &boss).await;
    // no password typed again
    assert_eq!(
        post(&s, &studio, JOG, jog(1.0, None)).await,
        refused(StatusCode::FORBIDDEN, "motion_locked")
    );
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/motion-unlock",
        Some(&studio),
        Some(json!({"password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["enabled"], true);
    // no button held
    assert_eq!(
        post(&s, &studio, JOG, jog(1.0, None)).await,
        refused(StatusCode::FORBIDDEN, "hold_required")
    );
    let hold = arm(&s, &studio, "c1").await;
    assert_eq!(
        post(&s, &studio, JOG, jog(-1.0, Some(&hold))).await,
        refused(StatusCode::UNPROCESSABLE_ENTITY, "out_of_travel")
    );
    assert_eq!(
        post(&s, &studio, JOG, jog(1.0, Some(&hold))).await.0,
        StatusCode::OK
    );
    // the limits of power and of time of a test fire
    let hold = arm(&s, &studio, "l1").await;
    assert_eq!(
        post(&s, &studio, FIRE, fire(5.0, 0.1, Some(&hold))).await,
        refused(StatusCode::UNPROCESSABLE_ENTITY, "test_fire_refused")
    );
    let hold = arm(&s, &studio, "l1").await;
    assert_eq!(
        post(&s, &studio, FIRE, fire(1.0, 5.0, Some(&hold))).await.1,
        "bad_plugin_request"
    );
    // latched by an emergency stop
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/emergency-stop",
        Some(&studio),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hold = arm(&s, &studio, "c1").await;
    assert_eq!(
        post(&s, &studio, JOG, jog(1.0, Some(&hold))).await,
        refused(StatusCode::CONFLICT, "machine_alarm")
    );
}

#[tokio::test]
async fn switching_it_off_ends_the_button_that_is_held() {
    let s = server_with("hand-held", |c| {
        c.hand_motion_enabled = true;
        c.phone_deadman_ms = 2000;
    });
    let boss = admin(&s).await;
    machines(&s, &boss).await;
    let studio = studio(&s, &boss).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/motion-unlock",
        Some(&studio),
        Some(json!({"password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let hold = arm(&s, &studio, "c1").await;
    let beat = format!("/api/v1/work/machines/c1/hold/{hold}/beat");
    assert_eq!(post(&s, &studio, &beat, json!({})).await.0, StatusCode::OK);
    let (status, body) = switch(&s, &boss, false, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let off = refused(StatusCode::CONFLICT, "hand_motion_off");
    assert_eq!(post(&s, &studio, &beat, json!({})).await, off);
    assert_eq!(post(&s, &studio, JOG, jog(1.0, Some(&hold))).await, off);
}
