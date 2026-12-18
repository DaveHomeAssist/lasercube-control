//! v2.0 multi-DAC groundwork (T117): `DacOutput` trait, USB LaserCube +
//! simulator DAC implementations, and a lock-free `BlackoutPlane` that fans out
//! to every DAC without a stalled or dropped DAC ever blocking, unblanking, or
//! re-arming another.

use crate::safety::{SafetyFilter, SharedSafety};
use crate::usb_output::UsbOutputManager;
use laser_dac::LaserPoint;
use serde::Serialize;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DacOutputKind {
    LaserCubeUsb,
    HeliosUsb,
    Simulator,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DacOutputStatus {
    pub id: String,
    pub kind: DacOutputKind,
    pub connected: bool,
    pub armed: bool,
    pub faulted: bool,
    pub hard_cuts: u64,
    pub chunks_sent: u64,
    pub lit_chunks_sent: u64,
    pub last_peak_intensity: u16,
    pub last_error: Option<String>,
}

/// Unified lock-free blackout / E-stop plane shared across every DAC output.
/// Setting `blacked_out` takes effect on the very next chunk for every DAC,
/// even if one DAC is stalled in a blocking write.
#[derive(Clone, Default)]
pub struct BlackoutPlane {
    blacked_out: Arc<AtomicBool>,
    epoch: Arc<AtomicU64>,
}

impl BlackoutPlane {
    pub fn new() -> Self {
        Self::default()
    }

    /// Trip the global blackout plane immediately (lock-free).
    pub fn trip(&self) {
        self.blacked_out.store(true, Ordering::SeqCst);
        self.epoch.fetch_add(1, Ordering::SeqCst);
    }

    /// Clear the global blackout latch before an explicit operator arm.
    /// Does NOT arm any DAC by itself.
    pub fn clear(&self) {
        self.blacked_out.store(false, Ordering::SeqCst);
    }

    pub fn is_blacked_out(&self) -> bool {
        self.blacked_out.load(Ordering::SeqCst)
    }

    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }
}

/// Common interface implemented by hardware DACs (USB LaserCube) and simulator DACs.
pub trait DacOutput: Send {
    fn id(&self) -> &str;
    fn kind(&self) -> DacOutputKind;
    fn status(&self) -> DacOutputStatus;
    fn arm(&mut self) -> Result<(), String>;
    /// Stage 1 blackout: software disarm (zero colour, stop new lit frames).
    fn disarm(&mut self);
    /// Stage 2 blackout: device-level hard cut (LaserCube SET_OUTPUT(0),
    /// Helios STOP + shutter closed, Ether Dream `s` Stop) called by
    /// `DacRouter` after software `disarm()` so queued light stops too.
    fn hard_cut(&mut self) -> Result<(), String>;
    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String>;
    fn set_pps(&mut self, pps: u32) -> u32;
    /// T157: operator Clear Fault. Reset this DAC's fault flag and fault
    /// reason. `DacRouter` calls it only while the DAC is disarmed. It must
    /// not arm, enable output or send a frame: the DAC stays disarmed until
    /// an explicit ARM.
    ///
    /// A Helios DAC also reopens a closed USB handle here and sends `STOP`
    /// plus shutter closed. If that reopen fails, leave `faulted` set.
    fn clear_fault(&mut self);
}

/// Adapter wrapping the existing `UsbOutputManager` behind `DacOutput`.
pub struct LaserCubeUsbOutput {
    id: String,
    manager: UsbOutputManager,
    armed: bool,
    faulted: bool,
    hard_cuts: u64,
    chunks_sent: u64,
    lit_chunks_sent: u64,
    plane: BlackoutPlane,
}

impl LaserCubeUsbOutput {
    pub fn new(id: impl Into<String>, manager: UsbOutputManager, plane: BlackoutPlane) -> Self {
        Self {
            id: id.into(),
            manager,
            armed: false,
            faulted: false,
            hard_cuts: 0,
            chunks_sent: 0,
            lit_chunks_sent: 0,
            plane,
        }
    }
}

