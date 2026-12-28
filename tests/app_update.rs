// =============================================================================
// EH3D-SERVER - tests/app_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The Android app the server offers to the phones: the switch (off at first), who may ask, what is said and sent, and the upload of its files. The server checks no
//! signature: the update helper does, and `tests/test_update_helper.py` tests that.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, send, server_with, Server};
use serde_json::{json, Value};

const APK: &str = "EH3D-ANDROID-CONTROL-release.apk";
const INFO: &str = "/api/v1/app/android";
const DOWNLOAD: &str = "/api/v1/app/android/apk";

struct Folders {
    meet: std::path::PathBuf,
    app: std::path::PathBuf,
}

impl Drop for Folders {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.meet);
        let _ = std::fs::remove_dir_all(&self.app);
    }
}

fn with_app(name: &str) -> (Server, Folders) {
    let folder = |kind: &str| {
        let d = std::env::temp_dir().join(format!(
            "eh3d-server-app-{kind}-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let folders = Folders {
        meet: folder("meet"),
        app: folder("dir"),
    };
    let (meet, app) = (folders.meet.clone(), folders.app.clone());
    let server = server_with(&format!("app-{name}"), move |c| {
        c.updates_dir = Some(meet);
        c.app_update_dir = app;
    });
    (server, folders)
}

/// What the update helper leaves.
fn publish(folders: &Folders, bytes: &[u8]) {
    std::fs::write(folders.app.join(APK), bytes).unwrap();
    let manifest = json!({"version": "0.2.6", "version_code": 26, "size": bytes.len(), "sha256": "ab".repeat(32)});
    std::fs::write(folders.app.join("app.json"), manifest.to_string()).unwrap();
}

async fn switch(s: &Server, boss: &str, key: &str, confirm: bool) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(json!({"key": key, "value": true, "confirm_weak": confirm, "account_password": "una-clave-larga"})),
    )
    .await
}

async fn get(s: &Server, token: Option<&str>, path: &str) -> common::Reply {
    send(s, Method::GET, path, token, &[], None, None).await
}

#[tokio::test]
async fn nothing_is_offered_until_an_administrator_turns_the_switch_on_with_a_confirmation() {
    let (s, folders) = with_app("off");
    let boss = admin(&s).await;
    publish(&folders, b"the app");
    let (status, body) = call(&s, Method::GET, INFO, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"offered": false, "available": false}));
    let reply = get(&s, Some(&boss), DOWNLOAD).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert_eq!(reply.json()["error"], json!("no_app_release"));
    let (status, body) = switch(&s, &boss, "app_update_offer", false).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("weak_confirm_required"))
    );
    let (status, body) = switch(&s, &boss, "app_update_offer", true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (_, body) = call(&s, Method::GET, INFO, Some(&boss), None).await;
    assert_eq!(
        body,
        json!({"offered": true, "available": true, "version": "0.2.6", "version_code": 26, "size": 7, "sha256": "ab".repeat(32)})
    );
}

#[tokio::test]
async fn the_app_is_sent_whole_and_only_to_who_is_signed_in() {
    let (s, folders) = with_app("send");
    let boss = admin(&s).await;
    let (status, _) = switch(&s, &boss, "app_update_offer", true).await;
    assert_eq!(status, StatusCode::OK);
    // nothing published yet
    let (_, body) = call(&s, Method::GET, INFO, Some(&boss), None).await;
    assert_eq!(body, json!({"offered": true, "available": false}));
    assert_eq!(
        get(&s, Some(&boss), DOWNLOAD).await.status,
        StatusCode::NOT_FOUND
    );
    let bytes: Vec<u8> = (0..200_000u32).map(|n| (n % 251) as u8).collect();
    publish(&folders, &bytes);
    for path in [INFO, DOWNLOAD] {
        assert_eq!(get(&s, None, path).await.status, StatusCode::UNAUTHORIZED);
    }
    let reply = get(&s, Some(&boss), DOWNLOAD).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.bytes, bytes);
    // an APK that is not the size its manifest says is not offered
    std::fs::write(folders.app.join(APK), b"half").unwrap();
    let (_, body) = call(&s, Method::GET, INFO, Some(&boss), None).await;
    assert_eq!(body, json!({"offered": true, "available": false}));
}

#[tokio::test]
async fn the_four_files_of_the_app_are_uploaded_like_a_release_and_the_helper_is_asked() {
    let (s, folders) = with_app("upload");
    let boss = admin(&s).await;
    let (status, _) = switch(&s, &boss, "update_allow_upload", true).await;
    assert_eq!(status, StatusCode::OK);
    let put = |name: &str| {
        let path = format!("/api/v1/updates/upload/android/{name}");
        let (s, boss) = (&s, boss.clone());
        async move {
            send(
                s,
                Method::PUT,
                &path,
                Some(&boss),
                &[],
                Some(b"x".to_vec()),
                Some("application/octet-stream"),
            )
            .await
            .status
        }
    };
    // an APK has no signature file, and no other name is taken
    for name in [
        "EH3D-ANDROID-CONTROL-release.apk.sig",
        "other.apk",
        "eh3d-studio-0.2.9.tar.gz",
    ] {
        assert_eq!(put(name).await, StatusCode::UNPROCESSABLE_ENTITY, "{name}");
    }
    let apply = || {
        call(
            &s,
            Method::POST,
            "/api/v1/updates/upload/apply",
            Some(&boss),
            Some(json!({"components": ["android"]})),
        )
    };
    assert_eq!(put("eh3d-release.json").await, StatusCode::OK);
    let (status, body) = apply().await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert!(body.to_string().contains(APK), "{body}");
    for name in [
        "eh3d-release.json.sig",
        "EH3D-ANDROID-CONTROL-release.apk",
        "EH3D-ANDROID-CONTROL-release.apk.sha256",
    ] {
        assert_eq!(put(name).await, StatusCode::OK, "{name}");
    }
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    assert_eq!(
        view["upload"]["files"]["android"].as_array().unwrap().len(),
        4
    );
    assert_eq!(view["app"], json!({"offered": false, "available": false}));
    let (status, body) = apply().await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let request: Value =
        serde_json::from_str(&std::fs::read_to_string(folders.meet.join("request.json")).unwrap())
            .unwrap();
    assert_eq!(
        (request["action"].as_str(), &request["components"]),
        (Some("apply_upload"), &json!(["android"]))
    );
    // the app is only ever uploaded: it is not asked of GitHub
    std::fs::remove_file(folders.meet.join("request.json")).unwrap();
    let (status, _) = call(
        &s,
        Method::POST,
        "/api/v1/updates/apply",
        Some(&boss),
        Some(json!({"components": ["android"]})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
}
