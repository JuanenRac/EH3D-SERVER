// =============================================================================
// EH3D-SERVER - tests/phone_files.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Program files from a phone for CNC and laser machines (`src/phone_files.rs`): off by default, a short list of what a file may hold, always held, and no way for a phone to
//! authorize, start or resume them. Everything runs on the simulated machines; nothing here has run on a real one.

mod common;

use axum::http::{Method, StatusCode};
use common::{add_user, admin, call, Server, PASSWORD};
use serde_json::{json, Value};

const CNC: &str = "G21 G90\nM3 S8000\nG0 X1 Y1 Z5\nG1 Z-1 F100\nM5\nM30\n";
const LASER: &str = "G21\nG90\nM4 S100\nG1 X10 Y10 F600\nM5\n";

async fn login(s: &Server, name: &str, app: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/auth/login",
        None,
        Some(json!({"name": name, "password": PASSWORD, "app": app})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["token"].as_str().unwrap().to_string()
}

struct Shop {
    s: Server,
    boss: String,
    phone: String,
    iphone: String,
    studio: String,
}

async fn shop(name: &str, switches_on: bool) -> Shop {
    let s = common::server_with(name, |c| {
        c.phone_files_cnc_enabled = switches_on;
        c.phone_files_laser_enabled = switches_on;
    });
    let boss = admin(&s).await;
    add_user(&s, &boss, "oper1", "operator").await;
    add_user(&s, &boss, "look1", "viewer").await;
    for (id, plugin, settings) in [
        (
            "c1",
            "cnc",
            json!({"travel_x_mm": 100, "travel_y_mm": 100, "travel_z_mm": 50, "step_ms": 0}),
        ),
        ("c2", "cnc", json!({"step_ms": 0})),
        (
            "l1",
            "laser",
            json!({"sim_rate": 0, "over_limit": "clamp", "interlock_source": "simulator"}),
        ),
        ("h1", "printer3d", json!({"model": "bambu_a1"})),
    ] {
        let (status, body) = common::call_as_the_file(
            &s,
            Method::POST,
            "/api/v1/work/machines",
            Some(&boss),
            Some(json!({"id": id, "name": id, "plugin": plugin, "settings": settings})),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    let phone = login(&s, "oper1", "android").await;
    let iphone = login(&s, "oper1", "ios").await;
    let studio = login(&s, "oper1", "studio").await;
    Shop {
        s,
        boss,
        phone,
        iphone,
        studio,
    }
}

async fn send_file(
    s: &Server,
    token: &str,
    machine: &str,
    name: &str,
    text: &str,
) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{machine}/phone-file"),
        Some(token),
        Some(json!({"name": name, "text": text})),
    )
    .await
}

async fn jobs(s: &Server, token: &str) -> Vec<Value> {
    let (status, body) = call(s, Method::GET, "/api/v1/work/jobs", Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["items"].as_array().unwrap().clone()
}

async fn offered(s: &Server, token: &str, id: &str) -> bool {
    let (_, body) = call(s, Method::GET, "/api/v1/work/machines", Some(token), None).await;
    let list = body["items"]
        .as_array()
        .or_else(|| body["machines"].as_array())
        .or_else(|| body.as_array())
        .expect("the list of the machines");
    list.iter()
        .find(|m| m["id"] == id)
        .is_some_and(|m| m["phone_file"] == true)
}

#[tokio::test]
async fn the_switches_are_off_by_default_and_nothing_is_taken() {
    let w = shop("phone-off", false).await;
    let cfg = eh3d_server::config::ServerConfig::default();
    assert!(!cfg.phone_files_cnc_enabled && !cfg.phone_files_laser_enabled);
    for (machine, text) in [("c1", CNC), ("l1", LASER)] {
        assert!(!offered(&w.s, &w.phone, machine).await);
        let (status, body) = send_file(&w.s, &w.phone, machine, "a.nc", text).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::CONFLICT, Some("phone_file_off")),
            "{body}"
        );
    }
    assert!(jobs(&w.s, &w.phone).await.is_empty());
    // turning a switch on is a looser value that has to be confirmed
    let change = |confirm: bool| json!({"key": "phone_files_cnc_enabled", "value": true, "confirm_weak": confirm, "account_password": "una-clave-larga"});
    let (status, _) = call(
        &w.s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&w.boss),
        Some(change(false)),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    let (status, body) = call(
        &w.s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&w.boss),
        Some(change(true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(offered(&w.s, &w.phone, "c1").await);
    assert!(!offered(&w.s, &w.phone, "l1").await);
}

#[tokio::test]
async fn a_file_waits_held_and_no_phone_can_authorize_start_or_resume_it() {
    let w = shop("phone-held", true).await;
    for (machine, text) in [("c1", CNC), ("l1", LASER)] {
        assert!(offered(&w.s, &w.phone, machine).await, "{machine}");
        let (status, job) = send_file(&w.s, &w.phone, machine, "part.nc", text).await;
        assert_eq!(status, StatusCode::CREATED, "{job}");
        assert_eq!(
            (&job["state"], &job["held"], &job["from_phone"]),
            (&json!("queued"), &json!(true), &json!(true))
        );
        let id = job["id"].as_str().unwrap();
        let hash = job["toolpath_sha256"].as_str().unwrap();
        for _ in 0..5 {
            w.s.state.work_refresh_all();
        }
        // not from a phone, whoever is logged in on it, nor from a login without an application, nor from a program token
        for token in [&w.phone, &w.iphone, &w.boss] {
            for (what, body) in [
                ("start", None),
                ("start", Some(json!({"toolpath_sha256": hash}))),
                ("authorize", Some(json!({"toolpath_sha256": hash}))),
                ("resume", None),
            ] {
                let (status, answer) = call(
                    &w.s,
                    Method::POST,
                    &format!("/api/v1/work/jobs/{id}/{what}"),
                    Some(token),
                    body,
                )
                .await;
                assert_eq!(
                    (status, answer["error"].as_str()),
                    (StatusCode::FORBIDDEN, Some("phone_start_refused")),
                    "{what}: {answer}"
                );
            }
        }
        let (_, now) = call(
            &w.s,
            Method::GET,
            &format!("/api/v1/work/jobs/{id}"),
            Some(&w.phone),
            None,
        )
        .await;
        assert_eq!(now["state"], "queued", "{now}");
        assert_eq!(now["authorization"], Value::Null);
        assert_eq!(now["started"], Value::Null);
        // a person at Studio starts it
        let (status, body) = call(
            &w.s,
            Method::POST,
            &format!("/api/v1/work/jobs/{id}/start"),
            Some(&w.studio),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
}

#[tokio::test]
async fn a_phone_makes_no_cnc_or_laser_job_by_the_generic_route() {
    let w = shop("phone-generic", true).await;
    for (machine, text) in [("c1", CNC), ("l1", LASER)] {
        for hold in [false, true] {
            let (status, body) = call(
                &w.s,
                Method::POST,
                "/api/v1/work/jobs",
                Some(&w.phone),
                Some(json!({"machine": machine, "hold": hold, "app": "studio", "request": {"kind": "gcode", "text": text}})),
            )
            .await;
            assert_eq!(
                (status, body["error"].as_str()),
                (StatusCode::FORBIDDEN, Some("phone_start_refused")),
                "{body}"
            );
        }
    }
    assert!(jobs(&w.s, &w.phone).await.is_empty());
    // the body of the route of the files cannot ask for anything but a name and a text
    let (status, _) = call(
        &w.s,
        Method::POST,
        "/api/v1/work/machines/c1/phone-file",
        Some(&w.phone),
        Some(json!({"name": "a.nc", "text": CNC, "hold": false})),
    )
    .await;
    assert!(status.is_client_error());
    assert!(jobs(&w.s, &w.phone).await.is_empty());
}

#[tokio::test]
async fn the_drilling_cycles_of_a_cnc_file_are_followed_and_judged_against_the_travel() {
    let w = shop("phone-cycles", true).await;
    let drill = "G21 G90\nG0 Z5\nG98\nG81 X10 Y10 Z-3 R2 F100\nX20 Y20\nG82 X30 Y30 Z-3 R2 P1\nG80\nG0 X0 Y0\nM30\n";
    let (status, body) = send_file(&w.s, &w.phone, "c1", "drill.nc", drill).await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // the retract plane over the travel, a hole outside the bed and a depth under the travel are refused by the checks of the machine, as the moves of any job are
    for text in [
        "G21 G90\nG81 X10 Y10 Z-3 R80 F100\n",
        "G21 G90\nG81 X500 Y10 Z-3 R2 F100\n",
        "G21 G90\nG81 X10 Y10 Z-90 R2 F100\n",
        "G21 G90\nG81 X10 Y10 R2 F100\n",
        "G21 G91\nG81 X10 Y10 Z-3 R2 F100\n",
    ] {
        let (status, body) = send_file(&w.s, &w.phone, "c1", "drill.nc", text).await;
        assert!(status.is_client_error(), "{text:?}: {status} {body}");
    }
    // what is still not taken: the other cycles, a peck that is not one and every cycle on a laser
    for (machine, text) in [
        ("c1", "G84 X10 Y10 Z-3 R2 F100\n"),
        ("c1", "G83 X10 Y10 Z-3 R2 F100\n"),
        ("c1", "G55\nG0 X1\n"),
        ("l1", "G81 X10 Y10 R2 F100\n"),
    ] {
        let (status, body) = send_file(&w.s, &w.phone, machine, "a.nc", text).await;
        assert!(status.is_client_error(), "{text:?}: {status} {body}");
    }
    assert_eq!(jobs(&w.s, &w.phone).await.len(), 1);
}

#[tokio::test]
async fn a_bad_file_a_wrong_machine_or_a_viewer_queues_nothing() {
    let w = shop("phone-bad", true).await;
    for (machine, name, text) in [
        ("c1", "a.exe", CNC),
        ("c1", "a.nc", "G28\nG0 X1\n"),
        ("c1", "a.nc", "G92 X0\nG0 X1\n"),
        ("c1", "a.nc", "M6 T2\nG0 X1\n"),
        ("c1", "a.nc", "$X\nG0 X1\n"),
        ("c1", "a.nc", "G0 X1 (!)\n"),
        ("l1", "a.nc", "G4 P5\nG0 X1\n"),
        ("l1", "a.nc", "G0 Z5\nG0 X1\n"),
        ("l1", "a.nc", "$32=0\nG0 X1\n"),
    ] {
        let (status, body) = send_file(&w.s, &w.phone, machine, name, text).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("phone_file_refused")),
            "{name} {text:?}: {body}"
        );
    }
    // what the checks of the machine refuse: outside the travel, too many turns, and power over the limit even on a machine set to cut it
    for (machine, text) in [
        ("c1", "G0 X5000\n"),
        ("c1", "M3 S60000\nG0 X1\n"),
        ("l1", "G21\nM4 S1000\nG1 X10 F600\nM5\n"),
        ("l1", "G0 X9000\n"),
    ] {
        let (status, body) = send_file(&w.s, &w.phone, machine, "a.nc", text).await;
        assert!(status.is_client_error(), "{text:?}: {status} {body}");
    }
    // a CNC machine without its travels, a printer and a machine nobody knows
    for (machine, wanted) in [
        ("c2", "phone_file_off"),
        ("h1", "phone_file_off"),
        ("none", "unknown_machine"),
    ] {
        let (_, body) = send_file(&w.s, &w.phone, machine, "a.nc", CNC).await;
        assert_eq!(body["error"], wanted, "{machine}: {body}");
    }
    assert!(!offered(&w.s, &w.phone, "c2").await && !offered(&w.s, &w.phone, "h1").await);
    let viewer = login(&w.s, "look1", "android").await;
    let (status, _) = send_file(&w.s, &viewer, "c1", "a.nc", CNC).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(jobs(&w.s, &w.phone).await.is_empty());
}

#[tokio::test]
async fn a_machine_with_its_places_and_tools_takes_the_codes_that_need_them() {
    let w = shop("phone-places", true).await;
    let (status, body) = common::call_as_the_file(
        &w.s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&w.boss),
        Some(
            json!({"id": "c3", "name": "c3", "plugin": "cnc", "settings": {
                "travel_x_mm": 100, "travel_y_mm": 100, "travel_z_mm": 50, "step_ms": 0,
                "work_offsets": {"G55": {"x": 40, "y": 10, "z": 0}},
                "reference_g28": {"x": 0, "y": 0, "z": 20},
                "tool_table": {"1": {"radius_mm": 3, "length_mm": 5}},
            }}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    // what the machine has the place, the origin or the tool for is taken
    for text in [
        "G21 G90\nG55\nG0 X10 Y10\nG54\nG0 X1\nM30\n",
        "G21 G90\nG0 X50 Y50\nG28 Z0\nM30\n",
        "G21 G90\nG43 H1\nG0 Z5\nG49\nG0 X1\nM30\n",
        "G21 G90\nG0 X0 Y0\nG41 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\nM30\n",
    ] {
        let (status, body) = send_file(&w.s, &w.phone, "c3", "a.nc", text).await;
        assert_eq!(status, StatusCode::CREATED, "{text:?}: {body}");
    }
    // what it has not is refused: another system, G30, a tool that is not in the table, the right of a cut on the edge and a path out of the travel
    for text in [
        "G21 G90\nG56\nG0 X1\n",
        "G21 G90\nG30\nG0 X1\n",
        "G21 G90\nG43 H2\nG0 X1\n",
        "G21 G90\nG0 X0 Y0\nG42 D1 G1 X10 Y0 F100\nG1 X50 Y0\nG40 G1 X60 Y10\n",
        "G21 G90\nG55\nG0 X70 Y10\n",
        "G21 G90\nG0 X1 D1\n",
    ] {
        let (status, body) = send_file(&w.s, &w.phone, "c3", "a.nc", text).await;
        assert!(status.is_client_error(), "{text:?}: {status} {body}");
    }
    // the machine with none of it set takes none of it
    let (status, body) = send_file(&w.s, &w.phone, "c1", "a.nc", "G21 G90\nG55\nG0 X1\n").await;
    assert!(status.is_client_error(), "{status} {body}");
}
