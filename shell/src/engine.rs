//! Spawning and stopping the supervised engine (plan 4.1).
//!
//! The shell is the parent of `lasercube-control serve --supervised` and holds
//! the write end of the supervisor's stdin. The supervisor is started with
//! `LASERCUBE_SUPERVISOR_STDIN=watch`, so EOF on that pipe is an operator
//! shutdown. Quit closes the pipe on purpose; a crash or a kill of the shell
//! closes it too, because the OS closes the shell's handles. Either way the
//! supervisor runs its normal ending (child link closed, wait, kill if hung,
//! and `safe_off` in USB mode). The shell never kills the supervisor: it may
//! still be inside `safe_off`.

use crate::http;
use crate::policy::{self, EngineState};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 8765;
/// How long Quit waits for the supervisor. Worst path: 1 s silence, 2 s kill
/// wait, 5 s `safe_off`, plus the 3 s shutdown wait.
pub const QUIT_WAIT: Duration = Duration::from_secs(15);
/// Session end (logoff, shutdown): the OS gives us only a few seconds.
pub const SESSION_END_WAIT: Duration = Duration::from_secs(5);
/// Engine start: the supervisor allows 15 s for the first heartbeat.
pub const READY_WAIT: Duration = Duration::from_secs(20);

pub const ENGINE_NAME: &str = "lasercube-control";

#[derive(Clone, Debug)]
pub struct Options {
    pub port: u16,
    /// Only when asked for: otherwise the engine uses the port saved in Setup.
    pub osc_port: Option<u16>,
}

impl Options {
    pub fn from_env() -> Self {
        let num = |k: &str| std::env::var(k).ok().and_then(|v| v.parse().ok());
        Self {
            port: num("LASERCUBE_PORT").unwrap_or(DEFAULT_PORT),
            osc_port: num("LASERCUBE_OSC_PORT"),
        }
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/", self.port)
    }
}

/// The engine binary: `$LASERCUBE_ENGINE`, else the sibling of this executable
/// (never whatever `lasercube-control` is on PATH).
pub fn engine_path() -> io::Result<PathBuf> {
    if let Some(p) = std::env::var_os("LASERCUBE_ENGINE") {
        return Ok(PathBuf::from(p));
    }
    let exe = std::env::current_exe()?;
    let dir = exe.parent().unwrap_or(Path::new("."));
    Ok(dir.join(format!("{ENGINE_NAME}{}", std::env::consts::EXE_SUFFIX)))
}

/// Per-user log folder (created). macOS: ~/Library/Logs/LaserCubeControl.
/// Windows: %LOCALAPPDATA%\LaserCubeControl\logs. Else a temp folder.
pub fn log_dir() -> PathBuf {
    let dir = if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/LaserCubeControl"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA")
            .map(|a| PathBuf::from(a).join("LaserCubeControl").join("logs"))
    } else {
        None
    }
    .unwrap_or_else(|| std::env::temp_dir().join("LaserCubeControl"));
    let _ = fs::create_dir_all(&dir);
    dir
}

/// The supervisor's one-line exit record from the previous run, if any.
pub fn read_exit_record(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// Why the shell is closing the supervisor's stdin. Diagnostic only: the
/// supervisor sees plain EOF in every case and cannot tell them apart, so the
/// shell records its own side in `server.log` (T227).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShutdownCause {
    /// Tray / app-menu Quit.
    QuitMenu,
    /// Source menu: the session is replaced by a Simulator or Hardware USB one.
    #[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
    ModeChange,
    /// Windows WM_ENDSESSION (logoff / OS shutdown).
    #[cfg_attr(not(windows), allow(dead_code))]
    SessionEnd,
    /// Event loop destroyed (macOS applicationWillTerminate) and the engine was still running.
    LoopDestroyed,
    /// Engine did not become ready, or startup failed in the GUI.
    StartupFailure,
    /// `--self-test` / headless harness.
    Headless,
}

impl ShutdownCause {
    pub fn as_str(self) -> &'static str {
        match self {
            ShutdownCause::QuitMenu => "quit_menu",
            ShutdownCause::ModeChange => "mode_change",
            ShutdownCause::SessionEnd => "session_end",
            ShutdownCause::LoopDestroyed => "loop_destroyed",
            ShutdownCause::StartupFailure => "startup_failure",
            ShutdownCause::Headless => "headless",
        }
    }
}

