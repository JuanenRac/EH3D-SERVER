// =============================================================================
// EH3D-SERVER - src/api.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The server's HTTP and websocket interface, under `/api/v1/`. Every answer is JSON; a mistake is `{"error": "<code>", "detail": "..."}` with
//! the status that fits. Everything but the health check, the set-up and the login needs `Authorization: Bearer <token>`: the token of a
//! login or the token of a program. A viewer may read, an operator may also prepare, start, stop and confirm jobs, an administrator may also
//! manage users, tokens and machines.

use std::sync::Arc;

use axum::async_trait;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{DefaultBodyLimit, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api_totp::{confirm_account_action, Proof};
use crate::auth::{AuthError, Identity, Role};
use crate::gcode;
use crate::head::{self, HeadError};
use crate::inspect::{self, InspectError};
use crate::jobs::{new_id, now, JobRecord, JobState};
use crate::machines::{MachineError, MachineRecord};
use crate::plan::{self, JobRequest};
use crate::state::{AnswerError, AppState, PauseError, StartError};
use crate::sync::Locked;

pub type Shared = Arc<AppState>;

pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    detail: String,
    /// The fingerprint of the certificate a node shows, when the refusal is about it: a client takes it from here, not from the words of `detail`.
    certificate_shown: Option<String>,
}

impl ApiError {
    pub(crate) fn new(status: StatusCode, code: &'static str, detail: impl Into<String>) -> Self {
        ApiError {
            status,
            code,
            detail: detail.into(),
            certificate_shown: None,
        }
    }

    pub(crate) fn showing(mut self, fingerprint: impl Into<String>) -> Self {
        self.certificate_shown = Some(fingerprint.into());
        self
    }

    pub(crate) fn code(&self) -> &'static str {
        self.code
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut body = json!({ "error": self.code, "detail": self.detail });
        if let Some(fingerprint) = self.certificate_shown {
            body["certificate_shown"] = Value::String(fingerprint);
        }
        (self.status, Json(body)).into_response()
    }
}

/// The body of a request as JSON; a body that does not read comes back as `{error, detail}` like every other refusal. A list at the top is refused: the
/// reader would take its items for the members of an object by their position.
pub struct ApiJson<T>(pub T);

/// The first byte of a body that is not a blank.
fn first_byte(body: &[u8]) -> Option<u8> {
    body.iter().copied().find(|b| !b.is_ascii_whitespace())
}

/// The body of a route that may be called without one: nothing (or `null`) is the default; anything else has to be a JSON object that reads. A body that does not
/// read is refused, never ignored: what a person asked for must not be left out without a word.
pub(crate) fn optional_object<T: serde::de::DeserializeOwned + Default>(
    body: &[u8],
) -> Result<T, ApiError> {
    let refused = |why: String| ApiError::new(StatusCode::BAD_REQUEST, "bad_request", why);
    match first_byte(body) {
        None => Ok(T::default()),
        Some(b'{') => serde_json::from_slice(body).map_err(|e| refused(e.to_string())),
        Some(b'n') if matches!(serde_json::from_slice::<Value>(body), Ok(Value::Null)) => {
            Ok(T::default())
        }
        Some(_) => Err(refused("the body is a JSON object, or empty".into())),
    }
}

#[async_trait]
impl<S, T> axum::extract::FromRequest<S> for ApiJson<T>
where
    S: Send + Sync,
    Json<T>: axum::extract::FromRequest<S, Rejection = axum::extract::rejection::JsonRejection>,
{
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        // the bytes are read first (inside the limit of the router) to see what is at the top of the body
        let (parts, body) = req.into_parts();
        let mut reading = axum::extract::Request::new(body);
        *reading.headers_mut() = parts.headers.clone();
        *reading.extensions_mut() = parts.extensions.clone();
        let bytes =
            <axum::body::Bytes as axum::extract::FromRequest<S>>::from_request(reading, state)
                .await
                .map_err(|rejection| {
                    let status = rejection.status();
                    let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
                        "too_big"
                    } else {
                        "bad_request"
                    };
                    ApiError::new(status, code, rejection.body_text())
                })?;
        let list = first_byte(&bytes) == Some(b'[');
        let req = axum::extract::Request::from_parts(parts, axum::body::Body::from(bytes));
        match Json::<T>::from_request(req, state).await {
            Ok(_) if list => Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_request",
                "the body is a JSON object, not a list",
            )),
            Ok(Json(v)) => Ok(ApiJson(v)),
            Err(rejection) => {
                let status = rejection.status();
                let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
                    "too_big"
                } else {
                    "bad_request"
                };
                Err(ApiError::new(status, code, rejection.body_text()))
            }
        }
    }
}

impl From<AuthError> for ApiError {
    fn from(e: AuthError) -> Self {
        let status = match e {
            AuthError::BadSetup | AuthError::ForbiddenScope => StatusCode::FORBIDDEN,
            AuthError::BadName
            | AuthError::WeakPassword
            | AuthError::BadDays
            | AuthError::BadTemplate
            | AuthError::BadScope => StatusCode::UNPROCESSABLE_ENTITY,
            AuthError::BadCredentials
            | AuthError::TotpRequired
            | AuthError::TotpInvalid
            | AuthError::TotpUsed => StatusCode::UNAUTHORIZED,
            AuthError::Throttled => StatusCode::TOO_MANY_REQUESTS,
            AuthError::UnknownUser
            | AuthError::UnknownToken
            | AuthError::UnknownSession
            | AuthError::UnknownStation => StatusCode::NOT_FOUND,
            AuthError::UserExists
            | AuthError::LastAdmin
            | AuthError::StationLimit
            | AuthError::TotpEnabled
            | AuthError::TotpNotEnabled
            | AuthError::TotpNoSetup => StatusCode::CONFLICT,
            AuthError::Storage => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError::new(status, e.code(), "")
    }
}

impl From<MachineError> for ApiError {
    fn from(e: MachineError) -> Self {
        let status = match e {
            MachineError::Unknown => StatusCode::NOT_FOUND,
            MachineError::Exists => StatusCode::CONFLICT,
            MachineError::Storage => StatusCode::INTERNAL_SERVER_ERROR,
            _ => StatusCode::UNPROCESSABLE_ENTITY,
        };
        ApiError::new(status, e.code(), "")
    }
}

pub(crate) type ApiResult = Result<Json<Value>, ApiError>;

fn beyond_the_token(detail: &str) -> ApiError {
    ApiError::new(StatusCode::FORBIDDEN, "forbidden_scope", detail)
}

fn forbidden() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "this needs a higher role",
    )
}

/// The address a request counts as coming from, for the limit of wrong passwords and for the audit: the address of the connection, and nothing else. Only when the
/// settings say `trust_forwarded_for`, and only on a connection that comes from 127.0.0.1 (the reverse proxy on this very computer), the address the proxy put at the end of
/// `X-Forwarded-For` is the one that counts: a client that reaches the server directly cannot choose its address by writing the header.
pub fn client_ip(
    s: &Shared,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: &axum::http::HeaderMap,
) -> Option<std::net::IpAddr> {
    let forwarded = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok());
    forwarded_ip(
        s.cfg.trust_forwarded_for,
        peer.map(|axum::extract::ConnectInfo(a)| a.ip()),
        forwarded,
    )
}

/// The decision of [`client_ip`], on plain values.
pub fn forwarded_ip(
    trust: bool,
    peer: Option<std::net::IpAddr>,
    forwarded: Option<&str>,
) -> Option<std::net::IpAddr> {
    let peer = peer?;
    let from_the_proxy = match peer {
        std::net::IpAddr::V4(a) => a == std::net::Ipv4Addr::LOCALHOST,
        std::net::IpAddr::V6(a) => a.to_ipv4_mapped() == Some(std::net::Ipv4Addr::LOCALHOST),
    };
    if !(trust && from_the_proxy) {
        return Some(peer);
    }
    // the proxy adds the address it saw at the end of the list; what is before it was written by the client
    let last = forwarded.and_then(|h| h.rsplit(',').next()).map(str::trim);
    let parsed = last.and_then(|v| {
        v.parse::<std::net::IpAddr>()
            .ok()
            .or_else(|| v.parse::<std::net::SocketAddr>().ok().map(|a| a.ip()))
    });
    Some(parsed.unwrap_or(peer))
}

/// Whether a request may carry a password that is not the one of the login (the passwords of the branches of a package): it comes from this computer, or through a
/// proxy of this computer that says it was reached by HTTPS (`X-Forwarded-Proto: https`; Caddy writes it). The server itself speaks plain HTTP, so a connection from
/// another address is never accepted, nor is one whose address is unknown.
pub fn safe_for_passwords(peer: Option<std::net::IpAddr>, headers: &header::HeaderMap) -> bool {
    let local = match peer {
        Some(std::net::IpAddr::V4(a)) => a.is_loopback(),
        Some(std::net::IpAddr::V6(a)) => {
            a.is_loopback() || a.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
        }
        None => false,
    };
    if !local {
        return false;
    }
    let forwarded = [
        "forwarded",
        "x-forwarded-for",
        "x-forwarded-host",
        "x-forwarded-proto",
        "x-real-ip",
    ]
    .iter()
    .any(|name| headers.contains_key(*name));
    if !forwarded {
        return true;
    }
    // the proxy's own word is the last one
    headers
        .get_all("x-forwarded-proto")
        .iter()
        .next_back()
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("https"))
}

/// Tells the audit that `who` did something (and, in `more`, to what).
pub(crate) fn note(s: &Shared, event: &str, who: &Identity, more: &[(&str, &str)]) {
    let mut fields: Vec<(&str, &str)> = vec![("who", who.name.as_str()), ("role", who.role.name())];
    fields.extend_from_slice(more);
    s.audit.event(event, &fields);
}

/// Refuses a caller whose token is limited to scopes that do not include `scope`. A person and a token without scopes pass; the role is checked apart.
pub(crate) fn need_scope(who: &Identity, scope: &str) -> Result<(), ApiError> {
    if who.allows(scope) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden_scope",
            format!("the token does not carry the scope {scope}"),
        ))
    }
}

/// Refuses a program token that sets a machine going without naming `scope` in its own list: a token made without scopes may do what its role allows, but not
/// start, confirm or resume a machine that moves. A person passes.
pub(crate) fn need_explicit_scope(who: &Identity, scope: &str) -> Result<(), ApiError> {
    if crate::phone_files::explicit_scope(who, scope) {
        Ok(())
    } else {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden_scope",
            format!("a program token sets a machine going only when its own list of scopes names {scope}"),
        ))
    }
}

pub(crate) fn need(who: &Identity, role: Role) -> Result<(), ApiError> {
    if who.role >= role {
        Ok(())
    } else {
        Err(forbidden())
    }
}

/// The bearer token of a request, if it brought one.
fn bearer(parts: &Parts) -> Option<String> {
    let value = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    value.strip_prefix("Bearer ").map(|t| t.trim().to_string())
}

/// The name of the cookie that keeps the token of a "remember me" login (`auth_remember_cookie`).
pub(crate) const REMEMBER_COOKIE: &str = "eh3d_session";
/// The header a browser must send for the cookie to count: a page of another site cannot add it to a request without the server's leave.
pub(crate) const CLIENT_HEADER: &str = "x-eh3d-client";
/// The header of a sign-in that asks for the token to be kept in the cookie.
pub(crate) const REMEMBER_HEADER: &str = "x-eh3d-remember";

/// Whether the request comes from the page the server itself serves: an `Origin` that is there must name the host the request was sent to.
pub(crate) fn same_origin(headers: &header::HeaderMap) -> bool {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    let Some(origin) = origin.to_str().ok() else {
        return false;
    };
    let Some(host) = headers.get(header::HOST).and_then(|h| h.to_str().ok()) else {
        return false;
    };
    let seen = origin.split_once("://").map_or("", |(_, rest)| rest);
    !host.is_empty() && seen.eq_ignore_ascii_case(host)
}

/// The value of the cookie of the session in the headers, if there is one.
fn cookie_value(headers: &header::HeaderMap) -> Option<String> {
    for line in headers.get_all(header::COOKIE) {
        for part in line.to_str().ok()?.split(';') {
            if let Some((name, value)) = part.trim().split_once('=') {
                if name == REMEMBER_COOKIE && !value.is_empty() {
                    return Some(value.to_string());
                }
            }
        }
    }
    None
}

/// Whether the request asks to be judged by the cookie of the session: the switch is on, the page sends the header of the client and the origin is ours.
pub(crate) fn cookie_allowed(
    cfg: &crate::config::ServerConfig,
    headers: &header::HeaderMap,
) -> bool {
    cfg.auth_remember_cookie
        && headers
            .get(CLIENT_HEADER)
            .is_some_and(|v| !v.as_bytes().is_empty())
        && same_origin(headers)
}

/// The token of a request: `Authorization: Bearer`, and only when there is none, the cookie of a "remember me" login (with its conditions).
fn credential(cfg: &crate::config::ServerConfig, parts: &Parts) -> Option<String> {
    if parts.headers.contains_key(header::AUTHORIZATION) {
        return bearer(parts);
    }
    if cookie_allowed(cfg, &parts.headers) {
        return cookie_value(&parts.headers);
    }
    None
}

