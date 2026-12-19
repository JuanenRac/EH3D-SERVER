// =============================================================================
// EH3D-SERVER - tests/cutter.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The compensation of the radius of the cutter of the routing jobs: a machine whose tuning gives the diameter (`cutter_mm`, `cutter_mm_tN`) cuts closed
//! outlines outside the line and cut-outs inside it, as EH3D-ROUTEPRO does; one that gives none plans as before. The view is the way that is really cut.
//! Everything here runs on the planner and the simulator.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use serde_json::{json, Value};

/// A square of 40 mm with a window of 10 mm inside it, both with pen 1 (400 plotter units are 10 mm), and an open line with pen 1.
const BOARD: &str = "IN;SP1;PU400,400;PD2000,400,2000,2000,400,2000,400,400;PU800,800;PD1200,800,1200,1200,800,1200,800,800;PU400,2400;PD2000,2400;PU;";

async fn machine(s: &Server, token: &str, id: &str, cfg: &str) {
    let (status, body) = call(
        s,
        Method::POST,
        "/api/v1/machines",
        Some(token),
        Some(json!({"id": id, "name": id, "connection": {"kind": "demo"}, "cfg": cfg})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

fn tools() -> Value {
    json!([
        {"number": 1, "depth_mm": 1.7, "iterations": 1, "feed_xy_mm_min": 800, "feed_z_mm_min": 300, "spindle_rpm": 24000},
        {"number": 2, "depth_mm": 1.7, "iterations": 1, "feed_xy_mm_min": 800, "feed_z_mm_min": 300, "spindle_rpm": 24000}
    ])
}

fn plot(text: &str) -> Value {
    json!({"kind": "route", "name": "board", "files": {"plt": text}, "tools": tools()})
}

async fn preview(s: &Server, token: &str, machine: &str, body: Value) -> (StatusCode, Value) {
    let path = format!("/api/v1/machines/{machine}/preview");
    call(s, Method::POST, &path, Some(token), Some(body)).await
}

/// The box of a path of a view, in mm: min x, min y, max x, max y.
fn bounds(view: &Value, path: usize) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for p in view["paths"][path]["points_mm"].as_array().unwrap() {
        let (x, y) = (p[0].as_f64().unwrap(), p[1].as_f64().unwrap());
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    b
}

fn near(a: [f64; 4], b: [f64; 4]) {
    for i in 0..4 {
        assert!((a[i] - b[i]).abs() <= 0.03, "{a:?} is not {b:?}");
    }
}

fn warned(view: &Value, code: &str) -> bool {
    view["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|w| w["code"] == code))
}

#[tokio::test]
async fn a_machine_that_declares_no_cutter_plans_the_drawing_as_before() {
    let s = server("cutter-none");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\n").await;
    // a diameter of zero is none, as in ROUTEPRO
    machine(&s, &token, "z", "dry_run = warn\ncutter_mm = 0\n").await;
    for id in ["m", "z"] {
        let (status, view) = preview(&s, &token, id, plot(BOARD)).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        near(bounds(&view, 0), [10.0, 10.0, 50.0, 50.0]);
        near(bounds(&view, 1), [20.0, 20.0, 30.0, 30.0]);
        assert!(view.get("cutter_applied").is_none(), "{view}");
        assert!(!warned(&view, "cutter_paths_as_sent"));
    }
}

#[tokio::test]
async fn outlines_go_outwards_cut_outs_inwards_and_open_paths_stay() {
    let s = server("cutter-plot");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 2\n").await;
    let (status, view) = preview(&s, &token, "m", plot(BOARD)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["cutter_applied"], true);
    near(bounds(&view, 0), [9.0, 9.0, 51.0, 51.0]);
    near(bounds(&view, 1), [21.0, 21.0, 29.0, 29.0]);
    near(bounds(&view, 2), [10.0, 60.0, 50.0, 60.0]);
    assert_eq!(view["paths"][2]["points_mm"].as_array().unwrap().len(), 2);
    // what the view bounds and measures is the way that is cut
    assert!((view["bounds_mm"][0].as_f64().unwrap() - 9.0).abs() <= 0.03);
    // the job that is made says the same, at its top too, and shows the same way
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m/jobs",
        Some(&token),
        Some(plot(BOARD)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["cutter_applied"], true);
    assert_eq!(job["view"]["paths"], view["paths"]);
    assert_eq!(job["items_total"], view["items"]);
}

#[tokio::test]
async fn each_tool_has_its_own_diameter_and_what_is_inside_what_counts_every_pen() {
    let s = server("cutter-tools");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm_t2 = 1\n").await;
    machine(
        &s,
        &token,
        "off",
        "dry_run = warn\ncutter_mm = 2\ncutter_mm_t1 = 0\n",
    )
    .await;
    // the outline with pen 1, the window with pen 2
    let two = "IN;SP1;PU400,400;PD2000,400,2000,2000,400,2000,400,400;SP2;PU800,800;PD1200,800,1200,1200,800,1200,800,800;PU;";
    let (_, view) = preview(&s, &token, "m", plot(two)).await;
    assert_eq!(view["cutter_applied"], true, "{view}");
    near(bounds(&view, 0), [10.0, 10.0, 50.0, 50.0]);
    near(bounds(&view, 1), [20.5, 20.5, 29.5, 29.5]);
    let (_, view) = preview(&s, &token, "off", plot(two)).await;
    near(bounds(&view, 0), [10.0, 10.0, 50.0, 50.0]);
    near(bounds(&view, 1), [21.0, 21.0, 29.0, 29.0]);
    // a pen switched off or already done still says that the window is inside it: the window is cut inwards all the same
    for (key, value) in [("skip_tools", json!([1])), ("skip", json!(1))] {
        let mut body = plot(two);
        body[key] = value;
        let (status, view) = preview(&s, &token, "m", body).await;
        assert_eq!(status, StatusCode::OK, "{view}");
        assert_eq!(view["paths"].as_array().unwrap().len(), 1);
        near(bounds(&view, 0), [20.5, 20.5, 29.5, 29.5]);
    }
    // a job whose pens have no diameter is as before
    let (_, view) = preview(&s, &token, "m", plot(BOARD)).await;
    assert!(view.get("cutter_applied").is_none(), "{view}");
}

#[tokio::test]
async fn paths_are_the_way_of_the_centre_unless_the_request_says_they_are_drawn() {
    let s = server("cutter-paths");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 2\n").await;
    let body = json!({"kind": "route", "tools": tools(), "paths": [{"pen": 1, "points_mm": [[10, 10], [50, 10], [50, 50], [10, 50], [10, 10]]}]});
    let (status, view) = preview(&s, &token, "m", body.clone()).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    near(bounds(&view, 0), [10.0, 10.0, 50.0, 50.0]);
    assert_eq!(view["cutter_applied"], false);
    assert!(warned(&view, "cutter_paths_as_sent"), "{view}");
    let mut drawn = body;
    drawn["compensate_paths"] = json!(true);
    let (status, view) = preview(&s, &token, "m", drawn).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    near(bounds(&view, 0), [9.0, 9.0, 51.0, 51.0]);
    assert_eq!(view["cutter_applied"], true);
    assert!(!warned(&view, "cutter_paths_as_sent"));
}

#[tokio::test]
async fn a_point_written_twice_where_a_path_closes_does_not_send_the_cutter_to_the_corner() {
    let s = server("cutter-twice");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 2\n").await;
    let twice = "IN;SP1;PU400,400;PD2000,400,2000,400,2000,2000,400,2000,400,400,400,400;PU;";
    let (status, view) = preview(&s, &token, "m", plot(twice)).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    near(bounds(&view, 0), [9.0, 9.0, 51.0, 51.0]);
}

#[tokio::test]
async fn a_cutter_that_does_not_fit_refuses_the_whole_job() {
    let s = server("cutter-fit");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 12\n").await;
    let (status, answer) = preview(&s, &token, "m", plot(BOARD)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["error"], "cutter_does_not_fit");
    let (status, answer) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m/jobs",
        Some(&token),
        Some(plot(BOARD)),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    let (_, jobs) = call(&s, Method::GET, "/api/v1/jobs", Some(&token), None).await;
    assert_eq!(jobs.as_array().map(Vec::len), Some(0), "{jobs}");
}

#[tokio::test]
async fn the_way_of_the_cutter_has_to_stay_on_the_table_and_within_bounded_work() {
    let s = server("cutter-limits");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 2\n").await;
    // an outline drawn on the zero of the file: the centre of the cutter would pass outside it
    let corner = "IN;SP1;PU0,0;PD1600,0,1600,1600,0,1600,0,0;PU;";
    let (status, answer) = preview(&s, &token, "m", plot(corner)).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["error"], "out_of_table");
    // a closed path that goes to and fro thousands of times is refused before the long check starts
    let mut points: Vec<[f64; 2]> = (0..60_000)
        .map(|i| [10.0 + f64::from(i % 2) * 20.0, 10.0])
        .collect();
    points.push([10.0, 10.0]);
    let body = json!({"kind": "route", "tools": tools(), "compensate_paths": true, "paths": [{"pen": 1, "points_mm": points}]});
    let (status, answer) = preview(&s, &token, "m", body).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["error"], "too_big");
}

#[tokio::test]
async fn a_ready_job_whose_way_changed_shows_the_new_one_and_does_not_start() {
    let s = server("cutter-changed");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\n").await;
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m/jobs",
        Some(&token),
        Some(plot(BOARD)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    near(bounds(&job["view"], 0), [10.0, 10.0, 50.0, 50.0]);
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/machines/m",
        Some(&token),
        Some(json!({"id": "m", "name": "m", "connection": {"kind": "demo"}, "cfg": "dry_run = warn\ncutter_mm = 2\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let start = format!("/api/v1/jobs/{id}/start");
    let (status, answer) = call(&s, Method::POST, &start, Some(&token), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["error"], "paths_changed");
    let (_, shown) = call(
        &s,
        Method::GET,
        &format!("/api/v1/jobs/{id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(shown["state"], "ready", "{shown}");
    assert_eq!(shown["cutter_applied"], true);
    near(bounds(&shown["view"], 0), [9.0, 9.0, 51.0, 51.0]);
    assert_eq!(shown["items_total"], shown["view"]["items"]);
    // asked again, with the new way in front of the person, it starts
    let (status, answer) = call(&s, Method::POST, &start, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

fn drawn_square() -> Value {
    json!({"kind": "route", "tools": tools(), "paths": [{"pen": 1, "points_mm": [[10, 10], [50, 10], [50, 50], [10, 50], [10, 10]]}]})
}

#[tokio::test]
async fn paths_that_are_sent_are_not_compensated_when_the_machine_declares_no_cutter_not_even_when_asked(
) {
    let s = server("cutter-paths-no-cutter");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\n").await;
    machine(&s, &token, "z", "dry_run = warn\ncutter_mm = 0\n").await;
    for id in ["m", "z"] {
        for ask in [None, Some(false), Some(true)] {
            let mut body = drawn_square();
            if let Some(ask) = ask {
                body["compensate_paths"] = json!(ask);
            }
            let (status, view) = preview(&s, &token, id, body.clone()).await;
            assert_eq!(status, StatusCode::OK, "{id} {ask:?}: {view}");
            // the way is the one sent, to the point, and nothing says it was moved
            near(bounds(&view, 0), [10.0, 10.0, 50.0, 50.0]);
            assert!(view.get("cutter_applied").is_none(), "{id} {ask:?}: {view}");
            assert!(!warned(&view, "cutter_paths_as_sent"), "{id} {ask:?}");
            // asked to compensate where no cutter is declared: nothing is moved, and the view says so instead of leaving the client to think it was
            assert_eq!(
                warned(&view, "compensate_without_cutter"),
                ask == Some(true),
                "{id} {ask:?}: {view}"
            );
            let (status, job) = call(
                &s,
                Method::POST,
                &format!("/api/v1/machines/{id}/jobs"),
                Some(&token),
                Some(body.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{id} {ask:?}: {job}");
            near(bounds(&job["view"], 0), [10.0, 10.0, 50.0, 50.0]);
            assert!(job.get("cutter_applied").is_none(), "{id} {ask:?}: {job}");
            assert_eq!(
                warned(&job["view"], "compensate_without_cutter"),
                ask == Some(true),
                "{id} {ask:?}: {job}"
            );
        }
    }
}

#[tokio::test]
async fn the_warning_for_compensation_without_a_cutter_is_not_given_where_a_cutter_is_declared() {
    let s = server("cutter-warning-declared");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\ncutter_mm = 2\n").await;
    let mut body = drawn_square();
    body["compensate_paths"] = json!(true);
    let (status, view) = preview(&s, &token, "m", body).await;
    assert_eq!(status, StatusCode::OK, "{view}");
    assert_eq!(view["cutter_applied"], true);
    assert!(!warned(&view, "compensate_without_cutter"), "{view}");
}

#[tokio::test]
async fn a_ready_job_whose_tools_would_cut_another_way_does_not_start_until_asked_again() {
    let s = server("cutter-tools-changed");
    let token = admin(&s).await;
    // a spindle whose top turns cut those of the tools (the switch is on warn): the job shows the speed it was given, then the top is lowered
    machine(&s, &token, "m", "dry_run = warn\n").await;
    // the API only makes the switch stricter: `warn` is written where the file of the machines would have it
    s.state
        .machines
        .lock()
        .unwrap()
        .edit("m", |m| m.spindle_guard = "warn".into())
        .unwrap();
    let spindle = |top: u32| json!({"spindle": "vfd", "guard": "warn", "vfd": {"max_rpm": top}});
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/machines/m/spindle",
        Some(&token),
        Some(spindle(24000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m/jobs",
        Some(&token),
        Some(drawn_square()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    assert_eq!(job["view"]["tools"][0]["spindle_rpm"], 24000, "{job}");
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/machines/m/spindle",
        Some(&token),
        Some(spindle(12000)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let start = format!("/api/v1/jobs/{id}/start");
    let (status, answer) = call(&s, Method::POST, &start, Some(&token), None).await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{answer}");
    assert_eq!(answer["error"], "paths_changed");
    let (_, shown) = call(
        &s,
        Method::GET,
        &format!("/api/v1/jobs/{id}"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(shown["state"], "ready", "{shown}");
    assert_eq!(shown["view"]["tools"][0]["spindle_rpm"], 12000, "{shown}");
    let (status, answer) = call(&s, Method::POST, &start, Some(&token), None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn paths_that_are_sent_are_compensated_only_when_the_request_asks_and_the_job_keeps_what_it_showed(
) {
    let s = server("cutter-paths-asked");
    let token = admin(&s).await;
    for id in ["a", "b", "c"] {
        machine(&s, &token, id, "dry_run = warn\ncutter_mm = 2\n").await;
    }
    // not asked, or asked not to: as sent, the job says so and starts as it was shown (one machine for each, so that none waits for another)
    for (id, ask) in [("a", None), ("b", Some(false))] {
        let mut body = drawn_square();
        if let Some(ask) = ask {
            body["compensate_paths"] = json!(ask);
        }
        let (status, job) = call(
            &s,
            Method::POST,
            &format!("/api/v1/machines/{id}/jobs"),
            Some(&token),
            Some(body.clone()),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ask:?}: {job}");
        assert_eq!(job["cutter_applied"], false, "{ask:?}");
        near(bounds(&job["view"], 0), [10.0, 10.0, 50.0, 50.0]);
        assert!(
            warned(&job["view"], "cutter_paths_as_sent"),
            "{ask:?}: {job}"
        );
        let id = job["id"].as_str().unwrap().to_string();
        let (status, answer) = call(
            &s,
            Method::POST,
            &format!("/api/v1/jobs/{id}/start"),
            Some(&token),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{ask:?}: {answer}");
    }
    // asked: moved by the radius, and it says so
    let mut asked = drawn_square();
    asked["compensate_paths"] = json!(true);
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/c/jobs",
        Some(&token),
        Some(asked),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    assert_eq!(job["cutter_applied"], true);
    near(bounds(&job["view"], 0), [9.0, 9.0, 51.0, 51.0]);
    assert!(!warned(&job["view"], "cutter_paths_as_sent"));
}

#[tokio::test]
async fn a_cutter_declared_after_paths_were_sent_does_not_move_them() {
    let s = server("cutter-paths-later");
    let token = admin(&s).await;
    machine(&s, &token, "m", "dry_run = warn\n").await;
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/machines/m/jobs",
        Some(&token),
        Some(drawn_square()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let id = job["id"].as_str().unwrap().to_string();
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/machines/m",
        Some(&token),
        Some(json!({"id": "m", "name": "m", "connection": {"kind": "demo"}, "cfg": "dry_run = warn\ncutter_mm = 2\n"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    // the paths are what was sent: the job starts, and what is cut is what was shown
    let (status, answer) = call(
        &s,
        Method::POST,
        &format!("/api/v1/jobs/{id}/start"),
        Some(&token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    let (_, shown) = call(
        &s,
        Method::GET,
        &format!("/api/v1/jobs/{id}"),
        Some(&token),
        None,
    )
    .await;
    near(bounds(&shown["view"], 0), [10.0, 10.0, 50.0, 50.0]);
}
