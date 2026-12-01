//! The settings of `server.cfg` that an administrator may change from a client (`PUT /api/v1/settings/values`), and the writing of the file.
//!
//! Which key may be written is a list of what is ALLOWED ([`WRITABLE`]); every other key is in [`FILE_ONLY`] or changes through the security page
//! ([`crate::policy::KEYS`]). A key of the server that is in none of the three fails the tests and cannot be written. Everything about the network, listening,
//! TLS, keys, paths of files, users, programs that the server runs and security stays in the file, and so does whatever can loosen a protection: a confirmation,
//! a limit, a ceiling, a wait before a machine is stopped.
//!
//! The file is changed line by line: comments, order and line ends stay as they were. The new text is read with the same reader as at the start
//! ([`crate::config::parse`]) before it takes the place of the old one, all at once, and the old one is kept as `<name>.bak`. The server reads the file when it
//! starts, so every change here needs a restart.

use std::path::Path;

use serde_json::{json, Map, Value};

use crate::config::{self, ServerConfig};
use crate::store;

/// The keys the route writes. Adding one here is a decision: it must not be able to loosen any protection.
pub const WRITABLE: &[&str] = &[
    // how long finished things stay in their lists
    "keep_jobs",
    "keep_tasks",
    "work_keep",
    "notifications_keep",
    // how often something is asked or said
    "events_ping_s",
    "printer_poll_s",
    // a service of the server that touches no machine
    "tasks_enabled",
];

/// The keys that stay in `server.cfg` only (the ones of the security page are in [`crate::policy::KEYS`]).
pub const FILE_ONLY: &[&str] = &[
    // the network, TLS and what the server listens on or reaches
    "listen",
    "mdns_name",
    "trust_forwarded_for",
    "local_until_setup",
    "tls_cert_file",
    "bambu_lan_port",
    "bambu_lan_timeout_s",
    "printers_enabled",
    "pnp_nodes_enabled",
    // paths of files, keys and programs the server runs
    "data_dir",
    "studio_dir",
    "updates_dir",
    "push_service_account_file",
    "slice_phoenix_bin",
    "design_program",
    // users, logins, sharing, records and this route itself
    "session_hours",
    "token_default_days",
    "auth_known_apps_only",
    "auth_extra_apps",
    "auth_max_sessions",
    "update_keep_logins_s",
    "audit_file",
    "job_log",
    "log_max_kb",
    "shares_enabled",
    "project_shared",
    "settings_write",
    // confirmations and safety of the machines
    "gcode_finish_wait_s",
    "grbl_line_timeout_s",
    "grbl_homing_timeout_s",
    "grbl_jog_timeout_s",
    "grbl_stop_wait_s",
    "grbl_spindle_stop_on_pause",
    "grbl_laser_pause_confirm",
    "resume_safe_z_mm",
    "resume_spindle_wait_s",
    "resume_plunge_feed_mm_min",
    "resume_position_tolerance_um",
    "resume_margin_lines",
    "answer_needs_question",
    "work_require_authorization",
    "exit_on_panic",
    "rack_max_slots",
    "pnp_node_poll_s",
    "pnp_node_silence_s",
    "pnp_node_timeout_s",
    // limits, ceilings and what protects data
    "max_body_mb",
    "printers_max",
    "printer_stale_s",
    "printer_timeout_s",
    "pnp_nodes_max",
    "slice_timeout_s",
    "slice_max_mb",
    "slice_max_layers",
    "slice_max_gcode_mb",
    "tasks_selftest",
    "max_tasks",
    "max_concurrent_tasks",
    "task_timeout_s",
    "tasks_per_user",
    "task_params_kb",
    "idempotency_ttl_s",
    "artifact_store_gb",
    "max_upload_mb",
    "upload_ttl_s",
    "uploads_per_user",
    "artifact_unreferenced_days",
    "project_max_file_mb",
    "project_max_mb",
    "project_max_files",
    "project_max_projects",
    "project_versions_kept",
    "project_lock_ttl_s",
    "project_require_if_match",
    "catalog_max_mb",
    "catalog_max_items",
    "catalog_page_max",
    "events_idle_s",
    "events_clients_max",
    "events_queue",
    "work_queue_max",
    "design_timeout_s",
    "design_max_output_kb",
    "design_max_parallel",
];

