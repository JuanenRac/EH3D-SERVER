// =============================================================================
// EH3D-SERVER - src/printer_history.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The history of the prints of the printers the server watches (`eh3d.printers.history/1`): when a print started, paused, went on and how it ended, written down by the
//! server from the changes of the state it reads. **Read-only**: it is made only from what the printers said, and nothing is asked of a printer for it.
//!
//! The rules keep it honest. The first thing heard of a printer sets the starting point and writes nothing (a server that starts while a printer is printing does not
//! claim it saw the print begin). A printer that stops answering is not an end of a print: its last known state is kept until it speaks again. An end is written only
//! when the printer was preparing, printing or paused before. The list is bounded (the oldest events go first) and is kept in a file of the data folder so that a
//! restart does not lose it.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The name and version of the contract of the history.
pub const CONTRACT: &str = "eh3d.printers.history/1";

/// The most events kept in all.
pub const MAX_EVENTS: usize = 200;

/// The words of an event.
pub const KINDS: &[&str] = &[
    "started",
    "paused",
    "resumed",
    "finished",
    "failed",
    "cancelled",
    "error",
    "emergency",
];

/// One thing that happened to a print.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Event {
    /// When it was noticed, in seconds since 1970.
    pub at_unix: u64,
    pub printer: String,
    /// One of [`KINDS`].
    pub kind: String,
    /// The name of the job, empty when the printer did not say it.
    pub job_name: String,
    /// The codes of the alerts the printer had when it ended.
    pub alerts: Vec<String>,
}

/// The history in memory, and where it is kept.
#[derive(Debug, Default)]
pub struct History {
    path: Option<PathBuf>,
    last: HashMap<String, (String, String)>,
    events: VecDeque<Event>,
}

fn live(state: &str) -> bool {
    matches!(state, "preparing" | "printing" | "paused")
}

impl History {
    /// An empty history that is not kept anywhere.
    pub fn new() -> History {
        History::default()
    }

    /// The history kept in `path`: what was written there is read back (a file that does not read is the same as none; the list starts again).
    pub fn open(path: PathBuf) -> History {
        let events: Vec<Event> = crate::store::read_json(&path)
            .ok()
            .flatten()
            .unwrap_or_default();
        let skip = events.len().saturating_sub(MAX_EVENTS);
        History {
            path: Some(path),
            last: HashMap::new(),
            events: events.into_iter().skip(skip).collect(),
        }
    }

    /// Takes a reading of a printer at `at_unix`. `state` is the word of the contract (`unknown` for a printer that did not answer), `job` the name of its job and
    /// `alerts` the codes it has now. Gives the event written, if there is one.
    pub fn observe(
        &mut self,
        printer: &str,
        state: &str,
        job: &str,
        alerts: &[String],
        at_unix: u64,
    ) -> Option<Event> {
        if state == "unknown" {
            return None;
        }
        let before = self
            .last
            .insert(printer.to_string(), (state.to_string(), job.to_string()));
        let (was, was_job) = before?;
        let (kind, name) = match state {
            "printing" if was == "paused" => ("resumed", job),
            "printing" if !live(&was) => ("started", job),
            "preparing" if !live(&was) => ("started", job),
            "paused" if was == "printing" || was == "preparing" => ("paused", job),
            "finished" | "failed" | "cancelled" | "error" | "emergency" if live(&was) => (
                state,
                if job.is_empty() {
                    was_job.as_str()
                } else {
                    job
                },
            ),
            _ => return None,
        };
        let event = Event {
            at_unix,
            printer: printer.to_string(),
            kind: kind.to_string(),
            job_name: name.to_string(),
            alerts: if matches!(kind, "started" | "paused" | "resumed") {
                Vec::new()
            } else {
                alerts.to_vec()
            },
        };
        self.events.push_back(event.clone());
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
        self.save();
        Some(event)
    }

    fn save(&self) {
        if let Some(path) = &self.path {
            let list: Vec<&Event> = self.events.iter().collect();
            // a history that cannot be written is still kept in memory; the file is a convenience
            let _ = crate::store::write_json(path, &list);
        }
    }

    /// Forgets a printer that was removed: its events stay (they happened), but the next reading of another printer with the same id starts a new line.
    pub fn forget(&mut self, printer: &str) {
        self.last.remove(printer);
    }

    /// The events of a printer (all the printers when `printer` is `None`), the newest first, at most `limit`.
    pub fn list(&self, printer: Option<&str>, limit: usize) -> Vec<Event> {
        self.events
            .iter()
            .rev()
            .filter(|e| printer.is_none_or(|p| e.printer == p))
            .take(limit)
            .cloned()
            .collect()
    }

