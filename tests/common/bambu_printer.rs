// =============================================================================
// EH3D-SERVER - tests/common/bambu_printer.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The file service of a Bambu Lab printer as the tests make it, on this computer only: FTP over implicit TLS with a certificate made for the run. It is used by the
//! tests of `src/bambu_files.rs` and of `tests/bambu_files.rs`. All its data is made up.

// each of the two users takes only a part of it
#![allow(dead_code)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc, Mutex};
use std::thread;
use std::time::Duration;

use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use sha2::{Digest, Sha256};

/// The access code the printer takes.
pub const CODE: &str = "test-code";

/// How the printer made by the test misbehaves.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Good,
    /// Closes the data connection with no TLS goodbye.
    Abrupt,
    /// Points the data connection at another address.
    PasvElsewhere,
    /// Says the transfer was aborted at the end.
    Aborted,
    /// Says nothing after the greeting.
    Silent,
    /// Greets with a reply that never ends.
    Endless,
}

pub struct Printer {
    pub port: u16,
    pub fingerprint: String,
    /// The commands the control connections were given.
    pub seen: Arc<Mutex<Vec<String>>>,
}

pub fn package(n: usize) -> Vec<u8> {
    let mut v = b"PK\x03\x04".to_vec();
    v.resize(n, 7);
    v
}

fn listing() -> String {
    [
        "drwxr-xr-x 2 ftp ftp 4096 Dec 17 10:00 cache",
        "-rw-r--r-- 1 ftp ftp 40000 Dec 17 10:00 cube v2.gcode.3mf",
        "-rw-r--r-- 1 ftp ftp 4 Dec 17 10:00 old.gcode",
        "-rw-r--r-- 1 ftp ftp 5 Dec 17 10:00 ../evil.3mf",
        "lrwxrwxrwx 1 ftp ftp 3 Dec 17 10:00 link.3mf",
        "",
    ]
    .join("\r\n")
}

/// A printer on this computer: a control port and a data port with the same certificate.
pub fn printer(mode: Mode) -> Printer {
    let made = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let der = made.cert.der().clone();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(made.key_pair.serialize_der()));
    let fingerprint = hex::encode(Sha256::digest(der.as_ref()));
    let config = Arc::new(
        ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![der], key)
            .unwrap(),
    );
    let control = TcpListener::bind("127.0.0.1:0").unwrap();
    let data = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = control.local_addr().unwrap().port();
    let data_port = data.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let log = seen.clone();
    thread::spawn(move || {
        while let Ok((socket, _)) = control.accept() {
            let Ok(data) = data.try_clone() else { return };
            let (config, log) = (config.clone(), log.clone());
            thread::spawn(move || {
                let conn = ServerConnection::new(config.clone()).unwrap();
                let mut tls = StreamOwned::new(conn, socket);
                serve(mode, &mut tls, &data, data_port, &config, &log);
            });
        }
    });
    Printer {
        port,
        fingerprint,
        seen,
    }
}

fn line(tls: &mut StreamOwned<ServerConnection, TcpStream>) -> Option<String> {
    let mut text = Vec::new();
    let mut byte = [0u8; 1];
    while !text.ends_with(b"\r\n") {
        if tls.read(&mut byte).ok()? == 0 {
            return None;
        }
        text.push(byte[0]);
    }
    text.truncate(text.len() - 2);
    String::from_utf8(text).ok()
}

fn say(tls: &mut StreamOwned<ServerConnection, TcpStream>, text: &str) {
    let _ = tls.write_all(format!("{text}\r\n").as_bytes());
    let _ = tls.flush();
}

fn serve(
    mode: Mode,
    tls: &mut StreamOwned<ServerConnection, TcpStream>,
    data: &TcpListener,
    data_port: u16,
    config: &Arc<ServerConfig>,
    log: &Arc<Mutex<Vec<String>>>,
) {
    if mode == Mode::Endless {
        let _ = tls.write_all(b"220-hello\r\n");
        for _ in 0..100 {
            thread::sleep(Duration::from_millis(50));
            if tls
                .write_all(b"more\r\n")
                .and_then(|()| tls.flush())
                .is_err()
            {
                return;
            }
        }
        return;
    }
    say(tls, "220 Welcome");
    let (tx, rx) = mpsc::channel::<Vec<u8>>();
    let mut pending = Some(rx);
    let mut sender = None;
    while let Some(command) = line(tls) {
        log.lock().unwrap().push(command.clone());
        if mode == Mode::Silent {
            continue;
        }
        let (verb, arg) = command.split_once(' ').unwrap_or((&command, ""));
        match verb {
            "USER" => say(tls, "331 Password"),
            "PASS" if arg == CODE => say(tls, "230 In"),
            "PASS" => say(tls, &format!("530 Wrong {arg}")),
            "PBSZ" | "PROT" | "TYPE" => say(tls, "200 Ok"),
            "PASV" if mode == Mode::PasvElsewhere => say(tls, "227 Ok (10,0,0,9,156,64)"),
            "PASV" => {
                let (high, low) = (data_port / 256, data_port % 256);
                say(tls, &format!("227 Ok (127,0,0,1,{high},{low})"));
                // the data connection: taken, secured once there is something to send, and closed
                let rx = pending.take().expect("one transfer for a login");
                let data = data.try_clone().unwrap();
                let config = config.clone();
                sender = Some(thread::spawn(move || {
                    let Ok((socket, _)) = data.accept() else {
                        return;
                    };
                    let Ok(bytes) = rx.recv() else { return };
                    let conn = ServerConnection::new(config).unwrap();
                    let mut out = StreamOwned::new(conn, socket);
                    let _ = out.write_all(&bytes);
                    let _ = out.flush();
                    if mode != Mode::Abrupt {
                        out.conn.send_close_notify();
                        let _ = out.flush();
                    }
                }));
            }
            "LIST" | "RETR" => {
                let body = match (verb, arg) {
                    ("LIST", _) => Some(listing().into_bytes()),
                    (_, "cube v2.gcode.3mf") => Some(package(40_000)),
                    (_, "text.3mf") => Some(b"not a zip".to_vec()),
                    _ => None,
                };
                let Some(body) = body else {
                    say(tls, "550 No such file");
                    continue;
                };
                say(tls, "150 Here it comes");
                let _ = tx.send(body);
                if let Some(thread) = sender.take() {
                    let _ = thread.join();
                }
                say(
                    tls,
                    if mode == Mode::Aborted {
                        "426 Aborted"
                    } else {
                        "226 Done"
                    },
                );
            }
            "QUIT" => say(tls, "221 Bye"),
            _ => say(tls, "500 What"),
        }
    }
}
