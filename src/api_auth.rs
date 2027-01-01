// =============================================================================
// EH3D-SERVER - src/api_auth.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The single login of every application of EH3D, under `/api/v1/auth`: a login that says which application it is for (`app`), with an expiry that can be renewed up to a
//! limit, a list of the open logins of a person that they can close one by one, the policy of the passwords and of the lockout from `server.cfg`, and the audit of the
//! logins, the logouts and the refusals. The first version of the login (`POST /login`, `POST /logout`, `GET /session`) is not touched: it makes the same kind of login
//! with no application. The rules are in `src/auth.rs` and `docs/AUTH.md`.

use axum::extract::{ConnectInfo, Path, Query, RawQuery, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{AuthError, Role, SessionInfo, Station};
use crate::jobs::now;
use crate::sync::Locked;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/auth/login", post(login))
        .route("/api/v1/auth/logout", post(logout))
        .route("/api/v1/auth/logout-all", post(logout_all))
        .route("/api/v1/auth/refresh", post(refresh))
        .route("/api/v1/auth/session", get(session))
        .route("/api/v1/auth/sessions", get(list_sessions))
        .route("/api/v1/auth/sessions/:id", delete(close_session))
        .route("/api/v1/auth/policy", get(policy).put(change_policy))
        .route("/api/v1/settings/contract", get(settings_contract))
        .route(
            "/api/v1/settings/values",
            get(settings_values).put(write_setting),
        )
        .route("/api/v1/auth/keys", get(keys))
        .route("/api/v1/audit", get(audit_lines))
        .route("/api/v1/auth/apps", get(apps))
        .route(
            "/api/v1/auth/motion-unlock",
            get(motion_status).post(motion_unlock).delete(motion_lock),
        )
        .route(
            "/api/v1/auth/stations",
            get(list_stations).post(add_station),
        )
        .route(
            "/api/v1/auth/stations/:id",
            put(change_station).delete(delete_station),
        )
}

fn internal() -> ApiError {
    ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", "")
}

fn person_only() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "a token of a program has no login",
    )
}

#[derive(Deserialize)]
struct AppLogin {
    name: String,
    password: String,
    app: String,
    /// The key of a registered station: the login is then made at that station, with the application it was registered as.
    #[serde(default)]
    station_key: Option<String>,
    /// The code of the authenticator app or a recovery code, for a user with the second step on (not asked at a station with `login_without_code`).
    #[serde(default)]
    code: Option<String>,
}

async fn login(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    ApiJson(b): ApiJson<AppLogin>,
) -> Result<(HeaderMap, Json<Value>), ApiError> {
    // the address of the socket: a header could be written by the one who is guessing (see `client_ip`)
    let ip = crate::api::client_ip(&s, peer, &headers);
    let shown_ip = ip.map(|a| a.to_string()).unwrap_or_default();
    if !crate::apps::allowed(&s.cfg, &b.app) {
        s.audit.event(
            "login_denied",
            &[
                ("who", &b.name),
                ("app", &b.app),
                ("ip", &shown_ip),
                ("code", "bad_app"),
            ],
        );
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_app",
            "",
        ));
    }
    let (name, declared) = (b.name.clone(), b.app.clone());
    let at_station = b.station_key.is_some();
    let max = s.cfg.auth_max_sessions;
    let state = s.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::auth::check_apart(&state.auth, &b.name, &b.password, ip);
        let mut auth = state.auth.locked();
        match &b.station_key {
            // the application is the station's, whatever the client named
            Some(key) => auth.login_at_station(
                &b.name,
                &b.password,
                key,
                b.code.as_deref(),
                now(),
                ip,
                max,
                &b.app,
            ),
            None => auth
                .login_with_code(
                    &b.name,
                    &b.password,
                    b.code.as_deref(),
                    now(),
                    ip,
                    &b.app,
                    max,
                )
                .map(|(token, role, secs, id, recovery)| {
                    (token, role, secs, id, b.app.clone(), recovery)
                }),
        }
    })
    .await
    .map_err(|_| internal())?;
    let station = if at_station { "yes" } else { "no" };
    match &result {
        Ok((_, role, _, id, app, _)) => s.audit.event(
            "login",
            &[
                ("who", &name),
                ("role", role.name()),
                ("app", app),
                ("declared_app", &declared),
                ("station", station),
                ("session", id),
                ("ip", &shown_ip),
            ],
        ),
        Err(AuthError::TotpRequired) => s.audit.event(
            "login_code_needed",
            &[("who", &name), ("app", &declared), ("ip", &shown_ip)],
        ),
        Err(e) => s.audit.event(
            "login_failed",
            &[
                ("who", &name),
                ("app", &declared),
                ("station", station),
                ("ip", &shown_ip),
                ("code", e.code()),
            ],
        ),
    }
    let (token, role, expires, id, app, recovery) = result?;
    if recovery {
        s.audit
            .event("totp_recovery_used", &[("who", &name), ("ip", &shown_ip)]);
    }
    // "remember me" in the cookie: only when the switch is on, the page asked for it and it is the page the server serves
    let asks = headers
        .get(crate::api::REMEMBER_HEADER)
        .is_some_and(|v| v.as_bytes() == b"1");
    let cookie = if asks && crate::api::cookie_allowed(&s.cfg, &headers) {
        crate::api::session_cookie(&s.cfg, &token, expires)
    } else {
        None
    };
    let kept = cookie.is_some();
    let mut answer = json!({
        "token": token, "name": name, "role": role, "app": app,
        "session_id": id, "expires_s": expires, "station": at_station,
    });
    if kept {
        answer["cookie"] = json!(true);
    }
    Ok((crate::api::cookie_headers(&s.cfg, cookie), Json(answer)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MotionAsk {
    password: String,
}

fn motion_answer(s: &Shared, token: &str) -> ApiResult {
    let state = s
        .auth
        .locked()
        .motion_state(token, now())
        .ok_or_else(person_only)?;
    Ok(Json(json!({
        "enabled": s.policy.get().hand_motion_enabled,
        "required": state.required,
        "unlocked": state.left > 0,
        "expires_in_s": state.left,
        "timeout_s": s.cfg.motion_unlock_s,
    })))
}

/// Whether this login has to type the password before it moves a machine by hand, and how long an unlock still lasts. Asking does not make it last longer.
async fn motion_status(State(s): State<Shared>, Authed(_, token): Authed) -> ApiResult {
    motion_answer(&s, &token)
}

/// The person types the password again to move a machine by hand or to test-fire from Studio.
async fn motion_unlock(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<MotionAsk>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "jobs:start")?;
    if who.is_token {
        return Err(person_only());
    }
    let ip = crate::api::client_ip(&s, peer, &headers);
    let (state, held) = (s.clone(), token.clone());
    let result = tokio::task::spawn_blocking(move || {
        let secs = state.cfg.motion_unlock_s;
        let name = state.auth.locked().name_of_session(&held, now());
        if let Some(name) = name {
            crate::auth::check_apart(&state.auth, &name, &b.password, ip);
        }
        state
            .auth
            .locked()
            .unlock_motion(&held, &b.password, now(), ip, secs)
    })
    .await
    .map_err(|_| internal())?;
    match result {
        Ok(()) => {
            crate::api::note(&s, "motion_unlock", &who, &[]);
            motion_answer(&s, &token)
        }
        Err(e) => {
            crate::api::note(&s, "motion_unlock_failed", &who, &[("code", e.code())]);
            // a wrong password here is not a login that ended: 401 would make the page leave the login
            Err(match e {
                AuthError::BadCredentials => ApiError::new(
                    StatusCode::FORBIDDEN,
                    "wrong_password",
                    "the password is not the one of this login",
                ),
                other => other.into(),
            })
        }
    }
}

/// The person leaves the panel: the login is locked again and the buttons it holds are let go.
async fn motion_lock(State(s): State<Shared>, Authed(who, token): Authed) -> ApiResult {
    s.auth.locked().lock_motion(&token);
    crate::api_work::drop_holds(&s, &token);
    crate::api::note(&s, "motion_lock", &who, &[]);
    motion_answer(&s, &token)
}

fn station_view(st: &Station) -> Value {
    json!({
        "id": st.id, "name": st.name, "app": st.app, "created": st.created,
        "login_without_code": st.login_without_code,
    })
}

/// Only a person lets a station skip the second step, never a token of a program.
fn person_only_skip() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "only a person who is an administrator lets a station log in without the code: log in",
    )
}

