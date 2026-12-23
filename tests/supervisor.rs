//! T165: `serve --supervised` end to end, with the real server binary as the
//! child and a fake cube (no USB, no hardware).
//!
//! The tests that start processes run one at a time (`serial()`), so timing
//! on a loaded 3- or 4-core CI runner is not shared between them. Waits use
//! deadlines; every port is OS-assigned (`--port 0 --osc-port 0`).

use lasercube_control::supervisor::{
    supervise, CubeControl, CubeOpenError, CubeOpener, Ending, Fault, ProcessChild, SafeOff,
    SupervisedChild, SupervisorConfig, EXIT_PRESS_ESTOP, EXIT_SERVER_FAULT, EXIT_SUPERVISOR_LOST,
    HEARTBEAT_MARKER, HEARTBEAT_TIMEOUT,
};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_lasercube-control");
/// A name that is never created: input settings saved on this computer must not reach a test.
const NO_SAVED_INPUTS: &str = "no-saved-inputs.json";
/// Deadline for "this must happen" waits. A passing wait returns as soon as
/// its condition holds; this only bounds a failing one.
const WAIT: Duration = Duration::from_secs(30);
/// T163 test plan item 3 / research R1 target: dark within 1.5 s.
const SPEC: Duration = Duration::from_millis(1500);

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(|e| e.into_inner())
}

/// A scratch directory for one test: the child's working directory and logs.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lc-t165-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `serve --supervisor-child` in the simulator, logging to `<dir>/server.log`.
fn child_cmd(dir: &Path, extra: &[&str]) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.args(["serve", "--supervisor-child", "--port", "0", "--osc-port", "0"])
        .args(extra)
        .current_dir(dir)
        .env("RUST_LOG", "info")
        .env("LASERCUBE_INPUTS_FILE", NO_SAVED_INPUTS)
        .stderr(std::fs::File::create(dir.join("server.log")).unwrap());
    cmd
}

fn server_log(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("server.log")).unwrap_or_default()
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Op {
    Open,
    SetOutput0,
    ClearRing,
    ReadOutput,
}

const SAFE_OFF_ORDER: [Op; 4] = [Op::Open, Op::SetOutput0, Op::ClearRing, Op::ReadOutput];

/// Fake cube: records every operation; can refuse to open or keep 0x81 at 1.
#[derive(Clone, Default)]
struct RecordingCube {
    ops: Arc<Mutex<Vec<Op>>>,
    open_fails: bool,
    output_stuck_on: bool,
}

impl RecordingCube {
    fn ops(&self) -> Vec<Op> {
        self.ops.lock().unwrap().clone()
    }
}

struct RecordingLink {
    cube: RecordingCube,
    output_on: bool,
}

impl CubeControl for RecordingLink {
    fn set_output_off(&mut self) -> Result<(), String> {
        self.cube.ops.lock().unwrap().push(Op::SetOutput0);
        self.output_on = self.cube.output_stuck_on;
        Ok(())
    }
    fn clear_ring(&mut self) -> Result<(), String> {
        self.cube.ops.lock().unwrap().push(Op::ClearRing);
        Ok(())
    }
    fn read_output_enabled(&mut self) -> Result<bool, String> {
        self.cube.ops.lock().unwrap().push(Op::ReadOutput);
        Ok(self.output_on)
    }
}

impl CubeOpener for RecordingCube {
    fn open(&mut self) -> Result<Box<dyn CubeControl>, CubeOpenError> {
        self.ops.lock().unwrap().push(Op::Open);
        if self.open_fails {
            return Err(CubeOpenError::Busy("LIBUSB_ERROR_BUSY (fake)".into()));
        }
        Ok(Box::new(RecordingLink { cube: self.clone(), output_on: true }))
    }
}

/// Lines from a pipe, each with the time it was read; `None` at EOF.
struct Lines {
    rx: Receiver<Option<(Instant, String)>>,
    seen: Vec<String>,
    eof: bool,
}

