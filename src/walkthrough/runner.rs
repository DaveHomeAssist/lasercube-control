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

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Stopped(String),
}

pub struct Settings {
    pub mode: RunMode,
    pub port: u16,
    pub osc_port: u16,
    pub server_bin: PathBuf,
    pub answer_timeout: Duration,
    pub evidence: PathBuf,
    pub camera_script: Option<PathBuf>,
    pub camera_exposure_ms: Option<f64>,
    /// `camera-check.ps1`, run by `camera_check` steps.
    pub camera_tool: PathBuf,
}

pub struct Runner {
    wt: Walkthrough,
    s: Settings,
    api: Api,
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
            self.log("  (no answer timeout: the software is DISARMED, no light possible)");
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
        if self.api.state().is_ok() {
            return Err(format!(
                "something is already answering on port {}; refusing to drive a server this run did not start",
                self.s.port
            ));
        }
        let out = File::create(self.s.evidence.join("serve-stdout.txt")).map_err(|e| e.to_string())?;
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
        cmd.env("RUST_LOG", "debug").stdin(Stdio::null()).stdout(out).stderr(err);
        let child = cmd.spawn().map_err(|e| format!("could not start {}: {e}", self.s.server_bin.display()))?;
        self.log(&format!(
            "server PID {} (serve --port {} --osc-port {}{})",
            child.id(),
            self.s.port,
            self.s.osc_port,
            if self.s.mode.hardware { " --allow-usb" } else { "" }
        ));
        *SERVER.lock().unwrap() = Some(child);
        SERVER_PORT.store(self.s.port, Ordering::SeqCst);
        self.server_up = true;
        let until = Instant::now() + Duration::from_secs(10);
        while Instant::now() < until {
            if self.api.state().is_ok() {
                std::thread::sleep(Duration::from_millis(500)); // let the startup USB connect settle
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err("server did not come up within 10 s".into())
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
                let s = self.state();
                let v = s.as_ref().and_then(|s| at(s, path)).cloned().unwrap_or(Value::Null);
                self.log(&format!("record {path} = {v}"));
            }
            Op::LaserOn { cap, cue_id, use_found } => {
                // Validation keeps every find_light rung within the cap limit, so the found value is too.
                let cap = &(if *use_found { self.found_cap.unwrap_or(*cap) } else { *cap });
                self.post("/api/cue", &json!({ "id": cue_id }))?;
                let mut ch = Map::new();
                ch.insert("brightness_cap".into(), json!(cap));
                self.set_safety(&ch)?;
                self.post("/api/arm_step", &json!({}))?;
                self.post("/api/laser_on", &json!({}))?;
                let want = Cond { output_state: Some("laser_on".into()), usb_connected: Some(true), brightness_cap: Some(*cap) };
                self.expect(&format!("LASER ON at {:.0}% (cue {cue_id})", cap * 100.0), &want, 0)?;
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
            Op::WatchdogTest { cue, max_wait_ms } => {
                self.log("watchdog test: heartbeats stopped");
                self.prompter.play(cue);
                let t = Instant::now();
                let until = t + Duration::from_millis(*max_wait_ms);
                let mut disarmed = false;
                while Instant::now() < until {
                    if self.api.state().ok().and_then(|s| at(&s, "output_state").cloned()) == Some(json!("disarmed")) {
                        disarmed = true;
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                let ms = t.elapsed().as_millis();
                if !disarmed {
                    self.log(&format!("UNEXPECTED: watchdog did not disarm within {ms} ms"));
                    return Err("watchdog did not disarm".into());
                }
                self.log(&format!("ok: watchdog disarmed after {ms} ms"));
            }
            Op::Sfx { cue } => self.prompter.play(cue),
            Op::Log { msg } => self.log(msg),
            Op::CameraPreview {} => self.camera_preview()?,
            Op::CameraCheck { what, device, exposure_ms, min_width } => {
                self.camera_check(what, device.as_deref(), *exposure_ms, *min_width)?
            }
            Op::FinishPass { .. } => unreachable!("handled in run()"),
        }
        Ok(())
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
    }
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
            Op::Blackout { .. } | Op::WatchdogTest { .. } | Op::TryLaserOn {} => st["output_state"] = json!("disarmed"),
            Op::Post { path, .. } => match path.as_str() {
                "/api/usb/connect" => {
                    st["usb"]["connected"] = json!(mode.hardware);
                    st["output_state"] = json!("disarmed");
                }
                "/api/usb/disconnect" | "/api/blackout" | "/api/disarm" => {
                    if path == "/api/usb/disconnect" {
                        st["usb"]["connected"] = json!(false);
                    }
                    st["output_state"] = json!("disarmed");
                }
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
