// =============================================================================
// EH3D-SERVER - src/bambu_command.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The orders the plugin `bambu` may send to a Bambu Lab printer, and **only these**: the chamber light, the part cooling fan, a target temperature of the nozzle or of the bed
//! (under a ceiling and switched off by itself after a time) and hold or stop of a print. There is no order to start a job, move an axis, extrude, give, delete or read a file,
//! or send a line of G-code of the caller: an [`Order`] has no variant for any of them and no text of a client ever reaches a message. The lines of G-code are written here
//! from whole numbers that were checked.
//!
//! The message goes to a [`CommandSink`]. The only sink is the simulated one, which keeps what it was given; the link to a real printer (MQTT over TLS with the certificate
//! pinned) is **pending**: nothing here opens a connection.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use serde_json::{json, Map, Value};

use crate::sync::Locked;

/// The highest ceiling any setting may give the nozzle, in degrees.
pub const HARD_NOZZLE_MAX_C: u64 = 300;
/// The highest ceiling any setting may give the bed, in degrees.
pub const HARD_BED_MAX_C: u64 = 100;
/// The longest time a heater may be left on by one order, in seconds.
pub const HARD_HEAT_MAX_S: u64 = 3_600;
/// How many messages the simulated sink keeps.
pub const SIM_KEEP: usize = 32;

/// A heater that can be given a target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Heater {
    Nozzle,
    Bed,
}

impl Heater {
    pub fn word(self) -> &'static str {
        match self {
            Heater::Nozzle => "nozzle",
            Heater::Bed => "bed",
        }
    }

    /// The command of Marlin that sets the target of the heater.
    fn code(self) -> &'static str {
        match self {
            Heater::Nozzle => "M104",
            Heater::Bed => "M140",
        }
    }
}

/// What the switches group: each group has its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    LightFan,
    Temperature,
    PrintControl,
}

/// One order. The numbers are already inside their ranges when it was made by [`Order::light`] and the others.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    Light {
        on: bool,
    },
    /// The part cooling fan.
    Fan {
        percent: u8,
    },
    Temperature {
        heater: Heater,
        target_c: u16,
        /// How long until the server sets the target back to 0; 0 when the target is 0.
        seconds: u32,
    },
    Pause,
    Stop,
}

/// What a heater order is held to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeatLimits {
    pub nozzle_max_c: u64,
    pub bed_max_c: u64,
    pub heat_max_s: u64,
}

impl HeatLimits {
    /// The lowest of what the server says, what the machine says and the hard ceilings: nothing a machine says raises a limit.
    pub fn stricter(self, other: HeatLimits) -> HeatLimits {
        HeatLimits {
            nozzle_max_c: self
                .nozzle_max_c
                .min(other.nozzle_max_c)
                .min(HARD_NOZZLE_MAX_C),
            bed_max_c: self.bed_max_c.min(other.bed_max_c).min(HARD_BED_MAX_C),
            heat_max_s: self.heat_max_s.min(other.heat_max_s).min(HARD_HEAT_MAX_S),
        }
    }

    pub fn max_c(self, heater: Heater) -> u64 {
        match heater {
            Heater::Nozzle => self.nozzle_max_c,
            Heater::Bed => self.bed_max_c,
        }
    }
}

/// Why a request is not an order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// The body does not fit.
    Bad(String),
    /// The body does not say `"confirm": true`.
    NotConfirmed,
    /// A target over the ceiling.
    OverTemperature(String),
    /// A time over the longest.
    HeatTooLong(String),
}

/// The body as an object with only the keys named and `"confirm": true`.
fn body_of<'a>(body: &'a Value, keys: &[&str]) -> Result<&'a Map<String, Value>, Refusal> {
    let map = body
        .as_object()
        .ok_or_else(|| Refusal::Bad("the body is an object".into()))?;
    if let Some(key) = map
        .keys()
        .find(|k| k.as_str() != "confirm" && !keys.contains(&k.as_str()))
    {
        let shown: String = key.chars().filter(|c| !c.is_control()).take(32).collect();
        return Err(Refusal::Bad(format!("the order takes no key {shown}")));
    }
    if map.get("confirm") != Some(&Value::Bool(true)) {
        return Err(Refusal::NotConfirmed);
    }
    Ok(map)
}

