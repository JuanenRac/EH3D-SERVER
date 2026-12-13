// =============================================================================
// EH3D-SERVER - tests/auth_cookie.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The "remember me" token kept in a cookie (`auth_remember_cookie`), end to end through the real router: off by default, what the cookie is made of, the conditions under
//! which a request counts by its cookie (the header of the client and the origin of the server), that the token in `Authorization` keeps working, and that signing out
//! takes the cookie away.

mod common;

use axum::http::{Method, StatusCode};
use common::{send, server, server_with, Reply, Server};
use serde_json::{json, Value};

const PASSWORD: &str = "una-clave-larga";

async fn make_admin(s: &Server) {
    let code = s
        .state
        .auth
        .lock()
        .unwrap()
        .setup_code()
        .unwrap()
        .to_string();
    let r = post(
        s,
        "/api/v1/setup",
        &[],
        json!({"code": code, "name": "juan", "password": PASSWORD}),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
}

async fn post(s: &Server, path: &str, headers: &[(&str, &str)], body: Value) -> Reply {
    send(
        s,
        Method::POST,
        path,
        None,
        headers,
        Some(body.to_string().into_bytes()),
        Some("application/json"),
    )
    .await
}

async fn login(s: &Server, headers: &[(&str, &str)]) -> Reply {
    post(
        s,
        "/api/v1/auth/login",
        headers,
        json!({"name": "juan", "password": PASSWORD, "app": "studio"}),
    )
    .await
}

const ASK: [(&str, &str); 2] = [("x-eh3d-remember", "1"), ("x-eh3d-client", "studio")];

/// The `name=value` part of the cookie a login set.
fn cookie_pair(r: &Reply) -> String {
    r.header("set-cookie")
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

async fn session_with(s: &Server, headers: &[(&str, &str)]) -> StatusCode {
    send(
        s,
        Method::GET,
        "/api/v1/auth/session",
        None,
        headers,
        None,
        None,
    )
    .await
    .status
}

#[tokio::test]
async fn the_cookie_is_off_by_default_and_a_request_that_asks_for_it_gets_none() {
    let s = server("cookie-off");
    make_admin(&s).await;
    let r = login(&s, &ASK).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.headers.get("set-cookie").is_none());
    assert!(r.json().get("cookie").is_none());
    // a cookie made up by a client counts for nothing while the switch is off
    let token = r.json()["token"].as_str().unwrap().to_string();
    let cookie = format!("eh3d_session={token}");
    assert_eq!(
        session_with(&s, &[("cookie", &cookie), ("x-eh3d-client", "studio")]).await,
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn a_sign_in_that_asks_gets_a_cookie_that_a_script_cannot_read_and_another_site_cannot_send()
{
    let s = server_with("cookie-on", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let r = login(&s, &ASK).await;
    assert_eq!(r.status, StatusCode::OK);
    let line = r.header("set-cookie");
    let token = r.json()["token"].as_str().unwrap().to_string();
    assert!(
        line.starts_with(&format!("eh3d_session={token};")),
        "{line}"
    );
    for part in ["HttpOnly", "SameSite=Strict", "Path=/api/", "Max-Age=43200"] {
        assert!(line.contains(part), "{part} in {line}");
    }
    // no TLS of its own: no Secure
    assert!(!line.contains("Secure"), "{line}");
    assert_eq!(r.json()["cookie"], true);
    // the token is still in the answer: the other clients and the tab use it
    assert!(!token.is_empty());
}

#[tokio::test]
async fn a_sign_in_that_does_not_ask_or_does_not_send_the_header_of_the_client_gets_no_cookie() {
    let s = server_with("cookie-asks", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let plain = login(&s, &[]).await;
    assert_eq!(plain.status, StatusCode::OK);
    assert!(plain.headers.get("set-cookie").is_none());
    let no_client = login(&s, &[("x-eh3d-remember", "1")]).await;
    assert!(no_client.headers.get("set-cookie").is_none());
    let wrong = login(
        &s,
        &[("x-eh3d-remember", "yes"), ("x-eh3d-client", "studio")],
    )
    .await;
    assert!(wrong.headers.get("set-cookie").is_none());
    // an origin that is not the server's gets none either
    let foreign = login(
        &s,
        &[
            ("x-eh3d-remember", "1"),
            ("x-eh3d-client", "studio"),
            ("host", "eh3d.example:8080"),
            ("origin", "https://evil.example"),
        ],
    )
    .await;
    assert!(foreign.headers.get("set-cookie").is_none());
}

#[tokio::test]
async fn a_request_counts_by_its_cookie_only_with_the_header_of_the_client_and_the_origin_of_the_server(
) {
    let s = server_with("cookie-use", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let cookie = cookie_pair(&login(&s, &ASK).await);
    assert!(cookie.starts_with("eh3d_session="));
    // with the header: it is the person
    assert_eq!(
        session_with(&s, &[("cookie", &cookie), ("x-eh3d-client", "studio")]).await,
        StatusCode::OK
    );
    // an origin that is the host of the request is the server's own page
    assert_eq!(
        session_with(
            &s,
            &[
                ("cookie", &cookie),
                ("x-eh3d-client", "studio"),
                ("host", "eh3d.example:8080"),
                ("origin", "http://eh3d.example:8080"),
            ]
        )
        .await,
        StatusCode::OK
    );
    // a page of another site (what a forged request is) is refused, with the header or not
    for origin in ["https://evil.example", "null", "http://eh3d.example:8081"] {
        assert_eq!(
            session_with(
                &s,
                &[
                    ("cookie", &cookie),
                    ("x-eh3d-client", "studio"),
                    ("host", "eh3d.example:8080"),
                    ("origin", origin),
                ]
            )
            .await,
            StatusCode::UNAUTHORIZED,
            "{origin}"
        );
    }
    // without the header of the client the cookie is not looked at
    assert_eq!(
        session_with(&s, &[("cookie", &cookie)]).await,
        StatusCode::UNAUTHORIZED
    );
    // a cookie that is not a login is no login
    assert_eq!(
        session_with(
            &s,
            &[
                ("cookie", "eh3d_session=eh3d_0000"),
                ("x-eh3d-client", "studio")
            ]
        )
        .await,
        StatusCode::UNAUTHORIZED
    );
    // among other cookies it is found
    let many = format!("a=1; {cookie}; b=2");
    assert_eq!(
        session_with(&s, &[("cookie", &many), ("x-eh3d-client", "studio")]).await,
        StatusCode::OK
    );
}

#[tokio::test]
async fn the_token_in_authorization_keeps_working_and_wins_over_the_cookie() {
    let s = server_with("cookie-bearer", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let r = login(&s, &ASK).await;
    let token = r.json()["token"].as_str().unwrap().to_string();
    let ok = send(
        &s,
        Method::GET,
        "/api/v1/auth/session",
        Some(&token),
        &[],
        None,
        None,
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
    // a wrong token in Authorization is not rescued by a good cookie
    let cookie = cookie_pair(&r);
    let bad = send(
        &s,
        Method::GET,
        "/api/v1/auth/session",
        Some("eh3d_nope"),
        &[("cookie", &cookie), ("x-eh3d-client", "studio")],
        None,
        None,
    )
    .await;
    assert_eq!(bad.status, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn signing_out_closes_the_login_and_takes_the_cookie_away() {
    let s = server_with("cookie-out", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let cookie = cookie_pair(&login(&s, &ASK).await);
    let out = send(
        &s,
        Method::POST,
        "/api/v1/auth/logout",
        None,
        &[("cookie", &cookie), ("x-eh3d-client", "studio")],
        None,
        None,
    )
    .await;
    assert_eq!(out.status, StatusCode::OK);
    let line = out.header("set-cookie");
    assert!(line.starts_with("eh3d_session=;"), "{line}");
    assert!(
        line.contains("Max-Age=0") && line.contains("HttpOnly"),
        "{line}"
    );
    assert_eq!(
        session_with(&s, &[("cookie", &cookie), ("x-eh3d-client", "studio")]).await,
        StatusCode::UNAUTHORIZED
    );
    // the first logout of the server takes it away too
    let again = cookie_pair(&login(&s, &ASK).await);
    let out = send(
        &s,
        Method::POST,
        "/api/v1/logout",
        None,
        &[("cookie", &again), ("x-eh3d-client", "studio")],
        None,
        None,
    )
    .await;
    assert_eq!(out.status, StatusCode::OK);
    assert!(out.header("set-cookie").contains("Max-Age=0"));
}

#[tokio::test]
async fn a_refresh_by_the_cookie_sets_it_again_for_the_time_that_is_left() {
    let s = server_with("cookie-refresh", |c| c.auth_remember_cookie = true);
    make_admin(&s).await;
    let cookie = cookie_pair(&login(&s, &ASK).await);
    let r = send(
        &s,
        Method::POST,
        "/api/v1/auth/refresh",
        None,
        &[("cookie", &cookie), ("x-eh3d-client", "studio")],
        None,
        None,
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.error());
    let line = r.header("set-cookie");
    assert!(
        line.starts_with(&cookie) && line.contains("Max-Age="),
        "{line}"
    );
}

#[tokio::test]
async fn the_cookie_is_secure_when_the_server_has_a_certificate_of_its_own() {
    let s = server_with("cookie-tls", |c| {
        c.auth_remember_cookie = true;
        c.tls_cert_file = Some(std::path::PathBuf::from("cert.pem"));
    });
    make_admin(&s).await;
    let line = login(&s, &ASK).await.header("set-cookie");
    assert!(line.ends_with("; Secure"), "{line}");
}
