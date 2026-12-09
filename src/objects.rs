// =============================================================================
// EH3D-SERVER - src/objects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The settings of one object of a laser job: which objects a drawing has, and whether a list of overrides (`power`, `speed`, `passes`, `mode`, `layer` of one object) is inside
//! the rules. The words, the keys and the codes are those of the contract of EH3D-PHOENIX-LASER (`docs/objects-contract.md` there), so that a client written from one is
//! right for the other.
//!
//! An object is a path of a vector job (`{layer, points, closed}`); a path may carry `id`, `name` and `part`. Its identity is the `id` cleaned (letters, figures, `_`, `-` and
//! `.`; anything else becomes `_`; at most 64 characters) or `s` and its place when it has none; an identity that two objects would share gets `~2`, `~3`; a path with `part`
//! above 0 is one more stroke of the last object with the same `id`. The rules are here; the program of a vector job applies what they let through (`src/laser.rs`).

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::laser::{LaserConfig, OverLimit};
use crate::plugins::PluginError;

/// The most overrides of a job (a request may lower it, never raise it).
pub const MAX_OVERRIDES: usize = 1_000;
/// The longest identity of an object (letters, figures, `_`, `-`, `.` and `~`).
pub const MAX_ID_CHARS: usize = 70;
/// The longest identity that a name is cleaned to (the rest is for `~2`, `~3`).
const CLEAN_ID_CHARS: usize = 64;
/// The longest name of a layer.
pub const MAX_LAYER_CHARS: usize = 64;
/// The most passes an override may ask for at all.
pub const MAX_PASSES: u64 = 1_000;
/// The most passes that a vector job of this server takes (`passes` of an operation).
pub const MACHINE_MAX_PASSES: u64 = 100;
/// The range of the speed of an override, in mm/min.
pub const SPEED_RANGE: (f64, f64) = (1.0, 30_000.0);
/// The most paths a job may have to list its objects.
pub const MAX_PATHS: usize = 100_000;
/// The slack in the comparison of two numbers.
const EPS: f64 = 1e-9;

/// The file of objects is larger than the limit or has more lines than allowed.
pub const CODE_TOO_LARGE: &str = "PHOENIX-LASER-OBJ-TOO-LARGE";
/// A line or a section is not written as it should be.
pub const CODE_SYNTAX: &str = "PHOENIX-LASER-OBJ-SYNTAX";
/// The identity of an object is not valid.
pub const CODE_BAD_ID: &str = "PHOENIX-LASER-OBJ-BAD-ID";
/// A key that an override does not have.
pub const CODE_BAD_KEY: &str = "PHOENIX-LASER-OBJ-BAD-KEY";
/// A value that is not a number, a mode or a name, or is out of its range.
pub const CODE_BAD_VALUE: &str = "PHOENIX-LASER-OBJ-BAD-VALUE";
/// The same object is described twice.
pub const CODE_DUPLICATE: &str = "PHOENIX-LASER-OBJ-DUPLICATE";
/// More overrides than `max_overrides`.
pub const CODE_TOO_MANY: &str = "PHOENIX-LASER-OBJ-TOO-MANY";
/// An object that changes nothing.
pub const CODE_EMPTY: &str = "PHOENIX-LASER-OBJ-EMPTY";
/// No object of the drawing has that identity.
pub const CODE_UNKNOWN_ID: &str = "PHOENIX-LASER-OBJ-UNKNOWN-ID";
/// The layer an object is moved to is not one of the job.
pub const CODE_UNKNOWN_LAYER: &str = "PHOENIX-LASER-OBJ-UNKNOWN-LAYER";
/// The power is over the one of the layer (or of the machine).
pub const CODE_POWER_ABOVE_LAYER: &str = "PHOENIX-LASER-OBJ-POWER-ABOVE-LAYER";
/// The speed is under the one of the layer.
pub const CODE_SPEED_BELOW_LAYER: &str = "PHOENIX-LASER-OBJ-SPEED-BELOW-LAYER";
/// The speed is over the limit of the machine.
pub const CODE_SPEED_OVER_LIMIT: &str = "PHOENIX-LASER-OBJ-SPEED-OVER-LIMIT";
/// The passes are more than the machine allows.
pub const CODE_PASSES_OVER_LIMIT: &str = "PHOENIX-LASER-OBJ-PASSES-OVER-LIMIT";
/// The settings that result are not valid or are over a limit; never brought back to the limit.
pub const CODE_OVER_LIMIT: &str = "PHOENIX-LASER-OBJ-OVER-LIMIT";

/// Every code of the contract.
pub const CODES: [&str; 15] = [
    CODE_TOO_LARGE,
    CODE_SYNTAX,
    CODE_BAD_ID,
    CODE_BAD_KEY,
    CODE_BAD_VALUE,
    CODE_DUPLICATE,
    CODE_TOO_MANY,
    CODE_EMPTY,
    CODE_UNKNOWN_ID,
    CODE_UNKNOWN_LAYER,
    CODE_POWER_ABOVE_LAYER,
    CODE_SPEED_BELOW_LAYER,
    CODE_SPEED_OVER_LIMIT,
    CODE_PASSES_OVER_LIMIT,
    CODE_OVER_LIMIT,
];

