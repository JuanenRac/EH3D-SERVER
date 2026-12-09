// =============================================================================
// EH3D-SERVER - src/bambu_net.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The real link of a machine of the plugin `bambu`: it **only reads**. MQTT 3.1.1 over TLS to the broker of the printer (port 8883 by default, the user `bblp` and the access
//! code as the password), a subscription to `device/<serial>/report` and, on `device/<serial>/request`, the one question for the whole state (`pushing.pushall`). Nothing else
//! is ever published: this module has no way to send an order, and the orders of the plugin only reach the simulated printer.
//!
//! The link is **off by default**: it is opened only when the switches `bambu_read_enabled` and `bambu_lan_enabled`, the setting `enabled` of the machine and its
//! `source = network` all say so. The address, the serial number, the access code and what to do with the certificate come from the private file of the server
//! (`EH3D_BAMBU_PRINTERS_FILE`). The certificate of a printer is signed by the printer itself, so the choice is explicit in that file: `"certificate": "pinned"` (the default:
//! only the certificate with the `fingerprint` of the entry is taken, `src/tls_pin.rs`) or `"certificate": "unchecked"` (any certificate is taken, so whoever answers at that
//! address gets the access code). Nothing of those values is written to a log, an answer or an error: a failure is one of a few fixed words.
//!
//! It has been tried only against a broker in memory made by the tests, never against a real printer.

use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use crate::bambu_mqtt::{
    connect_packet, parse_publish, ping_packet, publish_packet, pushall_document, read_packet,
    subscribe_packet, MqttError, Packet,
};
use crate::bambu_source::{Access, MessageSource, SourceError};
use crate::tls_pin::{self, PinError, PinnedStream};

/// The keep alive the broker is told, in seconds.
const KEEP_ALIVE_S: u16 = 60;
/// After this long without writing, a ping is written.
const PING_AFTER: Duration = Duration::from_secs(30);
/// After this long without writing, the broker has let go of the line: another one is opened.
const STALE_AFTER: Duration = Duration::from_secs(75);
/// How often, at the most, the whole state is asked for again on one line (the maker advises not to ask often).
const ASK_AGAIN: Duration = Duration::from_secs(300);
/// How long a reading waits for what is already on its way once the first report came.
const SHORT_WAIT: Duration = Duration::from_millis(50);

/// What the link needs to reach one printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetTarget {
    pub access: Access,
    pub port: u16,
    pub timeout: Duration,
}

struct Session {
    line: PinnedStream,
    wrote: Instant,
    asked: Instant,
    reported: bool,
}

impl Session {
    fn write(&mut self, bytes: &[u8]) -> Result<(), SourceError> {
        self.line
            .stream
            .write_all(bytes)
            .and_then(|()| self.line.stream.flush())
            .map_err(|_| SourceError::LinkLost)?;
        self.wrote = Instant::now();
        Ok(())
    }

    /// The next packet, waiting `first` for it to start and `rest` for it to end; `None` when nothing started.
    fn packet(&mut self, first: Duration, rest: Duration) -> Result<Option<Packet>, SourceError> {
        let _ = self.line.stream.sock.set_read_timeout(Some(first));
        let mut byte = [0u8; 1];
        match self.line.stream.read_exact(&mut byte) {
            Ok(()) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(None)
            }
            Err(_) => return Err(SourceError::LinkLost),
        }
        let _ = self.line.stream.sock.set_read_timeout(Some(rest));
        let mut whole = (&byte[..]).chain(&mut self.line.stream);
        read_packet(&mut whole)
            .map(Some)
            .map_err(|_: MqttError| SourceError::LinkLost)
    }
}

/// The source of the messages of a real printer.
pub struct NetworkSource {
    target: NetTarget,
    session: Option<Session>,
    sequence: AtomicU32,
}

impl NetworkSource {
    /// A source for this printer. Nothing is opened until a message is asked for.
    pub fn new(target: NetTarget) -> NetworkSource {
        NetworkSource {
            target,
            session: None,
            sequence: AtomicU32::new(1),
        }
    }

    fn report_topic(&self) -> String {
        format!("device/{}/report", self.target.access.serial())
    }