impl DacOutput for LaserCubeUsbOutput {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> DacOutputKind {
        DacOutputKind::LaserCubeUsb
    }

    fn status(&self) -> DacOutputStatus {
        let st = self.manager.status();
        DacOutputStatus {
            id: self.id.clone(),
            kind: DacOutputKind::LaserCubeUsb,
            connected: st.connected,
            armed: self.armed && !self.faulted && !self.plane.is_blacked_out(),
            faulted: self.faulted,
            hard_cuts: self.hard_cuts,
            chunks_sent: self.chunks_sent,
            lit_chunks_sent: self.lit_chunks_sent,
            last_peak_intensity: 0,
            last_error: st.last_error,
        }
    }

    fn arm(&mut self) -> Result<(), String> {
        if self.plane.is_blacked_out() {
            self.armed = false;
            return Err("blackout plane is active".to_string());
        }
        if self.faulted {
            self.armed = false;
            return Err(format!("DAC '{}' is faulted", self.id));
        }
        self.manager.arm()?;
        self.armed = true;
        Ok(())
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.manager.send_frame(Vec::new());
    }

    fn hard_cut(&mut self) -> Result<(), String> {
        self.armed = false;
        self.manager.disarm();
        self.hard_cuts += 1;
        Ok(())
    }

    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String> {
        self.chunks_sent += 1;
        if self.plane.is_blacked_out() || !self.armed {
            self.armed = false;
            self.manager.send_frame(Vec::new());
            return Ok(());
        }
        if points.iter().any(|p| p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0)) {
            self.lit_chunks_sent += 1;
        }
        self.manager.send_frame(points.to_vec());
        Ok(())
    }

    fn set_pps(&mut self, pps: u32) -> u32 {
        self.manager.set_pps(pps)
    }

    fn clear_fault(&mut self) {
        // The USB manager's own `last_error` is its connection history, not a
        // router fault, so it is left alone.
        self.faulted = false;
    }
}

/// Adapter wrapping a shared `Arc<Mutex<UsbOutputManager>>` behind `DacOutput`
/// so the live USB LaserCube can sit inside `DacRouter` when `--multi-dac` is on
/// without duplicating `SafetyFilter` (since `UsbOutputManager`'s `FrameSession`
/// already runs `SafetyFilter`).
pub struct SharedLaserCubeUsbOutput {
    id: String,
    manager: Arc<Mutex<UsbOutputManager>>,
    safety: SharedSafety,
    faulted: bool,
    hard_cuts: u64,
    chunks_sent: u64,
    lit_chunks_sent: u64,
    last_peak_intensity: u16,
    plane: BlackoutPlane,
}

impl SharedLaserCubeUsbOutput {
    pub fn new(
        id: impl Into<String>,
        manager: Arc<Mutex<UsbOutputManager>>,
        safety: SharedSafety,
        plane: BlackoutPlane,
    ) -> Self {
        Self {
            id: id.into(),
            manager,
            safety,
            faulted: false,
            hard_cuts: 0,
            chunks_sent: 0,
            lit_chunks_sent: 0,
            last_peak_intensity: 0,
            plane,
        }
    }
}

impl DacOutput for SharedLaserCubeUsbOutput {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> DacOutputKind {
        DacOutputKind::LaserCubeUsb
    }

    fn status(&self) -> DacOutputStatus {
        let st = self.manager.lock().unwrap().status();
        DacOutputStatus {
            id: self.id.clone(),
            kind: DacOutputKind::LaserCubeUsb,
            connected: st.connected,
            armed: st.connected && !self.faulted && self.safety.is_laser_on() && !self.plane.is_blacked_out(),
            faulted: self.faulted,
            hard_cuts: self.hard_cuts,
            chunks_sent: self.chunks_sent,
            lit_chunks_sent: self.lit_chunks_sent,
            last_peak_intensity: self.last_peak_intensity,
            last_error: st.last_error,
        }
    }

