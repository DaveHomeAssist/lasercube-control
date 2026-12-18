//! T85: Simulator integration tests for Gen 1 LaserCube USB disconnect and
//! recovery under load, mapping 1-to-1 to LASERBOT's 9-point test list in
//! `docs/research/gen1-usb-disconnect-recovery.md`.
//!
//! All tests run completely offline against a controllable fake
//! `LaserCubeTransport` (zero physical USB hardware required).

use laser_dac::protocols::lasercube_usb::Sample as LaserCubeUsbSample;
use lasercube_control::events::EventSource;
use lasercube_control::live::{CamTelemetry, CubeStatus, EmissionSensor, V_CAM_LIGHT};
use lasercube_control::patterns::PatternKind;
use lasercube_control::reconnect::{ReconnectPolicy, USB_AUTO_RECONNECT};
use lasercube_control::safety::OutputState;
use lasercube_control::server::AppState;
use lasercube_control::usb_output::{LaserCubeTransport, TransportError, UsbOutputManager};
use std::collections::BTreeSet;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
enum CubeOp {
    DisableOutput,
    EnableOutput,
    ReadOutputEnabled(bool),
    ClearRingbuffer,
    Stop,
    WriteFrame { count: usize, lit: usize, pps: u32 },
}

struct FakeCubeState {
    /// FW 3.7 boots with `output_enabled = true`.
    output_enabled: bool,
    /// FW 3.7 defaults to 30 kpps on power-up / USB reset.
    dac_rate: u32,
    max_dac_rate: u32,
    unplugged: bool,
    fail_next_write: Option<TransportError>,
    ops: Vec<CubeOp>,
    total_writes: u64,
    lit_writes: u64,
    lit_samples: u64,
    last_write_lit: usize,
    last_write_pps: Option<u32>,
    first_lit_at: Option<Instant>,
    lit_sample_set: BTreeSet<[u8; 8]>,
}

impl FakeCubeState {
    fn new_fw37_boot() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            output_enabled: true,
            dac_rate: 30_000,
            max_dac_rate: 64_000,
            unplugged: false,
            fail_next_write: None,
            ops: Vec::new(),
            total_writes: 0,
            lit_writes: 0,
            lit_samples: 0,
            last_write_lit: 0,
            last_write_pps: None,
            first_lit_at: None,
            lit_sample_set: BTreeSet::new(),
        }))
    }

    fn simulate_unplug(&mut self) {
        self.fail_next_write = Some(TransportError::Fatal(
            "USB device error: NoDevice (unplugged)".to_string(),
        ));
    }

    /// Simulates physical replug of a Gen 1 FW 3.7 cube: USB returns,
    /// `output_enabled` resets to `true` (FW 3.7 boot quirk), and `dac_rate`
    /// resets to 30,000 pps.
    fn simulate_replug_fw37(&mut self) {
        self.unplugged = false;
        self.fail_next_write = None;
        self.output_enabled = true;
        self.dac_rate = 30_000;
        self.last_write_lit = 0;
        self.ops.clear();
        self.total_writes = 0;
        self.lit_writes = 0;
        self.lit_samples = 0;
        self.last_write_pps = None;
        self.first_lit_at = None;
        self.lit_sample_set.clear();
    }
}

struct FakeCubeTransport {
    state: Arc<Mutex<FakeCubeState>>,
}

impl FakeCubeTransport {
    fn new(state: Arc<Mutex<FakeCubeState>>) -> Self {
        Self { state }
    }
}

impl LaserCubeTransport for FakeCubeTransport {
    fn max_dac_rate(&self) -> u32 {
        self.state.lock().unwrap().max_dac_rate
    }

