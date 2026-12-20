//! T165: opt-in supervisor ("dark-keeper") for `serve --supervised`.
//!
//! R1 of `docs/research/gen1-server-hang-keep-dark-watchdog.md` (T163). A Gen 1
//! cube cannot tell a hung or crashed host from an underrun, so its output flag
//! stays ON, and the 1.23 s UI watchdog runs inside the same process as the
//! hang. A second process cannot reliably reach the cube while the hung server
//! still holds Interface 0, so the order is always: kill first, then black out.
//!
//! Parent (`run_supervised`, `supervise`):
//! 1. Runs this binary again as `serve ... --supervisor-child`, stdin and stdout
//!    piped, stderr shared. It never touches USB while the child is alive.
//! 2. Reads the child's stdout. Heartbeat lines ([`HEARTBEAT_MARKER`]) count;
//!    every other line is passed through to the parent's stdout.
//! 3. A fault is: no heartbeat for [`HEARTBEAT_TIMEOUT`] (1000 ms; up to
//!    [`FIRST_HEARTBEAT_GRACE`] before the first one), the pipe closing while
//!    the child lives, or the child exiting with a non-zero status.
//! 4. On a fault it kills the child (`Child::kill`: SIGKILL on macOS,
//!    `TerminateProcess` on Windows) and waits up to [`KILL_WAIT`] for the exit,
//!    so the OS releases the USB interface. Then, in USB mode only, it opens the
//!    cube on Interface 0 only and sends `SET_OUTPUT(0)`, the `0x8D` ring clear
//!    and a `0x81` read-back ([`safe_off`]), retrying the open for up to 5 s.
//! 5. If that cannot verify output 0 it logs at error level, repeats a stderr
//!    banner and exits with [`EXIT_PRESS_ESTOP`]. It never sends `SET_OUTPUT(1)`
//!    ([`CubeControl`] has no way to) and never restarts the server.
//!
//! Child (`server::run_server` with [`ChildOptions::supervised`]):
//! - The feeder (the safety loop that runs the 1.23 s watchdog check and feeds
//!   the cube) offers a heartbeat every [`HEARTBEAT_PERIOD`], and only while the
//!   dedicated watchdog thread is passing too ([`WATCHDOG_THREAD_FRESH`]). A
//!   writer thread relays it to stdout, so the feeder never blocks on the pipe,
//!   yet a stuck feeder stops the beats even though the writer thread is alive.
//! - Parent gone (stdin EOF or a failed heartbeat write): the normal hard
//!   blackout, USB released, exit [`EXIT_SUPERVISOR_LOST`]. It does not keep
//!   serving unsupervised and it never re-arms.

use crate::safety::OutputState;
use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How often the child's safety loop sends a heartbeat.
pub const HEARTBEAT_PERIOD: Duration = Duration::from_millis(100);
/// No heartbeat for this long and the parent kills the child.
pub const HEARTBEAT_TIMEOUT: Duration = Duration::from_millis(1000);
/// Startup allowance before the first heartbeat (USB connect runs before the
/// feeder starts). Nothing can arm before the feeder and the UI are up.
pub const FIRST_HEARTBEAT_GRACE: Duration = Duration::from_secs(15);
/// The feeder only beats while the dedicated watchdog thread passed this recently.
pub const WATCHDOG_THREAD_FRESH: Duration = Duration::from_millis(500);
/// After the kill, how long to wait for the child to exit (and release USB).
pub const KILL_WAIT: Duration = Duration::from_secs(2);
/// On an operator shutdown, how long the child gets to black out and exit.
pub const SHUTDOWN_WAIT: Duration = Duration::from_secs(3);
/// The child closed its stdout: how long to wait for its exit status.
pub const LINK_CLOSED_WAIT: Duration = Duration::from_millis(500);
/// Safe-off: keep retrying the open and the command sequence this long.
pub const SAFE_OFF_DEADLINE: Duration = Duration::from_secs(5);
/// Safe-off: pause between attempts.
pub const SAFE_OFF_RETRY: Duration = Duration::from_millis(100);
/// Safe-off: give up early when no cube is on the bus for this long.
pub const SAFE_OFF_NOT_FOUND_FOR: Duration = Duration::from_secs(1);
/// PRESS E-STOP banner: how many times, and how far apart.
pub const ALARM_REPEATS: u32 = 10;
pub const ALARM_INTERVAL: Duration = Duration::from_secs(1);

/// Marks a heartbeat line on the child's stdout.
pub const HEARTBEAT_MARKER: &str = "@@lasercube-supervisor-heartbeat";
/// Operator flag on `serve`.
pub const SUPERVISED_FLAG: &str = "--supervised";
/// Hidden flag the supervisor adds when it starts the server.
pub const SUPERVISOR_CHILD_FLAG: &str = "--supervisor-child";

/// Supervisor exit code: the server hung, crashed or was killed, and the cube
/// was verified off (or the run was simulator only).
pub const EXIT_SERVER_FAULT: i32 = 70;
/// Server exit code when its supervisor disappeared: it blacked out and quit.
pub const EXIT_SUPERVISOR_LOST: i32 = 75;
/// Supervisor exit code: the cube could not be verified off. PRESS E-STOP.
pub const EXIT_PRESS_ESTOP: i32 = 99;

/// Env var a native shell sets on `serve --supervised`: `watch` makes EOF on the
/// supervisor's own stdin an operator shutdown (the same flag Ctrl+C sets), so a
/// parent that quits, crashes or is killed never orphans a live server. Opt-in,
/// because a terminal launch with stdin at `/dev/null` would otherwise stop at once.
pub const STDIN_WATCH_ENV: &str = "LASERCUBE_SUPERVISOR_STDIN";
/// Env var: `1` writes the PRESS E-STOP banner once instead of
/// [`ALARM_REPEATS`] times (no terminal to read it; session end has seconds).
/// `safe_off` still runs in full.
pub const ALARM_ONCE_ENV: &str = "LASERCUBE_ALARM_ONCE";
/// Env var: a file path; on exit the supervisor writes one JSON line there
/// (exit code, ending, safe_off outcome, unix time) for the shell to show.
pub const EXIT_RECORD_ENV: &str = "LASERCUBE_EXIT_RECORD";

/// Output state carried by each heartbeat, so the log shows how urgent a miss was.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BeatState {
    Disarmed,
    Armed,
    LaserOn,
}

impl BeatState {
    pub fn from_output(state: OutputState) -> Self {
        match state {
            OutputState::Disarmed => BeatState::Disarmed,
            OutputState::Armed => BeatState::Armed,
            OutputState::LaserOn => BeatState::LaserOn,
        }
    }

    fn code(self) -> char {
        match self {
            BeatState::Disarmed => 'D',
            BeatState::Armed => 'A',
            BeatState::LaserOn => 'L',
        }
    }

    fn from_code(c: char) -> Option<Self> {
        match c {
            'D' => Some(BeatState::Disarmed),
            'A' => Some(BeatState::Armed),
            'L' => Some(BeatState::LaserOn),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BeatState::Disarmed => "DISARMED",
            BeatState::Armed => "ARMED",
            BeatState::LaserOn => "LASER ON",
        }
    }
}

// ---------------------------------------------------------------------------
// Child side
// ---------------------------------------------------------------------------

