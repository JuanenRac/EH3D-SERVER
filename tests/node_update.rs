// =============================================================================
// EH3D-SERVER - tests/node_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The update of the firmware of a node through the real router, against a node in memory that does what `docs/NODE_UPDATE.md` asks of a real one: it gives a number once,
//! checks the proof of the key before it writes, and keeps the firmware it runs unless the whole image arrived. The images are signed with a key made for the test.
//! No test opens a real network, and nothing here has run on a real node.

mod common;

use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use base64::Engine;
use common::{admin, call, server_with, user, Server};
use eh3d_server::node_update::{proof, NODE_PATH, PROTOCOL};
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

struct Model {
    key: String,
    product: &'static str,
    board: &'static str,
    version: String,
    enabled: bool,
    nonce: u32,
    /// The connection is cut after the first piece of the image.
    cut: bool,
    /// Time the node takes to answer an upload.
    slow_ms: u64,
    /// The image that was installed, if one was.
    installed: Option<usize>,
    uploads: u32,
}

type Node = Arc<Mutex<Model>>;

fn header<'a>(head: &'a str, name: &str) -> &'a str {
    head.lines()
        .find_map(|l| l.strip_prefix(name)?.strip_prefix(": "))
        .unwrap_or("")
        .trim()
}

async fn answer(stream: &mut tokio::net::TcpStream, status: &str, body: &Value) {
    let text = body.to_string();
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{text}",
        text.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
}

async fn serve(mut stream: tokio::net::TcpStream, node: Node) {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(i) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break i;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&data[..end]).to_string();
    let mut body = data[end + 4..].to_vec();
    if head.starts_with(&format!("GET {NODE_PATH} ")) {
        let info = {
            let mut m = node.lock().unwrap();
            m.nonce += 1;
            json!({"protocol": PROTOCOL, "product": m.product, "board": m.board, "version": m.version,
                "enabled": m.enabled, "nonce": format!("nonce{}", m.nonce)})
        };
        return answer(&mut stream, "200 OK", &info).await;
    }
    let length: usize = header(&head, "Content-Length").parse().unwrap_or(0);
    let cut = node.lock().unwrap().cut;
    while body.len() < length {
        if cut && !body.is_empty() {
            return;
        }
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    if cut {
        return;
    }
    let slow = node.lock().unwrap().slow_ms;
    tokio::time::sleep(std::time::Duration::from_millis(slow)).await;
    let (status, reply) = {
        let mut m = node.lock().unwrap();
        m.uploads += 1;
        let signature: usize = header(&head, "X-EH3D-Signature-Bytes").parse().unwrap_or(0);
        let digest = hex::encode(Sha256::digest(&body));
        let expected = proof(
            &m.key,
            &format!("nonce{}", m.nonce),
            m.product,
            m.board,
            header(&head, "X-EH3D-Version"),
            signature,
            body.len().saturating_sub(signature),
            &digest,
        );
        if header(&head, "X-EH3D-Mac") != expected || header(&head, "X-EH3D-Sha256") != digest {
            ("401 Unauthorized", json!({"error": "bad_proof"}))
        } else {
            m.installed = Some(body.len() - signature);
            m.version = header(&head, "X-EH3D-Version").to_string();
            ("200 OK", json!({"ok": true}))
        }
    };
    answer(&mut stream, status, &reply).await;
}

async fn start_node() -> (String, Node) {
    let node = Arc::new(Mutex::new(Model {
        key: String::new(),
        product: "eh3d_node_bungard",
        board: "s3-eth",
        version: "0.1.0".into(),
        enabled: true,
        nonce: 0,
        cut: false,
        slow_ms: 0,
        installed: None,
        uploads: 0,
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let shared = node.clone();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, shared.clone()));
        }
    });
    (address, node)
}

fn image(project: &str, version: &str, board: &str) -> Vec<u8> {
    let mut out = vec![0u8; 64 * 1024];
    out[0] = 0xe9;
    out[0x20..0x24].copy_from_slice(&0xabcd_5432u32.to_le_bytes());
    out[0x30..0x30 + version.len()].copy_from_slice(version.as_bytes());
    out[0x50..0x50 + project.len()].copy_from_slice(project.as_bytes());
    let mark = format!("EH3D-BOARD-MARK:{board}");
    out[0x200..0x200 + mark.len()].copy_from_slice(mark.as_bytes());
    out
}

