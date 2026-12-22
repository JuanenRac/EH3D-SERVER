// =============================================================================
// EH3D-SERVER - tests/folder_projects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The list of the project files of a folder (`GET /api/v1/folder-projects` and `/{id}/branches`), through the real router and with hostile folders: off by default, who
//! may read it, files that are not projects, a file that cannot be read, links, hostile identifiers, a folder that is not there. The answer holds no path of the
//! disk and no content of any file. Nothing here touches a machine.

mod common;

use std::path::{Path, PathBuf};

use axum::http::{Method, StatusCode};
use common::{admin, call, scoped_token, server_with, user, Server};
use eh3d_container::{canonical_file_bytes, AtomicOptions};
use eh3d_project::{BranchUpdate, NewProject, OpenOptions, Project, SaveOptions, Writer};
use serde_json::json;

const LIST: &str = "/api/v1/folder-projects";
const FIRST: &str = "00000000-0000-4000-8000-0000000000a1";
const SECOND: &str = "00000000-0000-4000-8000-0000000000a2";

/// The server reads the folder for at most two requests at once, counted in the whole process, and the tests of this file run in
/// one process: each test that reads the folder takes this turn, so that none of them is answered `429 queue_full` by another.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A folder of its own for one test, made again empty.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "eh3d-folder-projects-{name}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A real project file with one branch whose content is a phrase that must never come out in an answer.
fn make_project(dir: &Path, file: &str, id: &str, name: &str) {
    let project = Project::create(
        &dir.join(file),
        NewProject {
            id: id.into(),
            name: name.into(),
            units: "millimetres".into(),
            created: Some("2000-01-01T00:00:00Z".into()),
        },
        &OpenOptions::default(),
        &AtomicOptions::default(),
    )
    .unwrap();
    let update = BranchUpdate::new("pcb", "1.0", "0.1.0").with_entry(
        "board.json",
        &canonical_file_bytes(
            &json!({"layers": 2, "secret_phrase": "content-that-must-stay-home"}),
        )
        .unwrap(),
    );
    let saved = project
        .save_branch(
            &Writer::for_app("pcb"),
            update,
            &SaveOptions {
                modified: Some("2000-01-01T00:00:05Z".to_owned()),
                ..SaveOptions::default()
            },
        )
        .unwrap();
    drop(saved);
}

fn with_folder(name: &str, dir: &Path) -> Server {
    let dir = dir.to_path_buf();
    server_with(name, move |c| c.project_folder = Some(dir))
}

#[tokio::test]
async fn the_list_is_off_until_the_folder_is_set() {
    let s = server_with("folder-projects-off", |_| {});
    let boss = admin(&s).await;
    for path in [LIST.to_string(), format!("{LIST}/{FIRST}/branches")] {
        let (status, body) = call(&s, Method::GET, &path, Some(&boss), None).await;
        assert_eq!(status, StatusCode::CONFLICT, "{path}: {body}");
        assert_eq!(body["error"], "project_folder_off");
    }
}

