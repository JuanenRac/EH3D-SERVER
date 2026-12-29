// =============================================================================
// EH3D-SERVER - tests/bambu_files.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The list and the download of the `.3mf` files of a Bambu Lab printer, through the real router and against a printer made by the test on this computer: the switches,
//! the roles, the certificate, and what an answer says when the printer does not give what was asked.
//!
//! The data here is made up. Nothing was read from a real printer.

#[path = "common/bambu_printer.rs"]
mod bambu_printer;
mod common;

use std::sync::OnceLock;

use axum::http::{Method, StatusCode};
use bambu_printer::{package, printer, Mode, Printer, CODE};
use common::{admin, call, send, server_with, user, Server};
use eh3d_server::bambu_source::ENV_PRINTERS_FILE;
use eh3d_server::config::ServerConfig;
use serde_json::{json, Value};

const SERIAL: &str = "TESTSERIAL0099";
const FILE: &str = "cube%20v2.gcode.3mf";

/// The printer and the private file that points at it, made once for the whole process: the environment is the process's.
fn fake() -> &'static Printer {
    static PRINTER: OnceLock<Printer> = OnceLock::new();
    PRINTER.get_or_init(|| {
        let printer = printer(Mode::Good);
        let entry = |fingerprint: Option<&str>| {
            let mut e = json!({"host": "127.0.0.1", "serial": SERIAL, "access_code": CODE});
            if let Some(f) = fingerprint {
                e["fingerprint"] = json!(f);
            }
            e
        };
        let book = json!({"printers": {
            "pinned": entry(Some(&printer.fingerprint)),
            "no-pin": entry(None),
            "other-pin": entry(Some(&"b".repeat(64))),
        }});
        let path = std::env::temp_dir().join(format!("eh3d-bambu-files-{}", std::process::id()));
        std::fs::write(&path, book.to_string()).unwrap();
        std::env::set_var(ENV_PRINTERS_FILE, &path);
        printer
    })
}

/// A server with every switch the files need on.
fn on(name: &str, change: impl FnOnce(&mut ServerConfig)) -> Server {
    let port = fake().port;
    server_with(name, |c| {
        c.bambu_read_enabled = true;
        c.bambu_lan_enabled = true;
        c.bambu_allow_files_read = true;
        c.bambu_files_port = port;
        change(c);
    })
}

async fn machine(s: &Server, boss: &str, id: &str) {
    let (status, body) = common::call_as_the_file(
        s,
        Method::POST,
        "/api/v1/work/machines",
        Some(boss),
        Some(json!({"id": id, "name": id, "plugin": "bambu", "settings": {"enabled": true, "source": "network"}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
}

async fn get(s: &Server, token: &str, path: &str) -> (StatusCode, Value) {
    let path = format!("/api/v1/work/machines/{path}");
    call(s, Method::GET, &path, Some(token), None).await
}

fn refused(answer: (StatusCode, Value), status: u16, code: &str) {
    assert_eq!(
        (answer.0.as_u16(), answer.1["error"].as_str()),
        (status, Some(code)),
        "{}",
        answer.1
    );
}

#[tokio::test]
async fn an_operator_lists_and_downloads_the_packages_of_a_pinned_printer() {
    let s = on("bambu-files-ok", |_| {});
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "oper1", "operator").await;
    machine(&s, &boss, "pinned").await;

    let (status, list) = get(&s, &operator, "pinned/bambu/files").await;
    assert_eq!(status, StatusCode::OK, "{list}");
    assert_eq!(
        list["files"],
        json!([{"name": "cube v2.gcode.3mf", "bytes": 40_000}])
    );
    assert_eq!(list["skipped"], 4);
    assert_eq!(list["max_bytes"], 100 * 1024 * 1024);

    let path = format!("/api/v1/work/machines/pinned/bambu/files/{FILE}");
    let reply = send(&s, Method::GET, &path, Some(&operator), &[], None, None).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.bytes, package(40_000));
    assert_eq!(reply.header("content-type"), "application/octet-stream");
    assert_eq!(reply.header("cache-control"), "no-store");
    assert_eq!(
        reply.header("content-disposition"),
        "attachment; filename=\"cube v2.gcode.3mf\""
    );

    refused(
        get(&s, &operator, "pinned/bambu/files/none.3mf").await,
        404,
        "bambu_file_not_found",
    );
    for name in ["a.gcode", "..%2Fa.3mf", "a%0D%0ADELE%20b.3mf"] {
        refused(
            get(&s, &operator, &format!("pinned/bambu/files/{name}")).await,
            422,
            "bad_plugin_request",
        );
    }
    // no command that writes, and none of the private data in an answer
    for command in fake().seen.lock().unwrap().iter() {
        let verb = command.split(' ').next().unwrap();
        assert!(
            ["USER", "PASS", "PBSZ", "PROT", "TYPE", "PASV", "LIST", "RETR", "QUIT"]
                .contains(&verb),
            "{verb}"
        );
    }
    let text = list.to_string();
    for private in [SERIAL, CODE, "127.0.0.1"] {
        assert!(!text.contains(private), "{private}");
    }
}

#[tokio::test]
async fn every_switch_and_the_role_have_to_say_yes() {
    let s = on("bambu-files-off", |c| c.bambu_allow_files_read = false);
    let boss = admin(&s).await;
    machine(&s, &boss, "pinned").await;
    refused(
        get(&s, &boss, "pinned/bambu/files").await,
        409,
        "bambu_files_off",
    );
    refused(
        get(&s, &boss, &format!("pinned/bambu/files/{FILE}")).await,
        409,
        "bambu_files_off",
    );

    let s = on("bambu-files-no-read", |c| c.bambu_read_enabled = false);
    let boss = admin(&s).await;
    machine(&s, &boss, "pinned").await;
    refused(
        get(&s, &boss, "pinned/bambu/files").await,
        409,
        "bambu_files_off",
    );

    let s = on("bambu-files-no-lan", |c| c.bambu_lan_enabled = false);
    let boss = admin(&s).await;
    machine(&s, &boss, "pinned").await;
    refused(
        get(&s, &boss, "pinned/bambu/files").await,
        409,
        "bambu_lan_off",
    );

    let s = on("bambu-files-viewer", |_| {});
    let boss = admin(&s).await;
    let viewer = user(&s, &boss, "view1", "viewer").await;
    machine(&s, &boss, "pinned").await;
    refused(
        get(&s, &viewer, "pinned/bambu/files").await,
        403,
        "forbidden",
    );
    refused(
        get(&s, &viewer, &format!("pinned/bambu/files/{FILE}")).await,
        403,
        "forbidden",
    );
}

#[tokio::test]
async fn a_machine_with_no_known_certificate_or_with_another_one_is_refused() {
    let s = on("bambu-files-pin", |_| {});
    let boss = admin(&s).await;
    for id in ["no-pin", "other-pin", "no-entry"] {
        machine(&s, &boss, id).await;
        refused(
            get(&s, &boss, &format!("{id}/bambu/files")).await,
            502,
            "bambu_source",
        );
    }
}
