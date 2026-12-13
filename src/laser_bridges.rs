// =============================================================================
// EH3D-SERVER - src/laser_bridges.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The bridges that a cut of a vector job leaves whole: tabs (a closed path is cut in pieces with short places left uncut so that the part does not fall) and a perforation
//! (a path is cut in dashes with a bridge after each one). Only `laser_vector_bridges` in `server.cfg` (off by default) lets a vector job ask for them.
//!
//! A bridge only takes burning away: the pieces are parts of the path of the drawing, the power and the feed of the operation are the ones it has and the program that is
//! written from them goes through the same reading as any other (the power limit, the feed limit, the bed). What is asked for and cannot be done is refused and never
//! left out in silence: tabs or a perforation on an engraving, both on one operation, a closed path too short for its tabs or for one dash and one bridge. The one thing that
//! is not refused is a tab asked of an OPEN path, which a tab cannot hold: it is cut whole and counted in the `bridges` of the view of the job.
//!
//! The members an operation takes: `tabs` (0 to 100), `tab_width_mm` (0.1 to 100, 1 by default), `perf_cut_mm` and `perf_gap_mm` (0.1 to 100 each, both or none).
//! Tried on the simulator only; nothing here was tried on a machine.

use serde_json::Value;

use crate::laser::LaserError;

type Pt = (f64, f64);

/// The members of an operation that this module takes (and that the server refuses while `laser_vector_bridges` is off).
pub const MEMBERS: [&str; 4] = ["tabs", "tab_width_mm", "perf_cut_mm", "perf_gap_mm"];

/// The most pieces one path may be cut into.
pub const MAX_PIECES: usize = 50_000;
/// The least a tab, a dash or a bridge may measure (mm), and the most.
const LEAST_MM: f64 = 0.1;
const MOST_MM: f64 = 100.0;
/// A piece shorter than this (mm) is the rounding of the end of a path and is not burnt.
const MIN_PIECE_MM: f64 = 0.01;
/// The width of a tab when the operation does not say (mm).
const DEFAULT_TAB_MM: f64 = 1.0;

/// What an operation asks of a cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spec {
    /// How many tabs a closed path has (0 for none).
    pub tabs: u32,
    pub tab_width: f64,
    /// The length that is burnt and the bridge that is left after it (mm); both 0 for no perforation.
    pub perf_cut: f64,
    pub perf_gap: f64,
}

/// A part of a path that is burnt in one go.
#[derive(Debug, Clone, PartialEq)]
pub struct Piece {
    pub points: Vec<Pt>,
    /// The piece ends where it starts: the program comes back to its first point.
    pub closed: bool,
}

fn refuse(detail: impl Into<String>) -> LaserError {
    LaserError {
        code: "bad_operation",
        detail: detail.into(),
    }
}

/// A member in mm: absent or `null` is `default`; anything else is a finite number from 0 to the most.
fn millimetres(op: &Value, name: &str, default: f64) -> Result<f64, LaserError> {
    match op.get(name) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => v
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=MOST_MM).contains(n))
            .ok_or_else(|| refuse(format!("{name} is a number of mm from 0 to {MOST_MM}"))),
    }
}

impl Spec {
    /// What an operation asks: `None` when it asks for no bridge. `cut` says whether its mode is `cut`.
    pub fn of(op: &Value, cut: bool) -> Result<Option<Spec>, LaserError> {
        let tabs = match op.get("tabs") {
            None | Some(Value::Null) => 0,
            Some(v) => v
                .as_f64()
                .filter(|n| n.fract() == 0.0 && (0.0..=100.0).contains(n))
                .ok_or_else(|| refuse("tabs is a whole number from 0 to 100"))?
                as u32,
        };
        let tab_width = millimetres(op, "tab_width_mm", DEFAULT_TAB_MM)?;
        let perf_cut = millimetres(op, "perf_cut_mm", 0.0)?;
        let perf_gap = millimetres(op, "perf_gap_mm", 0.0)?;
        let perforated = perf_cut > 0.0 || perf_gap > 0.0;
        if tabs == 0 && !perforated {
            return Ok(None);
        }
        if !cut {
            return Err(refuse(
                "tabs and a perforation are for an operation with mode `cut`",
            ));
        }
        if tabs > 0 && perforated {
            return Err(refuse("an operation has tabs or a perforation, not both"));
        }
        if tabs > 0 && tab_width < LEAST_MM {
            return Err(refuse(
                "tab_width_mm is from 0.1 to 100 when there are tabs",
            ));
        }
        if perforated && (perf_cut < LEAST_MM || perf_gap < LEAST_MM) {
            return Err(refuse(
                "a perforation needs perf_cut_mm and perf_gap_mm, from 0.1 to 100 mm each",
            ));
        }
        Ok(Some(Spec {
            tabs,
            tab_width,
            perf_cut,
            perf_gap,
        }))
    }