    fn arm(&mut self) -> Result<(), String> {
        if self.plane.is_blacked_out() {
            return Err("blackout plane is active".to_string());
        }
        if self.faulted {
            return Err(format!("DAC '{}' is faulted", self.id));
        }
        // `AppState::laser_on_by` already armed `UsbOutputManager` synchronously
        // before transitioning to `LaserOn`; avoid sending a duplicate SET_OUTPUT(1).
        if self.safety.is_laser_on() {
            return Ok(());
        }
        self.manager.lock().unwrap().arm()
    }

    fn disarm(&mut self) {
        self.last_peak_intensity = 0;
        self.manager.lock().unwrap().send_frame(Vec::new());
    }

    fn hard_cut(&mut self) -> Result<(), String> {
        self.last_peak_intensity = 0;
        self.manager.lock().unwrap().disarm();
        self.hard_cuts += 1;
        Ok(())
    }

    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String> {
        self.chunks_sent += 1;
        let mgr = self.manager.lock().unwrap();
        if !mgr.status().connected {
            self.last_peak_intensity = 0;
            return Ok(());
        }
        if self.plane.is_blacked_out() || !self.safety.is_laser_on() {
            self.last_peak_intensity = 0;
            mgr.send_frame(Vec::new());
            return Ok(());
        }
        let peak = points
            .iter()
            .filter(|p| p.r > 0 || p.g > 0 || p.b > 0)
            .map(|p| p.intensity)
            .max()
            .unwrap_or(0);
        self.last_peak_intensity = peak;
        if peak > 0 {
            self.lit_chunks_sent += 1;
        }
        mgr.send_frame(points.to_vec());
        Ok(())
    }

    fn set_pps(&mut self, pps: u32) -> u32 {
        self.manager.lock().unwrap().set_pps(pps)
    }

    fn clear_fault(&mut self) {
        // Flag only: no USB traffic, and the manager's `last_error` stays.
        self.faulted = false;
    }
}

/// Fault-injection controls for a `SimulatorDac` (used in multi-DAC tests).
#[derive(Clone, Default)]
pub struct SimDacFaults {
    inner: Arc<Mutex<SimDacFaultInner>>,
}

#[derive(Default)]
struct SimDacFaultInner {
    stall_ms: u64,
    arm_stall_ms: u64,
    drop_next: bool,
    fail_hard_cut: bool,
    connected: bool,
    events: Vec<String>,
}

impl SimDacFaults {
    pub fn connected() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SimDacFaultInner {
                stall_ms: 0,
                arm_stall_ms: 0,
                drop_next: false,
                fail_hard_cut: false,
                connected: true,
                events: Vec::new(),
            })),
        }
    }

    pub fn set_stall_ms(&self, ms: u64) {
        self.inner.lock().unwrap().stall_ms = ms;
    }

    /// Make every `arm()` block this long first (a network DAC stuck in its
    /// handshake). 0 turns it off.
    pub fn set_arm_stall_ms(&self, ms: u64) {
        self.inner.lock().unwrap().arm_stall_ms = ms;
    }

    pub fn trigger_drop(&self) {
        self.inner.lock().unwrap().drop_next = true;
    }

    pub fn set_fail_hard_cut(&self, fail: bool) {
        self.inner.lock().unwrap().fail_hard_cut = fail;
    }

    pub fn events(&self) -> Vec<String> {
        self.inner.lock().unwrap().events.clone()
    }

    /// Simulates the physical/network DAC returning after a drop.
    /// Does NOT re-arm the DAC!
    pub fn simulate_return(&self) {
        let mut g = self.inner.lock().unwrap();
        g.drop_next = false;
        g.connected = true;
    }
}

/// In-memory simulator DAC implementing `DacOutput` with fault injection.
pub struct SimulatorDac {
    id: String,
    plane: BlackoutPlane,
    faults: SimDacFaults,
    armed: bool,
    faulted: bool,
    hard_cuts: u64,
    pps: u32,
    chunks_sent: u64,
    lit_chunks_sent: u64,
    last_peak_intensity: u16,
    last_error: Option<String>,
}

