// =============================================================================
// EH3D-SERVER - src/latches.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The latches of the emergency stops on the disk, one file for each kind of machine (`latches-<kind>.json` of the data folder: machine and why). A latch is taken
//! off by an administrator who looked at the machine, never by a start of the server. The files are not part of a backup, so a restore never takes a latch away.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use crate::store;
use crate::sync::Locked;

/// The latches of one kind of machine as they are on the disk. Before [`Latches::open`] nothing is written.
#[derive(Default)]
pub struct Latches {
    file: OnceLock<PathBuf>,
    kept: Mutex<BTreeMap<String, String>>,
}

impl Latches {
    /// Names the file and gives what it holds. A file that cannot be read is an error: a server that does not know what is latched does not start.
    pub fn open(&self, data_dir: &Path, kind: &str) -> std::io::Result<BTreeMap<String, String>> {
        let path = data_dir.join(format!("latches-{kind}.json"));
        let found: BTreeMap<String, String> = store::read_json(&path)?.unwrap_or_default();
        *self.kept.locked() = found.clone();
        let _ = self.file.set(path);
        Ok(found)
    }

    /// Writes what is latched now, when it is not what the file holds. `now` is asked with the file in hand, so that the last to write has the last word.
    pub fn keep(&self, now: impl FnOnce() -> BTreeMap<String, String>) {
        let Some(path) = self.file.get() else {
            return;
        };
        let mut kept = self.kept.locked();
        let now = now();
        if *kept == now {
            return;
        }
        match store::write_json(path, &now) {
            Ok(()) => *kept = now,
            Err(e) => eprintln!("eh3d-server: warning: the latches could not be kept: {e}"),
        }
    }
}
