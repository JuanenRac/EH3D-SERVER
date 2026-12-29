// =============================================================================
// EH3D-SERVER - src/records.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What the pick-and-place and the laser programs keep on the server so that several programs see the same state: the process of a board (its phases, with the tasks, the state
//! and the load-out of each) and the results of the material tests of a laser. They are records only: nothing here moves a machine, starts a job or changes a limit of one.
//!
//! The rules of a process are the ones PHOENIX-PNP keeps on paper: the phases done come first, at most one is going and the rest are pending; a phase that has begun keeps its
//! name, its tasks and its load-out; a phase that is going can only become done. A change names the `revision` it read, so that of two programs that write one wins and the
//! other is told. The files are `pnp-processes.json` and `laser-material-tests.json` of the data folder.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::ids::{self, Kind};
use crate::store;
use crate::sync::Locked;

/// The most processes and the most material tests the server keeps.
pub const MAX_PROCESSES: usize = 500;
pub const MAX_MATERIAL_TESTS: usize = 2_000;
/// The most phases of a process, tasks of a phase, characters of a name and feeders of a load-out (the limits of PHOENIX-PNP).
const MAX_PHASES: usize = 16;
const MAX_TASKS: usize = 16;
const MAX_NAME: usize = 48;
const MAX_LOADOUT: usize = 64;
/// The most characters of a free text (the name of a process or of a material, a job, a machine) and of a note.
const MAX_LABEL: usize = 80;
const MAX_NOTE: usize = 500;

/// Why a record was refused.
#[derive(Debug, PartialEq)]
pub enum RecordError {
    Bad(String),
    Unknown,
    Conflict(String),
    Full,
    Storage,
}

impl RecordError {
    pub fn code(&self) -> &'static str {
        match self {
            RecordError::Bad(_) => "bad_record",
            RecordError::Unknown => "unknown_record",
            RecordError::Conflict(_) => "record_conflict",
            RecordError::Full => "too_big",
            RecordError::Storage => "storage",
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            RecordError::Bad(_) | RecordError::Full => 422,
            RecordError::Unknown => 404,
            RecordError::Conflict(_) => 409,
            RecordError::Storage => 500,
        }
    }

    pub fn detail(&self) -> String {
        match self {
            RecordError::Bad(why) | RecordError::Conflict(why) => why.clone(),
            RecordError::Full => "the server keeps no more of these: remove one".to_string(),
            RecordError::Unknown | RecordError::Storage => String::new(),
        }
    }
}

fn bad(why: impl Into<String>) -> RecordError {
    RecordError::Bad(why.into())
}

/// Whether a phase is waiting, going on or finished.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PhaseState {
    Pending,
    Going,
    Done,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Phase {
    pub name: String,
    pub tasks: Vec<String>,
    pub state: PhaseState,
    /// The feeders loaded for this phase.
    #[serde(default)]
    pub loadout: Vec<String>,
}

/// What a program sends for a process.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProcessInput {
    pub name: String,
    /// The job or the board the process is of, in the words of the program.
    #[serde(default)]
    pub job: Option<String>,
    pub phases: Vec<Phase>,
    /// The revision that was read; needed to change a process and ignored for a new one.
    #[serde(default)]
    pub revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Process {
    pub id: String,
    pub name: String,
    pub job: Option<String>,
    pub revision: u64,
    pub phases: Vec<Phase>,
    /// Who wrote it last.
    pub by: String,
    pub created: u64,
    pub updated: u64,
}

/// What a material test was for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TestKind {
    PowerSpeed,
    Interval,
    Kerf,
    Cut,
}

/// What a program sends for the result of a material test.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MaterialInput {
    pub material: String,
    #[serde(default)]
    pub thickness_mm: Option<f64>,
    pub kind: TestKind,
    pub power_pct: f64,
    pub speed_mm_min: f64,
    pub passes: u32,
    #[serde(default)]
    pub interval_mm: Option<f64>,
    #[serde(default)]
    pub kerf_mm: Option<f64>,
    #[serde(default)]
    pub machine: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MaterialTest {
    pub id: String,
    #[serde(flatten)]
    pub result: Stored,
    pub by: String,
    pub created: u64,
}

/// The fields of a result as they are kept (`MaterialInput` without its refusal of other members, which does not work under `flatten`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stored {
    pub material: String,
    pub thickness_mm: Option<f64>,
    pub kind: TestKind,
    pub power_pct: f64,
    pub speed_mm_min: f64,
    pub passes: u32,
    pub interval_mm: Option<f64>,
    pub kerf_mm: Option<f64>,
    pub machine: Option<String>,
    pub note: Option<String>,
}

fn label(what: &str, text: &str, max: usize) -> Result<(), RecordError> {
    if !crate::apps::valid_label(text, max) {
        return Err(bad(format!(
            "{what} is 1 to {max} characters, with no control characters"
        )));
    }
    Ok(())
}

