// =============================================================================
// EH3D-SERVER - tests/account_actions.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Whoever makes a way into an account, or widens one, proves again who they are: the password of the login and, with the second step on, a code.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use eh3d_server::totp::{code_at, STEP_SECS};
use serde_json::{json, Value};

const BOSS: &str = "una-clave-larga";

/// The request is refused without the password and with a wrong one, and goes through with it. Gives the answer of the good one.
async fn asks(
    s: &Server,
    token: &str,
    method: Method,
    path: &str,
    body: Value,
    good: StatusCode,
) -> Value {
    let (status, answer) = call(s, method.clone(), path, Some(token), Some(body.clone())).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_password_required")),
        "{path}"
    );
    let mut with = body;
    with["account_password"] = json!("not-the-password");
    let (status, answer) = call(s, method.clone(), path, Some(token), Some(with.clone())).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("wrong_password")),
        "{path}"
    );
    with["account_password"] = json!(BOSS);
    let (status, answer) = call(s, method, path, Some(token), Some(with)).await;
    assert_eq!(status, good, "{path}: {answer}");
    answer
}

async fn role_of(s: &Server, boss: &str, name: &str) -> (String, bool) {
    let (_, users) = call(s, Method::GET, "/api/v1/users", Some(boss), None).await;
    let user = users
        .as_array()
        .unwrap()
        .iter()
        .find(|u| u["name"] == name)
        .cloned()
        .unwrap_or(Value::Null);
    (
        user["role"].as_str().unwrap_or("").to_string(),
        user["disabled"] == true,
    )
}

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