impl Lines {
    fn new(pipe: impl Read + Send + 'static) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(pipe).lines() {
                match line {
                    Ok(l) => {
                        if tx.send(Some((Instant::now(), l))).is_err() {
                            return;
                        }
                    }
                    Err(_) => break,
                }
            }
            let _ = tx.send(None);
        });
        Self { rx, seen: Vec::new(), eof: false }
    }

    /// Wait for a line containing `needle`; returns when it was read.
    fn wait_for(&mut self, needle: &str, timeout: Duration) -> Option<(Instant, String)> {
        let deadline = Instant::now() + timeout;
        while !self.eof {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Some((at, line))) => {
                    self.seen.push(line.clone());
                    if line.contains(needle) {
                        return Some((at, line));
                    }
                }
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => self.eof = true,
                Err(mpsc::RecvTimeoutError::Timeout) => return None,
            }
        }
        None
    }

    /// Wait for EOF (every writer closed the pipe). True if it came in time.
    fn wait_eof(&mut self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while !self.eof {
            let left = deadline.saturating_duration_since(Instant::now());
            match self.rx.recv_timeout(left) {
                Ok(Some((_, line))) => self.seen.push(line),
                Ok(None) | Err(mpsc::RecvTimeoutError::Disconnected) => self.eof = true,
                Err(mpsc::RecvTimeoutError::Timeout) => return false,
            }
        }
        true
    }

    fn text(&self) -> String {
        self.seen.join("\n")
    }
}

/// Kills a stray server by pid if a test fails before it exited on its own.
struct PidGuard(Option<u32>);

impl Drop for PidGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let pid = pid.to_string();
            if cfg!(windows) {
                let _ = Command::new("taskkill").args(["/F", "/PID", &pid]).output();
            } else {
                let _ = Command::new("kill").args(["-9", &pid]).output();
            }
        }
    }
}

/// Kills and reaps a child process when the test ends, pass or fail.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_supervised(dir: &Path, extra: &[&str]) -> (ChildGuard, Lines, Lines) {
    let mut cmd = Command::new(BIN);
    cmd.args(["serve", "--supervised", "--port", "0", "--osc-port", "0"])
        .args(extra)
        .current_dir(dir)
        .env("RUST_LOG", "info")
        .env("LASERCUBE_INPUTS_FILE", NO_SAVED_INPUTS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start serve --supervised");
    let out = Lines::new(child.stdout.take().unwrap());
    let err = Lines::new(child.stderr.take().unwrap());
    (ChildGuard(child), out, err)
}

fn wait_exit(child: &mut Child, timeout: Duration) -> Option<std::process::ExitStatus> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return Some(status);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// (1) A server whose safety loop stops heartbeating is killed within about
/// 1.5 s of its last beat, and only then does the cube get SET_OUTPUT(0), the
/// 0x8D clear and a 0x81 read, in that order.
#[test]
fn hung_safety_loop_is_killed_then_the_cube_is_blacked_out_in_order() {
    let _serial = serial();
    let dir = scratch("hang");
    let cmd = child_cmd(&dir, &["--test-hang-safety-loop-after-ms", "1500"]);
    let (mut child, events) = ProcessChild::spawn(cmd, Box::new(std::io::sink())).unwrap();
    let cube = RecordingCube::default();
    let mut opener = cube.clone();
    let mut alarm = Vec::new();
    let report = supervise(
        &mut child,
        &events,
        Some(&mut opener),
        &AtomicBool::new(false),
        &mut alarm,
        &SupervisorConfig::default(),
    );
    let log = server_log(&dir);
    assert!(matches!(report.fault(), Some(Fault::HeartbeatTimeout { .. })), "{report:?}\n{log}");
    assert!(report.beats >= 5, "it was heartbeating before the hang: {report:?}");
    assert!(log.contains("TEST HOOK: the safety loop (feeder) hangs now"), "{log}");
    assert!(report.killed, "{report:?}");
    let to_kill = report.last_beat_to_kill.expect("kill time recorded");
    assert!(to_kill >= HEARTBEAT_TIMEOUT && to_kill <= SPEC, "last heartbeat to kill took {to_kill:?}");
    assert!(report.kill_to_exit.is_some() && report.child_exit.is_some(), "the server exited after the kill: {report:?}");
    assert_eq!(cube.ops(), SAFE_OFF_ORDER, "blackout only after the kill, once, in order");
    assert_eq!(report.safe_off, SafeOff::Verified { attempts: 1 });
    assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
    assert!(alarm.is_empty());
    let _ = child.kill();
}

