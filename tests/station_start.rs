// =============================================================================
// EH3D-SERVER - tests/station_start.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Who may set a machine going, as the server knows it and not as the client says it: the registered stations and their keys, a login that is not made at one
//! counting as a phone, program tokens that start only with the scope in their own list, the hold-to-run of a phone for a jog or a test fire, the stop open to
//! everybody, the live inputs of a laser, plain HTTP only on a private network and the headers against framing. Everything runs on the simulated machines;
//! nothing here has run on a real one.

mod common;

use std::net::SocketAddr;
use std::time::Duration;

use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Method, Request, StatusCode};
use common::{add_user, admin, call, scoped_token, send, Server, PASSWORD};
use serde_json::{json, Value};
use tower::ServiceExt;

async fn login(s: &Server, name: &str, app: &str, key: Option<&str>) -> (StatusCode, Value) {
    let mut body = json!({"name": name, "password": PASSWORD, "app": app});
    if let Some(k) = key {
        body["station_key"] = json!(k);
    }
    call(s, Method::POST, "/api/v1/auth/login", None, Some(body)).await
}

async fn token_of(s: &Server, name: &str, app: &str, key: Option<&str>) -> String {
    let (status, body) = login(s, name, app, key).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

async fn station(s: &Server, boss: &str, app: &str) -> (String, String) {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/stations",
        Some(boss),
        Some(json!({"name": "Workshop PC", "app": app})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    (
        body["id"].as_str().unwrap().to_string(),
        body["key"].as_str().unwrap().to_string(),
    )
}

/// A server with a Bungard machine on the simulator, an operator and a viewer.
async fn shop(name: &str, needs_station: bool) -> (Server, String) {
    let s = common::server_with(name, |c| c.auth_start_needs_station = needs_station);
    let boss = admin(&s).await;
    add_user(&s, &boss, "oper1", "operator").await;
    add_user(&s, &boss, "look1", "viewer").await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "m1", "name": "Bungard", "model": "ccd-mtc", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    (s, boss)
}

fn drill() -> Value {
    json!({
        "kind": "drill", "drill_format": "mils", "name": "board",
        "tools": [{"number": 1, "feed_mm_min": 1000, "spindle_rpm": 24000}],
        "holes": [{"tool": 1, "x_mm": 10, "y_mm": 10}]
    })
}

async fn new_job(s: &Server, token: &str) -> String {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(token),
        Some(drill()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    job["id"].as_str().unwrap().to_string()
}

async fn start(s: &Server, token: &str, id: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/jobs/{id}/start"),
        Some(token),
        None,
    )
    .await
}

#[tokio::test]
async fn only_a_login_made_at_a_registered_station_starts_a_machine() {
    let (s, boss) = shop("station-start", true).await;
    // a login that names Studio, and one of the first version with no application, are taken as phones
    let claims_studio = token_of(&s, "oper1", "studio", None).await;
    let job = new_job(&s, &claims_studio).await;
    let (status, body) = start(&s, &claims_studio, &job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "phone_start_refused");
    let (status, old) = call(
        &s,
        Method::POST,
        "/api/v1/login",
        None,
        Some(json!({"name": "oper1", "password": PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{old}");
    let (status, body) = start(&s, old["token"].as_str().unwrap(), &job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // the key of a station gives the login the application of the station, whatever the client says
    let (id, key) = station(&s, &boss, "studio").await;
    let (status, answer) = login(&s, "oper1", "android", Some(&key)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["app"], "studio");
    assert_eq!(answer["station"], true);
    let at_station = answer["token"].as_str().unwrap().to_string();
    let (status, body) = start(&s, &at_station, &job).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // a wrong key is a wrong login
    let (status, body) = login(&s, "oper1", "studio", Some("eh3dst_nope")).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");

    // the list never shows a key; removing the station closes its logins
    let (status, list) = call(&s, Method::GET, "/api/v1/auth/stations", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(list["stations"][0]["app"], "studio");
    assert!(list["stations"][0].get("key").is_none());
    let (status, _) = call(
        &s,
        Method::GET,
        "/api/v1/auth/stations",
        Some(&at_station),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &s,
        Method::DELETE,
        &format!("/api/v1/auth/stations/{id}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["closed"], 1);
    let (status, _) = call(
        &s,
        Method::GET,
        "/api/v1/auth/session",
        Some(&at_station),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, body) = login(&s, "oper1", "studio", Some(&key)).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED, "{body}");
    let (status, body) = call(
        &s,
        Method::DELETE,
        &format!("/api/v1/auth/stations/{id}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::NOT_FOUND, json!("unknown_station"))
    );

    // a station of a phone is a phone
    let (_, phone_key) = station(&s, &boss, "android").await;
    let phone = token_of(&s, "oper1", "android", Some(&phone_key)).await;
    let job = new_job(&s, &boss).await;
    let (status, body) = start(&s, &phone, &job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
}

#[tokio::test]
async fn with_the_switch_off_the_named_application_is_believed_as_before() {
    let (s, _boss) = shop("station-off", false).await;
    let studio = token_of(&s, "oper1", "studio", None).await;
    let phone = token_of(&s, "oper1", "android", None).await;
    let job = new_job(&s, &studio).await;
    let (status, body) = start(&s, &phone, &job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    let (status, body) = start(&s, &studio, &job).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_program_token_starts_a_machine_only_with_the_scope_in_its_own_list() {
    let (s, boss) = shop("station-token", true).await;
    let (status, wide) = call(
        &s,
        Method::POST,
        "/api/v1/tokens",
        Some(&boss),
        Some(json!({"name": "runner", "role": "operator", "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{wide}");
    let wide = wide["token"].as_str().unwrap().to_string();
    let job = new_job(&s, &wide).await;
    let (status, body) = start(&s, &wide, &job).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(body["error"], "forbidden_scope");
    let named = scoped_token(&s, &boss, "operator", &["jobs:prepare", "jobs:start"]).await;
    let (status, body) = start(&s, &named, &job).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_token_made_without_days_expires_after_the_default_ninety() {
    let (s, boss) = shop("station-days", true).await;
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/tokens",
        Some(&boss),
        Some(json!({"name": "runner", "role": "viewer", "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let (_, list) = call(&s, Method::GET, "/api/v1/tokens", Some(&boss), None).await;
    let t = &list[0];
    let days = (t["expires"].as_u64().unwrap() - t["created"].as_u64().unwrap()) / 86_400;
    assert_eq!(days, 90, "{list}");
}

#[tokio::test]
async fn anybody_logged_in_can_stop_a_machine() {
    let (s, _boss) = shop("station-stop", true).await;
    let viewer = token_of(&s, "look1", "android", None).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m1/stop",
        Some(&viewer),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(&s, Method::POST, "/api/v1/machines/m1/stop", None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

async fn motion(
    s: &Server,
    token: &str,
    method: Method,
    body: Option<Value>,
) -> (StatusCode, Value) {
    call(s, method, "/api/v1/auth/motion-unlock", Some(token), body).await
}

async fn jog(s: &Server, token: &str, hold: Option<&str>) -> (StatusCode, Value) {
    let mut body = json!({"axis": "x", "distance_mm": 1});
    if let Some(h) = hold {
        body["hold"] = json!(h);
    }
    let path = "/api/v1/work/machines/c1/jog";
    call(s, Method::POST, path, Some(token), Some(body)).await
}

async fn beat(s: &Server, token: &str, hold: &str) -> (StatusCode, Value) {
    let path = format!("/api/v1/work/machines/c1/hold/{hold}/beat");
    call(s, Method::POST, &path, Some(token), None).await
}

fn refused(answer: (StatusCode, Value)) -> (StatusCode, String) {
    (
        answer.0,
        answer.1["error"].as_str().unwrap_or_default().to_string(),
    )
}

fn forbidden(code: &str) -> (StatusCode, String) {
    (StatusCode::FORBIDDEN, code.to_string())
}

#[tokio::test]
async fn studio_moves_by_hand_only_with_the_password_typed_again_and_the_button_held() {
    let (s, boss, phone) = work_shop("station-web", 2000).await;
    let (_, key) = station(&s, &boss, "studio").await;
    let (_, panel_key) = station(&s, &boss, "hmi").await;
    let studio = token_of(&s, "oper1", "studio", Some(&key)).await;

    // locked: neither a jog nor a button, whatever the station
    assert_eq!(
        refused(jog(&s, &studio, None).await),
        forbidden("motion_locked")
    );
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/hold",
        Some(&studio),
        Some(json!({"confirm": true})),
    )
    .await;
    assert_eq!(refused((status, body)), forbidden("motion_locked"));
    let (status, body) = motion(&s, &studio, Method::GET, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (&body["required"], &body["unlocked"], &body["timeout_s"]),
        (&json!(true), &json!(false), &json!(300))
    );
    // a wrong password is refused and does not end the login
    let wrong = Some(json!({"password": "not the password"}));
    let answer = motion(&s, &studio, Method::POST, wrong).await;
    assert_eq!(refused(answer), forbidden("wrong_password"));
    assert_eq!(
        motion(&s, &studio, Method::GET, None).await.0,
        StatusCode::OK
    );

    let right = || Some(json!({"password": PASSWORD}));
    let (status, body) = motion(&s, &studio, Method::POST, right()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["unlocked"], json!(true), "{body}");
    // Studio holds the button as a phone does, also at its station
    assert_eq!(
        refused(jog(&s, &studio, None).await),
        forbidden("hold_required")
    );
    let hold = arm(&s, &studio, "c1").await;
    assert_eq!(beat(&s, &studio, &hold).await.0, StatusCode::OK);
    let (status, body) = jog(&s, &studio, Some(&hold)).await;
    assert_eq!(status, StatusCode::OK, "{body}");

    // locking lets the button go: it neither beats nor moves, also after the password is typed again
    assert_eq!(
        motion(&s, &studio, Method::DELETE, None).await.0,
        StatusCode::OK
    );
    assert_eq!(
        refused(beat(&s, &studio, &hold).await),
        forbidden("motion_locked")
    );
    assert_eq!(
        refused(jog(&s, &studio, Some(&hold)).await),
        forbidden("motion_locked")
    );
    assert_eq!(
        motion(&s, &studio, Method::POST, right()).await.0,
        StatusCode::OK
    );
    assert_eq!(
        refused(beat(&s, &studio, &hold).await),
        forbidden("hold_required")
    );

    // a login that only says `studio`, and a browser registered as a panel that says `studio`, are asked the same
    for token in [
        token_of(&s, "oper1", "studio", None).await,
        token_of(&s, "oper1", "studio", Some(&panel_key)).await,
    ] {
        assert_eq!(
            refused(jog(&s, &token, None).await),
            forbidden("motion_locked")
        );
    }
    // phones and panels are as before
    let (_, body) = motion(&s, &phone, Method::GET, None).await;
    assert_eq!(body["required"], json!(false), "{body}");
    let held = arm(&s, &phone, "c1").await;
    assert_eq!(jog(&s, &phone, Some(&held)).await.0, StatusCode::OK);
    let panel = token_of(&s, "oper1", "hmi", Some(&panel_key)).await;
    let (status, body) = jog(&s, &panel, None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

#[tokio::test]
async fn a_button_of_studio_that_stops_beating_ends() {
    let (s, _boss, _) = work_shop("station-web-beat", 150).await;
    let studio = token_of(&s, "oper1", "studio", None).await;
    let right = Some(json!({"password": PASSWORD}));
    assert_eq!(
        motion(&s, &studio, Method::POST, right).await.0,
        StatusCode::OK
    );
    let hold = arm(&s, &studio, "c1").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(
        refused(beat(&s, &studio, &hold).await),
        forbidden("hold_required")
    );
    assert_eq!(
        refused(jog(&s, &studio, Some(&hold)).await),
        forbidden("hold_required")
    );
}

/// A CNC and a laser machine of the simulator for the hold-to-run.
async fn work_shop(name: &str, deadman_ms: u64) -> (Server, String, String) {
    let s = common::server_with(name, |c| {
        c.phone_deadman_ms = deadman_ms;
        c.hand_motion_enabled = true;
    });
    let boss = admin(&s).await;
    add_user(&s, &boss, "oper1", "operator").await;
    for (id, plugin, settings) in [
        (
            "c1",
            "cnc",
            json!({"travel_x_mm": 100, "travel_y_mm": 100, "travel_z_mm": 50, "step_ms": 0, "jog_max_mm": 10}),
        ),
        (
            "l1",
            "laser",
            json!({"sim_rate": 0, "interlock_source": "simulator"}),
        ),
    ] {
        let (status, body) = common::call_as_the_file(
            &s,
            Method::POST,
            "/api/v1/work/machines",
            Some(&boss),
            Some(json!({"id": id, "name": id, "plugin": plugin, "settings": settings})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let phone = token_of(&s, "oper1", "android", None).await;
    (s, boss, phone)
}

async fn arm(s: &Server, token: &str, machine: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{machine}/hold"),
        Some(token),
        Some(json!({"confirm": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["hold"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn a_phone_jogs_and_fires_only_while_its_button_is_held() {
    let (s, _boss, phone) = work_shop("station-hold", 2000).await;
    let jog = json!({"axis": "x", "distance_mm": 5});
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/jog",
        Some(&phone),
        Some(jog.clone()),
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::FORBIDDEN, json!("hold_required"))
    );
    // the hold is asked for apart, with the confirmation of the person
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/hold",
        Some(&phone),
        Some(json!({"confirm": false})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let hold = arm(&s, &phone, "c1").await;
    let mut held = jog.clone();
    held["hold"] = json!(hold);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/jog",
        Some(&phone),
        Some(held.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/machines/c1/hold/{hold}/beat"),
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // the hold is of this machine and of this login only
    let other = token_of(&s, "oper1", "ios", None).await;
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/jog",
        Some(&other),
        Some(held.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let mut fire = json!({"power_pct": 1, "hold": hold});
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&phone),
        Some(fire.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    fire["hold"] = json!(arm(&s, &phone, "l1").await);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&phone),
        Some(fire),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // the finger leaves the button
    let (status, body) = call(
        &s,
        Method::DELETE,
        &format!("/api/v1/work/machines/c1/hold/{hold}"),
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/jog",
        Some(&phone),
        Some(held),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_hold_that_stops_beating_ends() {
    let (s, _boss, phone) = work_shop("station-beat", 150).await;
    let hold = arm(&s, &phone, "c1").await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/machines/c1/hold/{hold}/beat"),
        Some(&phone),
        None,
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::FORBIDDEN, json!("hold_required"))
    );
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/c1/jog",
        Some(&phone),
        Some(json!({"axis": "x", "distance_mm": 1, "hold": hold})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_laser_with_live_inputs_fires_only_on_a_fresh_reading_of_a_closed_enclosure() {
    let s = common::server_with("station-laser", |c| c.hand_motion_enabled = true);
    let boss = admin(&s).await;
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "l1", "name": "l1", "plugin": "laser", "settings": {"sim_rate": 0, "interlock_max_age_s": 0.3}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let fire = || json!({"power_pct": 1});
    // no reading yet: the enclosure counts as open, whatever the settings say
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&boss),
        Some(fire()),
    )
    .await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("enclosure_open")),
        "{body}"
    );
    let reading =
        |closed: bool| json!({"enclosure_closed": closed, "air_assist_on": true, "focused": true});
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/inputs",
        Some(&boss),
        Some(reading(false)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&boss),
        Some(fire()),
    )
    .await;
    assert_eq!(body["error"], "enclosure_open", "{status} {body}");
    call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/inputs",
        Some(&boss),
        Some(reading(true)),
    )
    .await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&boss),
        Some(fire()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/l1",
        Some(&boss),
        None,
    )
    .await;
    assert!(
        machine.to_string().contains("\"from\":\"reading\""),
        "{machine}"
    );
    // the reading grows old: open again
    tokio::time::sleep(Duration::from_millis(500)).await;
    let (_, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/test-fire",
        Some(&boss),
        Some(fire()),
    )
    .await;
    assert_eq!(body["error"], "enclosure_open", "{body}");
    // a reading that is not whole, or names something else, is refused; and only an administrator sends them
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/inputs",
        Some(&boss),
        Some(json!({"enclosure_closed": true})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    add_user(&s, &boss, "oper1", "operator").await;
    let oper = token_of(&s, "oper1", "studio", None).await;
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/laser/inputs",
        Some(&oper),
        Some(reading(true)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

async fn from(s: &Server, ip: &str) -> StatusCode {
    let addr = SocketAddr::new(ip.parse().unwrap(), 40000);
    let request = Request::builder()
        .method(Method::GET)
        .uri("/api/v1/health")
        .extension(ConnectInfo(addr))
        .body(Body::empty())
        .unwrap();
    s.app.clone().oneshot(request).await.unwrap().status()
}

#[tokio::test]
async fn plain_http_is_answered_only_on_a_private_network() {
    let s = common::server("station-plain");
    for ip in [
        "127.0.0.1",
        "10.1.2.3",
        "172.16.0.9",
        "10.20.30.40",
        "169.254.1.1",
        "100.64.0.1",
        "100.127.255.1",
        "::1",
        "fd00::1",
        "fe80::1",
    ] {
        assert_eq!(from(&s, ip).await, StatusCode::OK, "{ip}");
    }
    for ip in [
        "8.8.8.8",
        "100.128.0.1",
        "100.63.255.1",
        "172.32.0.1",
        "2001:db8::1",
    ] {
        assert_eq!(from(&s, ip).await, StatusCode::FORBIDDEN, "{ip}");
    }
    let open = common::server_with("station-plain-off", |c| c.plain_http_private_only = false);
    assert_eq!(from(&open, "8.8.8.8").await, StatusCode::OK);
}

#[tokio::test]
async fn every_answer_says_it_may_not_be_framed_or_sniffed() {
    let s = common::server("station-headers");
    let reply = send(&s, Method::GET, "/api/v1/health", None, &[], None, None).await;
    assert_eq!(reply.header("x-frame-options"), "DENY");
    assert_eq!(reply.header("x-content-type-options"), "nosniff");
    assert!(reply
        .header("content-security-policy")
        .contains("frame-ancestors 'none'"));
}
