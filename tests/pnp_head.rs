// =============================================================================
// EH3D-SERVER - tests/pnp_head.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The dispenser, the actuators and the check of a head node through the real router, against a head in memory on `127.0.0.1` that answers the words of the contract
//! of the node and keeps every order it takes. No test opens a real network, and nothing here has run on a real head, pump or valve.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{add_user, admin, call, scoped_token, server_with, Server, PASSWORD};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const TOKEN: &str = "head-token";

/// The head in memory: how it is and what it was ordered.
#[derive(Default)]
struct Head {
    /// The node does not answer at all (the connection is closed).
    mute: bool,
    /// The node is in its safe state.
    safe: bool,
    /// The check on itself is cut short.
    check_cut: bool,
    /// A firmware that does not know the check.
    old_firmware: bool,
    /// The check runs to its end and finds a fault.
    check_fails: bool,
    /// Every order with the token that is not a read of the status: `METHOD path`.
    orders: Vec<String>,
    /// The nozzles were not confirmed since the start of the node.
    unparked: bool,
    /// A physical stop holds the node.
    latched: bool,
    /// The check on itself takes this long to answer.
    slow_check_ms: u64,
}

type Node = Arc<Mutex<Head>>;

fn status_of(h: &Head) -> Value {
    json!({
        "node": "head-sim", "version": "0.0.1", "nozzle_count": 1, "safe": h.safe,
        "safe_reason": if h.safe { "server_lost" } else { "none" }, "safe_code": if h.safe { "HEAD-L01" } else { "none" },
        "pump": false, "parked": !h.unparked, "xy_clear": true, "xy_moving": false, "z_safe_mm": 10.0, "calibrated": false, "uptime_s": 7,
        "selfcheck": "ok", "selfcheck_codes": "",
        "nozzles": [{"n": 1, "phase": "idle", "fault": "none", "alarm": "none", "part": false, "vacuum_ok": false, "raised": true, "kpa": null}],
    })
}

fn number_of(path: &str, key: &str) -> Option<u64> {
    let (_, query) = path.split_once('?')?;
    query
        .split('&')
        .find_map(|p| p.strip_prefix(key)?.strip_prefix('='))?
        .parse()
        .ok()
}

fn answer(h: &mut Head, method: &str, path: &str, authorised: bool) -> (u16, Value) {
    if path == "/api/status" {
        return (200, status_of(h));
    }
    if !authorised {
        return (401, json!({"error": "unauthorized"}));
    }
    if path.starts_with("/api/nozzle") {
        return (200, json!({"ok": true}));
    }
    h.orders.push(format!("{method} {path}"));
    if path.starts_with("/api/actuator") {
        let one = json!({
            "id": number_of(path, "id").unwrap_or(0), "configured": true, "pin": 5, "mode": "pwm",
            "percent": number_of(path, "percent").unwrap_or(0), "level": 0, "timed_out": false,
        });
        return if method == "GET" {
            (200, one)
        } else {
            (200, json!({"ok": true, "why": "ok", "actuator": one}))
        };
    }
    if path.starts_with("/api/dispenser") {
        let phase = match path {
            "/api/dispenser/pulse" => "pulsing",
            "/api/dispenser/prime" => "priming",
            _ => "idle",
        };
        let one = json!({"configured": true, "phase": phase, "busy": phase != "idle", "pulses": 3});
        return if method == "GET" {
            (200, one)
        } else {
            (200, json!({"ok": true, "why": "ok", "dispenser": one}))
        };
    }
    match path {
        "/api/parked" if h.old_firmware => (404, json!({"error": "not_found"})),
        "/api/parked" if h.latched => (409, json!({"ok": false, "why": "safe_state"})),
        "/api/parked" => {
            h.unparked = false;
            (200, json!({"ok": true, "why": "cleared"}))
        }
        "/api/stop" => (200, json!({"ok": true})),
        "/api/ack" if h.latched => (409, json!({"ok": false, "why": "stop_pressed"})),
        "/api/ack" => {
            h.safe = false;
            (200, json!({"ok": true, "why": "cleared"}))
        }
        "/api/ack?n=1" => (200, json!({"ok": true, "why": "cleared"})),
        "/api/selftest" if h.old_firmware => (404, json!({"error": "not_found"})),
        "/api/selftest" if h.check_cut => (
            409,
            json!({"ok": false, "why": "stopped", "ran": true, "checks": []}),
        ),
        "/api/selftest" if h.check_fails => (
            200,
            json!({"ok": false, "why": "failed", "ran": true, "checks": []}),
        ),
        "/api/selftest" => (
            200,
            json!({
                "ok": true, "why": "ok", "ran": true, "lights_ok": true, "lights_code": "none",
                "checks": [{"n": 1, "ok": true, "code": "none", "result": "ok"}],
            }),
        ),
        _ => (404, json!({"error": "not_found"})),
    }
}