/// (2) When the post-kill blackout cannot be verified (cube never opens, or
/// 0x81 keeps reading 1), the supervisor raises the PRESS E-STOP alarm and
/// exits with `EXIT_PRESS_ESTOP`.
#[test]
fn failing_safe_off_raises_the_press_estop_alarm_and_exit_code() {
    let _serial = serial();
    let cfg = SupervisorConfig {
        safe_off: lasercube_control::supervisor::SafeOffPolicy {
            deadline: Duration::from_millis(300),
            retry: Duration::from_millis(20),
            not_found_for: Duration::from_millis(100),
        },
        alarm_repeats: 3,
        alarm_interval: Duration::from_millis(10),
        ..SupervisorConfig::default()
    };
    for (name, cube) in [
        ("never-opens", RecordingCube { open_fails: true, ..RecordingCube::default() }),
        ("stuck-on", RecordingCube { output_stuck_on: true, ..RecordingCube::default() }),
    ] {
        let dir = scratch(name);
        let cmd = child_cmd(&dir, &["--test-hang-safety-loop-after-ms", "300"]);
        let (mut child, events) = ProcessChild::spawn(cmd, Box::new(std::io::sink())).unwrap();
        let mut opener = cube.clone();
        let mut alarm = Vec::new();
        let report = supervise(&mut child, &events, Some(&mut opener), &AtomicBool::new(false), &mut alarm, &cfg);
        let alarm = String::from_utf8(alarm).unwrap();
        assert!(report.killed, "{name}: {report:?}\n{}", server_log(&dir));
        assert!(matches!(report.safe_off, SafeOff::Failed(_)), "{name}: {report:?}");
        assert_eq!(report.exit_code(), EXIT_PRESS_ESTOP, "{name}");
        assert_eq!(alarm.matches("PRESS E-STOP NOW").count(), 3, "{name}: banner repeated:\n{alarm}");
        let ops = cube.ops();
        if cube.open_fails {
            assert!(!ops.is_empty() && ops.iter().all(|op| *op == Op::Open), "{name}: {ops:?}");
        } else {
            assert_eq!(&ops[..4], SAFE_OFF_ORDER, "{name}: retried, always in order");
        }
        let _ = child.kill();
    }
}

