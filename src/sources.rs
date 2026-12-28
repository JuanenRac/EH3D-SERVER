// =============================================================================
// EH3D-SERVER - src/sources.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Whether an `.eh3d` file of the store holds source code. The sources are those a package for a factory leaves out unless they are marked: the branches `code`
//! and `cad` with their documentation, and the imported originals under `origin/` of any branch. A file with sources is downloaded whole by an administrator only.

use std::io::Cursor;

use axum::http::StatusCode;
use eh3d_container::Container;

use crate::api::ApiError;
use crate::auth::{Identity, Role};

/// The entry of a `.eh3d` file that says it is one.
const PROJECT_RECORD: &str = "project.json";
/// The start of a ZIP file.
const ZIP: &[u8] = b"PK";

/// Whether the entry of a container is source code.
fn source_entry(name: &str) -> bool {
    let (documentation, rest) = match name.strip_prefix("docs/") {
        Some(rest) => (true, rest),
        None => (false, name),
    };
    let Some((branch, inside)) = rest.split_once('/') else {
        return false;
    };
    branch.eq_ignore_ascii_case("code")
        || branch.eq_ignore_ascii_case("cad")
        || ((documentation || !branch.starts_with("x-")) && inside.starts_with("origin/"))
}

/// Whether the file is an `.eh3d` project with sources. It is judged by its content, whatever its name; a ZIP file named `.eh3d` that the reader of the containers
/// does not open counts as holding sources, since nothing can be said about it.
pub fn holds_sources(name: &str, bytes: &[u8]) -> bool {
    if !bytes.starts_with(ZIP) {
        return false;
    }
    match Container::open(Cursor::new(bytes), &eh3d_project::spec::eh3d()) {
        Ok(container) => {
            let names: Vec<&str> = container.entries().map(|e| e.name.as_str()).collect();
            names.contains(&PROJECT_RECORD) && names.iter().any(|n| source_entry(n))
        }
        Err(_) => name.to_ascii_lowercase().ends_with(".eh3d"),
    }
}

/// The refusal of a download of sources by somebody who is not an administrator.
pub fn refusal() -> ApiError {
    ApiError::new(
        StatusCode::FORBIDDEN,
        "sources_admin_only",
        "this holds source code: only an administrator downloads it",
    )
}

/// Whether `who` may take sources out of the server.
pub fn may_download(who: &Identity) -> bool {
    who.role >= Role::Admin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sources_are_code_cad_their_documentation_and_the_originals() {
        for name in [
            "code/branch.json",
            "code/src/main.c",
            "cad/part.step",
            "docs/code/readme.md",
            "docs/cad/readme.md",
            "pcb/origin/board.brd",
            "docs/pcb/origin/note.txt",
        ] {
            assert!(source_entry(name), "{name}");
        }
        for name in [
            "project.json",
            "pcb/board.json",
            "firmware/fw.bin",
            "manufacturing/layers/top.gbr",
            "docs/project/readme.md",
            "x-other/origin/a",
            "codex/a",
        ] {
            assert!(!source_entry(name), "{name}");
        }
    }

    #[test]
    fn what_is_not_a_zip_holds_nothing_and_a_broken_eh3d_is_taken_as_sources() {
        assert!(!holds_sources("a.eh3d", b"not a project"));
        assert!(holds_sources("a.EH3D", b"PK\x03\x04 broken"));
        assert!(!holds_sources("gerbers.zip", b"PK\x03\x04 broken"));
    }
}
