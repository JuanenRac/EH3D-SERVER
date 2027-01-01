// =============================================================================
// EH3D-SERVER - src/api_system.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The routes of the system: the health of the computer, the support bundle, the encrypted backup and its restore. All of them are for an administrator; the
//! backup and the restore are also for a person only (never a token of a program), ask for a confirmation and are off until `backup_enabled` (a switch of the security page). The password of a
//! backup is read from the request and is not written anywhere. Making a
//! backup and restoring one also ask for the password of the login again, and for a code when the person has the second step on.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::api::{need, need_scope, note, ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::backup::{self, BackupError, Password};
use crate::sync::Locked;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/system/health", get(system_health))
        .route("/api/v1/system/support-bundle", get(support_bundle))
        .route("/api/v1/system/backup", post(make_backup))
        .route(
            "/api/v1/system/restore",
            get(restore_state)
                .post(restore_stage)
                .delete(restore_discard),
        )
        .route("/api/v1/system/restore/upload", put(restore_upload))
}

fn admin(who: &Identity) -> Result<(), ApiError> {
    need(who, Role::Admin)?;
    need_scope(who, "admin:policy")
}

/// A person who is an administrator, on a server where the backup is switched on.
fn keeper(s: &Shared, who: &Identity) -> Result<(), ApiError> {
    admin(who)?;
    if who.is_token {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a token of a program does not make or restore backups: log in as a person",
        ));
    }
    if !s.policy.get().backup_enabled {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "backup_off",
            "backups are off: an administrator switches them on (backup_enabled)",
        ));
    }
    Ok(())
}

fn confirmed(sent: &str, word: &str) -> Result<(), ApiError> {
    if sent == word {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::CONFLICT,
            "confirm_required",
            format!("send \"confirm\": \"{word}\""),
        ))
    }
}

fn storage(e: std::io::Error) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", e.to_string())
}

fn lost() -> ApiError {
    ApiError::new(
        StatusCode::INTERNAL_SERVER_ERROR,
        "storage",
        "the work on the data folder stopped",
    )
}

/// No backup and no restore while a machine moves: the key derivation and the copy load the computer that feeds it.
fn no_job_running(s: &Shared) -> Result<(), ApiError> {
    // the jobs of the machine plugins too
    let working = s.work.jobs.locked().list().iter().any(|j| j.state.active());
    let active = working
        || s.jobs.locked().list().iter().any(|j| j.state.active())
        || !s.runs.locked().is_empty()
        || !s.gcode_runs.locked().is_empty();
    if active {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "machines_busy",
            "a job is running: try again when it has ended",
        ));
    }
    Ok(())
}

/// One backup or restore at a time.
struct Turn(Arc<AtomicBool>);