impl SimulatorDac {
    pub fn new(id: impl Into<String>, plane: BlackoutPlane, faults: SimDacFaults) -> Self {
        Self {
            id: id.into(),
            plane,
            faults,
            armed: false,
            faulted: false,
            hard_cuts: 0,
            pps: 25_000,
            chunks_sent: 0,
            lit_chunks_sent: 0,
            last_peak_intensity: 0,
            last_error: None,
        }
    }
}

impl DacOutput for SimulatorDac {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> DacOutputKind {
        DacOutputKind::Simulator
    }

    fn status(&self) -> DacOutputStatus {
        let connected = self.faults.inner.lock().unwrap().connected;
        DacOutputStatus {
            id: self.id.clone(),
            kind: DacOutputKind::Simulator,
            connected,
            armed: self.armed && connected && !self.faulted && !self.plane.is_blacked_out(),
            faulted: self.faulted,
            hard_cuts: self.hard_cuts,
            chunks_sent: self.chunks_sent,
            lit_chunks_sent: self.lit_chunks_sent,
            last_peak_intensity: self.last_peak_intensity,
            last_error: self.last_error.clone(),
        }
    }

    fn arm(&mut self) -> Result<(), String> {
        let arm_stall_ms = self.faults.inner.lock().unwrap().arm_stall_ms;
        if arm_stall_ms > 0 {
            std::thread::sleep(Duration::from_millis(arm_stall_ms));
        }
        if self.plane.is_blacked_out() {
            self.armed = false;
            return Err("blackout plane is active".to_string());
        }
        if self.faulted {
            self.armed = false;
            return Err(format!("DAC '{}' is faulted", self.id));
        }
        let mut g = self.faults.inner.lock().unwrap();
        if !g.connected {
            self.armed = false;
            return Err(format!("DAC '{}' is disconnected", self.id));
        }
        self.armed = true;
        self.last_error = None;
        g.events.push("arm".to_string());
        Ok(())
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.last_peak_intensity = 0;
        self.faults.inner.lock().unwrap().events.push("disarm".to_string());
    }

    fn hard_cut(&mut self) -> Result<(), String> {
        self.armed = false;
        self.last_peak_intensity = 0;
        let mut g = self.faults.inner.lock().unwrap();
        if g.fail_hard_cut {
            self.faulted = true;
            let msg = format!("DAC '{}' hard cut failed", self.id);
            self.last_error = Some(msg.clone());
            g.events.push("hard_cut_err".to_string());
            return Err(msg);
        }
        self.hard_cuts += 1;
        g.events.push("hard_cut_ok".to_string());
        Ok(())
    }

    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String> {
        // T147: the blackout epoch when this write starts. A blackout that
        // lands while the write is stalled must blank it even if the plane has
        // been cleared again (LASER ON) by the time the write completes.
        let epoch = self.plane.epoch();
        let (stall_ms, drop_now, connected) = {
            let mut g = self.faults.inner.lock().unwrap();
            let d = g.drop_next;
            if d {
                g.drop_next = false;
                g.connected = false;
            }
            (g.stall_ms, d, g.connected)
        };

        if stall_ms > 0 {
            std::thread::sleep(Duration::from_millis(stall_ms));
        }
        if drop_now || !connected {
            self.armed = false;
            let msg = format!("DAC '{}' dropped mid-stream (auto-disarmed)", self.id);
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        self.chunks_sent += 1;
        // Re-check blackout plane right before emitting so a blackout tripped
        // during a stall still blanks this chunk, and leaves this DAC disarmed
        // until it is re-armed (T147).
        if self.plane.is_blacked_out() || self.plane.epoch() != epoch || !self.armed {
            self.armed = false;
            self.last_peak_intensity = 0;
            return Ok(());
        }
        let peak = points
            .iter()
            .filter(|p| p.r > 0 || p.g > 0 || p.b > 0)
            .map(|p| p.intensity)
            .max()
            .unwrap_or(0);
        self.last_peak_intensity = peak;
        if peak > 0 {
            self.lit_chunks_sent += 1;
        }
        Ok(())
    }

    fn set_pps(&mut self, pps: u32) -> u32 {
        self.pps = pps.clamp(1_000, 25_000);
        self.pps
    }

    fn clear_fault(&mut self) {
        self.faulted = false;
        self.last_error = None;
        self.faults.inner.lock().unwrap().events.push("clear_fault".to_string());
    }
}

enum DacCmd {
    /// `epoch`: the blackout epoch when the ARM was requested. A BLACKOUT
    /// that lands before the worker gets to it cancels it (T157).
    Arm { epoch: u64 },
    Blackout,
    /// T157: `faults` is how many faults the worker had raised when the clear
    /// was requested, so it never clears one the operator could not have seen.
    ClearFault { faults: u64, reply: SyncSender<Result<(), String>> },
    Frame(Arc<Vec<LaserPoint>>),
    SetPps(u32),
}

struct DacWorker {
    id: String,
    tx: Option<SyncSender<DacCmd>>,
    status: Arc<Mutex<DacOutputStatus>>,
    /// Faults this worker has raised (failed hard cuts), never reset. Bumped
    /// under the `status` lock together with the status that shows the fault.
    faults: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

/// T157: why `DacRouter::clear_fault` did not clear a fault.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClearFaultError {
    /// No DAC with that id, or no multi-DAC router (HTTP 404).
    UnknownDac(String),
    /// Not now: the output or the DAC is ARMED / LASER ON, its worker is busy
    /// or gone, or it faulted again after the request (HTTP 409). The fault
    /// stays.
    Refused(String),
}

impl std::fmt::Display for ClearFaultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownDac(e) | Self::Refused(e) => f.write_str(e),
        }
    }
}

