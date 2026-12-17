//! Simulator-only dry runs of the shipped walkthroughs. No hardware, no --allow-usb.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_lasercube-control");

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/walkthrough").join(name)
}

fn evidence(tag: &str) -> PathBuf {
    let d = evidence_dir(tag);
    let _ = std::fs::remove_dir_all(&d);
    d
}

/// The same folder as `evidence(tag)`, without clearing it.
fn evidence_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!("lc-walkthrough-{tag}-{}", std::process::id()))
}

/// Run a dry, simulator-only, auto-confirmed walkthrough. Returns (exit code, timeline, result.json).
fn dry_run(name: &str, port: u16, extra: &[&str]) -> (i32, String, serde_json::Value) {
    let ev = evidence(&format!("{port}"));
    let out = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(file(name))
        .args(["--auto-confirm", "--auto-delay-ms", "100", "--port", &port.to_string(), "--osc-port", &(port + 1000).to_string()])
        .arg("--evidence")
        .arg(&ev)
        .args(extra)
        .output()
        .expect("run walkthrough");
    let timeline = std::fs::read_to_string(ev.join("timeline.txt")).unwrap_or_default();
    let result = std::fs::read_to_string(ev.join("result.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(serde_json::Value::Null);
    assert!(ev.join("plan.txt").exists(), "plan.txt written");
    (out.status.code().unwrap_or(-1), timeline, result)
}

/// Every test in this binary uses its own fixed ports (engine `port`, OSC
/// `port + 1000`, window `port + 1`): tests run in parallel threads, so a shared
/// port would let one test's server answer another's `port_answers` check.
fn port_answers(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[test]
fn checklist_b_dry_run_passes_in_simulator() {
    let (code, tl, res) = dry_run("checklist-b-first-light.json", 18_811, &[]);
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    assert_eq!(res["live"], false);
    assert_eq!(res["hardware"], false);
    // Simulator only: the server was never given --allow-usb.
    assert!(!tl.contains("--allow-usb"), "{tl}");
    // Every prompt in a dry run shows keys OFF, E-stop in, no light expected.
    let asks: Vec<&str> = tl.lines().filter(|l| l.contains("ASK #")).collect();
    assert_eq!(asks.len(), 32);
    for a in &asks {
        assert!(a.contains("keys=OFF estop=PRESSED IN"), "{a}");
        assert!(a.contains("light_expected=NO"), "{a}");
    }
    assert!(tl.contains("ok: watchdog disarmed after"), "{tl}");
    assert!(tl.contains("record telemetry.zone_clipped_points = 0"), "{tl}");
    assert!(tl.contains("ok: cap now 25% and still LASER ON"), "{tl}");
    assert!(!port_answers(18_811), "server left running");
}

#[test]
fn checklist_b_no_answer_blacks_out_and_stops() {
    // Pop-up 9 asks whether first light looked right; answering No must end the run.
    let (code, tl, res) = dry_run("checklist-b-first-light.json", 18_821, &["--auto-no-at", "9"]);
    assert_eq!(code, 2, "{tl}");
    assert_eq!(res["result"], "stopped");
    assert_eq!(res["reason"], "Stopped: first light looked wrong");
    let after_no = tl.split("auto").count(); // sanity: there is a timeline
    assert!(after_no > 0);
    let no_line = tl.lines().position(|l| l.ends_with("-> No")).expect("a No answer");
    let rest: Vec<&str> = tl.lines().skip(no_line + 1).collect();
    assert!(rest[0].contains("BLACKOUT (Stopped: first light looked wrong) -> OK; state=\"disarmed\""), "{}", rest[0]);
    assert!(rest.iter().any(|l| l.contains("server stopped")));
    // No further LASER ON after the No.
    assert!(!rest.iter().any(|l| l.contains("LASER ON at")));
    assert!(!port_answers(18_821), "server left running");
    let rep = std::fs::read_to_string(evidence_dir("18821").join("report.md")).expect("report.md written");
    assert!(rep.contains("🔴 STOPPED") && rep.contains("Stopped: first light looked wrong"), "{rep}");
    assert!(rep.contains("🔴 stopped here"), "{rep}");
}

#[test]
fn checklist_a_step5_dry_run_passes_in_simulator() {
    let (code, tl, res) = dry_run("checklist-a-step5-unplug.json", 18_831, &[]);
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    assert!(tl.contains("ok: still DISARMED after replug (no auto re-arm)"), "{tl}");
    assert!(!port_answers(18_831));
}

/// A stand-in for camera-check.ps1 that reports `result` without touching a real camera.
#[cfg(windows)]
fn fake_camera(tag: &str, result: &str) -> PathBuf {
    let dir = evidence(&format!("fakecam-{tag}"));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("fake-camera.ps1");
    let frame = if result == "PASS" { "C:/fake/frame.jpg" } else { "" };
    let problems = if result == "PASS" { "" } else { "'Windows sees no video capture device.'" };
    std::fs::write(
        &p,
        format!(
            "param([switch]$Json,[string]$OutDir,[string]$Device,[double]$ExposureMs)\n\
             @{{ result='{result}'; deviceUsed='Fake Cam'; framePath='{frame}'; resolution='1920x1080'; exposure='auto'; problems=@({problems}) }} | ConvertTo-Json\n"
        ),
    )
    .unwrap();
    p
}

#[cfg(windows)]
#[test]
fn webcam_check_passes_and_never_starts_the_laser_server() {
    let cam = fake_camera("pass", "PASS");
    let (code, tl, res) = dry_run("webcam-check.json", 18_841, &["--camera-script", cam.to_str().unwrap()]);
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    assert!(tl.contains("ok: test frame of the wall; camera=Fake Cam"), "{tl}");
    assert!(tl.contains("camera preview skipped (--auto-confirm)"), "{tl}");
    assert!(!tl.contains("server PID"), "{tl}");
    assert!(tl.contains("No laser was used in this check"), "{tl}");
    assert!(!port_answers(18_841));
}

#[cfg(windows)]
#[test]
fn webcam_check_stops_when_no_camera_is_found() {
    let cam = fake_camera("fail", "FAIL");
    let (code, tl, res) = dry_run("webcam-check.json", 18_855, &["--camera-script", cam.to_str().unwrap()]);
    assert_eq!(code, 2, "{tl}");
    assert_eq!(res["result"], "stopped");
    assert!(res["reason"].as_str().unwrap().contains("no video capture device"), "{res}");
}

#[test]
fn unsafe_command_lines_are_refused() {
    let run = |args: &[&str]| {
        Command::new(BIN)
            .args(["walkthrough", "run"])
            .arg(file("checklist-b-first-light.json"))
            .args(args)
            .output()
            .unwrap()
            .status
            .code()
    };
    // Auto-confirm can never answer a LIVE run.
    assert_eq!(run(&["--live", "--hardware", "--auto-confirm", "--port", "18845"]), Some(1));
    // LIVE needs the real cube.
    assert_eq!(run(&["--live", "--port", "18846"]), Some(1));
    // The everyday engine port is off limits.
    assert_eq!(run(&["--auto-confirm", "--port", "8765"]), Some(1));
    // First light above 10% is refused, even from the command line.
    assert_eq!(run(&["--auto-confirm", "--port", "18847", "--set", "ramp=0.2,0.3"]), Some(1));
    // The keys-OFF unplug test refuses --live.
    let a = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(file("checklist-a-step5-unplug.json"))
        .args(["--live", "--hardware", "--port", "18848"])
        .output()
        .unwrap();
    assert_eq!(a.status.code(), Some(1));
}

#[test]
fn plan_and_validate_work_without_a_server() {
    let v = Command::new(BIN).args(["walkthrough", "validate"]).arg(file("checklist-b-first-light.json")).output().unwrap();
    assert!(v.status.success());
    let p = Command::new(BIN)
        .args(["walkthrough", "plan"])
        .arg(file("checklist-b-first-light.json"))
        .args(["--live", "--hardware"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&p.stdout);
    assert!(text.contains("*** LIVE TEST - REAL LASER LIGHT POSSIBLE ***"));
    assert!(text.contains("THIS STEP CHANGES IT TO: KEYS ON / E-STOP RELEASED, HAND ON IT"));
    assert!(text.contains("LIGHT EXPECTED RIGHT NOW: YES - hand on the E-stop"));
}

// ---------- window prompter: drive the page's HTTP protocol without a browser ----------

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

fn http(port: u16, method: &str, path: &str, origin: Option<u16>, body: &str) -> Option<(u16, String)> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n");
    if let Some(o) = origin {
        req.push_str(&format!("Origin: http://127.0.0.1:{o}\r\nContent-Type: application/json\r\n"));
    }
    req.push_str(&format!("Content-Length: {}\r\n\r\n{body}", body.len()));
    s.write_all(req.as_bytes()).ok()?;
    let mut t = String::new();
    s.read_to_string(&mut t).ok()?;
    let code = t.split_whitespace().nth(1)?.parse().ok()?;
    Some((code, t.split_once("\r\n\r\n").map(|x| x.1.to_string()).unwrap_or_default()))
}

fn view(win: u16) -> Option<serde_json::Value> {
    http(win, "GET", "/view", None, "").and_then(|(_, b)| serde_json::from_str(&b).ok())
}

/// A window-prompter run that cleans up after itself. If a test panics mid-run,
/// Drop kills the runner and its simulator server, so one failure can't leave
/// servers on the fixed test ports and fail every later run ("port already
/// answering").
struct Run {
    child: Child,
    ev: PathBuf,
}

impl std::ops::Deref for Run {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}

impl std::ops::DerefMut for Run {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        if matches!(self.child.try_wait(), Ok(None)) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        // Only after a failed test: the server PID may be orphaned. (On a normal
        // finish the runner has already stopped it, and its PID may be reused.)
        if std::thread::panicking() {
            let tl = std::fs::read_to_string(self.ev.join("timeline.txt")).unwrap_or_default();
            if let Some(pid) = tl.split("server PID ").nth(1).and_then(|r| r.split_whitespace().next()) {
                if pid.chars().all(|c| c.is_ascii_digit()) {
                    let _ = Command::new("kill").arg(pid).status();
                }
            }
        }
    }
}

fn spawn_window_run(name: &str, port: u16, win: u16, extra: &[&str]) -> (Run, PathBuf) {
    let ev = evidence(&format!("win{port}"));
    let child = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(file(name))
        .args(["--prompter", "window", "--no-open", "--mute-sfx", "--port", &port.to_string()])
        .args(["--osc-port", &(port + 1000).to_string(), "--window-port", &win.to_string()])
        .arg("--evidence")
        .arg(&ev)
        .args(extra)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    (Run { child, ev: ev.clone() }, ev)
}

/// Wait for prompt number `n` to be on screen; returns its seq and view.
fn wait_prompt(win: u16, n: u64) -> (u64, serde_json::Value) {
    let until = Instant::now() + Duration::from_secs(20);
    while Instant::now() < until {
        if let Some(v) = view(win) {
            if v["view"]["popup_no"].as_u64() == Some(n) {
                return (v["seq"].as_u64().unwrap(), v["view"].clone());
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("prompt {n} never appeared");
}

fn answer_yes(win: u16, seq: u64) {
    std::thread::sleep(Duration::from_millis(650)); // the window ignores a Yes in the first 600 ms
    let (code, _) = http(win, "POST", "/answer", Some(win), &format!(r#"{{"seq":{seq},"yes":true}}"#)).unwrap();
    assert_eq!(code, 200);
}

fn wait_exit(c: &mut Child, secs: u64) -> i32 {
    let until = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < until {
        if let Some(s) = c.try_wait().unwrap() {
            return s.code().unwrap_or(-1);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = c.kill();
    panic!("runner did not exit");
}

fn result_of(ev: &Path) -> serde_json::Value {
    serde_json::from_str(&std::fs::read_to_string(ev.join("result.json")).unwrap()).unwrap()
}

#[test]
fn window_full_pass_shows_status_header_fields() {
    let (port, win) = (18_851, 18_852);
    let (mut c, ev) = spawn_window_run("checklist-a-step5-unplug.json", port, win, &[]);
    for n in 1..=5 {
        let (seq, v) = wait_prompt(win, n);
        assert_eq!(v["mode"], "DRY RUN");
        assert_eq!(v["keys"], "OFF");
        assert_eq!(v["light_expected"], false);
        if n == 3 {
            // The unplug prompt: armed in the engine, so the border is amber, never red in a dry run.
            assert_eq!(v["software"], "LASER ON");
            assert_eq!(v["rim"], "armed");
            assert_eq!(v["change"], "USB CABLE UNPLUGGED");
        }
        answer_yes(win, seq);
    }
    assert_eq!(wait_exit(&mut c, 20), 0);
    assert_eq!(result_of(&ev)["result"], "passed");
}

#[test]
fn window_blackout_stops_the_run() {
    let (port, win) = (18_861, 18_862);
    let (mut c, ev) = spawn_window_run("checklist-a-step5-unplug.json", port, win, &[]);
    for n in 1..=2 {
        let (seq, _) = wait_prompt(win, n);
        answer_yes(win, seq);
    }
    let (seq, _) = wait_prompt(win, 3);
    // What the page's NO / BLACKOUT does: engine blackout first (no headers needed), then tell the runner.
    let (code, body) = http(port, "POST", "/api/blackout", None, "{}").unwrap();
    assert_eq!(code, 200);
    assert!(body.contains(r#""output_state":"disarmed""#));
    let (code, _) = http(win, "POST", "/answer", Some(win), &format!(r#"{{"seq":{seq},"yes":false}}"#)).unwrap();
    assert_eq!(code, 200);
    // Final "keys OFF" prompt, then exit 2.
    let (seq, v) = wait_prompt(win, 4);
    assert_eq!(v["ok_only"], true);
    answer_yes(win, seq);
    assert_eq!(wait_exit(&mut c, 20), 2);
    assert_eq!(result_of(&ev)["reason"], "Stopped: unplug not done");
    assert!(!port_answers(port), "server left running");
}

#[test]
fn window_timeout_counts_as_no() {
    let (port, win) = (18_871, 18_872);
    let (mut c, ev) = spawn_window_run("checklist-a-step5-unplug.json", port, win, &["--answer-timeout-sec", "2"]);
    // Prompts while the software is DISARMED wait for the operator (no timeout): wait past 2 s, then answer.
    let (seq, _) = wait_prompt(win, 1);
    std::thread::sleep(Duration::from_millis(3000));
    answer_yes(win, seq);
    let (seq, _) = wait_prompt(win, 2);
    answer_yes(win, seq);
    wait_prompt(win, 3); // engine is LASER ON here: the timeout applies
    // Nobody answers. After 2 s the run stops; the closing prompt also times out.
    assert_eq!(wait_exit(&mut c, 20), 2);
    let r = result_of(&ev);
    assert!(r["reason"].as_str().unwrap_or("").starts_with("Stopped:"), "{r}");
    let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap();
    assert!(tl.contains("(no answer timeout: the software is DISARMED"), "{tl}");
    assert!(tl.contains("TIMEOUT (treated as No)"), "{tl}");
}

#[cfg(unix)]
#[test]
fn window_runner_crash_leaves_the_engine_disarmed() {
    let (port, win) = (18_881, 18_882);
    let (mut c, ev) = spawn_window_run("checklist-a-step5-unplug.json", port, win, &[]);
    for n in 1..=2 {
        let (seq, _) = wait_prompt(win, n);
        answer_yes(win, seq);
    }
    wait_prompt(win, 3); // engine is LASER ON here
    let st = http(port, "GET", "/api/state", None, "").unwrap().1;
    assert!(st.contains(r#""output_state":"laser_on""#));
    // Hard crash: no Drop, no signal handler.
    c.kill().unwrap();
    let _ = c.wait();
    let t = Instant::now();
    // The window's own page is gone with the runner (the page then shows RUNNER LOST and posts a blackout).
    assert!(view(win).is_none());
    // With no heartbeat, the engine watchdog disarms within ~1.5 s even with no page at all.
    let mut disarmed = false;
    while t.elapsed() < Duration::from_secs(3) {
        if http(port, "GET", "/api/state", None, "").is_some_and(|(_, b)| b.contains(r#""output_state":"disarmed""#)) {
            disarmed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    // Clean up the orphaned simulator server.
    let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap();
    let pid = tl.split("server PID ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap().to_string();
    let _ = Command::new("kill").arg(&pid).status();
    assert!(disarmed, "engine still LASER ON {:?} after the runner crashed", t.elapsed());
}

// ---- live-session-v1 and the camera pass check (fake camwatch.jsonl feeds /api/live) ----

/// `YYYY-MM-DDTHH:MM:SSZ` for now (camwatch's timestamp format).
fn iso_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// Appends a fresh verdict every 200 ms; `pick` chooses it from the run's timeline so far.
fn fake_camwatch(tag: &str, ev: PathBuf, pick: fn(&str) -> &'static str) -> (PathBuf, std::sync::Arc<std::sync::atomic::AtomicBool>) {
    use std::io::Write;
    let dir = std::env::temp_dir().join(format!("lc-camwatch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("camwatch.jsonl");
    std::fs::write(&log, "").unwrap();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (l, s) = (log.clone(), stop.clone());
    std::thread::spawn(move || {
        while !s.load(std::sync::atomic::Ordering::SeqCst) {
            let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap_or_default();
            let v = pick(&tl);
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).open(&l) {
                let _ = writeln!(f, "{{\"ts\":\"{}\",\"verdict\":\"{v}\",\"detail\":\"fake\",\"peak\":99}}", iso_now());
            }
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    });
    (log, stop)
}

const MINI_CAM: &str = r#"{"name":"mini-cam","title":"Mini cam","allows_live":true,"steps":[
  {"do":"start_server"},
  {"do":"laser_on","cap":0.1},
  {"do":"expect_cam","what":"light at 10%","light":true,"wait_ms":3000},
  {"do":"blackout","why":"trigger","sfx":false},
  {"do":"relatch_check","trigger":"software blackout + re-arm","cap":0.1,"rearm_steps":["press GREEN once"],"wait_ms":1500},
  {"do":"finish_pass","text":"mini cam passed"}]}"#;

fn mini_cam_run(tag: &str, port: u16, pick: fn(&str) -> &'static str) -> (i32, String, PathBuf) {
    cam_run_with(tag, port, MINI_CAM, pick)
}

fn cam_run_with(tag: &str, port: u16, json: &str, pick: fn(&str) -> &'static str) -> (i32, String, PathBuf) {
    let ev = evidence(tag);
    std::fs::create_dir_all(&ev).unwrap();
    let wt = ev.join("mini-cam.json");
    std::fs::write(&wt, json).unwrap();
    let (log, stop) = fake_camwatch(tag, ev.clone(), pick);
    let out = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(&wt)
        .args(["--auto-confirm", "--auto-delay-ms", "100", "--port", &port.to_string(), "--osc-port", &(port + 1000).to_string()])
        .arg("--evidence")
        .arg(&ev)
        .arg("--camwatch-log")
        .arg(&log)
        .output()
        .expect("run walkthrough");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap_or_default();
    assert!(!port_answers(port), "server left running");
    (out.status.code().unwrap_or(-1), tl, ev)
}

#[test]
fn camera_light_passes_and_records_no_relatch() {
    let (code, tl, ev) = mini_cam_run("cam-light", 18_921, |_| "LIGHT(beam)");
    assert_eq!(code, 0, "{tl}");
    assert!(tl.contains("--camwatch-log"), "{tl}");
    assert!(tl.contains("ok: cam LIGHT: light at 10%"), "{tl}");
    let rl = std::fs::read_to_string(ev.join("relatch.txt")).unwrap();
    assert!(rl.contains("software blackout + re-arm: did NOT re-latch"), "{rl}");
}

#[test]
fn camera_dark_when_light_expected_blacks_out_and_stops() {
    let (code, tl, _) = mini_cam_run("cam-dark", 18_931, |_| "DARK");
    assert_eq!(code, 2, "{tl}");
    assert!(tl.contains("UNEXPECTED: cam wanted LIGHT, saw DARK"), "{tl}");
    let bad = tl.lines().position(|l| l.contains("UNEXPECTED: cam")).unwrap();
    let rest: Vec<&str> = tl.lines().skip(bad + 1).collect();
    let bo = rest.iter().find(|l| l.contains("BLACKOUT (")).expect("a blackout after the bad verdict");
    assert!(bo.contains("BLACKOUT (Stopped: camera: light at 10%") && bo.contains("state=\"disarmed\""), "{bo}");
    assert!(!rest.iter().any(|l| l.contains("LASER ON at")), "{tl}");
}

#[test]
fn camera_relatch_dark_runs_the_green_gate_then_needs_light() {
    // Light until the probe's LASER ON, dark for the probe, light again once the re-arm gate was answered.
    let (code, tl, ev) = mini_cam_run("cam-relatch", 18_941, |tl| {
        let probes = tl.matches("LASER ON at 10%").count();
        if probes == 2 && !tl.contains("RE-LATCHED") {
            "DARK"
        } else {
            "LIGHT(dots)"
        }
    });
    assert_eq!(code, 0, "{tl}");
    let rl = std::fs::read_to_string(ev.join("relatch.txt")).unwrap();
    assert!(rl.contains("software blackout + re-arm: RE-LATCHED"), "{rl}");
    assert!(tl.contains("BLACKOUT (re-latched by software blackout + re-arm) -> OK"), "{tl}");
    assert!(tl.contains("press GREEN once"), "{tl}");
    assert!(tl.contains("ok: cam LIGHT: light again after GREEN"), "{tl}");
}

#[test]
fn live_session_v1_dry_run_passes_in_simulator() {
    let (code, tl, res) = dry_run(
        "live-session-v1.json",
        18_891,
        &["--allow-full-power", "--set", "idle_ms=500", "--set", "usb_gap_ms=500"],
    );
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    let pid = tl.lines().find(|l| l.contains("server PID")).expect("server started");
    assert!(!pid.contains("--allow-usb"), "{pid}");
    // Only hands-on prompts: start gate, USB replug, E-stop press, E-stop re-arm gate, closing prompt.
    assert_eq!(tl.lines().filter(|l| l.contains("ASK #")).count(), 5, "{tl}");
    assert!(tl.contains("config brightness_cap=1.0 -> verified"), "{tl}");
    assert!(tl.contains("config brightness_cap=0.1 -> verified"), "{tl}");
    assert!(tl.contains("OSC /lasercube/dimmer"), "{tl}");
    assert!(tl.contains("ok: OSC blackout disarmed"), "{tl}");
    assert!(tl.contains("ok: watchdog disarmed after"), "{tl}");
    assert_eq!(tl.matches("RELATCH ").count(), 6, "{tl}");
    // T54: nothing disarms or re-arms the cube between the lit stages (sample blanking only).
    let lit: Vec<&str> = tl
        .lines()
        .skip_while(|l| !l.contains("--- stage: FIRST LIGHT"))
        .take_while(|l| !l.contains("--- stage: RE-LATCH"))
        .collect();
    assert!(lit.len() > 50, "{tl}");
    for l in &lit {
        assert!(!l.contains("BLACKOUT") && !l.contains("usb/disconnect") && !l.contains("watchdog"), "{l}");
    }
    assert_eq!(lit.iter().filter(|l| l.contains("ok: LASER ON at")).count(), 1, "one ARM in the lit stages");
    // T60: the evidence folder gets a report.md that matches the timeline.
    let ev = evidence_dir("18891");
    let rep = std::fs::read_to_string(ev.join("report.md")).expect("report.md written");
    assert!(rep.contains("🟢 PASSED") && rep.contains("DRY RUN (keys OFF, no light)"), "{rep}");
    assert!(rep.contains("| Pop-ups shown | 5 |"), "{rep}");
    assert!(rep.contains("| KILL SWITCHES |") && rep.contains("## Re-latch probes"), "{rep}");
}

#[test]
fn live_session_v2_dry_run_rechecks_the_simulator_fixes() {
    let (code, tl, res) = dry_run("live-session-v2.json", 18_951, &[]);
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    let pid = tl.lines().find(|l| l.contains("server PID")).expect("server started");
    assert!(!pid.contains("--allow-usb"), "{pid}");
    // T63: three watchdog trips, each timed from the engine's event against the 1.5 s spec.
    assert_eq!(tl.matches("ok: watchdog trip ").count(), 3, "{tl}");
    // T65: /api/live clears within 200 ms of BLACKOUT, twice by API and twice by OSC.
    assert_eq!(tl.matches("ok: BLACKOUT via api: /api/live off and dark").count(), 2, "{tl}");
    assert_eq!(tl.matches("ok: BLACKOUT via osc: /api/live off and dark").count(), 2, "{tl}");
    // T101: all 11 OSC cues land back to back.
    assert!(tl.contains("ok: cue 11 active after the burst"), "{tl}");
    // T64 + T108: framing at 12%, then an over-limit job is refused at Start.
    assert!(tl.contains("ok: framing preview running") && tl.contains("record framing_green_byte = 31"), "{tl}");
    assert!(tl.contains("ok: Start refused, still framing"), "{tl}");
    assert!(!tl.contains("Burn job started"), "no burn pass may run: {tl}");
    // T57 f/g: five fan windows with start and end markers.
    assert_eq!(tl.matches("FAN WINDOW START").count(), 5, "{tl}");
    assert_eq!(tl.matches("FAN WINDOW END").count(), 5, "{tl}");
    // Every lit check uses green-only content.
    assert!(tl.contains("green-only content for every camera check"), "{tl}");
}

#[test]
fn live_session_v1_needs_full_power_and_a_camera_when_live() {
    let ev = evidence("lsv1-refuse");
    let run = |extra: &[&str]| {
        Command::new(BIN)
            .args(["walkthrough", "run"])
            .arg(file("live-session-v1.json"))
            .args(["--port", "18901", "--evidence"])
            .arg(&ev)
            .args(extra)
            .output()
            .unwrap()
    };
    let o = run(&["--auto-confirm"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--allow-full-power"));
    let o = run(&["--live", "--hardware", "--allow-full-power", "--prompter", "terminal"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("--camwatch-log"));
    assert!(!port_answers(18_901));
}

#[test]
fn dead_camera_stream_never_passes_a_camera_check() {
    let ev = evidence("cam-url-dead");
    std::fs::create_dir_all(&ev).unwrap();
    let wt = ev.join("mini-cam.json");
    std::fs::write(&wt, MINI_CAM).unwrap();
    let out = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(&wt)
        .args(["--auto-confirm", "--auto-delay-ms", "100", "--port", "18911", "--osc-port", "19911"])
        .args(["--cam-url", "http://127.0.0.1:9/stream", "--evidence"])
        .arg(&ev)
        .output()
        .unwrap();
    let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap_or_default();
    assert_eq!(out.status.code(), Some(2), "{tl}");
    assert!(tl.contains("server camera feed: --cam-url http://127.0.0.1:9/stream"), "{tl}");
    assert!(tl.contains("UNEXPECTED: cam wanted LIGHT"), "{tl}");
    assert!(!port_answers(18_911));
}

const MINI_STAGE: &str = r#"{"name":"mini-stage","title":"Mini stage","allows_live":true,"steps":[
  {"do":"start_server"},
  {"do":"laser_on","cap":0.1},
  {"do":"stage","name":"SWEEP"},
  {"do":"ensure_light","what":"start of the sweep","cap":0.1,"rearm_steps":["press GREEN once"],"wait_ms":1500},
  {"do":"laser_on","cap":0.1,"cue_id":2},
  {"do":"finish_pass","text":"mini stage passed"}]}"#;

#[test]
fn dark_at_a_stage_change_shows_the_green_gate_at_once() {
    // Dark until the runner notes the unexpected latch, light after the re-arm gate.
    let (code, tl, ev) = cam_run_with("cam-stage", 18_961, MINI_STAGE, |tl| {
        if tl.contains("UNEXPECTED DARK") { "LIGHT(beam)" } else { "DARK" }
    });
    assert_eq!(code, 0, "{tl}");
    let rl = std::fs::read_to_string(ev.join("relatch.txt")).unwrap();
    assert!(rl.contains("UNEXPECTED DARK at start of the sweep"), "{rl}");
    let dark = tl.lines().position(|l| l.contains("RELATCH UNEXPECTED DARK")).unwrap();
    let rest: Vec<&str> = tl.lines().skip(dark + 1).collect();
    // Blackout first (nothing armed while Nick reaches for the button), then the GREEN gate.
    let bo = rest.iter().position(|l| l.contains("BLACKOUT (dark at start of the sweep)")).unwrap();
    let gate = rest.iter().position(|l| l.contains("press GREEN once")).unwrap();
    assert!(bo < gate, "{tl}");
    assert!(tl.contains("ok: cam LIGHT: light again after GREEN (dark at start of the sweep)"), "{tl}");
    // A laser_on while already ON only changes cue and cap: no second ARM.
    assert!(tl.contains("already LASER ON: cue 2 at 10%, no re-arm"), "{tl}");
}

#[test]
fn paused_project_refuses_hardware_runs_but_not_simulator_dry_runs() {
    // T68: a PAUSED line in STATUS.md (or a PAUSED file) stops any --hardware or
    // --live run before a server starts. The simulator dry run still works.
    let root = evidence("pause-root");
    std::fs::create_dir_all(root.join("tools/walkthrough")).unwrap();
    std::fs::write(root.join("STATUS.md"), "PAUSED: cube shut down for the night (test)\n\n# STATUS.md\n").unwrap();
    let step = root.join("tools/walkthrough/mini-pause.json");
    std::fs::write(
        &step,
        r#"{"name":"mini-pause","title":"Mini pause","allows_live":true,"steps":[
  {"do":"start_server"},
  {"do":"finish_pass","text":"mini pause passed"}]}"#,
    )
    .unwrap();
    let ev = root.join("evidence");
    let run = |extra: &[&str]| {
        Command::new(BIN)
            .args(["walkthrough", "run"])
            .arg(&step)
            .args(["--port", "18981", "--osc-port", "19981", "--auto-delay-ms", "50", "--evidence"])
            .arg(&ev)
            .args(extra)
            .output()
            .unwrap()
    };
    let o = run(&["--hardware", "--auto-confirm"]);
    let err = String::from_utf8_lossy(&o.stderr).to_string();
    assert_eq!(o.status.code(), Some(1), "{err}");
    assert!(err.contains("REFUSED: the project is PAUSED"), "{err}");
    assert!(err.contains("local STATUS.md: PAUSED: cube shut down for the night (test)"), "{err}");
    assert!(!port_answers(18_981));
    assert!(!ev.join("timeline.txt").exists(), "nothing started");
    let o = run(&["--live", "--hardware", "--prompter", "terminal"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("PAUSED"));
    // A local PAUSED file alone also blocks.
    std::fs::write(root.join("STATUS.md"), "# STATUS.md\nAll clear.\n").unwrap();
    std::fs::write(root.join("PAUSED"), "fan noise\n").unwrap();
    let o = run(&["--hardware", "--auto-confirm"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stderr).contains("local PAUSED file: PAUSED: fan noise"));
    // Simulator dry runs are never blocked.
    let o = run(&["--auto-confirm"]);
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!port_answers(18_981));
    let _ = std::fs::remove_dir_all(&root);
}

/// T91: built-in profiles run without a step file. `venue` is `solo` plus
/// two pre-checks (beam zone / audience and spotter).
#[test]
fn venue_profile_runs_six_prechecks_in_the_simulator() {
    let run = |profile: &str, port: u16| {
        let ev = evidence(&format!("profile-{profile}-{port}"));
        let out = Command::new(BIN)
            .args(["walkthrough", "run", "--profile", profile])
            .args(["--auto-confirm", "--auto-delay-ms", "100", "--port", &port.to_string(), "--osc-port", &(port + 1000).to_string()])
            .arg("--evidence")
            .arg(&ev)
            .output()
            .expect("run walkthrough");
        let tl = std::fs::read_to_string(ev.join("timeline.txt")).unwrap_or_default();
        (out.status.code().unwrap_or(-1), tl, ev)
    };
    let (code_v, tl_v, ev_v) = run("venue", 18_991);
    assert_eq!(code_v, 0, "{tl_v}");
    assert!(!tl_v.contains("--allow-usb"), "{tl_v}");
    let (code_s, tl_s, _) = run("solo", 18_993);
    assert_eq!(code_s, 0, "{tl_s}");
    let asks = |tl: &str| tl.lines().filter(|l| l.contains("ASK #")).count();
    assert_eq!(asks(&tl_v), asks(&tl_s) + 2, "venue adds exactly 2 checks");
    assert!(tl_v.contains("spotter") && tl_v.contains("beam zone"), "{tl_v}");
    // T92: every run writes a safety receipt (JSON + Markdown) that round-trips.
    let rj: lasercube_control::walkthrough::receipt::Receipt =
        serde_json::from_slice(&std::fs::read(ev_v.join("receipt.json")).expect("receipt.json written")).expect("receipt parses");
    assert_eq!(rj.result, "passed");
    assert_eq!(rj.walkthrough, "venue-first-light");
    assert_eq!(rj.checks.len(), asks(&tl_v));
    assert!(rj.checks.iter().all(|c| !c.answer.is_empty()), "every check answered");
    assert!(!rj.blackouts.is_empty(), "blackouts recorded");
    assert_eq!(serde_json::from_str::<lasercube_control::walkthrough::receipt::Receipt>(&serde_json::to_string(&rj).unwrap()).unwrap(), rj);
    let md = std::fs::read_to_string(ev_v.join("receipt.md")).expect("receipt.md written");
    assert!(md.contains("🟢 PASSED") && md.contains("## Checks"), "{md}");
    // A profile and a file together is refused.
    let both = Command::new(BIN)
        .args(["walkthrough", "plan", "--profile", "solo"])
        .arg(file("solo-first-light.json"))
        .output()
        .expect("plan");
    assert!(!both.status.success());
}
