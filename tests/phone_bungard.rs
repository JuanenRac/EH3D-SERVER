// =============================================================================
// EH3D-SERVER - tests/phone_bungard.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! A login of a phone prepares a Bungard job but never sets the machine going, on either job route. Everything runs on the demo machine; nothing here has run on a real one.

mod common;

use axum::http::{Method, StatusCode};
use common::{add_user, admin, call, Server, PASSWORD};
use serde_json::{json, Value};

async fn login(s: &Server, app: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({"name": "oper1", "password": PASSWORD, "app": app})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn shop(name: &str) -> Server {
    let s = common::server(name);
    let boss = admin(&s).await;
    add_user(&s, &boss, "oper1", "operator").await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "m1", "name": "Bungard", "model": "ccd-mtc", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    s
}

fn drill() -> Value {
    json!({
        "kind": "drill", "drill_format": "mils", "name": "board",
        "tools": [{"number": 1, "feed_mm_min": 1000, "spindle_rpm": 24000}],
        "holes": [{"tool": 1, "x_mm": 10, "y_mm": 10}]
    })
}

async fn post(s: &Server, token: &str, path: &str, body: Option<Value>) -> (StatusCode, Value) {
    call(s, Method::POST, path, Some(token), body).await
}

#[tokio::test]
async fn a_phone_prepares_a_bungard_job_but_does_not_start_confirm_or_resume_it() {
    let s = shop("phone-bungard-direct").await;
    let studio = login(&s, "studio").await;
    for app in ["android", "ios", "watch"] {
        let phone = login(&s, app).await;
        let (status, job) = post(&s, &phone, "/api/v1/machines/m1/jobs", Some(drill())).await;
        assert_eq!(status, StatusCode::OK, "{job}");
        let id = job["id"].as_str().unwrap().to_string();
        for action in ["start", "confirm", "resume"] {
            let (status, body) =
                post(&s, &phone, &format!("/api/v1/jobs/{id}/{action}"), None).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{app} {action}: {body}");
            assert_eq!(
                body["error"], "phone_start_refused",
                "{app} {action}: {body}"
            );
        }
        let (_, now) = call(
            &s,
            Method::GET,
            &format!("/api/v1/jobs/{id}"),
            Some(&studio),
            None,
        )
        .await;
        assert_eq!(now["state"], job["state"], "{now}");
        // stopping stays open to the phone
        let (status, body) = post(&s, &phone, "/api/v1/machines/m1/stop", None).await;
        assert_ne!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (status, job) = post(&s, &studio, "/api/v1/machines/m1/jobs", Some(drill())).await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let id = job["id"].as_str().unwrap();
    let (status, body) = post(&s, &studio, &format!("/api/v1/jobs/{id}/start"), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_bungard_job_a_phone_puts_in_the_queue_is_held_and_no_phone_releases_it() {
    let s = shop("phone-bungard-queue").await;
    let phone = login(&s, "android").await;
    let (status, job) = post(
        &s,
        &phone,
        "/api/v1/work/jobs",
        Some(json!({"machine": "m1", "request": drill(), "name": "board"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    assert_eq!(job["held"], true, "{job}");
    assert_eq!(job["from_phone"], true, "{job}");
    let id = job["id"].as_str().unwrap();
    for action in ["start", "resume"] {
        let (status, body) = post(
            &s,
            &phone,
            &format!("/api/v1/work/jobs/{id}/{action}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{action}: {body}");
        assert_eq!(body["error"], "phone_start_refused", "{action}: {body}");
    }
}
