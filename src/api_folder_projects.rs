// =============================================================================
// EH3D-SERVER - src/api_folder_projects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The list of the `.eh3d` project files of one folder of the server and of their branches, under `/api/v1/folder-projects`. The folder is the setting `project_folder` of
//! `server.cfg` (empty: off, `409 project_folder_off`); the server only reads it, lists the files directly in it (no sub-folder, no link) and gives the contract
//! `eh3d.project-list/1` of `eh3d_project::projectlist`: names, identifiers, branches, the notes as codes and the error code of a file that cannot be read. No path of the
//! disk and no content of any file leaves the server, and a branch that is encrypted is listed without being opened. These are not the projects of the store of the
//! applications (`/api/v1/apps/:app/projects`) nor the older ones of `/api/v1/projects`: those are records of the server, these are files that a person put in a folder.

use std::sync::atomic::{AtomicUsize, Ordering};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use eh3d_project::projectlist::{self, FolderList};
use serde_json::Value;

use crate::api::{need, need_scope, ApiError, ApiResult, Authed, Shared};
use crate::auth::Role;

/// The most readings of the folder at once: each one opens every project of the folder, so a crowd of requests is answered `429 queue_full` and not queued.
const MAX_AT_ONCE: usize = 2;

/// The longest the identifier of a project may be in the path (the contract cuts the ones it gives at this length).
const MAX_ID_CHARS: usize = projectlist::MAX_NAME_CHARS;

static READING: AtomicUsize = AtomicUsize::new(0);

/// One of the places to read the folder; given back when it is dropped, also when the reading panics.
struct Slot;

impl Slot {
    fn take() -> Option<Slot> {
        if READING.fetch_add(1, Ordering::SeqCst) >= MAX_AT_ONCE {
            READING.fetch_sub(1, Ordering::SeqCst);
            None
        } else {
            Some(Slot)
        }
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        READING.fetch_sub(1, Ordering::SeqCst);
    }
}

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/folder-projects", get(list_folder_projects))
        .route(
            "/api/v1/folder-projects/:id/branches",
            get(folder_project_branches),
        )
}

/// Reads the folder off the thread of the request. The text of an error of the disk is never given: it could hold a path.
async fn read_folder(s: &Shared) -> Result<(FolderList, std::path::PathBuf), ApiError> {
    let dir = s.cfg.project_folder.clone().ok_or_else(|| {
        ApiError::new(
            StatusCode::CONFLICT,
            "project_folder_off",
            "the setting project_folder of server.cfg is not set: the server lists no project files",
        )
    })?;
    let slot = Slot::take().ok_or_else(|| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "queue_full",
            "the folder of the projects is being read for other requests: try again in a moment",
        )
    })?;
    let shown = dir.clone();
    let list = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        projectlist::list_folder(&dir)
    })
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "project_folder_unreadable",
            "the folder of the projects could not be read",
        )
    })?
    .map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "project_folder_unreadable",
            "the folder of the projects could not be read",
        )
    })?;
    Ok((list, shown))
}

/// The message of the error of a file that could not be read is the one of the container, which names the file with the whole path: the path is taken out (the row
/// already says the file name), so that no path of the disk leaves the server.
fn scrub_paths(json: &mut Value, dir: &std::path::Path) {
    let dir_text = dir.to_string_lossy().into_owned();
    let Some(rows) = json.get_mut("projects").and_then(Value::as_array_mut) else {
        return;
    };
    for row in rows {
        let file = row
            .get("file")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let full = dir.join(&file).to_string_lossy().into_owned();
        if let Some(message) = row.pointer_mut("/error/message") {
            if let Some(text) = message.as_str() {
                let cleaned = text.replace(&full, &file).replace(&dir_text, "");
                *message = Value::String(cleaned);
            }
        }
    }
}

/// `GET /api/v1/folder-projects`: the projects of the folder with their branches (`eh3d.project-list/1`). Any login that reads projects sees the same list.
async fn list_folder_projects(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "projects:read")?;
    let (list, dir) = read_folder(&s).await?;
    let mut json = projectlist::to_json(&list);
    scrub_paths(&mut json, &dir);
    Ok(Json(json))
}

/// `GET /api/v1/folder-projects/{id}/branches`: the branches of the project whose identifier is `id` (the one inside the file, never a file name or a path). The first
/// file by name when two files carry the same identifier. A file that cannot be read has no identifier to ask for: it is in the list with its error.
async fn folder_project_branches(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "projects:read")?;
    if id.is_empty() || id.chars().count() > MAX_ID_CHARS || id.chars().any(char::is_control) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the identifier of a project is up to 200 characters with no control characters",
        ));
    }
    let (list, _) = read_folder(&s).await?;
    let found = list
        .projects
        .iter()
        .filter_map(|p| p.listing.as_ref())
        .find(|l| l.id == id)
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::NOT_FOUND,
                "unknown_project",
                "there is no project with this identifier in the folder of the projects",
            )
        })?;
    Ok(Json(projectlist::branches_json(found)))
}
