//! T147: v2.0 exit gate, multi-DAC fault isolation (simulator only).
//!
//! ROADMAP v2.0 asks for "fault-isolation verification proving that one
//! dropped DAC never stalls or unblanks another". Each test streams lit output
//! to several DACs behind `DacRouter`, all armed and LASER ON, breaks one of
//! them, and then checks every DAC chunk by chunk:
//!
//! - on time: no gap between a healthy DAC's chunks above `STALL_LIMIT`
//!   (250 ms, the no-stall limit of the USB output test in `usb_output.rs`,
//!   with the same T141 scheduling witness);
//! - unchanged: every healthy chunk is lit at exactly the peak it had before
//!   the fault, so a fault never darkens or brightens a sibling;
//! - never unblanked: no DAC that should be dark emits a lit chunk, and the
//!   broken DAC stays disarmed (or faulted) until it is explicitly re-armed.
//!
//! Faults: a writer stalled for 2 s; a writer that times out and drops, then
//! returns; a hard cut that fails during a global blackout; a blackout and
//! re-arm that land while one writer is stalled; a DAC that hangs while
//! arming; and the USB cube (fake transport behind `SharedLaserCubeUsbOutput`)
//! unplugged mid-stream, both behind a bare router and in the `--multi-dac`
//! engine. No hardware: every DAC is a `SimulatorDac` or the fake cube.
//!
//! T157 (section 6) adds the way back from a fault: Clear Fault
//! (`POST /api/dac/<id>/clear_fault`, driven over loopback on port 0) works
//! only while DISARMED, never arms or lights the DAC, and is allowed while
//! PAUSED; and a per-DAC `arm_dac` never waits on a stalled DAC.

use laser_dac::protocols::lasercube_usb::Sample as CubeSample;
use laser_dac::LaserPoint;
use lasercube_control::dac_router::{
    BlackoutPlane, ClearFaultError, ClearFaultOutcome, DacOutput, DacOutputKind, DacOutputStatus, DacRouter,
    SharedLaserCubeUsbOutput, SimDacFaults, SimulatorDac,
};
use lasercube_control::events::EventSource;
use lasercube_control::live::{CubeStatus, NoCamera};
use lasercube_control::patterns::PatternKind;
use lasercube_control::safety::{OutputState, SharedSafety};
use lasercube_control::server::{serve_http, AppState};
use lasercube_control::usb_output::{LaserCubeTransport, TransportError, UsbOutputManager};
use std::collections::BTreeSet;
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Deadline for "this must happen" waits (T141: generous for a loaded runner;
/// a passing wait returns as soon as its condition holds).
const WAIT: Duration = Duration::from_secs(5);
/// No healthy DAC may go longer than this without a chunk (same limit as
/// `brightness_changes_apply_live_without_stalling_usb_output`).
const STALL_LIMIT: Duration = Duration::from_millis(250);
/// How long a stalled writer blocks.
const STALL: Duration = Duration::from_secs(2);
/// Feeder period (100 Hz, faster than the 60 Hz engine, so more chunks).
const TICK: Duration = Duration::from_millis(10);
const DIMMER: f32 = 0.20;
const USB_ID: &str = "usb-lasercube";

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

// ---------------------------------------------------------------------------
// Per-chunk recording
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Chunk {
    at: Instant,
    /// The write returned `Ok` (false: the DAC reported an error).
    ok: bool,
    /// Peak intensity this chunk put out; 0 means dark.
    peak: u16,
}

#[derive(Clone, Default)]
struct ChunkLog(Arc<Mutex<Vec<Chunk>>>);

impl ChunkLog {
    fn push(&self, c: Chunk) {
        self.0.lock().unwrap().push(c);
    }

    /// Chunks logged in `(from, to]`.
    fn between(&self, from: Instant, to: Instant) -> Vec<Chunk> {
        self.0
            .lock()
            .unwrap()
            .iter()
            .copied()
            .filter(|c| c.at > from && c.at <= to)
            .collect()
    }

    fn since(&self, from: Instant) -> Vec<Chunk> {
        self.0.lock().unwrap().iter().copied().filter(|c| c.at > from).collect()
    }

    fn lit_since(&self, from: Instant) -> usize {
        self.since(from).iter().filter(|c| c.peak > 0).count()
    }

    fn last_at(&self) -> Option<Instant> {
        self.0.lock().unwrap().last().map(|c| c.at)
    }
}

/// Pass-through wrapper that timestamps every chunk a DAC puts out. It only
/// observes: every call goes straight to the wrapped DAC, unchanged.
struct Recorded {
    inner: Box<dyn DacOutput>,
    log: ChunkLog,
}

impl DacOutput for Recorded {
    fn id(&self) -> &str {
        self.inner.id()
    }
    fn kind(&self) -> DacOutputKind {
        self.inner.kind()
    }
    fn status(&self) -> DacOutputStatus {
        self.inner.status()
    }
    fn arm(&mut self) -> Result<(), String> {
        self.inner.arm()
    }
    fn disarm(&mut self) {
        self.inner.disarm();
    }
    fn hard_cut(&mut self) -> Result<(), String> {
        self.inner.hard_cut()
    }
    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String> {
        let lit_before = self.inner.status().lit_chunks_sent;
        let res = self.inner.send_frame(points);
        let after = self.inner.status();
        // Lit only if the DAC itself counted a lit chunk for this write.
        let peak = if res.is_ok() && after.lit_chunks_sent > lit_before {
            after.last_peak_intensity
        } else {
            0
        };
        self.log.push(Chunk {
            at: Instant::now(),
            ok: res.is_ok(),
            peak,
        });
        res
    }
    fn set_pps(&mut self, pps: u32) -> u32 {
        self.inner.set_pps(pps)
    }
    fn clear_fault(&mut self) {
        self.inner.clear_fault();
    }
}

/// T141 scheduling witness. It takes no engine lock and only records when
/// this test process got CPU time, so a gap counts only for the time the
/// process was demonstrably running (a loaded runner or VM pause is not the
/// engine's fault; a DAC stall while the process runs counts in full).
#[derive(Clone, Default)]
struct Witness(Arc<Mutex<Vec<Instant>>>);

impl Witness {
    fn spawn(stop: Arc<AtomicBool>) -> (Self, JoinHandle<()>) {
        let w = Witness::default();
        let ticks = w.0.clone();
        let handle = std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                ticks.lock().unwrap().push(Instant::now());
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        (w, handle)
    }

    fn ticks(&self) -> Vec<Instant> {
        self.0.lock().unwrap().clone()
    }
}

/// Time inside `[a, b]` covered by the witness's own silences of 50 ms or more.
fn unscheduled(ticks: &[Instant], a: Instant, b: Instant) -> Duration {
    ticks
        .windows(2)
        .filter(|p| p[1] - p[0] >= Duration::from_millis(50))
        .map(|p| p[1].min(b).saturating_duration_since(p[0].max(a)))
        .sum()
}

/// Longest stretch in `(from, to]` without a chunk, less unscheduled time.
/// Returns the gap and where it started.
fn worst_gap(chunks: &[Chunk], from: Instant, to: Instant, ticks: &[Instant]) -> (Duration, Instant) {
    let mut prev = from;
    let mut worst = (Duration::ZERO, from);
    for t in chunks.iter().map(|c| c.at).chain([to]) {
        let gap = (t - prev).saturating_sub(unscheduled(ticks, prev, t));
        if gap > worst.0 {
            worst = (gap, prev);
        }
        prev = t;
    }
    worst
}

/// Assert `chunks` (all in `(from, to]`) are dark, after the first
/// `in_flight` of them (a write that had already passed every check when
/// the blackout landed).
fn assert_chunks_dark(id: &str, what: &str, chunks: &[Chunk], in_flight: usize) {
    let lit: Vec<&Chunk> = chunks.iter().skip(in_flight).filter(|c| c.peak > 0).collect();
    assert!(
        lit.is_empty(),
        "{id} emitted {} lit chunk(s) {what} (peaks {:?}, of {} chunks)",
        lit.len(),
        lit.iter().map(|c| c.peak).collect::<Vec<_>>(),
        chunks.len()
    );
}

/// Assert `chunks` light up (some lit chunk) and every chunk from the first
/// lit one on is lit at exactly `peak`.
fn assert_chunks_relit(id: &str, what: &str, chunks: &[Chunk], peak: u16) {
    let first = chunks
        .iter()
        .position(|c| c.peak > 0)
        .unwrap_or_else(|| panic!("{id} never lit {what} ({} chunks)", chunks.len()));
    let off: Vec<u16> = chunks[first..].iter().map(|c| c.peak).filter(|&p| p != peak).collect();
    assert!(off.is_empty(), "{id} {what}: want every chunk at peak {peak}, got {off:?}");
}

// ---------------------------------------------------------------------------
// Fake Gen 1 cube (FW 3.7) for the USB cases
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CubeOp {
    EnableOutput,
    DisableOutput,
}

#[derive(Clone, Copy, Debug)]
struct CubeWrite {
    at: Instant,
    lit: usize,
}

struct FakeCube {
    /// FW 3.7 boots (and replugs) with `output_enabled = 1`.
    output_enabled: bool,
    unplugged: bool,
    fail_next_write: bool,
    ops: Vec<(Instant, CubeOp)>,
    writes: Vec<CubeWrite>,
}

impl FakeCube {
    fn boot() -> Arc<Mutex<Self>> {
        Arc::new(Mutex::new(Self {
            output_enabled: true,
            unplugged: false,
            fail_next_write: false,
            ops: Vec::new(),
            writes: Vec::new(),
        }))
    }

    /// The next write fails with NoDevice and the cube is gone from then on.
    fn unplug(&mut self) {
        self.fail_next_write = true;
    }

    fn replug(&mut self) {
        self.unplugged = false;
        self.fail_next_write = false;
        self.output_enabled = true;
    }

    fn writes_since(&self, t: Instant) -> usize {
        self.writes.iter().filter(|w| w.at > t).count()
    }

    fn lit_writes_since(&self, t: Instant) -> usize {
        self.writes.iter().filter(|w| w.at > t && w.lit > 0).count()
    }

    fn enables_since(&self, t: Instant) -> usize {
        self.ops.iter().filter(|(at, op)| *at > t && *op == CubeOp::EnableOutput).count()
    }
}

fn no_device() -> TransportError {
    TransportError::Fatal("USB device error: NoDevice (unplugged)".to_string())
}

struct FakeCubeTransport(Arc<Mutex<FakeCube>>);

impl FakeCubeTransport {
    fn op(&self, op: CubeOp) -> Result<(), TransportError> {
        let mut c = self.0.lock().unwrap();
        if c.unplugged {
            return Err(no_device());
        }
        c.output_enabled = op == CubeOp::EnableOutput;
        c.ops.push((Instant::now(), op));
        Ok(())
    }
}

impl LaserCubeTransport for FakeCubeTransport {
    fn max_dac_rate(&self) -> u32 {
        64_000
    }
    fn enable_output(&mut self) -> Result<(), TransportError> {
        self.op(CubeOp::EnableOutput)
    }
    fn disable_output(&mut self) -> Result<(), TransportError> {
        self.op(CubeOp::DisableOutput)
    }
    fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
        let c = self.0.lock().unwrap();
        if c.unplugged {
            return Err(no_device());
        }
        Ok(c.output_enabled)
    }
    fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
        if self.0.lock().unwrap().unplugged {
            return Err(no_device());
        }
        Ok(())
    }
    fn stop(&mut self) -> Result<(), TransportError> {
        let mut c = self.0.lock().unwrap();
        if c.unplugged {
            return Err(no_device());
        }
        c.output_enabled = false;
        Ok(())
    }
    fn write_frame(&mut self, samples: &[CubeSample], pps: u32) -> Result<u32, TransportError> {
        {
            let mut c = self.0.lock().unwrap();
            if c.fail_next_write {
                c.fail_next_write = false;
                c.unplugged = true;
                return Err(no_device());
            }
            if c.unplugged {
                return Err(no_device());
            }
            let lit = samples
                .iter()
                .filter(|s| s.red() > 0 || s.green() > 0 || s.blue() > 0)
                .count();
            c.writes.push(CubeWrite { at: Instant::now(), lit });
        }
        // Pace like the real cube, whose ring NAK-blocks when full; sleep
        // outside the lock so the test can read the log (T124).
        if pps > 0 && !samples.is_empty() {
            std::thread::sleep(
                Duration::from_secs_f64(samples.len() as f64 / pps as f64).max(Duration::from_millis(1)),
            );
        }
        Ok(pps)
    }
    fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
        let c = self.0.lock().unwrap();
        if c.unplugged {
            return Err(no_device());
        }
        Ok(CubeStatus {
            firmware: "3.7".to_string(),
            output_enabled: c.output_enabled,
            ring_free: 768,
            ring_capacity: 768,
            dac_rate: 25_000,
            min_dac_value: 0,
            max_dac_value: 4095,
        })
    }
}