/// The `Set-Cookie` line of a login kept in the cookie: HttpOnly, SameSite=Strict, only under `/api/`, `Secure` when the server has its own certificate, and as long as the login lasts.
pub(crate) fn session_cookie(
    cfg: &crate::config::ServerConfig,
    token: &str,
    max_age_s: u64,
) -> Option<header::HeaderValue> {
    let secure = if cfg.tls_cert_file.is_some() {
        "; Secure"
    } else {
        ""
    };
    header::HeaderValue::from_str(&format!(
        "{REMEMBER_COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/api/; Max-Age={max_age_s}{secure}"
    ))
    .ok()
}

/// The `Set-Cookie` line that takes the cookie away.
pub(crate) fn clearing_cookie(cfg: &crate::config::ServerConfig) -> Option<header::HeaderValue> {
    session_cookie(cfg, "", 0)
}

/// Who is asking: the extractor of every endpoint that needs a login.
pub struct Authed(pub Identity, pub String);

#[async_trait]
impl FromRequestParts<Shared> for Authed {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &Shared) -> Result<Self, ApiError> {
        let token = credential(&state.cfg, parts).ok_or_else(|| {
            ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "send Authorization: Bearer <token>",
            )
        })?;
        let who = state.auth.locked().identify(&token, now());
        match who {
            Some(who) => Ok(Authed(who, token)),
            None => Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                "unauthorized",
                "the token is not valid or has expired",
            )),
        }
    }
}

/// With `local_until_setup` in force (on, or left out of the file while the network is open), a server that has no user yet answers only the connections from its own computer: nobody else on the network can make the first administrator.
async fn local_until_setup(
    State(s): State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if s.cfg
        .local_until_setup_in_force(s.policy.get().network_open)
    {
        let peer = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        if let Some(ip) = peer {
            if !ip.is_loopback() && s.auth.locked().needs_setup() {
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "local_only",
                    "this server has no user yet: make the administrator from the computer it runs on",
                )
                .into_response();
            }
        }
    }
    next.run(req).await
}

/// Whether an address is this computer or a private network: loopback, 10/8, 172.16/12, 192.168/16 and link-local for IPv4; loopback, unique local (fc00::/7) and
/// link-local (fe80::/10) for IPv6 (an IPv4 address written as IPv6 is judged as IPv4).
pub fn private_address(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v4) => {
            // 100.64.0.0/10 is the shared address space of carrier networks and of private overlays such as a VPN of the workshop: not the open internet
            let shared = v4.octets()[0] == 100 && (v4.octets()[1] & 0xc0) == 64;
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || shared
        }
        std::net::IpAddr::V6(v6) => {
            if let Some(v4) = v6.to_ipv4_mapped() {
                return private_address(std::net::IpAddr::V4(v4));
            }
            let first = v6.segments()[0];
            v6.is_loopback() || (first & 0xfe00) == 0xfc00 || (first & 0xffc0) == 0xfe80
        }
    }
}

/// Plain HTTP only for clients on this computer or a private network (`plain_http_private_only`): a client at any other address sends its password and its token
/// in the clear, so it is refused and told to come through HTTPS (the reverse proxy of docs/DEPLOY.md, which reaches the server from this computer).
async fn plain_http_scope(
    State(s): State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    if s.cfg.plain_http_private_only {
        let peer = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|c| c.0.ip());
        if let Some(ip) = peer {
            if !private_address(ip) {
                return ApiError::new(
                    StatusCode::FORBIDDEN,
                    "https_required",
                    "this server answers plain HTTP only on a private network: come through the HTTPS address of the server",
                )
                .into_response();
            }
        }
    }
    next.run(req).await
}

/// The Content-Security-Policy of the pages of Studio (`studio_csp`): everything from this server only, no plug-ins, and no page may frame it.
pub const STUDIO_CSP: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self'; font-src 'self' data:; object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'";

/// The headers every answer carries against being framed by another page and against the browser guessing a type, and, on the pages of Studio, the
/// Content-Security-Policy when `studio_csp` is on.
async fn safe_headers(
    State(s): State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let api = req.uri().path().starts_with("/api/");
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        header::HeaderValue::from_static("nosniff"),
    );
    h.insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    if !h.contains_key(header::CONTENT_SECURITY_POLICY) {
        let policy = if !api && s.cfg.studio_csp {
            STUDIO_CSP
        } else {
            "frame-ancestors 'none'"
        };
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            header::HeaderValue::from_static(policy),
        );
    }
    h.entry(header::REFERRER_POLICY)
        .or_insert(header::HeaderValue::from_static("no-referrer"));
    res
}

pub fn router(state: Shared) -> Router {
    let limit = state.cfg.max_body_mb * 1024 * 1024;
    let studio = state.cfg.studio_dir.clone();
    let guard = state.clone();
    let app = Router::new()
        .route("/api/v1/health", get(health))
        .route("/api/v1/openapi.json", get(openapi_json))
        .route("/api/v1/setup", get(setup_status).post(setup))
        .route("/api/v1/login", post(login))
        .route("/api/v1/logout", post(logout))
        .route("/api/v1/session", get(session))
        .route("/api/v1/account", put(change_password))
        .route("/api/v1/users", get(list_users).post(add_user))
        .route("/api/v1/users/:name", put(update_user).delete(delete_user))
        .route("/api/v1/tokens", get(list_tokens).post(add_token))
        .route("/api/v1/tokens/:id", delete(delete_token))
        .route("/api/v1/tokens/:id/rotate", post(rotate_token))
        .route("/api/v1/machines", get(list_machines).post(add_machine))
        .route(
            "/api/v1/machines/:id",
            get(get_machine).put(put_machine).delete(delete_machine),
        )
        .route(
            "/api/v1/machines/:id/spindle",
            get(spindle_get).put(spindle_put),
        )
        .route("/api/v1/machines/:id/preview", post(preview))
        .route("/api/v1/machines/:id/stop", post(stop_machine))
        .route("/api/v1/stop-all", post(stop_all_machines))
        .route("/api/v1/tickets", post(make_ticket))
        .route("/api/v1/machines/:id/jobs", post(create_job))
        .route("/api/v1/machines/:id/head/status", get(head_status))
        .route("/api/v1/machines/:id/head/measure", post(head_measure))
        .route("/api/v1/machines/:id/head/stream", get(head_stream))
        .route(
            "/api/v1/machines/:id/head/light",
            get(head_light).post(head_light_set),
        )
        .route("/api/v1/machines/:id/head/snapshot", get(head_snapshot))
        .route(
            "/api/v1/machines/:id/head/inspect",
            get(inspect_last).post(inspect_run),
        )
        .route(
            "/api/v1/machines/:id/head/inspect/profile",
            get(inspect_profile).put(inspect_profile_put),
        )
        .route(
            "/api/v1/machines/:id/head/inspect/calibrate",
            post(inspect_calibrate),
        )
        .route("/api/v1/fleet", get(fleet))
        .route("/api/v1/jobs", get(list_jobs))
        .route("/api/v1/jobs/:id", get(get_job).delete(delete_job))
        .route("/api/v1/jobs/:id/start", post(start_job))
        .route("/api/v1/jobs/:id/confirm", post(confirm_job))
        .route("/api/v1/jobs/:id/cancel", post(cancel_job))
        .route("/api/v1/jobs/:id/pause", post(pause_job))
        .route("/api/v1/jobs/:id/resume", post(resume_job))
        .route("/api/v1/jobs/:id/request", get(job_request))
        .route("/api/v1/jobs/:id/resume-from", post(resume_from))
        .route("/api/v1/updates", get(updates_view))
        .route("/api/v1/updates/check", post(updates_check))
        .route("/api/v1/updates/apply", post(updates_apply))
        .route("/api/v1/updates/undo", post(updates_undo))
        .route("/api/v1/updates/restart", post(updates_restart))
        .route("/api/v1/updates/clear-history", post(updates_clear_history))
        .route("/api/v1/updates/upload/apply", post(updates_upload_apply))
        .route(
            "/api/v1/updates/upload/:component",
            delete(updates_upload_discard),
        )
        .route(
            "/api/v1/updates/upload/:component/:file",
            put(updates_upload_file),
        )
        .route("/api/v1/events", get(events))
        .merge(crate::api_tasks::routes())
        .merge(crate::api_pnp_head::routes())
        .merge(crate::api_pnp_nodes::routes())
        .merge(crate::node_versions::routes())
        .merge(crate::api_node_update::routes())
        .merge(crate::api_printers::routes())
        .merge(crate::api_artifacts::routes())
        .merge(crate::api_projects::routes())
        .merge(crate::api_folder_projects::routes())
        .merge(crate::api_pstore::routes(&state.cfg))
        .merge(crate::api_fabrication::routes(&state.cfg))
        .merge(crate::api_catalogs::routes(&state.cfg))
        .merge(crate::api_work::routes())
        .merge(crate::api_push::routes())
        .merge(crate::api_app::routes())
        .merge(crate::api_compat::routes())
        .merge(crate::api_slice::routes())
        .merge(crate::api_system::routes())
        .merge(crate::api_totp::routes())
        .merge(crate::api_schedules::routes())
        .merge(crate::api_records::routes())
        .merge(crate::api_auth::routes())
        .merge(crate::design::routes())
        .layer(DefaultBodyLimit::max(limit))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            local_until_setup,
        ))
        .layer(axum::middleware::from_fn_with_state(
            state.clone(),
            crate::api_auth::audit_denials,
        ))
        .with_state(state);
    let app = match studio {
        // the pages of Studio: a file that is not there is the start page, so a reload on any page of the application works
        Some(dir) => {
            let index = dir.join("index.html");
            app.fallback_service(
                tower_http::services::ServeDir::new(dir)
                    .fallback(tower_http::services::ServeFile::new(index)),
            )
        }
        None => app,
    };
    app.layer(axum::middleware::from_fn_with_state(
        guard.clone(),
        safe_headers,
    ))
    .layer(axum::middleware::from_fn_with_state(
        guard,
        plain_http_scope,
    ))
}

// ---- who is who -----------------------------------------------------------------------------------------------------------------------

/// The revision of the interface of this server (`docs/API.md`): it goes up when a request or an answer changes in a way a client has to know. A client that needs a
/// newer revision than the one it finds can say so instead of failing on a field.
pub const API_REVISION: u32 = 1;

/// Whether the data folder takes a file: the thing that fails first on a full or read-only disk, which is when the jobs and the users can no longer be kept.
fn storage_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(".health-probe");
    let ok = std::fs::write(&probe, b"ok").is_ok();
    let _ = std::fs::remove_file(&probe);
    ok
}

/// Open to anyone, so it says little: the name, the version, the revision of the interface and whether the server is well (`ok`) or not (`degraded`: its data folder does
/// not take a file, or a thread panicked while it held a lock). Who is logged in also gets the uptime, the state of the storage and the features this build and these
/// settings have.
async fn health(State(s): State<Shared>, headers: axum::http::HeaderMap) -> Json<Value> {
    let logged_in = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|token| s.auth.locked().identify(token.trim(), now()).is_some());
    let dir = s.cfg.data_dir.clone();
    let writable = tokio::task::spawn_blocking(move || storage_writable(&dir))
        .await
        .unwrap_or(false);
    let recovered = crate::sync::recovered();
    let mut answer = json!({
        "name": "eh3d-server",
        "version": env!("CARGO_PKG_VERSION"),
        "api_revision": API_REVISION,
        "status": if writable && recovered == 0 { "ok" } else { "degraded" },
    });
    if logged_in {
        answer["uptime_s"] = json!(s.started.elapsed().as_secs());
        answer["storage"] = json!({ "writable": writable });
        answer["recovered_locks"] = json!(recovered);
        answer["features"] = json!({
            "serial": cfg!(feature = "serial"),
            "studio": s.cfg.studio_dir.is_some(),
            "updates": s.updates.is_some(),
            "url_token": s.policy.get().url_token,
            "local_until_setup": s.cfg.local_until_setup_in_force(s.policy.get().network_open),
            "trust_forwarded_for": s.cfg.trust_forwarded_for,
            "exit_on_panic": s.cfg.exit_on_panic,
            "persist_sessions": s.policy.get().persist_sessions,
        });
    }
    Json(answer)
}

/// The contract of the interface (`docs/openapi.json`) as this build of the server has it, so that a client can ask which routes the server it talks to has and notice the
/// ones that were withdrawn. It is read-only and for any login or token (a viewer); the answer has an `ETag` (the SHA-256 of the document) and may be kept for five minutes,
/// and `If-None-Match` with the same tag is answered `304` with no body.
const OPENAPI_JSON: &str = include_str!("../docs/openapi.json");

fn openapi_etag() -> &'static str {
    static TAG: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    TAG.get_or_init(|| {
        use sha2::{Digest, Sha256};
        format!(
            "\"{}\"",
            hex::encode(Sha256::digest(OPENAPI_JSON.as_bytes()))
        )
    })
}

/// Whether an `If-None-Match` header names the tag (a list of tags, or `*`, or a weak tag).
pub(crate) fn etag_matches(header: &str, tag: &str) -> bool {
    header
        .split(',')
        .map(str::trim)
        .any(|t| t == "*" || t.trim_start_matches("W/") == tag)
}

async fn openapi_json(Authed(who, _): Authed, headers: axum::http::HeaderMap) -> Response {
    if let Err(e) = need(&who, Role::Viewer) {
        return e.into_response();
    }
    let tag = openapi_etag();
    let cache = "private, max-age=300";
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| etag_matches(v, tag));
    if unchanged {
        return (
            StatusCode::NOT_MODIFIED,
            [(header::ETAG, tag), (header::CACHE_CONTROL, cache)],
        )
            .into_response();
    }
    (
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::ETAG, tag),
            (header::CACHE_CONTROL, cache),
        ],
        OPENAPI_JSON,
    )
        .into_response()
}

