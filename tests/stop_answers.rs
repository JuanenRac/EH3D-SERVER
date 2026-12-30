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
