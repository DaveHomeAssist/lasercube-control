//! Local HTTP operator API, UDP OSC receiver, safety watchdog, and 60 Hz frame feeder (v1).

use crate::burn::{BeamSpectrum, BurnConfig, BurnController, BurnSnapshot, BurnStatus};
use crate::cues::{default_cue_pads, CuePad};
use crate::osc::{decode_osc_packet, OscCommand};
use crate::patterns::{generate_pattern, PatternKind};
use crate::safety::{
    is_lit, OutputState, SafetyConfig, SafetyFilter, SafetyTelemetrySnapshot, SharedSafety,
};
use crate::svg_path::{
    build_framing_preview, compute_bounds, parse_svg_polylines, resample_constant_velocity,
    Polyline,
};
use crate::usb_output::{UsbOutputManager, UsbStatusSnapshot};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INDEX_HTML: &str = include_str!("ui/index.html");
const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(1500);
const DEFAULT_BURN_SVG: &str =
    r##"<svg><rect x="10" y="10" width="80" height="80" stroke="#0000ff"/><path d="M 20 50 L 80 50 M 50 20 L 50 80" stroke="#0000ff"/></svg>"##;

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMode {
    #[default]
    Show,
    Burn,
}

pub struct AppState {
    pub safety: SharedSafety,
    pub allow_usb: bool,
    pub osc_port: u16,
    pub usb: Mutex<UsbOutputManager>,
    pub inner: Mutex<EngineInner>,
}

pub struct EngineInner {
    pub op_mode: OperatorMode,
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pattern: PatternKind,
    pub pps: u32,
    pub burn: BurnController,
    pub burn_polylines: Vec<Polyline>,
    pub last_heartbeat: Instant,
    pub start_time: Instant,
    pub last_event: Option<String>,
    pub osc_listening: bool,
}

impl AppState {
    pub fn new(allow_usb: bool, osc_port: u16) -> Arc<Self> {
        let now = Instant::now();
        let safety = SharedSafety::default();
        let usb = UsbOutputManager::new(allow_usb, safety.clone());
        let burn_polylines = parse_svg_polylines(DEFAULT_BURN_SVG, 0.35).unwrap_or_default();
        Arc::new(Self {
            safety,
            allow_usb,
            osc_port,
            usb: Mutex::new(usb),
            inner: Mutex::new(EngineInner {
                op_mode: OperatorMode::Show,
                cues: default_cue_pads(),
                active_cue: 1,
                pattern: PatternKind::TestGrid,
                pps: 25_000,
                burn: BurnController::default(),
                burn_polylines,
                last_heartbeat: now,
                start_time: now,
                last_event: None,
                osc_listening: false,
            }),
        })
    }

    pub fn blackout(&self, reason: Option<&str>) {
        self.safety.disarm();
        if let Ok(mut usb) = self.usb.lock() {
            usb.disarm();
        }
        let mut inner = self.inner.lock().unwrap();
        if matches!(
            inner.burn.status,
            BurnStatus::Running | BurnStatus::FramingPreview | BurnStatus::Cooldown
        ) {
            inner.burn.abort();
        }
        if let Some(r) = reason {
            inner.last_event = Some(r.to_string());
        }
    }

    pub fn set_operator_mode(&self, mode: OperatorMode) {
        // Switching operator modes ALWAYS disarms first.
        self.blackout(Some(&format!("Switched to {:?} mode (auto-disarmed)", mode)));
        let mut inner = self.inner.lock().unwrap();
        inner.op_mode = mode;
        if mode == OperatorMode::Show {
            inner.burn.reset_idle();
        }
    }

    /// Step 2 of the two-step arm: ARMED -> LASER_ON.
    ///
    /// No-op unless the output is ARMED. If the USB layer refuses to arm (no
    /// device, device dropped, read-back fault), the whole system blacks out.
    pub fn laser_on(&self) {
        if self.safety.output_state() != OutputState::Armed {
            return;
        }
        {
            let mut inner = self.inner.lock().unwrap();
            inner.last_heartbeat = Instant::now();
            inner.last_event = None;
        }
        // Bind the result in its own statement so the USB mutex guard is
        // dropped before `blackout()`, which takes the same (non re-entrant)
        // lock. Matching directly on `self.usb.lock().unwrap().arm()` keeps the
        // guard alive through the match arms and deadlocks the arm handler,
        // the feeder/watchdog thread and every later blackout.
        let armed = self.usb.lock().unwrap().arm();
        match armed {
            Ok(()) => {
                // Only go live if nothing disarmed us while the USB arm ran
                // (watchdog, blackout, disconnect). Otherwise make sure the
                // hardware is put back to SET_OUTPUT(0).
                if !self
                    .safety
                    .transition(OutputState::Armed, OutputState::LaserOn)
                {
                    self.blackout(Some("LASER ON aborted: disarmed while arming"));
                }
            }
            Err(e) => self.blackout(Some(&e)),
        }
    }