/// Starts the head on a port the system gives; the address to register is returned.
async fn start_head(node: Node) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let node = node.clone();
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buf.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&buf).to_string();
                let mut words = text.split_whitespace();
                let method = words.next().unwrap_or("").to_string();
                let path = words.next().unwrap_or("").to_string();
                let authorised = text
                    .lines()
                    .filter_map(|l| l.strip_prefix("Authorization: Bearer "))
                    .any(|t| t.trim() == TOKEN);
                if path == "/api/selftest" {
                    let wait = node.lock().unwrap().slow_check_ms;
                    tokio::time::sleep(Duration::from_millis(wait)).await;
                }
                let (code, body) = {
                    let mut h = node.lock().unwrap();
                    if h.mute {
                        return;
                    }
                    answer(&mut h, &method, &path, authorised)
                };
                let body = body.to_string();
                let reply = format!(
                    "HTTP/1.0 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    address
}

fn nodes_on(name: &str, outputs: bool) -> Server {
    server_with(name, |c| {
        c.pnp_nodes_enabled = true;
        c.pnp_node_silence_s = 20;
        c.pnp_node_timeout_s = 2;
        c.pnp_head_outputs_enabled = outputs;
    })
}

/// A login of Studio of an operator, without the password typed again.
async fn studio(s: &Server, boss: &str) -> String {
    add_user(s, boss, "oper1", "operator").await;
    login(s, "oper1", "studio").await
}

