// =============================================================================
// EH3D-SERVER - src/bambu_files.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The `.3mf` files on the storage of a Bambu Lab printer, **read only**: FTP over TLS (implicit, port 990) with the user `bblp` and the access code as the password, to
//! list them and to bring one into memory. The commands this client sends are `USER`, `PASS`, `PBSZ`, `PROT`, `TYPE`, `PASV`, `LIST`, `RETR` and `QUIT`, and no other: it
//! cannot upload, delete, rename, make a folder or start a print.
//!
//! What is held, whatever the other side does:
//!
//! * both connections go only to the pinned certificate (`src/tls_pin.rs`): there is no first use and no unchecked certificate here;
//! * the names the printer gives are not trusted: only a plain name that ends in `.3mf` is listed or asked for;
//! * the address in the answer to `PASV` has to be the one of the control connection;
//! * a reply, the list and a file have a limit of size, and the whole conversation and each wait have a limit of time;
//! * a failure is one of a few fixed words: nothing the printer says, and no address or access code, goes into an answer or a log.
//!
//! It has been tried only against a printer made by the tests on the same computer, never against a real printer.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use crate::tls_pin::{Bounded, Dialer, PinError, PinnedStream};

/// The user of the FTP of the printers in LAN mode.
const USER: &str = "bblp";
/// The most bytes of one reply that are read.
const MAX_REPLY: usize = 16 * 1024;
/// The most bytes of the list of the files that are read.
const MAX_LIST_BYTES: u64 = 256 * 1024;
/// The most files that a list keeps.
pub const MAX_LISTED: usize = 1_000;
/// The longest name of a file, in bytes.
const MAX_NAME: usize = 128;

/// What is needed to reach the storage of one printer. It holds the access code, so it has no `Debug`.
pub struct Target {
    pub host: String,
    pub port: u16,
    pub access_code: String,
    /// The SHA-256 of the certificate of the printer: nothing is sent to another one.
    pub fingerprint: String,
    /// The most time of each wait.
    pub step: Duration,
    /// The most time of the whole conversation.
    pub total: Duration,
}

/// One file of the printer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub bytes: u64,
}

/// The files of the printer that are offered, and how many lines of its list were left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    pub files: Vec<Listed>,
    pub skipped: usize,
}

/// Why a read did not happen. None of them holds anything the printer said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilesError {
    BadName,
    /// The certificate is not the pinned one.
    Untrusted,
    /// The printer did not take the access code.
    BadCode,
    /// The printer has no such file.
    NotFound,
    TooLarge,
    Timeout,
    /// The printer cannot be reached, or the line was lost.
    Down,
    /// The printer refused a command.
    Refused,
    /// An answer that does not fit the protocol.
    BadReply,
}

impl FilesError {
    /// The fixed word of a failure, for an answer or the audit.
    pub fn word(self) -> &'static str {
        match self {
            FilesError::BadName => "bad_name",
            FilesError::Untrusted => "untrusted",
            FilesError::BadCode => "bad_code",
            FilesError::NotFound => "not_found",
            FilesError::TooLarge => "too_large",
            FilesError::Timeout => "timeout",
            FilesError::Down => "link_lost",
            FilesError::Refused => "refused",
            FilesError::BadReply => "bad_reply",
        }
    }
}

/// Whether a name is one that is listed and asked for: a plain name that ends in `.3mf`, with no folder, no `..`, no leading dot, no space at the ends and no control,
/// direction or invisible character.
pub fn valid_name(name: &str) -> bool {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}' | '\u{fffd}')
    };
    (5..=MAX_NAME).contains(&name.len())
        && name.to_ascii_lowercase().ends_with(".3mf")
        && !name.contains(['/', '\\'])
        && !name.contains("..")
        && !name.starts_with(['.', ' '])
        && !name.chars().any(hidden)
}

/// Lists the `.3mf` files of the folder the login lands in.
pub fn list(target: &Target) -> Result<Listing, FilesError> {
    let data = fetch(target, "LIST\r\n", MAX_LIST_BYTES)?;
    Ok(parse_list(&String::from_utf8_lossy(&data)))
}

/// Brings one file into memory, `max` bytes at the most: a longer one is refused, never cut.
pub fn read(target: &Target, name: &str, max: u64) -> Result<Vec<u8>, FilesError> {
    if !valid_name(name) {
        return Err(FilesError::BadName);
    }
    let data = fetch(target, &format!("RETR {name}\r\n"), max)?;
    // a .3mf is a zip
    if !data.starts_with(b"PK") {
        return Err(FilesError::BadReply);
    }
    Ok(data)
}