/// T157: what a Clear Fault did. None of these arms the DAC.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ClearFaultOutcome {
    /// Fault flag and reason cleared; the DAC stays disarmed.
    Cleared,
    /// The DAC was not faulted; nothing changed.
    NotFaulted,
    /// Queued behind a DAC still busy after the wait (stuck in a write);
    /// `statuses()` shows the result when it lands.
    Requested,
}

/// T157: a Clear Fault handed to one DAC's worker. Getting one never waits;
/// `wait` does, so call it only after releasing the `multi_dac` lock.
#[must_use]
pub struct ClearFaultTicket(Option<mpsc::Receiver<Result<(), String>>>);

impl ClearFaultTicket {
    /// Wait up to `timeout` for the worker's answer.
    pub fn wait(self, timeout: Duration) -> Result<ClearFaultOutcome, ClearFaultError> {
        let Some(rx) = self.0 else {
            return Ok(ClearFaultOutcome::NotFaulted);
        };
        match rx.recv_timeout(timeout) {
            Ok(Ok(())) => Ok(ClearFaultOutcome::Cleared),
            Ok(Err(e)) => Err(ClearFaultError::Refused(e)),
            Err(RecvTimeoutError::Timeout) => Ok(ClearFaultOutcome::Requested),
            Err(RecvTimeoutError::Disconnected) => {
                Err(ClearFaultError::Refused("DAC worker shut down; nothing cleared".to_string()))
            }
        }
    }
}

/// A worker's status as published: a worker-level fault always shows as
/// faulted and disarmed.
fn worker_status(dac: &dyn DacOutput, worker_faulted: bool) -> DacOutputStatus {
    let mut st = dac.status();
    if worker_faulted {
        st.faulted = true;
        st.armed = false;
    }
    st
}

/// Multi-DAC router with isolated per-DAC worker threads and one shared
/// lock-free `BlackoutPlane`.
pub struct DacRouter {
    plane: BlackoutPlane,
    workers: Vec<DacWorker>,
}

impl DacRouter {
    pub fn new(plane: BlackoutPlane) -> Self {
        Self {
            plane,
            workers: Vec::new(),
        }
    }

    pub fn plane(&self) -> &BlackoutPlane {
        &self.plane
    }

    /// Add a DAC on its own isolated worker thread (no per-DAC `SafetyFilter`).
    pub fn add_dac(&mut self, dac: Box<dyn DacOutput>) {
        self.add_dac_inner(dac, None);
    }

