// =============================================================================
// EH3D-SERVER - src/totp.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The optional second step of the login: a code of an authenticator app (TOTP, RFC 6238: SHA-1, 6 digits, a new one every 30 seconds) or a one-time recovery
//! code. Who may try how often is decided in `src/auth.rs`; this file keeps the secrets.
//!
//! **What is on the disk.** `totp.json` of the data folder has, for each user that turned it on, the secret sealed with XChaCha20-Poly1305 (the identifier of the
//! user is authenticated with it, so a secret cannot be moved to another user), the SHA-256 of each recovery code that was not used yet and the last time step
//! that was accepted, so that a code is not taken twice. The key of the seal is `totp.key`, made the first time it is needed; both files are private to the
//! account of the server. A copy of `totp.json` alone gives nothing away; whoever has the whole data folder has both.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine;
use chacha20poly1305::{aead::AeadInOut, KeyInit, Tag, XChaCha20Poly1305, XNonce};
use rand::RngCore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::store;

/// The seconds a code is for.
pub const STEP_SECS: u64 = 30;
/// The digits of a code.
pub const DIGITS: usize = 6;
/// How many steps before and after the present one are accepted, for a phone whose clock is a little off.
pub const WINDOW: u64 = 1;
/// The bytes of a secret (the 160 bits RFC 4226 recommends).
pub const SECRET_BYTES: usize = 20;
/// The recovery codes a person gets.
pub const RECOVERY_CODES: usize = 10;
/// The characters of a recovery code, without the hyphens (80 bits).
pub const RECOVERY_CHARS: usize = 16;
/// How long a secret that was shown waits for its first code, in seconds.
pub const SETUP_SECS: u64 = 600;
/// The name the authenticator app shows.
pub const ISSUER: &str = "EH3D Server";

pub const FILE: &str = "totp.json";
pub const KEY_FILE: &str = "totp.key";

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const NONCE: usize = 24;
const TAG: usize = 16;

/// Why a code was not taken.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum TotpError {
    Invalid,
    /// The code is right and was used already.
    Used,
    AlreadyEnabled,
    NotEnabled,
    /// There is no secret waiting to be confirmed, or it waited too long.
    NoSetup,
    Storage,
}

/// Which kind of code was taken.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub enum Factor {
    App,
    Recovery,
}

#[derive(Serialize, Deserialize, Clone)]
struct Entry {
    /// Base64 of the nonce, the sealed secret and the tag.
    secret: String,
    /// SHA-256 (hex) of each recovery code that is left.
    recovery: Vec<String>,
    /// The last time step a code was accepted for.
    last_step: u64,
}

struct Pending {
    secret: Vec<u8>,
    until: u64,
}

pub struct Totp {
    dir: PathBuf,
    /// By the identifier of the user.
    entries: BTreeMap<String, Entry>,
    /// The secrets that were shown and not confirmed: only in memory.
    pending: HashMap<String, Pending>,
}

/// RFC 4648 base32 without padding.
pub fn base32(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let (mut held, mut bits) = (0u32, 0u32);
    for &b in data {
        held = ((held << 8) | u32::from(b)) & 0xffff;
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((held >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((held << (5 - bits)) & 31) as usize] as char);
    }
    out
}

/// The code of a time step (RFC 4226 over the step).
pub fn code_at(secret: &[u8], step: u64) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret);
    let tag = ring::hmac::sign(&key, &step.to_be_bytes());
    let mac = tag.as_ref();
    let at = usize::from(mac[mac.len() - 1] & 0x0f);
    let word = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]);
    format!("{:0width$}", word % 1_000_000, width = DIGITS)
}

/// The step of the window around `now` whose code is `code`, if there is one. Every step is compared, without stopping at the first difference.
fn step_of(secret: &[u8], code: &str, now: u64) -> Option<u64> {
    let present = now / STEP_SECS;
    let mut found = None;
    for step in present.saturating_sub(WINDOW)..=present + WINDOW {
        let expected = code_at(secret, step);
        let mut diff = u8::from(expected.len() != code.len());
        for (a, b) in expected.bytes().zip(code.bytes()) {
            diff |= a ^ b;
        }
        if diff == 0 {
            found = Some(step);
        }
    }
    found
}

/// The address an authenticator app reads (as text or as a QR code). The name of a user has only letters, digits, dots, hyphens and underscores.
pub fn otpauth_uri(name: &str, secret_base32: &str) -> String {
    let issuer = ISSUER.replace(' ', "%20");
    format!("otpauth://totp/{issuer}:{name}?secret={secret_base32}&issuer={issuer}&algorithm=SHA1&digits={DIGITS}&period={STEP_SECS}")
}

