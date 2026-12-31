// =============================================================================
// EH3D-SERVER - src/head.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The node of the drill head (EH3D-NODE-BUNGARD-AUX) seen through the server: the server asks the node for its status, its camera and its measure of the table with
//! the address and the token that are in the machine's configuration (`head_address`, `head_token`), so a program or a browser that cannot reach the node (another
//! network) reaches it through the server, with the same login as everything else.
//!
//! The node answers on plain HTTP/1.0 or, in its HTTPS mode, over TLS, so this is a small client over a stream, not a library: a request, a header read until the empty
//! line, and the body either read whole (the status, the measure) or handed on as it comes (the camera, which never ends).
//!
//! A node whose address is written `https://host[:port]` is only spoken to over TLS with the certificate pinned by its fingerprint (`src/tls_pin.rs`): the request, and
//! with it the token, is written after the handshake showed that certificate. With no fingerprint, or another certificate, nothing is sent; there is no fall back to
//! plain HTTP.

use std::io::{Read, Write};
use std::net::Shutdown;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt, DuplexStream, ReadBuf};
use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::bambu::TrustError;
use crate::tls_pin::{self, PinError};

/// How long the node has to answer: it is on the same bench or in the same room.
const CONNECT_AND_HEADER: Duration = Duration::from_secs(4);
/// The longest silence of a TLS connection before it is given up.
const TLS_IDLE: Duration = Duration::from_secs(30);
/// A status or a measure is a line of JSON; more than this is not the node.
const MAX_BODY: usize = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum HeadError {
    /// The address has no `host:port` (a port 80 is assumed when it has none) or is empty.
    NoAddress,
    /// The node did not answer in time, refused the connection or said something that is not HTTP.
    Unreachable,
    /// The address is `https://` and no fingerprint is saved for it; the one the node shows. Nothing was sent.
    Unconfirmed(String),
    /// The node shows another certificate (its fingerprint) than the saved one. Nothing was sent.
    CertificateChanged(String),
    /// Asked over plain HTTP, the node answered with a redirect: it is in its HTTPS-only mode.
    HttpsOnly,
}

/// Where a node is and how it is trusted: `host[:port]` for plain HTTP, `https://host[:port]` with the fingerprint of its certificate for TLS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub address: String,
    pub certificate: Option<String>,
}

impl From<&str> for Place {
    /// With no fingerprint: an `https://` address given like this is refused when it is opened.
    fn from(address: &str) -> Place {
        Place {
            address: address.to_string(),
            certificate: None,
        }
    }
}

impl From<&String> for Place {
    fn from(address: &String) -> Place {
        Place::from(address.as_str())
    }
}

impl From<&Place> for Place {
    fn from(place: &Place) -> Place {
        place.clone()
    }
}

impl Place {
    /// The part after `https://` of an address that asks for TLS.
    pub fn https_host(address: &str) -> Option<&str> {
        let a = address.trim();
        let scheme = a.get(..8)?;
        scheme
            .eq_ignore_ascii_case("https://")
            .then(|| a[8..].trim_end_matches('/'))
    }

    /// Whether the connection is over TLS, and its `host:port` (443 over TLS and 80 over plain HTTP when none is written).
    pub fn resolve(&self) -> Result<(bool, String), HeadError> {
        match Place::https_host(&self.address) {
            None => Ok((false, host_port(&self.address)?)),
            Some(rest) => {
                let checked = host_port(rest)?;
                Ok((
                    true,
                    if rest.trim().contains(':') {
                        checked
                    } else {
                        format!("{}:443", rest.trim())
                    },
                ))
            }
        }
    }
}

/// The first part of an answer: its status, its content type and the bytes already read after the header.
pub struct Answer {
    pub status: u16,
    pub content_type: String,
    pub rest: Vec<u8>,
    /// The length of the body when the node says it.
    pub length: Option<usize>,
    pub stream: Box<dyn AsyncRead + Send + Unpin>,
}

/// The address as `host:port`: a node on port 80 may be written without it.
pub fn host_port(address: &str) -> Result<String, HeadError> {
    let a = address.trim();
    if a.is_empty() || a.contains(' ') || a.contains('/') || a.chars().any(char::is_control) {
        return Err(HeadError::NoAddress);
    }
    Ok(if a.contains(':') {
        a.to_string()
    } else {
        format!("{a}:80")
    })
}

