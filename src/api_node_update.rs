// =============================================================================
// EH3D-SERVER - src/api_node_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The interface of the update of the firmware of the nodes, under `/api/v1/node-updates`: an administrator registers a node (its key is in that answer and in no other),
//! sends it a signed image, sees what it would change and confirms it, and revokes the key. A token of a program neither registers nor updates. Registering a node,
//! sending an image, and confirming the certificate of a node reached over HTTPS, ask again for the password of the login (and the code of the second step). A node
//! that shows another certificate than the confirmed one is told to the administrators, once for each change. Every step is in the audit, never with a key.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::Router;
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::api::{ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::auth::{Identity, Role};
use crate::feed::{FeedEvent, Visibility};
use crate::node_update::{self as nu, Info, Staged, Target, UpdateError};
use crate::sync::Locked;

/// The largest body of the upload of an image: the image in base64 with its signature.
const BODY_LIMIT: usize = nu::MAX_IMAGE / 3 * 4 + 64 * 1024;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/node-updates", get(list).post(add))
        .route("/api/v1/node-updates/:id", delete(remove))
        .route("/api/v1/node-updates/:id/info", get(info))
        .route(
            "/api/v1/node-updates/:id/certificate",
            get(certificate).post(confirm_certificate),
        )
        .route(
            "/api/v1/node-updates/:id/image",
            post(image).layer(DefaultBodyLimit::max(BODY_LIMIT)),
        )
        .route("/api/v1/node-updates/:id/send", post(send))
}

impl From<UpdateError> for ApiError {
    fn from(e: UpdateError) -> Self {
        let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let refusal = ApiError::new(status, e.code(), e.detail());
        match e {
            UpdateError::CertificateChanged(shown) => refusal.showing(shown),
            _ => refusal,
        }
    }
}

fn on(s: &Shared) -> Result<(), ApiError> {
    if s.policy.get().node_update_enabled {
        Ok(())
    } else {
        Err(UpdateError::Off.into())
    }
}

fn admin(who: &Identity) -> Result<(), ApiError> {
    crate::api::need(who, Role::Admin)?;
    crate::api::need_scope(who, "machines:manage")
}

/// An administrator who logged in, not a token of a program.
fn person(who: &Identity) -> Result<(), ApiError> {
    admin(who)?;
    if who.is_token {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "forbidden",
            "only a person who is an administrator updates the firmware of a node: log in",
        ));
    }
    Ok(())
}

/// What is shown of a node: never its key.
fn view(t: &Target) -> Value {
    json!({
        "id": t.id, "name": t.name, "kind": t.kind, "board": t.board, "address": t.address,
        "machine": t.machine, "added_by": t.added_by, "added_at": t.added_at,
        "scheme": t.scheme, "certificate_sha256": t.certificate, "certificate_confirmed": t.certificate.is_some(),
        "certificate_changed": t.certificate_changed,
    })
}

