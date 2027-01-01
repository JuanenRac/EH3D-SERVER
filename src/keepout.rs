// =============================================================================
// EH3D-SERVER - src/keepout.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Keep-out boxes: the places of the table where the tool must not go (a clamp, a vise, a fixture), and the look at the way back of a G-code job
//! that goes on after a stop. A machine has its own (set by an administrator) and a G-code job may bring more (the ones of the program that sends
//! it): both are tested, so a job can add places to keep out of and never take one of the machine away. The boxes are written like the `keepout` lines of EH3D-PHOENIX-CNC: `name x0 y0 z0 x1 y1 z1`, in mm of the
//! coordinates of the machine. Two things are tested: the straight moves of the sequence that takes the tool back ([`way_back_refusal`]) and the moves of
//! the program itself, lines and arcs ([`program_refusal`]). Where a program is on the machine depends on the work zero, which only the controller
//! knows: without it a program is only looked at for what could never be tested.

use crate::gcode::Entry;

/// X, Y and Z in mm.
type Point3 = [f64; 3];

/// The most boxes a machine may have, and the most a job may bring.
pub const MAX_BOXES: usize = 100;
/// How much bigger each box is tested when the machine does not say.
pub const DEFAULT_MARGIN_MM: f64 = 1.0;

/// A box of the machine where the tool must not enter.
#[derive(Debug, Clone, PartialEq)]
pub struct KeepOut {
    pub name: String,
    pub min: Point3,
    pub max: Point3,
}

impl KeepOut {
    /// Reads `name x0 y0 z0 x1 y1 z1`; the corners may be given in any order. Nothing when the name is missing or not made of letters, digits, `-`
    /// and `_` (32 at the most), a number is not finite or the box is flat in some axis.
    pub fn parse(text: &str) -> Option<KeepOut> {
        let mut parts = text.split_whitespace();
        let name = parts.next()?.to_string();
        if name.len() > 32
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return None;
        }
        let mut n = [0.0f64; 6];
        for slot in &mut n {
            *slot = parts
                .next()?
                .replace(',', ".")
                .parse::<f64>()
                .ok()
                .filter(|x| x.is_finite())?;
        }
        if parts.next().is_some() {
            return None;
        }
        let min = [n[0].min(n[3]), n[1].min(n[4]), n[2].min(n[5])];
        let max = [n[0].max(n[3]), n[1].max(n[4]), n[2].max(n[5])];
        if (0..3).any(|i| max[i] - min[i] <= 0.0) {
            return None;
        }
        Some(KeepOut { name, min, max })
    }

    /// Whether the straight line from `a` to `b` goes through the box grown by `margin` on every side (touching it counts).
    pub fn crossed_by(&self, a: Point3, b: Point3, margin: f64) -> bool {
        let m = margin.max(0.0);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        for i in 0..3 {
            let (low, high) = (self.min[i] - m, self.max[i] + m);
            let d = b[i] - a[i];
            if d.abs() < 1e-12 {
                if a[i] < low || a[i] > high {
                    return false;
                }
            } else {
                let (mut u, mut v) = ((low - a[i]) / d, (high - a[i]) / d);
                if u > v {
                    std::mem::swap(&mut u, &mut v);
                }
                t0 = t0.max(u);
                t1 = t1.min(v);
                if t0 > t1 {
                    return false;
                }
            }
        }
        true
    }
}

/// Whether these boxes and their margin can be tested: not more than [`MAX_BOXES`], each one reads and the margin is from 0 to 100 mm.
pub fn readable(boxes: &[String], margin_mm: f64) -> bool {
    boxes.len() <= MAX_BOXES
        && (0.0..=100.0).contains(&margin_mm)
        && boxes.iter().all(|b| KeepOut::parse(b).is_some())
}

