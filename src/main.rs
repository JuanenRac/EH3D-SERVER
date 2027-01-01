// =============================================================================
// EH3D-SERVER - src/main.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! `eh3d-server [--config FILE]`: starts the EH3D server. It listens where `server.cfg` says (port 18200 by default), keeps its data in the
//! data folder and, while there is no user, shows a set-up code on this console to make the first administrator.

use std::path::PathBuf;

use eh3d_server::sync::Locked;
use eh3d_server::{api, config, state::AppState};

#[tokio::main]
async fn main() {
    let mut path: Option<PathBuf> = None;
    let mut check = false;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--config" => path = args.next().map(PathBuf::from),
            "--check" => check = true,
            "--version" | "-V" => {
                println!("eh3d-server {}", env!("CARGO_PKG_VERSION"));
                return;
            }
            "--help" | "-h" => {
                println!("eh3d-server [--config FILE] [--version]\n\nReads server.cfg (or FILE): listen, data_dir, session_hours, max_body_mb, keep_jobs, studio_dir and the rest of server.cfg.example.\nStops the machines that are running and exits on Ctrl-C, SIGTERM or a closed console, and (exit_on_panic) when a thread panics.");
                return;
            }
            other => {
                eprintln!("eh3d-server: unknown argument '{other}' (try --help)");
                std::process::exit(eh3d_server::check::EXIT_USAGE);
            }
        }
    }
    if check {
        let report = eh3d_server::check::verify(path.as_deref());
        for line in &report.lines {
            println!("{line}");
        }
        std::process::exit(report.exit_code());
    }
    let cfg = match config::load(path.as_deref()) {
        Ok(cfg) => cfg,
        Err(e) => {
            eprintln!("eh3d-server: {e}");
            // the file of the settings does not verify: the same code as `--check` gives
            std::process::exit(eh3d_server::check::EXIT_NOT_VERIFIED);
        }
    };
    let state = match AppState::open(cfg.clone()) {
        Ok(state) => state,
        Err(e) => {
            eprintln!(
                "eh3d-server: cannot open the data in {}: {e}",
                cfg.data_dir.display()
            );
            std::process::exit(1);
        }
    };
    eh3d_server::panic::install(state.clone());
    // the file the settings route writes: the one that was read
    state.set_settings_file(path.clone().unwrap_or_else(|| PathBuf::from("server.cfg")));
    if let Some(code) = state.auth.locked().setup_code() {
        println!("SETUP: this server has no user yet. Make the administrator with POST /api/v1/setup and the set-up code {code}");
    }
    // this computer only, unless server.cfg names a network address or the switch `network_open` (kept in policy.json) opens the network
    let address = cfg.bind_address(state.policy.get().network_open);
    let listener = match tokio::net::TcpListener::bind(address).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("eh3d-server: cannot listen on {address}: {e}");
            std::process::exit(1);
        }
    };
    // the signals are taken before the server says it listens: a SIGTERM that comes right after must not find the default action
    let stop = shutdown_signal();
    println!(
        "eh3d-server {} listening on {}",
        env!("CARGO_PKG_VERSION"),
        listener.local_addr().unwrap_or(address)
    );
    // the announcement on the local network answers only while its switch is on (off by default)
    let _announcer = eh3d_server::mdns::spawn(state.clone(), address);
    // the nodes of the pick-and-place machines are asked only while their switch is on (off by default)
    let _node_poller = eh3d_server::pnp_nodes::spawn(state.clone());
    // the 3D printers are read only while their switch is on (off by default), and nothing is ever asked of them but their state
    let _printer_poller = eh3d_server::printers::spawn(state.clone());
    // notices on a phone are sent only while their switch is on (off by default)
    let _pusher = eh3d_server::push::spawn(state.clone());
    // the state is published on an MQTT broker only while its switch is on (off by default); nothing is ever taken from it
    let _publisher = eh3d_server::mqtt_publish::spawn(state.clone());
    // systemd is told that the server works only when the unit asks for it (`WatchdogSec`)
    let _watchdog = eh3d_server::watchdog::spawn(state.clone());
    let app = api::router(state.clone());
    let stopper = state.clone();
    let served = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        stop.await;
        println!("eh3d-server: stopping; the machines that are running are stopped first");
        let stopper = stopper.clone();
        let _ = tokio::task::spawn_blocking(move || stopper.stop_all()).await;
        // the machines are stopped: a client that keeps listening (the stream of events, a camera, a request half sent) does not keep the server alive
        tokio::spawn(async {
            tokio::time::sleep(std::time::Duration::from_secs(SHUTDOWN_GRACE_S)).await;
            println!("eh3d-server: clients are still connected; closing");
            std::process::exit(0);
        });
    });
    if let Err(e) = served.await {
        eprintln!("eh3d-server: {e}; the machines that are running are stopped first");
        let stopper = state.clone();
        let _ = tokio::task::spawn_blocking(move || stopper.stop_all()).await;
        std::process::exit(1);
    }
}

/// How long the connections still open have to end once the machines are stopped.
const SHUTDOWN_GRACE_S: u64 = 5;

/// Waits for the request to stop: Ctrl-C, SIGTERM (what `systemctl stop` and a container send), SIGQUIT or a lost terminal (SIGHUP, unless the server was
/// started with it ignored, as `nohup` does); on Windows Ctrl-C, Ctrl-Break, the console being closed or the computer shutting down. Either way the machines
/// that are running are stopped first. Nothing can do that for a killed process, a crash that ends it or a power cut.
/// The handlers are installed when this is called, not when the result is first polled.
#[allow(clippy::manual_async_fn)] // not an `async fn` on purpose: the handlers must be installed when it is called
fn shutdown_signal() -> impl std::future::Future<Output = ()> {
    let (told, mut heard) = tokio::sync::mpsc::channel::<()>(1);
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut kinds = vec![SignalKind::terminate(), SignalKind::quit()];
        if !std::fs::read_to_string("/proc/self/status").is_ok_and(|s| hangup_ignored(&s)) {
            kinds.push(SignalKind::hangup());
        }
        for mut wanted in kinds.into_iter().filter_map(|kind| signal(kind).ok()) {
            let told = told.clone();
            tokio::spawn(async move {
                if wanted.recv().await.is_some() {
                    let _ = told.send(()).await;
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use tokio::signal::windows::{ctrl_break, ctrl_close, ctrl_shutdown};
        macro_rules! watch {
            ($event:expr) => {
                if let Ok(mut wanted) = $event {
                    let told = told.clone();
                    tokio::spawn(async move {
                        if wanted.recv().await.is_some() {
                            let _ = told.send(()).await;
                        }
                    });
                }
            };
        }
        watch!(ctrl_break());
        watch!(ctrl_close());
        watch!(ctrl_shutdown());
    }
    drop(told);
    async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            Some(()) = heard.recv() => {}
        }
    }
}

/// Whether `/proc/<pid>/status` says that SIGHUP is ignored (bit 0 of `SigIgn`).
#[cfg(any(unix, test))]
fn hangup_ignored(status: &str) -> bool {
    status
        .lines()
        .find_map(|l| l.strip_prefix("SigIgn:"))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok())
        .is_some_and(|mask| mask & 1 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hangup_that_was_ignored_at_the_start_stays_ignored() {
        assert!(hangup_ignored("Name:\tx\nSigIgn:\t0000000000001001\n"));
        assert!(!hangup_ignored("SigIgn:\t0000000000001000\n"));
        assert!(!hangup_ignored("Name:\tx\n"));
    }
}
