// =============================================================================
// EH3D-SERVER - src/api_fabrication.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Fabrication: the branches of manufacture (`code`, `firmware`, `assembly`, `test`, `production`, `product`) of an `.eh3d` file that a project of the store holds,
//! the package for a factory and the return of a lot (EH3D-SPEC 1.1), under `/api/v1/apps/:app/projects/:id/fabrication?file=<name>.eh3d`. Behind the switch
//! `fabrication_enabled`, off by default.
//!
//! The formats and their rules are those of the crate `eh3d-project`: nothing is checked a second way here. The file is read from the store into a temporary folder,
//! worked on there and written back as a new version of it, so `If-Match`, the lock, the quota and the old versions of the store hold for it too. The server builds,
//! runs, programs and moves nothing.
//!
//! The signature of a package is made on the computer of its owner (chapter 10.3 of the specification): `export/prepare` answers the bytes to sign, the client signs
//! them with a key the server never sees, and `export/sign` puts the signature in, checks it against the public key and gives the file. Nothing unsigned leaves.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path as DiskPath, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine as _;
use eh3d_container::{AtomicOptions, ContainerError};
use eh3d_project::export::{self, ExportOptions, Profile, PROFILES};
use eh3d_project::manufacture::{self, BRANCHES, INVENTORY_FILE};
use eh3d_project::{
    appbranch, inventory, results, Checks, Ed25519Keyring, NewProject, OpenOptions, Password,
    Project, SaveOptions, SignatureStatus, Signer, Verifier,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::{need, need_scope, note, ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::api_pstore::{app_of, bytes_of, download_name, if_match};
use crate::audit::iso;
use crate::auth::{Identity, Role};
use crate::config::ServerConfig;
use crate::jobs::now;
use crate::pstore::{check_file_name, read_verified, tag_matches, PError, Version};
use crate::sync::Locked;

/// The most fabrication requests that read or write a file at once; the next one is answered `429 queue_full`.
const MAX_AT_ONCE: usize = 3;
/// The most packages of one server that wait for their signature.
const MAX_PENDING: usize = 4;
/// How long a package waits for its signature.
const PENDING_FOR: Duration = Duration::from_secs(600);
/// The longest text of a revision, a time or a profile name.
const MAX_TEXT: usize = 200;

/// Requests at work now, by the temporary folder of their server: one process may hold more than one.
static BUSY: LazyLock<Mutex<HashMap<PathBuf, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));
static PENDING: LazyLock<Mutex<HashMap<String, Pending>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// A folder of its own under the temporary folder of the store, removed when it is dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(base: &DiskPath) -> Result<Scratch, ApiError> {
        let dir = base.join(format!("fab-{:032x}", rand::random::<u128>()));
        std::fs::create_dir_all(&dir).map_err(|_| PError::Storage)?;
        Ok(Scratch(dir))
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A package that waits for the signature of the owner. The private key is never here.
struct Pending {
    owner: String,
    app: String,
    project: String,
    scratch: Scratch,
    public_key: [u8; 32],
    message: Vec<u8>,
    download: String,
    since: Instant,
}

/// One of the places to work on a file; given back when it is dropped.
struct Slot(PathBuf);

impl Slot {
    fn take(place: PathBuf) -> Result<Slot, ApiError> {
        let mut at_work = BUSY.locked();
        let count = at_work.entry(place.clone()).or_insert(0);
        if *count >= MAX_AT_ONCE {
            return Err(busy());
        }
        *count += 1;
        Ok(Slot(place))
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        let mut at_work = BUSY.locked();
        if let Some(count) = at_work.get_mut(&self.0) {
            *count -= 1;
            if *count == 0 {
                at_work.remove(&self.0);
            }
        }
    }
}

fn busy() -> ApiError {
    ApiError::new(
        StatusCode::TOO_MANY_REQUESTS,
        "queue_full",
        "other fabrication requests are being worked on: try again in a moment",
    )
}

pub fn routes(cfg: &ServerConfig) -> Router<Shared> {
    // the file of a factory is at most a file of the store; a branch written as base64 is a third bigger
    let file_limit = (cfg.project_max_file_mb as usize + 1) * 1024 * 1024;
    let json_limit = file_limit / 3 * 4 + 1024 * 1024;
    Router::new()
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication",
            get(overview).post(create_file),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/branches/:branch",
            get(read_branch)
                .put(write_branch)
                .layer(DefaultBodyLimit::max(json_limit)),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/branches/:branch/content",
            get(read_content),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/export/plan",
            post(export_plan),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/export/prepare",
            post(export_prepare),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/export/sign",
            post(export_sign),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/results/inspect",
            post(inspect_results).layer(DefaultBodyLimit::max(file_limit)),
        )
        .route(
            "/api/v1/apps/:app/projects/:id/fabrication/results",
            post(import_results).layer(DefaultBodyLimit::max(file_limit)),
        )
}