async fn setup_status(State(s): State<Shared>) -> Json<Value> {
    Json(json!({ "needed": s.auth.locked().needs_setup() }))
}

#[derive(Deserialize)]
struct SetupBody {
    code: String,
    name: String,
    password: String,
}

async fn setup(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    ApiJson(b): ApiJson<SetupBody>,
) -> ApiResult {
    let ip = client_ip(&s, peer, &headers)
        .map(|a| a.to_string())
        .unwrap_or_default();
    let name = b.name.clone();
    let audit = s.clone();
    // hashing a password takes a moment of work: not on the thread that serves the others
    let result =
        tokio::task::spawn_blocking(move || s.auth.locked().setup(&b.code, &b.name, &b.password))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match result {
        Ok(()) => audit
            .audit
            .event("setup", &[("who", &name), ("role", "admin"), ("ip", &ip)]),
        Err(e) => audit.audit.event(
            "setup_failed",
            &[("who", &name), ("ip", &ip), ("code", e.code())],
        ),
    }
    result?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct LoginBody {
    name: String,
    password: String,
    /// The code of the authenticator app or a recovery code, for a user with the second step on.
    #[serde(default)]
    code: Option<String>,
}

async fn login(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    ApiJson(b): ApiJson<LoginBody>,
) -> ApiResult {
    // the address of the socket: a header could be written by the one who is guessing (see `client_ip`)
    let ip = client_ip(&s, peer, &headers);
    let shown_ip = ip.map(|a| a.to_string()).unwrap_or_default();
    let name = b.name.clone();
    let audit = s.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::auth::check_apart(&s.auth, &b.name, &b.password, ip);
        s.auth
            .locked()
            .login_from_code(&b.name, &b.password, b.code.as_deref(), now(), ip)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match &result {
        Ok((_, role, _, _, recovery)) => {
            audit.audit.event(
                "login",
                &[("who", &name), ("role", role.name()), ("ip", &shown_ip)],
            );
            if *recovery {
                audit
                    .audit
                    .event("totp_recovery_used", &[("who", &name), ("ip", &shown_ip)]);
            }
        }
        Err(AuthError::TotpRequired) => audit
            .audit
            .event("login_code_needed", &[("who", &name), ("ip", &shown_ip)]),
        Err(e) => audit.audit.event(
            "login_failed",
            &[("who", &name), ("ip", &shown_ip), ("code", e.code())],
        ),
    }
    let (token, role, expires, ..) = result?;
    Ok(Json(
        json!({ "token": token, "name": name, "role": role, "expires_s": expires }),
    ))
}

async fn logout(
    State(s): State<Shared>,
    Authed(who, token): Authed,
) -> Result<(axum::http::HeaderMap, Json<Value>), ApiError> {
    s.auth.locked().logout(&token);
    note(&s, "logout", &who, &[]);
    Ok((
        cookie_headers(&s.cfg, clearing_cookie(&s.cfg)),
        Json(json!({ "ok": true })),
    ))
}

/// The headers of an answer that sets or takes away the cookie of the session (none when the switch is off or the line cannot be written).
pub(crate) fn cookie_headers(
    cfg: &crate::config::ServerConfig,
    line: Option<header::HeaderValue>,
) -> axum::http::HeaderMap {
    let mut h = axum::http::HeaderMap::new();
    if cfg.auth_remember_cookie {
        if let Some(v) = line {
            h.insert(header::SET_COOKIE, v);
        }
    }
    h
}

async fn session(Authed(who, _): Authed) -> ApiResult {
    Ok(Json(
        json!({ "name": who.name, "role": who.role, "is_token": who.is_token }),
    ))
}

#[derive(Deserialize)]
struct PasswordBody {
    old: String,
    new: String,
    /// The code of the second step (or a recovery code), asked from a person who has it on.
    #[serde(default)]
    code: Option<String>,
}

async fn change_password(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<PasswordBody>,
) -> ApiResult {
    if who.is_token {
        return Err(forbidden());
    }
    let ip = client_ip(&s, peer, &headers);
    let audit = s.clone();
    let name = who.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::auth::check_apart(&s.auth, &who.name, &b.old, ip);
        crate::auth::hash_apart(&b.new);
        s.auth.locked().change_password_with_code(
            &who.name,
            &b.old,
            &b.new,
            b.code.as_deref(),
            now(),
            ip,
        )
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match &result {
        Ok(recovery) => {
            if *recovery {
                note(&audit, "totp_recovery_used", &name, &[]);
            }
            note(&audit, "password_changed", &name, &[]);
        }
        Err(e) => note(
            &audit,
            "password_change_failed",
            &name,
            &[("code", e.code())],
        ),
    }
    // the login is good: a missing or wrong code is not a login that ended
    result.map_err(|e| match e {
        AuthError::TotpRequired => ApiError::new(
            StatusCode::FORBIDDEN,
            "account_code_required",
            "send code: a code of the authenticator app or a recovery code",
        ),
        AuthError::TotpInvalid => ApiError::new(StatusCode::FORBIDDEN, "totp_invalid", ""),
        AuthError::TotpUsed => ApiError::new(StatusCode::FORBIDDEN, "totp_used", ""),
        other => other.into(),
    })?;
    Ok(Json(json!({ "ok": true })))
}

/// The updates of the installed services: what is installed, what the last check found and what the helper is doing.
async fn updates_view(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    Ok(Json(match &s.updates {
        Some(u) => {
            let mut view = u.view();
            let files: serde_json::Map<String, Value> = crate::updates::UPLOADABLE
                .iter()
                .map(|id| {
                    let list = u
                        .uploaded(id)
                        .into_iter()
                        .map(|(name, size)| json!({ "name": name, "size": size }))
                        .collect();
                    (id.to_string(), Value::Array(list))
                })
                .collect();
            view["upload"] = json!({
                "allowed": s.policy.get().update_allow_upload,
                "max_mb": s.cfg.update_upload_max_mb,
                "arch": std::env::consts::ARCH,
                "files": files,
            });
            view["app"] = crate::api_app::offer(&s);
            view["restart"] = restart_view(&s, u);
            view
        }
        None => {
            json!({ "enabled": false, "components": [], "state": "idle", "message": "", "log": [], "pending": false })
        }
    }))
}

fn updates_of(s: &Shared) -> Result<&crate::updates::Updates, ApiError> {
    s.updates.as_ref().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "updates_off",
            "the updates are not set up on this server (updates_dir in server.cfg)",
        )
    })
}

fn updates_fail(e: String) -> ApiError {
    ApiError::new(StatusCode::CONFLICT, "update_refused", e)
}

async fn updates_check(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    updates_of(&s)?
        .request("check", &[])
        .map_err(updates_fail)?;
    note(&s, "update_check", &who, &[]);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ApplyBody {
    components: Vec<String>,
}

/// The refusal of a job (to prepare, to resume or to start) while an update that restarts the server waits or runs.
pub(crate) fn update_pending() -> ApiError {
    ApiError::new(
        StatusCode::CONFLICT,
        "update_pending",
        "an update is waiting or running: it restarts the server and would stop the job",
    )
}

/// The update and its undoing restart the server, which stops every running job: neither is done while one runs.
fn no_job_running(s: &Shared) -> Result<(), ApiError> {
    let drilling = s.jobs.locked().list().iter().any(|j| j.state.active());
    // the jobs of the machine plugins too
    let working = s.work.jobs.locked().list().iter().any(|j| j.state.active());
    if drilling || working {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "machines_busy",
            "a job is running: the update restarts the server and would stop it",
        ));
    }
    Ok(())
}

/// The update (or its undoing) of the server restarts it, and a restart ends the logins unless `persist_sessions` is on: with the switch `update_keep_logins` the logins are kept
/// for the restart, for the few minutes of `update_keep_logins_s`, so the pages can follow the update to the end.
fn keep_logins_for_restart(s: &Shared, components: &[String]) {
    if s.policy.get().update_keep_logins && components.iter().any(|c| c == "server") {
        s.auth
            .locked()
            .keep_for_restart(s.cfg.update_keep_logins_s, crate::jobs::now());
    }
}

async fn updates_apply(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ApplyBody>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    no_job_running(&s)?;
    updates_of(&s)?
        .request_with("apply", &b.components, s.policy.get().update_allow_unsigned)
        .map_err(updates_fail)?;
    keep_logins_for_restart(&s, &b.components);
    note(
        &s,
        "update_apply",
        &who,
        &[("components", &b.components.join(","))],
    );
    Ok(Json(json!({ "ok": true })))
}

/// The jobs a restart of the server would stop: the active ones of both books, and whether both could be read. The books are not waited for: a server
/// that is stuck with one of them held answers all the same, and says it does not know.
fn jobs_a_restart_stops(s: &Shared) -> (bool, Vec<Value>) {
    let mut known = true;
    let mut jobs = Vec::new();
    match s.jobs.try_lock() {
        Ok(book) => jobs.extend(book.list().iter().filter(|j| j.state.active()).map(
            |j| json!({ "id": j.id, "machine": j.machine, "name": j.name, "state": j.state }),
        )),
        Err(_) => known = false,
    }
    match s.work.jobs.try_lock() {
        Ok(book) => jobs.extend(book.list().iter().filter(|j| j.state.active()).map(
            |j| json!({ "id": j.id, "machine": j.machine, "name": j.name, "state": j.state }),
        )),
        Err(_) => known = false,
    }
    (known, jobs)
}

/// The restart that waits for a person, with what it discards; null when none waits.
fn restart_view(s: &Shared, updates: &crate::updates::Updates) -> Value {
    let Some(mut waiting) = updates.restart_waiting() else {
        return Value::Null;
    };
    let (known, jobs) = jobs_a_restart_stops(s);
    let policy = s.policy.get();
    let logins_kept = policy.persist_sessions || policy.update_keep_logins;
    waiting["discards"] = json!({ "jobs_known": known, "jobs": jobs, "logins_end": !logins_kept });
    waiting
}

#[derive(Deserialize)]
struct RestartBody {
    /// `restart.id` of `GET /updates`.
    id: String,
    /// The ids of `restart.discards.jobs` the person was shown.
    #[serde(default)]
    jobs: Vec<String>,
    #[serde(default)]
    confirm: bool,
}

/// A person confirms the restart that the helper left waiting because it could not tell whether a job runs.
async fn updates_restart(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<RestartBody>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    // a program never decides that a job may be lost
    if who.is_token {
        return Err(forbidden());
    }
    let updates = updates_of(&s)?;
    if !b.confirm {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "confirm_required",
            "send confirm: true to restart the server: what runs on it is stopped",
        ));
    }
    let Some(waiting) = updates.restart_waiting() else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "no_restart_waiting",
            "",
        ));
    };
    let (_, jobs) = jobs_a_restart_stops(&s);
    let unseen = jobs
        .iter()
        .filter_map(|j| j["id"].as_str())
        .any(|id| !b.jobs.iter().any(|seen| seen == id));
    if waiting["id"].as_str() != Some(b.id.as_str()) || unseen {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "restart_changed",
            "what the restart discards is not what was shown: read GET /updates again",
        ));
    }
    updates.request_restart(&b.id).map_err(updates_fail)?;
    keep_logins_for_restart(&s, &["server".to_string()]);
    note(&s, "update_restart", &who, &[("jobs", &b.jobs.join(","))]);
    Ok(Json(json!({ "ok": true })))
}

/// Puts back the version that the last update of those components left behind.
async fn updates_undo(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ApplyBody>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    no_job_running(&s)?;
    updates_of(&s)?
        .request("undo", &b.components)
        .map_err(updates_fail)?;
    keep_logins_for_restart(&s, &b.components);
    note(
        &s,
        "update_undo",
        &who,
        &[("components", &b.components.join(","))],
    );
    Ok(Json(json!({ "ok": true })))
}

/// Empties the list of what the helper did before.
async fn updates_clear_history(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    updates_of(&s)?
        .request("clear_history", &[])
        .map_err(updates_fail)?;
    note(&s, "update_clear_history", &who, &[]);
    Ok(Json(json!({ "ok": true })))
}

// ---- a release uploaded by hand (no GitHub): the server keeps the files and the helper checks and installs them ------------------------

fn upload_allowed(s: &Shared) -> Result<(), ApiError> {
    if s.policy.get().update_allow_upload {
        return Ok(());
    }
    Err(ApiError::new(
        StatusCode::CONFLICT,
        "update_upload_off",
        "uploading a release is off: the switch update_allow_upload of the security page",
    ))
}

fn bad_update_file(why: impl Into<String>) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_update_file", why)
}

fn upload_storage(e: std::io::Error) -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", e.to_string())
}

