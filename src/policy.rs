// =============================================================================
// EH3D-SERVER - src/policy.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The switches of security that can be changed while the server runs (`PUT /api/v1/auth/policy`).
//!
//! Only the settings that the server reads each time they matter are here: whether the address may carry the token (`url_token`), whether refusals go to the audit
//! (`audit_denials`), whether the server may run the design program (`design_run`), whether the server listens on the network (`network_open`, read when the server starts), whether an update may be installed without a signature (`update_allow_unsigned`), whether the files of a release may be uploaded (`update_allow_upload`), whether the Android app is offered to the phones (`app_update_offer`) and the limits of the logins and of the passwords. They start from `server.cfg`, a change
//! is kept in `policy.json` in the data folder and wins over `server.cfg` for that key the next time the server starts (`server.cfg` is never rewritten), and a change takes effect at once, except the keys of `RESTART_KEYS`, which are read when the server starts.
//! The other switches of `GET /auth/policy` are read from `server.cfg` once and need a restart.
//!
//! A change to a value that is looser than the recommended one is refused (`409 weak_confirm_required`) unless the request says `confirm_weak: true`. A change that
//! lowers the security, whether or not the new value is still within the recommended ones, is also made only for a person who proved again who they are
//! ([`Hot::loosens`]); a change that hardens it, or leaves it as it is, asks nothing.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::config::ServerConfig;
use crate::printer3d::OrderSwitch;
use crate::store;
use crate::sync::Locked;

/// The values that can change while the server runs.
#[derive(Clone, Debug, PartialEq)]
pub struct Hot {
    pub url_token: bool,
    pub audit_denials: bool,
    pub design_run: bool,
    /// Whether the server listens on the network and not only on this computer. It is kept at once and read when the server starts (see `RESTART_KEYS`).
    pub network_open: bool,
    /// Whether an update may be installed with no signature when its hash is right (the helper asks for a signature by default).
    pub update_allow_unsigned: bool,
    /// Whether the files of a release may be uploaded to be installed.
    pub update_allow_upload: bool,
    /// Whether the installed Android app is offered to the phones that are signed in.
    pub app_update_offer: bool,
    /// Whether the server speaks the urgent notices of a printer with the voice program of this computer (needs `voice_program`).
    pub voice_engine: bool,
    pub update_keep_logins: bool,
    /// Whether the server announces itself on the local network (mDNS). Read each half second by the announcer.
    pub mdns_announce: bool,
    /// Whether the routes of Moonraker and OctoPrint at the root of the address answer (each machine also needs its key).
    pub compat_api: bool,
    /// Whether the routes of Moonraker and OctoPrint that write answer (a machine also needs a key that allows writing).
    pub compat_write: bool,
    /// Whether the server slices a mesh into G-code.
    pub slice_enabled: bool,
    /// Whether the server reaches a real Bambu Lab printer over the LAN (MQTT over TLS with a pinned certificate); off, only the simulated printer is served.
    pub bambu_lan_enabled: bool,
    /// Whether orders leave for a 3D printer behind Klipper or OctoPrint; off, only the emergency stop does.
    pub printer3d_lan_enabled: bool,
    /// Whether the machines of the plugin `bambu` may read the state of a Bambu Lab printer (they never write to it); off, the route of the state answers 409.
    pub bambu_read_enabled: bool,
    /// Whether the certificate a real Bambu Lab printer shows the first time is remembered and required from then on.
    pub bambu_remember_certificate: bool,
    /// Whether the files on the storage of a Bambu Lab printer may be listed and read (never written).
    pub bambu_allow_files_read: bool,
    /// Whether the list of the printers also shows the machines of the plugins that are printers.
    pub printers_machines_view: bool,
    /// The general switch of the orders to a Bambu Lab printer and the switch of each group; off, the routes of the orders answer 409.
    pub bambu_write_enabled: bool,
    pub bambu_write_light_fan_enabled: bool,
    pub bambu_write_temperature_enabled: bool,
    pub bambu_write_print_enabled: bool,
    /// Whether a phone may send a program file to a CNC or a laser machine, always held.
    pub phone_files_cnc_enabled: bool,
    pub phone_files_laser_enabled: bool,
    /// Whether notices are sent to phones. Read for each notice.
    pub push_enabled: bool,
    /// Whether the state is published on the MQTT broker. Looked at all the time by the publisher.
    pub mqtt_publish_enabled: bool,
    /// Whether the logins are kept on the disk (only the hash of each token, the user, the role, the application and the expiry) so that they outlive a restart.
    pub persist_sessions: bool,
    pub login_ip_limit: u32,
    pub auth_max_failures: u32,
    pub auth_lockout_s: u64,
    pub auth_refresh_max_hours: u64,
    pub password_min_len: usize,
    pub password_classes: usize,
    pub password_deny_name: bool,
    /// Whether an administrator may make and restore encrypted backups of the data folder.
    pub backup_enabled: bool,
    /// Whether a token of a program may make users and tokens, set passwords and raise roles.
    pub tokens_manage_accounts: bool,
    /// Whether the heaters of a 3D printer left hot with no job are switched off, and after how many minutes. Read at each look.
    pub printer_idle_heat_off: bool,
    pub printer_idle_heat_off_min: u64,
    /// Whether scheduled jobs are queued at their time, and how late one may still be. Read at each look.
    pub job_schedule_enabled: bool,
    pub job_schedule_grace_min: u64,
    /// Whether a jog and a test fire are taken at all. Read for each order and each beat of its button.
    pub hand_motion_enabled: bool,
    /// Whether the firmware of a node may be updated from the server. Read for each step.
    pub node_update_enabled: bool,
    /// Whether the fabrication routes answer. Read for each request.
    pub fabrication_enabled: bool,
    /// Whether a job of a pick-and-place machine asks for a passed check of its head. Read at each start.
    pub pnp_head_check_required: bool,
    /// Whether a phone may switch outputs of a head on. Read for each order.
    pub pnp_head_phone_outputs: bool,
    /// Whether saving a machine that exists needs the tag of the version that was read. Read at each save.
    pub machine_require_if_match: bool,
}

