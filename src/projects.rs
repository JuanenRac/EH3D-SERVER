// =============================================================================
// EH3D-SERVER - src/projects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Projects, their revisions and who they are shared with.
//!
//! A project is a name, an owner and a line of **revisions**; each revision points to an artifact (the file of the design at that moment). The server keeps the file as it is
//! (the `.phoenixproj` or `.eh3dproj` is an opaque artifact to it) and never needs to understand it. A program never needs the server to open, edit and save a local project.
//!
//! **Who sees a project.** Its owner, the administrators and the people it was shared with, explicitly, one by one: with `read` they see the project and the artifacts of its
//! revisions, with `write` they may also add revisions. Nothing is shared by default, and a project that is not visible does not exist for the caller (`404 unknown_project`).
//! The sharing is the owner's (or an administrator's): a person it was shared with cannot share it on.
//!
//! **Two people saving at once.** A revision says which revision it follows (`parent`, 0 for the first); the server accepts it only when that is still the last one
//! (`409 stale_parent` otherwise), so one of two concurrent saves wins and the other is told to look at what changed.
//!
//! **Withdrawing a revision.** The owner (or an administrator) may withdraw a revision: its file is kept, the revision is marked with who and when, it is left out of the
//! project unless asked for, and nothing new may be made from it. It can be restored. The `head` of a project is the last revision that is not withdrawn, and the next one
//! follows it; numbers are never used twice.
//!
//! **Deleting.** Deleting a project hides it and keeps its revisions until an administrator purges it, which is audited.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::auth::{display_owner, Identity, Role};
use crate::jobs::now;
use crate::store;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
}

/// The most the book holds. Every change writes all of it to disk, so it is kept small; what was deleted counts until an administrator purges it.
#[derive(Clone, Copy, Debug)]
pub struct BookLimits {
    pub projects_per_owner: usize,
    pub projects: usize,
    pub revisions_per_project: usize,
    pub shares_per_project: usize,
}

impl Default for BookLimits {
    fn default() -> BookLimits {
        BookLimits {
            projects_per_owner: 1_000,
            projects: 10_000,
            revisions_per_project: 10_000,
            shares_per_project: 200,
        }
    }
}

/// One person (a user, or a program's token) the owner shared something with.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Share {
    /// The owner key of the person (`Identity::owner`): the identifier of a user, or `token:<id>`.
    pub who: String,
    pub access: Access,
}

impl Share {
    /// The share as the API shows it: the name, never the identifier.
    pub fn view(&self) -> Value {
        json!({ "who": display_owner(&self.who), "access": self.access })
    }

    /// Whether `target`, an owner key or what is shown for one, names this share.
    pub fn is_for(&self, target: &str) -> bool {
        self.who == target || display_owner(&self.who) == target
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Revision {
    /// 1 for the first, then up by one.
    pub number: u64,
    pub artifact_id: String,
    pub by: String,
    pub at: u64,
    /// Set while the revision is withdrawn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub withdrawn: Option<Withdrawal>,
}

/// Who withdrew a revision, and when.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Withdrawal {
    pub by: String,
    pub at: u64,
}

impl Revision {
    /// The revision as the API shows it.
    pub fn view(&self) -> Value {
        let mut v = json!({
            "number": self.number, "artifact_id": self.artifact_id, "by": display_owner(&self.by), "at": self.at,
        });
        if let Some(w) = &self.withdrawn {
            v["withdrawn"] = json!({ "by": display_owner(&w.by), "at": w.at });
        }
        v
    }
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ProjectRecord {
    pub id: String,
    pub name: String,
    pub owner: String,
    pub created: u64,
    pub revisions: Vec<Revision>,
    pub shares: Vec<Share>,
    /// Hidden until an administrator purges it.
    #[serde(default)]
    pub deleted: bool,
}

impl ProjectRecord {
    /// What `who` may do with the project, if it may see it at all.
    pub fn access_of(&self, who: &Identity) -> Option<Access> {
        if self.deleted && who.role != Role::Admin {
            return None;
        }
        if who.role == Role::Admin || self.owner == who.owner() {
            return Some(Access::Write);
        }
        self.shares
            .iter()
            .find(|s| s.who == who.owner())
            .map(|s| s.access)
    }

