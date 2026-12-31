// =============================================================================
// EH3D-SERVER - src/updates.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Updates of the installed EH3D services from the releases of GitHub. The server does not talk to GitHub and does not replace itself: a small helper
//! (`deploy/eh3d-update.py`), started by systemd with the rights it needs, does that. The two talk through files in one folder (`updates_dir`):
//!
//! - `request.json`: what the server asks for, `{"action": "check"}`, `{"action": "apply", "components": ["server", "studio"], "allow_unsigned": false}` (`true` when the switch `update_allow_unsigned` allows an update with no signature), `{"action": "undo", "components": [...]}` (puts back the version an update left behind) or `{"action": "clear_history"}`; the helper takes it and removes it.
//! - `components.json`: what the last check found, `[{"id", "latest", "url", "published"}]`.
//! - `previous.json`: what the helper keeps of the version that an update left behind, `{"<id>": {"available": true, "version": "0.0.7"}}` (the version may be null).
//! - `status.json`: what the helper is doing, `{"state": "idle|checking|updating|done|error", "message": "...", "log": [...]}`.
//!
//! A release can also arrive as files that an administrator uploads (the switch `update_allow_upload`): the server writes them to `inbox/<component>/` of the same
//! folder and asks for `{"action": "apply_upload", "components": [...]}`. It installs nothing and its checks of names and sizes only keep the folder tidy: the helper
//! copies the files and checks everything again.
//!
//! The Android app (`android`) travels the same way, only as an upload: its record, the signature of the record, the APK and its `.sha256`. The helper checks them and
//! leaves the APK in `app_update_dir`, from where the server offers it to the phones (`app_update`).
//!
//! The server adds what it knows itself (the version it is, the version of the pages it serves) and says which components have a newer release.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};

/// The components that can be updated: the id, the name and the repository whose releases carry them.
pub const COMPONENTS: [(&str, &str, &str); 2] = [
    ("server", "EH3D-SERVER", "EH3D-SERVER"),
    ("studio", "EH3D-STUDIO", "EH3D-STUDIO"),
];

/// The id of the Android app, which can only be uploaded, and the name its release gives the APK.
pub const APP: &str = "android";
pub const APK: &str = "EH3D-ANDROID-CONTROL-release.apk";

/// What can be uploaded: the services that can be updated and the Android app.
pub const UPLOADABLE: [&str; 3] = ["server", "studio", APP];

/// The record of a release and its signature, as they are uploaded.
const RECORD: &str = "eh3d-release.json";
const RECORD_SIG: &str = "eh3d-release.json.sig";
/// The folder of the uploaded files inside the shared folder, and the most files one component keeps there: the record, its signature, the package, its hash and its signature.
const INBOX: &str = "inbox";
const INBOX_FILES: usize = 5;
/// How long an upload that nobody installed is kept, and how long a file that is half written may stand still.
const INBOX_STALE: Duration = Duration::from_secs(24 * 3600);
const PART_STALE: Duration = Duration::from_secs(3600);
/// How long a request or a status of the helper keeps the machines from starting a job before it is taken for a leftover.
const RESTART_STALE: Duration = Duration::from_secs(30 * 60);
/// The end of the name of a file that is still being written.
const PART: &str = ".part";

/// What a file of a release is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UploadKind {
    Record,
    RecordSignature,
    Package,
    Sum,
    Signature,
}

impl UploadKind {
    /// The most bytes a file of this kind may have; `package_max` is the limit of the settings (`update_upload_max_mb`) in bytes.
    pub fn limit(self, package_max: u64) -> u64 {
        match self {
            UploadKind::Record => 256 * 1024,
            UploadKind::RecordSignature | UploadKind::Signature => 16 * 1024,
            UploadKind::Sum => 4 * 1024,
            UploadKind::Package => package_max,
        }
    }
}

