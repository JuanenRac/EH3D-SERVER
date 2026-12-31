// =============================================================================
// EH3D-SERVER - src/node_update.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! Updating the firmware of a node from the server: the list of the nodes that may be updated, each with a key of its own that the server makes and that is pasted once at the
//! panel of the node; the check of the image (the signature of the releases, the project, the board and the version) and the talk with the node
//! (`docs/NODE_UPDATE.md`). The key never travels: every upload is proved with an HMAC of a number the node gives once. Off until `node_update_enabled` is on.
//! A node is reached over plain HTTP or over HTTPS. Its certificate is one it made for itself, so over HTTPS the server only talks to the certificate whose
//! fingerprint a person confirmed: with none confirmed, or with another one shown, nothing is sent.
//!
//! Nothing here has run against a real node: the tests run it against servers in memory that answer the words of the contract.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rand::RngCore;
use ring::{hmac, signature};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256, Sha512};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

use crate::bambu::TrustError;
use crate::store;
use crate::sync::Locked;
use crate::tls_pin::{self, Bounded, PinError};

/// The name and number of the protocol between the server and a node.
pub const PROTOCOL: &str = "eh3d-node-update/1";
/// The path of the node: `GET` gives its facts and a number that is used once, `POST <path>/image` takes the signed image.
pub const NODE_PATH: &str = "/api/v1/server-update";
/// The kinds of node that can be updated and the name of the firmware project of each.
pub const KINDS: &[(&str, &str)] = &[
    ("bungard", "eh3d_node_bungard"),
    ("aux", "eh3d-node-bungard-aux"),
];
/// The boards the images of those projects are built for.
pub const BOARDS: &[&str] = &["s3-eth", "s3-wifi", "p4-eth"];
/// The most nodes that may be registered.
pub const MAX_NODES: usize = 32;
/// The largest image (the slots of the nodes are smaller).
pub const MAX_IMAGE: usize = 8 * 1024 * 1024;
/// The largest `.sig` file.
pub const MAX_SIGNATURE: usize = 2048;
/// How long an image that was checked waits for the person to confirm it.
pub const STAGED_FOR: Duration = Duration::from_secs(600);
/// The namespace of the signatures of the releases.
const NAMESPACE: &str = "eh3d-release";
/// The public key (Ed25519) of the releases of the EH3D programs, the same one the nodes check their updates with.
const RELEASE_KEY: [u8; 32] = [
    0xb8, 0x9d, 0x4e, 0x9c, 0xa3, 0xd4, 0x8d, 0x04, 0x7a, 0x09, 0xff, 0x03, 0x6b, 0x6d, 0xf8, 0x04,
    0xc8, 0xf6, 0x46, 0xd8, 0xef, 0x83, 0xe1, 0xb4, 0xfc, 0x4a, 0x6d, 0x07, 0xec, 0xcd, 0x81, 0xe5,
];
const BOARD_PREFIX: &[u8] = b"EH3D-BOARD-MARK:";
const INFO_TIMEOUT: Duration = Duration::from_secs(5);
const SEND_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_ANSWER: usize = 4096;
/// The piece of a body written at a time over TLS.
const PIECE: usize = 16 * 1024;

/// What the server keeps of a node that may be updated. The key is never shown again after the node is registered (`Debug` hides it too).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub board: String,
    /// `host:port` of the panel of the node.
    pub address: String,
    /// `http` or `https`. A list written by an earlier version has none: those nodes are reached as before, over plain HTTP.
    #[serde(default = "plain")]
    pub scheme: String,
    /// The SHA-256 of the certificate of the node that a person confirmed (`https` only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate: Option<String>,
    /// The other certificate that was shown at the address of the node since the confirmation: the warning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub certificate_changed: Option<String>,
    /// The machine the node belongs to: it has to be still and with no job while the node is updated.
    pub machine: String,
    pub key: String,
    pub added_by: String,
    pub added_at: u64,
}

fn plain() -> String {
    "http".to_string()
}

impl std::fmt::Debug for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Target")
            .field("id", &self.id)
            .field("kind", &self.kind)
            .field("address", &self.address)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    Off,
    Unknown,
    Bad(String),
    Exists,
    BadImage(String),
    Unsigned,
    WrongNode(String),
    NotNewer,
    MachineBusy,
    NothingStaged,
    Unreachable,
    /// The node has no server updates or has them switched off.
    Disabled,
    /// Registered as `http`, the node answered with a redirect: it is in its HTTPS-only mode.
    HttpsOnly,
    /// The node is reached over HTTPS and no person has confirmed its certificate.
    CertificateUnconfirmed,
    /// The node shows another certificate than the confirmed one (its fingerprint): nothing was sent.
    CertificateChanged(String),
    /// The node refused, with its own word.
    Refused(String),
    Io,
}