    /// The last revision in force (not withdrawn), 0 when there is none: the one the next revision follows.
    pub fn head(&self) -> u64 {
        self.revisions
            .iter()
            .rev()
            .find(|r| r.withdrawn.is_none())
            .map_or(0, |r| r.number)
    }

    /// The project as the API shows it; the list of shares only to those who manage it, the withdrawn revisions only when asked for.
    pub fn view(&self, manager: bool, withdrawn: bool) -> Value {
        let mut v = json!({
            "id": self.id, "name": self.name, "owner": display_owner(&self.owner), "created": self.created,
            "head": self.head(),
            "revisions": self.revisions.iter().filter(|r| withdrawn || r.withdrawn.is_none()).map(Revision::view).collect::<Vec<_>>(),
            "withdrawn_count": self.revisions.iter().filter(|r| r.withdrawn.is_some()).count(),
            "deleted": self.deleted,
        });
        if manager {
            v["shares"] = self.shares.iter().map(Share::view).collect();
        }
        v
    }
}

#[derive(Debug, PartialEq)]
pub enum ProjectError {
    BadName,
    Unknown,
    StaleParent,
    BadShare(&'static str),
    SharesOff,
    UnknownArtifact,
    UnknownRevision,
    /// The file belongs to a withdrawn revision only.
    RevisionWithdrawn,
    /// The project is seen by the caller, who may not do this to it.
    ReadOnly,
    /// The book, the owner or the project holds as many as it may.
    Full,
    Storage,
}

impl ProjectError {
    pub fn code(&self) -> &'static str {
        match self {
            ProjectError::BadName => "bad_name",
            ProjectError::Unknown => "unknown_project",
            ProjectError::StaleParent => "stale_parent",
            ProjectError::BadShare(_) => "bad_share",
            ProjectError::SharesOff => "shares_off",
            ProjectError::UnknownArtifact => "unknown_artifact",
            ProjectError::UnknownRevision => "unknown_revision",
            ProjectError::RevisionWithdrawn => "revision_withdrawn",
            ProjectError::ReadOnly => "forbidden",
            ProjectError::Full => "project_quota",
            ProjectError::Storage => "storage",
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            ProjectError::BadName | ProjectError::BadShare(_) => 422,
            ProjectError::Unknown
            | ProjectError::UnknownArtifact
            | ProjectError::UnknownRevision => 404,
            ProjectError::StaleParent | ProjectError::RevisionWithdrawn => 409,
            ProjectError::SharesOff => 501,
            ProjectError::ReadOnly => 403,
            ProjectError::Full => 507,
            ProjectError::Storage => 500,
        }
    }

    pub fn detail(&self) -> String {
        match self {
            ProjectError::BadShare(why) => (*why).to_string(),
            ProjectError::Full => {
                "there are as many projects, revisions or shares as the server keeps: an administrator can purge deleted projects".into()
            }
            _ => String::new(),
        }
    }
}

pub struct ProjectBook {
    path: PathBuf,
    projects: Vec<ProjectRecord>,
    pub limits: BookLimits,
}

impl ProjectBook {
    pub fn open(dir: &Path) -> io::Result<ProjectBook> {
        let path = dir.join("projects.json");
        let projects = store::read_json(&path)?.unwrap_or_default();
        Ok(ProjectBook {
            path,
            projects,
            limits: BookLimits::default(),
        })
    }

    fn save(&self) -> Result<(), ProjectError> {
        store::write_json(&self.path, &self.projects).map_err(|_| ProjectError::Storage)
    }

