// =============================================================================
// EH3D-SERVER - tests/printer_lan_switch.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The switch `printer3d_lan_enabled`: off, no order leaves for a 3D printer behind Klipper or OctoPrint, and the emergency stop still does. The printer is a double on
//! a port of this computer that writes down what it is asked; nothing here reaches a real one.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use common::{admin, call, Server, PASSWORD};
use serde_json::{json, Value};

/// A Klipper behind Moonraker that takes everything: the address and the requests that were not reads.
fn printer() -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let orders = Arc::new(Mutex::new(Vec::new()));
    let seen = orders.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = c.read(&mut buf).unwrap_or(0);
            let text = String::from_utf8_lossy(&buf[..n]).into_owned();
            let line = text.lines().next().unwrap_or("").to_string();
            if !line.starts_with("GET ") {
                seen.lock()
                    .unwrap()
                    .push(line.trim_end_matches(" HTTP/1.1").to_string());
            }
            let body = json!({"result": {"status": {
                "extruder": {"temperature": 22.0, "target": 0.0},
                "heater_bed": {"temperature": 22.0, "target": 0.0},
                "print_stats": {"state": "standby", "filename": ""},
                "webhooks": {"state": "ready"},
            }}})
            .to_string();
            let _ = c.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
                    .as_bytes(),
            );
        }
    });
    (address, orders)
}

async fn switch(s: &Server, boss: &str, on: bool) -> (StatusCode, Value) {
    let mut body = json!({"key": "printer3d_lan_enabled", "value": on});
    if on {
        body["account_password"] = json!(PASSWORD);
    }
    call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(body),
    )
    .await
}

async fn heat(s: &Server, token: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/work/machines/k1/temperatures",
        Some(token),
        Some(json!({"heater": "hotend", "target_c": 180})),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_switch_off_only_the_emergency_stop_reaches_the_printer() {
    let s = common::server("printer-lan-switch");
    let boss = admin(&s).await;
    let (address, orders) = printer();
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "k1", "name": "k1", "plugin": "printer3d",
            "settings": {"connection": {"kind": "moonraker", "url": format!("http://{address}")}}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");

    // as it comes, the orders go out
    let (status, body) = heat(&s, &boss).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(orders.lock().unwrap().len(), 1);

    let (status, body) = switch(&s, &boss, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    orders.lock().unwrap().clear();

    let (status, body) = heat(&s, &boss).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("printer_lan_off")),
        "{body}"
    );
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "k1", "name": "run", "app": "studio",
            "request": {"kind": "gcode", "commands": ["G28"]}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap();
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("printer_lan_off")),
        "{body}"
    );
    assert_eq!(*orders.lock().unwrap(), Vec::<String>::new());

    // the emergency stop goes out all the same
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/k1/emergency-stop",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["printer_reached"], true, "{body}");
    assert_eq!(*orders.lock().unwrap(), ["POST /printer/emergency_stop"]);
    orders.lock().unwrap().clear();

    // releasing the latch does not restart the firmware
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/k1/release",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["printer_reset"], false, "{body}");
    assert_eq!(*orders.lock().unwrap(), Vec::<String>::new());

    // and so does the stop of everything
    let (status, body) = call(&s, Method::POST, "/api/v1/stop-all", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(*orders.lock().unwrap(), ["POST /printer/emergency_stop"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_administrator_switches_it_and_on_again_asks_who_they_are() {
    let s = common::server("printer-lan-who");
    let boss = admin(&s).await;
    common::add_user(&s, &boss, "oper1", "operator").await;
    let (status, login) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({"name": "oper1", "password": PASSWORD, "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{login}");
    let (status, body) = switch(&s, login["token"].as_str().unwrap(), false).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = switch(&s, &boss, false).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(json!({"key": "printer3d_lan_enabled", "value": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = switch(&s, &boss, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