/// How `serve` runs under a supervisor. `Default` is today's unsupervised server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChildOptions {
    /// `--supervisor-child`: heartbeat on stdout; black out and exit when stdin closes.
    pub supervised: bool,
    /// Test hook (`--test-hang-safety-loop-after-ms`, simulator only): the
    /// feeder stops for good after this long, as a deadlocked safety loop would.
    pub hang_safety_loop_after: Option<Duration>,
}

/// The feeder's end of the heartbeat link. `offer` never blocks.
pub struct BeatSender {
    tx: SyncSender<BeatState>,
    last_ms: AtomicU64,
    sent_any: AtomicBool,
}

/// A heartbeat link: the feeder offers beats, a writer thread drains `Receiver`.
pub fn beat_channel() -> (BeatSender, Receiver<BeatState>) {
    let (tx, rx) = mpsc::sync_channel(4);
    (
        BeatSender {
            tx,
            last_ms: AtomicU64::new(0),
            sent_any: AtomicBool::new(false),
        },
        rx,
    )
}

impl BeatSender {
    /// Offer a beat at `now_ms` (any monotonic ms clock). Sends at most one per
    /// [`HEARTBEAT_PERIOD`]; returns true if this call sent one. A full channel
    /// (the parent stopped reading) drops the beat instead of blocking the feeder.
    pub fn offer(&self, now_ms: u64, state: BeatState) -> bool {
        let period = HEARTBEAT_PERIOD.as_millis() as u64;
        if self.sent_any.load(Ordering::Relaxed)
            && now_ms.saturating_sub(self.last_ms.load(Ordering::Relaxed)) < period
        {
            return false;
        }
        // Full: the writer is behind. Disconnected: the writer thread is
        // handling the lost link. Either way the safety loop must not wait.
        let _ = self.tx.try_send(state);
        self.last_ms.store(now_ms, Ordering::Relaxed);
        self.sent_any.store(true, Ordering::Relaxed);
        true
    }
}

/// One heartbeat line as the child writes it.
pub fn beat_line(state: BeatState) -> String {
    format!("{HEARTBEAT_MARKER} {}\n", state.code())
}

/// Split one line of child stdout into the text to pass through and the beat it
/// carries, if any. Text printed without a newline just before a beat lands in
/// front of the marker, so the marker is searched for, not only matched at the start.
pub fn parse_line(line: &str) -> (&str, Option<BeatState>) {
    match line.find(HEARTBEAT_MARKER) {
        Some(i) => {
            let rest = line[i + HEARTBEAT_MARKER.len()..].trim();
            (&line[..i], rest.chars().next().and_then(BeatState::from_code))
        }
        None => (line, None),
    }
}

/// Child: relay the feeder's beats to the parent until a write fails (the
/// parent is gone). Blocks while the feeder offers nothing. Returns why it stopped.
pub fn pump_beats(rx: Receiver<BeatState>, out: &mut dyn Write) -> String {
    for state in rx {
        let line = beat_line(state);
        if let Err(e) = out.write_all(line.as_bytes()).and_then(|()| out.flush()) {
            return format!("heartbeat write to the supervisor failed: {e}");
        }
    }
    "heartbeat channel closed".to_string()
}

/// Child: block on the parent's pipe until it closes. The parent never writes,
/// so EOF (or an error) means the supervisor is gone. Returns why it stopped.
pub fn watch_parent(input: &mut dyn Read) -> String {
    let mut buf = [0u8; 256];
    loop {
        match input.read(&mut buf) {
            Ok(0) => return "supervisor pipe closed (stdin EOF)".to_string(),
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return format!("supervisor pipe error: {e}"),
        }
    }
}

/// Parent: block on this process's own stdin until it closes, then set
/// `shutdown` (the Ctrl+C flag). Used only when [`STDIN_WATCH_ENV`] is `watch`.
pub fn watch_own_stdin(input: &mut dyn Read, shutdown: &AtomicBool) -> String {
    let why = watch_parent(input);
    shutdown.store(true, Ordering::SeqCst);
    why
}

/// Supervisor config adjusted by the environment (only [`ALARM_ONCE_ENV`]).
pub fn config_from_env(alarm_once: Option<&str>) -> SupervisorConfig {
    let mut cfg = SupervisorConfig::default();
    if alarm_once == Some("1") {
        cfg.alarm_repeats = 1;
    }
    cfg
}

/// One JSON line describing how the supervisor ended.
pub fn exit_record(report: &Report, unix_secs: u64) -> String {
    let ending = match &report.ending {
        Ending::Shutdown => "shutdown".to_string(),
        Ending::ChildStopped(_) => "child_stopped".to_string(),
        Ending::Fault(f) => format!("fault: {f}"),
    };
    serde_json::json!({
        "exit": report.exit_code(),
        "ending": ending,
        "killed": report.killed,
        "safe_off": format!("{:?}", report.safe_off),
        "alarm": report.alarm,
        "unix_time": unix_secs,
    })
    .to_string()
}

// ---------------------------------------------------------------------------
// Parent side: the child process
// ---------------------------------------------------------------------------

/// What the parent hears on the child's stdout.
#[derive(Clone, Debug)]
pub enum LinkEvent {
    /// A heartbeat, stamped when the parent read it.
    Beat { state: BeatState, at: Instant },
    /// EOF or a read error on the child's stdout.
    Closed { at: Instant },
}

/// How the child ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExitInfo {
    pub code: Option<i32>,
    pub description: String,
}

impl ExitInfo {
    pub fn from_status(status: std::process::ExitStatus) -> Self {
        Self {
            code: status.code(),
            description: status.to_string(),
        }
    }
}

/// The supervised server as the supervisor sees it (a fake in tests).
pub trait SupervisedChild {
    fn id(&self) -> u32;
    /// `Some` once the child has exited (never blocks).
    fn try_wait(&mut self) -> Option<ExitInfo>;
    /// SIGKILL on macOS / Linux, `TerminateProcess` on Windows.
    fn kill(&mut self) -> io::Result<()>;
    /// Close the parent's end of the child's stdin: the child blacks out and exits.
    fn close_link(&mut self);
}

/// A real child process with piped stdin / stdout.
pub struct ProcessChild {
    child: Child,
    stdin: Option<ChildStdin>,
}

impl ProcessChild {
    /// Spawn `cmd` with stdin and stdout piped (stderr as `cmd` sets it). Lines
    /// on its stdout that are not heartbeats go to `forward` (through a thread
    /// of their own, so a blocked terminal cannot hold up the heartbeats).
    pub fn spawn(
        mut cmd: Command,
        forward: Box<dyn Write + Send>,
    ) -> io::Result<(Self, Receiver<LinkEvent>)> {
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(io::Error::other("child stdout was not piped"));
        };
        let (tx, rx) = mpsc::channel();
        let (fwd_tx, fwd_rx) = mpsc::channel::<String>();
        std::thread::Builder::new()
            .name("supervisor-forward".into())
            .spawn(move || {
                let mut forward = forward;
                for line in fwd_rx {
                    let _ = writeln!(forward, "{line}");
                    let _ = forward.flush();
                }
            })?;
        std::thread::Builder::new()
            .name("supervisor-link".into())
            .spawn(move || read_link(stdout, &tx, &fwd_tx))?;
        Ok((Self { child, stdin }, rx))
    }
}