    fn enable_output(&mut self) -> Result<(), TransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        s.output_enabled = true;
        s.ops.push(CubeOp::EnableOutput);
        Ok(())
    }

    fn disable_output(&mut self) -> Result<(), TransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        s.output_enabled = false;
        s.last_write_lit = 0;
        s.ops.push(CubeOp::DisableOutput);
        Ok(())
    }

    fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        let val = s.output_enabled;
        s.ops.push(CubeOp::ReadOutputEnabled(val));
        Ok(val)
    }

    fn write_frame(
        &mut self,
        samples: &[LaserCubeUsbSample],
        pps: u32,
    ) -> Result<u32, TransportError> {
        let mut s = self.state.lock().unwrap();
        if let Some(err) = s.fail_next_write.take() {
            s.unplugged = true;
            s.last_write_lit = 0;
            return Err(err);
        }
        if s.unplugged {
            s.last_write_lit = 0;
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        let lit = samples
            .iter()
            .filter(|pt| pt.red() > 0 || pt.green() > 0 || pt.blue() > 0)
            .count();
        s.dac_rate = pps;
        s.total_writes += 1;
        s.last_write_lit = lit;
        s.last_write_pps = Some(pps);
        if lit > 0 {
            s.lit_writes += 1;
            s.lit_samples += lit as u64;
            if s.first_lit_at.is_none() {
                s.first_lit_at = Some(Instant::now());
            }
            for pt in samples {
                if pt.red() > 0 || pt.green() > 0 || pt.blue() > 0 {
                    s.lit_sample_set.insert(pt.to_bytes());
                }
            }
        }
        s.ops.push(CubeOp::WriteFrame {
            count: samples.len(),
            lit,
            pps,
        });
        drop(s);
        // T124: pace like the real cube, which NAK-blocks once its ring is full
        // (samples / pps seconds per frame). Without this the session thread
        // spins millions of writes a second while holding this mutex, and on
        // Windows (unfair locks) the test thread could not read the counters
        // inside its 2 s waits. Sleep outside the lock.
        if pps > 0 && !samples.is_empty() {
            std::thread::sleep(Duration::from_secs_f64(samples.len() as f64 / pps as f64).max(Duration::from_millis(1)));
        }
        Ok(pps)
    }

    fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        s.ops.push(CubeOp::ClearRingbuffer);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), TransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        s.output_enabled = false;
        s.last_write_lit = 0;
        s.ops.push(CubeOp::Stop);
        Ok(())
    }

    fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
        let s = self.state.lock().unwrap();
        if s.unplugged {
            return Err(TransportError::Fatal(
                "USB device error: NoDevice".to_string(),
            ));
        }
        Ok(CubeStatus {
            output_enabled: s.output_enabled,
            dac_rate: s.dac_rate,
            ring_free: 768,
            ring_capacity: 768,
            min_dac_value: 0,
            max_dac_value: 4095,
            firmware: "3.7".to_string(),
        })
    }
}

/// Camera sensor linked directly to the fake cube's live beam output.
struct FakeEmissionSensor {
    cube: Arc<Mutex<FakeCubeState>>,
}

impl EmissionSensor for FakeEmissionSensor {
    fn read(&self, _now_ms: u64) -> Option<CamTelemetry> {
        let s = self.cube.lock().unwrap();
        let emitting = !s.unplugged && s.output_enabled && s.last_write_lit > 0;
        Some(if emitting {
            CamTelemetry {
                verdict: "LIGHT (fan)".to_string(),
                detail: "simulated beam on target".to_string(),
                peak: 220,
                ts: "sim".to_string(),
                age_s: 0.05,
                stale: false,
            }
        } else {
            CamTelemetry {
                verdict: "DARK".to_string(),
                detail: "no beam".to_string(),
                peak: 0,
                ts: "sim".to_string(),
                age_s: 0.05,
                stale: false,
            }
        })
    }
}

/// Auto-reconnect (on by default since T47) reopens the fake cube, never a
/// real USB device, so these tests stay hardware-free on any machine.
fn install_fake_connector(state: &Arc<AppState>, cube: &Arc<Mutex<FakeCubeState>>) {
    let c0 = cube.clone();
    *state.usb_connector.lock().unwrap() = Box::new(move |usb: &mut UsbOutputManager, pps: u32| {
        let c = c0.clone();
        usb.connect_with_opener(
            "lasercube-usb-sim".to_string(),
            "LaserCube USB (SIM)".to_string(),
            Box::new(move || {
                if c.lock().unwrap().unplugged {
                    return Err(TransportError::Fatal("No LaserCube USB found".to_string()));
                }
                Ok(Box::new(FakeCubeTransport::new(c)))
            }),
            pps,
        )
    });
}

fn new_test_app(cube: Arc<Mutex<FakeCubeState>>) -> Arc<AppState> {
    let sensor = Box::new(FakeEmissionSensor { cube: cube.clone() });
    let state = AppState::with_camera(true, 0, sensor);
    install_fake_connector(&state, &cube);
    // Use an isolated (empty, never created) dir so no PAUSED file or STATUS.md,
    // in the workspace or the shared temp dir, ever interferes.
    *state.pause_dir.lock().unwrap() = Some(lasercube_control::pause::unlocked_test_dir("usb-recovery"));
    // Use TestGrid at 25 kpps so frames contain many lit points under load.
    {
        let mut inner = state.inner.lock().unwrap();
        inner.pattern = PatternKind::TestGrid;
        inner.pps = 25_000;
    }
    state
}

fn connect_fake(state: &Arc<AppState>, cube: &Arc<Mutex<FakeCubeState>>, pps: u32) -> Result<(), String> {
    let cube_clone = cube.clone();
    let mut usb = state.usb.lock().unwrap();
    usb.connect_with_opener(
        "lasercube-usb-sim".to_string(),
        "LaserCube USB (SIM)".to_string(),
        Box::new(move || {
            if cube_clone.lock().unwrap().unplugged {
                return Err(TransportError::Fatal(
                    "No LaserCube USB (0x1fc9:0x04d8) device found".to_string(),
                ));
            }
            Ok(Box::new(FakeCubeTransport::new(cube_clone)))
        }),
        pps,
    )
}