impl UpdateError {
    pub fn code(&self) -> &'static str {
        match self {
            UpdateError::Off => "node_update_off",
            UpdateError::Unknown => "unknown_update_node",
            UpdateError::Bad(_) => "bad_update_node",
            UpdateError::Exists => "update_node_exists",
            UpdateError::BadImage(_) => "bad_firmware_image",
            UpdateError::Unsigned => "firmware_unsigned",
            UpdateError::WrongNode(_) => "firmware_wrong_node",
            UpdateError::NotNewer => "firmware_not_newer",
            UpdateError::MachineBusy => "machine_busy",
            UpdateError::NothingStaged => "nothing_staged",
            UpdateError::Unreachable => "node_unreachable",
            UpdateError::Disabled | UpdateError::HttpsOnly => "node_update_disabled",
            UpdateError::CertificateUnconfirmed => "node_certificate_unconfirmed",
            UpdateError::CertificateChanged(_) => "node_certificate_changed",
            UpdateError::Refused(_) => "node_update_refused",
            UpdateError::Io => "storage",
        }
    }

    pub fn status(&self) -> u16 {
        match self {
            UpdateError::Unknown => 404,
            UpdateError::Bad(_)
            | UpdateError::BadImage(_)
            | UpdateError::Unsigned
            | UpdateError::WrongNode(_) => 422,
            UpdateError::Unreachable | UpdateError::Refused(_) => 502,
            UpdateError::Io => 500,
            _ => 409,
        }
    }

    pub fn detail(&self) -> String {
        match self {
            UpdateError::Off => "updating the firmware of the nodes is off on this server (node_update_enabled)".into(),
            UpdateError::Unknown => "there is no such node".into(),
            UpdateError::Bad(why) | UpdateError::BadImage(why) | UpdateError::WrongNode(why) => why.clone(),
            UpdateError::Exists => "a node with this id or this address is already registered, or the list is full".into(),
            UpdateError::Unsigned => "the image has no good signature of the releases".into(),
            UpdateError::NotNewer => "the image is not newer than the firmware the node runs".into(),
            UpdateError::MachineBusy => "the machine of the node is working or already being updated: stop its job first".into(),
            UpdateError::NothingStaged => "there is no checked image waiting for this confirmation (send it again)".into(),
            UpdateError::Unreachable => "the node did not answer or the connection was cut: it keeps the firmware it runs".into(),
            UpdateError::Disabled => "the node does not take updates from the server: switch it on at its panel and paste its key".into(),
            UpdateError::Refused(why) => format!("the node refused the update ({why}): it keeps the firmware it runs"),
            UpdateError::HttpsOnly => "the node answers only over HTTPS and it is registered as http: revoke it and register it again with the scheme https".into(),
            UpdateError::CertificateUnconfirmed => "the certificate of this node has not been confirmed: compare its fingerprint with the one of the panel of the node and confirm it".into(),
            UpdateError::CertificateChanged(shown) => format!("the node shows another certificate ({shown}) than the confirmed one: nothing was sent"),
            UpdateError::Io => "the list of nodes could not be written".into(),
        }
    }
}

/// What an image says of itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageFacts {
    pub project: String,
    pub version: String,
    pub board: String,
}

fn text_field(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    let text = std::str::from_utf8(&bytes[..end]).ok()?;
    (!text.is_empty() && text.bytes().all(|b| (0x21..=0x7e).contains(&b))).then(|| text.to_string())
}

/// The one board the marks of an image name; `None` when there is no mark or two of them disagree.
fn board_mark(image: &[u8]) -> Option<String> {
    let mut found: Option<&[u8]> = None;
    let mut at = 0;
    while let Some(i) = image[at..]
        .windows(BOARD_PREFIX.len())
        .position(|w| w == BOARD_PREFIX)
    {
        let start = at + i + BOARD_PREFIX.len();
        let length = image[start..]
            .iter()
            .take_while(|b| (0x21..=0x7e).contains(*b))
            .count();
        if (1..=24).contains(&length) {
            let name = &image[start..start + length];
            if found.is_some_and(|f| f != name) {
                return None;
            }
            found = Some(name);
        }
        at = start;
    }
    found.and_then(|f| String::from_utf8(f.to_vec()).ok())
}

