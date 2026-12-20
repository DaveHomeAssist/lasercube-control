//! Run explicitly with Playwright on NODE_PATH. Serve a fresh disarmed state
//! on an ephemeral loopback port, without OSC, camera, hardware or a feeder.
use lasercube_control::{live::NoCamera, server};
use std::{net::TcpListener, process::Command, sync::Arc};

#[test]
#[ignore = "requires local loopback and existing Playwright Chromium"]
fn simulator_media_and_blind() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let state = server::AppState::with_camera(false, 0, Box::new(NoCamera));
    std::thread::spawn(move || server::serve_http(listener, state, Arc::from([])));
    let status = Command::new("node")
        .arg("scripts/media_picker_ui.cjs")
        .arg(format!("http://{addr}"))
        .status()
        .unwrap();
    assert!(status.success());
}
