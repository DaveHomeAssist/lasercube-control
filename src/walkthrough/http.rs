//! Minimal blocking HTTP client for the local operator API.
//!
//! Sends the same Host / Origin / JSON headers the operator UI sends, so the
//! server's `check_request()` guard stays unchanged.

use serde_json::Value;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// How long one heartbeat may take before it is sent again (connect, write
/// and read each). A heartbeat answers in about a millisecond on loopback.
const HEARTBEAT_TRY: Duration = Duration::from_millis(300);
/// Heartbeat attempts per beat; together they stay under the 1.23 s watchdog.
const HEARTBEAT_TRIES: usize = 3;

#[derive(Clone)]
pub struct Api {
    port: u16,
    /// Wall clock (Unix ms) just before the last heartbeat was sent.
    last_heartbeat_ms: Arc<AtomicU64>,
}

/// Read one response. Windows can return WSAECONNRESET after `Connection: close`
/// even when the body already arrived, so a reset after a complete response is EOF.
fn read_http_response(stream: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if http_response_complete(&raw) {
            return Ok(raw);
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Ok(raw),
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof
                ) && (http_response_complete(&raw) || !raw.is_empty()) =>
            {
                return Ok(raw);
            }
            Err(e) => return Err(e),
        }
    }
}

fn http_response_complete(raw: &[u8]) -> bool {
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

pub fn unix_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Api {
    pub fn new(port: u16) -> Self {
        Api { port, last_heartbeat_ms: Arc::new(AtomicU64::new(0)) }
    }

    /// Unix ms of the last heartbeat this client sent (0 if none).
    pub fn last_heartbeat_ms(&self) -> u64 {
        self.last_heartbeat_ms.load(Ordering::SeqCst)
    }

    fn request(&self, method: &str, path: &str, body: Option<&Value>) -> Result<(u16, String), String> {
        self.request_within(method, path, body, Duration::from_secs(3))
    }

    fn request_within(&self, method: &str, path: &str, body: Option<&Value>, limit: Duration) -> Result<(u16, String), String> {
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = TcpStream::connect_timeout(&addr, limit).map_err(|e| format!("{method} {path}: {e}"))?;
        s.set_read_timeout(Some(limit)).ok();
        s.set_write_timeout(Some(limit)).ok();
        let host = format!("127.0.0.1:{}", self.port);
        let payload = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n");
        if method == "POST" {
            req.push_str(&format!(
                "Origin: http://{host}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
                payload.len()
            ));
        }
        req.push_str("\r\n");
        req.push_str(&payload);
        s.write_all(req.as_bytes()).map_err(|e| format!("{method} {path}: {e}"))?;
        let raw = read_http_response(&mut s).map_err(|e| format!("{method} {path}: {e}"))?;
        let text = String::from_utf8_lossy(&raw);
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let code = head
            .split_whitespace()
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or_else(|| format!("{method} {path}: bad response"))?;
        Ok((code, body.to_string()))
    }

    /// POST and return the parsed JSON body (most routes answer with the full state).
    pub fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        let (code, text) = self.request("POST", path, Some(body))?;
        if code != 200 {
            return Err(format!("POST {path} -> HTTP {code}: {}", text.trim()));
        }
        serde_json::from_str(&text).map_err(|e| format!("POST {path}: {e}"))
    }

    /// Import one file into the engine's media library and return the item.
    /// A large clip takes longer to read than any other call may take.
    pub fn import_media(&self, name: &str, data: &[u8]) -> Result<Value, String> {
        let body = serde_json::json!({ "action": "import", "files": [{ "name": name, "data": crate::clip::encode_base64(data) }] });
        let (code, text) = self.request_within("POST", "/api/media", Some(&body), Duration::from_secs(60))?;
        if code != 200 {
            return Err(format!("import {name} -> HTTP {code}: {}", text.trim()));
        }
        serde_json::from_str(&text).map_err(|e| format!("import {name}: {e}"))
    }

    pub fn state(&self) -> Result<Value, String> {
        let (code, text) = self.request("GET", "/api/state", None)?;
        if code != 200 {
            return Err(format!("GET /api/state -> HTTP {code}"));
        }
        serde_json::from_str(&text).map_err(|e| format!("GET /api/state: {e}"))
    }

    /// GET any JSON route, e.g. `/api/live`.
    pub fn get(&self, path: &str) -> Result<Value, String> {
        let (code, text) = self.request("GET", path, None)?;
        if code != 200 {
            return Err(format!("GET {path} -> HTTP {code}"));
        }
        serde_json::from_str(&text).map_err(|e| format!("GET {path}: {e}"))
    }

    /// One UI heartbeat. A heartbeat that does not get through within
    /// [`HEARTBEAT_TRY`] is sent again at once, on a new connection, up to
    /// [`HEARTBEAT_TRIES`] times. With the old 3 s limit one stuck connection
    /// on a loaded machine held the runner past the engine's 1.23 s watchdog
    /// while the runner itself was fine (macOS CI, 2026-12-18), and the run
    /// stopped. This changes nothing about the watchdog: the runner's own
    /// thread still has to be alive to send, and a runner that stops sending
    /// still disarms the engine on time.
    pub fn heartbeat(&self) {
        // `last_heartbeat_ms` is when the try that got an answer was sent; if
        // none did, it stays at the first try, as it always has. The watchdog
        // test measures its trip from this value.
        let body = Value::Object(Default::default());
        let first = unix_ms();
        self.last_heartbeat_ms.store(first, Ordering::SeqCst);
        for attempt in 0..HEARTBEAT_TRIES {
            let sent = if attempt == 0 { first } else { unix_ms() };
            if matches!(self.request_within("POST", "/api/heartbeat", Some(&body), HEARTBEAT_TRY), Ok((200, _))) {
                self.last_heartbeat_ms.store(sent, Ordering::SeqCst);
                return;
            }
        }
    }

    /// The walkthrough's safety stop is the full DISARM (T235: the console's
    /// Blackout now stays ARMED). It never needs headers (the server exempts
    /// it) and never fails loudly.
    pub fn blackout(&self) -> Result<Value, String> {
        self.post("/api/disarm", &Value::Object(Default::default()))
    }
}

/// Read a dotted path such as `usb.connected` out of a JSON value.
pub fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |cur, key| cur.get(key))
}