/// Reads the description of the application (project and version) and the board mark of an ESP32 image.
pub fn inspect_image(image: &[u8]) -> Result<ImageFacts, UpdateError> {
    let bad = |why: &str| UpdateError::BadImage(why.to_string());
    if image.len() > MAX_IMAGE {
        return Err(bad("the image is too big"));
    }
    if image.len() < 0x100 || image[0] != 0xe9 || image[0x20..0x24] != 0xabcd_5432u32.to_le_bytes()
    {
        return Err(bad("this is not the application image of a node"));
    }
    let version = text_field(&image[0x30..0x50]).ok_or_else(|| bad("the image says no version"))?;
    let project = text_field(&image[0x50..0x70]).ok_or_else(|| bad("the image says no project"))?;
    let board =
        board_mark(image).ok_or_else(|| bad("the image does not say one board it is for"))?;
    Ok(ImageFacts {
        project,
        version,
        board,
    })
}

fn ssh_string<'a>(blob: &'a [u8], at: &mut usize) -> Option<&'a [u8]> {
    let n = u32::from_be_bytes(blob.get(*at..*at + 4)?.try_into().ok()?) as usize;
    let out = blob.get(*at + 4..(*at + 4).checked_add(n)?)?;
    *at += 4 + n;
    Some(out)
}

fn put_ssh(out: &mut Vec<u8>, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
}

fn ed25519_blob(blob: &[u8], size: usize) -> Option<&[u8]> {
    let mut at = 0;
    let kind = ssh_string(blob, &mut at)?;
    let value = ssh_string(blob, &mut at)?;
    (kind == b"ssh-ed25519" && value.len() == size && at == blob.len()).then_some(value)
}

/// Whether `text` (a `.sig` file of OpenSSH) is a signature of `key` over `image`, in the namespace of the releases.
pub fn signed_by(text: &str, image: &[u8], key: &[u8; 32]) -> bool {
    use base64::Engine;
    let check = || -> Option<bool> {
        if text.len() > MAX_SIGNATURE {
            return None;
        }
        let begin = "-----BEGIN SSH SIGNATURE-----";
        let start = text.find(begin)? + begin.len();
        let end = start + text[start..].find("-----END SSH SIGNATURE-----")?;
        let body: String = text[start..end]
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let blob = base64::engine::general_purpose::STANDARD
            .decode(body)
            .ok()?;
        if !blob.starts_with(b"SSHSIG\0\0\0\x01") {
            return None;
        }
        let mut at = 10;
        let public = ed25519_blob(ssh_string(&blob, &mut at)?, 32)?;
        let namespace = ssh_string(&blob, &mut at)?;
        let reserved = ssh_string(&blob, &mut at)?;
        let algorithm = ssh_string(&blob, &mut at)?;
        let signed = ed25519_blob(ssh_string(&blob, &mut at)?, 64)?;
        if at != blob.len() || public != key || namespace != NAMESPACE.as_bytes() {
            return None;
        }
        let digest = match algorithm {
            b"sha512" => Sha512::digest(image).to_vec(),
            b"sha256" => Sha256::digest(image).to_vec(),
            _ => return None,
        };
        let mut message = b"SSHSIG".to_vec();
        for part in [namespace, reserved, algorithm, &digest] {
            put_ssh(&mut message, part);
        }
        Some(
            signature::UnparsedPublicKey::new(&signature::ED25519, key)
                .verify(&message, signed)
                .is_ok(),
        )
    };
    check() == Some(true)
}

/// The proof of an upload: HMAC-SHA256 with the key of the node over the number of the node and everything that describes the body.
#[allow(clippy::too_many_arguments)]
pub fn proof(
    key: &str,
    nonce: &str,
    product: &str,
    board: &str,
    version: &str,
    signature_len: usize,
    image_len: usize,
    body_sha256: &str,
) -> String {
    let message = format!(
        "{PROTOCOL}\n{nonce}\n{product}\n{board}\n{version}\n{signature_len}\n{image_len}\n{body_sha256}\n"
    );
    let key = hmac::Key::new(hmac::HMAC_SHA256, key.as_bytes());
    hex::encode(hmac::sign(&key, message.as_bytes()).as_ref())
}

/// What a node says before an update.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Info {
    pub product: String,
    pub board: String,
    pub version: String,
    pub enabled: bool,
    pub nonce: String,
}

/// Reads the answer of a node; only the words of the contract, bounded.
pub fn parse_info(body: &[u8]) -> Result<Info, UpdateError> {
    let v: Value = serde_json::from_slice(body).map_err(|_| UpdateError::Disabled)?;
    let text = |key: &str| {
        v[key]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic()))
            .map(str::to_string)
            .ok_or(UpdateError::Disabled)
    };
    if v["protocol"].as_str() != Some(PROTOCOL) {
        return Err(UpdateError::Disabled);
    }
    Ok(Info {
        product: text("product")?,
        board: text("board")?,
        version: text("version")?,
        enabled: v["enabled"].as_bool() == Some(true),
        nonce: text("nonce")?,
    })
}

