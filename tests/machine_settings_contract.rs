// =============================================================================
// EH3D-SERVER - tests/machine_settings_contract.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The section `machine_settings` of the settings contract against the server that reads those settings: every plugin and key the server names is in the contract, and the
//! defaults, the ranges and the words of the contract are the ones a machine accepts. Nothing here is random: every value comes from the contract itself.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, server};
use eh3d_server::settings;
use serde_json::{json, Map, Value};

fn section() -> &'static Value {
    &settings::contract()["machine_settings"]
}

fn plugins() -> &'static [Value] {
    section()["plugins"].as_array().expect("a list of plugins")
}

/// What else a machine needs so that a value of one key is judged by itself and not by a rule that ties it to another key.
fn companions(plugin: &str, key: &str, value: &Value) -> Map<String, Value> {
    let extra = match (plugin, key) {
        ("laser", "grbl_link") if value == "tcp" => json!({"grbl_address": "127.0.0.1:23"}),
        ("bambu", "source") if value == "capture" => json!({"capture": "a.jsonl"}),
        ("pcb", "min_drill_mm") => json!({"max_drill_mm": 50}),
        ("pcb", "max_drill_mm") => json!({"min_drill_mm": 0.05}),
        ("printer3d", "preheat_default_hotend_c") => json!({"hotend_max_c": 450}),
        ("printer3d", "preheat_default_bed_c") => json!({"bed_max_c": 150}),
        // a limit under the default preheat asks for a preheat under it too
        ("printer3d", "hotend_max_c") => json!({"preheat_default_hotend_c": 0}),
        ("printer3d", "bed_max_c") => json!({"preheat_default_bed_c": 0}),
        _ => json!({}),
    };
    extra.as_object().cloned().unwrap_or_default()
}

#[tokio::test]
async fn every_setting_a_plugin_names_is_in_the_contract() {
    let s = server("machine-settings-keys");
    let boss = admin(&s).await;
    let (status, r) = call(&s, Method::GET, "/api/v1/plugins", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    let mut named = Vec::new();
    for p in r["plugins"].as_array().expect("plugins") {
        let Some(map) = p["capabilities"]["settings"].as_object() else {
            continue;
        };
        let kind = p["kind"].as_str().expect("kind").to_string();
        let entry = plugins()
            .iter()
            .find(|e| e["plugin"] == kind.as_str())
            .unwrap_or_else(|| panic!("the contract has no plugin {kind}"));
        let mut listed: Vec<&str> = entry["settings"]
            .as_array()
            .expect("settings")
            .iter()
            .map(|e| e["key"].as_str().expect("key"))
            .collect();
        let mut real: Vec<&str> = map.keys().map(String::as_str).collect();
        listed.sort_unstable();
        real.sort_unstable();
        assert_eq!(listed, real, "the settings of {kind}");
        named.push(kind);
    }
    assert_eq!(named.len(), plugins().len(), "{named:?}");
}

#[tokio::test]
async fn the_defaults_and_ranges_of_the_contract_are_the_ones_a_machine_takes() {
    let s = server("machine-settings-ranges");
    let boss = admin(&s).await;
    let mut n = 0;
    for p in plugins() {
        let plugin = p["plugin"].as_str().expect("plugin");
        for e in p["settings"].as_array().expect("settings") {
            let key = e["key"].as_str().expect("key");
            let mut good = Vec::new();
            let mut bad = Vec::new();
            if !e["default"].is_null() {
                good.push(e["default"].clone());
            }
            match e["type"].as_str().expect("type") {
                "number" | "integer" => {
                    let low = e["min"].as_f64().expect("min");
                    let high = e["max"].as_f64().expect("max");
                    good.push(e["min"].clone());
                    good.push(e["max"].clone());
                    bad.push(json!(low - 1.0));
                    bad.push(json!(high + 1.0));
                }
                "boolean" => {
                    good.extend([json!(true), json!(false)]);
                    bad.push(json!("yes"));
                }
                "enum" => {
                    good.extend(e["values"].as_array().expect("values").iter().cloned());
                    bad.push(json!("not-a-word-of-the-list"));
                }
                _ => {}
            }
            for (value, accepted) in good
                .iter()
                .map(|v| (v, true))
                .chain(bad.iter().map(|v| (v, false)))
            {
                n += 1;
                let mut chosen = companions(plugin, key, value);
                chosen.insert(key.to_string(), value.clone());
                let body = json!({"id": format!("m{n}"), "name": "M", "plugin": plugin, "settings": chosen});
                let (status, _) = call(
                    &s,
                    Method::POST,
                    "/api/v1/work/machines",
                    Some(&boss),
                    Some(body),
                )
                .await;
                if accepted {
                    assert_eq!(status, StatusCode::CREATED, "{plugin}.{key} = {value}");
                    let (gone, _) = call(
                        &s,
                        Method::DELETE,
                        &format!("/api/v1/work/machines/m{n}"),
                        Some(&boss),
                        None,
                    )
                    .await;
                    assert_eq!(gone, StatusCode::OK, "{plugin}.{key}");
                } else {
                    assert_ne!(status, StatusCode::CREATED, "{plugin}.{key} = {value}");
                }
            }
        }
    }
}