/// Takes one file of a release into the inbox of its component, as it comes (it is not held in memory), up to its limit, and moves it into place only when it is whole.
async fn updates_upload_file(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((component, name)): Path<(String, String)>,
    body: axum::body::Body,
) -> ApiResult {
    use futures_util::StreamExt;
    use sha2::{Digest, Sha256};
    use tokio::io::AsyncWriteExt;

    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    let updates = updates_of(&s)?;
    upload_allowed(&s)?;
    let kind = crate::updates::upload_kind(&component, &name, std::env::consts::ARCH).ok_or_else(
        || {
            bad_update_file(format!(
                "this is not a file of a release of the component for this machine (linux-{})",
                std::env::consts::ARCH
            ))
        },
    )?;
    if updates.busy() {
        return Err(updates_fail(
            "an update is already waiting or running".into(),
        ));
    }
    let limit = kind.limit(s.cfg.update_upload_max_mb * 1024 * 1024);
    let part = updates
        .start_upload(&component, &name)
        .map_err(upload_storage)?
        .ok_or_else(|| {
            bad_update_file("the files of another release are waiting: discard them first")
        })?;
    let mut file = tokio::fs::File::create(part.path())
        .await
        .map_err(upload_storage)?;
    let mut hash = Sha256::new();
    let mut size = 0u64;
    let mut chunks = body.into_data_stream();
    while let Some(chunk) = chunks.next().await {
        let chunk = chunk.map_err(|_| bad_update_file("the file did not arrive whole"))?;
        size += chunk.len() as u64;
        if size > limit {
            return Err(ApiError::new(
                StatusCode::PAYLOAD_TOO_LARGE,
                "too_big",
                format!("this file may have at most {limit} bytes (update_upload_max_mb for the package)"),
            ));
        }
        hash.update(&chunk);
        file.write_all(&chunk).await.map_err(upload_storage)?;
    }
    if size == 0 {
        return Err(bad_update_file("the file is empty"));
    }
    file.sync_all().await.map_err(upload_storage)?;
    drop(file);
    part.keep().map_err(upload_storage)?;
    let sha256 = hex::encode(hash.finalize());
    note(
        &s,
        "update_upload",
        &who,
        &[
            ("component", &component),
            ("file", &name),
            ("bytes", &size.to_string()),
            ("sha256", &sha256),
        ],
    );
    Ok(Json(
        json!({ "ok": true, "file": name, "size": size, "sha256": sha256 }),
    ))
}

/// Throws away what was uploaded for a component. It is allowed with the switch off, so what was left can be cleared.
async fn updates_upload_discard(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(component): Path<String>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    let updates = updates_of(&s)?;
    if !crate::updates::UPLOADABLE.contains(&component.as_str()) {
        return Err(bad_update_file(
            "this is not a component that can be updated",
        ));
    }
    if updates.busy() {
        return Err(updates_fail(
            "an update is already waiting or running".into(),
        ));
    }
    updates.discard_upload(&component).map_err(upload_storage)?;
    note(
        &s,
        "update_upload_discard",
        &who,
        &[("component", &component)],
    );
    Ok(Json(json!({ "ok": true })))
}

/// Asks the helper to install what was uploaded. The helper checks it all again; this only refuses what is not complete.
async fn updates_upload_apply(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ApplyBody>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:updates")?;
    let updates = updates_of(&s)?;
    upload_allowed(&s)?;
    // publishing the app of the phones restarts nothing, so it does not wait for the machines
    if b.components.iter().any(|c| c != crate::updates::APP) {
        no_job_running(&s)?;
    }
    for component in &b.components {
        if !crate::updates::UPLOADABLE.contains(&component.as_str()) {
            continue; // the request itself refuses it, by name
        }
        let missing = updates.missing(component, std::env::consts::ARCH);
        if !missing.is_empty() {
            return Err(updates_fail(format!(
                "the upload of '{component}' lacks: {}",
                missing.join(", ")
            )));
        }
    }
    updates
        .request("apply_upload", &b.components)
        .map_err(updates_fail)?;
    keep_logins_for_restart(&s, &b.components);
    note(
        &s,
        "update_upload_apply",
        &who,
        &[("components", &b.components.join(","))],
    );
    Ok(Json(json!({ "ok": true })))
}

async fn list_users(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:users")?;
    let auth = s.auth.locked();
    let users: Vec<Value> = auth
        .users()
        .into_iter()
        .map(|(name, role, disabled)| {
            let totp = auth.totp_status(&name).0;
            json!({ "name": name, "role": role, "disabled": disabled, "totp": totp })
        })
        .collect();
    Ok(Json(Value::Array(users)))
}

#[derive(Deserialize)]
struct NewUser {
    name: String,
    role: Role,
    password: String,
    #[serde(flatten)]
    proof: Proof,
}

async fn add_user(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewUser>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:users")?;
    if !who.may_open_accounts() {
        return Err(beyond_the_token(
            "a token that expires cannot make users: use a login or a token that does not expire",
        ));
    }
    if !who.may_hand_out(b.role) {
        return Err(beyond_the_token(
            "a token limited to some scopes cannot make an administrator, nor a user whose role can use more than the token",
        ));
    }
    let ip = client_ip(&s, peer, &headers);
    confirm_account_action(&s, &who, ip, b.proof).await?;
    let audit = s.clone();
    let (name, role) = (b.name.clone(), b.role);
    tokio::task::spawn_blocking(move || {
        crate::auth::hash_apart(&b.password);
        s.auth.locked().add_user(&b.name, b.role, &b.password)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))??;
    note(
        &audit,
        "user_add",
        &who,
        &[("user", &name), ("user_role", role.name())],
    );
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct UserChange {
    role: Option<Role>,
    password: Option<String>,
    disabled: Option<bool>,
    #[serde(flatten)]
    proof: Proof,
}

async fn update_user(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    Authed(who, _): Authed,
    Path(name): Path<String>,
    ApiJson(b): ApiJson<UserChange>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:users")?;
    let audit = s.clone();
    let shown = name.clone();
    let what = format!(
        "{}{}{}",
        if b.role.is_some() { "role " } else { "" },
        if b.password.is_some() {
            "password "
        } else {
            ""
        },
        if b.disabled.is_some() { "disabled" } else { "" }
    );
    let actor = who.clone();
    let opens = {
        let auth = s.auth.locked();
        auth.check_user_change(&who, &name, b.role, b.password.is_some(), b.disabled)?;
        auth.change_opens(&name, b.role, b.password.is_some(), b.disabled)
    };
    // lowering a role or disabling gives nobody a way in: nothing is asked
    if opens {
        let ip = client_ip(&s, peer, &headers);
        confirm_account_action(&s, &who, ip, b.proof).await?;
    }
    tokio::task::spawn_blocking(move || {
        if let Some(password) = &b.password {
            crate::auth::hash_apart(password);
        }
        // checked and changed under the same lock
        let mut auth = s.auth.locked();
        auth.check_user_change(&actor, &name, b.role, b.password.is_some(), b.disabled)?;
        // the account may have changed while nothing was asked
        if !opens && auth.change_opens(&name, b.role, b.password.is_some(), b.disabled) {
            return Err(AuthError::ForbiddenScope);
        }
        auth.update_user(&name, b.role, b.password.as_deref(), b.disabled)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))??;
    note(
        &audit,
        "user_update",
        &who,
        &[("user", &shown), ("changed", what.trim())],
    );
    Ok(Json(json!({ "ok": true })))
}

async fn delete_user(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(name): Path<String>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:users")?;
    {
        let mut auth = s.auth.locked();
        auth.check_user_delete(&who, &name)?;
        auth.delete_user(&name)?;
    }
    note(&s, "user_delete", &who, &[("user", &name)]);
    Ok(Json(json!({ "ok": true })))
}

async fn list_tokens(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:tokens")?;
    let tokens: Vec<Value> = s
        .auth
        .locked()
        .tokens()
        .iter()
        .map(|t| {
            json!({
                "id": t.id, "name": t.name, "role": t.role, "created": t.created,
                "last_used": t.last_used, "expires": t.expires,
                "template": t.template, "scopes": t.scopes,
            })
        })
        .collect();
    Ok(Json(Value::Array(tokens)))
}

#[derive(Deserialize)]
struct NewToken {
    name: String,
    role: Role,
    /// How many days the token lasts (1 to 3650); left out, the server's `token_default_days` (0: it does not expire).
    days: Option<u32>,
    /// The kind of program: `phoenix`, `cam`, `client` or `custom`. The `phoenix` and `cam` templates can never carry the scopes of the machines.
    #[serde(default)]
    template: Option<String>,
    /// What the token is limited to (see `docs/API.md`); left out, the whole of its role (for `phoenix` and `cam`, the whole of what they may hold).
    #[serde(default)]
    scopes: Option<Vec<String>>,
    #[serde(flatten)]
    proof: Proof,
}

async fn add_token(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewToken>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:tokens")?;
    // a token limited to some scopes makes tokens limited to some of the same ones, never a looser one that would take it out of its limits
    if let Some(mine) = &who.scopes {
        let inside = b
            .scopes
            .as_ref()
            .is_some_and(|list| list.iter().all(|s| mine.contains(s)));
        if !inside {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden_scope",
                "a token limited to some scopes can only make tokens limited to some of the same scopes",
            ));
        }
    }
    let ip = client_ip(&s, peer, &headers);
    confirm_account_action(&s, &who, ip, b.proof).await?;
    let days = b.days.or(Some(s.cfg.token_default_days).filter(|d| *d > 0));
    // a token made by a token that expires does not outlive it
    let (id, secret) = s.auth.locked().create_token_within(
        &b.name,
        b.role,
        now(),
        days,
        b.template.as_deref(),
        b.scopes.as_deref(),
        who.expires,
    )?;
    note(
        &s,
        "token_add",
        &who,
        &[
            ("token", &id),
            ("name", &b.name),
            ("token_role", b.role.name()),
            ("days", &days.map(|d| d.to_string()).unwrap_or_default()),
            ("template", b.template.as_deref().unwrap_or("")),
            (
                "scopes",
                &b.scopes.as_ref().map(|l| l.join(",")).unwrap_or_default(),
            ),
        ],
    );
    // the secret is shown this once
    Ok(Json(json!({ "id": id, "token": secret })))
}

/// Gives a token a new secret; the old one stops working at once.
async fn rotate_token(
    State(s): State<Shared>,
    peer: Option<axum::extract::ConnectInfo<std::net::SocketAddr>>,
    headers: axum::http::HeaderMap,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:tokens")?;
    let proof: Proof = optional_object(&body)?;
    let ip = client_ip(&s, peer, &headers);
    confirm_account_action(&s, &who, ip, proof).await?;
    let secret = {
        let mut auth = s.auth.locked();
        // whoever rotates a token gets its secret: a token limited to some scopes may only rotate one limited to some of the same ones
        if let Some(mine) = &who.scopes {
            let target = auth
                .tokens()
                .iter()
                .find(|t| t.id == id)
                .ok_or(AuthError::UnknownToken)?;
            let inside =
                crate::auth::effective_scopes(target.template.as_deref(), target.scopes.as_deref())
                    .is_some_and(|list| list.iter().all(|s| mine.contains(s)));
            if !inside {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "forbidden_scope",
                    "a token limited to some scopes can only rotate tokens limited to some of the same scopes",
                ));
            }
        }
        // nor does a caller that expires get the secret of a token that lasts longer than itself
        if let Some(end) = who.expires {
            let target = auth
                .tokens()
                .iter()
                .find(|t| t.id == id)
                .ok_or(AuthError::UnknownToken)?;
            if target.expires.is_none_or(|t| t > end) {
                return Err(beyond_the_token(
                    "a token that expires can only rotate a token that expires no later",
                ));
            }
        }
        auth.rotate_token(&id)?
    };
    note(&s, "token_rotate", &who, &[("token", &id)]);
    Ok(Json(json!({ "id": id, "token": secret })))
}

async fn delete_token(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:tokens")?;
    s.auth.locked().delete_token(&id)?;
    note(&s, "token_delete", &who, &[("token", &id)]);
    Ok(Json(json!({ "ok": true })))
}

// ---- the machines ---------------------------------------------------------------------------------------------------------------------

async fn list_machines(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let list: Vec<Value> = s
        .machines
        .locked()
        .list()
        .iter()
        .map(MachineRecord::public)
        .collect();
    Ok(Json(Value::Array(list)))
}

/// Every machine with what it is doing, grouped by station: the one view a central screen needs to follow all of them at once.
async fn fleet(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let machines = s.machines.locked();
    let jobs = s.jobs.locked();
    let mut list = Vec::new();
    let mut stations: Vec<(String, Vec<String>)> = Vec::new();
    let (mut idle, mut busy, mut waiting) = (0usize, 0usize, 0usize);
    for m in machines.list() {
        let public = m.public();
        let mine = jobs.list().iter().filter(|j| j.machine == m.id);
        let active = mine.clone().find(|j| j.state.active());
        let ready = mine
            .clone()
            .filter(|j| j.state == crate::jobs::JobState::Ready)
            .count();
        let state = match active.map(|j| j.state) {
            Some(crate::jobs::JobState::WaitingOperator) => {
                waiting += 1;
                "waiting"
            }
            Some(_) => {
                busy += 1;
                "busy"
            }
            None => {
                idle += 1;
                "idle"
            }
        };
        let job = active.map(|j| {
            let percent = (j.items_done * 100)
                .checked_div(j.items_total)
                .map_or(0, |p| p.min(100));
            json!({
                "id": j.id, "name": j.name, "kind": j.kind, "state": j.state, "by": j.by,
                "items_done": j.items_done, "items_total": j.items_total,
                "holes_done": j.holes_done, "holes_total": j.holes_total,
                "percent": percent, "pause": j.pause, "estimate_s": j.view.estimate_s, "line": j.line,
                "tool": j.current_tool(),
            })
        });
        match stations.iter_mut().find(|(id, _)| *id == m.station) {
            Some((_, ids)) => ids.push(m.id.clone()),
            None => stations.push((m.station.clone(), vec![m.id.clone()])),
        }
        list.push(json!({
            "id": m.id, "name": m.name, "model": m.model, "station": m.station,
            "connection": public["connection"]["kind"], "state": state, "job": job, "ready": ready,
        }));
    }
    // the machines of a named station first, those without one at the end
    stations.sort_by(|a, b| a.0.is_empty().cmp(&b.0.is_empty()).then(a.0.cmp(&b.0)));
    let station_count = stations.iter().filter(|(id, _)| !id.is_empty()).count();
    let mut answer = json!({
        "stations": stations.into_iter().map(|(id, ids)| json!({"id": id, "machines": ids})).collect::<Vec<_>>(),
        "machines": list,
        "summary": {"machines": idle + busy + waiting, "idle": idle, "busy": busy, "waiting": waiting, "stations": station_count},
    });
    // the nodes of the pick-and-place machines: only while their switch is on, so that the answer of a server that does not use them is what it was
    if s.pnp_nodes.limits.enabled {
        answer["pnp_nodes"] = s.pnp_nodes.counts(std::time::Instant::now());
    }
    Ok(Json(answer))
}