/// The stations registered with the server (never their keys).
async fn list_stations(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:tokens")?;
    let auth = s.auth.locked();
    let items: Vec<Value> = auth.stations().iter().map(station_view).collect();
    Ok(Json(json!({ "stations": items })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewStation {
    name: String,
    app: String,
    #[serde(default)]
    login_without_code: bool,
    /// Asked with `login_without_code`: the password of the login and, with the second step on, a code.
    #[serde(default)]
    account_password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// Registers a station (Studio on a computer of the workshop, a panel next to a machine): the answer has its key, shown this once. A login made with the key is made
/// at the station, with the application given here.
async fn add_station(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewStation>,
) -> Result<(StatusCode, Json<Value>), ApiError> {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:tokens")?;
    if !crate::apps::allowed(&s.cfg, &b.app) {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_app",
            "",
        ));
    }
    if b.login_without_code {
        if who.is_token {
            return Err(person_only_skip());
        }
        // it takes the second step off whoever logs in there
        let ip = crate::api::client_ip(&s, peer, &headers);
        crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    }
    let (station, key) =
        s.auth
            .locked()
            .add_station(&b.name, &b.app, b.login_without_code, now())?;
    crate::api::note(
        &s,
        "station_add",
        &who,
        &[
            ("station", &station.id),
            ("app", &station.app),
            ("login_without_code", yes_no(station.login_without_code)),
        ],
    );
    let mut answer = station_view(&station);
    answer["key"] = json!(key);
    Ok((StatusCode::CREATED, Json(answer)))
}

fn yes_no(on: bool) -> &'static str {
    if on {
        "yes"
    } else {
        "no"
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StationChange {
    login_without_code: bool,
    #[serde(default)]
    account_password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// Switches on or off, for one station, the login without the code of the second step. Switching it off closes the logins made at the station.
async fn change_station(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<StationChange>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:tokens")?;
    if b.login_without_code {
        if who.is_token {
            return Err(person_only_skip());
        }
        let ip = crate::api::client_ip(&s, peer, &headers);
        crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    }
    let (station, closed) = s
        .auth
        .locked()
        .set_station_without_code(&id, b.login_without_code)?;
    crate::api::note(
        &s,
        "station_change",
        &who,
        &[
            ("station", &station.id),
            ("login_without_code", yes_no(station.login_without_code)),
            ("closed", &closed.to_string()),
        ],
    );
    let mut answer = station_view(&station);
    answer["closed"] = json!(closed);
    Ok(Json(answer))
}

/// Removes a station: its key no longer logs in and the logins made with it are closed.
async fn delete_station(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:tokens")?;
    let closed = s.auth.locked().delete_station(&id)?;
    crate::api::note(
        &s,
        "station_delete",
        &who,
        &[("station", &id), ("closed", &closed.to_string())],
    );
    Ok(Json(json!({ "ok": true, "closed": closed })))
}

async fn logout(
    State(s): State<Shared>,
    Authed(who, token): Authed,
) -> Result<(HeaderMap, Json<Value>), ApiError> {
    let info = s.auth.locked().session_of(&token);
    s.auth.locked().logout(&token);
    let (app, id) = info.map(|i| (i.app, i.id)).unwrap_or_default();
    crate::api::note(&s, "logout", &who, &[("app", &app), ("session", &id)]);
    let headers = crate::api::cookie_headers(&s.cfg, crate::api::clearing_cookie(&s.cfg));
    Ok((headers, Json(json!({ "ok": true }))))
}

async fn logout_all(
    State(s): State<Shared>,
    Authed(who, _): Authed,
) -> Result<(HeaderMap, Json<Value>), ApiError> {
    if who.is_token {
        return Err(person_only());
    }
    let closed = s.auth.locked().close_sessions_of(&who.name);
    crate::api::note(&s, "logout_all", &who, &[("closed", &closed.to_string())]);
    let headers = crate::api::cookie_headers(&s.cfg, crate::api::clearing_cookie(&s.cfg));
    Ok((headers, Json(json!({ "closed": closed }))))
}

async fn refresh(
    State(s): State<Shared>,
    headers: HeaderMap,
    Authed(who, token): Authed,
) -> Result<(HeaderMap, Json<Value>), ApiError> {
    if who.is_token {
        return Err(person_only());
    }
    let left = s.auth.locked().refresh(&token, now())?;
    crate::api::note(&s, "session_refresh", &who, &[]);
    // a login kept in the cookie keeps its cookie as long as the login now lasts
    let kept = headers.get(header::AUTHORIZATION).is_none()
        && crate::api::cookie_allowed(&s.cfg, &headers);
    let line = if kept {
        crate::api::session_cookie(&s.cfg, &token, left)
    } else {
        None
    };
    Ok((
        crate::api::cookie_headers(&s.cfg, line),
        Json(json!({ "expires_s": left })),
    ))
}

fn info_json(info: &SessionInfo, current: bool) -> Value {
    json!({
        "id": info.id, "name": info.name, "role": info.role, "app": info.app,
        "created": info.created, "last_seen": info.last_seen, "expires": info.expires,
        "ip": info.ip, "current": current, "station": info.station,
    })
}

/// Who the caller is, as the claims of the login: the role, the application, the scopes.
async fn session(State(s): State<Shared>, Authed(who, token): Authed) -> ApiResult {
    let info = s.auth.locked().session_of(&token);
    let app = info
        .as_ref()
        .map(|i| i.app.clone())
        .filter(|a| !a.is_empty());
    Ok(Json(json!({
        "name": who.name, "role": who.role, "is_token": who.is_token,
        "app": app,
        "session_id": info.as_ref().map(|i| i.id.clone()),
        "station": info.as_ref().and_then(|i| i.station.clone()),
        "created": info.as_ref().map(|i| i.created),
        "last_seen": info.as_ref().map(|i| i.last_seen),
        "expires": info.as_ref().map(|i| i.expires),
        "token_id": who.token_id, "template": who.template, "scopes": who.scopes,
    })))
}

#[derive(Deserialize)]
struct SessionsQuery {
    all: Option<bool>,
}

async fn list_sessions(
    State(s): State<Shared>,
    Authed(who, token): Authed,
    Query(q): Query<SessionsQuery>,
) -> ApiResult {
    let all = q.all.unwrap_or(false);
    if all {
        crate::api::need(&who, Role::Admin)?;
        crate::api::need_scope(&who, "admin:users")?;
    }
    let auth = s.auth.locked();
    let mine = auth.session_of(&token).map(|i| i.id);
    let list = if who.is_token {
        Vec::new()
    } else if all {
        auth.sessions(None, now())
    } else {
        auth.sessions(Some(&who.name), now())
    };
    let items: Vec<Value> = list
        .iter()
        .map(|i| info_json(i, mine.as_deref() == Some(i.id.as_str())))
        .collect();
    Ok(Json(json!({ "sessions": items })))
}

async fn close_session(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    if who.is_token {
        return Err(person_only());
    }
    // a person closes their own; an administrator closes anybody's
    let owner = if who.role == Role::Admin {
        None
    } else {
        Some(who.name.as_str())
    };
    let closed = s.auth.locked().close_session(&id, owner)?;
    crate::api::note(
        &s,
        "session_close",
        &who,
        &[
            ("session", &closed.id),
            ("of", &closed.name),
            ("app", &closed.app),
        ],
    );
    Ok(Json(json!({ "ok": true })))
}

fn switch(key: &str, value: Value, safe: bool) -> Value {
    json!({ "key": key, "value": value, "safe": safe })
}

/// The switches of security of `server.cfg` with their values (never a secret), and which of them are looser than the recommended value.
async fn policy(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:policy")?;
    let c = &s.cfg;
    let h = s.policy.get();
    let needs_setup = s.auth.locked().needs_setup();
    let local_in_force = c.local_until_setup_in_force(h.network_open);
    let switches = vec![
        switch("url_token", json!(h.url_token), h.is_safe("url_token")),
        switch(
            "trust_forwarded_for",
            json!(c.trust_forwarded_for),
            !c.trust_forwarded_for,
        ),
        switch(
            "local_until_setup",
            json!(local_in_force),
            local_in_force || !needs_setup,
        ),
        switch(
            "persist_sessions",
            json!(h.persist_sessions),
            h.is_safe("persist_sessions"),
        ),
        switch("exit_on_panic", json!(c.exit_on_panic), c.exit_on_panic),
        switch(
            "login_ip_limit",
            json!(h.login_ip_limit),
            h.is_safe("login_ip_limit"),
        ),
        switch(
            "session_hours",
            json!(c.session_hours),
            c.session_hours <= 168,
        ),
        switch(
            "token_default_days",
            json!(c.token_default_days),
            c.token_default_days > 0,
        ),
        switch(
            "auth_known_apps_only",
            json!(c.auth_known_apps_only),
            c.auth_known_apps_only,
        ),
        switch(
            "auth_max_sessions",
            json!(c.auth_max_sessions),
            c.auth_max_sessions > 0,
        ),
        switch(
            "auth_max_failures",
            json!(h.auth_max_failures),
            h.is_safe("auth_max_failures"),
        ),
        switch(
            "auth_lockout_s",
            json!(h.auth_lockout_s),
            h.is_safe("auth_lockout_s"),
        ),
        switch(
            "auth_refresh_max_hours",
            json!(h.auth_refresh_max_hours),
            h.is_safe("auth_refresh_max_hours"),
        ),
        switch(
            "password_min_len",
            json!(h.password_min_len),
            h.is_safe("password_min_len"),
        ),
        switch(
            "password_classes",
            json!(h.password_classes),
            h.is_safe("password_classes"),
        ),
        switch(
            "password_deny_name",
            json!(h.password_deny_name),
            h.is_safe("password_deny_name"),
        ),
        switch("audit_file", json!(c.audit_file), c.audit_file),
        switch(
            "audit_denials",
            json!(h.audit_denials),
            h.is_safe("audit_denials"),
        ),
        switch(
            "auth_start_needs_station",
            json!(c.auth_start_needs_station),
            c.auth_start_needs_station,
        ),
        switch(
            "plain_http_private_only",
            json!(c.plain_http_private_only),
            c.plain_http_private_only,
        ),
        switch("studio_csp", json!(c.studio_csp), c.studio_csp),
        switch(
            "project_require_if_match",
            json!(c.project_require_if_match),
            c.project_require_if_match,
        ),
        switch("project_shared", json!(c.project_shared), !c.project_shared),
        switch("design_run", json!(h.design_run), h.is_safe("design_run")),
        switch(
            "network_open",
            json!(h.network_open),
            h.is_safe("network_open"),
        ),
        switch(
            "update_allow_unsigned",
            json!(h.update_allow_unsigned),
            h.is_safe("update_allow_unsigned"),
        ),
        switch(
            "update_allow_upload",
            json!(h.update_allow_upload),
            h.is_safe("update_allow_upload"),
        ),
        switch(
            "app_update_offer",
            json!(h.app_update_offer),
            h.is_safe("app_update_offer"),
        ),
        switch(
            "voice_engine",
            json!(h.voice_engine),
            h.is_safe("voice_engine"),
        ),
        switch(
            "update_keep_logins",
            json!(h.update_keep_logins),
            h.is_safe("update_keep_logins"),
        ),
        switch(
            "mdns_announce",
            json!(h.mdns_announce),
            h.is_safe("mdns_announce"),
        ),
        switch(
            "backup_enabled",
            json!(h.backup_enabled),
            h.is_safe("backup_enabled"),
        ),
        switch(
            "tokens_manage_accounts",
            json!(h.tokens_manage_accounts),
            h.is_safe("tokens_manage_accounts"),
        ),
        switch(
            "printer_idle_heat_off",
            json!(h.printer_idle_heat_off),
            h.is_safe("printer_idle_heat_off"),
        ),
        switch(
            "printer_idle_heat_off_min",
            json!(h.printer_idle_heat_off_min),
            h.is_safe("printer_idle_heat_off_min"),
        ),
        switch(
            "job_schedule_enabled",
            json!(h.job_schedule_enabled),
            h.is_safe("job_schedule_enabled"),
        ),
        switch(
            "job_schedule_grace_min",
            json!(h.job_schedule_grace_min),
            h.is_safe("job_schedule_grace_min"),
        ),
        switch(
            "hand_motion_enabled",
            json!(h.hand_motion_enabled),
            h.is_safe("hand_motion_enabled"),
        ),
        switch(
            "node_update_enabled",
            json!(h.node_update_enabled),
            h.is_safe("node_update_enabled"),
        ),
        switch(
            "fabrication_enabled",
            json!(h.fabrication_enabled),
            h.is_safe("fabrication_enabled"),
        ),
        switch(
            "pnp_head_check_required",
            json!(h.pnp_head_check_required),
            h.is_safe("pnp_head_check_required"),
        ),
        switch(
            "pnp_head_phone_outputs",
            json!(h.pnp_head_phone_outputs),
            h.is_safe("pnp_head_phone_outputs"),
        ),
        switch(
            "machine_require_if_match",
            json!(h.machine_require_if_match),
            h.is_safe("machine_require_if_match"),
        ),
        switch(
            "mqtt_publish_enabled",
            json!(h.mqtt_publish_enabled),
            h.is_safe("mqtt_publish_enabled"),
        ),
        switch("compat_api", json!(h.compat_api), h.is_safe("compat_api")),
        switch(
            "compat_write",
            json!(h.compat_write),
            h.is_safe("compat_write"),
        ),
        switch(
            "slice_enabled",
            json!(h.slice_enabled),
            h.is_safe("slice_enabled"),
        ),
        switch(
            "bambu_lan_enabled",
            json!(h.bambu_lan_enabled),
            h.is_safe("bambu_lan_enabled"),
        ),
        switch(
            "printer3d_lan_enabled",
            json!(h.printer3d_lan_enabled),
            h.is_safe("printer3d_lan_enabled"),
        ),
        switch(
            "bambu_read_enabled",
            json!(h.bambu_read_enabled),
            h.is_safe("bambu_read_enabled"),
        ),
        switch(
            "bambu_remember_certificate",
            json!(h.bambu_remember_certificate),
            h.is_safe("bambu_remember_certificate"),
        ),
        switch(
            "bambu_allow_files_read",
            json!(h.bambu_allow_files_read),
            h.is_safe("bambu_allow_files_read"),
        ),
        switch(
            "printers_machines_view",
            json!(h.printers_machines_view),
            h.is_safe("printers_machines_view"),
        ),
        switch(
            "bambu_write_enabled",
            json!(h.bambu_write_enabled),
            h.is_safe("bambu_write_enabled"),
        ),
        switch(
            "phone_files_cnc_enabled",
            json!(h.phone_files_cnc_enabled),
            h.is_safe("phone_files_cnc_enabled"),
        ),
        switch(
            "phone_files_laser_enabled",
            json!(h.phone_files_laser_enabled),
            h.is_safe("phone_files_laser_enabled"),
        ),
        switch(
            "bambu_write_light_fan_enabled",
            json!(h.bambu_write_light_fan_enabled),
            h.is_safe("bambu_write_light_fan_enabled"),
        ),
        switch(
            "bambu_write_temperature_enabled",
            json!(h.bambu_write_temperature_enabled),
            h.is_safe("bambu_write_temperature_enabled"),
        ),
        switch(
            "bambu_write_print_enabled",
            json!(h.bambu_write_print_enabled),
            h.is_safe("bambu_write_print_enabled"),
        ),
    ];
    let attention: Vec<String> = switches
        .iter()
        .filter(|v| v["safe"] == false)
        .filter_map(|v| v["key"].as_str().map(str::to_string))
        .collect();
    Ok(Json(json!({
        "switches": switches,
        "attention": attention,
        "extra_apps": c.auth_extra_apps,
        "editable": crate::policy::KEYS,
        "restart_required": crate::policy::RESTART_KEYS,
    })))
}

/// The contract of the settings (every key of `server.cfg` with its type, range, default, group, how it is changed and its texts in the eight languages) and the values in force.
/// It is `docs/settings-contract.json` with `values` and `server_version`; the clients copy that file and check it against this answer.
async fn settings_contract(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:policy")?;
    let mut doc = crate::settings::document(&s.cfg, &s.policy.get());
    // what the file says and the running server does not yet
    doc["pending_restart"] = match s.settings_file() {
        Some(path) => crate::settings_write::pending(path, &s.cfg),
        None => json!({}),
    };
    Ok(Json(doc))
}

/// The light, read-only view of the settings (`eh3d.settings.values/1`): the value in force of each key, where it comes from and whether the security page changes it, with no
/// texts, no secret and no path (a few kilobytes). Any login or token of any role may read it: it is what the screens of the machines, which log in as an operator, need to show
/// the state of the server. It has an `ETag` (and `contract_hash` for the copy of the contract) so that a client asks again only when something changed; `If-None-Match` with the
/// same tag is answered `304`. A refusal is in the audit like every other (`audit_denials`). `?keys=a,b` and `?group=id` narrow it.
async fn settings_values(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
) -> Response {
    if let Err(e) = crate::api::need(&who, Role::Viewer) {
        return e.into_response();
    }
    let selection =
        match crate::settings::parse_selection(query.as_deref(), crate::settings::entries()) {
            Ok(selection) => selection,
            Err(detail) => {
                return ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_request", detail)
                    .into_response()
            }
        };
    let answer = crate::settings::values_view(&s.cfg, &s.policy.get(), &selection);
    let tag = crate::settings::values_etag(&answer);
    let cache = "private, no-cache";
    let unchanged = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| crate::api::etag_matches(v, &tag));
    if unchanged {
        return (
            StatusCode::NOT_MODIFIED,
            [
                (header::ETAG, tag),
                (header::CACHE_CONTROL, cache.to_string()),
            ],
        )
            .into_response();
    }
    (
        [
            (header::ETAG, tag),
            (header::CACHE_CONTROL, cache.to_string()),
        ],
        Json(answer),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SettingChange {
    key: String,
    value: Value,
}

/// Writes in `server.cfg` one of the settings of `settings_write::WRITABLE`. An administrator only; the change is in the audit and takes effect when the server
/// starts again.
async fn write_setting(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<SettingChange>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:policy")?;
    let state = s.clone();
    let (key, value) = (b.key.clone(), b.value);
    let outcome = tokio::task::spawn_blocking(move || state.write_setting(&key, &value))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    use crate::settings_write::WriteError;
    // somebody tried to raise a limit: it is in the audit with what was in force and what was asked
    if let Err(WriteError::NotStricter {
        key,
        current,
        wanted,
    }) = &outcome
    {
        let (current, wanted) = (current.to_string(), wanted.to_string());
        crate::api::note(
            &s,
            "setting_refused",
            &who,
            &[("key", key), ("in_force", &current), ("asked", &wanted)],
        );
    }
    let written = outcome.map_err(|e| match e {
        WriteError::NotStricter {
            key,
            current,
            wanted,
        } => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "setting_not_stricter",
            format!("{key} is {current} and a client can only make a limit stricter, that is lower; {wanted} is higher (to raise it, edit server.cfg)"),
        ),
        WriteError::Off => ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "settings_write_off",
            "the switch settings_write of server.cfg is off, or the server was not started from a file",
        ),
        WriteError::NotWritable(key) => ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "setting_not_writable",
            format!("{key} is not changed by this route; GET /api/v1/settings/contract says where each setting is changed"),
        ),
        WriteError::Bad(detail) => {
            ApiError::new(StatusCode::UNPROCESSABLE_ENTITY, "bad_setting", detail)
        }
        WriteError::File(detail) => ApiError::new(StatusCode::CONFLICT, "settings_file", detail),
    })?;
    if written.changed {
        let (from, to) = (written.from.to_string(), written.to.to_string());
        crate::api::note(
            &s,
            "setting_change",
            &who,
            &[("key", &b.key), ("from", &from), ("to", &to)],
        );
    }
    Ok(Json(json!({
        "key": b.key,
        "from": written.from,
        "to": written.to,
        "changed": written.changed,
        "apply": "restart",
        "restart_required": written.restart_required,
    })))
}

fn person_only_switch() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "forbidden",
        "only a person who is an administrator switches the backup: log in",
    )
}