    pub fn list(&self) -> &[ProjectRecord] {
        &self.projects
    }

    pub fn get(&self, id: &str) -> Option<&ProjectRecord> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// The project, if `who` may see it; for anybody else it is as if there were none.
    pub fn visible(&self, id: &str, who: &Identity) -> Result<&ProjectRecord, ProjectError> {
        self.get(id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)
    }

    pub fn create(&mut self, who: &Identity, name: &str) -> Result<ProjectRecord, ProjectError> {
        if name.trim().is_empty() || name.chars().count() > 80 || name.chars().any(char::is_control)
        {
            return Err(ProjectError::BadName);
        }
        let owner = who.owner();
        if self.projects.len() >= self.limits.projects
            || self.projects.iter().filter(|p| p.owner == owner).count()
                >= self.limits.projects_per_owner
        {
            return Err(ProjectError::Full);
        }
        let record = ProjectRecord {
            id: crate::ids::new(crate::ids::Kind::Project),
            name: name.to_string(),
            owner: who.owner(),
            created: now(),
            revisions: Vec::new(),
            shares: Vec::new(),
            deleted: false,
        };
        self.projects.push(record.clone());
        if let Err(e) = self.save() {
            self.projects.pop();
            return Err(e);
        }
        Ok(record)
    }

    /// Adds a revision that follows `parent`; the caller needs `write` access, and the artifact is checked by the caller.
    pub fn add_revision(
        &mut self,
        who: &Identity,
        id: &str,
        artifact_id: &str,
        parent: u64,
    ) -> Result<Revision, ProjectError> {
        let withdrawn = self.artifact_withdrawn(artifact_id, None);
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)?;
        // someone who can only read sees the project and may not write to it
        if project.access_of(who) != Some(Access::Write) {
            return Err(ProjectError::ReadOnly);
        }
        if project.head() != parent {
            return Err(ProjectError::StaleParent);
        }
        if withdrawn {
            return Err(ProjectError::RevisionWithdrawn);
        }
        if project.revisions.len() >= self.limits.revisions_per_project {
            return Err(ProjectError::Full);
        }
        let revision = Revision {
            number: project.revisions.last().map_or(0, |r| r.number) + 1,
            artifact_id: artifact_id.to_string(),
            by: who.owner(),
            at: now(),
            withdrawn: None,
        };
        project.revisions.push(revision.clone());
        if let Err(e) = self.save() {
            if let Some(p) = self.projects.iter_mut().find(|p| p.id == id) {
                p.revisions.pop();
            }
            return Err(e);
        }
        Ok(revision)
    }

    /// Withdraws a revision (`withdraw`) or restores it. Only the owner and the administrators may. Asking for what is already so changes nothing and keeps who did it
    /// first and when; the second value says whether something changed.
    pub fn set_withdrawn(
        &mut self,
        who: &Identity,
        id: &str,
        number: u64,
        withdraw: bool,
    ) -> Result<(Revision, bool), ProjectError> {
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)?;
        if !(who.role == Role::Admin || project.owner == who.owner()) {
            return Err(ProjectError::ReadOnly);
        }
        let revision = project
            .revisions
            .iter_mut()
            .find(|r| r.number == number)
            .ok_or(ProjectError::UnknownRevision)?;
        if revision.withdrawn.is_some() == withdraw {
            return Ok((revision.clone(), false));
        }
        let before = revision.withdrawn.clone();
        revision.withdrawn = withdraw.then(|| Withdrawal {
            by: who.owner(),
            at: now(),
        });
        let after = revision.clone();
        if let Err(e) = self.save() {
            let kept = self
                .projects
                .iter_mut()
                .find(|p| p.id == id)
                .and_then(|p| p.revisions.iter_mut().find(|r| r.number == number));
            if let Some(r) = kept {
                r.withdrawn = before;
            }
            return Err(e);
        }
        Ok((after, true))
    }

