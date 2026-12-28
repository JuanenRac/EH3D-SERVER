// =============================================================================
// EH3D-SERVER - tests/heaters_need_station.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! With `auth_start_needs_station` on, a heater or a fan of a printer is switched on only where a job is started: at a registered station, or by a program token that
//! names `jobs:start`. A login made at no station (a phone) is refused; switching off and stopping stay open. Simulated printers only: nothing here reaches a real one.

mod common;

use axum::http::{Method, StatusCode};
use common::{add_user, admin, call, scoped_token, send, server_with, Server, PASSWORD};
use serde_json::{json, Value};

async fn make(s: &Server, boss: &str, id: &str, plugin: &str, settings: Value) {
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

/// A server with a printer `p1`, a Bambu Lab printer `b1` that takes orders and an operator: `(server, administrator, phone login, station login)`.
async fn shop(name: &str, needs_station: bool) -> (Server, String, String, String) {
    let s = server_with(name, |c| {
        c.auth_start_needs_station = needs_station;
        c.bambu_write_enabled = true;
        c.bambu_write_light_fan_enabled = true;
        c.bambu_write_temperature_enabled = true;
    });
    let boss = admin(&s).await;
    add_user(&s, &boss, "oper1", "operator").await;
    make(&s, &boss, "p1", "printer3d", json!({"sim_rate": 0})).await;
    make(
        &s,
        &boss,
        "b1",
        "bambu",
        json!({"enabled": true, "write": true}),
    )
    .await;
    let (status, station) = call(
        &s,
        Method::POST,
        "/api/v1/auth/stations",
        Some(&boss),
        Some(json!({"name": "Workshop PC", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{station}");
    let phone = login(&s, "android", None).await;
    let at_station = login(&s, "studio", station["key"].as_str()).await;
    (s, boss, phone, at_station)
}

async fn login(s: &Server, app: &str, key: Option<&str>) -> String {
    let mut body = json!({"name": "oper1", "password": PASSWORD, "app": app});
    if let Some(k) = key {
        body["station_key"] = json!(k);
    }
    let (status, answer) = call(s, Method::POST, "/api/v1/auth/login", None, Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    answer["token"].as_str().unwrap().to_string()
}

/// The orders that leave something hot or turning, and the ones that switch it off: `(method, path, body)`.
fn orders(on: bool) -> [(Method, &'static str, Value); 3] {
    let (hot, bed, fan) = if on { (200, 50, 40) } else { (0, 0, 0) };
    [
        (
            Method::PUT,
            "/api/v1/work/machines/p1/temperatures",
            json!({"heater": "hotend", "target_c": hot}),
        ),
        (
            Method::POST,
            "/api/v1/work/machines/b1/bambu/temperature",
            json!({"heater": "bed", "target_c": bed, "confirm": true}),
        ),
        (
            Method::POST,
            "/api/v1/work/machines/b1/bambu/fan",
            json!({"percent": fan, "confirm": true}),
        ),
    ]
}

async fn expect(s: &Server, token: &str, on: bool, status: StatusCode, code: Option<&str>) {
    for (method, path, body) in orders(on) {
        let (got, answer) = call(s, method, path, Some(token), Some(body)).await;
        assert_eq!(
            (got, answer["error"].as_str()),
            (status, code),
            "{path} on={on}: {answer}"
        );
    }
}

#[tokio::test]
async fn a_phone_switches_heaters_and_fans_off_but_never_on() {
    let (s, boss, phone, at_station) = shop("heat-phone", true).await;
    // a login that claims to be Studio without the key of a station is a phone too
    let claims_studio = login(&s, "studio", None).await;
    for token in [&phone, &claims_studio, &boss] {
        expect(
            &s,
            token,
            true,
            StatusCode::FORBIDDEN,
            Some("phone_start_refused"),
        )
        .await;
        expect(&s, token, false, StatusCode::OK, None).await;
    }
    // an order that does not read well is not taken to switch off
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/work/machines/p1/temperatures",
        Some(&phone),
        Some(json!({"heater": "hotend"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    expect(&s, &at_station, true, StatusCode::OK, None).await;
    let (status, body) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/p1/temperatures",
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/p1/emergency-stop",
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn with_the_switch_off_a_phone_heats_as_before() {
    let (s, _boss, phone, at_station) = shop("heat-off", false).await;
    for token in [&phone, &at_station] {
        expect(&s, token, true, StatusCode::OK, None).await;
    }
}

#[tokio::test]
async fn a_program_heats_only_with_the_scope_by_name_and_switches_off_without_it() {
    let (s, boss, _phone, _at_station) = shop("heat-token", true).await;
    let (status, wide) = call(
        &s,
        Method::POST,
        "/api/v1/tokens",
        Some(&boss),
        Some(json!({"name": "wide", "role": "operator", "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{wide}");
    let wide = wide["token"].as_str().unwrap().to_string();
    expect(
        &s,
        &wide,
        true,
        StatusCode::FORBIDDEN,
        Some("forbidden_scope"),
    )
    .await;
    expect(&s, &wide, false, StatusCode::OK, None).await;
    let named = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
    expect(&s, &named, true, StatusCode::OK, None).await;
}

async fn job_state(s: &Server, token: &str, id: &str) -> Value {
    s.state.work_refresh_all();
    let (status, job) = call(
        s,
        Method::GET,
        &format!("/api/v1/work/jobs/{id}"),
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    job["state"].clone()
}

async fn act(s: &Server, token: &str, id: &str, what: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/{what}"),
        Some(token),
        None,
    )
    .await
}

#[tokio::test]
async fn a_preheat_of_a_phone_waits_for_a_station_even_when_the_queue_starts_by_itself() {
    let (s, boss, phone, at_station) = shop("heat-job", true).await;
    make(
        &s,
        &boss,
        "q1",
        "printer3d",
        json!({"sim_rate": 0, "auto_start_queue": true}),
    )
    .await;
    let preheat = json!({"kind": "preheat", "hotend_c": 200});
    for (path, body) in [
        (
            "/api/v1/work/jobs",
            json!({"machine": "q1", "request": preheat}),
        ),
        (
            "/api/v1/work/farm/jobs",
            json!({"request": preheat, "machines": ["p1"]}),
        ),
    ] {
        let (status, answer) = call(&s, Method::POST, path, Some(&phone), Some(body)).await;
        assert_eq!(status, StatusCode::CREATED, "{answer}");
        let job = answer.get("jobs").map_or(&answer, |jobs| &jobs[0]);
        assert_eq!(job["held"], true, "{answer}");
        let id = job["id"].as_str().unwrap().to_string();
        assert_eq!(job_state(&s, &phone, &id).await, "queued");
        let (status, refused) = act(&s, &phone, &id, "start").await;
        assert_eq!(
            (status, refused["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("phone_start_refused")),
            "{refused}"
        );
        let (status, started) = act(&s, &at_station, &id, "start").await;
        assert_eq!(status, StatusCode::OK, "{started}");
        let (status, refused) = act(&s, &phone, &id, "resume").await;
        assert_eq!(
            (status, refused["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("phone_start_refused")),
            "{refused}"
        );
        // giving the job up stays open to the phone
        let (status, answer) = act(&s, &phone, &id, "cancel").await;
        assert!(
            status == StatusCode::OK || job_state(&s, &phone, &id).await == "done",
            "{answer}"
        );
    }
}

#[tokio::test]
async fn a_file_a_program_uploads_is_held_on_a_queue_that_starts_by_itself() {
    let s = server_with("heat-compat", |_| {});
    let boss = admin(&s).await;
    for key in ["compat_api", "compat_write"] {
        let (status, body) = call(
            &s,
            Method::PUT,
            "/api/v1/auth/policy",
            Some(&boss),
            Some(json!({"key": key, "value": true, "confirm_weak": true, "account_password": "una-clave-larga"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    make(
        &s,
        &boss,
        "q1",
        "printer3d",
        json!({"sim_rate": 0, "compat": "both", "auto_start_queue": true}),
    )
    .await;
    let (status, issued) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/q1/compat/key",
        Some(&boss),
        Some(json!({"write": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{issued}");
    let body = b"--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"part.gcode\"\r\n\r\nG28\nM104 S200\nG1 X10 Y10 F600\n\r\n--XyZ--\r\n";
    let reply = send(
        &s,
        Method::POST,
        "/server/files/upload",
        None,
        &[("X-Api-Key", issued["key"].as_str().unwrap())],
        Some(body.to_vec()),
        Some("multipart/form-data; boundary=XyZ"),
    )
    .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    let id = reply.json()["eh3d"]["job"].as_str().unwrap().to_string();
    for _ in 0..3 {
        assert_eq!(job_state(&s, &boss, &id).await, "queued");
    }
}