fn read_link(stdout: impl Read, tx: &Sender<LinkEvent>, forward: &Sender<String>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => {
                let _ = tx.send(LinkEvent::Closed { at: Instant::now() });
                return;
            }
            Ok(_) => {
                let at = Instant::now();
                let text = String::from_utf8_lossy(&buf);
                let (pass, beat) = parse_line(text.trim_end_matches(['\n', '\r']));
                if !pass.is_empty() {
                    let _ = forward.send(pass.to_string());
                }
                if let Some(state) = beat {
                    if tx.send(LinkEvent::Beat { state, at }).is_err() {
                        return;
                    }
                }
            }
        }
    }
}

impl SupervisedChild for ProcessChild {
    fn id(&self) -> u32 {
        self.child.id()
    }

    fn try_wait(&mut self) -> Option<ExitInfo> {
        match self.child.try_wait() {
            Ok(Some(status)) => Some(ExitInfo::from_status(status)),
            Ok(None) => None,
            Err(e) => {
                log::error!("supervisor: try_wait on server pid {} failed: {e}", self.child.id());
                None
            }
        }
    }

    fn kill(&mut self) -> io::Result<()> {
        self.child.kill()
    }

    fn close_link(&mut self) {
        self.stdin.take();
    }
}

// ---------------------------------------------------------------------------
// Parent side: the cube
// ---------------------------------------------------------------------------

/// Why the cube could not be opened.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CubeOpenError {
    /// No LaserCube on the bus.
    NotFound(String),
    /// Still held (busy / access denied), e.g. the killed server has not released it yet.
    Busy(String),
    Other(String),
}

impl std::fmt::Display for CubeOpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CubeOpenError::NotFound(e) => write!(f, "not found: {e}"),
            CubeOpenError::Busy(e) => write!(f, "busy: {e}"),
            CubeOpenError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// The only three things the supervisor may send a cube, on Interface 0. There
/// is deliberately no way to send `SET_OUTPUT(1)`, claim Interface 1 or write samples.
pub trait CubeControl {
    /// `SET_OUTPUT(0)` (`0x80 0x00`).
    fn set_output_off(&mut self) -> Result<(), String>;
    /// `CLEAR_RINGBUFFER` (`0x8D`).
    fn clear_ring(&mut self) -> Result<(), String>;
    /// `GET_OUTPUT` (`0x81`): true while the output flag still reads 1.
    fn read_output_enabled(&mut self) -> Result<bool, String>;
}

/// Opens the cube for [`CubeControl`] (`usb_output::UsbCubeOpener` for real, a fake in tests).
pub trait CubeOpener {
    fn open(&mut self) -> Result<Box<dyn CubeControl>, CubeOpenError>;
}

/// What the post-kill blackout found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SafeOff {
    /// Simulator run: no USB was touched.
    Skipped,
    /// `0x81` read back 0.
    Verified { attempts: u32 },
    /// No cube on the bus (an unplugged cube is dark, but this is not verified).
    NotOnBus(String),
    /// Present but not verified off.
    Failed(String),
}

#[derive(Clone, Copy, Debug)]
pub struct SafeOffPolicy {
    pub deadline: Duration,
    pub retry: Duration,
    pub not_found_for: Duration,
}

impl Default for SafeOffPolicy {
    fn default() -> Self {
        Self {
            deadline: SAFE_OFF_DEADLINE,
            retry: SAFE_OFF_RETRY,
            not_found_for: SAFE_OFF_NOT_FOUND_FOR,
        }
    }
}

/// Open the cube (retrying while it is busy) and send `SET_OUTPUT(0)`, `0x8D`
/// and a `0x81` read-back, in that order, until `0x81` reads 0 or the deadline
/// passes. Each step is attempted even if the one before it failed.
pub fn safe_off(opener: &mut dyn CubeOpener, policy: &SafeOffPolicy) -> SafeOff {
    let start = Instant::now();
    let mut attempts = 0u32;
    loop {
        attempts += 1;
        let result = match opener.open() {
            Ok(mut cube) => match safe_off_sequence(&mut *cube) {
                Ok(()) => return SafeOff::Verified { attempts },
                Err(e) => SafeOff::Failed(e),
            },
            Err(CubeOpenError::NotFound(e)) => {
                if start.elapsed() >= policy.not_found_for {
                    return SafeOff::NotOnBus(e);
                }
                SafeOff::NotOnBus(e)
            }
            Err(e) => SafeOff::Failed(format!("could not open the cube on Interface 0: {e}")),
        };
        if start.elapsed() + policy.retry > policy.deadline {
            return result;
        }
        log::warn!("supervisor: safe-off attempt {attempts} did not verify ({result:?}); retrying");
        std::thread::sleep(policy.retry);
    }
}

fn safe_off_sequence(cube: &mut dyn CubeControl) -> Result<(), String> {
    match cube.set_output_off() {
        Ok(()) => log::warn!("supervisor: SET_OUTPUT(0) sent"),
        Err(e) => log::error!("supervisor: SET_OUTPUT(0) failed: {e}"),
    }
    match cube.clear_ring() {
        Ok(()) => log::warn!("supervisor: ring buffer cleared (0x8D)"),
        Err(e) => log::error!("supervisor: ring buffer clear (0x8D) failed: {e}"),
    }
    match cube.read_output_enabled() {
        Ok(false) => {
            log::warn!("supervisor: GET_OUTPUT (0x81) reads 0: cube output is off");
            Ok(())
        }
        Ok(true) => Err("GET_OUTPUT (0x81) still reads 1 after SET_OUTPUT(0)".to_string()),
        Err(e) => Err(format!("GET_OUTPUT (0x81) read-back failed: {e}")),
    }
}

// ---------------------------------------------------------------------------
// Parent side: the supervisor loop
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct SupervisorConfig {
    pub heartbeat_timeout: Duration,
    pub first_beat_grace: Duration,
    /// How long the loop waits for link events between checks.
    pub poll: Duration,
    pub link_closed_wait: Duration,
    pub kill_wait: Duration,
    pub shutdown_wait: Duration,
    pub safe_off: SafeOffPolicy,
    pub alarm_repeats: u32,
    pub alarm_interval: Duration,
}