    /// Add a DAC on its own isolated worker thread with a dedicated per-DAC
    /// `SafetyFilter` enforcing dimmer, DMX/MIDI/audio gains, keep-in zone,
    /// keep-out masks, and dwell guard before `dac.send_frame()`.
    pub fn add_dac_with_safety(&mut self, dac: Box<dyn DacOutput>, safety: SharedSafety) {
        self.add_dac_inner(dac, Some(SafetyFilter::new(safety)));
    }

    fn add_dac_inner(&mut self, mut dac: Box<dyn DacOutput>, mut filter: Option<SafetyFilter>) {
        let id = dac.id().to_string();
        let status = Arc::new(Mutex::new(dac.status()));
        let status_bg = status.clone();
        let faults = Arc::new(AtomicU64::new(0));
        let faults_bg = faults.clone();
        let plane_bg = self.plane.clone();
        // Read before the thread starts, so a BLACKOUT that lands before the
        // worker first runs is still applied to this DAC (T157).
        let start_epoch = self.plane.epoch();
        let (tx, rx) = mpsc::sync_channel::<DacCmd>(4);

        let handle = std::thread::spawn(move || {
            let mut pps = 25_000u32;
            let mut last_blackout_epoch = start_epoch;
            let mut worker_faulted = false;

            let apply_blackout = |dac: &mut Box<dyn DacOutput>,
                                  status_bg: &Arc<Mutex<DacOutputStatus>>,
                                  worker_faulted: &mut bool| {
                // Stage 1: software disarm (zero colour, no new lit frames).
                dac.disarm();
                // Stage 2: device-level hard cut so light already queued on the
                // DAC stops too (T133 / T118).
                let cut_res = dac.hard_cut();
                let mut st = dac.status();
                st.armed = false;
                // Count the fault and publish it under one lock, so a Clear
                // Fault never sees the new count with the old status (T157).
                let mut published = status_bg.lock().unwrap();
                if let Err(err) = cut_res {
                    *worker_faulted = true;
                    faults_bg.fetch_add(1, Ordering::SeqCst);
                    st.faulted = true;
                    st.last_error = Some(err);
                } else if *worker_faulted {
                    st.faulted = true;
                }
                *published = st;
            };

            while let Ok(cmd) = rx.recv() {
                let current_epoch = plane_bg.epoch();
                if current_epoch != last_blackout_epoch {
                    last_blackout_epoch = current_epoch;
                    apply_blackout(&mut dac, &status_bg, &mut worker_faulted);
                }

                match cmd {
                    DacCmd::Arm { epoch } => {
                        // Nobody waits for this result (T147 / T157): the
                        // published status reports it.
                        let res = if worker_faulted {
                            Err(format!("DAC '{}' is faulted; stays disarmed", dac.id()))
                        } else if plane_bg.epoch() != epoch {
                            Err(format!(
                                "DAC '{}': a BLACKOUT landed after this ARM was requested; stays disarmed",
                                dac.id()
                            ))
                        } else {
                            dac.arm()
                        };
                        if let Err(e) = res {
                            log::info!("ARM not applied: {e}");
                        }
                        *status_bg.lock().unwrap() = worker_status(dac.as_ref(), worker_faulted);
                    }
                    DacCmd::ClearFault { faults: seen, reply } => {
                        // T157: never arms and never sends a frame. Helios may
                        // reopen USB and send STOP + shutter closed. If the DAC
                        // is still faulted afterwards, the clear failed.
                        let res = if faults_bg.load(Ordering::SeqCst) != seen {
                            Err(format!(
                                "DAC '{}' faulted again after this clear was requested; still faulted, check it and clear again",
                                dac.id()
                            ))
                        } else if dac.status().armed {
                            Err(format!("DAC '{}' is armed; BLACKOUT first", dac.id()))
                        } else {
                            dac.clear_fault();
                            let st = dac.status();
                            if st.faulted {
                                worker_faulted = true;
                                Err(st.last_error.unwrap_or_else(|| {
                                    format!("DAC '{}' stayed faulted after clear", dac.id())
                                }))
                            } else {
                                worker_faulted = false;
                                Ok(())
                            }
                        };
                        *status_bg.lock().unwrap() = worker_status(dac.as_ref(), worker_faulted);
                        let _ = reply.send(res);
                    }
                    DacCmd::Blackout => {
                        // Already executed above when plane epoch advanced.
                    }
                    DacCmd::Frame(pts) => {
                        let res = if let Some(ref mut f) = filter {
                            let mut filtered = (*pts).clone();
                            f.apply(&mut filtered, pps);
                            dac.send_frame(&filtered)
                        } else {
                            dac.send_frame(&pts)
                        };
                        if res.is_err() {
                            dac.disarm();
                        }
                        let mut st = dac.status();
                        if worker_faulted {
                            st.faulted = true;
                            st.armed = false;
                        }
                        *status_bg.lock().unwrap() = st;
                    }
                    DacCmd::SetPps(next_pps) => {
                        pps = dac.set_pps(next_pps);
                        let mut st = dac.status();
                        if worker_faulted {
                            st.faulted = true;
                            st.armed = false;
                        }
                        *status_bg.lock().unwrap() = st;
                    }
                }
            }
            if plane_bg.epoch() != last_blackout_epoch {
                apply_blackout(&mut dac, &status_bg, &mut worker_faulted);
            } else {
                dac.disarm();
                let mut st = dac.status();
                if worker_faulted {
                    st.faulted = true;
                    st.armed = false;
                }
                *status_bg.lock().unwrap() = st;
            }
        });

        self.workers.push(DacWorker {
            id,
            tx: Some(tx),
            status,
            faults,
            handle: Some(handle),
        });
    }

