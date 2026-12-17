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
                    let _ = handle_connection(stream, &s);
                });
            }
            Err(e) => log::error!("Accept error: {e}"),
        }
    }
    Ok(())
}

fn handle_connection(mut stream: TcpStream, state: &AppState) -> std::io::Result<()> {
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
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let mut body = vec![0u8; content_length.min(65536)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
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