impl Default for SupervisorConfig {
    fn default() -> Self {
        Self {
            heartbeat_timeout: HEARTBEAT_TIMEOUT,
            first_beat_grace: FIRST_HEARTBEAT_GRACE,
            poll: Duration::from_millis(20),
            link_closed_wait: LINK_CLOSED_WAIT,
            kill_wait: KILL_WAIT,
            shutdown_wait: SHUTDOWN_WAIT,
            safe_off: SafeOffPolicy::default(),
            alarm_repeats: ALARM_REPEATS,
            alarm_interval: ALARM_INTERVAL,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    HeartbeatTimeout { silent: Duration },
    NoFirstHeartbeat { waited: Duration },
    /// The child's stdout closed while it kept running.
    LinkClosed,
    /// The child exited by itself with a non-zero status (crash, panic abort, startup error).
    ChildExited(ExitInfo),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Fault::HeartbeatTimeout { silent } => {
                write!(f, "no heartbeat for {} ms (server hung)", silent.as_millis())
            }
            Fault::NoFirstHeartbeat { waited } => {
                write!(f, "no first heartbeat within {} ms of start", waited.as_millis())
            }
            Fault::LinkClosed => write!(f, "heartbeat pipe closed while the server was still running"),
            Fault::ChildExited(info) => write!(f, "server exited unexpectedly ({})", info.description),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ending {
    /// The operator stopped the supervisor (Ctrl+C).
    Shutdown,
    /// The server exited cleanly by itself (status 0: its own Ctrl+C blackout path).
    ChildStopped(ExitInfo),
    Fault(Fault),
}

#[derive(Clone, Debug)]
pub struct Report {
    pub child_pid: u32,
    pub ending: Ending,
    pub beats: u64,
    /// Longest gap between two heartbeats.
    pub max_gap: Option<Duration>,
    pub last_state: Option<BeatState>,
    pub killed: bool,
    /// From the last heartbeat read to the kill.
    pub last_beat_to_kill: Option<Duration>,
    pub kill_to_exit: Option<Duration>,
    pub child_exit: Option<ExitInfo>,
    pub safe_off: SafeOff,
    /// Set when the PRESS E-STOP alarm was raised (the reason).
    pub alarm: Option<String>,
}

impl Report {
    pub fn fault(&self) -> Option<&Fault> {
        match &self.ending {
            Ending::Fault(f) => Some(f),
            _ => None,
        }
    }

    /// `EXIT_PRESS_ESTOP` if the cube could not be verified off, else
    /// `EXIT_SERVER_FAULT` if the server faulted or had to be killed, else 0.
    pub fn exit_code(&self) -> i32 {
        if self.alarm.is_some() {
            EXIT_PRESS_ESTOP
        } else if self.fault().is_some() || self.killed {
            EXIT_SERVER_FAULT
        } else {
            0
        }
    }
}

fn wait_exit(child: &mut dyn SupervisedChild, timeout: Duration) -> Option<ExitInfo> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(info) = child.try_wait() {
            return Some(info);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Shutdown: give the child `shutdown_wait` to black out and exit, but stop
/// waiting as soon as it has also been silent for `heartbeat_timeout` (a hung
/// server is killed as fast on Ctrl+C as without it).
fn wait_exit_while_beating(
    child: &mut dyn SupervisedChild,
    events: &Receiver<LinkEvent>,
    last_beat: &mut Option<Instant>,
    cfg: &SupervisorConfig,
) -> (Option<ExitInfo>, &'static str) {
    let deadline = Instant::now() + cfg.shutdown_wait;
    loop {
        if let Some(info) = child.try_wait() {
            return (Some(info), "exited");
        }
        for ev in events.try_iter() {
            if let LinkEvent::Beat { at, .. } = ev {
                *last_beat = Some(at);
            }
        }
        let silent = last_beat.is_some_and(|t| t.elapsed() > cfg.heartbeat_timeout);
        // Sample the deadline even on silence so the log can report both.
        let expired = Instant::now() >= deadline;
        if silent || expired {
            let reason = if silent && expired {
                "heartbeat_silence_and_deadline"
            } else if silent {
                "heartbeat_silence"
            } else {
                "deadline"
            };
            return (None, reason);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn classify_exit(info: &ExitInfo, shutdown: &AtomicBool) -> Ending {
    if shutdown.load(Ordering::SeqCst) {
        Ending::Shutdown
    } else if info.code == Some(0) {
        Ending::ChildStopped(info.clone())
    } else {
        Ending::Fault(Fault::ChildExited(info.clone()))
    }
}

/// The PRESS E-STOP banner (starts with a terminal bell).
pub fn alarm_banner(reason: &str) -> String {
    format!(
        "\x07\n\
         ##################################################################\n\
         ##  PRESS E-STOP NOW: THE LASERCUBE MAY STILL BE LIT\n\
         ##  The server stopped and the supervisor could not verify that\n\
         ##  the cube's output is off: {reason}\n\
         ##  Press the red E-stop and turn the keys OFF, then investigate.\n\
         ##  Nothing restarts automatically. (exit code {EXIT_PRESS_ESTOP})\n\
         ##################################################################\n"
    )
}

fn raise_alarm(out: &mut dyn Write, reason: &str, cfg: &SupervisorConfig) {
    log::error!("supervisor: PRESS E-STOP: could not verify the cube is off: {reason}");
    let banner = alarm_banner(reason);
    let repeats = cfg.alarm_repeats.max(1);
    for i in 0..repeats {
        let _ = out.write_all(banner.as_bytes());
        let _ = out.flush();
        if i + 1 < repeats {
            std::thread::sleep(cfg.alarm_interval);
        }
    }
}

/// Watch `child` until it faults, stops or `shutdown` is set; then kill it if
/// it is still running, black out the cube (`cube`: `None` = simulator, no USB)
/// and raise the alarm if that cannot be verified. Never restarts the child.
pub fn supervise(
    child: &mut dyn SupervisedChild,
    events: &Receiver<LinkEvent>,
    cube: Option<&mut dyn CubeOpener>,
    shutdown: &AtomicBool,
    alarm_out: &mut dyn Write,
    cfg: &SupervisorConfig,
) -> Report {
    let pid = child.id();
    let started = Instant::now();
    let mut beats = 0u64;
    let mut last_beat: Option<Instant> = None;
    let mut max_gap: Option<Duration> = None;
    let mut last_state: Option<BeatState> = None;
    let mut exited: Option<ExitInfo> = None;

    let ending = loop {
        // Drain everything already queued before judging the silence, so a
        // supervisor that was itself descheduled never trips on stale beats.
        let mut link_closed = false;
        let mut next = match events.recv_timeout(cfg.poll) {
            Ok(ev) => Some(ev),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => {
                link_closed = true;
                None
            }
        };
        while let Some(ev) = next.take() {
            match ev {
                LinkEvent::Beat { state, at } => {
                    match last_beat {
                        Some(prev) => {
                            let gap = at.saturating_duration_since(prev);
                            max_gap = Some(max_gap.map_or(gap, |m| m.max(gap)));
                        }
                        None => log::info!(
                            "supervisor: first heartbeat from server pid {pid} after {} ms; watching (kill after {} ms of silence)",
                            at.saturating_duration_since(started).as_millis(),
                            cfg.heartbeat_timeout.as_millis()
                        ),
                    }
                    if last_state != Some(state) {
                        log::info!("supervisor: server output state {}", state.label());
                    }
                    last_beat = Some(at);
                    last_state = Some(state);
                    beats += 1;
                }
                LinkEvent::Closed { .. } => link_closed = true,
            }
            next = match events.try_recv() {
                Ok(ev) => Some(ev),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => {
                    link_closed = true;
                    None
                }
            };
        }
        if shutdown.load(Ordering::SeqCst) {
            break Ending::Shutdown;
        }
        if exited.is_none() {
            exited = child.try_wait();
        }
        if link_closed && exited.is_none() {
            // Its stdout closed: it is exiting or gone. Let it say how.
            exited = wait_exit(child, cfg.link_closed_wait);
        }
        if let Some(info) = &exited {
            break classify_exit(info, shutdown);
        }
        if link_closed {
            break Ending::Fault(Fault::LinkClosed);
        }
        let now = Instant::now();
        match last_beat {
            Some(at) => {
                let silent = now.saturating_duration_since(at);
                if silent > cfg.heartbeat_timeout {
                    break Ending::Fault(Fault::HeartbeatTimeout { silent });
                }
            }
            None => {
                let waited = now.saturating_duration_since(started);
                if waited > cfg.first_beat_grace {
                    break Ending::Fault(Fault::NoFirstHeartbeat { waited });
                }
            }
        }
    };

    let mut killed = false;
    let mut last_beat_to_kill = None;
    let mut kill_to_exit = None;
    match &ending {
        Ending::Fault(fault) => {
            log::error!(
                "supervisor: server pid {pid}: {fault} (last state {})",
                last_state.map_or("unknown", BeatState::label)
            );
            if exited.is_none() {
                let kill_at = Instant::now();
                last_beat_to_kill = last_beat.map(|t| kill_at.saturating_duration_since(t));
                if let Err(e) = child.kill() {
                    log::error!("supervisor: kill of server pid {pid} failed: {e}");
                }
                killed = true;
                exited = wait_exit(child, cfg.kill_wait);
                match &exited {
                    Some(info) => {
                        kill_to_exit = Some(kill_at.elapsed());
                        log::warn!(
                            "supervisor: killed server pid {pid} ({}, {} ms after the kill)",
                            info.description,
                            kill_at.elapsed().as_millis()
                        );
                    }
                    None => log::error!(
                        "supervisor: server pid {pid} did not exit within {} ms of the kill; trying the cube anyway (USB may still be held)",
                        cfg.kill_wait.as_millis()
                    ),
                }
            }
        }
        Ending::Shutdown | Ending::ChildStopped(_) => {
            if exited.is_none() {
                child.close_link();
                let (result, reason) = wait_exit_while_beating(child, events, &mut last_beat, cfg);
                exited = result;
                if exited.is_none() {
                    log::error!(
                        "supervisor: server pid {pid} shutdown wait reason={reason} heartbeat_timeout_ms={} shutdown_wait_ms={}; killing it",
                        cfg.heartbeat_timeout.as_millis(),
                        cfg.shutdown_wait.as_millis()
                    );
                    let kill_at = Instant::now();
                    last_beat_to_kill = last_beat.map(|t| kill_at.saturating_duration_since(t));
                    if let Err(e) = child.kill() {
                        log::error!("supervisor: kill of server pid {pid} failed: {e}");
                    }
                    killed = true;
                    exited = wait_exit(child, cfg.kill_wait);
                    if exited.is_some() {
                        kill_to_exit = Some(kill_at.elapsed());
                    }
                }
            }
        }
    }
    child.close_link();

    let safe_off = match cube {
        Some(opener) => {
            log::warn!(
                "supervisor: blacking out the cube on Interface 0: SET_OUTPUT(0), 0x8D ring clear, 0x81 read-back"
            );
            safe_off(opener, &cfg.safe_off)
        }
        None => SafeOff::Skipped,
    };
    // A fault or a kill means the server may not have darkened the cube itself.
    let strict = matches!(ending, Ending::Fault(_)) || killed;
    let alarm = match &safe_off {
        SafeOff::Failed(e) => Some(e.clone()),
        SafeOff::NotOnBus(e) if strict => Some(format!(
            "{e} (an unplugged cube is dark; a plugged-in one is unverified)"
        )),
        SafeOff::NotOnBus(e) => {
            log::warn!("supervisor: no cube to verify after a clean stop: {e}");
            None
        }
        SafeOff::Verified { .. } | SafeOff::Skipped => None,
    };
    if let Some(reason) = &alarm {
        raise_alarm(alarm_out, reason, cfg);
    }
    if strict {
        log::error!(
            "supervisor: not restarting the server. Restart it by hand with `serve --supervised` once the cause is known; it comes up DISARMED"
        );
    } else {
        log::info!("supervisor: server pid {pid} stopped; supervisor exiting");
    }

    Report {
        child_pid: pid,
        ending,
        beats,
        max_gap,
        last_state,
        killed,
        last_beat_to_kill,
        kill_to_exit,
        child_exit: exited,
        safe_off,
        alarm,
    }
}

/// The child's command line: the parent's own `serve` arguments without
/// `--supervised`, plus `--supervisor-child`.
pub fn child_args<I: IntoIterator<Item = OsString>>(args: I) -> Vec<OsString> {
    let mut out: Vec<OsString> = args.into_iter().filter(|a| a != SUPERVISED_FLAG).collect();
    out.push(SUPERVISOR_CHILD_FLAG.into());
    out
}

/// `serve --supervised`: start the real server as a child of this process and
/// supervise it. Returns the process exit code.
pub fn run_supervised(allow_usb: bool) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(e) => {
            log::error!("supervisor: cannot find this program to start the server: {e}");
            return 1;
        }
    };
    let mut cmd = Command::new(exe);
    cmd.args(child_args(std::env::args_os().skip(1)));
    let (mut child, events) = match ProcessChild::spawn(cmd, Box::new(io::stdout())) {
        Ok(started) => started,
        Err(e) => {
            log::error!("supervisor: could not start the server: {e}");
            return 1;
        }
    };
    log::info!(
        "supervisor: started server pid {} (heartbeat every {} ms; kill after {} ms of silence, then {})",
        child.id(),
        HEARTBEAT_PERIOD.as_millis(),
        HEARTBEAT_TIMEOUT.as_millis(),
        if allow_usb {
            "SET_OUTPUT(0) + 0x8D + 0x81 on Interface 0"
        } else {
            "nothing else (simulator, no USB)"
        }
    );
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let flag = shutdown.clone();
        if let Err(e) = ctrlc::set_handler(move || flag.store(true, Ordering::SeqCst)) {
            log::warn!("supervisor: Ctrl+C handler not installed: {e}");
        }
    }
    if std::env::var(STDIN_WATCH_ENV).as_deref() == Ok("watch") {
        let flag = shutdown.clone();
        std::thread::Builder::new()
            .name("supervisor-stdin".into())
            .spawn(move || {
                let why = watch_own_stdin(&mut io::stdin(), &flag);
                log::warn!("supervisor: parent gone ({why}); shutting down the server");
            })
            .ok();
    }
    let cfg = config_from_env(std::env::var(ALARM_ONCE_ENV).ok().as_deref());
    let mut usb = crate::usb_output::UsbCubeOpener;
    let cube: Option<&mut dyn CubeOpener> = if allow_usb { Some(&mut usb) } else { None };
    let report = supervise(
        &mut child,
        &events,
        cube,
        &shutdown,
        &mut io::stderr(),
        &cfg,
    );
    log::info!(
        "supervisor: done: {:?}; {} heartbeats, longest gap {} ms; cube {:?}; exit code {}",
        report.ending,
        report.beats,
        report.max_gap.map_or(0, |g| g.as_millis()),
        report.safe_off,
        report.exit_code()
    );
    if let Some(path) = std::env::var_os(EXIT_RECORD_ENV) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut record: serde_json::Value = serde_json::from_str(&exit_record(&report, now)).expect("serialized exit record");
        if !allow_usb {
            crate::sim_receipt::finish(&mut record);
        }
        if let Err(e) = std::fs::write(&path, record.to_string() + "\n") {
            log::warn!("supervisor: could not write the exit record: {e}");
        }
    }
    report.exit_code()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    #[test]
    fn beat_lines_round_trip_and_survive_text_in_front() {
        for s in [BeatState::Disarmed, BeatState::Armed, BeatState::LaserOn] {
            let line = beat_line(s);
            assert!(line.ends_with('\n'));
            assert_eq!(parse_line(line.trim_end()), ("", Some(s)));
        }
        let glued = format!("partial print{}", beat_line(BeatState::Armed).trim_end());
        assert_eq!(parse_line(&glued), ("partial print", Some(BeatState::Armed)));
        assert_eq!(parse_line("lasercube-control v1 operator UI running"), ("lasercube-control v1 operator UI running", None));
        assert_eq!(parse_line(&format!("{HEARTBEAT_MARKER} ?")), ("", None));
    }

    #[test]
    fn beats_are_rate_limited_and_never_block() {
        let (tx, rx) = beat_channel();
        assert!(tx.offer(0, BeatState::Disarmed));
        assert!(!tx.offer(50, BeatState::Disarmed), "inside one period");
        assert!(tx.offer(100, BeatState::Armed));
        // Nobody drains: the channel fills, and offer still returns at once.
        for i in 2..50 {
            assert!(tx.offer(i * 100, BeatState::LaserOn));
        }
        let got: Vec<_> = rx.try_iter().collect();
        assert_eq!(got.len(), 4, "bounded channel kept only what fits");
        assert_eq!(&got[..2], &[BeatState::Disarmed, BeatState::Armed]);
    }

    struct BrokenPipe;
    impl Write for BrokenPipe {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "parent gone"))
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn pump_beats_writes_lines_and_stops_on_a_write_error() {
        let (tx, rx) = beat_channel();
        tx.offer(0, BeatState::LaserOn);
        drop(tx);
        let mut out = Vec::new();
        assert_eq!(pump_beats(rx, &mut out), "heartbeat channel closed");
        assert_eq!(String::from_utf8(out).unwrap(), beat_line(BeatState::LaserOn));

        let (tx, rx) = beat_channel();
        tx.offer(0, BeatState::Armed);
        let why = pump_beats(rx, &mut BrokenPipe);
        assert!(why.contains("heartbeat write to the supervisor failed"), "{why}");
    }

    #[test]
    fn own_stdin_eof_sets_the_shutdown_flag() {
        let flag = AtomicBool::new(false);
        let mut input: &[u8] = b"";
        assert_eq!(
            watch_own_stdin(&mut input, &flag),
            "supervisor pipe closed (stdin EOF)"
        );
        assert!(flag.load(Ordering::SeqCst));
    }

    #[test]
    fn alarm_once_env_writes_one_banner_and_defaults_keep_repeats() {
        assert_eq!(config_from_env(None).alarm_repeats, ALARM_REPEATS);
        assert_eq!(config_from_env(Some("0")).alarm_repeats, ALARM_REPEATS);
        assert_eq!(config_from_env(Some("1")).alarm_repeats, 1);
    }

    #[test]
    fn watch_parent_returns_on_eof() {
        let mut input: &[u8] = b"ignored bytes";
        assert_eq!(watch_parent(&mut input), "supervisor pipe closed (stdin EOF)");
    }

    #[test]
    fn child_args_swap_supervised_for_supervisor_child() {
        let args = ["serve", "--port", "8765", "--supervised", "--allow-usb"].map(OsString::from);
        let got = child_args(args);
        let want = ["serve", "--port", "8765", "--allow-usb", SUPERVISOR_CHILD_FLAG].map(OsString::from);
        assert_eq!(got, want);
    }

    /// T195: the supervised server gets the same hardware lock folder.
    #[test]
    fn child_args_keep_the_lock_dir() {
        let args = ["serve", "--supervised", "--allow-usb", "--lock-dir", "/x/repo"].map(OsString::from);
        let got = child_args(args);
        let want = ["serve", "--allow-usb", "--lock-dir", "/x/repo", SUPERVISOR_CHILD_FLAG].map(OsString::from);
        assert_eq!(got, want);
    }

    // --- fakes -------------------------------------------------------------

    /// Scripted child: exits when told to, can ignore a kill for a while.
    struct FakeChild {
        exit: Arc<Mutex<Option<ExitInfo>>>,
        killed_at: Option<Instant>,
        ignore_kill_for: Duration,
        exit_on_close: Option<i32>,
        kills: u32,
        closed: bool,
    }

    impl FakeChild {
        fn new() -> Self {
            Self {
                exit: Arc::new(Mutex::new(None)),
                killed_at: None,
                ignore_kill_for: Duration::ZERO,
                exit_on_close: Some(EXIT_SUPERVISOR_LOST),
                kills: 0,
                closed: false,
            }
        }
    }

    fn status(code: i32) -> ExitInfo {
        ExitInfo { code: Some(code), description: format!("exit status: {code}") }
    }

    impl SupervisedChild for FakeChild {
        fn id(&self) -> u32 {
            4242
        }
        fn try_wait(&mut self) -> Option<ExitInfo> {
            if let Some(at) = self.killed_at {
                if at.elapsed() >= self.ignore_kill_for {
                    let mut exit = self.exit.lock().unwrap();
                    if exit.is_none() {
                        *exit = Some(ExitInfo { code: None, description: "signal: 9 (SIGKILL)".into() });
                    }
                }
            }
            self.exit.lock().unwrap().clone()
        }
        fn kill(&mut self) -> io::Result<()> {
            self.kills += 1;
            self.killed_at.get_or_insert_with(Instant::now);
            Ok(())
        }
        fn close_link(&mut self) {
            if !self.closed {
                self.closed = true;
                if let Some(code) = self.exit_on_close {
                    self.exit.lock().unwrap().get_or_insert_with(|| status(code));
                }
            }
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum Op {
        Open,
        SetOutputOff,
        ClearRing,
        ReadOutput,
    }

    /// Scripted cube: open results, 0x81 value, and an op log.
    #[derive(Clone)]
    struct FakeCube {
        ops: Arc<Mutex<Vec<Op>>>,
        opens: Arc<Mutex<VecDeque<Result<(), CubeOpenError>>>>,
        output_stuck_on: bool,
    }

    impl FakeCube {
        fn new() -> Self {
            Self { ops: Arc::default(), opens: Arc::default(), output_stuck_on: false }
        }
        fn ops(&self) -> Vec<Op> {
            self.ops.lock().unwrap().clone()
        }
    }

    struct FakeLink {
        ops: Arc<Mutex<Vec<Op>>>,
        output_on: bool,
        stuck: bool,
    }

    impl CubeControl for FakeLink {
        fn set_output_off(&mut self) -> Result<(), String> {
            self.ops.lock().unwrap().push(Op::SetOutputOff);
            if !self.stuck {
                self.output_on = false;
            }
            Ok(())
        }
        fn clear_ring(&mut self) -> Result<(), String> {
            self.ops.lock().unwrap().push(Op::ClearRing);
            Ok(())
        }
        fn read_output_enabled(&mut self) -> Result<bool, String> {
            self.ops.lock().unwrap().push(Op::ReadOutput);
            Ok(self.output_on)
        }
    }

    impl CubeOpener for FakeCube {
        fn open(&mut self) -> Result<Box<dyn CubeControl>, CubeOpenError> {
            self.ops.lock().unwrap().push(Op::Open);
            if let Some(Err(e)) = self.opens.lock().unwrap().pop_front() {
                return Err(e);
            }
            Ok(Box::new(FakeLink { ops: self.ops.clone(), output_on: true, stuck: self.output_stuck_on }))
        }
    }

    fn fast_cfg() -> SupervisorConfig {
        SupervisorConfig {
            heartbeat_timeout: Duration::from_millis(300),
            first_beat_grace: Duration::from_millis(600),
            poll: Duration::from_millis(5),
            link_closed_wait: Duration::from_millis(100),
            kill_wait: Duration::from_millis(500),
            shutdown_wait: Duration::from_millis(300),
            safe_off: SafeOffPolicy {
                deadline: Duration::from_millis(400),
                retry: Duration::from_millis(20),
                not_found_for: Duration::from_millis(100),
            },
            alarm_repeats: 3,
            alarm_interval: Duration::from_millis(1),
        }
    }

    /// Run `supervise` while `script` drives the link from another thread.
    fn run(
        child: &mut FakeChild,
        cube: Option<&mut FakeCube>,
        shutdown: &AtomicBool,
        script: impl FnOnce(Sender<LinkEvent>) + Send + 'static,
    ) -> (Report, String) {
        let (tx, rx) = mpsc::channel();
        let driver = std::thread::spawn(move || script(tx));
        let mut alarm = Vec::new();
        let cube = cube.map(|c| c as &mut dyn CubeOpener);
        let report = supervise(child, &rx, cube, shutdown, &mut alarm, &fast_cfg());
        driver.join().unwrap();
        (report, String::from_utf8(alarm).unwrap())
    }

    fn beat(tx: &Sender<LinkEvent>, state: BeatState) {
        let _ = tx.send(LinkEvent::Beat { state, at: Instant::now() });
    }

    fn beats_for(tx: &Sender<LinkEvent>, n: u32, state: BeatState) {
        for _ in 0..n {
            beat(tx, state);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    const SAFE_OFF_ORDER: [Op; 4] = [Op::Open, Op::SetOutputOff, Op::ClearRing, Op::ReadOutput];

    #[test]
    fn silent_child_is_killed_then_the_cube_is_blacked_out_in_order() {
        let mut child = FakeChild::new();
        let mut cube = FakeCube::new();
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 5, BeatState::LaserOn);
            std::thread::sleep(Duration::from_millis(800)); // hung; link stays open
        });
        assert!(matches!(report.fault(), Some(Fault::HeartbeatTimeout { .. })), "{report:?}");
        assert_eq!(report.last_state, Some(BeatState::LaserOn));
        assert!(report.killed && child.kills == 1);
        assert!(report.last_beat_to_kill.unwrap() >= Duration::from_millis(300));
        assert_eq!(cube.ops(), SAFE_OFF_ORDER);
        assert_eq!(report.safe_off, SafeOff::Verified { attempts: 1 });
        assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
        assert!(alarm.is_empty());
    }

    #[test]
    fn no_first_heartbeat_is_a_fault() {
        let mut child = FakeChild::new();
        let (report, _) = run(&mut child, None, &AtomicBool::new(false), |_tx| {
            std::thread::sleep(Duration::from_millis(900));
        });
        assert!(matches!(report.fault(), Some(Fault::NoFirstHeartbeat { .. })), "{report:?}");
        assert!(report.killed);
        assert_eq!(report.safe_off, SafeOff::Skipped, "simulator: USB untouched");
        assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
    }

    #[test]
    fn pipe_closed_while_running_is_a_fault_and_the_child_is_killed() {
        let mut child = FakeChild::new();
        let mut cube = FakeCube::new();
        let (report, _) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 3, BeatState::Armed);
            let _ = tx.send(LinkEvent::Closed { at: Instant::now() });
        });
        assert_eq!(report.fault(), Some(&Fault::LinkClosed));
        assert!(report.killed);
        assert_eq!(cube.ops(), SAFE_OFF_ORDER);
    }