// ----- shared ----------------------------------------------------------------------------------

/// The role, the scope, the application and the switch, in that order.
fn allowed(s: &Shared, who: &Identity, app: &str, write: bool) -> Result<(), ApiError> {
    if write {
        need(who, Role::Operator)?;
        need_scope(who, "projects:write")?;
    } else {
        need(who, Role::Viewer)?;
        need_scope(who, "projects:read")?;
    }
    app_of(s, app)?;
    if !s.policy.get().fabrication_enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "fabrication_off",
            "Fabrication is off: an administrator switches it on (fabrication_enabled)",
        ));
    }
    Ok(())
}

fn file_name(file: Option<String>) -> Result<String, ApiError> {
    let name = file.unwrap_or_default();
    if !name.to_ascii_lowercase().ends_with(".eh3d") || check_file_name(&name).is_err() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_fabrication_file",
            "give in ?file= the name of an .eh3d file of the project",
        ));
    }
    Ok(name)
}

/// The words of a refusal of the container. A failure of the disk says nothing, since its text could hold a path.
fn refused(e: ContainerError) -> ApiError {
    match e {
        ContainerError::Rejected(v) => {
            let detail = match &v.entry {
                Some(entry) => format!("{v} ({entry})"),
                None => v.to_string(),
            };
            ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "fabrication_refused",
                detail,
            )
        }
        ContainerError::Io(_) => PError::Storage.into(),
    }
}

fn open(path: &DiskPath) -> Result<Project, ApiError> {
    Project::open(path, &OpenOptions::default()).map_err(refused)
}

/// The current version of the file, copied into a folder of its own.
struct Work {
    scratch: Scratch,
    path: PathBuf,
    sha: String,
}

fn load(s: &Shared, who: &Identity, app: &str, id: &str, file: &str) -> Result<Work, ApiError> {
    let (version, blob, base) = {
        let book = s.pstore.book.locked();
        let (version, blob) = book.locate(app, id, who, file, None)?;
        (version, blob, book.scratch())
    };
    let bytes = read_verified(&blob, &version)?;
    let scratch = Scratch::new(&base)?;
    let path = scratch.file("project.eh3d");
    std::fs::write(&path, &bytes).map_err(|_| PError::Storage)?;
    Ok(Work {
        scratch,
        path,
        sha: version.sha256,
    })
}

/// The tag the client gave has to name the version that was read: 428 without one (unless the store does not ask for it), 412 for another.
fn precondition(s: &Shared, given: Option<&str>, current: &str) -> Result<(), ApiError> {
    match given {
        None if s.cfg.project_require_if_match => Err(PError::PreconditionRequired.into()),
        Some(tag) if !tag_matches(tag, current) => Err(PError::PreconditionFailed.into()),
        _ => Ok(()),
    }
}

/// Keeps the file that was worked on as the next version, if the store still has the one it was made from.
fn commit(
    s: &Shared,
    who: &Identity,
    app: &str,
    id: &str,
    file: &str,
    work: &Work,
    comment: &str,
) -> Result<Version, ApiError> {
    let bytes = std::fs::read(&work.path).map_err(|_| PError::Storage)?;
    let outcome = s.pstore.book.locked().put_file(
        app,
        id,
        who,
        file,
        &bytes,
        Some(&work.sha),
        comment,
        now(),
    )?;
    if outcome.created {
        let version = outcome.version.n.to_string();
        note(
            s,
            "fabrication_write",
            who,
            &[
                ("app", app),
                ("project", id),
                ("file", file),
                ("version", &version),
                ("what", comment),
            ],
        );
        s.announce_file("project.file", app, id, file, &outcome.version, who);
    }
    Ok(outcome.version)
}

fn place_of(s: &Shared) -> PathBuf {
    s.pstore.book.locked().scratch()
}