fn arm_and_laser_on(state: &Arc<AppState>) {
    state.touch_heartbeat();
    assert!(
        state
            .safety
            .transition(OutputState::Disarmed, OutputState::Armed),
        "expected Disarmed -> Armed transition to succeed"
    );
    state.laser_on_by(EventSource::Ui);
}

/// T141: deadline for "this must happen" waits. Generous for a loaded 3- or
/// 4-core CI runner; a passing wait returns as soon as its condition holds.
const WAIT: Duration = Duration::from_secs(5);

/// Run the feeder (heartbeat + tick) until `pred` holds or `timeout` passes.
/// Checks once more after the deadline, so a thread descheduled past it still
/// sees a condition that became true meanwhile.
fn tick_until(state: &Arc<AppState>, timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        state.touch_heartbeat();
        state.feeder_tick();
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    pred()
}

/// Point 1: Under load (25 kpps full frame, LASER ON), unplug -> DISARMED within
/// 1 feeder tick after disconnect is flagged, `usb.connected == false`,
/// `last_error` names the disconnect, zero further USB writes, and state/live
/// queries stay responsive (< 1 s).
#[test]
fn p1_unplug_under_load_disarms_and_stops_writes() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert_eq!(state.safety.output_state(), OutputState::LaserOn);

    // Wait for lit samples to stream under load at 25 kpps.
    assert!(
        tick_until(&state, WAIT, || {
            cube.lock().unwrap().lit_writes >= 2
        }),
        "expected lit writes while streaming under load"
    );

    // Trigger physical unplug mid-stream.
    cube.lock().unwrap().simulate_unplug();

    // Wait for the FrameSession thread to hit the write error and flip unplugged.
    let deadline = Instant::now() + WAIT;
    while !cube.lock().unwrap().unplugged && Instant::now() < deadline {
        state.touch_heartbeat();
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(cube.lock().unwrap().unplugged, "transport should have observed unplug");

    // Let the backend error handler finish (it sets disconnected_flag, then the
    // session thread ends), then run ONE feeder tick. T141: wait for the
    // session to end instead of a fixed 20 ms, which a loaded runner can
    // overrun. No feeder tick runs while waiting.
    let deadline = Instant::now() + WAIT;
    while state.usb.lock().unwrap().status().connected && Instant::now() < deadline {
        state.touch_heartbeat();
        std::thread::sleep(Duration::from_millis(5));
    }
    state.touch_heartbeat();
    let writes_at_unplug = cube.lock().unwrap().total_writes;
    state.feeder_tick();

    assert_eq!(
        state.safety.output_state(),
        OutputState::Disarmed,
        "must be DISARMED within 1 feeder tick after disconnect"
    );
    let t0 = Instant::now();
    let usb_status = state.usb.lock().unwrap().status();
    let live = state.live_snapshot();
    assert!(
        t0.elapsed() < Duration::from_secs(1),
        "state/live queries must stay responsive after unplug"
    );
    assert!(!usb_status.connected, "usb.connected must be false");
    let err = usb_status
        .last_error
        .as_deref()
        .or(live.last_usb_error.as_deref())
        .unwrap_or("");
    assert!(
        err.to_lowercase().contains("nodevice") || err.to_lowercase().contains("disconnect"),
        "last_error should name disconnect/NoDevice, got: {err:?}"
    );

    // Further feeder ticks must not issue any USB writes.
    for _ in 0..5 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        cube.lock().unwrap().total_writes,
        writes_at_unplug,
        "zero further USB writes allowed after unplug"
    );
}

/// Point 2: Camera (`EmissionSensor`) sees LIGHT while streaming, drops to DARK
/// on unplug, stays DARK across replug and verified reconnect, and only returns
/// to LIGHT after explicit ARM -> LASER ON.
#[test]
fn p2_camera_goes_dark_on_unplug_and_stays_dark_until_rearm() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);

    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 2
            && state.live_snapshot().cube_output_enabled == Some(true)
    }));

    let live_lit = state.live_snapshot();
    assert_eq!(
        live_lit.cam.as_ref().map(|c| c.verdict.as_str()),
        Some("LIGHT (fan)")
    );
    assert_eq!(live_lit.verdict, V_CAM_LIGHT);

    // Unplug mid-stream.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        state.safety.output_state() == OutputState::Disarmed && !state.usb.lock().unwrap().status().connected
    }));

    let live_after_unplug = state.live_snapshot();
    assert_eq!(
        live_after_unplug.cam.as_ref().map(|c| c.verdict.as_str()),
        Some("DARK"),
        "camera must read DARK immediately on unplug"
    );

    // Replug and reconnect (DISARMED): camera must stay DARK.
    cube.lock().unwrap().simulate_replug_fw37();
    connect_fake(&state, &cube, 25_000).expect("reconnect after replug");
    for _ in 0..3 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        state.live_snapshot().cam.as_ref().map(|c| c.verdict.as_str()),
        Some("DARK"),
        "camera must remain DARK while DISARMED after reconnect"
    );

    // Re-arm -> LASER ON: camera returns to LIGHT.
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 2
            && state.live_snapshot().cube_output_enabled == Some(true)
    }));
    assert_eq!(
        state.live_snapshot().cam.as_ref().map(|c| c.verdict.as_str()),
        Some("LIGHT (fan)")
    );
}