fn put(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

/// What `ssh-keygen -Y sign -n eh3d-release` writes.
fn sign(pair: &Ed25519KeyPair, image: &[u8]) -> String {
    let mut message = b"SSHSIG".to_vec();
    for part in [&b"eh3d-release"[..], b"", b"sha512", &Sha512::digest(image)] {
        put(&mut message, part);
    }
    let signed = pair.sign(&message);
    let mut public = Vec::new();
    put(&mut public, b"ssh-ed25519");
    put(&mut public, pair.public_key().as_ref());
    let mut signature = Vec::new();
    put(&mut signature, b"ssh-ed25519");
    put(&mut signature, signed.as_ref());
    let mut blob = b"SSHSIG\0\0\0\x01".to_vec();
    for part in [&public[..], b"eh3d-release", b"", b"sha512", &signature] {
        put(&mut blob, part);
    }
    format!(
        "-----BEGIN SSH SIGNATURE-----\n{}\n-----END SSH SIGNATURE-----\n",
        base64::engine::general_purpose::STANDARD.encode(blob)
    )
}

fn key_pair() -> Ed25519KeyPair {
    let rng = ring::rand::SystemRandom::new();
    let document = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    Ed25519KeyPair::from_pkcs8(document.as_ref()).unwrap()
}

struct Bench {
    s: Server,
    boss: String,
    node: Node,
    pair: Ed25519KeyPair,
    key: String,
    address: String,
}

async fn switch(s: &Server, token: &str, on: bool) -> (StatusCode, Value) {
    call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(token),
        Some(json!({"key": "node_update_enabled", "value": on, "confirm_weak": on})),
    )
    .await
}

