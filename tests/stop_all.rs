// =============================================================================
// EH3D-SERVER - tests/stop_all.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The stop of every machine at once (`POST /api/v1/stop-all`), through the real router: every kind that moves or heats is asked, each one says how it ended, one that
//! cannot be reached does not hold the others back, and nothing is told as stopped without something read back. Simulators only: the addresses that are not simulators
//! are ports of this computer where nothing listens.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, user, Server};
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

async fn start_job(s: &Server, token: &str, machine: &str, request: Value) -> String {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(token),
        Some(json!({"machine": machine, "request": request, "name": "run", "app": "studio"})),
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

async fn stop_all(s: &Server, token: &str) -> Value {
    let (status, report) = call(s, Method::POST, "/api/v1/stop-all", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    report
}

fn of<'a>(report: &'a Value, id: &str) -> &'a Value {
    report["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .unwrap_or_else(|| panic!("{id} is not in {report}"))
}

/// An address of this computer where nothing listens.
fn nobody() -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_that_moves_is_stopped_and_says_how_it_ended() {
    let s = common::server("stop-all-kinds");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "bg", "name": "Bungard", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    make_machine(&s, &boss, "d1", "demo", json!({"step_ms": 3600000})).await;
    make_machine(&s, &boss, "c1", "cnc", json!({})).await;
    make_machine(
        &s,
        &boss,
        "l1",
        "laser",
        json!({"interlock_source": "simulator", "sim_rate": 0}),
    )
    .await;
    make_machine(&s, &boss, "p1", "printer3d", json!({})).await;
    make_machine(&s, &boss, "n1", "pnp", json!({})).await;
    make_machine(&s, &boss, "g1", "gerber", json!({})).await;
    let job = start_job(&s, &operator, "d1", json!({"kind": "demo", "steps": 100})).await;

    // a viewer may stop, as for the stop of one machine; the request needs no body
    let report = stop_all(&s, &viewer).await;
    assert_eq!(report["hardware_emergency_stop"], false);
    for id in ["bg", "d1", "c1", "l1", "p1", "n1"] {
        let m = of(&report, id);
        assert!(
            m["outcome"] == "stopped" || m["outcome"] == "idle",
            "{id}: {m}"
        );
    }
    // a station that moves nothing is not a machine to stop
    assert!(report["machines"]
        .as_array()
        .unwrap()
        .iter()
        .all(|m| m["id"] != "g1"));
    assert_eq!(report["needs_attention"], false, "{report}");
    assert_eq!(of(&report, "bg")["outcome"], "idle");
    assert_eq!(of(&report, "bg")["asked"], "none");
    assert_eq!(of(&report, "d1")["job"], json!(job));
    assert_eq!(of(&report, "d1")["asked"], "stop_job");
    assert_eq!(of(&report, "d1")["evidence"], "simulator");
    for id in ["c1", "l1", "p1"] {
        assert_eq!(of(&report, id)["asked"], "emergency_stop", "{id}");
        assert_eq!(of(&report, id)["outcome"], "stopped", "{id}: {report}");
    }
    // a CNC machine and a printer are latched with or without a job; a laser is latched by an emergency stop unless latch_on_stop is off
    for id in ["c1", "p1"] {
        assert_eq!(of(&report, id)["latched"], true, "{id}");
    }
    let (_, after) = call(
        &s,
        Method::GET,
        &format!("/api/v1/work/jobs/{job}"),
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(after["state"], "cancelled");

    let (status, _) = call(&s, Method::POST, "/api/v1/stop-all", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_cannot_be_reached_is_said_so_and_the_others_are_stopped() {
    let s = common::server("stop-all-lost");
    let boss = admin(&s).await;
    make_machine(
        &s,
        &boss,
        "lost-printer",
        "printer3d",
        json!({"connection": {"kind": "moonraker", "url": format!("http://{}", nobody())}}),
    )
    .await;
    make_machine(
        &s,
        &boss,
        "lost-laser",
        "laser",
        json!({"grbl_link": "tcp", "grbl_address": nobody(), "grbl_timeout_ms": 200}),
    )
    .await;
    make_machine(&s, &boss, "c1", "cnc", json!({})).await;

    let report = stop_all(&s, &boss).await;
    for id in ["lost-printer", "lost-laser"] {
        let m = of(&report, id);
        assert_eq!(m["outcome"], "not_reached", "{report}");
        assert_eq!(m["evidence"], "none");
    }
    // the printer is latched all the same: nothing starts on it
    assert_eq!(of(&report, "lost-printer")["latched"], true);
    assert_eq!(of(&report, "c1")["outcome"], "stopped", "{report}");
    assert_eq!(report["needs_attention"], true);
    assert_eq!(report["counts"]["not_reached"], 2);
    assert_eq!(report["counts"]["stopped"], 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_server_only_watches_is_listed_as_refused() {
    let s = common::server_with("stop-all-watched", |c| c.printers_enabled = true);
    let boss = admin(&s).await;
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/printers",
        Some(&boss),
        Some(json!({"name": "Watched", "family": "moonraker", "link": "sim"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");

    let report = stop_all(&s, &boss).await;
    let m = report["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "watched_printer")
        .unwrap_or_else(|| panic!("{report}"));
    assert_eq!(
        (m["asked"].clone(), m["outcome"].clone()),
        (json!("none"), json!("refused"))
    );
    assert_eq!(report["needs_attention"], true);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_no_machine_the_answer_is_an_empty_list() {
    let s = common::server("stop-all-empty");
    let boss = admin(&s).await;
    let report = stop_all(&s, &boss).await;
    assert_eq!(report["machines"], json!([]));
    assert_eq!(report["needs_attention"], false);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_that_does_not_answer_in_time_is_told_with_what_was_asked_of_it() {
    let s = common::server("stop-all-slow");
    let boss = admin(&s).await;
    // a printer that takes the connection and never says a word
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    make_machine(
        &s,
        &boss,
        "slow",
        "printer3d",
        json!({"connection": {"kind": "moonraker", "url": format!("http://{}", silent.local_addr().unwrap())}}),
    )
    .await;
    let who = eh3d_server::auth::Identity {
        name: "juan".into(),
        role: eh3d_server::auth::Role::Admin,
        is_token: false,
        token_id: None,
        scopes: None,
        template: None,
        uid: None,
        expires: None,
    };
    let state = s.state.clone();
    let report = tokio::task::spawn_blocking(move || {
        eh3d_server::stop_all::stop_within(&state, &who, std::time::Duration::from_millis(300))
    })
    .await
    .unwrap();
    let m = of(&report, "slow");
    assert_eq!(
        (m["outcome"].as_str(), m["asked"].as_str()),
        (Some("no_answer"), Some("emergency_stop")),
        "{report}"
    );
    // latched before the printer is talked to
    assert_eq!(m["latched"], true, "{report}");
    drop(silent);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_report_names_no_address_and_the_audit_says_which_machines() {
    let s = common::server_with("stop-all-record", |c| c.audit_file = true);
    let boss = admin(&s).await;
    make_machine(
        &s,
        &boss,
        "lost",
        "laser",
        json!({"grbl_link": "tcp", "grbl_address": nobody(), "grbl_timeout_ms": 200}),
    )
    .await;
    make_machine(&s, &boss, "c1", "cnc", json!({})).await;
    let report = stop_all(&s, &boss).await;
    assert!(!report.to_string().contains("127.0.0.1"), "{report}");
    let audit = std::fs::read_to_string(s.dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("c1=stopped:latched"), "{audit}");
    assert!(audit.contains("lost=not_reached"), "{audit}");
}
