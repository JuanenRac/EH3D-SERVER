// =============================================================================
// EH3D-SERVER - src/api_projects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The interface of the projects and of the sharing, under `/api/v1/projects` and `/api/v1/artifacts/:id/shares`. A project is seen by its owner, by the administrators and by
//! the people it was shared with; for anybody else it does not exist (`404 unknown_project`). Sharing is explicit, one person at a time, and is the owner's.

use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::Router;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiJson, ApiResult, Authed, Shared};
use crate::artifacts::ArtifactError;
use crate::auth::{display_owner, Identity, Role};
use crate::projects::{Access, ProjectBook, ProjectError, ProjectRecord, Share};
use crate::state::Audience;
use crate::sync::Locked;

pub fn routes() -> Router<Shared> {
    Router::new()
        .route("/api/v1/projects", get(list_projects).post(create_project))
        .route(
            "/api/v1/projects/:id",
            get(get_project).delete(delete_project),
        )
        .route("/api/v1/projects/:id/purge", post(purge_project))
        .route("/api/v1/projects/:id/revisions", post(add_revision))
        .route(
            "/api/v1/projects/:id/revisions/:number/withdraw",
            post(withdraw_revision),
        )
        .route(
            "/api/v1/projects/:id/revisions/:number/restore",
            post(restore_revision),
        )
        .route("/api/v1/projects/:id/shares", post(share_project))
        .route("/api/v1/projects/:id/shares/:who", delete(unshare_project))
        .route(
            "/api/v1/artifacts/:id/shares",
            get(list_artifact_shares).post(share_artifact),
        )
        .route(
            "/api/v1/artifacts/:id/shares/:who",
            delete(unshare_artifact),
        )
}

impl From<ProjectError> for ApiError {
    fn from(e: ProjectError) -> Self {
        let status = StatusCode::from_u16(e.status()).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        ApiError::new(status, e.code(), e.detail())
    }
}

fn manager(p: &ProjectRecord, who: &Identity) -> bool {
    who.role == Role::Admin || p.owner == who.owner()
}

/// Everybody who should hear about the project: its owner and those it is shared with.
fn audience(p: &ProjectRecord) -> Audience {
    Audience::of_all(std::iter::once(p.owner.clone()).chain(p.shares.iter().map(|s| s.who.clone())))
}

/// Runs `work` on the projects away from the async threads: every change writes the whole `projects.json` with the book locked.
async fn with_book<T: Send + 'static>(
    s: &Shared,
    work: impl FnOnce(&mut ProjectBook) -> Result<T, ApiError> + Send + 'static,
) -> Result<T, ApiError> {
    let s = s.clone();
    tokio::task::spawn_blocking(move || work(&mut s.projects.book.locked()))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::INTERNAL_SERVER_ERROR,
                "internal",
                "the project task failed",
            )
        })?
}

/// The page of the list: without `limit` it is the whole list, as before.
#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    offset: usize,
    /// Show the withdrawn revisions too.
    #[serde(default)]
    withdrawn: bool,
}

/// What `GET /projects/:id` may be asked for.
#[derive(Deserialize)]
struct Shown {
    #[serde(default)]
    withdrawn: bool,
}

/// The most projects one page may ask for.
const MAX_PAGE: usize = 500;

async fn list_projects(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Query(page): Query<Page>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "projects:read")?;
    let book = s.projects.book.locked();
    let list: Vec<Value> = book
        .list()
        .iter()
        .rev()
        .filter(|p| p.access_of(&who).is_some())
        .skip(page.offset)
        .take(page.limit.map_or(usize::MAX, |n| n.clamp(1, MAX_PAGE)))
        .map(|p| p.view(manager(p, &who), page.withdrawn))
        .collect();
    Ok(axum::Json(Value::Array(list)))
}

async fn get_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    Query(shown): Query<Shown>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "projects:read")?;
    let book = s.projects.book.locked();
    let p = book.visible(&id, &who)?;
    Ok(axum::Json(p.view(manager(p, &who), shown.withdrawn)))
}

