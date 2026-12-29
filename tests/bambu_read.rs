// =============================================================================
// EH3D-SERVER - tests/bambu_read.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The plugin `bambu` end to end through the real router: machines that only READ the state of a Bambu Lab printer. What is checked here: the plugin is listed as read only and as a
//! simulator; it is off until the switch of the security page and the setting of the machine are on; a simulated print and the captures written below are read into the normalized
//! state (a complete report, a partial one, extra fields, values out of range, a cut file, an error of the health list, the AMS); the interval between two readings and the size
//! of a message can only be made stricter; nothing that would write to a printer is served (a job, an order, a route that does not exist for it); the roles; and the address, the
//! serial number and the access code of a printer, which are read from a file outside the repository, are in no answer, no contract and no document.
//!
//! The data here is made up. Nothing was read from a real printer.

mod common;

use std::path::PathBuf;
use std::sync::OnceLock;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server_with, user, Server};
use eh3d_server::bambu_source::{ENV_CAPTURE_DIR, ENV_PRINTERS_FILE};
use eh3d_server::settings_write::{TIGHTEN_ONLY, WRITABLE};
use serde_json::{json, Value};

/// What the private file of the printers holds in these tests (made up; none of it may be seen anywhere).
const PRIVATE_A: &str = "bambu-test-host.invalid";
const PRIVATE_B: &str = "TESTSERIAL0099";
const PRIVATE_C: &str = "test-only-xq93";

/// A complete report, written by hand, on one line.
const FULL: &str = concat!(
    r#"{"print":{"command":"push_status","msg":0,"sequence_id":"2014","gcode_state":"RUNNING","subtask_name":"cube_20mm","#,
    r#""mc_percent":42,"mc_remaining_time":37,"layer_num":120,"total_layer_num":300,"nozzle_temper":219.8,"nozzle_target_temper":220,"#,
    r#""bed_temper":59.9,"bed_target_temper":60,"chamber_temper":31,"nozzle_diameter":"0.4","spd_lvl":2,"cooling_fan_speed":"15","#,
    r#""big_fan1_speed":"7","big_fan2_speed":"0","wifi_signal":"-52dBm","print_error":0,"lights_report":[{"node":"chamber_light","mode":"on"}],"#,
    r#""hms":[{"attr":201327360,"code":196609}],"ams":{"ams":[{"id":"0","humidity":"4","temp":"24.5","tray":["#,
    r#"{"id":"0","tray_type":"PLA","tray_color":"ff8800ff","remain":80},{"id":"1","tray_type":"PETG","remain":-1}]}],"tray_now":"1"}}}"#
);

/// The captures: file name and text.
fn captures() -> Vec<(&'static str, String)> {
    vec![
        ("full.json", format!("[{FULL}]")),
        (
            "partial.jsonl",
            format!(
                "{FULL}\n{}\n{}\n",
                r#"{"print":{"mc_percent":43,"layer_num":125,"nozzle_temper":220.1}}"#,
                r#"{"info":{"command":"get_version"}}"#
            ),
        ),
        (
            "extra.json",
            r#"{"messages":[{"print":{"gcode_state":"IDLE","nozzle_temper":25,"brand_new_field":{"a":[1,2]},"another":true}}]}"#.to_string(),
        ),
        (
            "range.json",
            r#"[{"print":{"gcode_state":"RUNNING","nozzle_temper":9999,"mc_percent":55,"layer_num":-4,"wifi_signal":12}}]"#.to_string(),
        ),
        (
            "cut.json",
            r#"[{"print":{"gcode_state":"RUNNING","mc_perc"#.to_string(),
        ),
        (
            "hms.json",
            r#"[{"print":{"gcode_state":"FAILED","print_error":65541,"hms":[{"attr":201327360,"code":65537},{"attr":1,"code":262145}]}}]"#.to_string(),
        ),
        (
            "ams.json",
            r#"[{"print":{"ams":{"ams":[{"id":"0","humidity":"3","tray":[{"id":"0","tray_type":"PLA","tray_color":"FFFFFF","remain":100},{"id":"3","tray_type":"ABS","remain":20}]},{"id":"1","humidity":"5"}],"tray_now":"254"}}}]"#.to_string(),
        ),
        (
            "big.jsonl",
            format!(
                "{{\"print\":{{\"subtask_name\":\"{}\"}}}}\n{}\n",
                "n".repeat(2000),
                r#"{"print":{"gcode_state":"RUNNING","mc_percent":10}}"#
            ),
        ),
    ]
}

