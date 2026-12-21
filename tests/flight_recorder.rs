//! Flight recorder and bug-report HTTP API on a simulator AppState.
//! Never uses --allow-usb.

use lasercube_control::flight::{FlightRecorder, MAX_REPORTS};
use lasercube_control::live::NoCamera;
use lasercube_control::server::{serve_http, AppState};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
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
    let buf = read_http_response(&mut stream);
    let status = buf.split_whitespace().nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let body = buf.split("\r\n\r\n").nth(1).unwrap_or("").to_string();
    (status, body)
}

/// Read one HTTP response. Windows can raise WSAECONNRESET after the server
/// sends `Connection: close` and drops the socket, even when the body already
/// arrived, so a reset after bytes is treated as EOF. Prefer Content-Length
/// so the client does not have to wait for the close.
fn read_http_response(stream: &mut TcpStream) -> String {
    stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if response_complete(&raw) {
            break;
        }
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof
                ) =>
            {
                if raw.is_empty() {
                    panic!("HTTP read failed before any response bytes: {e}");
                }
                break;
            }
            Err(e) => panic!("HTTP read failed: {e}"),
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

fn response_complete(raw: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(raw) else {
        return false;
    };
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let Some(len) = head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.eq_ignore_ascii_case("content-length")
            .then(|| value.trim().parse::<usize>().ok())
            .flatten()
    }) else {
        return false;
    };
    body.len() >= len
}

fn freeze(port: u16) -> String {
    let (st, body) = request(port, "POST", "/api/flight/draft", Some(r#"{"reason":"operator report"}"#));
    assert_eq!(st, 200, "{body}");
    let v: Value = serde_json::from_str(&body).unwrap();
    v["token"].as_str().unwrap().to_string()
}

#[test]
fn report_page_and_api_work_without_the_console() {
    let (port, _dir, _state) = start();
    let (st, html) = request(port, "GET", "/report", None);
    assert_eq!(st, 200);
    assert!(html.contains("Laser Live report"));
    assert!(html.contains("Nothing is uploaded"));
    assert!(!html.contains("btnReportBlackout"));
    assert!(!html.contains("Blackout"));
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
    let buf = read_http_response(&mut stream);
    assert!(buf.starts_with("HTTP/1.1 403"), "{buf}");
}

#[test]
fn save_pin_sent_and_support_round_trip() {
    let (port, dir, _state) = start();
    let (st, body) = request(
        port,
        "POST",
        "/api/flight/physical",
        Some(r#"{"source":"operator","observation":"no_beam","note":"no beam on the wall"}"#),
    );
    assert_eq!(st, 200, "{body}");
    let phys: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(phys["source"], "operator");
    assert_eq!(phys["observation"], "no_beam");
    assert!(phys["timestamp_unix_ms"].as_u64().is_some());
    assert!(phys["age_ms"].as_u64().is_some());

    let token = freeze(port);
    let payload = format!(
        r#"{{"title":"Preview froze","description":"Scope stopped updating","expected":"Preview follows the cue","impact":"major","snapshot_token":"{token}"}}"#
    );
    let (st, body) = request(port, "POST", "/api/report", Some(&payload));
    assert_eq!(st, 200, "{body}");
    let saved: Value = serde_json::from_str(&body).unwrap();
    let id = saved["id"].as_str().unwrap().to_string();
    assert!(id.starts_with("LL-BUG-"));
    assert!(id.contains("-BOOTH-"));
    assert_eq!(saved["physical"]["source"], "operator");
    assert_eq!(saved["redacted"], true);
    assert_eq!(saved["expected"], "Preview follows the cue");
    assert!(saved.get("include_show_payloads").is_none());
    assert!(dir.join(format!("{id}.json")).exists());

    let (st, _) = request(port, "POST", &format!("/api/reports/{id}/pin"), Some(r#"{"pinned":true}"#));
    assert_eq!(st, 200);
    let (st, _) = request(port, "POST", &format!("/api/reports/{id}/sent"), Some(r#"{"sent":true}"#));
    assert_eq!(st, 200);
    let (st, support) = request(port, "GET", &format!("/api/reports/{id}/support"), None);
    assert_eq!(st, 200);
    assert!(support.contains("LASER LIVE | BUG REPORT"));
    assert!(support.contains("Full diagnostic report available locally."));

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
    let incidents = state.flight.incidents();
    assert!(!incidents.is_empty());
    let fault_id = incidents.last().unwrap().id.clone();
    let (st, body) = request(
        port,
        "POST",
        "/api/flight/draft",
        Some(&format!(r#"{{"fault_snapshot_id":"{fault_id}"}}"#)),
    );
    assert_eq!(st, 200, "{body}");
    let draft: Value = serde_json::from_str(&body).unwrap();
    let token = draft["token"].as_str().unwrap();
    let (st, body) = request(
        port,
        "POST",
        "/api/report",
        Some(&format!(
            r#"{{"title":"After fault","description":"window expired","snapshot_token":"{token}"}}"#
        )),
    );
    assert_eq!(st, 200, "{body}");
    let saved: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(saved["snapshot"]["trigger"], "frontend");
}

#[test]
fn fifty_report_cap_keeps_pinned() {
    let dir = temp_dir("cap");
    let rec = FlightRecorder::new(dir, Some("booth".into()), true);
    let first = rec.save_report("keep", "d", None, None, false, false, json!({})).unwrap();
    rec.set_pinned(&first.id, true).unwrap();
    for i in 0..MAX_REPORTS {
        rec.save_report(&format!("n{i}"), "d", None, None, false, false, json!({})).unwrap();
    }
    let list = rec.list_reports();
    assert!(list.len() <= MAX_REPORTS);
    assert!(list.iter().any(|r| r.id == first.id && r.pinned));
}

#[test]
fn frozen_draft_http_survives_later_events() {
    let (port, _dir, state) = start();
    state.flight.try_push_event(lasercube_control::flight::FlightEvent {
        unix_ms: lasercube_control::flight::now_ms(),
        source: "engine".into(),
        kind: "action".into(),
        message: "before-open".into(),
        slider: None,
    });
    let token = freeze(port);
    state.flight.try_push_event(lasercube_control::flight::FlightEvent {
        unix_ms: lasercube_control::flight::now_ms(),
        source: "engine".into(),
        kind: "action".into(),
        message: "after-open".into(),
        slider: None,
    });
    let (st, body) = request(
        port,
        "POST",
        "/api/report",
        Some(&format!(
            r#"{{"title":"held","description":"open","snapshot_token":"{token}"}}"#
        )),
    );
    assert_eq!(st, 200, "{body}");
    let saved: Value = serde_json::from_str(&body).unwrap();
    let events = saved["snapshot"]["events"].as_array().unwrap();
    assert!(events.iter().any(|e| e["message"] == "before-open"));
    assert!(events.iter().all(|e| e["message"] != "after-open"));
}

#[test]
fn report_save_without_token_is_rejected() {
    let (port, _dir, _state) = start();
    let (st, body) = request(
        port,
        "POST",
        "/api/report",
        Some(r#"{"title":"no freeze","description":"should fail"}"#),
    );
    assert_eq!(st, 400, "{body}");
    assert!(body.contains("frozen") || body.contains("Report Bug"));
}