/// The bytes of a request: HTTP/1.0 so that the node closes the connection when it has said everything.
pub fn request_bytes(method: &str, path: &str, host: &str, token: &str) -> Vec<u8> {
    // a line break (or any control character) in a part of the request would end its line and begin another header
    let plain = |text: &str| text.chars().filter(|c| !c.is_control()).collect::<String>();
    let (method, path, host, token) = (plain(method), plain(path), plain(host), plain(token));
    let mut r = format!("{method} {path} HTTP/1.0\r\nHost: {host}\r\nAccept: */*\r\n");
    if !token.is_empty() {
        r.push_str(&format!("Authorization: Bearer {token}\r\n"));
    }
    if method == "POST" {
        r.push_str("Content-Length: 0\r\n");
    }
    r.push_str("\r\n");
    r.into_bytes()
}

/// The status, the content type and where the body starts, from the bytes of an answer read so far. `None` while the header is not complete yet.
pub fn parse_head(buf: &[u8]) -> Option<(u16, String, usize)> {
    let end = buf.windows(4).position(|w| w == b"\r\n\r\n")? + 4;
    let head = String::from_utf8_lossy(&buf[..end]);
    let mut lines = head.split("\r\n");
    let first = lines.next()?;
    let status = first.split_whitespace().nth(1)?.parse::<u16>().ok()?;
    let content_type = lines
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-type"))
        .map(|(_, v)| v.trim().to_string())
        .unwrap_or_default();
    Some((status, content_type, end))
}

/// The length of the body as the header of an answer says it.
fn content_length(header: &[u8]) -> Option<usize> {
    String::from_utf8_lossy(header)
        .split("\r\n")
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.trim().parse().ok())
}

/// What arrives over a TLS connection, and the socket to close when it is no longer read.
struct Secured {
    pipe: DuplexStream,
    socket: std::net::TcpStream,
}

impl AsyncRead for Secured {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.pipe).poll_read(cx, buf)
    }
}

impl Drop for Secured {
    fn drop(&mut self) {
        // the thread that reads the socket ends with it: the node has few connections
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

fn refusal(e: PinError) -> HeadError {
    match e {
        PinError::Untrusted(TrustError::NotPinned { seen }) => HeadError::Unconfirmed(seen),
        PinError::Untrusted(TrustError::Mismatch { seen, .. }) => {
            HeadError::CertificateChanged(seen)
        }
        _ => HeadError::Unreachable,
    }
}

/// The request over TLS with the pinned certificate. The TLS client is the blocking one of `tls_pin`: a thread hands what arrives to the async side.
async fn secured(
    host_port: &str,
    pin: Option<String>,
    request: Vec<u8>,
    wait: Duration,
) -> Result<Secured, HeadError> {
    let (name, port) = host_port.rsplit_once(':').ok_or(HeadError::NoAddress)?;
    let port: u16 = port.parse().map_err(|_| HeadError::NoAddress)?;
    let name = name.trim_matches(|c| c == '[' || c == ']').to_string();
    let (mut tls, socket) = tokio::task::spawn_blocking(move || {
        let mut tls = tls_pin::connect(&name, port, pin.as_deref(), CONNECT_AND_HEADER)
            .map_err(refusal)?
            .stream;
        let socket = tls.sock.try_clone().map_err(|_| HeadError::Unreachable)?;
        let _ = tls.sock.set_read_timeout(Some(wait.max(TLS_IDLE)));
        tls.write_all(&request)
            .and_then(|()| tls.flush())
            .map_err(|_| HeadError::Unreachable)?;
        Ok::<_, HeadError>((tls, socket))
    })
    .await
    .map_err(|_| HeadError::Unreachable)??;
    let (pipe, mut feed) = tokio::io::duplex(64 * 1024);
    let runtime = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        while let Ok(n) = tls.read(&mut chunk) {
            if n == 0 || runtime.block_on(feed.write_all(&chunk[..n])).is_err() {
                break;
            }
        }
    });
    Ok(Secured { pipe, socket })
}

/// Sends the request and reads the header; the body is left to the caller (`rest` has what came with the header, `stream` the rest of it).
pub async fn open(
    place: impl Into<Place>,
    token: &str,
    method: &str,
    path: &str,
) -> Result<Answer, HeadError> {
    open_wait(place, token, method, path, CONNECT_AND_HEADER).await
}

