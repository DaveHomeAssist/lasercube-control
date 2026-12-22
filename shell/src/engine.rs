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
pub const DEFAULT_OSC_PORT: u16 = 9000;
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
    pub osc_port: u16,
}

impl Options {
    pub fn from_env() -> Self {
        let num = |k: &str, d: u16| {
            std::env::var(k)
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(d)
        };
        Self {
            port: num("LASERCUBE_PORT", DEFAULT_PORT),
            osc_port: num("LASERCUBE_OSC_PORT", DEFAULT_OSC_PORT),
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
    vec![
        "serve".into(),
        "--port".into(),
        opts.port.to_string(),
        "--osc-port".into(),
        opts.osc_port.to_string(),
        "--supervised".into(),
    ]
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
    #[cfg(target_os = "macos")]
    pub fn replace_session(
        &mut self,
        next: Options,
        lock: Option<&Path>,
        quitting: &std::sync::atomic::AtomicBool,
    ) -> Result<(), String> {
        if self.try_exit().is_some() {
            return Err("The previous engine already exited.".into());
        }
        if self.shutdown(QUIT_WAIT) != Some(0) || http::port_answers(self.opts.port) {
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
    /// it is still running its shutdown when the wait ends.
    pub fn shutdown(&mut self, timeout: Duration) -> Option<i32> {
        self.link.take();
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.try_exit() {
                return Some(code.unwrap_or(-1));
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Test-only last resort so a stuck mock engine cannot outlive the test.
    /// Production shutdown never kills the supervisor.
    #[cfg(all(test, target_os = "macos"))]
    pub(crate) fn stop_for_test(&mut self) {
        if self.shutdown(QUIT_WAIT).is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.exited = Some(None);
        }
    }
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
        let a = serve_args(&Options {
            port: 8765,
            osc_port: 9000,
        });
        assert_eq!(
            a,
            [
                "serve",
                "--port",
                "8765",
                "--osc-port",
                "9000",
                "--supervised"
            ]
        );
        assert!(!a
            .iter()
            .any(|x| x.contains("allow-usb") || x.contains("allow-host")));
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