/// Why a setting was not written.
#[derive(Debug, PartialEq)]
pub enum WriteError {
    /// The route is off (`settings_write`).
    Off,
    /// The key is a setting that only `server.cfg` or the security page changes.
    NotWritable(String),
    /// The key is not a setting, or the value does not fit it.
    Bad(String),
    /// The file of the settings cannot be read, does not read as it stands, or cannot be written.
    File(String),
}

/// What a write did.
#[derive(Debug, PartialEq)]
pub struct Written {
    /// The value the file gave before (the default when it did not name the key).
    pub from: Value,
    pub to: Value,
    /// The file was changed (false when it already said so).
    pub changed: bool,
    /// The running server has another value: it takes the new one when it starts again.
    pub restart_required: bool,
}

fn value_of(cfg: &ServerConfig, key: &str) -> Value {
    serde_json::to_value(cfg)
        .ok()
        .and_then(|v| v.get(key).cloned())
        .unwrap_or(Value::Null)
}

/// The text of the value as the file writes it, when it is of the kind the setting takes. The range is checked by the reader of the file.
fn text_of(key: &str, value: &Value) -> Result<String, WriteError> {
    let kind = value_of(&ServerConfig::default(), key);
    match (&kind, value) {
        (Value::Bool(_), Value::Bool(b)) => Ok(b.to_string()),
        (Value::Number(_), Value::Number(n)) => n
            .as_u64()
            .map(|n| n.to_string())
            .ok_or_else(|| WriteError::Bad(format!("{key} must be a whole number"))),
        (Value::Bool(_), _) => Err(WriteError::Bad(format!("{key} must be true or false"))),
        (Value::Number(_), _) => Err(WriteError::Bad(format!("{key} must be a whole number"))),
        _ => Err(WriteError::Bad(format!(
            "{key} has a kind of value this route does not write"
        ))),
    }
}

/// `text` with the key set to `value`: every line that sets the key keeps its own spelling up to the `=` and its line end; with no such line, one is added at
/// the end. A line that is a comment is never touched.
pub fn set_in_text(text: &str, key: &str, value: &str) -> String {
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = String::with_capacity(text.len() + key.len() + value.len() + 4);
    let mut found = false;
    for line in text.split_inclusive('\n') {
        let body = line.trim_end_matches(['\r', '\n']);
        let end = &line[body.len()..];
        // the byte order mark of a file saved on Windows is not part of the first key, and stays
        let plain = body.trim_start_matches('\u{feff}').trim_start();
        let sets_it = !plain.starts_with(['#', ';'])
            && plain
                .split_once('=')
                .is_some_and(|(k, _)| k.trim().eq_ignore_ascii_case(key));
        match body.split_once('=') {
            Some((left, _)) if sets_it => {
                found = true;
                out.push_str(left);
                out.push_str("= ");
                out.push_str(value);
                out.push_str(end);
            }
            _ => out.push_str(line),
        }
    }
    if !found {
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        out.push_str(key);
        out.push_str(" = ");
        out.push_str(value);
        out.push_str(newline);
    }
    out
}

/// The text of the file; a file that is not there reads as empty (the server started from the defaults).
fn read(path: &Path) -> Result<String, WriteError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(WriteError::File(format!(
            "the file of the settings cannot be read: {}",
            e.kind()
        ))),
    }
}

/// Sets one setting in the file at `path`. `running` is what the server started with.
pub fn write(
    path: &Path,
    running: &ServerConfig,
    key: &str,
    value: &Value,
) -> Result<Written, WriteError> {
    if !running.settings_write {
        return Err(WriteError::Off);
    }
    if !WRITABLE.contains(&key) {
        return Err(
            if FILE_ONLY.contains(&key) || crate::policy::KEYS.contains(&key) {
                WriteError::NotWritable(key.to_string())
            } else {
                // the name is cut: it is what the caller sent
                let name: String = key.chars().take(40).collect();
                WriteError::Bad(format!("{name} is not a setting of the server"))
            },
        );
    }
    let new_value = text_of(key, value)?;
    // a link keeps pointing at the file that is changed
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let old_text = read(&path)?;
    let before = config::parse(&old_text).map_err(|e| {
        WriteError::File(format!(
            "the file of the settings does not read as it stands, correct it first: {e}"
        ))
    })?;
    // turning the route off in the file closes it at once, also before the restart
    if !before.settings_write {
        return Err(WriteError::Off);
    }
    let new_text = set_in_text(&old_text, key, &new_value);
    let after = config::parse(&new_text).map_err(|e| {
        // the line number is of no use to a client
        let why = e.split_once(": ").map_or(e.as_str(), |(head, rest)| {
            if head.starts_with("line ") {
                rest
            } else {
                e.as_str()
            }
        });
        WriteError::Bad(why.to_string())
    })?;
    let (from, to) = (value_of(&before, key), value_of(&after, key));
    let changed = from != to;
    if changed {
        let permissions = std::fs::metadata(&path).ok().map(|m| m.permissions());
        if permissions.as_ref().is_some_and(|p| p.readonly()) {
            return Err(WriteError::File(
                "the file of the settings is read only".to_string(),
            ));
        }
        let failed = |e: std::io::Error| {
            WriteError::File(format!(
                "the file of the settings cannot be written ({}): the account of the server needs to write in its folder (docs/DEPLOY.md)",
                e.kind()
            ))
        };
        store::write_durable(&path, new_text.as_bytes(), true).map_err(failed)?;
        // who could read the file before can read it now
        if let Some(p) = permissions {
            std::fs::set_permissions(&path, p).map_err(failed)?;
        }
    }
    Ok(Written {
        restart_required: value_of(running, key) != to,
        from,
        to,
        changed,
    })
}

