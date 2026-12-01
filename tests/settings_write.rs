//! The route that writes a setting of `server.cfg` (`PUT /api/v1/settings/values`) end to end through the real router: who may use it, that only the allowed keys are
//! written and with the checks of the reader of the file, that the file keeps its comments and is never left changed by a refusal, that the change is in the audit and
//! that the answer says a restart is needed.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server, server_with, user, Server};
use eh3d_server::settings_write::{FILE_ONLY, WRITABLE};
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
