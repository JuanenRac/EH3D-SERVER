// =============================================================================
// EH3D-SERVER - src/cnc.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The CNC machines with no hardware behind: routers, mills and engravers driven by G-code, held to the travel of the machine, with a jog that has limits and an emergency
//! stop that latches the machine until an administrator releases it. The plugin `cnc` (`src/plugin_cnc.rs`) only hands the machines of the server to this engine.
//!
//! The program is cleaned and read by the same reader the `bungard` plugin uses (`src/gcode.rs`), so a line that one refuses the other refuses too. What this engine adds is
//! the look at every move against the travel of the machine, the turns of the spindle against its limit, and the simulated run: each line takes `step_ms` milliseconds, and
//! the position of the head follows the lines that were done. A connection other than the simulator (`grbl`, `node`) is not served yet.

use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;

use serde_json::{json, Value};

use crate::gcode::{self, Entry};
use crate::latches::Latches;
use crate::plugins::{PluginError, PluginResult, PluginStatus, Prepared, WorkState};
use crate::simjobs::{evenly, flag_in, known_keys, num, number_in, round2, SimBook};
use crate::sync::Locked;

/// The settings a CNC machine may have: key and what it takes.
pub const SETTINGS_HELP: &[(&str, &str)] = &[
    ("connection", "how the machine is reached: {\"kind\": \"demo\"} (the simulator, the default); `grbl` and `node` are not served yet"),
    ("travel_x_mm", "the travel of X, 0 to 5000: a move outside 0 to this is refused (not set: the check is off and the job says so)"),
    ("travel_y_mm", "the travel of Y, 0 to 5000: a move outside 0 to this is refused (not set: the check is off)"),
    ("travel_z_mm", "the travel of Z, 0 to 5000: a move outside minus this to plus this is refused (not set: the check is off)"),
    ("reject_out_of_travel", "a program that leaves the travel is refused (true by default); false lets it in and the job lists the lines"),
    ("jog_max_mm", "the longest jog, 0.01 to 500 (50 by default)"),
    ("jog_max_feed", "the fastest jog feed in mm/min, 1 to 30000 (1000 by default)"),
    ("spindle_max_rpm", "the most turns a program may ask of the spindle, 0 to 65535 (12000 by default)"),
    ("feed_max_mm_min", "the fastest feed (F) a program may ask in mm/min, 1 to 30000 (30000 by default)"),
    ("rapid_mm_min", "the speed of a rapid move for the estimate, 1 to 100000 (3000 by default)"),
    ("latch_on_stop", "an emergency stop latches the machine until an administrator releases it (true by default)"),
    ("step_ms", "the milliseconds one line takes in the simulator, 0 to 3600000 (20 by default; 0 ends a job as soon as it runs)"),
    ("work_offsets", "the origin of the work systems G55 to G59 in machine coordinates, {\"G55\": {\"x\": 10, \"y\": 20, \"z\": 0}, ...}, each from -5000 to 5000 with the three axes (not set: a program that names that system is refused)"),
    ("reference_g28", "the place G28 goes to in machine coordinates, {\"x\", \"y\", \"z\"} from -5000 to 5000 (not set: a program with G28 is refused)"),
    ("reference_g30", "the place G30 goes to in machine coordinates, {\"x\", \"y\", \"z\"} from -5000 to 5000 (not set: a program with G30 is refused)"),
    ("tool_table", "the tools a program may name, {\"1\": {\"radius_mm\": 3, \"length_mm\": 12.5}, ...} with the tool number from 1 to 999 (at most 100 tools): D of G41/G42 takes the radius, H of G43 the length (a tool or a value that is not there: the program is refused; empty by default)"),
];

/// The most lines of code a job may have.
pub const MAX_LINES: usize = 200_000;
/// The slack on the limits of the travel, in mm (rounding of the numbers of a program).
const EDGE_EPS: f64 = 1e-6;
/// The axes a jog may move.
const AXES: [char; 3] = ['x', 'y', 'z'];

/// The settings of a CNC machine, checked.
#[derive(Debug, Clone, PartialEq)]
pub struct CncConfig {
    pub travel: [Option<f64>; 3],
    pub reject_out_of_travel: bool,
    pub jog_max_mm: f64,
    pub jog_max_feed: f64,
    pub spindle_max_rpm: f64,
    pub feed_max_mm_min: f64,
    pub rapid_mm_min: f64,
    pub latch_on_stop: bool,
    pub step_ms: f64,
    /// The origin of G55 to G59 (index 0 is G55) in machine coordinates; `None`: not configured, so a program that names the system is refused.
    pub work_offsets: [Option<[f64; 3]>; 5],
    /// The places G28 and G30 go to in machine coordinates; `None`: not configured, so a program with the code is refused.
    pub reference_g28: Option<[f64; 3]>,
    pub reference_g30: Option<[f64; 3]>,
    /// The tools of the table by number: the radius (D of G41/G42) and the length (H of G43), each only when it was given.
    pub tools: BTreeMap<u32, ToolEntry>,
}

/// One tool of the table of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ToolEntry {
    pub radius_mm: Option<f64>,
    pub length_mm: Option<f64>,
}

/// The most tools a machine may have in its table.
const MAX_TOOLS: usize = 100;
/// The range of a place or an offset of a setting, in mm.
const PLACE_RANGE: f64 = 5000.0;

/// A place `{"x", "y", "z"}` of a setting, the three axes given and each inside the range.
fn place_of(v: &Value, what: &str) -> Result<[f64; 3], String> {
    let obj = v
        .as_object()
        .ok_or_else(|| format!("{what} is {{\"x\": n, \"y\": n, \"z\": n}}"))?;
    if let Some(k) = obj.keys().find(|k| !matches!(k.as_str(), "x" | "y" | "z")) {
        return Err(format!("{what} has no axis {k}: only x, y and z"));
    }
    let mut out = [0.0; 3];
    for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
        out[i] = obj
            .get(axis)
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && (-PLACE_RANGE..=PLACE_RANGE).contains(n))
            .ok_or_else(|| {
                format!("{what} needs {axis} as a number from -{PLACE_RANGE} to {PLACE_RANGE}")
            })?;
    }
    Ok(out)
}

impl Default for CncConfig {
    fn default() -> Self {
        CncConfig {
            travel: [None; 3],
            reject_out_of_travel: true,
            jog_max_mm: 50.0,
            jog_max_feed: 1000.0,
            spindle_max_rpm: 12000.0,
            feed_max_mm_min: 30000.0,
            rapid_mm_min: 3000.0,
            latch_on_stop: true,
            step_ms: 20.0,
            work_offsets: [None; 5],
            reference_g28: None,
            reference_g30: None,
            tools: BTreeMap::new(),
        }
    }
}

impl CncConfig {
    /// Reads the settings of a machine: a key that is not one of [`SETTINGS_HELP`] or a value out of its range is refused.
    pub fn from_settings(settings: &Value) -> Result<CncConfig, String> {
        let keys: Vec<&str> = SETTINGS_HELP.iter().map(|(k, _)| *k).collect();
        known_keys(settings, &keys, "a CNC machine")?;
        let mut cfg = CncConfig::default();
        for (i, key) in ["travel_x_mm", "travel_y_mm", "travel_z_mm"]
            .into_iter()
            .enumerate()
        {
            cfg.travel[i] = number_in(settings, key, 0.0, 5000.0)?;
        }
        if let Some(n) = number_in(settings, "jog_max_mm", 0.01, 500.0)? {
            cfg.jog_max_mm = n;
        }
        if let Some(n) = number_in(settings, "jog_max_feed", 1.0, 30000.0)? {
            cfg.jog_max_feed = n;
        }
        if let Some(n) = number_in(settings, "spindle_max_rpm", 0.0, 65535.0)? {
            cfg.spindle_max_rpm = n;
        }
        if let Some(n) = number_in(settings, "feed_max_mm_min", 1.0, 30000.0)? {
            cfg.feed_max_mm_min = n;
        }
        if let Some(n) = number_in(settings, "rapid_mm_min", 1.0, 100_000.0)? {
            cfg.rapid_mm_min = n;
        }
        if let Some(n) = number_in(settings, "step_ms", 0.0, 3_600_000.0)? {
            cfg.step_ms = n;
        }
        if let Some(b) = flag_in(settings, "reject_out_of_travel")? {
            cfg.reject_out_of_travel = b;
        }
        if let Some(b) = flag_in(settings, "latch_on_stop")? {
            cfg.latch_on_stop = b;
        }
        if let Some(v) = settings.get("work_offsets") {
            let obj = v
                .as_object()
                .ok_or("work_offsets is {\"G55\": {\"x\": n, \"y\": n, \"z\": n}, ...}")?;
            for (key, place) in obj {
                let i = ["G55", "G56", "G57", "G58", "G59"]
                    .iter()
                    .position(|g| g == key)
                    .ok_or_else(|| format!("work_offsets has no system {key}: only G55 to G59 (G54 is the origin of the machine)"))?;
                cfg.work_offsets[i] = Some(place_of(place, &format!("work_offsets {key}"))?);
            }
        }
        if let Some(v) = settings.get("reference_g28") {
            cfg.reference_g28 = Some(place_of(v, "reference_g28")?);
        }
        if let Some(v) = settings.get("reference_g30") {
            cfg.reference_g30 = Some(place_of(v, "reference_g30")?);
        }
        if let Some(v) = settings.get("tool_table") {
            let obj = v
                .as_object()
                .ok_or("tool_table is {\"1\": {\"radius_mm\": n, \"length_mm\": n}, ...}")?;
            if obj.len() > MAX_TOOLS {
                return Err(format!("tool_table has {MAX_TOOLS} tools at the most"));
            }
            for (key, tool) in obj {
                let n = key
                    .parse::<u32>()
                    .ok()
                    .filter(|n| (1..=999).contains(n) && n.to_string() == *key)
                    .ok_or_else(|| {
                        format!("tool_table has no tool {key}: the tool number is from 1 to 999")
                    })?;
                let t = tool.as_object().ok_or_else(|| {
                    format!("tool_table {key} is {{\"radius_mm\": n, \"length_mm\": n}}")
                })?;
                if let Some(k) = t.keys().find(|k| *k != "radius_mm" && *k != "length_mm") {
                    return Err(format!(
                        "tool_table {key} has no field {k}: only radius_mm and length_mm"
                    ));
                }
                let radius_mm = number_in(tool, "radius_mm", 0.001, 250.0)
                    .map_err(|e| format!("tool_table {key}: {e}"))?;
                let length_mm = number_in(tool, "length_mm", -1000.0, 1000.0)
                    .map_err(|e| format!("tool_table {key}: {e}"))?;
                if radius_mm.is_none() && length_mm.is_none() {
                    return Err(format!(
                        "tool_table {key} has neither a radius_mm nor a length_mm"
                    ));
                }
                cfg.tools.insert(
                    n,
                    ToolEntry {
                        radius_mm,
                        length_mm,
                    },
                );
            }
        }
        match settings.get("connection") {
            None => {}
            Some(c) => match c.get("kind").and_then(Value::as_str) {
                Some("demo") => {}
                Some("grbl" | "node") => {
                    return Err("the connections `grbl` and `node` are not served yet: use {\"kind\": \"demo\"}".into())
                }
                _ => return Err("connection is {\"kind\": \"demo\"}".into()),
            },
        }
        Ok(cfg)
    }

