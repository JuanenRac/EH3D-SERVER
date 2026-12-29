// =============================================================================
// EH3D-SERVER - src/laser_shape.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The width of the beam (the kerf) of a cut and the lines that fill the closed shapes of an engraving (the hatch) of a vector job. Only `laser_vector_shape` in
//! `server.cfg` (off by default) lets a vector job ask for them.
//!
//! They change where the head goes and nothing else: the power and the speed are the ones of the operation and the program that is written goes through the same reading
//! as any other (the power limit, the feed limit, the bed). What is asked for and cannot be done is refused and never left out in silence. A sub-layer is not a member of
//! its own: it is one more operation on the same layer.
//!
//! The members: on a cut, `kerf_mm` (above 0, up to 5) and `kerf_side` (`auto`, the default: outwards, and inwards on a contour inside another; `inside`, `outside` or
//! `none`). On an engraving, `hatch_spacing_mm` (0.02 to 10), `hatch_angle_deg` (-360 to 360, 0 by default), `hatch_cross` (false by default) and `overscan_mm`
//! (0 to 50, the run with the laser off before and after each line, 0 by default). Tried on the simulator only; nothing here was tried on a machine.

use eh3d_geometry::offset::{offset, OffsetOptions};
use eh3d_geometry::polygon::{signed_area, Containment, Region};
use serde_json::Value;

use crate::laser::LaserError;

type Pt = (f64, f64);

/// The members of an operation that this module takes (and that the server refuses while `laser_vector_shape` is off).
pub const MEMBERS: [&str; 6] = [
    "kerf_mm",
    "kerf_side",
    "hatch_spacing_mm",
    "hatch_angle_deg",
    "hatch_cross",
    "overscan_mm",
];

/// The most closed contours one operation may move for the kerf, the most points of one of them and of all of them in a job.
pub const MAX_KERF_CONTOURS: usize = 500;
pub const MAX_KERF_POINTS: usize = 2_000;
pub const MAX_KERF_JOB_POINTS: usize = 20_000;
/// The most lines of one set of a hatch and the most places where its lines may cross the edges of the shapes.
pub const MAX_HATCH_LINES: usize = 20_000;
pub const MAX_HATCH_CROSSINGS: usize = 200_000;
/// How far a round corner of a moved contour may be from the true arc (mm).
const TOLERANCE_MM: f64 = 0.01;

/// To which side of its contour the beam of a cut goes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Auto,
    Inside,
    Outside,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Kerf {
    pub mm: f64,
    pub side: Side,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hatch {
    pub spacing: f64,
    pub angle: f64,
    pub cross: bool,
    pub overscan: f64,
}

/// What an operation asks.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Shape {
    pub kerf: Option<Kerf>,
    pub hatch: Option<Hatch>,
}

fn refuse(detail: impl Into<String>) -> LaserError {
    LaserError {
        code: "bad_operation",
        detail: detail.into(),
    }
}

fn too_big(detail: impl Into<String>) -> LaserError {
    LaserError {
        code: "too_big",
        detail: detail.into(),
    }
}

/// A member that is a number inside `low` to `high`; absent or `null` is `default`.
fn number(op: &Value, name: &str, default: f64, low: f64, high: f64) -> Result<f64, LaserError> {
    match op.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && (low..=high).contains(n))
            .ok_or_else(|| refuse(format!("{name} is a number from {low} to {high}"))),
    }
}