    /// Asks for the whole state: the only message the link publishes.
    fn ask(&self, session: &mut Session) -> Result<(), SourceError> {
        let topic = format!("device/{}/request", self.target.access.serial());
        let document = pushall_document(self.sequence.fetch_add(1, Ordering::Relaxed));
        session.write(&publish_packet(&topic, document.as_bytes()))?;
        session.asked = Instant::now();
        Ok(())
    }

    fn open(&self) -> Result<Session, SourceError> {
        let access = &self.target.access;
        let (host, port, timeout) = (access.host(), self.target.port, self.target.timeout);
        let made = if access.unchecked_certificate() {
            tls_pin::connect_unchecked(host, port, timeout)
        } else {
            tls_pin::connect(host, port, access.fingerprint(), timeout)
        };
        // the text of a failure names the address and the fingerprint: only a fixed word goes on
        let line = made.map_err(|e| match e {
            PinError::Untrusted(_) => SourceError::Untrusted,
            PinError::Down(_) => SourceError::LinkLost,
        })?;
        let now = Instant::now();
        let mut session = Session {
            line,
            wrote: now,
            asked: now,
            reported: false,
        };
        let client = format!("eh3d-state-{:08x}", std::process::id());
        session.write(&connect_packet(
            &client,
            "bblp",
            access.access_code(),
            KEEP_ALIVE_S,
        ))?;
        let reply = session
            .packet(timeout, timeout)?
            .ok_or(SourceError::LinkLost)?;
        if reply.kind != 2 || reply.body.len() != 2 {
            return Err(SourceError::LinkLost);
        }
        if reply.body[1] != 0 {
            return Err(SourceError::Refused);
        }
        session.write(&subscribe_packet(1, &self.report_topic()))?;
        let deadline = Instant::now() + timeout;
        loop {
            let p = session
                .packet(timeout, timeout)?
                .ok_or(SourceError::LinkLost)?;
            if p.kind == 9 {
                if p.body.last().is_none_or(|rc| *rc == 0x80) {
                    return Err(SourceError::Refused);
                }
                break;
            }
            if Instant::now() > deadline {
                return Err(SourceError::LinkLost);
            }
        }
        self.ask(&mut session)?;
        Ok(session)
    }

    fn take(&self, session: &mut Session) -> Result<Option<Vec<u8>>, SourceError> {
        if session.asked.elapsed() >= ASK_AGAIN {
            self.ask(session)?;
        } else if session.wrote.elapsed() >= PING_AFTER {
            session.write(&ping_packet())?;
        }
        let topic = self.report_topic();
        let deadline = Instant::now() + self.target.timeout;
        while Instant::now() <= deadline {
            let first = if session.reported {
                SHORT_WAIT
            } else {
                self.target.timeout
            };
            let Some(p) = session.packet(first, self.target.timeout)? else {
                return Ok(None);
            };
            if p.kind != 3 {
                continue;
            }
            let message = parse_publish(&p).map_err(|_| SourceError::LinkLost)?;
            if message.topic == topic {
                session.reported = true;
                return Ok(Some(message.payload));
            }
        }
        Ok(None)
    }
}

