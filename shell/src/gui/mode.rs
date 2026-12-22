//! Native menu only. No webview message, URL, saved preference or launch
//! argument can request the transition to USB.
use super::{disarm_and_confirm, wait_ready, Options, Shared};
use crate::{http, policy};
use std::{
    net::TcpListener,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

pub(super) fn lock_root() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or("Home directory unavailable")?;
    let root = std::env::var_os("LASERCUBE_LOCK_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(home).join("Code/lasercube-control"));
    if !root.is_absolute() || !root.join(".git").exists() || !root.join("PAUSE.json").is_file() {
        return Err(format!(
            "Cannot locate the shared hardware lock in {}. Check the Laser Live checkout.",
            root.display()
        ));
    }
    if std::env::var_os("LASERCUBE_ENGINE").is_some() {
        return Err(
            "Hardware requires the bundled engine. Reopen Laser Live without an engine override."
                .into(),
        );
    }
    Ok(root)
}

pub(super) fn confirm(usb: bool) -> bool {
    let (title, action, detail) = if usb {
        (
            "Switch to Hardware USB?",
            "Use Hardware USB",
            "The engine will try to connect to real hardware. Output starts disarmed.",
        )
    } else {
        (
            "Return to Simulator?",
            "Use Simulator",
            "The hardware session will stop and disconnect.",
        )
    };
    rfd::MessageDialog::new()
        .set_title(title)
        .set_description(format!(
            "{detail}\n\nThis starts a fresh session. Save any changes first."
        ))
        .set_buttons(rfd::MessageButtons::OkCancelCustom(
            action.into(),
            "Cancel".into(),
        ))
        .show()
        == rfd::MessageDialogResult::Custom(action.into())
}

pub(super) fn change(
    shared: &Shared,
    port: u16,
    mut next: Options,
    lock: Option<PathBuf>,
    quitting: &AtomicBool,
) -> Result<(u16, bool), String> {
    let usb = lock.is_some();
    if usb {
        // A page still open on the simulator origin must never control USB.
        next.port = TcpListener::bind(("127.0.0.1", 0))
            .and_then(|socket| socket.local_addr())
            .map_err(|e| e.to_string())?
            .port();
    }
    let new_port = next.port;
    if new_port == port || http::port_answers(new_port) {
        return Err("Destination port in use. No session started.".into());
    }
    let state = http::get_state(port, Duration::from_secs(1))
        .ok()
        .filter(|r| r.status == 200)
        .and_then(|r| policy::parse_state(&r.body));
    if !state.is_some_and(|s| policy::ready_for_mode(&s, !usb)) {
        return Err(
            "The session changed while waiting for confirmation. Cannot switch modes.".into(),
        );
    }
    disarm_and_confirm(port)?;
    {
        let mut guard = shared.lock().map_err(|_| "Engine lock unavailable")?;
        let current = guard.as_mut().ok_or("No owned engine")?;
        if current.opts.port != port || quitting.load(Ordering::SeqCst) {
            return Err("The session ended.".into());
        }
        current.replace_session(next, lock.as_deref(), quitting)?;
    }
    wait_ready(shared, new_port, usb)?;
    Ok((new_port, usb))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{Engine, QUIT_WAIT, READY_WAIT};
    use std::{
        process::Command,
        sync::{Arc, Mutex},
    };

    // Spawn a child test process to isolate the fake engine override from
    // other tests. No physical engine binary or checkout lock is used.
    #[test]
    fn round_trip_with_mock_engine() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/mock-engine.py");
        let dir = std::env::temp_dir().join(format!("laser-mode-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "gui::mode::tests::mock_session", "--ignored"])
            .env("HOME", dir)
            .env("LASERCUBE_ENGINE", fixture)
            .status()
            .unwrap();
        assert!(status.success());
        assert!(
            mock_engine_pids().is_empty(),
            "mock-engine.py still running: {:?}",
            mock_engine_pids()
        );
    }

    struct StopEngine(Arc<Mutex<Option<Engine>>>);

    impl Drop for StopEngine {
        fn drop(&mut self) {
            if let Some(engine) = self.0.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
                engine.stop_for_test();
            }
        }
    }

    fn mock_engine_pids() -> Vec<u32> {
        let output = Command::new("ps")
            .args(["-ax", "-o", "pid=,command="])
            .output()
            .unwrap();
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| line.contains("mock-engine.py") && !line.contains("ps -ax"))
            .filter_map(|line| line.split_whitespace().next()?.parse().ok())
            .collect()
    }

    #[test]
    #[ignore = "launched in isolation by round_trip_with_mock_engine"]
    fn mock_session() {
        let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/mock-engine.py");
        assert_eq!(crate::engine::engine_path().unwrap(), fixture);
        let sim = Options {
            port: TcpListener::bind(("127.0.0.1", 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port(),
            osc_port: 19091,
        };
        let mut child = Engine::spawn(sim.clone()).unwrap();
        if let Err(e) = child.wait_ready(READY_WAIT) {
            child.stop_for_test();
            panic!("{e}");
        }
        let shared = Arc::new(Mutex::new(Some(child)));
        let _stop = StopEngine(shared.clone());
        let quit = AtomicBool::new(false);
        let root = PathBuf::from("/mock checkout");
        let (port, hardware) = change(&shared, sim.port, sim.clone(), Some(root), &quit).unwrap();
        assert!(hardware);
        assert_ne!(port, sim.port);
        assert!(!http::port_answers(sim.port));
        assert_eq!(
            change(&shared, port, sim.clone(), None, &quit).unwrap(),
            (sim.port, false)
        );
        assert!(!http::port_answers(port));
        assert_eq!(
            shared.lock().unwrap().as_mut().unwrap().shutdown(QUIT_WAIT),
            Some(0)
        );
        assert!(
            mock_engine_pids().is_empty(),
            "mock-engine.py still running: {:?}",
            mock_engine_pids()
        );
    }
}
