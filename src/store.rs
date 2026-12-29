// =============================================================================
// EH3D-SERVER - src/store.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The files the server keeps (users, tokens, machines, jobs): JSON, written through a temporary file so that a power cut never leaves a
//! half-written one, and read with a clear difference between "there is no file yet" and "the file is damaged" (the second is an error:
//! the server never starts over silently on top of data it could not read).
//!
//! A write is durable: the new text is flushed to the disk before it replaces the old file, the folder is flushed after the replacement,
//! and the file that is replaced is kept once as `<name>.bak`. If a file is found damaged and the copy is good, the error says so and
//! how to recover (copy it over the file); the copy is never loaded by itself.

use serde::{de::DeserializeOwned, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Where the copy of the previous version of a file is kept: the same name with `.bak` added.
pub fn backup_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    PathBuf::from(name)
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    match std::fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map(Some).map_err(|e| {
            let backup = backup_path(path);
            let good_copy = std::fs::read(&backup)
                .ok()
                .is_some_and(|b| serde_json::from_slice::<T>(&b).is_ok());
            let hint = if good_copy {
                format!(
                    "; {} holds the previous version and is good: copy it over {} to recover (it is not loaded by itself)",
                    backup.display(),
                    path.display()
                )
            } else {
                String::new()
            };
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{}: {e}{hint}", path.display()),
            )
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Makes the data folder. On Windows a folder that the server creates is closed to other accounts: the permissions it would inherit are taken off and only its owner
/// (the account of the server), the system and the administrators keep access, which every file written in it inherits. A folder that is already there is never changed,
/// so that nobody who was given access to it on purpose loses it.
pub fn create_data_dir(path: &Path) -> io::Result<()> {
    let new = !path.exists();
    std::fs::create_dir_all(path)?;
    #[cfg(windows)]
    if new {
        if let Err(why) = close_to_others(path) {
            eprintln!(
                "eh3d-server: the permissions of {} could not be restricted ({why}); see docs/DEPLOY.md",
                path.display()
            );
        }
    }
    #[cfg(not(windows))]
    let _ = new;
    Ok(())
}

#[cfg(windows)]
fn close_to_others(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    // no console window flashes when the server is started by a program with a window
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    let tool = PathBuf::from(root).join("System32").join("icacls.exe");
    // an absolute path cannot be taken for an option of the tool
    let full = std::path::absolute(path).map_err(|e| e.to_string())?;
    // the reset first: a new folder may already carry entries of its own, which taking the inheritance away would leave
    for args in [
        &["/reset"][..],
        &[
            "/inheritance:r",
            "/grant:r",
            "*S-1-3-4:(OI)(CI)F",
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
        ],
    ] {
        let done = std::process::Command::new(&tool)
            .arg(&full)
            .args(args)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| e.to_string())?;
        if !done.status.success() {
            return Err(format!("icacls ended with {}", done.status));
        }
    }
    Ok(())
}

pub fn write_json<T: Serialize>(path: &Path, value: &T) -> io::Result<()> {
    let bytes = serde_json::to_vec_pretty(value)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    write_durable(path, &bytes, true)
}

/// Replaces a file with `bytes` so that a power cut leaves either the old file or the new one, whole: written to a temporary file and flushed, the old one kept as
/// `<name>.bak` when `keep_backup`, then renamed, then the folder flushed.
pub fn write_durable(path: &Path, bytes: &[u8], keep_backup: bool) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    // the new text reaches the disk before it takes the place of the old file: a power cut right after the rename must not leave an empty or short file
    // what the server keeps (users, tokens, sessions, the tokens of the nodes) is private to the account of the server, whatever the umask it was started with
    {
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }
    // the file that is replaced is kept once, to recover from if the new one is ever found damaged
    if keep_backup && path.exists() {
        let _ = std::fs::copy(path, backup_path(path));
    }
    // a file that is replaced is replaced whole: the rename takes its place, also on Windows. The old file is never removed first, or a power cut (or a rename that
    // fails) would leave no file at all, which reads as "there is none yet" and starts over
    rename_over(&tmp, path)?;
    // the rename itself is flushed with the folder (not possible on Windows)
    #[cfg(unix)]
    {
        let dir = match path.parent() {
            Some(d) if !d.as_os_str().is_empty() => d,
            _ => Path::new("."),
        };
        std::fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}

/// Renames `from` over `to`. On Windows another program (an antivirus, a backup) may hold one of the two for a moment: it is tried a few times before giving up,
/// and giving up leaves `to` as it was.
fn rename_over(from: &Path, to: &Path) -> io::Result<()> {
    let mut tries = if cfg!(windows) { 10 } else { 1 };
    loop {
        match std::fs::rename(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                tries -= 1;
                if tries == 0 {
                    return Err(e);
                }
                std::thread::sleep(std::time::Duration::from_millis(30));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn a_data_folder_the_server_creates_is_closed_to_other_accounts_and_an_old_one_is_left_alone() {
        // the rights of a folder as SDDL text, which does not depend on the language of Windows
        fn rights(dir: &std::path::Path) -> String {
            let out = dir.with_extension("acl");
            let done = std::process::Command::new("icacls")
                .arg(dir)
                .arg("/save")
                .arg(&out)
                .output()
                .unwrap();
            assert!(done.status.success());
            let bytes = std::fs::read(&out).unwrap();
            let _ = std::fs::remove_file(&out);
            let wide: Vec<u16> = bytes
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .collect();
            String::from_utf16_lossy(&wide)
        }
        let base = std::env::temp_dir().join(format!("eh3d-server-acl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let old = base.join("old");
        std::fs::create_dir_all(&old).unwrap();
        let before = rights(&old);
        super::create_data_dir(&old).unwrap();
        assert_eq!(rights(&old), before);

        let new = base.join("new");
        super::create_data_dir(&new).unwrap();
        let after = rights(&new);
        assert!(after.contains("D:P"), "inherits nothing: {after}");
        for who in [";;;OW)", ";;;SY)", ";;;BA)"] {
            assert!(after.contains(who), "{who} in {after}");
        }
        assert_eq!(after.matches("(A;").count(), 3, "{after}");
        super::write_durable(&new.join("users.json"), b"[]", true).unwrap();
        assert_eq!(std::fs::read(new.join("users.json")).unwrap(), b"[]");
        std::fs::remove_dir_all(&base).unwrap();
    }

    use super::*;
    use serde::Deserialize;

    #[derive(Serialize, Deserialize, PartialEq, Debug)]
    struct Doc {
        name: String,
        n: u32,
    }

    fn dir(name: &str) -> std::path::PathBuf {
        let d =
            std::env::temp_dir().join(format!("eh3d-server-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_missing_file_is_none_and_a_written_one_comes_back() {
        let d = dir("store-a");
        let p = d.join("doc.json");
        assert_eq!(read_json::<Doc>(&p).unwrap(), None);
        let doc = Doc {
            name: "x".into(),
            n: 7,
        };
        write_json(&p, &doc).unwrap();
        assert_eq!(read_json::<Doc>(&p).unwrap(), Some(doc));
        write_json(
            &p,
            &Doc {
                name: "y".into(),
                n: 8,
            },
        )
        .unwrap();
        assert_eq!(read_json::<Doc>(&p).unwrap().unwrap().n, 8);
        assert!(!p.with_extension("tmp").exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn what_is_written_is_private_to_the_account_of_the_server() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("store-private");
        let p = d.join("doc.json");
        write_json(
            &p,
            &Doc {
                name: "x".into(),
                n: 1,
            },
        )
        .unwrap();
        write_json(
            &p,
            &Doc {
                name: "y".into(),
                n: 2,
            },
        )
        .unwrap();
        for file in [p.clone(), backup_path(&p)] {
            let mode = std::fs::metadata(&file).unwrap().permissions().mode() & 0o777;
            assert_eq!(
                mode & 0o077,
                0,
                "{} is readable by others: {mode:o}",
                file.display()
            );
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_previous_version_is_kept_once_and_a_good_copy_is_pointed_at_when_the_file_is_damaged() {
        let d = dir("store-c");
        let p = d.join("doc.json");
        let doc = |n| Doc {
            name: "z".into(),
            n,
        };
        write_json(&p, &doc(1)).unwrap();
        assert!(
            !backup_path(&p).exists(),
            "the first write has nothing to keep"
        );
        write_json(&p, &doc(2)).unwrap();
        write_json(&p, &doc(3)).unwrap();
        // the copy is the version before the last one, only one generation
        let kept: Doc = serde_json::from_slice(&std::fs::read(backup_path(&p)).unwrap()).unwrap();
        assert_eq!(kept.n, 2);
        assert_eq!(read_json::<Doc>(&p).unwrap().unwrap().n, 3);
        // a power cut leaves the file empty: an error that names the good copy and how to recover, and the copy is not loaded
        std::fs::write(&p, b"").unwrap();
        let e = read_json::<Doc>(&p).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let text = e.to_string();
        assert!(
            text.contains(".bak") && text.contains("copy it over") && text.contains("doc.json"),
            "{text}"
        );
        // no good copy: no promise of one
        std::fs::write(backup_path(&p), b"{ not json").unwrap();
        let e = read_json::<Doc>(&p).unwrap_err().to_string();
        assert!(!e.contains("copy it over"), "{e}");
        // a missing main file is still "no file yet", whatever the copy holds
        std::fs::remove_file(&p).unwrap();
        assert_eq!(read_json::<Doc>(&p).unwrap(), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A file held open by another program without letting it be moved: the write fails and the old file stays, whole.
    #[cfg(windows)]
    #[test]
    fn a_write_that_cannot_take_the_place_of_the_old_file_leaves_it_there() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = dir("store-held");
        let p = d.join("doc.json");
        let doc = |n| Doc {
            name: "w".into(),
            n,
        };
        write_json(&p, &doc(1)).unwrap();
        // shared for reading and writing, not for renaming or deleting
        let held = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .share_mode(1 | 2)
            .open(p.with_extension("tmp"))
            .unwrap();
        assert!(write_json(&p, &doc(2)).is_err());
        assert_eq!(read_json::<Doc>(&p).unwrap(), Some(doc(1)));
        drop(held);
        write_json(&p, &doc(2)).unwrap();
        assert_eq!(read_json::<Doc>(&p).unwrap(), Some(doc(2)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_start() {
        let d = dir("store-b");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("doc.json");
        std::fs::write(&p, b"{ not json").unwrap();
        let e = read_json::<Doc>(&p).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        let _ = std::fs::remove_dir_all(&d);
    }
}
