// =============================================================================
// EH3D-SERVER - tests/schedules.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Scheduled jobs through the real router, on the demo plugin only: at its time a job is put in the queue, held, and its owner is told. Nothing is started.

mod common;

use axum::http::{Method, StatusCode};
use common::*;
use eh3d_server::jobs::now;
use serde_json::{json, Value};

/// Switches scheduled jobs on and makes a demo machine whose queue could be asked to start by itself.
async fn ready(s: &Server) -> String {
    let boss = admin(s).await;
    let (status, body) = call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(json!({"key": "job_schedule_enabled", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(
            json!({"id": "demo-1", "name": "Demo", "plugin": "demo", "settings": {"step_ms": 20}}),
        ),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    boss
}

fn wanted(at: u64) -> Value {
    json!({"machine": "demo-1", "name": "night run", "request": {"kind": "demo", "steps": 5}, "at": at, "zone": "Europe/Madrid"})
}

async fn schedule(s: &Server, token: &str, body: Value) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        "/api/v1/work/schedules",
        Some(token),
        Some(body),
    )
    .await
}

async fn get(s: &Server, token: &str, path: &str) -> Value {
    let (status, body) = call(s, Method::GET, path, Some(token), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body
}

async fn jobs(s: &Server, token: &str) -> Vec<Value> {
    get(s, token, "/api/v1/work/jobs").await["items"]
        .as_array()
        .unwrap()
        .clone()
}

async fn only(s: &Server, token: &str) -> Value {
    let list = get(s, token, "/api/v1/work/schedules").await;
    assert_eq!(list["items"].as_array().unwrap().len(), 1, "{list}");
    list["items"][0].clone()
}

async fn kinds(s: &Server, token: &str) -> Vec<String> {
    get(s, token, "/api/v1/notifications").await["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["kind"].as_str().unwrap().to_string())
        .collect()
}

#[tokio::test]
async fn off_by_default_it_takes_no_schedule() {
    let s = server("schedule-off");
    let boss = admin(&s).await;
    let list = get(&s, &boss, "/api/v1/work/schedules").await;
    assert_eq!(list["enabled"], false);
    assert_eq!(list["grace_min"], 5);
    let (status, body) = schedule(&s, &boss, wanted(now() + 3600)).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "schedule_off");
}

#[tokio::test]
async fn at_its_time_the_job_is_queued_once_held_and_not_started() {
    let s = server("schedule-fire");
    let boss = ready(&s).await;
    let at = now() + 3600;
    let (status, made) = schedule(&s, &boss, wanted(at)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    assert_eq!(made["state"], "pending");
    assert_eq!(made["zone"], "Europe/Madrid");
    assert!(made.get("request").is_none());

    s.state.look_at_schedules(at - 1);
    assert!(jobs(&s, &boss).await.is_empty());

    s.state.look_at_schedules(at + 2);
    s.state.look_at_schedules(at + 4);
    s.state.work_refresh_all();
    let queued = jobs(&s, &boss).await;
    assert_eq!(queued.len(), 1, "{queued:?}");
    assert_eq!(queued[0]["state"], "queued");
    assert_eq!(queued[0]["held"], true);
    assert_eq!(queued[0]["name"], "night run");
    let after = only(&s, &boss).await;
    assert_eq!(after["state"], "queued");
    assert_eq!(after["job"], queued[0]["id"]);
    assert_eq!(kinds(&s, &boss).await, ["schedule.queued"]);
}

#[tokio::test]
async fn a_late_one_is_missed_and_a_restart_queues_nothing_twice() {
    let s = server("schedule-late");
    let boss = ready(&s).await;
    let at = now() + 3600;
    for _ in 0..3 {
        let (status, body) = schedule(&s, &boss, wanted(at)).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
    }
    // the margin is 5 minutes: the server comes back an hour late and queues none of them
    s.state.look_at_schedules(at + 3600);
    s.state.look_at_schedules(at + 3602);
    assert!(jobs(&s, &boss).await.is_empty());
    let list = get(&s, &boss, "/api/v1/work/schedules").await;
    for item in list["items"].as_array().unwrap() {
        assert_eq!(item["state"], "missed", "{list}");
        assert_eq!(item["reason"], "late");
    }
    assert_eq!(kinds(&s, &boss).await, ["schedule.missed"; 3]);

    // one that was being made when the server stopped is not made again
    let file = s.dir.join("work-schedules.json");
    let cut = std::fs::read_to_string(&file)
        .unwrap()
        .replacen("\"missed\"", "\"firing\"", 1);
    std::fs::write(&file, cut).unwrap();
    let book = eh3d_server::schedules::ScheduleBook::open(&s.dir).unwrap();
    let states: Vec<_> = book.list();
    assert!(states.iter().all(|x| x.state.finished()));
    assert_eq!(
        states
            .iter()
            .filter(|x| x.reason.as_deref() == Some("interrupted"))
            .count(),
        1
    );
}

#[tokio::test]
async fn the_switch_off_queues_nothing_and_an_owner_without_the_right_fails() {
    let s = server("schedule-owner");
    let boss = ready(&s).await;
    let ana = user(&s, &boss, "ana", "operator").await;
    let at = now() + 3600;
    let (status, made) = schedule(&s, &ana, wanted(at)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let off = json!({"key": "job_schedule_enabled", "value": false});
    let (status, _) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(off),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    s.state.look_at_schedules(at + 1);
    assert_eq!(only(&s, &boss).await["state"], "pending");

    let on = json!({"key": "job_schedule_enabled", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"});
    let (status, _) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(on),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (status, body) = call(
        &s,
        Method::PUT,
        "/api/v1/users/ana",
        Some(&boss),
        Some(json!({"role": "viewer"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    s.state.look_at_schedules(at + 2);
    let after = only(&s, &boss).await;
    assert_eq!(after["state"], "failed");
    assert_eq!(after["reason"], "owner");
    assert!(jobs(&s, &boss).await.is_empty());
}

#[tokio::test]
async fn what_cannot_be_scheduled_is_refused_and_each_one_removes_its_own() {
    let s = server("schedule-refused");
    let boss = ready(&s).await;
    let ana = user(&s, &boss, "ana", "operator").await;
    let eva = user(&s, &boss, "eva", "operator").await;
    let at = now() + 3600;
    for (change, code) in [
        (json!({"at": now()}), "bad_schedule_time"),
        (json!({"at": at + 400 * 24 * 3600}), "bad_schedule_time"),
        (json!({"zone": "a b"}), "bad_schedule_time"),
        (json!({"machine": "none"}), "unknown_machine"),
        (json!({"name": ""}), "bad_name"),
        (json!({"request": "text"}), "bad_plugin_request"),
    ] {
        let mut body = wanted(at);
        for (key, value) in change.as_object().unwrap() {
            body[key] = value.clone();
        }
        let (_, reply) = schedule(&s, &ana, body).await;
        assert_eq!(reply["error"], code, "{change}");
    }

    let (status, made) = schedule(&s, &ana, wanted(at)).await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let path = format!("/api/v1/work/schedules/{}", made["id"].as_str().unwrap());
    // another person neither sees it nor removes it
    assert_eq!(
        get(&s, &eva, "/api/v1/work/schedules").await["items"],
        json!([])
    );
    let (status, body) = call(&s, Method::DELETE, &path, Some(&eva), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert_eq!(body["error"], "unknown_schedule");
    let (status, _) = call(&s, Method::DELETE, &path, Some(&ana), None).await;
    assert_eq!(status, StatusCode::OK);
    s.state.look_at_schedules(at + 1);
    assert!(jobs(&s, &boss).await.is_empty());
}