/// The keys that can be changed, in the order the policy shows them.
pub const KEYS: &[&str] = &[
    "url_token",
    "audit_denials",
    "design_run",
    "network_open",
    "update_allow_unsigned",
    "update_allow_upload",
    "app_update_offer",
    "voice_engine",
    "update_keep_logins",
    "mdns_announce",
    "compat_api",
    "compat_write",
    "slice_enabled",
    "bambu_lan_enabled",
    "printer3d_lan_enabled",
    "bambu_read_enabled",
    "bambu_remember_certificate",
    "bambu_allow_files_read",
    "printers_machines_view",
    "bambu_write_enabled",
    "bambu_write_light_fan_enabled",
    "bambu_write_temperature_enabled",
    "bambu_write_print_enabled",
    "phone_files_cnc_enabled",
    "phone_files_laser_enabled",
    "push_enabled",
    "mqtt_publish_enabled",
    "persist_sessions",
    "login_ip_limit",
    "auth_max_failures",
    "auth_lockout_s",
    "auth_refresh_max_hours",
    "password_min_len",
    "password_classes",
    "password_deny_name",
    "backup_enabled",
    "tokens_manage_accounts",
    "printer_idle_heat_off",
    "printer_idle_heat_off_min",
    "job_schedule_enabled",
    "job_schedule_grace_min",
    "hand_motion_enabled",
    "node_update_enabled",
    "fabrication_enabled",
    "pnp_head_check_required",
    "pnp_head_phone_outputs",
    "machine_require_if_match",
];

/// The keys whose change is kept at once but is read when the server starts (the address cannot be changed under a server that is listening).
pub const RESTART_KEYS: &[&str] = &["network_open"];

/// Why a change was not made.
#[derive(Debug, PartialEq)]
pub enum PolicyError {
    /// The key is not one that can change while the server runs, or the value is not of its type or out of its range.
    Bad(String),
    /// The value is looser than the recommended one and the request did not confirm it.
    WeakNeedsConfirm,
    /// The change lowers the security and the person did not prove again who they are.
    NeedsProof,
    /// The change could not be kept in the data folder.
    Storage,
}

fn whole(value: &Value, key: &str, low: u64, high: u64) -> Result<u64, PolicyError> {
    let n = value
        .as_u64()
        .ok_or_else(|| PolicyError::Bad(format!("{key} must be a whole number")))?;
    if n < low || n > high {
        return Err(PolicyError::Bad(format!(
            "{key} must be from {low} to {high}"
        )));
    }
    Ok(n)
}