/// The writable keys whose value in the file is not the one the server runs with: what a restart would change. Empty when the file cannot be read.
pub fn pending(path: &Path, running: &ServerConfig) -> Value {
    let mut out = Map::new();
    if let Ok(file) = read(path).and_then(|t| config::parse(&t).map_err(WriteError::File)) {
        for key in WRITABLE {
            let value = value_of(&file, key);
            if value != value_of(running, key) {
                out.insert((*key).to_string(), value);
            }
        }
    }
    json!(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{policy, settings};

    #[test]
    fn every_setting_is_classified_once() {
        let keys: Vec<&str> = settings::entries()
            .iter()
            .map(|e| e["key"].as_str().unwrap())
            .collect();
        for key in &keys {
            let places = [WRITABLE, FILE_ONLY, policy::KEYS]
                .iter()
                .map(|list| list.iter().filter(|k| *k == key).count())
                .sum::<usize>();
            assert_eq!(
                places, 1,
                "{key} must be in exactly one of settings_write::WRITABLE (only if it cannot loosen any protection), settings_write::FILE_ONLY or policy::KEYS"
            );
        }
        for key in WRITABLE.iter().chain(FILE_ONLY) {
            assert!(keys.contains(key), "{key} is not a setting of the server");
        }
    }

    #[test]
    fn a_writable_setting_is_harmless_in_the_contract_and_is_written_as_the_contract_says() {
        for key in WRITABLE {
            let e = settings::entry(key).unwrap();
            assert!(
                matches!(e["risk"].as_str(), Some("none" | "capacity")),
                "{key}"
            );
            assert!(
                matches!(e["type"].as_str(), Some("boolean" | "integer")),
                "{key}"
            );
            assert_eq!(e["secret"], false, "{key}");
            assert_eq!(e["write"]["via"], "api", "{key}");
            assert_eq!(e["write"]["path"], "/api/v1/settings/values", "{key}");
            assert_eq!(e["role"], "admin", "{key}");
            assert_eq!(e["apply"], "restart", "{key}");
        }
        for key in FILE_ONLY {
            assert_eq!(
                settings::entry(key).unwrap()["write"]["via"],
                "file",
                "{key}"
            );
        }
    }

    #[test]
    fn the_lines_that_set_the_key_change_and_everything_else_stays() {
        let text = "\u{feff}# keep_jobs = 1\r\n  Keep_Jobs=50\r\n; keep_jobs = 2\r\nlisten = 127.0.0.1:18200\r\nkeep_jobs   =   60";
        assert_eq!(
            set_in_text(text, "keep_jobs", "70"),
            "\u{feff}# keep_jobs = 1\r\n  Keep_Jobs= 70\r\n; keep_jobs = 2\r\nlisten = 127.0.0.1:18200\r\nkeep_jobs   = 70"
        );
        assert_eq!(
            set_in_text("# a\nx = 1", "keep_jobs", "70"),
            "# a\nx = 1\nkeep_jobs = 70\n"
        );
        assert_eq!(set_in_text("", "keep_jobs", "70"), "keep_jobs = 70\n");
        assert_eq!(
            set_in_text("\u{feff}keep_jobs = 50\n", "keep_jobs", "70"),
            "\u{feff}keep_jobs = 70\n"
        );
    }
}