impl Turn {
    fn take(s: &Shared) -> Result<Turn, ApiError> {
        let flag = s.backup_busy.clone();
        if flag.swap(true, Ordering::SeqCst) {
            return Err(ApiError::new(
                StatusCode::CONFLICT,
                "backup_busy",
                "another backup or restore is in progress",
            ));
        }
        Ok(Turn(flag))
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn health_of(s: &Shared) -> Value {
    let mut answer = crate::health::figures(&s.cfg.data_dir);
    let mut warnings = crate::health::warnings(
        &answer,
        s.cfg.health_disk_warn_pct,
        s.cfg.health_temp_warn_c,
    );
    let certificate_ends = s
        .cfg
        .tls_cert_file
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|pem| crate::api_auth::pem_not_after(&pem));
    if certificate_ends
        .is_some_and(|end| crate::health::certificate_ends_soon(end, crate::jobs::now()))
    {
        warnings.push("certificate_expiring");
    }
    answer["certificate_expires_at"] = json!(certificate_ends);
    answer["at"] = json!(crate::jobs::now());
    answer["uptime_s"] = json!(s.started.elapsed().as_secs());
    answer["os"] = json!(std::env::consts::OS);
    answer["arch"] = json!(std::env::consts::ARCH);
    answer["warnings"] = json!(warnings);
    answer["thresholds"] = json!({
        "disk_used_pct": s.cfg.health_disk_warn_pct,
        "temperature_c": s.cfg.health_temp_warn_c,
        "memory_used_pct": crate::health::MEMORY_WARN_PCT,
    });
    answer
}

async fn system_health(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    admin(&who)?;
    let answer = tokio::task::spawn_blocking(move || health_of(&s))
        .await
        .map_err(|_| lost())?;
    Ok(Json(answer))
}

fn count<T: Into<String>>(into: &mut Map<String, Value>, key: T) {
    let entry = into.entry(key.into()).or_insert_with(|| json!(0));
    *entry = json!(entry.as_u64().unwrap_or(0) + 1);
}

/// The settings that are a number or a switch. A text or a list may name a path, an address or a person, so none of them goes out.
fn plain_settings(s: &Shared) -> Map<String, Value> {
    let values = crate::settings::values(&s.cfg, &s.policy.get());
    values
        .as_object()
        .map(|all| {
            all.iter()
                .filter(|(key, value)| {
                    !crate::settings::is_secret(key) && (value.is_boolean() || value.is_number())
                })
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect()
        })
        .unwrap_or_default()
}

/// The recent lines of the audit with the moment, the event and, of a refusal, the method and the status: no name, no address, no path.
fn recent_events(s: &Shared) -> Vec<Value> {
    let limit = s.cfg.support_bundle_log_lines as usize;
    if limit == 0 {
        return Vec::new();
    }
    let filter = crate::audit::Filter {
        since: None,
        until: None,
        who: None,
        event: None,
        limit,
    };
    crate::audit::read_lines(s.audit.path(), &filter)
        .iter()
        .map(|line| {
            let mut out = Map::new();
            out.insert("at".into(), json!(line["at"].as_u64()));
            let event = line["event"].as_str().filter(|e| {
                e.len() <= 64 && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
            });
            out.insert("event".into(), json!(event.unwrap_or("other")));
            if let Some(method) = line["method"]
                .as_str()
                .filter(|m| matches!(*m, "GET" | "POST" | "PUT" | "DELETE" | "HEAD"))
            {
                out.insert("method".into(), json!(method));
            }
            if let Some(status) = line["status"].as_str().and_then(|v| v.parse::<u16>().ok()) {
                out.insert("status".into(), json!(status));
            }
            Value::Object(out)
        })
        .collect()
}

/// What helps to find a fault, built from a list of what may go in (never by taking secrets out of the whole): versions, figures of the computer, switches and
/// numbers of the settings, counts and the names of the recent events.
fn bundle(s: &Shared) -> Value {
    let (mut users, mut machines, mut jobs) = (Map::new(), Map::new(), Map::new());
    let (tokens, disabled) = {
        let auth = s.auth.locked();
        let mut disabled = 0;
        for (_, role, off) in auth.users() {
            count(&mut users, role.name());
            disabled += u64::from(off);
        }
        (auth.tokens().len(), disabled)
    };
    let bungard = s.machines.locked().list().len();
    for machine in s.work.machines.locked().list() {
        count(&mut machines, machine.plugin.clone());
    }
    let state_name = |state: Value| state.as_str().unwrap_or("other").to_string();
    for job in s.jobs.locked().list() {
        count(&mut jobs, state_name(json!(job.state)));
    }
    for job in s.work.jobs.locked().list() {
        count(&mut jobs, state_name(json!(job.state)));
    }
    json!({
        "schema": "eh3d.support.bundle/1",
        "made_at": crate::jobs::now(),
        "server": {
            "name": "eh3d-server",
            "version": env!("CARGO_PKG_VERSION"),
            "api_revision": crate::api::API_REVISION,
            "serial": cfg!(feature = "serial"),
        },
        "health": health_of(s),
        "recovered_locks": crate::sync::recovered(),
        "settings": plain_settings(s),
        "counts": {
            "users_by_role": users,
            "users_disabled": disabled,
            "tokens": tokens,
            "bungard_machines": bungard,
            "machines_by_plugin": machines,
            "jobs_by_state": jobs,
        },
        "recent_events": recent_events(s),
    })
}

fn download(name: String, kind: &'static str, body: Body) -> Response {
    (
        [
            (header::CONTENT_TYPE, kind.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{name}\""),
            ),
            (header::CACHE_CONTROL, "no-store".to_string()),
        ],
        body,
    )
        .into_response()
}

