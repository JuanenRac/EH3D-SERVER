// =============================================================================
// EH3D-SERVER - tests/machine_token_scopes.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The routes of a machine that set it going without a job (jog, test fire, heaters) and a token of a program: with `auth_start_needs_station` on, the token needs
//! `jobs:start` in its own list, as for starting a job. Simulators only.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server_with, Server};
use serde_json::{json, Value};

async fn token_without_scopes(s: &Server, boss: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/tokens",
        Some(boss),
        Some(json!({"name": "wide", "role": "operator", "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

fn moves() -> [(Method, &'static str, Value); 3] {
    [
        (
            Method::POST,
            "/api/v1/work/machines/c1/jog",
            json!({"axis": "x", "distance_mm": 1, "feed": 100}),
        ),
        (
            Method::POST,
            "/api/v1/work/machines/l1/laser/test-fire",
            json!({"power_pct": 1, "seconds": 0.1}),
        ),
        (
            Method::PUT,
            "/api/v1/work/machines/p1/temperatures",
            json!({"heater": "hotend", "target_c": 200}),
        ),
    ]
}

#[tokio::test]
async fn a_token_that_does_not_name_the_scope_moves_and_heats_nothing_while_the_switch_is_on() {
    for needs_station in [true, false] {
        let s = server_with(&format!("token-scopes-{needs_station}"), |c| {
            c.auth_start_needs_station = needs_station;
            c.hand_motion_enabled = true;
        });
        let boss = admin(&s).await;
        for (id, plugin, settings) in [
            ("c1", "cnc", json!({})),
            (
                "l1",
                "laser",
                json!({"interlock_source": "simulator", "sim_rate": 0}),
            ),
            ("p1", "printer3d", json!({})),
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
        let wide = token_without_scopes(&s, &boss).await;
        let named = scoped_token(&s, &boss, "operator", &["jobs:start"]).await;
        for (method, path, body) in moves() {
            let (status, answer) =
                call(&s, method.clone(), path, Some(&wide), Some(body.clone())).await;
            if needs_station {
                assert_eq!(
                    (status, answer["error"].as_str()),
                    (StatusCode::FORBIDDEN, Some("forbidden_scope")),
                    "{path}: {answer}"
                );
            } else {
                assert_eq!(status, StatusCode::OK, "{path}: {answer}");
            }
            let (status, answer) = call(&s, method, path, Some(&named), Some(body)).await;
            assert_eq!(status, StatusCode::OK, "{path}: {answer}");
        }
        // stopping needs no scope at all
        let (status, answer) = call(
            &s,
            Method::POST,
            "/api/v1/work/machines/c1/emergency-stop",
            Some(&wide),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{answer}");
    }
}
