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
//! With the switch `bambu_remember_certificate` on (off by default), an entry that gives no `fingerprint` is trusted **on first use**: the certificate the printer shows
//! the first time it takes the access code is written in the data folder ([`CERTIFICATES_FILE`]) and is the only one taken from then on, also for an entry that says
//! `"certificate": "unchecked"`. Another one is refused before anything is sent, until an administrator forgets it. The first connection checks nothing: whoever answers at
//! that address then is the one that is remembered. A `fingerprint` in the private file always wins.
//!
//! It has been tried only against a broker in memory made by the tests, never against a real printer.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::bambu::TrustError;
use crate::bambu_mqtt::{
    connect_packet, parse_publish, ping_packet, publish_packet, pushall_document,
    read_packet_within, subscribe_packet, MqttError, Packet,
};
use crate::bambu_source::{Access, MessageSource, SourceError};
use crate::sync::Locked;
use crate::tls_pin::{self, PinError, PinnedStream};

/// The file of the data folder that keeps the certificates remembered at the first connection, by the id of the machine.
pub const CERTIFICATES_FILE: &str = "bambu-certificates.json";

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

/// The certificates of the printers remembered at their first connection.
#[derive(Default)]
pub struct CertificateStore {
    kept: Mutex<Kept>,
}

#[derive(Default)]
struct Kept {
    by_machine: BTreeMap<String, String>,
    /// Where they are written; none until [`CertificateStore::restore`] names it.
    file: Option<PathBuf>,
}

impl Kept {
    fn write(&self) -> io::Result<()> {
        match &self.file {
            Some(file) => crate::store::write_json(file, &self.by_machine),
            None => Ok(()),
        }
    }
}

impl CertificateStore {
    /// Reads what was remembered and keeps writing it there. A file that does not read is an error: a server that forgot the certificates by itself would trust the next
    /// one it is shown.
    pub fn restore(&self, file: PathBuf) -> io::Result<()> {
        let by_machine = crate::store::read_json(&file)?.unwrap_or_default();
        *self.kept.locked() = Kept {
            by_machine,
            file: Some(file),
        };
        Ok(())
    }

    /// The certificate remembered for a machine.
    pub fn get(&self, machine: &str) -> Option<String> {
        self.kept.locked().by_machine.get(machine).cloned()
    }

    /// Remembers the certificate of a machine that had none. It fails, and nothing changes, when another one is already kept or when it cannot be written.
    pub fn remember(&self, machine: &str, fingerprint: &str) -> io::Result<()> {
        let mut kept = self.kept.locked();
        if let Some(known) = kept.by_machine.get(machine) {
            return if known == fingerprint {
                Ok(())
            } else {
                Err(io::Error::other(
                    "another certificate is already remembered",
                ))
            };
        }
        kept.by_machine
            .insert(machine.to_string(), fingerprint.to_string());
        kept.write().inspect_err(|_| {
            kept.by_machine.remove(machine);
        })
    }

    /// Forgets the certificate of a machine; `false` when there was none. It stays when the change cannot be written.
    pub fn forget(&self, machine: &str) -> io::Result<bool> {
        let mut kept = self.kept.locked();
        let Some(old) = kept.by_machine.remove(machine) else {
            return Ok(false);
        };
        if let Err(e) = kept.write() {
            kept.by_machine.insert(machine.to_string(), old);
            return Err(e);
        }
        Ok(true)
    }
}

/// Where the link of one machine remembers the certificate of its printer.
#[derive(Clone)]
pub struct Memory {
    pub store: Arc<CertificateStore>,
    pub machine: String,
}

impl PartialEq for Memory {
    fn eq(&self, other: &Memory) -> bool {
        Arc::ptr_eq(&self.store, &other.store) && self.machine == other.machine
    }
}

impl Eq for Memory {}

impl fmt::Debug for Memory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Memory { .. }")
    }
}