/// What has arrived of the first answer of a connection: `None` while more is needed, `Some(None)` when it is not an answer to take, else the status and the body
/// (by `Content-Length`, or until the end), both bounded.
#[allow(clippy::type_complexity)]
fn parse_answer(data: &[u8], ended: bool) -> Option<Option<(u16, Vec<u8>)>> {
    let waiting = if ended || data.len() > MAX_ANSWER {
        Some(None)
    } else {
        None
    };
    let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") else {
        return waiting;
    };
    let head = String::from_utf8_lossy(&data[..end]).to_ascii_lowercase();
    let Some(status) = head
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
    else {
        return Some(None);
    };
    let length = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length:"))
        .and_then(|n| n.trim().parse::<usize>().ok());
    let body = &data[end + 4..];
    match length {
        Some(n) if body.len() >= n => Some(Some((status, body[..n].to_vec()))),
        None if ended => Some(Some((status, body.to_vec()))),
        _ => waiting,
    }
}

async fn read_answer(stream: &mut TcpStream) -> Option<(u16, Vec<u8>)> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        let n = stream.read(&mut chunk).await.ok()?;
        data.extend_from_slice(&chunk[..n]);
        if let Some(answer) = parse_answer(&data, n == 0) {
            return answer;
        }
    }
}

/// `host:port` of a node; with no port, the one of its scheme.
fn endpoint(scheme: &str, address: &str) -> Result<String, UpdateError> {
    let host = crate::head::host_port(address).map_err(|_| UpdateError::Unreachable)?;
    Ok(if scheme == "https" && !address.trim().contains(':') {
        format!("{}:443", address.trim())
    } else {
        host
    })
}

/// The host and the port of `host:port`, as the TLS connection takes them.
fn split(host: &str) -> Result<(String, u16), UpdateError> {
    let (name, port) = host.rsplit_once(':').ok_or(UpdateError::Unreachable)?;
    let port = port.parse().map_err(|_| UpdateError::Unreachable)?;
    Ok((
        name.trim_matches(|c| c == '[' || c == ']').to_string(),
        port,
    ))
}

fn pin_refusal(e: PinError) -> UpdateError {
    match e {
        PinError::Untrusted(TrustError::Mismatch { seen, .. }) => {
            UpdateError::CertificateChanged(seen)
        }
        PinError::Untrusted(_) => UpdateError::CertificateUnconfirmed,
        PinError::Down(_) => UpdateError::Unreachable,
    }
}

/// The fingerprint of the certificate a node shows now, for a person to confirm. Nothing but the handshake is exchanged.
pub async fn shown_certificate(t: &Target) -> Result<String, UpdateError> {
    let (host, port) = split(&endpoint(&t.scheme, &t.address)?)?;
    tokio::task::spawn_blocking(move || {
        tls_pin::connect_unchecked(&host, port, INFO_TIMEOUT)
            .map(|c| c.fingerprint)
            .map_err(pin_refusal)
    })
    .await
    .map_err(|_| UpdateError::Unreachable)?
}

/// One request over TLS with the pinned certificate. The request is written only after the handshake showed that certificate.
fn https_exchange(
    host: &str,
    pin: &str,
    head: &[u8],
    body: &[u8],
    limit: Duration,
) -> Result<(u16, Vec<u8>), UpdateError> {
    let until = Instant::now() + limit;
    let (name, port) = split(host)?;
    let mut tls = tls_pin::connect(&name, port, Some(pin), INFO_TIMEOUT)
        .map_err(pin_refusal)?
        .stream;
    // a node that refuses may answer and close before it has read everything: the answer is read all the same
    for piece in std::iter::once(head).chain(body.chunks(PIECE)) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || tls.sock.set_write_timeout(Some(left)).is_err() {
            break;
        }
        if tls.write_all(piece).and_then(|()| tls.flush()).is_err() {
            break;
        }
    }
    let mut data = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        // read without writing: after a cut write the answer that already arrived is still taken
        let n = match tls.conn.reader().read(&mut chunk) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                let mut bounded = Bounded {
                    sock: &mut tls.sock,
                    until,
                };
                let got = tls
                    .conn
                    .read_tls(&mut bounded)
                    .map_err(|_| UpdateError::Unreachable)?;
                tls.conn
                    .process_new_packets()
                    .map_err(|_| UpdateError::Unreachable)?;
                if got > 0 {
                    continue;
                }
                0
            }
            // closed with no notice: what arrived is judged by its length
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => 0,
            Err(_) => return Err(UpdateError::Unreachable),
        };
        data.extend_from_slice(&chunk[..n]);
        if let Some(answer) = parse_answer(&data, n == 0) {
            return answer.ok_or(UpdateError::Unreachable);
        }
    }
}