    /// Arm every connected DAC (only after explicit operator LASER ON).
    ///
    /// Never waits on a worker (T147): the arm is queued ahead of the next
    /// frame on every DAC, so a DAC stuck in a write or a slow arm can't hold
    /// up LASER ON, or the caller's `multi_dac` lock and with it the feeder,
    /// for the others. A DAC whose queue is full because it is stuck misses
    /// this arm and stays disarmed until it is re-armed. A queued arm that a
    /// BLACKOUT overtakes is dropped (T157).
    pub fn arm_all(&self) {
        let epoch = self.plane.epoch();
        for w in &self.workers {
            if let Some(tx) = &w.tx {
                let _ = tx.try_send(DacCmd::Arm { epoch });
            }
        }
    }

    /// Global E-stop / blackout fan-out: trips the lock-free `BlackoutPlane`
    /// first (takes effect on the very next chunk for every DAC), then sends
    /// non-blocking `Blackout` (software disarm followed by device `hard_cut`)
    /// to every worker so a stalled DAC never blocks others.
    pub fn blackout_all(&self) {
        self.plane.trip();
        for w in &self.workers {
            if let Some(tx) = &w.tx {
                let _ = tx.try_send(DacCmd::Blackout);
            }
        }
    }

    /// Request an ARM of one DAC by id (an explicit operator re-arm).
    ///
    /// T157: never waits on the worker, the same rule as `arm_all` (T147), so
    /// a DAC stuck in a write or a slow arm can't hold the caller's
    /// `multi_dac` lock, and with it the feeder, for the other DACs.
    ///
    /// `Ok(())` means *requested*: the ARM is queued ahead of the DAC's next
    /// frame, and `statuses()` reports the outcome (`armed`). It is refused at
    /// once if the DAC is unknown, faulted (T133: Clear Fault first), the
    /// blackout plane is tripped, or its queue is full (stuck in a write; it
    /// stays disarmed, try again). A BLACKOUT that lands before the worker
    /// gets to the ARM cancels it.
    ///
    /// This replaced a 1 s wait for the result. "Requested" is the safer of
    /// the two options: a timed-out wait reported failure while the ARM stayed
    /// queued and could still arm the DAC later, and any wait under the lock
    /// stalled every DAC.
    pub fn arm_dac(&self, id: &str) -> Result<(), String> {
        let Some(w) = self.workers.iter().find(|w| w.id == id) else {
            return Err(format!("unknown DAC '{id}'"));
        };
        let Some(tx) = &w.tx else {
            return Err(format!("DAC '{id}' worker shut down"));
        };
        if w.status.lock().unwrap().faulted {
            return Err(format!("DAC '{id}' is faulted; stays disarmed (Clear Fault while DISARMED first)"));
        }
        if self.plane.is_blacked_out() {
            return Err(format!("DAC '{id}': blackout plane is active"));
        }
        tx.try_send(DacCmd::Arm { epoch: self.plane.epoch() }).map_err(|e| match e {
            TrySendError::Full(_) => format!("DAC '{id}' is busy (stuck in a write); not armed, try again"),
            TrySendError::Disconnected(_) => format!("DAC '{id}' worker shut down"),
        })
    }

