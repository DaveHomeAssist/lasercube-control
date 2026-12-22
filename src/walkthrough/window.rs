//! Full-screen walkthrough window: a local page fed by `PromptView`.
//!
//! The runner serves `window.html` on its own localhost port and the page polls
//! `GET /view`. Answers come back on `POST /answer`. The page's NO / BLACKOUT
//! (and Space / Esc) posts `/api/disarm` (the full stop, T235) straight to the engine first, then
//! tells the runner, which blacks out again and ends the run. If the runner
//! stops answering, the page shows RUNNER LOST and posts the engine blackout.
//!
//! The runner keeps every safety rule (timeouts, heartbeats, blackout, evidence);
//! this module only shows prompts and carries answers.

use super::prompt::{Prompter, RunInfo};
use super::view::PromptView;
use serde::Deserialize;
use serde_json::json;
#[cfg(test)]
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const PAGE: &str = include_str!("window.html");
/// A Yes that lands this soon after a prompt appears is ignored (no double-click carry-over).
pub const MIN_ANSWER_DELAY: Duration = Duration::from_millis(600);

/// WAV names for each SFX cue (same map as `tools/walkthrough/ask.ps1`).
const SFX_FILES: &[(&str, &str)] = &[
    ("riser_wobble", "01_get_nick_riser_wobble.wav"),
    ("halftime_groove", "02_get_nick_halftime_groove.wav"),
    ("bass_cannon", "03_get_nick_bass_cannon.wav"),
    ("airhorn_sub", "04_get_nick_airhorn_sub.wav"),
    ("arming_riser", "05_arming_tension_riser.wav"),
    ("pass_chord", "06_step_pass_chord_stab.wav"),
    ("pass_chime", "07_step_pass_laser_chime.wav"),
    ("vinyl_brake", "08_blackout_vinyl_brake.wav"),
    ("reactor_down", "09_blackout_reactor_down.wav"),
    ("first_light_drop", "10_complete_first_light_drop.wav"),
];

#[derive(Default)]
struct Shared {
    info: Option<RunInfo>,
    seq: u64,
    view: Option<PromptView>,
    shown_at: Option<Instant>,
    answer: Option<bool>,
    aborted: bool,
    sfx_seq: u64,
    sfx_cue: String,
    ended: Option<(String, bool)>,
    mute: bool,
    has_sfx_dir: bool,
}

pub struct WindowPrompter {
    shared: Arc<Mutex<Shared>>,
    pub url: String,
}

#[derive(Deserialize)]
struct AnswerBody {
    seq: u64,
    yes: bool,
}

impl WindowPrompter {
    /// Start the window server on `127.0.0.1:port` (0 = any free port).
    pub fn start(port: u16, sfx_dir: Option<PathBuf>, mute: bool) -> Result<WindowPrompter, String> {
        let listener = TcpListener::bind(("127.0.0.1", port)).map_err(|e| format!("window port {port}: {e}"))?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let shared = Arc::new(Mutex::new(Shared { mute, has_sfx_dir: sfx_dir.is_some(), ..Default::default() }));
        let sh = shared.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let sh = sh.clone();
                let dir = sfx_dir.clone();
                std::thread::spawn(move || {
                    let _ = handle(stream, &sh, port, dir.as_deref());
                });
            }
        });
        Ok(WindowPrompter { shared, url: format!("http://127.0.0.1:{port}/") })
    }

    /// Open the page as an app window (Edge on Windows), else the default browser.
    pub fn open(&self) {
        let url = self.url.clone();
        #[cfg(windows)]
        {
            use std::process::Command;
            let edge = Command::new("cmd")
                .args(["/C", "start", "", "msedge", &format!("--app={url}"), "--start-fullscreen"])
                .status();
            if !matches!(edge, Ok(s) if s.success()) {
                let _ = Command::new("cmd").args(["/C", "start", "", &url]).status();
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = std::process::Command::new("open").arg(&url).status();
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let _ = std::process::Command::new("xdg-open").arg(&url).status();
        }
    }
}

