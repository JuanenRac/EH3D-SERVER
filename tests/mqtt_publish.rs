// =============================================================================
// EH3D-SERVER - tests/mqtt_publish.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! The publisher of the state over MQTT against a broker in memory on this computer: off, on, a broker that refuses or drops the line, and off again.

mod common;

use std::io::Write;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::{Method, StatusCode};
use common::{admin, call, server_with, Server};
use eh3d_server::bambu_mqtt::{parse_publish, publish_packet, read_packet};
use eh3d_server::mqtt_publish;
use serde_json::{json, Value};

#[derive(Default)]
struct Seen {
    connections: AtomicUsize,
    refuse: AtomicBool,
    connects: Mutex<Vec<Vec<u8>>>,
    /// topic, payload, retained
    messages: Mutex<Vec<(String, String, bool)>>,
    others: Mutex<Vec<u8>>,
    line: Mutex<Option<TcpStream>>,
}

impl Seen {
    fn all(&self) -> Vec<(String, String, bool)> {
        self.messages.lock().unwrap().clone()
    }

    /// The last payload of a topic.
    fn last(&self, topic: &str) -> Option<String> {
        self.all()
            .into_iter()
            .rev()
            .find(|m| m.0 == topic)
            .map(|m| m.1)
    }
}

fn serve(mut line: TcpStream, seen: &Seen) {
    let Ok(connect) = read_packet(&mut line) else {
        return;
    };
    seen.connects.lock().unwrap().push(connect.body);
    seen.connections.fetch_add(1, Ordering::SeqCst);
    let code = if seen.refuse.load(Ordering::SeqCst) {
        5
    } else {
        0
    };
    if line.write_all(&[0x20, 0x02, 0x00, code]).is_err() || code != 0 {
        return;
    }
    *seen.line.lock().unwrap() = line.try_clone().ok();
    while let Ok(p) = read_packet(&mut line) {
        match p.kind {
            3 => {
                let m = parse_publish(&p).unwrap();
                seen.messages.lock().unwrap().push((
                    m.topic,
                    String::from_utf8_lossy(&m.payload).to_string(),
                    p.flags & 1 == 1,
                ));
            }
            12 => {
                // something the server did not ask for comes before the answer: it is thrown away
                let order = publish_packet("shop/eh3d/order", br#"{"stop":true}"#);
                let _ = line.write_all(&order);
                if line.write_all(&[0xD0, 0x00]).is_err() {
                    return;
                }
            }
            other => seen.others.lock().unwrap().push(other),
        }
    }
}

fn broker() -> (u16, Arc<Seen>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Seen::default());
    let kept = seen.clone();
    std::thread::spawn(move || {
        for line in listener.incoming().flatten() {
            let kept = kept.clone();
            std::thread::spawn(move || serve(line, &kept));
        }
    });
    (port, seen)
}

fn publishing_server(name: &str, port: u16) -> Server {
    let s = server_with(name, |cfg| {
        cfg.mqtt_host = "127.0.0.1".to_string();
        cfg.mqtt_port = port;
        cfg.mqtt_topic_prefix = "shop/eh3d".to_string();
        cfg.mqtt_interval_s = 2;
    });
    let _publisher = mqtt_publish::spawn(s.state.clone());
    s
}

fn turn(s: &Server, on: bool) {
    s.state
        .policy
        .change("mqtt_publish_enabled", &json!(on), true)
        .unwrap();
}

