// =============================================================================
// EH3D-SERVER - src/watchdog.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Tells systemd that the server still works, so that a server that hangs without ending is started again.
//!
//! It does nothing unless the unit asks for it with `WatchdogSec=` (the unit of `deploy/` has the line, commented out): systemd then gives the address to tell
//! (`NOTIFY_SOCKET`) and the time (`WATCHDOG_USEC`). The word is sent only after the books of the jobs and of the logins could be taken, so a server that is
//! stuck holding one of them stops saying it.

use std::sync::Arc;
use std::time::Duration;

use crate::state::AppState;
use crate::sync::Locked;

/// How often to say it: three times in the time systemd waits; `None` when `WATCHDOG_USEC` asks for nothing.
fn every(watchdog_usec: Option<&str>) -> Option<Duration> {
    let usec: u64 = watchdog_usec?.trim().parse().ok()?;
    (usec >= 3_000_000).then(|| Duration::from_micros(usec / 3))
}

/// Sends `WATCHDOG=1` to the socket of systemd. An abstract address (`@...`) is not used by a service of the system and is not served.
#[cfg(unix)]
fn notify(socket: &std::path::Path) -> std::io::Result<()> {
    let sender = std::os::unix::net::UnixDatagram::unbound()?;
    sender.send_to(b"WATCHDOG=1", socket)?;
    Ok(())
}

#[cfg(not(unix))]
fn notify(_socket: &std::path::Path) -> std::io::Result<()> {
    Ok(())
}

/// Starts the task that tells systemd; `None` when nobody asked for it.
pub fn spawn(state: Arc<AppState>) -> Option<tokio::task::JoinHandle<()>> {
    let every = every(std::env::var("WATCHDOG_USEC").ok().as_deref())?;
    let socket = std::path::PathBuf::from(std::env::var_os("NOTIFY_SOCKET")?);
    Some(tokio::spawn(async move {
        loop {
            let looked = state.clone();
            let alive = tokio::task::spawn_blocking(move || {
                drop(looked.jobs.locked());
                drop(looked.auth.locked());
            })
            .await
            .is_ok();
            if alive {
                if let Err(e) = notify(&socket) {
                    eprintln!("eh3d-server: cannot tell the watchdog: {e}");
                }
            }
            tokio::time::sleep(every).await;
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_watchdog_is_told_three_times_in_its_time_and_not_at_all_unless_asked() {
        assert_eq!(every(Some("30000000")), Some(Duration::from_secs(10)));
        assert_eq!(every(Some("1000")), None);
        assert_eq!(every(Some("soon")), None);
        assert_eq!(every(None), None);
    }

    #[cfg(unix)]
    #[test]
    fn the_word_reaches_the_socket() {
        let dir = std::env::temp_dir().join(format!("eh3d-watchdog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("notify");
        let heard = std::os::unix::net::UnixDatagram::bind(&path).unwrap();
        notify(&path).unwrap();
        let mut word = [0u8; 32];
        let n = heard.recv(&mut word).unwrap();
        assert_eq!(&word[..n], b"WATCHDOG=1");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