    #[test]
    fn crashed_child_is_a_fault_without_a_kill() {
        let mut child = FakeChild::new();
        let exit = child.exit.clone();
        let mut cube = FakeCube::new();
        let (report, _) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), move |tx| {
            beats_for(&tx, 3, BeatState::LaserOn);
            *exit.lock().unwrap() = Some(ExitInfo { code: Some(101), description: "exit status: 101".into() });
            let _ = tx.send(LinkEvent::Closed { at: Instant::now() });
        });
        assert!(matches!(report.fault(), Some(Fault::ChildExited(i)) if i.code == Some(101)), "{report:?}");
        assert!(!report.killed && child.kills == 0);
        assert_eq!(cube.ops(), SAFE_OFF_ORDER, "a crash still gets the blackout");
        assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
    }

    #[test]
    fn clean_child_exit_is_not_a_fault() {
        let mut child = FakeChild::new();
        let exit = child.exit.clone();
        let mut cube = FakeCube::new();
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), move |tx| {
            beats_for(&tx, 3, BeatState::Disarmed);
            *exit.lock().unwrap() = Some(status(0));
            let _ = tx.send(LinkEvent::Closed { at: Instant::now() });
        });
        assert!(matches!(report.ending, Ending::ChildStopped(_)), "{report:?}");
        assert_eq!(cube.ops(), SAFE_OFF_ORDER, "belt and braces after a clean stop too");
        assert_eq!(report.exit_code(), 0);
        assert!(alarm.is_empty());
    }

    #[test]
    fn shutdown_closes_the_link_and_waits_for_the_child() {
        let mut child = FakeChild::new();
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let (report, _) = run(&mut child, None, &shutdown, move |tx| {
            beats_for(&tx, 10, BeatState::Armed);
            flag.store(true, Ordering::SeqCst);
        });
        assert_eq!(report.ending, Ending::Shutdown);
        assert!(child.closed && !report.killed);
        assert_eq!(report.child_exit, Some(status(EXIT_SUPERVISOR_LOST)));
        assert_eq!(report.exit_code(), 0);
    }

    #[test]
    fn parent_stdin_eof_is_a_clean_shutdown_and_is_recorded() {
        let mut child = FakeChild::new();
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let (report, alarm) = run(&mut child, None, &shutdown, move |tx| {
            beats_for(&tx, 5, BeatState::Disarmed);
            let mut closed_pipe: &[u8] = b"";
            watch_own_stdin(&mut closed_pipe, &flag);
        });
        assert_eq!(report.ending, Ending::Shutdown);
        assert!(child.closed && !report.killed);
        assert_eq!(report.exit_code(), 0);
        assert!(alarm.is_empty());
        let rec: serde_json::Value = serde_json::from_str(&exit_record(&report, 42)).unwrap();
        assert_eq!(rec["exit"], 0);
        assert_eq!(rec["ending"], "shutdown");
        assert_eq!(rec["unix_time"], 42);
    }

    #[test]
    fn child_that_ignores_shutdown_is_killed() {
        let mut child = FakeChild::new();
        child.exit_on_close = None;
        let shutdown = AtomicBool::new(true);
        let (report, _) = run(&mut child, None, &shutdown, |_tx| {});
        assert_eq!(report.ending, Ending::Shutdown);
        assert!(report.killed);
        assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
    }

    #[test]
    fn hung_child_on_shutdown_is_killed_after_the_heartbeat_timeout_not_the_shutdown_wait() {
        let mut child = FakeChild::new();
        child.exit_on_close = None; // hung: ignores the closed link
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let (tx, rx) = mpsc::channel();
        let driver = std::thread::spawn(move || {
            beats_for(&tx, 3, BeatState::LaserOn);
            flag.store(true, Ordering::SeqCst); // operator Ctrl+C, beats already stopped
            std::thread::sleep(Duration::from_millis(1_500));
        });
        let cfg = SupervisorConfig { shutdown_wait: Duration::from_secs(10), ..fast_cfg() };
        let t0 = Instant::now();
        let report = supervise(&mut child, &rx, None, &shutdown, &mut Vec::new(), &cfg);
        assert!(t0.elapsed() < Duration::from_secs(3), "waited {:?}", t0.elapsed());
        assert_eq!(report.ending, Ending::Shutdown);
        assert!(report.killed);
        assert_eq!(report.exit_code(), EXIT_SERVER_FAULT);
        driver.join().unwrap();
    }

    #[test]
    fn child_that_ignores_the_kill_still_gets_the_blackout_attempt() {
        let mut child = FakeChild::new();
        child.ignore_kill_for = Duration::from_millis(5_000);
        let mut cube = FakeCube::new();
        let (report, _) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 2, BeatState::LaserOn);
            std::thread::sleep(Duration::from_millis(600));
        });
        assert!(report.killed);
        assert_eq!(report.child_exit, None, "still running after kill_wait");
        assert_eq!(cube.ops(), SAFE_OFF_ORDER);
    }

    #[test]
    fn busy_cube_is_retried_until_it_opens() {
        let mut cube = FakeCube::new();
        for _ in 0..3 {
            cube.opens.lock().unwrap().push_back(Err(CubeOpenError::Busy("LIBUSB_ERROR_BUSY".into())));
        }
        let got = safe_off(&mut cube, &fast_cfg().safe_off);
        assert_eq!(got, SafeOff::Verified { attempts: 4 });
        let ops = cube.ops();
        assert_eq!(&ops[ops.len() - 4..], SAFE_OFF_ORDER);
        assert_eq!(ops.iter().filter(|o| **o == Op::Open).count(), 4);
    }

    #[test]
    fn cube_that_never_opens_raises_the_press_estop_alarm() {
        let mut child = FakeChild::new();
        let mut cube = FakeCube::new();
        for _ in 0..1000 {
            cube.opens.lock().unwrap().push_back(Err(CubeOpenError::Busy("LIBUSB_ERROR_ACCESS".into())));
        }
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 2, BeatState::LaserOn);
            std::thread::sleep(Duration::from_millis(600));
        });
        assert!(matches!(report.safe_off, SafeOff::Failed(ref e) if e.contains("could not open")), "{report:?}");
        assert_eq!(report.exit_code(), EXIT_PRESS_ESTOP);
        assert_eq!(alarm.matches("PRESS E-STOP NOW").count(), 3);
        assert!(!cube.ops().contains(&Op::SetOutputOff));
    }

    #[test]
    fn output_flag_stuck_at_one_raises_the_alarm() {
        let mut child = FakeChild::new();
        let mut cube = FakeCube::new();
        cube.output_stuck_on = true;
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 2, BeatState::LaserOn);
            std::thread::sleep(Duration::from_millis(600));
        });
        assert!(matches!(report.safe_off, SafeOff::Failed(ref e) if e.contains("0x81) still reads 1")), "{report:?}");
        assert_eq!(report.exit_code(), EXIT_PRESS_ESTOP);
        assert!(alarm.contains("PRESS E-STOP NOW"));
        let ops = cube.ops();
        assert_eq!(&ops[..4], SAFE_OFF_ORDER, "retried, each time in the same order");
        assert!(ops.len() > 4);
    }

    #[test]
    fn missing_cube_alarms_after_a_fault_but_not_after_a_clean_stop() {
        let not_found = || {
            let cube = FakeCube::new();
            for _ in 0..1000 {
                cube.opens.lock().unwrap().push_back(Err(CubeOpenError::NotFound("no device".into())));
            }
            cube
        };
        let mut cube = not_found();
        let mut child = FakeChild::new();
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(false), |tx| {
            beats_for(&tx, 2, BeatState::LaserOn);
            std::thread::sleep(Duration::from_millis(600));
        });
        assert!(matches!(report.safe_off, SafeOff::NotOnBus(_)));
        assert_eq!(report.exit_code(), EXIT_PRESS_ESTOP);
        assert!(alarm.contains("PRESS E-STOP NOW"));

        let mut cube = not_found();
        let mut child = FakeChild::new();
        let (report, alarm) = run(&mut child, Some(&mut cube), &AtomicBool::new(true), |_tx| {});
        assert!(matches!(report.safe_off, SafeOff::NotOnBus(_)));
        assert_eq!(report.exit_code(), 0);
        assert!(alarm.is_empty());
    }

    #[test]
    fn queued_beats_from_a_stall_in_the_supervisor_do_not_trip_it() {
        let mut child = FakeChild::new();
        let shutdown = Arc::new(AtomicBool::new(false));
        let flag = shutdown.clone();
        let (tx, rx) = mpsc::channel();
        // An old beat and a fresh one are already queued when the loop first looks.
        let now = Instant::now();
        let old = now.checked_sub(Duration::from_millis(2_000)).unwrap_or(now);
        tx.send(LinkEvent::Beat { state: BeatState::Armed, at: old }).unwrap();
        tx.send(LinkEvent::Beat { state: BeatState::Armed, at: now }).unwrap();
        let driver = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            flag.store(true, Ordering::SeqCst);
            drop(tx);
        });
        let report = supervise(&mut child, &rx, None, &shutdown, &mut Vec::new(), &fast_cfg());
        driver.join().unwrap();
        assert_eq!(report.ending, Ending::Shutdown, "{report:?}");
        assert_eq!(report.beats, 2);
    }

    #[test]
    fn exit_codes() {
        let base = Report {
            child_pid: 1,
            ending: Ending::Shutdown,
            beats: 0,
            max_gap: None,
            last_state: None,
            killed: false,
            last_beat_to_kill: None,
            kill_to_exit: None,
            child_exit: None,
            safe_off: SafeOff::Skipped,
            alarm: None,
        };
        assert_eq!(base.exit_code(), 0);
        let fault = Report { ending: Ending::Fault(Fault::LinkClosed), ..base.clone() };
        assert_eq!(fault.exit_code(), EXIT_SERVER_FAULT);
        let alarm = Report { alarm: Some("x".into()), ..fault };
        assert_eq!(alarm.exit_code(), EXIT_PRESS_ESTOP);
        assert!(alarm_banner("why").contains("PRESS E-STOP NOW"));
    }
}
