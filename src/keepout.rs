// =============================================================================
// EH3D-SERVER - src/keepout.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Keep-out boxes: the places of the table where the tool must not go (a clamp, a vise, a fixture), and the look at the way back of a G-code job
//! that goes on after a stop. A machine has its own (set by an administrator) and a G-code job may bring more (the ones of the program that sends
//! it): both are tested, so a job can add places to keep out of and never take one of the machine away. The boxes are written like the `keepout` lines of EH3D-PHOENIX-CNC: `name x0 y0 z0 x1 y1 z1`, in mm of the
//! coordinates of the machine. Only the straight moves of the sequence that takes the tool back are tested; the program itself is not.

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

#[cfg(test)]
mod tests {
    use super::*;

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
