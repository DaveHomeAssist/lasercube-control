//! A tiny blocking HTTP/1.1 client for the loopback engine. No async runtime,
//! no extra crates. The shell may only say a few things to the engine
//! (docs/plans/native-shell-plan.md, 4.3), so this module exposes exactly
//! those calls and nothing generic: GET /api/state and the CSRF-exempt hard
//! POST /api/disarm (T235: the console's /api/blackout now stays ARMED, so
//! the shell's stop is the full disarm). It never sends /api/heartbeat, /api/arm,
//! /api/laser_on, /api/blank or /api/usb/connect.

use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

/// The only POST paths this shell may send.
pub const ALLOWED_POSTS: &[&str] = &["/api/disarm"];

/// Paths the shell must never send (checked by a test over every source file).
#[cfg_attr(not(test), allow(dead_code))] // used by the source scan test
pub const FORBIDDEN_PATHS: &[&str] = &[
    "/api/heartbeat",
    "/api/arm",
    "/api/laser_on",
    "/api/blank",
    "/api/usb/connect",
    "/api/unlock",
];

#[derive(Debug)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

fn request(
    port: u16,
    host_header: &str,
    method: &str,
    path: &str,
    body: Option<&str>,
    timeout: Duration,
) -> io::Result<Response> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, timeout)?;
    stream.set_read_timeout(Some(timeout))?;
    stream.set_write_timeout(Some(timeout))?;
    let body = body.unwrap_or("");
    let mut req =
        format!("{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nConnection: close\r\n");
    if method == "POST" {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    req.push_str("\r\n");
    req.push_str(body);
    stream.write_all(req.as_bytes())?;
    stream.flush()?;
    let mut raw = Vec::new();
    match stream.read_to_end(&mut raw) {
        Ok(_) => {}
        // A server that closed after a complete response is fine.
        Err(e) if !raw.is_empty() && e.kind() != io::ErrorKind::WouldBlock => {}
        Err(e) => return Err(e),
    }
    parse_response(&raw)
}

pub fn parse_response(raw: &[u8]) -> io::Result<Response> {
    let text = String::from_utf8_lossy(raw);
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no HTTP header end"))?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad HTTP status line"))?;
    Ok(Response {
        status,
        body: body.to_string(),
    })
}

fn host(port: u16) -> String {
    format!("127.0.0.1:{port}")
}

/// `GET /api/state` with the Host the engine's guard accepts.
pub fn get_state(port: u16, timeout: Duration) -> io::Result<Response> {
    request(port, &host(port), "GET", "/api/state", None, timeout)
}

/// `GET /api/state` with a foreign Host header (self-test: the guard must 403).
pub fn get_state_with_host(
    port: u16,
    host_header: &str,
    timeout: Duration,
) -> io::Result<Response> {
    request(port, host_header, "GET", "/api/state", None, timeout)
}

/// `GET /report`, the recovery page that must load even when the console does not.
pub fn get_report(port: u16, timeout: Duration) -> io::Result<Response> {
    request(port, &host(port), "GET", "/report", None, timeout)
}

/// Full stop: hard blackout and DISARM, `SET_OUTPUT(0)`, abort a burn. Exempt from the
/// Origin check on purpose, so it works even when the page is frozen. Never
/// the soft `/api/blank`.
pub fn post_disarm(port: u16, timeout: Duration) -> io::Result<Response> {
    post(port, "/api/disarm", timeout)
}

fn post(port: u16, path: &str, timeout: Duration) -> io::Result<Response> {
    assert!(ALLOWED_POSTS.contains(&path), "shell may not POST {path}");
    request(port, &host(port), "POST", path, Some("{}"), timeout)
}

/// True if something answers HTTP on the port at all.
pub fn port_answers(port: u16) -> bool {
    get_state(port, Duration::from_millis(400)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_a_status_line_and_body() {
        let r =
            parse_response(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"a\":1}")
                .unwrap();
        assert_eq!(r.status, 200);
        assert_eq!(r.body, "{\"a\":1}");
        assert!(parse_response(b"garbage").is_err());
    }

    #[test]
    #[should_panic(expected = "shell may not POST")]
    fn only_disarm_may_be_posted() {
        let _ = post(1, "/api/arm", Duration::from_millis(10));
    }

    #[test]
    fn no_source_file_names_a_forbidden_engine_route() {
        let sources = [
            ("main.rs", include_str!("main.rs")),
            ("engine.rs", include_str!("engine.rs")),
            ("policy.rs", include_str!("policy.rs")),
            ("gui.rs", include_str!("gui.rs")),
            ("gui/mode.rs", include_str!("gui/mode.rs")),
            ("save.rs", include_str!("save.rs")),
            ("session_end.rs", include_str!("session_end.rs")),
        ];
        for (name, src) in sources {
            for bad in FORBIDDEN_PATHS {
                assert!(
                    !src.contains(&format!("\"{bad}\"")) && !src.contains(&format!("\"{bad}?")),
                    "{name} names forbidden route {bad}"
                );
            }
        }
    }
}
