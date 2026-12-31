// =============================================================================
// EH3D-SERVER - tests/keepouts.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The keep-out boxes of a machine and a G-code job that goes on after a stop, through the real router with the simulator.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
use serde_json::{json, Value};

/// The way back from where the simulator begins (0, 0, 0) to the fourth line goes up to Z5 and across to X30 Y20: this box is on the way across.
const CLAMP: &str = "clamp 10 5 4 20 15 6";
const PROGRAM: &str = "G21 G90\nG0 X30 Y20\nG1 Z-1.5 F300\nX40\n";

async fn put(s: &Server, boss: &str, record: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/machines/m1",
        Some(boss),
        Some(record),
    )
    .await
}

/// Makes a job that goes on from the fourth line, starts it and gives it as it is once it asks the operator or ends.
async fn go_on(s: &Server, boss: &str) -> Value {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(boss),
        Some(json!({"kind": "gcode", "gcode": PROGRAM, "skip": 3})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let path = format!("/api/v1/jobs/{}", job["id"].as_str().unwrap());
    let (status, body) = call(s, Method::POST, &format!("{path}/start"), Some(boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..600 {
        let (_, job) = call(s, Method::GET, &path, Some(boss), None).await;
        if ["waiting_operator", "failed", "done"].contains(&job["state"].as_str().unwrap_or("")) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the job neither asked nor ended");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_does_not_go_on_through_a_keep_out_box_and_says_which_one() {
    let s = common::server("keepout-resume");
    let boss = admin(&s).await;
    let plain =
        json!({"id": "m1", "name": "mill", "connection": {"kind": "demo"}, "tool_head": "spindle"});
    let mut boxed = plain.clone();
    boxed["keepouts"] = json!([CLAMP]);
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(boxed),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["keepouts"], json!([CLAMP]));
    assert_eq!(made["keepout_margin_mm"], json!(1.0));

    let job = go_on(&s, &boss).await;
    assert_eq!(job["state"], "failed", "{job}");
    let why = job["message"].as_str().unwrap();
    assert!(
        why.contains("the job is not resumed") && why.contains("keep-out box clamp"),
        "{why}"
    );

    // a client that does not know about the boxes does not remove them
    let (status, kept) = put(&s, &boss, plain.clone()).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["keepouts"], json!([CLAMP]));

    // a box that does not read is refused and nothing changes
    let mut bad = plain.clone();
    bad["keepouts"] = json!(["clamp 1 2 3"]);
    let (status, body) = put(&s, &boss, bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "bad_keepout");

    // with the clamp taken away the job asks the operator as before
    let mut clear = plain;
    clear["keepouts"] = json!([]);
    let (status, body) = put(&s, &boss, clear).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = go_on(&s, &boss).await;
    assert_eq!(job["state"], "waiting_operator", "{job}");
    assert_eq!(job["pause"]["kind"], "resume", "{job}");
}
