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

    // Stall sim-stalled for a second per write.
    faults_1.set_stall_ms(1_000);

    // Only the sends count: on a slow machine the pauses between them run long.
    let mut sending = Duration::ZERO;
    for _ in 0..10 {
        let frame = lit_frame();
        let t0 = Instant::now();
        router.send_frame_all(frame);
        sending += t0.elapsed();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(
        sending < Duration::from_millis(250),
        "send_frame_all must never block on a stalled DAC ({sending:?})"
    );

    assert!(
        wait_for(Duration::from_millis(500), || {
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

#[test]
fn blackout_calls_software_disarm_then_hard_cut_on_every_dac() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());

    let f1 = SimDacFaults::connected();
    let f2 = SimDacFaults::connected();
    router.add_dac(Box::new(SimulatorDac::new("sim-a", plane.clone(), f1.clone())));
    router.add_dac(Box::new(SimulatorDac::new("sim-b", plane, f2.clone())));

    router.arm_dac("sim-a").unwrap();
    router.arm_dac("sim-b").unwrap();
    router.send_frame_all(lit_frame());
    assert!(wait_for(Duration::from_secs(1), || {
        router.statuses().iter().all(|s| s.lit_chunks_sent >= 1)
    }));

    router.blackout_all();
    assert!(wait_for(Duration::from_secs(1), || {
        router
            .statuses()
            .iter()
            .all(|s| !s.armed && !s.faulted && s.hard_cuts == 1)
    }));

    assert_eq!(f1.events(), vec!["arm", "disarm", "hard_cut_ok"]);
    assert_eq!(f2.events(), vec!["arm", "disarm", "hard_cut_ok"]);
}

#[test]
fn hard_cut_error_marks_dac_faulted_and_stays_disarmed() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());

    let f_bad = SimDacFaults::connected();
    let f_ok = SimDacFaults::connected();
    f_bad.set_fail_hard_cut(true);

    router.add_dac(Box::new(SimulatorDac::new("sim-bad", plane.clone(), f_bad.clone())));
    router.add_dac(Box::new(SimulatorDac::new("sim-ok", plane.clone(), f_ok.clone())));

    router.arm_dac("sim-bad").unwrap();
    router.arm_dac("sim-ok").unwrap();
    // T157: `arm_dac` only requests the ARM; wait for the status to report it
    // so the blackout below lands on armed DACs (a blackout cancels a queued ARM).
    assert!(wait_for(Duration::from_secs(1), || router.statuses().iter().all(|s| s.armed)));

    router.blackout_all();
    assert!(wait_for(Duration::from_secs(1), || {
        let sts = router.statuses();
        let bad = sts.iter().find(|s| s.id == "sim-bad").unwrap();
        let ok = sts.iter().find(|s| s.id == "sim-ok").unwrap();
        bad.faulted && !bad.armed && bad.last_error.is_some() && !ok.faulted && !ok.armed && ok.hard_cuts == 1
    }));

    assert_eq!(f_bad.events(), vec!["arm", "disarm", "hard_cut_err"]);
    assert_eq!(f_ok.events(), vec!["arm", "disarm", "hard_cut_ok"]);

    // Clearing the plane must still refuse to re-arm the faulted DAC, while the
    // healthy sibling can re-arm normally.
    plane.clear();
    assert!(router.arm_dac("sim-bad").is_err(), "faulted DAC must stay disarmed");
    let bad = router.statuses().into_iter().find(|s| s.id == "sim-bad").unwrap();
    assert!(bad.faulted && !bad.armed);
    assert!(router.arm_dac("sim-ok").is_ok(), "healthy sibling should re-arm");
}

