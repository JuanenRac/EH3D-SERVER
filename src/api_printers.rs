// =============================================================================
// EH3D-SERVER - src/api_printers.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The interface of the 3D printers the server watches, under `/api/v1/printers`. The state is **read** with `GET` and nothing else: there is no route to hold, stop or
//! start anything, to set a temperature, to send G-code or to give a file. The other methods register, change and remove a printer of the list (an administrator), as for
//! the nodes of the pick-and-place machines, and they touch the list of the server only, never the printer. With the switch `printers_machines_view` the list also shows the machines of the plugins that are printers, which are not changed here. The reading never opens a connection (it shows what the
//! poller found). The access code or key of a printer is never shown (`***`) and never audited.

use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::Role;
use crate::printers::{with_machines, Change, PrinterError, PrinterRecord};

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/printers", get(list_printers).post(add_printer))
        .route(
            "/api/v1/printers/:id",
            get(get_printer).put(change_printer).delete(remove_printer),
        )
        .route("/api/v1/printers/:id/access", get(printer_access))
        .route("/api/v1/printers/:id/access/voice", get(printer_voice))
        .route("/api/v1/printers/:id/history", get(printer_history))
}

#[derive(Deserialize)]
struct AccessQuery {
    lang: Option<String>,
}

#[derive(Deserialize)]
struct HistoryQuery {
    limit: Option<usize>,
}

/// The state and the alerts of a printer in plain words, with the sound and the voice a client may use (`eh3d.printers.access/1`). The words are in the language asked for
/// with `?lang=` (one of the eight; English when it is left out); nothing is asked of the printer.
async fn printer_access(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(q): Query<AccessQuery>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    on(&s)?;
    let lang = match q.lang.as_deref() {
        None | Some("") => 0,
        Some(tag) => crate::printer_access::lang_index(tag).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the language is not one of en, es, de, fr, it, ja, zh, pt-PT",
            )
        })?,
    };
    view(&s, &id)
        .or_else(|| machine(&s, &id))
        .map(|found| {
            let mut doc = crate::printer_access::access_document(&found, lang);
            // whether the server can read the `speak` text aloud (`.../access/voice`); the text itself is always given
            doc["voice"] = json!({ "offered": voice_offered(&s) });
            axum::Json(doc)
        })
        .ok_or_else(|| PrinterError::Unknown.into())
}

/// Whether the switch `voice_engine` is on and a voice program is set.
fn voice_offered(s: &Shared) -> bool {
    s.policy.get().voice_engine && s.cfg.voice_program.is_some()
}

/// The `speak` text of a printer read aloud by the voice program of the server, as a WAV (`audio/wav`); `204` when there is nothing urgent to say. Off until the switch
/// `voice_engine` is on and `voice_program` is set (`409 voice_off`); a program that fails is `502 voice_failed`, and a third run at once `429 queue_full`.
async fn printer_voice(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(q): Query<AccessQuery>,
) -> Result<axum::response::Response, ApiError> {
    use axum::response::IntoResponse;
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    on(&s)?;
    let off = |why: &str| ApiError::new(StatusCode::CONFLICT, "voice_off", why.to_string());
    if !s.policy.get().voice_engine {
        return Err(off("the switch voice_engine is off"));
    }
    let program = s
        .cfg
        .voice_program
        .clone()
        .ok_or_else(|| off("voice_program is not set"))?;
    let lang = match q.lang.as_deref() {
        None | Some("") => 0,
        Some(tag) => crate::printer_access::lang_index(tag).ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_REQUEST,
                "bad_request",
                "the language is not one of en, es, de, fr, it, ja, zh, pt-PT",
            )
        })?,
    };
    let found = view(&s, &id)
        .or_else(|| machine(&s, &id))
        .ok_or_else(|| ApiError::from(PrinterError::Unknown))?;
    let doc = crate::printer_access::access_document(&found, lang);
    let text = doc["speak"].as_str().unwrap_or("").to_string();
    if text.is_empty() {
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    let tag = crate::printer_access::LANGS[lang.min(7)].to_string();
    let args = s.cfg.voice_args.clone();
    let timeout = std::time::Duration::from_secs(s.cfg.voice_timeout_s);
    let asker = who.owner();
    let audio = tokio::task::spawn_blocking(move || {
        crate::voice::speak(&asker, &program, &args, &tag, &text, timeout)
    })
    .await
    .map_err(|_| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "the voice task failed",
        )
    })?
    .map_err(|e| match e {
        crate::voice::VoiceError::Off | crate::voice::VoiceError::NotSet => off("the voice is off"),
        crate::voice::VoiceError::Busy => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "queue_full",
            "as many voices are being made as the server allows",
        ),
        crate::voice::VoiceError::TooMany => ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "queue_full",
            "you have asked for as many voices as one person may in a minute",
        ),
        crate::voice::VoiceError::Failed(why) => {
            ApiError::new(StatusCode::BAD_GATEWAY, "voice_failed", why)
        }
    })?;
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, "audio/wav"),
            (axum::http::header::CACHE_CONTROL, "no-store"),
        ],
        audio,
    )
        .into_response())
}

