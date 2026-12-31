// =============================================================================
// EH3D-SERVER - tests/system.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The health, the support bundle, the encrypted backup and its restore through the real router: who may call each one, that a restore comes back after a new
//! start, and that no password, token, key, name or address goes out in the bundle or stays readable anywhere.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, send, server, server_with, user, Server};
use eh3d_server::config::ServerConfig;
use eh3d_server::state::AppState;
use serde_json::{json, Value};

const HEALTH: &str = "/api/v1/system/health";
const BUNDLE: &str = "/api/v1/system/support-bundle";
const BACKUP: &str = "/api/v1/system/backup";
const RESTORE: &str = "/api/v1/system/restore";
const UPLOAD: &str = "/api/v1/system/restore/upload";
const SECRET: &str = "the backup password 42";
/// The password of the administrator that `common::admin` makes.
const ADMIN_PASSWORD: &str = "una-clave-larga";

fn with_backup(name: &str) -> Server {
    server_with(name, |c| c.backup_enabled = true)
}

async fn make(s: &Server, token: &str, password: &str) -> (StatusCode, Vec<u8>) {
    let reply = send(
        s,
        Method::POST,
        BACKUP,
        Some(token),
        &[],
        Some(
            json!({"password": password, "confirm": "backup", "account_password": ADMIN_PASSWORD})
                .to_string()
                .into_bytes(),
        ),
        Some("application/json"),
    )
    .await;
    (reply.status, reply.bytes)
}

async fn upload(s: &Server, token: &str, file: &[u8]) -> StatusCode {
    send(
        s,
        Method::PUT,
        UPLOAD,
        Some(token),
        &[],
        Some(file.to_vec()),
        Some("application/octet-stream"),
    )
    .await
    .status
}

async fn restore(s: &Server, token: &str, password: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        RESTORE,
        Some(token),
        Some(
            json!({"password": password, "confirm": "restore", "account_password": ADMIN_PASSWORD}),
        ),
    )
    .await
}

