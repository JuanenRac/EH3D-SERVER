// =============================================================================
// EH3D-SERVER - tests/bambu_orders.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The orders of the plugin `bambu` end to end through the real router: everything is off by default, each group has its own switch, every refusal has its stable code, the
//! ceilings can only be made stricter, nothing but the few orders exists, a heater is switched off by itself and every order is written in the audit. Only the simulated
//! printer takes orders: nothing here reaches a printer.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server_with, user, Server};
use eh3d_server::config::ServerConfig;
use serde_json::{json, Value};

const SWITCHES: [&str; 4] = [
    "bambu_write_enabled",
    "bambu_write_light_fan_enabled",
    "bambu_write_temperature_enabled",
    "bambu_write_print_enabled",
];

fn all_on(c: &mut ServerConfig) {
    c.bambu_write_enabled = true;
    c.bambu_write_light_fan_enabled = true;
    c.bambu_write_temperature_enabled = true;
    c.bambu_write_print_enabled = true;
    c.audit_file = true;
}

/// One order of each group, as it is accepted when everything is on.
fn orders() -> Vec<(&'static str, Value)> {
    vec![
        ("light", json!({"mode": "on", "confirm": true})),
        ("fan", json!({"percent": 40, "confirm": true})),
        (
            "temperature",
            json!({"heater": "bed", "target_c": 50, "seconds": 600, "confirm": true}),
        ),
        ("print", json!({"action": "pause", "confirm": true})),
    ]
}

async fn make(s: &Server, boss: &str, id: &str, settings: Value) {
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": "bambu", "settings": settings})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn send(
    s: &Server,
    token: Option<&str>,
    id: &str,
    route: &str,
    body: Value,
) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{id}/bambu/{route}"),
        token,
        Some(body),
    )
    .await
}

async fn detail(s: &Server, boss: &str, id: &str) -> Value {
    let (_, machine) = call(
        s,
        Method::GET,
        &format!("/api/v1/work/machines/{id}"),
        Some(boss),
        None,
    )
    .await;
    machine["detail"].clone()
}

fn error_of(answer: &(StatusCode, Value), status: u16, code: &str) {
    assert_eq!(
        (answer.0.as_u16(), answer.1["error"].as_str()),
        (status, Some(code)),
        "{}",
        answer.1
    );
}

fn ready() -> Value {
    json!({"enabled": true, "write": true})
}

#[tokio::test]
async fn everything_is_off_by_default() {
    let c = ServerConfig::default();
    assert!(!c.bambu_write_enabled);
    assert!(!c.bambu_write_light_fan_enabled);
    assert!(!c.bambu_write_temperature_enabled);
    assert!(!c.bambu_write_print_enabled);
    let s = server_with("bambu-orders-default", |_| {});
    let boss = admin(&s).await;
    make(&s, &boss, "b1", ready()).await;
    for (route, body) in orders() {
        error_of(
            &send(&s, Some(&boss), "b1", route, body).await,
            409,
            "bambu_write_off",
        );
    }
    let d = detail(&s, &boss, "b1").await;
    assert_eq!(d["writes"], "none");
    assert_eq!(d["read_only"], true);
    assert_eq!(d["open_groups"], json!([]));
    assert_eq!(d["orders"]["messages"], 0);
}

