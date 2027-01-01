// =============================================================================
// EH3D-SERVER - tests/sigterm.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The real binary, stopped the way `systemctl stop` stops it: SIGTERM must end it in order (the machines that are running are stopped first) with a success
//! status, as Ctrl-C does. Only on systems that have signals.
#![cfg(unix)]

use std::io::{BufRead, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[test]
fn sigterm_stops_the_server_in_order_with_a_success_status() {
    stopped_with("plain", false, "-TERM");
}

#[test]
fn sigterm_ends_the_server_though_a_client_never_finishes_its_request() {
    stopped_with("held", true, "-TERM");
}

#[test]
fn a_lost_terminal_and_sigquit_stop_the_server_in_order_too() {
    // a test run that ignores SIGHUP hands that to the server, which then keeps it ignored
    let ignored = std::fs::read_to_string("/proc/self/status").is_ok_and(|s| {
        s.lines()
            .find_map(|l| l.strip_prefix("SigIgn:"))
            .and_then(|m| u64::from_str_radix(m.trim(), 16).ok())
            .is_some_and(|m| m & 1 != 0)
    });
    if !ignored {
        stopped_with("hangup", false, "-HUP");
    }
    stopped_with("quit", false, "-QUIT");
}

fn stopped_with(name: &str, held: bool, signal: &str) {
    let dir =
        std::env::temp_dir().join(format!("eh3d-server-sigterm-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("server.cfg");
    std::fs::write(
        &cfg,
        format!(
            "listen = 127.0.0.1:0\ndata_dir = {}\n",
            dir.join("data").display()
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_eh3d-server"))
        .arg("--config")
        .arg(&cfg)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let (tx, rx) = mpsc::channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });

    // it is up when it says it listens (the set-up code line comes first)
    let limit = Instant::now() + Duration::from_secs(30);
    let address = loop {
        let line = rx
            .recv_timeout(limit.saturating_duration_since(Instant::now()))
            .expect("the server did not say it was listening");
        if let Some((_, address)) = line.split_once("listening on ") {
            break address.trim().to_string();
        }
    };
    // a request whose body never comes: it is in progress for as long as the connection is open
    let _client = held.then(|| {
        let mut client = std::net::TcpStream::connect(&address).unwrap();
        client
            .write_all(b"POST /api/v1/auth/login HTTP/1.1\r\nHost: test\r\nContent-Type: application/json\r\nContent-Length: 100\r\n\r\n{")
            .unwrap();
        std::thread::sleep(Duration::from_millis(500));
        client
    });

    let sent = Command::new("kill")
        .arg(signal)
        .arg(child.id().to_string())
        .status()
        .unwrap();
    assert!(sent.success());

    let end = Instant::now() + Duration::from_secs(15);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > end {
            let _ = child.kill();
            panic!("the server did not stop on {signal}");
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    assert!(status.success(), "{status:?}");
    // the reader thread ends with the output of the process
    let rest: Vec<String> =
        std::iter::from_fn(|| rx.recv_timeout(Duration::from_secs(5)).ok()).collect();
    assert!(
        rest.iter().any(|l| l.contains("stopping")),
        "it says it is stopping: {rest:?}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