/// One `server.log` line from the shell's side of a shutdown. `phase` is
/// `link_closed` (written right after the pipe is closed) or `done`.
pub fn shell_shutdown_line(
    cause: ShutdownCause,
    phase: &str,
    unix_ms: u128,
    waited_ms: u128,
    result: Option<Option<i32>>,
) -> String {
    let result = match result {
        None => String::new(),
        Some(Some(code)) => format!(" supervisor_exit={code}"),
        Some(None) => " supervisor_exit=still_running".to_string(),
    };
    format!(
        "[shell unix_ms={unix_ms}] shutdown cause={} phase={phase} waited_ms={waited_ms}{result}\n",
        cause.as_str()
    )
}

pub struct Engine {
    child: Child,
    /// Write end of the supervisor's stdin. Dropping it is the shutdown signal.
    link: Option<ChildStdin>,
    pub opts: Options,
    pub exit_record: PathBuf,
    pub log_file: PathBuf,
    exited: Option<Option<i32>>,
}

/// The command line a normal start uses. Never `--allow-usb`: double-click,
/// login and crash restarts are simulator-only and boot DISARMED.
pub fn serve_args(opts: &Options) -> Vec<String> {
    let mut args: Vec<String> = vec!["serve".into(), "--port".into(), opts.port.to_string()];
    if let Some(p) = opts.osc_port {
        args.extend(["--osc-port".into(), p.to_string()]);
    }
    args.push("--supervised".into());
    args
}

impl Engine {
    pub fn spawn(opts: Options) -> io::Result<Engine> {
        Self::start(opts, None)
    }

    fn start(opts: Options, hardware_lock: Option<&Path>) -> io::Result<Engine> {
        let exe = engine_path()?;
        if !exe.exists() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("engine not found at {}", exe.display()),
            ));
        }
        let logs = log_dir();
        let log_file = logs.join("server.log");
        let exit_record = logs.join("last-exit.json");
        let _ = fs::remove_file(&exit_record);
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_file)?;
        let mut cmd = Command::new(&exe);
        cmd.args(serve_args(&opts));
        if let Some(root) = hardware_lock {
            cmd.args(["--allow-usb", "--lock-dir"]).arg(root);
        }
        cmd.env("LASERCUBE_SUPERVISOR_STDIN", "watch")
            .env("LASERCUBE_ALARM_ONCE", "1")
            .env("LASERCUBE_EXIT_RECORD", &exit_record)
            .stdin(Stdio::piped())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        if let Some(dir) = exe.parent() {
            cmd.current_dir(dir);
        }
        no_console_window(&mut cmd);
        let mut child = cmd.spawn()?;
        let link = child.stdin.take();
        Ok(Engine {
            child,
            link,
            opts,
            exit_record,
            log_file,
            exited: None,
        })
    }

    /// Only an explicit native menu request may replace an owned session.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn replace_session(
        &mut self,
        next: Options,
        lock: Option<&Path>,
        quitting: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        if self.try_exit().is_some() {
            return Err("The previous engine already exited.".into());
        }
        if self.shutdown(ShutdownCause::ModeChange, QUIT_WAIT) != Some(0) || http::port_answers(self.opts.port) {
            return Err(
                "Could not verify a clean shutdown. Check the physical E-stop and engine log."
                    .into(),
            );
        }
        if quitting.load(std::sync::atomic::Ordering::SeqCst) || http::port_answers(next.port) {
            return Err("Quitting or the requested port is in use. No new engine started.".into());
        }
        *self = Self::start(next, lock).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// `Some(code)` once the supervisor has exited (code `None` = killed by a signal).
    pub fn try_exit(&mut self) -> Option<Option<i32>> {
        if self.exited.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exited = Some(status.code());
            }
        }
        self.exited
    }

    /// Wait until `/api/state` reports a DISARMED simulator. Fails if the
    /// supervisor exits first or `timeout` passes.
    pub fn wait_ready(&mut self, timeout: Duration) -> Result<EngineState, String> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_exit() {
                return Err(format!(
                    "engine exited before it was ready (code {code:?}); see {}",
                    self.log_file.display()
                ));
            }
            if let Ok(r) = http::get_state(self.opts.port, Duration::from_millis(800)) {
                if r.status == 200 {
                    if let Some(s) = policy::parse_state(&r.body) {
                        if policy::is_ready(&s) {
                            return Ok(s);
                        }
                        return Err(format!("engine came up in an unexpected state: {s:?}"));
                    }
                }
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "engine did not answer on port {} within {} s",
                    self.opts.port,
                    timeout.as_secs()
                ));
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }

    /// Close the supervisor's stdin (operator shutdown) and wait up to
    /// `timeout`. Never kills the supervisor. Returns its exit code, `None` if
    /// it is still running its shutdown when the wait ends. `cause` is logged
    /// only; it changes no behaviour. The log appends happen after the pipe is
    /// closed (and after the wait), never before.
    pub fn shutdown(&mut self, cause: ShutdownCause, timeout: Duration) -> Option<i32> {
        let started = Instant::now();
        let first = self.link.take().is_some();
        if first {
            self.note(shell_shutdown_line(cause, "link_closed", unix_ms(), 0, None));
        }
        let deadline = started + timeout;
        let result = loop {
            if let Some(code) = self.try_exit() {
                break Some(code.unwrap_or(-1));
            }
            if Instant::now() >= deadline {
                break None;
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        if first {
            self.note(shell_shutdown_line(
                cause,
                "done",
                unix_ms(),
                started.elapsed().as_millis(),
                Some(result),
            ));
        }
        result
    }

    /// Best-effort append to `server.log`; never fails the shutdown.
    fn note(&self, line: String) {
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&self.log_file) {
            let _ = io::Write::write_all(&mut f, line.as_bytes());
        }
    }

    /// Test-only last resort so a stuck mock engine cannot outlive the test.
    /// Production shutdown never kills the supervisor.
    #[cfg(all(test, any(windows, target_os = "macos")))]
    pub(crate) fn stop_for_test(&mut self) {
        if self.shutdown(ShutdownCause::Headless, QUIT_WAIT).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = Some(None);
        }
    }
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

