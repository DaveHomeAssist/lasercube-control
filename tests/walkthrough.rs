//! Simulator-only dry runs of the shipped walkthroughs. No hardware, no --allow-usb.

use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_lasercube-control");

fn file(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/walkthrough").join(name)
}

fn evidence(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-walkthrough-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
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
}

#[test]
fn checklist_a_step5_dry_run_passes_in_simulator() {
    let (code, tl, res) = dry_run("checklist-a-step5-unplug.json", 18_831, &[]);
    assert_eq!(code, 0, "{tl}");
    assert_eq!(res["result"], "passed");
    assert!(tl.contains("ok: still DISARMED after replug (no auto re-arm)"), "{tl}");
    assert!(!port_answers(18_831));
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
    assert_eq!(run(&["--live", "--hardware", "--auto-confirm", "--port", "18841"]), Some(1));
    // LIVE needs the real cube.
    assert_eq!(run(&["--live", "--port", "18842"]), Some(1));
    // The everyday engine port is off limits.
    assert_eq!(run(&["--auto-confirm", "--port", "8765"]), Some(1));
    // First light above 10% is refused, even from the command line.
    assert_eq!(run(&["--auto-confirm", "--port", "18843", "--set", "ramp=0.2,0.3"]), Some(1));
    // The keys-OFF unplug test refuses --live.
    let a = Command::new(BIN)
        .args(["walkthrough", "run"])
        .arg(file("checklist-a-step5-unplug.json"))
        .args(["--live", "--hardware", "--port", "18844"])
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
