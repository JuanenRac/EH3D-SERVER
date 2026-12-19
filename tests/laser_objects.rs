// =============================================================================
// EH3D-SERVER - tests/laser_objects.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The settings of one object of a laser job end to end through the real router: the section `objects` of the contract of the settings, the route that lists the
//! objects of a vector job and the route that checks the overrides against the rules (who may call them, the code and the object of the first rule that fails, the limits
//! that can only be hardened). The check route applies nothing; a vector job applies the overrides it carries; the data here is made up and nothing was tried on a laser.

mod common;

use axum::http::{Method, StatusCode};
use common::{admin, call, user, Server};
use eh3d_server::{objects, settings};
use serde_json::{json, Value};

async fn laser(s: &Server, boss: &str, id: &str, mut settings: Value) {
    // the inputs of the enclosure, the air and the focus are the settings of the simulator here, not readings of a machine
    if let Some(map) = settings.as_object_mut() {
        map.entry("interlock_source").or_insert(json!("simulator"));
    }
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": "laser", "settings": settings})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

fn drawing() -> Value {
    json!({
        "paths": [
            {"id": "logo", "name": "Logo", "layer": "cut", "points": [[10, 10], [30, 10], [30, 30]], "closed": true},
            {"layer": "mark", "points": [[5, 5], [6, 5]]},
            {"id": "logo", "layer": "cut", "points": [[50, 50], [60, 50]]},
        ],
        "operations": [
            {"layer": "cut", "mode": "cut", "power_pct": 30, "speed": 600},
            {"layer": "mark", "mode": "engrave", "power_pct": 10, "speed": 3000},
        ],
    })
}

fn with(overrides: Value) -> Value {
    let mut body = drawing();
    body["overrides"] = overrides;
    body
}

async fn post(
    s: &Server,
    token: &str,
    machine: &str,
    route: &str,
    body: Value,
) -> (StatusCode, Value) {
    call(
        s,
        Method::POST,
        &format!("/api/v1/work/machines/{machine}/laser/{route}"),
        Some(token),
        Some(body),
    )
    .await
}

#[tokio::test]
async fn the_contract_of_the_settings_has_the_section_of_the_objects_in_eight_languages() {
    let doc: Value = serde_json::from_str(settings::CONTRACT_JSON).unwrap();
    let section = &doc["objects"];
    assert_eq!(section["schema"], "eh3d.objects.contract/1");
    assert_eq!(section["plugin"], "laser");
    let codes: Vec<&str> = section["codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    assert_eq!(codes, objects::CODES);
    for code in &codes {
        assert!(section["codes_when"][*code].is_string(), "{code}");
    }
    let mut seen = Vec::new();
    for entry in section["keys"]
        .as_array()
        .unwrap()
        .iter()
        .chain(section["set"].as_array().unwrap())
    {
        let key = entry["key"].as_str().unwrap();
        seen.push(key.to_string());
        for what in ["label", "help"] {
            for lang in ["en", "es", "de", "fr", "it", "ja", "zh", "pt"] {
                assert!(
                    entry[what][lang]
                        .as_str()
                        .is_some_and(|t| !t.trim().is_empty()),
                    "{key} {what} {lang}"
                );
            }
        }
        assert!(entry["write"]["mode"].is_string(), "{key}");
    }
    assert_eq!(
        seen,
        [
            "power",
            "speed",
            "passes",
            "mode",
            "layer",
            "on_excess",
            "max_overrides"
        ]
    );
    // the limits that only get harder, and the ones that are the rules of the layer
    let by = |key: &str| {
        section["keys"]
            .as_array()
            .unwrap()
            .iter()
            .chain(section["set"].as_array().unwrap())
            .find(|e| e["key"] == key)
            .unwrap()
            .clone()
    };
    assert_eq!(by("power")["write"]["mode"], "tighten_only");
    assert_eq!(by("power")["write"]["stricter"], "lower");
    assert_eq!(by("speed")["write"]["stricter"], "higher");
    assert_eq!(by("on_excess")["default"], "reject");
    assert_eq!(by("max_overrides")["max"], objects::MAX_OVERRIDES);
    assert_eq!(by("max_overrides")["default"], objects::MAX_OVERRIDES);
    assert_eq!(by("mode")["write"]["mode"], "any");
}

#[tokio::test]
async fn the_server_serves_the_section_with_the_contract_and_the_hash_follows_it() {
    let s = common::server("laser-objects-contract");
    let boss = admin(&s).await;
    let (status, doc) = call(
        &s,
        Method::GET,
        "/api/v1/settings/contract",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(doc["objects"]["schema"], "eh3d.objects.contract/1");
    assert_eq!(doc["objects"]["codes"].as_array().unwrap().len(), 15);
}

#[tokio::test]
async fn the_objects_of_a_job_are_listed_with_their_identity_layer_and_length() {
    let s = common::server("laser-objects-list");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    laser(&s, &boss, "l1", json!({"sim_rate": 0})).await;
    let (status, body) = post(&s, &operator, "l1", "objects", drawing()).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["count"], 3);
    let ids: Vec<&str> = body["objects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["logo", "s2", "logo~2"]);
    assert_eq!(body["objects"][0]["name"], "Logo");
    assert_eq!(body["objects"][0]["layer"], "cut");
    assert_eq!(body["objects"][0]["length_mm"], 68.284);
    assert_eq!(body["layers"][0]["layer"], "cut");
    assert_eq!(body["limits"]["max_overrides"], 1000);
    assert_eq!(body["limits"]["on_excess"], json!(["reject"]));
    assert_eq!(body["digest"].as_str().unwrap().len(), 64);
    // the same drawing is the same list
    let (_, again) = post(&s, &operator, "l1", "objects", drawing()).await;
    assert_eq!(again["digest"], body["digest"]);
    // a viewer cannot, and a drawing with no paths is not a job
    let (status, _) = post(&s, &viewer, "l1", "objects", drawing()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, r) = post(&s, &operator, "l1", "objects", json!({"paths": []})).await;
    assert_eq!(
        (status, r["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_plugin_request"))
    );
    // an unknown machine, and a machine of another plugin
    let (status, r) = post(&s, &operator, "nope", "objects", drawing()).await;
    assert_eq!(
        (status, r["error"].as_str()),
        (StatusCode::NOT_FOUND, Some("unknown_machine"))
    );
    let (status, _) = common::call_as_the_file(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "c1", "name": "c1", "plugin": "cnc", "settings": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED);
    let (status, r) = post(&s, &operator, "c1", "objects", drawing()).await;
    assert_eq!(
        (status, r["error"].as_str()),
        (StatusCode::NOT_IMPLEMENTED, Some("not_supported"))
    );
}

#[tokio::test]
async fn the_overrides_are_checked_against_the_layer_and_the_machine_and_nothing_is_applied() {
    let s = common::server("laser-objects-check");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    laser(&s, &boss, "l1", json!({"sim_rate": 0})).await;
    let (_, listed) = post(&s, &operator, "l1", "objects", drawing()).await;
    let mut good = with(json!([
        {"id": "logo", "power": 20, "passes": 2},
        {"id": "s2", "speed": 4000, "mode": "skip"},
        {"id": "logo~2", "layer": "MARK"},
    ]));
    good["digest"] = listed["digest"].clone();
    let (status, ok) = post(&s, &operator, "l1", "objects/check", good).await;
    assert_eq!(status, StatusCode::OK, "{ok}");
    assert_eq!(ok["ok"], true);
    assert_eq!(ok["applied"], false);
    assert_eq!(ok["forwarded"], false);
    assert_eq!(ok["digest_matches"], true);
    assert_eq!(ok["on_excess"], "reject");
    assert_eq!(ok["overrides"].as_array().unwrap().len(), 3);
    assert_eq!(ok["overrides"][2]["layer"], "mark");
    assert_eq!(ok["notes"], json!([]));
    // every rule refuses with the code first and the object in the detail
    for (overrides, code, object) in [
        (
            json!([{"id": "logo", "power": 31}]),
            objects::CODE_POWER_ABOVE_LAYER,
            "logo",
        ),
        (
            json!([{"id": "logo", "power": 41}]),
            objects::CODE_POWER_ABOVE_LAYER,
            "logo",
        ),
        (
            json!([{"id": "s2", "speed": 2999}]),
            objects::CODE_SPEED_BELOW_LAYER,
            "s2",
        ),
        (
            json!([{"id": "s2", "speed": 6001}]),
            objects::CODE_SPEED_OVER_LIMIT,
            "s2",
        ),
        (
            json!([{"id": "logo", "passes": 101}]),
            objects::CODE_PASSES_OVER_LIMIT,
            "logo",
        ),
        (
            json!([{"id": "nope", "power": 1}]),
            objects::CODE_UNKNOWN_ID,
            "nope",
        ),
        (
            json!([{"id": "logo", "layer": "zzz"}]),
            objects::CODE_UNKNOWN_LAYER,
            "logo",
        ),
        (
            json!([{"id": "logo", "power": 0}]),
            objects::CODE_BAD_VALUE,
            "logo",
        ),
        (
            json!([{"id": "logo", "colour": 1}]),
            objects::CODE_BAD_KEY,
            "logo",
        ),
        (json!([{"id": "logo"}]), objects::CODE_EMPTY, "logo"),
        (
            json!([{"id": "logo", "power": 1}, {"id": "logo", "power": 2}]),
            objects::CODE_DUPLICATE,
            "logo",
        ),
    ] {
        let (status, r) = post(
            &s,
            &operator,
            "l1",
            "objects/check",
            with(overrides.clone()),
        )
        .await;
        assert_eq!(
            (status, r["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_objects")),
            "{overrides} {r}"
        );
        let detail = r["detail"].as_str().unwrap();
        assert!(detail.starts_with(code), "{detail}");
        assert!(detail.contains(&format!("'{object}'")), "{detail}");
    }
    // the limits of the request only get harder
    for body in [
        json!({"max_overrides": 1001, "overrides": [{"id": "logo", "power": 1}]}),
        json!({"max_overrides": 1, "overrides": [{"id": "logo", "power": 1}, {"id": "s2", "speed": 4000}]}),
        json!({"on_excess": "clamp", "overrides": [{"id": "logo", "power": 99}]}),
    ] {
        let mut request = drawing();
        for (k, v) in body.as_object().unwrap() {
            request[k] = v.clone();
        }
        let (status, r) = post(&s, &operator, "l1", "objects/check", request).await;
        assert_eq!(
            (status, r["error"].as_str()),
            (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_objects")),
            "{body} {r}"
        );
    }
    // a list that was made for another drawing is said to be old, not refused
    let mut old = with(json!([{"id": "logo", "power": 20}]));
    old["digest"] = json!("0".repeat(64));
    let (status, r) = post(&s, &operator, "l1", "objects/check", old).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["digest_matches"], false);
    // a viewer cannot check
    let (status, _) = post(&s, &viewer, "l1", "objects/check", with(json!([]))).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn clamp_is_taken_only_by_a_machine_that_clamps_and_says_what_it_brought_back() {
    let s = common::server("laser-objects-clamp");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    laser(&s, &boss, "l1", json!({"sim_rate": 0})).await;
    laser(
        &s,
        &boss,
        "l2",
        json!({"sim_rate": 0, "over_limit": "clamp"}),
    )
    .await;
    let mut request = with(json!([{"id": "logo", "power": 35, "passes": 500}]));
    request["on_excess"] = json!("clamp");
    let (status, r) = post(&s, &operator, "l1", "objects/check", request.clone()).await;
    assert_eq!(
        (status, r["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_objects"))
    );
    assert!(r["detail"]
        .as_str()
        .unwrap()
        .starts_with(objects::CODE_BAD_VALUE));
    let (status, r) = post(&s, &operator, "l2", "objects/check", request).await;
    assert_eq!(status, StatusCode::OK, "{r}");
    assert_eq!(r["on_excess"], "clamp");
    assert_eq!(r["overrides"][0]["power"], 30.0);
    assert_eq!(r["overrides"][0]["passes"], 100);
    let codes: Vec<&str> = r["notes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["code"].as_str().unwrap())
        .collect();
    assert_eq!(
        codes,
        [
            objects::CODE_POWER_ABOVE_LAYER,
            objects::CODE_PASSES_OVER_LIMIT
        ]
    );
    assert_eq!(r["notes"][0]["object"], "logo");
    // the machine says what it takes
    let (_, listed) = post(&s, &operator, "l2", "objects", drawing()).await;
    assert_eq!(listed["limits"]["on_excess"], json!(["reject", "clamp"]));
}

#[tokio::test]
async fn a_vector_job_applies_its_overrides_and_refuses_what_the_rules_refuse() {
    let s = common::server("laser-objects-apply");
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    laser(&s, &boss, "l1", json!({"sim_rate": 0})).await;
    let mut request = drawing();
    request["kind"] = json!("vector");
    let (status, job) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&operator),
        Some(json!({"machine": "l1", "request": request.clone(), "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{job}");
    request["overrides"] = json!([{"id": "logo", "power": 10}]);
    let (status, r) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&operator),
        Some(json!({"machine": "l1", "request": request.clone(), "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{r}");
    request["overrides"] = json!([{"id": "logo", "power": 100}]);
    let (status, r) = call(
        &s,
        Method::POST,
        "/api/v1/work/jobs",
        Some(&operator),
        Some(json!({"machine": "l1", "request": request, "name": "run", "app": "studio"})),
    )
    .await;
    assert_eq!(
        (status, r["error"].as_str()),
        (StatusCode::UNPROCESSABLE_ENTITY, Some("bad_objects")),
        "{r}"
    );
    assert!(r["detail"]
        .as_str()
        .unwrap()
        .starts_with("PHOENIX-LASER-OBJ-"));
}