/// The refusal of a request that would loosen a limit of a Bungard machine.
fn bungard_looser(found: &crate::tighten::Loosened) -> ApiError {
    ApiError::new(
        StatusCode::UNPROCESSABLE_ENTITY,
        "machine_limit_looser",
        found.detail("machines.json"),
    )
}

async fn add_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(mut record): ApiJson<MachineRecord>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "machines:manage")?;
    let shown = {
        let mut machines = s.machines.locked();
        if machines.get(&record.id).is_none() {
            // a machine made again with the id of a deleted one keeps what that one had
            let removed = s.limit_memory.locked().bungard(&record.id).cloned();
            if let Some(old) = &removed {
                crate::tighten::inherit_bungard(old, &mut record);
            }
            if let Some(found) = crate::tighten::bungard_machine(removed.as_ref(), &record) {
                return Err(bungard_looser(&found));
            }
        }
        let shown = record.public();
        machines.add(record)?;
        shown
    };
    note(
        &s,
        "machine_add",
        &who,
        &[("machine", shown["id"].as_str().unwrap_or(""))],
    );
    s.publish(json!({ "type": "machine", "id": shown["id"] }));
    Ok(Json(shown))
}

async fn get_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let machines = s.machines.locked();
    machines
        .get(&id)
        .map(|m| tagged_machine(m.public()))
        .ok_or_else(|| MachineError::Unknown.into())
}

/// The tag of the version of a machine that was read: the SHA-256 of what is shown of it.
fn machine_tag(shown: &Value) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(shown.to_string().as_bytes()))
}

/// A machine as it is shown, with its tag in `ETag`.
fn tagged_machine(shown: Value) -> Response {
    let tag = format!("\"{}\"", machine_tag(&shown));
    ([(header::ETAG, tag)], Json(shown)).into_response()
}

async fn put_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    headers: HeaderMap,
    ApiJson(body): ApiJson<Value>,
) -> Result<Response, ApiError> {
    need(&who, Role::Admin)?;
    need_scope(&who, "machines:manage")?;
    let read = crate::api_pstore::if_match(&headers);
    let mut record: MachineRecord = serde_json::from_value(body.clone()).map_err(|e| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            e.to_string(),
        )
    })?;
    record.id = id;
    if s.jobs.locked().active_on(&record.id).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "machine_busy",
            "a job is running on this machine",
        ));
    }
    // a client that does not know about spindles must not undo what was set: what the request leaves out stays as it was
    let mut machines = s.machines.locked();
    let old = machines.get(&record.id).cloned();
    // two people never save over each other without knowing: a machine that is there is saved over the version that was read
    // With `machine_require_if_match` off a save without the tag is taken; a tag that is sent is still checked.
    if let Some(old) = &old {
        match &read {
            Some(read) if !crate::pstore::tag_matches(read, &machine_tag(&old.public())) => {
                return Err(crate::pstore::PError::PreconditionFailed.into());
            }
            None if s.policy.get().machine_require_if_match => {
                return Err(crate::pstore::PError::PreconditionRequired.into());
            }
            _ => {}
        }
    }
    if let Some(old) = &old {
        let sent = |k: &str| body.get(k).is_some();
        if !sent("spindle") {
            record.spindle = old.spindle.clone();
        }
        if !sent("spindle_guard") {
            record.spindle_guard = old.spindle_guard.clone();
        }
        if !sent("spindle_original") {
            record.spindle_original = old.spindle_original;
        }
        if !sent("spindle_vfd") {
            record.spindle_vfd = old.spindle_vfd;
        }
        if !sent("allow_dollar") {
            record.allow_dollar = old.allow_dollar;
        }
        if !sent("tool_head") {
            record.tool_head = old.tool_head.clone();
        }
        if !sent("keepouts") {
            record.keepouts = old.keepouts.clone();
        }
        if !sent("keepout_margin_mm") {
            record.keepout_margin_mm = old.keepout_margin_mm;
        }
    }
    let shown = record.public();
    // a change of a machine that is not there is answered by `replace`
    if let Some(old) = &old {
        if let Some(found) = crate::tighten::bungard_machine(Some(&old.into()), &record) {
            return Err(bungard_looser(&found));
        }
    }
    let id = record.id.clone();
    machines.replace(record)?;
    // what is kept, with the secrets that stayed: the answer and its tag are those of the next read
    let shown = machines.get(&id).map_or(shown, MachineRecord::public);
    drop(machines);
    note(
        &s,
        "machine_update",
        &who,
        &[("machine", shown["id"].as_str().unwrap_or(""))],
    );
    s.publish(json!({ "type": "machine", "id": shown["id"] }));
    Ok(tagged_machine(shown))
}

/// The spindle of the machine: which one it carries, what each can hold, the switch that says what happens to a job that asks for more, and the top speed the node should be set to.
async fn spindle_get(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    Ok(Json(machine_of(&s, &id)?.spindle_view()))
}

#[derive(Deserialize)]
struct SpindleBody {
    spindle: Option<String>,
    guard: Option<String>,
    original: Option<crate::spindle::Override>,
    vfd: Option<crate::spindle::Override>,
}

/// Sets the spindle, the switch (`reject` or `warn`) or the limits of a spindle (`original` and `vfd`: the members that are sent replace the starting ones, `{}` goes back to them).
async fn spindle_put(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<SpindleBody>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "machines:manage")?;
    let mut machines = s.machines.locked();
    let old = machines
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::from(MachineError::Unknown))?;
    let change = |m: &mut MachineRecord| {
        if let Some(v) = b.spindle {
            m.spindle = v;
        }
        if let Some(v) = b.guard {
            m.spindle_guard = v;
        }
        if let Some(v) = b.original {
            m.spindle_original = Some(v).filter(|o| *o != Default::default());
        }
        if let Some(v) = b.vfd {
            m.spindle_vfd = Some(v).filter(|o| *o != Default::default());
        }
    };
    let mut wanted = old.clone();
    change.clone()(&mut wanted);
    if let Some(found) = crate::tighten::bungard_machine(Some(&(&old).into()), &wanted) {
        return Err(bungard_looser(&found));
    }
    let record = machines
        .edit(&id, change)
        .map_err(|e| {
            ApiError::new(
                if e == MachineError::BadSpindle {
                    StatusCode::UNPROCESSABLE_ENTITY
                } else {
                    return ApiError::from(e);
                },
                e.code(),
                "the spindle must be original or vfd, the switch reject or warn, and the limits numbers that can be used (the slowest not above the fastest)",
            )
        })?;
    drop(machines);
    note(&s, "spindle_update", &who, &[("machine", &id)]);
    s.publish(json!({ "type": "machine", "id": id }));
    Ok(Json(record.spindle_view()))
}

async fn delete_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "machines:manage")?;
    if s.jobs.locked().active_on(&id).is_some() {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "machine_busy",
            "a job is running on this machine",
        ));
    }
    {
        let mut machines = s.machines.locked();
        let limits = machines
            .get(&id)
            .map(crate::tighten::BungardLimits::from)
            .ok_or_else(|| ApiError::from(MachineError::Unknown))?;
        // written before the machine goes: if it cannot be kept, the machine stays
        s.limit_memory
            .locked()
            .keep_bungard(&id, limits)
            .map_err(|_| ApiError::from(MachineError::Storage))?;
        machines.remove(&id)?;
    }
    note(&s, "machine_delete", &who, &[("machine", &id)]);
    s.publish(json!({ "type": "machine", "id": id }));
    Ok(Json(json!({ "ok": true })))
}

// ---- the jobs -------------------------------------------------------------------------------------------------------------------------

fn plan_error(e: plan::PlanError) -> ApiError {
    ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, e.code, e.detail)
}

fn machine_of(s: &Shared, id: &str) -> Result<MachineRecord, ApiError> {
    s.machines
        .locked()
        .get(id)
        .cloned()
        .ok_or_else(|| MachineError::Unknown.into())
}

fn request_of(body: &Value) -> Result<JobRequest, ApiError> {
    serde_json::from_value(body.clone()).map_err(|e| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            e.to_string(),
        )
    })
}

/// What a client would see for a job, without making it: the work in the machine's order, the time it takes and where each hole ends.
async fn preview(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let machine = machine_of(&s, &id)?;
    let request = request_of(&body)?;
    plan::course_known(&machine, &request).map_err(plan_error)?;
    let planned = tokio::task::spawn_blocking(move || plan::plan(&machine, &request))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
        .map_err(plan_error)?;
    Ok(Json(
        serde_json::to_value(&planned.view).unwrap_or(Value::Null),
    ))
}

async fn create_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let machine = machine_of(&s, &id)?;
    let shown = make_job(&s, &who.name, machine, body, String::new(), None).await?;
    // a job asked with the chaining of the tool changer says in the audit whether the plan used it
    let rack = match shown["rack_applied"].as_bool() {
        Some(true) => "applied",
        Some(false) => "left_out",
        None => "",
    };
    let mut fields = vec![
        ("job", shown["id"].as_str().unwrap_or("")),
        ("machine", id.as_str()),
    ];
    if !rack.is_empty() {
        fields.push(("rack", rack));
    }
    note(&s, "job_create", &who, &fields);
    Ok(Json(shown))
}

/// Plans a job request for a machine and puts it in the book as ready (it never starts by itself); `resumed_from` is the job it goes on from, if any.
async fn make_job(
    s: &Shared,
    by: &str,
    machine: MachineRecord,
    body: Value,
    resumed_from: String,
    resume_at_mm: Option<[f64; 3]>,
) -> Result<Value, ApiError> {
    if s.update_restart_pending() {
        return Err(update_pending());
    }
    let request = request_of(&body)?;
    plan::course_known(&machine, &request).map_err(plan_error)?;
    let name = request.name().map(str::to_string);
    let id = machine.id.clone();
    let planned = tokio::task::spawn_blocking(move || plan::plan(&machine, &request))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
        .map_err(plan_error)?;
    let view = planned.view;
    let job = JobRecord {
        id: new_id(),
        machine: id,
        name: name
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| "job".into()),
        kind: view.kind.clone(),
        state: JobState::Ready,
        created: now(),
        started: None,
        finished: None,
        by: by.to_string(),
        started_by: String::new(),
        stopped_by: String::new(),
        items_total: view.items,
        items_done: 0,
        holes_total: match view.kind.as_str() {
            "drill" => view.holes.len(),
            "route" => view.paths.len(),
            _ => 0,
        },
        holes_done: 0,
        line: 0,
        message: String::new(),
        pause: None,
        request: body,
        resumed_from,
        stop: None,
        resume_at_mm,
        view,
    };
    let shown = job.full();
    s.publish_job(&job);
    s.jobs.locked().add(job);
    Ok(shown)
}

/// The job and its machine, for a job that stopped (cancelled or failed): the only ones that can be gone on from.
fn stopped_job(s: &Shared, id: &str) -> Result<(JobRecord, MachineRecord), ApiError> {
    let job = s
        .jobs
        .locked()
        .get(id)
        .cloned()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_job", ""))?;
    if !matches!(job.state, JobState::Cancelled | JobState::Failed) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_stopped",
            "only a job that was cancelled or failed can be gone on from",
        ));
    }
    let machine = machine_of(s, &job.machine)?;
    Ok((job, machine))
}

fn bad_saved_request(e: serde_json::Error) -> plan::PlanError {
    plan::PlanError {
        code: "bad_request",
        detail: e.to_string(),
    }
}