    /// The document of the history of one printer.
    pub fn document(&self, printer: &str, limit: usize) -> Value {
        let events = self.list(Some(printer), limit);
        json!({
            "schema": CONTRACT,
            "read_only": true,
            "printer": printer,
            "kept": MAX_EVENTS,
            "events": events,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(h: &mut History, state: &str, job: &str, at: u64) -> Option<Event> {
        h.observe("p", state, job, &[], at)
    }

    #[test]
    fn the_first_thing_heard_writes_nothing() {
        let mut h = History::new();
        assert_eq!(seen(&mut h, "printing", "box", 1), None);
        assert!(h.list(None, 10).is_empty());
    }

    #[test]
    fn a_print_from_start_to_finish_is_written() {
        let mut h = History::new();
        assert_eq!(seen(&mut h, "idle", "", 1), None);
        assert_eq!(seen(&mut h, "printing", "box", 2).unwrap().kind, "started");
        assert_eq!(seen(&mut h, "printing", "box", 3), None);
        assert_eq!(seen(&mut h, "paused", "box", 4).unwrap().kind, "paused");
        assert_eq!(seen(&mut h, "printing", "box", 5).unwrap().kind, "resumed");
        let end = seen(&mut h, "finished", "box", 6).unwrap();
        assert_eq!(
            (end.kind.as_str(), end.job_name.as_str()),
            ("finished", "box")
        );
        let kinds: Vec<_> = h.list(Some("p"), 10).into_iter().map(|e| e.kind).collect();
        assert_eq!(
            kinds,
            ["finished", "resumed", "paused", "started"],
            "newest first"
        );
    }

    #[test]
    fn a_printer_that_goes_quiet_does_not_end_the_print() {
        let mut h = History::new();
        seen(&mut h, "idle", "", 1);
        seen(&mut h, "printing", "box", 2);
        assert_eq!(seen(&mut h, "unknown", "", 3), None);
        assert_eq!(seen(&mut h, "printing", "box", 4), None, "not a new start");
        assert_eq!(seen(&mut h, "failed", "", 5).unwrap().job_name, "box");
    }

    #[test]
    fn an_end_without_a_print_before_it_is_not_written() {
        let mut h = History::new();
        seen(&mut h, "idle", "", 1);
        assert_eq!(seen(&mut h, "finished", "box", 2), None);
        assert_eq!(seen(&mut h, "error", "box", 3), None);
        assert_eq!(seen(&mut h, "failed", "box", 4), None);
        assert!(h.list(None, 10).is_empty());
    }

    #[test]
    fn the_ends_that_are_not_a_finish_keep_the_alert_codes() {
        for end in ["failed", "cancelled", "error", "emergency"] {
            let mut h = History::new();
            seen(&mut h, "idle", "", 1);
            seen(&mut h, "printing", "x", 2);
            let alerts = vec!["HMS_0700_0100_0003_0002".to_string()];
            let e = h.observe("p", end, "x", &alerts, 3).unwrap();
            assert_eq!(e.kind, end);
            assert_eq!(e.alerts, alerts);
        }
    }

    #[test]
    fn the_printers_do_not_mix_and_the_limit_and_the_order_hold() {
        let mut h = History::new();
        for p in ["a", "b"] {
            h.observe(p, "idle", "", &[], 1);
            h.observe(p, "printing", p, &[], 2);
        }
        assert_eq!(h.list(Some("a"), 10).len(), 1);
        assert_eq!(h.list(None, 10).len(), 2);
        assert_eq!(h.list(None, 1).len(), 1);
        assert_eq!(h.list(None, 1)[0].printer, "b");
        assert!(h.list(Some("zzz"), 10).is_empty());
    }

    #[test]
    fn the_history_is_bounded() {
        let mut h = History::new();
        h.observe("p", "idle", "", &[], 0);
        for i in 0..(MAX_EVENTS as u64 + 50) {
            let state = if i % 2 == 0 { "printing" } else { "finished" };
            h.observe("p", state, "j", &[], i);
        }
        assert_eq!(h.list(None, 10_000).len(), MAX_EVENTS);
    }

    #[test]
    fn a_forgotten_printer_starts_a_new_line_and_the_document_has_its_contract() {
        let mut h = History::new();
        seen(&mut h, "idle", "", 1);
        seen(&mut h, "printing", "box", 2);
        h.forget("p");
        assert_eq!(seen(&mut h, "finished", "box", 3), None);
        let doc = h.document("p", 5);
        assert_eq!(doc["schema"], CONTRACT);
        assert_eq!(doc["read_only"], true);
        assert_eq!(doc["events"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn what_is_written_is_read_back_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("eh3d-history-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("printer-history.json");
        {
            let mut h = History::open(path.clone());
            seen(&mut h, "idle", "", 1);
            seen(&mut h, "printing", "box", 2);
        }
        let again = History::open(path.clone());
        assert_eq!(again.list(None, 10).len(), 1);
        assert_eq!(again.list(None, 10)[0].job_name, "box");
        std::fs::write(&path, b"not json").unwrap();
        assert!(
            History::open(path).list(None, 10).is_empty(),
            "a damaged file starts again"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
