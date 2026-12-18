//! T126: fake-transport integration tests for `HeliosOutput` behind `DacOutput`
//! and `DacRouter`, matching LASERBOT's T118 protocol and safety note.

use laser_dac::protocols::helios::test_support::FakeUsb;
use laser_dac::protocols::helios::HeliosDac;
use laser_dac::{rusb, LaserPoint};
use lasercube_control::dac_router::{
    BlackoutPlane, ClearFaultError, ClearFaultOutcome, DacOutput, DacOutputKind, DacRouter,
    SimDacFaults, SimulatorDac,
};
use lasercube_control::helios::{
    encode_helios_wire_frame, HeliosOutput, HeliosTransport, HeliosTransportError,
    LaserDacHeliosTransport, HELIOS_MAX_POINTS, HELIOS_PPS_MAX, HELIOS_PPS_MIN,
    HELIOS_STATUS_ERROR_LIMIT,
};
use lasercube_control::safety::{OutputState, SafetyConfig, SharedSafety};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
enum HeliosOp {
    Connect,
    Disconnect,
    PollStatus,
    SetShutter(bool),
    Stop,
    WriteFrame { pps: u32, points: usize, wire_bytes: Vec<u8> },
}

#[derive(Default)]
struct FakeHeliosState {
    connected: bool,
    shutter_open: bool,
    ops: Vec<HeliosOp>,
    /// Queued responses for `poll_status`; defaults to `Ok(true)` when empty.
    status_queue: VecDeque<Result<bool, HeliosTransportError>>,
    /// If set, every `poll_status` and `write_frame` returns `Disconnected`.
    unplugged: bool,
    /// Fail `stop()` once to verify `hard_cut()` still closes shutter and faults.
    fail_stop: bool,
    /// Fail `set_shutter(false)` once.
    fail_close_shutter: bool,
    firmware_version: Option<u32>,
}

#[derive(Clone)]
struct FakeHeliosTransport {
    state: Arc<Mutex<FakeHeliosState>>,
}

impl FakeHeliosTransport {
    fn new() -> (Self, Arc<Mutex<FakeHeliosState>>) {
        let state = Arc::new(Mutex::new(FakeHeliosState {
            firmware_version: Some(12),
            ..FakeHeliosState::default()
        }));
        (Self { state: state.clone() }, state)
    }
}

impl HeliosTransport for FakeHeliosTransport {
    fn connect(&mut self) -> Result<(), HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        s.ops.push(HeliosOp::Connect);
        if s.unplugged {
            return Err(HeliosTransportError::Disconnected("USB device absent".into()));
        }
        s.connected = true;
        Ok(())
    }

    fn disconnect(&mut self) -> Result<(), HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        s.ops.push(HeliosOp::Disconnect);
        s.connected = false;
        s.shutter_open = false;
        Ok(())
    }

    fn is_connected(&self) -> bool {
        let s = self.state.lock().unwrap();
        s.connected && !s.unplugged
    }

    fn poll_status(&mut self) -> Result<bool, HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        s.ops.push(HeliosOp::PollStatus);
        if s.unplugged || !s.connected {
            return Err(HeliosTransportError::Disconnected("USB NoDevice".into()));
        }
        if let Some(next) = s.status_queue.pop_front() {
            return next;
        }
        Ok(true)
    }

    fn set_shutter(&mut self, open: bool) -> Result<(), HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        s.ops.push(HeliosOp::SetShutter(open));
        if s.unplugged || !s.connected {
            return Err(HeliosTransportError::Disconnected("USB NoDevice".into()));
        }
        if !open && s.fail_close_shutter {
            s.fail_close_shutter = false;
            return Err(HeliosTransportError::Transient("shutter close failed".into()));
        }
        s.shutter_open = open;
        Ok(())
    }

    fn stop(&mut self) -> Result<(), HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        s.ops.push(HeliosOp::Stop);
        if s.unplugged || !s.connected {
            return Err(HeliosTransportError::Disconnected("USB NoDevice".into()));
        }
        if s.fail_stop {
            s.fail_stop = false;
            return Err(HeliosTransportError::Transient("STOP transfer error".into()));
        }
        Ok(())
    }

    fn write_frame(&mut self, pps: u32, points: &[LaserPoint]) -> Result<(), HeliosTransportError> {
        let mut s = self.state.lock().unwrap();
        if s.unplugged || !s.connected {
            return Err(HeliosTransportError::Disconnected("USB NoDevice".into()));
        }
        let wire_bytes = encode_helios_wire_frame(pps, points);
        s.ops.push(HeliosOp::WriteFrame {
            pps,
            points: points.len(),
            wire_bytes,
        });
        Ok(())
    }

    fn firmware_version(&self) -> Option<u32> {
        self.state.lock().unwrap().firmware_version
    }
}

