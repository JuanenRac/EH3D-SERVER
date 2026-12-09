// =============================================================================
// EH3D-SERVER - tests/settings_write.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The route that writes a setting of `server.cfg` (`PUT /api/v1/settings/values`) end to end through the real router: who may use it, that only the allowed keys are
//! written and with the checks of the reader of the file, that the file keeps its comments and is never left changed by a refusal, that the change is in the audit and
//! that the answer says a restart is needed.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server, server_with, user, Server};
use eh3d_server::settings_write::{FILE_ONLY, TIGHTEN_ONLY, WRITABLE};
use eh3d_server::{policy, settings};
use serde_json::{json, Value};

const VALUES: &str = "/api/v1/settings/values";
const CONTRACT: &str = "/api/v1/settings/contract";
const FILE: &str = "# the bench server\r\nkeep_jobs   = 200\r\n\r\n; listen = 0.0.0.0:18200\r\nsession_hours = 12\r\n";

/// Names `server.cfg` of the folder of the server as its file, with this text.
fn with_file(s: &Server, text: &str) -> std::path::PathBuf {
    let path = s.dir.join("server.cfg");
    std::fs::write(&path, text).unwrap();
    s.state.set_settings_file(path.clone());
    path
}

async fn put(s: &Server, token: Option<&str>, key: &str, value: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        VALUES,
        token,
        Some(json!({"key": key, "value": value})),
    )
    .await
}

fn refused(answer: &(StatusCode, Value), status: u16, code: &str) {
    assert_eq!(
        (answer.0.as_u16(), answer.1["error"].as_str()),
        (status, Some(code)),
        "{}",
        answer.1
    );
}

#[tokio::test]
async fn an_administrator_writes_a_setting_keeping_the_rest_of_the_file() {
    let s = server("settings-write-ok");
    let boss = admin(&s).await;
    let path = with_file(&s, FILE);
    let (status, answer) = put(&s, Some(&boss), "keep_jobs", json!(50)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({"key": "keep_jobs", "from": 200, "to": 50, "changed": true, "apply": "restart", "restart_required": true})
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        FILE.replace("keep_jobs   = 200", "keep_jobs   = 50")
    );
    // the previous file is kept
    assert_eq!(
        std::fs::read_to_string(s.dir.join("server.cfg.bak")).unwrap(),
        FILE
    );
    // a key the file did not name is added at its end
    let (status, answer) = put(&s, Some(&boss), "tasks_enabled", json!(false)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .ends_with("session_hours = 12\r\ntasks_enabled = false\r\n"));
    // the running server keeps its values and says what waits for a restart
    let (_, doc) = call(&s, Method::GET, CONTRACT, Some(&boss), None).await;
    assert_eq!(doc["values"]["keep_jobs"], 200);
    assert_eq!(
        doc["pending_restart"],
        json!({"keep_jobs": 50, "tasks_enabled": false})
    );
    // what the file already says is not written again
    let (_, answer) = put(&s, Some(&boss), "keep_jobs", json!(50)).await;
    assert_eq!(answer["changed"], false);
    assert_eq!(answer["restart_required"], true);
    // back to what the server runs with: nothing waits any more
    let (_, answer) = put(&s, Some(&boss), "keep_jobs", json!(200)).await;
    assert_eq!(answer["restart_required"], false);
    let (_, audit) = call(&s, Method::GET, "/api/v1/audit", Some(&boss), None).await;
    let audit = audit.to_string();
    for part in ["setting_change", "keep_jobs", "tasks_enabled", "juan"] {
        assert!(audit.contains(part), "{part}: {audit}");
    }
    assert_eq!(audit.matches("setting_change").count(), 3, "{audit}");
}