/// Point 3: Replug in manual mode (auto-reconnect switched off) stays
/// disconnected and DISARMED; attempting `LASER ON` while disconnected is
/// refused.
#[test]
fn p3_replug_in_manual_mode_stays_disconnected_and_refuses_laser_on() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    state.usb_auto_reconnect.store(false, Ordering::SeqCst);

    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 2
            && state.live_snapshot().cube_output_enabled == Some(true)
    }));

    // Unplug and let feeder disarm + disconnect.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        state.safety.output_state() == OutputState::Disarmed && !state.usb.lock().unwrap().status().connected
    }));

    // Replug physically: manual mode must NOT auto-connect or auto-arm.
    cube.lock().unwrap().simulate_replug_fw37();
    for _ in 0..6 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(15));
    }
    assert!(!state.usb.lock().unwrap().status().connected);
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);

    // Attempting ARM -> LASER ON while disconnected must be refused.
    arm_and_laser_on(&state);
    assert_eq!(
        state.safety.output_state(),
        OutputState::Disarmed,
        "LASER ON while disconnected must refuse and return to DISARMED"
    );
    let last_event = state.inner.lock().unwrap().last_event.clone().unwrap_or_default();
    assert!(
        last_event.to_lowercase().contains("no lasercube connected")
            || last_event.to_lowercase().contains("disconnected"),
        "refusal reason should explain no LaserCube connected, got: {last_event:?}"
    );
}

/// Point 4: Reconnect after replug sends `SET_OUTPUT(0)` then verifies
/// `GET_OUTPUT (0x81) == 0`, sends zero `SET_OUTPUT(1)`, stays DISARMED,
/// replays zero stale samples from before the drop, and stays dark.
#[test]
fn p4_reconnect_sends_set_output_0_verifies_0x81_no_stale_replay() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 2
            && state.live_snapshot().cube_output_enabled == Some(true)
    }));

    // Drop USB mid-stream while lit samples were flowing.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        state.safety.output_state() == OutputState::Disarmed && !state.usb.lock().unwrap().status().connected
    }));

    // Replug with FW 3.7 boot quirk (output_enabled = true) and reconnect.
    cube.lock().unwrap().simulate_replug_fw37();
    assert!(cube.lock().unwrap().output_enabled, "FW 3.7 boots at output_enabled=1");
    connect_fake(&state, &cube, 25_000).expect("verified reconnect");

    // Tick several times while DISARMED to confirm zero stale lit samples replay.
    for _ in 0..8 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }

    let s = cube.lock().unwrap();
    let disable_idx = s
        .ops
        .iter()
        .position(|op| *op == CubeOp::DisableOutput)
        .expect("reconnect must send SET_OUTPUT(0)");
    let read_zero_idx = s
        .ops
        .iter()
        .position(|op| *op == CubeOp::ReadOutputEnabled(false))
        .expect("reconnect must verify GET_OUTPUT 0x81 == 0");
    assert!(
        disable_idx < read_zero_idx,
        "SET_OUTPUT(0) must precede GET_OUTPUT 0x81 == 0 read-back"
    );
    assert!(
        !s.ops.contains(&CubeOp::EnableOutput),
        "reconnect must never send SET_OUTPUT(1)"
    );
    assert!(!s.output_enabled, "cube output_enabled must be 0 after reconnect");
    assert_eq!(s.lit_samples, 0, "no stale lit samples may replay on reconnect");
    drop(s);

    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    assert_eq!(
        state.live_snapshot().cam.as_ref().map(|c| c.verdict.as_str()),
        Some("DARK")
    );
}

