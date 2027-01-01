// =============================================================================
// EH3D-SERVER - tests/keepouts.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The keep-out boxes of a machine and of a G-code job, and a job that goes on after a stop, through the real router with the simulator.

mod common;

use std::time::Duration;

use axum::http::{Method, StatusCode};
use common::{admin, call, Server};
use serde_json::{json, Value};

/// The way back from where the simulator begins (0, 0, 0) to the fourth line goes up to Z5 and across to X30 Y20: this box is on the way across.
const CLAMP: &str = "clamp 10 5 4 20 15 6";
const PROGRAM: &str = "G21 G90\nG0 X30 Y20\nG1 Z-1.5 F300\nX40\n";

async fn put(s: &Server, boss: &str, record: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/machines/m1",
        Some(boss),
        Some(record),
    )
    .await
}

/// Makes a job that goes on from the fourth line, starts it and gives it as it is once it asks the operator or ends.
async fn go_on(s: &Server, boss: &str) -> Value {
    run(
        s,
        boss,
        json!({"kind": "gcode", "gcode": PROGRAM, "skip": 3}),
    )
    .await
}

/// Makes the job of `request` on `m1`, starts it and gives it as it is once it asks the operator or ends.
async fn run(s: &Server, boss: &str, request: Value) -> Value {
    let (status, job) = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(boss),
        Some(request),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    started(s, boss, job["id"].as_str().unwrap()).await
}

