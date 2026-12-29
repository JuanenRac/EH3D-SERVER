// =============================================================================
// EH3D-SERVER - src/settings_write.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The settings of `server.cfg` that an administrator may change from a client (`PUT /api/v1/settings/values`), and the writing of the file.
//!
//! Which key may be written is a list of what is ALLOWED ([`WRITABLE`], any value in range, and [`TIGHTEN_ONLY`], the limits, only to a stricter value); every
//! other key is in [`FILE_ONLY`] or changes through the security page ([`crate::policy::KEYS`]). A key of the server that is in none of the four fails the
//! tests and cannot be written. Everything about the network, listening, TLS, keys, paths of files, users, programs that the server runs and security stays in
//! the file, and so does whatever can loosen a protection: a confirmation, a wait before a machine is stopped, and a limit or a ceiling that is not in the list of
//! those a client may lower.
//!
//! A limit of [`TIGHTEN_ONLY`] is a ceiling whose lower value is the stricter one. A client may set it to the value in force or to a lower one; a higher one is
//! refused ([`WriteError::NotStricter`]), whatever the file or a restart say. "In force" is the lower of what the file says and what the server runs with, so a
//! value that waits for a restart cannot be loosened by a second request, nor can a limit be raised past what the running server holds. To raise a limit the
//! owner edits `server.cfg` by hand.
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
    // the least seconds between two readings of a Bambu printer: it never goes under the floor of `config::BAMBU_READ_FLOOR_S`
    "bambu_read_min_interval_s",
    // a service of the server that touches no machine
    "tasks_enabled",
    // what only changes the figures that are shown, never a protection
    "health_disk_warn_pct",
    "health_temp_warn_c",
    "support_bundle_log_lines",
];

/// The limits a client may change, and only to a stricter value: each is a ceiling (a size, a count, a time or a number of runs) whose LOWER value is the
/// stricter one, and none of them gives 0 a meaning such as "no limit". Adding one here is a decision: a lower value must never be able to open anything.
pub const TIGHTEN_ONLY: &[&str] = &[
    // the size of what is sent to the server
    "max_body_mb",
    "max_upload_mb",
    "update_upload_max_mb",
    "backup_restore_max_mb",
    "artifact_store_gb",
    "catalog_max_mb",
    "catalog_max_items",
    "catalog_page_max",
    "project_max_file_mb",
    "project_max_mb",
    "project_max_files",
    "project_max_projects",
    "uploads_per_user",
    // what the slicer and the program of the design run may use
    "slice_timeout_s",
    "slice_max_mb",
    "slice_max_layers",
    "slice_max_gcode_mb",
    "design_timeout_s",
    "design_max_output_kb",
    "design_max_parallel",
    // the computing tasks and the queue of the machines
    "max_tasks",
    "max_concurrent_tasks",
    "task_timeout_s",
    "tasks_per_user",
    "task_params_kb",
    "work_queue_max",
    // how many things the server is asked to watch or serve at once
    "printers_max",
    "pnp_nodes_max",
    "bambu_read_max_message_kb",
    "bambu_files_max_mb",
    "bambu_write_nozzle_max_c",
    "bambu_write_bed_max_c",
    "bambu_write_heat_max_s",
    "events_clients_max",
];