/// What the link needs to reach one printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NetTarget {
    pub access: Access,
    pub port: u16,
    pub timeout: Duration,
    /// Set while the switch `bambu_remember_certificate` is on.
    pub memory: Option<Memory>,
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
        match read_packet_within(&mut self.line, first, rest) {
            Ok(packet) => Ok(Some(packet)),
            // nothing started
            Err(MqttError::Timeout) => Ok(None),
            Err(_) => Err(SourceError::LinkLost),
        }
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
        // a fingerprint of the private file always wins over what was remembered
        let memory = self
            .target
            .memory
            .as_ref()
            .filter(|_| access.fingerprint().is_none());
        let known = memory.and_then(|m| m.store.get(&m.machine));
        let made = match (&known, memory) {
            (Some(pin), _) => tls_pin::connect(host, port, Some(pin), timeout),
            (None, Some(_)) => tls_pin::connect_unchecked(host, port, timeout),
            (None, None) if access.unchecked_certificate() => {
                tls_pin::connect_unchecked(host, port, timeout)
            }
            (None, None) => tls_pin::connect(host, port, access.fingerprint(), timeout),
        };
        // the text of a failure names the address and the fingerprint: only a fixed word goes on
        let line = made.map_err(|e| match e {
            PinError::Untrusted(TrustError::Mismatch { .. }) if known.is_some() => {
                SourceError::CertificateChanged
            }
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
        // remembered only once the printer took the access code; a certificate that cannot be written down is not trusted
        if let (Some(m), None) = (memory, &known) {
            m.store
                .remember(&m.machine, &session.line.fingerprint)
                .map_err(|_| SourceError::Untrusted)?;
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
    use crate::bambu_mqtt::read_packet;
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
            memory: None,
        }
    }

    fn remembering(
        server: &TestServer,
        certificate: &str,
        store: &Arc<CertificateStore>,
    ) -> NetTarget {
        let mut made = target(server, "test-code", certificate);
        made.memory = Some(Memory {
            store: store.clone(),
            machine: "p1".into(),
        });
        made
    }

    #[test]
    fn a_packet_that_trickles_in_does_not_hold_the_reader() {
        // welcomes, takes the subscription and then gives a packet of 200 bytes, one byte every 100 ms
        let server = TestServer::start_with(1, |tls| {
            let Ok(_) = read_packet(tls) else { return };
            let _ = tls.write_all(&[0x20, 0x02, 0x00, 0x00]);
            let _ = tls.flush();
            let Ok(sub) = read_packet(tls) else { return };
            let _ = tls.write_all(&[0x90, 0x03, sub.body[0], sub.body[1], 0x00]);
            let _ = tls.write_all(&[0x30, 0xC8, 0x01]);
            let _ = tls.flush();
            for _ in 0..200 {
                std::thread::sleep(Duration::from_millis(100));
                if tls.write_all(b"x").and_then(|()| tls.flush()).is_err() {
                    return;
                }
            }
        });
        let mut slow = target(&server, "test-code", &pin(&server));
        slow.timeout = Duration::from_secs(1);
        let began = Instant::now();
        assert!(NetworkSource::new(slow).next_message().is_err());
        assert!(began.elapsed() < Duration::from_secs(8));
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

    fn certificates_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("eh3d-certs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(CERTIFICATES_FILE)
    }

    #[test]
    fn the_certificate_of_the_first_connection_is_remembered_and_another_one_is_refused() {
        let file = certificates_file("first-use");
        let store = Arc::new(CertificateStore::default());
        store.restore(file.clone()).unwrap();
        let first = broker(2, Seen::default());
        for _ in 0..2 {
            let mut source = NetworkSource::new(remembering(&first, "", &store));
            assert!(source.next_message().unwrap().is_some());
        }
        assert_eq!(store.get("p1"), Some(first.fingerprint.clone()));
        // it is still there after a restart
        let again = Arc::new(CertificateStore::default());
        again.restore(file.clone()).unwrap();
        assert_eq!(again.get("p1"), Some(first.fingerprint.clone()));
        // another printer at that place, also with an entry that takes any certificate: nothing is sent to it
        let seen: Seen = Seen::default();
        let other = broker(3, seen.clone());
        for certificate in ["", r#","certificate":"unchecked""#] {
            let mut source = NetworkSource::new(remembering(&other, certificate, &again));
            assert_eq!(source.next_message(), Err(SourceError::CertificateChanged));
        }
        assert!(seen.locked().is_empty());
        assert_eq!(again.get("p1"), Some(first.fingerprint.clone()));
        // forgotten on purpose, the next one is remembered
        assert!(again.forget("p1").unwrap());
        assert!(!again.forget("p1").unwrap());
        let mut source = NetworkSource::new(remembering(&other, "", &again));
        assert!(source.next_message().unwrap().is_some());
        assert_eq!(again.get("p1"), Some(other.fingerprint.clone()));
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_wrong_access_code_remembers_nothing_and_a_fingerprint_of_the_file_wins() {
        let store = Arc::new(CertificateStore::default());
        let server = broker(2, Seen::default());
        let mut refused = remembering(&server, "", &store);
        refused.access = target(&server, "other-code", "").access;
        assert_eq!(
            NetworkSource::new(refused).next_message(),
            Err(SourceError::Refused)
        );
        assert_eq!(store.get("p1"), None);
        store.remember("p1", &"c".repeat(64)).unwrap();
        assert!(store.remember("p1", &"d".repeat(64)).is_err());
        let mut source = NetworkSource::new(remembering(&server, &pin(&server), &store));
        assert!(source.next_message().unwrap().is_some());
        assert_eq!(store.get("p1"), Some("c".repeat(64)));
    }

    #[test]
    fn a_file_of_certificates_that_does_not_read_is_an_error_and_not_an_empty_memory() {
        let file = certificates_file("broken");
        std::fs::write(&file, b"{ not json").unwrap();
        assert!(CertificateStore::default().restore(file.clone()).is_err());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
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