/// Point 5: Re-arm (`ARM -> LASER ON`) after reconnect sends `SET_OUTPUT(1)`,
/// streams lit samples cleanly, and records `LASER ON -> first lit sample` latency.
#[test]
fn p5_rearm_after_reconnect_sends_set_output_1_and_streams_lit_samples() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 2
            && state.live_snapshot().cube_output_enabled == Some(true)
    }));

    // Unplug -> disconnect -> replug -> reconnect.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        !state.usb.lock().unwrap().status().connected
    }));
    cube.lock().unwrap().simulate_replug_fw37();
    connect_fake(&state, &cube, 25_000).expect("reconnect");

    // Measure LASER ON -> first lit sample latency.
    let rearm_start = Instant::now();
    arm_and_laser_on(&state);
    assert_eq!(state.safety.output_state(), OutputState::LaserOn);

    assert!(
        tick_until(&state, WAIT, || {
            let live = state.live_snapshot();
            cube.lock().unwrap().first_lit_at.is_some()
                && live.cube_output_enabled == Some(true)
                && (live.peak_r > 0 || live.peak_g > 0 || live.peak_b > 0)
        }),
        "expected lit samples, live status read-back and a lit live peak after re-arm"
    );

    let s = cube.lock().unwrap();
    let first_lit_latency = s
        .first_lit_at
        .expect("first_lit_at recorded")
        .saturating_duration_since(rearm_start);
    assert!(
        first_lit_latency < Duration::from_secs(1),
        "LASER ON -> first lit sample latency should be < 1 s, got {:?}",
        first_lit_latency
    );
    let enable_count = s.ops.iter().filter(|op| **op == CubeOp::EnableOutput).count();
    assert_eq!(enable_count, 1, "re-arm must send SET_OUTPUT(1) once");
    assert!(s.lit_samples > 0, "lit samples must stream after re-arm");
    drop(s);

    let live = state.live_snapshot();
    assert_eq!(live.cube_output_enabled, Some(true));
    assert!(live.peak_r > 0 || live.peak_g > 0 || live.peak_b > 0);
}

/// Point 6: After reconnect, DAC rate reads back the configured 25,000 pps even
/// if the cube reset to its 30,000 pps boot default on replug.
#[test]
fn p6_reconnect_restores_configured_dac_rate_after_cube_reset() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().last_write_pps == Some(25_000)
    }));

    // Drop and replug: simulate cube resetting internal DAC rate to 30,000 pps.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        !state.usb.lock().unwrap().status().connected
    }));
    cube.lock().unwrap().simulate_replug_fw37();
    assert_eq!(cube.lock().unwrap().dac_rate, 30_000);

    // Reconnect with configured 25,000 pps and stream a frame.
    let configured_pps = state.inner.lock().unwrap().pps;
    assert_eq!(configured_pps, 25_000);
    connect_fake(&state, &cube, configured_pps).expect("reconnect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 1
    }));

    let s = cube.lock().unwrap();
    assert_eq!(s.last_write_pps, Some(25_000));
    assert_eq!(s.dac_rate, 25_000, "DAC rate must restore to configured 25000 pps");
}

/// Point 7: Five consecutive disconnect/recovery cycles (including mid-frame
/// fast pattern unplug) plus a simulated > 30 s outage hitting the 30 s backoff cap.
#[test]
fn p7_five_consecutive_disconnect_recovery_cycles_and_outage_cap() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    let patterns = [
        PatternKind::TestGrid,
        PatternKind::HorizonFan,
        PatternKind::Tunnel,
        PatternKind::Polygon,
        PatternKind::LiquidSheet,
    ];

    for (cycle, &pat) in patterns.iter().enumerate() {
        state.inner.lock().unwrap().pattern = pat;
        connect_fake(&state, &cube, 25_000)
            .unwrap_or_else(|e| panic!("cycle {cycle}: connect failed: {e}"));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(!cube.lock().unwrap().output_enabled);

        arm_and_laser_on(&state);
        assert!(
            tick_until(&state, WAIT, || {
                cube.lock().unwrap().lit_writes >= 1
            }),
            "cycle {cycle}: expected lit writes on {pat:?}"
        );

        // Mid-frame unplug.
        cube.lock().unwrap().simulate_unplug();
        assert!(
            tick_until(&state, WAIT, || {
                state.safety.output_state() == OutputState::Disarmed
                    && !state.usb.lock().unwrap().status().connected
            }),
            "cycle {cycle}: failed to disarm + disconnect on unplug"
        );

        // Prepare FW 3.7 replug for next cycle.
        cube.lock().unwrap().simulate_replug_fw37();
    }

    // Simulated > 30 s outage: backoff reaches and stays at the 30,000 ms cap.
    let mut policy = ReconnectPolicy::default();
    let mut t = 0u64;
    policy.on_fault(t);
    t += 1_000;
    for _ in 0..8 {
        assert!(policy.due(t));
        policy.on_result(false, t);
        t += policy.delay_ms();
    }
    assert!(t > 30_000, "simulated outage should span > 30 s");
    assert_eq!(policy.delay_ms(), 30_000, "backoff must cap at 30 s");
}

