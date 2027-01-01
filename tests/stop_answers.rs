// =============================================================================
// EH3D-SERVER - tests/stop_answers.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What the stop of one machine answers, through the real router: every kind says it with the words of `POST /stop-all`, `ok` is false when no order left for the
//! machine, and `stopped` is only true with something read back. Simulators, ports of this computer where nothing listens and doubles of a printer that refuses or
//! never answers.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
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

async fn stop(s: &Server, token: &str, path: &str) -> Value {
    let (status, body) = call(s, Method::POST, path, Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

fn words(body: &Value) -> (Value, Value, Value) {
    (
        body["ok"].clone(),
        body["outcome"].clone(),
        body["stopped"].clone(),
    )
}

/// An address of this computer where nothing listens.
fn nobody() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().to_string()
}

/// A printer that answers every request with a refusal.
fn refusing() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = c.read(&mut buf);
            let _ = c.write_all(
                b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stop_with_nothing_to_stop_is_not_said_delivered() {
    let s = common::server("stop-answer-idle");
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "bg", "name": "Bungard", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let body = stop(&s, &boss, "/api/v1/machines/bg/stop").await;
    assert_eq!(
        words(&body),
        (json!(false), json!("idle"), json!(false)),
        "{body}"
    );
    assert_eq!(
        (body["asked"].clone(), body["job"].clone()),
        (json!("none"), Value::Null),
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_printer_that_refuses_is_away_or_stays_silent_is_never_said_stopped() {
    let s = common::server("stop-answer-printer");
    let boss = admin(&s).await;
    // accepts the connection and never answers
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let doubles = [
        ("away", nobody()),
        ("refusing", refusing()),
        ("silent", silent.local_addr().unwrap().to_string()),
    ];
    for (id, address) in doubles {
        make_machine(
            &s,
            &boss,
            id,
            "printer3d",
            json!({"connection": {"kind": "moonraker", "url": format!("http://{address}")}}),
        )
        .await;
        let body = stop(
            &s,
            &boss,
            &format!("/api/v1/work/machines/{id}/emergency-stop"),
        )
        .await;
        assert_eq!(
            words(&body),
            (json!(false), json!("not_reached"), json!(false)),
            "{id}: {body}"
        );
        assert_eq!(body["printer_reached"], false, "{id}: {body}");
        assert_eq!(body["latched"], true, "{id}: {body}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_laser_whose_controller_is_away_says_so_and_a_simulator_says_stopped() {
    let s = common::server("stop-answer-laser");
    let boss = admin(&s).await;
    make_machine(
        &s,
        &boss,
        "lost",
        "laser",
        json!({"grbl_link": "tcp", "grbl_address": nobody(), "grbl_timeout_ms": 200}),
    )
    .await;
    let body = stop(&s, &boss, "/api/v1/work/machines/lost/emergency-stop").await;
    assert_eq!(
        words(&body),
        (json!(false), json!("not_reached"), json!(false)),
        "{body}"
    );
    assert_eq!(body["controller"]["sent"], false, "{body}");

    make_machine(&s, &boss, "l1", "laser", json!({})).await;
    make_machine(&s, &boss, "c1", "cnc", json!({})).await;
    for id in ["l1", "c1"] {
        let body = stop(
            &s,
            &boss,
            &format!("/api/v1/work/machines/{id}/emergency-stop"),
        )
        .await;
        assert_eq!(
            words(&body),
            (json!(true), json!("stopped"), json!(true)),
            "{id}: {body}"
        );
        assert_eq!(body["evidence"], "simulator", "{id}: {body}");
    }
}

/// A stand-in for a node with no token: it answers the login and keeps the kinds of the frames it was sent.
fn node_double() -> (String, std::sync::Arc<std::sync::Mutex<Vec<u8>>>) {
    use eh3d_drillpro::protocol::node::{encode, kind, Decoder};
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let kept = seen.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let _ = c.write_all(&encode(kind::CHALLENGE, &[7u8; 16]).unwrap());
            let mut frames = Decoder::default();
            let mut buf = [0u8; 1024];
            while let Ok(n @ 1..) = c.read(&mut buf) {
                frames.feed(&buf[..n]);
                while let Some(f) = frames.next_frame() {
                    kept.lock().unwrap().push(f.kind);
                    if f.kind == kind::HELLO {
                        let mut info = vec![0, 0, 1];
                        info.extend(38_400u32.to_le_bytes());
                        info.extend(4096u32.to_le_bytes());
                        let _ = c.write_all(&encode(kind::INFO, &info).unwrap());
                    }
                }
            }
        }
    });
    (address, seen)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bungard_with_no_job_is_still_told_to_stop() {
    use eh3d_drillpro::protocol::node::kind;
    let s = common::server("stop-answer-alone");
    let boss = admin(&s).await;
    let (address, seen) = node_double();
    for (id, address) in [("here", address), ("away", nobody())] {
        let (status, body) = call(
            &s,
            Method::POST,
            "/api/v1/machines",
            Some(&boss),
            Some(json!({"id": id, "name": id, "connection": {"kind": "node", "address": address}})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let body = stop(&s, &boss, "/api/v1/machines/here/stop").await;
    assert_eq!(
        words(&body),
        (json!(true), json!("asked"), json!(false)),
        "{body}"
    );
    assert_eq!(body["asked"], "emergency_stop", "{body}");
    // the order is on its way when the answer is read: the double may not have taken it yet
    let limit = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !seen.lock().unwrap().contains(&kind::ABORT) {
        assert!(
            std::time::Instant::now() < limit,
            "no abort reached the node"
        );
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let body = stop(&s, &boss, "/api/v1/machines/away/stop").await;
    assert_eq!(body["ok"], false, "{body}");
    assert_eq!(body["asked"], "emergency_stop", "{body}");
    // refused at once, or still being tried when the button stops waiting
    assert!(
        body["outcome"] == "not_reached" || body["outcome"] == "no_answer",
        "{body}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stop_of_a_machine_reaches_a_machine_of_another_family_by_its_name() {
    let s = common::server("stop-answer-work");
    let boss = admin(&s).await;
    make_machine(&s, &boss, "placer", "pnp", json!({})).await;
    let body = stop(&s, &boss, "/api/v1/machines/placer/stop").await;
    assert_eq!(body["outcome"], "idle", "{body}");
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/machines/nothing/stop",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}
