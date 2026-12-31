// =============================================================================
// EH3D-SERVER - src/machines.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The machines the server knows: for each one how to reach it (a node over the network, or a simulator), the constants of its
//! configuration files (`DRILLPRO.DCF` and `ROUTEPRO.RCF`, as text) and the values tuned on the real machine (a text in the format of the
//! programs' machine file). The planning of a job takes its numbers from here, so the machine's calibration lives in one place for every
//! client that sends jobs.

use std::io;
use std::path::{Path, PathBuf};

use eh3d_drillpro::protocol::connection::{self, ConnectionConfig, Kind};
use serde::{Deserialize, Serialize};

use crate::spindle;
use crate::store;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Connection {
    /// No machine: the job runs on the built-in simulator.
    Demo,
    /// An EH3D-NODE-BUNGARD on the network.
    Node {
        address: String,
        #[serde(default)]
        token: String,
    },
    /// A GRBL controller on a serial port of the computer the server runs on: it takes free G-code jobs (needs a server built with the `serial` feature).
    Grbl {
        port: String,
        #[serde(default = "default_baud")]
        baud: u32,
    },
}

/// The baud rate of GRBL 1.1.
pub const GRBL_BAUD: u32 = 115_200;

fn default_baud() -> u32 {
    GRBL_BAUD
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct MachineRecord {
    pub id: String,
    pub name: String,
    /// What it is, in free text (for example `ccd-mtc`).
    #[serde(default)]
    pub model: String,
    /// The station (the workshop, the room or the bench) the machine belongs to, as a short name like an id; empty when it has none.
    #[serde(default)]
    pub station: String,
    pub connection: Connection,
    /// The text of `DRILLPRO.DCF`: the machine constants of the drilling program.
    #[serde(default)]
    pub dcf: String,
    /// The text of `ROUTEPRO.RCF`.
    #[serde(default)]
    pub rcf: String,
    /// The values tuned on the real machine, in the format of the programs' machine file (`x_search_hz = 2200` ...). The connection keys in it are ignored.
    #[serde(default)]
    pub cfg: String,
    /// The spindle the machine carries (`original` or `vfd`); empty when it is not said, and then no job is judged against a spindle.
    #[serde(default)]
    pub spindle: String,
    /// What happens to a job that asks for more than the spindle gives: `reject` (the default, also when empty) or `warn`.
    #[serde(default)]
    pub spindle_guard: String,
    /// The limits of each spindle when they are not the starting ones (only the members that differ).
    #[serde(default)]
    pub spindle_original: Option<spindle::Override>,
    #[serde(default)]
    pub spindle_vfd: Option<spindle::Override>,
    /// Whether free G-code jobs on this machine may carry the `$` lines of GRBL (`$H` and the like). Off by default; only an administrator turns it on.
    #[serde(default)]
    pub allow_dollar: bool,
    /// What the machine carries for a G-code job: `laser`, `spindle`, or empty when it is not said. A job that goes on after a stop does not switch
    /// it on again (`M3`, `M4`) until a person confirms that apart, unless this says `spindle`, or says nothing and `spindle` names the one the
    /// machine carries.
    #[serde(default)]
    pub tool_head: String,
    /// The places of the table where the tool must not go, `name x0 y0 z0 x1 y1 z1` in mm of the machine (see [`crate::keepout`]). A G-code job that
    /// goes on after a stop is not resumed when its way back would go through one.
    #[serde(default)]
    pub keepouts: Vec<String>,
    /// How much bigger each box is tested, in mm; 1 when not said.
    #[serde(default)]
    pub keepout_margin_mm: Option<f64>,
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum MachineError {
    BadId,
    BadName,
    /// The name of a station is written like an id.
    BadStation,
    Exists,
    Unknown,
    /// A node needs its address.
    BadAddress,
    /// The token that is kept is for the old address: a new address needs the token again.
    TokenNeeded,
    /// The tuning text does not parse (a typo is an error, never a silent default).
    BadCfg,
    BadDcf,
    /// The spindle, the switch or the limits are not valid.
    BadSpindle,
    /// A keep-out box or the margin of the boxes is not valid.
    BadKeepout,
    Storage,
}

impl MachineError {
    pub fn code(self) -> &'static str {
        match self {
            MachineError::BadId => "bad_id",
            MachineError::BadName => "bad_name",
            MachineError::BadStation => "bad_station",
            MachineError::Exists => "machine_exists",
            MachineError::Unknown => "unknown_machine",
            MachineError::BadAddress => "bad_address",
            MachineError::BadCfg => "bad_cfg",
            MachineError::BadDcf => "bad_dcf",
            MachineError::BadSpindle => "bad_spindle",
            MachineError::BadKeepout => "bad_keepout",
            MachineError::Storage => "storage",
            MachineError::TokenNeeded => "token_needed",
        }
    }
}

pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 32
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// True for the keys of the tuning text that hold a secret (`head_token`, `node_token`, any `*_token` or `*password`).
fn is_secret_key(key: &str) -> bool {
    let k = key.trim().to_ascii_lowercase();
    k == "token" || k.ends_with("_token") || k.contains("password") || k.ends_with("_secret")
}

fn cfg_pair(line: &str) -> Option<(&str, &str)> {
    let t = line.trim_start();
    if t.starts_with('#') {
        return None;
    }
    let (k, v) = t.split_once('=')?;
    Some((k, v))
}

/// The tuning text as the API shows it: the secrets keep their key and lose their value.
pub fn redact_cfg(cfg: &str) -> String {
    let mut out = String::with_capacity(cfg.len());
    for line in cfg.split_inclusive('\n') {
        match cfg_pair(line) {
            Some((k, _)) if is_secret_key(k) => {
                out.push_str(k.trim());
                out.push_str(" =");
                if line.ends_with('\n') {
                    out.push('\n');
                }
            }
            _ => out.push_str(line),
        }
    }
    out
}

/// Puts back the secrets the panel left empty (it never saw them) from the text that was stored.
fn restore_secrets(new: &str, old: &str) -> String {
    let mut out = String::with_capacity(new.len());
    for line in new.split_inclusive('\n') {
        if let Some((k, v)) = cfg_pair(line) {
            if is_secret_key(k) && v.trim().is_empty() {
                let kept = old.lines().find_map(|l| match cfg_pair(l) {
                    Some((ok, ov)) if ok.trim() == k.trim() => Some(ov.trim().to_string()),
                    _ => None,
                });
                if let Some(value) = kept {
                    out.push_str(&format!("{} = {}", k.trim(), value));
                    if line.ends_with('\n') {
                        out.push('\n');
                    }
                    continue;
                }
            }
        }
        out.push_str(line);
    }
    out
}

/// The key of the tuning text with the SHA-256 fingerprint of the certificate of the node of the drill head, for a `head_address` written `https://`. It is read by
/// this server alone: the reader of the machine files of the programs does not get it.
const HEAD_CERTIFICATE: &str = "head_certificate";

/// The tuning text without the line of the certificate of the node (an empty line stays in its place), and what that line says.
fn take_head_certificate(cfg: &str) -> (String, Option<String>) {
    let mut certificate = None;
    let mut rest = String::with_capacity(cfg.len());
    for line in cfg.split_inclusive('\n') {
        match cfg_pair(line) {
            Some((k, v)) if k.trim().eq_ignore_ascii_case(HEAD_CERTIFICATE) => {
                certificate = Some(v.trim().to_string()).filter(|v| !v.is_empty());
                if line.ends_with('\n') {
                    rest.push('\n');
                }
            }
            _ => rest.push_str(line),
        }
    }
    (rest, certificate)
}

/// The value of `head_address` in a tuning text.
fn head_address_of(cfg: &str) -> Option<&str> {
    cfg.lines()
        .filter_map(cfg_pair)
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("head_address"))
        .map(|(_, v)| v.trim())
        .next_back()
}