/// A rule that an override breaks: the code of the contract, the object it failed for and what is wrong.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectError {
    pub code: &'static str,
    pub object: Option<String>,
    pub detail: String,
}

impl ObjectError {
    fn new(code: &'static str, object: Option<&str>, detail: impl Into<String>) -> ObjectError {
        ObjectError {
            code,
            object: object.map(str::to_string),
            detail: detail.into(),
        }
    }

    /// The text of the refusal: the code first, then what is wrong (it names the object).
    pub fn message(&self) -> String {
        format!("{}: {}", self.code, self.detail)
    }
}

impl From<ObjectError> for PluginError {
    fn from(e: ObjectError) -> PluginError {
        PluginError::Coded("bad_objects", e.message())
    }
}

/// What is done with a value that the rules do not allow.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OnExcess {
    Reject,
    Clamp,
}

impl OnExcess {
    pub fn word(self) -> &'static str {
        match self {
            OnExcess::Reject => "reject",
            OnExcess::Clamp => "clamp",
        }
    }
}

/// What a job changes for one object. A key that is `None` leaves what the layer says.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Override {
    pub id: String,
    pub power: Option<f64>,
    pub speed: Option<f64>,
    pub passes: Option<u64>,
    pub mode: Option<&'static str>,
    pub layer: Option<String>,
}

impl Override {
    fn is_empty(&self) -> bool {
        self.power.is_none()
            && self.speed.is_none()
            && self.passes.is_none()
            && self.mode.is_none()
            && self.layer.is_none()
    }

    /// The override as a client sends it: only the keys that are given.
    pub fn to_json(&self) -> Value {
        let mut m = Map::new();
        m.insert("id".to_string(), json!(self.id));
        if let Some(v) = self.power {
            m.insert("power".to_string(), json!(v));
        }
        if let Some(v) = self.speed {
            m.insert("speed".to_string(), json!(v));
        }
        if let Some(v) = self.passes {
            m.insert("passes".to_string(), json!(v));
        }
        if let Some(v) = self.mode {
            m.insert("mode".to_string(), json!(v));
        }
        if let Some(v) = &self.layer {
            m.insert("layer".to_string(), json!(v));
        }
        Value::Object(m)
    }
}

/// The overrides of a request and how an excess is dealt with.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub overrides: Vec<Override>,
    pub on_excess: OnExcess,
    pub max_overrides: usize,
}

/// An object of a drawing, for the lists of the clients.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectInfo {
    pub id: String,
    pub name: String,
    /// The layer of its first stroke, in lower case.
    pub layer: String,
    pub strokes: usize,
    pub length_mm: f64,
}

impl ObjectInfo {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "name": self.name,
            "layer": self.layer,
            "strokes": self.strokes,
            "length_mm": self.length_mm,
        })
    }
}

/// What the operations of a job say about a layer: the power and the speed that an object of it is held to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerParams {
    pub power_pct: f64,
    pub speed: f64,
}

/// The limits of the machine that every override is checked against.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Limits {
    pub max_power_pct: f64,
    pub max_speed: f64,
    pub max_passes: u64,
    /// Whether the machine takes `on_excess = clamp` (its `over_limit` is `clamp`).
    pub may_clamp: bool,
}

impl Limits {
    pub fn of(cfg: &LaserConfig) -> Limits {
        Limits {
            max_power_pct: cfg.power_limit_pct,
            max_speed: cfg.max_feed,
            max_passes: MACHINE_MAX_PASSES,
            may_clamp: cfg.over_limit == OverLimit::Clamp,
        }
    }
}

/// A value brought back to a limit.
#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub code: &'static str,
    pub object: String,
    pub text: String,
}

impl Note {
    pub fn to_json(&self) -> Value {
        json!({"code": self.code, "object": self.object, "message": self.text})
    }
}

/// What the rules made of a list of overrides.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    /// The overrides, with the values brought back to a limit when the request said `clamp`.
    pub overrides: Vec<Override>,
    pub notes: Vec<Note>,
}

/// Whether the text is the identity of an object: 1 to 70 characters of letters, figures, `_`, `-`, `.` and `~`.
pub fn is_valid_id(id: &str) -> bool {
    let n = id.chars().count();
    (1..=MAX_ID_CHARS).contains(&n)
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '~'))
}

/// The identity a name gives: letters, figures, `_`, `-` and `.` are kept, anything else becomes `_`, at most 64 characters.
pub fn clean_id(raw: &str) -> String {
    raw.trim()
        .chars()
        .take(CLEAN_ID_CHARS)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect()
}

fn path_length(path: &Value) -> f64 {
    let points: Vec<(f64, f64)> = path
        .get("points")
        .and_then(Value::as_array)
        .map(|list| {
            list.iter()
                .filter_map(|p| {
                    let a = p.as_array()?;
                    Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?))
                })
                .filter(|(x, y)| x.is_finite() && y.is_finite())
                .collect()
        })
        .unwrap_or_default();
    let mut total: f64 = points
        .windows(2)
        .map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1))
        .sum();
    let closed = path.get("closed").and_then(Value::as_bool).unwrap_or(false);
    if closed && points.len() > 2 {
        total += points
            .first()
            .zip(points.last())
            .map_or(0.0, |(a, b)| (a.0 - b.0).hypot(a.1 - b.1));
    }
    (total * 1000.0).round() / 1000.0
}