async fn work<T: Send + 'static>(
    place: PathBuf,
    f: impl FnOnce() -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let slot = Slot::take(place)?;
    tokio::task::spawn_blocking(move || {
        let _slot = slot;
        f()
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
}

fn tagged(status: StatusCode, sha: &str, body: Value) -> Response {
    (status, [(header::ETAG, format!("\"{sha}\""))], Json(body)).into_response()
}

#[derive(Deserialize)]
struct FileQuery {
    file: Option<String>,
    name: Option<String>,
    pubkey: Option<String>,
    replace: Option<bool>,
    accept_unsigned: Option<bool>,
}

// ----- the file and its branches ---------------------------------------------------------------

fn summary(project: &Project, id: &str) -> Option<Value> {
    let b = project.branch(id)?;
    let names: Vec<&String> = b.files.keys().filter(|n| *n != "branch.json").collect();
    let bytes: u64 = names
        .iter()
        .filter_map(|n| b.files.get(*n))
        .map(|f| f.size)
        .sum();
    let lots: BTreeSet<&str> = names
        .iter()
        .filter(|_| id == "production")
        .filter_map(|n| n.strip_prefix("lots/")?.split_once('/').map(|(lot, _)| lot))
        .collect();
    Some(json!({
        "id": id,
        "manufacture": BRANCHES.contains(&id),
        "files": names.len(),
        "bytes": bytes,
        "encrypted": b.is_encrypted(),
        "sealed": b.is_sealed(),
        "record": b.files.contains_key(&format!("{id}.json")),
        "inventory": b.files.contains_key(INVENTORY_FILE),
        "lots": lots,
    }))
}

fn view_of(project: &mut Project, file: &str, sha: &str) -> Value {
    let findings: Vec<Value> = project
        .diagnose(&Checks::default())
        .into_iter()
        .map(|f| {
            json!({
                "level": if f.is_error() { "error" } else { "warning" },
                "code": f.code.to_string(),
                "detail": f.detail,
                "branch": f.branch,
            })
        })
        .collect();
    let ids: Vec<String> = project.branches().map(|b| b.id.clone()).collect();
    let branches: Vec<Value> = ids.iter().filter_map(|id| summary(project, id)).collect();
    let profiles: Vec<Value> = PROFILES
        .iter()
        .filter_map(|name| Profile::of_suite(name))
        .map(|p| json!(p))
        .collect();
    json!({
        "file": file,
        "tag": sha,
        "project_id": project.record().id,
        "name": project.record().name,
        "units": project.record().units,
        "signed": project.record().signature.is_some(),
        "branches": branches,
        "findings": findings,
        "profiles": profiles,
    })
}

async fn overview(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, false)?;
    let file = file_name(q.file)?;
    let (sha, view) = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let view = view_of(&mut open(&w.path)?, &file, &w.sha);
        Ok((w.sha, view))
    })
    .await?;
    Ok(tagged(StatusCode::OK, &sha, view))
}

#[derive(Deserialize)]
struct NewFile {
    name: String,
    units: Option<String>,
}

async fn create_file(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
    ApiJson(b): ApiJson<NewFile>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, true)?;
    let file = file_name(q.file)?;
    let name = b.name.trim().to_string();
    let units = b.units.unwrap_or_else(|| "millimetres".into());
    if name.is_empty() || name.chars().count() > MAX_TEXT || units.chars().count() > MAX_TEXT {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_name",
            "a project needs a name of at most 200 characters",
        ));
    }
    let (sha, view) = work(place_of(&s), move || {
        let base = {
            let book = s.pstore.book.locked();
            match book.locate(&app, &id, &who, &file, None) {
                Ok(_) => {
                    return Err(ApiError::new(
                        StatusCode::CONFLICT,
                        "fabrication_file_exists",
                        "the project has that file already",
                    ))
                }
                Err(PError::UnknownFile) => book.scratch(),
                Err(e) => return Err(e.into()),
            }
        };
        let scratch = Scratch::new(&base)?;
        let path = scratch.file("project.eh3d");
        let new = NewProject {
            id: appbranch::new_project_id()
                .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?,
            name,
            units,
            created: Some(iso(now())),
        };
        Project::create(
            &path,
            new,
            &OpenOptions::default(),
            &AtomicOptions::default(),
        )
        .map_err(refused)?;
        let bytes = std::fs::read(&path).map_err(|_| PError::Storage)?;
        let outcome = s.pstore.book.locked().put_file(
            &app,
            &id,
            &who,
            &file,
            &bytes,
            None,
            "new project",
            now(),
        )?;
        note(
            &s,
            "fabrication_create",
            &who,
            &[("app", &app), ("project", &id), ("file", &file)],
        );
        s.announce_file("project.file", &app, &id, &file, &outcome.version, &who);
        let sha = outcome.version.sha256;
        let view = view_of(&mut open(&path)?, &file, &sha);
        Ok((sha, view))
    })
    .await?;
    Ok(tagged(StatusCode::CREATED, &sha, view))
}

fn known_branch(branch: &str) -> Result<(), ApiError> {
    if BRANCHES.contains(&branch) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "unknown_fabrication_branch",
            "the branches of manufacture are code, firmware, assembly, test, production and product",
        ))
    }
}