    pub fn trigger_cue(&self, cue_id: usize) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(pat) = inner.cues.iter().find(|c| c.id == cue_id).map(|c| c.pattern) {
            inner.active_cue = cue_id;
            inner.pattern = pat;
        }
    }

    fn current_raw_frame(&self) -> (Vec<LaserPoint>, u32) {
        let inner = self.inner.lock().unwrap();
        let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
        let pps = inner.pps;

        let pts = match inner.op_mode {
            OperatorMode::Show => generate_pattern(inner.pattern, phase),
            OperatorMode::Burn => match inner.burn.status {
                BurnStatus::FramingPreview => compute_bounds(&inner.burn_polylines)
                    .map(|b| build_framing_preview(b, inner.burn.config.framing_power_cap))
                    .unwrap_or_else(|| vec![LaserPoint::blanked(0.0, 0.0)]),
                BurnStatus::Running => resample_constant_velocity(
                    &inner.burn_polylines,
                    pps,
                    inner.burn.config.speed_units_per_sec,
                    inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm,
                ),
                _ => vec![LaserPoint::blanked(0.0, 0.0)],
            },
        };
        (pts, pps)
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
    op_mode: OperatorMode,
    allow_usb: bool,
    usb: UsbStatusSnapshot,
    output_state: OutputState,
    armed: bool,
    watchdog_ok: bool,
    osc_port: u16,
    osc_listening: bool,
    last_event: Option<String>,
    cues: Vec<CuePad>,
    active_cue: usize,
    pattern: PatternKind,
    pps: u32,
    safety: SafetyConfig,
    telemetry: SafetyTelemetrySnapshot,
    burn: BurnSnapshot,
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
struct ModeUpdate {
    op_mode: OperatorMode,
}

#[derive(Deserialize)]
struct CueTrigger {
    id: usize,
}

#[derive(Deserialize)]
struct BurnUpdate {
    gate_confirmed: Option<bool>,
    action: Option<String>,
    config: Option<BurnConfig>,
    svg: Option<String>,
}

pub fn run_server(
    port: u16,
    osc_port: u16,
    allow_usb: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let state = AppState::new(allow_usb, osc_port);

    if allow_usb {
        let mut usb = state.usb.lock().unwrap();
        if let Err(e) = usb.connect(25_000) {
            log::info!("USB not connected at startup ({e}); use Connect USB in the UI");
        }
    }

    // Ctrl+C handler: blackout + clean USB disconnect.
    {
        let s = state.clone();
        let _ = ctrlc::set_handler(move || {
            log::warn!("Ctrl+C received — blackout & shutdown");
            s.blackout(Some("Ctrl+C shutdown"));
            if let Ok(mut usb) = s.usb.lock() {
                usb.disconnect();
            }
            std::process::exit(0);
        });
    }

    // UDP OSC receiver thread.
    {
        let s = state.clone();
        std::thread::spawn(move || {
            let bind_addr = format!("127.0.0.1:{osc_port}");
            match UdpSocket::bind(&bind_addr) {
                Ok(sock) => {
                    s.inner.lock().unwrap().osc_listening = true;
                    log::info!("OSC receiver listening on udp://{bind_addr}");
                    let mut buf = [0u8; 1024];
                    while let Ok((len, _)) = sock.recv_from(&mut buf) {
                        if let Some(cmd) = decode_osc_packet(&buf[..len]) {
                            match cmd {
                                OscCommand::Blackout => s.blackout(Some("OSC /lasercube/blackout")),
                                OscCommand::Cue(n) => s.trigger_cue(n),
                                OscCommand::Dimmer(d) => s.safety.set_dimmer(d),
                                OscCommand::Mode(m) => match m.as_str() {
                                    "burn" => s.set_operator_mode(OperatorMode::Burn),
                                    _ => s.set_operator_mode(OperatorMode::Show),
                                },
                            }
                        }
                    }
                }
                Err(e) => log::warn!("OSC bind failed on {bind_addr}: {e}"),
            }
        });
    }

    // Background 60 Hz frame feeder + safety & burn watchdog thread.
    {
        let s = state.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_millis(16));

            let disconnect_reason = s.usb.lock().unwrap().take_disconnect_reason();
            if let Some(reason) = disconnect_reason {
                s.usb.lock().unwrap().disconnect();
                s.blackout(Some(&reason));
            }

            if s.safety.is_armed() {
                let expired = {
                    let inner = s.inner.lock().unwrap();
                    inner.last_heartbeat.elapsed() > WATCHDOG_TIMEOUT
                };
                if expired {
                    log::warn!("UI heartbeat watchdog expired (>1500ms) — auto-blackout");
                    s.blackout(Some("Watchdog timeout (>1500ms without UI heartbeat)"));
                }
            }

            let burn_expired = s.inner.lock().unwrap().burn.check_watchdog_expired();
            if burn_expired {
                s.blackout(Some("Burn job watchdog expired — auto-blackout"));
            }

            if s.allow_usb {
                let (pts, _) = s.current_raw_frame();
                let usb = s.usb.lock().unwrap();
                if usb.status().connected {
                    if s.safety.is_laser_on() {
                        usb.send_frame(pts);
                    } else {
                        usb.send_frame(vec![]);
                    }
                }
            }
        });
    }

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)?;
    println!("lasercube-control v1 operator UI running at http://{addr}");
    println!(
        "Mode: {} | OSC: udp://127.0.0.1:{osc_port} | State: DISARMED",
        if allow_usb { "USB-ENABLED" } else { "SIMULATOR-ONLY" }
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
    if method == "POST" && (path == "/api/disarm" || path == "/api/blackout") {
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
    let (method, path) = (parts[0], parts[1]);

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

    let mut body = vec![0u8; content_length.min(262_144)];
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
        ("GET", "/") => send_response(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML.as_bytes()),
        ("GET", "/api/state") => send_json(&mut stream, &build_state_response(state)),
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
                    inner.pps = state.usb.lock().unwrap().set_pps(pps);
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/mode") => {
            if let Ok(req) = serde_json::from_slice::<ModeUpdate>(&body) {
                state.set_operator_mode(req.op_mode);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/cue") => {
            if let Ok(req) = serde_json::from_slice::<CueTrigger>(&body) {
                state.trigger_cue(req.id);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/arm_step") => {
            // Step 1: DISARMED -> ARMED (still blanked)
            state.inner.lock().unwrap().last_heartbeat = Instant::now();
            state.safety.set_output_state(OutputState::Armed);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/laser_on") => {
            // Step 2: ARMED -> LASER_ON
            state.laser_on();
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/blackout") | ("POST", "/api/disarm") => {
            state.blackout(None);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/burn") => {
            if let Ok(req) = serde_json::from_slice::<BurnUpdate>(&body) {
                let mut inner = state.inner.lock().unwrap();
                if let Some(g) = req.gate_confirmed {
                    inner.burn.gate_confirmed = g;
                    if !g {
                        inner.burn.reset_idle();
                    }
                }
                if let Some(cfg) = req.config {
                    inner.burn.config = cfg.sanitized();
                }
                if let Some(svg) = req.svg {
                    match parse_svg_polylines(&svg, 0.35) {
                        Ok(pls) => inner.burn_polylines = pls,
                        Err(e) => inner.last_event = Some(e),
                    }
                }
                if let Some(act) = req.action {
                    match act.as_str() {
                        "framing" if inner.burn.gate_confirmed => {
                            inner.burn.status = BurnStatus::FramingPreview;
                            inner.burn.started_at = Some(Instant::now());
                        }
                        "start" if inner.burn.gate_confirmed => {
                            inner.burn.status = BurnStatus::Running;
                            inner.burn.current_pass = 1;
                            inner.burn.started_at = Some(Instant::now());
                        }
                        "stop" => inner.burn.reset_idle(),
                        _ => {}
                    }
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/connect") => {
            state.blackout(None);
            let pps = state.inner.lock().unwrap().pps;
            if let Err(e) = state.usb.lock().unwrap().connect(pps) {
                state.inner.lock().unwrap().last_event = Some(e);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/disconnect") => {
            state.blackout(None);
            state.usb.lock().unwrap().disconnect();
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/heartbeat") => {
            state.inner.lock().unwrap().last_heartbeat = Instant::now();
            let json = format!("{{\"armed\":{}}}", state.safety.is_laser_on());
            send_response(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        _ => send_response(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

fn build_state_response(state: &AppState) -> StateResponse {
    let (mut raw, pps) = state.current_raw_frame();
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

    let usb = state.usb.lock().unwrap().status();
    let inner = state.inner.lock().unwrap();
    let out_state = state.safety.output_state();

    StateResponse {
        mode: if state.allow_usb && usb.connected {
            "usb-live"
        } else if state.allow_usb {
            "usb-idle"
        } else {
            "simulator"
        },
        op_mode: inner.op_mode,
        allow_usb: state.allow_usb,
        usb,
        output_state: out_state,
        armed: out_state == OutputState::LaserOn,
        watchdog_ok: inner.last_heartbeat.elapsed() <= WATCHDOG_TIMEOUT,
        osc_port: state.osc_port,
        osc_listening: inner.osc_listening,
        last_event: inner.last_event.clone(),
        cues: inner.cues.clone(),
        active_cue: inner.active_cue,
        pattern: inner.pattern,
        pps,
        safety: state.safety.config(),
        telemetry: state.safety.telemetry(),
        burn: inner.burn.snapshot(),
        point_count,
        est_fps,
        preview,
    }
}

fn send_json<T: Serialize>(stream: &mut TcpStream, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_vec(value).unwrap_or_default();
    send_response(stream, "200 OK", "application/json", &json)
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