impl Shape {
    /// What an operation asks of a kerf and of a hatch. `cut` says whether its mode is `cut`.
    pub fn of(op: &Value, cut: bool) -> Result<Shape, LaserError> {
        let kerf_mm = number(op, "kerf_mm", 0.0, 0.0, 5.0)?;
        let side = match op.get("kerf_side") {
            None | Some(Value::Null) => Some(Side::Auto),
            Some(v) => match v.as_str() {
                Some("auto") => Some(Side::Auto),
                Some("inside") => Some(Side::Inside),
                Some("outside") => Some(Side::Outside),
                Some("none") => None,
                _ => return Err(refuse("kerf_side is auto, inside, outside or none")),
            },
        };
        let spacing = number(op, "hatch_spacing_mm", 0.0, 0.0, 10.0)?;
        let angle = number(op, "hatch_angle_deg", 0.0, -360.0, 360.0)?;
        let overscan = number(op, "overscan_mm", 0.0, 0.0, 50.0)?;
        let cross = match op.get("hatch_cross") {
            None | Some(Value::Null) => false,
            Some(v) => v
                .as_bool()
                .ok_or_else(|| refuse("hatch_cross is true or false"))?,
        };
        let kerf = side
            .filter(|_| kerf_mm > 0.0)
            .map(|side| Kerf { mm: kerf_mm, side });
        if kerf.is_some() && !cut {
            return Err(refuse("kerf_mm is for an operation with mode `cut`"));
        }
        if spacing > 0.0 && cut {
            return Err(refuse("a hatch is for an operation with mode `engrave`"));
        }
        if spacing > 0.0 && spacing < 0.02 {
            return Err(refuse("hatch_spacing_mm is from 0.02 to 10"));
        }
        if spacing == 0.0 && (cross || overscan > 0.0) {
            return Err(refuse(
                "hatch_cross and overscan_mm need hatch_spacing_mm in the operation",
            ));
        }
        let hatch = (spacing > 0.0).then_some(Hatch {
            spacing,
            angle,
            cross,
            overscan,
        });
        Ok(Shape { kerf, hatch })
    }
}

/// The ring without repeated points and without its closing point, counterclockwise.
fn ring_of(points: &[Pt]) -> Vec<Pt> {
    let same = |a: Pt, b: Pt| (a.0 - b.0).hypot(a.1 - b.1) <= 1e-9;
    let mut ring: Vec<Pt> = Vec::with_capacity(points.len());
    for &p in points {
        if ring.last().is_none_or(|&l| !same(l, p)) {
            ring.push(p);
        }
    }
    while ring.len() > 1 && same(ring[0], ring[ring.len() - 1]) {
        ring.pop();
    }
    if signed_area(&ring) < 0.0 {
        ring.reverse();
    }
    ring
}

/// Each closed contour of an operation moved by half the width of the beam: for each, the rings that are cut in its place. A contour inside an odd number of the others is a
/// hole, which `auto` moves inwards. A contour too small or too narrow for the beam refuses the job. `spent` counts the points of the job.
pub fn compensate(
    contours: &[Vec<Pt>],
    kerf: Kerf,
    spent: &mut usize,
) -> Result<Vec<Vec<Vec<Pt>>>, LaserError> {
    if contours.len() > MAX_KERF_CONTOURS {
        return Err(too_big(format!(
            "the kerf is applied to {MAX_KERF_CONTOURS} contours of an operation at the most"
        )));
    }
    let rings: Vec<Vec<Pt>> = contours.iter().map(|c| ring_of(c)).collect();
    for ring in &rings {
        *spent += ring.len();
        if ring.len() > MAX_KERF_POINTS || *spent > MAX_KERF_JOB_POINTS {
            return Err(too_big(format!(
                "the kerf is applied to contours of {MAX_KERF_POINTS} points at the most, {MAX_KERF_JOB_POINTS} in a job"
            )));
        }
        if ring.len() < 3 || signed_area(ring).abs() <= 1e-9 {
            return Err(refuse("the kerf needs closed contours with an area"));
        }
    }
    let regions: Vec<Region> = rings.iter().map(|r| Region::from_ring(r.clone())).collect();
    let hole = |i: usize| {
        let inside = regions
            .iter()
            .enumerate()
            .filter(|&(j, other)| {
                j != i
                    && rings[i]
                        .iter()
                        .take(8)
                        .map(|&p| other.contains(p))
                        .find(|c| *c != Containment::Boundary)
                        == Some(Containment::Inside)
            })
            .count();
        inside % 2 == 1
    };
    let options = OffsetOptions {
        tolerance: TOLERANCE_MM,
        ..OffsetOptions::default()
    };
    let mut moved = Vec::with_capacity(rings.len());
    for (i, region) in regions.iter().enumerate() {
        let half = kerf.mm / 2.0;
        let by = match kerf.side {
            Side::Inside => -half,
            Side::Outside => half,
            Side::Auto if hole(i) => -half,
            Side::Auto => half,
        };
        let out = offset(region, by, &options)
            .map_err(|e| refuse(format!("the kerf of a contour cannot be worked out: {e}")))?;
        let lines: Vec<Vec<Pt>> = out
            .rings
            .into_iter()
            .filter(|r| r.len() >= 3 && signed_area(r) > 0.0)
            .collect();
        if lines.is_empty() {
            return Err(refuse(
                "a contour is too small or too narrow for the width of the beam (kerf_mm)",
            ));
        }
        moved.push(lines);
    }
    Ok(moved)
}