/// Point 8: Auto-reconnect policy (`USB_AUTO_RECONNECT == true` default
/// since T47, backoff `1, 2, 4, 8, 16, 30, 30 s`, operator `cancel()`, and
/// auto-reconnect never arms the laser).
#[test]
fn p8_auto_reconnect_policy_backoff_cancel_and_never_arms() {
    // Default on (T47).
    const { assert!(USB_AUTO_RECONNECT) };

    // Verify exact backoff schedule and cancel().
    let mut policy = ReconnectPolicy::default();
    policy.on_fault(0);
    assert!(!policy.due(999) && policy.due(1_000));
    let mut t = 1_000u64;
    let mut schedule = vec![1_000u64];
    for _ in 0..6 {
        policy.on_result(false, t);
        let d = policy.delay_ms();
        schedule.push(d);
        t += d;
    }
    assert_eq!(
        schedule,
        vec![1_000, 2_000, 4_000, 8_000, 16_000, 30_000, 30_000]
    );
    policy.cancel();
    assert!(!policy.pending());

    // End-to-end auto-reconnect inside AppState when toggled on for testing:
    // must reconnect in DISARMED state with zero SET_OUTPUT(1) and zero lit samples.
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    state.usb_auto_reconnect.store(true, Ordering::SeqCst);
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(10, 50);

    let cube_for_connector = cube.clone();
    *state.usb_connector.lock().unwrap() = Box::new(move |usb: &mut UsbOutputManager, pps: u32| {
        let c = cube_for_connector.clone();
        usb.connect_with_opener(
            "lasercube-usb-sim".to_string(),
            "LaserCube USB (SIM)".to_string(),
            Box::new(move || {
                if c.lock().unwrap().unplugged {
                    return Err(TransportError::Fatal("No LaserCube USB found".to_string()));
                }
                Ok(Box::new(FakeCubeTransport::new(c)))
            }),
            pps,
        )
    });

    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || {
        cube.lock().unwrap().lit_writes >= 1
    }));

    // Unplug -> feeder disarms and arms the reconnect policy.
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        !state.usb.lock().unwrap().status().connected
            && state.reconnect.lock().unwrap().pending()
    }));

    // Replug: auto-reconnect succeeds on a subsequent feeder tick, staying DISARMED.
    cube.lock().unwrap().simulate_replug_fw37();
    assert!(
        tick_until(&state, WAIT, || {
            state.usb.lock().unwrap().status().connected
        }),
        "auto-reconnect should reconnect after replug"
    );
    for _ in 0..5 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }

    assert_eq!(
        state.safety.output_state(),
        OutputState::Disarmed,
        "auto-reconnect must NEVER arm the laser"
    );
    let s = cube.lock().unwrap();
    assert!(!s.output_enabled, "auto-reconnect must leave cube SET_OUTPUT(0)");
    assert!(!s.ops.contains(&CubeOp::EnableOutput));
    assert_eq!(s.lit_samples, 0);
}

/// Point 9: Read-only `0x81` probe (`read_output_enabled()`) before `SET_OUTPUT(0)`
/// observes the FW 3.7 retained `true` flag without mutating state, then verified
/// connect clears it to `false` (`SET_OUTPUT(0)` + `GET_OUTPUT 0x81 == 0`).
#[test]
fn p9_readonly_0x81_probe_observes_retained_flag_without_mutating_before_connect() {
    let cube = FakeCubeState::new_fw37_boot();
    assert!(cube.lock().unwrap().output_enabled);

    // Step A: Read-only probe before connect observes output_enabled == true with zero mutations.
    let mut probe_transport = FakeCubeTransport::new(cube.clone());
    let before = probe_transport
        .read_output_enabled()
        .expect("read-only 0x81 probe");
    assert!(before, "FW 3.7 should report retained output_enabled=1 before SET_OUTPUT(0)");
    {
        let s = cube.lock().unwrap();
        assert_eq!(s.ops, vec![CubeOp::ReadOutputEnabled(true)]);
        assert!(s.output_enabled, "read-only probe must not mutate output_enabled");
    }

    // Step B: Verified connect clears it to 0 and confirms via 0x81 read-back.
    let state = new_test_app(cube.clone());
    connect_fake(&state, &cube, 25_000).expect("verified connect");

    let s = cube.lock().unwrap();
    assert!(!s.output_enabled, "verified connect must clear output_enabled to 0");
    assert!(s.ops.contains(&CubeOp::DisableOutput));
    assert!(s.ops.contains(&CubeOp::ReadOutputEnabled(false)));
    assert!(!s.ops.contains(&CubeOp::EnableOutput));
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}