fn white(x: f32, y: f32) -> LaserPoint {
    LaserPoint::new(x, y, 65535, 65535, 65535, 65535)
}

fn wait_until(timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if pred() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    pred()
}

#[test]
fn connect_enforces_stop_and_shutter_closed_and_stays_disarmed() {
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut dac = HeliosOutput::new("helios-0", transport, plane, 25_000);

    dac.connect().expect("connect should succeed");
    assert_eq!(dac.kind(), DacOutputKind::HeliosUsb);
    assert_eq!(dac.firmware_version(), Some(12));

    let st = dac.status();
    assert!(st.connected);
    assert!(!st.armed, "connect must leave Helios disarmed");
    assert!(!st.faulted);

    // Sending frames while disarmed must never poll or write lit data.
    dac.send_frame(&[white(0.0, 0.0)]).expect("disarmed send_frame ok");
    let s = state.lock().unwrap();
    assert!(!s.shutter_open);
    assert_eq!(
        s.ops,
        vec![HeliosOp::Connect, HeliosOp::Stop, HeliosOp::SetShutter(false)]
    );
}

#[test]
fn point_format_packs_12bit_inverted_xy_8bit_rgbi_single_mode_and_clamps() {
    let pts = vec![
        // (-1, -1) -> inverted (4095, 4095) = (0xFFF, 0xFFF)
        LaserPoint::new(-1.0, -1.0, 65535, 0, 0, 65535),
        // (1, 1) -> inverted (0, 0) = (0x000, 0x000)
        LaserPoint::new(1.0, 1.0, 0, 32768, 16384, 65535),
        // (0, 0) -> inverted (2048, 2048) = (0x800, 0x800), blanked
        LaserPoint::blanked(0.0, 0.0),
    ];
    let wire = encode_helios_wire_frame(25_000, &pts);
    // 3 points * 7 bytes + 5-byte trailer = 26 bytes
    assert_eq!(wire.len(), 3 * 7 + 5);

    // Point 0: x=0xFFF, y=0xFFF -> [0xFF, 0xFF, 0xFF], r=255, g=0, b=0, i=255
    assert_eq!(&wire[0..7], &[0xFF, 0xFF, 0xFF, 255, 0, 0, 255]);
    // Point 1: x=0x000, y=0x000 -> [0x00, 0x00, 0x00], r=0, g=128, b=64, i=255
    assert_eq!(&wire[7..14], &[0x00, 0x00, 0x00, 0, 128, 64, 255]);
    // Point 2: x=0x800, y=0x800 -> [0x80, 0x08, 0x00], r=0, g=0, b=0, i=0
    assert_eq!(&wire[14..21], &[0x80, 0x08, 0x00, 0, 0, 0, 0]);

    // Trailer: pps LE u16 (25000 = 0x61A8), count LE u16 (3), flags SINGLE_MODE (0x02)
    assert_eq!(&wire[21..26], &[0xA8, 0x61, 0x03, 0x00, 0x02]);

    // PPS bounds and 4095-point cap
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut dac = HeliosOutput::new("helios-0", transport, plane, 25_000);
    assert_eq!(dac.set_pps(1), HELIOS_PPS_MIN);
    assert_eq!(dac.set_pps(100_000), HELIOS_PPS_MAX);

    dac.connect().unwrap();
    dac.arm().unwrap();
    let oversize = vec![white(0.0, 0.0); HELIOS_MAX_POINTS + 200];
    dac.send_frame(&oversize).unwrap();

    let s = state.lock().unwrap();
    let frame = s
        .ops
        .iter()
        .find_map(|op| match op {
            HeliosOp::WriteFrame { pps, points, .. } => Some((*pps, *points)),
            _ => None,
        })
        .expect("expected WriteFrame");
    assert_eq!(frame, (HELIOS_PPS_MAX, HELIOS_MAX_POINTS));
}

