// =============================================================================
// EH3D-SERVER - src/backup.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The encrypted backup of the data folder and its restore.
//!
//! **The file.** A header in the clear (magic `EH3DBKUP`, the version of the format, the costs of Argon2id, a random salt and a random nonce prefix) and then the
//! contents in chunks of 64 KiB, each sealed with XChaCha20-Poly1305. The 32 byte key comes from the password of whoever makes the backup (Argon2id, RFC 9106);
//! the password is in no file and in no log. The header is authenticated with every chunk, the nonce of a chunk holds its number and says whether it is the last
//! one, so a changed byte, a chunk that was moved and a file that was cut short are all refused. A wrong password and a damaged file give the same refusal.
//!
//! **The contents** (inside the seal) are the version of the server and the moment, and then each file of the data folder with its path and its length.
//!
//! **The restore** is in two steps, so that a running server never has its files changed under it: the file is opened and verified whole into
//! `restore-pending/` of the data folder, and the next start of the server moves the files it replaces to `restore-previous-<time>/` (nothing is deleted) and
//! puts the restored ones in their place, before it reads anything.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{aead::AeadInOut, KeyInit, Tag, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde_json::{json, Value};

/// The fewest characters of the password of a backup.
pub const PASSWORD_MIN: usize = 12;
/// The most bytes of the password of a backup.
pub const PASSWORD_MAX: usize = 1024;

const MAGIC: &[u8; 8] = b"EH3DBKUP";
const FORMAT: u8 = 1;
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const SALT: usize = 16;
const PREFIX: usize = 19;
/// The length of the header in the clear.
pub const HEADER: usize = 8 + 1 + 12 + SALT + PREFIX;

/// The costs of Argon2id of a new backup: 64 MiB, 3 passes, 1 lane.
const COST: (u32, u32, u32) = (64 * 1024, 3, 1);
/// The most a file may ask of the computer that opens it.
const COST_MAX: (u32, u32, u32) = (256 * 1024, 10, 4);

/// The folder of a restore that was verified and waits for the next start.
pub const PENDING_DIR: &str = "restore-pending";
/// The encrypted file that was uploaded to be restored.
pub const UPLOAD_FILE: &str = "restore-upload.bin";
/// The start of the name of the folders that keep what a restore replaced.
pub const PREVIOUS_PREFIX: &str = "restore-previous-";

/// What the server itself keeps in the data folder: a restore moves these aside also when the backup has none of them, so that nothing of the present state is
/// mixed with the restored one. The audit is not here: it is kept as it is.
const OWN_NAMES: [&str; 39] = [
    "work-schedules.json",
    "pnp-processes.json",
    "laser-material-tests.json",
    "users.json",
    "totp.json",
    "totp.key",
    "tokens.json",
    "stations.json",
    "sessions.json",
    "sessions-update.json",
    "machines.json",
    "removed-machine-limits.json",
    "jobs.json",
    "requests",
    "eh3d-jobs.log",
    "eh3d-jobs.log.1",
    "compat-keys.json",
    "compat-writers.json",
    "printers.json",
    "printer-secrets.json",
    "printer-history.json",
    "pnp-nodes.json",
    "pnp-machines.json",
    "node-update.json",
    "projects.json",
    "pstore",
    "catalogs",
    "inspect",
    "push_devices.json",
    "policy.json",
    "work-machines.json",
    "work-jobs.json",
    "tasks.json",
    "artifacts.json",
    "uploads.json",
    "blobs",
    "uploads",
    "bambu-certificates.json",
    "bambu-heat-off.json",
];

/// Why a backup was not made or opened.
#[derive(Debug)]
pub enum BackupError {
    /// The password is not the one of the file, or the file is damaged, cut short or is not a backup.
    NotOpened,
    /// The backup was made by a newer server than this one.
    Newer(String),
    Io(io::Error),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BackupError::NotOpened => f.write_str("wrong password or damaged file"),
            BackupError::Newer(v) => write!(f, "the backup was made by the newer server {v}"),
            BackupError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for BackupError {
    fn from(e: io::Error) -> Self {
        // the reader of the sealed chunks says `InvalidData` for everything that is not the file the password made
        match e.kind() {
            io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => BackupError::NotOpened,
            _ => BackupError::Io(e),
        }
    }
}

/// The password of a backup: never shown, never written, and overwritten when it is dropped.
pub struct Password(Vec<u8>);

impl Password {
    /// The password of a new backup: at least [`PASSWORD_MIN`] characters and at most [`PASSWORD_MAX`] bytes.
    pub fn for_new(text: String) -> Option<Password> {
        let long_enough = text.chars().count() >= PASSWORD_MIN;
        Password::given(text).filter(|_| long_enough)
    }