impl MachineRecord {
    /// The fingerprint saved for the certificate of the node of the drill head, as 64 lowercase hexadecimal digits.
    pub fn head_certificate(&self) -> Result<Option<String>, MachineError> {
        take_head_certificate(&self.cfg)
            .1
            .map(|text| crate::bambu::normalize_fingerprint(&text).ok_or(MachineError::BadCfg))
            .transpose()
    }

    /// The connection of the programs' library for this machine: the tuning text, with the way to reach it from here.
    pub fn connection_config(&self) -> Result<ConnectionConfig, MachineError> {
        self.head_certificate()?;
        let mut c = connection::parse(&take_head_certificate(&self.cfg).0)
            .map_err(|_| MachineError::BadCfg)?;
        match &self.connection {
            Connection::Demo => {
                c.kind = Kind::Demo;
                // the simulator never raises the control unit's home line: searches are sent in full, as the programs' own simulator does
                c.home_signal = false;
            }
            Connection::Node { address, token } => {
                c.kind = Kind::Node;
                c.node_address = address.clone();
                c.node_token = token.clone();
            }
            Connection::Grbl { .. } => {
                // a GRBL machine takes no drilling or routing job (the planning refuses them); this keeps the tuning text valid
                c.kind = Kind::Demo;
                c.home_signal = false;
            }
        }
        Ok(c)
    }