/// The objects of the paths of a vector job, in the order they appear.
pub fn list(paths: &[Value]) -> Vec<ObjectInfo> {
    list_with_places(paths).0
}

/// [`list`], and for each path the place in that list of the object it is a stroke of.
pub fn list_with_places(paths: &[Value]) -> (Vec<ObjectInfo>, Vec<usize>) {
    let mut places: Vec<usize> = Vec::with_capacity(paths.len());
    let mut out: Vec<ObjectInfo> = Vec::new();
    let mut used: HashMap<String, usize> = HashMap::new();
    let mut last_of: HashMap<String, usize> = HashMap::new();
    for (place, path) in paths.iter().enumerate() {
        let base = path
            .get("id")
            .and_then(Value::as_str)
            .map(clean_id)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("s{}", place + 1));
        let part = path.get("part").and_then(Value::as_u64).unwrap_or(0);
        let length = path_length(path);
        if let Some(&at) = last_of.get(&base).filter(|_| part > 0) {
            places.push(at);
            out[at].strokes += 1;
            out[at].length_mm = ((out[at].length_mm + length) * 1000.0).round() / 1000.0;
            continue;
        }
        let times = used.entry(base.clone()).or_insert(0);
        *times += 1;
        let id = if *times == 1 {
            base.clone()
        } else {
            format!("{base}~{times}")
        };
        let name: String = path
            .get("name")
            .and_then(Value::as_str)
            .map(|n| n.trim().chars().take(120).collect::<String>())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| base.clone());
        let layer = path
            .get("layer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        last_of.insert(base, out.len());
        places.push(out.len());
        out.push(ObjectInfo {
            id,
            name,
            layer,
            strokes: 1,
            length_mm: length,
        });
    }
    (out, places)
}

/// The digest of the identities of a list of objects: a client that keeps overrides keeps it with them and asks again when it changes.
pub fn digest(objects: &[ObjectInfo]) -> String {
    let ids: Vec<&str> = objects.iter().map(|o| o.id.as_str()).collect();
    hex::encode(Sha256::digest(ids.join("\n").as_bytes()))
}

/// What the operations of a job say about each layer (in lower case). A layer that several operations work takes the least power and the greatest speed of them, so
/// that an object is never held to less than the strictest of them. An operation that does not read is left out: the job itself is refused for it.
pub fn layers(operations: &[Value]) -> BTreeMap<String, LayerParams> {
    let mut out: BTreeMap<String, LayerParams> = BTreeMap::new();
    for op in operations {
        let layer = op
            .get("layer")
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_lowercase();
        let power = op
            .get("power_pct")
            .and_then(Value::as_f64)
            .filter(|p| *p > 0.0 && *p <= 100.0);
        let speed = op
            .get("speed")
            .and_then(Value::as_f64)
            .filter(|s| *s > 0.0 && s.is_finite());
        let (Some(power_pct), Some(speed)) = (power, speed) else {
            continue;
        };
        if layer.is_empty() {
            continue;
        }
        let entry = out.entry(layer).or_insert(LayerParams { power_pct, speed });
        entry.power_pct = entry.power_pct.min(power_pct);
        entry.speed = entry.speed.max(speed);
    }
    out
}

fn at(id: &str, text: &str) -> String {
    format!("object '{id}': {text}")
}

fn bad_value(id: Option<&str>, text: &str) -> ObjectError {
    let detail = match id {
        Some(id) => at(id, text),
        None => text.to_string(),
    };
    ObjectError::new(CODE_BAD_VALUE, id, detail)
}

/// The value of a key, when it is given (a missing key and `null` are the same).
fn given<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

const OVERRIDE_KEYS: [&str; 6] = ["id", "power", "speed", "passes", "mode", "layer"];