#[derive(Deserialize)]
struct PolicyChange {
    key: String,
    value: Value,
    /// A value looser than the recommended one is applied only when this is true.
    #[serde(default)]
    confirm_weak: bool,
    /// The password of the login, asked again for a change that lowers the security (and to switch the backup or `tokens_manage_accounts` on).
    #[serde(default)]
    account_password: Option<String>,
    /// The code of the second step (or a recovery code), asked with `account_password` from a person who has it on.
    #[serde(default)]
    code: Option<String>,
}

/// Changes one switch of security while the server runs. Only the keys `GET /auth/policy` lists as `editable`; a value looser than recommended needs `confirm_weak`,
/// and a change that lowers the security is for a person who types the password of the login again (with the second step on, a code too).
async fn change_policy(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<PolicyChange>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:policy")?;
    // the backup carries every account and key of the server: a person switches it, never a token of a program
    if b.key == "backup_enabled" && who.is_token {
        return Err(person_only_switch());
    }
    // nor does a token of a program give itself the accounts; switching it off stays open to it
    if b.key == "tokens_manage_accounts" && who.is_token && b.value != Value::Bool(false) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person who is an administrator lets programs manage the accounts: log in",
        ));
    }
    // nor does a token of a program open the moving of the machines by hand; switching it off stays open to it
    if b.key == "hand_motion_enabled" && who.is_token && b.value != Value::Bool(false) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person who is an administrator switches moving by hand on: log in",
        ));
    }
    // nor the update of the firmware of the nodes
    if b.key == "node_update_enabled" && who.is_token && b.value != Value::Bool(false) {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person who is an administrator switches the update of the nodes on: log in",
        ));
    }
    // a key of server.cfg that the policy does not change: say where it is set instead of a bare refusal
    if !crate::policy::KEYS.contains(&b.key.as_str()) && crate::settings::entry(&b.key).is_some() {
        return Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_policy",
            format!(
                "{} is set in server.cfg and read when the server starts; GET /api/v1/settings/contract says which keys the API changes",
                b.key
            ),
        ));
    }
    // lowering the security, and switching the backup on (the way to a copy of the whole server), ask the person to prove again who they are (a looser value
    // without confirm_weak changes nothing, so nothing is asked and the answer says what is missing)
    let before = s.policy.get();
    let mut after = before.clone();
    let lowers = after.set(&b.key, &b.value).is_ok()
        && after.loosens(&before, &b.key)
        && (after.is_safe(&b.key) || b.confirm_weak);
    let opens = ["backup_enabled", "tokens_manage_accounts"].contains(&b.key.as_str())
        && b.value == Value::Bool(true)
        && b.confirm_weak;
    let proved = lowers || opens;
    if proved {
        if who.is_token {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "only a person lowers the security of the server: log in (a program may only make it stricter)",
            ));
        }
        let ip = crate::api::client_ip(&s, peer, &headers);
        crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    }
    let outcome = s.policy.change_as(&b.key, &b.value, b.confirm_weak, proved);
    match outcome {
        Ok((before, after)) => {
            crate::state::apply_policy(&mut s.auth.locked(), &after);
            let old = crate::settings::shown(&b.key, &before.value(&b.key).unwrap_or(Value::Null));
            let new = crate::settings::shown(&b.key, &after.value(&b.key).unwrap_or(Value::Null));
            let (old_text, new_text) = (old.to_string(), new.to_string());
            crate::api::note(
                &s,
                "policy_change",
                &who,
                &[("key", &b.key), ("from", &old_text), ("to", &new_text)],
            );
            let restart = crate::settings::applies_at_restart(&b.key);
            let apply = if restart { "restart" } else { "now" };
            let Json(mut answer) = policy(State(s), Authed(who, token)).await?;
            answer["changed"] = json!({
                "key": b.key,
                "from": old,
                "to": new,
                "apply": apply,
                "restart_required": restart,
            });
            Ok(Json(answer))
        }
        Err(crate::policy::PolicyError::Bad(detail)) => Err(ApiError::new(
            StatusCode::UNPROCESSABLE_ENTITY,
            "bad_policy",
            detail,
        )),
        Err(crate::policy::PolicyError::WeakNeedsConfirm) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "weak_confirm_required",
            format!(
                "{} would be looser than recommended: send confirm_weak: true to apply it",
                b.key
            ),
        )),
        // the values changed between the look and the change
        Err(crate::policy::PolicyError::NeedsProof) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "account_password_required",
            "send account_password: the password of this login, typed again",
        )),
        Err(crate::policy::PolicyError::Storage) => Err(ApiError::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "storage",
            "",
        )),
    }
}