fn flag(value: &Value, key: &str) -> Result<bool, PolicyError> {
    value
        .as_bool()
        .ok_or_else(|| PolicyError::Bad(format!("{key} must be true or false")))
}

impl Hot {
    pub fn from_config(c: &ServerConfig) -> Hot {
        Hot {
            url_token: c.url_token,
            audit_denials: c.audit_denials,
            design_run: c.design_run,
            network_open: c.network_open,
            update_allow_unsigned: c.update_allow_unsigned,
            update_allow_upload: c.update_allow_upload,
            app_update_offer: c.app_update_offer,
            voice_engine: c.voice_engine,
            update_keep_logins: c.update_keep_logins,
            mdns_announce: c.mdns_announce,
            compat_api: c.compat_api,
            compat_write: c.compat_write,
            slice_enabled: c.slice_enabled,
            bambu_lan_enabled: c.bambu_lan_enabled,
            printer3d_lan_enabled: c.printer3d_lan_enabled,
            bambu_read_enabled: c.bambu_read_enabled,
            bambu_remember_certificate: c.bambu_remember_certificate,
            bambu_allow_files_read: c.bambu_allow_files_read,
            printers_machines_view: c.printers_machines_view,
            bambu_write_enabled: c.bambu_write_enabled,
            bambu_write_light_fan_enabled: c.bambu_write_light_fan_enabled,
            bambu_write_temperature_enabled: c.bambu_write_temperature_enabled,
            bambu_write_print_enabled: c.bambu_write_print_enabled,
            phone_files_cnc_enabled: c.phone_files_cnc_enabled,
            phone_files_laser_enabled: c.phone_files_laser_enabled,
            push_enabled: c.push_enabled,
            mqtt_publish_enabled: c.mqtt_publish_enabled,
            persist_sessions: c.persist_sessions,
            login_ip_limit: c.login_ip_limit,
            auth_max_failures: c.auth_max_failures,
            auth_lockout_s: c.auth_lockout_s,
            auth_refresh_max_hours: c.auth_refresh_max_hours,
            password_min_len: c.password_min_len,
            password_classes: c.password_classes,
            password_deny_name: c.password_deny_name,
            backup_enabled: c.backup_enabled,
            tokens_manage_accounts: c.tokens_manage_accounts,
            printer_idle_heat_off: c.printer_idle_heat_off,
            printer_idle_heat_off_min: c.printer_idle_heat_off_min,
            job_schedule_enabled: c.job_schedule_enabled,
            job_schedule_grace_min: c.job_schedule_grace_min,
            hand_motion_enabled: c.hand_motion_enabled,
            node_update_enabled: c.node_update_enabled,
            fabrication_enabled: c.fabrication_enabled,
            pnp_head_check_required: c.pnp_head_check_required,
            pnp_head_phone_outputs: c.pnp_head_phone_outputs,
            machine_require_if_match: c.machine_require_if_match,
        }
    }