#[derive(Deserialize)]
struct NewProject {
    name: String,
}

async fn create_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    ApiJson(b): ApiJson<NewProject>,
) -> Result<(StatusCode, axum::Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    let owner = who.clone();
    let p = with_book(&s, move |book| Ok(book.create(&owner, &b.name)?)).await?;
    crate::api::note(&s, "project_create", &who, &[("project", &p.id)]);
    s.publish_scoped(
        audience(&p),
        json!({ "type": "project", "project": p.view(false, false) }),
    );
    Ok((StatusCode::CREATED, axum::Json(p.view(true, false))))
}

async fn delete_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    let (asker, wanted) = (who.clone(), id.clone());
    let people = with_book(&s, move |book| {
        let people = book.visible(&wanted, &asker).map(audience)?;
        book.soft_delete(&asker, &wanted)?;
        Ok(people)
    })
    .await?;
    crate::api::note(&s, "project_delete", &who, &[("project", &id)]);
    s.publish_scoped(people, json!({ "type": "project_removed", "id": id }));
    Ok(axum::Json(json!({ "ok": true })))
}

async fn purge_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Admin)?;
    crate::api::need_scope(&who, "projects:write")?;
    let wanted = id.clone();
    with_book(&s, move |book| Ok(book.purge(&wanted)?)).await?;
    crate::api::note(&s, "project_purge", &who, &[("project", &id)]);
    Ok(axum::Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct NewRevision {
    artifact_id: String,
    /// The revision this one follows: 0 for the first.
    #[serde(default)]
    parent: u64,
}

async fn add_revision(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<NewRevision>,
) -> Result<(StatusCode, axum::Json<Value>), ApiError> {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    // the artifact has to be one the caller sees (the store is looked at before the projects: the order of the locks)
    let (owns, made_for_it, origin) = s
        .artifacts
        .store
        .locked()
        .get(&b.artifact_id)
        .filter(|r| s.artifact_visible(r, &who))
        .map(|r| {
            (
                artifact_manager(r, &who),
                r.origin.project.as_deref() == Some(id.as_str()),
                r.origin.project.clone().zip(r.origin.revision),
            )
        })
        .ok_or(ProjectError::UnknownArtifact)?;
    let (asker, wanted, artifact) = (who.clone(), id.clone(), b.artifact_id.clone());
    let (revision, people) = with_book(&s, move |book| {
        // a revision shows the artifact to everybody who sees the project: only its owner or an administrator may do that, unless the project shows it already
        let project = book.visible(&wanted, &asker)?;
        if project.access_of(&asker) == Some(Access::Write)
            && !owns
            && !made_for_it
            && !project
                .revisions
                .iter()
                .any(|r| r.artifact_id == artifact)
        {
            return Err(ApiError::new(
                StatusCode::FORBIDDEN,
                "forbidden",
                "only the owner of an artifact or an administrator may add it to a project: it was shared with you for reading",
            ));
        }
        // a file made for a withdrawn revision is as withdrawn as the file of the revision
        let origin = origin.as_ref().map(|(p, n)| (p.as_str(), *n));
        if project.access_of(&asker) == Some(Access::Write)
            && book.artifact_withdrawn(&artifact, origin)
        {
            return Err(ProjectError::RevisionWithdrawn.into());
        }
        let revision = book.add_revision(&asker, &wanted, &artifact, b.parent)?;
        let people = book
            .get(&wanted)
            .map(audience)
            .ok_or(ProjectError::Unknown)?;
        Ok((revision, people))
    })
    .await?;
    crate::api::note(
        &s,
        "project_revision",
        &who,
        &[("project", &id), ("artifact", &b.artifact_id)],
    );
    s.publish_scoped(
        people,
        json!({ "type": "revision", "project": id, "revision": revision.view() }),
    );
    Ok((StatusCode::CREATED, axum::Json(revision.view())))
}

async fn withdraw_revision(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((id, number)): Path<(String, u64)>,
) -> ApiResult {
    set_withdrawn(s, who, id, number, true).await
}

async fn restore_revision(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((id, number)): Path<(String, u64)>,
) -> ApiResult {
    set_withdrawn(s, who, id, number, false).await
}

/// Marks or unmarks a revision; only a change is audited and told.
async fn set_withdrawn(
    s: Shared,
    who: Identity,
    id: String,
    number: u64,
    withdraw: bool,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    let (asker, wanted) = (who.clone(), id.clone());
    let (revision, project, changed) = with_book(&s, move |book| {
        let (revision, changed) = book.set_withdrawn(&asker, &wanted, number, withdraw)?;
        let project = book.get(&wanted).cloned().ok_or(ProjectError::Unknown)?;
        Ok((revision, project, changed))
    })
    .await?;
    if changed {
        let event = if withdraw {
            "revision_withdraw"
        } else {
            "revision_restore"
        };
        let n = number.to_string();
        crate::api::note(&s, event, &who, &[("project", &id), ("revision", &n)]);
        s.publish_scoped(
            audience(&project),
            json!({ "type": "project", "project": project.view(false, false) }),
        );
    }
    Ok(axum::Json(revision.view()))
}

/// Who a share is for: a user by name, or a program's token by id.
#[derive(Deserialize)]
struct ShareBody {
    #[serde(default)]
    user: Option<String>,
    #[serde(default)]
    token: Option<String>,
    access: Access,
}

/// The owner key of the person named, which has to exist.
fn target_of(s: &Shared, b: &ShareBody) -> Result<String, ApiError> {
    match (&b.user, &b.token) {
        (Some(name), None) => s
            .auth
            .locked()
            .owner_key_of(name)
            .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "unknown_user", "")),
        (None, Some(id)) => {
            let known = s.auth.locked().tokens().iter().any(|t| &t.id == id);
            if known {
                Ok(format!("token:{id}"))
            } else {
                Err(ApiError::new(StatusCode::NOT_FOUND, "unknown_token", ""))
            }
        }
        _ => Err(ProjectError::BadShare("give either user or token").into()),
    }
}