fn word<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

impl Order {
    /// `{"mode": "on" | "off", "confirm": true}`.
    pub fn light(body: &Value) -> Result<Order, Refusal> {
        let map = body_of(body, &["mode"])?;
        match word(map, "mode") {
            Some("on") => Ok(Order::Light { on: true }),
            Some("off") => Ok(Order::Light { on: false }),
            _ => Err(Refusal::Bad("mode is on or off".into())),
        }
    }

    /// `{"percent": 0 to 100, "confirm": true}`.
    pub fn fan(body: &Value) -> Result<Order, Refusal> {
        let map = body_of(body, &["percent"])?;
        match map.get("percent").and_then(Value::as_u64) {
            Some(n) if n <= 100 => Ok(Order::Fan { percent: n as u8 }),
            _ => Err(Refusal::Bad(
                "percent is a whole number from 0 to 100".into(),
            )),
        }
    }

    /// `{"heater": "nozzle" | "bed", "target_c": n, "seconds": n, "confirm": true}`; without `seconds` the longest the limits allow.
    pub fn temperature(body: &Value, limits: HeatLimits) -> Result<Order, Refusal> {
        let map = body_of(body, &["heater", "target_c", "seconds"])?;
        let heater = match word(map, "heater") {
            Some("nozzle") => Heater::Nozzle,
            Some("bed") => Heater::Bed,
            _ => return Err(Refusal::Bad("heater is nozzle or bed".into())),
        };
        let target = map
            .get("target_c")
            .and_then(Value::as_u64)
            .ok_or_else(|| Refusal::Bad("target_c is a whole number from 0".into()))?;
        let max = limits.max_c(heater);
        if target > max {
            return Err(Refusal::OverTemperature(format!(
                "the {} takes at most {max} C",
                heater.word()
            )));
        }
        let seconds = match map.get("seconds") {
            None => limits.heat_max_s,
            Some(v) => v
                .as_u64()
                .filter(|n| *n >= 1)
                .ok_or_else(|| Refusal::Bad("seconds is a whole number from 1".into()))?,
        };
        if seconds > limits.heat_max_s {
            return Err(Refusal::HeatTooLong(format!(
                "a heater is left on for at most {} s",
                limits.heat_max_s
            )));
        }
        Ok(Order::Temperature {
            heater,
            target_c: target as u16,
            seconds: if target == 0 { 0 } else { seconds as u32 },
        })
    }

    /// `{"action": "pause" | "stop", "confirm": true}`. There is no resume and no start.
    pub fn print_control(body: &Value) -> Result<Order, Refusal> {
        let map = body_of(body, &["action"])?;
        match word(map, "action") {
            Some("pause") => Ok(Order::Pause),
            Some("stop") => Ok(Order::Stop),
            _ => Err(Refusal::Bad("action is pause or stop".into())),
        }
    }

    pub fn group(self) -> Group {
        match self {
            Order::Light { .. } | Order::Fan { .. } => Group::LightFan,
            Order::Temperature { .. } => Group::Temperature,
            Order::Pause | Order::Stop => Group::PrintControl,
        }
    }

    /// The order in a few words, for the audit.
    pub fn describe(self) -> String {
        match self {
            Order::Light { on } => format!("light {}", if on { "on" } else { "off" }),
            Order::Fan { percent } => format!("fan {percent} %"),
            Order::Temperature {
                heater,
                target_c,
                seconds,
            } => format!("{} {target_c} C for {seconds} s", heater.word()),
            Order::Pause => "pause".into(),
            Order::Stop => "stop".into(),
        }
    }

