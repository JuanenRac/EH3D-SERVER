// =============================================================================
// EH3D-SERVER - src/api_app.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The Android app for the phones that are signed in (`app_update`): whether there is a version to take, and the APK. Behind the switch `app_update_offer`, off by
//! default. Anybody with a login may ask: it is the app they are using, and it holds no secret.

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{json, Value};

use crate::api::{note, ApiError, ApiResult, Authed, Shared};
use crate::app_update::{published, PublishedApp};
use crate::updates::APK;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/app/android", get(info))
        .route("/api/v1/app/android/apk", get(download))
}

fn current(s: &Shared) -> Option<PublishedApp> {
    let dir = &s.cfg.app_update_dir;
    // an empty setting is no folder at all, never the one the server happens to run in
    if dir.as_os_str().is_empty() {
        return None;
    }
    published(dir)
}

/// What the server offers right now. With the switch off it says only that.
pub(crate) fn offer(s: &Shared) -> Value {
    if !s.policy.get().app_update_offer {
        return json!({ "offered": false, "available": false });
    }
    match current(s) {
        Some(app) => json!({
            "offered": true,
            "available": true,
            "version": app.version,
            "version_code": app.version_code,
            "size": app.size,
            "sha256": app.sha256,
        }),
        None => json!({ "offered": true, "available": false }),
    }
}

async fn info(State(s): State<Shared>, Authed(_, _): Authed) -> ApiResult {
    Ok(Json(offer(&s)))
}

async fn download(State(s): State<Shared>, Authed(who, _): Authed) -> Result<Response, ApiError> {
    let none = || {
        ApiError::new(
            StatusCode::NOT_FOUND,
            "no_app_release",
            "this server offers no Android app (the switch app_update_offer of the security page, and an app installed from an upload)",
        )
    };
    if !s.policy.get().app_update_offer {
        return Err(none());
    }
    let app = current(&s).ok_or_else(none)?;
    let file = tokio::fs::File::open(&app.apk)
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", e.to_string()))?;
    // what is sent is what was checked: a file that changed since `published` looked at it is not sent under the size and the hash of the manifest
    let opened = file
        .metadata()
        .await
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "storage", e.to_string()))?;
    if opened.len() != app.size {
        return Err(none());
    }
    note(&s, "app_download", &who, &[("version", &app.version)]);
    Ok((
        [
            (
                header::CONTENT_TYPE,
                "application/vnd.android.package-archive".to_string(),
            ),
            (header::CONTENT_LENGTH, app.size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{APK}\""),
            ),
        ],
        Body::from_stream(tokio_util::io::ReaderStream::new(file)),
    )
        .into_response())
}