/// (3) Killing the supervisor makes the server run its normal hard blackout
/// (the event log records it) and exit on its own.
#[test]
fn killing_the_supervisor_makes_the_server_black_out_and_exit() {
    let _serial = serial();
    let dir = scratch("orphan");
    let (mut sup, mut out, mut err) = spawn_supervised(&dir, &[]);
    let (_, first) = err
        .wait_for("first heartbeat from server pid", WAIT)
        .unwrap_or_else(|| panic!("server never heartbeated:\n{}", err.text()));
    let pid: u32 = first
        .split("server pid ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(|| panic!("no pid in {first:?}"));
    let mut stray = PidGuard(Some(pid));

    let killed_at = Instant::now();
    sup.0.kill().unwrap();
    let _ = sup.0.wait();

    let (at, line) = err
        .wait_for("[event] Watchdog blackout: Blackout: Supervisor link lost", WAIT)
        .unwrap_or_else(|| panic!("no blackout from the orphaned server:\n{}", err.text()));
    let took = at.saturating_duration_since(killed_at);
    assert!(took <= SPEC, "blackout {took:?} after the supervisor died: {line}");
    assert!(err.wait_eof(WAIT), "the orphaned server did not exit:\n{}", err.text());
    stray.0 = None;
    assert!(err.text().contains("Supervisor link lost"), "{}", err.text());
    assert!(out.wait_eof(WAIT));
    assert!(!out.text().contains(HEARTBEAT_MARKER), "heartbeats are not passed through:\n{}", out.text());
}

/// (4) Normal operation for several seconds never trips the supervisor; an
/// operator stop then closes the link, the server blacks out and exits by
/// itself, and nothing is killed.
#[test]
fn normal_operation_for_several_seconds_never_trips_the_supervisor() {
    let _serial = serial();
    let dir = scratch("normal");
    let cmd = child_cmd(&dir, &[]);
    let (mut child, events) = ProcessChild::spawn(cmd, Box::new(std::io::sink())).unwrap();
    let cube = RecordingCube::default();
    let shutdown = Arc::new(AtomicBool::new(false));
    let stopper = {
        let flag = shutdown.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(4));
            flag.store(true, std::sync::atomic::Ordering::SeqCst);
        })
    };
    let mut opener = cube.clone();
    let report = supervise(
        &mut child,
        &events,
        Some(&mut opener),
        &shutdown,
        &mut Vec::new(),
        &SupervisorConfig::default(),
    );
    stopper.join().unwrap();
    let log = server_log(&dir);
    assert_eq!(report.ending, Ending::Shutdown, "{report:?}\n{log}");
    assert!(report.beats >= 15, "about 10 beats a second expected: {report:?}");
    assert!(report.max_gap.unwrap() < HEARTBEAT_TIMEOUT, "{report:?}");
    assert!(!report.killed, "the server stopped by itself: {report:?}");
    assert_eq!(report.child_exit.as_ref().and_then(|e| e.code), Some(EXIT_SUPERVISOR_LOST), "{report:?}\n{log}");
    assert!(log.contains("[event] Watchdog blackout: Blackout: Supervisor link lost"), "{log}");
    assert_eq!(cube.ops(), SAFE_OFF_ORDER, "one belt-and-braces blackout after the stop");
    assert_eq!(report.exit_code(), 0);
    let _ = child.kill();
}

/// (5) No automatic restart: `serve --supervised` with a server that hangs
/// starts it once, kills it, and exits with `EXIT_SERVER_FAULT`.
#[test]
fn a_hung_server_is_killed_once_and_never_restarted() {
    let _serial = serial();
    let dir = scratch("norestart");
    let (mut sup, mut out, mut err) = spawn_supervised(&dir, &["--test-hang-safety-loop-after-ms", "500"]);
    let status = wait_exit(&mut sup.0, WAIT).unwrap_or_else(|| panic!("supervisor still running:\n{}", err.text()));
    assert!(err.wait_eof(WAIT) && out.wait_eof(WAIT));
    let log = err.text();
    assert_eq!(status.code(), Some(EXIT_SERVER_FAULT), "{log}");
    assert_eq!(log.matches("supervisor: started server pid").count(), 1, "{log}");
    assert!(log.contains("no heartbeat for"), "{log}");
    assert!(log.contains("not restarting the server"), "{log}");
    assert_eq!(out.text().matches("operator UI running at").count(), 1, "one server only:\n{}", out.text());
}

/// Without `--supervised` nothing changes: no heartbeat on stdout, and stdin
/// is not watched (a closed stdin does not stop the server).
#[test]
fn unsupervised_serve_uses_no_pipe() {
    let _serial = serial();
    let dir = scratch("plain");
    let mut cmd = Command::new(BIN);
    cmd.args(["serve", "--port", "0", "--osc-port", "0"])
        .current_dir(&dir)
        .env("LASERCUBE_INPUTS_FILE", NO_SAVED_INPUTS)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut server = ChildGuard(cmd.spawn().unwrap());
    let mut out = Lines::new(server.0.stdout.take().unwrap());
    assert!(out.wait_for("operator UI running at", WAIT).is_some(), "{}", out.text());
    std::thread::sleep(Duration::from_millis(800));
    assert!(server.0.try_wait().unwrap().is_none(), "stdin EOF must not stop an unsupervised server");
    let _ = out.wait_for(HEARTBEAT_MARKER, Duration::from_millis(100));
    assert!(!out.text().contains(HEARTBEAT_MARKER), "{}", out.text());
}