fn read_override(id: &str, map: &Map<String, Value>) -> Result<Override, ObjectError> {
    if let Some(key) = map.keys().find(|k| !OVERRIDE_KEYS.contains(&k.as_str())) {
        return Err(ObjectError::new(
            CODE_BAD_KEY,
            Some(id),
            at(
                id,
                &format!("'{key}' is not power, speed, passes, mode or layer"),
            ),
        ));
    }
    let mut ov = Override {
        id: id.to_string(),
        ..Override::default()
    };
    if let Some(v) = given(map, "power") {
        let n = v
            .as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| bad_value(Some(id), "power is not a number"))?;
        let inside = n > 0.0 && n <= 100.0;
        if !inside {
            return Err(bad_value(
                Some(id),
                &format!("power is {n}: it must be more than 0 and at most 100"),
            ));
        }
        ov.power = Some(n);
    }
    if let Some(v) = given(map, "speed") {
        let n = v
            .as_f64()
            .filter(|n| n.is_finite())
            .ok_or_else(|| bad_value(Some(id), "speed is not a number"))?;
        if !(SPEED_RANGE.0..=SPEED_RANGE.1).contains(&n) {
            return Err(bad_value(
                Some(id),
                &format!("speed is {n}: it must be from 1 to 30000"),
            ));
        }
        ov.speed = Some(n);
    }
    if let Some(v) = given(map, "passes") {
        let whole = v.as_u64().or_else(|| {
            v.as_f64()
                .filter(|f| f.fract() == 0.0 && (1.0..=1000.0).contains(f))
                .map(|f| f as u64)
        });
        let n = whole
            .ok_or_else(|| bad_value(Some(id), "passes is not a whole number from 1 to 1000"))?;
        if !(1..=MAX_PASSES).contains(&n) {
            return Err(bad_value(
                Some(id),
                &format!("passes is {n}: it must be a whole number from 1 to {MAX_PASSES}"),
            ));
        }
        ov.passes = Some(n);
    }
    if let Some(v) = given(map, "mode") {
        let word = v.as_str().map(|s| s.trim().to_lowercase());
        ov.mode = match word.as_deref() {
            Some("cut") => Some("cut"),
            Some("engrave") => Some("engrave"),
            Some("skip") => Some("skip"),
            _ => return Err(bad_value(Some(id), "mode is cut, engrave or skip")),
        };
    }
    if let Some(v) = given(map, "layer") {
        let name = v.as_str().map(|s| s.trim().to_lowercase());
        let fits = name.as_deref().is_some_and(|n| {
            !n.is_empty()
                && n.chars().count() <= MAX_LAYER_CHARS
                && !n.chars().any(|c| c.is_control() || c == ',')
        });
        if !fits {
            return Err(bad_value(
                Some(id),
                &format!("layer is a name of 1 to {MAX_LAYER_CHARS} characters with no comma"),
            ));
        }
        ov.layer = name;
    }
    if ov.is_empty() {
        return Err(ObjectError::new(
            CODE_EMPTY,
            Some(id),
            at(id, "says nothing to change"),
        ));
    }
    Ok(ov)
}

/// Reads the overrides of a request: `overrides` (a list of `{id, power, speed, passes, mode, layer}`), `on_excess` (`reject`, or `clamp` when the machine takes it) and
/// `max_overrides` (which may only be lowered). The first rule that fails is the error.
pub fn parse_request(body: &Value, may_clamp: bool) -> Result<Request, ObjectError> {
    let on_excess = match body.get("on_excess").filter(|v| !v.is_null()) {
        None => OnExcess::Reject,
        Some(v) => match v.as_str().map(str::trim) {
            Some("reject") => OnExcess::Reject,
            Some("clamp") if may_clamp => OnExcess::Clamp,
            Some("clamp") => {
                return Err(bad_value(
                    None,
                    "on_excess is clamp and this machine takes reject only (its over_limit)",
                ))
            }
            _ => return Err(bad_value(None, "on_excess is reject or clamp")),
        },
    };
    let max_overrides = match body.get("max_overrides").filter(|v| !v.is_null()) {
        None => MAX_OVERRIDES,
        Some(v) => v
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|n| (1..=MAX_OVERRIDES).contains(n))
            .ok_or_else(|| {
                bad_value(
                    None,
                    &format!("max_overrides is a whole number from 1 to {MAX_OVERRIDES}"),
                )
            })?,
    };
    let empty: Vec<Value> = Vec::new();
    let list =
        match body.get("overrides").filter(|v| !v.is_null()) {
            None => &empty,
            Some(Value::Array(a)) => a,
            Some(_) => return Err(ObjectError::new(
                CODE_SYNTAX,
                None,
                "overrides is a list of objects with the `id` of the object and the keys to change",
            )),
        };
    let mut seen: HashSet<String> = HashSet::new();
    let mut overrides: Vec<Override> = Vec::new();
    for item in list {
        let Some(map) = item.as_object() else {
            return Err(ObjectError::new(
                CODE_SYNTAX,
                None,
                "an override is an object with the `id` of the object and the keys to change",
            ));
        };
        let id = map.get("id").and_then(Value::as_str).unwrap_or("");
        if !is_valid_id(id) {
            return Err(ObjectError::new(
                CODE_BAD_ID,
                Some(id),
                format!(
                    "'{id}' is not the identity of an object (letters, figures, _ - . and ~, at most {MAX_ID_CHARS} characters)"
                ),
            ));
        }
        if !seen.insert(id.to_string()) {
            return Err(ObjectError::new(
                CODE_DUPLICATE,
                Some(id),
                format!("the object '{id}' is described twice"),
            ));
        }
        if overrides.len() >= max_overrides {
            return Err(ObjectError::new(
                CODE_TOO_MANY,
                Some(id),
                format!("more than {max_overrides} overrides"),
            ));
        }
        overrides.push(read_override(id, map)?);
    }
    Ok(Request {
        overrides,
        on_excess,
        max_overrides,
    })
}

fn excess(
    request: &Request,
    notes: &mut Vec<Note>,
    code: &'static str,
    id: &str,
    text: String,
) -> Result<(), ObjectError> {
    match request.on_excess {
        OnExcess::Reject => Err(ObjectError::new(code, Some(id), text)),
        OnExcess::Clamp => {
            notes.push(Note {
                code,
                object: id.to_string(),
                text: format!("{text} (brought back to the limit)"),
            });
            Ok(())
        }
    }
}

fn no_params(id: &str, layer: &str) -> ObjectError {
    ObjectError::new(
        CODE_UNKNOWN_LAYER,
        Some(id),
        at(
            id,
            &format!("the layer '{layer}' has no operation in the job, so there is no power or speed to hold the object to"),
        ),
    )
}