    /// The value of a key, as the policy shows it.
    pub fn value(&self, key: &str) -> Option<Value> {
        Some(match key {
            "url_token" => json!(self.url_token),
            "audit_denials" => json!(self.audit_denials),
            "design_run" => json!(self.design_run),
            "network_open" => json!(self.network_open),
            "update_allow_unsigned" => json!(self.update_allow_unsigned),
            "update_allow_upload" => json!(self.update_allow_upload),
            "app_update_offer" => json!(self.app_update_offer),
            "voice_engine" => json!(self.voice_engine),
            "update_keep_logins" => json!(self.update_keep_logins),
            "mdns_announce" => json!(self.mdns_announce),
            "compat_api" => json!(self.compat_api),
            "compat_write" => json!(self.compat_write),
            "slice_enabled" => json!(self.slice_enabled),
            "bambu_lan_enabled" => json!(self.bambu_lan_enabled),
            "printer3d_lan_enabled" => json!(self.printer3d_lan_enabled),
            "bambu_read_enabled" => json!(self.bambu_read_enabled),
            "bambu_remember_certificate" => json!(self.bambu_remember_certificate),
            "bambu_allow_files_read" => json!(self.bambu_allow_files_read),
            "printers_machines_view" => json!(self.printers_machines_view),
            "bambu_write_enabled" => json!(self.bambu_write_enabled),
            "bambu_write_light_fan_enabled" => json!(self.bambu_write_light_fan_enabled),
            "bambu_write_temperature_enabled" => json!(self.bambu_write_temperature_enabled),
            "bambu_write_print_enabled" => json!(self.bambu_write_print_enabled),
            "phone_files_cnc_enabled" => json!(self.phone_files_cnc_enabled),
            "phone_files_laser_enabled" => json!(self.phone_files_laser_enabled),
            "push_enabled" => json!(self.push_enabled),
            "mqtt_publish_enabled" => json!(self.mqtt_publish_enabled),
            "persist_sessions" => json!(self.persist_sessions),
            "login_ip_limit" => json!(self.login_ip_limit),
            "auth_max_failures" => json!(self.auth_max_failures),
            "auth_lockout_s" => json!(self.auth_lockout_s),
            "auth_refresh_max_hours" => json!(self.auth_refresh_max_hours),
            "password_min_len" => json!(self.password_min_len),
            "password_classes" => json!(self.password_classes),
            "password_deny_name" => json!(self.password_deny_name),
            "backup_enabled" => json!(self.backup_enabled),
            "tokens_manage_accounts" => json!(self.tokens_manage_accounts),
            "printer_idle_heat_off" => json!(self.printer_idle_heat_off),
            "printer_idle_heat_off_min" => json!(self.printer_idle_heat_off_min),
            "job_schedule_enabled" => json!(self.job_schedule_enabled),
            "job_schedule_grace_min" => json!(self.job_schedule_grace_min),
            "hand_motion_enabled" => json!(self.hand_motion_enabled),
            "node_update_enabled" => json!(self.node_update_enabled),
            "fabrication_enabled" => json!(self.fabrication_enabled),
            "pnp_head_check_required" => json!(self.pnp_head_check_required),
            "pnp_head_phone_outputs" => json!(self.pnp_head_phone_outputs),
            "machine_require_if_match" => json!(self.machine_require_if_match),
            _ => return None,
        })
    }

    /// Whether the value of the key is as strict as recommended (the same rule `GET /auth/policy` uses for its `safe`).
    pub fn is_safe(&self, key: &str) -> bool {
        match key {
            "url_token" => !self.url_token,
            "audit_denials" => self.audit_denials,
            "design_run" => !self.design_run,
            "network_open" => !self.network_open,
            "update_allow_unsigned" => !self.update_allow_unsigned,
            "update_allow_upload" => !self.update_allow_upload,
            "app_update_offer" => !self.app_update_offer,
            "voice_engine" => !self.voice_engine,
            "update_keep_logins" => !self.update_keep_logins,
            "mdns_announce" => !self.mdns_announce,
            "compat_api" => !self.compat_api,
            "compat_write" => !self.compat_write,
            "slice_enabled" => !self.slice_enabled,
            "bambu_lan_enabled" => !self.bambu_lan_enabled,
            "bambu_read_enabled" => !self.bambu_read_enabled,
            "bambu_remember_certificate" => !self.bambu_remember_certificate,
            "bambu_allow_files_read" => !self.bambu_allow_files_read,
            "printers_machines_view" => !self.printers_machines_view,
            "bambu_write_enabled" => !self.bambu_write_enabled,
            "bambu_write_light_fan_enabled" => !self.bambu_write_light_fan_enabled,
            "bambu_write_temperature_enabled" => !self.bambu_write_temperature_enabled,
            "bambu_write_print_enabled" => !self.bambu_write_print_enabled,
            "phone_files_cnc_enabled" => !self.phone_files_cnc_enabled,
            "phone_files_laser_enabled" => !self.phone_files_laser_enabled,
            "push_enabled" => !self.push_enabled,
            "mqtt_publish_enabled" => !self.mqtt_publish_enabled,
            "persist_sessions" => !self.persist_sessions,
            "login_ip_limit" => self.login_ip_limit > 0,
            "auth_max_failures" => self.auth_max_failures <= 10,
            "auth_lockout_s" => self.auth_lockout_s >= 10,
            "auth_refresh_max_hours" => self.auth_refresh_max_hours <= 720,
            "password_min_len" => self.password_min_len >= 8,
            "password_classes" => self.password_classes >= 2,
            "password_deny_name" => self.password_deny_name,
            "backup_enabled" => !self.backup_enabled,
            "tokens_manage_accounts" => !self.tokens_manage_accounts,
            "printer_idle_heat_off" => self.printer_idle_heat_off,
            "printer_idle_heat_off_min" => self.printer_idle_heat_off_min <= 30,
            "job_schedule_enabled" => !self.job_schedule_enabled,
            "job_schedule_grace_min" => self.job_schedule_grace_min <= 5,
            "hand_motion_enabled" => !self.hand_motion_enabled,
            "node_update_enabled" => !self.node_update_enabled,
            "fabrication_enabled" => !self.fabrication_enabled,
            "pnp_head_phone_outputs" => !self.pnp_head_phone_outputs,
            "machine_require_if_match" => self.machine_require_if_match,
            _ => true,
        }
    }