#[tokio::test]
async fn each_group_needs_the_general_switch_its_own_and_the_machine() {
    for (n, group) in [(1, 0), (2, 0), (3, 1), (4, 2)] {
        // the switch n alone is off: only its group is closed
        let s = server_with(&format!("bambu-orders-group{n}"), |c| {
            all_on(c);
            match n {
                1 => c.bambu_write_light_fan_enabled = false,
                2 => c.bambu_write_enabled = false,
                3 => c.bambu_write_temperature_enabled = false,
                _ => c.bambu_write_print_enabled = false,
            }
        });
        let boss = admin(&s).await;
        make(&s, &boss, "b1", ready()).await;
        for (i, (route, body)) in orders().into_iter().enumerate() {
            let answer = send(&s, Some(&boss), "b1", route, body).await;
            let closed = n == 2 || (i.saturating_sub(1) == group);
            if closed {
                error_of(&answer, 409, "bambu_write_off");
            } else {
                assert_eq!(answer.0, StatusCode::OK, "{n} {route}: {}", answer.1);
            }
        }
    }
    let s = server_with("bambu-orders-machine", all_on);
    let boss = admin(&s).await;
    make(&s, &boss, "none", json!({})).await;
    make(&s, &boss, "readonly", json!({"enabled": true})).await;
    make(&s, &boss, "notenabled", json!({"write": true})).await;
    for id in ["none", "readonly", "notenabled"] {
        for (route, body) in orders() {
            error_of(
                &send(&s, Some(&boss), id, route, body).await,
                409,
                "bambu_write_off",
            );
        }
    }
}

#[tokio::test]
async fn the_switches_are_on_the_security_page_and_ask_to_be_confirmed() {
    let s = server_with("bambu-orders-policy", |_| {});
    let boss = admin(&s).await;
    for key in SWITCHES {
        let put = |confirm: bool| {
            call(
                &s,
                Method::PUT,
                "/api/v1/auth/policy",
                Some(&boss),
                Some(
                    json!({"key": key, "value": true, "confirm_weak": confirm, "account_password": "una-clave-larga"}),
                ),
            )
        };
        error_of(&put(false).await, 409, "weak_confirm_required");
        assert_eq!(put(true).await.0, StatusCode::OK, "{key}");
    }
    make(&s, &boss, "b1", ready()).await;
    for (route, body) in orders() {
        let (status, answer) = send(&s, Some(&boss), "b1", route, body).await;
        assert_eq!(status, StatusCode::OK, "{route}: {answer}");
        assert_eq!(answer["sent"], true);
        assert_eq!(answer["evidence"], "simulator");
    }
}

#[tokio::test]
async fn the_messages_are_written_by_the_server_and_every_refusal_has_its_code() {
    let s = server_with("bambu-orders-messages", all_on);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    make(&s, &boss, "b1", ready()).await;
    let who = Some(operator.as_str());
    let (_, fan) = send(
        &s,
        who,
        "b1",
        "fan",
        json!({"percent": 40, "confirm": true}),
    )
    .await;
    assert_eq!(fan["message"]["print"]["command"], "gcode_line");
    assert_eq!(fan["message"]["print"]["param"], "M106 P1 S102\n");
    let (_, stop) = send(
        &s,
        who,
        "b1",
        "print",
        json!({"action": "stop", "confirm": true}),
    )
    .await;
    assert_eq!(stop["message"]["print"]["command"], "stop");
    let sent = detail(&s, &boss, "b1").await["orders"]["messages"].clone();
    assert_eq!(sent, 2);

    for (route, body) in orders() {
        let mut unconfirmed = body.clone();
        unconfirmed.as_object_mut().unwrap().remove("confirm");
        error_of(
            &send(&s, who, "b1", route, unconfirmed).await,
            409,
            "bambu_confirm_required",
        );
        let mut extra = body.clone();
        extra["gcode"] = json!("G28");
        error_of(
            &send(&s, who, "b1", route, extra).await,
            422,
            "bad_plugin_request",
        );
    }
    for (route, body, code) in [
        (
            "print",
            json!({"action": "start", "confirm": true}),
            "bad_plugin_request",
        ),
        (
            "print",
            json!({"action": "resume", "confirm": true}),
            "bad_plugin_request",
        ),
        (
            "fan",
            json!({"percent": "40\nG28", "confirm": true}),
            "bad_plugin_request",
        ),
        (
            "temperature",
            json!({"heater": "nozzle", "target_c": 301, "confirm": true}),
            "temperature_over_limit",
        ),
        (
            "temperature",
            json!({"heater": "bed", "target_c": 101, "confirm": true}),
            "temperature_over_limit",
        ),
        (
            "temperature",
            json!({"heater": "bed", "target_c": 50, "seconds": 1801, "confirm": true}),
            "bambu_heat_too_long",
        ),
    ] {
        error_of(&send(&s, who, "b1", route, body).await, 422, code);
    }
    // nothing that was refused reached the printer
    assert_eq!(detail(&s, &boss, "b1").await["orders"]["messages"], sent);
    // no other order has a route
    for route in ["start", "resume", "move", "extrude", "gcode", "upload"] {
        let (status, _) = send(&s, Some(&boss), "b1", route, json!({"confirm": true})).await;
        assert!(matches!(status.as_u16(), 404 | 405), "{route}: {status}");
    }
    // the audit has the orders given and the ones refused
    let audit = std::fs::read_to_string(s.dir.join("audit.jsonl")).unwrap();
    for text in [
        "bambu_order",
        "fan 40 %",
        "bambu_confirm_required",
        "temperature_over_limit",
        "oper1",
    ] {
        assert!(audit.contains(text), "{text}");
    }
}

