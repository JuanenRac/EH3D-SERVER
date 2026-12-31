// =============================================================================
// EH3D-SERVER - src/tighten.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Through the API a limit of a machine can only be made stricter. A request that would leave a looser value than the one in force is refused with
//! `machine_limit_looser`; loosening it is done by editing the file of the machines on the computer of the server, with the server stopped.
//!
//! Which way is stricter is the member `stricter` of the section `machine_settings` of the settings contract: `lower`, `higher`, or the value a switch or a word
//! has when it is strict. What a machine does not say has the default of the contract, and a new machine is compared with those defaults, or with what a deleted
//! machine of the same id had (`src/limit_memory.rs`).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::machines::MachineRecord;
use crate::spindle::{Override, IDS};

/// The first limit a request would loosen.
#[derive(Debug, PartialEq)]
pub struct Loosened {
    pub key: String,
    pub current: String,
    pub wanted: String,
}

impl Loosened {
    /// The sentence of the refusal; `file` is the file of the machines that holds the value.
    pub fn detail(&self, file: &str) -> String {
        format!(
            "{} is {} and the API can only make a limit stricter; {} is looser (to loosen it, stop the server and edit {file} in its data folder)",
            self.key, self.current, self.wanted
        )
    }
}

fn shown(v: &Value) -> String {
    match v {
        Value::Null => "not set".into(),
        Value::String(s) if s.is_empty() => "not set".into(),
        other => other.to_string(),
    }
}

/// Whether going from `old` to `new` loosens a setting whose stricter way is `stricter`. No value means no limit.
fn looser(stricter: &Value, old: &Value, new: &Value) -> bool {
    match stricter {
        Value::String(way) if way == "lower" || way == "higher" => {
            match (old.as_f64(), new.as_f64()) {
                (Some(old), Some(new)) if way == "lower" => new > old,
                (Some(old), Some(new)) => new < old,
                (Some(_), None) => true,
                (None, _) => false,
            }
        }
        Value::Null => false,
        strict => old == strict && new != strict,
    }
}

/// The settings of the machines of one plugin in the contract.
fn contract_of(plugin: &str) -> &'static [Value] {
    crate::settings::contract()["machine_settings"]["plugins"]
        .as_array()
        .and_then(|list| list.iter().find(|p| p["plugin"] == plugin))
        .and_then(|p| p["settings"].as_array())
        .map_or(&[], Vec::as_slice)
}

/// The first limit of a machine of `plugin` that the settings `new` would loosen from `old` (the whole settings object, as a request replaces it). A new
/// machine passes an empty `old`.
pub fn machine_settings(plugin: &str, old: &Value, new: &Value) -> Option<Loosened> {
    let empty = Map::new();
    let old = old.as_object().unwrap_or(&empty);
    let new = new.as_object().unwrap_or(&empty);
    contract_of(plugin).iter().find_map(|entry| {
        let key = entry["key"].as_str()?;
        let value = |map: &Map<String, Value>| {
            map.get(key)
                .filter(|v| !v.is_null())
                .unwrap_or(&entry["default"])
                .clone()
        };
        let (before, after) = (value(old), value(new));
        looser(&entry["stricter"], &before, &after).then(|| Loosened {
            key: format!("{plugin}.{key}"),
            current: shown(&before),
            wanted: shown(&after),
        })
    })
}

/// The limits of a Bungard machine.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct BungardLimits {
    #[serde(default)]
    pub spindle: String,
    #[serde(default)]
    pub spindle_guard: String,
    #[serde(default)]
    pub spindle_original: Option<Override>,
    #[serde(default)]
    pub spindle_vfd: Option<Override>,
    #[serde(default)]
    pub allow_dollar: bool,
    /// The keep-out boxes are not a limit (a clamp is moved through the API), but they come back with a machine made again.
    #[serde(default)]
    pub keepouts: Vec<String>,
    #[serde(default)]
    pub keepout_margin_mm: Option<f64>,
}

impl From<&MachineRecord> for BungardLimits {
    fn from(m: &MachineRecord) -> BungardLimits {
        BungardLimits {
            spindle: m.spindle.clone(),
            spindle_guard: m.spindle_guard.clone(),
            spindle_original: m.spindle_original,
            spindle_vfd: m.spindle_vfd,
            allow_dollar: m.allow_dollar,
            keepouts: m.keepouts.clone(),
            keepout_margin_mm: m.keepout_margin_mm,
        }
    }
}

/// A new machine that does not say its spindle or the ceilings of one takes those of the deleted machine of its id.
pub fn inherit_bungard(old: &BungardLimits, new: &mut MachineRecord) {
    if new.spindle.is_empty() {
        new.spindle = old.spindle.clone();
    }
    new.spindle_original = new.spindle_original.or(old.spindle_original);
    new.spindle_vfd = new.spindle_vfd.or(old.spindle_vfd);
    if new.keepouts.is_empty() {
        new.keepouts = old.keepouts.clone();
    }
    new.keepout_margin_mm = new.keepout_margin_mm.or(old.keepout_margin_mm);
}