fn is_version(text: &str) -> bool {
    text.len() <= 32
        && text.split('.').count() <= 4
        && text
            .split('.')
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// What the file `name` is for a component on a machine of the processor `arch`, or `None` when it is not a file of such a release. A name with a path in it is never one.
pub fn upload_kind(component: &str, name: &str, arch: &str) -> Option<UploadKind> {
    if !UPLOADABLE.contains(&component) {
        return None;
    }
    match name {
        RECORD => return Some(UploadKind::Record),
        RECORD_SIG => return Some(UploadKind::RecordSignature),
        _ => {}
    }
    if component == APP {
        // the signature of an APK is inside it, and the one of the record covers its hash: no `.sig` of the package
        return match name.strip_prefix(APK)? {
            "" => Some(UploadKind::Package),
            ".sha256" => Some(UploadKind::Sum),
            _ => None,
        };
    }
    let (package, kind) = if let Some(p) = name.strip_suffix(".sha256") {
        (p, UploadKind::Sum)
    } else if let Some(p) = name.strip_suffix(".sig") {
        (p, UploadKind::Signature)
    } else {
        (name, UploadKind::Package)
    };
    let stem = package.strip_suffix(".tar.gz")?;
    let version = match component {
        "server" => stem
            .strip_prefix("eh3d-server-")?
            .strip_suffix(&format!("-linux-{arch}"))?,
        _ => stem.strip_prefix("eh3d-studio-")?,
    };
    is_version(version).then_some(kind)
}

/// A file that is being uploaded: written beside its place and moved there only when it is whole. Dropped before that (a lost connection, a file over the limit), it is removed.
#[derive(Debug)]
pub struct PartFile {
    part: PathBuf,
    dest: PathBuf,
}

impl PartFile {
    /// Where to write the bytes.
    pub fn path(&self) -> &Path {
        &self.part
    }

    /// Puts the whole file in its place.
    pub fn keep(self) -> std::io::Result<()> {
        std::fs::rename(&self.part, &self.dest)
    }
}

impl Drop for PartFile {
    fn drop(&mut self) {
        // after `keep` there is nothing here to remove
        let _ = std::fs::remove_file(&self.part);
    }
}

fn age(file: &std::fs::Metadata) -> Duration {
    file.modified()
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .unwrap_or_default()
}

/// Whether version `latest` is newer than `installed` (numbers separated by points, a leading `v` is ignored; a part that is not a number counts as 0).
pub fn is_newer(installed: &str, latest: &str) -> bool {
    fn parts(v: &str) -> Vec<u64> {
        v.trim()
            .trim_start_matches('v')
            .split('.')
            .map(|p| {
                p.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    }
    let (a, b) = (parts(installed), parts(latest));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        if y != x {
            return y > x;
        }
    }
    false
}

/// The folder where the server and the helper meet.
#[derive(Debug, Clone)]
pub struct Updates {
    dir: PathBuf,
    /// The version of the server itself and the folder of the pages of EH3D-STUDIO it serves.
    server_version: String,
    studio_dir: Option<PathBuf>,
    /// Taken while a place for an upload is counted and made, so that uploads that begin together cannot pass the limit of files together.
    gate: std::sync::Arc<std::sync::Mutex<()>>,
    /// The last mark of the open jobs written for the helper: how many, and when (unix seconds).
    mark: std::sync::Arc<std::sync::Mutex<(usize, u64)>>,
}

/// The name of the file where the server tells the helper how many jobs are open, and how often it is written again when nothing changed (the helper takes a mark that is
/// older than half a minute for a leftover).
const JOBS_MARK: &str = "jobs.json";
/// What the helper leaves when it did not restart the server because it could not tell whether a job runs: a person confirms the restart.
const RESTART_PENDING: &str = "restart-pending.json";
const MARK_EVERY_S: u64 = 5;

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

impl Updates {
    pub fn new(dir: PathBuf, server_version: &str, studio_dir: Option<PathBuf>) -> Updates {
        Updates {
            dir,
            server_version: server_version.to_string(),
            studio_dir,
            gate: std::sync::Arc::default(),
            mark: std::sync::Arc::default(),
        }
    }

    /// Tells the helper how many jobs are open, in `jobs.json` of the shared folder (`{"active": n, "at": <unix seconds>}`): the helper looks at it once more just before
    /// it restarts the server, because a job may have begun after the request was made, and the restart would stop it. Written when the number changes and at least every
    /// few seconds, through a new file; a folder that cannot be written is not an error here (the helper then has no mark and goes on).
    pub fn mark_jobs(&self, open: usize) {
        use crate::sync::Locked;
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        {
            let mut last = self.mark.locked();
            if last.0 == open && now.saturating_sub(last.1) < MARK_EVERY_S && last.1 != 0 {
                return;
            }
            *last = (open, now);
        }
        let tmp = self.dir.join("jobs.json.tmp");
        let body = json!({ "active": open, "at": now }).to_string();
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, self.dir.join(JOBS_MARK));
        }
    }

    /// The restart that waits for a person to confirm it (`restart-pending.json` of the helper), or `None`. One that names no server, or has no id, does not count.
    pub fn restart_waiting(&self) -> Option<Value> {
        let found = read_json(&self.dir.join(RESTART_PENDING))?;
        let id = found.get("id")?.as_str()?;
        let names_server = found
            .get("components")?
            .as_array()?
            .iter()
            .any(|c| c.as_str() == Some("server"));
        let why = match found.get("why").and_then(Value::as_str) {
            Some("old") => "old",
            _ => "damaged",
        };
        names_server.then(|| {
            json!({
                "id": id,
                "components": ["server"],
                "why": why,
                "at": found.get("at").and_then(Value::as_u64),
                "mark_jobs": found.get("mark_jobs").and_then(Value::as_u64),
                "mark_age_s": found.get("mark_age_s").and_then(Value::as_i64),
            })
        })
    }

    /// Forgets the restart that waited: the server that starts is the restart.
    pub fn forget_restart_waiting(&self) {
        let _ = std::fs::remove_file(self.dir.join(RESTART_PENDING));
    }

    /// Asks the helper to do the restart that waits, naming the one the person saw.
    pub fn request_restart(&self, id: &str) -> Result<(), String> {
        if self.restart_waiting().is_none() {
            return Err("no restart is waiting".into());
        }
        if self.busy() {
            return Err("an update is already waiting or running".into());
        }
        self.leave_request(
            &json!({ "action": "restart", "components": ["server"], "confirmed": id }),
        )
    }

    /// The version of the pages of EH3D-STUDIO that are served: the `version` of the `version.json` that its build leaves with them.
    fn studio_version(&self) -> Option<String> {
        let v = read_json(&self.studio_dir.as_ref()?.join("version.json"))?;
        v.get("version")?.as_str().map(str::to_string)
    }

    /// What the helper keeps of the version left behind by the last update of a component: whether it can be put back, and which version it is when known.
    fn previous(&self, id: &str) -> (bool, Option<String>) {
        let found = read_json(&self.dir.join("previous.json"));
        let entry = found.as_ref().and_then(|f| f.get(id));
        let available = entry
            .and_then(|e| e.get("available"))
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let version = entry
            .and_then(|e| e.get("version"))
            .and_then(Value::as_str)
            .filter(|_| available)
            .map(str::to_string);
        (available, version)
    }

    fn installed(&self, id: &str) -> Option<String> {
        match id {
            "server" => Some(self.server_version.clone()),
            "studio" => self.studio_version(),
            _ => None,
        }
    }

    /// Whether the helper is working or has a request waiting. A working status that nobody has touched for `RESTART_STALE` is what a helper that died left behind
    /// (a power cut, no memory): it does not keep the next request out.
    pub fn busy(&self) -> bool {
        let status = self.dir.join("status.json");
        let old = std::fs::metadata(&status)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|at| SystemTime::now().duration_since(at).ok())
            .is_some_and(|age| age >= RESTART_STALE);
        let working = !old
            && read_json(&status)
                .and_then(|s| s.get("state").and_then(Value::as_str).map(str::to_string))
                .is_some_and(|s| s == "checking" || s == "updating");
        working || self.dir.join("request.json").exists()
    }

    /// Whether a restart of the server is waiting or on its way: a request to install or undo that names the server, or the helper installing it. A job started now would
    /// be stopped by the restart. A request or a status that nobody has touched for `RESTART_STALE` is a leftover and does not count, so a helper that died cannot
    /// keep the machines from starting for good.
    pub fn restart_pending(&self) -> bool {
        let fresh = |path: &Path| {
            std::fs::metadata(path)
                .and_then(|m| m.modified())
                .map_or(true, |at| {
                    SystemTime::now()
                        .duration_since(at)
                        .map_or(true, |age| age < RESTART_STALE)
                })
        };
        let request = self.dir.join("request.json");
        if request.exists() && fresh(&request) {
            let asked = read_json(&request).unwrap_or(Value::Null);
            let action = asked.get("action").and_then(Value::as_str).unwrap_or("");
            let names_server = asked
                .get("components")
                .and_then(Value::as_array)
                .is_some_and(|c| c.iter().any(|x| x.as_str() == Some("server")));
            // a request that cannot be read is taken as one that restarts
            if asked.is_null()
                || (["apply", "apply_upload", "undo", "restart"].contains(&action) && names_server)
            {
                return true;
            }
        }
        let status = self.dir.join("status.json");
        if !fresh(&status) {
            return false;
        }
        let Some(status) = read_json(&status) else {
            return false;
        };
        if status.get("state").and_then(Value::as_str) != Some("updating") {
            return false;
        }
        // the steps say which components are being installed; with none written the server is assumed to be one
        match status.get("steps").and_then(Value::as_array) {
            Some(steps) if !steps.is_empty() => steps.iter().any(|s| {
                s.get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| id.starts_with("server."))
            }),
            _ => true,
        }
    }

    fn inbox(&self, component: &str) -> PathBuf {
        self.dir.join(INBOX).join(component)
    }

    /// The files uploaded for a component, by name, with their sizes. Half written ones are not among them.
    pub fn uploaded(&self, component: &str) -> Vec<(String, u64)> {
        let mut found: Vec<(String, u64)> = std::fs::read_dir(self.inbox(component))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let meta = e.metadata().ok()?;
                (meta.is_file() && !name.ends_with(PART)).then_some((name, meta.len()))
            })
            .collect();
        found.sort();
        found
    }

    /// What a component still lacks before its uploaded release can be installed (empty: nothing).
    pub fn missing(&self, component: &str, arch: &str) -> Vec<String> {
        let names: Vec<String> = self.uploaded(component).into_iter().map(|f| f.0).collect();
        let has = |n: &str| names.iter().any(|f| f == n);
        let mut lacking: Vec<String> = [RECORD, RECORD_SIG]
            .iter()
            .filter(|n| !has(n))
            .map(|n| n.to_string())
            .collect();
        let package = names
            .iter()
            .find(|n| upload_kind(component, n, arch) == Some(UploadKind::Package));
        match package {
            Some(p) => {
                let mut beside = vec![format!("{p}.sha256")];
                if component != APP {
                    beside.push(format!("{p}.sig"));
                }
                lacking.extend(beside.into_iter().filter(|n| !has(n)));
            }
            None => lacking.push(match component {
                "server" => format!("eh3d-server-VERSION-linux-{arch}.tar.gz"),
                APP => APK.to_string(),
                _ => "eh3d-studio-VERSION.tar.gz".to_string(),
            }),
        }
        lacking
    }

    /// Starts the upload of one file (its name already judged by `upload_kind`): makes the folder, throws away what is too old and gives the place to write to.
    pub fn start_upload(&self, component: &str, name: &str) -> std::io::Result<Option<PartFile>> {
        self.clean_inbox(PART_STALE);
        let folder = self.inbox(component);
        std::fs::create_dir_all(&folder)?;
        // counted and made in one go: what is being written counts too, or uploads that begin together would all find a place
        let _one_at_a_time = self.gate.lock().unwrap_or_else(|e| e.into_inner());
        let kept = self.uploaded(component);
        let writing = std::fs::read_dir(&folder)?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(PART))
            .count();
        if kept.len() + writing >= INBOX_FILES && !kept.iter().any(|f| f.0 == name) {
            return Ok(None);
        }
        let unique = hex::encode(rand::random::<[u8; 8]>());
        let part = folder.join(format!(".{unique}{PART}"));
        // the place is taken now: the part exists before the lock is let go
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&part)?;
        Ok(Some(PartFile {
            part,
            dest: folder.join(name),
        }))
    }

    /// Removes what was uploaded for a component.
    pub fn discard_upload(&self, component: &str) -> std::io::Result<()> {
        for entry in std::fs::read_dir(self.inbox(component))
            .into_iter()
            .flatten()
            .flatten()
        {
            std::fs::remove_file(entry.path())?;
        }
        Ok(())
    }

    /// Removes the half written files that have not moved for `part_age` and the uploads that nobody installed in a day. When the server starts nothing is being
    /// written, so it asks with no age at all.
    pub fn clean_inbox(&self, part_age: Duration) {
        for component in UPLOADABLE {
            for entry in std::fs::read_dir(self.inbox(component))
                .into_iter()
                .flatten()
                .flatten()
            {
                let Ok(meta) = entry.metadata() else {
                    continue;
                };
                let part = entry.file_name().to_string_lossy().ends_with(PART);
                if age(&meta) >= if part { part_age } else { INBOX_STALE } {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }

    /// Everything the Studio shows about the updates.
    pub fn view(&self) -> Value {
        let found = read_json(&self.dir.join("components.json")).unwrap_or(Value::Array(vec![]));
        let status =
            read_json(&self.dir.join("status.json")).unwrap_or_else(|| json!({ "state": "idle" }));
        let pending = self.dir.join("request.json").exists();
        let components: Vec<Value> = COMPONENTS
            .iter()
            .map(|(id, name, _)| {
                let latest = found.as_array().and_then(|a| {
                    a.iter()
                        .find(|c| c.get("id").and_then(Value::as_str) == Some(*id))
                });
                let latest_v = latest.and_then(|c| c.get("latest")).and_then(Value::as_str);
                let installed = self.installed(id);
                let newer = match (&installed, latest_v) {
                    (Some(i), Some(l)) => is_newer(i, l),
                    (None, Some(_)) => true,
                    _ => false,
                };
                let (can_undo, previous) = self.previous(id);
                json!({
                    "id": id,
                    "name": name,
                    "installed": installed,
                    "previous": previous,
                    "can_undo": can_undo,
                    "latest": latest_v,
                    "newer": newer,
                    "url": latest.and_then(|c| c.get("url")).and_then(Value::as_str),
                    "published": latest.and_then(|c| c.get("published")).and_then(Value::as_str),
                    "notes": latest.and_then(|c| c.get("notes")).and_then(Value::as_str).unwrap_or(""),
                })
            })
            .collect();
        json!({
            "enabled": true,
            "pending": pending,
            "state": status.get("state").and_then(Value::as_str).unwrap_or("idle"),
            "message": status.get("message").and_then(Value::as_str).unwrap_or(""),
            "log": status.get("log").cloned().unwrap_or(Value::Array(vec![])),
            "percent": status.get("percent").and_then(Value::as_u64).unwrap_or(0),
            "steps": status.get("steps").cloned().unwrap_or(Value::Array(vec![])),
            "history": read_json(&self.dir.join("history.json")).unwrap_or(Value::Array(vec![])),
            "components": components,
        })
    }

    /// Asks the helper for a check, for the update of some components (only the ones that this server knows), for putting back the version an update left behind
    /// or for emptying its history. Only one request waits at a time.
    pub fn request(&self, action: &str, components: &[String]) -> Result<(), String> {
        self.request_with(action, components, false)
    }

    /// `request`, saying whether an update may be installed with no signature when its hash is right (`allow_unsigned`: the switch `update_allow_unsigned` of the security
    /// page). The helper asks for a signature unless this is true. It is written for an `apply` only.
    pub fn request_with(
        &self,
        action: &str,
        components: &[String],
        allow_unsigned: bool,
    ) -> Result<(), String> {
        if !["check", "apply", "apply_upload", "undo", "clear_history"].contains(&action) {
            return Err(
                "the action must be check, apply, apply_upload, undo or clear_history".into(),
            );
        }
        if ["apply", "apply_upload", "undo"].contains(&action) {
            if components.is_empty() {
                return Err("say which components to update".into());
            }
            let known = |c: &str| {
                COMPONENTS.iter().any(|k| k.0 == c) || (action == "apply_upload" && c == APP)
            };
            if let Some(bad) = components.iter().find(|c| !known(c.as_str())) {
                return Err(format!("'{bad}' is not a component that can be updated"));
            }
        }
        if action == "undo" {
            if let Some(none) = components.iter().find(|c| !self.previous(c).0) {
                return Err(format!(
                    "there is no earlier version of '{none}' kept to put back"
                ));
            }
        }
        if self.busy() {
            return Err("an update is already waiting or running".into());
        }
        let mut body = json!({ "action": action, "components": components });
        if action == "apply" {
            body["allow_unsigned"] = json!(allow_unsigned);
        }
        self.leave_request(&body)
    }

    fn leave_request(&self, body: &Value) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let tmp = self.dir.join("request.json.tmp");
        std::fs::write(&tmp, body.to_string()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.dir.join("request.json")).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_open_jobs_are_marked_for_the_helper_when_they_change_and_now_and_then() {
        let d = dir("mark");
        let u = Updates::new(d.clone(), "0.0.1", None);
        u.mark_jobs(2);
        let mark = read_json(&d.join("jobs.json")).unwrap();
        assert_eq!(mark["active"], 2);
        assert!(mark["at"].as_u64().unwrap() > 1_000_000_000);
        // the same number again, so soon, writes nothing
        std::fs::remove_file(d.join("jobs.json")).unwrap();
        u.mark_jobs(2);
        assert!(!d.join("jobs.json").exists());
        // another number is written at once, through a file that does not stay
        u.mark_jobs(0);
        assert_eq!(read_json(&d.join("jobs.json")).unwrap()["active"], 0);
        assert!(!d.join("jobs.json.tmp").exists());
        // the mark is no request: the helper is not asked for anything and the server is not held back
        assert!(!u.busy());
        assert!(!u.restart_pending());
        // a folder that cannot be written is no error here
        Updates::new(d.join("nowhere"), "0.0.1", None).mark_jobs(1);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn only_the_files_of_a_release_of_the_component_are_taken_and_never_a_path() {
        use UploadKind::*;
        for (component, name, kind) in [
            ("server", "eh3d-release.json", Record),
            ("studio", "eh3d-release.json.sig", RecordSignature),
            ("server", "eh3d-server-0.3.3-linux-aarch64.tar.gz", Package),
            (
                "server",
                "eh3d-server-0.3.3-linux-aarch64.tar.gz.sha256",
                Sum,
            ),
            (
                "server",
                "eh3d-server-0.8.2.0-linux-aarch64.tar.gz.sig",
                Signature,
            ),
            ("studio", "eh3d-studio-0.2.8.tar.gz", Package),
        ] {
            assert_eq!(
                upload_kind(component, name, "aarch64"),
                Some(kind),
                "{name}"
            );
        }
        for (component, name) in [
            ("server", "eh3d-server-0.3.3-linux-x86_64.tar.gz"),
            ("server", "eh3d-server-0.3.3-windows-x86_64.zip"),
            ("server", "eh3d-studio-0.2.8.tar.gz"),
            ("studio", "eh3d-server-0.3.3-linux-aarch64.tar.gz"),
            ("studio", "eh3d-studio-.tar.gz"),
            ("studio", "eh3d-studio-0.2..8.tar.gz"),
            ("studio", "eh3d-studio-1.2.3.4.5.tar.gz"),
            ("studio", "eh3d-studio-../../0.tar.gz"),
            ("studio", "../eh3d-release.json"),
            ("studio", "inbox/eh3d-release.json"),
            ("studio", "..\\eh3d-release.json"),
            ("studio", ".hidden.part"),
            ("studio", ""),
            ("kernel", "eh3d-release.json"),
            ("..", "eh3d-release.json"),
        ] {
            assert_eq!(
                upload_kind(component, name, "aarch64"),
                None,
                "{component} {name}"
            );
        }
    }

    #[test]
    fn an_upload_is_whole_or_it_is_not_there_and_says_what_it_lacks() {
        let d = dir("inbox");
        let u = Updates::new(d.clone(), "0.0.1", None);
        assert_eq!(
            u.missing("studio", "aarch64"),
            [RECORD, RECORD_SIG, "eh3d-studio-VERSION.tar.gz"]
        );
        let write = |name: &str| {
            let part = u.start_upload("studio", name).unwrap().expect("room");
            std::fs::write(part.path(), b"x").unwrap();
            part.keep().unwrap();
        };
        // one that is dropped before it is kept leaves nothing
        let part = u.start_upload("studio", RECORD).unwrap().unwrap();
        std::fs::write(part.path(), b"half").unwrap();
        assert!(u.uploaded("studio").is_empty(), "half written is not there");
        drop(part);
        assert_eq!(std::fs::read_dir(u.inbox("studio")).unwrap().count(), 0);
        write(RECORD);
        write(RECORD_SIG);
        write("eh3d-studio-0.2.8.tar.gz");
        assert_eq!(
            u.missing("studio", "aarch64"),
            [
                "eh3d-studio-0.2.8.tar.gz.sha256",
                "eh3d-studio-0.2.8.tar.gz.sig"
            ]
        );
        write("eh3d-studio-0.2.8.tar.gz.sha256");
        write("eh3d-studio-0.2.8.tar.gz.sig");
        assert!(u.missing("studio", "aarch64").is_empty());
        // five files and no more, but one of them may be sent again
        assert!(u
            .start_upload("studio", "eh3d-studio-0.2.9.tar.gz")
            .unwrap()
            .is_none());
        assert!(u.start_upload("studio", RECORD).unwrap().is_some());
        // at the start of the server a half written file goes, a whole one stays
        std::fs::write(u.inbox("studio").join(".left.part"), b"x").unwrap();
        u.clean_inbox(Duration::ZERO);
        assert_eq!(std::fs::read_dir(u.inbox("studio")).unwrap().count(), 5);
        u.discard_upload("studio").unwrap();
        assert!(u.uploaded("studio").is_empty());
        u.discard_upload("server").unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn versions_are_compared_part_by_part() {
        assert!(
            is_newer("0.0.1", "0.0.2")
                && is_newer("0.9.9", "0.10.0")
                && is_newer("0.8.1.9", "0.8.2.0")
                && is_newer("0.0.1", "v0.1.0")
        );
        assert!(
            !is_newer("0.0.2", "0.0.2")
                && !is_newer("0.1.0", "0.0.9")
                && !is_newer("1.0", "1.0.0")
                && !is_newer("0.0.3", "garbage")
        );
        assert!(is_newer("0.0.1", "0.0.1.1"));
    }

    #[test]
    fn what_was_found_and_what_is_installed_say_which_components_are_newer() {
        let d = dir("view");
        let studio = d.join("studio");
        std::fs::create_dir_all(&studio).unwrap();
        std::fs::write(studio.join("version.json"), r#"{"version":"0.0.1"}"#).unwrap();
        std::fs::write(
            d.join("components.json"),
            r#"[{"id":"server","latest":"0.0.1","url":"https://example.org/s"},{"id":"studio","latest":"0.0.2","url":"https://example.org/t","published":"x"}]"#,
        )
        .unwrap();
        std::fs::write(
            d.join("status.json"),
            r#"{"state":"done","message":"all is up to date","log":["a","b"]}"#,
        )
        .unwrap();
        let u = Updates::new(d.clone(), "0.0.1", Some(studio));
        let v = u.view();
        assert_eq!(v["state"], "done");
        assert_eq!(v["log"].as_array().unwrap().len(), 2);
        let c = v["components"].as_array().unwrap();
        assert_eq!(
            (
                c[0]["id"].as_str(),
                c[0]["installed"].as_str(),
                c[0]["newer"].as_bool()
            ),
            (Some("server"), Some("0.0.1"), Some(false))
        );
        assert_eq!(
            (
                c[1]["id"].as_str(),
                c[1]["latest"].as_str(),
                c[1]["newer"].as_bool()
            ),
            (Some("studio"), Some("0.0.2"), Some(true))
        );
        // nothing found yet: nothing is newer
        let empty = Updates::new(dir("empty"), "0.0.1", None);
        let v = empty.view();
        assert_eq!(v["state"], "idle");
        assert!(v["components"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["newer"] == false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_steps_the_notes_and_the_history_of_the_helper_reach_the_studio() {
        let d = dir("steps");
        std::fs::write(
            d.join("components.json"),
            r#"[{"id":"studio","latest":"0.0.2","notes":"- one\n- two"}]"#,
        )
        .unwrap();
        std::fs::write(
            d.join("status.json"),
            r#"{"state":"updating","message":"m","log":[],"percent":40,"steps":[{"id":"studio.download","state":"done","percent":100},{"id":"studio.verify","state":"running","percent":50}]}"#,
        )
        .unwrap();
        std::fs::write(
            d.join("history.json"),
            r#"[{"id":"1","started":1,"kind":"apply","label":"studio","state":"done"}]"#,
        )
        .unwrap();
        let v = Updates::new(d.clone(), "0.0.1", None).view();
        assert_eq!(v["percent"], 40);
        assert_eq!(v["steps"].as_array().unwrap().len(), 2);
        assert_eq!(v["steps"][1]["state"], "running");
        assert_eq!(v["history"][0]["label"], "studio");
        let c = v["components"].as_array().unwrap();
        assert_eq!(c[1]["notes"], "- one\n- two");
        assert_eq!(c[0]["notes"], "");
        // a helper that does not write them yet (an older one) leaves them empty and nothing breaks
        let old = Updates::new(dir("old"), "0.0.1", None).view();
        assert_eq!(old["percent"], 0);
        assert!(old["steps"].as_array().unwrap().is_empty());
        assert!(old["history"].as_array().unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_apply_carries_the_switch_that_allows_the_hash_alone_and_the_other_requests_do_not() {
        let d = dir("unsigned");
        let u = Updates::new(d.clone(), "0.0.1", None);
        let read = |d: &Path| -> Value {
            serde_json::from_str(&std::fs::read_to_string(d.join("request.json")).unwrap()).unwrap()
        };
        u.request_with("apply", &["studio".to_string()], true)
            .unwrap();
        assert_eq!(read(&d)["allow_unsigned"], json!(true));
        std::fs::remove_file(d.join("request.json")).unwrap();
        u.request_with("check", &[], true).unwrap();
        assert!(read(&d).get("allow_unsigned").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_request_is_written_once_and_only_for_what_can_be_updated() {
        let d = dir("request");
        let u = Updates::new(d.clone(), "0.0.1", None);
        assert!(u.request("sing", &[]).is_err());
        assert!(u.request("apply", &[]).is_err());
        assert!(u.request("apply", &["kernel".to_string()]).is_err());
        u.request("apply", &["server".to_string(), "studio".to_string()])
            .unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(written["action"], "apply");
        assert_eq!(written["components"], json!(["server", "studio"]));
        assert_eq!(written["allow_unsigned"], json!(false));
        assert_eq!(u.view()["pending"], true);
        // one request waits at a time
        assert!(u.request("check", &[]).is_err());
        std::fs::remove_file(d.join("request.json")).unwrap();
        // and not while the helper is working
        std::fs::write(d.join("status.json"), r#"{"state":"updating"}"#).unwrap();
        assert!(u.request("check", &[]).is_err());
        std::fs::write(d.join("status.json"), r#"{"state":"done"}"#).unwrap();
        u.request("check", &[]).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_status_left_by_a_helper_that_died_does_not_keep_the_next_request_out() {
        let d = dir("dead");
        let u = Updates::new(d.clone(), "0.0.1", None);
        let status = d.join("status.json");
        std::fs::write(&status, r#"{"state":"updating"}"#).unwrap();
        assert!(u.request("check", &[]).is_err());
        std::fs::File::options()
            .write(true)
            .open(&status)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(3600))
            .unwrap();
        u.request("check", &[]).unwrap();
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_restart_is_pending_only_while_an_update_of_the_server_waits_or_runs() {
        let d = dir("restart");
        let u = Updates::new(d.clone(), "0.0.1", None);
        assert!(!u.restart_pending());
        // a check restarts nothing, and neither does the update of the pages
        u.request("check", &[]).unwrap();
        assert!(!u.restart_pending());
        std::fs::remove_file(d.join("request.json")).unwrap();
        u.request("apply", &["studio".to_string()]).unwrap();
        assert!(!u.restart_pending());
        std::fs::remove_file(d.join("request.json")).unwrap();
        // the server in the request: pending
        u.request("apply", &["server".to_string()]).unwrap();
        assert!(u.restart_pending());
        std::fs::remove_file(d.join("request.json")).unwrap();
        assert!(!u.restart_pending());
        // the helper working on the server, or on something not said: pending; on the pages only: not
        std::fs::write(
            d.join("status.json"),
            r#"{"state":"updating","steps":[{"id":"server.download","state":"running"}]}"#,
        )
        .unwrap();
        assert!(u.restart_pending());
        std::fs::write(d.join("status.json"), r#"{"state":"updating"}"#).unwrap();
        assert!(u.restart_pending());
        std::fs::write(
            d.join("status.json"),
            r#"{"state":"updating","steps":[{"id":"studio.download","state":"running"}]}"#,
        )
        .unwrap();
        assert!(!u.restart_pending());
        std::fs::write(d.join("status.json"), r#"{"state":"done"}"#).unwrap();
        assert!(!u.restart_pending());
        // a request that cannot be read is taken as a restart
        std::fs::write(d.join("request.json"), "not json").unwrap();
        assert!(u.restart_pending());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_version_left_behind_can_be_put_back_only_when_the_helper_kept_one() {
        let d = dir("undo");
        let u = Updates::new(d.clone(), "0.0.2", None);
        // nothing kept: no component offers it and the request is refused
        let v = u.view();
        assert!(v["components"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["can_undo"] == false && c["previous"].is_null()));
        assert!(u.request("undo", &["server".to_string()]).is_err());
        assert!(u.request("undo", &[]).is_err());
        std::fs::write(
            d.join("previous.json"),
            r#"{"server":{"available":true,"version":"0.0.1"},"studio":{"available":false,"version":"0.0.7"}}"#,
        )
        .unwrap();
        let v = u.view();
        let c = v["components"].as_array().unwrap();
        assert_eq!(
            (c[0]["can_undo"].clone(), c[0]["previous"].clone()),
            (json!(true), json!("0.0.1"))
        );
        assert_eq!(
            (c[1]["can_undo"].clone(), c[1]["previous"].clone()),
            (json!(false), Value::Null)
        );
        // only what has a kept version can be put back, and what is not a component never
        assert!(u.request("undo", &["studio".to_string()]).is_err());
        assert!(u.request("undo", &["kernel".to_string()]).is_err());
        u.request("undo", &["server".to_string()]).unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(written["action"], "undo");
        assert_eq!(written["components"], json!(["server"]));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_history_is_emptied_by_a_request_that_names_no_component() {
        let d = dir("clear");
        let u = Updates::new(d.clone(), "0.0.1", None);
        u.request("clear_history", &[]).unwrap();
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(d.join("request.json")).unwrap())
                .unwrap();
        assert_eq!(written["action"], "clear_history");
        // one request at a time, as with the others
        assert!(u.request("clear_history", &[]).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn uploads_that_begin_together_never_pass_the_limit_of_files() {
        let d = dir("inbox-together");
        let u = Updates::new(d.clone(), "0.0.1", None);
        // eleven different releases of the studio begin at once, none has ended
        let granted: Vec<Option<PartFile>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..11)
                .map(|i| {
                    let u = &u;
                    scope.spawn(move || {
                        u.start_upload("studio", &format!("eh3d-studio-0.2.{i}.tar.gz"))
                            .unwrap()
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(
            granted.iter().flatten().count(),
            INBOX_FILES,
            "only the places there are"
        );
        // an upload that ends frees nothing before it is kept, and one that is dropped gives its place back
        drop(granted);
        assert!(u
            .start_upload("studio", "eh3d-studio-0.2.99.tar.gz")
            .unwrap()
            .is_some());
        let _ = std::fs::remove_dir_all(&d);
    }
}
