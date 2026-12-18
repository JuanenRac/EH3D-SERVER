// =============================================================================
// EH3D-SERVER - tests/printers_access.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The printers in plain words (`GET /api/v1/printers/{id}/access`) and the history of their prints (`GET /api/v1/printers/{id}/history`), through the real router, from a
//! Moonraker in memory on `127.0.0.1` and from a simulated printer. Nothing is connected to a real printer and no order is sent to any.

mod common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server, server_with, Server};
use eh3d_server::printers::poll_all;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

fn on(name: &str) -> Server {
    server_with(name, |c| {
        c.printers_enabled = true;
        c.printer_timeout_s = 2;
    })
}

/// A Moonraker in memory that answers `body` to every query.
async fn moonraker(body: Arc<Mutex<String>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&buffer).to_string();
                let first = text.lines().next().unwrap_or("").to_string();
                let answer = if first.contains("/server/webcams/list") {
                    json!({"result": {"webcams": []}}).to_string()
                } else {
                    body.lock().unwrap().clone()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    address
}

fn klipper(state: &str, progress: f64, message: &str) -> String {
    json!({"result": {"status": {
        "extruder": {"temperature": 205.0, "target": 210.0}, "heater_bed": {"temperature": 60.0, "target": 60.0},
        "print_stats": {"state": state, "filename": "part.gcode", "print_duration": 100.0, "message": message},
        "virtual_sdcard": {"progress": progress}, "webhooks": {"state": "ready"},
    }}})
    .to_string()
}

async fn read_all(s: &Server) {
    for handle in poll_all(&s.state) {
        tokio::time::timeout(Duration::from_secs(30), handle)
            .await
            .expect("a reading ends")
            .unwrap();
    }
}

async fn register(s: &Server, boss: &str, body: Value) {
    let (status, v) = call(s, Method::POST, "/api/v1/printers", Some(boss), Some(body)).await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
}

async fn get(s: &Server, token: &str, path: &str) -> (StatusCode, Value) {
    call(s, Method::GET, path, Some(token), None).await
}

#[tokio::test]
async fn with_the_switch_off_the_two_routes_say_so() {
    let s = server("access-off");
    let boss = admin(&s).await;
    for path in [
        "/api/v1/printers/printer-1/access",
        "/api/v1/printers/printer-1/history",
    ] {
        let (status, v) = get(&s, &boss, path).await;
        assert_eq!(status, StatusCode::NOT_IMPLEMENTED, "{path}: {v}");
        assert_eq!(v["error"], "printers_off");
    }
}

#[tokio::test]
async fn a_printer_that_prints_is_told_in_every_language_and_the_tag_is_checked() {
    let s = on("access-lang");
    let boss = admin(&s).await;
    let body = Arc::new(Mutex::new(klipper("printing", 0.5, "")));
    let address = moonraker(body).await;
    register(&s, &boss, json!({"id": "k1", "name": "Klipper", "family": "moonraker", "link": "lan", "address": address})).await;
    read_all(&s).await;
    let (status, en) = get(&s, &boss, "/api/v1/printers/k1/access").await;
    assert_eq!(status, StatusCode::OK, "{en}");
    assert_eq!(en["schema"], "eh3d.printers.access/1");
    assert_eq!(en["read_only"], true);
    assert_eq!(en["lang"], "en");
    assert_eq!(en["state"], "printing");
    assert_eq!(en["urgency"], "none");
    assert_eq!(en["sound"], "none");
    assert_eq!(en["speak"], "");
    assert!(
        en["summary"]
            .as_str()
            .unwrap()
            .starts_with("Printing. 50 percent done."),
        "{en}"
    );
    let mut seen = std::collections::BTreeSet::new();
    for tag in [
        "en", "es", "de", "fr", "it", "ja", "zh", "pt-PT", "pt", "ES-es",
    ] {
        let (status, v) = get(&s, &boss, &format!("/api/v1/printers/k1/access?lang={tag}")).await;
        assert_eq!(status, StatusCode::OK, "{tag}: {v}");
        seen.insert(v["summary"].as_str().unwrap().to_string());
    }
    // eight languages, eight different sentences (the tags `pt` and `ES-es` repeat two of them)
    assert_eq!(seen.len(), 8, "{seen:?}");
    let (status, v) = get(&s, &boss, "/api/v1/printers/k1/access?lang=klingon").await;
    assert_eq!(status, StatusCode::BAD_REQUEST, "{v}");
    assert_eq!(v["error"], "bad_request");
    let (status, v) = get(&s, &boss, "/api/v1/printers/nobody/access").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{v}");
    assert_eq!(v["error"], "unknown_printer");
}