fn sharing_on(s: &Shared) -> Result<(), ApiError> {
    if s.projects.shares_enabled {
        Ok(())
    } else {
        Err(ProjectError::SharesOff.into())
    }
}

async fn share_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<ShareBody>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    sharing_on(&s)?;
    // who cannot see the project is told it is not there, before anything is said about the people
    s.projects.book.locked().visible(&id, &who)?;
    let target = target_of(&s, &b)?;
    let (asker, wanted, to, access) = (who.clone(), id.clone(), target.clone(), b.access);
    let (project, people) = with_book(&s, move |book| {
        // someone who cannot see the project hears nothing about its sharing
        book.visible(&wanted, &asker)?;
        book.share(&asker, &wanted, &to, access)?;
        let p = book.get(&wanted).cloned().ok_or(ProjectError::Unknown)?;
        let people = audience(&p);
        Ok((p, people))
    })
    .await?;
    crate::api::note(
        &s,
        "project_share",
        &who,
        &[("project", &id), ("with", display_owner(&target))],
    );
    s.publish_scoped(
        people,
        json!({ "type": "project", "project": project.view(false, false) }),
    );
    Ok(axum::Json(project.view(true, false)))
}

async fn unshare_project(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((id, target)): Path<(String, String)>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "projects:write")?;
    let (asker, wanted, from) = (who.clone(), id.clone(), target.clone());
    let (project, lost) = with_book(&s, move |book| {
        let before = book.visible(&wanted, &asker)?.shares.clone();
        book.unshare(&asker, &wanted, &from)?;
        let lost: Vec<String> = before
            .into_iter()
            .filter(|x| x.is_for(&from))
            .map(|x| x.who)
            .collect();
        let project = book.get(&wanted).cloned().ok_or(ProjectError::Unknown)?;
        Ok((project, lost))
    })
    .await?;
    crate::api::note(
        &s,
        "project_unshare",
        &who,
        &[("project", &id), ("with", display_owner(&target))],
    );
    // the one who lost it is told, and so is whoever still sees it
    s.publish_scoped(
        Audience::of_all(lost),
        json!({ "type": "project_removed", "id": id }),
    );
    s.publish_scoped(
        audience(&project),
        json!({ "type": "project", "project": project.view(false, false) }),
    );
    Ok(axum::Json(project.view(true, false)))
}