#[test]
fn status_polling_skips_not_ready_and_faults_after_50_transient_errors() {
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut dac = HeliosOutput::new("helios-0", transport, plane, 25_000);
    dac.connect().unwrap();
    dac.arm().unwrap();

    {
        let mut s = state.lock().unwrap();
        s.status_queue.push_back(Ok(false)); // NotReady -> skip cleanly
        s.status_queue.push_back(Ok(true)); // Ready -> write
    }

    dac.send_frame(&[white(0.1, 0.1)]).unwrap();
    assert_eq!(dac.not_ready_skips(), 1);
    assert_eq!(dac.status().lit_chunks_sent, 0);
    assert!(!dac.status().faulted);

    dac.send_frame(&[white(0.1, 0.1)]).unwrap();
    assert_eq!(dac.status().lit_chunks_sent, 1);

    // 50 consecutive non-fatal poll errors must close and fault the DAC (T118 §1).
    {
        let mut s = state.lock().unwrap();
        for _ in 0..HELIOS_STATUS_ERROR_LIMIT {
            s.status_queue
                .push_back(Err(HeliosTransportError::Transient("timeout".into())));
        }
    }
    for _ in 0..(HELIOS_STATUS_ERROR_LIMIT - 1) {
        dac.send_frame(&[white(0.1, 0.1)]).unwrap();
        assert!(!dac.status().faulted);
    }
    let err = dac.send_frame(&[white(0.1, 0.1)]).unwrap_err();
    assert!(err.contains("50 consecutive status poll failures"), "got: {err}");
    let st = dac.status();
    assert!(st.faulted);
    assert!(!st.armed);
    assert!(!st.connected);
    assert!(st.hard_cuts >= 1, "the status-poll fault must run the hard cut");
    let s = state.lock().unwrap();
    assert!(!s.shutter_open, "status-poll fault must close the shutter");
    let n = s.ops.len();
    assert!(n >= 3, "{:?}", s.ops);
    assert_eq!(s.ops[n - 3], HeliosOp::Stop, "limit must send STOP before closing");
    assert_eq!(s.ops[n - 2], HeliosOp::SetShutter(false));
    assert_eq!(s.ops[n - 1], HeliosOp::Disconnect);
}

#[test]
fn two_stage_blackout_sends_stop_then_shutter_closed_and_faults_if_hard_cut_errors() {
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut dac = HeliosOutput::new("helios-0", transport, plane.clone(), 25_000);
    dac.connect().unwrap();

    let safety = SharedSafety::new(SafetyConfig {
        brightness_cap: 1.0,
        ..SafetyConfig::default()
    });
    safety.set_output_state(OutputState::LaserOn);

    let mut router = DacRouter::new(plane.clone());
    router.add_dac_with_safety(Box::new(dac), safety.clone());
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-1", plane.clone(), SimDacFaults::connected())),
        safety,
    );

    router.arm_all();
    assert!(wait_until(Duration::from_secs(2), || {
        router.statuses().iter().all(|s| s.armed)
    }));

    router.send_frame_all(Arc::new(vec![white(0.0, 0.0)]));
    assert!(wait_until(Duration::from_secs(2), || {
        router
            .statuses()
            .iter()
            .find(|s| s.id == "helios-0")
            .is_some_and(|s| s.lit_chunks_sent >= 1)
    }));

    // Blackout: stage 1 software disarm, then stage 2 STOP (0x01) + SET_SHUTTER(0).
    router.blackout_all();
    assert!(wait_until(Duration::from_secs(2), || {
        router
            .statuses()
            .iter()
            .find(|s| s.id == "helios-0")
            .is_some_and(|s| !s.armed && s.hard_cuts >= 1)
    }));

    {
        let s = state.lock().unwrap();
        assert!(!s.shutter_open);
        let n = s.ops.len();
        assert!(n >= 2);
        assert_eq!(s.ops[n - 2], HeliosOp::Stop, "hard_cut must send STOP first");
        assert_eq!(
            s.ops[n - 1],
            HeliosOp::SetShutter(false),
            "hard_cut must close shutter after STOP"
        );
    }

    // If STOP errors during hard_cut, shutter close is STILL attempted and DAC faults.
    let plane2 = BlackoutPlane::new();
    let (t2, s2) = FakeHeliosTransport::new();
    let mut dac2 = HeliosOutput::new("helios-err", t2, plane2, 25_000);
    dac2.connect().unwrap();
    dac2.arm().unwrap();
    s2.lock().unwrap().fail_stop = true;
    assert!(dac2.hard_cut().is_err());
    assert!(dac2.status().faulted);
    assert!(!s2.lock().unwrap().shutter_open, "shutter must still close when STOP errors");
    assert!(dac2.arm().is_err(), "faulted Helios must refuse ARM until clear_fault");
}

