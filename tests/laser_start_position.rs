// =============================================================================
// EH3D-SERVER - tests/laser_start_position.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! A laser job goes to its controller only from the place it was analysed from, through the whole server, against a double of a GRBL controller over TCP whose head
//! is somewhere else. No machine is involved.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
use serde_json::{json, Value};

/// When the double says where the work origin is.
#[derive(Clone, Copy)]
enum Origin {
    /// In every report.
    Always,
    /// Only to a question that follows the one before at once, as a job asks before it goes: the link, which asks every 100 ms, never learns the position.
    OnlyWhenAskedAgain,
}

/// An idle controller whose head is at the machine position X12.5 Y3 with its work origin at X2 Y1, so at the work position X10.5 Y2. It answers no line.
fn controller(origin: Origin) -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let all = heard.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let all = all.clone();
            std::thread::spawn(move || {
                let mut one = [0u8; 1];
                let mut before: Option<Instant> = None;
                while let Ok(1) = c.read(&mut one) {
                    all.lock().unwrap().push(one[0]);
                    if one[0] != b'?' {
                        continue;
                    }
                    let tells = match origin {
                        Origin::Always => true,
                        Origin::OnlyWhenAskedAgain => {
                            before.is_some_and(|t| t.elapsed() < Duration::from_millis(50))
                        }
                    };
                    before = Some(Instant::now());
                    let offset = if tells { "|WCO:2.000,1.000,0.000" } else { "" };
                    let report = format!("<Idle|MPos:12.500,3.000,0.000|FS:0,0|Pn:X{offset}>\r\n");
                    if c.write_all(report.as_bytes()).is_err() {
                        break;
                    }
                }
            });
        }
    });
    (address, heard)
}

fn text(heard: &Mutex<Vec<u8>>) -> String {
    String::from_utf8_lossy(&heard.lock().unwrap()).into_owned()
}

async fn laser(name: &str, origin: Origin) -> (Server, String, Arc<Mutex<Vec<u8>>>) {
    let (address, heard) = controller(origin);
    let s = common::server_with(name, |c| c.laser_grbl_jobs = true);
    let boss = admin(&s).await;
    let settings = json!({
        "grbl_link": "tcp", "grbl_address": address, "grbl_poll_ms": 100, "grbl_timeout_ms": 2000,
        "pin_enclosure_closed": "!D", "pin_air_assist_on": "X", "pin_focused": "!P",
    });
    let (status, body) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "l1", "name": "l1", "plugin": "laser", "settings": settings})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        let machine = machine(&s, &boss).await;
        if machine["detail"]["inputs"]["from"] == "reading" {
            break;
        }
        assert!(Instant::now() < end, "no reading of the inputs: {machine}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    (s, boss, heard)
}

async fn machine(s: &Server, token: &str) -> Value {
    call(
        s,
        Method::GET,
        "/api/v1/work/machines/l1",
        Some(token),
        None,
    )
    .await
    .1
}

async fn authorised_job(s: &Server, token: &str) -> String {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(token),
        Some(json!({"machine": "l1", "request": {"kind": "gcode", "text": "M4 S100\nG1 X11 F600\nM5"}, "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let (status, done) = call(
        s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/authorize"),
        Some(token),
        Some(json!({"toolpath_sha256": job["toolpath_sha256"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{done}");
    id
}

async fn start(s: &Server, token: &str, id: &str) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/jobs/{id}/start"),
        Some(token),
        None,
    )
    .await
}

async fn job(s: &Server, token: &str, id: &str) -> Value {
    call(
        s,
        Method::GET,
        &format!("/api/v1/work/jobs/{id}"),
        Some(token),
        None,
    )
    .await
    .1
}

/// The position the server has for the head is the one the controller told.
async fn assert_position_taken(s: &Server, token: &str) {
    let machine = machine(s, token).await;
    let at = &machine["detail"]["position_mm"];
    assert_eq!(
        (at["x"].as_f64(), at["y"].as_f64()),
        (Some(10.5), Some(2.0)),
        "{machine}"
    );
    assert_eq!(machine["detail"]["estop_latched"], false, "{machine}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_is_refused_when_the_head_is_not_where_the_job_was_analysed() {
    let (s, boss, heard) = laser("laser-position-start", Origin::Always).await;
    let first = authorised_job(&s, &boss).await;
    let (status, body) = start(&s, &boss, &first).await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("laser_position_changed")),
        "{body}"
    );
    assert_position_taken(&s, &boss).await;
    // the same job was analysed from the old place: it stays refused
    let (status, body) = start(&s, &boss, &first).await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    assert_eq!(job(&s, &boss, &first).await["state"], "queued");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        text(&heard).chars().all(|c| c == '?'),
        "something but the question reached the controller: {:?}",
        text(&heard)
    );
    // analysed again, from where the head is, it goes
    let again = authorised_job(&s, &boss).await;
    let (status, body) = start(&s, &boss, &again).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let end = Instant::now() + Duration::from_secs(10);
    while !text(&heard).contains("X11") {
        assert!(Instant::now() < end, "the job never reached the controller");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_head_found_elsewhere_as_the_job_is_about_to_go_fails_it_with_nothing_sent() {
    let (s, boss, heard) = laser("laser-position-send", Origin::OnlyWhenAskedAgain).await;
    let id = authorised_job(&s, &boss).await;
    let (status, body) = start(&s, &boss, &id).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let end = Instant::now() + Duration::from_secs(10);
    let failed = loop {
        let now = job(&s, &boss, &id).await;
        if now["state"] == "failed" {
            break now;
        }
        assert!(Instant::now() < end, "the job did not fail: {now}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(
        failed["message"]
            .as_str()
            .is_some_and(|m| m.starts_with("laser_position_changed:")),
        "{failed}"
    );
    assert!(
        text(&heard).chars().all(|c| c == '?'),
        "something but the question reached the controller: {:?}",
        text(&heard)
    );
    assert_position_taken(&s, &boss).await;
}
