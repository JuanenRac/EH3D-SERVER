// =============================================================================
// EH3D-SERVER - tests/printers_voice.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The voice of the notices of a printer (`GET /api/v1/printers/{id}/access/voice`), through the real router, with a Moonraker in memory and a small script in the place
//! of a speech engine. Nothing is connected to a real printer, and no real speech engine is run.

mod common;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, send, server_with, Server};
use eh3d_server::printers::poll_all;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const VOICE: &str = "/api/v1/printers/k1/access/voice";

/// A WAV header with a little silence: all the server asks of what the program writes.
fn wav() -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(60u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.resize(64, 0);
    bytes
}

/// Writes a program that reads its input and then does `what` (`wav`, `fail`, `text` or `slow`).
fn program(dir: &Path, what: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let audio = dir.join("audio.wav");
    std::fs::write(&audio, wav()).unwrap();
    let noise = dir.join("noise.bin");
    std::fs::write(
        &noise,
        b"this is not a wav file, it is a long enough sentence",
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(format!("speak-{what}.sh"));
        let body = match what {
            "wav" => format!("#!/bin/sh\ncat > /dev/null\ncat '{}'\n", audio.display()),
            "text" => format!("#!/bin/sh\ncat > /dev/null\ncat '{}'\n", noise.display()),
            "slow" => "#!/bin/sh\nexec sleep 20\n".to_string(),
            _ => "#!/bin/sh\ncat > /dev/null\nexit 3\n".to_string(),
        };
        std::fs::write(&path, body).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }
    #[cfg(windows)]
    {
        let path = dir.join(format!("speak-{what}.cmd"));
        let body = match what {
            "wav" => format!("@echo off\r\ntype \"{}\"\r\n", audio.display()),
            "text" => format!("@echo off\r\ntype \"{}\"\r\n", noise.display()),
            "slow" => "@echo off\r\nping -n 21 127.0.0.1 > nul\r\n".to_string(),
            _ => "@echo off\r\nexit /b 3\r\n".to_string(),
        };
        std::fs::write(&path, body).unwrap();
        path
    }
}

fn set_up(name: &str, what: &str, on: bool) -> Server {
    let dir = std::env::temp_dir().join(format!("eh3d-voice-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let tool = program(&dir, what);
    // only the program that is meant to be too slow gets a short limit: a loaded runner takes more than a second to start a script
    let limit = if what == "slow" { 1 } else { 15 };
    server_with(name, move |c| {
        c.printers_enabled = true;
        c.printer_timeout_s = 2;
        c.voice_engine = on;
        c.voice_program = Some(tool);
        c.voice_timeout_s = limit;
    })
}

async fn moonraker(body: Arc<Mutex<String>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let body = body.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 1024];
                while !buffer.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buffer.extend_from_slice(&chunk[..n]),
                    }
                }
                let text = String::from_utf8_lossy(&buffer).to_string();
                let first = text.lines().next().unwrap_or("").to_string();
                let answer = if first.contains("/server/webcams/list") {
                    json!({"result": {"webcams": []}}).to_string()
                } else {
                    body.lock().unwrap().clone()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{answer}",
                    answer.len()
                );
                let _ = stream.write_all(reply.as_bytes()).await;
            });
        }
    });
    address
}

fn klipper(state: &str) -> String {
    json!({"result": {"status": {
        "extruder": {"temperature": 205.0, "target": 210.0}, "heater_bed": {"temperature": 60.0, "target": 60.0},
        "print_stats": {"state": state, "filename": "part.gcode", "print_duration": 100.0, "message": "Heater decoupled"},
        "virtual_sdcard": {"progress": 0.5}, "webhooks": {"state": "ready"},
    }}})
    .to_string()
}

