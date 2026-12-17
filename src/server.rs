//! Zero-dependency local HTTP operator server, watchdog, and USB frame feeder.

use crate::patterns::{generate_pattern, PatternKind};
use crate::safety::{is_lit, SafetyConfig, SafetyFilter, SafetyTelemetrySnapshot, SharedSafety};
use crate::usb_output::{UsbOutputManager, UsbStatusSnapshot};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INDEX_HTML: &str = include_str!("ui/index.html");
const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(1500);

pub struct AppState {
    pub safety: SharedSafety,
    pub allow_usb: bool,
    pub usb: Mutex<UsbOutputManager>,
    pub inner: Mutex<EngineInner>,
}

pub struct EngineInner {
    pub pattern: PatternKind,
    pub pps: u32,
    pub unlock_ready: bool,
    pub last_heartbeat: Instant,
    pub start_time: Instant,
    pub last_watchdog_trip: Option<String>,
}

impl AppState {
    pub fn new(allow_usb: bool) -> Arc<Self> {
        let now = Instant::now();
        let safety = SharedSafety::default();
        let usb = UsbOutputManager::new(allow_usb, safety.clone());
        Arc::new(Self {
            safety,
            allow_usb,
            usb: Mutex::new(usb),
            inner: Mutex::new(EngineInner {
                pattern: PatternKind::TestGrid,
                pps: 25_000,
                unlock_ready: false,
                last_heartbeat: now,
                start_time: now,
                last_watchdog_trip: None,
            }),
        })
    }

    pub fn disarm_all(&self, reason: Option<&str>) {
        self.safety.disarm();
        if let Ok(mut usb) = self.usb.lock() {
            usb.disarm();
        }
        let mut inner = self.inner.lock().unwrap();
        inner.unlock_ready = false;
        if let Some(r) = reason {
            inner.last_watchdog_trip = Some(r.to_string());
        }
    }
}

#[derive(Serialize)]
struct PreviewPoint {
    x: f32,
    y: f32,
    r: u8,
    g: u8,
    b: u8,
    lit: bool,
}

#[derive(Serialize)]
struct StateResponse {
    mode: &'static str,
    allow_usb: bool,
    usb: UsbStatusSnapshot,
    armed: bool,
    unlock_ready: bool,
    watchdog_ok: bool,
    last_watchdog_trip: Option<String>,
    pattern: PatternKind,
    pps: u32,
    safety: SafetyConfig,
    telemetry: SafetyTelemetrySnapshot,
    point_count: usize,
    est_fps: f32,
    preview: Vec<PreviewPoint>,
}

#[derive(Deserialize)]
struct ConfigUpdate {
    pattern: Option<PatternKind>,
    pps: Option<u32>,
    safety: Option<SafetyConfig>,
}

#[derive(Deserialize)]
struct UnlockUpdate {
    unlock: bool,
}