fn branch_view(project: &mut Project, branch: &str, sha: &str) -> Result<Value, ApiError> {
    let mut out = Map::new();
    out.insert("branch".into(), json!(branch));
    out.insert("tag".into(), json!(sha));
    let found = project.branch(branch).map(|b| {
        let files: Vec<Value> = b
            .files
            .iter()
            .filter(|(n, _)| n.as_str() != "branch.json")
            .map(|(n, f)| json!({ "name": n, "size": f.size, "sha256": f.sha256 }))
            .collect();
        (b.is_encrypted(), files)
    });
    let (encrypted, files) = found.clone().unwrap_or((false, Vec::new()));
    out.insert("exists".into(), json!(found.is_some()));
    out.insert("encrypted".into(), json!(encrypted));
    out.insert("files".into(), json!(files));
    let mut record = Value::Null;
    let mut warnings: Vec<String> = Vec::new();
    if found.is_some() && !encrypted {
        if branch == "production" {
            let lots: Map<String, Value> = manufacture::read_lots(project)
                .map_err(refused)?
                .into_iter()
                .map(|(name, lot)| {
                    let view =
                        json!({ "record": lot.record, "units": lot.units, "issues": lot.issues });
                    (name, view)
                })
                .collect();
            out.insert("lots".into(), Value::Object(lots));
        } else {
            let name = format!("{branch}.json");
            if project
                .branch(branch)
                .is_some_and(|b| b.files.contains_key(&name))
            {
                let bytes = project.read_entry(branch, &name).map_err(refused)?;
                record = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
            }
            if project
                .branch(branch)
                .is_some_and(|b| b.files.contains_key(INVENTORY_FILE))
            {
                let bytes = project
                    .read_entry(branch, INVENTORY_FILE)
                    .map_err(refused)?;
                warnings = inventory::document_warnings(&bytes).unwrap_or_default();
            }
        }
    }
    out.insert("record".into(), record);
    out.insert("warnings".into(), json!(warnings));
    Ok(Value::Object(out))
}

async fn read_branch(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id, branch)): Path<(String, String, String)>,
    Query(q): Query<FileQuery>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, false)?;
    known_branch(&branch)?;
    let file = file_name(q.file)?;
    let (sha, view) = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let view = branch_view(&mut open(&w.path)?, &branch, &w.sha)?;
        Ok((w.sha, view))
    })
    .await?;
    Ok(tagged(StatusCode::OK, &sha, view))
}

async fn read_content(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id, branch)): Path<(String, String, String)>,
    Query(q): Query<FileQuery>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, false)?;
    known_branch(&branch)?;
    let file = file_name(q.file)?;
    let name = q.name.unwrap_or_default();
    // reading the files of the sources one by one is downloading them
    if (branch == "code" || name.starts_with("origin/")) && !crate::sources::may_download(&who) {
        return Err(crate::sources::refusal());
    }
    let bytes = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let mut project = open(&w.path)?;
        let found = project
            .branch(&branch)
            .map(|b| (b.is_encrypted(), b.files.contains_key(&name)));
        match found {
            Some((_, true)) if name == "branch.json" => Err(PError::UnknownFile.into()),
            Some((true, true)) => Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "fabrication_refused",
                "EH3D-PKG-023: the branch is encrypted",
            )),
            Some((false, true)) => project.read_entry(&branch, &name).map_err(refused),
            _ => Err(PError::UnknownFile.into()),
        }
    })
    .await?;
    Ok((
        [(header::CONTENT_TYPE, "application/octet-stream")],
        Body::from(bytes),
    )
        .into_response())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BranchWrite {
    record: Option<Map<String, Value>>,
    #[serde(default)]
    files: BTreeMap<String, String>,
    #[serde(default)]
    remove: Vec<String>,
}