async fn with_printer(s: &Server, boss: &str, state: &str) {
    let body = Arc::new(Mutex::new(klipper(state)));
    let address = moonraker(body).await;
    let (status, v) = call(
        s,
        Method::POST,
        "/api/v1/printers",
        Some(boss),
        Some(json!({"id": "k1", "name": "Klipper", "family": "moonraker", "link": "lan", "address": address})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{v}");
    for handle in poll_all(&s.state) {
        tokio::time::timeout(Duration::from_secs(30), handle)
            .await
            .expect("a reading ends")
            .unwrap();
    }
}

async fn ask(s: &Server, token: &str, path: &str) -> common::Reply {
    send(s, Method::GET, path, Some(token), &[], None, None).await
}

#[tokio::test]
async fn with_the_switch_off_the_voice_is_refused_and_the_notice_says_so() {
    let s = set_up("voice-off", "wav", false);
    let boss = admin(&s).await;
    with_printer(&s, &boss, "error").await;
    let r = ask(&s, &boss, VOICE).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["error"], "voice_off");
    let (status, v) = call(
        &s,
        Method::GET,
        "/api/v1/printers/k1/access",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{v}");
    assert_eq!(v["voice"], json!({"offered": false}));
    assert!(!v["speak"].as_str().unwrap().is_empty());
}

#[tokio::test]
async fn the_switch_is_turned_on_with_a_confirmation_and_then_an_urgent_notice_is_a_wav() {
    let s = set_up("voice-on", "wav", false);
    let boss = admin(&s).await;
    with_printer(&s, &boss, "error").await;
    let put = |confirm: bool| {
        call(
            &s,
            Method::PUT,
            "/api/v1/auth/policy",
            Some(&boss),
            Some(
                json!({"key": "voice_engine", "value": true, "confirm_weak": confirm, "account_password": "una-clave-larga"}),
            ),
        )
    };
    let (status, v) = put(false).await;
    assert_eq!(
        (status, v["error"].as_str()),
        (StatusCode::CONFLICT, Some("weak_confirm_required"))
    );
    let (status, v) = put(true).await;
    assert_eq!(status, StatusCode::OK, "{v}");
    let r = ask(&s, &boss, VOICE).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{}",
        String::from_utf8_lossy(&r.bytes)
    );
    assert_eq!(r.headers["content-type"], "audio/wav");
    assert_eq!(r.headers["cache-control"], "no-store");
    assert_eq!(r.bytes, wav());
    let r = ask(&s, &boss, &format!("{VOICE}?lang=pt-PT")).await;
    assert_eq!(r.status, StatusCode::OK);
    let r = ask(&s, &boss, &format!("{VOICE}?lang=xx")).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_printer_with_nothing_urgent_has_nothing_to_say() {
    let s = set_up("voice-calm", "wav", true);
    let boss = admin(&s).await;
    with_printer(&s, &boss, "printing").await;
    let r = ask(&s, &boss, VOICE).await;
    assert_eq!(r.status, StatusCode::NO_CONTENT);
    assert!(r.bytes.is_empty());
    let r = ask(&s, &boss, "/api/v1/printers/nobody/access/voice").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_program_that_fails_or_writes_no_wav_or_is_too_slow_is_a_bad_gateway() {
    for what in ["fail", "text", "slow"] {
        let s = set_up(&format!("voice-{what}"), what, true);
        let boss = admin(&s).await;
        with_printer(&s, &boss, "error").await;
        let r = ask(&s, &boss, VOICE).await;
        assert_eq!(r.status, StatusCode::BAD_GATEWAY, "{what}");
        assert_eq!(r.json()["error"], "voice_failed", "{what}");
    }
}

#[tokio::test]
async fn without_a_program_the_voice_is_off_even_with_the_switch_on() {
    let s = server_with("voice-unset", |c| {
        c.printers_enabled = true;
        c.printer_timeout_s = 2;
        c.voice_engine = true;
    });
    let boss = admin(&s).await;
    with_printer(&s, &boss, "error").await;
    let r = ask(&s, &boss, VOICE).await;
    assert_eq!(r.status, StatusCode::CONFLICT);
    assert_eq!(r.json()["error"], "voice_off");
    let (_, v): (StatusCode, Value) = call(
        &s,
        Method::GET,
        "/api/v1/printers/k1/access",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(v["voice"], json!({"offered": false}));
}