/// Verified connect (SET_OUTPUT(0) + 0x81 read-back, never SET_OUTPUT(1)) to
/// the fake cube; `open_delay` models a slow USB open.
fn connect_cube(usb: &Mutex<UsbOutputManager>, cube: &Arc<Mutex<FakeCube>>, open_delay: Duration) -> Result<(), String> {
    let c = cube.clone();
    usb.lock().unwrap().connect_with_opener(
        "lasercube-usb-sim".to_string(),
        "LaserCube USB (SIM)".to_string(),
        Box::new(move || {
            std::thread::sleep(open_delay);
            if c.lock().unwrap().unplugged {
                return Err(TransportError::Fatal("No LaserCube USB device found".to_string()));
            }
            Ok(Box::new(FakeCubeTransport(c)) as Box<dyn LaserCubeTransport>)
        }),
        25_000,
    )
}

// ---------------------------------------------------------------------------
// The `--multi-dac` engine rig
// ---------------------------------------------------------------------------

struct Sim {
    id: &'static str,
    faults: SimDacFaults,
    log: ChunkLog,
}

/// The `--multi-dac` engine as `server.rs` runs it: `AppState`'s feeder builds
/// the TestGrid frame at the master dimmer and `DacRouter` fans it out to
/// simulator DACs, each behind its own `SafetyFilter` on the shared safety
/// state (optionally with the fake USB cube in front, as T123 wires it). A
/// 100 Hz feeder thread with the UI heartbeat drives it, beside a witness.
struct Rig {
    state: Arc<AppState>,
    sims: Vec<Sim>,
    witness: Witness,
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
    t0: Instant,
}