/// Starts a ready job and gives it as it is once it asks the operator or ends.
async fn started(s: &Server, boss: &str, id: &str) -> Value {
    let path = format!("/api/v1/jobs/{id}");
    let (status, body) = call(s, Method::POST, &format!("{path}/start"), Some(boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for _ in 0..600 {
        let (_, job) = call(s, Method::GET, &path, Some(boss), None).await;
        if ["waiting_operator", "failed", "done"].contains(&job["state"].as_str().unwrap_or("")) {
            return job;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("the job neither asked nor ended");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_does_not_go_on_through_a_keep_out_box_and_says_which_one() {
    let s = common::server("keepout-resume");
    let boss = admin(&s).await;
    let plain =
        json!({"id": "m1", "name": "mill", "connection": {"kind": "demo"}, "tool_head": "spindle"});
    let mut boxed = plain.clone();
    boxed["keepouts"] = json!([CLAMP]);
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(boxed),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    assert_eq!(made["keepouts"], json!([CLAMP]));
    assert_eq!(made["keepout_margin_mm"], json!(1.0));

    let job = go_on(&s, &boss).await;
    assert_eq!(job["state"], "failed", "{job}");
    let why = job["message"].as_str().unwrap();
    assert!(
        why.contains("the job is not resumed") && why.contains("keep-out box clamp"),
        "{why}"
    );

    // a client that does not know about the boxes does not remove them
    let (status, kept) = put(&s, &boss, plain.clone()).await;
    assert_eq!(status, StatusCode::OK, "{kept}");
    assert_eq!(kept["keepouts"], json!([CLAMP]));

    // a box that does not read is refused and nothing changes
    let mut bad = plain.clone();
    bad["keepouts"] = json!(["clamp 1 2 3"]);
    let (status, body) = put(&s, &boss, bad).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "bad_keepout");

    // with the clamp taken away the job asks the operator as before
    let mut clear = plain;
    clear["keepouts"] = json!([]);
    let (status, body) = put(&s, &boss, clear).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let job = go_on(&s, &boss).await;
    assert_eq!(job["state"], "waiting_operator", "{job}");
    assert_eq!(job["pause"]["kind"], "resume", "{job}");
}

/// A box on the way across too, apart from [`CLAMP`], and one that nothing goes near.
const VISE: &str = "vise 22 12 4 28 18 6";
const FAR: &str = "far 90 90 -5 99 99 9";

/// A machine `m1` with these boxes.
async fn mill(s: &Server, boss: &str, boxes: &[&str]) {
    let record = json!({"id": "m1", "name": "mill", "connection": {"kind": "demo"}, "tool_head": "spindle", "keepouts": boxes});
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/machines",
        Some(boss),
        Some(record),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Why a job that goes on with these boxes of its own failed; nothing when it asks the operator instead.
async fn refused_with(s: &Server, boss: &str, boxes: &[&str]) -> Option<String> {
    let request = json!({"kind": "gcode", "gcode": PROGRAM, "skip": 3, "keepouts": boxes});
    let job = run(s, boss, request).await;
    match job["state"].as_str() {
        Some("failed") => Some(job["message"].as_str().unwrap().to_string()),
        Some("waiting_operator") => {
            let path = format!("/api/v1/jobs/{}/cancel", job["id"].as_str().unwrap());
            let (status, body) = call(s, Method::POST, &path, Some(boss), None).await;
            assert_eq!(status, StatusCode::OK, "{body}");
            None
        }
        _ => panic!("{job}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_box_that_only_the_job_brings_is_kept_out_of() {
    let s = common::server("keepout-job-only");
    let boss = admin(&s).await;
    mill(&s, &boss, &[]).await;
    let why = refused_with(&s, &boss, &[CLAMP]).await.expect("refused");
    assert!(why.contains("keep-out box clamp"), "{why}");

    // the job made to go on from it keeps the boxes it came with
    let (_, jobs) = call(&s, Method::GET, "/api/v1/jobs", Some(&boss), None).await;
    let first = jobs[0]["id"].as_str().unwrap();
    let path = format!("/api/v1/jobs/{first}/resume-from");
    let (status, again) = call(
        &s,
        Method::POST,
        &path,
        Some(&boss),
        Some(json!({"skip": 3})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{again}");
    let again = started(&s, &boss, again["id"].as_str().unwrap()).await;
    assert_eq!(again["state"], "failed", "{again}");
    assert!(
        again["message"]
            .as_str()
            .unwrap()
            .contains("keep-out box clamp"),
        "{again}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_job_never_takes_a_box_of_the_machine_away() {
    let s = common::server("keepout-sum");
    let boss = admin(&s).await;
    mill(&s, &boss, &[CLAMP]).await;
    // no boxes of its own, or one that is somewhere else, or one with the name of the machine's: the machine's still refuses
    for boxes in [&[][..], &[FAR], &["clamp 90 90 -5 99 99 9"]] {
        let why = refused_with(&s, &boss, boxes).await.expect("refused");
        assert!(why.contains("keep-out box clamp"), "{boxes:?}: {why}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_boxes_of_the_machine_and_of_the_job_are_both_tested() {
    let s = common::server("keepout-both");
    let boss = admin(&s).await;
    mill(&s, &boss, &[FAR]).await;
    let why = refused_with(&s, &boss, &[VISE]).await.expect("refused");
    assert!(why.contains("keep-out box vise"), "{why}");
    // neither is in the way: the job asks the operator
    assert_eq!(
        refused_with(&s, &boss, &["other 90 0 -5 99 9 9"]).await,
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn boxes_of_a_job_that_do_not_read_are_refused_and_no_job_is_kept() {
    let s = common::server("keepout-job-bad");
    let boss = admin(&s).await;
    mill(&s, &boss, &[]).await;
    let many = vec![FAR; 101];
    for (part, code) in [
        (json!({"keepouts": ["clamp 1 2 3"]}), "bad_keepout"),
        (
            json!({"keepouts": [CLAMP, "flat 1 1 1 1 2 2"]}),
            "bad_keepout",
        ),
        (json!({ "keepouts": many }), "bad_keepout"),
        (
            json!({"keepouts": [CLAMP], "keepout_margin_mm": -1}),
            "bad_keepout",
        ),
        (
            json!({"keepouts": [CLAMP], "keepout_margin_mm": 101}),
            "bad_keepout",
        ),
        (json!({"keepouts": CLAMP}), "bad_request"),
        (json!({"keepouts": [1, 2]}), "bad_request"),
        (json!({"keepouts": null}), "bad_request"),
        (json!({"keepout_margin_mm": "1"}), "bad_request"),
    ] {
        let mut request = json!({"kind": "gcode", "gcode": PROGRAM, "skip": 3});
        for (key, value) in part.as_object().unwrap() {
            request[key] = value.clone();
        }
        for route in ["/api/v1/machines/m1/jobs", "/api/v1/machines/m1/preview"] {
            let (status, body) =
                call(&s, Method::POST, route, Some(&boss), Some(request.clone())).await;
            assert_eq!(
                status,
                StatusCode::UNPROCESSABLE_ENTITY,
                "{route} {part} {body}"
            );
            assert_eq!(body["error"], code, "{route} {part} {body}");
        }
    }
    let (_, jobs) = call(&s, Method::GET, "/api/v1/jobs", Some(&boss), None).await;
    assert_eq!(jobs, json!([]));
}

/// On the way of the first move of [`PROGRAM`] from (0, 0, 0), at the height of the table.
const LOW: &str = "low 10 5 -1 20 15 6";

/// What the server says of a new job of `request` on `m1`, for both routes that plan it: the status and the body of each.
async fn planned(s: &Server, boss: &str, request: &Value) -> [(StatusCode, Value); 2] {
    let preview = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/preview",
        Some(boss),
        Some(request.clone()),
    )
    .await;
    let job = call(
        s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(boss),
        Some(request.clone()),
    )
    .await;
    [preview, job]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_through_a_box_of_the_machine_or_of_the_job_is_not_made_into_a_job() {
    for (name, machine, job) in [
        ("keepout-new-machine", &[LOW][..], &[][..]),
        ("keepout-new-job", &[], &[LOW]),
    ] {
        let s = common::server(name);
        let boss = admin(&s).await;
        mill(&s, &boss, machine).await;
        let request = json!({"kind": "gcode", "gcode": PROGRAM, "keepouts": job});
        for (status, body) in planned(&s, &boss, &request).await {
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
            assert_eq!(body["error"], "keepout_crossed", "{body}");
            let why = body["detail"].as_str().unwrap();
            assert!(why.contains("box low") && why.contains("line 2"), "{why}");
        }
        let (_, jobs) = call(&s, Method::GET, "/api/v1/jobs", Some(&boss), None).await;
        assert_eq!(jobs, json!([]));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_box_set_after_the_job_was_made_keeps_it_from_starting() {
    let s = common::server("keepout-late");
    let boss = admin(&s).await;
    mill(&s, &boss, &[]).await;
    let request = json!({"kind": "gcode", "gcode": PROGRAM});
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(&boss),
        Some(request),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let path = format!("/api/v1/jobs/{}", job["id"].as_str().unwrap());
    let record = json!({"id": "m1", "name": "mill", "connection": {"kind": "demo"}, "tool_head": "spindle", "keepouts": [LOW]});
    let (status, body) = put(&s, &boss, record).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{path}/start"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
    assert_eq!(body["error"], "keepout_crossed", "{body}");
    let (_, job) = call(&s, Method::GET, &path, Some(&boss), None).await;
    assert_eq!(job["state"], "ready", "{job}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_cannot_be_tested_is_refused_only_with_boxes_set() {
    let s = common::server("keepout-unchecked");
    let boss = admin(&s).await;
    mill(&s, &boss, &[]).await;
    let mut request = json!({"kind": "gcode", "gcode": "G55\nG0 X30\n"});
    for (status, body) in planned(&s, &boss, &request).await {
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    request["keepouts"] = json!([FAR]);
    for (status, body) in planned(&s, &boss, &request).await {
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{body}");
        assert_eq!(body["error"], "keepout_unchecked", "{body}");
    }
}