    /// The message published on the request topic of the printer.
    pub fn message(self, sequence: u64) -> Value {
        let id = sequence.to_string();
        let print = |command: &str, param: String| json!({"print": {"sequence_id": id, "command": command, "param": param}});
        match self {
            Order::Light { on } => json!({"system": {
                "sequence_id": id,
                "command": "ledctrl",
                "led_node": "chamber_light",
                "led_mode": if on { "on" } else { "off" },
                "led_on_time": 500,
                "led_off_time": 500,
                "loop_times": 0,
                "interval_time": 0,
            }}),
            Order::Fan { percent } => {
                // the printer takes 0 to 255; rounded to the nearest
                let pwm = (u32::from(percent.min(100)) * 255 + 50) / 100;
                print("gcode_line", format!("M106 P1 S{pwm}\n"))
            }
            Order::Temperature {
                heater, target_c, ..
            } => print("gcode_line", format!("{} S{target_c}\n", heater.code())),
            Order::Pause => print("pause", String::new()),
            Order::Stop => print("stop", String::new()),
        }
    }
}

/// The message could not be given to the printer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SinkFailed;

/// Where an order goes.
pub trait CommandSink: Send + Sync {
    /// What it is: `simulator`.
    fn evidence(&self) -> &'static str;

    /// Gives one message to the printer.
    fn send(&self, message: &Value) -> Result<(), SinkFailed>;
}

/// The simulated printer: it keeps the last messages it was given.
#[derive(Debug, Default)]
pub struct SimulatedSink {
    sent: Mutex<VecDeque<Value>>,
    broken: std::sync::atomic::AtomicBool,
}

impl SimulatedSink {
    pub fn new() -> Arc<SimulatedSink> {
        Arc::new(SimulatedSink::default())
    }

    /// The messages it was given, the oldest first.
    pub fn sent(&self) -> Vec<Value> {
        self.sent.locked().iter().cloned().collect()
    }

    /// Makes every later message fail, as a link that broke.
    pub fn break_link(&self) {
        self.broken.store(true, std::sync::atomic::Ordering::SeqCst);
    }
}

