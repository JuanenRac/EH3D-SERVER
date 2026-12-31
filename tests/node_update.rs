// =============================================================================
// EH3D-SERVER - tests/node_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The update of the firmware of a node through the real router, against a node in memory that does what `docs/NODE_UPDATE.md` asks of a real one: it gives a number once,
//! checks the proof of the key before it writes, and keeps the firmware it runs unless the whole image arrived. The images are signed with a key made for the test.
//! No test opens a real network, and nothing here has run on a real node.

mod common;

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use axum::http::{Method, StatusCode};
use base64::Engine;
use common::{admin, call, server_with, user, Server};
use eh3d_server::node_update::{proof, NODE_PATH, PROTOCOL};
use eh3d_server::totp::{code_at, STEP_SECS};
use ring::signature::{Ed25519KeyPair, KeyPair};
use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{json, Value};
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// The password of the administrator of `common::admin`.
const BOSS_PASSWORD: &str = "una-clave-larga";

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
        Some(json!({"key": "node_update_enabled", "value": on, "confirm_weak": on, "account_password": "una-clave-larga"})),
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
        Some(json!({"name": "Drill node", "kind": "bungard", "board": "s3-eth", "address": address, "machine": "m1", "account_password": BOSS_PASSWORD})),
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
            Some(json!({"sha256": sha256, "confirm": confirm, "account_password": BOSS_PASSWORD})),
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
        Some(json!({"name": "again", "kind": "bungard", "board": "s3-eth", "address": b.address, "machine": "m1", "account_password": BOSS_PASSWORD})),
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

// ---- HTTPS: a TLS front with a certificate of its own, like the one a node makes for itself, in front of the node in memory ----

struct Front {
    address: String,
    /// The certificate shown from now on and its fingerprint.
    certificate: Arc<Mutex<(Arc<ServerConfig>, String)>>,
    /// The first line of every request that arrived after a handshake.
    requests: Arc<Mutex<Vec<String>>>,
}

impl Front {
    fn made() -> (Arc<ServerConfig>, String) {
        let made = rcgen::generate_simple_self_signed(vec!["bungard-1".to_string()]).unwrap();
        let der = made.cert.der().clone();
        let fingerprint = hex::encode(Sha256::digest(der.as_ref()));
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.key_pair.serialize_der()));
        let config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![der], key)
                .unwrap();
        (Arc::new(config), fingerprint)
    }

    fn start(node_address: String) -> Front {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let certificate = Arc::new(Mutex::new(Front::made()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (shown, seen) = (certificate.clone(), requests.clone());
        std::thread::spawn(move || {
            while let Ok((socket, _)) = listener.accept() {
                let config = shown.lock().unwrap().0.clone();
                let (node, seen) = (node_address.clone(), seen.clone());
                std::thread::spawn(move || relay(socket, config, &node, &seen));
            }
        });
        Front {
            address,
            certificate,
            requests,
        }
    }

    fn fingerprint(&self) -> String {
        self.certificate.lock().unwrap().1.clone()
    }

    /// The node has another certificate from now on.
    fn change(&self) {
        *self.certificate.lock().unwrap() = Front::made();
    }

    fn requests(&self) -> usize {
        self.requests.lock().unwrap().len()
    }
}

/// One connection: the request is read whole over TLS, carried to the node, and its answer carried back.
fn relay(
    socket: std::net::TcpStream,
    config: Arc<ServerConfig>,
    node: &str,
    seen: &Mutex<Vec<String>>,
) {
    let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), socket);
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&data[..end]).to_string();
            let length: usize = header(&head, "Content-Length").parse().unwrap_or(0);
            if data.len() >= end + 4 + length {
                seen.lock()
                    .unwrap()
                    .push(head.lines().next().unwrap_or("").to_string());
                break;
            }
        }
        match tls.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
    }
    let Ok(mut plain) = std::net::TcpStream::connect(node) else {
        return;
    };
    if plain.write_all(&data).is_err() {
        return;
    }
    let mut answer = Vec::new();
    // the node in memory closes after its answer
    let _ = plain.read_to_end(&mut answer);
    let _ = tls.write_all(&answer);
    tls.conn.send_close_notify();
    let _ = tls.flush();
}