// ---- the sharing of an artifact

fn artifact_manager(r: &crate::artifacts::ArtifactRecord, who: &Identity) -> bool {
    who.role == Role::Admin || r.owner == who.owner()
}

async fn list_artifact_shares(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "artifacts:read")?;
    let store = s.artifacts.store.locked();
    let r = store
        .get(&id)
        .filter(|r| s.artifact_visible(r, &who))
        .ok_or(ArtifactError::Unknown)?;
    if !artifact_manager(r, &who) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", ""));
    }
    let shares: Vec<Value> = r.shares.iter().map(Share::view).collect();
    Ok(axum::Json(json!({ "shares": shares })))
}

async fn share_artifact(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path(id): Path<String>,
    ApiJson(b): ApiJson<ShareBody>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "artifacts:write")?;
    sharing_on(&s)?;
    if b.access != Access::Read {
        return Err(ProjectError::BadShare("an artifact is shared for reading only").into());
    }
    let target = target_of(&s, &b)?;
    let mut store = s.artifacts.store.locked();
    let seen = store.get(&id).is_some_and(|r| s.artifact_visible(r, &who));
    if !seen {
        return Err(ArtifactError::Unknown.into());
    }
    let owner = store.get(&id).map(|r| artifact_manager(r, &who));
    if owner != Some(true) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", ""));
    }
    let record = store.get_mut(&id).ok_or(ArtifactError::Unknown)?;
    if target == record.owner {
        return Err(ProjectError::BadShare("the owner has it already").into());
    }
    let before = record.shares.clone();
    // a share left by an earlier user with this name gives nobody anything: it goes
    record
        .shares
        .retain(|x| x.who == target || display_owner(&x.who) != display_owner(&target));
    if !record.shares.iter().any(|x| x.who == target) {
        record.shares.push(Share {
            who: target.clone(),
            access: Access::Read,
        });
    }
    if let Err(e) = store.save() {
        if let Some(record) = store.get_mut(&id) {
            record.shares = before;
        }
        return Err(e.into());
    }
    drop(store);
    crate::api::note(
        &s,
        "artifact_share",
        &who,
        &[("artifact", &id), ("with", display_owner(&target))],
    );
    Ok(axum::Json(json!({ "ok": true })))
}

async fn unshare_artifact(
    State(s): State<Shared>,
    Authed(who, _): Authed,
    Path((id, target)): Path<(String, String)>,
) -> ApiResult {
    crate::api::need(&who, Role::Operator)?;
    crate::api::need_scope(&who, "artifacts:write")?;
    let mut store = s.artifacts.store.locked();
    let seen = store.get(&id).is_some_and(|r| s.artifact_visible(r, &who));
    if !seen {
        return Err(ArtifactError::Unknown.into());
    }
    if store.get(&id).map(|r| artifact_manager(r, &who)) != Some(true) {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden", ""));
    }
    let record = store.get_mut(&id).ok_or(ArtifactError::Unknown)?;
    let before = record.shares.clone();
    record.shares.retain(|x| !x.is_for(&target));
    if record.shares.len() == before.len() {
        return Err(ArtifactError::Unknown.into());
    }
    if let Err(e) = store.save() {
        if let Some(record) = store.get_mut(&id) {
            record.shares = before;
        }
        return Err(e.into());
    }
    drop(store);
    crate::api::note(
        &s,
        "artifact_unshare",
        &who,
        &[("artifact", &id), ("with", display_owner(&target))],
    );
    Ok(axum::Json(json!({ "ok": true })))
}
