// =============================================================================
// EH3D-SERVER - src/audit.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What the server tells about what happens: the audit (who did what) and the log of the jobs.
//!
//! Both are lines of `key=value` text. The audit line goes to the console (the journal of the service keeps it with its date) and, when the settings say so, to
//! `audit.jsonl` in the data folder, one JSON object per line. The log of the jobs, `eh3d-jobs.log`, has one line at the start of every job and one at its end, with
//! what is needed to understand a failure afterwards. No secret is ever written: no password, no token and no part of one.
//!
//! The files are set aside at a size (`log_max_kb`): the full one becomes `<name>.1` and a new one starts, so they never grow without bound on the SD card of the CM5.
//! The log of the jobs keeps that one older copy, the audit keeps four.
//!
//! Each line of `audit.jsonl` ends with `h`, the SHA-256 of the `h` of the line before it and of the line itself: a line that is changed, taken out or put in
//! between is seen ([`broken_at`]). Lines cut off the end of the newest file are not seen, and neither is a chain written again by someone who can write the file.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A text file that grows by lines and is set aside when it gets big. A line that cannot be written is lost without a word: the log is not worth stopping a job for.
pub struct LogFile {
    path: PathBuf,
    max_bytes: u64,
    enabled: bool,
    /// How many older copies are kept.
    older: u32,
    lock: Mutex<()>,
}

/// How many older files the audit keeps (`audit.jsonl.1` is the newest of them).
const AUDIT_OLDER: u32 = 4;
/// What goes between the text of a line of the audit and its chain value.
const CHAIN_FIELD: &str = ",\"h\":\"";

fn older_path(path: &Path, n: u32) -> PathBuf {
    let mut older = path.as_os_str().to_owned();
    older.push(format!(".{n}"));
    PathBuf::from(older)
}

impl LogFile {
    pub fn new(path: PathBuf, enabled: bool, max_kb: u64) -> LogFile {
        LogFile {
            path,
            max_bytes: max_kb.saturating_mul(1024),
            enabled,
            older: 1,
            lock: Mutex::new(()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Adds a line; `false` when it was not written.
    pub fn append(&self, line: &str) -> bool {
        if !self.enabled {
            return false;
        }
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let size = std::fs::metadata(&self.path).map(|m| m.len()).unwrap_or(0);
        if size > 0 && size + line.len() as u64 + 1 > self.max_bytes {
            for n in (1..self.older).rev() {
                let _ = std::fs::rename(older_path(&self.path, n), older_path(&self.path, n + 1));
            }
            let _ = std::fs::rename(&self.path, older_path(&self.path, 1));
        }
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&self.path)
        {
            // a line cut short by a loss of power is closed first, so that the new one is not lost with it
            let mut last = *b"\n";
            if file.seek(SeekFrom::End(-1)).is_ok() {
                let _ = file.read_exact(&mut last);
            }
            if last[0] != b'\n' {
                let _ = writeln!(file);
            }
            return writeln!(file, "{line}").is_ok();
        }
        false
    }
}

/// A value as it goes in a line: as it is when it is made of plain characters, else between quotes (JSON text), so that a line splits on its spaces.
pub fn value_text(value: &str) -> String {
    let plain = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '/' | '@' | '-'));
    if plain {
        value.to_string()
    } else {
        serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
    }
}