async fn support_bundle(
    State(s): State<Shared>,
    Authed(who, _): Authed,
) -> Result<Response, ApiError> {
    admin(&who)?;
    note(&s, "support_bundle", &who, &[]);
    let answer = tokio::task::spawn_blocking(move || bundle(&s))
        .await
        .map_err(|_| lost())?;
    Ok(download(
        format!("eh3d-server-support-{}.json", crate::jobs::now()),
        "application/json",
        Body::from(answer.to_string()),
    ))
}

#[derive(Deserialize)]
struct SecretBody {
    password: String,
    #[serde(default)]
    confirm: String,
    /// The password of the login, typed again.
    #[serde(default)]
    account_password: Option<String>,
    /// The code of the second step, for a person who has it on.
    #[serde(default)]
    code: Option<String>,
}

/// Sends what is written to it to the body of the answer, in pieces.
struct Pipe(tokio::sync::mpsc::Sender<std::io::Result<Bytes>>);

impl std::io::Write for Pipe {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0
            .blocking_send(Ok(Bytes::copy_from_slice(data)))
            .map_err(|_| std::io::Error::other("the client went away"))?;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The folders that are not of the data of the server even when they sit inside its data folder.
fn outside(s: &Shared) -> Vec<std::path::PathBuf> {
    [
        s.cfg.updates_dir.clone(),
        s.cfg.studio_dir.clone(),
        Some(s.cfg.app_update_dir.clone()),
        s.cfg.project_folder.clone(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

async fn make_backup(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<SecretBody>,
) -> Result<Response, ApiError> {
    keeper(&s, &who)?;
    confirmed(&b.confirm, "backup")?;
    let password = Password::for_new(b.password).ok_or_else(|| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_backup_password",
            format!(
                "the password of a backup has at least {} characters and at most {} bytes",
                backup::PASSWORD_MIN,
                backup::PASSWORD_MAX
            ),
        )
    })?;
    no_job_running(&s)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    let turn = Turn::take(&s)?;
    let dir = s.cfg.data_dir.clone();
    let skipped = outside(&s);
    // the list and the key come before the answer starts, so that a fault of theirs is told as one
    let (seal, files) = tokio::task::spawn_blocking(move || {
        Ok::<_, std::io::Error>((
            backup::seal_with(&password)?,
            backup::collect(&dir, &skipped)?,
        ))
    })
    .await
    .map_err(|_| lost())?
    .map_err(storage)?;
    note(
        &s,
        "backup_made",
        &who,
        &[("files", &files.len().to_string())],
    );
    let now = crate::jobs::now();
    let (sender, receiver) = tokio::sync::mpsc::channel(8);
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let mut pipe = Pipe(sender.clone());
        let mut out = std::io::BufWriter::with_capacity(64 * 1024, &mut pipe);
        if let Err(e) = backup::write_backup(&mut out, seal, now, &files) {
            // the answer is cut instead of ending as if it were whole (a restore would refuse the file anyway)
            let _ = sender.blocking_send(Err(e));
        }
    });
    let stream = futures_util::stream::unfold(receiver, |mut receiver| async move {
        receiver.recv().await.map(|piece| (piece, receiver))
    });
    Ok(download(
        format!("eh3d-server-backup-{now}.eh3dbackup"),
        "application/octet-stream",
        Body::from_stream(stream),
    ))
}

