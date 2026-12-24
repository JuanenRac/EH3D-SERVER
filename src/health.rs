// =============================================================================
// EH3D-SERVER - src/health.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The health of the computer the server runs on: processor, memory, disk of the data folder and temperature. They are read from what the system already offers
//! (`/proc`, `/sys/class/thermal` and `df`), with no library and no privilege; what a system does not offer is `null`, never a made-up figure.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

/// The share of memory in use, in per cent, from which it is warned about.
pub const MEMORY_WARN_PCT: f64 = 90.0;

/// (busy, total) of the first line of `/proc/stat`.
fn processor_times(stat: &str) -> Option<(u64, u64)> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    // user, nice, system, idle, iowait, irq, softirq, steal; the guest figures that may follow are already inside user and nice
    let times: Vec<u64> = line
        .split_whitespace()
        .skip(1)
        .take(8)
        .map_while(|t| t.parse().ok())
        .collect();
    if times.len() < 4 {
        return None;
    }
    let total: u64 = times.iter().sum();
    let idle = times[3] + times.get(4).copied().unwrap_or(0);
    Some((total.saturating_sub(idle), total))
}

fn busy_pct(before: (u64, u64), after: (u64, u64)) -> Option<f64> {
    let total = after.1.checked_sub(before.1).filter(|t| *t > 0)?;
    Some(one_decimal(
        after.0.saturating_sub(before.0) as f64 * 100.0 / total as f64,
    ))
}

fn one_decimal(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

/// The kilobytes of a line `Name:   123 kB`.
fn kilobytes(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn memory(meminfo: &str) -> Option<Value> {
    let total = kilobytes(meminfo, "MemTotal").filter(|t| *t > 0)?;
    let available = kilobytes(meminfo, "MemAvailable")?.min(total);
    Some(json!({
        "total_mb": total / 1024,
        "available_mb": available / 1024,
        "used_pct": one_decimal((total - available) as f64 * 100.0 / total as f64),
    }))
}

/// The second line of `df -Pk <folder>`: file system, blocks of 1 kB, used, available, capacity, mount point.
fn disk(df: &str) -> Option<Value> {
    let fields: Vec<&str> = df.lines().nth(1)?.split_whitespace().collect();
    let used: u64 = fields.get(2)?.parse().ok()?;
    let free: u64 = fields.get(3)?.parse().ok()?;
    // the share is over what an ordinary user can use, as `df` says it
    let usable = used.checked_add(free).filter(|u| *u > 0)?;
    Some(json!({
        "total_mb": fields.get(1)?.parse::<u64>().ok()? / 1024,
        "free_mb": free / 1024,
        "used_pct": one_decimal(used as f64 * 100.0 / usable as f64),
    }))
}

/// Degrees from the text of a thermal zone (thousandths of a degree).
fn degrees(text: &str) -> Option<f64> {
    let value = text.trim().parse::<i64>().ok()? as f64 / 1000.0;
    (-40.0..=150.0).contains(&value).then_some(value)
}

fn temperature(thermal: &Path) -> Option<f64> {
    std::fs::read_dir(thermal)
        .ok()?
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .filter_map(|e| degrees(&std::fs::read_to_string(e.path().join("temp")).ok()?))
        .fold(None, |highest: Option<f64>, t| {
            Some(highest.map_or(t, |h| h.max(t)))
        })
        .map(one_decimal)
}

fn read(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn disk_of(folder: &Path) -> Option<Value> {
    if !cfg!(unix) {
        return None;
    }
    let out = std::process::Command::new("df")
        .arg("-Pk")
        .arg(folder)
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    disk(&String::from_utf8_lossy(&out.stdout))
}

/// Which figures are over their threshold: `disk_high`, `temperature_high`, `memory_high`.
pub fn warnings(figures: &Value, disk_warn_pct: u64, temp_warn_c: u64) -> Vec<&'static str> {
    let over = |value: &Value, limit: f64| value.as_f64().is_some_and(|v| v >= limit);
    let mut found = Vec::new();
    if over(&figures["disk"]["used_pct"], disk_warn_pct as f64) {
        found.push("disk_high");
    }
    if over(&figures["temperature_c"], temp_warn_c as f64) {
        found.push("temperature_high");
    }
    if over(&figures["memory"]["used_pct"], MEMORY_WARN_PCT) {
        found.push("memory_high");
    }
    found
}

/// The figures of this computer. It takes a fifth of a second (the processor is read twice): call it off the threads of the server.
pub fn figures(data_dir: &Path) -> Value {
    let before = read("/proc/stat").and_then(|s| processor_times(&s));
    if before.is_some() {
        std::thread::sleep(Duration::from_millis(200));
    }
    let after = read("/proc/stat").and_then(|s| processor_times(&s));
    let usage = before.zip(after).and_then(|(a, b)| busy_pct(a, b));
    let load = read("/proc/loadavg").and_then(|l| {
        l.split_whitespace()
            .next()
            .and_then(|v| v.parse::<f64>().ok())
    });
    let process = read("/proc/self/status")
        .and_then(|s| kilobytes(&s, "VmRSS"))
        .map(|kb| json!({ "memory_mb": kb / 1024 }));
    json!({
        "cpu": {
            "cores": std::thread::available_parallelism().map(std::num::NonZeroUsize::get).ok(),
            "usage_pct": usage,
            "load_1m": load,
        },
        "memory": read("/proc/meminfo").and_then(|m| memory(&m)),
        "disk": disk_of(data_dir),
        "temperature_c": temperature(Path::new("/sys/class/thermal")),
        "process": process,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_processor_is_the_share_of_time_that_was_not_idle() {
        let before = processor_times("cpu  100 0 100 700 100 0 0 0 5 0\ncpu0 1 2 3 4\n").unwrap();
        assert_eq!(before, (200, 1000));
        let after = processor_times("cpu  200 0 200 1400 200 0 0 0 5 0\n").unwrap();
        assert_eq!(busy_pct(before, after), Some(20.0));
        assert_eq!(busy_pct(after, after), None);
        assert_eq!(processor_times("intr 1 2 3\n"), None);
    }

    #[test]
    fn memory_and_disk_are_read_from_what_the_system_writes() {
        let meminfo = "MemTotal:        4096000 kB\nMemFree: 1 kB\nMemAvailable:    1024000 kB\n";
        assert_eq!(
            memory(meminfo),
            Some(json!({"total_mb": 4000, "available_mb": 1000, "used_pct": 75.0}))
        );
        assert_eq!(memory("MemTotal: 0 kB\n"), None);
        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/root 30720000 20480000 5120000 80% /\n";
        assert_eq!(
            disk(df),
            Some(json!({"total_mb": 30000, "free_mb": 5000, "used_pct": 80.0}))
        );
        assert_eq!(disk("Filesystem\n"), None);
    }

    #[test]
    fn a_temperature_that_is_not_one_is_left_out_and_the_thresholds_warn() {
        assert_eq!(degrees("48250\n"), Some(48.25));
        assert_eq!(degrees("999999"), None);
        assert_eq!(degrees("n/a"), None);
        let figures = json!({"disk": {"used_pct": 90.0}, "temperature_c": 79.9, "memory": null});
        assert_eq!(warnings(&figures, 90, 80), vec!["disk_high"]);
        assert_eq!(warnings(&figures, 95, 70), vec!["temperature_high"]);
        assert!(warnings(&json!({}), 1, 1).is_empty());
    }
}