#[test]
fn unplug_mid_stream_isolates_sibling_dacs_and_reconnect_stays_disarmed() {
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut helios = HeliosOutput::new("helios-0", transport, plane.clone(), 25_000);
    helios.connect().unwrap();

    let safety = SharedSafety::new(SafetyConfig {
        brightness_cap: 1.0,
        ..SafetyConfig::default()
    });
    safety.set_output_state(OutputState::LaserOn);

    let mut router = DacRouter::new(plane.clone());
    router.add_dac_with_safety(Box::new(helios), safety.clone());
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-1", plane.clone(), SimDacFaults::connected())),
        safety,
    );

    router.arm_all();
    assert!(wait_until(Duration::from_secs(2), || {
        router.statuses().iter().all(|s| s.armed)
    }));

    // Unplug Helios mid-stream; send frames and verify sim-1 keeps streaming cleanly.
    state.lock().unwrap().unplugged = true;
    for _ in 0..5 {
        router.send_frame_all(Arc::new(vec![white(0.0, 0.0)]));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(wait_until(Duration::from_secs(2), || {
        let sts = router.statuses();
        let h = sts.iter().find(|s| s.id == "helios-0").unwrap();
        let sim = sts.iter().find(|s| s.id == "sim-1").unwrap();
        h.faulted && !h.armed && !h.connected && sim.armed && !sim.faulted && sim.lit_chunks_sent >= 1
    }));

    // Direct reconnect test: after unplug + replug, reconnect() MUST stay disarmed
    // and keep shutter closed (T118 §3 item 1: never reopen shutter on return).
    let plane3 = BlackoutPlane::new();
    let (t3, s3) = FakeHeliosTransport::new();
    let mut dac3 = HeliosOutput::new("helios-replug", t3, plane3, 25_000);
    dac3.connect().unwrap();
    dac3.arm().unwrap();
    s3.lock().unwrap().unplugged = true;
    assert!(dac3.send_frame(&[white(0.0, 0.0)]).is_err());
    assert!(dac3.status().faulted);
    assert!(!dac3.status().armed);

    // Replug USB and reconnect.
    s3.lock().unwrap().unplugged = false;
    s3.lock().unwrap().ops.clear();
    dac3.reconnect().expect("reconnect should succeed after replug");
    assert!(!dac3.status().armed, "reconnected Helios must stay DISARMED");
    assert!(!s3.lock().unwrap().shutter_open, "reconnect must never reopen shutter");
    assert_eq!(
        s3.lock().unwrap().ops,
        vec![
            HeliosOp::Disconnect,
            HeliosOp::Connect,
            HeliosOp::Stop,
            HeliosOp::SetShutter(false),
        ]
    );

    // Still faulted until operator explicitly clears fault, then ARM re-opens shutter.
    assert!(dac3.arm().is_err());
    dac3.clear_fault();
    assert!(!dac3.status().armed, "clear_fault must never arm");
    dac3.arm().expect("explicit ARM after clear_fault succeeds");
    assert!(dac3.status().armed);
    assert!(s3.lock().unwrap().shutter_open);
}

fn open_scripted(fake: &FakeUsb) -> LaserDacHeliosTransport {
    LaserDacHeliosTransport::from_dac(HeliosDac::from_endpoints(fake.clone(), Some(7)))
}

/// The real `laser-dac` wrapper, over `FakeUsb` (no hardware). Proves
/// `poll_status` does not collapse a USB failure into NotReady.
#[test]
fn real_transport_maps_not_ready_transient_and_disconnected() {
    let not_ready = FakeUsb::default();
    not_ready.script_int_in([Ok(vec![0x83, 0])]);
    let mut transport = open_scripted(&not_ready);
    assert!(!transport.poll_status().unwrap(), "NotReady is Ok(false), not an error");
    assert!(transport.is_connected());

    let ready = FakeUsb::default();
    ready.script_int_in([Ok(vec![0x83, 1])]);
    let mut transport = open_scripted(&ready);
    assert!(transport.poll_status().unwrap(), "Ready is Ok(true)");
    assert!(transport.is_connected());

    let timeout = FakeUsb::default();
    timeout.script_int_in([Err(rusb::Error::Timeout)]);
    let mut transport = open_scripted(&timeout);
    let err = transport.poll_status().unwrap_err();
    assert!(
        matches!(err, HeliosTransportError::Transient(_)),
        "timeout must be a transient poll error, not NotReady: {err}"
    );
    assert!(transport.is_connected(), "transient poll must leave the handle open");

    let gone = FakeUsb::default();
    gone.script_int_in([Err(rusb::Error::NoDevice)]);
    let mut transport = open_scripted(&gone);
    let err = transport.poll_status().unwrap_err();
    assert!(
        matches!(err, HeliosTransportError::Disconnected(_)),
        "NoDevice must be disconnected: {err}"
    );
    assert!(!transport.is_connected());
}

