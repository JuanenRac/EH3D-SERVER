// =============================================================================
// EH3D-SERVER - src/pnp_head.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The outputs of a head node (EH3D-NODE-PNP-HEAD) asked through the server: its generic actuators (`/api/actuator`), its paste dispenser (`/api/dispenser/*`) and the
//! check of the head on itself (`POST /api/selftest`). Every one of them moves or energizes something, so the routes that switch something on are off until
//! `pnp_head_outputs_enabled` (see `api_pnp_head`). Only the words of the node's contract are read back, with their types and sizes held.
//!
//! Nothing here has run against a real head, pump or valve: the tests run it against a node in memory that answers the words of the contract.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{json, Value};

/// The actuators a head node can have.
pub const ACTUATORS: u8 = 4;
/// The most nozzles of which the result of a check is kept.
const MAX_CHECKS: usize = 16;
/// The longest the head is given to answer its check on itself: it goes nozzle by nozzle and waits for the vacuum of each.
pub const SELFTEST_WAIT: Duration = Duration::from_secs(90);
/// The time a connection and each answer of a stop are given: a stop of every machine does not wait long for one.
const OFF_WAIT: Duration = Duration::from_secs(2);

fn word(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(|s| s.chars().filter(|c| !c.is_control()).take(64).collect())
}

/// One actuator as the node says it (`GET /api/actuator?id=I`, or the `actuator` of an order). `None` when it is not that.
pub fn parse_actuator(v: &Value) -> Option<Value> {
    let id = v["id"]
        .as_u64()
        .filter(|i| (1..=u64::from(ACTUATORS)).contains(i))?;
    let configured = v["configured"].as_bool()?;
    let percent = v["percent"].as_u64().filter(|p| *p <= 100)?;
    let mode = word(v, "mode").filter(|m| m == "onoff" || m == "pwm")?;
    Some(json!({
        "id": id, "configured": configured, "mode": mode, "percent": percent,
        "timed_out": v["timed_out"].as_bool().unwrap_or(false),
    }))
}

/// The paste dispenser as the node says it. `None` when it is not that.
pub fn parse_dispenser(v: &Value) -> Option<Value> {
    let configured = v["configured"].as_bool()?;
    let phase = word(v, "phase")
        .filter(|p| matches!(p.as_str(), "idle" | "pulsing" | "retracting" | "priming"))?;
    Some(json!({
        "configured": configured, "phase": phase, "busy": v["busy"].as_bool().unwrap_or(true),
        "pulses": v["pulses"].as_u64().unwrap_or(0),
    }))
}

/// The result of the check of the head on itself. `None` when it is not that; a check is `ok` only when the node says so.
pub fn parse_selftest(v: &Value) -> Option<Value> {
    let ok = v["ok"].as_bool()?;
    let ran = v["ran"].as_bool()?;
    let why = word(v, "why")?;
    let checks: Vec<Value> = v["checks"]
        .as_array()?
        .iter()
        .take(MAX_CHECKS)
        .map(|c| {
            json!({
                "n": c["n"].as_u64().unwrap_or(0).min(255), "ok": c["ok"].as_bool() == Some(true),
                "code": word(c, "code").unwrap_or_default(), "result": word(c, "result").unwrap_or_default(),
            })
        })
        .collect();
    Some(json!({
        "ok": ok, "ran": ran, "why": why, "lights_ok": v["lights_ok"].as_bool() == Some(true),
        "lights_code": word(v, "lights_code").unwrap_or_default(), "checks": checks,
    }))
}

/// Whether the node answered an order of switching off with `200`, on a connection of its own, without an async runtime (the stop of every machine runs on threads).
fn send_off(address: &str, token: &str, path: &str) -> bool {
    let Ok(host) = crate::head::host_port(address) else {
        return false;
    };
    let Some(peer) = host.to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        return false;
    };
    let Ok(mut stream) = TcpStream::connect_timeout(&peer, OFF_WAIT) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(OFF_WAIT));
    let _ = stream.set_write_timeout(Some(OFF_WAIT));
    if stream
        .write_all(&crate::head::request_bytes("POST", path, &host, token))
        .is_err()
    {
        return false;
    }
    let mut buf = Vec::new();
    let mut chunk = [0u8; 1024];
    while buf.len() < 16 * 1024 {
        if let Some((status, _, _)) = crate::head::parse_head(&buf) {
            return status == 200;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return false,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    false
}

/// Asks a head node to stop, to end its dispenser and to switch every actuator off. True only when the node took the stop and every order: an actuator or a dispenser
/// that is not configured answers its "off" with `200` too. Every order is sent even when one before it failed.
pub fn switch_all_off(address: &str, token: &str) -> bool {
    let mut all = send_off(address, token, "/api/stop");
    all &= send_off(address, token, "/api/dispenser/stop");
    for id in 1..=ACTUATORS {
        all &= send_off(address, token, &format!("/api/actuator?id={id}&percent=0"));
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_words_of_the_contract_are_read_back() {
        let a = json!({"id": 2, "configured": true, "pin": 10, "mode": "pwm", "percent": 40, "level": 40, "timed_out": false, "extra": 1});
        assert_eq!(
            parse_actuator(&a),
            Some(
                json!({"id": 2, "configured": true, "mode": "pwm", "percent": 40, "timed_out": false})
            )
        );
        for bad in [
            json!(null),
            json!({"id": 9, "configured": true, "mode": "pwm", "percent": 0}),
            json!({"id": 1, "configured": true, "mode": "servo", "percent": 0}),
            json!({"id": 1, "configured": true, "mode": "pwm", "percent": 101}),
        ] {
            assert_eq!(parse_actuator(&bad), None, "{bad}");
        }
        assert!(parse_dispenser(&json!({"configured": false, "phase": "idle"})).is_some());
        assert_eq!(
            parse_dispenser(&json!({"configured": true, "phase": "x"})),
            None
        );
        let t = json!({"ok": false, "ran": true, "why": "failed", "lights_ok": true, "lights_code": "none",
            "checks": [{"n": 1, "ok": false, "code": "HEAD-T02", "result": "valve_makes_no_vacuum"}]});
        assert_eq!(parse_selftest(&t).unwrap()["checks"][0]["code"], "HEAD-T02");
        assert_eq!(parse_selftest(&json!({"ok": true})), None);
    }

    #[test]
    fn an_address_that_is_not_one_is_not_switched_off() {
        assert!(!switch_all_off("", "token"));
    }
}