/// [`open`] for an order that the node answers only when it is done: `wait` is how long the header may take to come.
pub async fn open_wait(
    place: impl Into<Place>,
    token: &str,
    method: &str,
    path: &str,
    wait: Duration,
) -> Result<Answer, HeadError> {
    let place = place.into();
    let (https, hp) = place.resolve()?;
    let request = request_bytes(method, path, &hp, token);
    let mut stream: Box<dyn AsyncRead + Send + Unpin> = if https {
        Box::new(secured(&hp, place.certificate, request, wait).await?)
    } else {
        let mut plain = timeout(CONNECT_AND_HEADER, TcpStream::connect(&hp))
            .await
            .map_err(|_| HeadError::Unreachable)?
            .map_err(|_| HeadError::Unreachable)?;
        plain
            .write_all(&request)
            .await
            .map_err(|_| HeadError::Unreachable)?;
        Box::new(plain)
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 2048];
    loop {
        if let Some((status, content_type, start)) = parse_head(&buf) {
            if !https && matches!(status, 301 | 302 | 307 | 308) {
                return Err(HeadError::HttpsOnly);
            }
            return Ok(Answer {
                status,
                content_type,
                rest: buf[start..].to_vec(),
                length: content_length(&buf[..start]),
                stream,
            });
        }
        if buf.len() > 16 * 1024 {
            return Err(HeadError::Unreachable);
        }
        let n = timeout(wait, stream.read(&mut chunk))
            .await
            .map_err(|_| HeadError::Unreachable)?
            .map_err(|_| HeadError::Unreachable)?;
        if n == 0 {
            return Err(HeadError::Unreachable);
        }
        buf.extend_from_slice(&chunk[..n]);
    }
}

/// A whole answer (the status and the measure): the status, the content type and the body.
pub async fn fetch(
    place: impl Into<Place>,
    token: &str,
    method: &str,
    path: &str,
) -> Result<(u16, String, Vec<u8>), HeadError> {
    fetch_limit(place, token, method, path, MAX_BODY).await
}

/// A whole answer that may be bigger than a line of JSON (a picture of the camera): the same, with the most it may be.
pub async fn fetch_limit(
    place: impl Into<Place>,
    token: &str,
    method: &str,
    path: &str,
    max_body: usize,
) -> Result<(u16, String, Vec<u8>), HeadError> {
    read_body(open(place, token, method, path).await?, max_body).await
}

/// A whole answer to an order that takes the node long to carry out (the check of a head on itself).
pub async fn fetch_wait(
    place: impl Into<Place>,
    token: &str,
    method: &str,
    path: &str,
    wait: Duration,
) -> Result<(u16, String, Vec<u8>), HeadError> {
    let answer = open_wait(place, token, method, path, wait).await?;
    read_body(answer, MAX_BODY).await
}

