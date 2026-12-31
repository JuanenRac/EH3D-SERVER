// =============================================================================
// EH3D-SERVER - tests/update_restart.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! A restart the update helper left waiting, confirmed by a person who sees what it stops, through the real router.

mod common;

use std::path::Path;
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
use serde_json::{json, Value};

const PENDING: &str = r#"{"id":"17-server","components":["server"],"why":"old","at":17,"mark_jobs":1,"mark_age_s":90}"#;

async fn restart(s: &Server, token: &str, body: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        "/api/v1/updates/restart",
        Some(token),
        Some(body),
    )
    .await
}

/// A G-code job that goes on: it waits for the operator, which is a job a restart would stop.
async fn waiting_job(s: &Server, boss: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/machines",
        Some(boss),
        Some(json!({"id": "m1", "name": "mill", "connection": {"kind": "demo"}, "tool_head": "spindle"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(boss),
        Some(json!({"kind": "gcode", "gcode": "G0 X1\nG0 X2\nG0 X3\n", "skip": 1})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let path = format!("/api/v1/jobs/{id}");
    let (status, body) = call(s, Method::POST, &format!("{path}/start"), Some(boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..600 {
        let (_, job) = call(s, Method::GET, &path, Some(boss), None).await;
        if job["state"] == "waiting_operator" {
            return id;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the job never asked");
}

fn request(folder: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(folder.join("request.json")).ok()?;
    serde_json::from_str(&text).ok()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_confirms_the_restart_that_waits_and_is_shown_what_it_stops() {
    let folder = std::env::temp_dir().join(format!("eh3d-server-restart-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("restart-pending.json"), PENDING).unwrap();
    let meet = folder.clone();
    let s = common::server_with("update-restart", move |c| c.updates_dir = Some(meet));
    assert!(
        !folder.join("restart-pending.json").exists(),
        "a server that starts is the restart that waited"
    );
    let boss = admin(&s).await;
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    assert_eq!(view["restart"], Value::Null, "{view}");
    let confirmed = json!({"id": "17-server", "confirm": true});
    let (status, body) = restart(&s, &boss, confirmed.clone()).await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("no_restart_waiting"))
    );

    let job = waiting_job(&s, &boss).await;
    std::fs::write(folder.join("restart-pending.json"), PENDING).unwrap();
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    let waiting = &view["restart"];
    assert_eq!(
        (waiting["id"].clone(), waiting["why"].clone()),
        (json!("17-server"), json!("old")),
        "{view}"
    );
    assert_eq!(waiting["discards"]["jobs_known"], true);
    assert_eq!(waiting["discards"]["jobs"][0]["id"], job.as_str(), "{view}");
    assert_eq!(waiting["discards"]["logins_end"], true);

    // not confirmed, a job that was not shown, another restart: nothing is asked of the helper
    for (body, code) in [
        (
            json!({"id": "17-server", "jobs": [job]}),
            "confirm_required",
        ),
        (confirmed, "restart_changed"),
        (
            json!({"id": "16-server", "jobs": [job], "confirm": true}),
            "restart_changed",
        ),
    ] {
        let (status, answer) = restart(&s, &boss, body).await;
        assert_eq!(
            (status, answer["error"].clone()),
            (StatusCode::CONFLICT, json!(code))
        );
    }
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/tokens",
        Some(&boss),
        Some(json!({"name": "program", "role": "admin", "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let program = made["token"].as_str().unwrap();
    let all = json!({"id": "17-server", "jobs": [job], "confirm": true});
    let (status, answer) = restart(&s, program, all.clone()).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{answer}");
    assert_eq!(request(&folder), None);

    let (status, answer) = restart(&s, &boss, all).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        request(&folder),
        Some(json!({"action": "restart", "components": ["server"], "confirmed": "17-server"}))
    );
    let _ = std::fs::remove_dir_all(&folder);
}
