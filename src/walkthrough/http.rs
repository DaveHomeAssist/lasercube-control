//! Minimal blocking HTTP client for the local operator API.
//!
//! Sends the same Host / Origin / JSON headers the operator UI sends, so the
//! server's `check_request()` guard stays unchanged.

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[derive(Clone)]
pub struct Api {
    port: u16,
    /// Wall clock (Unix ms) just before the last heartbeat was sent.
    last_heartbeat_ms: Arc<AtomicU64>,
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
        let addr = SocketAddr::from(([127, 0, 0, 1], self.port));
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| format!("{method} {path}: {e}"))?;
        s.set_read_timeout(Some(Duration::from_secs(3))).ok();
        s.set_write_timeout(Some(Duration::from_secs(3))).ok();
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
        let mut raw = Vec::new();
        s.read_to_end(&mut raw).map_err(|e| format!("{method} {path}: {e}"))?;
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

    pub fn heartbeat(&self) {
        self.last_heartbeat_ms.store(unix_ms(), Ordering::SeqCst);
        let _ = self.request("POST", "/api/heartbeat", Some(&Value::Object(Default::default())));
    }

    /// Blackout never needs headers (the server exempts it) and never fails loudly.
    pub fn blackout(&self) -> Result<Value, String> {
        self.post("/api/blackout", &Value::Object(Default::default()))
    }
}

/// Read a dotted path such as `usb.connected` out of a JSON value.
pub fn at<'a>(v: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(v, |cur, key| cur.get(key))
}
