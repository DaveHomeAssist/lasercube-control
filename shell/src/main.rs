//! Laser Live: the native Windows and macOS shell around the supervised
//! `lasercube-control` engine. See docs/plans/native-shell-plan.md and
//! docs/NATIVE-APPS.md.
//!
//! Modes:
//! - no arguments: window + tray (Windows, macOS).
//! - `--self-test`: start the engine, check it, black out, quit through the
//!   stdin pipe, check the port closed. No window. Used by CI.
//! - `--headless`: start the engine and block (CI kills this process to prove
//!   a dead shell never orphans a live server).

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
// On Linux only the headless/self-test paths build (CI and tests); the GUI
// helpers they share with Windows and macOS are unused there.
#![cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]

mod engine;
#[cfg(any(windows, target_os = "macos"))]
mod gui;
mod http;
mod policy;
mod save;
mod session_end;

use engine::{Engine, Options};
use std::io::Write;
use std::time::{Duration, Instant};

const HELP: &str =
    "Laser Live (lasercube-shell) - native window around the supervised LaserCube engine

USAGE:
  lasercube-shell                 open the Laser Live window (simulator, boots DISARMED)
  lasercube-shell --self-test     start, check, black out and stop the engine; no window
  lasercube-shell --headless      start the engine and wait (no window)
  lasercube-shell --version

OPTIONS:
  --port N        operator UI port (default $LASERCUBE_PORT or 8765)
  --osc-port N    OSC port (default $LASERCUBE_OSC_PORT, else the saved port or 9000)

Startup always uses the simulator. Use the Source menu to change sessions.";

enum Mode {
    Gui,
    SelfTest,
    Headless,
}

fn main() {
    attach_parent_console();
    let mut opts = Options::from_env();
    let mut mode = Mode::Gui;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--self-test" => mode = Mode::SelfTest,
            "--headless" => mode = Mode::Headless,
            "--version" | "-V" => {
                say(&format!("lasercube-shell {} (Laser Live)", env!("CARGO_PKG_VERSION")));
                return;
            }
            "--help" | "-h" => {
                say(HELP);
                return;
            }
            "--port" | "--osc-port" => {
                let Some(n) = args.next().and_then(|v| v.parse::<u16>().ok()) else {
                    fail(&format!("{a} needs a port number"));
                };
                if a == "--port" {
                    opts.port = n;
                } else {
                    opts.osc_port = Some(n);
                }
            }
            "--allow-usb" => fail("USB startup is disabled. Use the Source menu."),
            // macOS adds -psn_... when launched from Finder on old systems.
            other if other.starts_with("-psn_") => {}
            other => fail(&format!("unknown argument {other:?}\n\n{HELP}")),
        }
    }
    let code = match mode {
        Mode::SelfTest => self_test(opts),
        Mode::Headless => headless(opts),
        Mode::Gui => run_gui(opts),
    };
    std::process::exit(code);
}

fn say(msg: &str) {
    let mut out = std::io::stdout();
    let _ = writeln!(out, "{msg}");
    let _ = out.flush();
}

fn fail(msg: &str) -> ! {
    let _ = writeln!(std::io::stderr(), "lasercube-shell: {msg}");
    std::process::exit(2);
}