    /// T157: request a Clear Fault on one DAC by id. Never waits: the returned
    /// ticket's `wait` does, so call it after releasing the `multi_dac` lock.
    ///
    /// Refused while the DAC is armed (the engine-level DISARMED check is the
    /// caller's, see `AppState::clear_dac_fault_by`) or while its queue is
    /// full. A DAC that is not faulted gets nothing queued. The worker clears
    /// the fault flag and reason only if no new fault came in since this
    /// request; it never arms the DAC or sends it a frame.
    pub fn clear_fault(&self, id: &str) -> Result<ClearFaultTicket, ClearFaultError> {
        let Some(w) = self.workers.iter().find(|w| w.id == id) else {
            return Err(ClearFaultError::UnknownDac(format!("unknown DAC '{id}'")));
        };
        // Status and fault count read under one lock (see `apply_blackout`).
        let (st, faults) = {
            let st = w.status.lock().unwrap();
            (st.clone(), w.faults.load(Ordering::SeqCst))
        };
        if st.armed && !self.plane.is_blacked_out() {
            return Err(ClearFaultError::Refused(format!("DAC '{id}' is armed; BLACKOUT first")));
        }
        if !st.faulted {
            return Ok(ClearFaultTicket(None));
        }
        let Some(tx) = &w.tx else {
            return Err(ClearFaultError::Refused(format!("DAC '{id}' worker shut down")));
        };
        let (reply, rx) = mpsc::sync_channel(1);
        tx.try_send(DacCmd::ClearFault { faults, reply }).map_err(|e| {
            ClearFaultError::Refused(match e {
                TrySendError::Full(_) => format!("DAC '{id}' is busy (stuck in a write); still faulted, try again"),
                TrySendError::Disconnected(_) => format!("DAC '{id}' worker shut down"),
            })
        })?;
        Ok(ClearFaultTicket(Some(rx)))
    }

    /// Fan out a frame to every DAC without blocking on any stalled worker.
    pub fn send_frame_all(&self, points: Arc<Vec<LaserPoint>>) {
        for w in &self.workers {
            if let Some(tx) = &w.tx {
                match tx.try_send(DacCmd::Frame(points.clone())) {
                    Ok(()) | Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {}
                }
            }
        }
    }

    pub fn set_pps_all(&self, pps: u32) {
        for w in &self.workers {
            if let Some(tx) = &w.tx {
                let _ = tx.try_send(DacCmd::SetPps(pps));
            }
        }
    }

    pub fn statuses(&self) -> Vec<DacOutputStatus> {
        self.workers
            .iter()
            .map(|w| {
                let mut st = w.status.lock().unwrap().clone();
                if self.plane.is_blacked_out() {
                    st.armed = false;
                }
                st
            })
            .collect()
    }
}

impl Drop for DacRouter {
    fn drop(&mut self) {
        self.plane.trip();
        // Drop every channel sender first so workers exit even if their queue was full.
        for w in &mut self.workers {
            w.tx.take();
        }
        for w in &mut self.workers {
            if let Some(h) = w.handle.take() {
                let _ = h.join();
            }
        }
    }
}