impl Rig {
    fn start(ids: &[&'static str]) -> Self {
        Self::build(ids, None)
    }

    fn start_with_cube(ids: &[&'static str], cube: &Arc<Mutex<FakeCube>>) -> Self {
        Self::build(ids, Some(cube))
    }

    fn build(ids: &[&'static str], cube: Option<&Arc<Mutex<FakeCube>>>) -> Self {
        let state = AppState::with_camera(cube.is_some(), 0, Box::new(NoCamera));
        // An isolated, never-created dir: the repo's own PAUSE.json must not
        // pause the fake cube.
        *state.pause_dir.lock().unwrap() = Some(lasercube_control::pause::unlocked_test_dir("t147"));
        {
            let mut inner = state.inner.lock().unwrap();
            inner.pattern = PatternKind::TestGrid;
            inner.pps = 25_000;
        }
        state.safety.set_dimmer(DIMMER);

        let plane = BlackoutPlane::new();
        let mut router = DacRouter::new(plane.clone());
        if let Some(cube) = cube {
            connect_cube(&state.usb, cube, Duration::ZERO).expect("connect fake cube");
            router.add_dac(Box::new(SharedLaserCubeUsbOutput::new(
                USB_ID,
                state.usb.clone(),
                state.safety.clone(),
                plane.clone(),
            )));
        }
        let sims = ids
            .iter()
            .map(|&id| {
                let faults = SimDacFaults::connected();
                let log = ChunkLog::default();
                router.add_dac_with_safety(
                    Box::new(Recorded {
                        inner: Box::new(SimulatorDac::new(id, plane.clone(), faults.clone())),
                        log: log.clone(),
                    }),
                    state.safety.clone(),
                );
                Sim { id, faults, log }
            })
            .collect();
        *state.multi_dac.lock().unwrap() = Some(router);

        let stop = Arc::new(AtomicBool::new(false));
        let (witness, witness_thread) = Witness::spawn(stop.clone());
        let feeder = {
            let (s, stop) = (state.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    s.touch_heartbeat();
                    s.feeder_tick();
                    std::thread::sleep(TICK);
                }
            })
        };
        Self {
            state,
            sims,
            witness,
            stop,
            threads: vec![feeder, witness_thread],
            t0: Instant::now(),
        }
    }

    fn sim(&self, id: &str) -> &Sim {
        self.sims.iter().find(|s| s.id == id).expect("known sim")
    }

    fn others(&self, id: &str) -> Vec<&'static str> {
        self.sims.iter().map(|s| s.id).filter(|&s| s != id).collect()
    }

    fn statuses(&self) -> Vec<DacOutputStatus> {
        self.state.multi_dac.lock().unwrap().as_ref().unwrap().statuses()
    }

    fn status(&self, id: &str) -> DacOutputStatus {
        self.statuses().into_iter().find(|s| s.id == id).expect("known DAC")
    }

    fn arm_dac(&self, id: &str) -> Result<(), String> {
        self.state.multi_dac.lock().unwrap().as_ref().unwrap().arm_dac(id)
    }

    /// Operator ARM -> LASER ON. Returns (just before, just after).
    fn laser_on(&self) -> (Instant, Instant) {
        let before = Instant::now();
        self.state.touch_heartbeat();
        assert!(
            self.state.safety.transition(OutputState::Disarmed, OutputState::Armed),
            "ARM: output was {:?}, not DISARMED",
            self.state.safety.output_state()
        );
        self.state.laser_on_by(EventSource::Ui);
        assert_eq!(self.state.safety.output_state(), OutputState::LaserOn, "LASER ON refused");
        (before, Instant::now())
    }

    /// Operator BLACKOUT. Returns the time it returned.
    fn blackout(&self) -> Instant {
        self.state.blackout_by(EventSource::Ui, Some("T147 fault-isolation check"));
        Instant::now()
    }

    /// Wait until every sim streams lit after `since`, and return the one
    /// peak they all share (the TestGrid at the master dimmer).
    fn lit_peak(&self, since: Instant) -> u16 {
        assert!(
            wait_until(WAIT, || self.sims.iter().all(|s| s.log.lit_since(since) >= 5)),
            "LASER ON never lit every DAC: {:?}",
            self.statuses()
        );
        let peaks: BTreeSet<u16> = self
            .sims
            .iter()
            .flat_map(|s| s.log.since(since))
            .map(|c| c.peak)
            .filter(|&p| p > 0)
            .collect();
        assert_eq!(peaks.len(), 1, "DACs lit at different peaks: {peaks:?}");
        let peak = *peaks.first().unwrap();
        let cap = (65535.0 * DIMMER).round() as u16;
        assert!(peak <= cap, "peak {peak} above the {DIMMER} dimmer ({cap})");
        peak
    }

    /// Wait until `id`'s writer is visibly stuck: no chunk for 300 ms while
    /// every other sim logged at least 8 (so the feeder kept running and the
    /// stuck DAC's command queue is full). Returns its last chunk time.
    fn wait_stuck(&self, id: &str) -> Instant {
        let mut last = None;
        let others = self.others(id);
        let stuck = wait_until(WAIT, || {
            let Some(l) = self.sim(id).log.last_at() else {
                return false;
            };
            last = Some(l);
            l.elapsed() >= Duration::from_millis(300) && others.iter().all(|&o| self.sim(o).log.since(l).len() >= 8)
        });
        assert!(stuck, "{id} never stalled");
        last.unwrap()
    }

    /// `id` never went `STALL_LIMIT` without a chunk in `(from, to]`.
    fn assert_on_time(&self, id: &str, from: Instant, to: Instant) {
        let chunks = self.sim(id).log.between(from, to);
        let (gap, at) = worst_gap(&chunks, from, to, &self.witness.ticks());
        assert!(
            gap < STALL_LIMIT,
            "{id} went {gap:?} without a chunk, starting {:?} into the test ({} chunks)",
            at - self.t0,
            chunks.len()
        );
    }

    /// Every chunk of `id` in `(from, to]` is good and lit at exactly `peak`.
    fn assert_lit(&self, id: &str, from: Instant, to: Instant, peak: u16) {
        let chunks = self.sim(id).log.between(from, to);
        assert!(!chunks.is_empty(), "{id} sent nothing");
        let off: Vec<(bool, u16)> = chunks.iter().filter(|c| !c.ok || c.peak != peak).map(|c| (c.ok, c.peak)).collect();
        assert!(
            off.is_empty(),
            "{id} must stay lit at peak {peak}; {} of {} chunks were (ok, peak) {off:?}",
            off.len(),
            chunks.len()
        );
    }

    fn assert_dark(&self, id: &str, from: Instant, to: Instant, in_flight: usize, what: &str) {
        assert_chunks_dark(id, what, &self.sim(id).log.between(from, to), in_flight);
    }

    fn assert_relit(&self, id: &str, from: Instant, to: Instant, peak: u16, what: &str) {
        assert_chunks_relit(id, what, &self.sim(id).log.between(from, to), peak);
    }
}

impl Drop for Rig {
    fn drop(&mut self) {
        for s in &self.sims {
            s.faults.set_stall_ms(0);
            s.faults.set_arm_stall_ms(0);
        }
        self.stop.store(true, Ordering::SeqCst);
        for t in self.threads.drain(..) {
            let _ = t.join();
        }
        // The router's own drop trips the plane and joins every worker.
        let router = self.state.multi_dac.lock().ok().and_then(|mut g| g.take());
        drop(router);
    }
}

// ---------------------------------------------------------------------------
// 1. Stalled writer
// ---------------------------------------------------------------------------

/// One DAC's writer blocks for 2 s mid-show. The other two keep getting
/// chunks on time, lit at their original peak, and the slow DAC (only slow,
/// never faulted) catches up lit at the same peak.
#[test]
fn stalled_writer_never_stalls_dims_or_darkens_the_others() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();

    let b = rig.sim("sim-b");
    b.faults.set_stall_ms(STALL.as_millis() as u64);
    let stuck_at = rig.wait_stuck("sim-b");
    // Only the write already in progress stalls: 2 s in all.
    b.faults.set_stall_ms(0);
    assert!(
        wait_until(WAIT, || b.log.since(stuck_at).len() >= 5),
        "sim-b never came back from its stall"
    );
    let t1 = Instant::now();

    let woke = b.log.since(stuck_at)[0].at;
    assert!(
        woke - stuck_at >= STALL,
        "sim-b only stalled {:?}; the fault was not injected",
        woke - stuck_at
    );
    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_lit(id, t0, t1, peak);
    }
    rig.assert_lit("sim-b", t0, t1, peak);
    let st = rig.status("sim-b");
    assert!(st.armed && st.connected && !st.faulted, "a slow DAC is not a faulted one: {st:?}");
}

