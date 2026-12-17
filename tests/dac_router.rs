//! T117: Multi-DAC groundwork tests (`DacOutput`, `LaserCubeUsbOutput`,
//! two `SimulatorDac`s, and the shared `BlackoutPlane`).

use laser_dac::LaserPoint;
use lasercube_control::dac_router::{
    BlackoutPlane, DacRouter, LaserCubeUsbOutput, SimDacFaults, SimulatorDac,
};
use lasercube_control::safety::SharedSafety;
use lasercube_control::usb_output::UsbOutputManager;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn lit_frame() -> Arc<Vec<LaserPoint>> {
    Arc::new(vec![
        LaserPoint::new(0.0, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.2, 0.2, 65535, 0, 0, 65535),
    ])
}

fn wait_for(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    false
}

#[test]
fn blackout_reaches_every_dac_within_one_chunk() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());

    let usb_mgr = UsbOutputManager::new(false, SharedSafety::default());
    router.add_dac(Box::new(LaserCubeUsbOutput::new("usb-0", usb_mgr, plane.clone())));
    router.add_dac(Box::new(SimulatorDac::new("sim-1", plane.clone(), SimDacFaults::connected())));
    router.add_dac(Box::new(SimulatorDac::new("sim-2", plane.clone(), SimDacFaults::connected())));

    router.arm_dac("usb-0").unwrap();
    router.arm_dac("sim-1").unwrap();
    router.arm_dac("sim-2").unwrap();

    // Stream lit frames to all three DACs.
    for _ in 0..3 {
        router.send_frame_all(lit_frame());
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(wait_for(Duration::from_secs(1), || {
        router.statuses().iter().all(|s| s.lit_chunks_sent >= 1)
    }));

    // Trip global blackout plane and send one more lit frame:
    // zero additional lit chunks may be emitted by ANY DAC.
    router.blackout_all();
    let lit_before: Vec<u64> = router.statuses().iter().map(|s| s.lit_chunks_sent).collect();
    router.send_frame_all(lit_frame());
    std::thread::sleep(Duration::from_millis(25));

    let after = router.statuses();
    for (st, prev_lit) in after.iter().zip(lit_before.iter()) {
        assert!(!st.armed, "DAC {} must be disarmed after blackout", st.id);
        assert_eq!(
            st.lit_chunks_sent, *prev_lit,
            "DAC {} emitted a lit chunk after blackout",
            st.id
        );
    }
}

#[test]
fn stalled_simulator_dac_leaves_others_streaming() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());

    let faults_1 = SimDacFaults::connected();
    let faults_2 = SimDacFaults::connected();
    router.add_dac(Box::new(SimulatorDac::new("sim-stalled", plane.clone(), faults_1.clone())));
    router.add_dac(Box::new(SimulatorDac::new("sim-healthy", plane.clone(), faults_2)));

    router.arm_dac("sim-stalled").unwrap();
    router.arm_dac("sim-healthy").unwrap();

    // Stall sim-stalled for 300 ms per write.
    faults_1.set_stall_ms(300);

    let t0 = Instant::now();
    for _ in 0..10 {
        router.send_frame_all(lit_frame());
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        t0.elapsed() < Duration::from_millis(250),
        "send_frame_all must never block on a stalled DAC"
    );

    assert!(
        wait_for(Duration::from_millis(200), || {
            router
                .statuses()
                .iter()
                .find(|s| s.id == "sim-healthy")
                .is_some_and(|s| s.lit_chunks_sent >= 5)
        }),
        "healthy DAC must keep streaming while sibling DAC is stalled"
    );

    // Clear stall before router drop so worker exits cleanly.
    faults_1.set_stall_ms(0);
    router.blackout_all();
}