    /// Whether nothing new may be made from the artifact: a withdrawn revision lists it (or `origin`, the project and revision it says it was made for, is withdrawn) and no
    /// revision in force of a project that is not deleted lists it.
    pub fn artifact_withdrawn(&self, artifact_id: &str, origin: Option<(&str, u64)>) -> bool {
        let in_force = self
            .projects
            .iter()
            .filter(|p| !p.deleted)
            .flat_map(|p| &p.revisions)
            .any(|r| r.withdrawn.is_none() && r.artifact_id == artifact_id);
        !in_force
            && self.projects.iter().any(|p| {
                p.revisions.iter().any(|r| {
                    r.withdrawn.is_some()
                        && (r.artifact_id == artifact_id
                            || origin == Some((p.id.as_str(), r.number)))
                })
            })
    }

    /// Shares the project with `target` (an owner key), or changes the access given. Only the owner and the administrators may.
    pub fn share(
        &mut self,
        who: &Identity,
        id: &str,
        target: &str,
        access: Access,
    ) -> Result<(), ProjectError> {
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)?;
        if !(who.role == Role::Admin || project.owner == who.owner()) {
            return Err(ProjectError::ReadOnly);
        }
        if target == project.owner {
            return Err(ProjectError::BadShare("the owner has it already"));
        }
        let before = project.shares.clone();
        let most = self.limits.shares_per_project;
        // a share left by an earlier user with this name gives nobody anything: it goes
        project
            .shares
            .retain(|s| s.who == target || display_owner(&s.who) != display_owner(target));
        match project.shares.iter_mut().find(|s| s.who == target) {
            Some(s) => s.access = access,
            None => project.shares.push(Share {
                who: target.to_string(),
                access,
            }),
        }
        if project.shares.len() > most.max(before.len()) {
            project.shares = before;
            return Err(ProjectError::Full);
        }
        if let Err(e) = self.save() {
            if let Some(p) = self.projects.iter_mut().find(|p| p.id == id) {
                p.shares = before;
            }
            return Err(e);
        }
        Ok(())
    }

    pub fn unshare(&mut self, who: &Identity, id: &str, target: &str) -> Result<(), ProjectError> {
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)?;
        if !(who.role == Role::Admin || project.owner == who.owner()) {
            return Err(ProjectError::ReadOnly);
        }
        let before = project.shares.clone();
        project.shares.retain(|s| !s.is_for(target));
        if project.shares.len() == before.len() {
            return Err(ProjectError::Unknown);
        }
        if let Err(e) = self.save() {
            if let Some(p) = self.projects.iter_mut().find(|p| p.id == id) {
                p.shares = before;
            }
            return Err(e);
        }
        Ok(())
    }

    /// Hides the project (the owner and the administrators); its revisions stay until it is purged.
    pub fn soft_delete(&mut self, who: &Identity, id: &str) -> Result<(), ProjectError> {
        let project = self
            .projects
            .iter_mut()
            .find(|p| p.id == id)
            .filter(|p| p.access_of(who).is_some())
            .ok_or(ProjectError::Unknown)?;
        if !(who.role == Role::Admin || project.owner == who.owner()) {
            return Err(ProjectError::ReadOnly);
        }
        let was = std::mem::replace(&mut project.deleted, true);
        // a project that could not be saved as hidden is not hidden in memory either
        self.save().inspect_err(|_| {
            if let Some(p) = self.projects.iter_mut().find(|p| p.id == id) {
                p.deleted = was;
            }
        })
    }

    /// Removes a hidden project for good (an administrator).
    pub fn purge(&mut self, id: &str) -> Result<(), ProjectError> {
        let index = self
            .projects
            .iter()
            .position(|p| p.id == id && p.deleted)
            .ok_or(ProjectError::Unknown)?;
        let gone = self.projects.remove(index);
        if let Err(e) = self.save() {
            self.projects.insert(index, gone);
            return Err(e);
        }
        Ok(())
    }

    /// Whether `who` sees the artifact because a project they see lists it in a revision (or says it is the origin of the artifact).
    pub fn shows_artifact(
        &self,
        who: &Identity,
        artifact_id: &str,
        origin_project: Option<&str>,
    ) -> bool {
        self.projects.iter().any(|p| {
            p.access_of(who).is_some()
                && !p.deleted
                && (p.revisions.iter().any(|r| r.artifact_id == artifact_id)
                    || origin_project == Some(p.id.as_str()))
        })
    }

    /// The artifacts the revisions of live projects point to.
    pub fn revision_artifacts(&self) -> Vec<String> {
        self.projects
            .iter()
            .flat_map(|p| p.revisions.iter().map(|r| r.artifact_id.clone()))
            .collect()
    }
}