// ---------------------------------------------------------------------------
// 2. Write timeout, drop, return
// ---------------------------------------------------------------------------

/// One DAC's writes start timing out (each blocks 300 ms, then fails) and it
/// drops off. It reports disconnected and disarmed while the other two stream
/// on time at their peak. When it comes back it stays disarmed and dark until
/// it is explicitly re-armed, and then lights at the same peak.
#[test]
fn timed_out_dropped_writer_stays_disarmed_and_never_disturbs_the_others() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();

    let b = rig.sim("sim-b");
    b.faults.set_stall_ms(300);
    b.faults.trigger_drop();
    assert!(
        wait_until(WAIT, || {
            let s = rig.status("sim-b");
            !s.connected && !s.armed && s.last_error.as_deref().is_some_and(|e| e.contains("dropped"))
        }),
        "sim-b should report dropped and disarmed: {:?}",
        rig.status("sim-b")
    );
    let failed = |c: &Chunk| !c.ok;
    assert!(
        wait_until(WAIT, || b.log.since(t0).iter().filter(|c| failed(c)).count() >= 3),
        "sim-b should keep failing every write while it is gone"
    );
    let first_failure = b.log.since(t0).iter().find(|c| failed(c)).unwrap().at;

    // It comes back: still disarmed, and dark, with nobody re-arming it.
    b.faults.set_stall_ms(0);
    b.faults.simulate_return();
    let back = Instant::now();
    assert!(
        wait_until(WAIT, || b.log.since(back).iter().filter(|c| c.ok).count() >= 10),
        "sim-b never wrote again after returning"
    );
    let st = rig.status("sim-b");
    assert!(st.connected && !st.armed && !st.faulted, "returned DAC must stay disarmed: {st:?}");

    let rearm = Instant::now();
    rig.arm_dac("sim-b").expect("explicit re-arm of the returned DAC");
    assert!(wait_until(WAIT, || b.log.lit_since(rearm) >= 3), "re-armed sim-b never lit");
    let t1 = Instant::now();

    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_lit(id, t0, t1, peak);
    }
    rig.assert_dark("sim-b", first_failure - Duration::from_nanos(1), rearm, 0, "between its drop and the explicit re-arm");
    rig.assert_relit("sim-b", rearm, t1, peak, "after the explicit re-arm");
}

// ---------------------------------------------------------------------------
// 3. Hard cut fails during a global blackout
// ---------------------------------------------------------------------------

/// BLACKOUT while one DAC's hard cut fails. Every DAC still ends dark within
/// a chunk, the healthy ones are cut cleanly, and the failing one is marked
/// faulted. It refuses ARM even after the plane is cleared and its hard cut
/// works again, and stays dark through the operator's next LASER ON, which
/// relights the healthy ones at their original peak without a stall.
#[test]
fn failed_hard_cut_ends_dark_stays_faulted_and_the_rest_rearm() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();

    let b = rig.sim("sim-b");
    b.faults.set_fail_hard_cut(true);
    let bo = rig.blackout();
    assert!(
        wait_until(WAIT, || {
            let sts = rig.statuses();
            let get = |id: &str| sts.iter().find(|s| s.id == id).unwrap();
            let bad = get("sim-b");
            sts.iter().all(|s| !s.armed)
                && bad.faulted
                && bad.last_error.as_deref().is_some_and(|e| e.contains("hard cut failed"))
                && ["sim-a", "sim-c"].iter().all(|id| {
                    let s = get(id);
                    !s.faulted && s.hard_cuts == 1
                })
        }),
        "blackout should cut sim-a and sim-c and fault sim-b: {:?}",
        rig.statuses()
    );
    assert!(wait_until(WAIT, || rig.sims.iter().all(|s| s.log.since(bo).len() >= 5)));

    // The faulted DAC refuses ARM even with its hard cut working again.
    b.faults.set_fail_hard_cut(false);
    let (on_start, on) = rig.laser_on();
    assert!(
        wait_until(WAIT, || ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.lit_since(on) >= 3)),
        "LASER ON never relit the healthy DACs: {:?}",
        rig.statuses()
    );
    let err = rig.arm_dac("sim-b").expect_err("a faulted DAC must refuse ARM");
    assert!(err.contains("faulted"), "unexpected refusal: {err}");
    assert!(wait_until(WAIT, || b.log.since(on).len() >= 10));
    let t1 = Instant::now();

    let st = rig.status("sim-b");
    assert!(st.faulted && !st.armed, "sim-b must stay faulted and disarmed: {st:?}");
    rig.assert_dark("sim-b", bo, t1, 1, "after its failed hard cut, through LASER ON");
    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_dark(id, bo, on_start, 1, "between BLACKOUT and LASER ON");
        rig.assert_relit(id, on, t1, peak, "after LASER ON");
    }
}

// ---------------------------------------------------------------------------
// 4. USB cube unplugged mid-stream
// ---------------------------------------------------------------------------

fn circle(n: usize) -> Arc<Vec<LaserPoint>> {
    Arc::new(
        (0..n)
            .map(|i| {
                let a = i as f32 / n as f32 * std::f32::consts::TAU;
                LaserPoint::new(0.5 * a.cos(), 0.5 * a.sin(), 65535, 65535, 65535, 65535)
            })
            .collect(),
    )
}