    /// Whether a point is inside the travel (an axis with no travel set is not looked at).
    pub fn inside(&self, p: [f64; 3]) -> bool {
        self.travel.iter().enumerate().all(|(i, t)| match t {
            None => true,
            Some(t) => {
                let low = if i == 2 { -t } else { 0.0 };
                (low - EDGE_EPS..=t + EDGE_EPS).contains(&p[i])
            }
        })
    }

    /// What a file from a phone may carry besides the short list, because this machine has what the server needs to judge it.
    pub fn phone_extras(&self) -> crate::phone_files::Extras {
        let mut g: Vec<i64> = Vec::new();
        for (i, origin) in self.work_offsets.iter().enumerate() {
            if origin.is_some() {
                g.push(550 + 10 * i as i64);
            }
        }
        if self.reference_g28.is_some() {
            g.push(280);
        }
        if self.reference_g30.is_some() {
            g.push(300);
        }
        let d = self.tools.values().any(|t| t.radius_mm.is_some());
        let h = self.tools.values().any(|t| t.length_mm.is_some());
        if d {
            g.extend([410, 420]);
        }
        if h {
            g.push(430);
        }
        crate::phone_files::Extras { g, d, h }
    }

    /// Whether any axis has its travel set.
    pub fn travel_known(&self) -> bool {
        self.travel.iter().any(Option::is_some)
    }
}

/// A refusal of the reading of a job: one of the codes of the catalog of errors and what is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct CncError {
    pub code: &'static str,
    pub detail: String,
}

fn fail<T>(code: &'static str, detail: String) -> Result<T, CncError> {
    Err(CncError { code, detail })
}

impl From<CncError> for PluginError {
    fn from(e: CncError) -> PluginError {
        PluginError::Coded(e.code, e.detail)
    }
}

/// A program that was read: what it asks of the machine, line by line.
#[derive(Debug, Clone, PartialEq)]
pub struct Analysis {
    /// The lines that would be sent.
    pub lines: Vec<String>,
    /// Where the head is after each line, and the turns of the spindle in force.
    pub after: Vec<([f64; 3], f64)>,
    pub rapid_moves: usize,
    pub cut_moves: usize,
    pub arcs: usize,
    pub travel_mm: f64,
    pub estimate_s: f64,
    pub max_feed: f64,
    pub max_rpm: f64,
    pub bounds: Option<([f64; 3], [f64; 3])>,
    /// The lines (counted from 1 in the text of the program) that leave the travel, when the machine lets them in.
    pub out_of_travel: Vec<usize>,
}

pub(crate) fn arc_extremes(
    from: [f64; 3],
    to: [f64; 3],
    center: (f64, f64),
    clockwise: bool,
) -> Vec<(f64, f64)> {
    let tau = std::f64::consts::TAU;
    let r = (from[0] - center.0).hypot(from[1] - center.1);
    let a0 = (from[1] - center.1).atan2(from[0] - center.0);
    let a1 = (to[1] - center.1).atan2(to[0] - center.0);
    let mut sweep = if clockwise { a0 - a1 } else { a1 - a0 }.rem_euclid(tau);
    if sweep < 1e-12 {
        sweep = tau;
    }
    let mut out = Vec::new();
    for k in 0..4 {
        let a = f64::from(k) * std::f64::consts::FRAC_PI_2;
        let from_start = if clockwise { a0 - a } else { a - a0 }.rem_euclid(tau);
        if from_start <= sweep {
            out.push((center.0 + r * a.cos(), center.1 + r * a.sin()));
        }
    }
    out
}

/// The center of an arc given by its radius `r` (the `R` word), as G-code reads it: a positive radius is the shorter arc.
pub(crate) fn center_from_radius(
    from: [f64; 3],
    to: [f64; 3],
    r: f64,
    clockwise: bool,
) -> Result<(f64, f64), String> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let d = dx.hypot(dy);
    if d < 1e-9 {
        return Err("an arc given by its radius cannot start and end at one point".into());
    }
    let h2 = r * r - d * d / 4.0;
    if h2 < -1e-6 {
        return Err("the radius of an arc is shorter than half the distance of its ends".into());
    }
    let h = h2.max(0.0).sqrt() * if r < 0.0 { -1.0 } else { 1.0 };
    let side = if clockwise { 1.0 } else { -1.0 };
    Ok((
        (from[0] + to[0]) / 2.0 + side * h * dy / d,
        (from[1] + to[1]) / 2.0 - side * h * dx / d,
    ))
}

