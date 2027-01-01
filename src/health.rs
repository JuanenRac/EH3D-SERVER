// =============================================================================
// EH3D-SERVER - src/health.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The health of the computer the server runs on: processor, memory, disk of the data folder and temperature. They are read from what the system already offers
//! (`/proc`, `/sys/class/thermal` and `df`; on Windows the calls of the system for memory and disk), with no privilege; what a system does not offer is `null`,
//! never a made-up figure. Windows gives no temperature to a program without administrator rights that could be trusted, so there it is always `null`.

use std::path::Path;
use std::time::Duration;

use serde_json::{json, Value};

/// The days before the end of the certificate from which it is warned about.
pub const CERTIFICATE_WARN_DAYS: u64 = 30;

/// Whether the certificate that ends at `not_after` has to be made again soon, or has ended already.
pub fn certificate_ends_soon(not_after: u64, now: u64) -> bool {
    not_after.saturating_sub(now) <= CERTIFICATE_WARN_DAYS * 86_400
}

/// What `timedatectl` answers about the clock: `yes` or `no`; anything else says nothing.
#[cfg(any(target_os = "linux", test))]
fn clock_answer(text: &str) -> Option<bool> {
    match text.trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

/// Whether the clock of the computer is kept in step with a time server (it works with `systemd-timesyncd` and with chrony); `None` where it cannot be asked.
#[cfg(target_os = "linux")]
fn clock_synchronized() -> Option<bool> {
    let out = std::process::Command::new("timedatectl")
        .args(["show", "-p", "NTPSynchronized", "--value"])
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    clock_answer(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(not(target_os = "linux"))]
fn clock_synchronized() -> Option<bool> {
    None
}

/// The hours without a new copy of the data from which it is warned about: the copy is nightly, so two nights have failed.
pub const BACKUP_WARN_HOURS: u64 = 48;

/// The folder of the nightly copies: `dest` of `backup.cfg`, else the usual one.
fn backup_folder(backup_cfg: &str) -> std::path::PathBuf {
    backup_cfg
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, _)| key.trim() == "dest")
        .map_or("/var/backups/eh3d-server", |(_, value)| value.trim())
        .into()
}

/// How many hours ago the newest copy in `folder` was made; with no copy yet, how long the folder has been as it is. `None` where there is no such folder
/// (no nightly copy is set up) or it cannot be read.
fn backup_age_hours(folder: &Path, now: std::time::SystemTime) -> Option<u64> {
    let newest = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            name.starts_with("eh3d-data-")
                && (name.ends_with(".tar.gz") || name.ends_with(".tar.gz.gpg"))
        })
        .filter_map(|entry| entry.metadata().and_then(|m| m.modified()).ok())
        .max()
        .or_else(|| std::fs::metadata(folder).and_then(|m| m.modified()).ok())?;
    Some(now.duration_since(newest).unwrap_or_default().as_secs() / 3600)
}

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
#[cfg(any(not(windows), test))]
fn kilobytes(text: &str, name: &str) -> Option<u64> {
    text.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(':'))?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

#[cfg(any(not(windows), test))]
fn memory(meminfo: &str) -> Option<Value> {
    memory_figures(
        kilobytes(meminfo, "MemTotal")?,
        kilobytes(meminfo, "MemAvailable")?,
    )
}

fn memory_figures(total: u64, available: u64) -> Option<Value> {
    if total == 0 {
        return None;
    }
    let available = available.min(total);
    Some(json!({
        "total_mb": total / 1024,
        "available_mb": available / 1024,
        "used_pct": one_decimal((total - available) as f64 * 100.0 / total as f64),
    }))
}

/// The second line of `df -Pk <folder>`: file system, blocks of 1 kB, used, available, capacity, mount point.
#[cfg(any(not(windows), test))]
fn disk(df: &str) -> Option<Value> {
    let fields: Vec<&str> = df.lines().nth(1)?.split_whitespace().collect();
    disk_figures(
        fields.get(1)?.parse().ok()?,
        fields.get(2)?.parse().ok()?,
        fields.get(3)?.parse().ok()?,
    )
}