    /// Whether a path is cut in pieces by this spec: a perforation takes any path, tabs only a closed one.
    pub fn takes(&self, closed: bool) -> bool {
        self.tabs == 0 || closed
    }
}

fn dist(a: Pt, b: Pt) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The length along the path up to each of its points.
fn lengths(pts: &[Pt]) -> Vec<f64> {
    let mut cum = Vec::with_capacity(pts.len());
    cum.push(0.0);
    for w in pts.windows(2) {
        let before = cum[cum.len() - 1];
        cum.push(before + dist(w[0], w[1]));
    }
    cum
}

/// The point at the length `t` along a path and the index of the segment it is on. The path has two points or more.
fn at_length(pts: &[Pt], cum: &[f64], t: f64) -> (Pt, usize) {
    let last = pts.len() - 1;
    let mut k = 0;
    while k + 1 < last && cum[k + 1] <= t {
        k += 1;
    }
    let seg = cum[k + 1] - cum[k];
    let f = if seg > 0.0 {
        ((t - cum[k]) / seg).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (
        (
            pts[k].0 + (pts[k + 1].0 - pts[k].0) * f,
            pts[k].1 + (pts[k + 1].1 - pts[k].1) * f,
        ),
        k,
    )
}

/// The part of a path between two lengths, with the ends cut exactly.
fn sub_path(pts: &[Pt], cum: &[f64], t0: f64, t1: f64) -> Vec<Pt> {
    let (a, ka) = at_length(pts, cum, t0);
    let (b, kb) = at_length(pts, cum, t1);
    let mut v = vec![a];
    if ka < kb {
        v.extend_from_slice(&pts[ka + 1..=kb]);
    }
    v.push(b);
    v.dedup_by(|p, q| dist(*p, *q) <= 1e-9);
    v
}

/// The length of a piece.
fn length_of(pts: &[Pt]) -> f64 {
    pts.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// The pieces that are long enough to burn; a path that is left with none is refused.
fn burnable(parts: Vec<Vec<Pt>>) -> Result<Vec<Piece>, LaserError> {
    let pieces: Vec<Piece> = parts
        .into_iter()
        .filter(|p| p.len() >= 2 && length_of(p) >= MIN_PIECE_MM)
        .map(|points| Piece {
            points,
            closed: false,
        })
        .collect();
    if pieces.is_empty() {
        return Err(refuse("the bridges leave nothing of a path to burn"));
    }
    Ok(pieces)
}

/// The path cut as the spec asks. A closed path is given without its first point repeated. An open path with tabs is cut whole (see [`Spec::takes`]).
pub fn split(points: &[Pt], closed: bool, spec: &Spec) -> Result<Vec<Piece>, LaserError> {
    if points.len() < 2 {
        return Err(refuse("a path has two points or more"));
    }
    if spec.tabs > 0 {
        if !closed {
            return Ok(vec![Piece {
                points: points.to_vec(),
                closed: false,
            }]);
        }
        return with_tabs(points, spec.tabs, spec.tab_width);
    }
    perforate(points, closed, spec.perf_cut, spec.perf_gap)
}

/// The pieces of a closed ring when `count` tabs of `width` mm are left uncut, evenly along the ring from its first point: tab `i` is centred at `(i + 1) / (count + 1)`
/// of the length. The last piece runs through the first point of the ring.
fn with_tabs(ring: &[Pt], count: u32, width: f64) -> Result<Vec<Piece>, LaserError> {
    if ring.len() < 3 {
        return Err(refuse("tabs need a closed path of three points or more"));
    }
    let mut pts = ring.to_vec();
    pts.push(ring[0]);
    let cum = lengths(&pts);
    let total = cum[cum.len() - 1];
    let k = f64::from(count);
    if !total.is_finite() || total <= 0.0 || width >= total / (k + 1.0) || width * k > total / 2.0 {
        return Err(refuse(format!(
            "a closed path of {total:.2} mm is too short for {count} tabs of {width} mm: they would be more than half of it or touch each other"
        )));
    }
    let centre = |i: u32| total * f64::from(i + 1) / (k + 1.0);
    let mut parts: Vec<Vec<Pt>> = Vec::new();
    for i in 1..count {
        parts.push(sub_path(
            &pts,
            &cum,
            centre(i - 1) + width / 2.0,
            centre(i) - width / 2.0,
        ));
    }
    // the last piece runs through the first point of the ring
    let mut wrap = sub_path(&pts, &cum, centre(count - 1) + width / 2.0, total);
    let head = sub_path(&pts, &cum, 0.0, centre(0) - width / 2.0);
    wrap.extend(head.into_iter().skip(1));
    parts.insert(0, wrap);
    burnable(parts)
}

/// A path as the dashes of a perforation: `cut` mm burnt and then at least `gap` mm left whole. On a closed path the dashes are spread evenly round it, so that no bridge is
/// shorter than `gap`, the one at the start included.
fn perforate(path: &[Pt], closed: bool, cut: f64, gap: f64) -> Result<Vec<Piece>, LaserError> {
    let mut pts = path.to_vec();
    if closed {
        pts.push(path[0]);
    }
    let cum = lengths(&pts);
    let total = cum[cum.len() - 1];
    if !total.is_finite() || total <= 0.0 {
        return Err(refuse("a path of no length cannot be perforated"));
    }
    let period = cut + gap;
    let count = if closed {
        (total / period).floor()
    } else {
        (total / period).ceil()
    };
    if count > MAX_PIECES as f64 {
        return Err(LaserError {
            code: "too_big",
            detail: format!(
                "the perforation would take more than {MAX_PIECES} dashes: use a longer perf_cut_mm or perf_gap_mm"
            ),
        });
    }
    let count = count as usize;
    if count == 0 {
        return Err(refuse(format!(
            "a closed path of {total:.2} mm is too short for one dash of {cut} mm and one bridge of {gap} mm"
        )));
    }
    let step = if closed { total / count as f64 } else { period };
    let parts: Vec<Vec<Pt>> = (0..count)
        .map(|i| {
            let from = i as f64 * step;
            sub_path(&pts, &cum, from, (from + cut).min(total))
        })
        .collect();
    burnable(parts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn square(side: f64) -> Vec<Pt> {
        vec![(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
    }

    fn burnt(pieces: &[Piece]) -> f64 {
        pieces.iter().map(|p| length_of(&p.points)).sum()
    }

    fn tabs(count: u32, width: f64) -> Spec {
        Spec {
            tabs: count,
            tab_width: width,
            perf_cut: 0.0,
            perf_gap: 0.0,
        }
    }

    fn dashes(cut: f64, gap: f64) -> Spec {
        Spec {
            tabs: 0,
            tab_width: 1.0,
            perf_cut: cut,
            perf_gap: gap,
        }
    }

    #[test]
    fn tabs_take_their_width_out_of_a_closed_path_and_leave_it_in_pieces() {
        let two = split(&square(100.0), true, &tabs(2, 4.0)).unwrap();
        assert_eq!(two.len(), 2);
        assert!((burnt(&two) - 392.0).abs() < 1e-6, "{}", burnt(&two));
        assert!(two.iter().all(|p| !p.closed && p.points.len() >= 2));
        // one tab: one piece that runs through the first point of the ring
        let one = split(&square(100.0), true, &tabs(1, 10.0)).unwrap();
        assert_eq!(one.len(), 1);
        assert!((burnt(&one) - 390.0).abs() < 1e-6, "{}", burnt(&one));
        assert!(one[0].points.contains(&(0.0, 0.0)));
        let ten = split(&square(100.0), true, &tabs(10, 2.0)).unwrap();
        assert_eq!(ten.len(), 10);
        assert!((burnt(&ten) - 380.0).abs() < 1e-6);
    }

    #[test]
    fn tabs_that_do_not_fit_are_refused_and_an_open_path_is_cut_whole() {
        // 8 mm of ring, three tabs of 2 mm: the tab is not shorter than the space between the centres
        let tiny = square(2.0);
        let e = split(&tiny, true, &tabs(3, 2.0)).unwrap_err();
        assert_eq!(e.code, "bad_operation");
        assert!(e.detail.contains("too short"), "{}", e.detail);
        // more than half of the ring would be tabs
        assert!(split(&square(100.0), true, &tabs(3, 70.0)).is_err());
        // a ring with two points cannot have tabs
        assert!(split(&[(0.0, 0.0), (5.0, 0.0)], true, &tabs(1, 1.0)).is_err());
        // an open path is cut whole: the tabs have nothing to hold
        let line = vec![(0.0, 0.0), (50.0, 0.0), (50.0, 20.0)];
        let whole = split(&line, false, &tabs(2, 3.0)).unwrap();
        assert_eq!(whole.len(), 1);
        assert_eq!(whole[0].points, line);
        assert!(!tabs(2, 3.0).takes(false) && tabs(2, 3.0).takes(true));
        assert!(dashes(2.0, 2.0).takes(false));
    }

    #[test]
    fn a_perforation_cuts_dashes_and_leaves_a_bridge_after_each() {
        let line = vec![(0.0, 0.0), (100.0, 0.0)];
        let open = split(&line, false, &dashes(4.0, 6.0)).unwrap();
        assert_eq!(open.len(), 10);
        assert!((burnt(&open) - 40.0).abs() < 1e-6, "{}", burnt(&open));
        assert!((open[0].points[0].0 - 0.0).abs() < 1e-9);
        assert!((open[0].points[1].0 - 4.0).abs() < 1e-9);
        assert!((open[9].points[0].0 - 90.0).abs() < 1e-9);
        assert!((open[9].points[1].0 - 94.0).abs() < 1e-9);
        // a closed path has its dashes spread evenly: 400 mm in 10 mm periods
        let ring = split(&square(100.0), true, &dashes(4.0, 6.0)).unwrap();
        assert_eq!(ring.len(), 40);
        assert!((burnt(&ring) - 160.0).abs() < 1e-6, "{}", burnt(&ring));
    }

    #[test]
    fn what_a_perforation_cannot_do_is_refused_and_a_crumb_at_the_end_is_not_burnt() {
        // 8 mm of ring cannot hold a dash of 5 and a bridge of 5
        assert!(split(&square(2.0), true, &dashes(5.0, 5.0)).is_err());
        // a path with no length
        assert!(split(&[(1.0, 1.0), (1.0, 1.0)], false, &dashes(1.0, 1.0)).is_err());
        // too many dashes
        let long = vec![(0.0, 0.0), (1.0e6, 0.0)];
        assert_eq!(
            split(&long, false, &dashes(0.1, 0.1)).unwrap_err().code,
            "too_big"
        );
        // 100.005 mm in periods of 10: the eleventh dash would be 0.005 mm long
        let crumb = split(&[(0.0, 0.0), (100.005, 0.0)], false, &dashes(4.0, 6.0)).unwrap();
        assert_eq!(crumb.len(), 10);
        assert!(split(&[(0.0, 0.0)], false, &dashes(1.0, 1.0)).is_err());
    }

    #[test]
    fn the_members_of_an_operation_are_read_and_the_wrong_ones_refused() {
        let none = json!({"layer": "a", "mode": "cut", "tabs": 0, "perf_cut_mm": 0});
        assert_eq!(Spec::of(&none, true).unwrap(), None);
        // nothing is asked of an engraving that has no bridge
        assert_eq!(Spec::of(&json!({"mode": "engrave"}), false).unwrap(), None);
        let two = Spec::of(&json!({"tabs": 2}), true).unwrap().unwrap();
        assert_eq!((two.tabs, two.tab_width), (2, 1.0));
        let wide = Spec::of(&json!({"tabs": 3.0, "tab_width_mm": 2.5}), true)
            .unwrap()
            .unwrap();
        assert_eq!((wide.tabs, wide.tab_width), (3, 2.5));
        let perf = Spec::of(&json!({"perf_cut_mm": 3, "perf_gap_mm": 1}), true)
            .unwrap()
            .unwrap();
        assert_eq!((perf.perf_cut, perf.perf_gap, perf.tabs), (3.0, 1.0, 0));
        for (bad, cut) in [
            (json!({"tabs": 2}), false),
            (json!({"perf_cut_mm": 3, "perf_gap_mm": 1}), false),
            (json!({"tabs": 2, "perf_cut_mm": 3, "perf_gap_mm": 1}), true),
            (json!({"tabs": 101}), true),
            (json!({"tabs": 1.5}), true),
            (json!({"tabs": -1}), true),
            (json!({"tabs": "2"}), true),
            (json!({"tabs": 2, "tab_width_mm": 0}), true),
            (json!({"tabs": 2, "tab_width_mm": 101}), true),
            (json!({"tabs": 2, "tab_width_mm": "x"}), true),
            (json!({"perf_cut_mm": 3}), true),
            (json!({"perf_gap_mm": 3}), true),
            (json!({"perf_cut_mm": 0.05, "perf_gap_mm": 3}), true),
            (json!({"perf_cut_mm": 3, "perf_gap_mm": 200}), true),
        ] {
            let e = Spec::of(&bad, cut).unwrap_err();
            assert_eq!(e.code, "bad_operation", "{bad} {cut}");
        }
    }

    #[test]
    fn the_pieces_lie_on_the_path_and_never_burn_more_than_it_has() {
        // every point of every piece is on the outline of the square
        let side = 60.0;
        let on_outline = |p: Pt| {
            let (x, y) = p;
            let edge = |v: f64| v.abs() < 1e-6 || (v - side).abs() < 1e-6;
            (edge(x) && (-1e-6..=side + 1e-6).contains(&y))
                || (edge(y) && (-1e-6..=side + 1e-6).contains(&x))
        };
        for spec in [tabs(4, 3.0), dashes(5.0, 5.0), dashes(0.5, 0.5)] {
            let pieces = split(&square(side), true, &spec).unwrap();
            assert!(pieces
                .iter()
                .all(|p| p.points.iter().all(|q| on_outline(*q))));
            assert!(burnt(&pieces) < 4.0 * side, "{spec:?}");
        }
    }
}