/// A name or a feeder of a phase: no control character and none of the separators of the files of PHOENIX-PNP.
fn item(what: &str, text: &str) -> Result<(), RecordError> {
    if text.trim().is_empty()
        || text.chars().count() > MAX_NAME
        || text.chars().any(|c| c.is_control() || c == '|' || c == ',')
    {
        return Err(bad(format!(
            "{what} is 1 to {MAX_NAME} characters, with no control characters, `|` or `,`"
        )));
    }
    Ok(())
}

/// The tasks a phase may have, as PHOENIX-PNP writes them.
fn known_task(word: &str) -> bool {
    let words: Vec<String> = word
        .split_whitespace()
        .map(str::to_ascii_lowercase)
        .collect();
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    matches!(
        words.as_slice(),
        ["load" | "reflow" | "glue" | "through-hole" | "inspect"]
            | ["solder", "by", "hand"]
            | ["place", "top" | "bottom"]
            | ["place", "top" | "bottom", "by", "hand" | "machine"]
    )
}

/// The rules of a process on its own.
pub fn check_process(input: &ProcessInput) -> Result<(), RecordError> {
    label("the name", &input.name, MAX_LABEL)?;
    if let Some(job) = &input.job {
        label("the job", job, MAX_LABEL)?;
    }
    if input.phases.is_empty() || input.phases.len() > MAX_PHASES {
        return Err(bad(format!("a process has 1 to {MAX_PHASES} phases")));
    }
    let (mut going, mut pending) = (false, false);
    for (i, phase) in input.phases.iter().enumerate() {
        item("the name of a phase", &phase.name)?;
        if input.phases[..i]
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&phase.name))
        {
            return Err(bad("two phases have the same name"));
        }
        if phase.tasks.is_empty() || phase.tasks.len() > MAX_TASKS {
            return Err(bad(format!("a phase has 1 to {MAX_TASKS} tasks")));
        }
        if !phase.tasks.iter().all(|t| known_task(t)) {
            return Err(bad(
                "a task is load, place top, place bottom by hand, reflow, solder by hand, glue, through-hole or inspect",
            ));
        }
        if phase.loadout.len() > MAX_LOADOUT {
            return Err(bad(format!(
                "a load-out has {MAX_LOADOUT} feeders at the most"
            )));
        }
        for feeder in &phase.loadout {
            item("a feeder", feeder)?;
        }
        match phase.state {
            PhaseState::Done if going || pending => {
                return Err(bad("a phase is done after one that is pending or going"))
            }
            PhaseState::Done => {}
            PhaseState::Going if going || pending => {
                return Err(bad(
                    "one phase at the most is going, and none after one that is pending",
                ))
            }
            PhaseState::Going => going = true,
            PhaseState::Pending => pending = true,
        }
    }
    Ok(())
}

/// What a change may not touch: a phase that has begun keeps its place, its name, its tasks and its load-out, and its state never goes back.
pub fn check_change(before: &[Phase], after: &[Phase]) -> Result<(), RecordError> {
    for (i, old) in before.iter().enumerate() {
        if old.state == PhaseState::Pending {
            continue;
        }
        let locked = |why: &str| RecordError::Conflict(format!("phase {}: {why}", i + 1));
        let Some(new) = after.get(i) else {
            return Err(locked("it has begun and cannot be taken out"));
        };
        if new.name != old.name || new.tasks != old.tasks || new.loadout != old.loadout {
            return Err(locked(
                "it has begun, so its name, its tasks and its load-out cannot change",
            ));
        }
        let forward = new.state == old.state
            || (old.state == PhaseState::Going && new.state == PhaseState::Done);
        if !forward {
            return Err(locked("its state cannot go back"));
        }
    }
    Ok(())
}

/// The rules of the result of a material test.
pub fn check_material(m: &MaterialInput) -> Result<(), RecordError> {
    label("the material", &m.material, MAX_LABEL)?;
    if let Some(machine) = &m.machine {
        label("the machine", machine, MAX_LABEL)?;
    }
    if let Some(note) = &m.note {
        label("the note", note, MAX_NOTE)?;
    }
    let within = |name: &str, value: f64, above: f64, up_to: f64| {
        if value.is_finite() && value > above && value <= up_to {
            Ok(())
        } else {
            Err(bad(format!(
                "{name} is a number above {above} and up to {up_to}"
            )))
        }
    };
    within("power_pct", m.power_pct, 0.0, 100.0)?;
    within("speed_mm_min", m.speed_mm_min, 0.0, 100_000.0)?;
    if !(1..=100).contains(&m.passes) {
        return Err(bad("passes is a whole number from 1 to 100"));
    }
    if let Some(v) = m.thickness_mm {
        within("thickness_mm", v, 0.0, 200.0)?;
    }
    if let Some(v) = m.interval_mm {
        within("interval_mm", v, 0.0, 10.0)?;
    }
    if let Some(v) = m.kerf_mm {
        within("kerf_mm", v, 0.0, 5.0)?;
    }
    Ok(())
}