#[tokio::test]
async fn every_allowed_key_is_written_and_checked_as_when_the_file_is_read() {
    let s = server("settings-write-every");
    let boss = admin(&s).await;
    let path = with_file(&s, "");
    for key in WRITABLE {
        let e = settings::entry(key).unwrap();
        let (status, answer) = put(&s, Some(&boss), key, e["default"].clone()).await;
        assert_eq!(status, StatusCode::OK, "{key}: {answer}");
        let before = std::fs::read(&path).unwrap_or_default();
        let mut wrong = vec![json!("5"), json!(null), json!([1]), json!({"a": 1})];
        if e["type"] == "integer" {
            wrong.extend([json!(-1), json!(1.5), json!(true)]);
            wrong.push(json!(e["max"].as_u64().unwrap() + 1));
            if let Some(below) = e["min"].as_u64().unwrap().checked_sub(1) {
                wrong.push(json!(below));
            }
        } else {
            wrong.extend([json!(0), json!(1), json!("yes")]);
        }
        for value in wrong {
            let answer = put(&s, Some(&boss), key, value.clone()).await;
            refused(&answer, 422, "bad_setting");
            assert!(
                answer.1["detail"].as_str().unwrap().contains(key),
                "{key} {value}: {}",
                answer.1
            );
        }
        assert_eq!(std::fs::read(&path).unwrap_or_default(), before, "{key}");
    }
    // a value that does not fit with another one of the file is refused too
    refused(
        &put(&s, Some(&boss), "events_ping_s", json!(90)).await,
        422,
        "bad_setting",
    );
}