/// The folder of the captures and the file of the private data, made once for the whole process: the environment is the process's.
fn folder() -> &'static PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!("eh3d-bambu-read-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in captures() {
            std::fs::write(dir.join(name), text).unwrap();
        }
        let private_file_text = format!(
            r#"{{"printers":{{"a1-test":{{"host":"{PRIVATE_A}","serial":"{PRIVATE_B}","access_code":"{PRIVATE_C}"}}}}}}"#
        );
        let private_file = dir.join("printers.json");
        std::fs::write(&private_file, private_file_text).unwrap();
        std::env::set_var(ENV_CAPTURE_DIR, &dir);
        std::env::set_var(ENV_PRINTERS_FILE, &private_file);
        dir
    })
}

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn doc(name: &str) -> String {
    std::fs::read_to_string(root().join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

/// A server whose reader of Bambu machines is on.
fn on(name: &str) -> Server {
    folder();
    server_with(name, |c| c.bambu_read_enabled = true)
}

async fn make(s: &Server, boss: &str, id: &str, settings: Value) -> (StatusCode, Value) {
    common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": "bambu", "settings": settings})),
    )
    .await
}

async fn change(s: &Server, boss: &str, id: &str, settings: Value) -> (StatusCode, Value) {
    common::call_as_the_file(
        s,
        Method::PUT,
        &format!("/api/v1/work/machines/{id}"),
        Some(boss),
        Some(json!({"settings": settings})),
    )
    .await
}

async fn state(s: &Server, token: Option<&str>, id: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::GET,
        &format!("/api/v1/work/machines/{id}/state"),
        token,
        None,
    )
    .await
}

/// A machine that reads, and its first reading.
async fn read(s: &Server, boss: &str, id: &str, settings: Value) -> Value {
    let (status, body) = make(s, boss, id, settings).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, body) = state(s, Some(boss), id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

/// Turns the switch of the security page on or off.
async fn policy_put(s: &Server, boss: &str, value: bool, confirm: bool) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(json!({"key": "bambu_read_enabled", "value": value, "confirm_weak": confirm, "account_password": "una-clave-larga"})),
    )
    .await
}

/// Asks to write a setting of `server.cfg`.
async fn values_put(s: &Server, boss: &str, key: &str, value: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/settings/values",
        Some(boss),
        Some(json!({"key": key, "value": value})),
    )
    .await
}

fn captured(file: &str) -> Value {
    json!({"enabled": true, "source": "capture", "capture": file})
}

fn error_of(answer: &(StatusCode, Value), status: u16, code: &str) {
    assert_eq!(
        (answer.0.as_u16(), answer.1["error"].as_str()),
        (status, Some(code)),
        "{}",
        answer.1
    );
}

