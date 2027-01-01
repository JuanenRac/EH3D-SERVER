// =============================================================================
// EH3D-SERVER - tests/saved_over.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What a change is made over: the version of a machine that was read, the course of a real machine, and a queue that starts by itself after a print that did
//! not get to its end. Through the real router, with the simulator.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, call_as_the_file, send, server, server_with, user, Server};
use eh3d_server::config::ServerConfig;
use serde_json::{json, Value};

/// A machine file of the manual layout: serial, version, folder, pattern and the 27 values.
const MACHINE_FILE: &str = "1\n1\n.\n*.NCD\n1.0\n1.0\n0\n0\n550\n400\n1.6\n2.0\n5000\n600\n300\n1000\n600\n300\n200\n200\n1.0\n1.0\n1.0\n20\n5\n1.0\n1\n0\n0\n4\n1\n";

async fn save(s: &Server, boss: &str, tag: Option<&str>, name: &str) -> common::Reply {
    let body = json!({"id": "m1", "name": name, "connection": {"kind": "demo"}});
    let headers: Vec<(&str, &str)> = tag.map(|t| ("if-match", t)).into_iter().collect();
    send(
        s,
        Method::PUT,
        "/api/v1/machines/m1",
        Some(boss),
        &headers,
        Some(body.to_string().into_bytes()),
        Some("application/json"),
    )
    .await
}

#[tokio::test]
async fn a_machine_is_saved_only_over_the_version_that_was_read() {
    let s = server("saved-over");
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "m1", "name": "One", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let read = send(
        &s,
        Method::GET,
        "/api/v1/machines/m1",
        Some(&boss),
        &[],
        None,
        None,
    )
    .await;
    let tag = read.header("etag");
    assert!(!tag.is_empty(), "{}", read.json());

    let blind = save(&s, &boss, None, "Blind").await;
    assert_eq!(
        (blind.status, blind.error()),
        (
            StatusCode::PRECONDITION_REQUIRED,
            "precondition_required".to_string()
        )
    );
    let first = save(&s, &boss, Some(&tag), "Two").await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
    assert_ne!(first.header("etag"), tag);
    // somebody who read the version before writes nothing
    let late = save(&s, &boss, Some(&tag), "Late").await;
    assert_eq!(
        (late.status, late.error()),
        (
            StatusCode::PRECONDITION_FAILED,
            "precondition_failed".to_string()
        )
    );
    let (_, now) = call(&s, Method::GET, "/api/v1/machines/m1", Some(&boss), None).await;
    assert_eq!(now["name"], "Two");
    let next = save(&s, &boss, Some(&first.header("etag")), "Three").await;
    assert_eq!(next.status, StatusCode::OK, "{}", next.json());
}

#[tokio::test]
async fn the_tag_to_save_a_machine_is_a_switch_that_comes_on() {
    let s = server_with("saved-over-off", |c| c.machine_require_if_match = false);
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "m1", "name": "One", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let blind = save(&s, &boss, None, "Two").await;
    assert_eq!(blind.status, StatusCode::OK, "{}", blind.json());
    // a tag that is sent is still checked
    let stale = save(&s, &boss, Some("\"0000\""), "Three").await;
    assert_eq!(
        stale.status,
        StatusCode::PRECONDITION_FAILED,
        "{}",
        stale.json()
    );
    // it takes effect at once, and it comes on
    let (status, answer) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(json!({"key": "machine_require_if_match", "value": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let again = save(&s, &boss, None, "Four").await;
    assert_eq!(
        again.status,
        StatusCode::PRECONDITION_REQUIRED,
        "{}",
        again.json()
    );
    assert!(ServerConfig::default().machine_require_if_match);
}

#[tokio::test]
async fn a_real_machine_takes_a_drilling_job_only_with_its_course_known() {
    let s = server("course-unknown");
    let boss = admin(&s).await;
    let node = json!({"kind": "node", "address": "127.0.0.1:1", "token": "t"});
    for (id, connection, file) in [
        ("bare", node.clone(), ""),
        ("filed", node, MACHINE_FILE),
        ("sim", json!({"kind": "demo"}), ""),
    ] {
        let (status, body) = call(
            &s,
            Method::POST,
            "/api/v1/machines",
            Some(&boss),
            Some(json!({"id": id, "name": id, "connection": connection, "dcf": file, "cfg": "dry_run = warn\n"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let job = json!({"kind": "drill", "name": "board",
        "tools": [{"number": 1, "feed_mm_min": 1000, "spindle_rpm": 24000}],
        "holes": [{"tool": 1, "x_mm": 10, "y_mm": 10}]});
    for what in ["preview", "jobs"] {
        let path = format!("/api/v1/machines/bare/{what}");
        let (status, body) = call(&s, Method::POST, &path, Some(&boss), Some(job.clone())).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("course_unknown")),
            "{what}: {body}"
        );
    }
    for id in ["filed", "sim"] {
        let path = format!("/api/v1/machines/{id}/preview");
        let (status, body) = call(&s, Method::POST, &path, Some(&boss), Some(job.clone())).await;
        assert_eq!(status, StatusCode::OK, "{id}: {body}");
    }
}

/// Queues a short print on `p1` and gives the address of the job.
async fn queue_print(s: &Server, operator: &str) -> String {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(operator),
        Some(json!({"machine": "p1", "request": {"kind": "print", "text": "G28\nG1 X10 Y10 F600\n"}, "name": "part"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    format!("/api/v1/work/jobs/{}", job["id"].as_str().unwrap())
}

async fn shown(s: &Server, operator: &str, path: &str) -> Value {
    call(s, Method::GET, path, Some(operator), None).await.1
}

#[tokio::test]
async fn a_queue_that_starts_by_itself_waits_for_a_person_after_a_print_that_was_stopped() {
    let s = server("queue-after-stop");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    // one line of the program takes an hour: the print stays running until it is stopped
    let (status, body) = call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "printer3d",
            "settings": {"model": "bambu_a1", "sim_rate": 1, "step_ms": 3600000, "auto_start_queue": true}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let first = queue_print(&s, &operator).await;
    s.state.work_refresh_all();
    assert_eq!(shown(&s, &operator, &first).await["state"], "running");
    let second = queue_print(&s, &operator).await;
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{first}/cancel"),
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..3 {
        s.state.work_refresh_all();
    }
    let now: Value = shown(&s, &operator, &second).await;
    assert_eq!(
        (now["state"].clone(), now["held"].clone()),
        (json!("queued"), json!(true)),
        "{now}"
    );
    // and so does a print that is queued after the one that was stopped
    let third = queue_print(&s, &operator).await;
    for _ in 0..3 {
        s.state.work_refresh_all();
    }
    let late: Value = shown(&s, &operator, &third).await;
    assert_eq!(
        (late["state"].clone(), late["held"].clone()),
        (json!("queued"), json!(true)),
        "{late}"
    );
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{second}/start"),
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