/// T123: With `--multi-dac` enabled, the USB LaserCube sits behind `DacRouter`
/// alongside `sim-1` and `sim-2`. The fake USB transport receives byte-identical
/// samples to the single-DAC path, and unplug/reconnect/re-arm recovery behaves
/// identically while blacking out all sibling DACs on fault.
#[test]
fn t123_multi_dac_usb_recovery_and_byte_identical_samples() {
    let run_once = |multi_dac: bool| -> BTreeSet<[u8; 8]> {
        let cube = FakeCubeState::new_fw37_boot();
        let state = new_test_app(cube.clone());
        state.safety.set_dimmer(0.20);
        if multi_dac {
            state.enable_multi_dac();
        }
        connect_fake(&state, &cube, 25_000).expect("connect");
        arm_and_laser_on(&state);
        // Wait for enough lit writes that the full static TestGrid frame has
        // streamed completely, independent of startup chunk alignment.
        assert!(tick_until(&state, WAIT, || {
            cube.lock().unwrap().lit_writes >= 12
                && state.live_snapshot().cube_output_enabled == Some(true)
        }));
        let bytes = cube.lock().unwrap().lit_sample_set.clone();

        // Verify SET_OUTPUT(1) was sent exactly once (no duplicate from router).
        let enable_count = cube
            .lock()
            .unwrap()
            .ops
            .iter()
            .filter(|op| **op == CubeOp::EnableOutput)
            .count();
        assert_eq!(enable_count, 1, "multi_dac={multi_dac}: expected 1 SET_OUTPUT(1)");

        // Unplug mid-stream -> DISARMED + disconnected + sibling DACs blacked out.
        cube.lock().unwrap().simulate_unplug();
        assert!(tick_until(&state, WAIT, || {
            let disarmed = state.safety.output_state() == OutputState::Disarmed
                && !state.usb.lock().unwrap().status().connected;
            let plane_tripped = !multi_dac
                || state
                    .multi_dac
                    .lock()
                    .unwrap()
                    .as_ref()
                    .is_some_and(|r| r.plane().is_blacked_out());
            disarmed && plane_tripped
        }));
        if multi_dac {
            let sts = state.multi_dac.lock().unwrap().as_ref().unwrap().statuses();
            assert_eq!(sts.len(), 3, "expected usb-lasercube + sim-1 + sim-2");
            assert!(sts.iter().all(|s| !s.armed), "all DACs must disarm on USB fault");
        }

        // Replug + verified reconnect stays DISARMED with zero stale replay.
        cube.lock().unwrap().simulate_replug_fw37();
        connect_fake(&state, &cube, 25_000).expect("reconnect");
        for _ in 0..4 {
            state.touch_heartbeat();
            state.feeder_tick();
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert_eq!(cube.lock().unwrap().lit_samples, 0);

        bytes
    };

    let single_bytes = run_once(false);
    let multi_bytes = run_once(true);
    assert!(!single_bytes.is_empty());
    assert_eq!(
        single_bytes, multi_bytes,
        "fake USB transport must receive byte-identical samples with and without --multi-dac"
    );
}

/// Point 10 (T47): with the shipped default (auto-reconnect ON, no test
/// toggles), an unplug while LASER ON blacks out, the replug reconnects by
/// itself, and the cube stays DISARMED with output off: SET_OUTPUT(0) and the
/// 0x81 read-back, no SET_OUTPUT(1), no lit samples until ARM + LASER ON.
#[test]
fn p10_default_engine_replug_reconnects_disarmed_and_never_relatches_output() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    assert!(state.usb_auto_reconnect.load(Ordering::SeqCst), "T47 default must be on");
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(10, 50);

    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || cube.lock().unwrap().lit_writes >= 1));

    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        state.safety.output_state() == OutputState::Disarmed && !state.usb.lock().unwrap().status().connected
    }));
    cube.lock().unwrap().unplugged = true;
    assert!(state.reconnect.lock().unwrap().pending(), "default engine did not schedule a reconnect");

    cube.lock().unwrap().simulate_replug_fw37();
    assert!(
        tick_until(&state, WAIT, || state.usb.lock().unwrap().status().connected),
        "default engine should reconnect after replug"
    );
    for _ in 0..10 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    {
        let s = cube.lock().unwrap();
        assert!(!s.output_enabled, "replug re-latched output");
        assert!(!s.ops.contains(&CubeOp::EnableOutput), "replug sent SET_OUTPUT(1): {:?}", s.ops);
        assert_eq!(s.lit_samples, 0, "lit samples after replug without ARM");
    }

    // Light only comes back through the normal two-step arm.
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || cube.lock().unwrap().lit_samples > 0));
    state.blackout_by(EventSource::Ui, None);
}

/// Point 11 (T47 + T153 flap limit): after FLAP_MAX_RECONNECTS automatic
/// reconnects inside the window, the next unplug stops auto-reconnect; the
/// replugged cube stays disconnected until the operator clicks Connect.
#[test]
fn p11_flap_limit_requires_manual_connect() {
    use lasercube_control::reconnect::FLAP_MAX_RECONNECTS;
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(5, 20);
    connect_fake(&state, &cube, 25_000).expect("initial connect");

    // A drop shows up on the next data write, so stream (LASER ON) first and
    // keep the device gone until the replug.
    let drop_cube = |label: String| {
        arm_and_laser_on(&state);
        cube.lock().unwrap().simulate_unplug();
        assert!(tick_until(&state, WAIT, || !state.usb.lock().unwrap().status().connected), "{label}");
        cube.lock().unwrap().unplugged = true;
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    };
    for i in 0..FLAP_MAX_RECONNECTS {
        drop_cube(format!("drop {i}"));
        cube.lock().unwrap().simulate_replug_fw37();
        assert!(tick_until(&state, WAIT, || state.usb.lock().unwrap().status().connected), "reconnect {i}");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    drop_cube("last drop".to_string());
    cube.lock().unwrap().simulate_replug_fw37();
    for _ in 0..20 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!state.usb.lock().unwrap().status().connected, "flap limit did not stop auto-reconnect");
    assert!(state.reconnect.lock().unwrap().flap_tripped());
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);

    // The operator's Connect clears the limit.
    state.reconnect.lock().unwrap().cancel();
    connect_fake(&state, &cube, 25_000).expect("manual connect");
    assert!(!state.reconnect.lock().unwrap().flap_tripped());
    assert!(!cube.lock().unwrap().output_enabled);
}