/// Turns the second step on for the holder of `token`: the recovery codes.
async fn enable(s: &Server, token: &str, password: &str) -> Vec<String> {
    let (status, made) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/setup",
        Some(token),
        Some(json!({"password": password})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let secret = unbase32(made["secret"].as_str().unwrap());
    let code = code_at(&secret, eh3d_server::jobs::now() / STEP_SECS);
    let (status, on) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/enable",
        Some(token),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{on}");
    on["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn making_a_user_asks_for_the_password_again() {
    let s = server("account-add-user");
    let boss = admin(&s).await;
    let body = json!({"name": "ana", "role": "operator", "password": PASSWORD});
    asks(
        &s,
        &boss,
        Method::POST,
        "/api/v1/users",
        body,
        StatusCode::OK,
    )
    .await;
    assert_eq!(role_of(&s, &boss, "ana").await.0, "operator");
}

#[tokio::test]
async fn a_password_a_higher_role_and_enabling_ask_and_taking_away_does_not() {
    let s = server("account-change-user");
    let boss = admin(&s).await;
    add_user(&s, &boss, "ana", "operator").await;
    let path = "/api/v1/users/ana";
    let put = |body: Value| call(&s, Method::PUT, path, Some(&boss), Some(body));
    // taking away, and saying again what already is, ask nothing
    for body in [
        json!({"role": "viewer"}),
        json!({"role": "viewer", "disabled": false}),
        json!({"disabled": true}),
    ] {
        let (status, answer) = put(body).await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
    asks(
        &s,
        &boss,
        Method::PUT,
        path,
        json!({"disabled": false}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(role_of(&s, &boss, "ana").await, ("viewer".into(), false));
    asks(
        &s,
        &boss,
        Method::PUT,
        path,
        json!({"role": "admin"}),
        StatusCode::OK,
    )
    .await;
    assert_eq!(role_of(&s, &boss, "ana").await.0, "admin");
    let body = json!({"password": "otra-clave-larga"});
    asks(&s, &boss, Method::PUT, path, body, StatusCode::OK).await;
    // the own account, by the route of the administrators, asks too
    let body = json!({"password": "otra-clave-del-jefe"});
    let (status, answer) = call(
        &s,
        Method::PUT,
        "/api/v1/users/juan",
        Some(&boss),
        Some(body),
    )
    .await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_password_required"))
    );
}

#[tokio::test]
async fn a_token_and_its_new_secret_ask_for_the_password_again() {
    let s = server("account-token");
    let boss = admin(&s).await;
    let body = json!({"name": "program", "role": "operator"});
    let made = asks(
        &s,
        &boss,
        Method::POST,
        "/api/v1/tokens",
        body,
        StatusCode::OK,
    )
    .await;
    let rotate = format!("/api/v1/tokens/{}/rotate", made["id"].as_str().unwrap());
    let new = asks(&s, &boss, Method::POST, &rotate, json!({}), StatusCode::OK).await;
    assert_ne!(new["token"], made["token"]);
    let (status, answer) = call(&s, Method::POST, &rotate, Some(&boss), None).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_password_required"))
    );
}

#[tokio::test]
async fn taking_the_second_step_off_somebody_asks_for_the_password_and_the_code() {
    let s = server("account-totp-reset");
    let boss = admin(&s).await;
    let ana = user(&s, &boss, "ana", "operator").await;
    enable(&s, &ana, PASSWORD).await;
    let path = "/api/v1/users/ana/totp";
    let codes = enable(&s, &boss, BOSS).await;
    let (status, answer) = call(&s, Method::DELETE, path, Some(&boss), None).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_password_required"))
    );
    let mut body = json!({"account_password": BOSS});
    let (_, answer) = call(&s, Method::DELETE, path, Some(&boss), Some(body.clone())).await;
    assert_eq!(answer["error"], "account_code_required");
    body["code"] = json!("000000");
    let (status, _) = call(&s, Method::DELETE, path, Some(&boss), Some(body.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    body["code"] = json!(codes[0]);
    let (status, answer) = call(&s, Method::DELETE, path, Some(&boss), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_person_with_the_second_step_changes_the_own_password_with_a_code() {
    let s = server("account-own-password");
    let boss = admin(&s).await;
    let ana = user(&s, &boss, "ana", "operator").await;
    let codes = enable(&s, &ana, PASSWORD).await;
    let path = "/api/v1/account";
    let mut body = json!({"old": PASSWORD, "new": "otra-clave-larga"});
    let (status, answer) = call(&s, Method::PUT, path, Some(&ana), Some(body.clone())).await;
    assert_eq!(
        (status, answer["error"].as_str()),
        (StatusCode::FORBIDDEN, Some("account_code_required"))
    );
    // a new password that is refused does not use the code up
    body["new"] = json!("corta");
    body["code"] = json!(codes[0]);
    let (_, answer) = call(&s, Method::PUT, path, Some(&ana), Some(body.clone())).await;
    assert_eq!(answer["error"], "weak_password");
    body["new"] = json!("otra-clave-larga");
    let (status, answer) = call(&s, Method::PUT, path, Some(&ana), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn a_station_that_skips_the_code_asks_for_the_password_again() {
    let s = server("account-station");
    let boss = admin(&s).await;
    // without the skip nothing is asked
    let body = json!({"name": "panel", "app": "hmi"});
    let (status, station) = call(
        &s,
        Method::POST,
        "/api/v1/auth/stations",
        Some(&boss),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{station}");
    let path = format!("/api/v1/auth/stations/{}", station["id"].as_str().unwrap());
    let body = json!({"login_without_code": true});
    asks(&s, &boss, Method::PUT, &path, body, StatusCode::OK).await;
    let body = json!({"login_without_code": false});
    let (status, _) = call(&s, Method::PUT, &path, Some(&boss), Some(body)).await;
    assert_eq!(status, StatusCode::OK);
    let body = json!({"name": "bench", "app": "studio", "login_without_code": true});
    asks(
        &s,
        &boss,
        Method::POST,
        "/api/v1/auth/stations",
        body,
        StatusCode::CREATED,
    )
    .await;
}

#[tokio::test]
async fn a_program_manages_accounts_only_after_a_person_switches_it_on() {
    let s = server_with("account-program", |c| c.token_default_days = 0);
    let boss = admin(&s).await;
    add_user(&s, &boss, "ana", "viewer").await;
    let body = json!({"name": "admin-program", "role": "admin", "account_password": BOSS});
    let (status, made) = call(&s, Method::POST, "/api/v1/tokens", Some(&boss), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let program = made["token"].as_str().unwrap().to_string();
    let rotate = format!("/api/v1/tokens/{}/rotate", made["id"].as_str().unwrap());
    let refused = [
        (
            Method::POST,
            "/api/v1/users".to_string(),
            json!({"name": "bob", "role": "viewer", "password": PASSWORD}),
        ),
        (
            Method::PUT,
            "/api/v1/users/ana".to_string(),
            json!({"role": "admin"}),
        ),
        (
            Method::PUT,
            "/api/v1/users/ana".to_string(),
            json!({"password": "otra-clave-larga"}),
        ),
        (
            Method::POST,
            "/api/v1/tokens".to_string(),
            json!({"name": "x", "role": "viewer"}),
        ),
        (Method::POST, rotate.clone(), json!({})),
    ];
    for (method, path, body) in &refused {
        let (status, answer) =
            call(&s, method.clone(), path, Some(&program), Some(body.clone())).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("forbidden")),
            "{path}"
        );
    }
    // taking away stays open to it
    let body = json!({"disabled": true});
    let (status, _) = call(
        &s,
        Method::PUT,
        "/api/v1/users/ana",
        Some(&program),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK);

    let on = json!({"key": "tokens_manage_accounts", "value": true, "confirm_weak": true});
    let policy = "/api/v1/auth/policy";
    let (status, _) = call(&s, Method::PUT, policy, Some(&program), Some(on.clone())).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    asks(&s, &boss, Method::PUT, policy, on, StatusCode::OK).await;
    for (method, path, body) in &refused {
        let (status, answer) =
            call(&s, method.clone(), path, Some(&program), Some(body.clone())).await;
        assert_eq!(status, StatusCode::OK, "{path}: {answer}");
    }
}

#[tokio::test]
async fn lowering_a_switch_of_security_asks_again_and_hardening_does_not() {
    let s = server("account-policy");
    let boss = admin(&s).await;
    let policy = "/api/v1/auth/policy";
    let program = scoped_token(&s, &boss, "admin", &["admin:policy"]).await;
    let put = |token: String, body: Value| {
        let s = &s;
        async move { call(s, Method::PUT, policy, Some(&token), Some(body)).await }
    };
    // stricter values are free, for a program too
    for (token, key, value) in [
        (&boss, "password_min_len", json!(14)),
        (&program, "auth_max_failures", json!(3)),
    ] {
        let (status, answer) = put(token.clone(), json!({"key": key, "value": value})).await;
        assert_eq!(status, StatusCode::OK, "{key}: {answer}");
    }
    // looser ones are not, whether or not they are still recommended ones
    let looser = [
        ("password_min_len", json!(12)),
        ("auth_max_failures", json!(5)),
        ("update_allow_unsigned", json!(true)),
        ("update_allow_upload", json!(true)),
        ("network_open", json!(true)),
        ("auth_lockout_s", json!(10)),
    ];
    for (key, value) in looser {
        let body = json!({"key": key, "value": value, "confirm_weak": true});
        let (status, answer) = put(boss.clone(), body.clone()).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("account_password_required")),
            "{key}"
        );
        let (status, answer) = put(program.clone(), body.clone()).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::FORBIDDEN, Some("forbidden")),
            "{key}"
        );
        let mut wrong = body.clone();
        wrong["account_password"] = json!("not-the-password");
        assert_eq!(put(boss.clone(), wrong).await.1["error"], "wrong_password");
        assert_ne!(
            s.state.policy.get().value(key),
            Some(value.clone()),
            "{key}"
        );
        let mut right = body;
        right["account_password"] = json!("una-clave-larga");
        let (status, answer) = put(boss.clone(), right).await;
        assert_eq!(status, StatusCode::OK, "{key}: {answer}");
    }
    // and back to the strict side with nothing asked
    let (status, answer) = put(boss, json!({"key": "network_open", "value": false})).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}
