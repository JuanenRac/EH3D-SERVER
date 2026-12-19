// =============================================================================
// EH3D-SERVER - src/limit_memory.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The limits of the machines that were deleted. A machine made again with the id of a deleted one is compared with what that one had, not with the defaults, so
//! deleting and making a machine again does not loosen a limit. They are kept in `removed-machine-limits.json` of the data folder, only the limits (no address, no
//! token). Loosening them is done by editing that file on the computer of the server, with the server stopped.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::store;
use crate::tighten::BungardLimits;

pub const FILE: &str = "removed-machine-limits.json";

#[derive(Serialize, Deserialize, Default)]
struct Book {
    #[serde(default)]
    bungard: BTreeMap<String, BungardLimits>,
    /// By plugin and then by id of the machine: the limits among its settings.
    #[serde(default)]
    plugins: BTreeMap<String, BTreeMap<String, Map<String, Value>>>,
}

pub struct LimitMemory {
    path: PathBuf,
    book: Book,
}

impl LimitMemory {
    /// A file that is damaged is an error: starting without it would forget the limits.
    pub fn open(dir: &Path) -> io::Result<LimitMemory> {
        let path = dir.join(FILE);
        let book = store::read_json(&path)?.unwrap_or_default();
        Ok(LimitMemory { path, book })
    }

    fn save(&self) -> io::Result<()> {
        store::write_json(&self.path, &self.book)
    }

    pub fn bungard(&self, id: &str) -> Option<&BungardLimits> {
        self.book.bungard.get(id)
    }

    pub fn keep_bungard(&mut self, id: &str, limits: BungardLimits) -> io::Result<()> {
        self.book.bungard.insert(id.into(), limits);
        self.save()
    }

    pub fn plugin(&self, plugin: &str, id: &str) -> Option<&Map<String, Value>> {
        self.book.plugins.get(plugin)?.get(id)
    }

    pub fn keep_plugin(
        &mut self,
        plugin: &str,
        id: &str,
        limits: Map<String, Value>,
    ) -> io::Result<()> {
        self.book
            .plugins
            .entry(plugin.into())
            .or_default()
            .insert(id.into(), limits);
        self.save()
    }
}