/// Router level: the USB cube (fake transport behind
/// `SharedLaserCubeUsbOutput`) and two simulator DACs on one `DacRouter`, the
/// cube on its own safety state (the sims on theirs). Unplugging the cube
/// mid-stream never stalls, darkens or brightens the sims, a slow replug
/// (300 ms USB open, holding the USB manager lock) doesn't either, and the
/// cube stays disarmed after the verified reconnect: SET_OUTPUT(0), no
/// SET_OUTPUT(1), zero lit samples, until it is explicitly re-armed.
#[test]
fn usb_unplug_behind_the_router_never_disturbs_the_sims_and_stays_disarmed_on_replug() {
    let cube = FakeCube::boot();
    let usb_safety = SharedSafety::default();
    let sim_safety = SharedSafety::default();
    usb_safety.set_dimmer(DIMMER);
    sim_safety.set_dimmer(DIMMER);
    let usb = Arc::new(Mutex::new(UsbOutputManager::new(true, usb_safety.clone())));
    connect_cube(&usb, &cube, Duration::ZERO).expect("connect fake cube");

    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());
    router.add_dac(Box::new(SharedLaserCubeUsbOutput::new(
        USB_ID,
        usb.clone(),
        usb_safety.clone(),
        plane.clone(),
    )));
    let sims: Vec<(&str, ChunkLog)> = ["sim-a", "sim-b"]
        .into_iter()
        .map(|id| {
            let log = ChunkLog::default();
            router.add_dac_with_safety(
                Box::new(Recorded {
                    inner: Box::new(SimulatorDac::new(id, plane.clone(), SimDacFaults::connected())),
                    log: log.clone(),
                }),
                sim_safety.clone(),
            );
            (id, log)
        })
        .collect();
    let router = Arc::new(router);

    // Explicit two-step ARM -> LASER ON on both; the cube gets SET_OUTPUT(1) here.
    let arm_cube = || {
        assert!(usb_safety.transition(OutputState::Disarmed, OutputState::Armed));
        usb.lock().unwrap().arm().expect("arm the fake cube");
        assert!(usb_safety.transition(OutputState::Armed, OutputState::LaserOn));
    };
    arm_cube();
    assert!(sim_safety.transition(OutputState::Disarmed, OutputState::Armed));
    assert!(sim_safety.transition(OutputState::Armed, OutputState::LaserOn));
    router.arm_all();

    let stop = Arc::new(AtomicBool::new(false));
    let (witness, witness_thread) = Witness::spawn(stop.clone());
    let feeder = {
        let (router, stop, frame) = (router.clone(), stop.clone(), circle(300));
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                router.send_frame_all(frame.clone());
                std::thread::sleep(TICK);
            }
        })
    };
    let usb_status = || router.statuses().into_iter().find(|s| s.id == USB_ID).unwrap();

    let start = Instant::now();
    assert!(
        wait_until(WAIT, || {
            cube.lock().unwrap().lit_writes_since(start) >= 3 && sims.iter().all(|(_, l)| l.lit_since(start) >= 5)
        }),
        "the cube and both sims should stream lit: {:?}",
        router.statuses()
    );
    let peaks: BTreeSet<u16> = sims.iter().flat_map(|(_, l)| l.since(start)).map(|c| c.peak).filter(|&p| p > 0).collect();
    assert_eq!(peaks.len(), 1, "sims lit at different peaks: {peaks:?}");
    let peak = *peaks.first().unwrap();
    let t0 = Instant::now();

    // Unplug mid-stream.
    cube.lock().unwrap().unplug();
    assert!(
        wait_until(WAIT, || cube.lock().unwrap().unplugged && !usb.lock().unwrap().status().connected),
        "the USB session should drop on unplug"
    );
    let gone = Instant::now();
    assert!(wait_until(WAIT, || {
        let s = usb_status();
        !s.connected && !s.armed
    }));
    assert!(wait_until(WAIT, || sims.iter().all(|(_, l)| l.since(gone).len() >= 30)));
    assert_eq!(cube.lock().unwrap().writes_since(gone), 0, "no write may reach an unplugged cube");

    // Replug: verified reconnect behind a slow USB open, stays DISARMED.
    cube.lock().unwrap().replug();
    let replug = Instant::now();
    connect_cube(&usb, &cube, Duration::from_millis(300)).expect("verified reconnect");
    // The session itself is up as soon as connect returns. The router's
    // published snapshot is not: the USB worker blocks on the manager lock
    // for the whole 300 ms open, and the sim chunks counted from `replug`
    // include that window (about 30 at the 10 ms feeder). A single read of
    // the snapshot here still shows the pre-reconnect status (disconnected,
    // last error NoDevice) on a fast machine. A disarmed session also idles
    // without writing, so the re-arm below is what proves samples flow.
    let live = usb.lock().unwrap().status();
    assert!(
        live.connected && live.last_error.is_none(),
        "verified reconnect must leave the session connected and clear of the unplug error: {live:?}"
    );
    assert!(
        wait_until(WAIT, || sims.iter().all(|(_, l)| l.since(replug).len() >= 30)),
        "the sims should keep streaming after the replug"
    );
    {
        let c = cube.lock().unwrap();
        assert_eq!(c.enables_since(replug), 0, "reconnect must never send SET_OUTPUT(1)");
        assert!(!c.output_enabled, "reconnect must leave the cube at SET_OUTPUT(0)");
        assert_eq!(c.lit_writes_since(replug), 0, "the replugged cube must stay dark until re-armed");
    }
    assert_eq!(usb_safety.output_state(), OutputState::Disarmed);
    assert!(
        wait_until(WAIT, || {
            let s = usb_status();
            s.connected && !s.armed
        }),
        "replugged cube must report connected and disarmed: {:?}",
        usb_status()
    );

    // Explicit re-arm brings the cube back; the sims never notice any of it.
    let rearm = Instant::now();
    arm_cube();
    router.arm_dac(USB_ID).expect("re-arm the cube");
    assert!(
        wait_until(WAIT, || cube.lock().unwrap().lit_writes_since(rearm) >= 3),
        "the re-armed cube never lit"
    );
    assert_eq!(cube.lock().unwrap().enables_since(replug), 1, "re-arm sends SET_OUTPUT(1) once");
    let t1 = Instant::now();

    stop.store(true, Ordering::SeqCst);
    feeder.join().unwrap();
    witness_thread.join().unwrap();
    let ticks = witness.ticks();
    for (id, log) in &sims {
        let chunks = log.between(t0, t1);
        let (gap, at) = worst_gap(&chunks, t0, t1, &ticks);
        assert!(gap < STALL_LIMIT, "{id} went {gap:?} without a chunk, {:?} after the unplug", at - t0);
        let off: Vec<u16> = chunks.iter().map(|c| c.peak).filter(|&p| p != peak).collect();
        assert!(off.is_empty(), "{id} must stay lit at peak {peak} through unplug and replug, got {off:?}");
    }
}

/// Engine level (`--multi-dac` as T123 wires it: the cube, sim-a and sim-b on
/// the one shared safety state). Losing the cube is a global E-stop by
/// design (T123): every DAC blacks out. This checks that it costs no DAC its
/// timing, that nothing relights after the replug and verified reconnect, and
/// that only the operator's explicit ARM -> LASER ON brings light back, at
/// the original peak, with exactly one SET_OUTPUT(1) to the cube.
#[test]
fn usb_unplug_in_the_engine_blacks_out_on_time_and_nothing_relights_on_replug() {
    let cube = FakeCube::boot();
    let rig = Rig::start_with_cube(&["sim-a", "sim-b"], &cube);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    assert!(
        wait_until(WAIT, || cube.lock().unwrap().lit_writes_since(on) >= 3),
        "the cube should stream lit"
    );
    let t0 = Instant::now();

    cube.lock().unwrap().unplug();
    let mut seen = None;
    assert!(
        wait_until(WAIT, || {
            let out = rig.state.safety.output_state() == OutputState::Disarmed
                && !rig.state.usb.lock().unwrap().status().connected
                && rig.state.multi_dac.lock().unwrap().as_ref().unwrap().plane().is_blacked_out();
            if out && seen.is_none() {
                seen = Some(Instant::now());
            }
            out
        }),
        "the engine should black out when the cube drops"
    );
    let seen = seen.unwrap();
    assert!(wait_until(WAIT, || rig.sims.iter().all(|s| s.log.since(seen).len() >= 10)));

    cube.lock().unwrap().replug();
    let replug = Instant::now();
    connect_cube(&rig.state.usb, &cube, Duration::ZERO).expect("verified reconnect");
    assert!(
        wait_until(WAIT, || rig.sims.iter().all(|s| s.log.since(replug).len() >= 20)),
        "the sims should keep streaming after the replug"
    );
    let before_rearm = Instant::now();

    assert_eq!(rig.state.safety.output_state(), OutputState::Disarmed, "replug must not re-arm");
    let sts = rig.statuses();
    assert!(sts.iter().all(|s| !s.armed), "no DAC may re-arm on replug: {sts:?}");
    {
        let c = cube.lock().unwrap();
        assert_eq!(c.enables_since(replug), 0, "reconnect must never send SET_OUTPUT(1)");
        assert!(!c.output_enabled, "reconnect must leave the cube at SET_OUTPUT(0)");
        assert_eq!(c.lit_writes_since(replug), 0, "the replugged cube must stay dark until re-armed");
    }
    for s in &rig.sims {
        rig.assert_dark(s.id, seen, before_rearm, 1, "after the cube dropped, through the replug");
    }

    let (_, on2) = rig.laser_on();
    assert!(
        wait_until(WAIT, || {
            cube.lock().unwrap().lit_writes_since(on2) >= 3 && rig.sims.iter().all(|s| s.log.lit_since(on2) >= 3)
        }),
        "explicit LASER ON should relight everything: {:?}",
        rig.statuses()
    );
    assert_eq!(cube.lock().unwrap().enables_since(replug), 1, "re-arm sends SET_OUTPUT(1) once");
    let t1 = Instant::now();
    for s in &rig.sims {
        rig.assert_on_time(s.id, t0, t1);
        rig.assert_relit(s.id, on2, t1, peak, "after the explicit LASER ON");
    }
}

// ---------------------------------------------------------------------------
// 5. Never unblank, never brighten: faults that span a blackout or an arm
// ---------------------------------------------------------------------------