impl CommandSink for SimulatedSink {
    fn evidence(&self) -> &'static str {
        "simulator"
    }

    fn send(&self, message: &Value) -> Result<(), SinkFailed> {
        if self.broken.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(SinkFailed);
        }
        let mut sent = self.sent.locked();
        while sent.len() >= SIM_KEEP {
            sent.pop_front();
        }
        sent.push_back(message.clone());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: HeatLimits = HeatLimits {
        nozzle_max_c: 220,
        bed_max_c: 60,
        heat_max_s: 600,
    };

    fn gcode(order: Order) -> String {
        order.message(7)["print"]["param"]
            .as_str()
            .unwrap()
            .to_string()
    }

    #[test]
    fn the_messages_are_written_from_checked_numbers() {
        let fan = |p| Order::fan(&json!({"percent": p, "confirm": true})).unwrap();
        assert_eq!(gcode(fan(40)), "M106 P1 S102\n");
        assert_eq!(gcode(fan(0)), "M106 P1 S0\n");
        assert_eq!(gcode(fan(100)), "M106 P1 S255\n");
        let bed = json!({"heater": "bed", "target_c": 60, "confirm": true});
        assert_eq!(
            gcode(Order::temperature(&bed, LIMITS).unwrap()),
            "M140 S60\n"
        );
        let nozzle = json!({"heater": "nozzle", "target_c": 0, "confirm": true});
        let off = Order::temperature(&nozzle, LIMITS).unwrap();
        assert_eq!(gcode(off), "M104 S0\n");
        assert!(matches!(off, Order::Temperature { seconds: 0, .. }));
        let light = Order::light(&json!({"mode": "on", "confirm": true})).unwrap();
        assert_eq!(light.message(7)["system"]["command"], "ledctrl");
        assert_eq!(light.message(7)["system"]["led_mode"], "on");
        assert_eq!(light.message(7)["system"]["led_node"], "chamber_light");
        assert_eq!(Order::Pause.message(7)["print"]["command"], "pause");
        assert_eq!(Order::Stop.message(7)["print"]["command"], "stop");
        assert_eq!(Order::Stop.message(7)["print"]["sequence_id"], "7");
    }

    #[test]
    fn nothing_is_an_order_without_the_confirmation() {
        for confirm in [json!(false), json!("true"), json!(1), json!(null)] {
            let body = json!({"mode": "on", "confirm": confirm});
            assert_eq!(Order::light(&body), Err(Refusal::NotConfirmed), "{body}");
        }
        assert_eq!(
            Order::fan(&json!({"percent": 1})),
            Err(Refusal::NotConfirmed)
        );
        assert_eq!(
            Order::temperature(&json!({"heater": "bed", "target_c": 1}), LIMITS),
            Err(Refusal::NotConfirmed)
        );
        assert_eq!(
            Order::print_control(&json!({"action": "stop"})),
            Err(Refusal::NotConfirmed)
        );
    }

    #[test]
    fn no_other_order_and_no_text_of_a_client_gets_in() {
        for action in ["start", "resume", "home", "G28", "upload", "delete", ""] {
            let body = json!({"action": action, "confirm": true});
            assert!(
                matches!(Order::print_control(&body), Err(Refusal::Bad(_))),
                "{action}"
            );
        }
        for body in [
            json!({"percent": 40, "gcode": "G28", "confirm": true}),
            json!({"percent": "40\nG28", "confirm": true}),
            json!({"percent": 101, "confirm": true}),
            json!({"percent": -1, "confirm": true}),
            json!({"percent": 4.5, "confirm": true}),
            json!({"percent": 40, "fan": 2, "confirm": true}),
            json!([1]),
        ] {
            assert!(matches!(Order::fan(&body), Err(Refusal::Bad(_))), "{body}");
        }
        for body in [
            json!({"heater": "chamber", "target_c": 30, "confirm": true}),
            json!({"heater": "bed", "target_c": "50", "confirm": true}),
            json!({"heater": "bed", "target_c": -1, "confirm": true}),
            json!({"heater": "bed", "target_c": 50, "seconds": 0, "confirm": true}),
            json!({"heater": "bed", "target_c": 50, "param": "M104 S300", "confirm": true}),
        ] {
            assert!(
                matches!(Order::temperature(&body, LIMITS), Err(Refusal::Bad(_))),
                "{body}"
            );
        }
        let flash = json!({"mode": "flashing", "confirm": true});
        assert!(matches!(Order::light(&flash), Err(Refusal::Bad(_))));
    }

    #[test]
    fn the_ceiling_and_the_time_are_held_and_can_only_be_stricter() {
        let over = json!({"heater": "nozzle", "target_c": 221, "confirm": true});
        assert!(matches!(
            Order::temperature(&over, LIMITS),
            Err(Refusal::OverTemperature(_))
        ));
        let over = json!({"heater": "bed", "target_c": 61, "confirm": true});
        assert!(matches!(
            Order::temperature(&over, LIMITS),
            Err(Refusal::OverTemperature(_))
        ));
        let long = json!({"heater": "bed", "target_c": 60, "seconds": 601, "confirm": true});
        assert!(matches!(
            Order::temperature(&long, LIMITS),
            Err(Refusal::HeatTooLong(_))
        ));
        let no_time = json!({"heater": "bed", "target_c": 60, "confirm": true});
        assert!(matches!(
            Order::temperature(&no_time, LIMITS),
            Ok(Order::Temperature { seconds: 600, .. })
        ));
        let loose = HeatLimits {
            nozzle_max_c: 999,
            bed_max_c: 999,
            heat_max_s: 99_999,
        };
        assert_eq!(LIMITS.stricter(loose), LIMITS);
        assert_eq!(loose.stricter(loose).nozzle_max_c, HARD_NOZZLE_MAX_C);
        assert_eq!(loose.stricter(loose).bed_max_c, HARD_BED_MAX_C);
        assert_eq!(loose.stricter(loose).heat_max_s, HARD_HEAT_MAX_S);
    }

    #[test]
    fn the_simulated_sink_keeps_the_last_messages_and_can_break() {
        let sink = SimulatedSink::new();
        for n in 0..(SIM_KEEP as u64 + 3) {
            sink.send(&Order::Pause.message(n)).unwrap();
        }
        assert_eq!(sink.sent().len(), SIM_KEEP);
        assert_eq!(sink.sent()[0]["print"]["sequence_id"], "3");
        sink.break_link();
        assert_eq!(sink.send(&Order::Stop.message(1)), Err(SinkFailed));
    }
}