    /// Whether going from `before` to these values lowers the security for this key.
    pub fn loosens(&self, before: &Hot, key: &str) -> bool {
        match key {
            // no limit at all is the loosest; among limits, a higher one lets more through
            "login_ip_limit" => match (before.login_ip_limit, self.login_ip_limit) {
                (0, _) => false,
                (_, 0) => true,
                (old, new) => new > old,
            },
            "auth_max_failures" => self.auth_max_failures > before.auth_max_failures,
            "auth_lockout_s" => self.auth_lockout_s < before.auth_lockout_s,
            "auth_refresh_max_hours" => self.auth_refresh_max_hours > before.auth_refresh_max_hours,
            "password_min_len" => self.password_min_len < before.password_min_len,
            "password_classes" => self.password_classes < before.password_classes,
            "printer_idle_heat_off_min" => {
                self.printer_idle_heat_off_min > before.printer_idle_heat_off_min
            }
            "job_schedule_grace_min" => self.job_schedule_grace_min > before.job_schedule_grace_min,
            // off by default and not marked as weak while it is off; taking it off again lowers the security
            "pnp_head_check_required" => {
                before.pnp_head_check_required && !self.pnp_head_check_required
            }
            // on as it comes; switching it on again lets orders reach a real printer
            "printer3d_lan_enabled" => !before.printer3d_lan_enabled && self.printer3d_lan_enabled,
            // a switch: it moved to the side that is not the recommended one
            _ => self.value(key) != before.value(key) && !self.is_safe(key),
        }
    }