async fn bench(name: &str) -> Bench {
    let s = server_with(name, |c| c.node_update_enabled = true);
    let boss = admin(&s).await;
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/machines",
        Some(&boss),
        Some(json!({"id": "m1", "name": "Bungard", "model": "ccd-mtc", "connection": {"kind": "demo"}})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (address, node) = start_node().await;
    let pair = key_pair();
    s.state
        .node_updates
        .set_release_key(pair.public_key().as_ref().try_into().unwrap());
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&boss),
        Some(json!({"name": "Drill node", "kind": "bungard", "board": "s3-eth", "address": address, "machine": "m1"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    let key = body["key"].as_str().unwrap().to_string();
    node.lock().unwrap().key = key.clone();
    Bench {
        s,
        boss,
        node,
        pair,
        key,
        address,
    }
}

impl Bench {
    async fn image_as(&self, token: &str, image: &[u8], signature: &str) -> (StatusCode, Value) {
        let body = json!({
            "image": base64::engine::general_purpose::STANDARD.encode(image),
            "signature": signature,
        });
        call(
            &self.s,
            Method::POST,
            "/api/v1/node-updates/bungard-1/image",
            Some(token),
            Some(body),
        )
        .await
    }

    async fn image(&self, image: &[u8]) -> (StatusCode, Value) {
        self.image_as(&self.boss, image, &sign(&self.pair, image))
            .await
    }

    async fn send(&self, sha256: &Value, confirm: bool) -> (StatusCode, Value) {
        call(
            &self.s,
            Method::POST,
            "/api/v1/node-updates/bungard-1/send",
            Some(&self.boss),
            Some(json!({"sha256": sha256, "confirm": confirm})),
        )
        .await
    }

    async fn checked(&self) -> Value {
        let (status, body) = self
            .image(&image("eh3d_node_bungard", "0.2.0", "s3-eth"))
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["sha256"].clone()
    }

    fn installed(&self) -> Option<usize> {
        self.node.lock().unwrap().installed
    }

    fn audit(&self) -> String {
        let mut text = String::new();
        for entry in std::fs::read_dir(&self.s.dir).unwrap().flatten() {
            if entry.file_name().to_string_lossy().contains("audit") && entry.path().is_file() {
                text.push_str(&std::fs::read_to_string(entry.path()).unwrap_or_default());
            }
        }
        text
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_signed_image_goes_to_the_node_after_the_confirmation_and_the_key_is_told_once() {
    let b = bench("nu-good").await;
    assert_eq!(b.key.len(), 64);
    let (status, list) = call(
        &b.s,
        Method::GET,
        "/api/v1/node-updates",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(!list.to_string().contains(&b.key));
    let (status, info) = call(
        &b.s,
        Method::GET,
        "/api/v1/node-updates/bungard-1/info",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{info}");
    assert_eq!(info["version"], "0.1.0");
    let sha = b.checked().await;
    assert_eq!(b.installed(), None, "checking an image writes nothing");
    let (status, body) = b.send(&sha, false).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("confirm_required"))
    );
    assert_eq!(b.installed(), None);
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(
        (body["from_version"].as_str(), body["version"].as_str()),
        (Some("0.1.0"), Some("0.2.0"))
    );
    assert_eq!(b.installed(), Some(64 * 1024));
    // one confirmation, one upload
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("nothing_staged"))
    );
    let audit = b.audit();
    assert!(
        audit.contains("node_update_send") && audit.contains("node_update_result"),
        "{audit}"
    );
    assert!(!audit.contains(&b.key));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_wrong_key_and_a_cut_connection_leave_the_node_as_it_was() {
    let b = bench("nu-key").await;
    b.node.lock().unwrap().key = "0".repeat(64);
    let sha = b.checked().await;
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::BAD_GATEWAY, Some("node_update_refused"))
    );
    assert!(body["detail"].as_str().unwrap().contains("bad_proof"));
    assert!(!body.to_string().contains(&b.key));
    assert_eq!(b.installed(), None);
    {
        let mut m = b.node.lock().unwrap();
        m.key = b.key.clone();
        m.cut = true;
    }
    let sha = b.checked().await;
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::BAD_GATEWAY, Some("node_unreachable"))
    );
    assert_eq!(b.installed(), None);
    assert_eq!(b.node.lock().unwrap().version, "0.1.0");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_image_that_is_not_for_this_node_or_not_signed_is_refused_before_the_node_is_written() {
    let b = bench("nu-image").await;
    let good = image("eh3d_node_bungard", "0.2.0", "s3-eth");
    let other = key_pair();
    for (signature, error) in [
        (String::new(), "firmware_unsigned"),
        (sign(&other, &good), "firmware_unsigned"),
        (sign(&b.pair, b"another file"), "firmware_unsigned"),
    ] {
        let (_, body) = b.image_as(&b.boss, &good, &signature).await;
        assert_eq!(body["error"], error);
    }
    for (bytes, error) in [
        (
            image("eh3d_node_bungard", "0.2.0", "s3-wifi"),
            "firmware_wrong_node",
        ),
        (
            image("eh3d-node-bungard-aux", "0.2.0", "s3-eth"),
            "firmware_wrong_node",
        ),
        (
            image("eh3d_node_bungard", "0.1.0", "s3-eth"),
            "firmware_not_newer",
        ),
        (
            image("eh3d_node_bungard", "0.0.9", "s3-eth"),
            "firmware_not_newer",
        ),
        (vec![1u8; 4096], "bad_firmware_image"),
    ] {
        let (_, body) = b.image(&bytes).await;
        assert_eq!(body["error"], error);
    }
    // the node at the address is not the one that was registered, and a node that takes no updates
    b.node.lock().unwrap().board = "s3-wifi";
    assert_eq!(b.image(&good).await.1["error"], "firmware_wrong_node");
    b.node.lock().unwrap().board = "s3-eth";
    b.node.lock().unwrap().enabled = false;
    assert_eq!(b.image(&good).await.1["error"], "node_update_disabled");
    assert_eq!(b.node.lock().unwrap().uploads, 0);
    assert_eq!(b.installed(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_machine_with_a_job_is_not_updated_and_no_job_starts_while_it_is() {
    let b = bench("nu-busy").await;
    let drill = json!({
        "kind": "drill", "drill_format": "mils", "name": "board",
        "tools": [{"number": 1, "feed_mm_min": 1000, "spindle_rpm": 24000}],
        "holes": [{"tool": 1, "x_mm": 10, "y_mm": 10}]
    });
    let (status, job) = call(
        &b.s,
        Method::POST,
        "/api/v1/machines/m1/jobs",
        Some(&b.boss),
        Some(drill.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{job}");
    let start = format!("/api/v1/jobs/{}/start", job["id"].as_str().unwrap());

    // while the image is on its way, the job does not start
    let sha = b.checked().await;
    b.node.lock().unwrap().slow_ms = 1500;
    let (sent, started) = tokio::join!(b.send(&sha, true), async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        call(&b.s, Method::POST, &start, Some(&b.boss), None).await
    });
    assert_eq!(sent.0, StatusCode::OK, "{}", sent.1);
    assert_eq!(
        (started.0, started.1["error"].as_str()),
        (StatusCode::CONFLICT, Some("machine_busy"))
    );

    // with the job running, nothing is sent
    b.node.lock().unwrap().version = "0.1.0".into();
    b.node.lock().unwrap().slow_ms = 0;
    let sha = b.checked().await;
    let (status, body) = call(&b.s, Method::POST, &start, Some(&b.boss), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("machine_busy"))
    );
    let (_, body) = b
        .image(&image("eh3d_node_bungard", "0.3.0", "s3-eth"))
        .await;
    assert_eq!(body["error"], "machine_busy");
    assert_eq!(b.node.lock().unwrap().uploads, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_an_administrator_in_person_and_only_while_the_switch_is_on() {
    let s = server_with("nu-off", |_| {});
    let boss = admin(&s).await;
    let new = json!({"name": "n", "kind": "bungard", "board": "s3-eth", "address": "127.0.0.1:9", "machine": "m1"});
    let (status, body) = call(&s, Method::GET, "/api/v1/node-updates", Some(&boss), None).await;
    assert_eq!(
        (status, body["enabled"].as_bool()),
        (StatusCode::OK, Some(false))
    );
    for (path, body) in [
        ("/api/v1/node-updates", new.clone()),
        (
            "/api/v1/node-updates/x/image",
            json!({"image": "", "signature": ""}),
        ),
        (
            "/api/v1/node-updates/x/send",
            json!({"sha256": "a", "confirm": true}),
        ),
    ] {
        let (status, answer) = call(&s, Method::POST, path, Some(&boss), Some(body)).await;
        assert_eq!(
            (status, answer["error"].as_str()),
            (StatusCode::CONFLICT, Some("node_update_off")),
            "{path}"
        );
    }
    // a program token neither switches it on nor registers; an operator does neither
    let program =
        common::scoped_token(&s, &boss, "admin", &["admin:policy", "machines:manage"]).await;
    assert_eq!(switch(&s, &program, true).await.0, StatusCode::FORBIDDEN);
    let operator = user(&s, &boss, "ana", "operator").await;
    assert_eq!(
        call(
            &s,
            Method::GET,
            "/api/v1/node-updates",
            Some(&operator),
            None
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    assert_eq!(switch(&s, &boss, true).await.0, StatusCode::OK);
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&program),
        Some(new.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");
    assert_eq!(
        call(
            &s,
            Method::POST,
            "/api/v1/node-updates",
            Some(&operator),
            Some(new.clone())
        )
        .await
        .0,
        StatusCode::FORBIDDEN
    );
    // a machine that is not one of the server
    let (_, body) = call(
        &s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&boss),
        Some(new),
    )
    .await;
    assert_eq!(body["error"], "bad_update_node");
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_forgets_the_key_and_the_image_that_waited() {
    let b = bench("nu-revoke").await;
    let (status, body) = call(
        &b.s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&b.boss),
        Some(json!({"name": "again", "kind": "bungard", "board": "s3-eth", "address": b.address, "machine": "m1"})),
    )
    .await;
    assert_eq!(
        (status, body["error"].as_str()),
        (StatusCode::CONFLICT, Some("update_node_exists"))
    );
    let sha = b.checked().await;
    let file = b.s.dir.join("node-update.json");
    assert!(std::fs::read_to_string(&file).unwrap().contains(&b.key));
    let (status, _) = call(
        &b.s,
        Method::DELETE,
        "/api/v1/node-updates/bungard-1",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(b.send(&sha, true).await.1["error"], "unknown_update_node");
    for entry in std::fs::read_dir(&b.s.dir).unwrap().flatten() {
        if entry.path().is_file() {
            let text = String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap()).to_string();
            assert!(!text.contains(&b.key), "{:?}", entry.file_name());
        }
    }
}