/// Checks the overrides against the objects of the drawing, the layers of the job and the limits of the machine. An object that is not in the drawing or a layer that the job does
/// not have is an error; the power cannot be over the one of the layer (or of the machine), the speed cannot be under the one of the layer or over the one of the machine, and the
/// passes cannot be more than the machine allows: each is an error with its code, or is brought back with a note when the request said `clamp`. What no value can bring back
/// (a result that is still over a limit) is always an error.
pub fn resolve(
    request: &Request,
    objects: &[ObjectInfo],
    layers: &BTreeMap<String, LayerParams>,
    limits: &Limits,
) -> Result<Outcome, ObjectError> {
    let by_id: HashMap<&str, &ObjectInfo> = objects.iter().map(|o| (o.id.as_str(), o)).collect();
    for ov in &request.overrides {
        if !by_id.contains_key(ov.id.as_str()) {
            return Err(ObjectError::new(
                CODE_UNKNOWN_ID,
                Some(ov.id.as_str()),
                format!("the drawing has no object '{}'", ov.id),
            ));
        }
        if let Some(layer) = ov
            .layer
            .as_ref()
            .filter(|l| !layers.contains_key(l.as_str()))
        {
            return Err(ObjectError::new(
                CODE_UNKNOWN_LAYER,
                Some(ov.id.as_str()),
                at(
                    &ov.id,
                    &format!("is moved to the layer '{layer}', which the job does not have"),
                ),
            ));
        }
    }
    let mut notes: Vec<Note> = Vec::new();
    let mut out: Vec<Override> = Vec::with_capacity(request.overrides.len());
    for ov in &request.overrides {
        let Some(object) = by_id.get(ov.id.as_str()) else {
            continue;
        };
        let target = ov.layer.clone().unwrap_or_else(|| object.layer.clone());
        let base = layers.get(&target).copied();
        let mut fixed = ov.clone();
        if let Some(w) = ov.power {
            let base = base.ok_or_else(|| no_params(&ov.id, &target))?;
            let ceiling = base.power_pct.min(limits.max_power_pct);
            if w > ceiling + EPS {
                excess(
                    request,
                    &mut notes,
                    CODE_POWER_ABOVE_LAYER,
                    &ov.id,
                    at(
                        &ov.id,
                        &format!(
                            "power {w} % is over the {ceiling} % of its layer '{target}' or of the machine"
                        ),
                    ),
                )?;
                fixed.power = Some(ceiling);
            }
        }
        if let Some(v) = ov.speed {
            let base = base.ok_or_else(|| no_params(&ov.id, &target))?;
            if v > limits.max_speed + EPS {
                excess(
                    request,
                    &mut notes,
                    CODE_SPEED_OVER_LIMIT,
                    &ov.id,
                    at(
                        &ov.id,
                        &format!(
                            "speed {v} mm/min is over the limit of {} mm/min of the machine",
                            limits.max_speed
                        ),
                    ),
                )?;
                fixed.speed = Some(limits.max_speed);
            } else if v < base.speed - EPS {
                excess(
                    request,
                    &mut notes,
                    CODE_SPEED_BELOW_LAYER,
                    &ov.id,
                    at(
                        &ov.id,
                        &format!(
                            "speed {v} mm/min is under the {} mm/min of its layer '{target}'",
                            base.speed
                        ),
                    ),
                )?;
                fixed.speed = Some(base.speed);
            }
        }
        if let Some(n) = ov.passes.filter(|n| *n > limits.max_passes) {
            excess(
                request,
                &mut notes,
                CODE_PASSES_OVER_LIMIT,
                &ov.id,
                at(
                    &ov.id,
                    &format!(
                        "{n} passes are more than the {} the machine allows",
                        limits.max_passes
                    ),
                ),
            )?;
            fixed.passes = Some(limits.max_passes);
        }
        let over = fixed.power.is_some_and(|w| w > limits.max_power_pct + EPS)
            || fixed.speed.is_some_and(|v| v > limits.max_speed + EPS)
            || fixed.passes.is_some_and(|n| n > limits.max_passes);
        if over && fixed.mode != Some("skip") {
            return Err(ObjectError::new(
                CODE_OVER_LIMIT,
                Some(ov.id.as_str()),
                at(
                    &ov.id,
                    "the settings that result are over a limit of the machine",
                ),
            ));
        }
        out.push(fixed);
    }
    Ok(Outcome {
        overrides: out,
        notes,
    })
}

/// The paths and the operations of a request: the ones it carries or, as the same JSON, the ones in the text of the artifact it names.
fn job_parts(body: &Value) -> Result<(Vec<Value>, Vec<Value>), PluginError> {
    let from_text: Option<Value> = body
        .get("artifact_text")
        .and_then(Value::as_str)
        .map(|t| {
            serde_json::from_str(t).map_err(|_| {
                PluginError::Bad("the artifact is not the JSON of a vector job".into())
            })
        })
        .transpose()?;
    let take = |name: &str| {
        body.get(name)
            .or_else(|| from_text.as_ref().and_then(|a| a.get(name)))
            .and_then(Value::as_array)
            .cloned()
    };
    let paths = take("paths").ok_or_else(|| {
        PluginError::Bad("the request has `paths` (or names an artifact that has them)".into())
    })?;
    if paths.is_empty() || paths.len() > MAX_PATHS {
        return Err(PluginError::Bad(format!(
            "paths is a list of 1 to {MAX_PATHS} paths"
        )));
    }
    let operations = take("operations").unwrap_or_default();
    if operations.len() > 64 {
        return Err(PluginError::Bad(
            "operations is a list of at most 64 operations".into(),
        ));
    }
    Ok((paths, operations))
}