/// Why the machine may not be taken back by the lines of `sequence` from where it is: a move of theirs goes through a box of `boxes`, or it cannot be
/// told. The sequence is the one the server makes (`G21 G90`, absolute moves in mm of the work coordinates); `machine_mm` and `work_mm` are what the
/// controller says now, and their difference places the work coordinates in the machine. A box that does not read refuses too.
pub fn way_back_refusal<'a>(
    sequence: impl IntoIterator<Item = &'a str>,
    machine_mm: Point3,
    work_mm: Point3,
    boxes: &[String],
    margin_mm: f64,
) -> Option<String> {
    if boxes.is_empty() {
        return None;
    }
    let mut zones = Vec::with_capacity(boxes.len());
    for text in boxes {
        match KeepOut::parse(text) {
            Some(zone) => zones.push(zone),
            None => return Some(format!("the keep-out box \"{text}\" does not read")),
        }
    }
    let offset: Point3 = std::array::from_fn(|i| machine_mm[i] - work_mm[i]);
    let (mut work, mut here) = (work_mm, machine_mm);
    for line in sequence {
        let words = crate::gcode::words(line);
        if words
            .iter()
            .any(|&(l, v)| l == 'G' && (55.0..=59.9).contains(&v))
        {
            return Some(
                "the program works in another coordinate system (G55 to G59): the way back cannot be tested against the keep-out boxes"
                    .into(),
            );
        }
        let mut moves = false;
        for &(l, v) in &words {
            if let Some(axis) = ['X', 'Y', 'Z'].iter().position(|a| *a == l) {
                work[axis] = v;
                moves = true;
            }
        }
        if !moves {
            continue;
        }
        let to: Point3 = std::array::from_fn(|i| work[i] + offset[i]);
        if let Some(zone) = zones.iter().find(|z| z.crossed_by(here, to, margin_mm)) {
            return Some(format!(
                "the way back would go through the keep-out box {} (move `{line}`)",
                zone.name
            ));
        }
        here = to;
    }
    None
}

/// Where the head is when a program begins, as the controller says it: in the machine and in the work coordinates. Their difference places the work
/// coordinates of the program in the machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    pub machine_mm: Point3,
    pub work_mm: Point3,
}

/// Why a program may not be run with the boxes set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// A move goes through a box.
    Crossed(String),
    /// Where a move goes cannot be told, so it cannot be tested.
    Unchecked(String),
}

impl Refusal {
    /// The stable code of the refusal.
    pub fn code(&self) -> &'static str {
        match self {
            Refusal::Crossed(_) => "keepout_crossed",
            Refusal::Unchecked(_) => "keepout_unchecked",
        }
    }

    /// The words for a person.
    pub fn why(&self) -> &str {
        match self {
            Refusal::Crossed(why) | Refusal::Unchecked(why) => why,
        }
    }
}

/// How far from the true arc the chords it is tested as may be, in mm (added to the margin).
const ARC_CHORD_MM: f64 = 0.01;
/// The most chords one arc is cut into.
const ARC_CHORDS_MAX: f64 = 10_000.0;

/// The first of `zones` (a box and its margin) that the straight line from `a` to `b` goes through.
fn hit(zones: &[(KeepOut, f64)], a: Point3, b: Point3) -> Option<&KeepOut> {
    zones
        .iter()
        .find(|(zone, margin)| zone.crossed_by(a, b, *margin))
        .map(|(zone, _)| zone)
}

/// The first box that an arc of the XY plane from `a` to `b` around `center` goes through; Z goes evenly from the one to the other.
fn hit_by_arc(
    zones: &[(KeepOut, f64)],
    a: Point3,
    b: Point3,
    center: (f64, f64),
    clockwise: bool,
) -> Option<&KeepOut> {
    let tau = std::f64::consts::TAU;
    let radius = (a[0] - center.0).hypot(a[1] - center.1);
    let start = (a[1] - center.1).atan2(a[0] - center.0);
    let end = (b[1] - center.1).atan2(b[0] - center.0);
    // as GRBL reads it: ends at one angle make a whole turn
    let mut sweep = end - start;
    if clockwise && sweep >= -5e-7 {
        sweep -= tau;
    } else if !clockwise && sweep <= 5e-7 {
        sweep += tau;
    }
    // an arc whose circle is clear of every box needs no cutting into chords
    let (low_z, high_z) = (a[2].min(b[2]), a[2].max(b[2]));
    let low = [center.0 - radius, center.1 - radius, low_z];
    let high = [center.0 + radius, center.1 + radius, high_z];
    let near: Vec<&(KeepOut, f64)> = zones
        .iter()
        .filter(|(zone, margin)| {
            let m = margin.max(0.0) + ARC_CHORD_MM;
            (0..3).all(|i| zone.min[i] - m <= high[i] && zone.max[i] + m >= low[i])
        })
        .collect();
    if near.is_empty() {
        return None;
    }
    let step = if radius > ARC_CHORD_MM {
        2.0 * (1.0 - ARC_CHORD_MM / radius).acos()
    } else {
        tau / 8.0
    };
    let chords = (sweep.abs() / step).ceil().clamp(1.0, ARC_CHORDS_MAX);
    let sagitta = radius * (1.0 - (sweep.abs() / chords / 2.0).cos());
    let mut here = a;
    for k in 1..=chords as u32 {
        let part = f64::from(k) / chords;
        let angle = start + sweep * part;
        let to = if f64::from(k) < chords {
            [
                center.0 + radius * angle.cos(),
                center.1 + radius * angle.sin(),
                a[2] + (b[2] - a[2]) * part,
            ]
        } else {
            b
        };
        if let Some((zone, _)) = near
            .iter()
            .find(|(zone, margin)| zone.crossed_by(here, to, margin.max(0.0) + sagitta))
        {
            return Some(zone);
        }
        here = to;
    }
    None
}