/// A bench whose node is reached over HTTPS, with nothing confirmed yet.
async fn https_bench(name: &str) -> (Bench, Front, Value) {
    let b = bench(name).await;
    let (status, _) = call(
        &b.s,
        Method::DELETE,
        "/api/v1/node-updates/bungard-1",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let front = Front::start(b.address.clone());
    let (status, body) = call(
        &b.s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&b.boss),
        Some(json!({"name": "Drill node", "kind": "bungard", "board": "s3-eth", "address": front.address, "machine": "m1", "scheme": "https", "account_password": BOSS_PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    b.node.lock().unwrap().key = body["key"].as_str().unwrap().to_string();
    (b, front, body)
}

async fn confirm(b: &Bench, sha256: &str, password: Option<&str>) -> (StatusCode, Value) {
    call(
        &b.s,
        Method::POST,
        "/api/v1/node-updates/bungard-1/certificate",
        Some(&b.boss),
        Some(json!({"sha256": sha256, "confirm": true, "account_password": password})),
    )
    .await
}

fn said(answer: &(StatusCode, Value)) -> (StatusCode, &str) {
    (answer.0, answer.1["error"].as_str().unwrap_or(""))
}

#[tokio::test(flavor = "multi_thread")]
async fn over_https_nothing_is_asked_of_a_node_until_a_person_confirmed_its_certificate() {
    let (b, front, made) = https_bench("nu-https").await;
    assert_eq!(made["certificate_shown"], front.fingerprint());
    assert_eq!(made["node"]["certificate_confirmed"], false);
    let good = image("eh3d_node_bungard", "0.2.0", "s3-eth");
    assert_eq!(
        said(&b.image(&good).await),
        (StatusCode::CONFLICT, "node_certificate_unconfirmed")
    );
    assert_eq!(front.requests(), 0);
    assert_eq!(
        said(&confirm(&b, &front.fingerprint(), None).await),
        (StatusCode::FORBIDDEN, "account_password_required")
    );
    assert_eq!(
        said(&confirm(&b, &front.fingerprint(), Some("not-the-password")).await),
        (StatusCode::FORBIDDEN, "wrong_password")
    );
    let other = confirm(&b, &"0".repeat(64), Some(BOSS_PASSWORD)).await;
    assert_eq!(
        said(&other),
        (StatusCode::CONFLICT, "node_certificate_changed")
    );
    assert_eq!(other.1["certificate_shown"], front.fingerprint());
    assert_eq!(
        said(&b.image(&good).await),
        (StatusCode::CONFLICT, "node_certificate_unconfirmed")
    );
    let (status, body) = confirm(&b, &front.fingerprint(), Some(BOSS_PASSWORD)).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["node"]["certificate_sha256"], front.fingerprint());
    let sha = b.checked().await;
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(b.installed(), Some(64 * 1024));
    // the question, the question again and the upload, all of them over TLS
    assert_eq!(front.requests(), 3);
    assert!(b.audit().contains("node_update_certificate_confirmed"));
}

#[tokio::test(flavor = "multi_thread")]
async fn another_certificate_is_told_and_nothing_is_sent() {
    let (b, front, _) = https_bench("nu-changed").await;
    let first = front.fingerprint();
    assert_eq!(
        confirm(&b, &first, Some(BOSS_PASSWORD)).await.0,
        StatusCode::OK
    );
    let sha = b.checked().await;
    let before = front.requests();
    front.change();
    assert_eq!(
        said(&b.send(&sha, true).await),
        (StatusCode::CONFLICT, "node_certificate_changed")
    );
    assert_eq!(front.requests(), before, "no request crossed the handshake");
    assert_eq!(b.installed(), None);
    let (_, list) = call(
        &b.s,
        Method::GET,
        "/api/v1/node-updates",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(list["nodes"][0]["certificate_changed"], front.fingerprint());
    assert_eq!(list["nodes"][0]["certificate_sha256"], first);
    assert!(b.audit().contains("node_update_certificate_changed"));
    let (_, read) = call(
        &b.s,
        Method::GET,
        "/api/v1/node-updates/bungard-1/certificate",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(read["matches"], false, "{read}");
    // the confirmed certificate is not replaced, not even with the password
    assert_eq!(
        said(&confirm(&b, &front.fingerprint(), Some(BOSS_PASSWORD)).await),
        (StatusCode::CONFLICT, "node_certificate_changed")
    );
    assert_eq!(front.requests(), before);

    // the change was seen three times and told once; another certificate is another change
    assert_eq!(certificate_notices(&b, &b.boss).await.len(), 1);
    let note = certificate_notices(&b, &b.boss).await[0].to_string();
    assert!(
        !note.contains(&first) && !note.contains(&front.fingerprint()),
        "{note}"
    );
    assert!(!note.contains(&front.address), "{note}");
    let operator = user(&b.s, &b.boss, "ana", "operator").await;
    assert!(certificate_notices(&b, &operator).await.is_empty());
    front.change();
    let (status, _) = call(
        &b.s,
        Method::GET,
        "/api/v1/node-updates/bungard-1/certificate",
        Some(&b.boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(certificate_notices(&b, &b.boss).await.len(), 2);
}

async fn certificate_notices(b: &Bench, token: &str) -> Vec<Value> {
    let (status, body) = call(
        &b.s,
        Method::GET,
        "/api/v1/notifications",
        Some(token),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    body["notifications"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|n| n["kind"] == "node.certificate_changed")
        .cloned()
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn registering_a_node_asks_for_the_password_of_the_login_again() {
    let s = server_with("nu-register", |c| c.node_update_enabled = true);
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
    let new = |password: Option<&str>| json!({"name": "Drill node", "kind": "bungard", "board": "s3-eth", "address": "127.0.0.1:9", "machine": "m1", "account_password": password});
    for (password, error) in [
        (None, "account_password_required"),
        (Some("not-the-password"), "wrong_password"),
    ] {
        let answer = call(
            &s,
            Method::POST,
            "/api/v1/node-updates",
            Some(&boss),
            Some(new(password)),
        )
        .await;
        assert_eq!(said(&answer), (StatusCode::FORBIDDEN, error));
    }
    let (_, list) = call(&s, Method::GET, "/api/v1/node-updates", Some(&boss), None).await;
    assert_eq!(list["nodes"], json!([]));
    let (status, body) = call(
        &s,
        Method::POST,
        "/api/v1/node-updates",
        Some(&boss),
        Some(new(Some(BOSS_PASSWORD))),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_asks_for_the_password_again_and_plain_http_has_no_certificate() {
    let b = bench("nu-proof").await;
    let sha = b.checked().await;
    let path = "/api/v1/node-updates/bungard-1/send";
    for (body, error) in [
        (
            json!({"sha256": sha, "confirm": true}),
            "account_password_required",
        ),
        (
            json!({"sha256": sha, "confirm": true, "account_password": "not-the-password"}),
            "wrong_password",
        ),
    ] {
        let answer = call(&b.s, Method::POST, path, Some(&b.boss), Some(body)).await;
        assert_eq!(said(&answer), (StatusCode::FORBIDDEN, error));
    }
    assert_eq!(b.node.lock().unwrap().uploads, 0);
    assert_eq!(
        said(&confirm(&b, &"0".repeat(64), Some(BOSS_PASSWORD)).await),
        (StatusCode::UNPROCESSABLE_ENTITY, "bad_update_node")
    );
    // the image still waits: with the password it goes
    let (status, body) = b.send(&sha, true).await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// Turns the second step on for the holder of `token`: the recovery codes.
async fn second_step(s: &Server, token: &str) -> Vec<String> {
    let (status, made) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/setup",
        Some(token),
        Some(json!({"password": BOSS_PASSWORD})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{made}");
    let alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let (mut held, mut bits, mut secret) = (0u32, 0u32, Vec::new());
    for c in made["secret"].as_str().unwrap().chars() {
        held = ((held << 5) | alphabet.find(c).unwrap() as u32) & 0xffff;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            secret.push((held >> bits) as u8);
        }
    }
    let code = code_at(&secret, eh3d_server::jobs::now() / STEP_SECS);
    let (status, on) = call(
        s,
        Method::POST,
        "/api/v1/auth/totp/enable",
        Some(token),
        Some(json!({"code": code})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{on}");
    on["recovery_codes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c.as_str().unwrap().to_string())
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_second_step_on_sending_asks_for_the_code_too() {
    let b = bench("nu-code").await;
    let codes = second_step(&b.s, &b.boss).await;
    let sha = b.checked().await;
    assert_eq!(
        said(&b.send(&sha, true).await),
        (StatusCode::FORBIDDEN, "account_code_required")
    );
    assert_eq!(b.node.lock().unwrap().uploads, 0);
    let (status, body) = call(
        &b.s,
        Method::POST,
        "/api/v1/node-updates/bungard-1/send",
        Some(&b.boss),
        Some(json!({"sha256": sha, "confirm": true, "account_password": BOSS_PASSWORD, "code": codes[0]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}