/// The answer to `LIST` in the form of the Unix `ls -l` (`-rw-r--r-- 1 ftp ftp 1234 Dec 17 10:00 name.3mf`). Only regular files with a valid name are kept.
pub fn parse_list(text: &str) -> Listing {
    let mut files = Vec::new();
    let mut skipped = 0usize;
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        match parse_line(line) {
            Some(file) if files.len() < MAX_LISTED => files.push(file),
            _ => skipped += 1,
        }
    }
    Listing { files, skipped }
}

fn parse_line(line: &str) -> Option<Listed> {
    if !line.starts_with('-') {
        return None;
    }
    // mode, links, owner, group, size, month, day, time or year, then the name (which may hold spaces)
    let mut rest = line;
    let mut fields = Vec::with_capacity(8);
    for _ in 0..8 {
        rest = rest.trim_start();
        let end = rest.find(char::is_whitespace)?;
        fields.push(&rest[..end]);
        rest = &rest[end..];
    }
    let name = rest.strip_prefix(' ')?;
    let bytes = fields[4].parse::<u64>().ok()?;
    valid_name(name).then(|| Listed {
        name: name.to_string(),
        bytes,
    })
}

/// The code of a reply, and how many bytes of `buf` it takes; `None` while it is not all there.
fn parse_reply(buf: &[u8]) -> Result<Option<(u16, String, usize)>, FilesError> {
    let mut at = 0usize;
    let mut code: Option<u16> = None;
    let mut text = String::new();
    while let Some(end) = buf[at..].windows(2).position(|w| w == b"\r\n") {
        let line = std::str::from_utf8(&buf[at..at + end]).map_err(|_| FilesError::BadReply)?;
        at += end + 2;
        match code {
            None => {
                let number = line
                    .get(..3)
                    .filter(|d| d.bytes().all(|b| b.is_ascii_digit()))
                    .and_then(|d| d.parse::<u16>().ok())
                    .filter(|c| (100..=699).contains(c))
                    .ok_or(FilesError::BadReply)?;
                match line.as_bytes().get(3) {
                    Some(b' ') | None => {
                        text.push_str(line.get(4..).unwrap_or(""));
                        return Ok(Some((number, text, at)));
                    }
                    Some(b'-') => code = Some(number),
                    Some(_) => return Err(FilesError::BadReply),
                }
            }
            Some(c) => {
                if line.starts_with(&format!("{c} ")) {
                    text.push_str(&line[4..]);
                    return Ok(Some((c, text, at)));
                }
            }
        }
    }
    Ok(None)
}

/// The port in the answer to `PASV`, taken only when the address is the one of the control connection.
fn passive_port(text: &str, control: SocketAddr) -> Result<u16, FilesError> {
    let inside = text
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(inside, _)| inside)
        .ok_or(FilesError::BadReply)?;
    let parts = inside
        .split(',')
        .map(|p| p.trim().parse::<u8>())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| FilesError::BadReply)?;
    let [a, b, c, d, high, low] = parts[..] else {
        return Err(FilesError::BadReply);
    };
    let port = u16::from(high) * 256 + u16::from(low);
    if port < 1024 || std::net::IpAddr::from([a, b, c, d]) != control.ip() {
        return Err(FilesError::BadReply);
    }
    Ok(port)
}

fn pin_error(e: PinError) -> FilesError {
    match e {
        PinError::Untrusted(_) => FilesError::Untrusted,
        PinError::Down(_) => FilesError::Down,
    }
}

fn io_error(e: &io::Error) -> FilesError {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => FilesError::Timeout,
        _ => FilesError::Down,
    }
}

/// The time the whole conversation ends, and the most each wait may take.
#[derive(Clone, Copy)]
struct Clock {
    deadline: Instant,
    step: Duration,
}

impl Clock {
    fn wait(&self) -> Result<Duration, FilesError> {
        let left = self.deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(FilesError::Timeout);
        }
        Ok(left.min(self.step))
    }

    fn connect(&self, to: SocketAddr) -> Result<TcpStream, FilesError> {
        TcpStream::connect_timeout(&to, self.wait()?).map_err(|e| io_error(&e))
    }

    fn read(
        &self,
        line: &mut PinnedStream,
        into: &mut [u8],
    ) -> Result<io::Result<usize>, FilesError> {
        let until = Instant::now() + self.wait()?;
        let mut bounded = Bounded {
            sock: &mut line.stream.sock,
            until,
        };
        let got = rustls::Stream::new(&mut line.stream.conn, &mut bounded).read(into);
        Ok(got)
    }
}

/// The control connection: the line and what was read of it and not used yet.
struct Control {
    line: PinnedStream,
    kept: Vec<u8>,
    clock: Clock,
}

impl Control {
    fn send(&mut self, command: &str) -> Result<(), FilesError> {
        self.clock.wait()?;
        self.line
            .stream
            .write_all(command.as_bytes())
            .and_then(|()| self.line.stream.flush())
            .map_err(|e| io_error(&e))
    }

