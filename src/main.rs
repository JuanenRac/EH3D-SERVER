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
                println!("eh3d-server [--config FILE] [--version]\n\nReads server.cfg (or FILE): listen, data_dir, session_hours, max_body_mb, keep_jobs, studio_dir and the rest of server.cfg.example.\nStops the machines that are running and exits on Ctrl-C or SIGTERM, and (exit_on_panic) when a thread panics.");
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
        eprintln!("eh3d-server: {e}");
        std::process::exit(1);
    }
}

/// How long the connections still open have to end once the machines are stopped.
const SHUTDOWN_GRACE_S: u64 = 5;

/// Waits for the request to stop: Ctrl-C, or SIGTERM, which is what `systemctl stop` and a container send. Either way the machines that are running are stopped first.
/// The handlers are installed when this is called, not when the result is first polled.
#[allow(clippy::manual_async_fn)] // not an `async fn` on purpose: the handlers must be installed when it is called
fn shutdown_signal() -> impl std::future::Future<Output = ()> {
    #[cfg(unix)]
    let term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    async move {
        #[cfg(unix)]
        if let Some(mut term) = term {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
        let _ = tokio::signal::ctrl_c().await;
    }
}
