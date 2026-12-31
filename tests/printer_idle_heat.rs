// =============================================================================
// EH3D-SERVER - tests/printer_idle_heat.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! A 3D printer left hot with no job is switched off after the time of the settings, which the security page changes. Simulated printers only: nothing here
//! reaches a real one.

mod common;

use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{admin, call, server, Server};
use serde_json::{json, Value};

/// Looks every minute for `minutes`, from `from`.
fn looks(s: &Server, from: Instant, minutes: u64) {
    for m in 0..=minutes {
        s.state
            .look_at_idle_heaters(from + Duration::from_secs(m * 60));
    }
}

async fn hotend(s: &Server, boss: &str) -> f64 {
    let (status, body) = call(
        s,
        Method::GET,
        "/api/v1/work/machines/p1/temperatures",
        Some(boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["heaters"][0]["target_c"].as_f64().unwrap()
}

async fn heat(s: &Server, boss: &str) {
    let (status, body) = call(
        s,
        Method::PUT,
        "/api/v1/work/machines/p1/temperatures",
        Some(boss),
        Some(json!({"heater": "hotend", "target_c": 200})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn set(s: &Server, boss: &str, key: &str, value: Value, confirm: bool) -> StatusCode {
    let body = json!({"key": key, "value": value, "confirm_weak": confirm, "account_password": "una-clave-larga"});
    call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(body),
    )
    .await
    .0
}

#[tokio::test]
async fn the_switch_and_the_minutes_of_the_security_page_are_followed() {
    let s = server("idle-heat");
    let boss = admin(&s).await;
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "printer3d", "settings": {"sim_rate": 0}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let start = Instant::now();

    // on by default, at 30 minutes
    heat(&s, &boss).await;
    looks(&s, start, 29);
    assert_eq!(hotend(&s, &boss).await, 200.0);
    looks(&s, start + Duration::from_secs(30 * 60), 0);
    assert_eq!(hotend(&s, &boss).await, 0.0);

    // switching it off is a looser value
    let key = "printer_idle_heat_off";
    assert_eq!(
        set(&s, &boss, key, json!(false), false).await,
        StatusCode::CONFLICT
    );
    assert_eq!(
        set(&s, &boss, key, json!(false), true).await,
        StatusCode::OK
    );
    heat(&s, &boss).await;
    looks(&s, start, 120);
    assert_eq!(hotend(&s, &boss).await, 200.0);

    // on again with a shorter time: the count starts when it is on
    assert_eq!(
        set(&s, &boss, key, json!(true), false).await,
        StatusCode::OK
    );
    let minutes = "printer_idle_heat_off_min";
    assert_eq!(
        set(&s, &boss, minutes, json!(5), false).await,
        StatusCode::OK
    );
    looks(&s, start, 4);
    assert_eq!(hotend(&s, &boss).await, 200.0);
    looks(&s, start + Duration::from_secs(5 * 60), 0);
    assert_eq!(hotend(&s, &boss).await, 0.0);
    assert_eq!(
        set(&s, &boss, minutes, json!(31), false).await,
        StatusCode::CONFLICT
    );
}

#[tokio::test]
async fn switching_a_left_heater_off_is_told_in_the_notifications() {
    let s = server("idle-heat-notice");
    let boss = admin(&s).await;
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "p1", "name": "p1", "plugin": "printer3d", "settings": {"sim_rate": 0}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    heat(&s, &boss).await;
    looks(&s, Instant::now(), 31);
    let (status, body) = call(
        &s,
        Method::GET,
        "/api/v1/notifications",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let told: Vec<&Value> = body["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == "printer.heaters_off")
        .collect();
    assert_eq!(told.len(), 1, "{body}");
    assert_eq!(
        told[0]["data"],
        json!({"machine": "p1", "heaters": ["hotend"], "minutes": 30, "sent": true})
    );
}