/// Sends one request to a node, over the scheme it was registered with, and reads its answer within `limit`.
async fn exchange(
    t: &Target,
    method_path: &str,
    headers: &str,
    body: Vec<u8>,
    limit: Duration,
) -> Result<(u16, Vec<u8>), UpdateError> {
    let host = endpoint(&t.scheme, &t.address)?;
    let head =
        format!("{method_path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n{headers}\r\n");
    match t.scheme.as_str() {
        "http" => {
            let mut stream = tokio::time::timeout(INFO_TIMEOUT, TcpStream::connect(host.as_str()))
                .await
                .map_err(|_| UpdateError::Unreachable)?
                .map_err(|_| UpdateError::Unreachable)?;
            tokio::time::timeout(limit, async {
                // a node that refuses may answer and close before it has read everything: the answer is read all the same
                if stream.write_all(head.as_bytes()).await.is_ok() {
                    let _ = stream.write_all(&body).await;
                }
                read_answer(&mut stream).await
            })
            .await
            .ok()
            .flatten()
            .ok_or(UpdateError::Unreachable)
        }
        "https" => {
            let pin = t
                .certificate
                .clone()
                .ok_or(UpdateError::CertificateUnconfirmed)?;
            tokio::task::spawn_blocking(move || {
                https_exchange(&host, &pin, head.as_bytes(), &body, limit)
            })
            .await
            .map_err(|_| UpdateError::Unreachable)?
        }
        // a list edited by hand: never taken as plain HTTP
        _ => Err(UpdateError::Unreachable),
    }
}

/// Asks a node what it is and for a number to prove the next upload with.
pub async fn ask(t: &Target) -> Result<Info, UpdateError> {
    let get = format!("GET {NODE_PATH}");
    match exchange(t, &get, "", Vec::new(), INFO_TIMEOUT).await? {
        (200, body) => parse_info(&body),
        (301 | 302 | 307 | 308, _) if t.scheme == "http" => Err(UpdateError::HttpsOnly),
        _ => Err(UpdateError::Disabled),
    }
}

/// The word of a refusal of a node, when it is one that can be shown.
fn refusal(status: u16, body: &[u8]) -> String {
    serde_json::from_slice::<Value>(body)
        .ok()
        .and_then(|v| v["error"].as_str().map(str::to_string))
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 48
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        })
        .unwrap_or_else(|| format!("http_{status}"))
}

/// Sends the signature and the image to a node with the proof of its key. Only a `200` with `"ok": true` is a success.
pub async fn upload(target: &Target, info: &Info, staged: &Staged) -> Result<(), UpdateError> {
    let mut body = Vec::with_capacity(staged.signature.len() + staged.image.len());
    body.extend_from_slice(staged.signature.as_bytes());
    body.extend_from_slice(&staged.image);
    let digest = hex::encode(Sha256::digest(&body));
    let mac = proof(
        &target.key,
        &info.nonce,
        &info.product,
        &info.board,
        &staged.facts.version,
        staged.signature.len(),
        staged.image.len(),
        &digest,
    );
    let headers = format!(
        "Content-Type: application/octet-stream\r\nContent-Length: {}\r\n\
         X-EH3D-Nonce: {}\r\nX-EH3D-Version: {}\r\nX-EH3D-Signature-Bytes: {}\r\nX-EH3D-Sha256: {digest}\r\nX-EH3D-Mac: {mac}\r\n",
        body.len(),
        info.nonce,
        staged.facts.version,
        staged.signature.len(),
    );
    let post = format!("POST {NODE_PATH}/image");
    match exchange(target, &post, &headers, body, SEND_TIMEOUT).await? {
        (200, body)
            if serde_json::from_slice::<Value>(&body)
                .is_ok_and(|v| v["ok"] == Value::Bool(true)) =>
        {
            Ok(())
        }
        (status, body) => Err(UpdateError::Refused(refusal(status, &body))),
    }
}

/// An image that passed the checks and waits for the confirmation of the person who sent it.
#[derive(Clone)]
pub struct Staged {
    pub node: String,
    pub by: String,
    pub sha256: String,
    pub facts: ImageFacts,
    pub image: Arc<Vec<u8>>,
    pub signature: String,
    pub at: Instant,
}

/// The machines an update has, and those a job of the queue is starting on right now: one lock for both, so that neither slips in between the look and the act of the other.
#[derive(Default)]
struct Holds {
    updating: HashSet<String>,
    starting: HashMap<String, usize>,
}