#[test]
fn dropped_dac_stays_disarmed_on_return() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());

    let faults_1 = SimDacFaults::connected();
    let faults_2 = SimDacFaults::connected();
    router.add_dac(Box::new(SimulatorDac::new("sim-drop", plane.clone(), faults_1.clone())));
    router.add_dac(Box::new(SimulatorDac::new("sim-stay", plane.clone(), faults_2)));

    router.arm_dac("sim-drop").unwrap();
    router.arm_dac("sim-stay").unwrap();

    router.send_frame_all(lit_frame());
    assert!(wait_for(Duration::from_secs(1), || {
        router.statuses().iter().all(|s| s.lit_chunks_sent >= 1)
    }));

    // Drop sim-drop mid-stream; sim-stay must keep streaming unaffected.
    faults_1.trigger_drop();
    router.send_frame_all(lit_frame());
    assert!(wait_for(Duration::from_secs(1), || {
        router
            .statuses()
            .iter()
            .find(|s| s.id == "sim-drop")
            .is_some_and(|s| !s.connected && !s.armed && s.last_error.is_some())
    }));

    let stay_before = router
        .statuses()
        .iter()
        .find(|s| s.id == "sim-stay")
        .unwrap()
        .lit_chunks_sent;
    router.send_frame_all(lit_frame());
    assert!(wait_for(Duration::from_secs(1), || {
        router
            .statuses()
            .iter()
            .find(|s| s.id == "sim-stay")
            .is_some_and(|s| s.armed && s.lit_chunks_sent > stay_before)
    }));

    // Simulate sim-drop returning: it MUST stay DISARMED and emit zero lit chunks.
    let drop_lit_at_fault = router
        .statuses()
        .iter()
        .find(|s| s.id == "sim-drop")
        .unwrap()
        .lit_chunks_sent;
    faults_1.simulate_return();
    for _ in 0..3 {
        router.send_frame_all(lit_frame());
        std::thread::sleep(Duration::from_millis(10));
    }
    let st_drop = router
        .statuses()
        .into_iter()
        .find(|s| s.id == "sim-drop")
        .unwrap();
    assert!(st_drop.connected, "sim-drop should report connected after return");
    assert!(!st_drop.armed, "dropped DAC MUST stay disarmed on return");
    assert_eq!(
        st_drop.lit_chunks_sent, drop_lit_at_fault,
        "dropped DAC must emit zero lit chunks on return until explicitly re-armed"
    );
}

#[test]
fn multi_dac_app_state_routes_safety_filtered_frames_and_blackout_darkens_both() {
    use lasercube_control::events::EventSource;
    use lasercube_control::live::NoCamera;
    use lasercube_control::patterns::PatternKind;
    use lasercube_control::safety::OutputState;
    use lasercube_control::server::AppState;

    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.inner.lock().unwrap().pattern = PatternKind::TestGrid;
    state.safety.set_dimmer(0.20);
    state.safety.set_dmx_gain(0.50);

    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-1", plane.clone(), SimDacFaults::connected())),
        state.safety.clone(),
    );
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-2", plane, SimDacFaults::connected())),
        state.safety.clone(),
    );
    *state.multi_dac.lock().unwrap() = Some(router);

    // Explicit two-step ARM -> LASER ON.
    state.touch_heartbeat();
    assert!(state.safety.transition(OutputState::Disarmed, OutputState::Armed));
    state.laser_on_by(EventSource::Ui);
    assert_eq!(state.safety.output_state(), OutputState::LaserOn);

    // Feeder ticks route the safety-filtered frame to BOTH simulator DACs.
    for _ in 0..4 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }

    let max_expected = (65535.0_f32 * 0.20 * 0.50).round() as u16;
    assert!(wait_for(Duration::from_secs(1), || {
        let g = state.multi_dac.lock().unwrap();
        let sts = g.as_ref().unwrap().statuses();
        sts.len() == 2 && sts.iter().all(|s| s.armed && s.lit_chunks_sent >= 1)
    }));
    let sts_lit = state.multi_dac.lock().unwrap().as_ref().unwrap().statuses();
    for s in &sts_lit {
        assert!(
            s.last_peak_intensity > 0 && s.last_peak_intensity <= max_expected,
            "DAC {} peak {} must be in 1..={max_expected}",
            s.id,
            s.last_peak_intensity
        );
    }

    // One blackout darkens BOTH simulator DACs immediately.
    state.blackout_by(EventSource::Ui, Some("multi-dac E-stop test"));
    let lit_before: Vec<u64> = state
        .multi_dac
        .lock()
        .unwrap()
        .as_ref()
        .unwrap()
        .statuses()
        .iter()
        .map(|s| s.lit_chunks_sent)
        .collect();
    for _ in 0..3 {
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    let sts_dark = state.multi_dac.lock().unwrap().as_ref().unwrap().statuses();
    for (s, prev) in sts_dark.iter().zip(lit_before.iter()) {
        assert!(!s.armed, "DAC {} must be disarmed after blackout", s.id);
        assert_eq!(s.lit_chunks_sent, *prev, "DAC {} emitted lit chunk after blackout", s.id);
    }
}