pub fn run_server(port: u16, allow_usb: bool) -> Result<(), Box<dyn std::error::Error>> {
    let state = AppState::new(allow_usb);

    if allow_usb {
        let mut usb = state.usb.lock().unwrap();
        if let Err(e) = usb.connect(25_000) {
            log::info!("USB not connected at startup ({e}); use Connect USB in the UI once plugged in");
        }
    }

    // Ctrl+C handler: always disarm and stop USB cleanly before exit.
    {
        let s = state.clone();
        let _ = ctrlc::set_handler(move || {
            log::warn!("Ctrl+C received — disarming and closing USB");
            s.disarm_all(Some("Ctrl+C shutdown"));
            if let Ok(mut usb) = s.usb.lock() {
                usb.disconnect();
            }
            std::process::exit(0);
        });
    }

    // Background 60 Hz frame feeder + safety watchdog thread.
    {
        let s = state.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(16));

            // 1. Check USB disconnect event -> force full disarm + clear unlock
            let usb_disconnected = s.usb.lock().unwrap().take_disconnect_event();
            if usb_disconnected {
                s.disarm_all(Some("USB disconnected — auto-disarmed"));
            }

            // 2. Check UI heartbeat watchdog while armed
            if s.safety.is_armed() {
                let expired = {
                    let inner = s.inner.lock().unwrap();
                    inner.last_heartbeat.elapsed() > WATCHDOG_TIMEOUT
                };
                if expired {
                    log::warn!("UI heartbeat watchdog expired (>1500ms) — auto-disarmed");
                    s.disarm_all(Some("Watchdog timeout (>1500ms without UI heartbeat)"));
                }
            }

            // 3. Feed latest frame to live USB session if connected
            if s.allow_usb {
                let (pattern, phase) = {
                    let inner = s.inner.lock().unwrap();
                    (
                        inner.pattern,
                        (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0,
                    )
                };
                let usb = s.usb.lock().unwrap();
                if usb.status().connected {
                    if s.safety.is_armed() {
                        usb.send_frame(generate_pattern(pattern, phase));
                    } else {
                        usb.send_frame(vec![]);
                    }
                }
            }
        });
    }

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)?;
    println!("lasercube-control operator UI running at http://{addr}");
    println!(
        "Mode: {} | Default state: DISARMED | Press Ctrl+C to stop",
        if allow_usb {
            "USB-ENABLED (explicit two-step arm required)"
        } else {
            "SIMULATOR-ONLY"
        }
    );

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let s = state.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &s, port);
                });
            }
            Err(e) => log::error!("Accept error: {e}"),
        }
    }
    Ok(())
}

/// The request headers the API guard needs.
#[derive(Default)]
struct RequestHeaders {
    host: Option<String>,
    origin: Option<String>,
    content_type: Option<String>,
}