/// From kilobytes: the size, what is used and what the user of the server can still write.
fn disk_figures(total: u64, used: u64, free: u64) -> Option<Value> {
    // the share is over what an ordinary user can use, as `df` says it
    let usable = used.checked_add(free).filter(|u| *u > 0)?;
    Some(json!({
        "total_mb": total / 1024,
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

#[cfg(windows)]
mod windows {
    // memory and disk have no form in the standard library; each call fills values owned here, from a size or a path that are checked here
    #![allow(unsafe_code)]

    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    use windows_sys::Win32::System::ProcessStatus::{
        K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
    };
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// (total, available) bytes of physical memory.
    pub(super) fn memory() -> Option<(u64, u64)> {
        // SAFETY: a structure of numbers, for which zero is a value
        let mut status: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        status.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        // SAFETY: the structure is ours and says its own size
        let read = unsafe { GlobalMemoryStatusEx(&mut status) };
        (read != 0).then_some((status.ullTotalPhys, status.ullAvailPhys))
    }

    /// (total, free, free for the user of the server) bytes of the volume that holds `folder`, which may be mounted in a folder or on the network.
    pub(super) fn disk(folder: &Path) -> Option<(u64, u64, u64)> {
        // the path of a share has to end with a separator
        let mut path: Vec<u16> = folder.join("").as_os_str().encode_wide().collect();
        if path.contains(&0) {
            return None;
        }
        path.push(0);
        let (mut for_user, mut total, mut free) = (0, 0, 0);
        // SAFETY: the path ends with a zero and the three numbers are ours
        let read =
            unsafe { GetDiskFreeSpaceExW(path.as_ptr(), &mut for_user, &mut total, &mut free) };
        (read != 0).then_some((total, free, for_user))
    }

    /// The bytes of physical memory the server holds.
    pub(super) fn process_memory() -> Option<u64> {
        // SAFETY: a structure of numbers, for which zero is a value
        let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: the handle of the own process needs no closing; the structure is ours and its size is given
        let read = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) };
        (read != 0).then_some(counters.WorkingSetSize as u64)
    }
}

#[cfg(windows)]
fn memory_of_the_computer() -> Option<Value> {
    let (total, available) = windows::memory()?;
    memory_figures(total / 1024, available / 1024)
}

#[cfg(not(windows))]
fn memory_of_the_computer() -> Option<Value> {
    read("/proc/meminfo").and_then(|m| memory(&m))
}

#[cfg(windows)]
fn memory_of_the_server_kb() -> Option<u64> {
    windows::process_memory().map(|bytes| bytes / 1024)
}

#[cfg(not(windows))]
fn memory_of_the_server_kb() -> Option<u64> {
    read("/proc/self/status").and_then(|s| kilobytes(&s, "VmRSS"))
}

#[cfg(windows)]
fn disk_of(folder: &Path) -> Option<Value> {
    let (total, free, for_user) = windows::disk(folder)?;
    disk_figures(
        total / 1024,
        total.saturating_sub(free) / 1024,
        for_user / 1024,
    )
}

#[cfg(not(windows))]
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
    // codes of the log-in and expiry dates go wrong with a clock that is off
    if figures["clock_synchronized"].as_bool() == Some(false) {
        found.push("clock_not_synced");
    }
    if over(&figures["backup_age_hours"], BACKUP_WARN_HOURS as f64) {
        found.push("backup_old");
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
    let process = memory_of_the_server_kb().map(|kb| json!({ "memory_mb": kb / 1024 }));
    json!({
        "cpu": {
            "cores": std::thread::available_parallelism().map(std::num::NonZeroUsize::get).ok(),
            "usage_pct": usage,
            "load_1m": load,
        },
        "memory": memory_of_the_computer(),
        "disk": disk_of(data_dir),
        // on Windows that path would be a folder of the current drive
        "temperature_c": (!cfg!(windows)).then(|| temperature(Path::new("/sys/class/thermal"))).flatten(),
        "process": process,
        "clock_synchronized": clock_synchronized(),
        "backup_age_hours": backup_age_hours(
            &backup_folder(&read("/etc/eh3d-server/backup.cfg").unwrap_or_default()),
            std::time::SystemTime::now(),
        ),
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
    fn counts_that_say_nothing_give_no_figure() {
        assert_eq!(memory_figures(0, 0), None);
        assert_eq!(disk_figures(1000, 0, 0), None);
        assert_eq!(disk_figures(1000, u64::MAX, 1), None);
        // more available than there is counts as nothing in use
        assert_eq!(
            memory_figures(2048, 4096),
            Some(json!({"total_mb": 2, "available_mb": 2, "used_pct": 0.0}))
        );
    }

    #[cfg(windows)]
    #[test]
    fn windows_gives_memory_and_disk_and_no_temperature() {
        let got = figures(&std::env::temp_dir());
        let number = |group: &str, key: &str| got[group][key].as_u64().unwrap();
        assert!(number("memory", "total_mb") > 0, "{got}");
        assert!(number("memory", "available_mb") <= number("memory", "total_mb"));
        assert!(number("disk", "total_mb") > 0, "{got}");
        assert!(number("disk", "free_mb") <= number("disk", "total_mb"));
        for group in ["memory", "disk"] {
            let used = got[group]["used_pct"].as_f64().unwrap();
            assert!((0.0..=100.0).contains(&used), "{got}");
        }
        assert!(number("process", "memory_mb") > 0, "{got}");
        assert!(got["temperature_c"].is_null(), "{got}");
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_that_is_not_there_has_no_disk_on_windows() {
        let missing = std::env::temp_dir()
            .join("eh3d-health-no-such-folder")
            .join("x");
        assert_eq!(disk_of(&missing), None);
    }

    #[test]
    fn a_clock_that_is_not_kept_in_step_and_a_certificate_near_its_end_are_seen() {
        assert_eq!(clock_answer("no\n"), Some(false));
        assert_eq!(clock_answer("yes\n"), Some(true));
        assert_eq!(clock_answer(""), None);
        let off = json!({"clock_synchronized": false});
        assert_eq!(warnings(&off, 90, 80), vec!["clock_not_synced"]);
        assert!(warnings(&json!({"clock_synchronized": null}), 90, 80).is_empty());
        let now = 1_000_000;
        assert!(certificate_ends_soon(now + 10 * 86_400, now));
        assert!(certificate_ends_soon(now - 1, now));
        assert!(!certificate_ends_soon(now + 31 * 86_400, now));
    }

    #[test]
    fn a_nightly_copy_that_has_not_been_made_for_two_days_is_warned_about() {
        assert_eq!(
            backup_folder("# x\nkeep = 3\ndest = /mnt/copies\n"),
            std::path::PathBuf::from("/mnt/copies")
        );
        assert_eq!(
            backup_folder(""),
            std::path::PathBuf::from("/var/backups/eh3d-server")
        );
        let dir = std::env::temp_dir().join(format!("eh3d-copies-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let now = std::time::SystemTime::now();
        assert_eq!(backup_age_hours(&dir, now), None);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("eh3d-data-20000101-000000.tar.gz.gpg"), "x").unwrap();
        let later = now + Duration::from_secs(72 * 3600);
        assert!(backup_age_hours(&dir, later).is_some_and(|h| (71..=72).contains(&h)));
        assert_eq!(
            warnings(&json!({"backup_age_hours": 72}), 90, 80),
            vec!["backup_old"]
        );
        assert!(warnings(&json!({"backup_age_hours": 20}), 90, 80).is_empty());
        assert!(warnings(&json!({"backup_age_hours": null}), 90, 80).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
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