impl MessageSource for NetworkSource {
    fn evidence(&self) -> &'static str {
        "network"
    }

    fn live(&self) -> bool {
        true
    }

    /// The next report. A line that failed is dropped, and the next question opens another one.
    fn next_message(&mut self) -> Result<Option<Vec<u8>>, SourceError> {
        let kept = self
            .session
            .take()
            .filter(|s| s.wrote.elapsed() < STALE_AFTER);
        let mut session = match kept {
            Some(session) => session,
            None => self.open()?,
        };
        let taken = self.take(&mut session)?;
        self.session = Some(session);
        Ok(taken)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::bambu_source::AccessBook;
    use crate::sync::Locked;
    use crate::tls_pin::tests::TestServer;
    use std::sync::{Arc, Mutex};

    const SERIAL: &str = "TESTSERIAL001";

    /// What the broker of the test was given: every publish, as `topic payload`.
    pub(crate) type Seen = Arc<Mutex<Vec<String>>>;

    /// A broker of the test: it welcomes the access code `test-code`, takes one subscription and answers `pushall` with one report.
    pub(crate) fn broker(connections: usize, seen: Seen) -> TestServer {
        TestServer::start_with(connections, move |tls| {
            let Ok(connect) = read_packet(tls) else {
                return;
            };
            let text = String::from_utf8_lossy(&connect.body).to_string();
            let ok = text.contains("bblp") && text.contains("test-code");
            let _ = tls.write_all(&[0x20, 0x02, 0x00, if ok { 0 } else { 5 }]);
            let _ = tls.flush();
            if !ok {
                return;
            }
            let Ok(sub) = read_packet(tls) else { return };
            let _ = tls.write_all(&[0x90, 0x03, sub.body[0], sub.body[1], 0x00]);
            let _ = tls.flush();
            while let Ok(p) = read_packet(tls) {
                if p.kind != 3 {
                    continue;
                }
                let Ok(m) = parse_publish(&p) else { return };
                let doc = String::from_utf8_lossy(&m.payload).to_string();
                seen.locked().push(format!("{} {doc}", m.topic));
                let report = br#"{"print":{"gcode_state":"RUNNING","mc_percent":42}}"#;
                let _ = tls.write_all(&publish_packet(&format!("device/{SERIAL}/report"), report));
                let _ = tls.flush();
            }
        })
    }

    /// A made up printer at the broker of the test; `certificate` are the members of the entry about the certificate.
    pub(crate) fn target(server: &TestServer, code: &str, certificate: &str) -> NetTarget {
        let text = format!(
            r#"{{"printers":{{"p1":{{"host":"127.0.0.1","serial":"{SERIAL}","access_code":"{code}"{certificate}}}}}}}"#
        );
        let book = AccessBook::from_bytes(text.as_bytes()).unwrap();
        NetTarget {
            access: book.get("p1").unwrap().clone(),
            port: server.port,
            timeout: Duration::from_secs(5),
        }
    }

    fn pin(server: &TestServer) -> String {
        format!(r#","fingerprint":"{}""#, server.fingerprint)
    }

    #[test]
    fn a_pinned_printer_is_read_and_the_only_thing_published_is_the_question_for_the_state() {
        let seen: Seen = Seen::default();
        let server = broker(1, seen.clone());
        let mut source = NetworkSource::new(target(&server, "test-code", &pin(&server)));
        assert!(source.live());
        assert_eq!(source.evidence(), "network");
        let first = source.next_message().unwrap().expect("a report");
        assert!(String::from_utf8_lossy(&first).contains("mc_percent"));
        // nothing more for now is not the end of the line, and nothing else is published
        assert_eq!(source.next_message().unwrap(), None);
        assert_eq!(source.next_message().unwrap(), None);
        let log = seen.locked().clone();
        assert_eq!(log.len(), 1, "{log:?}");
        assert!(log[0].starts_with(&format!("device/{SERIAL}/request ")));
        assert!(log[0].contains(r#""command":"pushall""#));
    }

    #[test]
    fn a_certificate_is_taken_unchecked_only_when_the_entry_says_so() {
        let seen: Seen = Seen::default();
        let server = broker(3, seen.clone());
        let other = format!(r#","fingerprint":"{}""#, "b".repeat(64));
        for certificate in [other.as_str(), ""] {
            let mut source = NetworkSource::new(target(&server, "test-code", certificate));
            assert_eq!(source.next_message(), Err(SourceError::Untrusted));
        }
        assert!(seen.locked().is_empty());
        let unchecked = r#","certificate":"unchecked""#;
        let mut source = NetworkSource::new(target(&server, "test-code", unchecked));
        assert!(source.next_message().unwrap().is_some());
    }

    #[test]
    fn a_wrong_access_code_and_a_printer_that_is_not_there_are_fixed_words() {
        let seen: Seen = Seen::default();
        let server = broker(1, seen.clone());
        let mut wrong = NetworkSource::new(target(&server, "other-code", &pin(&server)));
        assert_eq!(wrong.next_message(), Err(SourceError::Refused));
        assert!(seen.locked().is_empty());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let mut gone = target(&server, "test-code", &pin(&server));
        gone.port = port;
        gone.timeout = Duration::from_millis(500);
        let mut source = NetworkSource::new(gone);
        assert_eq!(source.next_message(), Err(SourceError::LinkLost));
    }
}