async fn write_branch(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id, branch)): Path<(String, String, String)>,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
    ApiJson(b): ApiJson<BranchWrite>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, true)?;
    known_branch(&branch)?;
    if branch == "production" {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "production_by_import",
            "production is written by importing the return of a factory",
        ));
    }
    let file = file_name(q.file)?;
    let tag = if_match(&headers);
    let (sha, view) = work(place_of(&s), move || {
        let mut added = BTreeMap::new();
        for (name, text) in b.files {
            if name == "branch.json" || name == format!("{branch}.json") {
                return Err(ApiError::new(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    "bad_filename",
                    "branch.json is written by the server and the record goes in the field record",
                ));
            }
            check_file_name(&name)?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(text.as_bytes())
                .map_err(|_| {
                    ApiError::new(
                        StatusCode::UNPROCESSABLE_ENTITY,
                        "bad_request",
                        format!("the file {name} is not base64"),
                    )
                })?;
            added.insert(name, bytes);
        }
        let mut w = load(&s, &who, &app, &id, &file)?;
        precondition(&s, tag.as_deref(), &w.sha)?;
        let mut project = open(&w.path)?;
        if project.branch(&branch).is_some_and(|x| x.is_encrypted()) {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "fabrication_refused",
                "EH3D-PKG-023: the branch is encrypted and is not written over",
            ));
        }
        let mut files = manufacture::read_files(&mut project, &branch)
            .map_err(refused)?
            .unwrap_or_default();
        for name in &b.remove {
            if files.remove(name).is_none() {
                return Err(PError::UnknownFile.into());
            }
        }
        files.extend(added);
        if let Some(record) = b.record {
            let bytes = manufacture::record_bytes(&Value::Object(record)).map_err(refused)?;
            files.insert(format!("{branch}.json"), bytes);
        }
        let signed = project.record().signature.is_some();
        let options = SaveOptions {
            modified: Some(iso(now())),
            ..SaveOptions::default()
        };
        let project =
            manufacture::write_files(project, &branch, files, env!("CARGO_PKG_VERSION"), &options)
                .map_err(refused)?;
        let unsigned = signed && project.record().signature.is_none();
        drop(project);
        let version = commit(
            &s,
            &who,
            &app,
            &id,
            &file,
            &w,
            &format!("fabrication {branch}"),
        )?;
        w.sha = version.sha256;
        let mut view = branch_view(&mut open(&w.path)?, &branch, &w.sha)?;
        view["signature_removed"] = json!(unsigned);
        Ok((w.sha, view))
    })
    .await?;
    Ok(tagged(StatusCode::OK, &sha, view))
}

// ----- the package for a factory ---------------------------------------------------------------

#[derive(Deserialize)]
#[serde(untagged)]
enum ProfileChoice {
    OfSuite(String),
    Edited(Profile),
}

#[derive(Deserialize)]
struct ExportBody {
    profile: ProfileChoice,
    #[serde(default)]
    include: BTreeSet<String>,
    #[serde(default)]
    exclude: BTreeSet<String>,
    #[serde(default)]
    mark: BTreeSet<String>,
    revision: Option<String>,
    created: Option<String>,
}

#[derive(Deserialize)]
struct PrepareBody {
    #[serde(flatten)]
    export: ExportBody,
    public_key: String,
    /// Branches of the package to encrypt, with their passwords.
    #[serde(default)]
    encrypt: BTreeMap<String, String>,
}

fn bad_export(why: &str) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "bad_request",
        why.to_string(),
    )
}

/// The options of the crate; the sources and the developer profile are for an administrator.
fn options_of(body: ExportBody, who: &Identity) -> Result<ExportOptions, ApiError> {
    let profile = match body.profile {
        ProfileChoice::OfSuite(name) => Profile::of_suite(&name).ok_or_else(|| {
            bad_export("the profiles are pcb-fab, assembly, ems, developer and return")
        })?,
        ProfileChoice::Edited(profile) => profile,
    };
    let long = |t: &Option<String>| t.as_ref().is_some_and(|t| t.chars().count() > MAX_TEXT);
    if profile.profile.chars().count() > MAX_TEXT || long(&body.revision) || long(&body.created) {
        return Err(bad_export(
            "the name of a profile, a revision and a time are at most 200 characters",
        ));
    }
    if (profile.profile == "developer" || !body.mark.is_empty()) && who.role < Role::Admin {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an administrator exports sources (the developer profile and the marks code, cad and origin)",
        ));
    }
    let mut options = ExportOptions::new(profile);
    options.include = body.include;
    options.exclude = body.exclude;
    options.marked = body.mark;
    options.revision = body.revision;
    options.created = body.created.or_else(|| Some(iso(now())));
    Ok(options)
}

fn report_view(report: &export::Report) -> Value {
    let files: Vec<Value> = report
        .files
        .iter()
        .map(|(name, size)| json!({ "name": name, "size": size }))
        .collect();
    json!({ "files": files, "left_out": report.left_out, "warnings": report.warnings })
}

async fn export_plan(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
    ApiJson(b): ApiJson<ExportBody>,
) -> ApiResult {
    allowed(&s, &who, &app, false)?;
    let file = file_name(q.file)?;
    let options = options_of(b, &who)?;
    let view = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let mut project = open(&w.path)?;
        let package = export::plan(&mut project, &options).map_err(refused)?;
        let mut view = report_view(package.report());
        view["tag"] = json!(w.sha);
        Ok(view)
    })
    .await?;
    Ok(Json(view))
}

/// Signs nothing: it keeps the bytes it was asked to sign and gives a signature of zeros, which is replaced before anything leaves.
struct Recorder<'a> {
    key_id: &'a str,
    message: Mutex<Vec<u8>>,
}

impl Signer for Recorder<'_> {
    fn algorithm(&self) -> &str {
        eh3d_project::ed25519::ALGORITHM
    }
    fn key_id(&self) -> &str {
        self.key_id
    }
    fn sign(&self, message: &[u8]) -> Vec<u8> {
        *self.message.locked() = message.to_vec();
        vec![0; 64]
    }
}