/// T156: runtime opt-out (`set_usb_auto_reconnect(false)`, matching
/// `--no-usb-auto-reconnect` and the UI switch) cancels any pending reconnect
/// and keeps the cube disconnected after replug; re-enabling reconnects DISARMED.
#[test]
fn p12_t156_runtime_opt_out_cancels_pending_reconnect_and_re_enables_disarmed() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(200, 500);

    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || cube.lock().unwrap().lit_writes >= 1));

    // Unplug schedules a pending reconnect (T47 default ON).
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        state.safety.output_state() == OutputState::Disarmed && !state.usb.lock().unwrap().status().connected
    }));
    cube.lock().unwrap().unplugged = true;
    assert!(state.reconnect.lock().unwrap().pending());

    // Opt out at runtime: cancels pending reconnect, so replug stays disconnected.
    state.set_usb_auto_reconnect(false);
    assert!(!state.usb_auto_reconnect.load(Ordering::SeqCst));
    assert!(!state.reconnect.lock().unwrap().pending());

    cube.lock().unwrap().simulate_replug_fw37();
    for _ in 0..25 {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!state.usb.lock().unwrap().status().connected, "opted-out session must not auto-reconnect");
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);

    // Re-enabling works cleanly on the next drop and always returns DISARMED.
    state.set_usb_auto_reconnect(true);
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(10, 50);
    connect_fake(&state, &cube, 25_000).expect("manual connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || cube.lock().unwrap().lit_writes >= 1));
    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || !state.usb.lock().unwrap().status().connected));
    cube.lock().unwrap().simulate_replug_fw37();
    assert!(tick_until(&state, WAIT, || state.usb.lock().unwrap().status().connected));
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    assert!(!cube.lock().unwrap().output_enabled);
}

/// A reconnect timer still pending when the cube comes back by another path
/// (a direct connect that did not cancel it) must never black out the laser
/// the operator re-armed afterwards. It found the cube connected: it stops,
/// sends nothing and leaves LASER ON alone. Found on macOS CI, where the
/// 1 s base delay ran out after the test's own reconnect and re-arm.
#[test]
fn p13_pending_auto_reconnect_after_a_direct_reconnect_never_blacks_out_a_rearmed_laser() {
    let cube = FakeCubeState::new_fw37_boot();
    let state = new_test_app(cube.clone());
    state.usb_auto_reconnect.store(true, Ordering::SeqCst);
    *state.reconnect.lock().unwrap() = ReconnectPolicy::new(200, 400);
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = attempts.clone();
    *state.usb_connector.lock().unwrap() = Box::new(move |_usb: &mut UsbOutputManager, _pps: u32| {
        seen.fetch_add(1, Ordering::SeqCst);
        Err("connector must not run while the cube is connected".to_string())
    });

    connect_fake(&state, &cube, 25_000).expect("initial connect");
    arm_and_laser_on(&state);
    assert!(tick_until(&state, WAIT, || cube.lock().unwrap().lit_writes >= 1));

    cube.lock().unwrap().simulate_unplug();
    assert!(tick_until(&state, WAIT, || {
        !state.usb.lock().unwrap().status().connected && state.reconnect.lock().unwrap().pending()
    }));
    assert_eq!(state.safety.output_state(), OutputState::Disarmed, "the unplug blacks out");

    // Replug and reconnect directly (the timer stays pending), then re-arm.
    cube.lock().unwrap().simulate_replug_fw37();
    connect_fake(&state, &cube, 25_000).expect("direct reconnect");
    assert!(state.reconnect.lock().unwrap().pending(), "the timer is still pending");
    arm_and_laser_on(&state);
    assert_eq!(state.safety.output_state(), OutputState::LaserOn);

    // Run the feeder well past the timer's due time.
    let until = Instant::now() + Duration::from_millis(600);
    while Instant::now() < until {
        state.touch_heartbeat();
        state.feeder_tick();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!state.reconnect.lock().unwrap().pending(), "the timer settles once it finds the cube connected");
    assert_eq!(attempts.load(Ordering::SeqCst), 0, "no reconnect attempt on a connected cube");
    assert_eq!(
        state.safety.output_state(),
        OutputState::LaserOn,
        "a settled reconnect timer must not black out the re-armed laser"
    );
    assert!(state.usb.lock().unwrap().status().connected);
}
