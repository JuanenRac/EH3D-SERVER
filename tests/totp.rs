// =============================================================================
// EH3D-SERVER - tests/totp.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The optional second step of the login through the real router.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use eh3d_server::totp::{code_at, STEP_SECS};
use serde_json::{json, Value};

fn unbase32(text: &str) -> Vec<u8> {
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut held, mut bits, mut out) = (0u32, 0u32, Vec::new());
    for c in text.chars() {
        held = ((held << 5) | alphabet.find(c).unwrap() as u32) & 0xffff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    out
}

/// The code the app of the person shows `ahead` steps from now (one step ahead is still accepted, and is new after the present one was used).
fn app_code(secret: &str, ahead: u64) -> String {
    code_at(
        &unbase32(secret),
        eh3d_server::jobs::now() / STEP_SECS + ahead,
    )
}

async fn login(s: &Server, name: &str, password: &str, code: Option<&str>) -> (StatusCode, Value) {
    let mut body = json!({"name": name, "password": password});
    if let Some(c) = code {
        body["code"] = json!(c);
    }
    call(s, Method::POST, "/api/v1/login", None, Some(body)).await
}

/// Turns it on for the holder of `token`: the secret and the recovery codes.
async fn enable(s: &Server, token: &str, password: &str) -> (String, Vec<String>) {
    let (status, made) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/setup",
        Some(token),
        Some(json!({"password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let secret = made["secret"].as_str().unwrap().to_string();
    assert!(made["uri"].as_str().unwrap().contains(&secret));
    let (status, on) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/enable",
        Some(token),
        Some(json!({"code": app_code(&secret, 0)})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{on}");
    let codes = on["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect();
    (secret, codes)
}

#[tokio::test]
async fn off_by_default_and_once_on_the_login_asks_for_a_code_that_works_once() {
    let s = server("totp-login");
    let boss = admin(&s).await;
    let (status, state) = call(&s, Method::GET, "/api/v1/auth/totp", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(state, json!({"enabled": false, "recovery_left": 0}));
    let (status, _) = login(&s, "juan", "una-clave-larga", None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, other) = login(&s, "juan", "una-clave-larga", None).await;
    assert_eq!(status, StatusCode::OK);
    let other = other["token"].as_str().unwrap().to_string();
    let (secret, codes) = enable(&s, &boss, "una-clave-larga").await;
    assert_eq!(codes.len(), 10);
    // the other logins of the person ended, the one that turned it on did not
    let (status, _) = call(&s, Method::GET, "/api/v1/session", Some(&other), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(&s, Method::GET, "/api/v1/session", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);

    let (status, body) = login(&s, "juan", "una-clave-larga", None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("totp_required"))
    );
    // a wrong password says nothing about the second step
    let (_, body) = login(&s, "juan", "mala-clave-larga", None).await;
    assert_eq!(body["error"], "bad_credentials");
    // the code that turned it on is used
    let (_, body) = login(&s, "juan", "una-clave-larga", Some(&app_code(&secret, 0))).await;
    assert_eq!(body["error"], "totp_used");
    let next = app_code(&secret, 1);
    let (status, _) = login(&s, "juan", "una-clave-larga", Some(&next)).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = login(&s, "juan", "una-clave-larga", Some(&next)).await;
    assert_eq!(body["error"], "totp_used");
    // the single login of the applications asks the same
    let ask = json!({"name": "juan", "password": "una-clave-larga", "app": "android"});
    let (_, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(ask.clone()),
    )
    .await;
    assert_eq!(body["error"], "totp_required");
    let mut with = ask;
    with["code"] = json!(codes[0]);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(with.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // a recovery code is spent
    let (_, body) = call(&s, Method::POST, "/api/v1/auth/login", None, Some(with)).await;
    assert_eq!(body["error"], "totp_invalid");
    let (_, state) = call(&s, Method::GET, "/api/v1/auth/totp", Some(&boss), None).await;
    assert_eq!(state, json!({"enabled": true, "recovery_left": 9}));
}

#[tokio::test]
async fn wrong_codes_are_slowed_down_and_a_right_password_does_not_start_the_count_again() {
    let s = server("totp-rate");
    let boss = admin(&s).await;
    let (_, codes) = enable(&s, &boss, "una-clave-larga").await;
    for _ in 0..5 {
        let (status, body) =
            login(&s, "juan", "una-clave-larga", Some("zzzz-zzzz-zzzz-zzzz")).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::UNAUTHORIZED, Some("totp_invalid"))
        );
    }
    // even a good code waits
    let (status, body) = login(&s, "juan", "una-clave-larga", Some(&codes[0])).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::TOO_MANY_REQUESTS, Some("throttled"))
    );
}

#[tokio::test]
async fn a_station_key_and_a_token_of_a_program_keep_working() {
    let s = server("totp-station");
    let boss = admin(&s).await;
    let (status, station) = call(
        &s,
        Method::POST,
        "/api/v1/auth/stations",
        Some(&boss),
        Some(json!({"name": "panel", "app": "hmi"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{station}");
    let program = scoped_token(&s, &boss, "operator", &["machines:view"]).await;
    assert_eq!(station["login_without_code"], false);
    let tokens = scoped_token(&s, &boss, "admin", &["admin:tokens"]).await;
    let (secret, codes) = enable(&s, &boss, "una-clave-larga").await;
    let at_station = json!({"name": "juan", "password": "una-clave-larga", "app": "hmi", "station_key": station["key"]});
    // a station asks for the code like any other place until it is allowed not to
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(at_station.clone()),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::UNAUTHORIZED, Some("totp_required"))
    );
    let mut with_code = at_station.clone();
    with_code["code"] = json!(app_code(&secret, 1));
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(with_code),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["station"], true);
    let path = format!("/api/v1/auth/stations/{}", station["id"].as_str().unwrap());
    // a token of a program never lets a station skip the code
    let (status, _) = call(
        &s,
        Method::PUT,
        &path,
        Some(&tokens),
        Some(json!({"login_without_code": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, changed) = call(
        &s,
        Method::PUT,
        &path,
        Some(&boss),
        Some(json!({"login_without_code": true, "account_password": "una-clave-larga", "code": codes[0]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert_eq!(changed["login_without_code"], true);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(at_station),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let at = body["token"].as_str().unwrap().to_string();
    // switching it off closes the logins of the station
    let (status, changed) = call(
        &s,
        Method::PUT,
        &path,
        Some(&boss),
        Some(json!({"login_without_code": false})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{changed}");
    assert!(changed["closed"].as_u64().unwrap() >= 1, "{changed}");
    let (status, _) = call(&s, Method::GET, "/api/v1/session", Some(&at), None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let wrong = json!({"name": "juan", "password": "una-clave-larga", "app": "hmi", "station_key": "eh3dst_00"});
    let (_, body) = call(&s, Method::POST, "/api/v1/auth/login", None, Some(wrong)).await;
    assert_eq!(body["error"], "bad_credentials");
    let (status, _) = call(&s, Method::GET, "/api/v1/session", Some(&program), None).await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(&s, Method::GET, "/api/v1/auth/totp", Some(&program), None).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("forbidden"))
    );
}

#[tokio::test]
async fn a_person_turns_it_off_with_both_and_an_administrator_resets_it_for_another() {
    let s = server("totp-reset");
    let boss = admin(&s).await;
    let ana = user(&s, &boss, "ana", "operator").await;
    let (_, codes) = enable(&s, &ana, PASSWORD).await;
    let path = "/api/v1/auth/totp/disable";
    let (status, body) = call(
        &s,
        Method::POST,
        path,
        Some(&ana),
        Some(json!({"password": "mala", "code": codes[0]})),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("wrong_password"))
    );
    let (status, body) = call(
        &s,
        Method::POST,
        path,
        Some(&ana),
        Some(json!({"password": PASSWORD, "code": "000"})),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("totp_invalid"))
    );
    let (status, body) = call(
        &s,
        Method::POST,
        path,
        Some(&ana),
        Some(json!({"password": PASSWORD, "code": codes[0]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = login(&s, "ana", PASSWORD, None).await;
    assert_eq!(status, StatusCode::OK);

    enable(&s, &ana, PASSWORD).await;
    let (_, users) = call(&s, Method::GET, "/api/v1/users", Some(&boss), None).await;
    let shown = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == "ana")
        .unwrap();
    assert_eq!(shown["totp"], true);
    // not an operator, not a token of a program, not for oneself
    let (status, _) = call(
        &s,
        Method::DELETE,
        "/api/v1/users/ana/totp",
        Some(&ana),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let program = scoped_token(&s, &boss, "admin", &["admin:users"]).await;
    let (status, _) = call(
        &s,
        Method::DELETE,
        "/api/v1/users/ana/totp",
        Some(&program),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _) = call(
        &s,
        Method::DELETE,
        "/api/v1/users/juan/totp",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &s,
        Method::DELETE,
        "/api/v1/users/ana/totp",
        Some(&boss),
        Some(json!({"account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, _) = call(&s, Method::GET, "/api/v1/session", Some(&ana), None).await;
    assert_eq!(
        status,
        StatusCode::UNAUTHORIZED,
        "the logins of the reset user end"
    );
    let (status, _) = login(&s, "ana", PASSWORD, None).await;
    assert_eq!(status, StatusCode::OK);
    let (_, body) = call(
        &s,
        Method::DELETE,
        "/api/v1/users/ana/totp",
        Some(&boss),
        Some(json!({"account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(body["error"], "totp_not_enabled");
}

#[tokio::test]
async fn no_secret_and_no_code_reaches_the_audit_or_the_support_bundle() {
    let s = server("totp-quiet");
    let boss = admin(&s).await;
    let (secret, codes) = enable(&s, &boss, "una-clave-larga").await;
    let next = app_code(&secret, 1);
    login(&s, "juan", "una-clave-larga", Some(&next)).await;
    login(&s, "juan", "una-clave-larga", Some(&codes[0])).await;
    let (_, audit) = call(
        &s,
        Method::GET,
        "/api/v1/audit?limit=1000",
        Some(&boss),
        None,
    )
    .await;
    let bundle = send(
        &s,
        Method::GET,
        "/api/v1/system/support-bundle",
        Some(&boss),
        &[],
        None,
        None,
    )
    .await;
    assert_eq!(bundle.status, StatusCode::OK);
    let all = format!("{audit}{}", String::from_utf8_lossy(&bundle.bytes));
    assert!(all.contains("totp_enabled") && all.contains("totp_recovery_used"));
    assert!(!all.contains(&secret) && !all.contains(&next));
    assert!(codes.iter().all(|c| !all.contains(c.as_str())));
}

#[tokio::test]
async fn the_backup_is_switched_on_by_a_person_who_is_an_administrator() {
    let s = server("totp-backup-switch");
    let boss = admin(&s).await;
    let ask = json!({"password": "a long password", "confirm": "backup", "account_password": "una-clave-larga"});
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/system/backup",
        Some(&boss),
        Some(ask.clone()),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("backup_off"))
    );
    let on = json!({"key": "backup_enabled", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"});
    let ana = user(&s, &boss, "ana", "operator").await;
    let (status, _) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&ana),
        Some(on.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let program = scoped_token(&s, &boss, "admin", &["admin:policy"]).await;
    let (status, _) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&program),
        Some(on.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let unconfirmed = json!({"key": "backup_enabled", "value": true});
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(unconfirmed),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("weak_confirm_required"))
    );
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(on),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, state) = call(&s, Method::GET, "/api/v1/system/restore", Some(&boss), None).await;
    assert_eq!(state["enabled"], true);
    let made = send(
        &s,
        Method::POST,
        "/api/v1/system/backup",
        Some(&boss),
        &[],
        Some(ask.to_string().into_bytes()),
        Some("application/json"),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK);
    assert!(made.bytes.starts_with(b"EH3DBKUP"));
}

#[tokio::test]
async fn the_backup_asks_a_person_with_the_second_step_for_a_code() {
    let s = server("totp-backup-code");
    let boss = admin(&s).await;
    let (_, codes) = enable(&s, &boss, "una-clave-larga").await;
    let mut on = json!({"key": "backup_enabled", "value": true, "confirm_weak": true});
    let policy = "/api/v1/auth/policy";
    let (status, body) = call(&s, Method::PUT, policy, Some(&boss), Some(on.clone())).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_password_required"))
    );
    on["account_password"] = json!("una-clave-larga");
    let (status, body) = call(&s, Method::PUT, policy, Some(&boss), Some(on.clone())).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_code_required"))
    );
    on["code"] = json!(codes[0]);
    let (status, body) = call(&s, Method::PUT, policy, Some(&boss), Some(on)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let mut ask = json!({"password": "a long password", "confirm": "backup", "account_password": "una-clave-larga", "code": codes[0]});
    let backup = "/api/v1/system/backup";
    // a code works once
    let (status, body) = call(&s, Method::POST, backup, Some(&boss), Some(ask.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    ask["code"] = json!(codes[1]);
    let made = send(
        &s,
        Method::POST,
        backup,
        Some(&boss),
        &[],
        Some(ask.to_string().into_bytes()),
        Some("application/json"),
    )
    .await;
    assert_eq!(made.status, StatusCode::OK);
}