fn layers_json(layers: &BTreeMap<String, LayerParams>) -> Value {
    Value::Array(
        layers
            .iter()
            .map(|(name, p)| json!({"layer": name, "power_pct": p.power_pct, "speed": p.speed}))
            .collect(),
    )
}

fn limits_json(limits: &Limits) -> Value {
    let on_excess = if limits.may_clamp {
        vec!["reject", "clamp"]
    } else {
        vec!["reject"]
    };
    json!({
        "max_power_pct": limits.max_power_pct,
        "max_speed": limits.max_speed,
        "max_passes": limits.max_passes,
        "max_overrides": MAX_OVERRIDES,
        "on_excess": on_excess,
    })
}

/// The answer of `POST .../laser/objects`: the objects of the paths of a job, the layers its operations give and the limits the overrides are held to.
pub fn describe(body: &Value, cfg: &LaserConfig) -> Result<Value, PluginError> {
    let (paths, operations) = job_parts(body)?;
    let objects = list(&paths);
    let limits = Limits::of(cfg);
    Ok(json!({
        "count": objects.len(),
        "digest": digest(&objects),
        "objects": objects.iter().map(ObjectInfo::to_json).collect::<Vec<_>>(),
        "layers": layers_json(&layers(&operations)),
        "limits": limits_json(&limits),
    }))
}