/// Reads the lines of a program against the limits of the machine, from the place the head is at.
pub fn analyze(entries: &[Entry], start: [f64; 3], cfg: &CncConfig) -> Result<Analysis, CncError> {
    let mut a = Analysis {
        lines: Vec::with_capacity(entries.len()),
        after: Vec::with_capacity(entries.len()),
        rapid_moves: 0,
        cut_moves: 0,
        arcs: 0,
        travel_mm: 0.0,
        estimate_s: 0.0,
        max_feed: 0.0,
        max_rpm: 0.0,
        bounds: None,
        out_of_travel: Vec::new(),
    };
    let mut pos = start;
    let (mut absolute, mut scale, mut motion) = (true, 1.0f64, 0i32);
    let (mut feed, mut rpm) = (0.0f64, 0.0f64);
    // arcs are followed in the XY plane only (G17)
    let mut flat = true;
    // the drilling cycle in force (81, 82 or 83) with its retract plane, depth and peck in millimetres, and whether it comes back to the retract plane (G99)
    let mut cycle: Option<i32> = None;
    let (mut cycle_r, mut cycle_z, mut cycle_q): (Option<f64>, Option<f64>, Option<f64>) =
        (None, None, None);
    let mut cycle_to_r = false;
    // the origin of the work system in force (G54 is the origin of the machine) and the length of the tool (G43): both are added to what a program says, and
    // `shifts` keeps what was in force for each line, for the look at the path of a compensated cut
    let mut wcs = [0.0f64; 3];
    let mut tool_length = 0.0f64;
    let mut shifts: Vec<[f64; 3]> = Vec::with_capacity(entries.len());
    let mut compensation = false;
    for e in entries {
        let line_no = e.raw + 1;
        let words = gcode::words(&e.text);
        let mut target: [Option<f64>; 3] = [None; 3];
        let (mut ij, mut radius) = ((None, None), None);
        let (mut cycle_here, mut peck) = (false, None);
        let (mut g28, mut g30, mut g43, mut h) = (false, false, false, None);
        // the unit of a line counts for all its words, wherever the G20 or the G21 stands
        scale = gcode::unit_of(&words).unwrap_or(scale);
        for &(letter, v) in &words {
            match letter {
                'G' => match (v * 10.0).round() as i32 {
                    // a move of the first group ends the cycle
                    0 => {
                        motion = 0;
                        cycle = None;
                    }
                    10 => {
                        motion = 1;
                        cycle = None;
                    }
                    20 => {
                        motion = 2;
                        cycle = None;
                    }
                    30 => {
                        motion = 3;
                        cycle = None;
                    }
                    800 => cycle = None,
                    c @ (810 | 820 | 830) => {
                        cycle = Some(c / 10);
                        cycle_here = true;
                    }
                    980 => cycle_to_r = false,
                    990 => cycle_to_r = true,
                    170 => flat = true,
                    180 | 190 => flat = false,
                    900 => absolute = true,
                    910 => absolute = false,
                    540 => wcs = [0.0; 3],
                    // the origin of a work system other than the first is the one the machine has in its setting `work_offsets`: not set, the system is refused
                    c @ 550..=590 => match cfg.work_offsets[((c - 550) / 10) as usize] {
                        Some(origin) => wcs = origin,
                        None => {
                            return fail(
                                "bad_gcode",
                                format!(
                                    "line {line_no}: G{} is a work system the machine has no origin for (setting work_offsets), so the travel could not be checked",
                                    num(v)
                                ),
                            )
                        }
                    },
                    280 => g28 = true,
                    300 => g30 = true,
                    430 => g43 = true,
                    490 => tool_length = 0.0,
                    410 | 420 => compensation = true,
                    100 | 920..=923 | 431 | 440 => {
                        return fail(
                            "bad_gcode",
                            format!(
                                "line {line_no}: G{} moves or shifts the coordinates where the server cannot follow it",
                                num(v)
                            ),
                        )
                    }
                    _ => {}
                },
                'F' => {
                    feed = v * scale;
                    a.max_feed = a.max_feed.max(feed);
                    if feed > cfg.feed_max_mm_min + EDGE_EPS {
                        return fail(
                            "bad_gcode",
                            format!(
                                "line {line_no}: F{} is over the {} mm/min a program may ask of the machine (setting feed_max_mm_min)",
                                num(v),
                                num(cfg.feed_max_mm_min)
                            ),
                        );
                    }
                }
                'S' => {
                    rpm = v;
                    a.max_rpm = a.max_rpm.max(v);
                    if v > cfg.spindle_max_rpm {
                        return fail(
                            "spindle_limit",
                            format!(
                                "line {line_no}: S{} is over the {} turns the spindle of the machine may be asked",
                                num(v),
                                num(cfg.spindle_max_rpm)
                            ),
                        );
                    }
                }
                'X' => target[0] = Some(v * scale),
                'Y' => target[1] = Some(v * scale),
                'Z' => target[2] = Some(v * scale),
                'I' => ij.0 = Some(v * scale),
                'J' => ij.1 = Some(v * scale),
                'R' => radius = Some(v * scale),
                'Q' => peck = Some(v * scale),
                'H' => h = Some(v),
                _ => {}
            }
        }
        if g43 {
            // the length of the tool is the one of the tool table named by H: no H, a tool that is not there or has no length is refused, never a value of the server
            let length = h
                .filter(|h| h.fract() == 0.0 && *h >= 1.0 && *h <= 999.0)
                .and_then(|h| cfg.tools.get(&(h as u32)))
                .and_then(|t| t.length_mm);
            match (h, length) {
                (None, _) => {
                    return fail(
                        "bad_gcode",
                        format!("line {line_no}: G43 has no H word: the length of the tool is not known"),
                    )
                }
                (Some(h), None) => {
                    return fail(
                        "bad_gcode",
                        format!(
                            "line {line_no}: H{} is not a tool with a length in the tool table of the machine (setting tool_table)",
                            num(h)
                        ),
                    )
                }
                (_, Some(length)) => tool_length = length,
            }
        }
        // what a program says is a place of its work system and of the tool: the machine is where that plus this puts it
        let off = [wcs[0], wcs[1], wcs[2] + tool_length];
        shifts.push(off);
        if g28 || g30 {
            let (code, setting, reference) = if g28 {
                (28, "reference_g28", cfg.reference_g28)
            } else {
                (30, "reference_g30", cfg.reference_g30)
            };
            let Some(reference) = reference else {
                return fail(
                    "bad_gcode",
                    format!("line {line_no}: G{code} goes to a place the machine has not got (setting {setting}), so the travel could not be checked"),
                );
            };
            // the axes named go first to the point the line says, then to the reference place; with none named, all the axes go there
            let mut here = pos;
            let mut dest = pos;
            let named = [
                target[0].is_some(),
                target[1].is_some(),
                target[2].is_some(),
            ];
            if named.iter().any(|n| *n) {
                for i in 0..3 {
                    if let Some(v) = target[i] {
                        dest[i] = if absolute { v + off[i] } else { pos[i] + v };
                    }
                }
                rapid_leg(&mut a, cfg, line_no, here, dest)?;
                here = dest;
            }
            for i in 0..3 {
                if named[i] || !named.iter().any(|n| *n) {
                    dest[i] = reference[i];
                }
            }
            rapid_leg(&mut a, cfg, line_no, here, dest)?;
            cycle = None;
            pos = dest;
            a.lines.push(e.text.clone());
            a.after.push((pos, rpm));
            continue;
        }
        let mut to = pos;
        let mut moved = false;
        for i in 0..3 {
            if let Some(v) = target[i] {
                to[i] = if absolute { v + off[i] } else { pos[i] + v };
                moved = true;
            }
        }
        if let (Some(code), true) = (cycle, cycle_here || moved) {
            // the holes of a cycle: the word R names the retract plane and Z the depth, and both stay for the next hole
            if !absolute || !flat {
                return fail(
                    "bad_gcode",
                    format!("line {line_no}: G{code} is followed only in absolute distances (G90) and in the XY plane (G17)"),
                );
            }
            if radius.is_some() {
                cycle_r = radius;
            }
            if target[2].is_some() {
                cycle_z = target[2];
            }
            if peck.is_some() {
                cycle_q = peck;
            }
            let (Some(r), Some(z)) = (cycle_r, cycle_z) else {
                return fail(
                    "bad_gcode",
                    format!(
                        "line {line_no}: G{code} needs the retract plane (R) and the depth (Z)"
                    ),
                );
            };
            if !(r.is_finite() && z.is_finite() && z < r) {
                return fail(
                    "bad_gcode",
                    format!("line {line_no}: the depth of G{code} is not below its retract plane"),
                );
            }
            if code == 83 && !cycle_q.is_some_and(|q| q.is_finite() && q > 0.0) {
                return fail(
                    "bad_gcode",
                    format!("line {line_no}: G83 needs a peck (Q) above zero"),
                );
            }
            let (r, z) = (r + off[2], z + off[2]);
            let (x, y) = (
                target[0].map_or(pos[0], |v| v + off[0]),
                target[1].map_or(pos[1], |v| v + off[1]),
            );
            let safe = pos[2].max(r);
            let back = if cycle_to_r { r } else { safe };
            // the tool goes up to the retract plane, across, down to it, feeds down to the depth and comes back
            let legs = [
                ([pos[0], pos[1], safe], true),
                ([x, y, safe], true),
                ([x, y, r], true),
                ([x, y, z], false),
                ([x, y, back], true),
            ];
            let mut here = pos;
            for (p, rapid) in legs {
                if !cfg.inside(p) {
                    if cfg.reject_out_of_travel {
                        return fail(
                            "out_of_travel",
                            format!(
                                "line {line_no}: the cycle goes outside the travel of the machine (X {}, Y {}, Z {})",
                                travel_text(cfg.travel[0], false),
                                travel_text(cfg.travel[1], false),
                                travel_text(cfg.travel[2], true)
                            ),
                        );
                    }
                    if a.out_of_travel.last() != Some(&line_no) {
                        a.out_of_travel.push(line_no);
                    }
                }
                a.bounds = Some(match a.bounds {
                    None => (p, p),
                    Some((lo, hi)) => (
                        [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                        [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                    ),
                });
                let d = ((p[0] - here[0]).powi(2)
                    + (p[1] - here[1]).powi(2)
                    + (p[2] - here[2]).powi(2))
                .sqrt();
                a.travel_mm += d;
                let speed = if rapid {
                    cfg.rapid_mm_min
                } else if feed > 0.0 {
                    feed
                } else {
                    1000.0
                };
                a.estimate_s += d / speed * 60.0;
                here = p;
            }
            a.rapid_moves += 1;
            a.cut_moves += 1;
            pos = here;
            a.lines.push(e.text.clone());
            a.after.push((pos, rpm));
            continue;
        }
        // a full circle may name no axis at all (G2 I10): it moves the head, so it is looked at like any other move
        let circle = motion >= 2 && (ij.0.is_some() || ij.1.is_some() || radius.is_some());
        if moved || circle {
            let mut seen: Vec<[f64; 3]> = vec![to];
            if motion >= 2 {
                if !flat {
                    return fail(
                        "bad_gcode",
                        format!("line {line_no}: an arc outside the XY plane (after G18 or G19) is not followed by the server"),
                    );
                }
                a.arcs += 1;
                let clockwise = motion == 2;
                let center = match (ij, radius) {
                    ((None, None), Some(r)) => {
                        center_from_radius(pos, to, r, clockwise).map_err(|why| CncError {
                            code: "bad_gcode",
                            detail: format!("line {line_no}: {why}"),
                        })?
                    }
                    ((i, j), _) => (pos[0] + i.unwrap_or(0.0), pos[1] + j.unwrap_or(0.0)),
                };
                for (x, y) in arc_extremes(pos, to, center, clockwise) {
                    seen.push([x, y, to[2]]);
                }
            }
            if seen.iter().any(|p| !cfg.inside(*p)) {
                if cfg.reject_out_of_travel {
                    return fail(
                        "out_of_travel",
                        format!(
                            "line {line_no}: the move goes outside the travel of the machine (X {}, Y {}, Z {})",
                            travel_text(cfg.travel[0], false),
                            travel_text(cfg.travel[1], false),
                            travel_text(cfg.travel[2], true)
                        ),
                    );
                }
                a.out_of_travel.push(line_no);
            }
            for p in seen {
                a.bounds = Some(match a.bounds {
                    None => (p, p),
                    Some((lo, hi)) => (
                        [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
                        [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
                    ),
                });
            }
            let d =
                ((to[0] - pos[0]).powi(2) + (to[1] - pos[1]).powi(2) + (to[2] - pos[2]).powi(2))
                    .sqrt();
            a.travel_mm += d;
            let speed = if motion == 0 {
                a.rapid_moves += 1;
                cfg.rapid_mm_min
            } else {
                a.cut_moves += 1;
                if feed > 0.0 {
                    feed
                } else {
                    1000.0
                }
            };
            a.estimate_s += d / speed * 60.0;
            pos = to;
        }
        a.lines.push(e.text.clone());
        a.after.push((pos, rpm));
    }
    if compensation {
        check_compensation(entries, start, cfg, &shifts, &mut a)?;
    }
    Ok(a)
}

/// A job that goes on from a line cannot do it where a cutter compensation or a tool length is in force at that line: the lines that give the state back
/// (units, distance, plane, work system, feed, spindle) do not give those two back, and the path would be read without them.
fn resume_is_safe(text: &str, skip: usize) -> Result<(), CncError> {
    if skip == 0 {
        return Ok(());
    }
    let (mut comp, mut length) = (false, false);
    for line in text.lines().take(skip) {
        for (l, v) in gcode::words(&gcode::strip(line)) {
            if l != 'G' {
                continue;
            }
            match (v * 10.0).round() as i32 {
                410 | 420 => comp = true,
                400 => comp = false,
                430 => length = true,
                490 => length = false,
                _ => {}
            }
        }
    }
    if comp || length {
        return fail(
            "bad_gcode",
            format!("the job cannot go on from line {skip}: a cutter compensation or a tool length is in force there and the server cannot give it back"),
        );
    }
    Ok(())
}

/// A rapid move of the reading of a job, looked at against the travel like any other (the legs of G28 and G30).
fn rapid_leg(
    a: &mut Analysis,
    cfg: &CncConfig,
    line_no: usize,
    from: [f64; 3],
    p: [f64; 3],
) -> Result<(), CncError> {
    if !cfg.inside(p) {
        if cfg.reject_out_of_travel {
            return fail(
                "out_of_travel",
                format!(
                    "line {line_no}: the move goes outside the travel of the machine (X {}, Y {}, Z {})",
                    travel_text(cfg.travel[0], false),
                    travel_text(cfg.travel[1], false),
                    travel_text(cfg.travel[2], true)
                ),
            );
        }
        if a.out_of_travel.last() != Some(&line_no) {
            a.out_of_travel.push(line_no);
        }
    }
    a.bounds = Some(match a.bounds {
        None => (p, p),
        Some((lo, hi)) => (
            [lo[0].min(p[0]), lo[1].min(p[1]), lo[2].min(p[2])],
            [hi[0].max(p[0]), hi[1].max(p[1]), hi[2].max(p[2])],
        ),
    });
    let d = ((p[0] - from[0]).powi(2) + (p[1] - from[1]).powi(2) + (p[2] - from[2]).powi(2)).sqrt();
    a.travel_mm += d;
    a.estimate_s += d / cfg.rapid_mm_min * 60.0;
    a.rapid_moves += 1;
    Ok(())
}

/// The codes that put the tool where the walk of the compensation cannot follow: a move to a stored place and a canned cycle.
fn untracked_by_compensation(words: &[(char, f64)]) -> bool {
    words
        .iter()
        .any(|&(l, v)| l == 'G' && matches!((v * 10.0).round() as i32, 280 | 300 | 730 | 810..=890))
}

/// Follows `G41` and `G42` with the radius of the tool table of the machine (`D`): the path of the centre of the tool is walked by the reader of the suite, and each
/// move of it, with the arcs along their whole way, is looked at against the travel. A tool that is not in the table, a `G41` without `D` and a lead-in or
/// lead-out that does not hold refuse the job: a radius is never made up. The box and the estimate of the job stay those of the path the program writes.
fn check_compensation(
    entries: &[Entry],
    start: [f64; 3],
    cfg: &CncConfig,
    shifts: &[[f64; 3]],
    a: &mut Analysis,
) -> Result<(), CncError> {
    use eh3d_parser_gcode as suite;
    let all: Vec<Vec<(char, f64)>> = entries.iter().map(|e| gcode::words(&e.text)).collect();
    let has = |ws: &[(char, f64)], f: &dyn Fn(i32) -> bool| {
        ws.iter()
            .any(|&(l, v)| l == 'G' && f((v * 10.0).round() as i32))
    };
    // the last line that has to do with the compensation: the walk of it goes up to there, and what comes after is looked at as any other move
    let last = all
        .iter()
        .rposition(|ws| has(ws, &|c| matches!(c, 400 | 410 | 420)))
        .unwrap_or(0);
    let mut cut = entries.len();
    for (i, ws) in all.iter().enumerate() {
        let line_no = entries[i].raw + 1;
        if has(ws, &|c| c == 910) {
            return fail(
                "bad_gcode",
                format!("line {line_no}: incremental distances (G91) are not followed in a program with cutter compensation"),
            );
        }
        if untracked_by_compensation(ws) {
            if i < last {
                return fail(
                    "bad_gcode",
                    format!("line {line_no}: a move to a stored place or a canned cycle before the cutter compensation ends is not followed"),
                );
            }
            cut = cut.min(i);
        }
    }
    // the program as the reader of the suite takes it: the tool where the machine is, the length of the tool left out (it moves Z only, which the shifts give back)
    let mut text = format!("G21 G90 G0 X{} Y{} Z{}\n", start[0], start[1], start[2]);
    for ws in all.iter().take(cut) {
        let line: Vec<String> = ws
            .iter()
            .filter(|&&(l, v)| {
                !(l == 'H' || (l == 'G' && matches!((v * 10.0).round() as i32, 430 | 490)))
            })
            .map(|&(l, v)| format!("{l}{v}"))
            .collect();
        text.push_str(&line.join(" "));
        text.push('\n');
    }
    let mut tools = suite::ToolTable::new();
    for (n, t) in &cfg.tools {
        if let Some(r) = t.radius_mm {
            tools.set_radius(*n, r);
        }
    }
    let program = suite::parse(&text, suite::Dialect::Grbl);
    let at = |line: usize| {
        let i = line.saturating_sub(2).min(entries.len().saturating_sub(1));
        (
            entries.get(i).map_or(0, |e| e.raw + 1),
            shifts.get(i).copied().unwrap_or([0.0; 3]),
        )
    };
    let trace =
        match suite::interpret_compensated(&program, &suite::InterpretOptions::default(), &tools) {
            Ok(t) => t,
            Err(diags) => {
                let d = diags
                    .iter()
                    .find(|d| d.severity >= suite::Severity::Error)
                    .or(diags.first());
                return fail(
                    "bad_gcode",
                    match d {
                        Some(d) => format!("line {}: {}: {}", at(d.line).0, d.code, d.message),
                        None => "the cutter compensation cannot be followed".into(),
                    },
                );
            }
        };
    for seg in &trace.segments {
        // the first line of the text is where the machine is, not a line of the program
        if seg.line <= 1 {
            continue;
        }
        let (line_no, shift) = at(seg.line);
        let from = [seg.from.x, seg.from.y, seg.from.z];
        let to = [seg.to.x, seg.to.y, seg.to.z];
        let mut seen = vec![to];
        match seg.motion {
            suite::Motion::ArcCw { center } | suite::Motion::ArcCcw { center } => {
                let cw = matches!(seg.motion, suite::Motion::ArcCw { .. });
                for (x, y) in arc_extremes(from, to, center, cw) {
                    seen.push([x, y, to[2]]);
                }
            }
            _ => {}
        }
        if seen
            .iter()
            .any(|p| !cfg.inside([p[0] + shift[0], p[1] + shift[1], p[2] + shift[2]]))
        {
            if cfg.reject_out_of_travel {
                return fail(
                    "out_of_travel",
                    format!(
                        "line {line_no}: the path of the centre of the tool, with its radius, goes outside the travel of the machine (X {}, Y {}, Z {})",
                        travel_text(cfg.travel[0], false),
                        travel_text(cfg.travel[1], false),
                        travel_text(cfg.travel[2], true)
                    ),
                );
            }
            if a.out_of_travel.last() != Some(&line_no) {
                a.out_of_travel.push(line_no);
            }
        }
    }
    Ok(())
}

fn travel_text(t: Option<f64>, z: bool) -> String {
    match t {
        None => "not checked".into(),
        Some(t) if z => format!("{} to {}", num(-t), num(t)),
        Some(t) => format!("0 to {}", num(t)),
    }
}

/// What a client draws and reads of a job that was prepared.
fn view_of(kind: &str, a: &Analysis, cfg: &CncConfig, skipped: usize) -> Value {
    let stride = a.after.len().div_ceil(2000).max(1);
    let path: Vec<Value> = a
        .after
        .iter()
        .step_by(stride)
        .map(|(p, _)| json!([round2(p[0]), round2(p[1]), round2(p[2])]))
        .collect();
    let bounds = a.bounds.map(|(lo, hi)| {
        json!({
            "min": { "x": lo[0], "y": lo[1], "z": lo[2] },
            "max": { "x": hi[0], "y": hi[1], "z": hi[2] },
        })
    });
    json!({
        "kind": kind,
        "lines": a.lines.len(),
        "skipped_lines": skipped,
        "rapid_moves": a.rapid_moves,
        "cut_moves": a.cut_moves,
        "arcs": a.arcs,
        "travel_mm": round2(a.travel_mm),
        "estimate_s": round2(a.estimate_s),
        "max_feed_mm_min": a.max_feed,
        "max_rpm": a.max_rpm,
        "bounds": bounds,
        "travel_check": if cfg.travel_known() { "on" } else { "off" },
        "out_of_travel_lines": a.out_of_travel,
        "path": path,
    })
}

// ---- the machines and their jobs -----------------------------------------------------------------------------------------------------

/// What a CNC machine is at the moment.
#[derive(Debug, Clone, Default)]
struct MachineNow {
    pos: [f64; 3],
    rpm: f64,
    latched: bool,
}

struct JobPath {
    after: Vec<([f64; 3], f64)>,
}

/// The CNC machines of the server: their jobs and what each one is now.
#[derive(Default)]
pub struct CncEngine {
    book: SimBook,
    paths: Mutex<HashMap<String, JobPath>>,
    now: Mutex<HashMap<String, MachineNow>>,
    /// The latched machines on the disk.
    latches: Latches,
}

fn latched_error() -> PluginError {
    PluginError::Coded(
        "machine_alarm",
        "an emergency stop latched the machine: an administrator has to release it".into(),
    )
}

impl CncEngine {
    /// Takes up the latches kept by the server that ran before, and keeps them from now on.
    pub fn restore_latches(&self, data_dir: &std::path::Path) -> std::io::Result<()> {
        for machine in self.latches.open(data_dir, "cnc")?.into_keys() {
            self.now.locked().entry(machine).or_default().latched = true;
        }
        Ok(())
    }

    fn keep_latches(&self) {
        self.latches.keep(|| {
            self.now
                .locked()
                .iter()
                .filter(|(_, m)| m.latched)
                .map(|(id, _)| (id.clone(), "emergency stop".to_string()))
                .collect()
        });
    }

    pub fn busy(&self, machine: &str) -> bool {
        self.book.busy(machine)
    }

    /// [`Self::latched`] without waiting: `None` when another thread holds the lock.
    pub fn try_latched(&self, machine: &str) -> Option<bool> {
        let held = match self.now.try_lock() {
            Ok(held) => held,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return None,
        };
        Some(held.get(machine).is_some_and(|m| m.latched))
    }

    pub fn latched(&self, machine: &str) -> bool {
        self.now.locked().get(machine).is_some_and(|m| m.latched)
    }

    fn here(&self, machine: &str) -> [f64; 3] {
        self.now.locked().get(machine).map_or([0.0; 3], |m| m.pos)
    }

    /// Brings the position of the head up to the lines the running job has done.
    fn follow(&self, machine: &str) {
        let Some(id) = self.book.active_on(machine) else {
            return;
        };
        let _ = self.status(&id);
    }

    /// What a client sees of the machine besides its state.
    pub fn detail(&self, machine: &str, cfg: &CncConfig) -> Value {
        self.follow(machine);
        let now = self.now.locked().get(machine).cloned().unwrap_or_default();
        json!({
            "latched": now.latched,
            "position_mm": { "x": now.pos[0], "y": now.pos[1], "z": now.pos[2] },
            "spindle_rpm": now.rpm,
            "travel_mm": {
                "x": cfg.travel[0], "y": cfg.travel[1], "z": cfg.travel[2],
                "check": if cfg.travel_known() { "on" } else { "off" },
            },
            "reject_out_of_travel": cfg.reject_out_of_travel,
            "spindle_max_rpm": cfg.spindle_max_rpm,
            "latch_on_stop": cfg.latch_on_stop,
        })
    }

    pub fn prepare(
        &self,
        machine: &str,
        cfg: &CncConfig,
        request: &Value,
    ) -> PluginResult<Prepared> {
        if self.latched(machine) {
            return Err(latched_error());
        }
        let kind = request.get("kind").and_then(Value::as_str).unwrap_or("");
        let text = match kind {
            "gcode" => request
                .get("text")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| {
                    PluginError::Bad("a gcode request has the program in `text`".into())
                })?,
            "file" => request
                .get("artifact_text")
                .and_then(Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| {
                    PluginError::Bad(
                        "a file request names a G-code artifact of the store in `artifact`".into(),
                    )
                })?,
            _ => {
                return Err(PluginError::Bad(
                    "the request has to be {\"kind\": \"gcode\" | \"file\", ...}".into(),
                ))
            }
        };
        let skip = match request.get("skip") {
            None => 0,
            Some(v) => v
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or_else(|| PluginError::Bad("skip is a whole number of lines".into()))?,
        };
        let restore = match request.get("restore_outputs") {
            None => false,
            Some(Value::Bool(b)) => *b,
            Some(_) => return Err(PluginError::Bad("restore_outputs is true or false".into())),
        };
        let program = gcode::parse_following(
            &text,
            skip,
            restore,
            gcode::Follow {
                cycles: true,
                compensation: true,
            },
        )
        .map_err(|e| CncError {
            code: e.code,
            detail: e.detail,
        })?;
        resume_is_safe(&text, skip)?;
        if program.entries.len() > MAX_LINES {
            return Err(PluginError::Coded(
                "too_big",
                format!("a job may have {MAX_LINES} lines at the most"),
            ));
        }
        let analysis = analyze(&program.entries, self.here(machine), cfg)?;
        let view = view_of(kind, &analysis, cfg, skip);
        let cumulative = evenly(analysis.lines.len(), cfg.step_ms / 1000.0);
        let native_id = self.book.add(machine, "gcode", cumulative, 1.0);
        self.paths.locked().insert(
            native_id.clone(),
            JobPath {
                after: analysis.after,
            },
        );
        Ok(Prepared { native_id, view })
    }

    pub fn start(&self, machine: &str, native_id: &str) -> PluginResult<()> {
        // the latch is looked at and the job is started under one hold of the state of the machines: a stop that latches the machine cannot come between
        // the look and the start and leave a job running on a latched machine
        let now = self.now.locked();
        if now.get(machine).is_some_and(|m| m.latched) {
            return Err(latched_error());
        }
        let started = self.book.start(machine, native_id);
        drop(now);
        started
    }

    pub fn pause(&self, native_id: &str) -> PluginResult<()> {
        self.book.pause(native_id)?;
        let _ = self.status(native_id);
        Ok(())
    }

    pub fn resume(&self, native_id: &str) -> PluginResult<()> {
        self.book.resume(native_id)
    }

    /// The stop of a job: the feed hold and the reset. The machine is not latched by it.
    pub fn stop(&self, native_id: &str) -> PluginResult<()> {
        let machine = self.book.peek(native_id).map(|p| p.machine);
        let done = self
            .book
            .stop(native_id, "stopped: feed hold and reset sent")?;
        if let Some(machine) = machine {
            self.land(&machine, native_id, done, false);
        }
        Ok(())
    }

    /// The head is where the last line that was done left it, and the spindle is off when the job is not running.
    fn land(&self, machine: &str, id: &str, done: usize, running: bool) {
        let paths = self.paths.locked();
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        if let Some(path) = paths.get(id) {
            if let Some((pos, rpm)) = done.checked_sub(1).and_then(|i| path.after.get(i)) {
                rt.pos = *pos;
                rt.rpm = if running { *rpm } else { 0.0 };
                return;
            }
        }
        if !running {
            rt.rpm = 0.0;
        }
    }

    pub fn status(&self, native_id: &str) -> PluginResult<PluginStatus> {
        let status = self.book.status(native_id)?;
        if let Some(p) = self.book.peek(native_id) {
            let running = status.state == WorkState::Running;
            if running || status.state == WorkState::Done || status.state == WorkState::Paused {
                self.land(&p.machine, native_id, p.done, running);
            }
        }
        Ok(status)
    }

    pub fn discard(&self, native_id: &str) {
        self.book.discard(native_id);
        self.paths.locked().remove(native_id);
    }

    // ---- the operations that are not a job ----

    /// Where the machine is: the machine and the work position, the state word and the values of the overrides.
    pub fn position(&self, machine: &str) -> Value {
        self.follow(machine);
        let now = self.now.locked().get(machine).cloned().unwrap_or_default();
        let state = if now.latched {
            "Alarm"
        } else if self.book.held(machine) {
            "Hold"
        } else if self.book.busy(machine) {
            "Run"
        } else {
            "Idle"
        };
        json!({
            "machine_mm": { "x": now.pos[0], "y": now.pos[1], "z": now.pos[2] },
            "work_mm": { "x": now.pos[0], "y": now.pos[1], "z": now.pos[2] },
            "state": state,
            "spindle_rpm": now.rpm,
            "overrides": { "feed_pct": 100, "rapid_pct": 100, "spindle_pct": 100 },
            "latched": now.latched,
        })
    }

    /// One jog: an axis, a signed distance and a feed, inside the limits of the machine; refused while a job runs or the machine is latched.
    pub fn jog(&self, machine: &str, cfg: &CncConfig, body: &Value) -> PluginResult<Value> {
        let axis = body
            .get("axis")
            .and_then(Value::as_str)
            .and_then(|s| s.chars().next().filter(|_| s.chars().count() == 1))
            .map(|c| c.to_ascii_lowercase())
            .filter(|c| AXES.contains(c))
            .ok_or_else(|| PluginError::Coded("bad_axis", "axis is one of x, y or z".into()))?;
        let distance = body
            .get("distance_mm")
            .and_then(Value::as_f64)
            .filter(|d| d.is_finite() && *d != 0.0 && d.abs() <= cfg.jog_max_mm)
            .ok_or_else(|| {
                PluginError::Bad(format!(
                    "distance_mm is a number that is not 0 and is at most {} (jog_max_mm)",
                    num(cfg.jog_max_mm)
                ))
            })?;
        let feed = match body.get("feed") {
            None => cfg.jog_max_feed.min(1000.0),
            Some(v) => v
                .as_f64()
                .filter(|f| f.is_finite() && *f > 0.0 && *f <= cfg.jog_max_feed)
                .ok_or_else(|| {
                    PluginError::Coded(
                        "bad_feed",
                        format!(
                            "feed is a number above 0 and at most {} mm/min (jog_max_feed)",
                            num(cfg.jog_max_feed)
                        ),
                    )
                })?,
        };
        if self.latched(machine) {
            return Err(latched_error());
        }
        if self.book.busy(machine) {
            return Err(PluginError::Coded(
                "jog_while_running",
                "a job is running or held on the machine: stop it first".into(),
            ));
        }
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        // the stop may have latched the machine since the first look: the head moves only if it is not latched at this very moment
        if rt.latched {
            return Err(latched_error());
        }
        let i = AXES.iter().position(|c| *c == axis).unwrap_or(0);
        let mut to = rt.pos;
        to[i] += distance;
        if !cfg.inside(to) {
            return Err(PluginError::Coded(
                "out_of_travel",
                format!("the jog would leave the travel of the axis {axis}"),
            ));
        }
        rt.pos = to;
        Ok(json!({
            "axis": axis.to_string(), "distance_mm": distance, "feed": feed,
            "position_mm": { "x": to[0], "y": to[1], "z": to[2] },
        }))
    }

    /// The emergency stop: the job that runs ends at once and the machine is latched (unless the machine is set not to latch).
    pub fn emergency_stop(&self, machine: &str, cfg: &CncConfig) -> Value {
        let mut stopped = false;
        if let Some(id) = self.book.active_on(machine) {
            if let Ok(done) = self.book.stop(
                &id,
                "emergency stop: the machine is latched until an administrator releases it",
            ) {
                self.land(machine, &id, done, false);
                stopped = true;
            }
        }
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        rt.rpm = 0.0;
        if cfg.latch_on_stop {
            rt.latched = true;
        }
        let latched = rt.latched;
        drop(now);
        self.keep_latches();
        json!({ "stopped": stopped, "latched": latched })
    }

    /// An administrator looked at the machine: the latch is released.
    pub fn release(&self, machine: &str) -> Value {
        let mut now = self.now.locked();
        let rt = now.entry(machine.to_string()).or_default();
        let was = rt.latched;
        rt.latched = false;
        drop(now);
        self.keep_latches();
        json!({ "released": was, "latched": false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(text: &str) -> Vec<Entry> {
        gcode::parse(text, 0, false).unwrap().entries
    }

    fn cfg_with(travel: f64) -> CncConfig {
        CncConfig {
            travel: [Some(travel), Some(travel), Some(20.0)],
            step_ms: 0.0,
            ..CncConfig::default()
        }
    }

    fn request(text: &str) -> Value {
        json!({"kind": "gcode", "text": text})
    }

    #[test]
    fn a_feed_over_the_ceiling_and_a_full_circle_out_of_the_travel_are_refused() {
        let run = |text: &str, cfg: &CncConfig| {
            let program = crate::gcode::parse(text, 0, false).unwrap();
            analyze(&program.entries, [0.0; 3], cfg)
        };
        let cfg = CncConfig::from_settings(
            &json!({"feed_max_mm_min": 500, "travel_x_mm": 100, "travel_y_mm": 100}),
        )
        .unwrap();
        assert!(run("G21\nG1 X10 F500\nM2\n", &cfg).is_ok());
        let e = run("G21\nG1 X10 F501\nM2\n", &cfg).unwrap_err();
        assert!(
            e.code == "bad_gcode" && e.detail.contains("feed_max_mm_min"),
            "{e:?}"
        );
        // inches are converted before they are judged
        assert!(run("G20\nG1 X1 F30\nM2\n", &cfg).is_err());
        // a full circle with I alone starting at X5 Y50: centred at X45 it stays inside, centred at X-35 it leaves the bed
        assert!(run("G21\nG0 X5 Y50\nG2 I40 F100\nM2\n", &cfg).is_ok());
        let e = run("G21\nG0 X5 Y50\nG2 I-40 F100\nM2\n", &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel", "{e:?}");
    }

    #[test]
    fn the_settings_have_ranges_and_the_defaults_are_the_conservative_ones() {
        let d = CncConfig::from_settings(&json!({})).unwrap();
        assert_eq!(d, CncConfig::default());
        assert!(d.reject_out_of_travel && d.latch_on_stop);
        assert!(!d.travel_known());
        let c = CncConfig::from_settings(&json!({
            "travel_x_mm": 300, "travel_y_mm": 200, "travel_z_mm": 40, "jog_max_mm": 10,
            "connection": {"kind": "demo"}, "step_ms": 5
        }))
        .unwrap();
        assert_eq!(c.travel, [Some(300.0), Some(200.0), Some(40.0)]);
        assert!(c.travel_known());
        for bad in [
            json!({"travel_x_mm": 6000}),
            json!({"jog_max_mm": 0}),
            json!({"jog_max_feed": 40000}),
            json!({"spindle_max_rpm": -1}),
            json!({"latch_on_stop": "yes"}),
            json!({"reject_out_of_travel": 1}),
            json!({"nonsense": 1}),
            json!({"connection": {"kind": "grbl"}}),
            json!({"connection": {"kind": "node"}}),
            json!({"connection": "demo"}),
        ] {
            assert!(CncConfig::from_settings(&bad).is_err(), "{bad}");
        }
        assert_eq!(SETTINGS_HELP.len(), 16);
    }

    #[test]
    fn a_program_is_read_for_its_moves_and_its_box() {
        let text = "G21 G90\nG0 X10 Y10 Z5\nG1 Z-1 F300 S9000\nG1 X30 Y10\nG2 X40 Y20 I0 J10\n";
        let a = analyze(&entries(text), [0.0; 3], &cfg_with(100.0)).unwrap();
        assert_eq!((a.rapid_moves, a.cut_moves, a.arcs), (1, 3, 1));
        assert_eq!(a.max_feed, 300.0);
        assert_eq!(a.max_rpm, 9000.0);
        let (lo, hi) = a.bounds.unwrap();
        assert_eq!((lo[2], hi[2]), (-1.0, 5.0));
        assert!(hi[0] >= 40.0 && hi[1] >= 20.0);
        assert!(a.travel_mm > 40.0 && a.estimate_s > 0.0);
        assert_eq!(a.lines.len(), a.after.len());
        assert_eq!(a.after[1].0, [10.0, 10.0, 5.0]);
        assert!(a.out_of_travel.is_empty());
    }

    #[test]
    fn relative_moves_and_inches_are_worked_out() {
        let a = analyze(
            &entries("G20\nG91\nG1 X1 F10\nG1 X1\n"),
            [0.0; 3],
            &cfg_with(100.0),
        )
        .unwrap();
        assert_eq!(a.after[2].0[0], 25.4);
        assert_eq!(a.after[3].0[0], 50.8);
        assert!((a.max_feed - 254.0).abs() < 1e-9);
        let from = analyze(
            &entries("G91\nG1 X5 F100\n"),
            [10.0, 0.0, 0.0],
            &cfg_with(100.0),
        )
        .unwrap();
        assert_eq!(from.after[1].0[0], 15.0);
    }

    #[test]
    fn a_move_outside_the_travel_is_refused_or_listed() {
        let cfg = cfg_with(100.0);
        for text in ["G1 X101 F100", "G1 Y-1 F100", "G1 Z21 F100", "G1 Z-21 F100"] {
            let e = analyze(&entries(text), [0.0; 3], &cfg).unwrap_err();
            assert_eq!(e.code, "out_of_travel", "{text}");
            assert!(e.detail.contains("line 1"));
        }
        assert!(analyze(&entries("G1 X100 Y100 Z-20 F100"), [0.0; 3], &cfg).is_ok());
        let lax = CncConfig {
            reject_out_of_travel: false,
            ..cfg_with(100.0)
        };
        let a = analyze(&entries("G1 X1 F100\nG1 X200\n"), [0.0; 3], &lax).unwrap();
        assert_eq!(a.out_of_travel, vec![2]);
        let none = CncConfig::default();
        assert!(analyze(&entries("G1 X9999 F100"), [0.0; 3], &none).is_ok());
    }

    #[test]
    fn an_arc_that_bulges_out_of_the_travel_is_refused_though_its_ends_are_inside() {
        let cfg = CncConfig {
            travel: [Some(100.0), Some(60.0), Some(20.0)],
            step_ms: 0.0,
            ..CncConfig::default()
        };
        // from (30,50) to (70,50) around (50,50): clockwise it goes over the top to y 70, counter-clockwise under to y 30
        let over = analyze(
            &entries(
                "G0 X30 Y50
G2 X70 Y50 I20 J0",
            ),
            [0.0; 3],
            &cfg,
        );
        assert_eq!(over.unwrap_err().code, "out_of_travel");
        let under = analyze(
            &entries(
                "G0 X30 Y50
G3 X70 Y50 I20 J0",
            ),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        let (lo, hi) = under.bounds.unwrap();
        assert!((lo[1] - 30.0).abs() < 1e-9 && (hi[1] - 50.0).abs() < 1e-9);
        let full = analyze(
            &entries(
                "G0 X30 Y50
G2 X30 Y50 I20 J0",
            ),
            [0.0; 3],
            &cfg,
        );
        assert_eq!(
            full.unwrap_err().code,
            "out_of_travel",
            "a circle comes back to its start and passes every side"
        );
    }

    #[test]
    fn an_arc_given_by_its_radius_finds_its_center() {
        let c = center_from_radius([1.0, 0.0, 0.0], [0.0, 1.0, 0.0], 1.0, false).unwrap();
        assert!(c.0.abs() < 1e-9 && c.1.abs() < 1e-9);
        let cw = center_from_radius([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], 1.0, true).unwrap();
        assert!(cw.0.abs() < 1e-9 && cw.1.abs() < 1e-9);
        assert!(center_from_radius([0.0; 3], [10.0, 0.0, 0.0], 1.0, true).is_err());
        assert!(center_from_radius([0.0; 3], [0.0; 3], 1.0, true).is_err());
        let a = analyze(
            &entries("G0 X1 Y0\nG3 X0 Y1 R1"),
            [0.0; 3],
            &cfg_with(100.0),
        )
        .unwrap();
        assert_eq!(a.arcs, 1);
        assert!((a.bounds.unwrap().1[0] - 1.0).abs() < 1e-9);
    }

    #[test]
    fn the_spindle_and_the_words_that_shift_the_coordinates_are_refused() {
        let cfg = cfg_with(100.0);
        let e = analyze(&entries("M3 S20000"), [0.0; 3], &cfg).unwrap_err();
        assert_eq!(e.code, "spindle_limit");
        // G28, G30 and the work systems G55 to G59 are refused while the machine has not got the place or the origin they need (its settings)
        for text in [
            "G28",
            "G30",
            "G92 X0",
            "G10 L2 P1 X0",
            "G55 G0 X1",
            "G59 G0 X1",
        ] {
            let e = analyze(&entries(text), [0.0; 3], &cfg).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text}");
        }
        assert!(analyze(&entries("M3 S12000"), [0.0; 3], &cfg).is_ok());
    }

    fn cycles(text: &str) -> Vec<Entry> {
        gcode::parse_following_cycles(text, 0, false)
            .unwrap()
            .entries
    }

    #[test]
    fn the_holes_of_a_drilling_cycle_are_followed_and_kept_in_the_travel() {
        let cfg = cfg_with(100.0);
        let a = analyze(
            &cycles("G0 Z5\nG81 X10 Y10 Z-3 R2 F100\nX20 Y20\nG80\nG0 X0 Y0\n"),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        // the two holes go down to the depth and the bounds say so
        assert_eq!(a.bounds.unwrap().0[2], -3.0);
        assert_eq!(a.after[1].0, [10.0, 10.0, 5.0]);
        assert_eq!(a.after[2].0, [20.0, 20.0, 5.0]);
        assert_eq!(a.after[4].0, [0.0, 0.0, 5.0]);
        assert_eq!((a.cut_moves, a.rapid_moves), (2, 4));
        // with G99 the tool stays at the retract plane
        let a = analyze(
            &cycles("G0 Z5\nG99\nG81 X10 Y10 Z-3 R2 F100\n"),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        assert_eq!(a.after[2].0, [10.0, 10.0, 2.0]);
        // a peck cycle and a dwell cycle are read the same way
        for text in ["G83 X5 Y5 Z-3 R2 Q1 F100", "G82 X5 Y5 Z-3 R2 P1 F100"] {
            assert!(analyze(&cycles(text), [0.0; 3], &cfg).is_ok(), "{text}");
        }
    }

    #[test]
    fn a_cycle_that_leaves_the_travel_or_cannot_be_followed_is_refused() {
        let cfg = cfg_with(100.0);
        for (text, code) in [
            // the retract plane above the travel, though the depth is inside
            ("G81 X10 Y10 Z-3 R50 F100", "out_of_travel"),
            // the depth under the travel
            ("G81 X10 Y10 Z-30 R2 F100", "out_of_travel"),
            // the hole outside the bed
            ("G81 X200 Y10 Z-3 R2 F100", "out_of_travel"),
            // no depth or no retract plane
            ("G81 X10 Y10 R2 F100", "bad_gcode"),
            ("G81 X10 Y10 Z-3 F100", "bad_gcode"),
            // a depth that is not below the retract plane
            ("G81 X10 Y10 Z2 R2 F100", "bad_gcode"),
            // no peck
            ("G83 X10 Y10 Z-3 R2 F100", "bad_gcode"),
            // relative distances and the other planes
            ("G91\nG81 X10 Y10 Z-3 R2 F100", "bad_gcode"),
            ("G18\nG81 X10 Y10 Z-3 R2 F100", "bad_gcode"),
        ] {
            let e = analyze(&cycles(text), [0.0; 3], &cfg).unwrap_err();
            assert_eq!(e.code, code, "{text}");
        }
        // the cycles that the server does not follow are refused when the program is read
        for text in [
            "G73 X1 Z-3 R2 Q1\n",
            "G84 X1 Z-3 R2\n",
            "G89 X1 Z-3 R2 P1\n",
        ] {
            assert!(
                gcode::parse_following_cycles(text, 0, false).is_err(),
                "{text}"
            );
        }
        // and every reader but the one of a CNC job refuses all of them
        assert!(gcode::parse("G81 X1 Y1 Z-3 R2\n", 0, false).is_err());
    }

    #[test]
    fn a_cycle_ends_with_a_move_of_the_first_group() {
        let cfg = cfg_with(100.0);
        // after G0 the words of the axes are a move and not a hole: the depth of the cycle is not drilled again
        let a = analyze(
            &cycles("G81 X10 Y10 Z-3 R2 F100\nG0 X20 Y20\n"),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        assert_eq!(a.cut_moves, 1);
        assert_eq!(a.after[1].0, [20.0, 20.0, 2.0]);
    }

    #[test]
    fn the_cycles_agree_with_the_reader_of_the_suite() {
        // the same program walked by the reader of the library gives the same box: the server and the library hold one idea of a hole
        let cfg = cfg_with(100.0);
        let text = "G0 Z5\nG98\nG83 X10 Y10 Z-3 R2 Q1 F100\nX20 Y15\nG80\nG0 X0 Y0 Z5\n";
        let a = analyze(&cycles(text), [0.0; 3], &cfg).unwrap();
        let program = eh3d_parser_gcode::parse(text, eh3d_parser_gcode::Dialect::Grbl);
        let trace = eh3d_parser_gcode::interpret_with_cycles(
            &program,
            &eh3d_parser_gcode::InterpretOptions::default(),
            &eh3d_parser_gcode::CycleOptions::default(),
        );
        let (lo, hi) = a.bounds.unwrap();
        assert!((lo[2] - trace.min.z).abs() < 1e-9 && (hi[2] - trace.max.z).abs() < 1e-9);
        assert!((hi[0] - trace.max.x).abs() < 1e-9 && (hi[1] - trace.max.y).abs() < 1e-9);
    }

    #[test]
    fn a_job_runs_on_the_simulator_and_the_head_follows_the_lines() {
        let engine = CncEngine::default();
        let cfg = cfg_with(100.0);
        let p = engine
            .prepare("m1", &cfg, &request("G0 X10\nG0 X20\nG0 X30\n"))
            .unwrap();
        assert_eq!(p.view["lines"], 3);
        assert_eq!(p.view["travel_check"], "on");
        assert_eq!(
            engine.status(&p.native_id).unwrap().state,
            WorkState::Queued
        );
        engine.start("m1", &p.native_id).unwrap();
        let st = engine.status(&p.native_id).unwrap();
        assert_eq!((st.state, st.done, st.total), (WorkState::Done, 3, 3));
        assert_eq!(engine.position("m1")["machine_mm"]["x"], 30.0);
        assert!(!engine.busy("m1"));
        engine.discard(&p.native_id);
        assert!(engine.status(&p.native_id).is_err());
    }

    #[test]
    fn a_stop_ends_the_job_and_does_not_latch_but_an_emergency_stop_does() {
        let engine = CncEngine::default();
        let cfg = CncConfig {
            step_ms: 3_600_000.0,
            ..cfg_with(100.0)
        };
        let p = engine
            .prepare("m1", &cfg, &request("G0 X10\nG0 X20\n"))
            .unwrap();
        engine.start("m1", &p.native_id).unwrap();
        assert!(engine.busy("m1"));
        assert_eq!(engine.position("m1")["state"], "Run");
        engine.pause(&p.native_id).unwrap();
        assert_eq!(engine.position("m1")["state"], "Hold");
        engine.resume(&p.native_id).unwrap();
        assert_eq!(engine.position("m1")["state"], "Run");
        engine.stop(&p.native_id).unwrap();
        assert_eq!(
            engine.status(&p.native_id).unwrap().state,
            WorkState::Cancelled
        );
        assert!(!engine.latched("m1"));
        let q = engine.prepare("m1", &cfg, &request("G0 X5\n")).unwrap();
        engine.start("m1", &q.native_id).unwrap();
        let out = engine.emergency_stop("m1", &cfg);
        assert_eq!(out, json!({"stopped": true, "latched": true}));
        assert_eq!(
            engine.status(&q.native_id).unwrap().state,
            WorkState::Cancelled
        );
        assert_eq!(engine.position("m1")["state"], "Alarm");
        let refused = engine
            .prepare("m1", &cfg, &request("G0 X5\n"))
            .err()
            .unwrap();
        assert_eq!(refused.code(), "machine_alarm");
        assert_eq!(refused.status(), 409);
        assert!(engine
            .jog("m1", &cfg, &json!({"axis": "x", "distance_mm": 1}))
            .is_err());
        assert_eq!(
            engine.release("m1"),
            json!({"released": true, "latched": false})
        );
        assert_eq!(
            engine.release("m1"),
            json!({"released": false, "latched": false})
        );
        assert!(engine.prepare("m1", &cfg, &request("G0 X5\n")).is_ok());
    }

    #[test]
    fn an_emergency_stop_with_no_job_latches_and_a_machine_set_not_to_latch_does_not() {
        let engine = CncEngine::default();
        let cfg = cfg_with(100.0);
        assert_eq!(
            engine.emergency_stop("m1", &cfg),
            json!({"stopped": false, "latched": true})
        );
        let loose = CncConfig {
            latch_on_stop: false,
            ..cfg_with(100.0)
        };
        assert_eq!(
            engine.emergency_stop("m2", &loose),
            json!({"stopped": false, "latched": false})
        );
        assert!(!engine.latched("m2"));
    }

    #[test]
    fn a_latched_machine_does_not_start_a_job_that_was_prepared_before() {
        let engine = CncEngine::default();
        let cfg = cfg_with(100.0);
        let p = engine.prepare("m1", &cfg, &request("G0 X5\n")).unwrap();
        engine.emergency_stop("m1", &cfg);
        let e = engine.start("m1", &p.native_id).unwrap_err();
        assert_eq!(e.code(), "machine_alarm");
    }

    #[test]
    fn the_jog_has_its_limits() {
        let engine = CncEngine::default();
        let cfg = CncConfig {
            jog_max_mm: 10.0,
            jog_max_feed: 500.0,
            ..cfg_with(100.0)
        };
        let ok = engine
            .jog(
                "m1",
                &cfg,
                &json!({"axis": "X", "distance_mm": 5, "feed": 400}),
            )
            .unwrap();
        assert_eq!(ok["position_mm"]["x"], 5.0);
        assert_eq!(ok["axis"], "x");
        for (body, code) in [
            (json!({"axis": "w", "distance_mm": 1}), "bad_axis"),
            (json!({"axis": "xy", "distance_mm": 1}), "bad_axis"),
            (json!({"distance_mm": 1}), "bad_axis"),
            (
                json!({"axis": "x", "distance_mm": 11}),
                "bad_plugin_request",
            ),
            (json!({"axis": "x", "distance_mm": 0}), "bad_plugin_request"),
            (
                json!({"axis": "x", "distance_mm": "1"}),
                "bad_plugin_request",
            ),
            (
                json!({"axis": "x", "distance_mm": 1, "feed": 501}),
                "bad_feed",
            ),
            (
                json!({"axis": "x", "distance_mm": 1, "feed": 0}),
                "bad_feed",
            ),
            (json!({"axis": "x", "distance_mm": -10}), "out_of_travel"),
        ] {
            let e = engine.jog("m1", &cfg, &body).unwrap_err();
            assert_eq!(e.code(), code, "{body}");
        }
        let p = engine
            .prepare(
                "m1",
                &CncConfig {
                    step_ms: 3_600_000.0,
                    ..cfg.clone()
                },
                &request("G0 X10\n"),
            )
            .unwrap();
        engine.start("m1", &p.native_id).unwrap();
        let e = engine
            .jog("m1", &cfg, &json!({"axis": "x", "distance_mm": 1}))
            .unwrap_err();
        assert_eq!(e.code(), "jog_while_running");
        assert_eq!(e.status(), 409);
    }

    #[test]
    fn a_request_that_is_not_a_program_is_refused() {
        let engine = CncEngine::default();
        let cfg = cfg_with(100.0);
        for (req, why) in [
            (json!({"kind": "gcode"}), "text"),
            (json!({"kind": "file"}), "artifact"),
            (json!({"kind": "drill"}), "kind"),
            (
                json!({"kind": "gcode", "text": "G0 X1", "skip": -1}),
                "skip",
            ),
            (
                json!({"kind": "gcode", "text": "G0 X1", "restore_outputs": 1}),
                "restore",
            ),
        ] {
            let e = engine.prepare("m1", &cfg, &req).err().unwrap();
            assert_eq!(e.code(), "bad_plugin_request", "{why}");
        }
        let e = engine.prepare("m1", &cfg, &request("$H")).err().unwrap();
        assert_eq!(e.code(), "bad_gcode");
        let e = engine
            .prepare("m1", &cfg, &request("(just a comment)"))
            .err()
            .unwrap();
        assert_eq!(e.code(), "no_work");
        let file = engine
            .prepare(
                "m1",
                &cfg,
                &json!({"kind": "file", "artifact": "a-1", "artifact_text": "G0 X3\n"}),
            )
            .unwrap();
        assert_eq!(file.view["kind"], "file");
    }

    #[test]
    fn a_program_that_goes_on_after_a_stop_starts_where_the_head_is() {
        let engine = CncEngine::default();
        let big = CncConfig {
            jog_max_mm: 50.0,
            ..cfg_with(100.0)
        };
        engine
            .jog("m1", &big, &json!({"axis": "x", "distance_mm": 40}))
            .unwrap();
        let p = engine
            .prepare(
                "m1",
                &big,
                &json!({"kind": "gcode", "text": "G91\nG1 X70 F100\n"}),
            )
            .err()
            .unwrap();
        assert_eq!(p.code(), "out_of_travel", "40 plus 70 is past 100");
        let ok = engine
            .prepare(
                "m1",
                &big,
                &json!({"kind": "gcode", "text": "G91\nG1 X50 F100\n"}),
            )
            .unwrap();
        assert_eq!(ok.view["bounds"]["max"]["x"], 90.0);
        let d = engine.detail("m1", &big);
        assert_eq!(d["position_mm"]["x"], 40.0);
        assert_eq!(d["travel_mm"]["check"], "on");
        assert_eq!(d["latched"], false);
    }

    fn set(settings: Value) -> CncConfig {
        CncConfig::from_settings(&settings).unwrap()
    }

    fn placed() -> CncConfig {
        CncConfig {
            work_offsets: [Some([50.0, 10.0, 0.0]), None, None, None, None],
            reference_g28: Some([0.0, 0.0, 10.0]),
            reference_g30: Some([90.0, 90.0, 10.0]),
            ..cfg_with(100.0)
        }
    }

    #[test]
    fn the_places_the_server_cannot_invent_are_settings_and_unset_ones_refuse() {
        let d = CncConfig::default();
        assert_eq!(d.work_offsets, [None; 5]);
        assert_eq!((d.reference_g28, d.reference_g30), (None, None));
        assert!(d.tools.is_empty());
        let c = set(json!({
            "work_offsets": {"G55": {"x": 1, "y": 2, "z": 3}, "G59": {"x": -4, "y": 0, "z": 0.5}},
            "reference_g28": {"x": 0, "y": 0, "z": 5},
            "reference_g30": {"x": 10, "y": 20, "z": 30},
            "tool_table": {"1": {"radius_mm": 3}, "12": {"radius_mm": 1.5, "length_mm": -20.25}, "7": {"length_mm": 8}},
        }));
        assert_eq!(c.work_offsets[0], Some([1.0, 2.0, 3.0]));
        assert_eq!(c.work_offsets[4], Some([-4.0, 0.0, 0.5]));
        assert_eq!(c.work_offsets[1], None);
        assert_eq!(c.reference_g30, Some([10.0, 20.0, 30.0]));
        assert_eq!(c.tools[&12].length_mm, Some(-20.25));
        assert_eq!(c.tools[&1].length_mm, None);
        for bad in [
            json!({"work_offsets": {"G54": {"x": 0, "y": 0, "z": 0}}}),
            json!({"work_offsets": {"G60": {"x": 0, "y": 0, "z": 0}}}),
            json!({"work_offsets": {"G55": {"x": 0, "y": 0}}}),
            json!({"work_offsets": {"G55": {"x": 0, "y": 0, "z": 9000}}}),
            json!({"work_offsets": {"G55": {"x": 0, "y": 0, "z": 0, "a": 1}}}),
            json!({"work_offsets": []}),
            json!({"reference_g28": {"x": 0, "y": 0}}),
            json!({"reference_g28": 5}),
            json!({"reference_g30": {"x": "a", "y": 0, "z": 0}}),
            json!({"tool_table": {"0": {"radius_mm": 3}}}),
            json!({"tool_table": {"1000": {"radius_mm": 3}}}),
            json!({"tool_table": {"01": {"radius_mm": 3}}}),
            json!({"tool_table": {"1": {}}}),
            json!({"tool_table": {"1": {"radius_mm": 0}}}),
            json!({"tool_table": {"1": {"radius_mm": 300}}}),
            json!({"tool_table": {"1": {"diameter": 3}}}),
            json!({"tool_table": {"1": 3}}),
        ] {
            assert!(CncConfig::from_settings(&bad).is_err(), "{bad}");
        }
        let many: serde_json::Map<String, Value> = (1..=101)
            .map(|n| (n.to_string(), json!({"radius_mm": 1})))
            .collect();
        assert!(CncConfig::from_settings(&json!({"tool_table": many})).is_err());
        // an unset one refuses the program that names it
        let cfg = cfg_with(100.0);
        for (text, what) in [
            ("G56\nG0 X1", "work_offsets"),
            ("G28", "reference_g28"),
            ("G30 Z0", "reference_g30"),
            ("G43 H1\nG0 X1", "tool_table"),
            ("G43\nG0 X1", "no H"),
        ] {
            let e = analyze(&entries(text), [0.0; 3], &cfg).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text}");
            assert!(e.detail.contains(what), "{text}: {}", e.detail);
        }
    }

    #[test]
    fn a_work_system_with_an_origin_moves_the_travel_check_with_it() {
        let cfg = placed();
        let a = analyze(&entries("G55\nG0 X10 Y10 Z2"), [0.0; 3], &cfg).unwrap();
        assert_eq!(a.after[1].0, [60.0, 20.0, 2.0]);
        // G54 gives the origin of the machine back, and a relative move does not take the origin
        let a = analyze(
            &entries("G55\nG0 X10\nG54\nG0 X10\nG91\nG55\nG0 X5"),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        assert_eq!(a.after[1].0[0], 60.0);
        assert_eq!(a.after[3].0[0], 10.0);
        assert_eq!(a.after[6].0[0], 15.0);
        // inside the system but past the travel of the machine
        let e = analyze(&entries("G55\nG0 X60 Y10"), [0.0; 3], &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel");
        assert!(e.detail.contains("line 2"));
        // a drilling cycle is placed in the system too
        let a = analyze(
            &cycles("G55\nG0 Z5\nG81 X10 Y10 Z-3 R2 F100"),
            [0.0; 3],
            &cfg,
        )
        .unwrap();
        assert_eq!(a.bounds.unwrap().0[0], 0.0);
        assert_eq!(a.after[2].0[0], 60.0);
        let e = analyze(&cycles("G55\nG81 X60 Y10 Z-3 R2 F100"), [0.0; 3], &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel");
        // G56 has none in this machine
        assert_eq!(
            analyze(&entries("G56\nG0 X1"), [0.0; 3], &cfg)
                .unwrap_err()
                .code,
            "bad_gcode"
        );
    }

    #[test]
    fn the_reference_places_of_g28_and_g30_are_where_the_machine_says() {
        let cfg = placed();
        // no axis: all of them go; with axes: the line goes to its point first and then the named ones to the reference
        let a = analyze(&entries("G0 X40 Y40 Z0\nG28"), [0.0; 3], &cfg).unwrap();
        assert_eq!(a.after[1].0, [0.0, 0.0, 10.0]);
        let a = analyze(&entries("G0 X40 Y40 Z0\nG28 Z2"), [0.0; 3], &cfg).unwrap();
        assert_eq!(a.after[1].0, [40.0, 40.0, 10.0]);
        assert_eq!(a.rapid_moves, 3);
        let a = analyze(&entries("G0 X40 Y40\nG30 X50"), [0.0; 3], &cfg).unwrap();
        assert_eq!(a.after[1].0, [90.0, 40.0, 0.0]);
        // the intermediate point is looked at against the travel
        let e = analyze(&entries("G28 X500"), [0.0; 3], &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel");
        // a reference place outside the travel is refused when the program asks for it
        let far = CncConfig {
            reference_g28: Some([500.0, 0.0, 0.0]),
            ..cfg_with(100.0)
        };
        assert_eq!(
            analyze(&entries("G28"), [0.0; 3], &far).unwrap_err().code,
            "out_of_travel"
        );
        // G92 and G10 stay refused
        for text in ["G92 X0", "G10 L2 P1 X0"] {
            assert_eq!(
                analyze(&entries(text), [0.0; 3], &cfg).unwrap_err().code,
                "bad_gcode"
            );
        }
    }

    #[test]
    fn the_tool_length_of_the_table_moves_z_and_none_is_made_up() {
        let cfg = CncConfig {
            tools: BTreeMap::from([
                (
                    1,
                    ToolEntry {
                        radius_mm: None,
                        length_mm: Some(5.0),
                    },
                ),
                (
                    2,
                    ToolEntry {
                        radius_mm: Some(2.0),
                        length_mm: None,
                    },
                ),
            ]),
            ..cfg_with(100.0)
        };
        let a = analyze(&entries("G43 H1\nG0 Z2\nG49\nG0 Z2"), [0.0; 3], &cfg).unwrap();
        assert_eq!(a.after[1].0[2], 7.0);
        assert_eq!(a.after[3].0[2], 2.0);
        // the length takes the Z of a program past the travel
        let e = analyze(&entries("G43 H1\nG0 Z16"), [0.0; 3], &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel");
        // a tool that is not there, one with no length, no H, an H that is not a tool number and the dynamic offset
        for text in [
            "G43 H3\nG0 X1",
            "G43 H2\nG0 X1",
            "G43\nG0 X1",
            "G43 H1.5\nG0 X1",
            "G43 H0\nG0 X1",
            "G43.1 Z1\nG0 X1",
            "G44\nG0 X1",
        ] {
            assert_eq!(
                analyze(&entries(text), [0.0; 3], &cfg).unwrap_err().code,
                "bad_gcode",
                "{text}"
            );
        }
    }

    fn compensated(text: &str, cfg: &CncConfig) -> Result<Analysis, CncError> {
        let program = gcode::parse_following(
            text,
            0,
            false,
            gcode::Follow {
                cycles: true,
                compensation: true,
            },
        )
        .unwrap();
        analyze(&program.entries, [0.0; 3], cfg)
    }

    #[test]
    fn the_radius_of_the_table_is_followed_for_g41_and_g42() {
        let cfg = CncConfig {
            tools: BTreeMap::from([
                (
                    1,
                    ToolEntry {
                        radius_mm: Some(3.0),
                        length_mm: None,
                    },
                ),
                (
                    5,
                    ToolEntry {
                        radius_mm: None,
                        length_mm: Some(1.0),
                    },
                ),
            ]),
            ..cfg_with(100.0)
        };
        // left of a cut along +X is +Y: the centre of the tool stays inside the travel
        let inside = "G0 X0 Y0\nG41 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n";
        assert!(compensated(inside, &cfg).is_ok());
        // right of it is under Y0: the path of the centre, which the radius puts there, leaves the travel
        let outside = "G0 X0 Y0\nG42 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n";
        let e = compensated(outside, &cfg).unwrap_err();
        assert_eq!(e.code, "out_of_travel");
        assert!(e.detail.contains("centre of the tool"), "{}", e.detail);
        // with the check off it goes in and the job lists the lines
        let lax = CncConfig {
            reject_out_of_travel: false,
            ..cfg.clone()
        };
        assert!(!compensated(outside, &lax).unwrap().out_of_travel.is_empty());
        // no D, a tool that is not in the table and one with no radius refuse the job
        for text in [
            "G0 X0 Y0\nG41 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
            "G0 X0 Y0\nG41 D9 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
            "G0 X0 Y0\nG41 D5 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
        ] {
            let e = compensated(text, &cfg).unwrap_err();
            assert_eq!(e.code, "bad_gcode", "{text}");
            assert!(e.detail.contains("line 2"), "{text}: {}", e.detail);
        }
        // not even a table: none
        assert_eq!(
            compensated(inside, &cfg_with(100.0)).unwrap_err().code,
            "bad_gcode"
        );
        // a lead-in shorter than the radius, G91 and a move to a stored place before it ends are refused
        assert_eq!(
            compensated(
                "G0 X0 Y0\nG41 D1 G1 X1 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
                &cfg
            )
            .unwrap_err()
            .code,
            "bad_gcode"
        );
        assert_eq!(
            compensated(
                "G91\nG0 X0 Y0\nG41 D1 G1 X10 Y0 F100\nG1 X20 Y0\nG40 G1 X5 Y5\n",
                &cfg
            )
            .unwrap_err()
            .code,
            "bad_gcode"
        );
        let both = CncConfig {
            reference_g28: Some([0.0, 0.0, 0.0]),
            ..cfg.clone()
        };
        assert_eq!(
            compensated(
                "G28\nG41 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
                &both
            )
            .unwrap_err()
            .code,
            "bad_gcode"
        );
        // after the compensation ends a move to a stored place is as any other
        assert!(compensated(
            "G0 X0 Y0\nG41 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\nG28\n",
            &both
        )
        .is_ok());
    }

    #[test]
    fn a_job_does_not_go_on_where_a_compensation_or_a_length_is_in_force() {
        let text = "G41 D1 G1 X10 F100\nG1 X20\nG40 G1 X30\nG43 H1\nG1 X40\nG49\nG1 X50\n";
        assert!(resume_is_safe(text, 0).is_ok());
        assert!(resume_is_safe(text, 1).is_err());
        assert!(resume_is_safe(text, 2).is_err());
        assert!(resume_is_safe(text, 3).is_ok());
        assert!(resume_is_safe(text, 4).is_err());
        assert!(resume_is_safe(text, 6).is_ok());
    }
}
