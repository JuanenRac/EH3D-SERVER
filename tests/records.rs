// =============================================================================
// EH3D-SERVER - tests/records.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The processes of the pick-and-place boards and the results of the material tests of a laser kept on the server, end to end through the real router and back from the
//! disk: who reads and who writes, two programs writing the same process, and the phases that have begun. They are records only and move nothing.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server, user, Server};
use eh3d_server::records::Records;
use serde_json::{json, Value};

const PROCESSES: &str = "/api/v1/pnp/processes";
const TESTS: &str = "/api/v1/laser/material-tests";

async fn ask(
    s: &Server,
    token: &str,
    method: Method,
    path: &str,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(s, method, path, Some(token), body).await
}

fn process(first: &str, second: &str) -> Value {
    json!({
        "name": "Board A",
        "job": "panel.pnp",
        "phases": [
            {"name": "Top", "tasks": ["load", "place top", "reflow"], "state": first, "loadout": ["F1", "F2"]},
            {"name": "Bottom", "tasks": ["place bottom by hand"], "state": second},
        ],
    })
}

fn result() -> Value {
    json!({
        "material": "Birch plywood", "thickness_mm": 3, "kind": "cut",
        "power_pct": 35, "speed_mm_min": 400, "passes": 2, "kerf_mm": 0.15,
    })
}

#[tokio::test]
async fn a_process_goes_to_the_server_and_comes_back() {
    let s = server("records-process");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let (status, made) = ask(
        &s,
        &operator,
        Method::POST,
        PROCESSES,
        Some(process("going", "pending")),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["revision"], 1);
    assert_eq!(made["by"], "oper1");
    let one = format!("{PROCESSES}/{}", made["id"].as_str().unwrap());

    let mut next = process("done", "going");
    // without the revision that was read, nothing is written
    let (status, body) = ask(&s, &operator, Method::PUT, &one, Some(next.clone())).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(body["error"], "record_conflict");
    next["revision"] = json!(1);
    let (status, kept) = ask(&s, &operator, Method::PUT, &one, Some(next.clone())).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["revision"], 2);
    // the second program that read revision 1 is told
    let (status, body) = ask(&s, &operator, Method::PUT, &one, Some(next)).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");

    // a phase that has begun keeps its load-out and never goes back
    let mut changed = process("done", "going");
    changed["revision"] = json!(2);
    changed["phases"][0]["loadout"] = json!(["F1"]);
    let mut back = process("done", "pending");
    back["revision"] = json!(2);
    for bad in [changed, back] {
        let (status, body) = ask(&s, &operator, Method::PUT, &one, Some(bad)).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");
        assert_eq!(body["error"], "record_conflict");
    }

    // what is on the disk is what was answered
    let again = Records::open(&s.dir).unwrap();
    let read = again.process(made["id"].as_str().unwrap()).unwrap();
    assert_eq!(read.revision, 2);
    assert_eq!(serde_json::to_value(&read).unwrap(), kept);

    let (status, list) = ask(&s, &operator, Method::GET, PROCESSES, None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["processes"].as_array().unwrap().len(), 1);
    let (status, body) = ask(&s, &operator, Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = ask(&s, &operator, Method::GET, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "unknown_record");
}

#[tokio::test]
async fn a_process_that_breaks_the_rules_is_refused() {
    let s = server("records-bad");
    let boss = admin(&s).await;
    let mut task = process("pending", "pending");
    task["phases"][0]["tasks"] = json!(["drill"]);
    let mut twice = process("pending", "pending");
    twice["phases"][1]["name"] = json!("top");
    let mut none = process("pending", "pending");
    none["phases"] = json!([]);
    for bad in [
        process("pending", "done"),
        process("going", "going"),
        task,
        twice,
        none,
    ] {
        let (status, body) = ask(&s, &boss, Method::POST, PROCESSES, Some(bad.clone())).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad} {body}");
        assert_eq!(body["error"], "bad_record", "{bad}");
    }
    let mut unknown = process("pending", "pending");
    unknown["start"] = json!(true);
    let (status, body) = ask(&s, &boss, Method::POST, PROCESSES, Some(unknown)).await;
    assert!(status.is_client_error(), "{body}");
    let (_, list) = ask(&s, &boss, Method::GET, PROCESSES, None).await;
    assert_eq!(list["processes"], json!([]));
}

#[tokio::test]
async fn material_tests_go_to_the_server_and_come_back() {
    let s = server("records-material");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let (status, made) = ask(&s, &operator, Method::POST, TESTS, Some(result())).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["material"], "Birch plywood");
    assert_eq!(made["kerf_mm"], 0.15);
    let mut other = result();
    other["material"] = json!("Acrylic");
    let (status, body) = ask(&s, &operator, Method::POST, TESTS, Some(other)).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    let (_, list) = ask(&s, &operator, Method::GET, TESTS, None).await;
    // the newest first
    assert_eq!(list["tests"][0]["material"], "Acrylic");
    assert_eq!(list["tests"][1], made);
    let wanted = format!("{TESTS}?material={}", common::enc("birch PLYWOOD"));
    let (_, list) = ask(&s, &operator, Method::GET, &wanted, None).await;
    assert_eq!(list["tests"], json!([made]));
    let again = Records::open(&s.dir).unwrap();
    assert_eq!(again.material_tests(None).len(), 2);

    for (name, value) in [
        ("power_pct", json!(101)),
        ("power_pct", json!(0)),
        ("speed_mm_min", json!(-1)),
        ("passes", json!(0)),
        ("kerf_mm", json!(9)),
        ("material", json!(" ")),
    ] {
        let mut bad = result();
        bad[name] = value;
        let (status, body) = ask(&s, &operator, Method::POST, TESTS, Some(bad)).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{name} {body}");
        assert_eq!(body["error"], "bad_record", "{name}");
    }

    let one = format!("{TESTS}/{}", made["id"].as_str().unwrap());
    let (status, body) = ask(&s, &operator, Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = ask(&s, &operator, Method::DELETE, &one, None).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn everybody_logged_in_reads_and_an_operator_writes() {
    let s = server("records-roles");
    let boss = admin(&s).await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    let read_only = scoped_token(&s, &boss, "operator", &["machines:view"]).await;
    for token in [&viewer, &read_only] {
        for path in [PROCESSES, TESTS] {
            let (status, body) = ask(&s, token, Method::GET, path, None).await;
            assert_eq!(status, StatusCode::OK, "{path} {body}");
        }
        let body = process("pending", "pending");
        let (status, body) = ask(&s, token, Method::POST, PROCESSES, Some(body)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
        let (status, body) = ask(&s, token, Method::POST, TESTS, Some(result())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    }
    let (status, body) = call(&s, Method::GET, PROCESSES, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
}
