// =============================================================================
// EH3D-SERVER - src/app_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The Android app that the server offers to the phones. The server does not decide what is published: the update helper (`deploy/eh3d-update.py`) checks an
//! uploaded release (its signature and hash) and leaves the APK and `app.json` in a folder that only it can write (`app_update_dir`). This only reads them.
//! The phone checks the hash and who signed the APK again before it asks its user to install it.

use std::io::Read;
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
    // a link is not followed: the helper writes plain files, and what is not one is not what it published
    let meta = std::fs::symlink_metadata(&manifest).ok()?;
    if !meta.is_file() || meta.len() > MANIFEST_MAX {
        return None;
    }
    // read with the same limit again: the file may have grown since it was measured
    let mut text = String::new();
    std::fs::File::open(&manifest)
        .ok()?
        .take(MANIFEST_MAX + 1)
        .read_to_string(&mut text)
        .ok()?;
    if text.len() as u64 > MANIFEST_MAX {
        return None;
    }
    let value: Value = serde_json::from_str(&text).ok()?;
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
    let found = std::fs::symlink_metadata(&apk).ok()?;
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

    #[cfg(unix)]
    #[test]
    fn a_link_is_not_an_app_and_nothing_is_read_past_the_limit() {
        let d = dir("links");
        let hash = "ab".repeat(32);
        let manifest =
            format!(r#"{{"version":"0.2.6","version_code":26,"size":3,"sha256":"{hash}"}}"#);
        std::fs::write(d.join("app.json"), &manifest).unwrap();
        // the APK is a link to a file of the same size somewhere else
        let elsewhere = d.join("elsewhere");
        std::fs::write(&elsewhere, b"key").unwrap();
        std::os::unix::fs::symlink(&elsewhere, d.join(APK)).unwrap();
        assert_eq!(published(&d), None, "a link to a file is not the APK");
        std::fs::remove_file(d.join(APK)).unwrap();
        std::fs::write(d.join(APK), b"apk").unwrap();
        assert!(published(&d).is_some());
        // the manifest is a link too
        std::fs::remove_file(d.join("app.json")).unwrap();
        std::fs::write(d.join("real.json"), &manifest).unwrap();
        std::os::unix::fs::symlink(d.join("real.json"), d.join("app.json")).unwrap();
        assert_eq!(published(&d), None, "a link is not the manifest");
        let _ = std::fs::remove_dir_all(&d);
    }
}
