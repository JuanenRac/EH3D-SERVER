// =============================================================================
// EH3D-SERVER - tests/fabrication.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The fabrication routes through the real router: the switch, the branches of an `.eh3d` file of the store, the package for a factory (signed by a key the server
//! never sees) and the return of a lot. The factory, the chips and the lots are made up in the test: nothing is built or programmed.

mod common;

use std::collections::BTreeMap;
use std::path::PathBuf;

use axum::http::{Method, StatusCode};
use base64::Engine as _;
use common::{admin, call, call_from, send, server, server_with, user, Reply, Server};
use eh3d_container::AtomicOptions;
use eh3d_project::export::{self, ExportOptions, Profile};
use eh3d_project::manufacture::{self, Lot, LotRecord, Unit};
use eh3d_project::{
    Ed25519Keyring, Ed25519Signer, NewProject, OpenOptions, Project, SaveOptions, SignatureStatus,
    Signer,
};
use serde_json::{json, Value};

const APP: &str = "studio";
const FILE: &str = "product.eh3d";

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

fn key() -> Ed25519Signer {
    Ed25519Signer::from_seed(&[7; 32])
}

/// A temporary folder of the test, removed when it is dropped.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("eh3d-fab-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn switch_on(s: &Server, boss: &str) {
    let (status, body) = call(
        s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(boss),
        Some(json!({"key": "fabrication_enabled", "value": true, "confirm_weak": true, "account_password": "una-clave-larga"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
}

/// A project of the store; the address of its fabrication routes.
async fn store_project(s: &Server, who: &str) -> String {
    let (status, body) = call(
        s,
        Method::POST,
        &format!("/api/v1/apps/{APP}/projects"),
        Some(who),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    format!(
        "/api/v1/apps/{APP}/projects/{}/fabrication",
        body["id"].as_str().unwrap()
    )
}

async fn create_file(s: &Server, who: &str, base: &str) -> Value {
    let (status, body) = call(
        s,
        Method::POST,
        &format!("{base}?file={FILE}"),
        Some(who),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{body}");
    body
}

async fn put_branch(
    s: &Server,
    who: &str,
    base: &str,
    branch: &str,
    tag: Option<&str>,
    body: Value,
) -> Reply {
    let tag = tag.map(|t| format!("\"{t}\""));
    let headers: Vec<(&str, &str)> = tag.iter().map(|t| ("if-match", t.as_str())).collect();
    send(
        s,
        Method::PUT,
        &format!("{base}/branches/{branch}?file={FILE}"),
        Some(who),
        &headers,
        Some(body.to_string().into_bytes()),
        Some("application/json"),
    )
    .await
}

fn code_branch() -> Value {
    json!({
        "record": {"schema": 1, "projects": [{"id": "fw", "name": "Firmware",
            "build": {"toolchain": [{"name": "gcc", "version": "13"}], "command": "make"}}]},
        "files": {"src/fw/main.c": b64(b"int main(void) { return 0; }\n")}
    })
}

#[tokio::test]
async fn everything_is_off_until_the_switch_is_on() {
    let s = server("fab-off");
    let boss = admin(&s).await;
    let base = store_project(&s, &boss).await;
    let (status, body) = call(
        &s,
        Method::GET,
        &format!("{base}?file={FILE}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "fabrication_off");
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{base}?file={FILE}"),
        Some(&boss),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{body}");
    switch_on(&s, &boss).await;
    create_file(&s, &boss, &base).await;
}

#[tokio::test]
async fn branches_are_written_and_read_with_the_tag_of_the_file() {
    let s = server_with("fab-branches", |c| c.fabrication_enabled = true);
    let boss = admin(&s).await;
    let viewer = user(&s, &boss, "eva", "viewer").await;
    let base = store_project(&s, &boss).await;

    let (status, _) = call(
        &s,
        Method::POST,
        &format!("{base}?file={FILE}"),
        Some(&viewer),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{base}?file=notes.txt"),
        Some(&boss),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(body["error"], "bad_fabrication_file");
    let made = create_file(&s, &boss, &base).await;
    let tag = made["tag"].as_str().unwrap().to_string();
    assert_eq!(made["branches"], json!([]));
    assert_eq!(made["profiles"].as_array().unwrap().len(), 5);
    let (status, body) = call(
        &s,
        Method::POST,
        &format!("{base}?file={FILE}"),
        Some(&boss),
        Some(json!({"name": "panel"})),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "fabrication_file_exists");

    let no_tag = put_branch(&s, &boss, &base, "code", None, code_branch()).await;
    assert_eq!(no_tag.error(), "precondition_required");
    let wrong = put_branch(&s, &boss, &base, "code", Some("00"), code_branch()).await;
    assert_eq!(wrong.error(), "precondition_failed");
    let done = put_branch(&s, &boss, &base, "code", Some(&tag), code_branch()).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());
    let view = done.json();
    let new_tag = view["tag"].as_str().unwrap().to_string();
    assert_ne!(new_tag, tag);
    assert_eq!(view["record"]["projects"][0]["id"], "fw");
    assert_eq!(done.header("etag"), format!("\"{new_tag}\""));

    let (status, body) = call(
        &s,
        Method::GET,
        &format!("{base}/branches/code?file={FILE}"),
        Some(&viewer),
        None,
    )
    .await;
    // a viewer of another person's project does not see it
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    let content = send(
        &s,
        Method::GET,
        &format!("{base}/branches/code/content?file={FILE}&name=src%2Ffw%2Fmain.c"),
        Some(&boss),
        &[],
        None,
        None,
    )
    .await;
    assert_eq!(content.bytes, b"int main(void) { return 0; }\n");

    // a private key never gets in, and the file stays as it was; the lines are put together
    // here so that no scanner takes this test for a key left in the repository
    let kind = "PRIVATE KEY";
    let pem = format!("-----BEGIN {kind}-----\nAAAA\n-----END {kind}-----\n");
    let key_file = put_branch(
        &s,
        &boss,
        &base,
        "code",
        Some(&new_tag),
        json!({"files": {"src/fw/id.pem": b64(pem.as_bytes())}}),
    )
    .await;
    assert_eq!(
        key_file.error(),
        "fabrication_refused",
        "{}",
        key_file.json()
    );
    let missing = put_branch(
        &s,
        &boss,
        &base,
        "code",
        Some(&new_tag),
        json!({"remove": ["src/fw/none.c"]}),
    )
    .await;
    assert_eq!(missing.error(), "unknown_file");
    let production = put_branch(&s, &boss, &base, "production", Some(&new_tag), json!({})).await;
    assert_eq!(production.error(), "production_by_import");
    let other = put_branch(&s, &boss, &base, "pcb", Some(&new_tag), json!({})).await;
    assert_eq!(other.error(), "unknown_fabrication_branch");

    let (status, over) = call(
        &s,
        Method::GET,
        &format!("{base}?file={FILE}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(over["tag"], new_tag);
    assert_eq!(over["branches"][0]["id"], "code");
    assert_eq!(over["branches"][0]["files"], 2);
    assert_eq!(over["branches"][0]["record"], true);
}

/// Prepares a package, signs it with the key of the test and gives the answer of `export/sign`.
async fn export_signed(s: &Server, who: &str, base: &str, body: Value) -> (Value, Reply) {
    let mut body = body;
    body["public_key"] = json!(hex::encode(key().public_key()));
    let (status, prepared) = call(
        s,
        Method::POST,
        &format!("{base}/export/prepare?file={FILE}"),
        Some(who),
        Some(body),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{prepared}");
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["to_sign"].as_str().unwrap())
        .unwrap();
    let signature = hex::encode(key().sign(&message));
    let reply = send(
        s,
        Method::POST,
        &format!("{base}/export/sign"),
        Some(who),
        &[],
        Some(
            json!({"export_id": prepared["export_id"], "signature": signature})
                .to_string()
                .into_bytes(),
        ),
        Some("application/json"),
    )
    .await;
    (prepared, reply)
}

fn open_bytes(folder: &Folder, name: &str, bytes: &[u8]) -> Project {
    let path = folder.0.join(name);
    std::fs::write(&path, bytes).unwrap();
    Project::open(&path, &OpenOptions::default()).unwrap()
}

#[tokio::test]
async fn a_package_leaves_signed_by_a_key_the_server_never_sees() {
    let folder = Folder::new("export");
    let s = server_with("fab-export", |c| c.fabrication_enabled = true);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "luis", "operator").await;
    let base = store_project(&s, &operator).await;
    let made = create_file(&s, &operator, &base).await;
    let tag = made["tag"].as_str().unwrap();
    let done = put_branch(&s, &operator, &base, "code", Some(tag), code_branch()).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());

    // the sources are for an administrator
    for body in [
        json!({"profile": "developer"}),
        json!({"profile": "ems", "mark": ["code"]}),
    ] {
        let (status, refused) = call(
            &s,
            Method::POST,
            &format!("{base}/export/plan?file={FILE}"),
            Some(&operator),
            Some(body),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
    }
    let (status, plan) = call(
        &s,
        Method::POST,
        &format!("{base}/export/plan?file={FILE}"),
        Some(&operator),
        Some(json!({"profile": "ems"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{plan}");
    assert_eq!(plan["left_out"], json!(["code"]));

    let (prepared, reply) = export_signed(&s, &operator, &base, json!({"profile": "ems"})).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.json());
    assert!(reply
        .header("content-disposition")
        .contains("product-ems.eh3d"));
    let package = open_bytes(&folder, "ems.eh3d", &reply.bytes);
    let mut keys = Ed25519Keyring::new();
    keys.add(&key().public_key()).unwrap();
    assert!(matches!(
        package.project_signature(Some(&keys)),
        SignatureStatus::Valid(_)
    ));
    assert!(package.branch("code").is_none());
    assert!(package.branch("common").is_some());
    // used once
    let (status, again) = call(
        &s,
        Method::POST,
        &format!("{base}/export/sign"),
        Some(&operator),
        Some(json!({"export_id": prepared["export_id"], "signature": "0".repeat(128)})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{again}");

    // a wrong signature gives nothing and the package waits for the right one; nobody else may sign it
    let mut body = json!({"profile": "developer", "encrypt": {"code": "a-long-password-1"}});
    body["public_key"] = json!(hex::encode(key().public_key()));
    let prepare = format!("{base}/export/prepare?file={FILE}");
    // the passwords of the branches are not taken from another computer over plain HTTP
    let https = [("x-forwarded-proto", "https")];
    for (peer, headers) in [("192.168.1.20", &https[..]), ("192.168.1.20", &[][..])] {
        let (status, refused) = call_from(&s, peer, headers, &prepare, &boss, body.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{refused}");
        assert_eq!(refused["error"], "https_required_for_passwords");
    }
    let (status, prepared) = call_from(&s, "127.0.0.1", &https, &prepare, &boss, body).await;
    assert_eq!(status, StatusCode::OK, "{prepared}");
    let sign = format!("{base}/export/sign");
    let id = prepared["export_id"].clone();
    let (status, bad) = call(
        &s,
        Method::POST,
        &sign,
        Some(&boss),
        Some(json!({"export_id": id, "signature": "0".repeat(128)})),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(bad["error"], "bad_fabrication_signature");
    let message = base64::engine::general_purpose::STANDARD
        .decode(prepared["to_sign"].as_str().unwrap())
        .unwrap();
    let signature = hex::encode(key().sign(&message));
    let (status, other) = call(
        &s,
        Method::POST,
        &sign,
        Some(&operator),
        Some(json!({"export_id": id, "signature": signature})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{other}");
    let right = send(
        &s,
        Method::POST,
        &sign,
        Some(&boss),
        &[],
        Some(
            json!({"export_id": id, "signature": signature})
                .to_string()
                .into_bytes(),
        ),
        Some("application/json"),
    )
    .await;
    assert_eq!(right.status, StatusCode::OK, "{}", right.json());
    let package = open_bytes(&folder, "developer.eh3d", &right.bytes);
    assert!(package.branch("code").unwrap().is_encrypted());
    assert!(matches!(
        package.project_signature(Some(&keys)),
        SignatureStatus::Valid(_)
    ));

    // a short password is refused
    let (status, short) = call_from(
        &s,
        "127.0.0.1",
        &[],
        &format!("{base}/export/prepare?file={FILE}"),
        &boss,
        json!({"profile": "developer", "public_key": hex::encode(key().public_key()), "encrypt": {"code": "short"}}),
    )
    .await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{short}");
}

/// The file a factory returns: a lot of one unit for the project `project_id`, in a package of the profile `return`.
fn factory_return(folder: &Folder, name: &str, project_id: &str, result: &str) -> Vec<u8> {
    let source = folder.0.join(format!("{name}-factory.eh3d"));
    let project = Project::create(
        &source,
        NewProject {
            id: project_id.to_string(),
            name: "panel".into(),
            units: "millimetres".into(),
            created: None,
        },
        &OpenOptions::default(),
        &AtomicOptions::default(),
    )
    .unwrap();
    let lot = Lot {
        record: LotRecord {
            schema: 1,
            lot: "l1".into(),
            project_id: project_id.to_string(),
            quantity: 1,
            ..LotRecord::default()
        },
        units: vec![Unit {
            serial: "S1".into(),
            result: result.into(),
            ..Unit::default()
        }],
        issues: Vec::new(),
    };
    let lots = BTreeMap::from([("l1".to_string(), lot.to_files().unwrap())]);
    let mut project =
        manufacture::write_lots(project, lots, false, None, "1.0.0", &SaveOptions::default())
            .unwrap();
    let options = ExportOptions::new(Profile::of_suite("return").unwrap());
    let package = export::plan(&mut project, &options).unwrap();
    let out = folder.0.join(format!("{name}.eh3d"));
    package
        .write(project, &out, &key(), false, &AtomicOptions::default())
        .unwrap();
    std::fs::read(out).unwrap()
}

async fn post_return(s: &Server, who: &str, path: &str, tag: Option<&str>, bytes: &[u8]) -> Reply {
    let tag = tag.map(|t| format!("\"{t}\""));
    let headers: Vec<(&str, &str)> = tag.iter().map(|t| ("if-match", t.as_str())).collect();
    send(
        s,
        Method::POST,
        path,
        Some(who),
        &headers,
        Some(bytes.to_vec()),
        Some("application/octet-stream"),
    )
    .await
}

#[tokio::test]
async fn a_lot_comes_back_and_never_from_another_project() {
    let folder = Folder::new("results");
    let s = server_with("fab-results", |c| c.fabrication_enabled = true);
    let boss = admin(&s).await;
    let base = store_project(&s, &boss).await;
    let made = create_file(&s, &boss, &base).await;
    let id = made["project_id"].as_str().unwrap();
    let mut tag = made["tag"].as_str().unwrap().to_string();
    let factory = hex::encode(key().public_key());
    let import = format!("{base}/results?file={FILE}&pubkey={factory}");
    let inspect = format!("{base}/results/inspect?file={FILE}&pubkey={factory}");

    let foreign = factory_return(
        &folder,
        "foreign",
        "0190a000-0000-7000-8000-000000000001",
        "pass",
    );
    for path in [&inspect, &import, &format!("{import}&replace=true")] {
        let reply = post_return(&s, &boss, path, Some(&tag), &foreign).await;
        assert_eq!(reply.error(), "fabrication_other_project", "{path}");
    }

    let first = factory_return(&folder, "first", id, "pass");
    let seen = post_return(&s, &boss, &inspect, None, &first).await;
    assert_eq!(seen.status, StatusCode::OK, "{}", seen.json());
    assert_eq!(seen.json()["lots"][0]["units"], 1);
    assert_eq!(seen.json()["lots"][0]["failed"], 0);
    let done = post_return(&s, &boss, &import, Some(&tag), &first).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());
    assert_eq!(done.json()["imported"], 1);
    tag = done.json()["tag"].as_str().unwrap().to_string();
    let again = post_return(&s, &boss, &import, Some(&tag), &first).await;
    assert_eq!(again.json()["imported"], 0, "{}", again.json());
    assert_eq!(again.json()["tag"], tag);

    let changed = factory_return(&folder, "changed", id, "fail");
    let conflict = post_return(&s, &boss, &import, Some(&tag), &changed).await;
    assert_eq!(conflict.error(), "fabrication_lot_conflict");
    let replaced = post_return(
        &s,
        &boss,
        &format!("{import}&replace=true"),
        Some(&tag),
        &changed,
    )
    .await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.json());

    let (status, production) = call(
        &s,
        Method::GET,
        &format!("{base}/branches/production?file={FILE}"),
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(production["lots"]["l1"]["units"][0]["result"], "fail");

    let not_a_file = post_return(&s, &boss, &inspect, None, b"not a project").await;
    assert_eq!(not_a_file.error(), "fabrication_refused");
}

#[tokio::test]
async fn a_return_nobody_stands_behind_is_refused() {
    let folder = Folder::new("unsigned");
    let s = server_with("fab-unsigned", |c| c.fabrication_enabled = true);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "luis", "operator").await;
    let base = store_project(&s, &boss).await;
    let made = create_file(&s, &boss, &base).await;
    let id = made["project_id"].as_str().unwrap();
    let tag = made["tag"].as_str().unwrap().to_string();
    let import = format!("{base}/results?file={FILE}");
    let inspect = format!("{base}/results/inspect?file={FILE}");
    let bytes = factory_return(&folder, "unsigned", id, "pass");

    // without the key of the factory, and with another key, nothing is taken
    let other = hex::encode(Ed25519Signer::from_seed(&[9; 32]).public_key());
    for path in [
        inspect.clone(),
        import.clone(),
        format!("{inspect}&pubkey={other}"),
        format!("{import}&pubkey={other}"),
        format!("{import}&accept_unsigned=false"),
    ] {
        let reply = post_return(&s, &boss, &path, Some(&tag), &bytes).await;
        assert_eq!(reply.error(), "fabrication_results_unverified", "{path}");
    }

    let asked = format!("{import}&accept_unsigned=true");
    let refused = post_return(&s, &operator, &asked, Some(&tag), &bytes).await;
    assert_eq!(refused.error(), "forbidden");

    let done = post_return(&s, &boss, &asked, Some(&tag), &bytes).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());
    assert_eq!(done.json()["verified"], false);
    assert_eq!(done.json()["imported"], 1);
    let (_, audit) = call(
        &s,
        Method::GET,
        "/api/v1/audit?event=fabrication_unsigned_accepted",
        Some(&boss),
        None,
    )
    .await;
    assert_eq!(audit["lines"][0]["who"], "juan", "{audit}");
}

#[tokio::test]
async fn a_file_with_sources_is_downloaded_by_an_administrator_only() {
    let s = server_with("fab-sources", |c| c.fabrication_enabled = true);
    let boss = admin(&s).await;
    let operator = user(&s, &boss, "luis", "operator").await;
    let base = store_project(&s, &operator).await;
    let project = base.strip_suffix("/fabrication").unwrap();
    let download = format!("{project}/files/content?name={FILE}");
    let made = create_file(&s, &operator, &base).await;
    let tag = made["tag"].as_str().unwrap();
    let get = |path: String, who: String| {
        let s = &s;
        async move { send(s, Method::GET, &path, Some(&who), &[], None, None).await }
    };
    // no sources yet: the file is whoever's who sees the project
    let plain = get(download.clone(), operator.clone()).await;
    assert_eq!(plain.status, StatusCode::OK, "{}", plain.json());

    let done = put_branch(&s, &operator, &base, "code", Some(tag), code_branch()).await;
    assert_eq!(done.status, StatusCode::OK, "{}", done.json());
    for path in [
        download.clone(),
        format!("{project}/export"),
        format!("{base}/branches/code/content?file={FILE}&name=src%2Ffw%2Fmain.c"),
    ] {
        let refused = get(path.clone(), operator.clone()).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{path}");
        assert_eq!(refused.error(), "sources_admin_only", "{path}");
    }
    let whole = get(download.clone(), boss.clone()).await;
    assert_eq!(whole.status, StatusCode::OK, "{}", whole.json());
    // the version from before the sources stays open
    let first = get(format!("{download}&version=1"), operator.clone()).await;
    assert_eq!(first.status, StatusCode::OK, "{}", first.json());
}