/// Holds the machine of a node while its firmware is being sent: no job starts on it until this is dropped.
pub struct Updating<'a> {
    holds: &'a Mutex<Holds>,
    machine: String,
}

/// Held while a job of the queue starts on a machine: no update takes the machine until this is dropped.
pub struct Starting<'a> {
    holds: &'a Mutex<Holds>,
    machine: String,
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        let mut holds = self.holds.locked();
        if let Some(n) = holds.starting.get_mut(&self.machine) {
            *n -= 1;
            if *n == 0 {
                holds.starting.remove(&self.machine);
            }
        }
    }
}

impl Drop for Updating<'_> {
    fn drop(&mut self) {
        self.holds.locked().updating.remove(&self.machine);
    }
}

/// The nodes that may be updated, the image that waits and the machines that are being updated.
pub struct NodeUpdates {
    path: PathBuf,
    targets: Mutex<BTreeMap<String, Target>>,
    staged: Mutex<Option<Staged>>,
    holds: Mutex<Holds>,
    release_key: Mutex<[u8; 32]>,
}

fn check_target(t: &Target) -> Result<(), UpdateError> {
    let bad = |why: &str| Err(UpdateError::Bad(why.to_string()));
    if t.id.is_empty()
        || t.id.len() > 32
        || !t
            .id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return bad("the id of a node is made of lowercase letters, digits and hyphens (up to 32)");
    }
    if t.name.trim().is_empty()
        || t.name.chars().count() > 64
        || t.name.chars().any(char::is_control)
    {
        return bad("the name of a node is 1 to 64 characters with no control characters");
    }
    if !KINDS.iter().any(|(k, _)| *k == t.kind) {
        return bad("the kind of a node is bungard or aux");
    }
    if !BOARDS.contains(&t.board.as_str()) {
        return bad("the board of a node is s3-eth, s3-wifi or p4-eth");
    }
    if !["http", "https"].contains(&t.scheme.as_str()) {
        return bad("the scheme of a node is http or https");
    }
    if endpoint(&t.scheme, &t.address).is_err()
        || t.address.chars().any(|c| c.is_control() || c == '@')
    {
        return bad("the address of a node is host:port");
    }
    Ok(())
}

impl NodeUpdates {
    pub fn open(data_dir: &Path) -> io::Result<NodeUpdates> {
        let path = data_dir.join("node-update.json");
        let list: Vec<Target> = store::read_json(&path)?.unwrap_or_default();
        Ok(NodeUpdates {
            path,
            targets: Mutex::new(list.into_iter().map(|t| (t.id.clone(), t)).collect()),
            staged: Mutex::new(None),
            holds: Mutex::new(Holds::default()),
            release_key: Mutex::new(RELEASE_KEY),
        })
    }

    /// Whether the file of the nodes in a data folder reads (for `--check`).
    pub fn file_reads(dir: &Path) -> io::Result<usize> {
        let list: Option<Vec<Target>> = store::read_json(&dir.join("node-update.json"))?;
        Ok(list.map_or(0, |l| l.len()))
    }

    /// Changes the key the images are checked with. Only the code of the program can call it (the tests sign with a key of their own); no setting does.
    pub fn set_release_key(&self, key: [u8; 32]) {
        *self.release_key.locked() = key;
    }

    pub fn release_key(&self) -> [u8; 32] {
        *self.release_key.locked()
    }

    // without the copy of the previous file: a revoked key does not stay on the disk
    fn save(&self, targets: &BTreeMap<String, Target>) -> Result<(), UpdateError> {
        let list: Vec<&Target> = targets.values().collect();
        let bytes = serde_json::to_vec_pretty(&list).map_err(|_| UpdateError::Io)?;
        store::write_durable(&self.path, &bytes, false).map_err(|_| UpdateError::Io)
    }

    pub fn list(&self) -> Vec<Target> {
        self.targets.locked().values().cloned().collect()
    }

    pub fn get(&self, id: &str) -> Option<Target> {
        self.targets.locked().get(id).cloned()
    }