async fn list(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    admin(&who)?;
    Ok(axum::Json(json!({
        "enabled": s.policy.get().node_update_enabled,
        "nodes": s.node_updates.list().iter().map(view).collect::<Vec<_>>(),
        "kinds": nu::KINDS.iter().map(|(k, _)| *k).collect::<Vec<_>>(),
        "boards": nu::BOARDS,
        "max_image_bytes": nu::MAX_IMAGE,
        "evidence": "simulator",
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewTarget {
    #[serde(default)]
    id: String,
    name: String,
    kind: String,
    board: String,
    address: String,
    machine: String,
    /// `http` (when it is not sent) or `https`.
    #[serde(default)]
    scheme: Option<String>,
    /// The password of the login, typed again, and the code of the second step when it is on.
    #[serde(default)]
    account_password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

fn machine_exists(s: &Shared, machine: &str) -> bool {
    let drill = s.machines.locked().get(machine).is_some();
    drill || s.work_find(machine).is_some()
}

async fn add(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewTarget>,
) -> Result<(StatusCode, axum::Json<Value>), ApiError> {
    person(&who)?;
    on(&s)?;
    if !machine_exists(&s, &b.machine) {
        return Err(
            UpdateError::Bad("the machine of a node is a machine of this server".into()).into(),
        );
    }
    // a new node gets a key that lets it be written: the person proves again who they are
    let ip = crate::api::client_ip(&s, peer, &headers);
    crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    let t = s.node_updates.add(Target {
        id: b.id,
        name: b.name,
        kind: b.kind,
        board: b.board,
        address: b.address,
        scheme: b.scheme.unwrap_or_else(|| "http".into()),
        certificate: None,
        certificate_changed: None,
        machine: b.machine,
        key: String::new(),
        added_by: who.name.clone(),
        added_at: crate::jobs::now(),
    })?;
    crate::api::note(
        &s,
        "node_update_add",
        &who,
        &[("node", &t.id), ("kind", &t.kind), ("machine", &t.machine)],
    );
    // over HTTPS the certificate is read now, for the person to confirm; a node that does not answer yet is read later
    let shown = if t.scheme == "https" {
        nu::shown_certificate(&t).await.ok()
    } else {
        None
    };
    // the only answer that carries the key: it is pasted at the panel of the node
    Ok((
        StatusCode::CREATED,
        axum::Json(json!({ "node": view(&t), "key": t.key, "certificate_shown": shown })),
    ))
}

async fn remove(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    admin(&who)?;
    s.node_updates.remove(&id)?;
    crate::api::note(&s, "node_update_revoke", &who, &[("node", &id)]);
    Ok(axum::Json(json!({ "ok": true })))
}

fn target(s: &Shared, id: &str) -> Result<Target, UpdateError> {
    s.node_updates.get(id).ok_or(UpdateError::Unknown)
}

/// Writes the warning of another certificate in the list of nodes and in the audit, and tells the administrators, once for each change.
fn certificate_changed(s: &Shared, who: &Identity, t: &Target, shown: &str) {
    if s.node_updates.certificate_shown(&t.id, Some(shown)) {
        crate::api::note(
            s,
            "node_update_certificate_changed",
            who,
            &[("node", &t.id), ("sha256", shown)],
        );
        notify_certificate_changed(s, t);
    }
}

/// The notice for the administrators (the list of notifications, the stream and the phones): which node, never a key, an address or a fingerprint.
fn notify_certificate_changed(s: &Shared, t: &Target) {
    let kind = "node.certificate_changed";
    let title = "The certificate of a node changed";
    let data = json!({"node": t.id, "name": t.name, "machine": t.machine});
    let owner = Some(crate::work::ADMINS_ONLY.to_string());
    let id = s.work.notes.locked().add(kind, title, owner, data.clone());
    s.feed.publish(
        FeedEvent::new(
            "notification",
            Visibility::Owner(crate::work::ADMINS_ONLY.to_string()),
            json!({ "id": id, "kind": kind, "title": title, "data": data }),
        )
        .machine(&t.machine),
    );
    // for the phones (src/push.rs); the websocket carries it to everybody, so it names no node
    s.publish(json!({ "type": "node_certificate_changed" }));
}

/// Asks a node what it runs; over HTTPS, keeps or lifts the warning about its certificate.
async fn ask(s: &Shared, who: &Identity, t: &Target) -> Result<Info, UpdateError> {
    let answer = nu::ask(t).await;
    match &answer {
        Ok(_) => {
            s.node_updates.certificate_shown(&t.id, None);
        }
        Err(UpdateError::CertificateChanged(shown)) => certificate_changed(s, who, t, shown),
        Err(_) => {}
    }
    answer
}

/// The certificate a node reached over HTTPS shows now, next to the confirmed one.
fn https_target(s: &Shared, id: &str) -> Result<Target, UpdateError> {
    let t = target(s, id)?;
    if t.scheme != "https" {
        return Err(UpdateError::Bad(
            "this node is reached over plain HTTP: it has no certificate to confirm".into(),
        ));
    }
    Ok(t)
}

async fn certificate(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    admin(&who)?;
    on(&s)?;
    let t = https_target(&s, &id)?;
    let shown = nu::shown_certificate(&t).await?;
    match &t.certificate {
        Some(pinned) if *pinned != shown => certificate_changed(&s, &who, &t, &shown),
        _ => {
            s.node_updates.certificate_shown(&t.id, None);
        }
    }
    Ok(axum::Json(json!({
        "node": t.id, "shown_sha256": shown, "certificate_sha256": t.certificate,
        "certificate_confirmed": t.certificate.is_some(),
        "matches": t.certificate.as_ref().map(|pinned| *pinned == shown),
    })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConfirmCertificate {
    /// The fingerprint the person looked at.
    sha256: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    account_password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// Pins the certificate of a node, once: the person compared its fingerprint with the one of the panel of the node.
async fn confirm_certificate(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<ConfirmCertificate>,
) -> ApiResult {
    person(&who)?;
    on(&s)?;
    https_target(&s, &id)?;
    if !b.confirm {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "confirm_required",
            "send confirm: true to trust this certificate",
        ));
    }
    let ip = crate::api::client_ip(&s, peer, &headers);
    crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    let t = https_target(&s, &id)?;
    let shown = nu::shown_certificate(&t).await?;
    if let Some(pinned) = t.certificate.as_deref().filter(|p| *p != shown) {
        certificate_changed(&s, &who, &t, &shown);
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "node_certificate_changed",
            format!("the node shows another certificate ({shown}) than the confirmed one ({pinned}): revoke the node and register it again if the change is yours"),
        )
        .showing(shown.clone()));
    }
    if crate::bambu::normalize_fingerprint(&b.sha256).as_deref() != Some(shown.as_str()) {
        return Err(UpdateError::CertificateChanged(shown).into());
    }
    s.node_updates.confirm_certificate(&t.id, &shown)?;
    crate::api::note(
        &s,
        "node_update_certificate_confirmed",
        &who,
        &[("node", &t.id), ("sha256", &shown)],
    );
    Ok(axum::Json(json!({ "node": view(&target(&s, &id)?) })))
}

async fn info(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    admin(&who)?;
    on(&s)?;
    let t = target(&s, &id)?;
    let i = ask(&s, &who, &t).await?;
    Ok(axum::Json(json!({
        "node": view(&target(&s, &id)?), "version": i.version, "board": i.board, "product": i.product, "enabled": i.enabled,
    })))
}

/// The node is the one that was registered, takes updates and runs something older than the image.
fn fits(t: &Target, i: &Info, facts: &nu::ImageFacts) -> Result<(), UpdateError> {
    let wrong = |why: &str| Err(UpdateError::WrongNode(why.to_string()));
    let product = nu::KINDS
        .iter()
        .find(|(k, _)| *k == t.kind)
        .map_or("", |(_, p)| *p);
    if facts.project != product {
        return wrong("the image is of another firmware than the one of this kind of node");
    }
    if facts.board != t.board {
        return wrong("the image is for another board than the one of this node");
    }
    if i.product != product || i.board != t.board {
        return wrong(
            "the node at this address is not the one that was registered (other firmware or board)",
        );
    }
    if !i.enabled {
        return Err(UpdateError::Disabled);
    }
    use crate::node_versions::numbers;
    match (numbers(&facts.version), numbers(&i.version)) {
        (Some(new), Some(old)) if new > old => Ok(()),
        _ => Err(UpdateError::NotNewer),
    }
}

/// The machine is there, is not running anything and no job or controller of it is busy.
fn idle(s: &Shared, machine: &str) -> Result<(), UpdateError> {
    if !machine_exists(s, machine) {
        return Err(UpdateError::Bad(
            "the machine of this node no longer exists".into(),
        ));
    }
    let drill = s.jobs.locked().active_on(machine).is_some();
    let queue = s.work.jobs.locked().active_on(machine).is_some();
    let plugin = s.work_find(machine).is_some_and(|p| {
        p.machines(s)
            .iter()
            .any(|m| m.id == machine && m.state != "idle")
    });
    if drill || queue || plugin {
        return Err(UpdateError::MachineBusy);
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewImage {
    /// The application image of the release, in base64.
    image: String,
    /// The text of its `.sig` file.
    signature: String,
}

/// Checks an image for a node and keeps it for the confirmation; nothing is sent to the node.
async fn image(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<NewImage>,
) -> ApiResult {
    person(&who)?;
    on(&s)?;
    let t = target(&s, &id)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&b.image)
        .map_err(|_| UpdateError::BadImage("the image is not base64".into()))?;
    let key = s.node_updates.release_key();
    let facts = nu::inspect_image(&bytes)?;
    if !nu::signed_by(&b.signature, &bytes, &key) {
        crate::api::note(
            &s,
            "node_update_refused",
            &who,
            &[("node", &t.id), ("why", UpdateError::Unsigned.code())],
        );
        return Err(UpdateError::Unsigned.into());
    }
    idle(&s, &t.machine)?;
    let i = ask(&s, &who, &t).await?;
    if let Err(e) = fits(&t, &i, &facts) {
        crate::api::note(
            &s,
            "node_update_refused",
            &who,
            &[("node", &t.id), ("why", e.code())],
        );
        return Err(e.into());
    }
    let sha256 = hex::encode(Sha256::digest(&bytes));
    let answer = json!({
        "node": t.id, "sha256": sha256, "version": facts.version, "from_version": i.version,
        "board": facts.board, "bytes": bytes.len(), "expires_in_s": nu::STAGED_FOR.as_secs(),
    });
    crate::api::note(
        &s,
        "node_update_checked",
        &who,
        &[
            ("node", &t.id),
            ("version", &facts.version),
            ("sha256", &sha256),
        ],
    );
    s.node_updates.stage(Staged {
        node: t.id,
        by: who.name.clone(),
        sha256,
        facts,
        image: Arc::new(bytes),
        signature: b.signature,
        at: Instant::now(),
    });
    Ok(axum::Json(answer))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirm {
    /// The hash of the image the person looked at.
    sha256: String,
    #[serde(default)]
    confirm: bool,
    #[serde(default)]
    account_password: Option<String>,
    #[serde(default)]
    code: Option<String>,
}

/// Sends the checked image to the node, after the person confirmed this very one.
async fn send(
    State(s): State<Shared>,
    peer: Option<ConnectInfo<SocketAddr>>,
    headers: HeaderMap,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<Confirm>,
) -> ApiResult {
    person(&who)?;
    on(&s)?;
    if !b.confirm {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "confirm_required",
            "send confirm: true to update the node: it restarts",
        ));
    }
    // as an action on an account: the person proves again who they are
    let ip = crate::api::client_ip(&s, peer, &headers);
    crate::api_totp::confirm_identity(&s, &who, ip, b.account_password, b.code).await?;
    // a task of its own: a client that goes away neither cuts the upload nor leaves it out of the audit
    let task = tokio::spawn(async move {
        let t = target(&s, &id)?;
        let staged = s.node_updates.staged(&id, &who.name, &b.sha256)?;
        let _held = s.node_updates.hold(&t.machine)?;
        // looked at with the machine held: nothing starts from here to the end
        idle(&s, &t.machine)?;
        let i = ask(&s, &who, &t).await?;
        fits(&t, &i, &staged.facts)?;
        on(&s).map_err(|_| UpdateError::Off)?;
        s.node_updates.unstage();
        crate::api::note(
            &s,
            "node_update_send",
            &who,
            &[
                ("node", &t.id),
                ("version", &staged.facts.version),
                ("sha256", &staged.sha256),
            ],
        );
        let outcome = nu::upload(&t, &i, &staged).await;
        if let Err(UpdateError::CertificateChanged(shown)) = &outcome {
            certificate_changed(&s, &who, &t, shown);
        }
        let why = outcome.as_ref().err().map_or("ok", UpdateError::code);
        crate::api::note(
            &s,
            "node_update_result",
            &who,
            &[("node", &t.id), ("result", why)],
        );
        outcome?;
        Ok::<Value, UpdateError>(json!({
            "ok": true, "node": t.id, "from_version": i.version, "version": staged.facts.version, "state": "restarting",
        }))
    });
    match task.await {
        Ok(outcome) => Ok(axum::Json(outcome?)),
        Err(_) => Err(UpdateError::Io.into()),
    }
}