#[test]
fn real_transport_not_ready_skips_and_ready_writes_a_frame() {
    let fake = FakeUsb::default();
    fake.script_int_in([Ok(vec![0x83, 0]), Ok(vec![0x83, 1])]);
    let plane = BlackoutPlane::new();
    let mut dac = HeliosOutput::new("helios-real", open_scripted(&fake), plane, 25_000);
    dac.connect().unwrap();
    dac.arm().unwrap();

    dac.send_frame(&[white(0.2, 0.2)]).unwrap();
    assert_eq!(dac.not_ready_skips(), 1);
    assert_eq!(dac.status().lit_chunks_sent, 0);
    assert!(fake.bulk_writes().is_empty(), "NotReady must not write a frame");
    assert!(!dac.status().faulted);

    dac.send_frame(&[white(0.2, 0.2)]).unwrap();
    assert_eq!(dac.status().lit_chunks_sent, 1);
    assert_eq!(fake.bulk_writes().len(), 1);
}

#[test]
fn real_transport_repeated_status_errors_stop_close_shutter_and_fault() {
    let fake = FakeUsb::default();
    // Empty interrupt-IN queue: every GET_STATUS read is a timeout, which is
    // what a stuck control pipe returns. Connect and ARM only write.
    let plane = BlackoutPlane::new();
    let mut dac = HeliosOutput::new("helios-real", open_scripted(&fake), plane, 25_000);
    dac.connect().unwrap();
    dac.arm().unwrap();

    for i in 1..HELIOS_STATUS_ERROR_LIMIT {
        dac.send_frame(&[white(0.0, 0.0)]).unwrap();
        assert!(!dac.status().faulted, "faulted early at poll {i}");
        assert!(dac.status().armed, "disarmed early at poll {i}");
    }
    let before = fake.interrupt_writes();
    assert_eq!(
        before.last().map(Vec::as_slice),
        Some([0x03, 0].as_slice()),
        "polls under the limit must keep reading GET_STATUS, not black out yet: {before:?}"
    );

    let err = dac.send_frame(&[white(0.0, 0.0)]).unwrap_err();
    assert!(
        err.contains("50 consecutive status poll failures"),
        "got: {err}"
    );
    let st = dac.status();
    assert!(st.faulted);
    assert!(!st.armed);
    assert!(!st.connected);
    assert!(st.hard_cuts >= 1);
    assert!(
        st.last_error.as_deref().is_some_and(|e| e.contains("status poll")),
        "fault reason must name the status poll: {:?}",
        st.last_error
    );

    let writes = fake.interrupt_writes();
    let n = writes.len();
    assert!(n >= 2, "{writes:?}");
    assert_eq!(writes[n - 2].as_slice(), [0x01, 0], "STOP: {writes:?}");
    assert_eq!(writes[n - 1].as_slice(), [0x02, 0], "SET_SHUTTER(0): {writes:?}");
    assert!(
        fake.bulk_writes().is_empty(),
        "a status-poll fault must not write a frame"
    );

    // A NotReady between failures resets the run, so 49 + 49 timeouts do not fault.
    let fake = FakeUsb::default();
    fake.script_int_in([Err(rusb::Error::Timeout), Ok(vec![0x83, 0])]);
    let mut dac = HeliosOutput::new(
        "helios-reset",
        open_scripted(&fake),
        BlackoutPlane::new(),
        25_000,
    );
    dac.connect().unwrap();
    dac.arm().unwrap();
    dac.send_frame(&[white(0.0, 0.0)]).unwrap();
    dac.send_frame(&[white(0.0, 0.0)]).unwrap();
    assert_eq!(dac.not_ready_skips(), 1);
    for _ in 0..(HELIOS_STATUS_ERROR_LIMIT - 1) {
        dac.send_frame(&[white(0.0, 0.0)]).unwrap();
        assert!(!dac.status().faulted);
    }
    let err = dac.send_frame(&[white(0.0, 0.0)]).unwrap_err();
    assert!(err.contains("50 consecutive status poll failures"), "got: {err}");
}