#[cfg(any(windows, target_os = "macos"))]
fn run_gui(opts: Options) -> i32 {
    gui::run(opts)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn run_gui(_opts: Options) -> i32 {
    fail("the Laser Live window is built for Windows and macOS only; use --self-test or --headless here");
}

/// A GUI-subsystem exe started from a terminal has no console; reuse the
/// parent's so --self-test and --version print when run by hand.
#[cfg(windows)]
fn attach_parent_console() {
    use windows_sys::Win32::System::Console::{
        AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
    };
    // A GUI-subsystem exe gets no console. Borrow the parent's (a terminal
    // running `Laser Live.exe --self-test`) only when stdout was not already
    // redirected to a file or pipe (CI), so redirected output stays put.
    unsafe {
        let out = GetStdHandle(STD_OUTPUT_HANDLE);
        if out.is_null() || out as isize == -1 {
            AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[cfg(not(windows))]
fn attach_parent_console() {}

fn headless(opts: Options) -> i32 {
    let mut engine = match Engine::spawn(opts) {
        Ok(e) => e,
        Err(e) => fail(&format!("could not start the engine: {e}")),
    };
    match engine.wait_ready(engine::READY_WAIT) {
        Ok(_) => say(&format!(
            "READY port={} supervisor_pid={}",
            engine.opts.port,
            engine.pid()
        )),
        Err(e) => {
            let code = engine.shutdown(engine::ShutdownCause::StartupFailure, engine::QUIT_WAIT);
            fail(&format!("{e} (supervisor exit {code:?})"));
        }
    }
    let shared = session_end::install(engine);
    loop {
        let exited = shared.lock().unwrap().as_mut().and_then(|e| e.try_exit());
        if let Some(code) = exited {
            say(&format!("supervisor exited with {code:?}"));
            return code.unwrap_or(1);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn check(ok: bool, what: &str, failures: &mut Vec<String>) {
    say(&format!("{} {what}", if ok { "PASS" } else { "FAIL" }));
    if !ok {
        failures.push(what.to_string());
    }
}

fn self_test(opts: Options) -> i32 {
    let mut failures = Vec::new();
    say(&format!("self-test: engine {:?}", engine::engine_path()));
    check(
        !http::port_answers(opts.port),
        "nothing already listening on the port",
        &mut failures,
    );
    let mut engine = match Engine::spawn(opts.clone()) {
        Ok(e) => e,
        Err(e) => {
            say(&format!("FAIL could not start the engine: {e}"));
            return 1;
        }
    };
    let ready = engine.wait_ready(engine::READY_WAIT);
    check(
        ready.is_ok(),
        &format!("engine ready, DISARMED, allow_usb=false ({ready:?})"),
        &mut failures,
    );

    let foreign = http::get_state_with_host(opts.port, "evil.example:80", Duration::from_secs(2));
    check(
        matches!(&foreign, Ok(r) if r.status == 403),
        "Host guard still refuses a foreign Host (403)",
        &mut failures,
    );
    let report = http::get_report(opts.port, Duration::from_secs(2));
    check(
        matches!(&report, Ok(r) if r.status == 200 && r.body.contains("<title>Laser Live report</title>")),
        "GET /report serves the recovery page",
        &mut failures,
    );
    check(
        policy::allowed_url(
            &format!("http://127.0.0.1:{}", opts.port),
            &format!("http://127.0.0.1:{}/report", opts.port),
        ),
        "the window's navigation rule allows /report",
        &mut failures,
    );
    let bo = http::post_disarm(opts.port, Duration::from_secs(2));
    check(
        matches!(&bo, Ok(r) if r.status == 200),
        "POST /api/disarm accepted",
        &mut failures,
    );
    let after = http::get_state(opts.port, Duration::from_secs(2))
        .ok()
        .and_then(|r| policy::parse_state(&r.body));
    check(
        after
            .as_ref()
            .is_some_and(|s| s.output == policy::Output::Disarmed),
        "still DISARMED after disarm",
        &mut failures,
    );

    let t0 = Instant::now();
    let code = engine.shutdown(engine::ShutdownCause::Headless, engine::QUIT_WAIT);
    check(
        code == Some(0),
        &format!(
            "supervisor exits 0 when its stdin closes (got {code:?} in {} ms)",
            t0.elapsed().as_millis()
        ),
        &mut failures,
    );
    let mut closed = false;
    for _ in 0..50 {
        if !http::port_answers(opts.port) {
            closed = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    check(closed, "port closed after quit", &mut failures);
    let rec = engine::read_exit_record(&engine.exit_record);
    check(
        rec.as_deref().is_some_and(|r| r.contains("\"exit\":0")),
        &format!("exit record written ({rec:?})"),
        &mut failures,
    );
    if failures.is_empty() {
        say("self-test PASSED");
        0
    } else {
        say(&format!("self-test FAILED: {failures:?}"));
        1
    }
}