/// The answer of `POST .../laser/objects/check`: the overrides of a request checked against the objects, the layers and the limits. A rule that fails is a refusal with the code
/// of the contract and the identity of the object. Nothing is applied to a job and nothing is sent to a machine.
pub fn check(body: &Value, cfg: &LaserConfig) -> Result<Value, PluginError> {
    let (paths, operations) = job_parts(body)?;
    let limits = Limits::of(cfg);
    let request = parse_request(body, limits.may_clamp)?;
    let objects = list(&paths);
    let outcome = resolve(&request, &objects, &layers(&operations), &limits)?;
    let now = digest(&objects);
    let same_digest = body.get("digest").and_then(Value::as_str).map(|d| d == now);
    Ok(json!({
        "ok": true,
        "applied": false,
        "forwarded": false,
        "pending": "This route only checks. A vector job that carries the same `overrides` applies them when it is prepared.",
        "on_excess": request.on_excess.word(),
        "count": outcome.overrides.len(),
        "digest": now,
        "digest_matches": same_digest,
        "overrides": outcome.overrides.iter().map(Override::to_json).collect::<Vec<_>>(),
        "notes": outcome.notes.iter().map(Note::to_json).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> Vec<Value> {
        vec![
            json!({"id": "logo", "name": "Logo", "layer": "Cut", "points": [[0, 0], [10, 0], [10, 10]], "closed": true}),
            json!({"layer": "mark", "points": [[0, 0], [3, 4]]}),
            json!({"id": "logo", "layer": "cut", "points": [[0, 0], [1, 0]]}),
            json!({"id": "logo", "part": 1, "layer": "cut", "points": [[0, 0], [2, 0]]}),
            json!({"id": "a b/c", "layer": "mark", "points": [[0, 0], [1, 0]]}),
        ]
    }

    fn operations() -> Vec<Value> {
        vec![
            json!({"layer": "cut", "mode": "cut", "power_pct": 30, "speed": 600}),
            json!({"layer": "MARK", "mode": "engrave", "power_pct": 10, "speed": 3000}),
        ]
    }

    fn limits() -> Limits {
        Limits {
            max_power_pct: 40.0,
            max_speed: 6000.0,
            max_passes: 100,
            may_clamp: true,
        }
    }

    fn run(overrides: Value, on_excess: &str) -> Result<Outcome, ObjectError> {
        let body = json!({"overrides": overrides, "on_excess": on_excess});
        let request = parse_request(&body, true)?;
        resolve(&request, &list(&paths()), &layers(&operations()), &limits())
    }

    #[test]
    fn identities_are_clean_stable_and_never_shared() {
        let objects = list(&paths());
        let ids: Vec<&str> = objects.iter().map(|o| o.id.as_str()).collect();
        // the second path has no id (its place is 2), the third repeats `logo`, the fourth is a stroke of that one
        assert_eq!(ids, ["logo", "s2", "logo~2", "a_b_c"]);
        assert_eq!(objects[0].name, "Logo");
        assert_eq!(objects[0].layer, "cut");
        assert_eq!(objects[0].strokes, 1);
        assert_eq!(objects[0].length_mm, 34.142);
        assert_eq!(objects[1].length_mm, 5.0);
        assert_eq!(objects[2].strokes, 2);
        assert_eq!(objects[2].length_mm, 3.0);
        assert_eq!(list(&paths()), objects);
        assert_eq!(digest(&objects), digest(&list(&paths())));
        assert_ne!(digest(&objects), digest(&objects[..2]));
        for o in &objects {
            assert!(is_valid_id(&o.id), "{}", o.id);
        }
        assert_eq!(clean_id("é x"), "__x");
        assert_eq!(clean_id(&"a".repeat(100)).len(), 64);
        assert!(!is_valid_id("") && !is_valid_id("a b") && !is_valid_id(&"a".repeat(71)));
    }

    #[test]
    fn the_layers_hold_an_object_to_the_strictest_operation() {
        let mut ops = operations();
        ops.push(json!({"layer": "cut", "mode": "cut", "power_pct": 20, "speed": 900}));
        ops.push(json!({"layer": "bad", "power_pct": 500, "speed": 10}));
        let map = layers(&ops);
        assert_eq!(map.len(), 2);
        assert_eq!(
            map["cut"],
            LayerParams {
                power_pct: 20.0,
                speed: 900.0
            }
        );
        assert!(map.contains_key("mark"));
    }

    #[test]
    fn a_good_override_is_kept_as_it_was_given() {
        let out = run(
            json!([{"id": "logo", "power": 20, "speed": 900, "passes": 2, "mode": "cut"}, {"id": "s2", "layer": "CUT", "mode": "skip"}]),
            "reject",
        )
        .unwrap();
        assert!(out.notes.is_empty());
        assert_eq!(out.overrides.len(), 2);
        assert_eq!(out.overrides[0].power, Some(20.0));
        assert_eq!(out.overrides[1].layer.as_deref(), Some("cut"));
        assert_eq!(out.overrides[1].mode, Some("skip"));
        assert_eq!(
            out.overrides[0].to_json(),
            json!({"id": "logo", "power": 20.0, "speed": 900.0, "passes": 2, "mode": "cut"})
        );
    }

    #[test]
    fn every_rule_has_its_code_and_names_the_object() {
        let cases = [
            (json!([{"id": "logo", "power": 31}]), CODE_POWER_ABOVE_LAYER),
            (json!([{"id": "logo", "power": 45}]), CODE_POWER_ABOVE_LAYER),
            (
                json!([{"id": "logo", "speed": 599}]),
                CODE_SPEED_BELOW_LAYER,
            ),
            (
                json!([{"id": "logo", "speed": 7000}]),
                CODE_SPEED_OVER_LIMIT,
            ),
            (
                json!([{"id": "logo", "passes": 101}]),
                CODE_PASSES_OVER_LIMIT,
            ),
            (json!([{"id": "nope", "power": 1}]), CODE_UNKNOWN_ID),
            (json!([{"id": "logo", "layer": "zzz"}]), CODE_UNKNOWN_LAYER),
            (json!([{"id": "logo", "power": 0}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "power": 101}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "speed": 0.5}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "speed": 30001}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "passes": 0}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "passes": 1001}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "passes": 1.5}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "power": "x"}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "mode": "burn"}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "layer": "a,b"}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "layer": ""}]), CODE_BAD_VALUE),
            (json!([{"id": "logo", "colour": 3}]), CODE_BAD_KEY),
            (json!([{"id": "logo"}]), CODE_EMPTY),
            (json!([{"id": "logo", "power": null}]), CODE_EMPTY),
            (json!([{"id": "a b", "power": 1}]), CODE_BAD_ID),
            (json!([{"power": 1}]), CODE_BAD_ID),
            (
                json!([{"id": "logo", "power": 1}, {"id": "logo", "power": 2}]),
                CODE_DUPLICATE,
            ),
            (json!("logo"), CODE_SYNTAX),
            (json!(["logo"]), CODE_SYNTAX),
        ];
        for (overrides, code) in cases {
            let e = run(overrides.clone(), "reject").unwrap_err();
            assert_eq!(e.code, code, "{overrides}");
            assert!(CODES.contains(&e.code));
            assert!(e.message().starts_with(code), "{}", e.message());
            if let Some(id) = overrides[0].get("id").and_then(Value::as_str) {
                if code != CODE_BAD_ID && code != CODE_UNKNOWN_ID {
                    assert_eq!(e.object.as_deref(), Some(id), "{overrides}");
                }
            }
        }
    }

    #[test]
    fn the_first_rule_that_fails_is_the_one_that_is_told() {
        let e = run(
            json!([{"id": "logo", "power": 99}, {"id": "nope", "power": 1}]),
            "reject",
        )
        .unwrap_err();
        // an unknown object is found before the values are weighed
        assert_eq!(e.code, CODE_UNKNOWN_ID);
        let e = run(json!([{"id": "logo", "power": 50, "speed": 100}]), "reject").unwrap_err();
        assert_eq!(e.code, CODE_POWER_ABOVE_LAYER);
    }

    #[test]
    fn a_limit_is_only_brought_back_when_the_request_says_clamp() {
        let out = run(
            json!([{"id": "logo", "power": 35, "speed": 100, "passes": 500, "mode": "engrave"}, {"id": "s2", "speed": 9000}]),
            "clamp",
        )
        .unwrap();
        assert_eq!(out.overrides[0].power, Some(30.0));
        assert_eq!(out.overrides[0].speed, Some(600.0));
        assert_eq!(out.overrides[0].passes, Some(100));
        assert_eq!(out.overrides[0].mode, Some("engrave"));
        assert_eq!(out.overrides[1].speed, Some(6000.0));
        let codes: Vec<&str> = out.notes.iter().map(|n| n.code).collect();
        assert_eq!(
            codes,
            [
                CODE_POWER_ABOVE_LAYER,
                CODE_SPEED_BELOW_LAYER,
                CODE_PASSES_OVER_LIMIT,
                CODE_SPEED_OVER_LIMIT
            ]
        );
        assert!(out.notes[0].text.contains("brought back"));
        assert_eq!(out.notes[3].object, "s2");
    }

    #[test]
    fn a_clamp_cannot_bring_back_what_the_layer_itself_has_over_the_machine() {
        let too_fast = vec![json!({"layer": "cut", "power_pct": 10, "speed": 9000})];
        let request = parse_request(
            &json!({"overrides": [{"id": "logo", "speed": 100}], "on_excess": "clamp"}),
            true,
        )
        .unwrap();
        let e = resolve(&request, &list(&paths()), &layers(&too_fast), &limits()).unwrap_err();
        assert_eq!(e.code, CODE_OVER_LIMIT);
        assert_eq!(e.object.as_deref(), Some("logo"));
    }

    #[test]
    fn a_layer_without_an_operation_has_nothing_to_hold_an_object_to() {
        let none: BTreeMap<String, LayerParams> = BTreeMap::new();
        let request =
            parse_request(&json!({"overrides": [{"id": "logo", "power": 1}]}), true).unwrap();
        let e = resolve(&request, &list(&paths()), &none, &limits()).unwrap_err();
        assert_eq!(e.code, CODE_UNKNOWN_LAYER);
        // a mode alone needs no layer parameters
        let request = parse_request(
            &json!({"overrides": [{"id": "logo", "mode": "skip"}]}),
            true,
        )
        .unwrap();
        assert!(resolve(&request, &list(&paths()), &none, &limits()).is_ok());
    }

    #[test]
    fn the_limits_of_a_request_can_only_be_hardened() {
        assert!(parse_request(&json!({"on_excess": "clamp"}), false).is_err());
        assert_eq!(
            parse_request(&json!({"on_excess": "clamp"}), true)
                .unwrap()
                .on_excess,
            OnExcess::Clamp
        );
        assert_eq!(
            parse_request(&json!({}), true).unwrap().on_excess,
            OnExcess::Reject
        );
        assert!(parse_request(&json!({"on_excess": "ignore"}), true).is_err());
        for bad in [json!(0), json!(1001), json!("9"), json!(1.5), json!(-1)] {
            let e = parse_request(&json!({"max_overrides": bad.clone()}), true).unwrap_err();
            assert_eq!(e.code, CODE_BAD_VALUE, "{bad}");
        }
        assert_eq!(
            parse_request(&json!({}), true).unwrap().max_overrides,
            MAX_OVERRIDES
        );
        let two = json!({"max_overrides": 1, "overrides": [{"id": "logo", "power": 1}, {"id": "s2", "power": 1}]});
        let e = parse_request(&two, true).unwrap_err();
        assert_eq!(e.code, CODE_TOO_MANY);
        assert_eq!(e.object.as_deref(), Some("s2"));
        let many: Vec<Value> = (0..=MAX_OVERRIDES)
            .map(|i| json!({"id": format!("o{i}"), "power": 1}))
            .collect();
        let e = parse_request(&json!({"overrides": many}), true).unwrap_err();
        assert_eq!(e.code, CODE_TOO_MANY);
    }

    #[test]
    fn the_answers_say_nothing_was_applied_or_sent() {
        let cfg = LaserConfig::default();
        let job = json!({"paths": paths(), "operations": operations()});
        let listed = describe(&job, &cfg).unwrap();
        assert_eq!(listed["count"], 4);
        assert_eq!(listed["objects"][0]["id"], "logo");
        assert_eq!(listed["layers"][0]["layer"], "cut");
        assert_eq!(listed["limits"]["on_excess"], json!(["reject"]));
        let mut body = job.clone();
        body["overrides"] = json!([{"id": "logo", "power": 20}]);
        body["digest"] = listed["digest"].clone();
        let answer = check(&body, &cfg).unwrap();
        assert_eq!(answer["ok"], true);
        assert_eq!(answer["applied"], false);
        assert_eq!(answer["forwarded"], false);
        assert_eq!(answer["digest_matches"], true);
        assert_eq!(answer["overrides"][0]["power"], 20.0);
        body["digest"] = json!("old");
        assert_eq!(check(&body, &cfg).unwrap()["digest_matches"], false);
        body["overrides"] = json!([{"id": "logo", "power": 90}]);
        let e = check(&body, &cfg).unwrap_err();
        assert_eq!(e.code(), "bad_objects");
        assert!(e.detail().starts_with(CODE_POWER_ABOVE_LAYER));
        for bad in [json!({}), json!({"paths": []}), json!({"paths": "x"})] {
            assert!(describe(&bad, &cfg).is_err(), "{bad}");
        }
        let from_text = json!({"artifact_text": job.to_string()});
        assert_eq!(describe(&from_text, &cfg).unwrap()["count"], 4);
        assert!(describe(&json!({"artifact_text": "not json"}), &cfg).is_err());
    }
}