/// BLACKOUT and then ARM -> LASER ON both land while one DAC is stuck in a
/// 2 s write of a lit frame. The healthy DACs go dark within a chunk and
/// relight at their peak, on time throughout. The stuck DAC missed the arm
/// (its queue was full), so when its write finally completes, 2 s later and
/// after the blackout, that frame must come out dark, and the DAC must stay
/// dark and disarmed until it is explicitly re-armed.
#[test]
fn blackout_and_rearm_during_a_stall_never_relight_the_stalled_dac() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();

    let b = rig.sim("sim-b");
    b.faults.set_stall_ms(STALL.as_millis() as u64);
    let stuck_at = rig.wait_stuck("sim-b");
    b.faults.set_stall_ms(0);

    let bo = rig.blackout();
    assert!(wait_until(WAIT, || ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.since(bo).len() >= 5)));
    let (on_start, on) = rig.laser_on();
    assert!(
        b.log.since(stuck_at).is_empty(),
        "sim-b woke before LASER ON; this machine is too slow for a {STALL:?} stall"
    );
    assert!(
        wait_until(WAIT, || b.log.since(on).len() >= 5 && ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.lit_since(on) >= 3)),
        "sim-b never woke, or LASER ON never relit the healthy DACs: {:?}",
        rig.statuses()
    );
    let st = rig.status("sim-b");
    assert!(
        !st.armed && !st.faulted && st.hard_cuts == 1,
        "the stalled DAC missed LASER ON: it must be cut and stay disarmed: {st:?}"
    );
    let rearm = Instant::now();
    rig.assert_dark("sim-b", bo, rearm, 0, "after a blackout it slept through");

    rig.arm_dac("sim-b").expect("explicit re-arm of the stalled DAC");
    assert!(wait_until(WAIT, || b.log.lit_since(rearm) >= 3), "re-armed sim-b never lit");
    let t1 = Instant::now();
    rig.assert_relit("sim-b", rearm, t1, peak, "after the explicit re-arm");
    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_dark(id, bo, on_start, 1, "between BLACKOUT and LASER ON");
        rig.assert_relit(id, on, t1, peak, "after LASER ON");
    }
}

/// One DAC hangs for 2 s while arming (a network DAC stuck in its
/// handshake). The operator's ARM -> LASER ON must not wait on it: the other
/// two DACs relight at their peak and never go `STALL_LIMIT` without a chunk.
/// The slow DAC lights once its arm completes, as LASER ON asked.
#[test]
fn dac_hanging_in_arm_never_holds_up_laser_on_for_the_others() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();

    let bo = rig.blackout();
    assert!(wait_until(WAIT, || rig.sims.iter().all(|s| s.log.since(bo).len() >= 5)));
    let b = rig.sim("sim-b");
    b.faults.set_arm_stall_ms(STALL.as_millis() as u64);
    let (on_start, on) = rig.laser_on();
    assert!(
        wait_until(WAIT, || ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.lit_since(on) >= 3)),
        "LASER ON never relit the healthy DACs: {:?}",
        rig.statuses()
    );
    b.faults.set_arm_stall_ms(0);
    assert!(
        wait_until(WAIT, || b.log.lit_since(on) >= 3),
        "sim-b should light once its slow arm completes: {:?}",
        rig.status("sim-b")
    );
    let t1 = Instant::now();

    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_dark(id, bo, on_start, 1, "between BLACKOUT and LASER ON");
        rig.assert_relit(id, on, t1, peak, "after LASER ON");
    }
    rig.assert_dark("sim-b", bo, on_start, 1, "between BLACKOUT and LASER ON");
    rig.assert_relit("sim-b", on, t1, peak, "after its slow arm");
}

// ---------------------------------------------------------------------------
// 6. Clear Fault and per-DAC ARM (T157)
// ---------------------------------------------------------------------------

/// Serve `state` on a free loopback port through the real HTTP routes.
fn serve(state: &Arc<AppState>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind port 0");
    let port = listener.local_addr().unwrap().port();
    let s = state.clone();
    std::thread::spawn(move || serve_http(listener, s, Arc::from(Vec::<String>::new())));
    port
}

/// Read one HTTP response. Windows can raise WSAECONNRESET after the server
/// sends `Connection: close` and drops the socket, even when the body already
/// arrived, so a reset after bytes is treated as EOF.
fn read_http_response(stream: &mut TcpStream) -> String {
    use std::io::ErrorKind;
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if http_response_complete(&raw) {
            break;
        }
        match std::io::Read::read(stream, &mut chunk) {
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

/// POST the way the console does (same origin, JSON). Returns (status, body).
fn post(port: u16, path: &str) -> (u16, serde_json::Value) {
    let mut s = TcpStream::connect(("127.0.0.1", port)).expect("connect");
    s.set_read_timeout(Some(WAIT)).unwrap();
    write!(
        s,
        "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
    )
    .unwrap();
    let out = read_http_response(&mut s);
    let code = out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
    let body = out.split_once("\r\n\r\n").map_or("", |(_, b)| b);
    (code, serde_json::from_str(body).unwrap_or(serde_json::Value::Null))
}

fn clear_fault_path(id: &str) -> String {
    format!("/api/dac/{id}/clear_fault")
}

/// `id`'s entry in a `/api/state` body's `multi_dac` list.
fn dac_json<'a>(state: &'a serde_json::Value, id: &str) -> &'a serde_json::Value {
    state["multi_dac"]
        .as_array()
        .and_then(|l| l.iter().find(|d| d["id"] == id))
        .unwrap_or_else(|| panic!("no {id} in multi_dac: {state}"))
}

/// Session-log messages of `kind` from `source`.
fn logged(state: &AppState, source: EventSource, kind: &str) -> Vec<String> {
    state
        .events
        .lock()
        .unwrap()
        .since(0)
        .into_iter()
        .filter(|e| e.source == source && e.kind == kind)
        .map(|e| e.message)
        .collect()
}

/// ARM -> LASER ON, then BLACKOUT while `id`'s hard cut fails: `id` ends
/// faulted, every DAC dark, the output DISARMED. Its hard cut works again
/// afterwards. Returns the lit peak and when the blackout returned.
fn fault_one(rig: &Rig, id: &str) -> (u16, Instant) {
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let faults = &rig.sim(id).faults;
    faults.set_fail_hard_cut(true);
    let bo = rig.blackout();
    assert!(
        wait_until(WAIT, || {
            let sts = rig.statuses();
            sts.iter().all(|s| !s.armed) && sts.iter().any(|s| s.id == id && s.faulted)
        }),
        "{id} should be faulted after its failed hard cut: {:?}",
        rig.statuses()
    );
    faults.set_fail_hard_cut(false);
    assert_eq!(rig.state.safety.output_state(), OutputState::Disarmed);
    (peak, bo)
}

