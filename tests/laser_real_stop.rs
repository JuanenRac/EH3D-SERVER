// =============================================================================
// EH3D-SERVER - tests/laser_real_stop.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The emergency stop of a laser whose jobs go to its controller, through the whole server, against a double of a GRBL controller over TCP that writes down every
//! byte it gets. No machine is involved.

mod common;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
use serde_json::{json, Value};

/// A controller that is always idle and never answers a line, so that a job stays on it; it takes as many connections as the server opens.
fn controller() -> (String, Arc<Mutex<Vec<u8>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let all = heard.clone();
    std::thread::spawn(move || {
        for mut c in listener.incoming().flatten() {
            let all = all.clone();
            std::thread::spawn(move || {
                let mut one = [0u8; 1];
                while let Ok(1) = c.read(&mut one) {
                    all.lock().unwrap().push(one[0]);
                    if one[0] == b'?'
                        && c.write_all(b"<Idle|MPos:0.000,0.000,0.000|FS:0,0|Pn:X>\r\n")
                            .is_err()
                    {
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

async fn authorised_job(s: &Server, token: &str, gcode: &str) -> String {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(token),
        Some(json!({"machine": "l1", "request": {"kind": "gcode", "text": gcode}, "name": "run", "app": "studio"})),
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

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_started_on_a_latched_laser_is_refused_and_no_line_of_it_reaches_the_controller() {
    let (address, heard) = controller();
    let s = common::server_with("laser-real-latch", |c| c.laser_grbl_jobs = true);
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
    // the link reads the inputs of the machine before a job may be prepared or started
    let (_, _) = call(
        &s,
        Method::GET,
        "/api/v1/work/machines/l1",
        Some(&boss),
        None,
    )
    .await;
    wait_until("the link never asked", || text(&heard).contains('?'));

    let first = authorised_job(&s, &boss, "M4 S100\nG1 X11 F600\nM5").await;
    let second = authorised_job(&s, &boss, "M4 S100\nG1 Y7 F600\nM5").await;
    let (status, body) = start(&s, &boss, &first).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    wait_until("the first job never reached the controller", || {
        text(&heard).contains("X11")
    });

    let (status, stopped) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines/l1/emergency-stop",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{stopped}");
    assert_eq!(stopped["estop_latched"], true, "{stopped}");
    // the link ends the stopped job and asks the controller again, ready to take another
    std::thread::sleep(Duration::from_millis(1500));

    let (status, body) = start(&s, &boss, &second).await;
    assert_eq!(
        (status, body["error"].clone()),
        (StatusCode::CONFLICT, json!("laser_estop_latched")),
        "{body}"
    );
    std::thread::sleep(Duration::from_millis(1500));
    assert!(
        !text(&heard).contains("Y7"),
        "the refused job reached the controller: {:?}",
        text(&heard)
    );
    let (_, job) = call(
        &s,
        Method::GET,
        &format!("/api/v1/work/jobs/{second}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(job["state"], "queued", "{job}");
    // bytes that went out to a controller confirm nothing
    assert_eq!(stopped["outcome"], "asked", "{stopped}");
}