/// The lines that fill closed shapes: lines `spacing` apart at `angle_deg`, the first half a spacing inside the box of the shapes, cut by the even-odd rule so that a shape
/// inside another is a hole. Each line is a list of runs `(from, to)` in the direction of the angle. It is the fill of PHOENIX-LASER.
pub fn hatch_lines(
    rings: &[Vec<Pt>],
    angle_deg: f64,
    spacing: f64,
) -> Result<Vec<Vec<(Pt, Pt)>>, LaserError> {
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    // the shapes turned by -angle: the lines are then horizontal
    let turned: Vec<Vec<Pt>> = rings
        .iter()
        .filter(|r| r.len() >= 3)
        .map(|r| {
            r.iter()
                .map(|&(x, y)| (x * cos + y * sin, -x * sin + y * cos))
                .collect()
        })
        .collect();
    let (mut low, mut high) = (f64::INFINITY, f64::NEG_INFINITY);
    for &(_, y) in turned.iter().flatten() {
        low = low.min(y);
        high = high.max(y);
    }
    if turned.is_empty() {
        return Ok(Vec::new());
    }
    let count = ((high - low) / spacing).ceil();
    if !count.is_finite() || count > MAX_HATCH_LINES as f64 {
        return Err(too_big(format!(
            "the hatch would have more than {MAX_HATCH_LINES} lines: use a wider hatch_spacing_mm"
        )));
    }
    let count = count as usize;
    let y_of = |k: usize| low + spacing * (k as f64 + 0.5);
    let mut cross: Vec<Vec<f64>> = vec![Vec::new(); count];
    let mut crossings = 0usize;
    for ring in &turned {
        for i in 0..ring.len() {
            let (a, b) = (ring[i], ring[(i + 1) % ring.len()]);
            if a.1 == b.1 {
                continue;
            }
            let (bottom, top) = if a.1 < b.1 { (a, b) } else { (b, a) };
            // the lines y_k with bottom <= y_k < top, decided with the same numbers the lines are made with
            let mut k = ((bottom.1 - low) / spacing - 0.5).ceil().max(0.0) as usize;
            while k > 0 && y_of(k - 1) >= bottom.1 {
                k -= 1;
            }
            while k < count && y_of(k) < bottom.1 {
                k += 1;
            }
            while k < count && y_of(k) < top.1 {
                let f = (y_of(k) - bottom.1) / (top.1 - bottom.1);
                cross[k].push(bottom.0 + (top.0 - bottom.0) * f);
                crossings += 1;
                if crossings > MAX_HATCH_CROSSINGS {
                    return Err(too_big(
                        "the hatch crosses the shapes too many times: use a wider hatch_spacing_mm",
                    ));
                }
                k += 1;
            }
        }
    }
    let mut lines = Vec::new();
    for (k, xs) in cross.iter_mut().enumerate() {
        xs.sort_by(f64::total_cmp);
        let y = y_of(k);
        let back = |x: f64| (x * cos - y * sin, x * sin + y * cos);
        let runs: Vec<(Pt, Pt)> = xs
            .chunks(2)
            .filter(|c| c.len() == 2 && c[1] - c[0] > 1e-9)
            .map(|c| (back(c[0]), back(c[1])))
            .collect();
        if !runs.is_empty() {
            lines.push(runs);
        }
    }
    Ok(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn square(x: f64, side: f64) -> Vec<Pt> {
        vec![(x, x), (x + side, x), (x + side, x + side), (x, x + side)]
    }

    fn width(ring: &[Pt]) -> f64 {
        let low = ring.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
        let high = ring.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
        high - low
    }

    #[test]
    fn the_members_are_read_and_the_wrong_ones_refused() {
        let none = Shape::of(&json!({"mode": "cut", "kerf_mm": 0}), true).unwrap();
        assert_eq!(none, Shape::default());
        let kerf = Shape::of(&json!({"kerf_mm": 0.2, "kerf_side": "inside"}), true).unwrap();
        assert_eq!(kerf.kerf.map(|k| (k.mm, k.side)), Some((0.2, Side::Inside)));
        let off = Shape::of(&json!({"kerf_mm": 0.2, "kerf_side": "none"}), true).unwrap();
        assert_eq!(off.kerf, None);
        let fill = Shape::of(
            &json!({"hatch_spacing_mm": 0.1, "hatch_cross": true}),
            false,
        )
        .unwrap()
        .hatch
        .unwrap();
        assert_eq!((fill.spacing, fill.angle, fill.cross), (0.1, 0.0, true));
        for (bad, cut) in [
            (json!({"kerf_mm": 0.2}), false),
            (json!({"kerf_mm": 6}), true),
            (json!({"kerf_mm": -0.1}), true),
            (json!({"kerf_mm": "0.1"}), true),
            (json!({"kerf_mm": 0.2, "kerf_side": "left"}), true),
            (json!({"hatch_spacing_mm": 0.1}), true),
            (json!({"hatch_spacing_mm": 0.001}), false),
            (json!({"hatch_spacing_mm": 11}), false),
            (json!({"hatch_cross": true}), false),
            (json!({"overscan_mm": 2}), false),
            (json!({"hatch_spacing_mm": 1, "overscan_mm": 51}), false),
        ] {
            assert!(Shape::of(&bad, cut).is_err(), "{bad} {cut}");
        }
    }

    #[test]
    fn a_hole_goes_inwards_and_the_outline_outwards() {
        let kerf = Kerf {
            mm: 1.0,
            side: Side::Auto,
        };
        let mut spent = 0;
        let moved = compensate(&[square(0.0, 40.0), square(10.0, 10.0)], kerf, &mut spent).unwrap();
        assert!((width(&moved[0][0]) - 41.0).abs() < 0.03);
        assert!((width(&moved[1][0]) - 9.0).abs() < 0.03);
        assert_eq!(spent, 8);
    }

    #[test]
    fn a_contour_the_beam_cannot_cut_is_refused() {
        let kerf = Kerf {
            mm: 4.0,
            side: Side::Inside,
        };
        let e = compensate(&[square(0.0, 3.0)], kerf, &mut 0).unwrap_err();
        assert_eq!(e.code, "bad_operation");
    }

    #[test]
    fn the_hatch_leaves_a_hole_empty() {
        let lines = hatch_lines(&[square(0.0, 10.0), square(4.0, 2.0)], 0.0, 1.0).unwrap();
        assert_eq!(lines.len(), 10);
        assert_eq!(lines[0].len(), 1);
        // the lines at y = 4.5 and 5.5 go round the hole
        assert_eq!(lines[4].len(), 2);
        assert_eq!(lines[5].len(), 2);
        let e = hatch_lines(&[square(0.0, 1000.0)], 0.0, 0.02).unwrap_err();
        assert_eq!(e.code, "too_big");
    }
}