/// The signature the owner made, put where it belongs.
struct Given<'a> {
    key_id: &'a str,
    signature: Vec<u8>,
}

impl Signer for Given<'_> {
    fn algorithm(&self) -> &str {
        eh3d_project::ed25519::ALGORITHM
    }
    fn key_id(&self) -> &str {
        self.key_id
    }
    fn sign(&self, _message: &[u8]) -> Vec<u8> {
        self.signature.clone()
    }
}

fn key_of(text: &str) -> Result<[u8; 32], ApiError> {
    let mut key = [0u8; 32];
    hex::decode_to_slice(text.trim(), &mut key)
        .map_err(|_| bad_export("the public key is 64 hexadecimal digits"))?;
    Ok(key)
}

/// Encrypts branches of the package before it is signed. What has to be read by the receiver is not encrypted.
fn encrypt(
    mut package: Project,
    passwords: BTreeMap<String, String>,
    warnings: &mut Vec<String>,
) -> Result<Project, ApiError> {
    for (branch, text) in passwords {
        let password = Password::new(text);
        if ["common", "firmware", "production"].contains(&branch.as_str()) {
            return Err(bad_export(
                "common, firmware and production are not encrypted: the receiver has to check them",
            ));
        }
        if package.branch(&branch).is_none() {
            return Err(bad_export(
                "only a branch that is in the package is encrypted",
            ));
        }
        if !password.is_long_enough() {
            return Err(bad_export(
                "the password of a branch has at least 12 characters",
            ));
        }
        package = package
            .encrypt_branch(&branch, &password, "branch-key", &SaveOptions::default())
            .map_err(refused)?;
        warnings.push(format!(
            "{branch} is encrypted: send its password another way than the file"
        ));
    }
    Ok(package)
}

fn expire(pending: &mut HashMap<String, Pending>) {
    pending.retain(|_, p| p.since.elapsed() < PENDING_FOR);
}

async fn export_prepare(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
    ApiJson(b): ApiJson<PrepareBody>,
) -> ApiResult {
    allowed(&s, &who, &app, true)?;
    // the passwords of the branches travel in the request: only over HTTPS or from this computer
    let address = peer.map(|ConnectInfo(a)| a.ip());
    if !b.encrypt.is_empty() && !crate::api::safe_for_passwords(address, &headers) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "https_required_for_passwords",
            "the passwords of the branches are taken only through HTTPS or from the computer of the server",
        ));
    }
    let file = file_name(q.file)?;
    let public_key = key_of(&b.public_key)?;
    let options = options_of(b.export, &who)?;
    let passwords = b.encrypt;
    let view = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let mut project = open(&w.path)?;
        let plan = export::plan(&mut project, &options).map_err(refused)?;
        let mut report = plan.report().clone();
        let out = w.scratch.file("package.eh3d");
        let key_id = eh3d_project::ed25519::key_id_of(&public_key);
        let recorder = Recorder {
            key_id: &key_id,
            message: Mutex::new(Vec::new()),
        };
        let package = plan
            .write(project, &out, &recorder, false, &AtomicOptions::default())
            .map_err(refused)?;
        drop(encrypt(package, passwords, &mut report.warnings)?);
        // the bytes to sign are those of the package as it is now, worked out on a copy of it
        let probe = w.scratch.file("probe.eh3d");
        std::fs::copy(&out, &probe).map_err(|_| PError::Storage)?;
        drop(
            open(&probe)?
                .sign_project_replacing(&recorder, &SaveOptions::default())
                .map_err(refused)?,
        );
        let message = recorder.message.locked().clone();
        let _ = std::fs::remove_file(&probe);
        let _ = std::fs::remove_file(&w.path);
        let export_id = format!("x-{:032x}", rand::random::<u128>());
        let profile = options.profile.profile.clone();
        let stem = file.rsplit('/').next().unwrap_or(&file);
        let stem = stem.get(..stem.len() - ".eh3d".len()).unwrap_or(stem);
        let mut view = report_view(&report);
        view["export_id"] = json!(export_id);
        view["algorithm"] = json!(eh3d_project::ed25519::ALGORITHM);
        view["key_id"] = json!(key_id);
        view["to_sign"] = json!(base64::engine::general_purpose::STANDARD.encode(&message));
        view["expires_s"] = json!(PENDING_FOR.as_secs());
        let mut pending = PENDING.locked();
        expire(&mut pending);
        let here = w.scratch.0.parent().map(DiskPath::to_path_buf);
        let waiting = pending
            .values()
            .filter(|p| p.scratch.0.parent().map(DiskPath::to_path_buf) == here)
            .count();
        if waiting >= MAX_PENDING {
            return Err(busy());
        }
        pending.insert(
            export_id,
            Pending {
                owner: who.owner(),
                app: app.clone(),
                project: id.clone(),
                scratch: w.scratch,
                public_key,
                message,
                download: format!("{}-{}", download_name(stem), download_name(&profile)),
                since: Instant::now(),
            },
        );
        drop(pending);
        note(
            &s,
            "fabrication_export_prepare",
            &who,
            &[("app", &app), ("project", &id), ("profile", &profile)],
        );
        Ok(view)
    })
    .await?;
    Ok(Json(view))
}