impl Prompter for WindowPrompter {
    fn setup(&mut self, info: &RunInfo) {
        self.shared.lock().unwrap().info = Some(info.clone());
    }
    fn engine_port(&mut self, port: u16) {
        // The page reads `info.engine_port` on every poll for its BLACKOUT button.
        if let Some(info) = self.shared.lock().unwrap().info.as_mut() {
            info.engine_port = port;
        }
    }
    fn aborted(&self) -> bool {
        self.shared.lock().unwrap().aborted
    }
    fn end(&mut self, why: &str, passed: bool) {
        let mut s = self.shared.lock().unwrap();
        s.ended = Some((why.to_string(), passed));
        s.view = None;
        drop(s);
        // Give the page one poll to pick up the final screen before the process exits.
        std::thread::sleep(Duration::from_millis(700));
    }
    fn begin(&mut self, view: &PromptView) -> Result<(), String> {
        let mut s = self.shared.lock().unwrap();
        s.seq += 1;
        s.view = Some(view.clone());
        s.shown_at = Some(Instant::now());
        s.answer = None;
        Ok(())
    }
    fn poll(&mut self) -> Option<super::prompt::Answer> {
        let mut s = self.shared.lock().unwrap();
        let a = s.answer.take();
        if a.is_some() {
            s.view = None;
        }
        // No third button in the window yet: walkthroughs with find_light refuse --prompter window.
        a.map(|yes| if yes { super::prompt::Answer::Yes } else { super::prompt::Answer::No })
    }
    fn cancel(&mut self) {
        let mut s = self.shared.lock().unwrap();
        s.view = None;
        s.answer = None;
    }
    fn play(&mut self, cue: &str) {
        let mut s = self.shared.lock().unwrap();
        s.sfx_seq += 1;
        s.sfx_cue = cue.to_string();
    }
    fn label(&self) -> &'static str {
        "window"
    }
}

fn respond(stream: &mut TcpStream, status: &str, ctype: &str, body: &[u8]) -> std::io::Result<()> {
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(body)
}