    /// Whether the machine takes drilling and routing jobs (the Bungard ones, through a node or the simulator).
    pub fn takes_drill_and_route(&self) -> bool {
        !matches!(self.connection, Connection::Grbl { .. })
    }

    /// Whether the machine takes free G-code jobs (the simulator and GRBL; a node of a Bungard machine takes only its own jobs).
    pub fn takes_gcode(&self) -> bool {
        !matches!(self.connection, Connection::Node { .. })
    }

    pub fn validate(&self) -> Result<(), MachineError> {
        if !valid_id(&self.id) {
            return Err(MachineError::BadId);
        }
        if self.name.trim().is_empty() || self.name.len() > 64 {
            return Err(MachineError::BadName);
        }
        if !self.station.is_empty() && !valid_id(&self.station) {
            return Err(MachineError::BadStation);
        }
        if let Connection::Node { address, .. } = &self.connection {
            if address.trim().is_empty() || !address.contains(':') {
                return Err(MachineError::BadAddress);
            }
        }
        if let Connection::Grbl { port, baud } = &self.connection {
            if port.trim().is_empty()
                || port.contains(['@', ' '])
                || !(1200..=2_000_000).contains(baud)
            {
                return Err(MachineError::BadAddress);
            }
        }
        self.connection_config()?;
        self.spindle_check()?;
        self.keepout_check()?;
        for text in [&self.dcf, &self.rcf] {
            if !text.trim().is_empty()
                && eh3d_drillpro::config::parse(text)
                    .and_then(|c| c.settings())
                    .is_none()
            {
                return Err(MachineError::BadDcf);
            }
        }
        Ok(())
    }

    /// The limits of spindle `id` as this machine has them: the starting ones with what was changed on top.
    pub fn limits_of(&self, id: &str) -> Option<spindle::Limits> {
        let change = match id {
            "original" => self.spindle_original,
            "vfd" => self.spindle_vfd,
            _ => return None,
        };
        change.unwrap_or_default().over(id)
    }

    /// The spindle the jobs of this machine are judged against: none when the machine does not say which it carries.
    pub fn spindle_guard_for_jobs(&self) -> Option<spindle::Guard> {
        let limits = self.limits_of(&self.spindle)?;
        Some(spindle::Guard {
            limits,
            mode: spindle::Mode::parse(&self.spindle_guard).unwrap_or(spindle::Mode::Reject),
        })
    }

    /// Whether the machine is said to carry a laser.
    pub fn is_laser(&self) -> bool {
        self.tool_head == "laser"
    }

    /// Whether a job that goes on after a stop asks a person apart before it switches the spindle or the laser on again.
    pub fn confirms_power_on(&self) -> bool {
        match self.tool_head.as_str() {
            "laser" => true,
            "spindle" => false,
            _ => self.spindle.is_empty(),
        }
    }

