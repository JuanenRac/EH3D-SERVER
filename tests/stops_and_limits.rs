// =============================================================================
// EH3D-SERVER - tests/stops_and_limits.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! That a stop is never refused for the way it was asked and that a slow or unknown machine holds nothing else back, through the real router with the simulators.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, send, Server};
use serde_json::{json, Value};

async fn make_machine(s: &Server, boss: &str, id: &str, plugin: &str) {
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": plugin, "settings": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_emergency_stop_with_a_body_that_is_not_json_stops_all_the_same() {
    let s = common::server("stop-bad-body");
    let boss = admin(&s).await;
    for (id, plugin) in [("c1", "cnc"), ("p1", "printer3d"), ("l1", "laser")] {
        make_machine(&s, &boss, id, plugin).await;
        let reply = send(
            &s,
            Method::POST,
            &format!("/api/v1/work/machines/{id}/emergency-stop"),
            Some(&boss),
            &[],
            Some(b"x".to_vec()),
            Some("application/json"),
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK, "{id}: {}", reply.json());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_the_queue_cannot_start_is_left_held_with_the_reason() {
    let s = common::server("queue-gives-up");
    let boss = admin(&s).await;
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "printer3d",
            "settings": {"model": "bambu_a1", "sim_rate": 0, "step_ms": 20, "auto_start_queue": true}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // the machine is kept while the job is made and the printer is latched by an emergency stop, so that the start the queue tries then fails
    let kept = s.state.node_updates.hold("p1").unwrap();
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "p1", "request": {"kind": "print", "text": "G28\nG1 X10 Y10 F600\n"}, "name": "part"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/p1/emergency-stop",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    drop(kept);
    let path = format!("/api/v1/work/jobs/{}", job["id"].as_str().unwrap());
    let mut now = Value::Null;
    for _ in 0..100 {
        s.state.work_refresh_all();
        now = call(&s, Method::GET, &path, Some(&boss), None).await.1;
        if now["held"] == json!(true) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    assert_eq!(
        (now["state"].clone(), now["held"].clone()),
        (json!("queued"), json!(true)),
        "{now}"
    );
    assert!(
        now["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("the queue could not start it")),
        "{now}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_that_cannot_be_saved_is_not_left_in_the_queue() {
    let s = common::server("job-not-saved");
    let boss = admin(&s).await;
    make_machine(&s, &boss, "c1", "cnc").await;
    // a folder where the temporary file of the job list goes: the list cannot be written
    std::fs::create_dir_all(s.dir.join("work-jobs.tmp")).unwrap();
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(
            json!({"machine": "c1", "request": {"kind": "gcode", "text": "G21\nG90\nG0 X1 Y1\n"}}),
        ),
    )
    .await;
    assert!(status.is_server_error(), "{status} {body}");
    let (_, list) = call(&s, Method::GET, "/api/v1/work/jobs", Some(&boss), None).await;
    assert_eq!(list["items"], json!([]), "{list}");
}
