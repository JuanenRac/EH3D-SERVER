// =============================================================================
// EH3D-SERVER - tests/update_upload.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The files of a release uploaded by an administrator: the switch (off at first), which names and sizes are taken, that a file is there whole or not at all, what the
//! request to the helper of the updates says, and the audit. Nothing is installed by the server, so nothing here checks a signature: `tests/test_update_helper.py` does.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, send, server_with, Server};
use serde_json::{json, Value};

const UPLOAD: &str = "/api/v1/updates/upload";
const STUDIO: [&str; 5] = [
    "eh3d-release.json",
    "eh3d-release.json.sig",
    "eh3d-studio-0.2.9.tar.gz",
    "eh3d-studio-0.2.9.tar.gz.sha256",
    "eh3d-studio-0.2.9.tar.gz.sig",
];

fn with_updates(name: &str) -> (Server, std::path::PathBuf) {
    let folder =
        std::env::temp_dir().join(format!("eh3d-server-upload-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    let meet = folder.clone();
    let server = server_with(&format!("upload-{name}"), move |c| {
        c.updates_dir = Some(meet);
        c.update_upload_max_mb = 1;
    });
    (server, folder)
}

async fn allow(s: &Server, boss: &str) {
    let (status, body) = call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(json!({"key": "update_allow_upload", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

async fn put(s: &Server, boss: &str, path: &str, bytes: Vec<u8>) -> (StatusCode, Value) {
    let reply = send(
        s,
        Method::PUT,
        &format!("{UPLOAD}/{path}"),
        Some(boss),
        &[],
        Some(bytes),
        Some("application/octet-stream"),
    )
    .await;
    (reply.status, reply.json())
}

fn files_in(folder: &std::path::Path, component: &str) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(folder.join("inbox").join(component))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    names
}

#[tokio::test]
async fn uploading_is_off_until_an_administrator_turns_it_on_with_a_confirmation() {
    let (s, folder) = with_updates("off");
    let boss = admin(&s).await;
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    assert_eq!(view["upload"]["allowed"], json!(false));
    assert_eq!(view["upload"]["max_mb"], json!(1));
    assert_eq!(view["upload"]["arch"], json!(std::env::consts::ARCH));
    let (status, body) = put(&s, &boss, "studio/eh3d-release.json", b"{}".to_vec()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("update_upload_off"))
    );
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{UPLOAD}/apply"),
        Some(&boss),
        Some(json!({"components": ["studio"]})),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("update_upload_off"))
    );
    assert!(files_in(&folder, "studio").is_empty());
    // looser than recommended: it needs the confirmation
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(json!({"key": "update_allow_upload", "value": true})),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("weak_confirm_required"))
    );
    allow(&s, &boss).await;
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    assert_eq!(view["upload"]["allowed"], json!(true));
    let (status, _) = put(&s, &boss, "studio/eh3d-release.json", b"{}".to_vec()).await;
    assert_eq!(status, StatusCode::OK);
    // without a login nothing is taken
    let reply = send(
        &s,
        Method::PUT,
        &format!("{UPLOAD}/studio/eh3d-release.json"),
        None,
        &[],
        Some(b"{}".to_vec()),
        None,
    )
    .await;
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn only_the_files_of_a_release_are_taken_whole_and_within_their_limit() {
    let (s, folder) = with_updates("names");
    let boss = admin(&s).await;
    allow(&s, &boss).await;
    for path in [
        "studio/other.txt",
        "studio/..%2F..%2Fpolicy.json",
        "studio/%2E%2E",
        "studio/eh3d-server-0.3.3-linux-x86_64.tar.gz",
        "kernel/eh3d-release.json",
    ] {
        let (status, body) = put(&s, &boss, path, b"x".to_vec()).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_update_file")),
            "{path}"
        );
    }
    let (status, body) = put(&s, &boss, "studio/eh3d-release.json", Vec::new()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_update_file"))
    );
    // over the limit of the package (1 MB here) and of a signature: refused, and nothing is left, not even half
    for (path, size) in [
        ("studio/eh3d-studio-0.2.9.tar.gz", 1024 * 1024 + 1),
        ("studio/eh3d-studio-0.2.9.tar.gz.sig", 16 * 1024 + 1),
    ] {
        let (status, body) = put(&s, &boss, path, vec![7; size]).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::PAYLOAD_TOO_LARGE, Some("too_big")),
            "{path}"
        );
    }
    assert!(files_in(&folder, "studio").is_empty());
    assert!(!folder.join("request.json").exists());
    // a package bigger than the limit of an ordinary request (max_body_mb does not apply to it) arrives as it was sent
    let data: Vec<u8> = (0..1024 * 1024).map(|i| (i % 251) as u8).collect();
    let (status, body) = put(&s, &boss, "studio/eh3d-studio-0.2.9.tar.gz", data.clone()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["size"], json!(data.len()));
    let kept = folder.join("inbox/studio/eh3d-studio-0.2.9.tar.gz");
    assert_eq!(std::fs::read(kept).unwrap(), data);
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn the_installation_is_asked_for_only_when_the_release_is_complete_and_everything_is_written_down(
) {
    let (s, folder) = with_updates("apply");
    let boss = admin(&s).await;
    allow(&s, &boss).await;
    let apply = format!("{UPLOAD}/apply");
    let ask = json!({"components": ["studio"]});
    for name in &STUDIO[..4] {
        let (status, body) = put(&s, &boss, &format!("studio/{name}"), b"x".to_vec()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = call(&s, Method::POST, &apply, Some(&boss), Some(ask.clone())).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("update_refused"))
    );
    assert!(body["detail"]
        .as_str()
        .unwrap()
        .contains("eh3d-studio-0.2.9.tar.gz.sig"));
    assert!(!folder.join("request.json").exists());
    let (status, _) = put(&s, &boss, &format!("studio/{}", STUDIO[4]), b"x".to_vec()).await;
    assert_eq!(status, StatusCode::OK);
    let (_, view) = call(&s, Method::GET, "/api/v1/updates", Some(&boss), None).await;
    assert_eq!(
        view["upload"]["files"]["studio"].as_array().unwrap().len(),
        5
    );
    assert_eq!(view["upload"]["files"]["server"], json!([]));
    // even with the hash alone allowed for a download, the request of an upload says nothing about it
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(json!({"key": "update_allow_unsigned", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(&s, Method::POST, &apply, Some(&boss), Some(ask.clone())).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let request: Value =
        serde_json::from_str(&std::fs::read_to_string(folder.join("request.json")).unwrap())
            .unwrap();
    assert_eq!(
        request,
        json!({"action": "apply_upload", "components": ["studio"]})
    );
    // while it waits, nothing more is taken or thrown away
    let (status, body) = put(&s, &boss, "studio/eh3d-release.json", b"y".to_vec()).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("update_refused"))
    );
    let discard = format!("{UPLOAD}/studio");
    let (status, _) = call(&s, Method::DELETE, &discard, Some(&boss), None).await;
    assert_eq!(status, StatusCode::CONFLICT);
    std::fs::remove_file(folder.join("request.json")).unwrap();
    let (status, _) = call(&s, Method::DELETE, &discard, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(files_in(&folder, "studio").is_empty());
    let (status, audit) = call(&s, Method::GET, "/api/v1/audit", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    let text = audit.to_string();
    for event in [
        "update_upload",
        "update_upload_apply",
        "update_upload_discard",
    ] {
        assert!(text.contains(event), "{event}: {text}");
    }
    let _ = std::fs::remove_dir_all(&folder);
}