/// The fingerprint (SHA-256, hex) of the first certificate of a PEM text, or `None` when the text has none that reads.
pub fn pem_fingerprint(pem: &str) -> Option<String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let begin = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = begin + pem[begin..].find("-----END CERTIFICATE-----")?;
    let body: String = pem[begin..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .ok()?;
    (!der.is_empty()).then(|| hex::encode(Sha256::digest(&der)))
}

/// One element of a DER text: its tag, its content, the whole element and what follows it.
type DerElement<'a> = (u8, &'a [u8], &'a [u8], &'a [u8]);

fn der_element(data: &[u8]) -> Option<DerElement<'_>> {
    let (&tag, after_tag) = data.split_first()?;
    let (&first, mut after) = after_tag.split_first()?;
    let mut length = usize::from(first);
    if first & 0x80 != 0 {
        let count = usize::from(first & 0x7f);
        if count == 0 || count > 4 || after.len() < count {
            return None;
        }
        length = after[..count]
            .iter()
            .fold(0, |n, &b| (n << 8) | usize::from(b));
        after = &after[count..];
    }
    let content = after.get(..length)?;
    let rest = &after[length..];
    Some((tag, content, &data[..data.len() - rest.len()], rest))
}

/// The SubjectPublicKeyInfo of a certificate in DER.
fn der_spki(cert: &[u8]) -> Option<&[u8]> {
    let (0x30, certificate, ..) = der_element(cert)? else {
        return None;
    };
    let (0x30, mut tbs, ..) = der_element(certificate)? else {
        return None;
    };
    // the version is there only when it is not 1
    if tbs.first() == Some(&0xa0) {
        tbs = der_element(tbs)?.3;
    }
    // serial number, signature algorithm, issuer, validity, subject
    for _ in 0..5 {
        tbs = der_element(tbs)?.3;
    }
    let (0x30, _, whole, _) = der_element(tbs)? else {
        return None;
    };
    Some(whole)
}

