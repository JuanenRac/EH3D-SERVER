// =============================================================================
// EH3D-SERVER - src/node_versions.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The version of the firmware of the nodes the server reaches, **read only**: `GET /api/v1/nodes/versions` puts next to each node the version it says and the version
//! `server.cfg` expects of its kind, and marks the ones that need a look. The nodes are the registered feeder and head nodes of the pick-and-place machines (what the
//! poller already heard; no connection is opened for them) and the node of the drill head of every machine that names one (`head_address`), which is asked for its open
//! status when the list is read.
//!
//! This route never sends a node an image nor an order (the update of the drilling nodes is `src/node_update.rs`, apart and behind its own switch). Off until the switch `node_versions_enabled` is on. Nothing here has run against a real node.

use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Value};

use crate::api::{ApiError, ApiResult, Authed, Shared};
use crate::auth::Role;
use crate::config::ServerConfig;
use crate::sync::Locked;

/// The longest version of a node that is kept.
const MAX_VERSION: usize = 32;
/// How long the node of a drill head has to answer.
const HEAD_TIMEOUT: Duration = Duration::from_secs(3);

/// The switch and the version expected of each kind of node, from `server.cfg`. An empty version: that kind is shown and not judged.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Expected {
    pub enabled: bool,
    pub feeder: String,
    pub head: String,
    pub drill_head: String,
}

impl Expected {
    pub fn from_config(c: &ServerConfig) -> Expected {
        Expected {
            enabled: c.node_versions_enabled,
            feeder: c.node_version_feeder.clone(),
            head: c.node_version_head.clone(),
            drill_head: c.node_version_drill_head.clone(),
        }
    }

    fn of(&self, kind: &str) -> &str {
        match kind {
            "feeder" => &self.feeder,
            "head" => &self.head,
            _ => &self.drill_head,
        }
    }
}

/// The numbers of a version: one to four, separated by dots, with an optional `v` in front; the ones left out are zero. Anything else (a suffix, a word) is not a version.
pub fn numbers(text: &str) -> Option<[u32; 4]> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let mut out = [0u32; 4];
    for (i, part) in text.split('.').enumerate() {
        if i == out.len() || part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        out[i] = part.parse().ok()?;
    }
    Some(out)
}

/// How the version a node says compares with the one expected: `unchecked` (nothing is expected), `unknown` (the node said none that can be read), `behind`, `current`
/// or `ahead`.
pub fn state(said: Option<&str>, expected: &str) -> &'static str {
    let Some(want) = numbers(expected) else {
        return "unchecked";
    };
    match said.and_then(numbers) {
        None => "unknown",
        Some(have) => match have.cmp(&want) {
            std::cmp::Ordering::Less => "behind",
            std::cmp::Ordering::Equal => "current",
            std::cmp::Ordering::Greater => "ahead",
        },
    }
}

/// Whether a person should look at this node: it is in use and its version is older than expected or cannot be read.
pub fn needs_look(in_use: bool, state: &str) -> bool {
    in_use && matches!(state, "behind" | "unknown")
}

/// The version in the status a node answered, cut and without control characters; `None` when the answer has none.
pub fn said_version(body: &[u8]) -> Option<String> {
    let v: Value = serde_json::from_slice(body).ok()?;
    let text: String = v
        .get("version")?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_VERSION)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// One node of the list.
struct Node {
    kind: String,
    id: String,
    name: String,
    machine: String,
    version: Option<String>,
    in_use: bool,
}

fn entry(n: Node, expected: &Expected) -> Value {
    let want = expected.of(&n.kind);
    let state = state(n.version.as_deref(), want);
    json!({
        "kind": n.kind, "id": n.id, "name": n.name, "machine": n.machine,
        "version": n.version, "expected": if want.is_empty() { Value::Null } else { json!(want) },
        "state": state, "enabled": n.in_use, "notice": needs_look(n.in_use, state),
    })
}

/// The nodes of the drill heads: one for each machine whose configuration names one, asked all at once.
async fn drill_heads(s: &Shared) -> Vec<Node> {
    let targets: Vec<(String, String, crate::head::Place, String)> = {
        let machines = s.machines.locked();
        machines
            .list()
            .iter()
            .filter_map(|m| {
                let c = m.connection_config().ok()?;
                (!c.head_address.trim().is_empty()).then(|| {
                    (
                        m.id.clone(),
                        m.name.clone(),
                        crate::head::Place {
                            address: c.head_address.clone(),
                            certificate: m.head_certificate().ok().flatten(),
                        },
                        c.head_token.clone(),
                    )
                })
            })
            .collect()
    };
    let asked: Vec<_> = targets
        .into_iter()
        .map(|(id, name, place, token)| {
            let question = tokio::spawn(async move {
                match tokio::time::timeout(
                    HEAD_TIMEOUT,
                    crate::head::fetch(&place, &token, "GET", "/api/status"),
                )
                .await
                {
                    Ok(Ok((200, _, body))) => said_version(&body),
                    _ => None,
                }
            });
            (id, name, question)
        })
        .collect();
    let mut out = Vec::new();
    for (id, name, question) in asked {
        out.push(Node {
            kind: "drill_head".into(),
            machine: id.clone(),
            id,
            name,
            version: question.await.ok().flatten(),
            in_use: true,
        });
    }
    out
}