#[cfg(windows)]
fn no_console_window(cmd: &mut Command) {
    use std::os::windows::process::CommandExt;
    // CREATE_NO_WINDOW: the console-subsystem engine gets a hidden console
    // (its Ctrl+C handler and stdio keep working) instead of a flashing window.
    // Not a Job Object with KILL_ON_JOB_CLOSE: the supervisor must outlive a
    // killed shell to run safe_off (plan 1.6).
    cmd.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
fn no_console_window(_cmd: &mut Command) {}

/// Is a log file usable (for messages that point at it)?
pub fn describe_log(path: &Path) -> String {
    match File::open(path) {
        Ok(_) => path.display().to_string(),
        Err(_) => format!("{} (not written yet)", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_start_is_supervised_simulator_never_usb() {
        let a = serve_args(&Options { port: 8765, osc_port: Some(9100) });
        assert_eq!(a, ["serve", "--port", "8765", "--osc-port", "9100", "--supervised"]);
        // No port asked for: the engine uses the one saved in Setup.
        let a = serve_args(&Options { port: 8765, osc_port: None });
        assert_eq!(a, ["serve", "--port", "8765", "--supervised"]);
        assert!(!a
            .iter()
            .any(|x| x.contains("allow-usb") || x.contains("allow-host")));
    }

    #[test]
    fn shell_shutdown_lines_name_the_cause_and_result() {
        let a = shell_shutdown_line(ShutdownCause::QuitMenu, "link_closed", 5, 0, None);
        assert_eq!(a, "[shell unix_ms=5] shutdown cause=quit_menu phase=link_closed waited_ms=0\n");
        let b = shell_shutdown_line(ShutdownCause::SessionEnd, "done", 9, 1234, Some(Some(70)));
        assert!(b.contains("cause=session_end") && b.contains("waited_ms=1234") && b.contains("supervisor_exit=70"), "{b}");
        let c = shell_shutdown_line(ShutdownCause::LoopDestroyed, "done", 9, 5000, Some(None));
        assert!(c.contains("supervisor_exit=still_running"), "{c}");
        for (cause, s) in [
            (ShutdownCause::StartupFailure, "startup_failure"),
            (ShutdownCause::Headless, "headless"),
            (ShutdownCause::ModeChange, "mode_change"),
        ] {
            assert_eq!(cause.as_str(), s);
        }
    }

    #[test]
    fn engine_is_the_sibling_binary() {
        std::env::remove_var("LASERCUBE_ENGINE");
        let p = engine_path().unwrap();
        let exe = std::env::current_exe().unwrap();
        assert_eq!(p.parent(), exe.parent());
        assert!(p
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with(ENGINE_NAME));
    }
}