    /// How much bigger the keep-out boxes are tested, in mm.
    pub fn keepout_margin(&self) -> f64 {
        self.keepout_margin_mm
            .unwrap_or(crate::keepout::DEFAULT_MARGIN_MM)
    }

    fn keepout_check(&self) -> Result<(), MachineError> {
        let margin = self.keepout_margin();
        if self.keepouts.len() > crate::keepout::MAX_BOXES
            || !(0.0..=100.0).contains(&margin)
            || self
                .keepouts
                .iter()
                .any(|b| crate::keepout::KeepOut::parse(b).is_none())
        {
            return Err(MachineError::BadKeepout);
        }
        Ok(())
    }

    fn spindle_check(&self) -> Result<(), MachineError> {
        if !matches!(self.tool_head.as_str(), "" | "spindle" | "laser") {
            return Err(MachineError::BadSpindle);
        }
        if !self.spindle.is_empty() && !spindle::IDS.contains(&self.spindle.as_str()) {
            return Err(MachineError::BadSpindle);
        }
        if spindle::Mode::parse(&self.spindle_guard).is_none() {
            return Err(MachineError::BadSpindle);
        }
        for id in spindle::IDS {
            if !self.limits_of(id).is_some_and(|l| l.valid()) {
                return Err(MachineError::BadSpindle);
            }
        }
        Ok(())
    }

    /// The spindle of the machine as the API shows it: which one it carries, the switch, the limits of both and the top speed the node of the machine should be set to.
    pub fn spindle_view(&self) -> serde_json::Value {
        let limits = |id: &str| serde_json::to_value(self.limits_of(id)).unwrap_or_default();
        let mode = spindle::Mode::parse(&self.spindle_guard).unwrap_or(spindle::Mode::Reject);
        serde_json::json!({
            "spindle": self.spindle,
            "guard": mode.word(),
            "limits": { "original": limits("original"), "vfd": limits("vfd") },
            "active": self.limits_of(&self.spindle).map(|l| serde_json::to_value(l).unwrap_or_default()),
            "node_max_rpm": self.limits_of(&self.spindle).map(|l| l.max_rpm),
        })
    }

    /// What the API shows: everything but the node's token, with a flag that says whether there is one.
    pub fn public(&self) -> serde_json::Value {
        let (kind, address, token_set) = match &self.connection {
            Connection::Demo => ("demo", String::new(), false),
            Connection::Node { address, token } => ("node", address.clone(), !token.is_empty()),
            Connection::Grbl { port, .. } => ("grbl", port.clone(), false),
        };
        let mut connection =
            serde_json::json!({ "kind": kind, "address": address, "token_set": token_set });
        if let Connection::Grbl { port, baud } = &self.connection {
            connection["port"] = serde_json::json!(port);
            connection["baud"] = serde_json::json!(baud);
        }
        serde_json::json!({
            "id": self.id, "name": self.name, "model": self.model, "station": self.station,
            "connection": connection,
            "dcf": self.dcf, "rcf": self.rcf, "cfg": redact_cfg(&self.cfg),
            "spindle": self.spindle, "spindle_guard": self.spindle_guard,
            "spindle_original": self.spindle_original, "spindle_vfd": self.spindle_vfd,
            "allow_dollar": self.allow_dollar,
            "tool_head": self.tool_head,
            "keepouts": self.keepouts,
            "keepout_margin_mm": self.keepout_margin(),
        })
    }
}

pub struct Machines {
    path: PathBuf,
    list: Vec<MachineRecord>,
}

impl Machines {
    pub fn open(dir: &Path) -> io::Result<Machines> {
        let path = dir.join("machines.json");
        let list: Vec<MachineRecord> = store::read_json(&path)?.unwrap_or_default();
        Ok(Machines { path, list })
    }

    fn save(&self) -> Result<(), MachineError> {
        store::write_json(&self.path, &self.list).map_err(|_| MachineError::Storage)
    }

    pub fn list(&self) -> &[MachineRecord] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&MachineRecord> {
        self.list.iter().find(|m| m.id == id)
    }