    fn reply(&mut self) -> Result<(u16, String), FilesError> {
        loop {
            if let Some((code, text, used)) = parse_reply(&self.kept)? {
                self.kept.drain(..used);
                return Ok((code, text));
            }
            let mut piece = [0u8; 1024];
            let n = self
                .clock
                .read(&mut self.line, &mut piece)?
                .map_err(|e| io_error(&e))?;
            if n == 0 {
                return Err(FilesError::Down);
            }
            self.kept.extend_from_slice(&piece[..n]);
            if self.kept.len() > MAX_REPLY {
                return Err(FilesError::BadReply);
            }
        }
    }

    /// A reply of one of these classes (the first digit); any other is the refusal it means.
    fn expect(&mut self, classes: &[u16]) -> Result<String, FilesError> {
        let (code, text) = self.reply()?;
        if classes.contains(&(code / 100)) {
            return Ok(text);
        }
        Err(match code {
            430 | 530 => FilesError::BadCode,
            550 => FilesError::NotFound,
            _ => FilesError::Refused,
        })
    }
}

/// The login, the passive address, `ask` and the data until the printer closes the data connection.
fn fetch(target: &Target, ask: &str, max: u64) -> Result<Vec<u8>, FilesError> {
    // an access code with a line break would start another command
    if target.access_code.is_empty() || target.access_code.chars().any(char::is_control) {
        return Err(FilesError::BadCode);
    }
    let clock = Clock {
        deadline: Instant::now() + target.total,
        step: target.step,
    };
    let dialer = Dialer::new(&target.host, target.port, Some(&target.fingerprint), false)
        .map_err(pin_error)?;
    let address = (target.host.as_str(), target.port)
        .to_socket_addrs()
        .ok()
        .and_then(|mut all| all.next())
        .ok_or(FilesError::Down)?;
    let socket = clock.connect(address)?;
    let line = dialer.secure(socket, clock.wait()?).map_err(pin_error)?;
    let mut control = Control {
        line,
        kept: Vec::new(),
        clock,
    };
    control.expect(&[2])?;
    control.send(&format!("USER {USER}\r\n"))?;
    control.expect(&[2, 3])?;
    control.send(&format!("PASS {}\r\n", target.access_code))?;
    control.expect(&[2])?;
    for command in ["PBSZ 0\r\n", "PROT P\r\n", "TYPE I\r\n"] {
        control.send(command)?;
        control.expect(&[2])?;
    }
    control.send("PASV\r\n")?;
    let passive = control.expect(&[2])?;
    let mut place = address;
    place.set_port(passive_port(&passive, address)?);
    // the data connection is opened before the command and secured after the printer said it is ready, as FTP servers expect
    let socket = clock.connect(place)?;
    control.send(ask)?;
    control.expect(&[1])?;
    let mut data_line = dialer.secure(socket, clock.wait()?).map_err(pin_error)?;
    let mut data = Vec::new();
    let mut piece = [0u8; 16 * 1024];
    loop {
        match clock.read(&mut data_line, &mut piece)? {
            Ok(0) => break,
            // a printer that closes without saying so in TLS: the reply of the control connection says whether all was sent
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => break,
            Ok(n) => {
                if data.len() as u64 + n as u64 > max {
                    return Err(FilesError::TooLarge);
                }
                data.extend_from_slice(&piece[..n]);
            }
            Err(e) => return Err(io_error(&e)),
        }
    }
    drop(data_line);
    control.expect(&[2])?;
    // the goodbye is courtesy: the data is already here
    let _ = control.send("QUIT\r\n");
    Ok(data)
}

/// The printer the tests talk to, shared with `tests/bambu_files.rs`.
#[cfg(test)]
#[path = "../tests/common/bambu_printer.rs"]
mod fake_printer;

#[cfg(test)]
mod tests {
    use super::fake_printer::{package, printer, Mode, Printer, CODE};
    use super::*;
    use crate::sync::Locked;

    fn target(printer: &Printer) -> Target {
        Target {
            host: "127.0.0.1".into(),
            port: printer.port,
            access_code: CODE.into(),
            fingerprint: printer.fingerprint.clone(),
            step: Duration::from_secs(5),
            total: Duration::from_secs(20),
        }
    }

    #[test]
    fn the_list_has_only_the_plain_3mf_files_and_only_reading_commands_are_sent() {
        let printer = printer(Mode::Good);
        let found = list(&target(&printer)).unwrap();
        assert_eq!(
            found.files,
            [Listed {
                name: "cube v2.gcode.3mf".into(),
                bytes: 40_000
            }]
        );
        assert_eq!(found.skipped, 4);
        let verbs: Vec<String> = printer
            .seen
            .locked()
            .iter()
            .map(|c| c.split(' ').next().unwrap().to_string())
            .filter(|v| v != "QUIT")
            .collect();
        assert_eq!(
            verbs,
            ["USER", "PASS", "PBSZ", "PROT", "TYPE", "PASV", "LIST"]
        );
    }