#[tokio::test]
async fn the_plugin_is_listed_as_read_only_and_as_a_simulator_that_takes_no_request() {
    folder();
    let s = server_with("bambu-list", |_| {});
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let (status, plugins) = call(&s, Method::GET, "/api/v1/plugins", Some(&operator), None).await;
    assert_eq!(status, StatusCode::OK);
    let p = plugins["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["kind"] == "bambu")
        .expect("the plugin is listed");
    assert_eq!(p["manages_machines"], true);
    let caps = &p["capabilities"];
    assert_eq!(caps["writes"], "limited");
    assert_eq!(caps["writes_default"], "off");
    assert_eq!(caps["read_only"], false);
    assert_eq!(caps["requests"], json!([]));
    assert_eq!(caps["evidence"], "simulator");
    assert_eq!(caps["network"], "read_only");
    assert_eq!(caps["state_schema"], "eh3d.bambu.state/1");
    assert_eq!(caps["routes"][0]["path"], "state");
    assert_eq!(caps["routes"][0]["method"], "GET");
    // the settings it takes: no address, no serial number, no access code
    let keys: Vec<&str> = caps["settings"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    for key in [
        "enabled",
        "source",
        "capture",
        "seed",
        "steps",
        "min_interval_s",
        "max_message_kb",
    ] {
        assert!(keys.contains(&key), "{key}");
    }
    for key in &keys {
        for forbidden in [
            "host",
            "serial",
            "access",
            "code",
            "password",
            "token",
            "key",
            "secret",
            "fingerprint",
        ] {
            assert!(!key.contains(forbidden), "{key}");
        }
    }
    // a machine says it is a simulator that only reads
    let (status, _) = make(&s, &boss, "b1", json!({})).await;
    assert_eq!(status, StatusCode::CREATED);
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/b1",
        Some(&operator),
        None,
    )
    .await;
    assert_eq!(machine["plugin"], "bambu");
    assert_eq!(machine["state"], "idle");
    assert_eq!(machine["detail"]["evidence"], "simulator");
    assert_eq!(machine["detail"]["simulator_only"], true);
    assert_eq!(machine["detail"]["read_only"], true);
    assert_eq!(machine["detail"]["writes"], "none");
    assert_eq!(machine["detail"]["enabled"], false);
    assert_eq!(machine["detail"]["reader_on"], false);
    assert_eq!(machine["detail"]["network"], "off");
    assert_eq!(machine["detail"]["access"]["configured"], false);
}

#[tokio::test]
async fn it_is_off_until_the_switch_of_the_server_and_the_setting_of_the_machine_are_on() {
    folder();
    let s = server_with("bambu-off", |_| {});
    let boss = admin(&s).await;
    let (status, policy) = call(&s, Method::GET, "/api/v1/auth/policy", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    let switch = policy["switches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["key"] == "bambu_read_enabled")
        .cloned()
        .expect("the switch is on the security page");
    assert_eq!(
        (switch["value"].clone(), switch["safe"].clone()),
        (json!(false), json!(true))
    );
    assert!(policy["editable"]
        .as_array()
        .unwrap()
        .contains(&json!("bambu_read_enabled")));
    assert!(!policy["restart_required"]
        .as_array()
        .unwrap()
        .contains(&json!("bambu_read_enabled")));
    assert_eq!(
        make(&s, &boss, "b1", json!({})).await.0,
        StatusCode::CREATED
    );
    // both off: the server's switch
    let answer = state(&s, Some(&boss), "b1").await;
    error_of(&answer, 409, "bambu_off");
    assert!(answer.1["detail"]
        .as_str()
        .unwrap()
        .contains("bambu_read_enabled"));
    // turning the switch on needs the confirmation, and the machine is still off
    error_of(
        &policy_put(&s, &boss, true, false).await,
        409,
        "weak_confirm_required",
    );
    assert_eq!(policy_put(&s, &boss, true, true).await.0, StatusCode::OK);
    let answer = state(&s, Some(&boss), "b1").await;
    error_of(&answer, 409, "bambu_off");
    assert!(answer.1["detail"].as_str().unwrap().contains("enabled"));
    // the machine on: it reads, at once
    assert_eq!(
        change(&s, &boss, "b1", json!({"enabled": true})).await.0,
        StatusCode::OK
    );
    let (status, body) = state(&s, Some(&boss), "b1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["machine"], "b1");
    // the switch off again: no confirmation, and it stops at once
    assert_eq!(policy_put(&s, &boss, false, false).await.0, StatusCode::OK);
    error_of(&state(&s, Some(&boss), "b1").await, 409, "bambu_off");
}

#[tokio::test]
async fn a_simulated_print_is_read_at_the_pace_of_the_interval_and_the_same_seed_gives_the_same_state(
) {
    let s = server_with("bambu-sim", |c| {
        c.bambu_read_enabled = true;
        c.bambu_read_min_interval_s = 60;
    });
    folder();
    let boss = admin(&s).await;
    let first = read(
        &s,
        &boss,
        "b1",
        json!({"enabled": true, "seed": 3, "steps": 20}),
    )
    .await;
    assert_eq!(first["fresh"], true);
    assert_eq!(first["evidence"], "simulator");
    assert_eq!(first["source"], "simulated");
    assert_eq!(first["health"], "ok");
    assert_eq!(first["read_only"], true);
    assert_eq!(first["writes"], "none");
    assert_eq!(first["read"]["pulls"], 1);
    assert_eq!(first["read"]["messages"], 8);
    assert_eq!(first["read"]["failed"], 0);
    let doc = &first["state"];
    assert_eq!(doc["schema"], "eh3d.bambu.state/1");
    assert_eq!(doc["state"], "printing");
    assert_eq!(doc["job"]["name"], "simulated_part");
    assert_eq!(doc["job"]["layers"], 200);
    assert_eq!(doc["temperatures"][0]["name"], "nozzle");
    assert_eq!(doc["temperatures"][0]["target_c"], 220.0);
    assert_eq!(doc["ams"]["units"][0]["trays"][0]["material"], "PLA");
    // a second reading at once: the floor of the server is a minute, so nothing is taken
    let (status, again) = state(&s, Some(&boss), "b1").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(again["fresh"], false);
    assert_eq!(again["read"]["pulls"], 1);
    assert_eq!(again["state"], first["state"]);
    let next = again["next_read_in_s"].as_u64().unwrap();
    assert!((1..=60).contains(&next), "{next}");
    // the machine asked for one second, the server's floor wins
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/b1",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(machine["detail"]["min_interval_s"], 60);
    assert_eq!(machine["detail"]["max_message_kb"], 256);
    assert_eq!(machine["detail"]["reader_on"], true);
    // another machine with the same seed has the same print
    let other = read(
        &s,
        &boss,
        "b2",
        json!({"enabled": true, "seed": 3, "steps": 20}),
    )
    .await;
    assert_eq!(other["state"], first["state"]);
    let different = read(
        &s,
        &boss,
        "b3",
        json!({"enabled": true, "seed": 4, "steps": 20}),
    )
    .await;
    assert_ne!(different["state"], first["state"]);
    // settings that change the source start again, and read at once
    assert_eq!(
        change(
            &s,
            &boss,
            "b1",
            json!({"enabled": true, "seed": 4, "steps": 20})
        )
        .await
        .0,
        StatusCode::OK
    );
    let (_, restarted) = state(&s, Some(&boss), "b1").await;
    assert_eq!(restarted["fresh"], true);
    assert_eq!(restarted["read"]["pulls"], 1);
    assert_eq!(restarted["state"], different["state"]);
}

#[tokio::test]
async fn the_roles_the_scopes_and_the_creation_of_machines_are_those_of_the_other_plugins() {
    let s = on("bambu-roles");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let viewer = user(&s, &boss, "vera", "viewer").await;
    assert_eq!(
        make(&s, &boss, "b1", json!({"enabled": true})).await.0,
        StatusCode::CREATED
    );
    // nobody logged in
    assert_eq!(state(&s, None, "b1").await.0, StatusCode::UNAUTHORIZED);
    // a viewer reads; a token that does not have the scope does not
    assert_eq!(state(&s, Some(&viewer), "b1").await.0, StatusCode::OK);
    assert_eq!(state(&s, Some(&operator), "b1").await.0, StatusCode::OK);
    let narrow = scoped_token(&s, &boss, "viewer", &["jobs:prepare"]).await;
    assert_eq!(
        state(&s, Some(&narrow), "b1").await.0,
        StatusCode::FORBIDDEN
    );
    // only an administrator makes, changes or removes the machines
    for token in [&operator, &viewer] {
        assert_eq!(
            make(&s, token, "b9", json!({})).await.0,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            change(&s, token, "b1", json!({"enabled": false})).await.0,
            StatusCode::FORBIDDEN
        );
        let (status, _) = call(
            &s,
            Method::DELETE,
            "/api/v1/work/machines/b1",
            Some(token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }
    // a machine that is not there, and one of another plugin
    error_of(
        &state(&s, Some(&boss), "nope").await,
        404,
        "unknown_machine",
    );
    let (status, _) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "d1", "name": "d1", "plugin": "demo"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    error_of(&state(&s, Some(&boss), "d1").await, 501, "not_supported");
}

#[tokio::test]
async fn nothing_that_would_write_to_a_printer_is_served() {
    let s = on("bambu-readonly");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    assert_eq!(
        make(&s, &boss, "b1", json!({"enabled": true})).await.0,
        StatusCode::CREATED
    );
    // a job of any kind is refused with its own code, to an operator and to the administrator
    for token in [&operator, &boss] {
        for request in [
            json!({"kind": "print", "text": "G28\nM104 S200"}),
            json!({"kind": "preheat", "hotend_c": 200}),
            json!({"kind": "gcode", "text": "M106 S255"}),
            json!({"kind": "light", "on": true}),
            json!({}),
        ] {
            let answer = call(
                &s,
                Method::POST,
                "/api/v1/work/jobs",
                Some(token),
                Some(json!({"machine": "b1", "request": request, "app": "studio"})),
            )
            .await;
            error_of(&answer, 405, "bambu_read_only");
        }
    }
    // the routes of the other plugins do not exist for it
    for (method, route) in [
        (Method::POST, "emergency-stop"),
        (Method::POST, "release"),
        (Method::PUT, "temperatures"),
        (Method::GET, "temperatures"),
        (Method::GET, "layer"),
        (Method::POST, "jog"),
        (Method::POST, "laser/test-fire"),
        (Method::POST, "laser/release"),
        (Method::PUT, "feeders"),
        (Method::GET, "position"),
        (Method::GET, "compat/moonraker"),
        (Method::POST, "state"),
        (Method::PUT, "state"),
        (Method::DELETE, "state"),
    ] {
        let (status, body) = call(
            &s,
            method.clone(),
            &format!("/api/v1/work/machines/b1/{route}"),
            Some(&boss),
            Some(json!({})),
        )
        .await;
        assert!(
            status.as_u16() == 405 || status.as_u16() == 501,
            "{method} {route}: {status} {body}"
        );
    }
    // nor a key for the compatibility routes of Moonraker
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/b1/compat/key",
        Some(&boss),
        Some(json!({"write": true})),
    )
    .await;
    assert_eq!(status.as_u16(), 501, "{body}");
    // and the machine is as it was
    let (status, body) = state(&s, Some(&boss), "b1").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["writes"], "none");
    let (_, jobs) = call(&s, Method::GET, "/api/v1/work/jobs", Some(&boss), None).await;
    assert_eq!(jobs["jobs"].as_array().map_or(0, Vec::len), 0, "{jobs}");
}

#[tokio::test]
async fn the_settings_of_a_machine_cannot_carry_an_address_a_serial_number_or_an_access_code() {
    let s = on("bambu-settings");
    let boss = admin(&s).await;
    for bad in [
        json!({"host": PRIVATE_A}),
        json!({"serial": PRIVATE_B}),
        json!({"access_code": PRIVATE_C}),
        json!({"api_key": PRIVATE_C}),
        json!({"fingerprint": "ab".repeat(32)}),
        json!({"connection": {"kind": "bambu_lan", "host": PRIVATE_A, "serial": PRIVATE_B, "api_key": PRIVATE_C}}),
        json!({"source": "usb"}),
        json!({"source": "capture"}),
        json!({"capture": "../printers.json"}),
        json!({"capture": "/etc/passwd"}),
        json!({"capture": "CON"}),
        json!({"seed": -1}),
        json!({"steps": 0}),
        json!({"steps": 100000}),
        json!({"min_interval_s": 0}),
        json!({"max_message_kb": 0}),
        json!({"max_message_kb": 1025}),
        json!({"enabled": "yes"}),
    ] {
        let answer = make(&s, &boss, "bx", bad.clone()).await;
        error_of(&answer, 422, "bad_plugin_request");
        let text = answer.1.to_string();
        for private in [PRIVATE_A, PRIVATE_B, PRIVATE_C] {
            assert!(!text.contains(private), "{bad}: {text}");
        }
    }
    // a machine that is made is not changed to one of them either
    assert_eq!(
        make(&s, &boss, "b1", json!({})).await.0,
        StatusCode::CREATED
    );
    error_of(
        &change(&s, &boss, "b1", json!({"access_code": PRIVATE_C})).await,
        422,
        "bad_plugin_request",
    );
    // and what a machine shows of its settings is what it was given
    let (_, shown) = call(&s, Method::GET, "/api/v1/work/machines", Some(&boss), None).await;
    assert!(!shown.to_string().contains(PRIVATE_C));
}

#[tokio::test]
async fn a_capture_is_replayed_into_the_state_a_complete_one_a_partial_one_and_extra_fields() {
    let s = on("bambu-capture");
    let boss = admin(&s).await;
    let full = read(&s, &boss, "c1", captured("full.json")).await;
    assert_eq!(full["evidence"], "capture");
    assert_eq!(full["source"], "capture");
    assert_eq!(full["health"], "ended");
    assert_eq!(full["read"]["messages"], 1);
    assert_eq!(full["read"]["reports"], 1);
    assert_eq!(full["read"]["failed"], 0);
    assert_eq!(full["read"]["dropped_fields"], 0);
    let st = &full["state"];
    assert_eq!(st["state"], "printing");
    assert_eq!(st["raw_state"], "RUNNING");
    assert_eq!(st["job"]["name"], "cube_20mm");
    assert_eq!(st["job"]["progress_pct"], 42.0);
    assert_eq!(st["job"]["layer"], 120);
    assert_eq!(st["job"]["layers"], 300);
    assert_eq!(st["job"]["remaining_s"], 2220);
    assert_eq!(st["temperatures"][0]["current_c"], 219.8);
    assert_eq!(st["temperatures"][1]["target_c"], 60.0);
    assert_eq!(st["temperatures"][2]["name"], "chamber");
    assert_eq!(st["nozzle_diameter_mm"], 0.4);
    assert_eq!(st["fans"]["part_pct"], 100);
    assert_eq!(st["fans"]["aux_pct"], 47);
    assert_eq!(st["wifi_dbm"], -52);
    assert_eq!(st["lights"][0]["node"], "chamber_light");
    assert_eq!(st["ams"]["units"][0]["humidity_level"], 4);
    assert_eq!(st["ams"]["units"][0]["trays"][0]["color"], "FF8800FF");
    assert!(st["ams"]["units"][0]["trays"][1]["remain_pct"].is_null());
    assert_eq!(
        st["ams"]["active_tray"],
        json!({"kind": "slot", "unit": 0, "slot": 1})
    );
    assert_eq!(st["alerts"][0]["code"], "HMS_0C00_0300_0003_0001");
    assert_eq!(st["alerts"][0]["severity"], "warning");

    // a partial report changes only what it says, and a message that is not a report changes nothing
    let partial = read(&s, &boss, "c2", captured("partial.jsonl")).await;
    assert_eq!(partial["read"]["messages"], 3);
    assert_eq!(partial["read"]["reports"], 2);
    assert_eq!(partial["state"]["job"]["progress_pct"], 43.0);
    assert_eq!(partial["state"]["job"]["layer"], 125);
    assert_eq!(partial["state"]["job"]["name"], "cube_20mm");
    assert_eq!(partial["state"]["job"]["layers"], 300);
    assert_eq!(partial["state"]["temperatures"][0]["current_c"], 220.1);
    assert_eq!(partial["state"]["temperatures"][0]["target_c"], 220.0);

    // fields the model does not know are ignored and are not an error
    let extra = read(&s, &boss, "c3", captured("extra.json")).await;
    assert_eq!(extra["state"]["state"], "idle");
    assert!(extra["state"]["job"].is_null());
    assert_eq!(extra["state"]["temperatures"][0]["current_c"], 25.0);
    assert_eq!(extra["read"]["failed"], 0);
    assert_eq!(extra["read"]["dropped_fields"], 0);
    assert_eq!(extra["health"], "ended");
}

#[tokio::test]
async fn values_out_of_range_a_cut_file_an_error_of_the_health_list_and_the_ams_are_told_as_they_are(
) {
    let s = on("bambu-captures-more");
    let boss = admin(&s).await;
    // out of range: dropped one by one, the rest is kept, and the unknown stays unknown
    let range = read(&s, &boss, "c1", captured("range.json")).await;
    assert_eq!(range["read"]["dropped_fields"], 3);
    assert_eq!(range["read"]["failed"], 0);
    assert_eq!(range["state"]["state"], "printing");
    assert_eq!(range["state"]["job"]["progress_pct"], 55.0);
    assert_eq!(range["state"]["temperatures"], json!([]));
    assert!(range["state"]["job"]["layer"].is_null());
    assert!(range["state"]["wifi_dbm"].is_null());
    // a file that was cut in the middle: one message that cannot be read, no state, and the word says why
    let cut = read(&s, &boss, "c2", captured("cut.json")).await;
    assert_eq!(cut["health"], "no_report");
    assert_eq!(cut["read"]["messages"], 1);
    assert_eq!(cut["read"]["reports"], 0);
    assert_eq!(cut["read"]["failed"], 1);
    assert_eq!(
        cut["read"]["last_failures"][0],
        json!({"index": 0, "word": "bambu-report-not-json"})
    );
    assert_eq!(cut["state"]["state"], "unknown");
    assert!(cut["state"]["job"].is_null());
    assert_eq!(cut["state"]["reports"], 0);
    // the health list and the error of the print
    let hms = read(&s, &boss, "c3", captured("hms.json")).await;
    assert_eq!(hms["state"]["state"], "failed");
    let alerts = hms["state"]["alerts"].as_array().unwrap();
    assert_eq!(alerts.len(), 3);
    assert_eq!(
        (alerts[0]["source"].clone(), alerts[0]["code"].clone()),
        (json!("print"), json!("0001_0005"))
    );
    assert_eq!(alerts[1]["code"], "HMS_0C00_0300_0001_0001");
    assert_eq!(alerts[1]["severity"], "error");
    assert_eq!(alerts[2]["code"], "HMS_0000_0001_0004_0001");
    assert_eq!(alerts[2]["severity"], "info");
    // the AMS
    let ams = read(&s, &boss, "c4", captured("ams.json")).await;
    let units = ams["state"]["ams"]["units"].as_array().unwrap();
    assert_eq!(units.len(), 2);
    assert_eq!(units[0]["humidity_level"], 3);
    assert_eq!(units[0]["trays"][1]["id"], 3);
    assert_eq!(units[0]["trays"][1]["material"], "ABS");
    assert_eq!(units[0]["trays"][1]["remain_pct"], 20);
    assert_eq!(units[1]["humidity_level"], 5);
    assert_eq!(units[1]["trays"], json!([]));
    assert_eq!(
        ams["state"]["ams"]["active_tray"],
        json!({"kind": "external"})
    );
    assert_eq!(ams["state"]["state"], "unknown");
}

#[tokio::test]
async fn the_size_of_a_message_can_be_made_smaller_by_the_machine_and_by_the_server_never_larger() {
    // the file has a message of two kilobytes and a small one
    let s = on("bambu-size");
    let boss = admin(&s).await;
    let loose = read(&s, &boss, "c1", captured("big.jsonl")).await;
    // under the default of 256 KB it is read, and its name, which is too long to keep, is the one field that is dropped
    assert_eq!(loose["read"]["failed"], 0);
    assert_eq!(loose["read"]["reports"], 2);
    assert_eq!(loose["read"]["dropped_fields"], 1);
    // a machine that asks for one kilobyte refuses the big message and reads the other
    let mut settings = captured("big.jsonl");
    settings["max_message_kb"] = json!(1);
    let tight = read(&s, &boss, "c2", settings).await;
    assert_eq!(tight["read"]["failed"], 1);
    assert_eq!(tight["read"]["reports"], 1);
    assert_eq!(
        tight["read"]["last_failures"][0],
        json!({"index": 0, "word": "bambu-report-too-large"})
    );
    assert_eq!(tight["state"]["job"]["progress_pct"], 10.0);
    // the server's ceiling wins over a machine that asks for more
    let s = server_with("bambu-size-ceiling", |c| {
        c.bambu_read_enabled = true;
        c.bambu_read_max_message_kb = 1;
    });
    let boss = admin(&s).await;
    let mut settings = captured("big.jsonl");
    settings["max_message_kb"] = json!(1024);
    let capped = read(&s, &boss, "c1", settings).await;
    assert_eq!(capped["read"]["failed"], 1);
    assert_eq!(
        capped["read"]["last_failures"][0]["word"],
        "bambu-report-too-large"
    );
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/c1",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(machine["detail"]["max_message_kb"], 1);
}

#[tokio::test]
async fn a_source_that_cannot_be_opened_says_so_without_saying_where_it_looked() {
    let s = on("bambu-source");
    let boss = admin(&s).await;
    for (id, settings) in [
        ("m1", captured("missing.json")),
        ("m2", captured("printers.json.d")),
    ] {
        assert_eq!(make(&s, &boss, id, settings).await.0, StatusCode::CREATED);
        let answer = state(&s, Some(&boss), id).await;
        error_of(&answer, 502, "bambu_source");
        let text = answer.1.to_string();
        assert!(!text.contains("eh3d-bambu-read"), "{text}");
        assert!(!text.contains("printers.json"), "{text}");
    }
    // the real link is off by default: it says so and opens nothing
    assert_eq!(
        make(
            &s,
            &boss,
            "n1",
            json!({"enabled": true, "source": "network"})
        )
        .await
        .0,
        StatusCode::CREATED
    );
    let answer = state(&s, Some(&boss), "n1").await;
    error_of(&answer, 409, "bambu_lan_off");
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/n1",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(machine["detail"]["source"], "network");
    assert_eq!(machine["detail"]["network"], "off");
    // switched on, a machine with no entry in the private file still opens nothing
    let s = server_with("bambu-lan-no-entry", |c| {
        c.bambu_read_enabled = true;
        c.bambu_lan_enabled = true;
    });
    let boss = admin(&s).await;
    make(
        &s,
        &boss,
        "n2",
        json!({"enabled": true, "source": "network"}),
    )
    .await;
    error_of(&state(&s, Some(&boss), "n2").await, 502, "bambu_source");
}

#[tokio::test]
async fn the_private_data_of_a_printer_is_in_no_answer_no_contract_and_no_document() {
    let s = on("bambu-private");
    let boss = admin(&s).await;
    // the machine that has an entry in the private file says only that it has one
    let first = read(&s, &boss, "a1-test", json!({"enabled": true})).await;
    let (_, machine) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/a1-test",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(machine["detail"]["access"], json!({"configured": true}));
    let (_, other) = {
        assert_eq!(
            make(&s, &boss, "a2-test", json!({"enabled": true})).await.0,
            StatusCode::CREATED
        );
        call(
            &s,
            Method::GET,
            "/api/v1/work/machines/a2-test",
            Some(&boss),
            None,
        )
        .await
    };
    assert_eq!(other["detail"]["access"], json!({"configured": false}));
    let mut seen = vec![first.to_string(), machine.to_string(), other.to_string()];
    for path in [
        "/api/v1/work/machines",
        "/api/v1/plugins",
        "/api/v1/auth/policy",
        "/api/v1/settings/contract",
        "/api/v1/settings/values",
        "/api/v1/openapi.json",
        "/api/v1/work/machines/a1-test/state",
        "/api/v1/health",
    ] {
        let reply = common::send(&s, Method::GET, path, Some(&boss), &[], None, None).await;
        seen.push(String::from_utf8_lossy(&reply.bytes).into_owned());
    }
    // the documents of the repository
    for name in [
        "docs/settings-contract.json",
        "docs/openapi.json",
        "docs/openapi.yaml",
        "docs/error-codes.json",
        "docs/MACHINE_PLUGINS.md",
        "docs/API.md",
        "docs/CLIENT_SYNC.md",
        "server.cfg.example",
    ] {
        seen.push(doc(name));
    }
    for text in &seen {
        for private in [PRIVATE_A, PRIVATE_B, PRIVATE_C] {
            assert!(
                !text.contains(private),
                "{private} is somewhere it must not be"
            );
        }
    }
    // the file of the data of the server has none of it either
    let mut found = Vec::new();
    let mut folders = vec![s.dir.clone()];
    while let Some(dir) = folders.pop() {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else if let Ok(text) = std::fs::read_to_string(&path) {
                for private in [PRIVATE_A, PRIVATE_B, PRIVATE_C] {
                    if text.contains(private) {
                        found.push(path.clone());
                    }
                }
            }
        }
    }
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn the_code_of_the_reader_cannot_log_connect_or_send() {
    for name in [
        "src/bambu_state.rs",
        "src/bambu_source.rs",
        "src/plugin_bambu.rs",
    ] {
        let text = doc(name);
        let code = text.split("#[cfg(test)]").next().unwrap();
        let code: String = code
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in [
            "println!",
            "eprintln!",
            "dbg!",
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "ureq::",
            "tls_pin",
            "rustls",
            "Command::new",
            "std::process",
            "audit",
            ".write_all(",
            "OpenOptions",
            "File::create",
            "fs::write",
            "remove_file",
        ] {
            // the plugin writes its orders, given or refused, in the audit; the state and the sources never do
            if forbidden == "audit" && name == "src/plugin_bambu.rs" {
                continue;
            }
            assert!(!code.contains(forbidden), "{name} has {forbidden}");
        }
    }
}

#[test]
fn the_contract_has_the_switch_off_and_the_limits_that_can_only_be_made_stricter() {
    folder();
    let contract: Value = serde_json::from_str(&doc("docs/settings-contract.json")).unwrap();
    let settings = contract["settings"].as_array().unwrap();
    let find = |key: &str| {
        settings
            .iter()
            .find(|e| e["key"] == key)
            .cloned()
            .unwrap_or_else(|| panic!("{key} is not in the contract"))
    };
    let switch = find("bambu_read_enabled");
    assert_eq!(switch["type"], "boolean");
    assert_eq!(switch["default"], false);
    assert_eq!(switch["group"], "printer_status");
    assert_eq!(switch["risk"], "exposure");
    assert_eq!(switch["apply"], "now");
    assert_eq!(switch["write"]["via"], "policy");
    assert_eq!(switch["confirm_when_looser"], true);
    let interval = find("bambu_read_min_interval_s");
    assert_eq!(
        (
            interval["min"].clone(),
            interval["max"].clone(),
            interval["default"].clone()
        ),
        (json!(5), json!(3600), json!(5))
    );
    assert_eq!(interval["write"]["via"], "api");
    assert_eq!(interval["write"]["mode"], "any");
    let size = find("bambu_read_max_message_kb");
    assert_eq!(
        (
            size["min"].clone(),
            size["max"].clone(),
            size["default"].clone()
        ),
        (json!(1), json!(1024), json!(256))
    );
    assert_eq!(size["write"]["via"], "api");
    assert_eq!(size["write"]["mode"], "tighten_only");
    assert_eq!(size["write"]["stricter"], "lower");
    for key in [
        "bambu_read_enabled",
        "bambu_read_min_interval_s",
        "bambu_read_max_message_kb",
    ] {
        let e = find(key);
        assert_eq!(e["secret"], false, "{key}");
        for lang in ["en", "es", "de", "fr", "it", "ja", "zh", "pt"] {
            assert!(
                !e["label"][lang].as_str().unwrap_or("").is_empty(),
                "{key} {lang}"
            );
            assert!(
                !e["help"][lang].as_str().unwrap_or("").is_empty(),
                "{key} {lang}"
            );
        }
    }
    // the keys of the contract that name Bambu printers are these and no others, and none of them can carry private data
    let mut bambu: Vec<&str> = settings
        .iter()
        .filter_map(|e| e["key"].as_str())
        .filter(|k| k.starts_with("bambu_"))
        .collect();
    bambu.sort_unstable();
    assert_eq!(
        bambu,
        [
            "bambu_allow_files_read",
            "bambu_files_max_mb",
            "bambu_files_port",
            "bambu_files_timeout_s",
            "bambu_lan_enabled",
            "bambu_lan_port",
            "bambu_lan_timeout_s",
            "bambu_read_enabled",
            "bambu_read_max_message_kb",
            "bambu_read_min_interval_s",
            "bambu_remember_certificate",
            "bambu_write_bed_max_c",
            "bambu_write_enabled",
            "bambu_write_heat_max_s",
            "bambu_write_light_fan_enabled",
            "bambu_write_nozzle_max_c",
            "bambu_write_print_enabled",
            "bambu_write_temperature_enabled",
        ]
    );
    for key in &bambu {
        for forbidden in [
            "host",
            "serial",
            "access",
            "code",
            "password",
            "token",
            "secret",
            "fingerprint",
        ] {
            assert!(!key.contains(forbidden), "{key}");
        }
    }
    // the lists of the writer say the same
    assert!(TIGHTEN_ONLY.contains(&"bambu_read_max_message_kb"));
    assert!(WRITABLE.contains(&"bambu_read_min_interval_s"));
    assert!(eh3d_server::policy::KEYS.contains(&"bambu_read_enabled"));
}

#[tokio::test]
async fn a_client_can_lower_the_size_of_a_message_and_cannot_raise_it_nor_write_the_rest() {
    let s = server_with("bambu-write", |_| {});
    let boss = admin(&s).await;
    let path = s.dir.join("server.cfg");
    std::fs::write(&path, "# the bench server\n").unwrap();
    s.state.set_settings_file(path.clone());
    // the running server holds 256: more is refused, the same or less is written
    error_of(
        &values_put(&s, &boss, "bambu_read_max_message_kb", json!(512)).await,
        422,
        "setting_not_stricter",
    );
    let (status, answer) = values_put(&s, &boss, "bambu_read_max_message_kb", json!(128)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["to"], 128);
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("bambu_read_max_message_kb = 128"));
    // and 128 is now the value in force: it cannot be raised in a second step
    error_of(
        &values_put(&s, &boss, "bambu_read_max_message_kb", json!(200)).await,
        422,
        "setting_not_stricter",
    );
    // the interval is never written under its floor, and the switch is not written by this route
    error_of(
        &values_put(&s, &boss, "bambu_read_min_interval_s", json!(1)).await,
        422,
        "bad_setting",
    );
    let (status, answer) = values_put(&s, &boss, "bambu_read_min_interval_s", json!(30)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    error_of(
        &values_put(&s, &boss, "bambu_read_enabled", json!(true)).await,
        422,
        "setting_not_writable",
    );
    assert!(!std::fs::read_to_string(&path)
        .unwrap()
        .contains("bambu_read_enabled"));
}

#[tokio::test]
async fn only_an_administrator_who_confirms_forgets_the_certificate_of_a_printer() {
    let s = on("bambu-forget");
    let boss = admin(&s).await;
    assert_eq!(
        make(&s, &boss, "f1", json!({"enabled": true})).await.0,
        StatusCode::CREATED
    );
    let path = "/api/v1/work/machines/f1/bambu/forget-certificate";
    let operator = common::user(&s, &boss, "ana", "operator").await;
    let refused = call(
        &s,
        Method::POST,
        path,
        Some(&operator),
        Some(json!({"confirm": true})),
    )
    .await;
    assert_eq!(refused.0, StatusCode::FORBIDDEN, "{}", refused.1);
    let unsure = call(&s, Method::POST, path, Some(&boss), Some(json!({}))).await;
    error_of(&unsure, 409, "bambu_confirm_required");
    let (status, answer) = call(
        &s,
        Method::POST,
        path,
        Some(&boss),
        Some(json!({"confirm": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer, json!({"machine": "f1", "forgotten": false}));
}