/// The pin of the public key (SHA-256 of the SubjectPublicKeyInfo, base64) of the first certificate of a PEM text: what the phones and the screens pin. It stays the same when
/// the certificate is made again with the same key.
pub fn pem_spki_pin(pem: &str) -> Option<String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let begin = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = begin + pem[begin..].find("-----END CERTIFICATE-----")?;
    let body: String = pem[begin..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let engine = base64::engine::general_purpose::STANDARD;
    let der = engine.decode(body).ok()?;
    Some(engine.encode(Sha256::digest(der_spki(&der)?)))
}

/// When the first certificate of a PEM text stops being valid, in seconds since 1970; `None` when it cannot be read.
pub fn pem_not_after(pem: &str) -> Option<u64> {
    use base64::Engine;
    let begin = pem.find("-----BEGIN CERTIFICATE-----")? + "-----BEGIN CERTIFICATE-----".len();
    let end = begin + pem[begin..].find("-----END CERTIFICATE-----")?;
    let body: String = pem[begin..end]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let der = base64::engine::general_purpose::STANDARD
        .decode(body)
        .ok()?;
    der_not_after(&der)
}

fn der_not_after(cert: &[u8]) -> Option<u64> {
    let (0x30, certificate, ..) = der_element(cert)? else {
        return None;
    };
    let (0x30, mut tbs, ..) = der_element(certificate)? else {
        return None;
    };
    if tbs.first() == Some(&0xa0) {
        tbs = der_element(tbs)?.3;
    }
    // serial number, signature algorithm, issuer
    for _ in 0..3 {
        tbs = der_element(tbs)?.3;
    }
    let (0x30, validity, ..) = der_element(tbs)? else {
        return None;
    };
    let after = der_element(validity)?.3;
    let (tag, text, ..) = der_element(after)?;
    der_time(tag, text)
}