/// A faulted DAC refuses ARM, per DAC and through LASER ON. Clear Fault
/// while DISARMED resets the flag and reason, is logged with its source and
/// the DAC id, and leaves the DAC DISARMED with nothing arming or lighting
/// it. Only the operator's ARM -> LASER ON then relights it, at the peak.
#[test]
fn clear_fault_while_disarmed_then_arm_relights_the_dac() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let port = serve(&rig.state);
    let (peak, bo) = fault_one(&rig, "sim-b");
    let b = rig.sim("sim-b");

    // Refused per DAC, and through the operator's LASER ON.
    let err = rig.arm_dac("sim-b").expect_err("a faulted DAC must refuse ARM");
    assert!(err.contains("faulted"), "unexpected refusal: {err}");
    let (on_start, on) = rig.laser_on();
    assert!(
        wait_until(WAIT, || {
            ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.lit_since(on) >= 3) && b.log.since(on).len() >= 10
        }),
        "LASER ON should relight only the healthy DACs: {:?}",
        rig.statuses()
    );
    let st = rig.status("sim-b");
    assert!(st.faulted && !st.armed, "sim-b must refuse LASER ON's arm: {st:?}");
    rig.assert_dark("sim-b", bo, Instant::now(), 0, "while faulted, through LASER ON");
    assert!(on_start > bo);

    // Clear Fault while DISARMED.
    rig.blackout();
    let (code, body) = post(port, &clear_fault_path("sim-b"));
    let cleared = Instant::now();
    assert_eq!(code, 200, "{body}");
    let j = dac_json(&body, "sim-b");
    assert_eq!(j["faulted"], false, "{j}");
    assert_eq!(j["armed"], false, "{j}");
    assert!(j["last_error"].is_null(), "the fault reason must be cleared: {j}");
    let st = rig.status("sim-b");
    assert!(!st.faulted && !st.armed && st.last_error.is_none(), "{st:?}");
    let log = logged(&rig.state, EventSource::Ui, "dac");
    assert!(
        log.iter().any(|m| m.contains("Fault cleared on DAC 'sim-b'") && m.contains("DISARMED")),
        "Clear Fault must be logged with the DAC id: {log:?}"
    );

    // Clearing armed nothing: the engine and the DAC stay DISARMED and dark.
    assert!(wait_until(WAIT, || b.log.since(cleared).len() >= 20), "the feeder stopped");
    assert_eq!(rig.state.safety.output_state(), OutputState::Disarmed);
    let st = rig.status("sim-b");
    assert!(!st.armed && !st.faulted, "{st:?}");
    assert_eq!(b.log.lit_since(cleared), 0, "a cleared DAC must stay dark until ARM -> LASER ON");
    let ev = b.faults.events();
    let at = ev.iter().rposition(|e| e == "clear_fault").expect("the clear reached sim-b");
    assert_eq!(ev[at..], ["clear_fault".to_string()], "nothing, and no arm, may follow the clear: {ev:?}");

    // The normal ARM -> LASER ON relights it with the others, at the peak.
    let (_, on) = rig.laser_on();
    assert!(
        wait_until(WAIT, || rig.sims.iter().all(|s| s.log.lit_since(on) >= 3)),
        "ARM -> LASER ON after Clear Fault should relight every DAC: {:?}",
        rig.statuses()
    );
    let t1 = Instant::now();
    for s in &rig.sims {
        rig.assert_relit(s.id, on, t1, peak, "after Clear Fault and ARM -> LASER ON");
    }
}

/// Clear Fault is refused (409, JSON error) while the output is ARMED or
/// LASER ON, and the router refuses an armed DAC on its own. The fault, its
/// reason and the dark DAC all stay; once DISARMED the clear goes through.
#[test]
fn clear_fault_while_armed_or_laser_on_is_refused_and_the_fault_stays() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let port = serve(&rig.state);
    let (_, bo) = fault_one(&rig, "sim-b");
    let b = rig.sim("sim-b");

    // ARMED (step 1, still blanked).
    rig.state.touch_heartbeat();
    assert!(rig.state.safety.transition(OutputState::Disarmed, OutputState::Armed));
    let (code, body) = post(port, &clear_fault_path("sim-b"));
    assert_eq!(code, 409, "{body}");
    assert!(body["error"].as_str().unwrap_or("").contains("ARMED"), "{body}");
    assert_eq!(body["dac"], "sim-b");
    assert!(rig.status("sim-b").faulted, "a refused clear must keep the fault");

    // LASER ON.
    rig.state.laser_on_by(EventSource::Ui);
    assert_eq!(rig.state.safety.output_state(), OutputState::LaserOn);
    let on = Instant::now();
    assert!(wait_until(WAIT, || ["sim-a", "sim-c"].iter().all(|&id| rig.sim(id).log.lit_since(on) >= 3)));
    let (code, body) = post(port, &clear_fault_path("sim-b"));
    assert_eq!(code, 409, "{body}");
    assert!(body["error"].as_str().unwrap_or("").contains("LASER ON"), "{body}");

    // Below the engine check, the router itself refuses an armed DAC.
    assert!(wait_until(WAIT, || rig.status("sim-a").armed));
    let refused = rig.state.multi_dac.lock().unwrap().as_ref().unwrap().clear_fault("sim-a").err();
    assert!(
        matches!(&refused, Some(ClearFaultError::Refused(e)) if e.contains("armed")),
        "the router must refuse to clear an armed DAC: {refused:?}"
    );

    // The fault, its reason and the darkness all stayed.
    assert!(wait_until(WAIT, || b.log.since(on).len() >= 10));
    let st = rig.status("sim-b");
    assert!(st.faulted && !st.armed, "{st:?}");
    assert!(st.last_error.as_deref().is_some_and(|e| e.contains("hard cut failed")), "{st:?}");
    rig.assert_dark("sim-b", bo, Instant::now(), 0, "through both refused clears");
    let log = logged(&rig.state, EventSource::Ui, "dac");
    assert_eq!(
        log.iter().filter(|m| m.starts_with("Clear fault refused on DAC 'sim-b'")).count(),
        2,
        "both refusals must be logged: {log:?}"
    );

    // DISARMED again: now it clears.
    rig.blackout();
    let (code, body) = post(port, &clear_fault_path("sim-b"));
    assert_eq!(code, 200, "{body}");
    assert_eq!(dac_json(&body, "sim-b")["faulted"], false);
}

/// Router level with lit frames flowing the whole time (no engine, no
/// safety state to hold the frames back): a cleared DAC stays disarmed and
/// puts out only dark chunks beside a lit, armed sibling until it is
/// explicitly armed. A second clear finds nothing to clear.
#[test]
fn clearing_a_fault_never_arms_or_lights_the_dac_while_lit_frames_flow() {
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());
    let fa = SimDacFaults::connected();
    let fb = SimDacFaults::connected();
    let (la, lb) = (ChunkLog::default(), ChunkLog::default());
    for (id, f, log) in [("sim-a", &fa, &la), ("sim-b", &fb, &lb)] {
        router.add_dac(Box::new(Recorded {
            inner: Box::new(SimulatorDac::new(id, plane.clone(), f.clone())),
            log: log.clone(),
        }));
    }
    let router = Arc::new(router);
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = {
        let (router, stop, frame) = (router.clone(), stop.clone(), circle(300));
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                router.send_frame_all(frame.clone());
                std::thread::sleep(TICK);
            }
        })
    };
    let status = |id: &str| router.statuses().into_iter().find(|s| s.id == id).unwrap();

    let start = Instant::now();
    router.arm_dac("sim-a").expect("arm sim-a");
    router.arm_dac("sim-b").expect("arm sim-b");
    assert!(wait_until(WAIT, || la.lit_since(start) >= 3 && lb.lit_since(start) >= 3));

    fb.set_fail_hard_cut(true);
    router.blackout_all();
    assert!(wait_until(WAIT, || status("sim-b").faulted && !status("sim-a").armed));
    fb.set_fail_hard_cut(false);
    plane.clear();
    let rearm_a = Instant::now();
    router.arm_dac("sim-a").expect("re-arm the healthy DAC");
    assert!(wait_until(WAIT, || la.lit_since(rearm_a) >= 3));
    let err = router.arm_dac("sim-b").expect_err("a faulted DAC must refuse ARM");
    assert!(err.contains("faulted"), "{err}");

    let cleared = Instant::now();
    let ticket = router.clear_fault("sim-b").expect("sim-b is disarmed");
    assert_eq!(ticket.wait(WAIT), Ok(ClearFaultOutcome::Cleared));
    assert!(wait_until(WAIT, || lb.since(cleared).len() >= 20));
    let st = status("sim-b");
    assert!(!st.faulted && !st.armed && st.last_error.is_none(), "{st:?}");
    assert_eq!(lb.lit_since(cleared), 0, "a cleared DAC must put out no lit chunk until it is armed");
    assert!(la.lit_since(cleared) >= 20, "the armed sibling must keep streaming lit");
    assert_eq!(
        fb.events(),
        ["arm", "disarm", "hard_cut_err", "clear_fault"],
        "clearing must never arm"
    );
    let again = router.clear_fault("sim-b").expect("nothing to refuse").wait(WAIT);
    assert_eq!(again, Ok(ClearFaultOutcome::NotFaulted));

    let rearm_b = Instant::now();
    router.arm_dac("sim-b").expect("explicit ARM after the clear");
    assert!(wait_until(WAIT, || lb.lit_since(rearm_b) >= 3), "explicitly armed sim-b never lit");
    stop.store(true, Ordering::SeqCst);
    feeder.join().unwrap();
}