fn handle(mut stream: TcpStream, sh: &Mutex<Shared>, port: u16, sfx_dir: Option<&std::path::Path>) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut parts = line.split_whitespace();
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (mut len, mut host, mut origin, mut ctype) = (0usize, None, None, None);
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h)? == 0 || h.trim().is_empty() {
            break;
        }
        if let Some((k, v)) = h.trim().split_once(':') {
            let v = v.trim().to_string();
            match k.to_ascii_lowercase().as_str() {
                "content-length" => len = v.parse().unwrap_or(0),
                "host" => host = Some(v),
                "origin" => origin = Some(v),
                "content-type" => ctype = Some(v),
                _ => {}
            }
        }
    }
    let mut body = vec![0u8; len.min(4096)];
    reader.read_exact(&mut body)?;

    // Same guard as the engine: only this page may drive it (no CSRF, no DNS rebinding).
    let hosts = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    if !host.as_deref().is_some_and(|h| hosts.iter().any(|x| x.eq_ignore_ascii_case(h))) {
        return respond(&mut stream, "403 Forbidden", "text/plain", b"Forbidden");
    }
    if method == "POST" {
        let origin_ok = origin.as_deref().is_some_and(|o| hosts.iter().any(|x| o.eq_ignore_ascii_case(&format!("http://{x}"))));
        let json_ok = ctype.as_deref().is_some_and(|c| c.starts_with("application/json"));
        if !origin_ok || !json_ok {
            return respond(&mut stream, "403 Forbidden", "text/plain", b"Forbidden");
        }
    }

    match (method, path) {
        ("GET", "/") => respond(&mut stream, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()),
        ("GET", "/view") => {
            let s = sh.lock().unwrap();
            let v = json!({
                "seq": s.seq,
                "view": s.view,
                "info": s.info,
                "sfx_seq": s.sfx_seq,
                "sfx_cue": s.sfx_cue,
                "sfx_files": s.has_sfx_dir,
                "mute": s.mute,
                "ended": s.ended.as_ref().map(|(w, p)| json!({"why": w, "passed": p})),
                "min_answer_ms": MIN_ANSWER_DELAY.as_millis() as u64,
            });
            drop(s);
            respond(&mut stream, "200 OK", "application/json", v.to_string().as_bytes())
        }
        ("POST", "/answer") => {
            let Ok(a) = serde_json::from_slice::<AnswerBody>(&body) else {
                return respond(&mut stream, "400 Bad Request", "text/plain", b"bad answer");
            };
            let mut s = sh.lock().unwrap();
            if !a.yes {
                // NO / BLACKOUT always counts, at any moment: the run must stop.
                s.aborted = true;
                if s.view.is_some() {
                    s.answer = Some(false);
                }
                return respond(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#);
            }
            let fresh = s.shown_at.is_some_and(|t| t.elapsed() >= MIN_ANSWER_DELAY);
            if s.view.is_none() || a.seq != s.seq || !fresh || s.answer.is_some() {
                return respond(&mut stream, "409 Conflict", "application/json", br#"{"ok":false}"#);
            }
            s.answer = Some(true);
            respond(&mut stream, "200 OK", "application/json", br#"{"ok":true}"#)
        }
        ("GET", p) if p.starts_with("/sfx/") => {
            let cue = &p[5..];
            let file = SFX_FILES.iter().find(|(c, _)| *c == cue).map(|(_, f)| *f);
            match (file, sfx_dir) {
                (Some(f), Some(d)) => match std::fs::read(d.join(f)) {
                    Ok(bytes) => respond(&mut stream, "200 OK", "audio/wav", &bytes),
                    Err(_) => respond(&mut stream, "404 Not Found", "text/plain", b"no wav"),
                },
                _ => respond(&mut stream, "404 Not Found", "text/plain", b"no wav"),
            }
        }
        _ => respond(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

/// For tests: send one whole request and read the reply to EOF.
///
/// T141: the request goes out in a single write. `write!` on a raw
/// `TcpStream` sends each formatted piece separately; on a loaded runner the
/// pieces can arrive far apart, and if the handler's 2 s read timeout fires
/// between them it closes the socket with the rest of the request still
/// arriving, which Windows answers with a reset (os error 10054).
#[cfg(test)]
fn read_http_response(stream: &mut TcpStream) -> String {
    use std::io::ErrorKind;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if http_response_complete(&raw) {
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
                ) && !raw.is_empty() =>
            {
                break;
            }
            Err(e) => panic!("HTTP read failed: {e}"),
        }
    }
    String::from_utf8_lossy(&raw).into_owned()
}

#[cfg(test)]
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

#[cfg(test)]
fn exchange(port: u16, request: &str) -> String {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    read_http_response(&mut s)
}

/// For tests: the JSON the page would see.
#[cfg(test)]
fn get(port: u16, path: &str) -> Value {
    let t = exchange(port, &format!("GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"));
    serde_json::from_str(t.split_once("\r\n\r\n").unwrap().1).unwrap_or(Value::Null)
}

#[cfg(test)]
fn post(port: u16, origin: &str, body: &str) -> u16 {
    let t = exchange(
        port,
        &format!(
            "POST /answer HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        ),
    );
    t.split_whitespace().nth(1).unwrap().parse().unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::walkthrough::spec::Physical;
    use crate::walkthrough::view::{build, ViewInput};

    fn view() -> PromptView {
        build(&ViewInput {
            title: "T",
            live: false,
            hardware: false,
            stage: "PREFLIGHT",
            popup_no: 1,
            popup_total: 2,
            secs_left: 30.0,
            physical: Physical::SAFE,
            change: None,
            state: None,
            server_up: false,
            text: "hello",
            ok_only: false,
            cue: "pass_chime",
        })
    }

    fn port_of(w: &WindowPrompter) -> u16 {
        w.url.trim_end_matches('/').rsplit(':').next().unwrap().parse().unwrap()
    }

    #[test]
    fn yes_needs_matching_seq_origin_and_a_short_delay() {
        let mut w = WindowPrompter::start(0, None, true).unwrap();
        let p = port_of(&w);
        let origin = format!("http://127.0.0.1:{p}");
        w.begin(&view()).unwrap();
        let v = get(p, "/view");
        assert_eq!(v["view"]["text"], "hello");
        let seq = v["seq"].as_u64().unwrap();
        // Too soon after the prompt appeared: refused.
        assert_eq!(post(p, &origin, &format!(r#"{{"seq":{seq},"yes":true}}"#)), 409);
        std::thread::sleep(MIN_ANSWER_DELAY);
        // Wrong origin (another web page): refused.
        assert_eq!(post(p, "http://evil.example", &format!(r#"{{"seq":{seq},"yes":true}}"#)), 403);
        // Stale seq: refused.
        assert_eq!(post(p, &origin, &format!(r#"{{"seq":{},"yes":true}}"#, seq + 5)), 409);
        assert_eq!(w.poll(), None);
        assert_eq!(post(p, &origin, &format!(r#"{{"seq":{seq},"yes":true}}"#)), 200);
        assert_eq!(w.poll(), Some(super::super::prompt::Answer::Yes));
        assert!(!w.aborted());
    }

    #[test]
    fn no_is_accepted_any_time_and_aborts() {
        let mut w = WindowPrompter::start(0, None, true).unwrap();
        let p = port_of(&w);
        let origin = format!("http://127.0.0.1:{p}");
        // Between prompts: no answer pending, but the run is marked aborted.
        assert_eq!(post(p, &origin, r#"{"seq":0,"yes":false}"#), 200);
        assert!(w.aborted());
        w.begin(&view()).unwrap();
        assert_eq!(post(p, &origin, r#"{"seq":999,"yes":false}"#), 200);
        assert_eq!(w.poll(), Some(super::super::prompt::Answer::No));
    }

    #[test]
    fn page_is_served_and_foreign_hosts_are_refused() {
        let w = WindowPrompter::start(0, None, true).unwrap();
        let p = port_of(&w);
        let t = exchange(p, &format!("GET / HTTP/1.1\r\nHost: evil.example:{p}\r\n\r\n"));
        assert!(t.starts_with("HTTP/1.1 403"), "{t}");
        let t = exchange(p, &format!("GET / HTTP/1.1\r\nHost: 127.0.0.1:{p}\r\n\r\n"));
        assert!(t.contains("RUNNER LOST"));
    }
}
