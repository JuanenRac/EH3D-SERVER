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

use std::collections::HashMap;
use std::path::{Path as DiskPath, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::{Json, Router};
use eh3d_project::projectlist::{self, FolderList, ProjectEntry};

use crate::api::{need, need_scope, ApiError, ApiResult, Authed, Shared};
use crate::auth::Role;
use crate::sync::Locked;

/// The most readings of the folder at once: each one opens every project of the folder, so a crowd of requests is answered `429 queue_full` and not queued.
const MAX_AT_ONCE: usize = 2;

/// The longest the identifier of a project may be in the path (the contract cuts the ones it gives at this length).
const MAX_ID_CHARS: usize = projectlist::MAX_NAME_CHARS;

static READING: AtomicUsize = AtomicUsize::new(0);

/// How long one request reads projects it has not read before; the ones left are read by the next requests (a project is read whole to check it, which takes a long
/// time for a big one).
const READ_BUDGET: Duration = Duration::from_secs(10);

/// The size and the time of change of a file: a row read for them is given again while they are the same.
type Stamp = (u64, Option<SystemTime>);

static ROWS: LazyLock<Mutex<HashMap<PathBuf, (Stamp, ProjectEntry)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The list of the folder as `projectlist::list_folder` gives it, reading only the files that changed since they were last read, for at most `budget`. Whether files
/// were left for later is the second value (the list says `truncated` then too).
fn scan(dir: &DiskPath, budget: Duration) -> std::io::Result<(FolderList, bool)> {
    let mut files: Vec<(PathBuf, Stamp)> = Vec::new();
    for item in std::fs::read_dir(dir)? {
        let Ok(item) = item else { continue };
        let path = item.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        let is_project = path
            .extension()
            .is_some_and(|e| e.to_string_lossy().eq_ignore_ascii_case("eh3d"));
        if meta.is_file() && is_project {
            files.push((path, (meta.len(), meta.modified().ok())));
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut truncated = files.len() > projectlist::MAX_PROJECTS;
    files.truncate(projectlist::MAX_PROJECTS);
    ROWS.locked().retain(|path, _| {
        path.parent() != Some(dir) || files.binary_search_by(|f| f.0.cmp(path)).is_ok()
    });
    let started = Instant::now();
    let mut left = false;
    // a row with an error is not final (another program may hold the file, or a permission may change without the date changing): it is read again, after the files that
    // were never read so that a failing one never keeps the others waiting, and given as it was when the time is over
    let mut rows: Vec<Option<ProjectEntry>> = vec![None; files.len()];
    let mut to_read = Vec::new();
    let mut to_retry = Vec::new();
    for (n, (path, stamp)) in files.iter().enumerate() {
        let known = ROWS
            .locked()
            .get(path)
            .filter(|(s, _)| s == stamp)
            .map(|(_, row)| row.clone());
        match known {
            Some(row) if row.error.is_none() => rows[n] = Some(row),
            Some(row) => {
                rows[n] = Some(row);
                to_retry.push(n);
            }
            None => to_read.push(n),
        }
    }
    for n in to_read.into_iter().chain(to_retry) {
        let (path, stamp) = files[n].clone();
        if started.elapsed() >= budget {
            left |= rows[n].is_none();
            continue;
        }
        let mut row = projectlist::project_entry(&path);
        // swapped for a link while it was read: what was read is not given
        if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
            row.listing = None;
            row.error = Some(projectlist::EntryError {
                code: "EH3D-PKG-000".into(),
                message: String::new(),
            });
        }
        if let Some(error) = row.error.as_mut() {
            error.message = UNREADABLE.into();
        }
        ROWS.locked().insert(path, (stamp, row.clone()));
        rows[n] = Some(row);
    }
    let projects = rows.into_iter().flatten().collect();
    truncated |= left;
    Ok((
        FolderList {
            projects,
            truncated,
        },
        left,
    ))
}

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
async fn read_folder(s: &Shared) -> Result<(FolderList, bool), ApiError> {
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
    let (list, left) = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        scan(&dir, READ_BUDGET)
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
    Ok((list, left))
}

/// The words for a file that could not be read. The message of the container names the file with its path and the entries its author chose, so none of it is given:
/// the code says what is wrong.
const UNREADABLE: &str = "the file could not be read as a project";

/// `GET /api/v1/folder-projects`: the projects of the folder with their branches (`eh3d.project-list/1`). Any login that reads projects sees the same list.
async fn list_folder_projects(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "projects:read")?;
    let (list, _) = read_folder(&s).await?;
    Ok(Json(projectlist::to_json(&list)))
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
    let (list, left) = read_folder(&s).await?;
    let found = list
        .projects
        .iter()
        .filter_map(|p| p.listing.as_ref())
        .find(|l| l.id == id)
        .ok_or_else(|| {
            if left {
                return ApiError::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    "queue_full",
                    "the projects of the folder are not all read yet: try again in a moment",
                );
            }
            ApiError::new(
                StatusCode::NOT_FOUND,
                "unknown_project",
                "there is no project with this identifier in the folder of the projects",
            )
        })?;
    Ok(Json(projectlist::branches_json(found)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_read_once_and_what_does_not_fit_in_the_time_is_left_for_later() {
        let dir = std::env::temp_dir().join(format!("eh3d-folder-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.eh3d"), b"not a project").unwrap();
        // no time: nothing is read, and the list says it is cut
        let (list, left) = scan(&dir, Duration::ZERO).unwrap();
        assert!(left && list.truncated && list.projects.is_empty());
        let (list, left) = scan(&dir, Duration::from_secs(60)).unwrap();
        assert!(!left && !list.truncated);
        assert_eq!(list.projects.len(), 1);
        // read before and unchanged: given with no time at all
        let (again, left) = scan(&dir, Duration::ZERO).unwrap();
        assert!(!left);
        assert_eq!(again.projects, list.projects);
        // changed: it has to be read again
        std::fs::write(dir.join("a.eh3d"), b"still not a project, and longer").unwrap();
        assert!(scan(&dir, Duration::ZERO).unwrap().1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_row_with_an_error_is_read_again_and_given_as_it_was_when_there_is_no_time() {
        let dir = std::env::temp_dir().join(format!("eh3d-folder-retry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.eh3d");
        std::fs::write(&path, b"not a project").unwrap();
        let (first, _) = scan(&dir, Duration::from_secs(60)).unwrap();
        assert!(first.projects[0].error.is_some());
        let stamp = ROWS.locked()[&path].0;
        // no time to try again: the row is still in the list and the list is not cut
        let (again, left) = scan(&dir, Duration::ZERO).unwrap();
        assert!(!left && !again.truncated);
        assert_eq!(again.projects, first.projects);
        // a mark left in the kept row is gone once the file is read again, with the same size and date
        ROWS.locked()
            .get_mut(&path)
            .unwrap()
            .1
            .error
            .as_mut()
            .unwrap()
            .code = "KEPT".into();
        let (read, _) = scan(&dir, Duration::from_secs(60)).unwrap();
        assert_ne!(read.projects[0].error.as_ref().unwrap().code, "KEPT");
        assert_eq!(ROWS.locked()[&path].0, stamp);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