/// How many holes (drilling), paths (routing) or lines of the text (G-code) a stopped job had done, counted from the start of the work: the `skip` of the job
/// that goes on. A routing job is replanned for it; the count is the paths whose whole plan, with the tail of the job, fits in the items that ran, so a path
/// that was cut short is done again and never left out.
async fn skip_of(
    machine: &MachineRecord,
    job: &JobRecord,
    margin: usize,
) -> Result<usize, ApiError> {
    let before = job.request.get("skip").and_then(Value::as_u64).unwrap_or(0) as usize;
    // the body does not name where to go on from and the server cannot tell
    let cannot = |why: &str| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_request", why);
    // a job on the tool changer that ran may have left any tool in the chuck: the plan of a new job takes the test pin to be there
    if job.view.rack_applied == Some(true) && (job.started.is_some() || job.items_done > 0) {
        return Err(cannot(
            "the job ran on the tool changer and the tool in the chuck is not known: put the test pin and the tools back where a new job expects them, then name where to go on from",
        ));
    }
    match job.kind.as_str() {
        "drill" => Ok(before + job.holes_done),
        // the lines the controller had taken but not yet done are sent again: a margin of moves before the line reached
        "gcode" => {
            let text = job.request.get("gcode").and_then(Value::as_str);
            let line =
                gcode::resume_line(text.unwrap_or(""), job.line, margin, before).map_err(cannot)?;
            // a job that goes on has to know where its machine stands
            if line > 0 && job.started.is_some() {
                match &job.stop {
                    Some(stop) if stop.known => {}
                    Some(stop) => {
                        return Err(cannot(&format!(
                            "the position of the machine is not known after the stop ({}): home it, check the work zero and the tool, then name the line to go on from",
                            stop.why
                        )))
                    }
                    None => {
                        return Err(cannot(
                            "nothing says where the machine stood when the job ended: home it, check the work zero and the tool, then name the line to go on from",
                        ))
                    }
                }
            }
            Ok(line)
        }
        _ => {
            if job.items_done == 0 {
                return Ok(before);
            }
            let (machine, body, items_done) =
                (machine.clone(), job.request.clone(), job.items_done);
            let done = tokio::task::spawn_blocking(move || -> Result<usize, plan::PlanError> {
                let with = |n: Option<usize>| -> Result<Option<usize>, plan::PlanError> {
                    let mut request: JobRequest =
                        serde_json::from_value(body.clone()).map_err(bad_saved_request)?;
                    if let JobRequest::Route(r) = &mut request {
                        r.only_first = n;
                    }
                    match plan::plan(&machine, &request) {
                        Ok(p) => Ok(Some(if n.is_some() {
                            p.items.len()
                        } else {
                            p.view.paths.len()
                        })),
                        Err(e) if e.code == "no_work" => Ok(None),
                        Err(e) => Err(e),
                    }
                };
                let total = with(None)?.unwrap_or(0);
                let (mut low, mut high) = (0usize, total);
                while low < high {
                    let mid = (low + high).div_ceil(2);
                    match with(Some(mid))? {
                        Some(n) if n <= items_done => low = mid,
                        _ => high = mid - 1,
                    }
                }
                Ok(low)
            })
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
            .map_err(plan_error)?;
            Ok(before + done)
        }
    }
}

/// What was asked of a job, as it came (the file, the tool table, the options), so that a client can go on from a stopped job without asking for the file
/// again. It is kept as long as the job is and goes with it.
async fn job_request(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "machines:view")?;
    let job = s
        .jobs
        .locked()
        .get(&id)
        .cloned()
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_job", ""))?;
    let next_skip = if matches!(job.state, JobState::Cancelled | JobState::Failed) {
        match machine_of(&s, &job.machine) {
            Ok(m) => skip_of(&m, &job, s.cfg.resume_margin_lines).await.ok(),
            Err(_) => None,
        }
    } else {
        None
    };
    Ok(Json(json!({
        "id": job.id, "machine": job.machine, "kind": job.kind, "name": job.name, "state": job.state,
        "resumed_from": job.resumed_from, "next_skip": next_skip, "request": job.request,
    })))
}

#[derive(Deserialize, Default)]
struct ResumeFromBody {
    /// Where to go on from, in the unit of the job (holes, paths or lines), instead of what the job had done.
    skip: Option<usize>,
    /// Replaces the tools that are off.
    skip_tools: Option<Vec<u8>>,
    /// A G-code job: start the spindle and the coolant again as they were.
    restore_outputs: Option<bool>,
    name: Option<String>,
}

/// Makes a new job, ready and not started, from the request of a cancelled or failed one with its `skip` brought forward to what it had done (so the holes,
/// paths or lines done are left out, and the sums add up over several stops). The file and the options are not asked again; the new job waits for a person
/// to start it, and a G-code one waits again for the operator before its first move.
async fn resume_from(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let b: ResumeFromBody = optional_object(&body)?;
    let (job, machine) = stopped_job(&s, &id)?;
    let skip = match b.skip {
        Some(n) => n,
        None => skip_of(&machine, &job, s.cfg.resume_margin_lines).await?,
    };
    let cannot = |why: &str| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_request", why);
    // the holes and paths done are counted on the list of the tools that were on: another list would count them on other holes and paths
    if skip > 0 {
        if let Some(asked) = &b.skip_tools {
            let mut before: Vec<u8> = job
                .request
                .get("skip_tools")
                .and_then(Value::as_array)
                .map(|l| {
                    l.iter()
                        .filter_map(Value::as_u64)
                        .filter_map(|n| u8::try_from(n).ok())
                        .collect()
                })
                .unwrap_or_default();
            let mut now = asked.clone();
            before.sort_unstable();
            before.dedup();
            now.sort_unstable();
            now.dedup();
            if before != now {
                return Err(cannot(
                    "the tools that are off cannot change when the job goes on from where it stopped: what was done is counted on the tools of the stopped job; go on with them, or make a new job",
                ));
            }
        }
    }
    // a drilling or routing job that moved goes on by itself only from a known position: nothing tells the server where a Bungard machine stood when it stopped,
    // so a person homes it and names where to go on from (as for a G-code job whose stop left the position unknown)
    if b.skip.is_none()
        && skip > 0
        && job.kind != "gcode"
        && job.started.is_some()
        && !job.stop.as_ref().is_some_and(|stop| stop.known)
    {
        return Err(cannot(
            "nothing says where the machine stood when the job ended: home it, check the work zero and the tool, then name where to go on from (skip; the next one is in GET /jobs/{id}/request)",
        ));
    }
    // a person who names the line answers for where the machine is; otherwise it has to be where the stopped job left it
    let resume_at_mm = match b.skip {
        Some(_) => None,
        None => job
            .stop
            .as_ref()
            .and_then(|stop| stop.machine_mm)
            .or(job.resume_at_mm),
    };
    let mut request = job.request.clone();
    let object = request.as_object_mut().ok_or_else(|| {
        ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_request",
            "the saved request is not an object",
        )
    })?;
    object.insert("skip".into(), json!(skip));
    if let Some(t) = b.skip_tools {
        object.insert("skip_tools".into(), json!(t));
    }
    if let Some(r) = b.restore_outputs {
        object.insert("restore_outputs".into(), json!(r));
    }
    if let Some(n) = b.name {
        object.insert("name".into(), json!(n));
    }
    let shown = make_job(
        &s,
        &who.name,
        machine,
        request,
        job.id.clone(),
        resume_at_mm,
    )
    .await?;
    note(
        &s,
        "job_create",
        &who,
        &[
            ("job", shown["id"].as_str().unwrap_or("")),
            ("resumed_from", &job.id),
        ],
    );
    Ok(Json(shown))
}

#[derive(Deserialize)]
struct JobFilter {
    machine: Option<String>,
    state: Option<String>,
}

async fn list_jobs(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(f): Query<JobFilter>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let jobs = s.jobs.locked();
    let list: Vec<Value> = jobs
        .list()
        .iter()
        .rev()
        .filter(|j| f.machine.as_deref().is_none_or(|m| j.machine == m))
        .filter(|j| {
            f.state.as_deref().is_none_or(|st| {
                serde_json::to_value(j.state)
                    .ok()
                    .and_then(|v| v.as_str().map(|x| x == st))
                    .unwrap_or(false)
            })
        })
        .map(JobRecord::summary)
        .collect();
    Ok(Json(Value::Array(list)))
}

async fn get_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let jobs = s.jobs.locked();
    jobs.get(&id)
        .map(|j| Json(j.full()))
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_job", ""))
}

async fn start_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:start")?;
    refuse_phone_run(&s, &who, &token, "jobs:start")?;
    let state = s.clone();
    let by = who.name.clone();
    let result = tokio::task::spawn_blocking(move || state.start_job(&id, &by).map(|_| id))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match result {
        Ok(id) => {
            note(&s, "job_start", &who, &[("job", &id)]);
            let jobs = s.jobs.locked();
            Ok(Json(
                jobs.get(&id).map(JobRecord::summary).unwrap_or(Value::Null),
            ))
        }
        Err(StartError::UnknownJob) => Err(ApiError::new(StatusCode::NOT_FOUND, "unknown_job", "")),
        Err(StartError::UnknownMachine) => Err(MachineError::Unknown.into()),
        Err(StartError::NotReady) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_ready",
            "the job already ran or is running",
        )),
        Err(StartError::MachineBusy) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "machine_busy",
            "another job is running on this machine",
        )),
        Err(StartError::UpdatePending) => Err(update_pending()),
        Err(StartError::Plan(code, detail)) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            code,
            detail,
        )),
    }
}

/// What `confirm` and `resume` may carry. The body is optional.
#[derive(Deserialize, Default)]
struct AnswerBody {
    /// The `pause.question` of the job the person was looking at.
    question: Option<String>,
}

fn question_error(e: AnswerError) -> ApiError {
    match e {
        AnswerError::QuestionRequired => ApiError::new(
            StatusCode::CONFLICT,
            "question_required",
            "name the question you answer: send `question` with the `pause.question` of the job",
        ),
        AnswerError::QuestionChanged => ApiError::new(
            StatusCode::CONFLICT,
            "question_changed",
            "the job no longer asks that question: read the job again and answer what it asks now",
        ),
        AnswerError::Pause(e) => pause_error(e),
    }
}

/// Hands an answer to the job on a thread that may wait: the answer lasts until the run has left the question.
async fn answer(
    s: &Shared,
    id: &str,
    body: &[u8],
    give: fn(&AppState, &str, Option<&str>) -> Result<(), AnswerError>,
) -> Result<Result<(), AnswerError>, ApiError> {
    let b: AnswerBody = optional_object(body)?;
    let (state, job) = (s.clone(), id.to_string());
    tokio::task::spawn_blocking(move || give(&state, &job, b.question.as_deref()))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))
}

async fn confirm_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:confirm")?;
    refuse_phone_run(&s, &who, &token, "jobs:confirm")?;
    match answer(&s, &id, &body, AppState::confirm_job).await? {
        Ok(()) => {
            note(&s, "job_confirm", &who, &[("job", &id)]);
            Ok(Json(json!({ "ok": true })))
        }
        Err(AnswerError::Pause(_)) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_running",
            "the job is not running",
        )),
        Err(e) => Err(question_error(e)),
    }
}

/// The refusal of a phone that would set a machine going.
pub(crate) fn phone_run_refused() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "phone_start_refused",
        "a phone prepares the job: a person starts it at Studio or at a panel (a login made at a registered station)",
    )
}

/// A login of a phone prepares a job but never sets a machine going: it does not start it, answer its question or resume it. Stop, pause and cancel stay open to it.
/// What a phone is, the server tells by itself (see `phone_files::Client`): with `auth_start_needs_station` on, a login not made at a registered station is one,
/// whatever application it names, and a program token sets a machine going only when its own list of scopes names `scope`.
pub(crate) fn refuse_phone_run(
    s: &Shared,
    who: &Identity,
    token: &str,
    scope: &str,
) -> Result<(), ApiError> {
    if crate::api_work::from_a_phone(s, who, token) {
        return Err(phone_run_refused());
    }
    if s.cfg.auth_start_needs_station {
        need_explicit_scope(who, scope)?;
    }
    Ok(())
}

/// How long the stop button waits for the machine to confirm before it answers `asked`. The order has left before the wait begins; the clients give this request a
/// few seconds and send it again when they run out.
const STOP_BUTTON_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// The stop of a machine, whether or not the caller knows which job runs on it: the button of the clients. It does not wait for the line that is being sent. Any valid
/// login or token may stop a machine (a stop only makes it safer); it is written to the audit like any other. The answer is the one every stop has
/// ([`crate::stop_all::Halt::answer`]).
async fn stop_machine(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    let halt = if let Err(unknown) = machine_of(&s, &id) {
        // a machine of another family (`/work/machines`): its plugin stops it, as `POST /stop-all` does for this one only
        let (state, wanted, caller) = (s.clone(), id.clone(), who.clone());
        tokio::task::spawn_blocking(move || {
            state
                .work_find(&wanted)
                .map(|plugin| plugin.halt(&state, &wanted, &caller))
        })
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?
        .ok_or(unknown)?
    } else {
        // the order leaves here, before anything that could make it wait
        let order = crate::plugins::MachineStop::order(&s, &id, &who.name);
        let end = std::time::Instant::now() + STOP_BUTTON_WAIT;
        loop {
            if let Some(halt) = order.read(&s, std::time::Instant::now() >= end) {
                break halt;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
    };
    note(
        &s,
        "machine_stop",
        &who,
        &[
            ("machine", &id),
            ("job", halt.job.as_deref().unwrap_or("")),
            ("outcome", halt.outcome),
        ],
    );
    s.publish(json!({ "type": "machine", "id": id }));
    Ok(Json(halt.answer(json!({}))))
}

/// The stop of every machine at once, by software (`src/stop_all.rs`). Any valid login or token may ask it, as for the stop of one machine.
async fn stop_all_machines(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    let (state, caller) = (s.clone(), who.clone());
    let report =
        tokio::task::spawn_blocking(move || crate::stop_all::stop_everything(&state, &caller))
            .await
            .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    let counts = report["counts"].to_string();
    // which machines were asked and which were left latched, so that the record tells them apart
    let machines: Vec<String> = report["machines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|m| {
            let latched = if m["latched"] == true { ":latched" } else { "" };
            let word = |key: &str| m[key].as_str().unwrap_or("").to_string();
            format!("{}={}{latched}", word("id"), word("outcome"))
        })
        .collect();
    note(
        &s,
        "stop_all",
        &who,
        &[("counts", &counts), ("machines", &machines.join(" "))],
    );
    for m in report["machines"].as_array().into_iter().flatten() {
        s.publish(json!({ "type": "machine", "id": m["id"] }));
    }
    Ok(Json(report))
}

async fn cancel_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:cancel")?;
    if s.cancel_job(&id, &who.name) {
        note(&s, "job_cancel", &who, &[("job", &id)]);
        Ok(Json(json!({ "ok": true })))
    } else {
        Err(ApiError::new(
            StatusCode::CONFLICT,
            "not_cancellable",
            "the job is not ready or running",
        ))
    }
}

