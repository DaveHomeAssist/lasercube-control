//! Executes a walkthrough and owns every safety behaviour, whatever the step file says:
//!
//! - any No, any answer timeout, any unexpected state, any API failure: instant
//!   blackout, USB disconnect, server stopped, and a final "keys OFF, E-stop in" prompt;
//! - the UI heartbeat is kept alive while waiting (so only a deliberate watchdog test,
//!   or this runner dying, trips the 1.5 s watchdog);
//! - Ctrl-C, a panic, or an early return still blacks out (signal handler + `Drop`);
//! - every prompt carries the fixed status header from `view.rs`;
//! - a timeline, the plan, the server log and a result file go to the evidence folder.

use super::http::{at, Api};
use super::prompt::{Answer, Prompter};
use super::spec::{Cable, Cond, Op, Physical, PhysicalChange, RunMode, Walkthrough};
use super::view::{self, PromptView, ViewInput};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const HEARTBEAT_EVERY: Duration = Duration::from_millis(250);
/// A camera verdict must be stamped at least this long after a check starts to count.
const CAM_SETTLE: Duration = Duration::from_millis(1000);

/// The server child and port, reachable from the Ctrl-C handler.
pub static SERVER: Mutex<Option<Child>> = Mutex::new(None);
pub static SERVER_PORT: AtomicU16 = AtomicU16::new(0);