struct Book<T> {
    path: PathBuf,
    list: Vec<T>,
}

impl<T: Serialize + serde::de::DeserializeOwned + Clone> Book<T> {
    fn open(path: PathBuf) -> io::Result<Self> {
        let list = store::read_json(&path)?.unwrap_or_default();
        Ok(Book { path, list })
    }

    /// Puts the new list on the disk and only then in memory.
    fn keep(&mut self, list: Vec<T>) -> Result<(), RecordError> {
        store::write_json(&self.path, &list).map_err(|_| RecordError::Storage)?;
        self.list = list;
        Ok(())
    }
}

/// The records of the server.
pub struct Records {
    processes: Mutex<Book<Process>>,
    materials: Mutex<Book<MaterialTest>>,
}

impl Records {
    pub fn open(data_dir: &Path) -> io::Result<Records> {
        Ok(Records {
            processes: Mutex::new(Book::open(data_dir.join("pnp-processes.json"))?),
            materials: Mutex::new(Book::open(data_dir.join("laser-material-tests.json"))?),
        })
    }

    pub fn processes(&self) -> Vec<Process> {
        self.processes.locked().list.clone()
    }

    pub fn process(&self, id: &str) -> Result<Process, RecordError> {
        self.processes
            .locked()
            .list
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or(RecordError::Unknown)
    }

    pub fn add_process(
        &self,
        input: ProcessInput,
        by: &str,
        at: u64,
    ) -> Result<Process, RecordError> {
        check_process(&input)?;
        let mut book = self.processes.locked();
        if book.list.len() >= MAX_PROCESSES {
            return Err(RecordError::Full);
        }
        let made = Process {
            id: ids::new(Kind::Record),
            name: input.name,
            job: input.job,
            revision: 1,
            phases: input.phases,
            by: by.to_string(),
            created: at,
            updated: at,
        };
        let mut list = book.list.clone();
        list.push(made.clone());
        book.keep(list)?;
        Ok(made)
    }

    pub fn change_process(
        &self,
        id: &str,
        input: ProcessInput,
        by: &str,
        at: u64,
    ) -> Result<Process, RecordError> {
        check_process(&input)?;
        let mut book = self.processes.locked();
        let place = book
            .list
            .iter()
            .position(|p| p.id == id)
            .ok_or(RecordError::Unknown)?;
        let mut kept = book.list[place].clone();
        if input.revision != Some(kept.revision) {
            return Err(RecordError::Conflict(format!(
                "the process is at revision {}: read it again and send that revision",
                kept.revision
            )));
        }
        check_change(&kept.phases, &input.phases)?;
        kept.name = input.name;
        kept.job = input.job;
        kept.phases = input.phases;
        kept.revision += 1;
        kept.by = by.to_string();
        kept.updated = at;
        let mut list = book.list.clone();
        list[place] = kept.clone();
        book.keep(list)?;
        Ok(kept)
    }

    pub fn remove_process(&self, id: &str) -> Result<(), RecordError> {
        let mut book = self.processes.locked();
        let mut list = book.list.clone();
        list.retain(|p| p.id != id);
        if list.len() == book.list.len() {
            return Err(RecordError::Unknown);
        }
        book.keep(list)
    }

    /// The results, the newest first; with `material`, only the ones of it (in any letter case).
    pub fn material_tests(&self, material: Option<&str>) -> Vec<MaterialTest> {
        let wanted = material.map(|m| m.trim().to_lowercase());
        self.materials
            .locked()
            .list
            .iter()
            .rev()
            .filter(|t| {
                wanted
                    .as_ref()
                    .is_none_or(|w| t.result.material.trim().to_lowercase() == *w)
            })
            .cloned()
            .collect()
    }

    pub fn add_material_test(
        &self,
        input: MaterialInput,
        by: &str,
        at: u64,
    ) -> Result<MaterialTest, RecordError> {
        check_material(&input)?;
        let mut book = self.materials.locked();
        if book.list.len() >= MAX_MATERIAL_TESTS {
            return Err(RecordError::Full);
        }
        let made = MaterialTest {
            id: ids::new(Kind::Record),
            result: Stored {
                material: input.material,
                thickness_mm: input.thickness_mm,
                kind: input.kind,
                power_pct: input.power_pct,
                speed_mm_min: input.speed_mm_min,
                passes: input.passes,
                interval_mm: input.interval_mm,
                kerf_mm: input.kerf_mm,
                machine: input.machine,
                note: input.note,
            },
            by: by.to_string(),
            created: at,
        };
        let mut list = book.list.clone();
        list.push(made.clone());
        book.keep(list)?;
        Ok(made)
    }

    pub fn remove_material_test(&self, id: &str) -> Result<(), RecordError> {
        let mut book = self.materials.locked();
        let mut list = book.list.clone();
        list.retain(|t| t.id != id);
        if list.len() == book.list.len() {
            return Err(RecordError::Unknown);
        }
        book.keep(list)
    }
}