/// An unknown DAC id is a 404 with a JSON error, and so is any id when
/// `--multi-dac` is off. Neither changes anything.
#[test]
fn clear_fault_on_an_unknown_dac_is_404() {
    let rig = Rig::start(&["sim-a"]);
    let port = serve(&rig.state);
    let (code, body) = post(port, &clear_fault_path("nope"));
    assert_eq!(code, 404, "{body}");
    assert_eq!(body["dac"], "nope");
    assert!(body["error"].as_str().unwrap_or("").contains("unknown DAC 'nope'"), "{body}");
    // The id is percent-decoded before the lookup.
    let (code, body) = post(port, &clear_fault_path("sim%2Dz"));
    assert_eq!((code, &body["dac"]), (404, &serde_json::json!("sim-z")), "{body}");
    assert_eq!(rig.state.safety.output_state(), OutputState::Disarmed);
    assert!(rig.statuses().iter().all(|s| !s.armed && !s.faulted));

    let plain = AppState::with_camera(false, 0, Box::new(NoCamera));
    let port = serve(&plain);
    let (code, body) = post(port, &clear_fault_path("sim-1"));
    assert_eq!(code, 404, "{body}");
    assert!(body["error"].as_str().unwrap_or("").contains("multi-DAC routing is off"), "{body}");
}

/// `arm_dac` never waits on the DAC (it holds the `multi_dac` lock, which
/// the feeder needs): on a DAC stuck in a 2 s write it is refused as busy at
/// once, and on a DAC that hangs 2 s in its arm it returns "requested" at
/// once. The other two DACs never go `STALL_LIMIT` without a chunk and stay
/// lit at their peak; the slow DAC's status reports the arm when it lands.
#[test]
fn arm_dac_on_a_stalled_dac_returns_promptly_and_the_others_keep_streaming() {
    let rig = Rig::start(&["sim-a", "sim-b", "sim-c"]);
    let (_, on) = rig.laser_on();
    let peak = rig.lit_peak(on);
    let t0 = Instant::now();
    let b = rig.sim("sim-b");

    // Stuck in a write: its queue is full, so the ARM is refused at once.
    b.faults.set_stall_ms(STALL.as_millis() as u64);
    let stuck_at = rig.wait_stuck("sim-b");
    let asked = Instant::now();
    let res = rig.arm_dac("sim-b");
    let took = asked.elapsed();
    assert!(took < STALL_LIMIT, "arm_dac on a DAC stuck in a write took {took:?}");
    assert!(res.as_ref().is_err_and(|e| e.contains("busy")), "{res:?}");
    b.faults.set_stall_ms(0);
    assert!(wait_until(WAIT, || b.log.since(stuck_at).len() >= 5), "sim-b never came back");

    // Drop and return, so sim-b is connected and disarmed beside lit siblings.
    b.faults.trigger_drop();
    assert!(wait_until(WAIT, || !rig.status("sim-b").connected));
    b.faults.simulate_return();
    let back = Instant::now();
    assert!(wait_until(WAIT, || b.log.since(back).iter().filter(|c| c.ok).count() >= 10));
    assert!(!rig.status("sim-b").armed);

    // Hangs 2 s in its arm: "requested" at once, armed when it lands.
    b.faults.set_arm_stall_ms(STALL.as_millis() as u64);
    let asked = Instant::now();
    let res = rig.arm_dac("sim-b");
    let took = asked.elapsed();
    assert!(took < STALL_LIMIT, "arm_dac on a DAC hanging in its arm took {took:?}");
    assert_eq!(res, Ok(()), "the ARM should be requested");
    assert!(!rig.status("sim-b").armed, "the slow arm cannot have landed yet");
    assert!(
        wait_until(WAIT, || rig.status("sim-b").armed && b.log.lit_since(asked) >= 3),
        "sim-b's status should report the arm once it lands: {:?}",
        rig.status("sim-b")
    );
    b.faults.set_arm_stall_ms(0);
    assert!(asked.elapsed() >= STALL, "the arm stall was not injected");
    let t1 = Instant::now();

    for id in ["sim-a", "sim-c"] {
        rig.assert_on_time(id, t0, t1);
        rig.assert_lit(id, t0, t1, peak);
    }
    rig.assert_relit("sim-b", asked, t1, peak, "after its slow arm");
}

/// PAUSED (`PAUSE.json`) keeps ARM and LASER ON refused (423) as before, but
/// Clear Fault still works: it only clears a flag and never arms.
#[test]
fn clear_fault_works_while_paused_but_arm_stays_refused() {
    let dir = std::env::temp_dir().join(format!("lc-t157-paused-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    lasercube_control::pause::cli(&dir, "set", Some("T157-TEST"), None, false).expect("set the pause");

    // Pauses apply with USB output on; no cube is opened and no feeder runs.
    let state = AppState::with_camera(true, 0, Box::new(NoCamera));
    *state.pause_dir.lock().unwrap() = Some(dir.clone());
    assert!(state.paused_reason().is_some(), "the test pause should be in force");
    let plane = BlackoutPlane::new();
    let mut router = DacRouter::new(plane.clone());
    let fb = SimDacFaults::connected();
    router.add_dac(Box::new(SimulatorDac::new("sim-a", plane.clone(), SimDacFaults::connected())));
    router.add_dac(Box::new(SimulatorDac::new("sim-b", plane, fb.clone())));
    *state.multi_dac.lock().unwrap() = Some(router);
    let status = |id: &str| {
        let g = state.multi_dac.lock().unwrap();
        g.as_ref().unwrap().statuses().into_iter().find(|s| s.id == id).unwrap()
    };

    fb.set_fail_hard_cut(true);
    state.blackout_by(EventSource::Ui, Some("T157 pause check"));
    assert!(wait_until(WAIT, || status("sim-b").faulted), "sim-b should fault: {:?}", status("sim-b"));
    fb.set_fail_hard_cut(false);

    let port = serve(&state);
    let (code, body) = post(port, "/api/arm_step");
    assert_eq!(code, 423, "ARM must stay refused while PAUSED: {body}");
    assert_eq!(body["paused"], true);

    let (code, body) = post(port, &clear_fault_path("sim-b"));
    assert_eq!(code, 200, "Clear Fault must work while PAUSED: {body}");
    assert_eq!(dac_json(&body, "sim-b")["faulted"], false, "{body}");

    let (code, _) = post(port, "/api/arm_step");
    assert_eq!(code, 423, "clearing must not lift the pause");
    let (code, _) = post(port, "/api/laser_on");
    assert_eq!(code, 423);
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    for id in ["sim-a", "sim-b"] {
        let st = status(id);
        assert!(!st.armed && !st.faulted, "{st:?}");
    }
    assert!(!fb.events().contains(&"arm".to_string()), "nothing may arm while PAUSED: {:?}", fb.events());

    let router = state.multi_dac.lock().unwrap().take();
    drop(router);
    let _ = std::fs::remove_dir_all(&dir);
}