#[test]
fn real_transport_fatal_status_error_faults_immediately() {
    let fake = FakeUsb::default();
    fake.script_int_in([Err(rusb::Error::NoDevice)]);
    let mut dac = HeliosOutput::new(
        "helios-gone",
        open_scripted(&fake),
        BlackoutPlane::new(),
        25_000,
    );
    dac.connect().unwrap();
    dac.arm().unwrap();
    let err = dac.send_frame(&[white(0.0, 0.0)]).unwrap_err();
    assert!(err.contains("fatal status poll"), "got: {err}");
    let st = dac.status();
    assert!(st.faulted);
    assert!(!st.armed);
    assert!(!st.connected);
    let writes = fake.interrupt_writes();
    assert_eq!(
        writes.last().map(Vec::as_slice),
        Some([0x03, 0].as_slice()),
        "a dead device cannot take STOP after the failed poll: {writes:?}"
    );
}

#[test]
fn clear_fault_reconnects_replugged_helios_and_stays_disarmed() {
    let plane = BlackoutPlane::new();
    let (transport, state) = FakeHeliosTransport::new();
    let mut helios = HeliosOutput::new("helios-0", transport, plane.clone(), 25_000);
    helios.connect().unwrap();

    let safety = SharedSafety::new(SafetyConfig {
        brightness_cap: 1.0,
        ..SafetyConfig::default()
    });
    safety.set_output_state(OutputState::LaserOn);

    let mut router = DacRouter::new(plane.clone());
    router.add_dac_with_safety(Box::new(helios), safety.clone());
    router.add_dac_with_safety(
        Box::new(SimulatorDac::new("sim-1", plane, SimDacFaults::connected())),
        safety,
    );

    router.arm_all();
    assert!(wait_until(Duration::from_secs(2), || {
        router.statuses().iter().all(|s| s.armed)
    }));

    state.lock().unwrap().unplugged = true;
    router.send_frame_all(Arc::new(vec![white(0.0, 0.0)]));
    assert!(wait_until(Duration::from_secs(2), || {
        let sts = router.statuses();
        let h = sts.iter().find(|s| s.id == "helios-0").unwrap();
        let sim = sts.iter().find(|s| s.id == "sim-1").unwrap();
        h.faulted && !h.armed && !h.connected && sim.armed && !sim.faulted
    }));

    let refused = router
        .clear_fault("helios-0")
        .expect("dac exists")
        .wait(Duration::from_secs(2))
        .expect_err("absent Helios must stay faulted");
    match refused {
        ClearFaultError::Refused(msg) => {
            assert!(msg.contains("connect failed"), "got: {msg}");
        }
        other => panic!("expected a refused clear, got {other:?}"),
    }
    {
        let sts = router.statuses();
        let h = sts.iter().find(|s| s.id == "helios-0").unwrap();
        let sim = sts.iter().find(|s| s.id == "sim-1").unwrap();
        assert!(h.faulted && !h.armed && !h.connected);
        assert!(sim.armed && !sim.faulted, "sibling DAC stays up");
        assert!(!state.lock().unwrap().shutter_open);
    }

    state.lock().unwrap().unplugged = false;
    let cleared = router
        .clear_fault("helios-0")
        .expect("dac exists")
        .wait(Duration::from_secs(2))
        .expect("replugged Helios clears");
    assert_eq!(cleared, ClearFaultOutcome::Cleared);
    {
        let sts = router.statuses();
        let h = sts.iter().find(|s| s.id == "helios-0").unwrap();
        assert!(h.connected, "clear_fault must reopen the Helios");
        assert!(!h.armed, "reopen must stay DISARMED");
        assert!(!h.faulted);
        assert!(!state.lock().unwrap().shutter_open);
        let ops = &state.lock().unwrap().ops;
        let n = ops.len();
        assert!(n >= 4, "{ops:?}");
        assert_eq!(
            &ops[n - 4..],
            &[
                HeliosOp::Disconnect,
                HeliosOp::Connect,
                HeliosOp::Stop,
                HeliosOp::SetShutter(false),
            ],
            "clear_fault reconnect must safe-off and must not open the shutter: {ops:?}"
        );
    }

    router.arm_dac("helios-0").expect("explicit ARM after a successful clear");
    assert!(wait_until(Duration::from_secs(2), || {
        router
            .statuses()
            .iter()
            .find(|s| s.id == "helios-0")
            .is_some_and(|s| s.armed && !s.faulted)
    }));
    assert!(state.lock().unwrap().shutter_open, "only the later ARM opens the shutter");
}
