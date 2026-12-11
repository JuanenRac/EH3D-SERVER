// =============================================================================
// EH3D-SERVER - src/app_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The Android app that the server offers to the phones. The server does not decide what is published: the update helper (`deploy/eh3d-update.py`) checks an
//! uploaded release (its signature and hash) and leaves the APK and `app.json` in a folder that only it can write (`app_update_dir`). This only reads them.
//! The phone checks the hash and who signed the APK again before it asks its user to install it.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::updates::APK;

/// What `app.json` may weigh at most.
const MANIFEST_MAX: u64 = 4 * 1024;

/// The published app.
#[derive(Debug, Clone, PartialEq)]
pub struct PublishedApp {
    pub version: String,
    pub version_code: u64,
    pub size: u64,
    pub sha256: String,
    pub apk: PathBuf,
}

/// The app of a folder, or `None` when there is none or what is there does not agree with itself (a manifest that cannot be read, an APK of another size).
pub fn published(dir: &Path) -> Option<PublishedApp> {
    let manifest = dir.join("app.json");
    if std::fs::metadata(&manifest).ok()?.len() > MANIFEST_MAX {
        return None;
    }
    let value: Value = serde_json::from_str(&std::fs::read_to_string(manifest).ok()?).ok()?;
    let version = value.get("version")?.as_str()?;
    let version_code = value.get("version_code")?.as_u64()?;
    let size = value.get("size")?.as_u64()?;
    let sha256 = value.get("sha256")?.as_str()?;
    let version_ok = !version.is_empty()
        && version.len() <= 32
        && version.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let hash_ok = sha256.len() == 64
        && sha256
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
    if !version_ok || !hash_ok || version_code == 0 {
        return None;
    }
    let apk = dir.join(APK);
    let found = std::fs::metadata(&apk).ok()?;
    if !found.is_file() || found.len() != size {
        return None;
    }
    Some(PublishedApp {
        version: version.to_string(),
        version_code,
        size,
        sha256: sha256.to_string(),
        apk,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn only_a_manifest_that_agrees_with_its_apk_is_offered() {
        let d = dir("published");
        assert_eq!(published(&d), None);
        let hash = "ab".repeat(32);
        let manifest = |code: u64, size: u64, sha: &str, version: &str| {
            format!(
                r#"{{"version":"{version}","version_code":{code},"size":{size},"sha256":"{sha}"}}"#
            )
        };
        std::fs::write(d.join("app.json"), manifest(26, 3, &hash, "0.2.6")).unwrap();
        assert_eq!(published(&d), None, "no APK yet");
        std::fs::write(d.join(APK), b"apk").unwrap();
        let found = published(&d).unwrap();
        assert_eq!(
            (found.version.as_str(), found.version_code, found.size),
            ("0.2.6", 26, 3)
        );
        for bad in [
            manifest(0, 3, &hash, "0.2.6"),
            manifest(26, 4, &hash, "0.2.6"),
            manifest(26, 3, "short", "0.2.6"),
            manifest(26, 3, &hash.to_uppercase(), "0.2.6"),
            manifest(26, 3, &hash, "../0.2.6"),
            "not json".to_string(),
            " ".repeat(5000),
        ] {
            std::fs::write(d.join("app.json"), bad).unwrap();
            assert_eq!(published(&d), None);
        }
        let _ = std::fs::remove_dir_all(&d);
    }
}
