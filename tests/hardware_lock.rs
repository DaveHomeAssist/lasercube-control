//! T195: the hardware lock end to end, with the real binary: `serve
//! --allow-usb` (no cube attached, so nothing can emit) plus the `pause` CLI.
//!
//! Proves the lock folder does not depend on the working directory, that a
//! locked engine refuses ARM and LASER ON over HTTP, that a lock written while
//! ARMED blacks out through the feeder, and that `pause clear` unlocks without
//! a restart.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_lasercube-control");

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lc-t195-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn pause(dir: &Path, args: &[&str]) -> String {
    let o = Command::new(BIN).arg("pause").args(args).arg("--dir").arg(dir).output().unwrap();
    assert!(o.status.success(), "pause {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).into_owned()
}

struct Server {
    child: Child,
    port: u16,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `serve --allow-usb` started in `cwd` with the given extra args; waits for
/// the "running at http://127.0.0.1:PORT" line.
fn serve(cwd: &Path, extra: &[&str], env: &[(&str, &Path)]) -> Server {
    let mut cmd = Command::new(BIN);
    cmd.args(["serve", "--allow-usb", "--port", "0", "--osc-port", "0"])
        .args(extra)
        .current_dir(cwd)
        .env_remove("LASERCUBE_LOCK_DIR")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().unwrap();
    let out = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
                let port: String = rest.chars().take_while(char::is_ascii_digit).collect();
                let _ = tx.send(port.parse::<u16>().unwrap());
            }
        }
    });
    let port = rx.recv_timeout(Duration::from_secs(30)).expect("server never printed its port");
    Server { child, port }
}

/// Windows can raise WSAECONNRESET after `Connection: close` even when the
/// body already arrived, so a reset after bytes is EOF.
fn read_http_response(stream: &mut std::net::TcpStream) -> String {
    use std::io::{ErrorKind, Read};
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

fn http(port: u16, method: &str, path: &str) -> (u16, serde_json::Value) {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let body = if method == "POST" { "{}" } else { "" };
    write!(
        s,
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let out = read_http_response(&mut s);
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let json = out.split("\r\n\r\n").nth(1).and_then(|b| serde_json::from_str(b).ok()).unwrap_or(serde_json::Value::Null);
    (code, json)
}

fn output_state(port: u16) -> String {
    http(port, "GET", "/api/state").1["output_state"].as_str().unwrap_or("").to_string()
}

fn live_lock(port: u16) -> Option<String> {
    http(port, "GET", "/api/live").1["paused"].as_str().map(str::to_string)
}

#[test]
fn locked_engine_refuses_light_and_lock_while_armed_blacks_out() {
    let lock = scratch("e2e-lock");
    let elsewhere = scratch("e2e-cwd"); // the server starts here: no PAUSE.json above it
    let out = pause(&lock, &["set", "--by", "DAVE", "--why", "end-to-end test"]);
    assert!(out.starts_with("Hardware locked by DAVE at "), "{out}");

    let srv = serve(&elsewhere, &["--lock-dir", lock.to_str().unwrap()], &[]);
    let l = live_lock(srv.port).expect("locked engine reports the lock");
    assert!(l.starts_with("Hardware locked by DAVE at ") && l.ends_with(": end-to-end test"), "{l}");
    let (code, body) = http(srv.port, "POST", "/api/arm_step");
    assert_eq!(code, 423, "{body}");
    assert_eq!(body["locked"], true);
    assert_eq!(http(srv.port, "POST", "/api/laser_on").0, 423);
    assert_eq!(output_state(srv.port), "disarmed");

    // Unlock without a restart, ARM (no cube attached: ARMED is still blanked).
    assert!(pause(&lock, &["clear", "--by", "DAVE"]).starts_with("Hardware unlocked by DAVE"));
    assert_eq!(live_lock(srv.port), None);
    assert_eq!(http(srv.port, "POST", "/api/arm_step").0, 200);
    assert_eq!(output_state(srv.port), "armed");
    // Keep the UI heartbeat alive so only the lock can black out.
    let port = srv.port;
    let beat = std::thread::spawn(move || {
        for _ in 0..40 {
            let _ = http(port, "POST", "/api/heartbeat");
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(output_state(srv.port), "armed");
    let t0 = Instant::now();
    pause(&lock, &["set", "--by", "MICKEY"]);
    while output_state(srv.port) != "disarmed" {
        assert!(t0.elapsed() < Duration::from_secs(3), "lock while ARMED never blacked out");
        std::thread::sleep(Duration::from_millis(10));
    }
    // Includes the CLI process start; the engine's own share is bounded in the unit tests.
    eprintln!("T195 e2e: pause set -> DISARMED in {} ms (incl. CLI start)", t0.elapsed().as_millis());
    let events = http(srv.port, "GET", "/api/events?since=0").1.to_string();
    assert!(events.contains("Blackout: hardware locked (PAUSE.json)"), "{events}");
    let _ = beat.join();
}

#[test]
fn deleted_lock_file_counts_as_locked_and_env_var_sets_the_folder() {
    let lock = scratch("e2e-env");
    let elsewhere = scratch("e2e-env-cwd");
    pause(&lock, &["clear", "--by", "DAVE"]);
    let srv = serve(&elsewhere, &[], &[("LASERCUBE_LOCK_DIR", &lock)]);
    assert_eq!(live_lock(srv.port), None, "env var folder is unlocked");
    std::fs::remove_file(lock.join("PAUSE.json")).unwrap();
    let l = live_lock(srv.port).expect("missing file locks");
    assert!(l.contains("no lock file at"), "{l}");
    assert_eq!(http(srv.port, "POST", "/api/arm_step").0, 423);
    // The simulator is never locked, whatever the lock folder says.
    let mut sim = Command::new(BIN)
        .args(["serve", "--port", "0", "--osc-port", "0", "--lock-dir"])
        .arg(&lock)
        .current_dir(&elsewhere)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut line = String::new();
    let mut r = BufReader::new(sim.stdout.take().unwrap());
    let port = loop {
        line.clear();
        assert!(r.read_line(&mut line).unwrap() > 0, "simulator exited");
        if let Some(rest) = line.split("http://127.0.0.1:").nth(1) {
            break rest.chars().take_while(char::is_ascii_digit).collect::<String>().parse::<u16>().unwrap();
        }
    };
    assert_eq!(live_lock(port), None);
    assert_eq!(http(port, "POST", "/api/arm_step").0, 200);
    let _ = sim.kill();
    let _ = sim.wait();
}

#[test]
fn pause_status_reports_the_lock_file_and_state() {
    let lock = scratch("status");
    let o = Command::new(BIN).args(["pause", "status", "--local", "--dir"]).arg(&lock).output().unwrap();
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.starts_with("HARDWARE LOCKED"), "missing file: {out}");
    assert!(out.contains("PAUSE.json"), "{out}");
    pause(&lock, &["clear", "--by", "DAVE"]);
    let o = Command::new(BIN).args(["pause", "status", "--local", "--dir"]).arg(&lock).output().unwrap();
    assert!(String::from_utf8_lossy(&o.stdout).starts_with("hardware unlocked"));
    let o = Command::new(BIN).args(["pause", "set", "--dir"]).arg(&lock).output().unwrap();
    assert!(!o.status.success(), "--by is required");
}
