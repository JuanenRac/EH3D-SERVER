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