async fn restore_state(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    admin(&who)?;
    let dir = &s.cfg.data_dir;
    let uploaded = std::fs::metadata(dir.join(backup::UPLOAD_FILE))
        .ok()
        .map(|m| m.len());
    Ok(Json(json!({
        "enabled": s.policy.get().backup_enabled,
        "max_mb": s.cfg.backup_restore_max_mb,
        "uploaded_bytes": uploaded,
        "pending": backup::pending(dir).map(|m| m.view()),
    })))
}

async fn restore_upload(State(s): State<Shared>, Authed(who, _): Authed, body: Body) -> ApiResult {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;

    keeper(&s, &who)?;
    let _turn = Turn::take(&s)?;
    let dir = s.cfg.data_dir.clone();
    let limit = s.cfg.backup_restore_max_mb * 1024 * 1024;
    let part = dir.join(format!("{}.tmp", backup::UPLOAD_FILE));
    let mut options = tokio::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&part).await.map_err(storage)?;
    let mut size = 0u64;
    let mut stream = body.into_data_stream();
    let taken: Result<(), ApiError> = async {
        while let Some(piece) = stream.next().await {
            let piece = piece.map_err(|_| {
                ApiError::new(StatusCode::BAD_REQUEST, "bad_request", "the upload was cut")
            })?;
            size += piece.len() as u64;
            if size > limit {
                return Err(ApiError::new(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    "too_big",
                    format!("a backup to restore may have at most {limit} bytes (backup_restore_max_mb)"),
                ));
            }
            file.write_all(&piece).await.map_err(storage)?;
        }
        file.sync_all().await.map_err(storage)
    }
    .await;
    drop(file);
    if let Err(e) = taken {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    tokio::fs::rename(&part, dir.join(backup::UPLOAD_FILE))
        .await
        .map_err(storage)?;
    note(
        &s,
        "restore_uploaded",
        &who,
        &[("bytes", &size.to_string())],
    );
    Ok(Json(json!({ "ok": true, "uploaded_bytes": size })))
}

async fn restore_stage(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<SecretBody>,
) -> ApiResult {
    keeper(&s, &who)?;
    confirmed(&b.confirm, "restore")?;
    let refused = || {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_backup",
            "the backup was not opened: wrong password or damaged file",
        )
    };
    let password = Password::given(b.password).ok_or_else(refused)?;
    no_job_running(&s)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    let turn = Turn::take(&s)?;
    let dir = s.cfg.data_dir.clone();
    let staged = tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let file = std::fs::File::open(dir.join(backup::UPLOAD_FILE))?;
        let meta = backup::stage(&mut std::io::BufReader::new(file), &password, &dir)?;
        std::fs::remove_file(dir.join(backup::UPLOAD_FILE))?;
        Ok::<_, BackupError>(meta)
    })
    .await
    .map_err(|_| lost())?;
    let meta = staged.map_err(|e| {
        note(&s, "restore_refused", &who, &[]);
        match e {
            BackupError::NotOpened => refused(),
            BackupError::Newer(version) => ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_backup",
                format!(
                    "the backup was made by the newer server {version}: update this server first"
                ),
            ),
            BackupError::Io(e) if e.kind() == std::io::ErrorKind::NotFound => ApiError::new(
                StatusCode::NOT_FOUND,
                "no_backup_upload",
                "no backup was uploaded: send it first",
            ),
            BackupError::Io(e) => storage(e),
        }
    })?;
    note(&s, "restore_staged", &who, &[]);
    let mut answer = meta.view();
    answer["ok"] = json!(true);
    answer["restart_required"] = json!(true);
    Ok(Json(answer))
}

async fn restore_discard(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    keeper(&s, &who)?;
    let _turn = Turn::take(&s)?;
    backup::discard(&s.cfg.data_dir).map_err(storage)?;
    note(&s, "restore_discarded", &who, &[]);
    Ok(Json(json!({ "ok": true })))
}