/// Decide whether a request may reach the operator API.
///
/// Any web page open in the same browser can send requests to 127.0.0.1. Without
/// this guard, a page on another site could unlock, arm and heartbeat the laser
/// with plain `text/plain` POSTs (CSRF), and a DNS-rebinding page could do the same
/// under its own hostname. So every request must name this server in `Host`, and
/// every POST must also carry this server's `Origin` and a JSON `Content-Type`
/// (a cross-site page cannot send `application/json` without a CORS preflight,
/// which this server never approves).
///
/// The panic stop (`POST /api/disarm`) is always accepted: stopping output is the
/// safe direction, and it must never fail on a header detail.
fn check_request(
    method: &str,
    path: &str,
    headers: &RequestHeaders,
    port: u16,
) -> Result<(), (&'static str, &'static str)> {
    if method == "POST" && path == "/api/disarm" {
        return Ok(());
    }

    let local_hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    let host_ok = headers
        .host
        .as_deref()
        .is_some_and(|h| local_hosts.iter().any(|l| l.eq_ignore_ascii_case(h)));
    if !host_ok {
        return Err((
            "403 Forbidden",
            "Forbidden: the Host header must be 127.0.0.1 or localhost on this port",
        ));
    }

    if method == "POST" {
        let origin_ok = headers.origin.as_deref().is_some_and(|o| {
            local_hosts
                .iter()
                .any(|l| o.eq_ignore_ascii_case(&format!("http://{l}")))
        });
        if !origin_ok {
            return Err((
                "403 Forbidden",
                "Forbidden: POST requests must come from this operator UI (Origin)",
            ));
        }

        let is_json = headers.content_type.as_deref().is_some_and(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
        if !is_json {
            return Err((
                "415 Unsupported Media Type",
                "POST requests must use Content-Type: application/json",
            ));
        }
    }

    Ok(())
}

fn handle_connection(mut stream: TcpStream, state: &AppState, port: u16) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0];
    let path = parts[1];

    let mut content_length = 0usize;
    let mut headers = RequestHeaders::default();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("host") {
                headers.host = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("origin") {
                headers.origin = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("content-type") {
                headers.content_type = Some(v.to_string());
            }
        }
    }

    let mut body = vec![0u8; content_length.min(65536)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }

    if let Err((status, reason)) = check_request(method, path, &headers, port) {
        log::warn!(
            "Rejected {method} {path} (Host {:?}, Origin {:?}): {reason}",
            headers.host,
            headers.origin
        );
        return send_response(&mut stream, status, "text/plain; charset=utf-8", reason.as_bytes());
    }

    match (method, path) {
        ("GET", "/") => send_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            INDEX_HTML.as_bytes(),
        ),
        ("GET", "/api/state") => {
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/config") => {
            if let Ok(update) = serde_json::from_slice::<ConfigUpdate>(&body) {
                if let Some(cfg) = update.safety {
                    state.safety.set_config(cfg);
                }
                let mut inner = state.inner.lock().unwrap();
                if let Some(p) = update.pattern {
                    inner.pattern = p;
                }
                if let Some(pps) = update.pps {
                    let clamped = state.usb.lock().unwrap().set_pps(pps);
                    inner.pps = clamped;
                }
            }
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/unlock") => {
            if let Ok(req) = serde_json::from_slice::<UnlockUpdate>(&body) {
                let mut inner = state.inner.lock().unwrap();
                inner.unlock_ready = req.unlock;
                if !req.unlock {
                    drop(inner);
                    state.disarm_all(None);
                }
            }
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/arm") => {
            let can_arm = {
                let mut inner = state.inner.lock().unwrap();
                if inner.unlock_ready {
                    inner.last_heartbeat = Instant::now();
                    inner.last_watchdog_trip = None;
                    true
                } else {
                    false
                }
            };
            if can_arm {
                let usb_ok = state.usb.lock().unwrap().arm();
                match usb_ok {
                    Ok(()) => state.safety.set_armed(true),
                    Err(e) => state.disarm_all(Some(&e)),
                }
            }
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/disarm") => {
            state.disarm_all(None);
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/usb/connect") => {
            state.disarm_all(None);
            let pps = state.inner.lock().unwrap().pps;
            if let Err(e) = state.usb.lock().unwrap().connect(pps) {
                let mut inner = state.inner.lock().unwrap();
                inner.last_watchdog_trip = Some(e);
            }
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/usb/disconnect") => {
            state.disarm_all(None);
            state.usb.lock().unwrap().disconnect();
            let json = serde_json::to_vec(&build_state_response(state)).unwrap_or_default();
            send_response(&mut stream, "200 OK", "application/json", &json)
        }
        ("POST", "/api/heartbeat") => {
            {
                let mut inner = state.inner.lock().unwrap();
                inner.last_heartbeat = Instant::now();
            }
            let json = format!("{{\"armed\":{}}}", state.safety.is_armed());
            send_response(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        _ => send_response(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

fn build_state_response(state: &AppState) -> StateResponse {
    let (pattern, pps, unlock_ready, watchdog_ok, phase, last_watchdog_trip) = {
        let inner = state.inner.lock().unwrap();
        let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
        (
            inner.pattern,
            inner.pps,
            inner.unlock_ready,
            inner.last_heartbeat.elapsed() <= WATCHDOG_TIMEOUT,
            phase,
            inner.last_watchdog_trip.clone(),
        )
    };

    let usb = state.usb.lock().unwrap().status();

    let mut raw = generate_pattern(pattern, phase);
    let mut filter = SafetyFilter::new(state.safety.clone());
    filter.apply(&mut raw, pps);

    let point_count = raw.len().max(1);
    let est_fps = pps as f32 / point_count as f32;

    let preview = raw
        .iter()
        .map(|p| {
            let lit = is_lit(p);
            let dim = |c: u16| -> u8 {
                (((c as u32 * p.intensity as u32) / 65535) * 255 / 65535) as u8
            };
            PreviewPoint {
                x: p.x,
                y: p.y,
                r: if lit { dim(p.r) } else { 0 },
                g: if lit { dim(p.g) } else { 0 },
                b: if lit { dim(p.b) } else { 0 },
                lit,
            }
        })
        .collect();

    StateResponse {
        mode: if state.allow_usb && usb.connected {
            "usb-live"
        } else if state.allow_usb {
            "usb-idle"
        } else {
            "simulator"
        },
        allow_usb: state.allow_usb,
        usb,
        armed: state.safety.is_armed(),
        unlock_ready,
        watchdog_ok,
        last_watchdog_trip,
        pattern,
        pps,
        safety: state.safety.config(),
        telemetry: state.safety.telemetry(),
        point_count,
        est_fps,
        preview,
    }
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 8765;

    fn headers(host: Option<&str>, origin: Option<&str>, content_type: Option<&str>) -> RequestHeaders {
        RequestHeaders {
            host: host.map(str::to_string),
            origin: origin.map(str::to_string),
            content_type: content_type.map(str::to_string),
        }
    }

    fn ui_post() -> RequestHeaders {
        headers(
            Some("127.0.0.1:8765"),
            Some("http://127.0.0.1:8765"),
            Some("application/json"),
        )
    }

    #[test]
    fn operator_ui_posts_are_allowed() {
        for path in ["/api/config", "/api/unlock", "/api/arm", "/api/heartbeat", "/api/usb/connect"] {
            assert!(check_request("POST", path, &ui_post(), PORT).is_ok(), "{path}");
        }
        let localhost = headers(
            Some("localhost:8765"),
            Some("http://localhost:8765"),
            Some("application/json; charset=utf-8"),
        );
        assert!(check_request("POST", "/api/arm", &localhost, PORT).is_ok());
    }

    #[test]
    fn cross_site_posts_are_rejected() {
        let other_site = headers(
            Some("127.0.0.1:8765"),
            Some("https://example.com"),
            Some("text/plain"),
        );
        for path in ["/api/config", "/api/unlock", "/api/arm", "/api/heartbeat"] {
            let err = check_request("POST", path, &other_site, PORT).unwrap_err();
            assert_eq!(err.0, "403 Forbidden", "{path}");
        }
        let null_origin = headers(Some("127.0.0.1:8765"), Some("null"), Some("application/json"));
        assert!(check_request("POST", "/api/arm", &null_origin, PORT).is_err());
    }

    #[test]
    fn posts_without_origin_are_rejected() {
        let no_origin = headers(Some("127.0.0.1:8765"), None, Some("application/json"));
        assert_eq!(
            check_request("POST", "/api/unlock", &no_origin, PORT).unwrap_err().0,
            "403 Forbidden"
        );
    }

    #[test]
    fn non_json_posts_are_rejected() {
        let form = headers(
            Some("127.0.0.1:8765"),
            Some("http://127.0.0.1:8765"),
            Some("text/plain;charset=UTF-8"),
        );
        assert_eq!(
            check_request("POST", "/api/arm", &form, PORT).unwrap_err().0,
            "415 Unsupported Media Type"
        );
        let missing = headers(Some("127.0.0.1:8765"), Some("http://127.0.0.1:8765"), None);
        assert!(check_request("POST", "/api/arm", &missing, PORT).is_err());
    }

    #[test]
    fn dns_rebinding_hosts_are_rejected() {
        let rebound = headers(Some("evil.example:8765"), None, None);
        assert!(check_request("GET", "/api/state", &rebound, PORT).is_err());
        assert!(check_request("GET", "/", &rebound, PORT).is_err());
        let wrong_port = headers(Some("127.0.0.1:9999"), None, None);
        assert!(check_request("GET", "/api/state", &wrong_port, PORT).is_err());
        assert!(check_request("GET", "/api/state", &RequestHeaders::default(), PORT).is_err());
    }

    #[test]
    fn same_host_gets_are_allowed_without_origin() {
        let get = headers(Some("127.0.0.1:8765"), None, None);
        assert!(check_request("GET", "/", &get, PORT).is_ok());
        assert!(check_request("GET", "/api/state", &get, PORT).is_ok());
    }

    #[test]
    fn panic_stop_is_always_accepted() {
        let anything = headers(Some("evil.example"), Some("https://example.com"), Some("text/plain"));
        assert!(check_request("POST", "/api/disarm", &anything, PORT).is_ok());
        assert!(check_request("POST", "/api/disarm", &RequestHeaders::default(), PORT).is_ok());
    }
}