    /// Sets a key from a JSON value, with the same ranges `server.cfg` has.
    pub fn set(&mut self, key: &str, value: &Value) -> Result<(), PolicyError> {
        match key {
            "url_token" => self.url_token = flag(value, key)?,
            "audit_denials" => self.audit_denials = flag(value, key)?,
            "design_run" => self.design_run = flag(value, key)?,
            "network_open" => self.network_open = flag(value, key)?,
            "update_allow_unsigned" => self.update_allow_unsigned = flag(value, key)?,
            "update_allow_upload" => self.update_allow_upload = flag(value, key)?,
            "app_update_offer" => self.app_update_offer = flag(value, key)?,
            "voice_engine" => self.voice_engine = flag(value, key)?,
            "update_keep_logins" => self.update_keep_logins = flag(value, key)?,
            "mdns_announce" => self.mdns_announce = flag(value, key)?,
            "compat_api" => self.compat_api = flag(value, key)?,
            "compat_write" => self.compat_write = flag(value, key)?,
            "slice_enabled" => self.slice_enabled = flag(value, key)?,
            "bambu_lan_enabled" => self.bambu_lan_enabled = flag(value, key)?,
            "printer3d_lan_enabled" => self.printer3d_lan_enabled = flag(value, key)?,
            "bambu_read_enabled" => self.bambu_read_enabled = flag(value, key)?,
            "bambu_remember_certificate" => self.bambu_remember_certificate = flag(value, key)?,
            "bambu_allow_files_read" => self.bambu_allow_files_read = flag(value, key)?,
            "printers_machines_view" => self.printers_machines_view = flag(value, key)?,
            "bambu_write_enabled" => self.bambu_write_enabled = flag(value, key)?,
            "bambu_write_light_fan_enabled" => {
                self.bambu_write_light_fan_enabled = flag(value, key)?
            }
            "bambu_write_temperature_enabled" => {
                self.bambu_write_temperature_enabled = flag(value, key)?
            }
            "bambu_write_print_enabled" => self.bambu_write_print_enabled = flag(value, key)?,
            "phone_files_cnc_enabled" => self.phone_files_cnc_enabled = flag(value, key)?,
            "phone_files_laser_enabled" => self.phone_files_laser_enabled = flag(value, key)?,
            "push_enabled" => self.push_enabled = flag(value, key)?,
            "mqtt_publish_enabled" => self.mqtt_publish_enabled = flag(value, key)?,
            "persist_sessions" => self.persist_sessions = flag(value, key)?,
            "login_ip_limit" => self.login_ip_limit = whole(value, key, 0, 1_000)? as u32,
            "auth_max_failures" => self.auth_max_failures = whole(value, key, 1, 100)? as u32,
            "auth_lockout_s" => self.auth_lockout_s = whole(value, key, 1, 86_400)?,
            "auth_refresh_max_hours" => self.auth_refresh_max_hours = whole(value, key, 1, 8_760)?,
            "password_min_len" => self.password_min_len = whole(value, key, 8, 128)? as usize,
            "password_classes" => self.password_classes = whole(value, key, 1, 4)? as usize,
            "password_deny_name" => self.password_deny_name = flag(value, key)?,
            "backup_enabled" => self.backup_enabled = flag(value, key)?,
            "tokens_manage_accounts" => self.tokens_manage_accounts = flag(value, key)?,
            "printer_idle_heat_off" => self.printer_idle_heat_off = flag(value, key)?,
            "printer_idle_heat_off_min" => {
                self.printer_idle_heat_off_min = whole(value, key, 1, 1_440)?
            }
            "job_schedule_enabled" => self.job_schedule_enabled = flag(value, key)?,
            "job_schedule_grace_min" => self.job_schedule_grace_min = whole(value, key, 1, 60)?,
            "hand_motion_enabled" => self.hand_motion_enabled = flag(value, key)?,
            "node_update_enabled" => self.node_update_enabled = flag(value, key)?,
            "fabrication_enabled" => self.fabrication_enabled = flag(value, key)?,
            "pnp_head_check_required" => self.pnp_head_check_required = flag(value, key)?,
            "pnp_head_phone_outputs" => self.pnp_head_phone_outputs = flag(value, key)?,
            "machine_require_if_match" => self.machine_require_if_match = flag(value, key)?,
            other => {
                return Err(PolicyError::Bad(format!(
                    "{other} cannot be changed while the server runs"
                )))
            }
        }
        Ok(())
    }
}

/// The values in force, and the file that keeps the changes.
pub struct Policy {
    path: PathBuf,
    hot: Mutex<Hot>,
    /// `printer3d_lan_enabled` as the drivers of the printers look at it, so that a change is seen by an order that is half way.
    printer_orders: OrderSwitch,
}

impl Policy {
    /// The values of `server.cfg` with the changes kept in `policy.json` of the data folder over them.
    pub fn open(cfg: &ServerConfig, dir: &Path) -> std::io::Result<Policy> {
        let path = dir.join("policy.json");
        let mut hot = Hot::from_config(cfg);
        let saved: Option<serde_json::Map<String, Value>> = store::read_json(&path)?;
        if let Some(map) = saved {
            for (key, value) in &map {
                // a key that this version no longer knows, or a value out of range, is left out: the file of the settings stands
                let _ = hot.set(key, value);
            }
        }
        let printer_orders = OrderSwitch::new(hot.printer3d_lan_enabled);
        Ok(Policy {
            path,
            printer_orders,
            hot: Mutex::new(hot),
        })
    }

    /// The values in force now.
    pub fn get(&self) -> Hot {
        self.hot.locked().clone()
    }

    /// The switch of the orders to the 3D printers on the network: it follows the value in force.
    pub fn printer_orders(&self) -> OrderSwitch {
        self.printer_orders.clone()
    }

    /// Changes one key. Returns the values before and after. A looser value needs `confirm_weak`; nothing changes when it is refused or cannot be kept.
    pub fn change(
        &self,
        key: &str,
        value: &Value,
        confirm_weak: bool,
    ) -> Result<(Hot, Hot), PolicyError> {
        self.change_as(key, value, confirm_weak, true)
    }