#[tokio::test]
async fn the_health_and_the_bundle_are_for_an_administrator() {
    let s = server("system-who");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "ope", "operator").await;
    let limited = scoped_token(&s, &boss, "admin", &["admin:users"]).await;
    for path in [HEALTH, BUNDLE, RESTORE] {
        let (status, _) = call(&s, Method::GET, path, None, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        let (status, body) = call(&s, Method::GET, path, Some(&operator), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
        let (status, body) = call(&s, Method::GET, path, Some(&limited), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
        assert_eq!(body["error"], "forbidden_scope", "{path}");
    }
    let (status, health) = call(&s, Method::GET, HEALTH, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{health}");
    for key in [
        "cpu",
        "memory",
        "disk",
        "temperature_c",
        "warnings",
        "thresholds",
    ] {
        assert!(health.get(key).is_some(), "{key}: {health}");
    }
    assert_eq!(health["thresholds"]["disk_used_pct"], 90);
    // the two systems the server is tested on give memory and the disk of the data folder
    if cfg!(any(windows, target_os = "linux")) {
        assert!(health["memory"]["total_mb"].is_u64(), "{health}");
        assert!(health["disk"]["total_mb"].is_u64(), "{health}");
    }
}

#[tokio::test]
async fn the_bundle_carries_no_secret_no_name_and_no_path() {
    let s = server_with("system-bundle", |c| {
        c.project_folder = Some("/home/zz-secret-folder/projects".into());
        c.mdns_name = "zz-secret-name".into();
        c.auth_extra_apps = vec!["zz-secret-app".into()];
    });
    let boss = admin(&s).await;
    let session = user(&s, &boss, "zz-secret-person", "operator").await;
    let program = scoped_token(&s, &boss, "admin", &["admin:users"]).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "zz-secret-id", "name": "zz-secret-machine", "plugin": "printer3d",
            "settings": {"model": "generic", "connection": {"kind": "moonraker", "url": "http://10.20.30.40:7125", "api_key": "zz-secret-api-key"}}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // a refusal whose path was chosen by the caller, and a wrong password, go to the audit
    let (status, _) = call(
        &s,
        Method::GET,
        "/api/v1/users/zz-secret-in-path",
        Some(&session),
        None,
    )
    .await;
    assert_ne!(status, StatusCode::OK);
    let (status, _) = call(&s, Method::GET, "/api/v1/audit", Some(&session), None).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let _ = call(
        &s,
        Method::POST,
        "/api/v1/login",
        None,
        Some(json!({"name": "zz-secret-person", "password": "zz-secret-wrong-password"})),
    )
    .await;

    let reply = send(&s, Method::GET, BUNDLE, Some(&boss), &[], None, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply
        .header("content-disposition")
        .starts_with("attachment;"));
    let text = String::from_utf8(reply.bytes.clone()).unwrap();
    for secret in [
        "zz-secret",
        "10.20.30.40",
        "una-clave-larga",
        common::PASSWORD,
        "juan",
        "argon2",
        boss.as_str(),
        session.as_str(),
        program.as_str(),
    ] {
        assert!(!text.contains(secret), "{secret} is in the bundle: {text}");
    }
    let doc = reply.json();
    assert_eq!(doc["schema"], "eh3d.support.bundle/1");
    assert_eq!(doc["counts"]["users_by_role"]["operator"], 1);
    assert_eq!(doc["counts"]["machines_by_plugin"]["printer3d"], 1);
    assert_eq!(doc["settings"]["backup_enabled"], false);
    assert!(doc["settings"].get("project_folder").is_none());
    let events = doc["recent_events"].as_array().unwrap();
    assert!(events
        .iter()
        .any(|e| e["event"] == "denied" && e["status"] == 403));
    for event in events {
        for key in event.as_object().unwrap().keys() {
            assert!(
                ["at", "event", "method", "status"].contains(&key.as_str()),
                "{key}"
            );
        }
    }
}

#[tokio::test]
async fn a_backup_is_off_by_default_and_is_never_of_a_program_token() {
    let s = server("system-backup-off");
    let boss = admin(&s).await;
    let (status, bytes) = make(&s, &boss, SECRET).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(String::from_utf8_lossy(&bytes).contains("backup_off"));
    assert_eq!(upload(&s, &boss, b"x").await, StatusCode::CONFLICT);

    let s = with_backup("system-backup-who");
    let boss = admin(&s).await;
    let program = scoped_token(&s, &boss, "admin", &["admin:policy"]).await;
    assert_eq!(make(&s, &program, SECRET).await.0, StatusCode::FORBIDDEN);
    assert_eq!(upload(&s, &program, b"x").await, StatusCode::FORBIDDEN);
    let operator = user(&s, &boss, "ope", "operator").await;
    assert_eq!(make(&s, &operator, SECRET).await.0, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &s,
        Method::POST,
        BACKUP,
        Some(&boss),
        Some(json!({"password": SECRET})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "confirm_required");
    let (status, bytes) = make(&s, &boss, "short").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(String::from_utf8_lossy(&bytes).contains("bad_backup_password"));
    let (status, body) = restore(&s, &boss, SECRET).await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
}

#[tokio::test]
async fn a_backup_comes_back_at_the_next_start_and_its_password_is_written_nowhere() {
    let s = with_backup("system-round");
    let boss = admin(&s).await;
    user(&s, &boss, "kept-person", "operator").await;
    let (status, file) = make(&s, &boss, SECRET).await;
    assert_eq!(status, StatusCode::OK);
    assert!(file.starts_with(b"EH3DBKUP"));
    assert!(!String::from_utf8_lossy(&file).contains("kept-person"));
    user(&s, &boss, "later-person", "viewer").await;

    assert_eq!(upload(&s, &boss, &file).await, StatusCode::OK);
    let (status, body) = restore(&s, &boss, "not the right password").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "bad_backup");
    let (status, body) = restore(&s, &boss, SECRET).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["restart_required"], true);
    let (_, state) = call(&s, Method::GET, RESTORE, Some(&boss), None).await;
    assert_eq!(
        state["pending"]["server_version"],
        env!("CARGO_PKG_VERSION")
    );
    assert_eq!(state["uploaded_bytes"], Value::Null);

    let audit = std::fs::read_to_string(s.dir.join("audit.jsonl")).unwrap();
    for event in ["backup_made", "restore_refused", "restore_staged"] {
        assert!(audit.contains(event), "{event}");
    }
    assert!(!audit.contains(SECRET) && !audit.contains("not the right password"));

    // the next start, on the same folder
    let state = AppState::open(ServerConfig {
        data_dir: s.dir.clone(),
        ..ServerConfig::default()
    })
    .unwrap();
    let names: Vec<String> = state
        .auth
        .lock()
        .unwrap()
        .users()
        .into_iter()
        .map(|u| u.0)
        .collect();
    assert!(names.iter().any(|n| n == "kept-person"), "{names:?}");
    assert!(!names.iter().any(|n| n == "later-person"), "{names:?}");
    let audit = std::fs::read_to_string(s.dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("restore_applied") && audit.contains("backup_made"));
    assert!(!s.dir.join("restore-pending").exists());
    state.stop_all();
}

#[tokio::test]
async fn an_upload_over_the_limit_is_refused_and_a_restore_can_be_thrown_away() {
    let s = server_with("system-limit", |c| {
        c.backup_enabled = true;
        c.backup_restore_max_mb = 1;
    });
    let boss = admin(&s).await;
    assert_eq!(
        upload(&s, &boss, &vec![0u8; 1024 * 1024 + 1]).await,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    assert_eq!(upload(&s, &boss, b"not a backup").await, StatusCode::OK);
    let (status, body) = restore(&s, &boss, SECRET).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    let (status, _) = call(&s, Method::DELETE, RESTORE, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(!s.dir.join("restore-upload.bin").exists());
}

#[tokio::test]
async fn a_backup_and_a_restore_ask_for_the_password_of_the_login_again() {
    let s = with_backup("system-again");
    let boss = admin(&s).await;
    for (path, confirm) in [(BACKUP, "backup"), (RESTORE, "restore")] {
        for (given, code) in [
            (None, "account_password_required"),
            (Some("not the password"), "wrong_password"),
            // the password of the backup is not the password of the login
            (Some(SECRET), "wrong_password"),
        ] {
            let mut ask = json!({"password": SECRET, "confirm": confirm});
            if let Some(p) = given {
                ask["account_password"] = json!(p);
            }
            let (status, body) = call(&s, Method::POST, path, Some(&boss), Some(ask)).await;
            assert_eq!(
                (status, body["error"].as_str()),
                (StatusCode::FORBIDDEN, Some(code)),
                "{path}"
            );
        }
    }
    // the login stays, and the right password gives the backup
    assert_eq!(make(&s, &boss, SECRET).await.0, StatusCode::OK);
    let audit = std::fs::read_to_string(s.dir.join("audit.jsonl")).unwrap();
    assert!(audit.contains("identity_refused"));
    assert!(!audit.contains("not the password"));
}

#[tokio::test]
async fn no_backup_is_made_while_a_job_of_a_machine_plugin_runs() {
    let s = with_backup("backup-busy-plugin");
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "d1", "name": "d1", "plugin": "demo", "settings": {"step_ms": 200}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&boss),
        Some(json!({"machine": "d1", "request": {"kind": "demo", "steps": 500}, "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap();
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, bytes) = make(&s, &boss, SECRET).await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "{}",
        String::from_utf8_lossy(&bytes)
    );
}