/// The keys that stay in `server.cfg` only (the ones of the security page are in [`crate::policy::KEYS`]).
pub const FILE_ONLY: &[&str] = &[
    // the network, TLS and what the server listens on or reaches
    "listen",
    "mdns_name",
    "mdns_https_port",
    "trust_forwarded_for",
    "local_until_setup",
    "auth_remember_cookie",
    "tls_cert_file",
    "plain_http_private_only",
    "studio_csp",
    "bambu_lan_port",
    "bambu_lan_timeout_s",
    "bambu_files_port",
    "bambu_files_timeout_s",
    "printers_enabled",
    "pnp_nodes_enabled",
    "pnp_head_outputs_enabled",
    "node_versions_enabled",
    "node_version_feeder",
    "node_version_head",
    "node_version_drill_head",
    // paths of files, keys and programs the server runs
    "data_dir",
    "studio_dir",
    "updates_dir",
    "app_update_dir",
    "voice_program",
    "voice_args",
    "voice_timeout_s",
    "push_service_account_file",
    "mqtt_password_file",
    // the broker the state is published on: where it is and who the server says it is
    "mqtt_host",
    "mqtt_port",
    "mqtt_tls",
    "mqtt_tls_fingerprint",
    "mqtt_user",
    "mqtt_topic_prefix",
    "mqtt_interval_s",
    "slice_phoenix_bin",
    "design_program",
    "project_folder",
    "login_ip_trusted",
    "printer_public_addresses",
    // users, logins, sharing, records and this route itself
    "session_hours",
    "token_default_days",
    "auth_known_apps_only",
    "auth_extra_apps",
    "auth_max_sessions",
    "auth_start_needs_station",
    "phone_deadman_ms",
    "phone_hold_max_s",
    "motion_unlock_s",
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
    "laser_grbl_jobs",
    "laser_vector_bridges",
    "laser_vector_shape",
    "laser_live_adjust",
    "laser_live_adjust_power_max_pct",
    "laser_live_adjust_speed_min_pct",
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
    // limits and times where a lower value is not simply a stricter one (0 or a short time can mean "keep nothing" or "cut it off"), and what protects data
    "printer_stale_s",
    "printer_timeout_s",
    "tasks_selftest",
    "idempotency_ttl_s",
    "upload_ttl_s",
    "artifact_unreferenced_days",
    "project_versions_kept",
    "project_lock_ttl_s",
    "project_require_if_match",
    "events_idle_s",
    "events_queue",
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
    /// The key is a limit a client may only make stricter and the value asked is looser than the one in force.
    NotStricter {
        key: String,
        /// The value in force: the lower of the file and the running server.
        current: u64,
        wanted: u64,
    },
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

/// A limit of [`TIGHTEN_ONLY`] may be set to the value in force or to a lower one. The value in force is the lower of what the file says (it may wait for a
/// restart) and what the server runs with, so a limit cannot be raised in two steps, nor past what the running server holds. Anything that is not a whole number
/// cannot be compared and is refused.
fn check_stricter(
    key: &str,
    in_file: &Value,
    running: &Value,
    wanted: &Value,
) -> Result<(), WriteError> {
    let (Some(in_file), Some(running), Some(wanted)) =
        (in_file.as_u64(), running.as_u64(), wanted.as_u64())
    else {
        return Err(WriteError::Bad(format!(
            "{key} must be a whole number to be made stricter"
        )));
    };
    let current = in_file.min(running);
    if wanted > current {
        return Err(WriteError::NotStricter {
            key: key.to_string(),
            current,
            wanted,
        });
    }
    Ok(())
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
    let tighten_only = TIGHTEN_ONLY.contains(&key);
    if !WRITABLE.contains(&key) && !tighten_only {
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
    // the reader of the file raises an old value to the floor; a client is told no instead
    if key == "bambu_read_min_interval_s"
        && value
            .as_u64()
            .is_some_and(|n| n < config::BAMBU_READ_FLOOR_S)
    {
        return Err(WriteError::Bad(format!(
            "{key} must be from {} to 3600",
            config::BAMBU_READ_FLOOR_S
        )));
    }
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
    if tighten_only {
        // after the check of the range, so that a value out of it is `bad_setting` and not "looser"
        check_stricter(key, &from, &value_of(running, key), &to)?;
    }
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
        for key in WRITABLE.iter().chain(TIGHTEN_ONLY) {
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
            let places = [WRITABLE, TIGHTEN_ONLY, FILE_ONLY, policy::KEYS]
                .iter()
                .map(|list| list.iter().filter(|k| *k == key).count())
                .sum::<usize>();
            assert_eq!(
                places, 1,
                "{key} must be in exactly one of settings_write::WRITABLE (only if it cannot loosen any protection), settings_write::TIGHTEN_ONLY (a limit whose lower value is the stricter), settings_write::FILE_ONLY or policy::KEYS"
            );
        }
        for key in WRITABLE.iter().chain(TIGHTEN_ONLY).chain(FILE_ONLY) {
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
    fn a_limit_a_client_may_lower_is_a_ceiling_whose_lower_value_is_stricter() {
        for key in TIGHTEN_ONLY {
            let e = settings::entry(key).unwrap();
            // only a ceiling that is a whole number; a setting where 0 means "no limit" or "keep nothing" cannot be lowered safely
            assert_eq!(e["type"], "integer", "{key}");
            assert_eq!(e["risk"], "capacity", "{key}");
            assert!(e["min"].as_u64().unwrap() >= 1, "{key}");
            assert_eq!(e["secret"], false, "{key}");
            assert_eq!(e["write"]["via"], "api", "{key}");
            assert_eq!(e["write"]["mode"], "tighten_only", "{key}");
            assert_eq!(e["write"]["stricter"], "lower", "{key}");
            assert_eq!(e["role"], "admin", "{key}");
            assert_eq!(e["apply"], "restart", "{key}");
        }
        for key in WRITABLE {
            assert_eq!(
                settings::entry(key).unwrap()["write"]["mode"],
                "any",
                "{key}"
            );
        }
    }

    #[test]
    fn only_a_value_that_is_not_higher_than_the_one_in_force_is_stricter() {
        let n = |v: u64| json!(v);
        // in force is the lower of the file and the running server
        assert!(check_stricter("max_tasks", &n(100), &n(100), &n(50)).is_ok());
        assert!(check_stricter("max_tasks", &n(100), &n(100), &n(100)).is_ok());
        assert_eq!(
            check_stricter("max_tasks", &n(100), &n(100), &n(101)),
            Err(WriteError::NotStricter {
                key: "max_tasks".into(),
                current: 100,
                wanted: 101
            })
        );
        // a value that waits for a restart cannot be raised in a second step
        assert!(check_stricter("max_tasks", &n(50), &n(100), &n(60)).is_err());
        // a file edited by hand to something looser than the running server cannot be used to go past the running one
        assert!(check_stricter("max_tasks", &n(300), &n(100), &n(200)).is_err());
        assert!(check_stricter("max_tasks", &n(300), &n(100), &n(100)).is_ok());
        // what cannot be compared is refused, not let through
        assert!(matches!(
            check_stricter("max_tasks", &json!(null), &n(100), &n(1)),
            Err(WriteError::Bad(_))
        ));
        assert!(matches!(
            check_stricter("max_tasks", &n(100), &n(100), &json!("1")),
            Err(WriteError::Bad(_))
        ));
    }

    #[test]
    fn the_whole_write_lowers_a_limit_and_refuses_to_raise_it() {
        let dir = std::env::temp_dir().join(format!("eh3d-tighten-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.cfg");
        std::fs::write(&path, "# mine\nmax_tasks = 80\n").unwrap();
        let running = config::parse("max_tasks = 80\n").unwrap();
        let w = write(&path, &running, "max_tasks", &json!(40)).unwrap();
        assert_eq!((w.from, w.to, w.changed), (json!(80), json!(40), true));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine\nmax_tasks = 40\n"
        );
        // 60 is below what the running server holds and above what the file waits with: refused, and the file stays
        let refused = write(&path, &running, "max_tasks", &json!(60));
        assert_eq!(
            refused,
            Err(WriteError::NotStricter {
                key: "max_tasks".into(),
                current: 40,
                wanted: 60
            })
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# mine\nmax_tasks = 40\n"
        );
        // the value in force is accepted again and writes nothing
        let w = write(&path, &running, "max_tasks", &json!(40)).unwrap();
        assert!(!w.changed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_client_sets_the_interval_of_the_bambu_readings_but_never_under_the_floor() {
        let dir = std::env::temp_dir().join(format!("eh3d-floor-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server.cfg");
        std::fs::write(&path, "bambu_read_min_interval_s = 30\n").unwrap();
        let running = config::parse("bambu_read_min_interval_s = 30\n").unwrap();
        for low in [0, 1, 4] {
            let refused = write(&path, &running, "bambu_read_min_interval_s", &json!(low));
            assert!(matches!(refused, Err(WriteError::Bad(_))), "{low}");
        }
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "bambu_read_min_interval_s = 30\n"
        );
        let w = write(&path, &running, "bambu_read_min_interval_s", &json!(5)).unwrap();
        assert_eq!((w.to, w.changed), (json!(5), true));
        let _ = std::fs::remove_dir_all(&dir);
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