    /// A password that opens a backup.
    pub fn given(text: String) -> Option<Password> {
        let password = Password(text.into_bytes());
        (!password.0.is_empty() && password.0.len() <= PASSWORD_MAX).then_some(password)
    }
}

impl Drop for Password {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&self.0);
    }
}

fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not opened")
}

fn cipher_of(
    password: &Password,
    salt: &[u8],
    cost: (u32, u32, u32),
) -> io::Result<XChaCha20Poly1305> {
    let params = Params::new(cost.0, cost.1, cost.2, Some(32)).map_err(|_| damaged())?;
    let mut key = [0u8; 32];
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(&password.0, salt, &mut key)
        .map_err(|_| io::Error::other("the key could not be derived from the password"))?;
    let cipher = XChaCha20Poly1305::new_from_slice(&key).map_err(|_| damaged());
    key.fill(0);
    std::hint::black_box(&key);
    cipher
}

/// The header of a new backup and the cipher its chunks are sealed with.
pub struct Seal {
    header: [u8; HEADER],
    cipher: XChaCha20Poly1305,
}

/// Draws the salt and the nonce prefix and derives the key. This is the slow step (it is meant to be).
pub fn seal_with(password: &Password) -> io::Result<Seal> {
    let mut header = [0u8; HEADER];
    header[..8].copy_from_slice(MAGIC);
    header[8] = FORMAT;
    header[9..13].copy_from_slice(&COST.0.to_le_bytes());
    header[13..17].copy_from_slice(&COST.1.to_le_bytes());
    header[17..21].copy_from_slice(&COST.2.to_le_bytes());
    rand::rngs::OsRng.fill_bytes(&mut header[21..]);
    let cipher = cipher_of(password, &header[21..21 + SALT], COST)?;
    Ok(Seal { header, cipher })
}

fn nonce_of(header: &[u8; HEADER], number: u32, last: bool) -> [u8; 24] {
    let mut nonce = [0u8; 24];
    nonce[..PREFIX].copy_from_slice(&header[21 + SALT..]);
    nonce[PREFIX..PREFIX + 4].copy_from_slice(&number.to_be_bytes());
    nonce[23] = u8::from(last);
    nonce
}

/// Writes what it is given as sealed chunks.
struct Sealer<'a> {
    out: &'a mut dyn Write,
    seal: Seal,
    number: u32,
    held: Vec<u8>,
}

impl Sealer<'_> {
    fn chunk(&mut self, length: usize, last: bool) -> io::Result<()> {
        let mut body: Vec<u8> = self.held.drain(..length).collect();
        let nonce = nonce_of(&self.seal.header, self.number, last);
        let tag = self
            .seal
            .cipher
            .encrypt_inout_detached(
                <&XNonce>::from(&nonce),
                &self.seal.header,
                body.as_mut_slice().into(),
            )
            .map_err(|_| io::Error::other("a chunk could not be sealed"))?;
        self.number = self
            .number
            .checked_add(1)
            .ok_or_else(|| io::Error::other("the backup is too large"))?;
        body.extend_from_slice(tag.as_slice());
        self.out.write_all(&body)
    }

    fn finish(mut self) -> io::Result<()> {
        let length = self.held.len();
        self.chunk(length, true)?;
        self.out.flush()
    }
}

impl Write for Sealer<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.held.extend_from_slice(data);
        while self.held.len() > CHUNK {
            self.chunk(CHUNK, false)?;
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reads sealed chunks back. Every byte it hands out was authenticated.
struct Opener<'a> {
    input: &'a mut dyn Read,
    header: [u8; HEADER],
    cipher: XChaCha20Poly1305,
    number: u32,
    /// The byte read ahead to know whether a chunk is the last one.
    ahead: Option<u8>,
    plain: Vec<u8>,
    at: usize,
    ended: bool,
}

