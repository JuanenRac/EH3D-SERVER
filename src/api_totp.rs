// =============================================================================
// EH3D-SERVER - src/api_totp.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The routes of the optional second step of the login (`src/totp.rs`): a person turns it on and off for themselves, an administrator takes it off another person
//! who lost their phone. No secret and no code is written in the audit or on the console; a secret is shown once, when it is made.

use axum::extract::{ConnectInfo, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::api::{need, need_scope, note, ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Auth, AuthError, Identity, Role};
use crate::jobs::now;
use crate::sync::Locked;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/auth/totp", get(status))
        .route("/api/v1/auth/totp/setup", post(setup))
        .route("/api/v1/auth/totp/enable", post(enable))
        .route("/api/v1/auth/totp/disable", post(disable))
        .route("/api/v1/auth/totp/recovery-codes", post(recovery_codes))
        .route("/api/v1/users/:name/totp", delete(reset))
}

fn person(who: &Identity) -> Result<(), ApiError> {
    if who.is_token {
        Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "a token of a program has no second step: log in as a person",
        ))
    } else {
        Ok(())
    }
}

/// The login that asks is good: a wrong password or code here is not a login that ended, and 401 would make a page leave it.
fn refused(e: AuthError) -> ApiError {
    match e {
        AuthError::BadCredentials => ApiError::new(
            StatusCode::FORBIDDEN,
            "wrong_password",
            "the password is not the one of this login",
        ),
        AuthError::TotpInvalid => ApiError::new(StatusCode::FORBIDDEN, "totp_invalid", ""),
        AuthError::TotpUsed => ApiError::new(StatusCode::FORBIDDEN, "totp_used", ""),
        other => other.into(),
    }
}

/// Asks the person of a login for their password again, and for a code when their second step is on, before an action on the whole server (switching the backup on,
/// making one, restoring one) or on an account. The login stays whatever the answer.
pub(crate) async fn confirm_identity(
    s: &Shared,
    who: &Identity,
    ip: Option<std::net::IpAddr>,
    password: Option<String>,
    code: Option<String>,
) -> Result<(), ApiError> {
    person(who)?;
    let password = password.filter(|p| !p.is_empty()).ok_or_else(|| {
        ApiError::new(
            StatusCode::FORBIDDEN,
            "account_password_required",
            "send account_password: the password of this login, typed again",
        )
    })?;
    let state = s.clone();
    let name = who.name.clone();
    let result = tokio::task::spawn_blocking(move || {
        crate::auth::check_apart(&state.auth, &name, &password, ip);
        state
            .auth
            .locked()
            .confirm_person(&name, &password, code.as_deref(), now(), ip)
    })
    .await
    .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match result {
        Ok(recovery) => {
            if recovery {
                note(s, "totp_recovery_used", who, &[]);
            }
            Ok(())
        }
        Err(e) => {
            note(s, "identity_refused", who, &[("code", e.code())]);
            Err(match e {
                AuthError::TotpRequired => ApiError::new(
                    StatusCode::FORBIDDEN,
                    "account_code_required",
                    "send code: a code of the authenticator app or a recovery code",
                ),
                other => refused(other),
            })
        }
    }
}

/// Before an action that makes a way into an account or widens one (a new user, a password, a higher role, a token or its new secret, a station that skips the code,
/// taking the second step off somebody): a person proves again who they are. A token of a program has no password to type, so it does none of this unless
/// `tokens_manage_accounts` is on.
pub(crate) async fn confirm_account_action(
    s: &Shared,
    who: &Identity,
    ip: Option<std::net::IpAddr>,
    proof: Proof,
) -> Result<(), ApiError> {
    if who.is_token {
        if s.policy.get().tokens_manage_accounts {
            return Ok(());
        }
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person does this: log in (an administrator can let programs do it with tokens_manage_accounts)",
        ));
    }
    confirm_identity(s, who, ip, proof.account_password, proof.code).await
}

/// What a person sends to prove again who they are.
#[derive(Default, Deserialize)]
pub(crate) struct Proof {
    #[serde(default)]
    pub account_password: Option<String>,
    #[serde(default)]
    pub code: Option<String>,
}

/// Runs a step that hashes a password or writes a file away from the threads that serve the others, and writes in the audit how it ended.
async fn step<T: Send + 'static>(
    s: &Shared,
    who: &Identity,
    event: &'static str,
    work: impl FnOnce(&mut Auth) -> Result<T, AuthError> + Send + 'static,
) -> Result<T, ApiError> {
    let state = s.clone();
    let result = tokio::task::spawn_blocking(move || work(&mut state.auth.locked()))
        .await
        .map_err(|_| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "internal", ""))?;
    match result {
        Ok(value) => {
            note(s, event, who, &[]);
            Ok(value)
        }
        Err(e) => {
            note(s, "totp_refused", who, &[("code", e.code())]);
            Err(refused(e))
        }
    }
}

async fn status(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    person(&who)?;
    let (enabled, left) = s.auth.locked().totp_status(&who.name);
    Ok(Json(json!({ "enabled": enabled, "recovery_left": left })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetupBody {
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EnableBody {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ProofBody {
    password: String,
    code: String,
}

/// A secret for the authenticator app. It counts only after a code of it is sent to `enable`.
async fn setup(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<SetupBody>,
) -> ApiResult {
    person(&who)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    let name = who.name.clone();
    let (secret, uri) = step(&s, &who, "totp_setup", move |auth| {
        auth.totp_begin(&name, &b.password, now(), ip)
    })
    .await?;
    Ok(Json(json!({
        "secret": secret, "uri": uri, "digits": crate::totp::DIGITS,
        "period_s": crate::totp::STEP_SECS, "expires_in_s": crate::totp::SETUP_SECS,
    })))
}

async fn enable(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, token): Authed,
    ApiJson(b): ApiJson<EnableBody>,
) -> ApiResult {
    person(&who)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    let name = who.name.clone();
    let codes = step(&s, &who, "totp_enabled", move |auth| {
        auth.totp_enable(&name, &token, &b.code, now(), ip)
    })
    .await?;
    Ok(Json(json!({ "recovery_codes": codes })))
}

async fn disable(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ProofBody>,
) -> ApiResult {
    person(&who)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    let name = who.name.clone();
    step(&s, &who, "totp_disabled", move |auth| {
        auth.totp_disable(&name, &b.password, &b.code, now(), ip)
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

async fn recovery_codes(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<ProofBody>,
) -> ApiResult {
    person(&who)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    let name = who.name.clone();
    let codes = step(&s, &who, "totp_recovery_renewed", move |auth| {
        auth.totp_new_codes(&name, &b.password, &b.code, now(), ip)
    })
    .await?;
    Ok(Json(json!({ "recovery_codes": codes })))
}

/// An administrator, a person, takes the second step off somebody else. Their own goes only with their password and a code, so a login left open cannot do it.
async fn reset(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<std::net::SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> ApiResult {
    need(&who, Role::Admin)?;
    need_scope(&who, "admin:users")?;
    person(&who)?;
    if name == who.name {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "turn your own second step off with your password and a code",
        ));
    }
    let proof: Proof = crate::api::optional_object(&body)?;
    let ip = crate::api::client_ip(&s, peer, &headers);
    confirm_identity(&s, &who, ip, proof.account_password, proof.code).await?;
    s.auth.locked().totp_reset(&name)?;
    note(&s, "totp_reset", &who, &[("user", &name)]);
    Ok(Json(json!({ "ok": true })))
}