/// Why a program may not be run: one of its moves, lines and arcs, goes through a box of `boxes` (each list with its margin), or it cannot be told
/// where a move goes (another work system, a shifted zero, a move to a stored place). The first `preamble` entries (the sequence of a job that goes
/// on, which [`way_back_refusal`] tests) move the head without being tested here. With no `place` the work zero is not known: nothing is said about
/// the boxes themselves, only what could not be tested is refused. No boxes refuse nothing.
pub fn program_refusal(
    entries: &[Entry],
    preamble: usize,
    place: Option<Place>,
    boxes: &[(&[String], f64)],
) -> Option<Refusal> {
    let mut zones = Vec::new();
    for &(list, margin) in boxes {
        for text in list {
            match KeepOut::parse(text) {
                Some(zone) => zones.push((zone, margin)),
                None => {
                    return Some(Refusal::Unchecked(format!(
                        "the keep-out box \"{text}\" does not read"
                    )))
                }
            }
        }
    }
    if zones.is_empty() {
        return None;
    }
    let offset: Point3 = place.map_or([0.0; 3], |p| {
        std::array::from_fn(|i| p.machine_mm[i] - p.work_mm[i])
    });
    let mut here: Point3 = place.map_or([0.0; 3], |p| p.machine_mm);
    // what a controller is in after a reset and what the server sets before a program: G0, G17, G21, G90
    let (mut absolute, mut scale, mut motion, mut flat) = (true, 1.0f64, 0i32, true);
    for (index, entry) in entries.iter().enumerate() {
        let line = entry.raw + 1;
        let unchecked = |what: &str| {
            Some(Refusal::Unchecked(format!(
                "line {line} (`{}`) {what}: the program cannot be tested against the keep-out boxes",
                entry.text
            )))
        };
        if entry.text.starts_with('$') {
            let command = entry.text.replace([' ', '\t'], "").to_ascii_uppercase();
            if command.starts_with("$H") || command.starts_with("$J=") {
                return unchecked("moves the machine by a command of the controller");
            }
            continue;
        }
        let words = crate::gcode::words(&entry.text);
        scale = crate::gcode::unit_of(&words).unwrap_or(scale);
        let mut named: [Option<f64>; 3] = [None; 3];
        let (mut i, mut j, mut radius) = (None, None, None);
        let mut machine_coords = false;
        for &(letter, v) in &words {
            match letter {
                'G' => match (v * 10.0).round() as i32 {
                    0 => motion = 0,
                    // a probe goes toward its point and stops at the latest there
                    10 | 382..=385 => motion = 1,
                    20 => motion = 2,
                    30 => motion = 3,
                    170 => flat = true,
                    180 | 190 => flat = false,
                    900 => absolute = true,
                    910 => absolute = false,
                    530 => machine_coords = true,
                    550..=599 => {
                        return unchecked("works in another coordinate system (G55 to G59)")
                    }
                    100 | 920..=923 | 431 => return unchecked("shifts the coordinates"),
                    280 | 300 => return unchecked("goes to a place stored in the controller"),
                    _ => {}
                },
                'X' => named[0] = Some(v * scale),
                'Y' => named[1] = Some(v * scale),
                'Z' => named[2] = Some(v * scale),
                'I' => i = Some(v * scale),
                'J' => j = Some(v * scale),
                'R' => radius = Some(v * scale),
                _ => {}
            }
        }
        let circle = motion >= 2 && (i.is_some() || j.is_some() || radius.is_some());
        if named.iter().all(Option::is_none) && !circle {
            continue;
        }
        if motion >= 2 && !flat {
            return unchecked("is an arc outside the XY plane (G18, G19)");
        }
        if place.is_none() {
            continue;
        }
        let to: Point3 = std::array::from_fn(|axis| match named[axis] {
            Some(v) if machine_coords => v,
            Some(v) if absolute => v + offset[axis],
            Some(v) => here[axis] + v,
            None => here[axis],
        });
        let crossed = if motion < 2 {
            hit(&zones, here, to)
        } else {
            let clockwise = motion == 2;
            let center = match (i, j, radius) {
                (None, None, Some(r)) => {
                    match crate::cnc::center_from_radius(here, to, r, clockwise) {
                        Ok(center) => center,
                        Err(_) => return unchecked("is an arc its radius cannot make"),
                    }
                }
                _ => (here[0] + i.unwrap_or(0.0), here[1] + j.unwrap_or(0.0)),
            };
            hit_by_arc(&zones, here, to, center, clockwise)
        };
        if index >= preamble {
            if let Some(zone) = crossed {
                return Some(Refusal::Crossed(format!(
                    "the program would go through the keep-out box {} (line {line}: `{}`)",
                    zone.name, entry.text
                )));
            }
        }
        here = to;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn program(text: &str) -> Vec<Entry> {
        text.lines()
            .enumerate()
            .map(|(raw, line)| Entry {
                raw,
                text: line.to_string(),
            })
            .collect()
    }

    /// What is said of a program whose work zero is at `offset` of the machine, with the head over it.
    fn looked_at(text: &str, offset: Point3, boxes: &[&str]) -> Option<Refusal> {
        let boxes: Vec<String> = boxes.iter().map(|b| b.to_string()).collect();
        let place = Place {
            machine_mm: offset,
            work_mm: [0.0; 3],
        };
        program_refusal(&program(text), 0, Some(place), &[(&boxes, 0.0)])
    }

    #[test]
    fn a_line_of_the_program_through_a_box_is_found_with_its_number() {
        let text = "G21 G90\nG0 X30 Y0\nG1 Y30 F300";
        let why = looked_at(text, [0.0; 3], &["clamp 29 10 -1 31 12 1"]).unwrap();
        assert_eq!(why.code(), "keepout_crossed");
        assert!(
            why.why().contains("box clamp") && why.why().contains("line 3"),
            "{why:?}"
        );
        assert_eq!(looked_at(text, [0.0; 3], &["far 90 90 -1 99 99 1"]), None);
        // the work zero moves the program over the table
        assert_eq!(
            looked_at(text, [100.0, 0.0, 0.0], &["clamp 29 10 -1 31 12 1"]),
            None
        );
        assert!(looked_at(text, [100.0, 0.0, 0.0], &["clamp 129 10 -1 131 12 1"]).is_some());
    }

    #[test]
    fn an_arc_is_tested_where_it_goes_and_not_as_its_chord() {
        // from (0,0) to (20,0) over the top, by its centre and by its radius
        for text in ["G2 X20 Y0 I10 J0 F300", "G2 X20 Y0 R10 F300"] {
            let top = looked_at(text, [0.0; 3], &["top 9 9.5 -1 11 12 1"]);
            assert!(top.is_some(), "{text}");
            assert_eq!(
                looked_at(text, [0.0; 3], &["chord 9 -1 -1 11 1 1"]),
                None,
                "{text}"
            );
            assert_eq!(
                looked_at(text, [0.0; 3], &["below 9 -12 -1 11 -9.5 1"]),
                None,
                "{text}"
            );
        }
        // a whole turn names no axis
        assert!(looked_at("G3 I10 J0 F300", [0.0; 3], &["far 19 -1 -1 21 1 1"]).is_some());
    }

    #[test]
    fn relative_inches_and_machine_coordinates_are_followed() {
        let zone = ["clamp 49 -1 -1 51 1 1"];
        assert!(looked_at("G91\nG1 X30 F300\nG1 X30", [0.0; 3], &zone).is_some());
        assert!(looked_at("G20 G90\nG1 X3 F10", [0.0; 3], &zone).is_some());
        assert!(looked_at("G53 G0 X60", [0.0, 0.0, 0.0], &zone).is_some());
        assert_eq!(looked_at("G1 X40 F300", [0.0; 3], &zone), None);
    }

    #[test]
    fn what_cannot_be_told_is_refused_with_or_without_the_work_zero() {
        let boxes = vec!["far 90 90 -5 99 99 9".to_string()];
        for text in [
            "G55",
            "G92 X0",
            "G10 L20 P1 X0",
            "G43.1 Z2",
            "G28 Z0",
            "G30",
            "$H",
            "G18\nG2 X5 Z5 I5",
        ] {
            let why = program_refusal(&program(text), 0, None, &[(&boxes, 0.0)]);
            assert_eq!(why.map(|w| w.code()), Some("keepout_unchecked"), "{text}");
            assert_eq!(program_refusal(&program(text), 0, None, &[]), None);
        }
        // where the work zero is not known the moves themselves are not judged
        let on_the_way = vec!["clamp 9 -1 -1 11 1 1".to_string()];
        assert_eq!(
            program_refusal(&program("G1 X20 F300"), 0, None, &[(&on_the_way, 0.0)]),
            None
        );
    }

    #[test]
    fn the_preamble_moves_the_head_and_is_not_tested() {
        let boxes = vec!["clamp 9 -1 -1 11 1 1".to_string()];
        let place = Some(Place {
            machine_mm: [0.0; 3],
            work_mm: [0.0; 3],
        });
        let entries = program("G0 X20\nG1 Y20 F300");
        assert_eq!(program_refusal(&entries, 1, place, &[(&boxes, 0.0)]), None);
        assert!(program_refusal(&entries, 0, place, &[(&boxes, 0.0)]).is_some());
    }

    const SEQUENCE: [&str; 4] = ["G21 G90", "G0 Z5", "G0 X30 Y20", "G1 Z-1.5 F100"];

    fn refusal(sequence: &[&str], work: Point3, offset: Point3, boxes: &[&str]) -> Option<String> {
        let machine = std::array::from_fn(|i| work[i] + offset[i]);
        let boxes: Vec<String> = boxes.iter().map(|b| b.to_string()).collect();
        way_back_refusal(sequence.iter().copied(), machine, work, &boxes, 0.0)
    }

    #[test]
    fn each_leg_of_the_way_back_is_tested_from_where_the_tool_is() {
        let at = [0.0, 0.0, -1.0];
        // nothing in the way
        assert_eq!(
            refusal(&SEQUENCE, at, [0.0; 3], &["far 90 90 -5 99 99 9"]),
            None
        );
        // on the way up, on the way across and on the way down
        for (name, zone) in [
            ("up", "up -1 -1 2 1 1 3"),
            ("across", "across 14 9 4 16 11 6"),
            ("down", "down 29 19 0 31 21 1"),
        ] {
            let why = refusal(&SEQUENCE, at, [0.0; 3], &[zone]).unwrap();
            assert!(why.contains(name), "{why}");
        }
    }

    #[test]
    fn the_zero_of_the_work_and_the_margin_move_and_grow_the_boxes() {
        let zone = vec!["clamp 114 9 4 116 11 6".to_string()];
        assert_eq!(
            refusal(&SEQUENCE, [0.0; 3], [0.0; 3], &["clamp 114 9 4 116 11 6"]),
            None
        );
        assert!(refusal(
            &SEQUENCE,
            [0.0; 3],
            [100.0, 0.0, 0.0],
            &["clamp 114 9 4 116 11 6"]
        )
        .is_some());
        let beside = vec!["beside 14 11.5 4 16 13 6".to_string()];
        let way = |margin| way_back_refusal(SEQUENCE, [0.0; 3], [0.0; 3], &beside, margin);
        assert_eq!(way(0.0), None);
        assert!(way(2.0).is_some());
        assert_eq!(
            way_back_refusal(SEQUENCE, [0.0; 3], [0.0; 3], &zone, 1.0),
            None
        );
    }

    #[test]
    fn what_cannot_be_tested_is_refused_and_no_boxes_refuse_nothing() {
        let g55 = ["G21 G90", "G55", "G0 Z5"];
        let why = refusal(&g55, [0.0; 3], [0.0; 3], &["far 90 90 -5 99 99 9"]).unwrap();
        assert!(why.contains("G55"), "{why}");
        assert_eq!(refusal(&g55, [0.0; 3], [0.0; 3], &[]), None);
        assert!(
            refusal(&SEQUENCE, [0.0; 3], [0.0; 3], &["flat 1 1 1 1 2 2"])
                .unwrap()
                .contains("does not read")
        );
    }

    #[test]
    fn a_box_is_read_with_its_corners_in_any_order_and_a_wrong_one_is_not() {
        let b = KeepOut::parse("vise 20 20 30 10 10 -5").unwrap();
        assert_eq!((b.min, b.max), ([10.0, 10.0, -5.0], [20.0, 20.0, 30.0]));
        for bad in [
            "",
            "clamp 1 2 3 4 5",
            "clamp 1 2 3 4 5 6 7",
            "clamp 1 2 3 4 5 NaN",
            "clamp 1 2 3 1 5 6",
            "bad/name 1 2 3 4 5 6",
        ] {
            assert!(KeepOut::parse(bad).is_none(), "{bad}");
        }
    }
}