#[tokio::test]
async fn the_ceilings_can_only_be_made_stricter() {
    let s = server_with("bambu-orders-limits", |c| {
        all_on(c);
        c.bambu_write_nozzle_max_c = 200;
        c.bambu_write_bed_max_c = 60;
    });
    let boss = admin(&s).await;
    make(
        &s,
        &boss,
        "b1",
        json!({"enabled": true, "write": true, "nozzle_max_c": 300, "bed_max_c": 40, "heat_max_s": 30}),
    )
    .await;
    let limits = detail(&s, &boss, "b1").await["limits"].clone();
    assert_eq!(
        limits,
        json!({"nozzle_max_c": 200, "bed_max_c": 40, "heat_max_s": 30})
    );
    let over = json!({"heater": "nozzle", "target_c": 201, "confirm": true});
    error_of(
        &send(&s, Some(&boss), "b1", "temperature", over).await,
        422,
        "temperature_over_limit",
    );
    for (key, higher) in [
        ("bambu_write_nozzle_max_c", 300),
        ("bambu_write_bed_max_c", 100),
        ("bambu_write_heat_max_s", 3600),
    ] {
        let answer = call(
            &s,
            Method::PUT,
            "/api/v1/settings/values",
            Some(&boss),
            Some(json!({"key": key, "value": higher})),
        )
        .await;
        assert_ne!(answer.0, StatusCode::OK, "{key}: {}", answer.1);
    }
}

#[tokio::test]
async fn the_roles_and_the_scopes_are_asked_for() {
    let s = server_with("bambu-orders-roles", all_on);
    let boss = admin(&s).await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    let looks = scoped_token(&s, &boss, "operator", &["machines:view"]).await;
    make(&s, &boss, "b1", ready()).await;
    for (route, body) in orders() {
        let (status, _) = send(&s, None, "b1", route, body.clone()).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{route}");
        error_of(
            &send(&s, Some(&viewer), "b1", route, body.clone()).await,
            403,
            "forbidden",
        );
        error_of(
            &send(&s, Some(&looks), "b1", route, body).await,
            403,
            "forbidden_scope",
        );
    }
}

#[tokio::test]
async fn a_capture_and_the_real_link_take_no_order() {
    let s = server_with("bambu-orders-source", all_on);
    let boss = admin(&s).await;
    make(
        &s,
        &boss,
        "cap",
        json!({"enabled": true, "write": true, "source": "capture", "capture": "x.json"}),
    )
    .await;
    make(
        &s,
        &boss,
        "net",
        json!({"enabled": true, "write": true, "source": "network"}),
    )
    .await;
    for (route, body) in orders() {
        error_of(
            &send(&s, Some(&boss), "cap", route, body.clone()).await,
            409,
            "bambu_write_no_link",
        );
        error_of(
            &send(&s, Some(&boss), "net", route, body).await,
            501,
            "bambu_network_pending",
        );
    }
    assert_eq!(detail(&s, &boss, "net").await["writes"], "none");
}