#[derive(Deserialize)]
struct SignBody {
    export_id: String,
    signature: String,
}

fn unknown_export() -> ApiError {
    ApiError::new(
        StatusCode::NOT_FOUND,
        "unknown_fabrication_export",
        "there is no package waiting with this identifier: prepare it again",
    )
}

fn bad_signature() -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "bad_fabrication_signature",
        "the signature does not verify with the public key",
    )
}

async fn export_sign(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    ApiJson(b): ApiJson<SignBody>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, true)?;
    let signature = hex::decode(b.signature.trim())
        .ok()
        .filter(|x| x.len() == 64)
        .ok_or_else(bad_signature)?;
    let (bytes, download) = work(place_of(&s), move || {
        let owner = who.owner();
        let item = {
            let mut pending = PENDING.locked();
            expire(&mut pending);
            let mine = pending
                .get(&b.export_id)
                .is_some_and(|p| p.owner == owner && p.app == app && p.project == id);
            if !mine {
                return Err(unknown_export());
            }
            // the store may have changed who sees the project since it was prepared
            s.pstore.book.locked().visible(&app, &id, &who)?;
            pending.remove(&b.export_id).ok_or_else(unknown_export)?
        };
        let signed = sign_copy(&item, signature);
        match signed {
            Ok(bytes) => {
                note(
                    &s,
                    "fabrication_export",
                    &who,
                    &[("app", &app), ("project", &id)],
                );
                Ok((bytes, item.download.clone()))
            }
            Err(e) => {
                // a wrong signature can be made again
                PENDING.locked().insert(b.export_id, item);
                Err(e)
            }
        }
    })
    .await?;
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/zip")
        .header(
            header::CONTENT_DISPOSITION,
            format!("attachment; filename=\"{download}.eh3d\""),
        )
        .body(Body::from(bytes))
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))
}

/// The package with the signature, checked; the one that waits is left as it was.
fn sign_copy(item: &Pending, signature: Vec<u8>) -> Result<Vec<u8>, ApiError> {
    let mut keys = Ed25519Keyring::new();
    let key_id = keys
        .add(&item.public_key)
        .map_err(|_| bad_export("the public key is not usable"))?;
    let verifier: &dyn Verifier = &keys;
    if verifier.verify(
        eh3d_project::ed25519::ALGORITHM,
        &key_id,
        &item.message,
        &signature,
    ) != eh3d_project::security::VerifyOutcome::Valid
    {
        return Err(bad_signature());
    }
    let out = item.scratch.file("signed.eh3d");
    std::fs::copy(item.scratch.file("package.eh3d"), &out).map_err(|_| PError::Storage)?;
    let given = Given {
        key_id: &key_id,
        signature,
    };
    let package = open(&out)?
        .sign_project_replacing(&given, &SaveOptions::default())
        .map_err(refused)?;
    if !matches!(
        package.project_signature(Some(verifier)),
        SignatureStatus::Valid(_)
    ) {
        return Err(bad_signature());
    }
    drop(package);
    let bytes = std::fs::read(&out).map_err(|_| PError::Storage)?;
    let _ = std::fs::remove_file(&out);
    Ok(bytes)
}

// ----- the return of a factory -----------------------------------------------------------------

/// Results that no given key stands behind are taken only when an administrator asks for it.
fn unsigned_wanted(asked: Option<bool>, who: &Identity) -> Result<bool, ApiError> {
    let asked = asked.unwrap_or(false);
    if asked && who.role < Role::Admin {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only an administrator takes results without a signature that verifies",
        ));
    }
    Ok(asked)
}