    pub fn add(&mut self, record: MachineRecord) -> Result<(), MachineError> {
        record.validate()?;
        if self.get(&record.id).is_some() {
            return Err(MachineError::Exists);
        }
        let mut list = self.list.clone();
        list.push(record);
        self.keep(list)
    }

    /// Takes `list` as the machines only if the disk takes it.
    fn keep(&mut self, list: Vec<MachineRecord>) -> Result<(), MachineError> {
        let before = std::mem::replace(&mut self.list, list);
        let saved = self.save();
        if saved.is_err() {
            self.list = before;
        }
        saved
    }

    /// Replaces a machine. A node's token that is left empty in `record` stays as it was, so the panel never has to know it.
    pub fn replace(&mut self, mut record: MachineRecord) -> Result<(), MachineError> {
        let index = self
            .list
            .iter()
            .position(|m| m.id == record.id)
            .ok_or(MachineError::Unknown)?;
        if let (
            Connection::Node { address, token },
            Connection::Node {
                address: was,
                token: old,
            },
        ) = (&record.connection, &self.list[index].connection)
        {
            if token.is_empty() && !old.is_empty() && address != was {
                return Err(MachineError::TokenNeeded);
            }
            if token.is_empty() {
                record.connection = Connection::Node {
                    address: address.clone(),
                    token: old.clone(),
                };
            }
        }
        // the token kept for a node reached over TLS is not handed to an address that would send it in the clear
        let old = &self.list[index].cfg;
        let secure = |a: &str| crate::head::Place::https_host(a).is_some();
        let token_left_empty = record
            .cfg
            .lines()
            .filter_map(cfg_pair)
            .any(|(k, v)| k.trim().eq_ignore_ascii_case("head_token") && v.trim().is_empty());
        let token_kept = old
            .lines()
            .filter_map(cfg_pair)
            .any(|(k, v)| k.trim().eq_ignore_ascii_case("head_token") && !v.trim().is_empty());
        if token_left_empty
            && token_kept
            && head_address_of(old).is_some_and(secure)
            && !head_address_of(&record.cfg).is_some_and(secure)
        {
            return Err(MachineError::TokenNeeded);
        }
        record.cfg = restore_secrets(&record.cfg, old);
        record.validate()?;
        let mut list = self.list.clone();
        list[index] = record;
        self.keep(list)
    }

    /// Changes a machine in place with `change` and keeps the result only if it is valid.
    pub fn edit(
        &mut self,
        id: &str,
        change: impl FnOnce(&mut MachineRecord),
    ) -> Result<MachineRecord, MachineError> {
        let index = self
            .list
            .iter()
            .position(|m| m.id == id)
            .ok_or(MachineError::Unknown)?;
        let mut record = self.list[index].clone();
        change(&mut record);
        record.validate()?;
        let mut list = self.list.clone();
        list[index] = record.clone();
        self.keep(list)?;
        Ok(record)
    }