fn pause_error(e: PauseError) -> ApiError {
    match e {
        PauseError::UnknownJob => ApiError::new(StatusCode::NOT_FOUND, "unknown_job", ""),
        PauseError::NotPausable => ApiError::new(
            StatusCode::CONFLICT,
            "not_pausable",
            "this job cannot be held; stop it with cancel",
        ),
        PauseError::NotInState => ApiError::new(
            StatusCode::CONFLICT,
            "not_in_state",
            "a job is held while it runs and resumed while it is held",
        ),
    }
}

/// Holds a running job: the controller of a G-code job is told to hold its movement and no line goes out until `resume`; a drilling or
/// routing job holds at the end of the hole or path it is on.
async fn pause_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:start")?;
    s.pause_job(&id).map_err(pause_error)?;
    note(&s, "job_pause", &who, &[("job", &id)]);
    Ok(Json(json!({ "ok": true })))
}

/// Lets a held job go on (also the wait of a G-code job that goes on after a stop, before its first move).
async fn resume_job(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:start")?;
    refuse_phone_run(&s, &who, &token, "jobs:start")?;
    answer(&s, &id, &body, AppState::answer_resume)
        .await?
        .map_err(question_error)?;
    note(&s, "job_resume", &who, &[("job", &id)]);
    Ok(Json(json!({ "ok": true })))
}

async fn delete_job(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:cancel")?;
    {
        let mut jobs = s.jobs.locked();
        match jobs.get(&id) {
            None => return Err(ApiError::new(StatusCode::NOT_FOUND, "unknown_job", "")),
            Some(j) if j.state.active() => {
                return Err(ApiError::new(
                    StatusCode::CONFLICT,
                    "job_active",
                    "stop it first",
                ))
            }
            Some(_) => {}
        }
        // checked and removed under the same guard: a start cannot slip in between
        jobs.remove(&id);
    }
    note(&s, "job_delete", &who, &[("job", &id)]);
    s.publish(json!({ "type": "job_removed", "id": id }));
    Ok(Json(json!({ "ok": true })))
}

// ---- what happens, as it happens ------------------------------------------------------------------------------------------------------

// ---- the node of the drill head, through the server

/// Where the node of this machine's drill head is and its token, from the machine's configuration.
fn head_of(s: &Shared, id: &str) -> Result<(head::Place, String), ApiError> {
    let machine = machine_of(s, id)?;
    let c = machine.connection_config()?;
    if c.head_address.trim().is_empty() {
        return Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_head",
            "this machine has no node of the drill head: set head_address in its configuration",
        ));
    }
    let place = head::Place {
        address: c.head_address,
        certificate: machine.head_certificate()?,
    };
    Ok((place, c.head_token))
}

fn head_error(e: HeadError) -> ApiError {
    match e {
        HeadError::NoAddress => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_address",
            "head_address is not a host and a port",
        ),
        HeadError::Unreachable => ApiError::new(
            StatusCode::BAD_GATEWAY,
            "head_unreachable",
            "the node of the drill head does not answer",
        ),
        HeadError::Unconfirmed(shown) => ApiError::new(
            StatusCode::CONFLICT,
            "node_certificate_unconfirmed",
            format!("nothing was sent: set head_certificate in the configuration of the machine to the fingerprint of the panel of the node; the node at head_address shows {shown}"),
        )
        .showing(shown),
        HeadError::CertificateChanged(shown) => ApiError::new(
            StatusCode::CONFLICT,
            "node_certificate_changed",
            format!("the node of the drill head shows another certificate ({shown}) than head_certificate: nothing was sent"),
        )
        .showing(shown),
        HeadError::HttpsOnly => ApiError::new(
            StatusCode::BAD_GATEWAY,
            "head_refused",
            "the node of the drill head answers only over HTTPS: write head_address as https://host and set head_certificate",
        ),
    }
}

/// What the node says as it says it: its status code and its content type are kept, so the picture of a client and the one of the node are the same.
fn pass_on(status: u16, content_type: String, body: Vec<u8>) -> Response {
    let mut r = Response::new(axum::body::Body::from(body));
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
    if let Ok(v) = header::HeaderValue::from_str(&content_type) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    r
}

/// The status of the node: the camera, the laser, the speed and the temperature of the spindle and the protect output, as it answers them.
async fn head_status(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let (place, token) = head_of(&s, &id)?;
    let (status, ct, body) = head::fetch(&place, &token, "GET", "/api/status")
        .await
        .map_err(head_error)?;
    if status != 200 {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "head_refused",
            format!("the node answered {status}"),
        ));
    }
    Ok(pass_on(200, ct, body))
}

#[derive(Deserialize)]
struct MeasureQuery {
    samples: Option<u32>,
}

/// One measure of the table under the head (the laser): the node's own answer, with its status code, so that a refused measure says why.
async fn head_measure(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(q): Query<MeasureQuery>,
) -> Result<Response, ApiError> {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let (place, token) = head_of(&s, &id)?;
    let path = match q.samples {
        Some(n) if (1..=31).contains(&n) => format!("/api/measure?samples={n}"),
        Some(_) => {
            return Err(ApiError::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "bad_samples",
                "samples is from 1 to 31",
            ))
        }
        None => "/api/measure".to_string(),
    };
    let (status, ct, body) = head::fetch(&place, &token, "POST", &path)
        .await
        .map_err(head_error)?;
    Ok(pass_on(status, ct, body))
}

/// The ring of LEDs around the camera of the node.
async fn head_light(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let (place, token) = head_of(&s, &id)?;
    let (status, ct, body) = head::fetch(&place, &token, "GET", "/api/light")
        .await
        .map_err(head_error)?;
    Ok(pass_on(status, ct, body))
}

/// Asks the ring for something: the words are the node's (`on`, `level`, `tone`, `color`, `sectors`, `cue`, `cue_ms`) and go through as they come.
async fn head_light_set(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    parts: Parts,
) -> Result<Response, ApiError> {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let query = parts.uri.query().unwrap_or("");
    if !inspect::light_query_ok(query) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_light",
            "the request for the light has signs that the node does not use",
        ));
    }
    let (place, token) = head_of(&s, &id)?;
    let path = if query.is_empty() {
        "/api/light".to_string()
    } else {
        format!("/api/light?{query}")
    };
    let (status, ct, body) = head::fetch(&place, &token, "POST", &path)
        .await
        .map_err(head_error)?;
    Ok(pass_on(status, ct, body))
}

/// One picture of the camera as JPEG.
async fn head_snapshot(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    let (place, token) = head_of(&s, &id)?;
    let (status, ct, body) =
        head::fetch_limit(&place, &token, "GET", "/api/snapshot", 6 * 1024 * 1024)
            .await
            .map_err(head_error)?;
    Ok(pass_on(status, ct, body))
}

/// The saved profile of a machine; one that cannot be read is said, and the standard one is not used in its place.
fn profile_of(s: &Shared, id: &str) -> Result<eh3d_inspect::Profile, ApiError> {
    inspect::try_load_profile(&s.cfg.data_dir, id).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store",
            format!("the profile cannot be read: {e}"),
        )
    })
}

/// The profile of the analyser of this machine: the tolerances and which checks are on.
async fn inspect_profile(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    machine_of(&s, &id)?;
    let p = profile_of(&s, &id)?;
    Ok(Json(p.to_json()))
}

/// Changes the profile: `{"preset": "fine_pitch"}` starts from one of the presets, and any member of the profile changes what it names. What cannot be used is listed in
/// `rejected` and changes nothing.
async fn inspect_profile_put(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(body): ApiJson<Value>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    machine_of(&s, &id)?;
    // a preset replaces a profile that cannot be read; anything else would save the standard one over it
    let preset = body
        .get("preset")
        .and_then(Value::as_str)
        .is_some_and(|name| eh3d_inspect::Profile::preset(name).is_some());
    let mut base = match profile_of(&s, &id) {
        Err(_) if preset => eh3d_inspect::Profile::default(),
        read => read?,
    };
    let mut body = body;
    let mut rejected: Vec<String> = Vec::new();
    if let Some(name) = body.get("preset").and_then(Value::as_str) {
        match eh3d_inspect::Profile::preset(name) {
            Some(mut preset) => {
                // a preset keeps the scale of the picture: it is a property of the camera, not of the strictness
                preset.px_per_mm = base.px_per_mm;
                base = preset;
            }
            None => rejected.push("preset".to_string()),
        }
    }
    if let Some(obj) = body.as_object_mut() {
        obj.remove("preset");
    }
    let (p, bad) = eh3d_inspect::Profile::from_json_over(&base, &body.to_string())
        .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_profile", e))?;
    rejected.extend(bad);
    inspect::save_profile(&s.cfg.data_dir, &id, &p).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store",
            format!("the profile could not be kept: {e}"),
        )
    })?;
    let mut shown = p.to_json();
    shown["rejected"] = json!(rejected);
    Ok(Json(shown))
}

#[derive(Deserialize, Default)]
struct InspectBody {
    /// The holes of the job that the camera should see, from the centre of the picture.
    #[serde(default)]
    holes: Vec<InspectHole>,
    /// Turn the ring on at this level (white) before the picture. Absent: the light stays as it is.
    light: Option<u32>,
    #[serde(default = "yes")]
    auto_light: bool,
    /// Make the ring say how it went.
    #[serde(default = "yes")]
    cue: bool,
    /// Put the ring back as it was when done.
    #[serde(default)]
    restore_light: bool,
    /// Members of the profile for this check only.
    profile: Option<Value>,
}

fn yes() -> bool {
    true
}

#[derive(Deserialize)]
struct InspectHole {
    x_mm: f64,
    y_mm: f64,
    dia_mm: f64,
}

/// The check of the work: light, picture, analysis, the cue on the ring. The answer is the report, which is also kept as the last one of the machine.
async fn inspect_run(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    let (place, token) = head_of(&s, &id)?;
    let b: InspectBody = optional_object(&body)?;
    let mut profile = profile_of(&s, &id)?;
    if let Some(over) = &b.profile {
        let (p, _) = eh3d_inspect::Profile::from_json_over(&profile, &over.to_string())
            .map_err(|e| ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_profile", e))?;
        profile = p;
    }
    if b.holes.len() > 500 {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "too_many_holes",
            "a picture is checked against at most 500 holes",
        ));
    }
    let params = inspect::Params {
        holes: b
            .holes
            .iter()
            .map(|h| eh3d_inspect::ExpectedHole {
                x_mm: h.x_mm,
                y_mm: h.y_mm,
                dia_mm: h.dia_mm,
            })
            .collect(),
        light_level: b.light.map(|l| l.min(100)),
        auto_light: b.auto_light,
        cue: b.cue,
        restore_light: b.restore_light,
    };
    let used_px_per_mm = profile.px_per_mm;
    let report = inspect::run(&place, &token, profile, params)
        .await
        .map_err(|e| match e {
            InspectError::Head(e) => head_error(e),
            InspectError::Refused(status, what) => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "head_refused",
                format!("the node answered {status} to the {what}"),
            ),
            InspectError::Picture(why) => ApiError::new(
                StatusCode::BAD_GATEWAY,
                "bad_picture",
                format!("the picture of the node could not be read: {why}"),
            ),
        })?;
    let mut shown = report.to_json();
    shown["at"] = json!(now());
    // the scale the holes were measured with: a calibration works from it, not from whatever is saved by then
    shown["px_per_mm"] = json!(used_px_per_mm);
    s.inspections.locked().insert(id.clone(), shown.clone());
    s.publish(json!({ "type": "inspection", "id": id, "verdict": shown["verdict"] }));
    Ok(Json(shown))
}

/// Sets the scale of the picture from the last check: the first hole that was found tells how many pixels it covered, and the job says how wide it is. The profile keeps the
/// new scale. `409 no_hole` when the last check found no hole to measure.
async fn inspect_calibrate(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Operator)?;
    need_scope(&who, "jobs:prepare")?;
    machine_of(&s, &id)?;
    let last = s.inspections.locked().get(&id).cloned().ok_or_else(|| {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_inspection",
            "check a hole first: the scale comes from its width",
        )
    })?;
    let mut profile = profile_of(&s, &id)?;
    let hole = last["holes"].as_array().and_then(|holes| {
        holes.iter().find(|h| {
            h["found"] == json!(true) && h["expected_dia_mm"].as_f64().unwrap_or(0.0) > 0.0
        })
    });
    let scale = hole.and_then(|h| {
        // the width was worked out with the scale of that moment: in pixels it did not depend on it
        let used = last["px_per_mm"].as_f64().unwrap_or(profile.px_per_mm);
        let d_px = h["dia_mm"].as_f64()? * used;
        eh3d_inspect::Profile::calibrate_from_hole(d_px, h["expected_dia_mm"].as_f64()?)
    });
    let Some(scale) = scale else {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "no_hole",
            "the last check found no hole to measure the scale with",
        ));
    };
    profile.px_per_mm = (scale * 10.0).round() / 10.0;
    inspect::save_profile(&s.cfg.data_dir, &id, &profile).map_err(|e| {
        ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "store",
            format!("the profile could not be kept: {e}"),
        )
    })?;
    // what was checked with the old scale is no longer the last check
    s.inspections.locked().remove(&id);
    Ok(Json(profile.to_json()))
}

