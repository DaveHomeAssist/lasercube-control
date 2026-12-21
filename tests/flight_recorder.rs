//! Flight recorder and bug-report HTTP API on a simulator AppState.
//! Never uses --allow-usb.

use lasercube_control::flight::{FlightRecorder, MAX_REPORTS};
use lasercube_control::live::NoCamera;
use lasercube_control::server::{serve_http, AppState};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

fn temp_dir(name: &str) -> PathBuf {
    let p = std::env::temp_dir().join(format!(
        "lc-flight-it-{name}-{}-{}",
        std::process::id(),
        lasercube_control::flight::now_ms()
    ));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn start() -> (u16, PathBuf, Arc<AppState>) {
    let dir = temp_dir("http");
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.flight.configure(dir.clone(), Some("booth".into()), true);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let s = state.clone();
    thread::spawn(move || serve_http(listener, s, Arc::from([])));
    thread::sleep(Duration::from_millis(50));
    (port, dir, state)
}

fn request(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let payload = body.unwrap_or("");
    let req = if method == "POST" {
        format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
            payload.len()
        )
    } else {
        format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n")
    };
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    let status = buf.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = buf.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

#[test]
fn report_page_and_api_work_without_the_console() {
    let (port, _dir, _state) = start();
    let (st, html) = request(port, "GET", "/report", None);
    assert_eq!(st, 200);
    assert!(html.contains("Laser Live report"));
    assert!(html.contains("Nothing is uploaded"));
    let (st, body) = request(port, "GET", "/api/flight", None);
    assert_eq!(st, 200);
    let v: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(v["uploads"], false);
    assert_eq!(v["offline"], true);
}

#[test]
fn post_report_requires_origin_and_json() {
    let (port, _dir, _state) = start();
    let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let req = format!(
        "POST /api/report HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    );
    stream.write_all(req.as_bytes()).unwrap();
    let mut buf = String::new();
    stream.read_to_string(&mut buf).unwrap();
    assert!(buf.starts_with("HTTP/1.1 403"), "{buf}");
}

#[test]
fn save_pin_sent_and_support_round_trip() {
    let (port, dir, _state) = start();
    let (st, body) = request(
        port,
        "POST",
        "/api/flight/physical",
        Some(r#"{"source":"operator","observation":"no beam on the wall"}"#),
    );
    assert_eq!(st, 200, "{body}");
    let phys: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(phys["source"], "operator");
    assert_eq!(phys["observation"], "no beam on the wall");
    assert!(phys["timestamp_unix_ms"].as_u64().is_some());
    assert!(phys["age_ms"].as_u64().is_some());

    let (st, body) = request(
        port,
        "POST",
        "/api/report",
        Some(r#"{"title":"Preview froze","description":"Scope stopped updating"}"#),
    );
    assert_eq!(st, 200, "{body}");
    let saved: Value = serde_json::from_str(&body).unwrap();
    let id = saved["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("booth-"));
    assert_eq!(saved["physical"]["source"], "operator");
    assert_eq!(saved["redacted"], true);
    assert!(dir.join(format!("{id}.json")).exists());

    let (st, _) = request(port, "POST", &format!("/api/reports/{id}/pin"), Some(r#"{"pinned":true}"#));
    assert_eq!(st, 200);
    let (st, _) = request(port, "POST", &format!("/api/reports/{id}/sent"), Some(r#"{"sent":true}"#));
    assert_eq!(st, 200);
    let (st, support) = request(port, "GET", &format!("/api/reports/{id}/support"), None);
    assert_eq!(st, 200);
    assert!(support.contains("Laser Live bug report"));
    assert!(support.contains("Nothing was uploaded"));

    // Restart: a new recorder on the same folder reloads history.
    let rec = FlightRecorder::new(dir, Some("booth".into()), true);
    assert!(rec.list_reports().iter().any(|r| r.id == id && r.pinned && r.sent));
}

#[test]
fn frontend_event_queue_accepts_and_fault_snapshot_can_be_saved() {
    let (port, _dir, state) = start();
    for i in 0..6 {
        let (st, _) = request(
            port,
            "POST",
            "/api/flight/event",
            Some(&format!(r#"{{"kind":"error","message":"boom {i}","source":"ui"}}"#)),
        );
        assert_eq!(st, 200);
    }
    assert!(state.flight.fault_count() >= 1);
    let (st, body) = request(
        port,
        "POST",
        "/api/report",
        Some(r#"{"title":"After fault","description":"window expired","use_fault_snapshot":true}"#),
    );
    assert_eq!(st, 200, "{body}");
    let saved: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(saved["snapshot"]["trigger"], "frontend");
}

#[test]
fn fifty_report_cap_keeps_pinned() {
    let dir = temp_dir("cap");
    let rec = FlightRecorder::new(dir, Some("booth".into()), true);
    let first = rec.save_report("keep", "d", false, None, None, false, false, json!({})).unwrap();
    rec.set_pinned(&first.id, true).unwrap();
    for i in 0..MAX_REPORTS {
        rec.save_report(&format!("n{i}"), "d", false, None, None, false, false, json!({})).unwrap();
    }
    let list = rec.list_reports();
    assert!(list.len() <= MAX_REPORTS);
    assert!(list.iter().any(|r| r.id == first.id && r.pinned));
}