    pub fn remove(&mut self, id: &str) -> Result<(), MachineError> {
        let index = self
            .list
            .iter()
            .position(|m| m.id == id)
            .ok_or(MachineError::Unknown)?;
        let mut list = self.list.clone();
        list.remove(index);
        self.keep(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn demo(id: &str) -> MachineRecord {
        MachineRecord {
            id: id.into(),
            name: "Bungard".into(),
            model: "ccd-mtc".into(),
            station: String::new(),
            connection: Connection::Demo,
            dcf: String::new(),
            rcf: String::new(),
            cfg: String::new(),
            spindle: String::new(),
            spindle_guard: String::new(),
            spindle_original: None,
            spindle_vfd: None,
            allow_dollar: false,
            tool_head: String::new(),
            keepouts: Vec::new(),
            keepout_margin_mm: None,
        }
    }

    fn dir(name: &str) -> PathBuf {
        let d =
            std::env::temp_dir().join(format!("eh3d-server-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn ids_are_short_lowercase_words() {
        assert!(
            valid_id("bungard-1")
                && !valid_id("")
                && !valid_id("Bungard")
                && !valid_id("a b")
                && !valid_id(&"x".repeat(33))
        );
    }

    #[test]
    fn a_machine_is_added_replaced_and_removed_and_kept_on_disk() {
        let d = dir("machines-a");
        let mut m = Machines::open(&d).unwrap();
        m.add(demo("one")).unwrap();
        assert_eq!(m.add(demo("one")), Err(MachineError::Exists));
        assert_eq!(m.add(demo("Bad Id")), Err(MachineError::BadId));
        let mut changed = demo("one");
        changed.name = "Another".into();
        m.replace(changed).unwrap();
        assert_eq!(
            Machines::open(&d).unwrap().get("one").unwrap().name,
            "Another"
        );
        assert_eq!(m.replace(demo("two")), Err(MachineError::Unknown));
        m.remove("one").unwrap();
        assert!(m.list().is_empty());
        assert_eq!(m.remove("one"), Err(MachineError::Unknown));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_node_needs_an_address_and_its_token_is_never_shown_nor_lost_on_an_update() {
        let d = dir("machines-b");
        let mut m = Machines::open(&d).unwrap();
        let mut node = demo("node");
        node.connection = Connection::Node {
            address: String::new(),
            token: "secret-token".into(),
        };
        assert_eq!(m.add(node.clone()), Err(MachineError::BadAddress));
        node.connection = Connection::Node {
            address: "192.168.0.50:5800".into(),
            token: "secret-token".into(),
        };
        m.add(node.clone()).unwrap();
        let shown = m.get("node").unwrap().public().to_string();
        assert!(!shown.contains("secret-token") && shown.contains("\"token_set\":true"));
        // an update that leaves the token empty keeps the one stored
        node.name = "Renamed".into();
        node.connection = Connection::Node {
            address: "192.168.0.50:5800".into(),
            token: String::new(),
        };
        m.replace(node.clone()).unwrap();
        let stored = |m: &Machines| match &m.get("node").unwrap().connection {
            Connection::Node { address, token } => (address.clone(), token.clone()),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            stored(&m),
            ("192.168.0.50:5800".into(), "secret-token".into())
        );
        // another address needs the token written again: the stored one is not sent there
        node.connection = Connection::Node {
            address: "192.168.0.51:5800".into(),
            token: String::new(),
        };
        assert_eq!(m.replace(node.clone()), Err(MachineError::TokenNeeded));
        assert_eq!(
            stored(&m),
            ("192.168.0.50:5800".into(), "secret-token".into())
        );
        node.connection = Connection::Node {
            address: "192.168.0.51:5800".into(),
            token: "other-token".into(),
        };
        m.replace(node).unwrap();
        assert_eq!(
            stored(&m),
            ("192.168.0.51:5800".into(), "other-token".into())
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_tuning_text_is_checked_and_becomes_the_connection_of_the_library() {
        let mut r = demo("tuned");
        r.cfg = "y_search_hz = 2000\nunstick_mm = 8\nspindle = node\n".into();
        r.validate().unwrap();
        let c = r.connection_config().unwrap();
        assert_eq!(
            (
                c.tuning.y_search_hz,
                c.tuning.unstick_mm,
                c.tuning.spindle_node
            ),
            (2000.0, 8.0, true)
        );
        assert_eq!(c.kind, Kind::Demo);
        r.cfg = "y_serch_hz = 2000\n".into();
        assert_eq!(r.validate(), Err(MachineError::BadCfg));
        // whatever the text says about the connection, the record decides
        r.cfg = "connection = usb\nusb_port = COM9\n".into();
        assert_eq!(r.connection_config().unwrap().kind, Kind::Demo);
        r.connection = Connection::Node {
            address: "10.0.0.2:5800".into(),
            token: "t".into(),
        };
        let c = r.connection_config().unwrap();
        assert_eq!(
            (c.kind, c.node_address.as_str(), c.node_token.as_str()),
            (Kind::Node, "10.0.0.2:5800", "t")
        );
    }

    #[test]
    fn the_secrets_of_the_tuning_text_are_not_shown_and_survive_an_edit() {
        let mut r = demo("secret");
        r.cfg = "y_search_hz = 2000\nhead_token = SECRETHEAD123\nnode_token=abc\n".into();
        let shown = r.public().to_string();
        assert!(!shown.contains("SECRETHEAD123") && !shown.contains("abc"));
        assert!(shown.contains("head_token ="));
        let mut m = Machines {
            path: std::env::temp_dir().join(format!("eh3d_secret_{}.json", std::process::id())),
            list: vec![r.clone()],
        };
        let mut edited = r.clone();
        edited.cfg = redact_cfg(&r.cfg);
        m.replace(edited).unwrap();
        assert!(m
            .get("secret")
            .unwrap()
            .cfg
            .contains("head_token = SECRETHEAD123"));
        assert!(m.get("secret").unwrap().cfg.contains("node_token = abc"));
        let _ = std::fs::remove_file(&m.path);
    }

    #[test]
    fn the_certificate_of_the_head_node_is_read_by_the_server_and_a_bad_one_refused() {
        let mut r = demo("cert");
        r.cfg = format!(
            "head_node = server\nhead_address = https://head.local\nhead_certificate = {}\n",
            "AB:".repeat(31) + "AB"
        );
        r.validate().unwrap();
        assert_eq!(r.head_certificate(), Ok(Some("ab".repeat(32))));
        assert_eq!(
            r.connection_config().unwrap().head_address,
            "https://head.local"
        );
        r.cfg = "head_certificate = abc\n".into();
        assert_eq!(r.validate(), Err(MachineError::BadCfg));
    }

    #[test]
    fn the_kept_head_token_is_not_moved_to_plain_http() {
        let mut r = demo("down");
        r.cfg = "head_address = https://head.local\nhead_token = headtoken12\n".into();
        let mut m = Machines {
            path: std::env::temp_dir().join(format!("eh3d_down_{}.json", std::process::id())),
            list: vec![r.clone()],
        };
        let mut plain = r.clone();
        plain.cfg = "head_address = head.local\nhead_token =\n".into();
        assert_eq!(m.replace(plain), Err(MachineError::TokenNeeded));
        let mut same = r.clone();
        same.cfg = redact_cfg(&r.cfg);
        m.replace(same).unwrap();
        assert!(m.get("down").unwrap().cfg.contains("headtoken12"));
        let _ = std::fs::remove_file(&m.path);
    }

    #[test]
    fn a_configuration_file_that_is_not_one_is_refused() {
        let mut r = demo("dcf");
        r.dcf = "this is not a DCF".into();
        assert_eq!(r.validate(), Err(MachineError::BadDcf));
    }

    #[test]
    fn a_change_the_disk_does_not_take_is_not_kept() {
        let d = dir("machines-disk");
        let mut m = Machines::open(&d).unwrap();
        m.add(demo("one")).unwrap();
        // a folder where the file was: nothing can be written over it
        std::fs::remove_file(d.join("machines.json")).unwrap();
        std::fs::create_dir_all(d.join("machines.json").join("in-the-way")).unwrap();
        assert_eq!(m.add(demo("two")), Err(MachineError::Storage));
        assert!(m.get("two").is_none());
        let renamed = m.edit("one", |r| r.name = "Other".into());
        assert_eq!(renamed.err(), Some(MachineError::Storage));
        assert_eq!(m.get("one").unwrap().name, "Bungard");
        assert_eq!(m.remove("one"), Err(MachineError::Storage));
        assert!(m.get("one").is_some());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_token_kept_of_a_node_is_not_sent_to_another_address() {
        let d = dir("machines-token");
        let mut m = Machines::open(&d).unwrap();
        let mut node = demo("one");
        node.connection = Connection::Node {
            address: "10.0.0.2:80".into(),
            token: "key".into(),
        };
        m.add(node.clone()).unwrap();
        node.connection = Connection::Node {
            address: "10.0.0.9:80".into(),
            token: String::new(),
        };
        assert_eq!(m.replace(node), Err(MachineError::TokenNeeded));
        let _ = std::fs::remove_dir_all(&d);
    }
}