/// How the prints of a printer of the list went (`eh3d.printers.history/1`), the newest first; `?limit=` takes 1 to 200 (50 when it is left out).
async fn printer_history(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(q): Query<HistoryQuery>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    on(&s)?;
    let limit = q
        .limit
        .unwrap_or(50)
        .clamp(1, crate::printer_history::MAX_EVENTS);
    s.printers
        .history_document(&id, limit)
        .map(axum::Json)
        .ok_or_else(|| PrinterError::Unknown.into())
}

impl From<PrinterError> for ApiError {
    fn from(e: PrinterError) -> Self {
        let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        ApiError::new(status, e.code(), e.detail())
    }
}

fn on(s: &Shared) -> Result<(), ApiError> {
    if s.printers.limits.enabled {
        Ok(())
    } else {
        Err(PrinterError::Off.into())
    }
}

fn view(s: &Shared, id: &str) -> Option<Value> {
    s.printers
        .view(id, s.policy.get().bambu_lan_enabled, Instant::now())
}

/// The machines of the plugins that are printers, while the switch `printers_machines_view` is on. Nothing is read nor connected to: it is what each plugin already has.
fn machines(s: &Shared) -> Vec<Value> {
    if !s.policy.get().printers_machines_view {
        return Vec::new();
    }
    let (now, stale) = (Instant::now(), s.printers.limits.stale());
    s.plugins
        .all()
        .iter()
        .flat_map(|p| p.printer_entries(s, now, stale))
        .collect()
}

fn machine(s: &Shared, id: &str) -> Option<Value> {
    machines(s).into_iter().find(|m| m["id"] == id)
}

/// A change or a removal of what is only a machine of a plugin is refused, with where it is managed.
fn not_a_machine(s: &Shared, id: &str) -> Result<(), PrinterError> {
    if view(s, id).is_none() && machine(s, id).is_some() {
        return Err(PrinterError::IsMachine);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewPrinter {
    #[serde(default)]
    id: String,
    name: String,
    family: String,
    link: String,
    #[serde(default)]
    address: String,
    #[serde(default)]
    serial: String,
    #[serde(default)]
    fingerprint: String,
    #[serde(default)]
    secret: String,
    #[serde(default = "yes")]
    enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrinterChange {
    name: Option<String>,
    address: Option<String>,
    serial: Option<String>,
    fingerprint: Option<String>,
    secret: Option<String>,
    enabled: Option<bool>,
}

/// A body that does not read is said without quoting it: what could not be read may be the access code of a printer.
fn body<T>(read: Result<ApiJson<T>, ApiError>) -> Result<T, ApiError> {
    match read {
        Ok(ApiJson(v)) => Ok(v),
        Err(_) => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "bad_request",
            "the body does not read as a printer",
        )),
    }
}

async fn list_printers(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    on(&s)?;
    let mut document = s
        .printers
        .document(s.policy.get().bambu_lan_enabled, Instant::now());
    if s.policy.get().printers_machines_view {
        with_machines(&mut document, machines(&s));
    }
    Ok(axum::Json(document))
}

async fn get_printer(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    on(&s)?;
    let listed = view(&s, &id).map(|mut found| {
        if s.policy.get().printers_machines_view {
            found["origin"] = json!("list");
        }
        found
    });
    listed
        .or_else(|| machine(&s, &id))
        .map(axum::Json)
        .ok_or_else(|| PrinterError::Unknown.into())
}

async fn add_printer(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    read: Result<ApiJson<NewPrinter>, ApiError>,
) -> Result<(StatusCode, axum::Json<Value>), ApiError> {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    on(&s)?;
    let new = body(read)?;
    let record = s.printers.add(
        PrinterRecord {
            id: new.id,
            name: new.name,
            family: new.family,
            link: new.link,
            address: new.address,
            serial: new.serial,
            fingerprint: new.fingerprint,
            enabled: new.enabled,
        },
        &new.secret,
    )?;
    crate::api::note(
        &s,
        "printer_add",
        &who,
        &[
            ("printer", &record.id),
            ("family", &record.family),
            ("link", &record.link),
        ],
    );
    Ok((
        StatusCode::CREATED,
        axum::Json(view(&s, &record.id).unwrap_or(Value::Null)),
    ))
}

async fn change_printer(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    read: Result<ApiJson<PrinterChange>, ApiError>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    on(&s)?;
    not_a_machine(&s, &id)?;
    let change = body(read)?;
    let record = s.printers.update(
        &id,
        Change {
            name: change.name,
            address: change.address,
            serial: change.serial,
            fingerprint: change.fingerprint,
            secret: change.secret,
            enabled: change.enabled,
        },
    )?;
    crate::api::note(&s, "printer_change", &who, &[("printer", &record.id)]);
    Ok(axum::Json(view(&s, &record.id).unwrap_or(Value::Null)))
}

async fn remove_printer(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "machines:manage")?;
    on(&s)?;
    not_a_machine(&s, &id)?;
    s.printers.remove(&id)?;
    crate::api::note(&s, "printer_remove", &who, &[("printer", &id)]);
    Ok(axum::Json(json!({ "ok": true })))
}