async fn login(s: &Server, name: &str, app: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({"name": name, "password": PASSWORD, "app": app})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn unlock(s: &Server, token: &str) {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/motion-unlock",
        Some(token),
        Some(json!({"password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn register(s: &Server, boss: &str, kind: &str, address: &str, machine: &str) -> String {
    let (status, v) = call(
        s,
        Method::POST,
        "/api/v1/pnp/nodes",
        Some(boss),
        Some(json!({"kind": kind, "name": kind, "address": address, "token": TOKEN, "machine": machine, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    v["id"].as_str().unwrap().to_string()
}

async fn post(s: &Server, token: &str, id: &str, what: &str, body: Option<Value>) -> (u16, Value) {
    let path = format!("/api/v1/pnp/nodes/{id}/{what}");
    let (status, v) = call(s, Method::POST, &path, Some(token), body).await;
    (status.as_u16(), v)
}

/// The orders that switch something on, as the three routes take them.
fn on_orders() -> [(&'static str, Option<Value>); 4] {
    [
        ("actuator", Some(json!({"actuator": 1, "percent": 40}))),
        ("dispenser", Some(json!({"action": "pulse"}))),
        ("dispenser", Some(json!({"action": "prime"}))),
        ("selftest", None),
    ]
}

/// The orders that only switch something off.
fn off_orders() -> [(&'static str, Option<Value>); 2] {
    [
        ("actuator", Some(json!({"actuator": 1, "percent": 0}))),
        ("dispenser", Some(json!({"action": "stop"}))),
    ]
}

async fn refused_all(s: &Server, token: &str, id: &str, status: u16, code: &str) {
    for (what, body) in on_orders() {
        let (got, v) = post(s, token, id, what, body).await;
        assert_eq!(
            (got, v["error"].as_str()),
            (status, Some(code)),
            "{what}: {v}"
        );
    }
}

fn orders(node: &Node) -> Vec<String> {
    node.lock().unwrap().orders.clone()
}

async fn stop_all(s: &Server, token: &str, id: &str) -> Value {
    let (status, report) = call(s, Method::POST, "/api/v1/stop-all", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{report}");
    report["machines"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["id"] == id)
        .cloned()
        .unwrap_or_else(|| panic!("{id} is not in the report: {report}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn off_by_default_nothing_is_switched_on_and_switching_off_stays_open() {
    let s = nodes_on("pnph-off", false);
    assert!(!eh3d_server::config::ServerConfig::default().pnp_head_outputs_enabled);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    refused_all(&s, &person, &id, 501, "pnp_head_outputs_off").await;
    let path = format!("/api/v1/pnp/nodes/{id}/outputs");
    let (status, v) = call(&s, Method::GET, &path, Some(&person), None).await;
    assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{v}");
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    // the stop of every machine says what it said before: there is no stop order for a node
    let m = stop_all(&s, &person, &id).await;
    assert_eq!(m["outcome"], "refused", "{m}");
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    for (what, body) in off_orders() {
        let (status, v) = post(&s, &person, &id, what, body).await;
        assert_eq!(status, 200, "{what}: {v}");
    }
    assert_eq!(
        orders(&head),
        [
            "POST /api/actuator?id=1&percent=0",
            "POST /api/dispenser/stop"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_at_studio_with_the_password_switches_outputs_on_and_nobody_else() {
    let s = nodes_on("pnph-on", true);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let person = studio(&s, &boss).await;
    // a viewer, a token of a program and a phone switch nothing on
    add_user(&s, &boss, "view1", "viewer").await;
    let viewer = login(&s, "view1", "studio").await;
    refused_all(&s, &viewer, &id, 403, "forbidden").await;
    let program = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    refused_all(&s, &program, &id, 403, "forbidden").await;
    let phone = login(&s, "oper1", "android").await;
    refused_all(&s, &phone, &id, 403, "phone_start_refused").await;
    // Studio without the password typed again
    refused_all(&s, &person, &id, 403, "motion_locked").await;
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    // but each of them may switch off
    for token in [&program, &phone, &person] {
        for (what, body) in off_orders() {
            let (status, v) = post(&s, token, &id, what, body).await;
            assert_eq!(status, 200, "{what}: {v}");
        }
    }
    head.lock().unwrap().orders.clear();
    unlock(&s, &person).await;
    let (status, v) = post(
        &s,
        &person,
        &id,
        "actuator",
        Some(json!({"actuator": 1, "percent": 40})),
    )
    .await;
    assert_eq!(
        (status, v["actuator"]["percent"].as_u64()),
        (200, Some(40)),
        "{v}"
    );
    let (status, v) = post(
        &s,
        &person,
        &id,
        "dispenser",
        Some(json!({"action": "pulse"})),
    )
    .await;
    assert_eq!(
        (status, v["dispenser"]["phase"].as_str()),
        (200, Some("pulsing")),
        "{v}"
    );
    // nothing has checked the head by itself
    let node_path = format!("/api/v1/pnp/nodes/{id}");
    let (_, v) = call(&s, Method::GET, &node_path, Some(&person), None).await;
    assert_eq!(v["last_selftest"], Value::Null, "{v}");
    assert!(!orders(&head).iter().any(|o| o.contains("selftest")));
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(
        (status, v["selftest"]["ok"].as_bool()),
        (200, Some(true)),
        "{v}"
    );
    assert_eq!(v["evidence"], "simulator");
    let (_, v) = call(&s, Method::GET, &node_path, Some(&person), None).await;
    assert_eq!(v["last_selftest"]["checks"][0]["n"], 1, "{v}");
    assert!(v["last_selftest"]["at_unix"].as_u64().is_some(), "{v}");
    assert_eq!(
        orders(&head),
        [
            "POST /api/actuator?id=1&percent=40",
            "POST /api/dispenser/pulse",
            "POST /api/selftest"
        ]
    );
    let path = format!("/api/v1/pnp/nodes/{id}/outputs");
    let (status, v) = call(&s, Method::GET, &path, Some(&person), None).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["actuators"].as_array().unwrap().len(), 4, "{v}");
    assert_eq!(v["dispenser"]["configured"], true, "{v}");
    for bad in [
        json!({"actuator": 0, "percent": 1}),
        json!({"actuator": 5, "percent": 1}),
        json!({"actuator": 1, "percent": 101}),
    ] {
        let (status, v) = post(&s, &person, &id, "actuator", Some(bad)).await;
        assert_eq!(status, 422, "{v}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_refuses_is_silent_or_is_not_a_head_switches_nothing() {
    let s = nodes_on("pnph-refused", true);
    let boss = admin(&s).await;
    let head = Node::default();
    let at = start_head(head.clone()).await;
    let id = register(&s, &boss, "head", &at, "").await;
    // two nodes cannot share an address: the feeder has its own
    let feeder_at = start_head(Node::default()).await;
    let feeder = register(&s, &boss, "feeder", &feeder_at, "").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    refused_all(&s, &person, &feeder, 422, "bad_pnp_node").await;
    head.lock().unwrap().check_cut = true;
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (409, Some("pnp_node_refused")),
        "{v}"
    );
    assert!(v["detail"].as_str().unwrap().contains("stopped"), "{v}");
    head.lock().unwrap().old_firmware = true;
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(status, 409, "{v}");
    assert!(
        v["detail"]
            .as_str()
            .unwrap()
            .contains("not_supported_by_its_firmware"),
        "{v}"
    );
    head.lock().unwrap().safe = true;
    head.lock().unwrap().orders.clear();
    refused_all(&s, &person, &id, 409, "pnp_node_not_ready").await;
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    head.lock().unwrap().mute = true;
    refused_all(&s, &person, &id, 409, "pnp_node_not_ready").await;
    for (what, body) in off_orders() {
        let (status, v) = post(&s, &person, &id, what, body).await;
        assert_eq!(
            (status, v["error"].as_str()),
            (502, Some("pnp_node_unreachable")),
            "{v}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_output_left_on_is_switched_off_on_a_node_that_is_switched_off_in_the_server() {
    let s = nodes_on("pnph-off-disabled", true);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let path = format!("/api/v1/pnp/nodes/{id}");
    let (status, v) = call(
        &s,
        Method::PUT,
        &path,
        Some(&boss),
        Some(json!({"enabled": false, "token": "********"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    for (what, body) in off_orders() {
        let (status, v) = post(&s, &boss, &id, what, body).await;
        assert_eq!(status, 200, "{what}: {v}");
    }
    assert_eq!(
        orders(&head),
        [
            "POST /api/actuator?id=1&percent=0",
            "POST /api/dispenser/stop"
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_held_job_is_not_resumed_while_a_node_of_the_machine_is_not_ready() {
    let s = nodes_on("pnph-resume", true);
    let boss = admin(&s).await;
    let (status, v) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "pnp", "settings": {"sim_rate": 0.001}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "p1").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    let (status, v) = post(&s, &boss, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");
    // a load of feeders is over at once: what can be held is a placement, which takes the machine a long while at this rate
    let (status, load) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "p1", "name": "feeders", "request": {"kind": "load_feeders", "feeders": [{"slot": 1, "part": "R_0603_10k", "count": 10}]}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{load}");
    let load_path = format!("/api/v1/work/jobs/{}", load["id"].as_str().unwrap());
    let (status, v) = start(&s, &person, &format!("{load_path}/start")).await;
    assert_eq!(status, 200, "{v}");
    let mut state = Value::Null;
    for _ in 0..1000 {
        let (_, now) = call(&s, Method::GET, &load_path, Some(&person), None).await;
        state = now["state"].clone();
        if state == "done" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
    assert_eq!(state, "done");
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "p1", "name": "board", "request": {"kind": "place", "placements": [{"ref": "R1", "part": "R_0603_10k", "x": 10, "y": 10}]}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let job_path = format!("/api/v1/work/jobs/{}", job["id"].as_str().unwrap());
    let (status, v) = start(&s, &person, &format!("{job_path}/start")).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &format!("{job_path}/pause")).await;
    assert_eq!(status, 200, "{v}");
    head.lock().unwrap().safe = true;
    let (status, v) = post(&s, &boss, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &format!("{job_path}/resume")).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (409, Some("pnp_node_not_ready")),
        "{v}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_switched_on_while_a_job_runs_on_the_machine_of_the_head() {
    let s = nodes_on("pnph-busy", true);
    let boss = admin(&s).await;
    let (status, v) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "pnp", "settings": {"sim_rate": 0.001}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "p1").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    let (status, v) = post(&s, &person, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");
    for request in [
        json!({"kind": "load_feeders", "feeders": [{"slot": 1, "part": "R_0603_10k", "count": 10}]}),
        json!({"kind": "place", "placements": [{"ref": "R1", "part": "R_0603_10k", "x": 10, "y": 10}]}),
    ] {
        let (status, job) = call(
            &s,
            Method::POST,
            "/api/v1/work/jobs",
            Some(&person),
            Some(json!({"machine": "p1", "request": request, "name": "run", "app": "studio"})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        let job_path = format!("/api/v1/work/jobs/{}", job["id"].as_str().unwrap());
        let start = format!("{job_path}/start");
        let (status, started) = call(&s, Method::POST, &start, Some(&person), None).await;
        assert_eq!(status, StatusCode::OK, "{started}");
        if request["kind"] == "load_feeders" {
            for _ in 0..1000 {
                let (_, now) = call(&s, Method::GET, &job_path, Some(&person), None).await;
                if now["state"] == "done" {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(30)).await;
            }
        }
    }
    refused_all(&s, &person, &id, 409, "pnp_node_busy").await;
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    let (status, v) = post(
        &s,
        &person,
        &id,
        "dispenser",
        Some(json!({"action": "stop"})),
    )
    .await;
    assert_eq!(status, 200, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stop_of_every_machine_switches_the_outputs_of_the_heads_off() {
    let s = nodes_on("pnph-stop", true);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let m = stop_all(&s, &boss, &id).await;
    assert_eq!(
        (m["asked"].as_str(), m["outcome"].as_str()),
        (Some("emergency_stop"), Some("asked")),
        "{m}"
    );
    assert_eq!(
        orders(&head),
        [
            "POST /api/stop",
            "POST /api/dispenser/stop",
            "POST /api/actuator?id=1&percent=0",
            "POST /api/actuator?id=2&percent=0",
            "POST /api/actuator?id=3&percent=0",
            "POST /api/actuator?id=4&percent=0",
        ]
    );
    head.lock().unwrap().mute = true;
    let m = stop_all(&s, &boss, &id).await;
    assert_eq!(m["outcome"], "not_reached", "{m}");
}

async fn switch(
    s: &Server,
    token: &str,
    key: &str,
    value: bool,
    password: Option<&str>,
) -> (u16, Value) {
    let mut body = json!({"key": key, "value": value, "confirm_weak": true});
    if let Some(password) = password {
        body["account_password"] = json!(password);
    }
    let (status, v) = call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(token),
        Some(body),
    )
    .await;
    (status.as_u16(), v)
}

/// A pick-and-place machine with a job that is queued on it; the path that starts the job.
async fn queued_job(s: &Server, boss: &str, machine: &str) -> String {
    let (status, v) = call(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": machine, "name": machine, "plugin": "pnp", "settings": {"sim_rate": 0}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(boss),
        Some(json!({"machine": machine, "name": "feeders", "request": {"kind": "load_feeders", "feeders": [{"slot": 1, "part": "A", "count": 10}]}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    format!("/api/v1/work/jobs/{}/start", job["id"].as_str().unwrap())
}

async fn start(s: &Server, token: &str, path: &str) -> (u16, Value) {
    let (status, v) = call(s, Method::POST, path, Some(token), None).await;
    (status.as_u16(), v)
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_on_a_pick_and_place_job_waits_for_a_passed_check_of_the_head() {
    let s = nodes_on("pnph-required", true);
    let boss = admin(&s).await;
    let first = queued_job(&s, &boss, "p1").await;
    let lone = queued_job(&s, &boss, "p2").await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "p1").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    let (status, v) = post(&s, &boss, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");

    // turning it on asks for no password
    let (status, v) = switch(&s, &boss, "pnp_head_check_required", true, None).await;
    assert_eq!(status, 200, "{v}");
    for path in [&first, &lone] {
        let (status, v) = start(&s, &person, path).await;
        assert_eq!(
            (status, v["error"].as_str()),
            (409, Some("pnp_head_check_missing")),
            "{v}"
        );
    }
    // a check that finds a fault does not count
    head.lock().unwrap().check_fails = true;
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &first).await;
    assert_eq!(
        v["error"].as_str(),
        Some("pnp_head_check_missing"),
        "{status} {v}"
    );
    head.lock().unwrap().check_fails = false;
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &first).await;
    assert_eq!(status, 200, "{v}");

    // taking it off asks for the password
    let (status, v) = switch(&s, &boss, "pnp_head_check_required", false, None).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (403, Some("account_password_required")),
        "{v}"
    );
    let (status, v) = switch(
        &s,
        &boss,
        "pnp_head_check_required",
        false,
        Some("una-clave-larga"),
    )
    .await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &lone).await;
    assert_eq!(status, 200, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_switches_outputs_on_only_with_the_switch_and_the_password() {
    let s = nodes_on("pnph-phone", true);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    add_user(&s, &boss, "oper1", "operator").await;
    let phone = login(&s, "oper1", "android").await;
    unlock(&s, &phone).await;
    refused_all(&s, &phone, &id, 403, "phone_start_refused").await;

    let (status, v) = switch(&s, &boss, "pnp_head_phone_outputs", true, None).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (403, Some("account_password_required")),
        "{v}"
    );
    let (status, v) = switch(
        &s,
        &boss,
        "pnp_head_phone_outputs",
        true,
        Some("una-clave-larga"),
    )
    .await;
    assert_eq!(status, 200, "{v}");

    // a login of a phone that has not typed its password again switches nothing on
    let other = login(&s, "oper1", "android").await;
    refused_all(&s, &other, &id, 403, "motion_locked").await;
    let program = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    refused_all(&s, &program, &id, 403, "forbidden").await;
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    let order = Some(json!({"actuator": 1, "percent": 40}));
    let (status, v) = post(&s, &phone, &id, "actuator", order).await;
    assert_eq!(status, 200, "{v}");
    for (what, body) in off_orders() {
        let (status, v) = post(&s, &other, &id, what, body).await;
        assert_eq!(status, 200, "{what}: {v}");
    }

    // closing it asks nothing and closes at once
    let (status, v) = switch(&s, &boss, "pnp_head_phone_outputs", false, None).await;
    assert_eq!(status, 200, "{v}");
    refused_all(&s, &phone, &id, 403, "phone_start_refused").await;
}

fn yes_parked() -> Option<Value> {
    Some(json!({"confirm": true}))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_with_the_password_confirms_the_parked_nozzles_and_nobody_else() {
    // the outputs of a head stay off: the confirmation switches nothing on
    let s = nodes_on("pnph-parked", false);
    let boss = admin(&s).await;
    let head = Node::default();
    head.lock().unwrap().unparked = true;
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let person = studio(&s, &boss).await;
    add_user(&s, &boss, "view1", "viewer").await;
    let viewer = login(&s, "view1", "studio").await;
    let program = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    let viewer_phone = login(&s, "view1", "android").await;
    // a desktop program that may jog without typing the password still has to type it here
    let desktop = login(&s, "oper1", "phoenix-pnp").await;
    for (token, code) in [
        (&viewer, "forbidden"),
        (&viewer_phone, "forbidden"),
        (&program, "forbidden"),
        (&desktop, "motion_locked"),
        (&person, "motion_locked"),
    ] {
        let (got, v) = post(&s, token, &id, "parked", yes_parked()).await;
        assert_eq!((got, v["error"].as_str()), (403, Some(code)), "{v}");
    }
    unlock(&s, &person).await;
    let (got, v) = post(&s, &person, &id, "parked", Some(json!({"confirm": false}))).await;
    assert_eq!(
        (got, v["error"].as_str()),
        (422, Some("bad_request")),
        "{v}"
    );
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    let path = format!("/api/v1/pnp/nodes/{id}/poll");
    let (_, v) = call(&s, Method::POST, &path, Some(&person), None).await;
    assert_eq!(v["status"]["parked"], false, "{v}");
    let (got, v) = post(&s, &person, &id, "parked", yes_parked()).await;
    assert_eq!((got, v["parked"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!(orders(&head), ["POST /api/parked"]);
    let (_, v) = call(&s, Method::POST, &path, Some(&person), None).await;
    assert_eq!(v["status"]["parked"], true, "{v}");
    unlock(&s, &desktop).await;
    let (got, v) = post(&s, &desktop, &id, "parked", yes_parked()).await;
    assert_eq!(got, 200, "{v}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_confirms_the_parked_nozzles_only_with_the_password() {
    // the switch of the outputs from a phone stays off: it has nothing to do with this confirmation
    let s = nodes_on("pnph-parked-phone", false);
    let boss = admin(&s).await;
    let head = Node::default();
    head.lock().unwrap().unparked = true;
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    add_user(&s, &boss, "oper1", "operator").await;
    for app in ["android", "ios"] {
        let phone = login(&s, "oper1", app).await;
        let (got, v) = post(&s, &phone, &id, "parked", yes_parked()).await;
        assert_eq!(
            (got, v["error"].as_str()),
            (403, Some("motion_locked")),
            "{app}: {v}"
        );
        assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    }
    let phone = login(&s, "oper1", "android").await;
    unlock(&s, &phone).await;
    let (got, v) = post(&s, &phone, &id, "parked", yes_parked()).await;
    assert_eq!((got, v["parked"].as_bool()), (200, Some(true)), "{v}");
    assert_eq!(orders(&head), ["POST /api/parked"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_node_that_refuses_the_parked_nozzles_is_said_as_a_refusal() {
    let s = nodes_on("pnph-parked-refused", false);
    let boss = admin(&s).await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    head.lock().unwrap().latched = true;
    let (got, v) = post(&s, &person, &id, "parked", yes_parked()).await;
    assert_eq!(
        (got, v["error"].as_str()),
        (409, Some("pnp_node_refused")),
        "{v}"
    );
    assert!(v.to_string().contains("safe_state"), "{v}");
    head.lock().unwrap().old_firmware = true;
    let (got, v) = post(&s, &person, &id, "parked", yes_parked()).await;
    assert_eq!(got, 409, "{v}");
    assert!(
        v.to_string().contains("not_supported_by_its_firmware"),
        "{v}"
    );
    head.lock().unwrap().mute = true;
    let (got, v) = post(&s, &person, &id, "parked", yes_parked()).await;
    assert_eq!(
        (got, v["error"].as_str()),
        (502, Some("pnp_node_unreachable")),
        "{v}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_person_with_the_password_acknowledges_a_head_and_nobody_else() {
    let s = nodes_on("pnph-ack", false);
    let boss = admin(&s).await;
    let head = Node::default();
    head.lock().unwrap().safe = true;
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "").await;
    let person = studio(&s, &boss).await;
    let yes = || Some(json!({"confirm": true}));
    let program = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    let (got, v) = post(&s, &program, &id, "ack", yes()).await;
    assert_eq!((got, v["error"].as_str()), (403, Some("forbidden")), "{v}");
    let (got, v) = post(&s, &person, &id, "ack", yes()).await;
    assert_eq!(
        (got, v["error"].as_str()),
        (403, Some("motion_locked")),
        "{v}"
    );
    unlock(&s, &person).await;
    for bad in [
        json!({"confirm": false}),
        json!({"confirm": true, "nozzle": 0}),
    ] {
        let (got, v) = post(&s, &person, &id, "ack", Some(bad)).await;
        assert_eq!(got, 422, "{v}");
    }
    assert!(orders(&head).is_empty(), "{:?}", orders(&head));
    // a stop of every machine sends what it sent before and never an acknowledgement
    stop_all(&s, &person, &id).await;
    assert!(!orders(&head).iter().any(|o| o.contains("ack")));
    head.lock().unwrap().orders.clear();
    head.lock().unwrap().latched = true;
    let (got, v) = post(&s, &person, &id, "ack", yes()).await;
    assert_eq!(
        (got, v["error"].as_str()),
        (409, Some("pnp_node_refused")),
        "{v}"
    );
    assert!(v.to_string().contains("stop_pressed"), "{v}");
    head.lock().unwrap().latched = false;
    let (got, v) = post(&s, &person, &id, "ack", yes()).await;
    assert_eq!((got, v["acknowledged"].as_bool()), (200, Some(true)), "{v}");
    let one = Some(json!({"confirm": true, "nozzle": 1}));
    let (got, v) = post(&s, &person, &id, "ack", one).await;
    assert_eq!(got, 200, "{v}");
    assert_eq!(
        orders(&head),
        ["POST /api/ack", "POST /api/ack", "POST /api/ack?n=1"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passed_check_of_the_head_does_not_count_after_the_node_went_silent() {
    let s = nodes_on("pnph-stale-check", true);
    let boss = admin(&s).await;
    let path = queued_job(&s, &boss, "p1").await;
    let head = Node::default();
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "p1").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    let (status, v) = post(&s, &boss, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = switch(&s, &boss, "pnp_head_check_required", true, None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = post(&s, &person, &id, "selftest", None).await;
    assert_eq!(status, 200, "{v}");
    head.lock().unwrap().mute = true;
    let _ = post(&s, &boss, &id, "poll", None).await;
    head.lock().unwrap().mute = false;
    let (status, v) = post(&s, &boss, &id, "poll", None).await;
    assert_eq!(status, 200, "{v}");
    let (status, v) = start(&s, &person, &path).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (409, Some("pnp_head_check_missing")),
        "{v}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn no_job_can_start_on_the_machine_while_the_head_is_being_checked() {
    let s = nodes_on("pnph-held", true);
    let boss = admin(&s).await;
    let head = Node::default();
    head.lock().unwrap().slow_check_ms = 800;
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(
            json!({"id": "placer", "name": "placer", "plugin": "pnp", "settings": {"sim_rate": 0}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let id = register(&s, &boss, "head", &start_head(head.clone()).await, "placer").await;
    let person = studio(&s, &boss).await;
    unlock(&s, &person).await;
    let meanwhile = async {
        tokio::time::sleep(Duration::from_millis(400)).await;
        // the mark a start of a job takes on its machine
        s.state.node_updates.starting("placer").is_err()
    };
    let ((status, v), held) = tokio::join!(post(&s, &person, &id, "selftest", None), meanwhile);
    assert_eq!(status, 200, "{v}");
    assert!(held, "a job could start with the valves opening");
    // and the machine is free again when the check has ended
    assert!(s.state.node_updates.starting("placer").is_ok());
}