/// The last check of this machine.
async fn inspect_last(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    need(&who, Role::Viewer)?;
    need_scope(&who, "machines:view")?;
    machine_of(&s, &id)?;
    match s.inspections.locked().get(&id) {
        Some(v) => Ok(Json(v.clone())),
        None => Err(ApiError::new(
            StatusCode::NOT_FOUND,
            "no_inspection",
            "this machine has not been checked since the server started",
        )),
    }
}

/// The camera of the node as the node sends it (MJPEG), handed on while it comes. The token may be in the address because a browser cannot set a header on a picture.
async fn head_stream(
    State(s): State<Shared>,
    parts: Parts,
    Path(id): Path<String>,
    Query(q): Query<TokenQuery>,
) -> Result<Response, ApiError> {
    let (who, token) = identify_open(&s, &parts, &q)?;
    need_scope(&who, "machines:view")?;
    let (place, head_token) = head_of(&s, &id)?;
    let answer = head::open(&place, &head_token, "GET", "/stream")
        .await
        .map_err(head_error)?;
    if answer.status != 200 {
        return Err(ApiError::new(
            StatusCode::BAD_GATEWAY,
            "head_refused",
            format!("the node answered {}", answer.status),
        ));
    }
    use tokio::io::AsyncReadExt;
    let reader = std::io::Cursor::new(answer.rest).chain(answer.stream);
    let pictures = tokio_util::io::ReaderStream::new(reader);
    // a session that ends (logout, expiry, a user taken off) ends the picture too, as it ends the events
    let still = move || {
        s.auth
            .locked()
            .identify(&token, now())
            .is_some_and(|who| who.role >= Role::Viewer && who.allows("machines:view"))
    };
    let every = std::time::Duration::from_secs(RECHECK_SECS);
    let body = axum::body::Body::from_stream(while_allowed(pictures, every, still));
    let mut r = Response::new(body);
    if let Ok(v) = header::HeaderValue::from_str(&answer.content_type) {
        r.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    Ok(r)
}

/// Hands on what `inner` gives while `still` says yes, asked every `every`, also when nothing comes.
fn while_allowed<S>(
    inner: S,
    every: std::time::Duration,
    still: impl Fn() -> bool + Send + 'static,
) -> impl futures_util::Stream<Item = S::Item> + Send + 'static
where
    S: futures_util::Stream + Send + 'static,
{
    use futures_util::StreamExt;
    let state = (Box::pin(inner), tokio::time::interval(every), still);
    futures_util::stream::unfold(state, |(mut inner, mut tick, still)| async move {
        loop {
            tokio::select! {
                // the check first: pictures that never stop coming must not put it off
                biased;
                _ = tick.tick() => {
                    if !still() {
                        return None;
                    }
                }
                item = inner.next() => return item.map(|item| (item, (inner, tick, still))),
            }
        }
    })
}

#[derive(Deserialize)]
pub(crate) struct TokenQuery {
    pub(crate) token: Option<String>,
    pub(crate) ticket: Option<String>,
}

/// A ticket for the camera or the websocket: good for one use within half a minute, so that the address does not carry the token of the session.
async fn make_ticket(State(s): State<Shared>, Authed(_who, token): Authed) -> ApiResult {
    let ticket = s.tickets.locked().issue(&token, now()).ok_or_else(|| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "throttled",
            "too many tickets are waiting",
        )
    })?;
    Ok(Json(
        json!({ "ticket": ticket, "expires_s": crate::tickets::TICKET_SECONDS }),
    ))
}

/// Who asks, for the endpoints whose caller cannot always send a header: `Authorization`, else a ticket in the address, else (only if the settings allow it)
/// the token in the address. Returns the identity and the token of the session.
pub(crate) fn identify_open(
    s: &Shared,
    parts: &Parts,
    q: &TokenQuery,
) -> Result<(Identity, String), ApiError> {
    let unauthorized = |why: &str| ApiError::new(StatusCode::UNAUTHORIZED, "unauthorized", why);
    let token = if let Some(t) = credential(&s.cfg, parts) {
        t
    } else if let Some(ticket) = &q.ticket {
        s.tickets
            .locked()
            .redeem(ticket, now())
            .ok_or_else(|| unauthorized("the ticket is unknown, used or expired"))?
    } else if let (true, Some(t)) = (s.policy.get().url_token, q.token.clone()) {
        t
    } else {
        return Err(unauthorized(
            "send the token in Authorization, or a ticket (POST /api/v1/tickets) in the address",
        ));
    };
    let who = s
        .auth
        .locked()
        .identify(&token, now())
        .ok_or_else(|| unauthorized(""))?;
    need(&who, Role::Viewer)?;
    Ok((who, token))
}

/// A websocket that sends every change as a JSON text: `{"type":"job","job":{...}}` for a job, `{"type":"job_removed","id":...}` and
/// `{"type":"machine","id":...}`. The token goes in the address (`?token=`), because a browser cannot set headers on a websocket.
/// A client that has fallen behind (it did not read as fast as the events came) is told with `{"type":"resync","missed":N}`: it asks for the fleet and the jobs again.
async fn events(
    State(s): State<Shared>,
    parts: Parts,
    Query(q): Query<TokenQuery>,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    let (who, token) = identify_open(&s, &parts, &q)?;
    // a program that opens without closing does not take the server's memory and connections without end
    let place = s.feed.join_socket().ok_or_else(|| {
        ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "too_many_clients",
            "as many clients listen as events_clients_max allows",
        )
    })?;
    // the channel only tells: what a client sends is thrown away, so it is not let to be big
    Ok(ws
        .max_message_size(1024)
        .max_frame_size(1024)
        .on_upgrade(move |socket| async move {
            let _place = place;
            relay(socket, s, token, who).await;
        }))
}

/// How often the websocket asks again whether its session is still good.
const RECHECK_SECS: u64 = 30;

/// What the websocket sends to a client that missed `missed` events.
pub fn resync_message(missed: u64) -> String {
    json!({ "type": "resync", "missed": missed }).to_string()
}

/// Whether the scopes of a token let it read an event that has an owner: those of the projects ask for `projects:read`.
fn may_read(who: &Identity, event: &str) -> bool {
    who.allows("projects:read")
        || serde_json::from_str::<Value>(event).ok().is_some_and(|v| {
            !matches!(
                v["type"].as_str(),
                Some("project" | "project_removed" | "revision") | None
            )
        })
}

async fn relay(mut socket: WebSocket, s: Shared, token: String, mut who: Identity) {
    let mut rx = s.events.subscribe();
    let mut scoped = s.scoped.subscribe();
    // a session that ends (logout, expiry, a user taken off) ends the flow too
    let mut recheck = tokio::time::interval(std::time::Duration::from_secs(RECHECK_SECS));
    recheck.tick().await;
    // a ping now and then, and a connection that says nothing at all (not even the pong) for too long is closed: a phone that left the Wi-Fi does not hold a place for ever
    let idle = std::time::Duration::from_secs(s.cfg.events_idle_s);
    let mut ping = tokio::time::interval(std::time::Duration::from_secs(s.cfg.events_ping_s));
    ping.tick().await;
    let mut heard = std::time::Instant::now();
    // a token with a list of scopes hears only what the same scopes let it read
    let hello = {
        let jobs = s.jobs.locked();
        let shown: Vec<_> = if who.allows("machines:view") {
            jobs.list().iter().map(JobRecord::summary).collect()
        } else {
            Vec::new()
        };
        json!({ "type": "hello", "jobs": shown }).to_string()
    };
    if socket.send(Message::Text(hello)).await.is_err() {
        return;
    }
    loop {
        tokio::select! {
            _ = recheck.tick() => {
                match s.auth.locked().identify(&token, now()) {
                    Some(now_who) if now_who.role >= Role::Viewer => who = now_who,
                    _ => return,
                }
            },
            _ = ping.tick() => {
                if heard.elapsed() >= idle {
                    return;
                }
                if socket.send(Message::Ping(Vec::new())).await.is_err() {
                    return;
                }
            },
            event = rx.recv() => match event {
                // everything on this channel is about a machine, its jobs or its nodes
                Ok(text) => { if who.allows("machines:view") && socket.send(Message::Text(text)).await.is_err() { return; } }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                    if socket.send(Message::Text(resync_message(missed))).await.is_err() { return; }
                }
                Err(_) => return,
            },
            event = scoped.recv() => match event {
                // only the events of the things this client may see are sent; the rest are not even counted as missed
                Ok(event) => {
                    if event.audience.includes(&who) && may_read(&who, &event.text) && socket.send(Message::Text(event.text)).await.is_err() { return; }
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(missed)) => {
                    if socket.send(Message::Text(resync_message(missed))).await.is_err() { return; }
                }
                Err(_) => return,
            },
            incoming = socket.recv() => match incoming {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => return,
                _ => heard = std::time::Instant::now(),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(text: &str) -> std::net::IpAddr {
        text.parse().unwrap()
    }

    #[tokio::test]
    async fn a_picture_stream_ends_when_its_login_does() {
        use futures_util::StreamExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;
        let good = Arc::new(AtomicBool::new(true));
        let seen = good.clone();
        let every = std::time::Duration::from_millis(10);
        let pictures = futures_util::stream::repeat(1u8);
        let mut stream = Box::pin(while_allowed(pictures, every, move || {
            seen.load(Ordering::SeqCst)
        }));
        assert_eq!(stream.next().await, Some(1));
        good.store(false, Ordering::SeqCst);
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(stream.next().await, None);
        // and when nothing comes at all
        let quiet = futures_util::stream::pending::<u8>();
        let mut stream = Box::pin(while_allowed(quiet, every, || false));
        assert_eq!(stream.next().await, None);
    }

    #[test]
    fn passwords_of_branches_come_from_this_computer_or_through_https() {
        let ip = |t: &str| Some(t.parse::<std::net::IpAddr>().unwrap());
        let with = |pairs: &[(&'static str, &str)]| {
            let mut h = axum::http::HeaderMap::new();
            for (k, v) in pairs {
                h.append(*k, v.parse().unwrap());
            }
            h
        };
        let none = with(&[]);
        for local in ["127.0.0.1", "::1", "::ffff:127.0.0.1"] {
            assert!(safe_for_passwords(ip(local), &none), "{local}");
        }
        assert!(!safe_for_passwords(None, &none));
        assert!(!safe_for_passwords(ip("192.168.1.5"), &none));
        let https = with(&[
            ("x-forwarded-for", "192.168.1.5"),
            ("x-forwarded-proto", "https"),
        ]);
        assert!(safe_for_passwords(ip("127.0.0.1"), &https));
        // only a proxy of this computer is believed
        assert!(!safe_for_passwords(ip("192.168.1.5"), &https));
        for bad in [
            with(&[("x-forwarded-proto", "http")]),
            with(&[("x-forwarded-for", "192.168.1.5")]),
            with(&[
                ("x-forwarded-proto", "https"),
                ("x-forwarded-proto", "http"),
            ]),
            with(&[("x-forwarded-proto", "https, http")]),
        ] {
            assert!(!safe_for_passwords(ip("127.0.0.1"), &bad), "{bad:?}");
        }
    }

    #[test]
    fn the_forwarded_header_counts_only_from_the_local_proxy_and_only_when_asked() {
        let h = Some("6.6.6.6, 203.0.113.9");
        // off: the socket, always
        assert_eq!(
            forwarded_ip(false, Some(ip("127.0.0.1")), h),
            Some(ip("127.0.0.1"))
        );
        // on, from the proxy: the address it added at the end, not what the client wrote before
        assert_eq!(
            forwarded_ip(true, Some(ip("127.0.0.1")), h),
            Some(ip("203.0.113.9"))
        );
        assert_eq!(
            forwarded_ip(true, Some(ip("::ffff:127.0.0.1")), h),
            Some(ip("203.0.113.9"))
        );
        assert_eq!(
            forwarded_ip(true, Some(ip("127.0.0.1")), Some("203.0.113.9:5555")),
            Some(ip("203.0.113.9"))
        );
        // on, from anybody else (even another address of this computer): the socket, whatever the header says
        assert_eq!(
            forwarded_ip(true, Some(ip("10.0.0.7")), h),
            Some(ip("10.0.0.7"))
        );
        assert_eq!(
            forwarded_ip(true, Some(ip("127.0.0.2")), h),
            Some(ip("127.0.0.2"))
        );
        // no header, or one that does not read: the socket
        assert_eq!(
            forwarded_ip(true, Some(ip("127.0.0.1")), None),
            Some(ip("127.0.0.1"))
        );
        assert_eq!(
            forwarded_ip(true, Some(ip("127.0.0.1")), Some("unknown")),
            Some(ip("127.0.0.1"))
        );
        assert_eq!(forwarded_ip(true, None, h), None);
    }
}