/// Everything the server keeps about projects.
pub struct Projects {
    pub book: Mutex<ProjectBook>,
    pub shares_enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("eh3d-server-proj-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn person(name: &str, role: Role) -> Identity {
        Identity {
            name: name.into(),
            role,
            is_token: false,
            token_id: None,
            scopes: None,
            template: None,
            uid: None,
            expires: None,
        }
    }

    #[test]
    fn a_project_that_cannot_be_saved_as_hidden_stays_shown() {
        let d = dir("hide-fails");
        let mut book = ProjectBook::open(&d).unwrap();
        let ana = person("ana", Role::Operator);
        let p = book.create(&ana, "board one").unwrap();
        // a file where the data folder was: nothing can be written there any more
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::write(&d, b"x").unwrap();
        assert!(book.soft_delete(&ana, &p.id).is_err());
        assert!(!book.visible(&p.id, &ana).unwrap().deleted);
        let _ = std::fs::remove_file(&d);
    }

    #[test]
    fn a_project_is_the_owners_and_the_administrators_until_it_is_shared() {
        let d = dir("vis");
        let mut book = ProjectBook::open(&d).unwrap();
        let (ana, bob, root) = (
            person("ana", Role::Operator),
            person("bob", Role::Operator),
            person("root", Role::Admin),
        );
        let p = book.create(&ana, "board one").unwrap();
        assert!(book.visible(&p.id, &ana).is_ok());
        assert!(book.visible(&p.id, &root).is_ok());
        assert_eq!(
            book.visible(&p.id, &bob).unwrap_err(),
            ProjectError::Unknown
        );
        book.share(&ana, &p.id, "bob", Access::Read).unwrap();
        assert_eq!(
            book.visible(&p.id, &bob).unwrap().access_of(&bob),
            Some(Access::Read)
        );
        // read access sees but does not write, and does not share on
        assert_eq!(
            book.add_revision(&bob, &p.id, "a-1", 0),
            Err(ProjectError::ReadOnly)
        );
        assert_eq!(
            book.share(&bob, &p.id, "cy", Access::Read),
            Err(ProjectError::ReadOnly)
        );
        book.share(&ana, &p.id, "bob", Access::Write).unwrap();
        assert!(book.add_revision(&bob, &p.id, "a-1", 0).is_ok());
        // the owner cannot be shared with
        assert!(matches!(
            book.share(&ana, &p.id, "ana", Access::Read),
            Err(ProjectError::BadShare(_))
        ));
        book.unshare(&ana, &p.id, "bob").unwrap();
        assert_eq!(
            book.visible(&p.id, &bob).unwrap_err(),
            ProjectError::Unknown
        );
        assert_eq!(book.unshare(&ana, &p.id, "bob"), Err(ProjectError::Unknown));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_book_holds_no_more_than_its_limits_and_a_deleted_project_still_counts() {
        let d = dir("full");
        let mut book = ProjectBook::open(&d).unwrap();
        book.limits = BookLimits {
            projects_per_owner: 2,
            projects: 3,
            revisions_per_project: 1,
            shares_per_project: 1,
        };
        let (ana, bob) = (person("ana", Role::Operator), person("bob", Role::Operator));
        let first = book.create(&ana, "one").unwrap();
        let second = book.create(&ana, "two").unwrap();
        book.soft_delete(&ana, &second.id).unwrap();
        assert_eq!(book.create(&ana, "three").unwrap_err(), ProjectError::Full);
        book.create(&bob, "his").unwrap();
        assert_eq!(book.create(&bob, "more").unwrap_err(), ProjectError::Full);
        book.add_revision(&ana, &first.id, "a-1", 0).unwrap();
        assert_eq!(
            book.add_revision(&ana, &first.id, "a-2", 1),
            Err(ProjectError::Full)
        );
        book.share(&ana, &first.id, "bob", Access::Read).unwrap();
        assert_eq!(
            book.share(&ana, &first.id, "cy", Access::Read),
            Err(ProjectError::Full)
        );
        // the access of somebody already there still changes
        book.share(&ana, &first.id, "bob", Access::Write).unwrap();
        // purged, it counts no more
        book.purge(&second.id).unwrap();
        book.create(&ana, "three").unwrap();
        assert_eq!(ProjectError::Full.status(), 507);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn two_saves_on_one_parent_one_wins() {
        let d = dir("cas");
        let mut book = ProjectBook::open(&d).unwrap();
        let ana = person("ana", Role::Operator);
        let p = book.create(&ana, "x").unwrap();
        assert_eq!(book.add_revision(&ana, &p.id, "a-1", 0).unwrap().number, 1);
        // both saved from revision 1
        assert_eq!(book.add_revision(&ana, &p.id, "a-2", 1).unwrap().number, 2);
        assert_eq!(
            book.add_revision(&ana, &p.id, "a-3", 1),
            Err(ProjectError::StaleParent)
        );
        // a parent from the future, or the start again
        assert_eq!(
            book.add_revision(&ana, &p.id, "a-3", 5),
            Err(ProjectError::StaleParent)
        );
        assert_eq!(
            book.add_revision(&ana, &p.id, "a-3", 0),
            Err(ProjectError::StaleParent)
        );
        assert_eq!(book.get(&p.id).unwrap().head(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_deleted_project_is_hidden_and_purged_only_after() {
        let d = dir("del");
        let mut book = ProjectBook::open(&d).unwrap();
        let (ana, root) = (person("ana", Role::Operator), person("root", Role::Admin));
        let p = book.create(&ana, "x").unwrap();
        assert_eq!(
            book.purge(&p.id),
            Err(ProjectError::Unknown),
            "only a deleted one is purged"
        );
        book.soft_delete(&ana, &p.id).unwrap();
        assert!(book.visible(&p.id, &ana).is_err());
        assert!(
            book.visible(&p.id, &root).is_ok(),
            "the administrator can still see it"
        );
        assert!(!book.shows_artifact(&ana, "a-1", Some(&p.id)));
        book.purge(&p.id).unwrap();
        assert!(book.get(&p.id).is_none());
        // the file keeps what was written
        let again = ProjectBook::open(&d).unwrap();
        assert!(again.list().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_artifacts_of_a_visible_project_are_shown() {
        let d = dir("show");
        let mut book = ProjectBook::open(&d).unwrap();
        let (ana, bob) = (person("ana", Role::Operator), person("bob", Role::Operator));
        let p = book.create(&ana, "x").unwrap();
        book.add_revision(&ana, &p.id, "a-1", 0).unwrap();
        assert!(!book.shows_artifact(&bob, "a-1", None));
        book.share(&ana, &p.id, "bob", Access::Read).unwrap();
        assert!(book.shows_artifact(&bob, "a-1", None));
        assert!(!book.shows_artifact(&bob, "a-9", None));
        assert!(
            book.shows_artifact(&bob, "a-9", Some(&p.id)),
            "made for the project"
        );
        assert_eq!(book.revision_artifacts(), ["a-1"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_withdrawn_revision_is_hidden_reversible_and_its_file_starts_nothing() {
        let d = dir("withdraw");
        let mut book = ProjectBook::open(&d).unwrap();
        let (ana, bob) = (person("ana", Role::Operator), person("bob", Role::Operator));
        let p = book.create(&ana, "x").unwrap();
        book.add_revision(&ana, &p.id, "a-1", 0).unwrap();
        book.add_revision(&ana, &p.id, "a-2", 1).unwrap();
        book.share(&ana, &p.id, "bob", Access::Write).unwrap();
        // writing to a project is not enough to withdraw from it
        assert_eq!(
            book.set_withdrawn(&bob, &p.id, 2, true).unwrap_err(),
            ProjectError::ReadOnly
        );
        assert_eq!(
            book.set_withdrawn(&ana, &p.id, 7, true).unwrap_err(),
            ProjectError::UnknownRevision
        );
        let (r, changed) = book.set_withdrawn(&ana, &p.id, 2, true).unwrap();
        assert!(changed && r.withdrawn.as_ref().is_some_and(|w| w.by == ana.owner()));
        let (again, changed) = book.set_withdrawn(&ana, &p.id, 2, true).unwrap();
        assert!(!changed && again == r);
        let kept = book.get(&p.id).unwrap();
        assert_eq!((kept.head(), kept.revisions.len()), (1, 2));
        let shown = kept.view(true, false);
        assert_eq!(shown["revisions"].as_array().unwrap().len(), 1);
        assert_eq!(shown["withdrawn_count"], 1);
        assert_eq!(
            kept.view(true, true)["revisions"][1]["withdrawn"]["at"],
            r.withdrawn.as_ref().unwrap().at
        );
        // the file is kept, and nothing new is made from it
        assert_eq!(book.revision_artifacts(), ["a-1", "a-2"]);
        assert!(book.artifact_withdrawn("a-2", None));
        assert!(!book.artifact_withdrawn("a-1", None));
        assert!(book.artifact_withdrawn("a-9", Some((&p.id, 2))));
        assert_eq!(
            book.add_revision(&ana, &p.id, "a-2", 1),
            Err(ProjectError::RevisionWithdrawn)
        );
        // a copy that starts from the withdrawn one is stale; the number is not used again
        assert_eq!(
            book.add_revision(&ana, &p.id, "a-3", 2),
            Err(ProjectError::StaleParent)
        );
        assert_eq!(book.add_revision(&ana, &p.id, "a-3", 1).unwrap().number, 3);
        // it is on the disk
        let mut again = ProjectBook::open(&d).unwrap();
        assert!(again.artifact_withdrawn("a-2", None));
        again.set_withdrawn(&ana, &p.id, 2, false).unwrap();
        assert!(!again.artifact_withdrawn("a-2", None));
        assert_eq!(
            again.get(&p.id).unwrap().view(true, false)["withdrawn_count"],
            0
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_are_checked_and_a_token_is_a_different_owner_from_a_user() {
        let d = dir("name");
        let mut book = ProjectBook::open(&d).unwrap();
        let ana = person("ana", Role::Operator);
        for bad in ["", "   ", "x\u{7}y", &"n".repeat(81)] {
            assert_eq!(book.create(&ana, bad).unwrap_err(), ProjectError::BadName);
        }
        let token = Identity {
            name: "ana".into(),
            role: Role::Operator,
            is_token: true,
            token_id: Some("t1".into()),
            scopes: None,
            template: None,
            uid: None,
            expires: None,
        };
        let p = book.create(&ana, "mine").unwrap();
        assert!(book.visible(&p.id, &token).is_err());
        book.share(&ana, &p.id, "token:t1", Access::Read).unwrap();
        assert!(book.visible(&p.id, &token).is_ok());
        let _ = std::fs::remove_dir_all(&d);
    }
}