#[tokio::test]
async fn a_print_that_stopped_with_an_error_is_urgent_and_a_voice_may_read_it() {
    let s = on("access-error");
    let boss = admin(&s).await;
    let body = Arc::new(Mutex::new(klipper("printing", 0.5, "")));
    let address = moonraker(body.clone()).await;
    register(&s, &boss, json!({"id": "k1", "name": "Klipper", "family": "moonraker", "link": "lan", "address": address})).await;
    read_all(&s).await;
    *body.lock().unwrap() = klipper("error", 0.5, "Heater decoupled");
    read_all(&s).await;
    let (status, v) = get(&s, &boss, "/api/v1/printers/k1/access?lang=es").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["state"], "error");
    assert_eq!(v["urgency"], "urgent");
    assert_eq!(v["sound"], "alarm");
    assert_eq!(v["large_text"], true);
    assert_eq!(v["alerts"][0]["source"], "print");
    assert_eq!(v["alerts"][0]["detail"], "Heater decoupled");
    assert!(
        v["alerts"][0]["plain"]
            .as_str()
            .unwrap()
            .starts_with("La impresión se detuvo"),
        "{v}"
    );
    assert!(v["speak"].as_str().unwrap().starts_with("Atención:"), "{v}");
}

#[tokio::test]
async fn a_printer_that_does_not_answer_is_not_described_as_current() {
    let s = on("access-gone");
    let boss = admin(&s).await;
    let gone = {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        l.local_addr().unwrap().to_string()
    };
    register(
        &s,
        &boss,
        json!({"id": "g1", "name": "Gone", "family": "moonraker", "link": "lan", "address": gone}),
    )
    .await;
    read_all(&s).await;
    let (status, v) = get(&s, &boss, "/api/v1/printers/g1/access").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["state"], "unknown");
    assert!(
        v["summary"]
            .as_str()
            .unwrap()
            .starts_with("No recent report"),
        "{v}"
    );
    assert_eq!(v["alerts"].as_array().unwrap().len(), 0);
    assert_eq!(v["speak"], "");
}

#[tokio::test]
async fn the_history_writes_the_start_and_the_end_of_a_print_and_nothing_for_the_first_reading() {
    let s = on("history-flow");
    let boss = admin(&s).await;
    let body = Arc::new(Mutex::new(klipper("standby", 0.0, "")));
    let address = moonraker(body.clone()).await;
    register(&s, &boss, json!({"id": "k1", "name": "Klipper", "family": "moonraker", "link": "lan", "address": address})).await;
    read_all(&s).await;
    let (status, v) = get(&s, &boss, "/api/v1/printers/k1/history").await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["schema"], "eh3d.printers.history/1");
    assert_eq!(v["read_only"], true);
    assert_eq!(
        v["events"].as_array().unwrap().len(),
        0,
        "the first thing heard writes nothing"
    );
    for (state, progress) in [("printing", 0.2), ("printing", 0.6), ("complete", 1.0)] {
        *body.lock().unwrap() = klipper(state, progress, "");
        read_all(&s).await;
    }
    let (_, v) = get(&s, &boss, "/api/v1/printers/k1/history").await;
    let events = v["events"].as_array().unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["finished", "started"], "newest first, {v}");
    assert_eq!(events[0]["job_name"], "part.gcode");
    assert!(events[0]["at_unix"].as_u64().unwrap() > 1_700_000_000);
    let (_, v) = get(&s, &boss, "/api/v1/printers/k1/history?limit=1").await;
    assert_eq!(v["events"].as_array().unwrap().len(), 1);
    // the file of the history is in the data folder, so a restart does not lose it
    assert!(s.dir.join("printer-history.json").exists());
}

#[tokio::test]
async fn the_history_of_a_removed_printer_is_not_there_and_a_machine_has_none() {
    let s = on("history-gone");
    let boss = admin(&s).await;
    register(
        &s,
        &boss,
        json!({"id": "p1", "name": "Pretend", "family": "bambu_lan", "link": "sim"}),
    )
    .await;
    let (status, _) = get(&s, &boss, "/api/v1/printers/p1/history").await;
    assert_eq!(status, StatusCode::OK);
    let (status, _) = call(&s, Method::DELETE, "/api/v1/printers/p1", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, v) = get(&s, &boss, "/api/v1/printers/p1/history").await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{v}");
    assert_eq!(v["error"], "unknown_printer");
}

#[tokio::test]
async fn the_two_routes_need_the_scope_to_look_at_machines() {
    let s = on("access-scope");
    let boss = admin(&s).await;
    register(
        &s,
        &boss,
        json!({"id": "p1", "name": "Pretend", "family": "moonraker", "link": "sim"}),
    )
    .await;
    let blind = scoped_token(&s, &boss, "viewer", &["jobs:prepare"]).await;
    for path in ["/api/v1/printers/p1/access", "/api/v1/printers/p1/history"] {
        let (status, v) = get(&s, &blind, path).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {v}");
        let (status, v) = call(&s, Method::GET, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}: {v}");
    }
    let sighted = scoped_token(&s, &boss, "viewer", &["machines:view"]).await;
    for path in ["/api/v1/printers/p1/access", "/api/v1/printers/p1/history"] {
        let (status, v) = get(&s, &sighted, path).await;
        assert_eq!(status, StatusCode::OK, "{path}: {v}");
    }
    // nothing but reading: the other methods are not there
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let (status, _) = call(
            &s,
            method,
            "/api/v1/printers/p1/access",
            Some(&boss),
            Some(json!({})),
        )
        .await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
    }
}