#[tokio::test]
async fn a_login_is_needed_and_the_scope_of_reading_projects() {
    let _turn = TURN.lock().await;
    let dir = folder("who");
    make_project(&dir, "one.eh3d", FIRST, "First project");
    let s = with_folder("folder-projects-who", &dir);
    let boss = admin(&s).await;
    let (status, _) = call(&s, Method::GET, LIST, None, None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, _) = call(
        &s,
        Method::GET,
        &format!("{LIST}/{FIRST}/branches"),
        None,
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    // a viewer reads it, and sees the same list as the administrator
    let viewer = user(&s, &boss, "ana", "viewer").await;
    let (status, as_viewer) = call(&s, Method::GET, LIST, Some(&viewer), None).await;
    assert_eq!(status, StatusCode::OK, "{as_viewer}");
    let (_, as_admin) = call(&s, Method::GET, LIST, Some(&boss), None).await;
    assert_eq!(as_viewer, as_admin);
    // a program token needs the scope of reading projects, for the two routes
    let wrong = scoped_token(&s, &boss, "admin", &["machines:view"]).await;
    for path in [LIST.to_string(), format!("{LIST}/{FIRST}/branches")] {
        let (status, body) = call(&s, Method::GET, &path, Some(&wrong), None).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{path}: {body}");
        assert_eq!(body["error"], "forbidden_scope");
    }
    let right = scoped_token(&s, &boss, "viewer", &["projects:read"]).await;
    let (status, _) = call(&s, Method::GET, LIST, Some(&right), None).await;
    assert_eq!(status, StatusCode::OK);
    // nothing writes
    for method in [Method::POST, Method::PUT, Method::DELETE] {
        let (status, _) = call(&s, method, LIST, Some(&boss), Some(json!({}))).await;
        assert!(
            status == StatusCode::METHOD_NOT_ALLOWED,
            "{status}: the list only reads"
        );
    }
}

#[tokio::test]
async fn a_folder_is_listed_with_its_branches_and_gives_no_path_and_no_content() {
    let _turn = TURN.lock().await;
    let dir = folder("list");
    make_project(&dir, "b-second.eh3d", SECOND, "Second project");
    make_project(&dir, "A-first.eh3d", FIRST, "First project");
    std::fs::write(dir.join("notes.txt"), b"not a project").unwrap();
    std::fs::create_dir(dir.join("folder.eh3d")).unwrap();
    make_project(
        &dir.join("folder.eh3d"),
        "inside.eh3d",
        "00000000-0000-4000-8000-0000000000a3",
        "Inside",
    );
    let s = with_folder("folder-projects-list", &dir);
    let boss = admin(&s).await;
    let (status, body) = call(&s, Method::GET, LIST, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["schema"], "eh3d.project-list/1");
    assert_eq!(body["truncated"], false);
    let projects = body["projects"].as_array().unwrap();
    let files: Vec<&str> = projects
        .iter()
        .map(|p| p["file"].as_str().unwrap())
        .collect();
    // by name; the text file and the sub-folder (with its project inside) are not listed
    assert_eq!(files, ["A-first.eh3d", "b-second.eh3d"], "{body}");
    assert_eq!(projects[0]["id"], FIRST);
    assert_eq!(projects[0]["name"], "First project");
    let branches = projects[0]["branches"].as_array().unwrap();
    assert!(
        branches
            .iter()
            .any(|b| b["id"] == "pcb" && b["codes"].is_array()),
        "{body}"
    );
    // nothing of the disk and nothing of the content
    let text = body.to_string();
    assert!(!text.contains("content-that-must-stay-home"), "{text}");
    assert!(!text.contains(dir.to_string_lossy().as_ref()), "{text}");
    assert!(!text.contains("eh3d-folder-projects"), "{text}");
    // the branches of one project, by the identifier inside the file
    let (status, one) = call(
        &s,
        Method::GET,
        &format!("{LIST}/{SECOND}/branches"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{one}");
    assert_eq!(one["schema"], "eh3d.project-list/1");
    assert_eq!(one["id"], SECOND);
    assert_eq!(one["name"], "Second project");
    assert!(one["branches"]
        .as_array()
        .unwrap()
        .iter()
        .any(|b| b["id"] == "pcb"));
    assert!(!one.to_string().contains("content-that-must-stay-home"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_file_that_cannot_be_read_is_a_row_with_its_code_and_the_rest_is_listed() {
    let _turn = TURN.lock().await;
    let dir = folder("bad");
    make_project(&dir, "good.eh3d", FIRST, "Good");
    std::fs::write(dir.join("bad.eh3d"), b"this is not a zip file at all").unwrap();
    std::fs::write(dir.join("empty.eh3d"), b"").unwrap();
    let mut zeros = vec![0u8; 4096];
    zeros[..4].copy_from_slice(b"PK\x03\x04");
    std::fs::write(dir.join("cut.eh3d"), &zeros).unwrap();
    let s = with_folder("folder-projects-bad", &dir);
    let boss = admin(&s).await;
    let (status, body) = call(&s, Method::GET, LIST, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let projects = body["projects"].as_array().unwrap();
    assert_eq!(projects.len(), 4, "{body}");
    for name in ["bad.eh3d", "empty.eh3d", "cut.eh3d"] {
        let row = projects.iter().find(|p| p["file"] == name).unwrap();
        let code = row["error"]["code"].as_str().unwrap();
        assert!(code.starts_with("EH3D-"), "{name}: {row}");
        assert!(row.get("branches").is_none(), "{row}");
        assert_eq!(
            row["error"]["message"], "the file could not be read as a project",
            "{row}"
        );
        assert!(
            !row.to_string().contains(dir.to_string_lossy().as_ref()),
            "{row}"
        );
    }
    let good = projects.iter().find(|p| p["file"] == "good.eh3d").unwrap();
    assert_eq!(good["id"], FIRST);
    // a file with no readable identifier cannot be asked for by one
    let (status, body) = call(
        &s,
        Method::GET,
        &format!("{LIST}/bad.eh3d/branches"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert_eq!(body["error"], "unknown_project");
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_is_never_followed() {
    let _turn = TURN.lock().await;
    let dir = folder("links");
    let outside = folder("links-outside");
    make_project(&outside, "outside.eh3d", SECOND, "Outside");
    make_project(&dir, "real.eh3d", FIRST, "Real");
    std::os::unix::fs::symlink(outside.join("outside.eh3d"), dir.join("link.eh3d")).unwrap();
    std::os::unix::fs::symlink(&outside, dir.join("folder-link.eh3d")).unwrap();
    let s = with_folder("folder-projects-links", &dir);
    let boss = admin(&s).await;
    let (status, body) = call(&s, Method::GET, LIST, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let files: Vec<&str> = body["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["file"].as_str().unwrap())
        .collect();
    assert_eq!(files, ["real.eh3d"], "{body}");
    let (status, _) = call(
        &s,
        Method::GET,
        &format!("{LIST}/{SECOND}/branches"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_dir_all(&outside);
}

#[tokio::test]
async fn a_hostile_identifier_finds_nothing_and_opens_nothing() {
    let _turn = TURN.lock().await;
    let dir = folder("ids");
    make_project(&dir, "one.eh3d", FIRST, "One");
    let s = with_folder("folder-projects-ids", &dir);
    let boss = admin(&s).await;
    // text that looks like a path or a file name is only text: no project has it as its identifier
    for hostile in [
        "..%2F..%2Fetc%2Fpasswd",
        "..",
        "one.eh3d",
        "%2Fetc%2Fpasswd",
        "C%3A%5CWindows%5Cwin.ini",
        "00000000-0000-4000-8000-0000000000a1%00",
        "00000000-0000-4000-8000-0000000000A1",
        "%27%20OR%201%3D1",
    ] {
        let path = format!("{LIST}/{hostile}/branches");
        let (status, body) = call(&s, Method::GET, &path, Some(&boss), None).await;
        assert!(
            status == StatusCode::NOT_FOUND || status == StatusCode::BAD_REQUEST,
            "{hostile}: {status} {body}"
        );
        assert!(
            !body.to_string().contains(dir.to_string_lossy().as_ref()),
            "{hostile}: {body}"
        );
    }
    // control characters and a name that is too long are refused before the folder is read
    for hostile in ["%07".to_string(), "a%0Ab".to_string(), "x".repeat(201)] {
        let path = format!("{LIST}/{hostile}/branches");
        let (status, body) = call(&s, Method::GET, &path, Some(&boss), None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{hostile:.20}: {body}");
        assert_eq!(body["error"], "bad_request");
    }
    // the right identifier still answers
    let (status, _) = call(
        &s,
        Method::GET,
        &format!("{LIST}/{FIRST}/branches"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn a_folder_that_is_not_there_says_so_without_its_path() {
    let _turn = TURN.lock().await;
    let dir = std::env::temp_dir().join(format!(
        "eh3d-folder-projects-missing-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let s = with_folder("folder-projects-missing", &dir);
    let boss = admin(&s).await;
    for path in [LIST.to_string(), format!("{LIST}/{FIRST}/branches")] {
        let (status, body) = call(&s, Method::GET, &path, Some(&boss), None).await;
        assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR, "{path}: {body}");
        assert_eq!(body["error"], "project_folder_unreadable");
        assert!(!body.to_string().contains("eh3d-folder-projects"), "{body}");
    }
}

#[tokio::test]
async fn a_folder_with_more_projects_than_the_limit_is_cut_and_says_so() {
    let _turn = TURN.lock().await;
    let dir = folder("many");
    for i in 0..503 {
        std::fs::write(dir.join(format!("p{i:04}.eh3d")), b"x").unwrap();
    }
    let s = with_folder("folder-projects-many", &dir);
    let boss = admin(&s).await;
    let (status, body) = call(&s, Method::GET, LIST, Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["truncated"], true);
    assert_eq!(body["projects"].as_array().unwrap().len(), 500);
    assert_eq!(body["projects"][0]["file"], "p0000.eh3d");
    let _ = std::fs::remove_dir_all(&dir);
}