/// The settings of a machine of `plugin` that are limits, as `settings` has them.
pub fn limits_of(plugin: &str, settings: &Value) -> Map<String, Value> {
    contract_of(plugin)
        .iter()
        .filter(|entry| !entry["stricter"].is_null())
        .filter_map(|entry| {
            let key = entry["key"].as_str()?;
            let value = settings.get(key).filter(|v| !v.is_null())?;
            Some((key.to_string(), value.clone()))
        })
        .collect()
}

/// The first limit of a Bungard machine that `new` would loosen from `old`; `old` is `None` for a new machine. The limits are the switch of the spindle
/// (`reject` is strict), the `$` lines of GRBL (off is strict), the spindle that is said (not saying one means no job is judged) and the ceilings of each spindle.
pub fn bungard_machine(old: Option<&BungardLimits>, new: &MachineRecord) -> Option<Loosened> {
    let lost = |key: &str, current: String, wanted: String| {
        Some(Loosened {
            key: key.into(),
            current,
            wanted,
        })
    };
    let warns = |guard: &str| guard.trim() == "warn";
    if warns(&new.spindle_guard) && !old.is_some_and(|m| warns(&m.spindle_guard)) {
        return lost("spindle_guard", "reject".into(), "warn".into());
    }
    if new.allow_dollar && !old.is_some_and(|m| m.allow_dollar) {
        return lost("allow_dollar", "false".into(), "true".into());
    }
    if let Some(old) = old {
        if !old.spindle.is_empty() && new.spindle.is_empty() {
            return lost("spindle", old.spindle.clone(), "not set".into());
        }
    }
    for id in IDS {
        let of = |m: &BungardLimits| -> Option<Override> {
            if id == "vfd" {
                m.spindle_vfd
            } else {
                m.spindle_original
            }
        };
        let new = BungardLimits::from(new);
        let (before, after) = match (
            old.and_then(of).unwrap_or_default().over(id),
            of(&new).unwrap_or_default().over(id),
        ) {
            (Some(before), Some(after)) => (before, after),
            _ => continue,
        };
        // (name, value before, value after, a lower value is the stricter one)
        let ceilings = [
            (
                "min_rpm",
                f64::from(before.min_rpm),
                f64::from(after.min_rpm),
                false,
            ),
            (
                "max_rpm",
                f64::from(before.max_rpm),
                f64::from(after.max_rpm),
                true,
            ),
            (
                "power_w",
                f64::from(before.power_w),
                f64::from(after.power_w),
                true,
            ),
            (
                "max_xy_mm_min",
                f64::from(before.max_xy_mm_min),
                f64::from(after.max_xy_mm_min),
                true,
            ),
            (
                "max_z_mm_min",
                f64::from(before.max_z_mm_min),
                f64::from(after.max_z_mm_min),
                true,
            ),
            ("max_bit_mm", before.max_bit_mm, after.max_bit_mm, true),
        ];
        for (name, was, is, lower) in ceilings {
            if (lower && is > was) || (!lower && is < was) {
                return lost(
                    &format!("spindle_{id}.{name}"),
                    was.to_string(),
                    is.to_string(),
                );
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_number_is_looser_the_wrong_way_and_without_a_value() {
        let (lower, higher) = (json!("lower"), json!("higher"));
        assert!(looser(&lower, &json!(40), &json!(41)));
        assert!(!looser(&lower, &json!(40), &json!(40.0)));
        assert!(!looser(&lower, &json!(40), &json!(10)));
        assert!(looser(&lower, &json!(300), &Value::Null));
        assert!(!looser(&lower, &Value::Null, &json!(300)));
        assert!(looser(&higher, &json!(0.15), &json!(0.1)));
        assert!(!looser(&higher, &json!(0.15), &json!(0.2)));
    }

    #[test]
    fn a_switch_or_a_word_is_looser_when_it_leaves_its_strict_value() {
        assert!(looser(&json!(true), &json!(true), &json!(false)));
        assert!(!looser(&json!(true), &json!(false), &json!(true)));
        assert!(looser(&json!(false), &json!(false), &json!(true)));
        assert!(looser(&json!("reject"), &json!("reject"), &json!("clamp")));
        assert!(!looser(&json!("reject"), &json!("clamp"), &json!("reject")));
        assert!(!looser(&Value::Null, &json!("a"), &json!("b")));
    }

    #[test]
    fn a_key_left_out_goes_back_to_its_default_and_that_may_be_looser() {
        let strict = json!({"power_limit_pct": 20});
        let found = machine_settings("laser", &strict, &json!({})).expect("looser");
        assert_eq!(
            (found.key.as_str(), found.current.as_str()),
            ("laser.power_limit_pct", "20")
        );
        assert_eq!(machine_settings("laser", &strict, &strict), None);
        assert_eq!(machine_settings("laser", &json!({}), &strict), None);
        // what the file of the machines already loosened stays as it is
        let loose = json!({"power_limit_pct": 80});
        assert_eq!(machine_settings("laser", &loose, &loose), None);
    }
}