    /// [`Policy::change`] for a request: with `proved` false a change that lowers the security is refused. It is looked at against the values in force at
    /// that moment, so another change made in between cannot turn it into a looser one unnoticed.
    pub fn change_as(
        &self,
        key: &str,
        value: &Value,
        confirm_weak: bool,
        proved: bool,
    ) -> Result<(Hot, Hot), PolicyError> {
        let mut guard = self.hot.locked();
        let before = guard.clone();
        let mut after = before.clone();
        after.set(key, value)?;
        if !after.is_safe(key) && !confirm_weak {
            return Err(PolicyError::WeakNeedsConfirm);
        }
        if !proved && after.loosens(&before, key) {
            return Err(PolicyError::NeedsProof);
        }
        // only the keys that were changed here are kept, so a key nobody changed here still follows the file of the settings
        let mut kept: serde_json::Map<String, Value> = store::read_json(&self.path)
            .map_err(|_| PolicyError::Storage)?
            .unwrap_or_default();
        if let Some(v) = after.value(key) {
            kept.insert(key.to_string(), v);
        }
        store::write_json(&self.path, &kept).map_err(|_| PolicyError::Storage)?;
        *guard = after.clone();
        self.printer_orders.set(after.printer3d_lan_enabled);
        Ok((before, after))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn every_key_has_a_value_and_a_rule() {
        let hot = Hot::from_config(&ServerConfig::default());
        for key in KEYS {
            assert!(hot.value(key).is_some(), "{key}");
        }
        // the defaults of the server are the conservative values, except the ones the first version kept as they were
        for key in KEYS {
            if *key != "password_classes" {
                assert!(hot.is_safe(key), "{key} is safe by default");
            }
        }
        assert!(!hot.is_safe("password_classes"));
        assert!(hot.value("session_hours").is_none());
    }

    #[test]
    fn only_a_change_that_lowers_the_security_asks_for_the_proof() {
        let base = Hot::from_config(&ServerConfig::default());
        let moved = |from: &Hot, key: &str, value: Value| {
            let mut to = from.clone();
            to.set(key, &value).unwrap();
            to.loosens(from, key)
        };
        // the key, a value that is stricter than the one in the middle, the middle one and a looser one
        for (key, stricter, middle, looser) in [
            ("login_ip_limit", json!(5), json!(10), json!(20)),
            ("login_ip_limit", json!(5), json!(10), json!(0)),
            ("auth_max_failures", json!(3), json!(5), json!(6)),
            ("auth_lockout_s", json!(600), json!(300), json!(200)),
            ("auth_refresh_max_hours", json!(10), json!(20), json!(30)),
            ("password_min_len", json!(16), json!(14), json!(12)),
            ("password_classes", json!(4), json!(3), json!(2)),
            ("printer_idle_heat_off_min", json!(10), json!(20), json!(30)),
            ("job_schedule_grace_min", json!(1), json!(3), json!(5)),
        ] {
            let mut from = base.clone();
            from.set(key, &middle).unwrap();
            assert!(moved(&from, key, looser), "{key}");
            assert!(!moved(&from, key, stricter), "{key}");
            assert!(!moved(&from, key, middle), "{key}");
        }
        // every switch: one side asks, the other and staying do not
        for key in KEYS {
            let Some(Value::Bool(now)) = base.value(key) else {
                continue;
            };
            let mut other = base.clone();
            other.set(key, &json!(!now)).unwrap();
            let looser = if other.is_safe(key) { &base } else { &other };
            let stricter = if other.is_safe(key) { &other } else { &base };
            assert!(looser.loosens(stricter, key), "{key}");
            assert!(!stricter.loosens(looser, key), "{key}");
            assert!(!looser.loosens(looser, key), "{key}");
        }
    }

    #[test]
    fn values_are_checked_against_the_ranges_of_the_settings() {
        let mut hot = Hot::from_config(&ServerConfig::default());
        assert!(hot.set("password_min_len", &json!(7)).is_err());
        assert!(hot.set("password_min_len", &json!(12)).is_ok());
        assert_eq!(hot.password_min_len, 12);
        assert!(hot.set("auth_max_failures", &json!(0)).is_err());
        assert!(hot.set("auth_lockout_s", &json!("ten")).is_err());
        assert!(hot.set("url_token", &json!(1)).is_err());
        assert!(hot.set("session_hours", &json!(5)).is_err());
        assert!(hot.set("login_ip_limit", &json!(0)).is_ok() && !hot.is_safe("login_ip_limit"));
    }

    #[test]
    fn a_looser_value_needs_the_confirmation_and_a_change_survives_a_restart() {
        let d = dir("change");
        let cfg = ServerConfig::default();
        let policy = Policy::open(&cfg, &d).unwrap();
        assert_eq!(
            policy.change("url_token", &json!(true), false),
            Err(PolicyError::WeakNeedsConfirm)
        );
        assert!(!policy.get().url_token, "nothing changed");
        assert!(!d.join("policy.json").exists(), "nothing was kept");
        let (before, after) = policy.change("url_token", &json!(true), true).unwrap();
        assert!(!before.url_token && after.url_token && policy.get().url_token);
        // stricter values need no confirmation
        assert!(policy.change("password_min_len", &json!(14), false).is_ok());
        let again = Policy::open(&cfg, &d).unwrap();
        assert!(again.get().url_token);
        assert_eq!(again.get().password_min_len, 14);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_announcement_and_the_compatibility_routes_are_off_by_default_and_looser_when_on() {
        let d = dir("mdns");
        let cfg = ServerConfig::default();
        let hot = Hot::from_config(&cfg);
        for key in [
            "mdns_announce",
            "compat_api",
            "compat_write",
            "slice_enabled",
            "bambu_lan_enabled",
            "bambu_read_enabled",
            "bambu_remember_certificate",
            "bambu_allow_files_read",
            "printers_machines_view",
            "persist_sessions",
        ] {
            assert!(
                KEYS.contains(&key),
                "{key} can be changed while the server runs"
            );
            assert!(!RESTART_KEYS.contains(&key), "{key} takes effect at once");
            assert_eq!(hot.value(key), Some(json!(false)));
            assert!(hot.is_safe(key));
        }
        let policy = Policy::open(&cfg, &d).unwrap();
        assert_eq!(
            policy.change("mdns_announce", &json!(true), false),
            Err(PolicyError::WeakNeedsConfirm)
        );
        assert!(!policy.get().mdns_announce);
        assert!(matches!(
            policy.change("compat_api", &json!("on"), true),
            Err(PolicyError::Bad(_))
        ));
        policy.change("mdns_announce", &json!(true), true).unwrap();
        assert!(Policy::open(&cfg, &d).unwrap().get().mdns_announce);
        policy
            .change("mdns_announce", &json!(false), false)
            .unwrap();
        assert!(!Policy::open(&cfg, &d).unwrap().get().mdns_announce);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn opening_the_network_is_a_looser_value_that_needs_the_confirmation_and_survives_a_restart() {
        let d = dir("network");
        let cfg = ServerConfig::default();
        let hot = Hot::from_config(&cfg);
        assert!(!hot.network_open && hot.is_safe("network_open"));
        assert_eq!(hot.value("network_open"), Some(json!(false)));
        assert!(KEYS.contains(&"network_open") && RESTART_KEYS.contains(&"network_open"));
        assert!(RESTART_KEYS.iter().all(|k| KEYS.contains(k)));
        let policy = Policy::open(&cfg, &d).unwrap();
        assert_eq!(
            policy.change("network_open", &json!(true), false),
            Err(PolicyError::WeakNeedsConfirm)
        );
        assert!(!policy.get().network_open && !d.join("policy.json").exists());
        assert!(matches!(
            policy.change("network_open", &json!("yes"), true),
            Err(PolicyError::Bad(_))
        ));
        policy.change("network_open", &json!(true), true).unwrap();
        // the server reads it when it starts: the address it binds follows the kept value
        let again = Policy::open(&cfg, &d).unwrap();
        assert!(again.get().network_open);
        assert_eq!(
            cfg.bind_address(again.get().network_open),
            "0.0.0.0:18200".parse().unwrap()
        );
        // closing it again needs no confirmation
        again.change("network_open", &json!(false), false).unwrap();
        assert!(!Policy::open(&cfg, &d).unwrap().get().network_open);
        let _ = std::fs::remove_dir_all(&d);
    }
}
