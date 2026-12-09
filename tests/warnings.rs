// =============================================================================
// EH3D-SERVER - tests/warnings.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The catalog of the warnings of a routing or drilling view (`src/errors.rs`, `WARNINGS`) against the source of the plan: a warning the plan can give that the
//! catalog does not have, or a warning of the catalog that the plan no longer gives, fails here. Each has its sentence in the eight languages, the catalog is
//! written to `docs/warning-codes.json` for the clients, and `docs/API.md` names every code.
//!
//! To write the file again after a deliberate change:  EH3D_WRITE_EXAMPLES=1 cargo test --test warnings

use std::collections::BTreeSet;
use std::path::PathBuf;

use eh3d_server::errors::{Warn, WARNINGS, WARNING_LANGUAGES};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// The source of the plan without its tests.
fn plan_source() -> String {
    let text = std::fs::read_to_string(root().join("src").join("plan.rs")).unwrap();
    text.split("#[cfg(test)]").next().unwrap().to_string()
}

/// The first string literal after `at`, when it is a code (lowercase letters, digits and underscores).
fn literal(at: &str) -> Option<String> {
    let rest = at.trim_start().strip_prefix('"')?;
    let word = &rest[..rest.find('"')?];
    (!word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'))
    .then(|| word.to_string())
}

/// Every warning the plan can give: the first argument of `rack_warning(` and the codes that `warning_view` gives to the sanity warnings.
fn used() -> BTreeSet<String> {
    let text = plan_source();
    let mut found = BTreeSet::new();
    for (i, _) in text.match_indices("rack_warning(") {
        if let Some(code) = literal(&text[i + "rack_warning(".len()..]) {
            found.insert(code);
        }
    }
    let view = text.split("fn warning_view").nth(1).unwrap();
    // up to the next function, which is `rack_warning` (line ends of a Windows checkout do not matter)
    let view = view.split("fn rack_warning").next().unwrap();
    for (i, _) in view.match_indices('(') {
        if let Some(code) = literal(&view[i + 1..]) {
            found.insert(code);
        }
    }
    found
}

#[test]
fn the_catalog_has_every_warning_the_plan_gives_and_only_those() {
    let catalog: BTreeSet<String> = WARNINGS.iter().map(|Warn(c, _)| c.to_string()).collect();
    let used = used();
    assert!(used.len() >= 10, "the scan finds the warnings: {used:?}");
    let missing: Vec<_> = used.difference(&catalog).collect();
    assert!(
        missing.is_empty(),
        "warnings of the plan that are not in src/errors.rs: {missing:?}"
    );
    let stale: Vec<_> = catalog.difference(&used).collect();
    assert!(
        stale.is_empty(),
        "warnings of src/errors.rs that the plan no longer gives: {stale:?}"
    );
}

#[test]
fn the_warnings_are_sorted_and_have_a_sentence_in_each_of_the_eight_languages() {
    assert_eq!(
        WARNING_LANGUAGES.to_vec(),
        vec!["en", "es", "de", "fr", "it", "ja", "zh", "pt-PT"]
    );
    for pair in WARNINGS.windows(2) {
        assert!(pair[0].0 < pair[1].0, "{} before {}", pair[0].0, pair[1].0);
    }
    for Warn(code, sentences) in WARNINGS {
        assert_eq!(sentences.len(), WARNING_LANGUAGES.len(), "{code}");
        let mut seen = BTreeSet::new();
        for (lang, text) in WARNING_LANGUAGES.iter().zip(sentences.iter()) {
            assert!(text.trim().len() > 10, "{code} in {lang} has no sentence");
            assert_eq!(*text, text.trim(), "{code} in {lang}");
            assert!(!text.contains('\n'), "{code} in {lang}");
            seen.insert(*text);
        }
        assert_eq!(
            seen.len(),
            sentences.len(),
            "{code}: two languages have the same sentence"
        );
    }
}

#[test]
fn docs_warning_codes_json_is_the_catalog() {
    let mut text = serde_json::to_string_pretty(&eh3d_server::errors::warnings_json()).unwrap();
    text.push('\n');
    let path = root().join("docs").join("warning-codes.json");
    if std::env::var("EH3D_WRITE_EXAMPLES").is_ok() {
        std::fs::write(&path, &text).unwrap();
    }
    let on_disk = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert_eq!(
        on_disk, text,
        "docs/warning-codes.json is not the catalog: EH3D_WRITE_EXAMPLES=1 cargo test --test warnings"
    );
}

#[test]
fn the_api_document_names_every_warning() {
    let doc = std::fs::read_to_string(root().join("docs").join("API.md")).unwrap();
    for Warn(code, _) in WARNINGS {
        assert!(
            doc.contains(&format!("`{code}`")),
            "docs/API.md does not name the warning {code}"
        );
        assert!(eh3d_server::errors::known_warning(code));
    }
    assert!(!eh3d_server::errors::known_warning("no_such_warning"));
}