/// `k=v k=v ...`.
pub fn pairs(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{k}={}", value_text(v)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// `event=name k=v ...`.
pub fn line(event: &str, fields: &[(&str, &str)]) -> String {
    let mut out = format!("event={}", value_text(event));
    if !fields.is_empty() {
        out.push(' ');
        out.push_str(&pairs(fields));
    }
    out
}

/// The audit of the server.
pub struct Audit {
    file: LogFile,
    /// The chain value of the last line written; `None` until it is read from the files.
    last: Mutex<Option<String>>,
    /// The refusals written in the minute that runs.
    denials: Mutex<Denials>,
}

/// The refusals of one address that are written in a minute; the rest are counted and told in one line.
const DENIALS_A_MINUTE: u32 = 20;
/// The addresses counted apart in a minute; those that come after share one count.
const DENIAL_ADDRESSES: usize = 256;

#[derive(Default)]
struct Denials {
    since: Option<Instant>,
    written: HashMap<String, u32>,
    left_out: u64,
}

impl Audit {
    pub fn new(data_dir: &Path, file: bool, max_kb: u64) -> Audit {
        let mut log = LogFile::new(data_dir.join("audit.jsonl"), file, max_kb);
        log.older = AUDIT_OLDER;
        Audit {
            file: log,
            last: Mutex::new(None),
            denials: Mutex::new(Denials::default()),
        }
    }

    pub fn path(&self) -> &Path {
        self.file.path()
    }

    /// A request that was refused. Refusals in a row from one address must not push the older lines out of the files: after a number of them in a minute they are
    /// only counted, and `denied_more` says how many when the next minute begins.
    pub fn denial(&self, ip: &str, fields: &[(&str, &str)]) {
        self.denial_at(Instant::now(), ip, fields);
    }

    fn denial_at(&self, now: Instant, ip: &str, fields: &[(&str, &str)]) {
        let (left_out, write) = {
            let mut d = self
                .denials
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut left_out = 0;
            if d.since
                .is_none_or(|since| now.duration_since(since) >= Duration::from_secs(60))
            {
                left_out = d.left_out;
                *d = Denials {
                    since: Some(now),
                    ..Denials::default()
                };
            }
            let key = if d.written.len() >= DENIAL_ADDRESSES && !d.written.contains_key(ip) {
                ""
            } else {
                ip
            };
            let count = d.written.entry(key.to_string()).or_insert(0);
            let write = *count < DENIALS_A_MINUTE;
            if write {
                *count += 1;
            } else {
                d.left_out += 1;
            }
            (left_out, write)
        };
        if left_out > 0 {
            self.event("denied_more", &[("count", &left_out.to_string())]);
        }
        if write {
            self.event("denied", fields);
        }
    }

    /// Says that something happened, and who did it (`who`, `role` and, when it is known, `ip` are the fields to give).
    pub fn event(&self, event: &str, fields: &[(&str, &str)]) {
        println!("{}", line(event, fields));
        if self.file.enabled {
            let mut object = serde_json::Map::new();
            object.insert("t".into(), serde_json::json!(crate::jobs::now()));
            object.insert("event".into(), serde_json::json!(event));
            for (k, v) in fields {
                if !matches!(*k, "t" | "event" | "h") {
                    object.insert((*k).into(), serde_json::json!(v));
                }
            }
            let body = serde_json::Value::Object(object).to_string();
            let mut last = self
                .last
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let previous = last.take().unwrap_or_else(|| last_chain(self.file.path()));
            let chain = chain_of(&previous, &body);
            let line = format!("{}{CHAIN_FIELD}{chain}\"}}", &body[..body.len() - 1]);
            let written = self.file.append(&line);
            *last = Some(if written { chain } else { previous });
        }
    }
}

/// The files of the audit that may be there, the oldest first.
fn audit_files(path: &Path) -> Vec<PathBuf> {
    (1..=AUDIT_OLDER)
        .rev()
        .map(|n| older_path(path, n))
        .chain([path.to_path_buf()])
        .collect()
}

/// The text of a file of the audit; bytes that a loss of power left behind do not hide the other lines.
fn audit_text(file: &Path) -> Option<String> {
    std::fs::read(file)
        .ok()
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
}

/// A line that reads as one object; a line cut short does not.
fn whole_line(raw: &str) -> bool {
    matches!(
        serde_json::from_str::<serde_json::Value>(raw),
        Ok(serde_json::Value::Object(_))
    )
}

fn chain_of(previous: &str, body: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    hash.update(previous.as_bytes());
    hash.update(body.as_bytes());
    hex::encode(hash.finalize())
}

/// A line as its text without the chain value and that value; `None` for a line that is not chained.
fn unchain(raw: &str) -> Option<(String, &str)> {
    let at = raw.rfind(CHAIN_FIELD)?;
    let value = raw[at + CHAIN_FIELD.len()..].strip_suffix("\"}")?;
    (value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| (format!("{}}}", &raw[..at]), value))
}

/// The chain value a new line follows: the one of the last whole line there is.
fn last_chain(path: &Path) -> String {
    for file in audit_files(path).iter().rev() {
        let Some(text) = audit_text(file) else {
            continue;
        };
        if let Some(raw) = text.lines().rev().find(|raw| whole_line(raw)) {
            return unchain(raw)
                .map(|(_, value)| value.to_string())
                .unwrap_or_default();
        }
    }
    String::new()
}

/// Follows the chain of the audit: `None` when every line follows the one before it, else the name of the file and the number of the first line that does not.
/// Lines written before the lines were chained are let through, and so is what is before the first line that is left once old files have been dropped.
pub fn broken_at(path: &Path) -> Option<(String, usize)> {
    let dropped = older_path(path, AUDIT_OLDER).exists();
    let mut previous = (!dropped).then(String::new);
    let mut chained = false;
    for file in audit_files(path) {
        let Some(text) = audit_text(&file) else {
            continue;
        };
        for (number, raw) in text.lines().enumerate() {
            if !whole_line(raw) {
                continue;
            }
            let good = match unchain(raw) {
                Some((body, value)) => {
                    let follows = previous
                        .as_deref()
                        .is_none_or(|p| chain_of(p, &body) == value);
                    previous = Some(value.to_string());
                    chained = true;
                    follows
                }
                None => !chained,
            };
            if !good {
                let name = file
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                return Some((name, number + 1));
            }
        }
    }
    None
}

/// What `GET /api/v1/audit` asks for: every field that is `None` lets all the lines through.
pub struct Filter {
    pub since: Option<u64>,
    pub until: Option<u64>,
    pub who: Option<String>,
    pub event: Option<String>,
    pub limit: usize,
}

/// The lines of the audit file that match, the newest first and at most `filter.limit`. The older copies the file was set aside as are read first. A line that does not read is
/// skipped. Each line comes as an object with `at` (seconds since 1970), `event` and the fields the event was written with.
pub fn read_lines(path: &Path, filter: &Filter) -> Vec<serde_json::Value> {
    let mut found: Vec<serde_json::Value> = Vec::new();
    for file in audit_files(path) {
        let Some(text) = audit_text(&file) else {
            continue;
        };
        for raw in text.lines() {
            let Ok(serde_json::Value::Object(mut line)) = serde_json::from_str(raw) else {
                continue;
            };
            let at = line.remove("t").and_then(|v| v.as_u64()).unwrap_or(0);
            line.remove("h");
            if filter.since.is_some_and(|s| at < s) || filter.until.is_some_and(|u| at > u) {
                continue;
            }
            let text_of = |key: &str| line.get(key).and_then(|v| v.as_str()).map(str::to_string);
            if filter.who.is_some() && text_of("who") != filter.who {
                continue;
            }
            if filter.event.is_some() && text_of("event") != filter.event {
                continue;
            }
            line.insert("at".into(), serde_json::json!(at));
            found.push(serde_json::Value::Object(line));
        }
    }
    found.reverse();
    found.truncate(filter.limit);
    found
}

/// The moment of a count of seconds since 1970 in UTC, as `2000-01-31T12:00:00Z`.
pub fn iso(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // days since 1970-01-01 to a civil date (the algorithm of H. Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eh3d-audit-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn values_with_spaces_or_quotes_are_quoted_and_plain_ones_are_not() {
        assert_eq!(value_text("juan"), "juan");
        assert_eq!(value_text("10.0.0.7"), "10.0.0.7");
        assert_eq!(value_text("two words"), "\"two words\"");
        assert_eq!(value_text("a\"b\nc"), "\"a\\\"b\\nc\"");
        assert_eq!(value_text(""), "\"\"");
        assert_eq!(
            line("job_start", &[("job", "ab12"), ("name", "my board")]),
            "event=job_start job=ab12 name=\"my board\""
        );
    }

    #[test]
    fn the_dates_are_those_of_the_calendar() {
        assert_eq!(iso(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso(1_709_210_096), "2024-02-29T12:34:56Z");
        assert_eq!(iso(4_102_444_799), "2099-12-31T23:59:59Z");
    }

    #[test]
    fn the_audit_file_gets_one_json_object_per_event_and_can_be_off() {
        let d = dir("audit");
        let on = Audit::new(&d, true, 1024);
        on.event(
            "login",
            &[("who", "juan"), ("ip", "10.0.0.7"), ("event", "forged")],
        );
        on.event("logout", &[("who", "juan")]);
        let text = std::fs::read_to_string(on.path()).unwrap();
        let rows: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["event"], "login");
        assert_eq!(rows[0]["who"], "juan");
        assert!(rows[0]["t"].as_u64().unwrap() > 1_000_000_000);
        let d2 = dir("audit-off");
        Audit::new(&d2, false, 1024).event("login", &[("who", "juan")]);
        assert!(!d2.join("audit.jsonl").exists());
    }

    #[test]
    fn the_audit_is_read_back_newest_first_with_its_filters() {
        let d = dir("read");
        let path = d.join("audit.jsonl");
        std::fs::create_dir_all(&d).unwrap();
        let rows = [
            r#"{"t":100,"event":"login","who":"juan"}"#,
            r#"{"t":200,"event":"logout","who":"juan"}"#,
            "not json at all",
            r#"{"t":300,"event":"login","who":"ana"}"#,
        ];
        std::fs::write(
            d.join("audit.jsonl.1"),
            format!(
                "{}
",
                rows[0]
            ),
        )
        .unwrap();
        std::fs::write(
            &path,
            format!(
                "{}
{}
{}
",
                rows[1], rows[2], rows[3]
            ),
        )
        .unwrap();
        let all = Filter {
            since: None,
            until: None,
            who: None,
            event: None,
            limit: 10,
        };
        let list = read_lines(&path, &all);
        let times: Vec<u64> = list.iter().map(|l| l["at"].as_u64().unwrap()).collect();
        assert_eq!(times, vec![300, 200, 100]);
        assert!(list[0].get("t").is_none());
        let juan = Filter {
            who: Some("juan".into()),
            ..all
        };
        assert_eq!(read_lines(&path, &juan).len(), 2);
        let logins_since = Filter {
            since: Some(150),
            event: Some("login".into()),
            limit: 10,
            until: None,
            who: None,
        };
        let found = read_lines(&path, &logins_since);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0]["who"], "ana");
        let one = Filter {
            since: None,
            until: Some(250),
            who: None,
            event: None,
            limit: 1,
        };
        assert_eq!(read_lines(&path, &one)[0]["at"], 200);
        assert!(read_lines(&d.join("missing.jsonl"), &one).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_line_of_the_audit_that_was_changed_or_taken_out_is_pointed_out() {
        let d = dir("chain");
        let first = Audit::new(&d, true, 1024);
        first.event("login", &[("who", "juan")]);
        first.event("job_start", &[("who", "juan")]);
        // a new start of the server goes on with the same chain
        let path = first.path().to_path_buf();
        drop(first);
        Audit::new(&d, true, 1024).event("logout", &[("who", "juan")]);
        assert_eq!(broken_at(&path), None);
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replacen("job_start", "job_other", 1)).unwrap();
        assert_eq!(broken_at(&path), Some(("audit.jsonl".to_string(), 2)));
        let without: Vec<&str> = text.lines().filter(|l| !l.contains("job_start")).collect();
        std::fs::write(&path, without.join("\n")).unwrap();
        assert_eq!(broken_at(&path), Some(("audit.jsonl".to_string(), 2)));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn refusals_in_a_row_are_counted_and_do_not_fill_the_audit() {
        let d = dir("denials");
        let audit = Audit::new(&d, true, 1024);
        let start = std::time::Instant::now();
        for _ in 0..50 {
            audit.denial_at(start, "10.0.0.9", &[("ip", "10.0.0.9")]);
        }
        audit.denial_at(start, "10.0.0.5", &[("ip", "10.0.0.5")]);
        audit.denial_at(
            start + std::time::Duration::from_secs(61),
            "10.0.0.9",
            &[("ip", "10.0.0.9")],
        );
        let text = std::fs::read_to_string(audit.path()).unwrap();
        assert_eq!(text.matches("\"event\":\"denied\"").count(), 22);
        assert_eq!(text.matches("\"event\":\"denied_more\"").count(), 1);
        assert!(text.contains("\"count\":\"30\""));
        assert_eq!(broken_at(audit.path()), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_audit_keeps_four_older_files_and_the_chain_goes_through_them() {
        let d = dir("chain-files");
        let audit = Audit::new(&d, true, 1);
        let long = "x".repeat(600);
        for _ in 0..12 {
            audit.event("denied", &[("path", &long)]);
        }
        assert!(d.join("audit.jsonl.4").exists());
        assert!(!d.join("audit.jsonl.5").exists());
        assert_eq!(broken_at(audit.path()), None);
        let all = Filter {
            since: None,
            until: None,
            who: None,
            event: None,
            limit: 100,
        };
        let lines = read_lines(audit.path(), &all);
        assert_eq!(lines.len(), 5);
        assert!(lines[0].get("h").is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_full_file_is_set_aside_and_a_new_one_starts() {
        let d = dir("rotate");
        let log = LogFile::new(d.join("x.log"), true, 16);
        let long = "x".repeat(600);
        for _ in 0..40 {
            log.append(&long);
        }
        let now = std::fs::metadata(d.join("x.log")).unwrap().len();
        assert!(now <= 16 * 1024, "the file stays under its limit: {now}");
        assert!(d.join("x.log.1").exists());
    }

    #[test]
    fn a_line_after_a_cut_one_is_written_on_its_own() {
        let d = dir("cut");
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("log");
        std::fs::write(&path, "one\ntwo cut sho").unwrap();
        LogFile::new(path.clone(), true, 100).append("three");
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text, "one\ntwo cut sho\nthree\n");
        let _ = std::fs::remove_dir_all(&d);
    }
}