#[tokio::test]
async fn no_other_key_is_written_and_nothing_is_smuggled_in() {
    let s = server("settings-write-other");
    let boss = admin(&s).await;
    let path = with_file(&s, FILE);
    for key in FILE_ONLY.iter().chain(policy::KEYS) {
        let value = settings::entry(key).unwrap()["default"].clone();
        refused(
            &put(&s, Some(&boss), key, value).await,
            422,
            "setting_not_writable",
        );
    }
    for key in [
        "no_such_key",
        "",
        "KEEP_JOBS",
        "keep_jobs ",
        "keep_jobs = 10\nlisten",
        "# keep_jobs",
    ] {
        refused(
            &put(&s, Some(&boss), key, json!(10)).await,
            422,
            "bad_setting",
        );
    }
    refused(
        &put(
            &s,
            Some(&boss),
            "keep_jobs",
            json!("10\nlisten = 0.0.0.0:1"),
        )
        .await,
        422,
        "bad_setting",
    );
    let (status, answer) = call(
        &s,
        Method::PUT,
        VALUES,
        Some(&boss),
        Some(json!({"key": "keep_jobs", "value": 50, "listen": "0.0.0.0:1"})),
    )
    .await;
    assert!(status.is_client_error(), "{answer}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    assert!(!s.dir.join("server.cfg.bak").exists());
}

#[tokio::test]
async fn only_an_administrator_with_the_scope_writes() {
    let s = server("settings-write-who");
    let boss = admin(&s).await;
    let path = with_file(&s, FILE);
    refused(
        &put(&s, None, "keep_jobs", json!(50)).await,
        401,
        "unauthorized",
    );
    for role in ["viewer", "operator"] {
        let token = user(&s, &boss, role, role).await;
        refused(
            &put(&s, Some(&token), "keep_jobs", json!(50)).await,
            403,
            "forbidden",
        );
    }
    let narrow = scoped_token(&s, &boss, "admin", &["machines:view"]).await;
    refused(
        &put(&s, Some(&narrow), "keep_jobs", json!(50)).await,
        403,
        "forbidden_scope",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
}

#[tokio::test]
async fn the_switch_of_the_file_turns_the_route_off() {
    // off when the server started
    let s = server_with("settings-write-off", |c| c.settings_write = false);
    let boss = admin(&s).await;
    let path = with_file(&s, FILE);
    refused(
        &put(&s, Some(&boss), "keep_jobs", json!(50)).await,
        501,
        "settings_write_off",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    // turned off in the file since: closed at once
    let s = server("settings-write-off-later");
    let boss = admin(&s).await;
    let text = "settings_write = off\n";
    let path = with_file(&s, text);
    refused(
        &put(&s, Some(&boss), "keep_jobs", json!(50)).await,
        501,
        "settings_write_off",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    // a server that was not started from a file has none to write
    let s = server("settings-write-nofile");
    let boss = admin(&s).await;
    refused(
        &put(&s, Some(&boss), "keep_jobs", json!(50)).await,
        501,
        "settings_write_off",
    );
}

#[tokio::test]
async fn a_file_that_does_not_read_or_cannot_be_written_stays_as_it_is() {
    let s = server("settings-write-file");
    let boss = admin(&s).await;
    let broken = "keep_jobs = many\n";
    let path = with_file(&s, broken);
    refused(
        &put(&s, Some(&boss), "keep_jobs", json!(50)).await,
        409,
        "settings_file",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), broken);
    // locked by its owner
    std::fs::write(&path, FILE).unwrap();
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    let open = permissions.clone();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    refused(
        &put(&s, Some(&boss), "keep_jobs", json!(50)).await,
        409,
        "settings_file",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), FILE);
    std::fs::set_permissions(&path, open).unwrap();
    // a file that is not there yet is made
    std::fs::remove_file(&path).unwrap();
    let (status, answer) = put(&s, Some(&boss), "keep_jobs", json!(50)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep_jobs = 50\n");
}

const LIMITS_FILE: &str = "# the limits\r\nmax_tasks = 100\r\nsession_hours = 12\r\n";

#[tokio::test]
async fn a_limit_is_lowered_from_a_client_and_never_raised() {
    let s = server("settings-tighten-basic");
    let boss = admin(&s).await;
    let path = with_file(&s, LIMITS_FILE);
    // lower: written, with the rest of the file as it was
    let (status, answer) = put(&s, Some(&boss), "max_tasks", json!(50)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        answer,
        json!({"key": "max_tasks", "from": 100, "to": 50, "changed": true, "apply": "restart", "restart_required": true})
    );
    let lowered = LIMITS_FILE.replace("max_tasks = 100", "max_tasks = 50");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), lowered);
    // higher than what the file waits with: refused with its own code, the key and the numbers in the detail, and the file stays
    let answer = put(&s, Some(&boss), "max_tasks", json!(80)).await;
    refused(&answer, 422, "setting_not_stricter");
    let detail = answer.1["detail"].as_str().unwrap();
    assert!(
        detail.contains("max_tasks") && detail.contains("50") && detail.contains("80"),
        "{detail}"
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), lowered);
    // what the running server holds is not a way back either: the file says 50
    refused(
        &put(&s, Some(&boss), "max_tasks", json!(100)).await,
        422,
        "setting_not_stricter",
    );
    // the same value is not looser: nothing is written
    let (status, answer) = put(&s, Some(&boss), "max_tasks", json!(50)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(answer["changed"], false);
    // lower again
    let (status, answer) = put(&s, Some(&boss), "max_tasks", json!(49)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (answer["from"].clone(), answer["to"].clone()),
        (json!(50), json!(49))
    );
    // out of range is a bad value, not a looser one
    for value in [
        json!(0),
        json!(100_001),
        json!(-1),
        json!(1.5),
        json!("1"),
        json!(null),
        json!(true),
    ] {
        refused(
            &put(&s, Some(&boss), "max_tasks", value).await,
            422,
            "bad_setting",
        );
    }
    assert!(std::fs::read_to_string(&path)
        .unwrap()
        .contains("max_tasks = 49"));
    // the contract lists what waits for a restart, the running values stay
    let (_, doc) = call(&s, Method::GET, CONTRACT, Some(&boss), None).await;
    assert_eq!(doc["values"]["max_tasks"], 100);
    assert_eq!(doc["pending_restart"], json!({"max_tasks": 49}));
    // the audit has the changes and the attempts to raise
    let (_, audit) = call(&s, Method::GET, "/api/v1/audit", Some(&boss), None).await;
    let audit = audit.to_string();
    assert_eq!(audit.matches("setting_change").count(), 2, "{audit}");
    assert_eq!(audit.matches("setting_refused").count(), 2, "{audit}");
    assert!(
        audit.contains("in_force") && audit.contains("asked"),
        "{audit}"
    );
}

#[tokio::test]
async fn a_limit_cannot_be_raised_past_what_the_running_server_holds() {
    let s = server("settings-tighten-running");
    let boss = admin(&s).await;
    // the file was raised by hand after the server started: the server runs with 100 (the default), the file says 500
    let path = with_file(&s, "max_tasks = 500\n");
    refused(
        &put(&s, Some(&boss), "max_tasks", json!(200)).await,
        422,
        "setting_not_stricter",
    );
    refused(
        &put(&s, Some(&boss), "max_tasks", json!(101)).await,
        422,
        "setting_not_stricter",
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "max_tasks = 500\n");
    // what runs is the most that is accepted, and it takes the file back to it
    let (status, answer) = put(&s, Some(&boss), "max_tasks", json!(100)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert_eq!(
        (
            answer["from"].clone(),
            answer["to"].clone(),
            answer["restart_required"].clone()
        ),
        (json!(500), json!(100), json!(false))
    );
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "max_tasks = 100\n");
    // a key the file does not name is held by its default
    let path = with_file(&s, "");
    refused(
        &put(&s, Some(&boss), "max_concurrent_tasks", json!(3)).await,
        422,
        "setting_not_stricter",
    );
    let (status, _) = put(&s, Some(&boss), "max_concurrent_tasks", json!(1)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "max_concurrent_tasks = 1\n"
    );
}

#[tokio::test]
async fn every_limit_of_the_list_is_lowered_and_refused_above_its_value_in_force() {
    let s = server("settings-tighten-every");
    let boss = admin(&s).await;
    let path = with_file(&s, "");
    for key in TIGHTEN_ONLY {
        std::fs::write(&path, "").unwrap();
        let e = settings::entry(key).unwrap();
        let (default, min, max) = (
            e["default"].as_u64().unwrap(),
            e["min"].as_u64().unwrap(),
            e["max"].as_u64().unwrap(),
        );
        assert!(min >= 1, "{key}: 0 would have a meaning of its own");
        // the value in force is accepted and writes nothing
        let (status, answer) = put(&s, Some(&boss), key, json!(default)).await;
        assert_eq!(status, StatusCode::OK, "{key}: {answer}");
        assert_eq!(answer["changed"], false, "{key}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "", "{key}");
        // one more is looser
        if default < max {
            refused(
                &put(&s, Some(&boss), key, json!(default + 1)).await,
                422,
                "setting_not_stricter",
            );
            refused(
                &put(&s, Some(&boss), key, json!(max)).await,
                422,
                "setting_not_stricter",
            );
        }
        // outside the range, or not a whole number, is a bad value
        for value in [
            json!(max + 1),
            json!(min - 1),
            json!(-1),
            json!(1.5),
            json!("1"),
            json!(null),
            json!([1]),
            json!(false),
        ] {
            let answer = put(&s, Some(&boss), key, value.clone()).await;
            refused(&answer, 422, "bad_setting");
            assert!(
                answer.1["detail"].as_str().unwrap().contains(key),
                "{key} {value}"
            );
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "", "{key}");
        // the lowest value of the range is accepted and is the line of the file
        if min < default {
            let (status, answer) = put(&s, Some(&boss), key, json!(min)).await;
            assert_eq!(status, StatusCode::OK, "{key}: {answer}");
            assert_eq!(answer["changed"], true, "{key}");
            assert_eq!(
                std::fs::read_to_string(&path).unwrap(),
                format!("{key} = {min}\n"),
                "{key}"
            );
            // and from there nothing higher
            refused(
                &put(&s, Some(&boss), key, json!(min + 1)).await,
                422,
                "setting_not_stricter",
            );
        }
    }
}

#[tokio::test]
async fn requests_that_arrive_together_cannot_leave_a_limit_higher_than_the_lowest_asked() {
    let s = server("settings-tighten-race");
    let boss = admin(&s).await;
    let path = with_file(&s, LIMITS_FILE);
    let asks = [90, 70, 50, 60, 80, 40, 65, 45];
    let (a, b, c, d, e, f, g, h) = tokio::join!(
        put(&s, Some(&boss), "max_tasks", json!(asks[0])),
        put(&s, Some(&boss), "max_tasks", json!(asks[1])),
        put(&s, Some(&boss), "max_tasks", json!(asks[2])),
        put(&s, Some(&boss), "max_tasks", json!(asks[3])),
        put(&s, Some(&boss), "max_tasks", json!(asks[4])),
        put(&s, Some(&boss), "max_tasks", json!(asks[5])),
        put(&s, Some(&boss), "max_tasks", json!(asks[6])),
        put(&s, Some(&boss), "max_tasks", json!(asks[7])),
    );
    for answer in [&a, &b, &c, &d, &e, &f, &g, &h] {
        let ok = answer.0 == StatusCode::OK;
        let looser = answer.1["error"] == "setting_not_stricter";
        assert!(ok || looser, "{}", answer.1);
    }
    // the lowest is below every value that can be in force, so it is always accepted, and the writes are one after the other:
    // what is accepted only goes down, and the file ends at the lowest
    assert_eq!(f.0, StatusCode::OK, "{}", f.1);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("max_tasks = 40\r\n"), "{text}");
    assert_eq!(text.matches("max_tasks").count(), 1, "{text}");
}

#[tokio::test]
async fn only_an_administrator_with_the_scope_lowers_a_limit() {
    let s = server("settings-tighten-who");
    let boss = admin(&s).await;
    let path = with_file(&s, LIMITS_FILE);
    refused(
        &put(&s, None, "max_tasks", json!(50)).await,
        401,
        "unauthorized",
    );
    let operator = user(&s, &boss, "operator", "operator").await;
    refused(
        &put(&s, Some(&operator), "max_tasks", json!(50)).await,
        403,
        "forbidden",
    );
    let narrow = scoped_token(&s, &boss, "admin", &["machines:view"]).await;
    refused(
        &put(&s, Some(&narrow), "max_tasks", json!(50)).await,
        403,
        "forbidden_scope",
    );
    // the switch of the route turns it off for the limits too
    std::fs::write(&path, "settings_write = false\nmax_tasks = 100\n").unwrap();
    refused(
        &put(&s, Some(&boss), "max_tasks", json!(50)).await,
        501,
        "settings_write_off",
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "settings_write = false\nmax_tasks = 100\n"
    );
}

#[tokio::test]
async fn the_contract_says_which_keys_are_lowered_only_and_gives_the_refusal_in_eight_languages() {
    let s = server("settings-tighten-contract");
    let boss = admin(&s).await;
    let (_, doc) = call(&s, Method::GET, CONTRACT, Some(&boss), None).await;
    let tighten = &doc["write"]["api"]["tighten"];
    assert_eq!(tighten["code"], "setting_not_stricter");
    assert_eq!(tighten["stricter"], "lower");
    let langs: Vec<&str> = doc["languages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert_eq!(langs.len(), 8);
    for lang in &langs {
        let text = tighten["message"][lang].as_str().unwrap_or_default();
        for token in ["{key}", "{current}", "{wanted}"] {
            assert!(text.contains(token), "{lang}: {text}");
        }
    }
    assert!(doc["write"]["api"]["errors"]["setting_not_stricter"].is_string());
    let mut lowered = Vec::new();
    for e in settings::entries() {
        let key = e["key"].as_str().unwrap();
        let mode = &e["write"]["mode"];
        if e["write"]["via"] == "api" {
            assert_eq!(mode == "tighten_only", TIGHTEN_ONLY.contains(&key), "{key}");
            assert!(mode == "tighten_only" || mode == "any", "{key}");
            if mode == "tighten_only" {
                assert_eq!(e["write"]["stricter"], "lower", "{key}");
                lowered.push(key);
            }
        } else {
            assert!(mode.is_null(), "{key}");
        }
    }
    lowered.sort_unstable();
    let mut listed = TIGHTEN_ONLY.to_vec();
    listed.sort_unstable();
    assert_eq!(lowered, listed);
    // the code is in the catalog that the clients read
    let catalog = eh3d_server::errors::json().to_string();
    assert!(catalog.contains("setting_not_stricter"));
}