/// A `UTCTime` (two digits of the year) or a `GeneralizedTime` (four) that ends in `Z`.
fn der_time(tag: u8, text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?.strip_suffix('Z')?;
    if !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (year, rest) = match (tag, text.len()) {
        (0x17, 12) => {
            let y: u64 = text[..2].parse().ok()?;
            (if y < 50 { 2000 + y } else { 1900 + y }, &text[2..])
        }
        (0x18, 14) => (text[..4].parse().ok()?, &text[4..]),
        _ => return None,
    };
    let part = |i: usize| rest[i..i + 2].parse::<u64>().ok();
    let (month, day, hour, minute, second) = (part(0)?, part(2)?, part(4)?, part(6)?, part(8)?);
    if year < 1970 || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    // the days since 1970-01-01 of a civil date (the algorithm of H. Hinnant), with the year starting in March
    let y = if month <= 2 { year - 1 } else { year };
    let era = y / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = (era * 146_097 + doe).checked_sub(719_468)?;
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

/// The text of the pairing code (the QR code of Studio) for a pin.
pub fn pin_code(spki: &str) -> String {
    format!("eh3d-pin:{spki}")
}

#[cfg(test)]
mod pin_tests {
    use super::*;

    // a certificate made only for this test (its key was thrown away); the two values are the ones openssl gives for it
    const CERT: &str = "-----BEGIN CERTIFICATE-----
MIIBSjCB8aADAgECAhRTm/HMD6sSXasHEJf9Bgzz0LmO8jAKBggqhkjOPQQDAjAU
MRIwEAYDVQQDDAllaDNkLXRlc3QwHhcNMjYxMjI0MDcyMTAxWhcNMjkwMzI4MDcy
MTAxWjAUMRIwEAYDVQQDDAllaDNkLXRlc3QwWTATBgcqhkjOPQIBBggqhkjOPQMB
BwNCAATjuKHuEiEsBhJdO+Wg0O5iQKls9DAmK+x/nbMA6mMzjlxVHqZBKtKPQttz
1DYcD7RrW+phFaTKxBrsbwI7/KGYoyEwHzAdBgNVHQ4EFgQUeKM7kE+v4PZyjf0e
UUOpLw0IIKIwCgYIKoZIzj0EAwIDSAAwRQIhAP2vBfF7DaUwK3SG5NLpqgmFSaXu
dpJlvxGnH/qHgylvAiBnm6apO0XZ3eFY0jv+F2p/o65vBlXRXU1Dyi8CH1uknQ==
-----END CERTIFICATE-----";

    #[test]
    fn the_pins_are_the_ones_openssl_gives() {
        assert_eq!(
            pem_spki_pin(CERT).as_deref(),
            Some("5iCL9HJgfsCFE4moFZe92mL1PGGNkLJJuL8o90zBqVo=")
        );
        assert_eq!(
            pem_fingerprint(CERT).as_deref(),
            Some("5e10f53390c8303c0074a60caf5b8120e09bba365be04589c268243b81ad8dc6")
        );
        assert_eq!(pin_code("x="), "eh3d-pin:x=");
    }

    #[test]
    fn the_end_of_the_certificate_is_the_one_openssl_gives() {
        assert_eq!(pem_not_after(CERT), Some(1_869_376_861));
        assert_eq!(pem_not_after("not a certificate"), None);
        assert_eq!(der_time(0x18, b"20500101000000Z"), Some(2_524_608_000));
        assert_eq!(der_time(0x17, b"9912312359Z"), None);
    }

    #[test]
    fn what_is_not_a_certificate_has_no_pin() {
        for text in [
            "",
            "not a certificate",
            "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\nMIIBSjCB8aADAgEC\n-----END CERTIFICATE-----",
            "-----BEGIN CERTIFICATE-----\n!!\n-----END CERTIFICATE-----",
        ] {
            assert_eq!(pem_spki_pin(text), None, "{text}");
        }
        // lengths that run past the end, or are too long to be real
        assert!(der_element(&[0x30, 0x85, 1, 1, 1, 1, 1]).is_none());
        assert!(der_element(&[0x30, 0x82, 0xff, 0xff, 0]).is_none());
        assert!(der_element(&[0x30]).is_none());
    }
}

/// The keys of the server by their identifiers: the tokens of programs (never their secret) and the certificate the proxy in front of the server shows, when the settings
/// name it. The server does not terminate TLS itself.
async fn keys(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:tokens")?;
    let at = now();
    let tokens: Vec<Value> = s
        .auth
        .locked()
        .tokens()
        .iter()
        .map(|t| {
            json!({
                "id": t.id, "name": t.name, "role": t.role, "created": t.created,
                "last_used": t.last_used, "expires": t.expires,
                "age_s": at.saturating_sub(t.created), "template": t.template,
            })
        })
        .collect();
    let cert = s.cfg.tls_cert_file.clone();
    let tls = tokio::task::spawn_blocking(move || {
        cert.map(|path| {
            let text = std::fs::read_to_string(&path).ok();
            let spki = text.as_deref().and_then(pem_spki_pin);
            json!({
                "configured": true,
                "sha256": text.as_deref().and_then(pem_fingerprint),
                "spki": spki,
                "pin_code": spki.as_deref().map(pin_code),
            })
        })
    })
    .await
    .map_err(|_| internal())?;
    Ok(Json(json!({
        "tokens": tokens,
        "tls": tls.unwrap_or_else(|| json!({ "configured": false, "sha256": null, "spki": null, "pin_code": null })),
    })))
}

#[derive(Deserialize)]
struct AuditQuery {
    /// Only the lines at or after this moment (seconds since 1970).
    since: Option<u64>,
    /// Only the lines up to this moment.
    until: Option<u64>,
    who: Option<String>,
    event: Option<String>,
    limit: Option<usize>,
}

/// The lines of the audit that match the filters, the newest first. Read from `audit.jsonl` and the older copies the file was set aside as.
/// `chain_broken` is `null` while every line follows the one before it, else the file and the line where that stops.
async fn audit_lines(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(q): Query<AuditQuery>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "admin:policy")?;
    let limit = q.limit.unwrap_or(100).clamp(1, 1000);
    let path = s.audit.path().to_path_buf();
    let enabled = s.cfg.audit_file;
    let (found, broken) = tokio::task::spawn_blocking(move || {
        let found = crate::audit::read_lines(
            &path,
            &crate::audit::Filter {
                since: q.since,
                until: q.until,
                who: q.who,
                event: q.event,
                limit,
            },
        );
        (found, crate::audit::broken_at(&path))
    })
    .await
    .map_err(|_| internal())?;
    let broken = broken.map(|(file, line)| json!({ "file": file, "line": line }));
    Ok(Json(
        json!({ "enabled": enabled, "lines": found, "chain_broken": broken }),
    ))
}

async fn apps(State(s): State<Shared>, Authed(_who, _): Authed) -> ApiResult {
    Ok(Json(json!({
        "apps": crate::apps::list(&s.cfg),
        "known_only": s.cfg.auth_known_apps_only,
    })))
}

/// Writes a line in the audit for every request refused for lack of a login or of a right (`401` and `403`): the method, the path (never the query, where a ticket
/// may be), the address and whether a token came. The refusals of the logins have their own lines.
pub async fn audit_denials(
    State(s): State<Shared>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> Response {
    let method = req.method().to_string();
    let path = req.uri().path().to_string();
    let ip = req
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default();
    let had_token = req.headers().contains_key(header::AUTHORIZATION);
    let response = next.run(req).await;
    let status = response.status();
    let own_line = path == "/api/v1/login" || path == "/api/v1/auth/login";
    if s.policy.get().audit_denials
        && !own_line
        && (status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN)
    {
        s.audit.event(
            "denied",
            &[
                ("method", &method),
                ("path", &path),
                ("status", &status.as_u16().to_string()),
                ("ip", &ip),
                ("token", if had_token { "yes" } else { "no" }),
            ],
        );
    }
    response
}