#[test]
fn usb_path_sends_exactly_one_set_output_zero_on_blackout() {
    use lasercube_control::dac_router::SharedLaserCubeUsbOutput;
    use lasercube_control::events::EventSource;
    use lasercube_control::live::{CubeStatus, NoCamera};
    use lasercube_control::patterns::PatternKind;
    use lasercube_control::safety::OutputState;
    use lasercube_control::server::AppState;
    use lasercube_control::usb_output::{LaserCubeTransport, TransportError};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    struct CountingUsbTransport {
        output_enabled: Arc<AtomicBool>,
        set_output_zeros: Arc<AtomicUsize>,
        set_output_ones: Arc<AtomicUsize>,
    }

    impl LaserCubeTransport for CountingUsbTransport {
        fn disable_output(&mut self) -> Result<(), TransportError> {
            self.output_enabled.store(false, Ordering::SeqCst);
            self.set_output_zeros.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn enable_output(&mut self) -> Result<(), TransportError> {
            self.output_enabled.store(true, Ordering::SeqCst);
            self.set_output_ones.fetch_add(1, Ordering::SeqCst);
            Ok(())
        }
        fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
            Ok(self.output_enabled.load(Ordering::SeqCst))
        }
        fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn max_dac_rate(&self) -> u32 {
            64_000
        }
        fn write_frame(
            &mut self,
            samples: &[laser_dac::lasercube_usb::Sample],
            _pps: u32,
        ) -> Result<u32, TransportError> {
            std::thread::sleep(Duration::from_millis(2));
            Ok(samples.len() as u32)
        }
        fn stop(&mut self) -> Result<(), TransportError> {
            Ok(())
        }
        fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
            Ok(CubeStatus {
                firmware: "3.7".to_string(),
                output_enabled: self.output_enabled.load(Ordering::SeqCst),
                ring_free: 700,
                ring_capacity: 768,
                dac_rate: 25_000,
                min_dac_value: 0,
                max_dac_value: 4095,
            })
        }
    }

    let output_enabled = Arc::new(AtomicBool::new(true));
    let set_output_zeros = Arc::new(AtomicUsize::new(0));
    let set_output_ones = Arc::new(AtomicUsize::new(0));

    let state = AppState::with_camera(true, 0, Box::new(NoCamera));
    *state.pause_dir.lock().unwrap() = Some(lasercube_control::pause::unlocked_test_dir("dac-router"));
    state.inner.lock().unwrap().pattern = PatternKind::TestGrid;
    state.safety.set_dimmer(0.25);

    {
        let oe = output_enabled.clone();
        let z = set_output_zeros.clone();
        let o = set_output_ones.clone();
        state
            .usb
            .lock()
            .unwrap()
            .connect_with_opener(
                "counting-usb".to_string(),
                "Counting Fake Cube".to_string(),
                Box::new(move || {
                    Ok(Box::new(CountingUsbTransport {
                        output_enabled: oe,
                        set_output_zeros: z,
                        set_output_ones: o,
                    }) as Box<dyn LaserCubeTransport>)
                }),
                25_000,
            )
            .expect("connect fake USB cube");
    }

    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());
    router.add_dac(Box::new(SharedLaserCubeUsbOutput::new(
        "lasercube-usb-0",
        state.usb.clone(),
        state.safety.clone(),
        plane.clone(),
    )));
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-1", plane, SimDacFaults::connected())),
        state.safety.clone(),
    );
    *state.multi_dac.lock().unwrap() = Some(router);

    // Explicit two-step ARM -> LASER ON.
    state.touch_heartbeat();
    assert!(state.safety.transition(OutputState::Disarmed, OutputState::Armed));
    state.laser_on_by(EventSource::Ui);
    assert!(wait_for(Duration::from_secs(2), || {
        state.touch_heartbeat();
        state.feeder_tick();
        set_output_ones.load(Ordering::SeqCst) == 1
    }));

    // Reset the SET_OUTPUT(0) counter right before blackout so we count only
    // what blackout itself sends on the USB wire.
    set_output_zeros.store(0, Ordering::SeqCst);

    state.blackout_by(EventSource::Ui, Some("T133 hard cut check"));

    assert!(wait_for(Duration::from_secs(2), || {
        let g = state.multi_dac.lock().unwrap();
        let sts = g.as_ref().unwrap().statuses();
        sts.iter().all(|s| !s.armed && s.hard_cuts == 1)
            && !output_enabled.load(Ordering::SeqCst)
    }));
    // Give the USB session thread a brief moment so any duplicate SET_OUTPUT(0)
    // would show up if it existed.
    std::thread::sleep(Duration::from_millis(40));

    assert_eq!(
        set_output_zeros.load(Ordering::SeqCst),
        1,
        "USB path must send exactly one SET_OUTPUT(0) on blackout"
    );
}