/// Blackout, then stop the server. Safe to call from any thread, any number of times.
pub fn emergency_stop() {
    let port = SERVER_PORT.load(Ordering::SeqCst);
    if port != 0 {
        let _ = Api::new(port).blackout();
        let _ = Api::new(port).post("/api/usb/disconnect", &json!({}));
    }
    if let Ok(mut g) = SERVER.lock() {
        if let Some(mut c) = g.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
    SERVER_PORT.store(0, Ordering::SeqCst);
}

/// The HTTP port a `serve --port 0` child took, from the first line it prints
/// ("operator UI running at http://127.0.0.1:<port>"), once that line is complete.
fn reported_port(stdout_file: &Path) -> Option<u16> {
    let text = std::fs::read_to_string(stdout_file).ok()?;
    let (line, _) = text.split("operator UI running at http://").nth(1)?.split_once('\n')?;
    line.trim().rsplit_once(':')?.1.parse().ok().filter(|&p| p != 0)
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Stopped(String),
}

pub struct Settings {
    pub mode: RunMode,
    /// Engine HTTP port for `serve --port` (0 = any free port, learned when the server starts).
    pub port: u16,
    /// Engine OSC port for `serve --osc-port` (0 = any free port, read back from `/api/state`).
    pub osc_port: u16,
    pub server_bin: PathBuf,
    pub answer_timeout: Duration,
    pub evidence: PathBuf,
    pub camera_script: Option<PathBuf>,
    pub camera_exposure_ms: Option<f64>,
    /// `camera-check.ps1`, run by `camera_check` steps.
    pub camera_tool: PathBuf,
    /// `nick-gate.ps1`, used by `gate` steps with the Windows pop-up prompter.
    pub gate_tool: Option<PathBuf>,
    pub sfx_dir: Option<PathBuf>,
    /// Passed to `serve --camwatch-log`: the webcam verdicts `expect_cam` reads from `/api/live`.
    pub camwatch_log: Option<PathBuf>,
    /// Passed to `serve --cam-url`: the native MJPEG detector (no Python), same `/api/live` verdicts.
    pub cam_url: Option<String>,
    /// `--no-cam`: LIVE camera checks are skipped (logged) instead of failing the run.
    pub no_cam: bool,
    /// T195: the lock folder the pre-run check used; passed to `serve --lock-dir`
    /// so the server enforces the same lock for the whole run.
    pub lock_dir: Option<PathBuf>,
    /// `--clips`: the folder `import_clips` reads.
    pub clips: Option<PathBuf>,
}

/// One camera reading from `/api/live`.
#[derive(Debug, PartialEq)]
enum CamRead {
    /// The server has no camera feed (no `--camwatch-log`).
    Missing,
    /// A fresh LIGHT (`true`) or DARK (`false`) verdict.
    Seen(bool, String),
    /// Only stale or unusable verdicts (NO SIGNAL, CAMERA MOVED) until the deadline.
    Unusable(String),
}

/// LIGHT(...) is light, DARK is dark, anything else (NO SIGNAL, CAMERA MOVED) is unusable.
fn classify_cam(cam: &Value) -> Option<bool> {
    if cam.get("stale").and_then(Value::as_bool).unwrap_or(true) {
        return None;
    }
    let v = cam.get("verdict").and_then(Value::as_str).unwrap_or("");
    if v.starts_with("LIGHT") {
        Some(true)
    } else if v == "DARK" {
        Some(false)
    } else {
        None
    }
}

/// OSC argument from JSON: whole numbers are ints, other numbers floats, strings strings.
fn osc_arg(v: &Value) -> Result<crate::osc::OscArg, String> {
    use crate::osc::OscArg;
    match v {
        Value::Number(n) if n.is_i64() => Ok(OscArg::Int(n.as_i64().unwrap_or(0) as i32)),
        Value::Number(n) => Ok(OscArg::Float(n.as_f64().unwrap_or(0.0) as f32)),
        Value::String(s) => Ok(OscArg::Str(s.clone())),
        other => Err(format!("osc argument {other} must be a number or a string")),
    }
}

pub struct Runner {
    wt: Walkthrough,
    s: Settings,
    /// Talks to the engine on its HTTP port (learned at `start_server` when `--port 0`).
    api: Api,
    /// The engine's OSC port the run sends to (learned at `start_server` when `--osc-port 0`).
    osc_port: u16,
    prompter: Box<dyn Prompter>,
    t0: Instant,
    timeline: File,
    server_up: bool,
    physical: Physical,
    stage: String,
    popup_no: usize,
    popup_total: usize,
    secs_left: f64,
    saved: HashMap<String, Value>,
    /// Brightness at which the operator first saw light (set by find_light).
    found_cap: Option<f64>,
    captures: usize,
    /// The Windows Camera app was opened by a `camera_preview` step and is still open.
    preview_open: bool,
    gates: usize,
    /// This run's own media library, removed when the run ends.
    library: PathBuf,
    /// Name and library id of each clip `import_clips` read.
    clips: Vec<(String, String)>,
}

impl Runner {
    pub fn new(wt: Walkthrough, s: Settings, prompter: Box<dyn Prompter>) -> Result<Runner, String> {
        std::fs::create_dir_all(&s.evidence).map_err(|e| format!("evidence folder {}: {e}", s.evidence.display()))?;
        let timeline = OpenOptions::new()
            .create(true)
            .append(true)
            .open(s.evidence.join("timeline.txt"))
            .map_err(|e| format!("timeline: {e}"))?;
        std::fs::write(s.evidence.join("plan.txt"), plan_text(&wt, s.mode)).map_err(|e| format!("plan: {e}"))?;
        Ok(Runner {
            api: Api::new(s.port),
            osc_port: s.osc_port,
            popup_total: wt.prompt_count() + 1, // + the closing "keys OFF" prompt
            secs_left: wt.est_total_sec(),
            wt,
            s,
            prompter,
            t0: Instant::now(),
            timeline,
            server_up: false,
            physical: Physical::SAFE,
            stage: String::new(),
            popup_no: 0,
            saved: HashMap::new(),
            found_cap: None,
            captures: 0,
            preview_open: false,
            gates: 0,
            library: std::env::temp_dir().join(format!("lasercube-walkthrough-{}-{}", std::process::id(), super::http::unix_ms())),
            clips: Vec::new(),
        })
    }

    fn log(&mut self, msg: &str) {
        let line = format!("{} {:>8.1}s  {msg}", clock(), self.t0.elapsed().as_secs_f64());
        let _ = writeln!(self.timeline, "{line}");
        println!("{line}");
    }

    pub fn run(mut self) -> Outcome {
        let m = self.s.mode;
        let head = format!(
            "=== {} ({}) for {} | {} | {} | prompts via {} | {} pop-ups, about {} min | params {} | evidence {} ===",
            self.wt.title,
            self.wt.name,
            self.wt.operator,
            if m.live { "LIVE" } else { "DRY RUN - KEYS STAY OFF" },
            if m.hardware { "HARDWARE (--allow-usb)" } else { "SIMULATOR" },
            self.prompter.label(),
            self.popup_total,
            (self.secs_left / 60.0).ceil(),
            serde_json::to_string(&self.wt.params).unwrap_or_default(),
            self.s.evidence.display()
        );
        self.log(&head);
        let steps = self.wt.steps.clone();
        self.prompter.setup(&super::prompt::RunInfo {
            title: self.wt.title.clone(),
            live: m.live,
            engine_port: self.s.port,
            stages: stage_list(&self.wt),
        });
        for step in &steps {
            if self.prompter.aborted() {
                return self.finish("Stopped: operator pressed BLACKOUT", false);
            }
            if let Op::FinishPass { text } = &step.op {
                return self.finish(text, true);
            }
            if let Err(why) = self.exec(&step.op) {
                return self.finish(&format!("Stopped: {why}"), false);
            }
            if self.prompter.aborted() {
                return self.finish("Stopped: operator pressed BLACKOUT", false);
            }
            self.secs_left = (self.secs_left - step.est_sec).max(0.0);
        }
        self.finish("Stopped: the walkthrough ended without finish_pass", false)
    }

    fn state(&self) -> Option<Value> {
        if self.server_up {
            self.api.state().ok()
        } else {
            None
        }
    }

    fn brief(s: &Option<Value>) -> String {
        match s {
            None => "NO RESPONSE".into(),
            Some(s) => format!(
                "state={} connected={} cap={} pattern={} zone_clipped={} last_error={} last_event={}",
                at(s, "output_state").unwrap_or(&Value::Null),
                at(s, "usb.connected").unwrap_or(&Value::Null),
                at(s, "safety.brightness_cap").unwrap_or(&Value::Null),
                at(s, "pattern").unwrap_or(&Value::Null),
                at(s, "telemetry.zone_clipped_points").unwrap_or(&Value::Null),
                at(s, "usb.last_error").unwrap_or(&Value::Null),
                at(s, "last_event").unwrap_or(&Value::Null),
            ),
        }
    }

    /// Wait `d`, keeping the heartbeat alive.
    fn wait(&self, d: Duration) {
        let until = Instant::now() + d;
        while Instant::now() < until {
            if self.server_up {
                self.api.heartbeat();
            }
            std::thread::sleep(HEARTBEAT_EVERY.min(until.saturating_duration_since(Instant::now())));
        }
    }

    fn post(&mut self, path: &str, body: &Value) -> Result<Value, String> {
        self.api.post(path, body)
    }

    /// The physical state shown to the operator. A dry run always shows keys OFF / E-stop in.
    fn shown_physical(&self) -> Physical {
        if self.s.mode.live {
            self.physical
        } else {
            Physical { usb: self.physical.usb, ..Physical::SAFE }
        }
    }

    /// Start a webcam frame grab into `frames/NN-name/` in the evidence folder. Fire and
    /// forget: it never delays a prompt, a heartbeat or a blackout, and never fails the run.
    fn capture(&mut self, name: &str) {
        self.captures += 1;
        let Some(script) = self.s.camera_script.clone() else {
            self.log(&format!("capture '{name}': no --camera-script, skipped"));
            return;
        };
        let dir = self.s.evidence.join("frames").join(format!("{:02}-{name}", self.captures));
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-File"]);
        c.arg(&script).arg("-OutDir").arg(&dir).arg("-Json");
        if let Some(ms) = self.s.camera_exposure_ms {
            c.arg("-ExposureMs").arg(ms.to_string());
        }
        let log = File::create(dir.with_extension("json")).ok();
        let _ = std::fs::create_dir_all(&dir);
        if let Some(f) = log {
            c.stdout(Stdio::from(f));
        }
        c.stderr(Stdio::null());
        match c.spawn() {
            Ok(_) => self.log(&format!("capture '{name}': webcam frame -> {}", dir.display())),
            Err(e) => self.log(&format!("capture '{name}': could not start the webcam script: {e}")),
        }
    }

    /// Show one prompt. `Some(true)` Yes/OK, `Some(false)` No/BLACKOUT, `None` timeout.
    fn prompt(&mut self, text: &str, ok_only: bool, cue: &str, change: Option<&PhysicalChange>) -> Result<Option<bool>, String> {
        Ok(self.prompt_any(text, ok_only, cue, change, false)?.map(|a| a == Answer::Yes))
    }

    /// Show one prompt, optionally with the "I DON'T SEE ANYTHING" answer. `None` is a timeout.
    ///
    /// The answer timeout runs only while light is possible (software ARMED or LASER ON)
    /// and on OK-only prompts. A Yes/No question asked while the software is DISARMED
    /// or stopped waits for the operator: nothing can emit while they read it.
    fn prompt_any(&mut self, text: &str, ok_only: bool, cue: &str, change: Option<&PhysicalChange>, unseen: bool) -> Result<Option<Answer>, String> {
        self.popup_no += 1;
        // A conditional re-arm gate is not in the up-front count: keep "N of M" honest.
        self.popup_total = self.popup_total.max(self.popup_no + 1);
        let state = self.state();
        let dry_change = change.map(|c| PhysicalChange { keys: None, estop: None, usb: c.usb });
        let shown_change = if self.s.mode.live { change } else { dry_change.as_ref() };
        let v: PromptView = view::build(&ViewInput {
            title: &self.wt.title,
            live: self.s.mode.live,
            hardware: self.s.mode.hardware,
            stage: &self.stage,
            popup_no: self.popup_no,
            popup_total: self.popup_total,
            secs_left: self.secs_left,
            physical: self.shown_physical(),
            change: shown_change,
            state: state.as_ref(),
            server_up: self.server_up,
            text,
            ok_only,
            cue,
        });
        let v = if unseen { v.with_unseen() } else { v };
        let out = state.as_ref().and_then(|s| at(s, "output_state")).and_then(Value::as_str).unwrap_or("");
        let light_possible = self.server_up && (out == "laser_on" || out == "armed" || out.is_empty());
        let timed = ok_only || light_possible;
        self.log(&format!(
            "ASK #{} [{}] keys={} estop={} usb_cable={} cube_usb={} software={} light_expected={}: {}",
            self.popup_no,
            cue,
            v.keys,
            v.estop,
            v.usb_cable,
            v.cube_usb,
            v.software,
            if v.light_expected { "YES" } else { "NO" },
            text.replace('\n', " / ")
        ));
        if !timed {
            self.log(if self.server_up {
                "  (no answer timeout: the software is DISARMED, no light possible)"
            } else {
                "  (no answer timeout: this run has no server running)"
            });
        }
        self.prompter.begin(&v)?;
        let deadline = Instant::now() + self.s.answer_timeout;
        loop {
            if let Some(a) = self.prompter.poll() {
                let a = if a == Answer::Unseen && !unseen { Answer::No } else { a };
                let word = match a {
                    Answer::Yes if ok_only => "OK",
                    Answer::Yes => "Yes",
                    Answer::No => "No",
                    Answer::Unseen => "I DON'T SEE ANYTHING",
                };
                self.log(&format!("  -> {word}"));
                return Ok(Some(a));
            }
            if timed && Instant::now() > deadline {
                self.prompter.cancel();
                self.log("  -> TIMEOUT (treated as No)");
                return Ok(None);
            }
            if self.server_up {
                self.api.heartbeat();
            }
            std::thread::sleep(HEARTBEAT_EVERY);
        }
    }

    fn cond_ok(&self, c: &Cond, s: &Value) -> bool {
        if let Some(o) = &c.output_state {
            if at(s, "output_state").and_then(Value::as_str) != Some(o.as_str()) {
                return false;
            }
        }
        if let (Some(want), true) = (c.usb_connected, self.s.mode.hardware) {
            if at(s, "usb.connected").and_then(Value::as_bool) != Some(want) {
                return false;
            }
        }
        if let Some(cap) = c.brightness_cap {
            match at(s, "safety.brightness_cap").and_then(Value::as_f64) {
                Some(v) if (v - cap).abs() < 0.001 => {}
                _ => return false,
            }
        }
        true
    }

    fn expect(&mut self, what: &str, c: &Cond, wait_ms: u64) -> Result<(), String> {
        let until = Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let s = self.state();
            if let Some(v) = &s {
                if self.cond_ok(c, v) {
                    let b = Self::brief(&s);
                    self.log(&format!("ok: {what}; {b}"));
                    return Ok(());
                }
            }
            if Instant::now() >= until {
                let b = Self::brief(&s);
                self.log(&format!("UNEXPECTED: {what}; {b}"));
                return Err(format!("unexpected state ({what})"));
            }
            self.wait(Duration::from_millis(100));
        }
    }

    fn set_safety(&mut self, changes: &Map<String, Value>) -> Result<(), String> {
        let s = self.state().ok_or("no state to read safety config from")?;
        let mut cfg = at(&s, "safety").cloned().ok_or("state has no safety config")?;
        let obj = cfg.as_object_mut().ok_or("safety config is not an object")?;
        for (k, v) in changes {
            if !obj.contains_key(k) {
                return Err(format!("unknown safety field '{k}'"));
            }
            obj.insert(k.clone(), v.clone());
        }
        let back = self.post("/api/config", &json!({ "safety": cfg }))?;
        let summary: Vec<String> = changes.iter().map(|(k, v)| format!("{k}={v}")).collect();
        // Read back: every requested field must now hold the requested value.
        for (k, v) in changes {
            let got = at(&back, &format!("safety.{k}"));
            let same = match (v.as_f64(), got.and_then(Value::as_f64)) {
                (Some(a), Some(b)) => (a - b).abs() < 0.001,
                _ => got == Some(v),
            };
            if !same {
                self.log(&format!("config {} -> read back {k}={:?}", summary.join(", "), got));
                return Err(format!("safety config did not take ({k})"));
            }
        }
        self.log(&format!("config {} -> verified", summary.join(", ")));
        Ok(())
    }

    fn start_server(&mut self) -> Result<(), String> {
        // `--port 0` (T146): the server takes a free port from the OS and prints
        // it, so no other process can be holding it and there is nothing to check.
        let auto_port = self.s.port == 0;
        if !auto_port && self.api.state().is_ok() {
            return Err(format!(
                "something is already answering on port {}; refusing to drive a server this run did not start",
                self.s.port
            ));
        }
        let stdout_file = self.s.evidence.join("serve-stdout.txt");
        let out = File::create(&stdout_file).map_err(|e| e.to_string())?;
        let err = File::create(self.s.evidence.join("serve-log.txt")).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&self.s.server_bin);
        cmd.arg("serve")
            .arg("--port")
            .arg(self.s.port.to_string())
            .arg("--osc-port")
            .arg(self.s.osc_port.to_string());
        if self.s.mode.hardware {
            cmd.arg("--allow-usb");
        }
        // A run's own empty library: the clips and the autosave of the person whose
        // computer this is stay as they are.
        cmd.arg("--media-dir").arg(&self.library);
        if let Some(d) = &self.s.lock_dir {
            cmd.arg("--lock-dir").arg(d);
        }
        if let Some(u) = &self.s.cam_url {
            cmd.arg("--cam-url").arg(u);
        } else if let Some(p) = &self.s.camwatch_log {
            cmd.arg("--camwatch-log").arg(p);
        }
        cmd.env("RUST_LOG", "debug").stdin(Stdio::null()).stdout(out).stderr(err);
        let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", self.s.server_bin.display()))?;
        self.log(&format!(
            "server PID {} (serve --port {} --osc-port {}{})",
            child.id(),
            self.s.port,
            self.s.osc_port,
            if self.s.mode.hardware { " --allow-usb" } else { "" }
        ));
        if let Some(u) = &self.s.cam_url {
            self.log(&format!("server camera feed: --cam-url {u}"));
        } else if let Some(p) = &self.s.camwatch_log {
            self.log(&format!("server camera feed: --camwatch-log {}", p.display()));
        }
        *SERVER.lock().unwrap() = Some(child);
        self.server_up = true;
        let mut port = (!auto_port).then_some(self.s.port);
        if let Some(p) = port {
            self.engine_port(p);
        }
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if port.is_none() {
                port = reported_port(&stdout_file);
                if let Some(p) = port {
                    self.api = Api::new(p);
                    self.engine_port(p);
                }
            }
            if let (Some(p), Ok(st)) = (port, self.api.state()) {
                // With `--osc-port 0` the server reports the port it bound in its state.
                self.osc_port = at(&st, "osc_port")
                    .and_then(Value::as_u64)
                    .and_then(|o| u16::try_from(o).ok())
                    .filter(|&o| o != 0)
                    .unwrap_or(self.s.osc_port);
                self.log(&format!("server up at http://127.0.0.1:{p} · OSC udp 127.0.0.1:{}", self.osc_port));
                std::thread::sleep(Duration::from_millis(500)); // let the startup USB connect settle
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("server did not come up within 10 s".into())
    }

    /// The engine this run drives is on `port`: Ctrl-C's blackout and the
    /// window page's BLACKOUT button go there.
    fn engine_port(&mut self, port: u16) {
        SERVER_PORT.store(port, Ordering::SeqCst);
        self.prompter.engine_port(port);
    }

    fn stop_server(&mut self) {
        let had = SERVER.lock().map(|g| g.is_some()).unwrap_or(false);
        emergency_stop();
        self.server_up = false;
        if had {
            self.log("server stopped");
        }
    }

    fn blackout(&mut self, why: &str, sfx: bool) -> Result<(), String> {
        if !self.server_up {
            self.log(&format!("BLACKOUT ({why}) -> no server running"));
            return Ok(());
        }
        let r = self.api.blackout();
        if sfx {
            self.prompter.play("vinyl_brake");
        }
        let s = self.state();
        let b = Self::brief(&s);
        match r {
            Ok(_) => {
                self.log(&format!("BLACKOUT ({why}) -> OK; {b}"));
                Ok(())
            }
            Err(e) => {
                self.log(&format!("BLACKOUT ({why}) -> FAILED {e}; {b}"));
                Err(format!("blackout request failed: {e}"))
            }
        }
    }

    fn exec(&mut self, op: &Op) -> Result<(), String> {
        let dry = !self.s.mode.live;
        match op {
            Op::Stage { name } => {
                self.stage = name.clone();
                self.log(&format!("--- stage: {name} ---"));
            }
            Op::Ask { text, stop, cue, dry_text, set_physical } => {
                let t = if dry { dry_text.as_deref().unwrap_or(text) } else { text };
                if self.prompt(t, false, cue, set_physical.as_ref())? != Some(true) {
                    return Err(stop.clone());
                }
                if let Some(ch) = set_physical {
                    self.physical = self.physical.apply(ch);
                    debug_assert!(!(dry && self.physical.keys == super::spec::Keys::On));
                }
            }
            Op::FindLight { ladder, text, stop, cue, dry_text } => {
                let t = if dry { dry_text.as_deref().unwrap_or(text) } else { text };
                for (k, cap) in ladder.iter().enumerate() {
                    if k > 0 {
                        let mut ch = Map::new();
                        ch.insert("brightness_cap".into(), json!(cap));
                        self.set_safety(&ch)?;
                        let want = Cond { output_state: Some("laser_on".into()), usb_connected: None, brightness_cap: Some(*cap) };
                        self.expect(&format!("brighter: LASER ON at {:.0}%", cap * 100.0), &want, 0)?;
                    } else {
                        let want = Cond { output_state: Some("laser_on".into()), usb_connected: None, brightness_cap: None };
                        self.expect("LASER ON before asking about light", &want, 0)?;
                    }
                    let pct = format!("{}", (cap * 100.0).round() as i64);
                    let shown = t.replace("{cap%}", &pct);
                    match self.prompt_any(&shown, false, cue, None, true)? {
                        Some(Answer::Yes) => {
                            self.found_cap = Some(*cap);
                            self.log(&format!("LIGHT SEEN at {pct}%"));
                            return Ok(());
                        }
                        Some(Answer::Unseen) => self.log(&format!("no light seen at {pct}%")),
                        _ => return Err(stop.clone()),
                    }
                }
                let top = ladder.last().map(|c| (c * 100.0).round() as i64).unwrap_or(0);
                return Err(format!("no light seen up to {top}%"));
            }
            Op::Tell { text, cue, dry_text } => {
                let t = if dry { dry_text.as_deref().unwrap_or(text) } else { text };
                // OK-only: a timeout just moves on, but BLACKOUT pressed on it stops the run.
                if self.prompt(t, true, cue, None)? == Some(false) {
                    return Err("operator pressed BLACKOUT".into());
                }
            }
            Op::StartServer {} => self.start_server()?,
            Op::StopServer {} => self.stop_server(),
            Op::Expect { what, state, wait_ms } => self.expect(what, state, *wait_ms)?,
            Op::ExpectLog { what, pattern, min_count } => {
                let log = std::fs::read_to_string(self.s.evidence.join("serve-log.txt")).unwrap_or_default();
                let n = log.lines().filter(|l| l.contains(pattern.as_str())).count();
                if n < *min_count {
                    self.log(&format!("UNEXPECTED: {what} (log has '{pattern}' {n}x, need {min_count})"));
                    return Err(format!("server log check failed ({what})"));
                }
                self.log(&format!("ok: {what} (log has '{pattern}' {n}x)"));
            }
            Op::SetSafety { changes } => self.set_safety(changes)?,
            Op::SaveSafety { name } => {
                let s = self.state().ok_or("no state")?;
                self.saved.insert(name.clone(), at(&s, "safety").cloned().ok_or("no safety")?);
                self.log(&format!("saved safety config as '{name}'"));
            }
            Op::RestoreSafety { from, keys } => {
                let saved = self.saved.get(from).cloned().ok_or_else(|| format!("nothing saved as '{from}'"))?;
                let mut ch = Map::new();
                for k in keys {
                    ch.insert(k.clone(), saved.get(k).cloned().ok_or_else(|| format!("'{from}' has no {k}"))?);
                }
                self.set_safety(&ch)?;
            }
            Op::Record { path } => {
                // `live:a.b` reads /api/live (camera verdict, peak bytes) instead of /api/state.
                let s = match path.strip_prefix("live:") {
                    Some(_) => self.api.get("/api/live").ok(),
                    None => self.state(),
                };
                let key = path.strip_prefix("live:").unwrap_or(path);
                let v = s.as_ref().and_then(|s| at(s, key)).cloned().unwrap_or(Value::Null);
                self.log(&format!("record {path} = {v}"));
            }
            Op::LaserOn { cap, cue_id, use_found } => {
                // Validation keeps every find_light rung within the cap limit, so the found value is too.
                let cap = if *use_found { self.found_cap.unwrap_or(*cap) } else { *cap };
                self.laser_on(cap, *cue_id)?;
            }
            Op::TryLaserOn {} => {
                self.post("/api/arm_step", &json!({}))?;
                self.post("/api/laser_on", &json!({}))?;
                let s = self.state();
                let b = Self::brief(&s);
                self.log(&format!("tried LASER ON; {b}"));
            }
            Op::Blackout { why, sfx } => self.blackout(why, *sfx)?,
            Op::Post { path, body } => {
                self.post(path, body)?;
                let s = self.state();
                let b = Self::brief(&s);
                self.log(&format!("POST {path} -> OK; {b}"));
            }
            Op::Wait { ms } => self.wait(Duration::from_millis(*ms)),
            Op::Capture { name } => self.capture(name),
            Op::WatchdogTest { cue, max_wait_ms, spec_ms } => self.watchdog_test(cue, *max_wait_ms, *spec_ms)?,
            Op::BlackoutCheck { via, within_ms } => self.blackout_check(via, *within_ms)?,
            Op::ExpectApi { what, source, equals, contains, within_ms } => {
                self.expect_api(what, source, equals, contains, *within_ms)?
            }
            Op::Sfx { cue } => self.prompter.play(cue),
            Op::Log { msg } => self.log(msg),
            Op::CameraPreview {} => self.camera_preview()?,
            Op::CameraCheck { what, device, exposure_ms, min_width } => {
                self.camera_check(what, device.as_deref(), *exposure_ms, *min_width)?
            }
            Op::Gate { steps, stop, cue, dry_steps, set_physical } => {
                let shown = if dry { dry_steps.as_ref().unwrap_or(steps) } else { steps };
                if !self.gate(shown, cue, set_physical.as_ref())? {
                    return Err(stop.clone());
                }
                if let Some(ch) = set_physical {
                    self.physical = self.physical.apply(ch);
                }
            }
            Op::ExpectCam { what, light, wait_ms } => self.expect_cam(what, *light, *wait_ms)?,
            Op::RelatchCheck { trigger, cap, cue_id, rearm_steps, wait_ms } => {
                self.relatch_check(trigger, *cap, *cue_id, rearm_steps, *wait_ms)?
            }
            Op::EnsureLight { what, cap, cue_id, rearm_steps, wait_ms } => {
                self.ensure_light(what, *cap, *cue_id, rearm_steps, *wait_ms)?
            }
            Op::Osc { address, args, settle_ms } => {
                let args = args.iter().map(osc_arg).collect::<Result<Vec<_>, _>>()?;
                self.send_osc(address, &args)?;
                if *settle_ms == 0 {
                    self.log(&format!("OSC {address} {args:?} sent (burst)"));
                } else {
                    self.wait(Duration::from_millis(*settle_ms));
                    let s = self.state();
                    let b = Self::brief(&s);
                    self.log(&format!("OSC {address} {args:?} -> {b}"));
                }
            }
            Op::ImportClips {} => self.import_clips()?,
            Op::PlayClips { pad, hold_ms } => self.play_clips(*pad, *hold_ms)?,
            Op::PutOnPad { name, pad } => {
                let list = self.api.get("/api/media")?;
                let items = list.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                let id = items
                    .iter()
                    .find(|i| i["name"] == json!(name))
                    .and_then(|i| i["id"].as_str())
                    .ok_or_else(|| format!("the library has no item called '{name}'"))?;
                self.post("/api/cue_media", &json!({ "cue": pad, "media": id }))?;
                self.log(&format!("'{name}' is on pad {pad}"));
            }
            Op::FinishPass { .. } => unreachable!("handled in run()"),
        }
        Ok(())
    }

    /// Read the `--clips` folder into this run's library. A file the engine
    /// refuses stops the run here, before any light.
    fn import_clips(&mut self) -> Result<(), String> {
        let Some(dir) = self.s.clips.clone() else {
            self.log("import_clips: no --clips folder, skipped");
            return Ok(());
        };
        self.expect("DISARMED while the clips are read", &Cond { output_state: Some("disarmed".into()), ..Default::default() }, 0)?;
        for path in clip_files(&dir)? {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let data = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            let item = self.api.import_media(&name, &data)?;
            let id = item["id"].as_str().ok_or_else(|| format!("import {name}: no item came back"))?;
            self.log(&format!("clip read: {name} ({} frames)", item["frames"]));
            self.clips.push((name, id.to_string()));
        }
        Ok(())
    }

    fn play_clips(&mut self, pad: usize, hold_ms: u64) -> Result<(), String> {
        if self.clips.is_empty() {
            self.log("play_clips: no clips were read, skipped");
        }
        for (n, (name, id)) in self.clips.clone().into_iter().enumerate() {
            self.post("/api/cue_media", &json!({ "cue": pad, "media": id }))?;
            self.post("/api/cue", &json!({ "id": pad }))?;
            self.log(&format!("CLIP START: {name}"));
            self.wait(Duration::from_millis(hold_ms / 2));
            self.capture(&format!("clip-{}", n + 1));
            let cam = self.api.get("/api/live").ok().and_then(|l| at(&l, "cam").cloned()).unwrap_or(Value::Null);
            self.log(&format!("clip {name}: camera {cam}"));
            self.wait(Duration::from_millis(hold_ms / 2));
            let on = Cond { output_state: Some("laser_on".into()), ..Default::default() };
            self.expect(&format!("still LASER ON after {name}"), &on, 0)?;
            self.log(&format!("CLIP END: {name}"));
        }
        Ok(())
    }

    fn send_osc(&self, address: &str, args: &[crate::osc::OscArg]) -> Result<(), String> {
        let pkt = crate::osc::encode_osc_message(address, args);
        let sock = std::net::UdpSocket::bind("127.0.0.1:0").map_err(|e| format!("osc socket: {e}"))?;
        sock.send_to(&pkt, ("127.0.0.1", self.osc_port)).map_err(|e| format!("osc send {address}: {e}"))?;
        Ok(())
    }

    /// Stop heartbeats and wait for the watchdog to disarm. With `spec_ms`, the trip
    /// time comes from the engine's "Watchdog timeout" event (its own clock),
    /// measured from the last heartbeat this runner sent.
    fn watchdog_test(&mut self, cue: &str, max_wait_ms: u64, spec_ms: Option<u64>) -> Result<(), String> {
        if spec_ms.is_some() && self.state().and_then(|s| at(&s, "output_state").cloned()) != Some(json!("laser_on")) {
            self.log("UNEXPECTED: watchdog timing test needs LASER ON first (a disarmed engine has nothing to trip)");
            return Err("watchdog timing test started while not LASER ON".into());
        }
        let rev0 = self.api.get("/api/events").ok().and_then(|e| at(&e, "rev").and_then(Value::as_u64)).unwrap_or(0);
        // One fresh heartbeat marks t0: ARM and other requests can also count as UI
        // activity, so an older send time would overstate the trip time.
        self.api.heartbeat();
        let last_hb = self.api.last_heartbeat_ms();
        self.log("watchdog test: heartbeats stopped");
        self.prompter.play(cue);
        let t = Instant::now();
        let until = t + Duration::from_millis(max_wait_ms);
        let mut disarmed = false;
        while Instant::now() < until {
            if self.api.state().ok().and_then(|s| at(&s, "output_state").cloned()) == Some(json!("disarmed")) {
                disarmed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let ms = t.elapsed().as_millis();
        if !disarmed {
            self.log(&format!("UNEXPECTED: watchdog did not disarm within {ms} ms"));
            return Err("watchdog did not disarm".into());
        }
        self.log(&format!("ok: watchdog disarmed after {ms} ms (runner poll)"));
        let Some(spec) = spec_ms else { return Ok(()) };
        // The engine cuts the light first and logs it after, so the event can come
        // a moment later than the state. It carries its own time.
        let logged_by = Instant::now() + Duration::from_secs(1);
        let ev = loop {
            let found = self
                .api
                .get(&format!("/api/events?since={rev0}"))
                .ok()
                .and_then(|e| e.get("events").and_then(Value::as_array).cloned())
                .unwrap_or_default()
                .into_iter()
                .find(|e| e.get("message").and_then(Value::as_str).is_some_and(|m| m.contains("Watchdog timeout")));
            if found.is_some() || Instant::now() >= logged_by {
                break found;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let Some(at_ms) = ev.as_ref().and_then(|e| e.get("unix_ms")).and_then(Value::as_u64) else {
            self.log("UNEXPECTED: disarmed, but no 'Watchdog timeout' event in the engine log");
            return Err("watchdog disarm was not logged as a watchdog timeout".into());
        };
        if last_hb == 0 {
            return Err("no heartbeat was sent before the watchdog test".into());
        }
        let trip = at_ms.saturating_sub(last_hb);
        if trip > spec {
            self.log(&format!("UNEXPECTED: watchdog trip {trip} ms after the last heartbeat sent (spec {spec} ms)"));
            return Err(format!("watchdog trip {trip} ms is over the {spec} ms spec"));
        }
        self.log(&format!("ok: watchdog trip {trip} ms after the last heartbeat sent (engine event; spec {spec} ms)"));
        Ok(())
    }

    /// Black out through the API or OSC and time how long `/api/live` takes to show
    /// output off with no lit samples.
    fn blackout_check(&mut self, via: &str, within_ms: u64) -> Result<(), String> {
        let t = Instant::now();
        if via == "osc" {
            // The walkthrough's stop is the full DISARM (T235).
            self.send_osc("/lasercube/disarm", &[])?;
        } else {
            self.api.blackout().map_err(|e| format!("blackout request failed: {e}"))?;
        }
        let hw = self.s.mode.hardware;
        let until = t + Duration::from_millis(within_ms.max(1000) * 5);
        let mut cleared = None;
        let mut last = String::new();
        while Instant::now() < until {
            if let Ok(l) = self.api.get("/api/live") {
                let out = l.get("cube_output_enabled").cloned().unwrap_or(Value::Null);
                let lit = l.get("last_frame_lit").and_then(Value::as_u64).unwrap_or(0);
                let disarmed = self.api.state().ok().and_then(|s| at(&s, "output_state").cloned()) == Some(json!("disarmed"));
                last = format!("cube_output_enabled={out} last_frame_lit={lit} disarmed={disarmed}");
                let off = if hw { out == json!(false) } else { out != json!(true) };
                if off && lit == 0 && disarmed {
                    cleared = Some(t.elapsed().as_millis() as u64);
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.prompter.play("vinyl_brake");
        match cleared {
            Some(ms) if ms <= within_ms => {
                self.log(&format!("ok: BLACKOUT via {via}: /api/live off and dark after {ms} ms (limit {within_ms} ms)"));
                Ok(())
            }
            Some(ms) => {
                self.log(&format!("UNEXPECTED: BLACKOUT via {via}: /api/live took {ms} ms to clear (limit {within_ms} ms)"));
                Err(format!("/api/live took {ms} ms to clear after a {via} blackout"))
            }
            None => {
                self.log(&format!("UNEXPECTED: BLACKOUT via {via}: /api/live never cleared ({last})"));
                Err(format!("/api/live never cleared after a {via} blackout"))
            }
        }
    }

    /// Poll `/api/state` or `/api/live` until every check holds.
    fn expect_api(&mut self, what: &str, source: &str, equals: &Map<String, Value>, contains: &Map<String, Value>, within_ms: u64) -> Result<(), String> {
        let t = Instant::now();
        let until = t + Duration::from_millis(within_ms);
        let mut miss = String::new();
        loop {
            let doc = if source == "live" { self.api.get("/api/live") } else { self.api.state() };
            if let Ok(d) = doc {
                miss = equals
                    .iter()
                    .filter(|(k, v)| at(&d, k) != Some(*v))
                    .map(|(k, v)| format!("{k}={} (want {v})", at(&d, k).cloned().unwrap_or(Value::Null)))
                    .chain(contains.iter().filter_map(|(k, v)| {
                        let have = at(&d, k).map(|x| x.as_str().map(str::to_string).unwrap_or_else(|| x.to_string())).unwrap_or_default();
                        let want = v.as_str().unwrap_or_default();
                        (!have.contains(want)).then(|| format!("{k}={have:?} (want text {want:?})"))
                    }))
                    .collect::<Vec<_>>()
                    .join(", ");
                if miss.is_empty() {
                    self.log(&format!("ok: {what} ({} ms)", t.elapsed().as_millis()));
                    return Ok(());
                }
            }
            if Instant::now() >= until {
                break;
            }
            self.wait(Duration::from_millis(50));
        }
        self.log(&format!("UNEXPECTED: {what}: {miss}"));
        Err(format!("{what}: {miss}"))
    }

    /// Test cue, set the cap, ARM -> LASER ON, and verify it took.
    ///
    /// Already LASER ON: only the cue and cap change. No ARM step, so nothing on the USB
    /// side toggles output (a re-arm can re-latch the cube dark).
    fn laser_on(&mut self, cap: f64, cue_id: usize) -> Result<(), String> {
        let already = self.state().and_then(|s| at(&s, "output_state").cloned()) == Some(json!("laser_on"));
        self.post("/api/cue", &json!({ "id": cue_id }))?;
        let mut ch = Map::new();
        ch.insert("brightness_cap".into(), json!(cap));
        self.set_safety(&ch)?;
        if already {
            let want = Cond { output_state: Some("laser_on".into()), usb_connected: Some(true), brightness_cap: Some(cap) };
            return self.expect(&format!("already LASER ON: cue {cue_id} at {:.0}%, no re-arm", cap * 100.0), &want, 0);
        }
        self.post("/api/arm_step", &json!({}))?;
        self.post("/api/laser_on", &json!({}))?;
        let want = Cond { output_state: Some("laser_on".into()), usb_connected: Some(true), brightness_cap: Some(cap) };
        self.expect(&format!("LASER ON at {:.0}% (cue {cue_id})", cap * 100.0), &want, 0)
    }

    /// One hands-on gate. Nothing may emit while the operator works, so DISARM first.
    fn gate(&mut self, steps: &[String], cue: &str, change: Option<&PhysicalChange>) -> Result<bool, String> {
        if self.server_up {
            let out = self.state().and_then(|s| at(&s, "output_state").and_then(Value::as_str).map(str::to_string));
            if out.as_deref() != Some("disarmed") {
                self.blackout("before a hands-on gate", false)?;
            }
        }
        if !self.s.mode.auto {
            if let Some(tool) = self.s.gate_tool.clone().filter(|t| t.exists()) {
                return self.gate_script(&tool, steps, cue);
            }
        }
        let list: Vec<String> = steps.iter().enumerate().map(|(k, s)| format!("{}. {s}", k + 1)).collect();
        let text = format!(
            "Is now a good time? Then do these, in order:\n\n{}\n\nYES when every step is done. NO stops the run.",
            list.join("\n")
        );
        Ok(self.prompt(&text, false, cue, change)? == Some(true))
    }

    /// `nick-gate.ps1`: "good time?" (with snooze), then one Done / Not now list. No timeout.
    fn gate_script(&mut self, tool: &Path, steps: &[String], cue: &str) -> Result<bool, String> {
        self.popup_no += 1;
        self.popup_total = self.popup_total.max(self.popup_no + 1);
        self.gates += 1;
        let steps_file = self.s.evidence.join(format!("gate-{}-steps.txt", self.gates));
        let ans = self.s.evidence.join(format!("gate-{}-ans.txt", self.gates));
        let _ = std::fs::remove_file(&ans);
        let mut bytes = vec![0xEF, 0xBB, 0xBF];
        bytes.extend_from_slice(steps.join("\r\n").as_bytes());
        std::fs::write(&steps_file, bytes).map_err(|e| format!("write {}: {e}", steps_file.display()))?;
        self.log(&format!("GATE #{} via {} [{}]: {}", self.popup_no, tool.display(), cue, steps.join(" / ")));
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-STA", "-WindowStyle", "Hidden", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(tool)
            .arg("-StepsFile")
            .arg(&steps_file)
            .arg("-AnsFile")
            .arg(&ans)
            .arg("-Title")
            .arg(&self.wt.title)
            .arg("-Cue")
            .arg(cue);
        if let Some(d) = &self.s.sfx_dir {
            c.arg("-SfxDir").arg(d);
        }
        let mut child = c.spawn().map_err(|e| format!("could not start {}: {e}", tool.display()))?;
        loop {
            if let Ok(t) = std::fs::read_to_string(&ans) {
                let first = t.trim_start_matches('\u{feff}').lines().next().unwrap_or("").trim().to_string();
                if !first.is_empty() {
                    let _ = child.wait();
                    self.log(&format!("  -> {first}"));
                    return if first == "Done" { Ok(true) } else { Err(format!("gate pop-up: {first}")) };
                }
            }
            if let Ok(Some(st)) = child.try_wait() {
                if !ans.exists() {
                    return Err(format!("gate pop-up closed without an answer ({st})"));
                }
            }
            if self.server_up {
                self.api.heartbeat();
            }
            std::thread::sleep(HEARTBEAT_EVERY);
        }
    }

    /// Poll `/api/live` until a verdict (matching `want`, if given) or the deadline.
    ///
    /// Only verdicts stamped at least `CAM_SETTLE` after this call count: a frame from before
    /// the last output change (an old LIGHT before a re-arm, say) must never pass a check.
    /// camwatch stamps whole seconds (rounded down), so this errs on the side of waiting.
    fn read_cam(&mut self, wait_ms: u64, want: Option<bool>) -> CamRead {
        let start = Instant::now();
        let until = start + Duration::from_millis(wait_ms.max(CAM_SETTLE.as_millis() as u64 + 2000));
        loop {
            let cam = self.api.get("/api/live").ok().and_then(|v| v.get("cam").cloned()).filter(|c| !c.is_null());
            let Some(cam) = cam else {
                return CamRead::Missing;
            };
            let verdict = cam.get("verdict").and_then(Value::as_str).unwrap_or("").to_string();
            let age = cam.get("age_s").and_then(Value::as_f64).unwrap_or(-1.0);
            let last = format!("{verdict} (age {age:.1} s)");
            let after_start = start.elapsed().as_secs_f64() - age;
            if after_start < CAM_SETTLE.as_secs_f64() {
                if Instant::now() >= until {
                    return CamRead::Unusable(format!("{last}, nothing newer than the last change"));
                }
                if self.server_up {
                    self.api.heartbeat();
                }
                std::thread::sleep(HEARTBEAT_EVERY);
                continue;
            }
            if let Some(l) = classify_cam(&cam) {
                if want.is_none_or(|w| w == l) {
                    return CamRead::Seen(l, last);
                }
            }
            if Instant::now() >= until {
                return match classify_cam(&cam) {
                    Some(l) => CamRead::Seen(l, last),
                    None => CamRead::Unusable(last),
                };
            }
            if self.server_up {
                self.api.heartbeat();
            }
            std::thread::sleep(HEARTBEAT_EVERY);
        }
    }

    fn cam_missing(&mut self, what: &str) -> Result<(), String> {
        if self.s.mode.live && !self.s.no_cam {
            return Err(format!("no camera verdict in /api/live for '{what}' (run with --cam-url or --camwatch-log, or --no-cam to skip)"));
        }
        self.log(&format!("camera check skipped (no camera feed): {what}"));
        Ok(())
    }

    fn expect_cam(&mut self, what: &str, light: bool, wait_ms: u64) -> Result<(), String> {
        let want = if light { "LIGHT" } else { "DARK" };
        match self.read_cam(wait_ms, Some(light)) {
            CamRead::Missing => self.cam_missing(what),
            CamRead::Seen(l, v) if l == light => {
                self.log(&format!("ok: cam {want}: {what} [{v}]"));
                self.capture(&format!("cam-{}", if light { "light" } else { "dark" }));
                Ok(())
            }
            CamRead::Seen(_, v) | CamRead::Unusable(v) => {
                self.log(&format!("UNEXPECTED: cam wanted {want}, saw {v}: {what}"));
                self.capture("cam-unexpected");
                Err(format!("camera: {what}: expected {want}, saw {v}"))
            }
        }
    }

    fn relatch_note(&mut self, line: &str) {
        self.log(&format!("RELATCH {line}"));
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(self.s.evidence.join("relatch.txt")) {
            let _ = writeln!(f, "{} {line}", clock());
        }
    }

    fn relatch_check(&mut self, trigger: &str, cap: f64, cue_id: usize, rearm: &[String], wait_ms: u64) -> Result<(), String> {
        self.laser_on(cap, cue_id)?;
        match self.read_cam(wait_ms, Some(true)) {
            CamRead::Missing => {
                self.relatch_note(&format!("{trigger}: NOT CHECKED (no camera feed)"));
                self.cam_missing(&format!("re-latch probe after {trigger}"))
            }
            CamRead::Unusable(v) => {
                self.relatch_note(&format!("{trigger}: UNKNOWN (camera: {v})"));
                Err(format!("camera gave no usable verdict after {trigger}: {v}"))
            }
            CamRead::Seen(true, v) => {
                self.relatch_note(&format!("{trigger}: did NOT re-latch (light after re-arm) [{v}]"));
                Ok(())
            }
            CamRead::Seen(false, v) => {
                self.relatch_note(&format!("{trigger}: RE-LATCHED (dark after re-arm) [{v}]"));
                self.rearm_after_dark(&format!("re-latched by {trigger}"), cap, cue_id, rearm, wait_ms)
            }
        }
    }

    /// The cube went dark on its own: blackout, GREEN gate at once, LASER ON, need LIGHT.
    fn rearm_after_dark(&mut self, why: &str, cap: f64, cue_id: usize, rearm: &[String], wait_ms: u64) -> Result<(), String> {
        self.capture("went-dark");
        self.blackout(why, false)?;
        if !self.gate(rearm, "riser_wobble", None)? {
            return Err(format!("operator stopped at the re-arm ({why})"));
        }
        self.laser_on(cap, cue_id)?;
        self.expect_cam(&format!("light again after GREEN ({why})"), true, wait_ms)
    }

    /// Stage-change camera check (see `Op::EnsureLight`).
    fn ensure_light(&mut self, what: &str, cap: f64, cue_id: usize, rearm: &[String], wait_ms: u64) -> Result<(), String> {
        match self.read_cam(wait_ms, Some(true)) {
            CamRead::Missing => self.cam_missing(what),
            CamRead::Seen(true, v) => {
                self.log(&format!("ok: cam LIGHT at stage change: {what} [{v}]"));
                Ok(())
            }
            CamRead::Unusable(v) => Err(format!("camera gave no usable verdict at {what}: {v}")),
            CamRead::Seen(false, v) => {
                self.relatch_note(&format!("UNEXPECTED DARK at {what}: cube latched off on its own [{v}]"));
                self.rearm_after_dark(&format!("dark at {what}"), cap, cue_id, rearm, wait_ms)
            }
        }
    }

    fn camera_preview(&mut self) -> Result<(), String> {
        if self.s.mode.auto {
            self.log("camera preview skipped (--auto-confirm)");
            return Ok(());
        }
        if !cfg!(windows) {
            return Err("camera_preview needs Windows".into());
        }
        // The script opens the live stream page when Start-WebcamStream.ps1 owns the camera,
        // otherwise the Windows Camera app (which must be closed again before a frame is taken).
        let out = Command::new("powershell.exe")
            .args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&self.s.camera_tool)
            .args(["-PreviewOnly", "-Json"])
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not open the camera preview: {e}"))?;
        let kind = serde_json::from_slice::<Value>(&out.stdout)
            .ok()
            .and_then(|v| v.get("preview").and_then(Value::as_str).map(str::to_string))
            .ok_or("the camera preview did not open")?;
        self.preview_open = kind == "camera_app";
        self.log(&format!("camera preview: opened ({kind})"));
        self.wait(Duration::from_secs(2));
        Ok(())
    }

    fn close_preview(&mut self) {
        if !self.preview_open {
            return;
        }
        let _ = Command::new("taskkill")
            .args(["/IM", "WindowsCamera.exe", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        self.preview_open = false;
        self.log("camera preview: closed the Windows Camera app");
        self.wait(Duration::from_millis(1500)); // let Windows release the camera
    }

    fn camera_check(&mut self, what: &str, device: Option<&str>, exposure_ms: Option<f64>, min_width: u32) -> Result<(), String> {
        self.close_preview();
        if !cfg!(windows) {
            return Err("camera_check needs Windows".into());
        }
        let mut cmd = Command::new("powershell.exe");
        cmd.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&self.s.camera_tool)
            .arg("-Json")
            .arg("-OutDir")
            .arg(&self.s.evidence);
        if let Some(d) = device {
            cmd.arg("-Device").arg(d);
        }
        if let Some(ms) = exposure_ms {
            cmd.arg("-ExposureMs").arg(ms.to_string());
        }
        let out = cmd
            .stdin(Stdio::null())
            .output()
            .map_err(|e| format!("could not run {}: {e}", self.s.camera_tool.display()))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let _ = std::fs::write(self.s.evidence.join("camera-check.json"), &text);
        let r: Value = match serde_json::from_str(text.trim()) {
            Ok(v) => v,
            Err(_) => {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                self.log(&format!("UNEXPECTED: {what}: the camera check gave no report ({err})"));
                return Err(format!("camera check failed ({what})"));
            }
        };
        let field = |k: &str| r.get(k).and_then(Value::as_str).unwrap_or("-").to_string();
        let problems: Vec<String> = r
            .get("problems")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect())
            .unwrap_or_default();
        let width: u32 = field("resolution").split('x').next().and_then(|w| w.parse().ok()).unwrap_or(0);
        let summary = format!(
            "camera={} frame={} resolution={} exposure={}{}",
            field("deviceUsed"),
            field("framePath"),
            field("resolution"),
            field("exposure"),
            if problems.is_empty() { String::new() } else { format!(" problems=[{}]", problems.join("; ")) }
        );
        if field("result") != "PASS" {
            self.log(&format!("UNEXPECTED: {what}; {summary}"));
            let why = if problems.is_empty() { String::new() } else { format!(": {}", problems.join("; ")) };
            return Err(format!("camera check failed ({what}){why}"));
        }
        if width < min_width {
            self.log(&format!("UNEXPECTED: {what}: frame is {width} px wide, need {min_width}; {summary}"));
            return Err(format!("camera frame too small ({what})"));
        }
        self.log(&format!("ok: {what}; {summary}"));
        Ok(())
    }

    fn finish(mut self, why: &str, passed: bool) -> Outcome {
        self.close_preview();
        let _ = self.blackout(why, false);
        if self.server_up {
            let _ = self.api.post("/api/usb/disconnect", &json!({}));
        }
        self.stop_server();
        let cue = if passed { "first_light_drop" } else { "vinyl_brake" };
        let (text, change) = finish_prompt(why, self.wt.uses_laser);
        let _ = self.prompt(&text, true, cue, change.as_ref());
        self.physical = Physical { usb: self.physical.usb, ..Physical::SAFE };
        self.log(&format!("END: {why}"));
        self.prompter.end(why, passed);
        let result = json!({
            "walkthrough": self.wt.name,
            "result": if passed { "passed" } else { "stopped" },
            "reason": why,
            "live": self.s.mode.live,
            "hardware": self.s.mode.hardware,
            "auto_confirm": self.s.mode.auto,
            "popups_shown": self.popup_no,
            "elapsed_sec": self.t0.elapsed().as_secs_f64(),
            "finished_utc": clock(),
        });
        let _ = std::fs::write(self.s.evidence.join("result.json"), serde_json::to_vec_pretty(&result).unwrap_or_default());
        match super::report::build(&self.s.evidence) {
            Ok(r) => {
                let _ = std::fs::write(self.s.evidence.join("report.md"), r);
            }
            Err(e) => eprintln!("report.md not written: {e}"),
        }
        // Safety receipt (T92): receipt.json + receipt.md, every run.
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        if let Err(e) = super::receipt::write(&self.s.evidence, super::receipt::local_pause_info(self.s.lock_dir.as_deref().unwrap_or(&cwd))) {
            eprintln!("receipt not written: {e}");
        }
        if passed {
            Outcome::Passed
        } else {
            Outcome::Stopped(why.to_string())
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        // Panics and early returns still end blacked out with the server stopped.
        emergency_stop();
        let _ = std::fs::remove_dir_all(&self.library);
    }
}

/// The clip files `import_clips` reads from a `--clips` folder, in name order.
pub fn clip_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("--clips {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| ["llvclip", "ild", "svg"].iter().any(|k| x.eq_ignore_ascii_case(k))))
        .collect();
    if files.is_empty() {
        return Err(format!("--clips {}: no .llvclip, .ild or .svg file in it", dir.display()));
    }
    files.sort();
    Ok(files)
}

/// The closing pop-up. A laser walkthrough always ends with keys OFF and the E-stop in.
fn finish_prompt(why: &str, uses_laser: bool) -> (String, Option<PhysicalChange>) {
    if uses_laser {
        (
            format!("{why}\n\nThe laser is blacked out and the software is disconnected.\n\nNow: turn BOTH keys OFF and press the E-stop in. Click OK when done."),
            Some(PhysicalChange { keys: Some(super::spec::Keys::Off), estop: Some(super::spec::Estop::Pressed), usb: None }),
        )
    } else {
        (format!("{why}\n\nNo laser was used in this check. Leave BOTH keys OFF and the E-stop pressed in.\n\nClick OK to close."), None)
    }
}

/// Stage names in order, each with its number of prompts.
fn stage_list(wt: &Walkthrough) -> Vec<(String, usize)> {
    let mut out: Vec<(String, usize)> = Vec::new();
    for st in &wt.steps {
        match &st.op {
            Op::Stage { name } => out.push((name.clone(), 0)),
            op if op.is_prompt() => match out.last_mut() {
                Some(last) => last.1 += 1,
                None => out.push((String::new(), 1)),
            },
            _ => {}
        }
    }
    out
}

/// UTC wall clock `YYYY-MM-DD HH:MM:SSZ` without extra dependencies.
pub fn clock() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let (y, m, d) = civil(secs / 86_400);
    let t = secs % 86_400;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}Z", t / 3600, t / 60 % 60, t % 60)
}

/// `YYYY-MM-DD` and `HHMMSS` (UTC) for folder names.
pub fn stamp() -> (String, String) {
    let c = clock();
    (c[..10].to_string(), c[11..19].replace(':', ""))
}

fn civil(days: u64) -> (i64, u32, u32) {
    // Howard Hinnant's days-to-civil algorithm.
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The whole prompt list, in order, with each header as the runner expects it to
/// look (cube state predicted from the steps; at run time it is read live).
pub fn plan_text(wt: &Walkthrough, mode: RunMode) -> String {
    let mut out = String::new();
    let total = wt.prompt_count() + 1;
    out.push_str(&format!(
        "{} ({}) for {}\nMode: {} | {} | {} pop-ups | about {} min\n{}\n\n",
        wt.title,
        wt.name,
        wt.operator,
        if mode.live { "LIVE" } else { "DRY RUN - keys stay OFF" },
        if mode.hardware { "hardware (--allow-usb)" } else { "simulator" },
        total,
        (wt.est_total_sec() / 60.0).ceil(),
        wt.description
    ));
    let mut st = json!({"output_state":"disarmed","usb":{"connected":false},"safety":{"brightness_cap":0.10}});
    let mut server_up = false;
    let mut physical = Physical::SAFE;
    let mut stage = String::new();
    let mut n = 0;
    let mut left = wt.est_total_sec();
    let shown = |p: Physical| if mode.live { p } else { Physical { usb: p.usb, ..Physical::SAFE } };
    let emit = |out: &mut String, n: usize, stage: &str, left: f64, p: Physical, ch: Option<&PhysicalChange>, st: &Value, up: bool, text: &str, ok: bool, cue: &str| {
        let dry_ch = ch.map(|c| PhysicalChange { keys: None, estop: None, usb: c.usb });
        let v = view::build(&ViewInput {
            title: &wt.title,
            live: mode.live,
            hardware: mode.hardware,
            stage,
            popup_no: n,
            popup_total: total,
            secs_left: left,
            physical: p,
            change: if mode.live { ch } else { dry_ch.as_ref() },
            state: up.then_some(st),
            server_up: up,
            text,
            ok_only: ok,
            cue,
        });
        out.push_str(&format!("[{n}] {}  (sfx: {cue})\n{}\n\n", v.title, v.body));
    };
    for step in &wt.steps {
        match &step.op {
            Op::Stage { name } => stage = name.clone(),
            Op::Ask { text, cue, dry_text, set_physical, .. } => {
                n += 1;
                let t = if mode.live { text } else { dry_text.as_ref().unwrap_or(text) };
                emit(&mut out, n, &stage, left, shown(physical), set_physical.as_ref(), &st, server_up, t, false, cue);
                if let Some(ch) = set_physical {
                    physical = physical.apply(ch);
                    if ch.usb == Some(Cable::Unplugged) && mode.hardware {
                        st["usb"]["connected"] = json!(false);
                        st["output_state"] = json!("disarmed");
                    }
                }
            }
            Op::Tell { text, cue, dry_text } => {
                n += 1;
                let t = if mode.live { text } else { dry_text.as_ref().unwrap_or(text) };
                emit(&mut out, n, &stage, left, shown(physical), None, &st, server_up, t, true, cue);
            }
            Op::FindLight { ladder, text, cue, dry_text, .. } => {
                let t = if mode.live { text } else { dry_text.as_ref().unwrap_or(text) };
                for (k, cap) in ladder.iter().enumerate() {
                    n += 1;
                    st["safety"]["brightness_cap"] = json!(cap);
                    let shown_t = format!(
                        "{}\n\n[find_light rung {} of {}: YES settles here; I DON'T SEE ANYTHING goes to the next rung{}]",
                        t.replace("{cap%}", &format!("{}", (cap * 100.0).round() as i64)),
                        k + 1,
                        ladder.len(),
                        if k + 1 == ladder.len() { " (none left: the run stops)" } else { "" }
                    );
                    emit(&mut out, n, &stage, left, shown(physical), None, &st, server_up, &shown_t, false, cue);
                }
            }
            Op::StartServer {} => {
                server_up = true;
                st["usb"]["connected"] = json!(mode.hardware);
                st["output_state"] = json!("disarmed");
            }
            Op::StopServer {} => server_up = false,
            Op::LaserOn { cap, .. } => {
                st["output_state"] = json!("laser_on");
                st["safety"]["brightness_cap"] = json!(cap);
            }
            Op::SetSafety { changes } => {
                if let Some(c) = changes.get("brightness_cap") {
                    st["safety"]["brightness_cap"] = c.clone();
                }
            }
            Op::Blackout { .. } | Op::WatchdogTest { .. } | Op::TryLaserOn {} | Op::BlackoutCheck { .. } => {
                st["output_state"] = json!("disarmed")
            }
            Op::Post { path, .. } => match path.as_str() {
                "/api/usb/connect" => {
                    st["usb"]["connected"] = json!(mode.hardware);
                    st["output_state"] = json!("disarmed");
                }
                "/api/blackout" => {
                    if st["output_state"] == json!("laser_on") {
                        st["output_state"] = json!("armed");
                    }
                }
                "/api/usb/disconnect" | "/api/disarm" => {
                    if path == "/api/usb/disconnect" {
                        st["usb"]["connected"] = json!(false);
                    }
                    st["output_state"] = json!("disarmed");
                }
                _ => {}
            },
            Op::Gate { steps, dry_steps, cue, set_physical, .. } => {
                n += 1;
                let shown_steps = if mode.live { steps } else { dry_steps.as_ref().unwrap_or(steps) };
                st["output_state"] = json!("disarmed");
                let list: Vec<String> = shown_steps.iter().enumerate().map(|(k, s)| format!("{}. {s}", k + 1)).collect();
                let t = format!("[GATE: good time? then Done / Not now; no timeout]\n{}", list.join("\n"));
                emit(&mut out, n, &stage, left, shown(physical), set_physical.as_ref(), &st, server_up, &t, false, cue);
                if let Some(ch) = set_physical {
                    physical = physical.apply(ch);
                }
            }
            Op::RelatchCheck { trigger, cap, rearm_steps, .. } => {
                n += 1;
                st["output_state"] = json!("disarmed"); // the gate blacks out first
                st["safety"]["brightness_cap"] = json!(cap);
                let t = format!(
                    "[ONLY IF the camera sees DARK after re-arming (re-latched by {trigger})]\n{}",
                    rearm_steps.iter().enumerate().map(|(k, s)| format!("{}. {s}", k + 1)).collect::<Vec<_>>().join("\n")
                );
                emit(&mut out, n, &stage, left, shown(physical), None, &st, server_up, &t, false, "riser_wobble");
                st["output_state"] = json!("laser_on");
            }
            Op::EnsureLight { what, cap, rearm_steps, .. } => {
                n += 1;
                let t = format!(
                    "[ONLY IF the camera sees DARK at: {what}]\n{}",
                    rearm_steps.iter().enumerate().map(|(k, s)| format!("{}. {s}", k + 1)).collect::<Vec<_>>().join("\n")
                );
                st["output_state"] = json!("disarmed");
                emit(&mut out, n, &stage, left, shown(physical), None, &st, server_up, &t, false, "riser_wobble");
                st["output_state"] = json!("laser_on");
                st["safety"]["brightness_cap"] = json!(cap);
            }
            Op::Osc { address, args, .. } => match address.as_str() {
                "/lasercube/disarm" => st["output_state"] = json!("disarmed"),
                // T235: OSC blackout cuts the light and stays ARMED.
                "/lasercube/blackout" => {
                    if st["output_state"] == json!("laser_on") {
                        st["output_state"] = json!("armed");
                    }
                }
                "/lasercube/dimmer" => {
                    if let Some(v) = args.first().and_then(Value::as_f64) {
                        st["safety"]["brightness_cap"] = json!(if v > 1.0 { v / 100.0 } else { v });
                    }
                }
                "/lasercube/mode" => st["output_state"] = json!("disarmed"),
                _ => {}
            },
            Op::FinishPass { text } => {
                n += 1;
                let (t, ch) = finish_prompt(text, wt.uses_laser);
                emit(&mut out, n, &stage, left, shown(physical), ch.as_ref(), &st, false, &t, true, "first_light_drop");
            }
            _ => {}
        }
        left = (left - step.est_sec).max(0.0);
    }
    out
}

/// Default evidence folder: `verification/<date>-<name>-<dry|live>-<sim|usb>-<HHMMSS>Z`.
pub fn default_evidence(root: &Path, name: &str, mode: RunMode) -> PathBuf {
    let (date, hms) = stamp();
    root.join("verification").join(format!(
        "{date}-{name}-{}-{}-{hms}Z",
        if mode.live { "live" } else { "dry" },
        if mode.hardware { "usb" } else { "sim" }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_804), (2026, 12, 17));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }
}