/// A recovery code as it is compared: capital letters, without spaces and hyphens.
fn plain(code: &str) -> String {
    code.chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

fn recovery_hash(uid: &str, code: &str) -> String {
    hex::encode(Sha256::digest(format!("{uid}:{}", plain(code)).as_bytes()))
}

/// New recovery codes, as they are shown, and their hashes.
fn new_recovery(uid: &str) -> (Vec<String>, Vec<String>) {
    let mut shown = Vec::with_capacity(RECOVERY_CODES);
    let mut kept = Vec::with_capacity(RECOVERY_CODES);
    for _ in 0..RECOVERY_CODES {
        let mut bytes = [0u8; RECOVERY_CHARS * 5 / 8];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        let text = base32(&bytes).to_ascii_lowercase();
        let grouped = format!(
            "{}-{}-{}-{}",
            &text[0..4],
            &text[4..8],
            &text[8..12],
            &text[12..16]
        );
        kept.push(recovery_hash(uid, &grouped));
        shown.push(grouped);
    }
    (shown, kept)
}

fn lost(what: &str) -> TotpError {
    // never the secret, the key or a code: only what failed
    eprintln!("eh3d-server: two-step login: {what}");
    TotpError::Storage
}

impl Totp {
    pub fn open(dir: &Path) -> io::Result<Totp> {
        Ok(Totp {
            dir: dir.to_path_buf(),
            entries: store::read_json(&dir.join(FILE))?.unwrap_or_default(),
            pending: HashMap::new(),
        })
    }

    pub fn enabled(&self, uid: &str) -> bool {
        self.entries.contains_key(uid)
    }

    pub fn recovery_left(&self, uid: &str) -> usize {
        self.entries.get(uid).map_or(0, |e| e.recovery.len())
    }

    /// The key of the seal; `make`: written when there is none yet.
    fn cipher(&self, make: bool) -> Result<XChaCha20Poly1305, TotpError> {
        let path = self.dir.join(KEY_FILE);
        let key = match std::fs::read(&path) {
            Ok(key) => key,
            Err(e) if e.kind() == io::ErrorKind::NotFound && make => {
                let mut key = vec![0u8; 32];
                rand::rngs::OsRng.fill_bytes(&mut key);
                store::write_durable(&path, &key, false)
                    .map_err(|_| lost("totp.key could not be written"))?;
                key
            }
            Err(_) => return Err(lost("totp.key cannot be read")),
        };
        XChaCha20Poly1305::new_from_slice(&key).map_err(|_| lost("totp.key is damaged"))
    }

    fn seal(&self, uid: &str, secret: &[u8]) -> Result<String, TotpError> {
        let cipher = self.cipher(true)?;
        let mut nonce = [0u8; NONCE];
        rand::rngs::OsRng.fill_bytes(&mut nonce);
        let mut body = secret.to_vec();
        let tag = cipher
            .encrypt_inout_detached(
                <&XNonce>::from(&nonce),
                uid.as_bytes(),
                body.as_mut_slice().into(),
            )
            .map_err(|_| lost("a secret could not be sealed"))?;
        let mut all = nonce.to_vec();
        all.extend_from_slice(&body);
        all.extend_from_slice(tag.as_slice());
        Ok(base64::engine::general_purpose::STANDARD.encode(all))
    }

    fn open_secret(&self, uid: &str, sealed: &str) -> Result<Vec<u8>, TotpError> {
        let damaged = || lost("a secret of totp.json does not open");
        let all = base64::engine::general_purpose::STANDARD
            .decode(sealed)
            .map_err(|_| damaged())?;
        if all.len() <= NONCE + TAG {
            return Err(damaged());
        }
        let (nonce, rest) = all.split_at(NONCE);
        let (body, tag) = rest.split_at(rest.len() - TAG);
        let nonce: [u8; NONCE] = nonce.try_into().map_err(|_| damaged())?;
        let tag: [u8; TAG] = tag.try_into().map_err(|_| damaged())?;
        let mut body = body.to_vec();
        self.cipher(false)?
            .decrypt_inout_detached(
                <&XNonce>::from(&nonce),
                uid.as_bytes(),
                body.as_mut_slice().into(),
                <&Tag>::from(&tag),
            )
            .map_err(|_| damaged())?;
        Ok(body)
    }

    /// Writes the entries with a change; nothing changes when they cannot be written. No `.bak` is kept: an old copy would give used recovery codes back.
    fn save(&mut self, change: impl FnOnce(&mut BTreeMap<String, Entry>)) -> Result<(), TotpError> {
        let mut next = self.entries.clone();
        change(&mut next);
        let bytes = serde_json::to_vec_pretty(&next).map_err(|_| lost("totp.json"))?;
        store::write_durable(&self.dir.join(FILE), &bytes, false)
            .map_err(|_| lost("totp.json could not be written"))?;
        self.entries = next;
        Ok(())
    }

    /// A new secret for the user, shown so that they put it in their app. It counts only after [`Totp::confirm`].
    pub fn begin(&mut self, uid: &str, now: u64) -> Result<String, TotpError> {
        if self.enabled(uid) {
            return Err(TotpError::AlreadyEnabled);
        }
        let mut secret = vec![0u8; SECRET_BYTES];
        rand::rngs::OsRng.fill_bytes(&mut secret);
        let text = base32(&secret);
        self.pending.retain(|_, p| p.until > now);
        self.pending.insert(
            uid.to_string(),
            Pending {
                secret,
                until: now + SETUP_SECS,
            },
        );
        Ok(text)
    }

    /// The first code of the app turns it on. Gives the recovery codes, this once.
    pub fn confirm(&mut self, uid: &str, code: &str, now: u64) -> Result<Vec<String>, TotpError> {
        if self.enabled(uid) {
            return Err(TotpError::AlreadyEnabled);
        }
        let secret = self
            .pending
            .get(uid)
            .filter(|p| p.until > now)
            .map(|p| p.secret.clone())
            .ok_or(TotpError::NoSetup)?;
        let step = step_of(&secret, code.trim(), now).ok_or(TotpError::Invalid)?;
        let sealed = self.seal(uid, &secret)?;
        let (shown, kept) = new_recovery(uid);
        self.save(|all| {
            all.insert(
                uid.to_string(),
                Entry {
                    secret: sealed,
                    recovery: kept,
                    last_step: step,
                },
            );
        })?;
        self.pending.remove(uid);
        Ok(shown)
    }

    /// Takes a code of the app or a recovery code, once. What it used is written before it answers, so it is refused again also after a restart.
    pub fn verify(&mut self, uid: &str, code: &str, now: u64) -> Result<Factor, TotpError> {
        let entry = self.entries.get(uid).ok_or(TotpError::NotEnabled)?;
        let code = code.trim();
        if code.len() == DIGITS && code.bytes().all(|b| b.is_ascii_digit()) {
            let secret = self.open_secret(uid, &entry.secret)?;
            let step = step_of(&secret, code, now).ok_or(TotpError::Invalid)?;
            if step <= entry.last_step {
                return Err(TotpError::Used);
            }
            self.save(|all| {
                if let Some(e) = all.get_mut(uid) {
                    e.last_step = step;
                }
            })?;
            return Ok(Factor::App);
        }
        if plain(code).len() != RECOVERY_CHARS {
            return Err(TotpError::Invalid);
        }
        let hash = recovery_hash(uid, code);
        if !entry.recovery.contains(&hash) {
            return Err(TotpError::Invalid);
        }
        self.save(|all| {
            if let Some(e) = all.get_mut(uid) {
                e.recovery.retain(|h| *h != hash);
            }
        })?;
        Ok(Factor::Recovery)
    }

    /// New recovery codes in the place of the old ones.
    pub fn renew_recovery(&mut self, uid: &str) -> Result<Vec<String>, TotpError> {
        if !self.enabled(uid) {
            return Err(TotpError::NotEnabled);
        }
        let (shown, kept) = new_recovery(uid);
        self.save(|all| {
            if let Some(e) = all.get_mut(uid) {
                e.recovery = kept;
            }
        })?;
        Ok(shown)
    }

    /// Turns it off for the user; whether it was on.
    pub fn remove(&mut self, uid: &str) -> Result<bool, TotpError> {
        self.pending.remove(uid);
        if !self.enabled(uid) {
            return Ok(false);
        }
        self.save(|all| {
            all.remove(uid);
        })?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-totp-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// The secret the person typed into their app, as bytes.
    fn bytes(text: &str) -> Vec<u8> {
        let (mut held, mut bits, mut out) = (0u32, 0u32, Vec::new());
        for c in text.bytes() {
            let v = ALPHABET.iter().position(|a| *a == c).unwrap() as u32;
            held = ((held << 5) | v) & 0xffff;
            bits += 5;
            if bits >= 8 {
                bits -= 8;
                out.push((held >> bits) as u8);
            }
        }
        out
    }

    #[test]
    fn the_codes_are_the_ones_of_the_rfc() {
        let secret = b"12345678901234567890";
        for (at, code) in [
            (59u64, "287082"),
            (1_111_111_109, "081804"),
            (1_234_567_890, "005924"),
            (2_000_000_000, "279037"),
        ] {
            assert_eq!(code_at(secret, at / STEP_SECS), code);
        }
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(bytes("MZXW6YTBOI"), b"foobar");
    }

    #[test]
    fn a_code_is_taken_once_within_one_step_of_the_present() {
        let d = dir("once");
        let mut t = Totp::open(&d).unwrap();
        let secret = bytes(&t.begin("ana#1", 3_000).unwrap());
        let code = |at: u64| code_at(&secret, at / STEP_SECS);
        assert_eq!(
            t.confirm("ana#1", "000000x", 3_000),
            Err(TotpError::Invalid)
        );
        assert!(!t.enabled("ana#1"));
        let codes = t.confirm("ana#1", &code(3_000), 3_000).unwrap();
        assert_eq!(codes.len(), RECOVERY_CODES);
        assert_eq!(t.verify("ana#1", &code(3_000), 3_000), Err(TotpError::Used));
        assert_eq!(t.verify("ana#1", &code(3_060), 3_030), Ok(Factor::App));
        assert_eq!(t.verify("ana#1", &code(3_060), 3_060), Err(TotpError::Used));
        // a step older than the last one taken is as used
        assert_eq!(t.verify("ana#1", &code(3_030), 3_060), Err(TotpError::Used));
        assert_eq!(
            t.verify("ana#1", &code(3_300), 3_090),
            Err(TotpError::Invalid)
        );
        // and it is still refused after a restart
        let mut again = Totp::open(&d).unwrap();
        assert_eq!(
            again.verify("ana#1", &code(3_060), 3_060),
            Err(TotpError::Used)
        );
        assert_eq!(again.verify("ana#1", &code(3_120), 3_120), Ok(Factor::App));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_disk_has_no_secret_and_no_recovery_code_and_a_recovery_code_is_taken_once() {
        let d = dir("disk");
        let mut t = Totp::open(&d).unwrap();
        let text = t.begin("ana#1", 3_000).unwrap();
        let secret = bytes(&text);
        let codes = t.confirm("ana#1", &code_at(&secret, 100), 3_000).unwrap();
        let on_disk = std::fs::read(d.join(FILE)).unwrap();
        let on_disk_text = String::from_utf8(on_disk).unwrap();
        assert!(!on_disk_text.contains(&text));
        assert!(codes
            .iter()
            .all(|c| !on_disk_text.contains(c) && !on_disk_text.contains(&plain(c))));
        assert!(!d.join("totp.json.bak").exists());
        let typed = codes[0].to_uppercase().replace('-', " ");
        assert_eq!(t.verify("ana#1", &typed, 3_000), Ok(Factor::Recovery));
        assert_eq!(t.verify("ana#1", &codes[0], 3_000), Err(TotpError::Invalid));
        assert_eq!(t.recovery_left("ana#1"), RECOVERY_CODES - 1);
        let fresh = t.renew_recovery("ana#1").unwrap();
        assert_eq!(t.verify("ana#1", &codes[1], 3_000), Err(TotpError::Invalid));
        assert_eq!(t.verify("ana#1", &fresh[1], 3_000), Ok(Factor::Recovery));
        assert_eq!(t.remove("ana#1"), Ok(true));
        assert_eq!(t.remove("ana#1"), Ok(false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_setup_waits_a_while_only_and_a_secret_does_not_open_for_another_user() {
        let d = dir("setup");
        let mut t = Totp::open(&d).unwrap();
        assert_eq!(t.confirm("ana#1", "123456", 0), Err(TotpError::NoSetup));
        let secret = bytes(&t.begin("ana#1", 3_000).unwrap());
        let late = 3_000 + SETUP_SECS;
        assert_eq!(
            t.confirm("ana#1", &code_at(&secret, late / STEP_SECS), late),
            Err(TotpError::NoSetup)
        );
        let secret = bytes(&t.begin("ana#1", 3_000).unwrap());
        t.confirm("ana#1", &code_at(&secret, 100), 3_000).unwrap();
        assert_eq!(t.begin("ana#1", 3_000), Err(TotpError::AlreadyEnabled));
        let moved = t.entries["ana#1"].clone();
        t.entries.insert("bob#2".into(), moved);
        assert_eq!(
            t.verify("bob#2", &code_at(&secret, 101), 3_030),
            Err(TotpError::Storage)
        );
        // without the key nothing opens: the login is refused, never let through
        std::fs::remove_file(d.join(KEY_FILE)).unwrap();
        assert_eq!(
            t.verify("ana#1", &code_at(&secret, 101), 3_030),
            Err(TotpError::Storage)
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_address_of_the_app_names_the_server_and_the_user() {
        assert_eq!(
            otpauth_uri("ana.b", "ABC"),
            "otpauth://totp/EH3D%20Server:ana.b?secret=ABC&issuer=EH3D%20Server&algorithm=SHA1&digits=6&period=30"
        );
    }
}