async fn read_body(mut a: Answer, max_body: usize) -> Result<(u16, String, Vec<u8>), HeadError> {
    let mut body = std::mem::take(&mut a.rest);
    let mut chunk = [0u8; 2048];
    loop {
        if body.len() > max_body {
            return Err(HeadError::Unreachable);
        }
        // a node that keeps the connection open has said everything when the length it gave has arrived
        if let Some(length) = a.length.filter(|l| body.len() >= *l) {
            body.truncate(length);
            break;
        }
        let n = timeout(CONNECT_AND_HEADER, a.stream.read(&mut chunk))
            .await
            .map_err(|_| HeadError::Unreachable)?
            .map_err(|_| HeadError::Unreachable)?;
        if n == 0 {
            // shorter than the length the node gave: cut on the way
            if a.length.is_some() {
                return Err(HeadError::Unreachable);
            }
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Ok((a.status, a.content_type, body))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tls_pin::tests::TestServer;
    use std::sync::{Arc, Mutex};

    #[test]
    fn the_address_gets_a_port() {
        assert_eq!(host_port("192.168.0.60:8080").unwrap(), "192.168.0.60:8080");
        assert_eq!(host_port(" head.local ").unwrap(), "head.local:80");
        assert_eq!(host_port("").unwrap_err(), HeadError::NoAddress);
        assert_eq!(host_port("a b").unwrap_err(), HeadError::NoAddress);
        assert_eq!(host_port("http://x/").unwrap_err(), HeadError::NoAddress);
    }

    #[test]
    fn the_request_carries_the_token_only_when_there_is_one() {
        let r = String::from_utf8(request_bytes("GET", "/api/status", "h:80", "")).unwrap();
        assert!(r.starts_with("GET /api/status HTTP/1.0\r\n") && !r.contains("Authorization"));
        let r = String::from_utf8(request_bytes(
            "POST",
            "/api/measure?samples=5",
            "h:80",
            "abcdefgh12",
        ))
        .unwrap();
        assert!(
            r.contains("Authorization: Bearer abcdefgh12\r\n")
                && r.contains("Content-Length: 0")
                && r.ends_with("\r\n\r\n")
        );
    }

    /// A node over TLS that keeps the connection open after its answer, as the web server of the node does, and what reached it.
    fn tls_node(connections: usize) -> (TestServer, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        let server = TestServer::start_with(connections, move |tls| {
            let mut buf = [0u8; 2048];
            let n = tls.read(&mut buf).unwrap_or(0);
            if n == 0 {
                return;
            }
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(&buf[..n]).to_string());
            let _ = tls.write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
            );
            let _ = tls.flush();
            // open until the client leaves
            let _ = tls.read(&mut buf);
        });
        (server, seen)
    }

    fn https(server: &TestServer, certificate: Option<String>) -> Place {
        Place {
            address: format!("https://127.0.0.1:{}", server.port),
            certificate,
        }
    }

    #[test]
    fn an_https_address_has_its_own_port() {
        let resolve = |a: &str| Place::from(a).resolve();
        assert_eq!(
            resolve("https://head.local"),
            Ok((true, "head.local:443".into()))
        );
        assert_eq!(
            resolve(" HTTPS://10.0.0.5:8443/ "),
            Ok((true, "10.0.0.5:8443".into()))
        );
        assert_eq!(resolve("head.local"), Ok((false, "head.local:80".into())));
        for bad in ["https://", "https://a/b", "http://a"] {
            assert_eq!(resolve(bad), Err(HeadError::NoAddress), "{bad}");
        }
    }

    #[tokio::test]
    async fn over_tls_with_the_saved_certificate_the_answer_is_read_and_the_token_goes() {
        let (server, seen) = tls_node(1);
        let place = https(&server, Some(server.fingerprint.clone()));
        let (status, _, body) = fetch(&place, "headtoken12", "GET", "/api/status")
            .await
            .unwrap();
        assert_eq!((status, body.as_slice()), (200, &br#"{"ok":true}"#[..]));
        assert!(seen.lock().unwrap()[0].contains("Authorization: Bearer headtoken12\r\n"));
    }

    #[tokio::test]
    async fn with_no_certificate_or_another_nothing_is_sent() {
        let (server, seen) = tls_node(3);
        let shown = server.fingerprint.clone();
        for (certificate, want) in [
            (None, HeadError::Unconfirmed(shown.clone())),
            (
                Some("a".repeat(64)),
                HeadError::CertificateChanged(shown.clone()),
            ),
        ] {
            let place = https(&server, certificate);
            let got = fetch(&place, "headtoken12", "GET", "/api/status").await;
            assert_eq!(got.err(), Some(want));
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_redirect_of_plain_http_says_the_node_is_https_only() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = listener.accept() {
                let mut buf = [0u8; 1024];
                let _ = c.read(&mut buf);
                let _ =
                    c.write_all(b"HTTP/1.1 308 Permanent Redirect\r\nContent-Length: 0\r\n\r\n");
            }
        });
        let got = fetch(&address, "", "GET", "/api/status").await;
        assert_eq!(got.err(), Some(HeadError::HttpsOnly));
    }

    #[test]
    fn the_header_is_read_when_it_is_complete() {
        let part = b"HTTP/1.0 200 OK\r\nContent-Type: appl";
        assert!(parse_head(part).is_none());
        let whole =
            b"HTTP/1.0 401 Unauthorized\r\ncontent-type: application/json\r\n\r\n{\"error\":1}";
        let (status, ct, start) = parse_head(whole).unwrap();
        assert_eq!((status, ct.as_str()), (401, "application/json"));
        assert_eq!(&whole[start..], b"{\"error\":1}");
        assert!(parse_head(b"garbage\r\n\r\n").is_none());
    }
}