    /// Registers a node with a new key of its own (32 random bytes as 64 hex digits). An empty id gets the first free `<kind>-<n>`.
    pub fn add(&self, mut t: Target) -> Result<Target, UpdateError> {
        let mut targets = self.targets.locked();
        if t.id.is_empty() {
            t.id = (1..)
                .map(|n| format!("{}-{n}", t.kind))
                .find(|id| !targets.contains_key(id))
                .unwrap_or_default();
        }
        check_target(&t)?;
        let host = endpoint(&t.scheme, &t.address).ok();
        if targets.len() >= MAX_NODES
            || targets.contains_key(&t.id)
            || targets
                .values()
                .any(|o| endpoint(&o.scheme, &o.address).ok() == host)
        {
            return Err(UpdateError::Exists);
        }
        let mut key = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut key);
        t.key = hex::encode(key);
        targets.insert(t.id.clone(), t.clone());
        if let Err(e) = self.save(&targets) {
            targets.remove(&t.id);
            return Err(e);
        }
        Ok(t)
    }

    /// Revokes the key of a node: it is forgotten, with the image that waited for it.
    pub fn remove(&self, id: &str) -> Result<(), UpdateError> {
        let mut targets = self.targets.locked();
        let before = targets.remove(id).ok_or(UpdateError::Unknown)?;
        if let Err(e) = self.save(&targets) {
            targets.insert(id.to_string(), before);
            return Err(e);
        }
        let mut staged = self.staged.locked();
        if staged.as_ref().is_some_and(|s| s.node == id) {
            *staged = None;
        }
        Ok(())
    }

    /// Keeps the certificate a person confirmed. One that was confirmed is never replaced by another: the node is revoked and registered again.
    pub fn confirm_certificate(&self, id: &str, sha256: &str) -> Result<(), UpdateError> {
        let mut targets = self.targets.locked();
        let t = targets.get_mut(id).ok_or(UpdateError::Unknown)?;
        if t.certificate.as_deref().is_some_and(|c| c != sha256) {
            return Err(UpdateError::CertificateChanged(sha256.to_string()));
        }
        let before = t.clone();
        t.certificate = Some(sha256.to_string());
        t.certificate_changed = None;
        if let Err(e) = self.save(&targets) {
            targets.insert(id.to_string(), before);
            return Err(e);
        }
        Ok(())
    }

    /// Keeps, or forgets, the warning that another certificate was shown. Whether something changed. A list that cannot be written keeps the warning in memory.
    pub fn certificate_shown(&self, id: &str, other: Option<&str>) -> bool {
        let mut targets = self.targets.locked();
        let Some(t) = targets.get_mut(id) else {
            return false;
        };
        if t.certificate_changed.as_deref() == other {
            return false;
        }
        t.certificate_changed = other.map(str::to_string);
        let _ = self.save(&targets);
        true
    }

    /// Keeps one checked image (the one before is dropped).
    pub fn stage(&self, staged: Staged) {
        *self.staged.locked() = Some(staged);
    }

    /// The image that waits for this node, of this person and with this hash; it is not taken away.
    pub fn staged(&self, node: &str, by: &str, sha256: &str) -> Result<Staged, UpdateError> {
        self.staged
            .locked()
            .as_ref()
            .filter(|s| {
                s.node == node && s.by == by && s.sha256 == sha256 && s.at.elapsed() < STAGED_FOR
            })
            .cloned()
            .ok_or(UpdateError::NothingStaged)
    }

    /// Uses up the confirmation: the image is sent once.
    pub fn unstage(&self) {
        *self.staged.locked() = None;
    }

    /// Takes the machine of a node for an update; refused while another update has it or a job is starting on it.
    pub fn hold(&self, machine: &str) -> Result<Updating<'_>, UpdateError> {
        let mut holds = self.holds.locked();
        if holds.starting.contains_key(machine) || !holds.updating.insert(machine.to_string()) {
            return Err(UpdateError::MachineBusy);
        }
        Ok(Updating {
            holds: &self.holds,
            machine: machine.to_string(),
        })
    }

    /// Marks a machine while a job starts on it; refused while an update has it. Keep the guard until the job counts as running.
    pub fn starting(&self, machine: &str) -> Result<Starting<'_>, UpdateError> {
        let mut holds = self.holds.locked();
        if holds.updating.contains(machine) {
            return Err(UpdateError::MachineBusy);
        }
        *holds.starting.entry(machine.to_string()).or_insert(0) += 1;
        Ok(Starting {
            holds: &self.holds,
            machine: machine.to_string(),
        })
    }

    /// Whether a node of this machine is being updated (no job starts on it).
    pub fn updating(&self, machine: &str) -> bool {
        self.holds.locked().updating.contains(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(project: &str, version: &str, marks: &[&str]) -> Vec<u8> {
        let mut out = vec![0u8; 0x200];
        out[0] = 0xe9;
        out[0x20..0x24].copy_from_slice(&0xabcd_5432u32.to_le_bytes());
        out[0x30..0x30 + version.len()].copy_from_slice(version.as_bytes());
        out[0x50..0x50 + project.len()].copy_from_slice(project.as_bytes());
        for m in marks {
            out.extend_from_slice(b"EH3D-BOARD-MARK:");
            out.extend_from_slice(m.as_bytes());
            out.push(0);
        }
        out
    }

    #[test]
    fn an_update_and_a_starting_job_never_have_the_same_machine() {
        let nodes = NodeUpdates::open(&std::env::temp_dir().join("eh3d-no-such-folder")).unwrap();
        let first = nodes.starting("m1").unwrap();
        let second = nodes.starting("m1").unwrap();
        assert!(nodes.hold("m1").is_err());
        drop(first);
        assert!(nodes.hold("m1").is_err(), "one job is still starting");
        drop(second);
        let held = nodes.hold("m1").unwrap();
        assert!(nodes.starting("m1").is_err());
        assert!(nodes.starting("m2").is_ok());
        drop(held);
        assert!(nodes.starting("m1").is_ok());
    }

    #[test]
    fn an_image_says_its_project_version_and_one_board() {
        let facts = inspect_image(&image(
            "eh3d_node_bungard",
            "0.2.0",
            &["", "s3-eth", "s3-eth"],
        ));
        assert_eq!(
            facts,
            Ok(ImageFacts {
                project: "eh3d_node_bungard".into(),
                version: "0.2.0".into(),
                board: "s3-eth".into(),
            })
        );
        for bad in [
            image("p", "1.0", &[]),
            image("p", "1.0", &["s3-eth", "s3-wifi"]),
            image("", "1.0", &["s3-eth"]),
            image("p", "", &["s3-eth"]),
            vec![0xe9; 0x200],
            vec![0; 10],
        ] {
            assert!(matches!(inspect_image(&bad), Err(UpdateError::BadImage(_))));
        }
    }

    #[test]
    fn the_proof_changes_with_every_part_of_the_upload() {
        let base = proof("k", "n", "p", "b", "v", 1, 2, "d");
        assert_eq!(base.len(), 64);
        for other in [
            proof("K", "n", "p", "b", "v", 1, 2, "d"),
            proof("k", "N", "p", "b", "v", 1, 2, "d"),
            proof("k", "n", "P", "b", "v", 1, 2, "d"),
            proof("k", "n", "p", "B", "v", 1, 2, "d"),
            proof("k", "n", "p", "b", "V", 1, 2, "d"),
            proof("k", "n", "p", "b", "v", 3, 2, "d"),
            proof("k", "n", "p", "b", "v", 1, 3, "d"),
            proof("k", "n", "p", "b", "v", 1, 2, "D"),
        ] {
            assert_ne!(base, other);
        }
    }

    #[tokio::test]
    async fn a_node_registered_as_http_that_redirects_is_said_to_be_https_only() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            use std::io::{Read as _, Write as _};
            if let Ok((mut c, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ =
                    c.write_all(b"HTTP/1.1 308 Permanent Redirect\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let target: Target = serde_json::from_value(serde_json::json!({
            "id": "n1", "name": "Drill node", "kind": "aux", "board": "s3-eth", "address": address,
            "machine": "m1", "key": "k", "added_by": "a", "added_at": 0
        }))
        .unwrap();
        let got = ask(&target).await;
        assert_eq!(got, Err(UpdateError::HttpsOnly));
        assert!(UpdateError::HttpsOnly.detail().contains("only over HTTPS"));
    }

    #[test]
    fn a_text_that_is_not_a_signature_is_not_one() {
        for text in [
            "",
            "-----BEGIN SSH SIGNATURE-----\n!!\n-----END SSH SIGNATURE-----",
            "-----BEGIN SSH SIGNATURE-----\nU1NIU0lH\n-----END SSH SIGNATURE-----",
        ] {
            assert!(!signed_by(text, b"x", &RELEASE_KEY), "{text}");
        }
    }

    #[test]
    fn only_the_words_of_the_contract_are_taken_from_a_node() {
        let good = br#"{"protocol":"eh3d-node-update/1","product":"p","board":"b","version":"1","enabled":true,"nonce":"abc"}"#;
        assert!(parse_info(good).is_ok_and(|i| i.enabled));
        for bad in [
            &b""[..],
            b"{}",
            br#"{"protocol":"other","product":"p","board":"b","version":"1","nonce":"a"}"#,
            br#"{"protocol":"eh3d-node-update/1","product":"p","board":"b","version":"1","nonce":"a\r\nX: y"}"#,
        ] {
            assert_eq!(parse_info(bad), Err(UpdateError::Disabled));
        }
        assert_eq!(
            refusal(422, br#"{"error":"wrong_firmware"}"#),
            "wrong_firmware"
        );
        assert_eq!(refusal(500, br#"{"error":"<b>"}"#), "http_500");
    }
}