#[test]
fn the_ceilings_by_default_are_those_of_the_printers() {
    let c = ServerConfig::default();
    assert_eq!(
        (
            c.bambu_write_nozzle_max_c,
            c.bambu_write_bed_max_c,
            c.bambu_write_heat_max_s
        ),
        (300, 100, 1800)
    );
}

#[tokio::test]
async fn a_heater_that_waits_is_still_switched_off_after_a_restart_of_the_server() {
    let s = server_with("bambu-orders-restart", all_on);
    let boss = admin(&s).await;
    make(&s, &boss, "b1", ready()).await;
    let heat = json!({"heater": "bed", "target_c": 60, "seconds": 600, "confirm": true});
    let (status, answer) = send(&s, Some(&boss), "b1", "temperature", heat).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let kept = std::fs::read_to_string(s.dir.join("bambu-heat-off.json")).unwrap();
    assert!(kept.contains("b1") && kept.contains("bed"), "{kept}");
    // another server on the same data folder, as after a restart
    let mut cfg = ServerConfig {
        data_dir: s.dir.clone(),
        ..ServerConfig::default()
    };
    all_on(&mut cfg);
    let again = eh3d_server::state::AppState::open(cfg).unwrap();
    let detail = again.plugins.get("bambu").unwrap().detail(&again, "b1");
    assert_eq!(detail["orders"]["heat_off_pending"][0]["heater"], "bed");
}

#[tokio::test]
async fn a_heater_is_switched_off_by_itself() {
    let s = server_with("bambu-orders-off", all_on);
    let boss = admin(&s).await;
    make(&s, &boss, "b1", ready()).await;
    let heat = json!({"heater": "nozzle", "target_c": 200, "seconds": 1, "confirm": true});
    let (status, answer) = send(&s, Some(&boss), "b1", "temperature", heat).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["message"]["print"]["param"], "M104 S200\n");
    assert_eq!(answer["orders"]["heat_off_pending"][0]["heater"], "nozzle");
    // wait for the condition, with a generous ceiling for a slow runner
    let mut orders = Value::Null;
    for _ in 0..300 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        orders = detail(&s, &boss, "b1").await["orders"].clone();
        if orders["heat_off_pending"] == json!([]) {
            break;
        }
    }
    assert_eq!(orders["last_message"]["print"]["param"], "M104 S0\n");
    assert_eq!(orders["messages"], 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stop_of_every_machine_switches_the_heaters_off_too() {
    let hot = json!({"heater": "nozzle", "target_c": 200, "seconds": 600, "confirm": true});
    for print_on in [true, false] {
        let s = server_with(
            &format!("bambu-orders-stop-all-{print_on}"),
            |c: &mut ServerConfig| {
                all_on(c);
                c.bambu_write_print_enabled = print_on;
            },
        );
        let boss = admin(&s).await;
        make(&s, &boss, "b1", ready()).await;
        let (status, body) = send(&s, Some(&boss), "b1", "temperature", hot.clone()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let (status, report) = call(&s, Method::POST, "/api/v1/stop-all", Some(&boss), None).await;
        assert_eq!(status, StatusCode::OK, "{report}");
        let m = &report["machines"][0];
        let outcome = if print_on { "asked" } else { "refused" };
        assert_eq!(
            (m["asked"].as_str(), m["outcome"].as_str()),
            (Some("stop_job"), Some(outcome)),
            "{report}"
        );
        let orders = detail(&s, &boss, "b1").await["orders"].clone();
        assert_eq!(orders["heat_off_pending"], json!([]), "{orders}");
        assert_eq!(orders["last_message"]["print"]["param"], "M140 S0\n");
        assert_eq!(orders["messages"], if print_on { 4 } else { 3 });
    }
}