fn read_full(input: &mut dyn Read, into: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < into.len() {
        match input.read(&mut into[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

impl<'a> Opener<'a> {
    fn new(input: &'a mut dyn Read, password: &Password) -> io::Result<Opener<'a>> {
        let mut header = [0u8; HEADER];
        input.read_exact(&mut header)?;
        if &header[..8] != MAGIC || header[8] != FORMAT {
            return Err(damaged());
        }
        let number =
            |at: usize| u32::from_le_bytes(header[at..at + 4].try_into().expect("4 bytes"));
        let cost = (number(9), number(13), number(17));
        // checked before the password is used: a made-up header cannot exhaust the computer
        if cost.0 > COST_MAX.0 || cost.1 > COST_MAX.1 || cost.2 > COST_MAX.2 {
            return Err(damaged());
        }
        let cipher = cipher_of(password, &header[21..21 + SALT], cost)?;
        Ok(Opener {
            input,
            header,
            cipher,
            number: 0,
            ahead: None,
            plain: Vec::new(),
            at: 0,
            ended: false,
        })
    }

    fn next_chunk(&mut self) -> io::Result<()> {
        let mut block = vec![0u8; CHUNK + TAG + 1];
        let mut got = 0;
        if let Some(byte) = self.ahead.take() {
            block[0] = byte;
            got = 1;
        }
        got += read_full(self.input, &mut block[got..])?;
        let last = got <= CHUNK + TAG;
        if !last {
            self.ahead = Some(block[CHUNK + TAG]);
            got = CHUNK + TAG;
        }
        if got < TAG {
            return Err(damaged());
        }
        let tag: [u8; TAG] = block[got - TAG..got].try_into().map_err(|_| damaged())?;
        block.truncate(got - TAG);
        let nonce = nonce_of(&self.header, self.number, last);
        self.cipher
            .decrypt_inout_detached(
                <&XNonce>::from(&nonce),
                &self.header,
                block.as_mut_slice().into(),
                <&Tag>::from(&tag),
            )
            .map_err(|_| damaged())?;
        self.number = self.number.checked_add(1).ok_or_else(damaged)?;
        self.plain = block;
        self.at = 0;
        self.ended = last;
        Ok(())
    }
}

impl Read for Opener<'_> {
    fn read(&mut self, into: &mut [u8]) -> io::Result<usize> {
        while self.at >= self.plain.len() {
            if self.ended {
                return Ok(0);
            }
            self.next_chunk()?;
        }
        let n = into.len().min(self.plain.len() - self.at);
        into[..n].copy_from_slice(&self.plain[self.at..self.at + n]);
        self.at += n;
        Ok(n)
    }
}

/// A path as a backup may name it: relative, with `/`, and every part a plain name.
fn safe_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= 1024
        && path.split('/').count() <= 16
        && path.split('/').all(|part| {
            !part.is_empty()
                && part.len() <= 255
                && part != "."
                && part != ".."
                && !part.ends_with('.')
                && !part.ends_with(' ')
                && !part
                    .chars()
                    .any(|c| c == '\\' || c == ':' || c.is_control())
        })
}

/// What a backup never carries: the open logins, what is half written, scratch folders, the folders of a restore and the settings file.
fn left_out(name: &str, top: bool) -> bool {
    if name.ends_with(".tmp") || name.ends_with(".cfg") || name.ends_with(".cfg.bak") {
        return true;
    }
    // a latch is about this machine now: it is neither saved nor brought back
    top && (name.starts_with("latches-")
        || name == "sessions.json"
        || name == "sessions-update.json"
        || name == ".health-probe"
        || name == "slice-tmp"
        || name == "design-scratch"
        || name == PENDING_DIR
        || name == UPLOAD_FILE
        || name.starts_with(PREVIOUS_PREFIX))
}

/// The files of the data folder that go in a backup, as (path inside it, file). Links are not followed and the folders of `outside` (the updates, the pages of
/// Studio, the app, the project files) are not read.
pub fn collect(data_dir: &Path, outside: &[PathBuf]) -> io::Result<Vec<(String, PathBuf)>> {
    let outside: Vec<PathBuf> = outside
        .iter()
        .filter_map(|p| p.canonicalize().ok())
        .collect();
    let mut found = Vec::new();
    let mut folders = vec![(String::new(), data_dir.to_path_buf())];
    while let Some((prefix, folder)) = folders.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if left_out(&name, prefix.is_empty()) {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if !safe_path(&rel) {
                continue;
            }
            let kind = entry.file_type()?;
            let path = entry.path();
            if kind.is_dir() {
                if path.canonicalize().is_ok_and(|p| outside.contains(&p)) {
                    continue;
                }
                folders.push((format!("{rel}/"), path));
            } else if kind.is_file() {
                found.push((rel, path));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// Writes the backup of `files` to `out`.
pub fn write_backup(
    out: &mut dyn Write,
    seal: Seal,
    created: u64,
    files: &[(String, PathBuf)],
) -> io::Result<()> {
    out.write_all(&seal.header)?;
    let mut sealer = Sealer {
        out,
        seal,
        number: 0,
        held: Vec::with_capacity(CHUNK * 2),
    };
    let meta =
        json!({ "server_version": env!("CARGO_PKG_VERSION"), "created": created }).to_string();
    sealer.write_all(&(meta.len() as u32).to_le_bytes())?;
    sealer.write_all(meta.as_bytes())?;
    for (rel, path) in files {
        let file = match File::open(path) {
            Ok(file) => file,
            // set aside or renamed since the list was made
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        let size = file.metadata()?.len();
        sealer.write_all(&(rel.len() as u16).to_le_bytes())?;
        sealer.write_all(rel.as_bytes())?;
        sealer.write_all(&size.to_le_bytes())?;
        if io::copy(&mut file.take(size), &mut sealer)? != size {
            return Err(io::Error::other(
                "a file of the data folder changed while it was copied",
            ));
        }
    }
    sealer.write_all(&0u16.to_le_bytes())?;
    sealer.finish()
}

/// What a backup says of itself (inside the seal).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Meta {
    pub server_version: String,
    pub created: u64,
}

impl Meta {
    pub fn view(&self) -> Value {
        json!({ "server_version": self.server_version, "created": self.created })
    }
}

fn parts(version: &str) -> Vec<u64> {
    version
        .split(['.', '-', '+'])
        .map(|p| p.parse().unwrap_or(0))
        .collect()
}

fn newer(found: &str, running: &str) -> bool {
    parts(found) > parts(running)
}

fn read_u16(input: &mut dyn Read) -> io::Result<u16> {
    let mut bytes = [0u8; 2];
    input.read_exact(&mut bytes)?;
    Ok(u16::from_le_bytes(bytes))
}

fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

fn private_file(path: &Path) -> io::Result<File> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn remove_folder(path: &Path) -> io::Result<()> {
    match fs::remove_dir_all(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn unpack(input: &mut dyn Read, files: &Path) -> Result<(Meta, Vec<String>), BackupError> {
    let mut length = [0u8; 4];
    input.read_exact(&mut length)?;
    let length = u32::from_le_bytes(length) as usize;
    if length > 4096 {
        return Err(BackupError::NotOpened);
    }
    let mut meta = vec![0u8; length];
    input.read_exact(&mut meta)?;
    let meta: Value = serde_json::from_slice(&meta).map_err(|_| BackupError::NotOpened)?;
    let (Some(version), Some(created)) =
        (meta["server_version"].as_str(), meta["created"].as_u64())
    else {
        return Err(BackupError::NotOpened);
    };
    if newer(version, env!("CARGO_PKG_VERSION")) {
        return Err(BackupError::Newer(version.to_string()));
    }
    let meta = Meta {
        server_version: version.to_string(),
        created,
    };
    let mut names: Vec<String> = Vec::new();
    loop {
        let length = read_u16(input)? as usize;
        if length == 0 {
            break;
        }
        let mut path = vec![0u8; length.min(1025)];
        input.read_exact(&mut path)?;
        let path = String::from_utf8(path).map_err(|_| BackupError::NotOpened)?;
        if length > 1024 || !safe_path(&path) {
            return Err(BackupError::NotOpened);
        }
        let top = path.split('/').next().unwrap_or_default().to_string();
        if left_out(&top, true) {
            return Err(BackupError::NotOpened);
        }
        let mut size = [0u8; 8];
        input.read_exact(&mut size)?;
        let size = u64::from_le_bytes(size);
        let target = files.join(&path);
        if let Some(parent) = target.parent() {
            private_dir(parent)?;
        }
        let mut out = private_file(&target)?;
        if io::copy(&mut Read::take(&mut *input, size), &mut out)? != size {
            return Err(BackupError::NotOpened);
        }
        out.sync_all()?;
        if !names.contains(&top) {
            names.push(top);
        }
    }
    // the end of the contents is the end of the sealed chunks
    let mut rest = [0u8; 1];
    if input.read(&mut rest)? != 0 {
        return Err(BackupError::NotOpened);
    }
    Ok((meta, names))
}

/// Opens the backup `input` with `password`, verifies the whole of it and leaves it in `restore-pending/` of the data folder for the next start. A backup that is
/// not opened whole leaves nothing there. A restore that was waiting is replaced.
pub fn stage(
    input: &mut dyn Read,
    password: &Password,
    data_dir: &Path,
) -> Result<Meta, BackupError> {
    let pending = data_dir.join(PENDING_DIR);
    remove_folder(&pending)?;
    let staged = (|| {
        let mut opener = Opener::new(input, password)?;
        let files = pending.join("files");
        private_dir(&files)?;
        let (meta, names) = unpack(&mut opener, &files)?;
        // written last: a folder with no manifest is not a restore
        let manifest = json!({
            "meta": meta.view(),
            "names": names,
            "previous": format!("{PREVIOUS_PREFIX}{}", crate::jobs::now()),
        });
        crate::store::write_json(&pending.join("manifest.json"), &manifest)?;
        Ok(meta)
    })();
    if staged.is_err() {
        remove_folder(&pending)?;
    }
    staged
}

/// The restore that waits for the next start, if there is one.
pub fn pending(data_dir: &Path) -> Option<Meta> {
    let text = fs::read_to_string(data_dir.join(PENDING_DIR).join("manifest.json")).ok()?;
    let manifest: Value = serde_json::from_str(&text).ok()?;
    Some(Meta {
        server_version: manifest["meta"]["server_version"].as_str()?.to_string(),
        created: manifest["meta"]["created"].as_u64()?,
    })
}

/// Throws away the restore that waits and the file that was uploaded.
pub fn discard(data_dir: &Path) -> io::Result<()> {
    remove_folder(&data_dir.join(PENDING_DIR))?;
    match fs::remove_file(data_dir.join(UPLOAD_FILE)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Puts a restore that waits in place; called at the start, before anything is read. What it replaces goes to `restore-previous-<time>/`. A start that was cut
/// short is taken up again by the next one.
pub fn apply_pending(data_dir: &Path) -> io::Result<Option<Meta>> {
    let folder = data_dir.join(PENDING_DIR);
    let Some(meta) = pending(data_dir) else {
        // half a restore (the server stopped while it was verified) is thrown away
        remove_folder(&folder)?;
        return Ok(None);
    };
    let manifest: Value = serde_json::from_str(&fs::read_to_string(folder.join("manifest.json"))?)?;
    let previous = manifest["previous"]
        .as_str()
        .filter(|p| p.starts_with(PREVIOUS_PREFIX) && safe_path(p) && !p.contains('/'))
        .ok_or_else(|| io::Error::other("the manifest of the restore that waits does not read"))?;
    let previous = data_dir.join(previous);
    private_dir(&previous)?;
    let restored: Vec<&str> = manifest["names"]
        .as_array()
        .map(|list| list.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut names: Vec<&str> = OWN_NAMES.to_vec();
    names.extend(restored.iter().copied().filter(|n| !OWN_NAMES.contains(n)));
    for name in names {
        // the audit stays: a restore does not erase the history of what was done on this server
        if name.starts_with("audit.jsonl") || !safe_path(name) || name.contains('/') {
            continue;
        }
        let current = data_dir.join(name);
        let staged = folder.join("files").join(name);
        let kept = previous.join(name);
        let in_backup = restored.contains(&name);
        // already put in place by a start that was cut short
        if in_backup && !staged.exists() {
            continue;
        }
        if current.exists() && !kept.exists() {
            fs::rename(&current, &kept)?;
        }
        if in_backup {
            fs::rename(&staged, &current)?;
        }
    }
    remove_folder(&folder)?;
    Ok(Some(meta))
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "a long password 1";

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-backup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(root: &Path, rel: &str, contents: &[u8]) {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn password(text: &str) -> Password {
        Password::given(text.to_string()).unwrap()
    }

    fn backup_of(source: &Path) -> Vec<u8> {
        let files = collect(source, &[]).unwrap();
        let mut out = Vec::new();
        write_backup(&mut out, seal_with(&password(GOOD)).unwrap(), 1234, &files).unwrap();
        out
    }

    #[test]
    fn a_password_of_a_new_backup_is_long_enough() {
        assert!(Password::for_new("short".into()).is_none());
        assert!(Password::for_new("eleven char".into()).is_none());
        assert!(Password::for_new("twelve chars".into()).is_some());
        assert!(Password::for_new("x".repeat(PASSWORD_MAX + 1)).is_none());
        assert!(Password::given(String::new()).is_none());
    }

    #[test]
    fn a_path_of_a_backup_stays_inside_the_folder() {
        for bad in [
            "",
            "/etc/passwd",
            "../x",
            "a/../b",
            "a//b",
            "c:/x",
            "a\\b",
            "a/.",
            "x.",
        ] {
            assert!(!safe_path(bad), "{bad}");
        }
        assert!(safe_path("pstore/apps/phoenix/1/blobs/ab"));
    }

    #[test]
    fn a_backup_hides_its_contents_and_comes_back_whole() {
        let source = dir("source");
        let big: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        put(&source, "users.json", b"[\"hash-of-a-user\"]");
        put(&source, "blobs/ab/abcd", &big);
        put(&source, "empty.json", b"");
        put(&source, "sessions.json", b"a login");
        put(&source, "jobs.json.tmp", b"half");
        put(&source, "server.cfg", b"listen");
        let sealed = backup_of(&source);
        let text = String::from_utf8_lossy(&sealed);
        for clear in [
            "hash-of-a-user",
            "users.json",
            "blobs",
            GOOD,
            "server_version",
        ] {
            assert!(!text.contains(clear), "{clear} is readable in the backup");
        }

        let target = dir("target");
        put(&target, "users.json", b"present users");
        put(&target, "tokens.json", b"present tokens");
        put(&target, "audit.jsonl", b"present audit");
        let meta = stage(&mut &sealed[..], &password(GOOD), &target).unwrap();
        assert_eq!(meta.created, 1234);
        assert_eq!(pending(&target), Some(meta.clone()));
        // nothing changes until the next start
        assert_eq!(
            fs::read(target.join("users.json")).unwrap(),
            b"present users"
        );

        assert_eq!(apply_pending(&target).unwrap(), Some(meta));
        assert_eq!(
            fs::read(target.join("users.json")).unwrap(),
            b"[\"hash-of-a-user\"]"
        );
        assert_eq!(fs::read(target.join("blobs/ab/abcd")).unwrap(), big);
        assert_eq!(fs::read(target.join("empty.json")).unwrap(), b"");
        assert!(
            !target.join("tokens.json").exists(),
            "the backup had no tokens"
        );
        assert!(!target.join("sessions.json").exists());
        assert!(!target.join("server.cfg").exists());
        assert_eq!(
            fs::read(target.join("audit.jsonl")).unwrap(),
            b"present audit"
        );
        assert!(!target.join(PENDING_DIR).exists());
        let kept = fs::read_dir(&target)
            .unwrap()
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().starts_with(PREVIOUS_PREFIX))
            .unwrap()
            .path();
        assert_eq!(fs::read(kept.join("users.json")).unwrap(), b"present users");
        assert_eq!(
            fs::read(kept.join("tokens.json")).unwrap(),
            b"present tokens"
        );
        assert_eq!(apply_pending(&target).unwrap(), None);
        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn a_wrong_password_a_changed_byte_and_a_cut_file_leave_nothing() {
        let source = dir("damage-source");
        put(&source, "blobs/one", &vec![7u8; CHUNK * 2 + 5]);
        let sealed = backup_of(&source);
        let target = dir("damage-target");
        let refused = |bytes: &[u8], with: &str| {
            let answer = stage(&mut &bytes[..], &password(with), &target);
            assert!(matches!(answer, Err(BackupError::NotOpened)), "{answer:?}");
            assert!(!target.join(PENDING_DIR).exists());
        };
        refused(&sealed, "another password");
        let mut changed = sealed.clone();
        changed[HEADER + 100] ^= 1;
        refused(&changed, GOOD);
        // cut at the end of a whole chunk, in the middle of one and in the header
        refused(&sealed[..HEADER + CHUNK + TAG], GOOD);
        refused(&sealed[..sealed.len() - 1], GOOD);
        refused(&sealed[..HEADER - 3], GOOD);
        let mut longer = sealed.clone();
        longer.push(0);
        refused(&longer, GOOD);
        // a header that asks for more memory than allowed is refused before the password is used
        let mut greedy = sealed.clone();
        greedy[9..13].copy_from_slice(&u32::MAX.to_le_bytes());
        refused(&greedy, GOOD);
        let _ = fs::remove_dir_all(&source);
        let _ = fs::remove_dir_all(&target);
    }

    #[test]
    fn a_newer_version_is_told_from_an_older_one() {
        assert!(newer("0.5.0", "0.4.9"));
        assert!(newer("0.10.0", "0.9.0"));
        assert!(!newer("0.4.2", "0.4.2"));
        assert!(!newer("0.4.1", "0.4.2"));
    }

    #[test]
    fn the_schedules_are_among_the_files_a_restore_replaces() {
        assert!(OWN_NAMES.contains(&"work-schedules.json"));
    }
}