/// The registered nodes of the pick-and-place machines, with what the poller heard last (nothing while their switch is off).
fn pnp(s: &Shared) -> Vec<Node> {
    if !s.pnp_nodes.limits.enabled {
        return Vec::new();
    }
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    s.pnp_nodes
        .list_views(Instant::now())
        .iter()
        .map(|v| Node {
            kind: text(&v["kind"]),
            id: text(&v["id"]),
            name: text(&v["name"]),
            machine: text(&v["machine"]),
            version: v["status"]["version"].as_str().map(str::to_string),
            in_use: v["enabled"].as_bool() == Some(true),
        })
        .collect()
}

async fn versions(State(s): State<Shared>, Authed(who, _): Authed) -> ApiResult {
    crate::api::need(&who, Role::Viewer)?;
    crate::api::need_scope(&who, "machines:view")?;
    if !s.node_versions.enabled {
        return Err(ApiError::new(
            StatusCode::NOT_IMPLEMENTED,
            "node_versions_off",
            "the versions of the nodes are not read on this server (node_versions_enabled)",
        ));
    }
    let mut nodes = pnp(&s);
    nodes.extend(drill_heads(&s).await);
    let nodes: Vec<Value> = nodes
        .into_iter()
        .map(|n| entry(n, &s.node_versions))
        .collect();
    let count = |state: &str| nodes.iter().filter(|n| n["state"] == state).count();
    let summary = json!({
        "total": nodes.len(),
        "notices": nodes.iter().filter(|n| n["notice"] == true).count(),
        "behind": count("behind"), "current": count("current"), "ahead": count("ahead"),
        "unknown": count("unknown"), "unchecked": count("unchecked"),
    });
    Ok(axum::Json(json!({
        "nodes": nodes,
        "summary": summary,
        "update": "at_the_node",
        "evidence": "simulator",
    })))
}

pub fn routes() -> Router<Shared> {
    Router::new().route("/api/v1/nodes/versions", get(versions))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_one_to_four_numbers_and_nothing_else() {
        assert_eq!(numbers("0.1.8"), Some([0, 1, 8, 0]));
        assert_eq!(numbers("v0.8.0.9"), Some([0, 8, 0, 9]));
        for bad in [
            "",
            "v",
            "sim",
            "1.",
            ".1",
            "1.2.3.4.5",
            "0.1.8-dirty",
            "+1",
            "1 ",
            "99999999999",
        ] {
            assert_eq!(numbers(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_node_is_judged_only_when_a_version_is_expected() {
        assert_eq!(state(Some("0.1.8"), ""), "unchecked");
        assert_eq!(state(None, ""), "unchecked");
        assert_eq!(state(None, "0.1.8"), "unknown");
        assert_eq!(state(Some("sim"), "0.1.8"), "unknown");
        assert_eq!(state(Some("0.1.7"), "0.1.8"), "behind");
        assert_eq!(state(Some("0.7.9"), "0.8.0.0"), "behind");
        assert_eq!(state(Some("0.8.0"), "0.8.0.0"), "current");
        assert_eq!(state(Some("0.10.0"), "0.9.9"), "ahead");
    }

    #[test]
    fn a_notice_is_for_a_node_in_use_that_is_old_or_cannot_be_read() {
        assert!(needs_look(true, "behind") && needs_look(true, "unknown"));
        for quiet in ["current", "ahead", "unchecked"] {
            assert!(!needs_look(true, quiet), "{quiet}");
        }
        assert!(!needs_look(false, "behind"));
    }

    #[test]
    fn only_a_text_version_of_a_json_answer_is_taken() {
        assert_eq!(
            said_version(br#"{"version":"0.1.8"}"#).as_deref(),
            Some("0.1.8")
        );
        for bad in [&b"no"[..], b"{}", br#"{"version":3}"#, br#"{"version":""}"#] {
            assert_eq!(said_version(bad), None);
        }
        let long = format!(r#"{{"version":"{}"}}"#, "1".repeat(200));
        assert_eq!(
            said_version(long.as_bytes()).map(|v| v.len()),
            Some(MAX_VERSION)
        );
    }
}