    #[test]
    fn a_file_is_brought_whole_with_or_without_a_tls_goodbye() {
        for mode in [Mode::Good, Mode::Abrupt] {
            let printer = printer(mode);
            let data = read(&target(&printer), "cube v2.gcode.3mf", 40_000).unwrap();
            assert_eq!(data, package(40_000), "{mode:?}");
        }
    }

    #[test]
    fn a_file_over_the_limit_a_missing_one_and_one_that_is_no_package_are_refused() {
        for (name, max, expected) in [
            ("cube v2.gcode.3mf", 39_999, FilesError::TooLarge),
            ("none.3mf", 100, FilesError::NotFound),
            ("text.3mf", 100, FilesError::BadReply),
        ] {
            let printer = printer(Mode::Good);
            assert_eq!(read(&target(&printer), name, max), Err(expected), "{name}");
        }
    }

    #[test]
    fn a_name_that_is_not_plain_opens_nothing() {
        let printer = printer(Mode::Good);
        for name in [
            "",
            ".3mf",
            "a.gcode",
            "../a.3mf",
            "a/b.3mf",
            "a\\b.3mf",
            "a..b.3mf",
            ".hidden.3mf",
            " a.3mf",
            "a\r\nDELE b.3mf",
            "a\u{202e}gcp.3mf",
            "a\u{0}.3mf",
        ] {
            assert_eq!(
                read(&target(&printer), name, 100),
                Err(FilesError::BadName),
                "{name:?}"
            );
        }
        assert!(!valid_name(&format!("{}.3mf", "a".repeat(MAX_NAME))));
        assert!(valid_name("Pieza ñ (2).GCODE.3MF"));
        assert!(printer.seen.locked().is_empty());
    }

    #[test]
    fn another_certificate_gets_not_one_command_and_a_wrong_code_is_its_own_word() {
        let printer = printer(Mode::Good);
        let mut other = target(&printer);
        other.fingerprint = "b".repeat(64);
        assert_eq!(list(&other), Err(FilesError::Untrusted));
        other.fingerprint = String::new();
        assert_eq!(list(&other), Err(FilesError::Untrusted));
        assert!(printer.seen.locked().is_empty());
        let mut wrong = target(&printer);
        wrong.access_code = "other-code".into();
        assert_eq!(list(&wrong), Err(FilesError::BadCode));
        wrong.access_code = "a\r\nDELE x".into();
        assert_eq!(list(&wrong), Err(FilesError::BadCode));
    }

    #[test]
    fn a_data_connection_elsewhere_an_aborted_transfer_and_a_printer_that_stalls_are_errors() {
        for (mode, expected) in [
            (Mode::PasvElsewhere, FilesError::BadReply),
            (Mode::Aborted, FilesError::Refused),
            (Mode::Silent, FilesError::Timeout),
            (Mode::Endless, FilesError::Timeout),
        ] {
            let printer = printer(mode);
            let mut t = target(&printer);
            t.total = Duration::from_secs(2);
            t.step = Duration::from_secs(1);
            let started = Instant::now();
            assert_eq!(list(&t), Err(expected), "{mode:?}");
            assert!(started.elapsed() < Duration::from_secs(8), "{mode:?}");
        }
    }

    #[test]
    fn replies_and_lists_of_any_shape_never_panic() {
        for reply in [
            &b""[..],
            b"\r\n",
            b"2\r\n",
            b"22x ok\r\n",
            b"999 no\r\n",
            b"\xff\xfe\r\n",
            b"220-a\r\nb\r\n",
        ] {
            let _ = parse_reply(reply);
        }
        let control: SocketAddr = "127.0.0.1:990".parse().unwrap();
        for text in [
            "",
            "(",
            ")(",
            "(1,2,3)",
            "(127,0,0,1,0,21)",
            "(a,b,c,d,e,f)",
        ] {
            assert!(passive_port(text, control).is_err(), "{text}");
        }
        assert_eq!(passive_port("Ok (127,0,0,1,4,1).", control), Ok(1025));
        assert_eq!(parse_list("-\r\n- - -\r\nñ\r\n").files, []);
        let many: String = (0..MAX_LISTED + 3)
            .map(|i| format!("-rw-r--r-- 1 f f 1 Dec 17 10:00 {i}.3mf\r\n"))
            .collect();
        let found = parse_list(&many);
        assert_eq!((found.files.len(), found.skipped), (MAX_LISTED, 3));
    }
}
