// =============================================================================
// EH3D-SERVER - tests/printers_one_list.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The one list of the printers: the machines of the plugin `bambu` in `GET /api/v1/printers`, off by default, read only and without private data.
//! Everything here is simulated; nothing is connected to.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, server_with, Server};
use serde_json::{json, Value};

fn on(name: &str) -> Server {
    server_with(name, |c| {
        c.printers_enabled = true;
        c.bambu_read_enabled = true;
    })
}

async fn switch(s: &Server, boss: &str, value: bool) {
    let (status, body) = call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(json!({"key": "printers_machines_view", "value": value, "confirm_weak": true, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn list(s: &Server, token: &str) -> Value {
    let (status, body) = call(s, Method::GET, "/api/v1/printers", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn setup(s: &Server) -> String {
    let boss = admin(s).await;
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/printers",
        Some(&boss),
        Some(json!({"id": "p1", "name": "Listed", "family": "moonraker", "link": "sim"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    for id in ["p1", "b1"] {
        let (status, body) = common::call_as_the_file(
            s,
            Method::POST,
            "/api/v1/work/machines",
            Some(&boss),
            Some(json!({"id": id, "name": "Machine", "plugin": "bambu", "settings": {"enabled": true}})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    boss
}

#[tokio::test]
async fn with_the_switch_off_the_list_is_what_it_was() {
    let s = on("one-list-off");
    let boss = setup(&s).await;
    let doc = list(&s, &boss).await;
    assert_eq!(doc["printers"].as_array().unwrap().len(), 1, "{doc}");
    assert!(doc["printers"][0].get("origin").is_none(), "{doc}");
    let (status, _) = call(&s, Method::DELETE, "/api/v1/printers/b1", Some(&boss), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_machines_are_listed_read_only_without_private_data_and_never_merged() {
    let s = on("one-list-on");
    let boss = setup(&s).await;
    switch(&s, &boss, true).await;
    let doc = list(&s, &boss).await;
    let printers = doc["printers"].as_array().unwrap();
    let mut seen: Vec<(&str, &str)> = printers
        .iter()
        .map(|p| (p["origin"].as_str().unwrap(), p["id"].as_str().unwrap()))
        .collect();
    seen.sort_unstable();
    assert_eq!(seen, [("list", "p1"), ("machine", "b1"), ("machine", "p1")]);
    assert_eq!(printers.len(), 3, "{doc}");
    assert_eq!(doc["summary"]["registered"], 1);
    for p in printers.iter().filter(|p| p["origin"] == "machine") {
        for key in ["address", "serial", "fingerprint", "secret"] {
            assert_eq!(p[key], "", "{p}");
        }
        assert_eq!(p["machine"], p["id"]);
        // listing read nothing
        assert_eq!(p["health"], "unknown", "{p}");
        assert_eq!(p["status"], Value::Null);
        assert_eq!(p["control"], false);
    }

    // once the machine was read, the list shows what it said
    let (status, body) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/b1/state",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, one) = call(&s, Method::GET, "/api/v1/printers/b1", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["health"], "online", "{one}");
    assert_eq!(one["status"]["state"], body["state"]["state"]);

    // an entry of a machine is not changed through the list; the id of both means the one of the list
    let (status, refused) =
        call(&s, Method::DELETE, "/api/v1/printers/b1", Some(&boss), None).await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (status, refused) = call(
        &s,
        Method::PUT,
        "/api/v1/printers/b1",
        Some(&boss),
        Some(json!({"name": "x"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{refused}");
    let (_, listed) = call(&s, Method::GET, "/api/v1/printers/p1", Some(&boss), None).await;
    assert_eq!(listed["origin"], "list", "{listed}");
    let (status, _) = call(&s, Method::DELETE, "/api/v1/printers/p1", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);

    switch(&s, &boss, false).await;
    assert_eq!(list(&s, &boss).await["printers"], json!([]));
}