/// The file of the factory checked against the file of the project. A lot of another project is always refused,
/// and so are results without a signature that verifies, unless `accept_unsigned` was asked for.
fn incoming(
    w: &Work,
    body: &[u8],
    pubkey: Option<&str>,
    accept_unsigned: bool,
) -> Result<results::Incoming, ApiError> {
    let path = w.scratch.file("return.eh3d");
    std::fs::write(&path, body).map_err(|_| PError::Storage)?;
    let mut returned = open(&path)?;
    let mut owner = open(&w.path)?;
    if returned.record().id != owner.record().id {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "fabrication_other_project",
            "the results are of another project",
        ));
    }
    let mut keys = Ed25519Keyring::new();
    if let Some(text) = pubkey {
        keys.add(&key_of(text)?)
            .map_err(|_| bad_export("the public key is not usable"))?;
    }
    let verifier: Option<&dyn Verifier> = if keys.is_empty() { None } else { Some(&keys) };
    let found = results::inspect(&mut owner, &mut returned, verifier).map_err(refused)?;
    if found
        .signatures
        .values()
        .any(|status| *status == SignatureStatus::Invalid)
        || returned.project_signature(verifier) == SignatureStatus::Invalid
    {
        return Err(bad_signature());
    }
    if !found.verified && !accept_unsigned {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "fabrication_results_unverified",
            "no signature of the results verifies against a given key: send the key of the factory in pubkey",
        ));
    }
    Ok(found)
}

fn incoming_view(found: &results::Incoming, sha: &str) -> Value {
    let lots: Vec<Value> = found
        .lots
        .keys()
        .map(|lot| {
            let (failed, units) = found.units.get(lot).copied().unwrap_or_default();
            let notes: Vec<&String> = found
                .notes
                .iter()
                .filter(|(of, _)| of == lot)
                .map(|(_, note)| note)
                .collect();
            json!({
                "lot": lot,
                "units": units,
                "failed": failed,
                "notes": notes,
                "signature": found.signatures.get(lot).map(ToString::to_string),
                "present": found.present.contains(lot),
                "conflict": found.conflicts.contains(lot),
            })
        })
        .collect();
    let warning = (!found.notes.is_empty()).then_some(manufacture::NOTE_WARNING);
    json!({ "tag": sha, "lots": lots, "verified": found.verified, "note_warning": warning })
}

fn note_unsigned(s: &Shared, who: &Identity, app: &str, id: &str, file: &str) {
    note(
        s,
        "fabrication_unsigned_accepted",
        who,
        &[("app", app), ("project", id), ("file", file)],
    );
}

async fn inspect_results(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
    body: Result<Bytes, BytesRejection>,
) -> ApiResult {
    allowed(&s, &who, &app, true)?;
    let file = file_name(q.file)?;
    let body = bytes_of(body)?;
    let unsigned_ok = unsigned_wanted(q.accept_unsigned, &who)?;
    let view = work(place_of(&s), move || {
        let w = load(&s, &who, &app, &id, &file)?;
        let found = incoming(&w, &body, q.pubkey.as_deref(), unsigned_ok)?;
        if !found.verified {
            note_unsigned(&s, &who, &app, &id, &file);
        }
        Ok(incoming_view(&found, &w.sha))
    })
    .await?;
    Ok(Json(view))
}

async fn import_results(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((app, id)): Path<(String, String)>,
    Query(q): Query<FileQuery>,
    headers: HeaderMap,
    body: Result<Bytes, BytesRejection>,
) -> Result<Response, ApiError> {
    allowed(&s, &who, &app, true)?;
    let file = file_name(q.file)?;
    let body = bytes_of(body)?;
    let tag = if_match(&headers);
    let replace = q.replace.unwrap_or(false);
    let unsigned_ok = unsigned_wanted(q.accept_unsigned, &who)?;
    let (sha, view) = work(place_of(&s), move || {
        let mut w = load(&s, &who, &app, &id, &file)?;
        precondition(&s, tag.as_deref(), &w.sha)?;
        let found = incoming(&w, &body, q.pubkey.as_deref(), unsigned_ok)?;
        if !found.verified {
            note_unsigned(&s, &who, &app, &id, &file);
        }
        if !found.conflicts.is_empty() && !replace {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "fabrication_lot_conflict",
                format!(
                    "the project holds other content for the lot(s) {}: ask the person, then send replace=true",
                    found.conflicts.join(" ")
                ),
            ));
        }
        let imported = found.lots.len() - found.present.len();
        let mut unsigned = false;
        if imported > 0 {
            let owner = open(&w.path)?;
            let signed = owner.record().signature.is_some();
            let options = SaveOptions {
                modified: Some(iso(now())),
                ..SaveOptions::default()
            };
            let owner = results::import(
                owner,
                &found,
                replace,
                env!("CARGO_PKG_VERSION"),
                &options,
            )
            .map_err(refused)?;
            unsigned = signed && owner.record().signature.is_none();
            drop(owner);
            let version = commit(&s, &who, &app, &id, &file, &w, "results of a factory")?;
            w.sha = version.sha256;
        }
        let mut view = incoming_view(&found, &w.sha);
        view["imported"] = json!(imported);
        view["signature_removed"] = json!(unsigned);
        Ok((w.sha, view))
    })
    .await?;
    Ok(tagged(StatusCode::OK, &sha, view))
}