async fn until(what: &str, done: impl Fn() -> bool) {
    let end = Instant::now() + Duration::from_secs(30);
    while !done() {
        assert!(Instant::now() < end, "{what}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn parsed(text: Option<String>) -> Value {
    serde_json::from_str(&text.expect("a message")).expect("JSON")
}

async fn add_machine(s: &Server, token: &str) {
    let body = json!({"id": "bm", "name": "Secret Name Of Machine", "model": "ccd-mtc", "connection": {"kind": "demo"}});
    let (status, answer) = call(s, Method::POST, "/api/v1/machines", Some(token), Some(body)).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
}

#[tokio::test]
async fn nothing_is_sent_while_the_switch_is_off() {
    let (port, seen) = broker();
    let _s = publishing_server("mqtt-off", port);
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(seen.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn the_state_is_published_retained_with_a_last_will_and_taken_away_when_turned_off() {
    let (port, seen) = broker();
    let s = publishing_server("mqtt-on", port);
    let boss = admin(&s).await;
    add_machine(&s, &boss).await;
    turn(&s, true);
    until("the machine is published", || {
        seen.last("shop/eh3d/machines/bm").is_some()
    })
    .await;

    assert_eq!(
        parsed(seen.last("shop/eh3d/status")),
        json!({"schema": 1, "online": true})
    );
    assert_eq!(
        parsed(seen.last("shop/eh3d/server")),
        json!({"schema": 1, "version": env!("CARGO_PKG_VERSION"), "machines": 1,
            "jobs": {"ready": 0, "running": 0, "waiting_operator": 0}})
    );
    assert_eq!(
        parsed(seen.last("shop/eh3d/machines/bm")),
        json!({"schema": 1, "kind": "demo", "state": "idle", "progress_pct": 0})
    );
    assert!(seen.all().iter().all(|m| m.2), "everything is retained");
    assert!(seen.all().iter().all(|m| !m.1.contains("Secret")));
    // the opening packet: a last will that is retained, on the status topic
    let connect = seen.connects.lock().unwrap()[0].clone();
    assert_eq!(connect[7], 0x26);
    let text = String::from_utf8_lossy(&connect).to_string();
    assert!(text.contains("shop/eh3d/status") && text.contains(r#""online":false"#));
    // it only speaks: what the broker sends changes nothing and nothing is subscribed
    let count = seen.all().len();
    tokio::time::sleep(Duration::from_millis(2500)).await;
    assert_eq!(seen.all().len(), count, "only what changes is sent again");
    assert!(seen.others.lock().unwrap().is_empty());

    // a machine that is removed takes its topic away
    let (status, answer) = call(&s, Method::DELETE, "/api/v1/machines/bm", Some(&boss), None).await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    until("the topic of the machine is emptied", || {
        seen.last("shop/eh3d/machines/bm").as_deref() == Some("")
    })
    .await;

    turn(&s, false);
    until("the goodbye", || seen.others.lock().unwrap().contains(&14)).await;
    assert_eq!(
        parsed(seen.last("shop/eh3d/status")),
        json!({"schema": 1, "online": false})
    );
    assert_eq!(seen.last("shop/eh3d/server").as_deref(), Some(""));
}

#[tokio::test]
async fn a_broker_that_refuses_or_drops_the_line_is_tried_again_and_gets_everything() {
    let (port, seen) = broker();
    seen.refuse.store(true, Ordering::SeqCst);
    let s = publishing_server("mqtt-again", port);
    turn(&s, true);
    until("two refused tries", || {
        seen.connections.load(Ordering::SeqCst) >= 2
    })
    .await;
    assert!(
        seen.all().is_empty(),
        "nothing is sent to a broker that refuses"
    );
    seen.refuse.store(false, Ordering::SeqCst);
    until("the state", || seen.last("shop/eh3d/server").is_some()).await;

    let before = seen.connections.load(Ordering::SeqCst);
    seen.messages.lock().unwrap().clear();
    let line = seen.line.lock().unwrap().take().expect("a line");
    line.shutdown(Shutdown::Both).unwrap();
    until("a new connection with the whole state", || {
        seen.connections.load(Ordering::SeqCst) > before && seen.last("shop/eh3d/server").is_some()
    })
    .await;
    assert_eq!(
        parsed(seen.last("shop/eh3d/status")),
        json!({"schema": 1, "online": true})
    );
}

#[tokio::test]
async fn an_administrator_turns_it_on_with_the_confirmation_of_a_looser_value() {
    let s = server_with("mqtt-policy", |_| {});
    let boss = admin(&s).await;
    let ask = |confirm: bool| json!({"key": "mqtt_publish_enabled", "value": true, "confirm_weak": confirm, "account_password": "una-clave-larga"});
    let (status, answer) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(ask(false)),
    )
    .await;
    assert_eq!(status, StatusCode::CONFLICT, "{answer}");
    assert_eq!(answer["error"], "weak_confirm_required");
    let (status, answer) = call(
        &s,
        Method::PUT,
        "/api/v1/auth/policy",
        Some(&boss),
        Some(ask(true)),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{answer}");
    assert!(s.state.policy.get().mqtt_publish_enabled);
}

#[test]
fn the_settings_of_the_broker_are_checked() {
    let parse = eh3d_server::config::parse;
    let c = parse("").unwrap();
    assert!(!c.mqtt_publish_enabled && c.mqtt_host.is_empty() && !c.mqtt_tls);
    assert_eq!((c.mqtt_port, c.mqtt_interval_s), (1883, 10));
    let c = parse(
        "mqtt_host = broker.lan\nmqtt_port = 8883\nmqtt_tls = on\nmqtt_topic_prefix = shop/eh3d\n",
    )
    .unwrap();
    assert_eq!(
        (c.mqtt_host.as_str(), c.mqtt_port, c.mqtt_tls),
        ("broker.lan", 8883, true)
    );
    for bad in [
        "mqtt_host = a b",
        "mqtt_port = 0",
        "mqtt_interval_s = 1",
        "mqtt_topic_prefix = a/#",
        "mqtt_tls_fingerprint = xyz",
    ] {
        assert!(parse(bad).is_err(), "{bad}");
    }
}

#[tokio::test]
async fn the_machines_of_the_plugins_are_published_too() {
    let s = server_with("mqtt-plugins", |_| {});
    let boss = admin(&s).await;
    let (status, made) = call(
        &s,
        Method::POST,
        "/api/v1/work/machines",
        Some(&boss),
        Some(json!({"id": "cutter", "name": "cutter", "plugin": "laser", "settings": {}})),
    )
    .await;
    assert_eq!(status, StatusCode::CREATED, "{made}");
    let out = mqtt_publish::snapshot(&s.state);
    let machine: Value = serde_json::from_str(&out["machines/cutter"]).unwrap();
    assert_eq!(machine["kind"], "laser", "{machine}");
    assert_eq!(machine["state"], "idle", "{machine}");
}
