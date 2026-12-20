//! Live USB output manager backed by `laser-dac-rs` `FrameSession` and a
//! verified LaserCube USB backend.
//!
//! Safety invariants:
//! - Only active when `--allow-usb` is explicitly passed.
//! - Uses `VerifiedLaserCubeBackend` instead of `laser-dac`'s stock
//!   `LaserCubeUsbBackend`, because stock `connect()` briefly sends
//!   `SET_OUTPUT(1)` before `FrameSession` sends `SET_OUTPUT(0)` and never
//!   reads `CMD_GET_OUTPUT` (`0x81`) back.
//! - On connect: opens `Stream::open(device)` (never sends `SET_OUTPUT(1)`),
//!   sends `SET_OUTPUT(0)` (`0x80 0x00`), reads `CMD_GET_OUTPUT` (`0x81`) back
//!   over the same owned Interface 0 handle, and refuses to continue unless
//!   the device reports `0`.
//! - On every disarm (`set_shutter(false)`): sends `SET_OUTPUT(0)` and reads
//!   `CMD_GET_OUTPUT` (`0x81`) back; any mismatch or read error immediately
//!   disarms `SharedSafety`, disconnects the USB handle, and surfaces an error.
//! - Never sends `SET_OUTPUT(1)` unless `SharedSafety` is armed.
//! - Attaches `SafetyFilter` directly to `FrameSessionConfig::with_output_filter`.
//! - Always starts DISARMED (`IdlePolicy::Blank`, 2 ms startup blanking).
//! - On USB unplug, write timeout, or read-back fault: immediately disarms
//!   `SharedSafety` and disconnects cleanly. Then (T47, ON by default, see
//!   `reconnect.rs`) the feeder retries this same verified connect with
//!   backoff: SET_OUTPUT(0) + `0x81` check, always DISARMED, never
//!   SET_OUTPUT(1). After 3 automatic reconnects in 10 minutes it stops and
//!   the operator reconnects by hand.
//! - Every USB data transfer is bounded (T159, [`data_write_timeout`]; stock
//!   `laser-dac` 0.14.2 waits forever, see `vendor/laser-dac/PATCHES.md`). A
//!   cube that stops accepting data is a write-timeout fault: DISARMED first,
//!   counted in `usb_drops`, then `SET_OUTPUT(0)`, ring clear and a `0x81`
//!   read-back before the handle is dropped.
//! - Keep-alive (T155, [`USB_KEEPALIVE_INTERVAL`]): while a session is open,
//!   the safety state is DISARMED and nothing has used the link for 2 s, a
//!   separate thread reads the cube's status through the same read-only
//!   status path the live monitor uses. It never sends `SET_OUTPUT`, samples
//!   or any other command, never waits on the session (it only `try_lock`s
//!   the link), never changes output or safety state, and a failed read only
//!   sets `last_usb_error`. No read starts while ARMED or LASER ON, or while
//!   the session has the cube's output enabled, so one can never be in
//!   flight when a disarm's `SET_OUTPUT(0)` needs the link.

use crate::live::{CubeStatus, LiveRecorder, SharedLive};
use crate::safety::{OutputState, SafetyFilter, SharedSafety};
use laser_dac::buffer_estimate::{BufferEstimator, SoftwareDecayEstimator};
use laser_dac::protocols::lasercube_usb::protocol::{
    CMD_CLEAR_RINGBUFFER, CMD_GET_OUTPUT, CMD_SET_OUTPUT, CONTROL_INTERFACE, CONTROL_PACKET_SIZE,
    CONTROL_TIMEOUT, ENDPOINT_CONTROL_IN, ENDPOINT_CONTROL_OUT,
};
use laser_dac::protocols::lasercube_usb::{
    default_capabilities, get_serial_number, rusb, DacController, Error as UsbError,
    Sample as LaserCubeUsbSample, Stream as LaserCubeStream,
};
use laser_dac::protocols::usb_transfer::UsbEndpoints;
use laser_dac::{
    BackendKind, Dac, DacBackend, DacCapabilities, DacInfo, DacType, Error as DacError,
    FifoBackend, Frame, FrameSession, FrameSessionConfig, IdlePolicy, LaserPoint,
    Result as DacResult, WriteOutcome,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Serialize)]
pub struct UsbStatusSnapshot {
    pub allowed: bool,
    pub connected: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub hardware_max_pps: Option<u32>,
    pub last_error: Option<String>,
}

/// Transport error classified into fatal (disconnect) vs. transient.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransportError {
    Fatal(String),
    Transient(String),
    /// Fatal, but the cube is probably still on the bus: a bounded USB write
    /// timed out (it stopped accepting data, T159). Handled like `Fatal`, and
    /// the backend also tries `SET_OUTPUT(0)`, a ring clear and a `0x81`
    /// read-back before it drops the handle.
    Stalled(String),
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TransportError::Fatal(msg)
            | TransportError::Transient(msg)
            | TransportError::Stalled(msg) => write!(f, "{msg}"),
        }
    }
}

/// Floor of the bound on one USB bulk data transfer (T159), and the bound
/// itself at normal rates: 500 ms at 25 kpps is 15x the longest legitimate
/// backpressure block there (ring + packet = 832 samples, 33 ms). Value from
/// LASERBOT's T160 note (`docs/research/gen1-host-stop-midstream-and-write-timeout.md`);
/// revisit after its `lit-stop` bench test on the real cube. Do not go below
/// about 250 ms: a false timeout is a show drop (auto-reconnect brings the link
/// back DISARMED, D3/T47, but the operator must ARM and LASER ON again).
pub const USB_DATA_WRITE_TIMEOUT: Duration = Duration::from_millis(500);

/// Margin on the longest legitimate block, `(ring + packet) / rate`, so low
/// rates never time out (T160: 4x, so 3.33 s at the 1 kpps floor, where a
/// fixed 500 ms would fault on every full-ring wait of up to 832 ms).
pub const USB_DATA_WRITE_DRAIN_FACTOR: f64 = 4.0;

/// Ring size assumed when the cube reports 0 (as upstream `laser-dac` PR #50):
/// over 5x the 768 the Gen 1 reports, so an unknown ring errs long.
const FALLBACK_RING_CAPACITY: u32 = 4096;

/// Bound on one USB data transfer of `transfer_samples` samples while samples
/// queued at `slowest_rate` (points/s) may still be in a ring of
/// `ring_capacity`: `max(USB_DATA_WRITE_TIMEOUT, 4 x (ring + transfer) / rate)`.
/// A transfer can be refused until the ring ahead of it has drained.
pub fn data_write_timeout(ring_capacity: u32, transfer_samples: usize, slowest_rate: u32) -> Duration {
    let ring = if ring_capacity == 0 { FALLBACK_RING_CAPACITY } else { ring_capacity };
    let longest_block = (ring as f64 + transfer_samples as f64) / slowest_rate.max(1) as f64;
    USB_DATA_WRITE_TIMEOUT.max(Duration::from_secs_f64(USB_DATA_WRITE_DRAIN_FACTOR * longest_block))
}

/// The slowest DAC rate any sample still in the cube's ring was queued at
/// (upstream PR #50's `slowest_rate_in_ring`): the ring drains at that rate,
/// so it sets the bound. Recomputed on every write, so a rate change applies
/// at once; only a ring clear (every ARM does one) forgets a slower rate.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DataWriteBound {
    /// 0 = unknown.
    slowest_rate_in_ring: u32,
}

impl DataWriteBound {
    /// A ring that may hold samples queued at `current_rate` (0 = unknown).
    pub fn new(current_rate: u32) -> Self {
        Self { slowest_rate_in_ring: current_rate }
    }

    /// Bound for each transfer of a write at `rate`; `rate` counts as queued
    /// from here on.
    pub fn for_write(&mut self, ring_capacity: u32, transfer_samples: usize, rate: u32) -> Duration {
        self.slowest_rate_in_ring = match (self.slowest_rate_in_ring, rate) {
            (0, r) => r,
            (s, 0) => s,
            (s, r) => s.min(r),
        };
        data_write_timeout(ring_capacity, transfer_samples, self.slowest_rate_in_ring)
    }

    /// The ring was cleared: it is empty, so only rates written from now on
    /// count (every write programs its rate before sending samples).
    pub fn ring_cleared(&mut self) {
        self.slowest_rate_in_ring = 0;
    }
}

/// Abstraction over a LaserCube USB control + data stream so connect/disarm
/// `SET_OUTPUT(0)` + `0x81` read-back verification can be unit-tested without
/// physical hardware.
pub trait LaserCubeTransport: Send {
    fn max_dac_rate(&self) -> u32;
    fn enable_output(&mut self) -> Result<(), TransportError>;
    fn disable_output(&mut self) -> Result<(), TransportError>;
    /// Reads `CMD_GET_OUTPUT` (`0x81`) live from the hardware over Interface 0.
    fn read_output_enabled(&mut self) -> Result<bool, TransportError>;
    fn write_frame(
        &mut self,
        samples: &[LaserCubeUsbSample],
        pps: u32,
    ) -> Result<u32, TransportError>;
    fn clear_ringbuffer(&mut self) -> Result<(), TransportError>;
    fn stop(&mut self) -> Result<(), TransportError>;
    /// Live monitor: read-only status read-back (output flag, DAC rate, ring
    /// buffer, DAC range, firmware). Must never change output.
    fn read_status(&mut self) -> Result<CubeStatus, TransportError>;
}

/// Production transport wrapping `laser-dac`'s `Stream<rusb::DeviceHandle<Context>>`.
///
/// Owns Interface 0 & Interface 1 exclusively so `disable_output()` (`0x80 0x00`)
/// and `refresh_device_info()` (which reads `CMD_GET_OUTPUT` `0x81`) execute on
/// the same USB handle with no dual-handle contention on Windows/libusbK or macOS.
struct RealLaserCubeTransport {
    stream: LaserCubeStream<rusb::DeviceHandle<rusb::Context>>,
    /// USB listen mode: last time the cube's status was read back and logged.
    last_diag: Option<std::time::Instant>,
    frames: u64,
    samples: u64,
    /// Last live-monitor status read-back, reused by the listen log when fresh
    /// so the cube is not polled twice for the same information.
    last_status: Option<(Instant, Result<CubeStatus, String>)>,
    /// T159: per-transfer data-write bound, set on the stream before each write.
    bound: DataWriteBound,
}

impl RealLaserCubeTransport {
    fn open(device: rusb::Device<rusb::Context>) -> Result<Self, TransportError> {
        let mut stream = LaserCubeStream::open(device).map_err(classify_usb_error)?;
        // Never leave laser-dac's default (wait forever) in place, even before
        // the first write sets the real bound. Leftover samples may still be
        // queued at the cube's current rate.
        let info = stream.info();
        let mut bound = DataWriteBound::new(info.current_rate);
        let first = bound.for_write(
            info.ringbuffer_capacity,
            info.bulk_packet_sample_count as usize,
            info.current_rate,
        );
        stream.set_data_timeout(first);
        Ok(Self { stream, last_diag: None, frames: 0, samples: 0, last_status: None, bound })
    }

    /// USB listen mode: about once a second while streaming, read back what the cube reports
    /// (output flag, DAC rate, ring-buffer fill, DAC value range) and summarise the samples we
    /// just sent (how many are lit, peak R/G/B bytes, first samples raw). Read-only; a failed
    /// read-back is logged and never affects output.
    fn listen(&mut self, samples: &[LaserCubeUsbSample], rate: u32) {
        let due = self
            .last_diag
            .is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(1000));
        if !due {
            return;
        }
        self.last_diag = Some(std::time::Instant::now());
        let lit = samples
            .iter()
            .filter(|s| s.red() > 0 || s.green() > 0 || s.blue() > 0)
            .count();
        let (mut r, mut g, mut b) = (0u8, 0u8, 0u8);
        for s in samples {
            r = r.max(s.red());
            g = g.max(s.green());
            b = b.max(s.blue());
        }
        let first: Vec<String> = samples
            .iter()
            .filter(|s| s.red() > 0 || s.green() > 0 || s.blue() > 0)
            .take(3)
            .map(|s| format!("{:02x?}", s.to_bytes()))
            .collect();
        let status = match &self.last_status {
            Some((at, st)) if at.elapsed() < Duration::from_millis(600) => st.clone(),
            _ => self.query_status(),
        };
        let dev = match status {
            Ok(i) => format!(
                "cube: output={} rate={} ring_free={}/{} dac_value={}..{} fw={}",
                i.output_enabled,
                i.dac_rate,
                i.ring_free,
                i.ring_capacity,
                i.min_dac_value,
                i.max_dac_value,
                i.firmware
            ),
            Err(e) => format!("cube read-back failed: {e}"),
        };
        log::info!(
            "USB LISTEN frames={} samples={} last_frame={} lit={} peak_rgb=({r},{g},{b}) pps={rate} | {dev} | first_lit_raw={}",
            self.frames,
            self.samples,
            samples.len(),
            lit,
            if first.is_empty() { "none".to_string() } else { first.join(" ") }
        );
    }
}

impl RealLaserCubeTransport {
    /// Read-only: `refresh_device_info` issues only GET control transfers.
    fn query_status(&mut self) -> Result<CubeStatus, String> {
        let result = match self.stream.refresh_device_info() {
            Ok(()) => {
                let i = self.stream.info();
                Ok(CubeStatus {
                    output_enabled: i.output_enabled,
                    dac_rate: i.current_rate,
                    ring_free: i.ringbuffer_free_space,
                    ring_capacity: i.ringbuffer_capacity,
                    min_dac_value: i.min_dac_value,
                    max_dac_value: i.max_dac_value,
                    firmware: format!(
                        "{}.{}",
                        i.firmware_version.major, i.firmware_version.minor
                    ),
                })
            }
            Err(e) => Err(e.to_string()),
        };
        self.last_status = Some((Instant::now(), result.clone()));
        result
    }
}

fn classify_usb_error(err: UsbError) -> TransportError {
    match err {
        UsbError::Usb(
            rusb::Error::NoDevice | rusb::Error::Io | rusb::Error::Pipe | rusb::Error::Other,
        )
        | UsbError::DeviceNotOpened => TransportError::Fatal(format!("USB device error: {err}")),
        other => TransportError::Transient(format!("USB error: {other}")),
    }
}

/// A timed-out transfer (or, with the T159 patch, a partly accepted one) is a
/// stalled cube, not a pulled cable.
fn classify_write_error(err: UsbError) -> TransportError {
    match err {
        UsbError::Usb(rusb::Error::Timeout) => {
            TransportError::Stalled("LaserCube USB write timeout (device stalled)".to_string())
        }
        other => classify_usb_error(other),
    }
}

impl LaserCubeTransport for RealLaserCubeTransport {
    fn max_dac_rate(&self) -> u32 {
        self.stream.info().max_dac_rate
    }

    fn enable_output(&mut self) -> Result<(), TransportError> {
        self.stream.enable_output().map_err(classify_usb_error)
    }

    fn disable_output(&mut self) -> Result<(), TransportError> {
        self.stream.disable_output().map_err(classify_usb_error)
    }

    fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
        self.stream
            .refresh_device_info()
            .map_err(classify_usb_error)?;
        Ok(self.stream.info().output_enabled)
    }

    fn write_frame(
        &mut self,
        samples: &[LaserCubeUsbSample],
        pps: u32,
    ) -> Result<u32, TransportError> {
        // T159: bound every bulk transfer of this write. laser-dac sends one
        // transfer per bulk packet (64 samples), or the whole write if the cube
        // reports no packet size.
        let info = self.stream.info();
        let transfer = match info.bulk_packet_sample_count {
            0 => samples.len(),
            n => n as usize,
        };
        let ring = info.ringbuffer_capacity;
        let timeout = self.bound.for_write(ring, transfer, self.stream.effective_rate(pps));
        self.stream.set_data_timeout(timeout);
        let rate = self
            .stream
            .write_frame(samples, pps)
            .map_err(classify_write_error)?;
        self.frames += 1;
        self.samples += samples.len() as u64;
        self.listen(samples, rate);
        Ok(rate)
    }

    fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
        self.stream.clear_ringbuffer().map_err(classify_usb_error)?;
        self.bound.ring_cleared();
        Ok(())
    }

    fn stop(&mut self) -> Result<(), TransportError> {
        self.stream.stop().map_err(classify_usb_error)?;
        self.bound.ring_cleared();
        Ok(())
    }

    fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
        self.query_status().map_err(TransportError::Transient)
    }
}

pub type TransportOpener =
    Box<dyn FnOnce() -> Result<Box<dyn LaserCubeTransport>, TransportError> + Send>;

/// T155: how long the USB link may sit unused while a session is open and
/// output is DISARMED before the keep-alive reads the cube's status. DISARMED
/// sends nothing, and Windows
/// selectively suspends an idle USB device after its idle timeout, 5 s by
/// default: the top cause of Gen 1 drops in LASERBOT's T153 field checklist
/// (`docs/research/gen1-usb-drops-field-checklist-d3.md`). T170
/// (`docs/research/windows-per-device-usb-selective-suspend.md`) found that a
/// read every 2 s keeps the cube awake (its `0x81` query starts with a bulk
/// OUT write, which resets the idle timer) with 3 s of margin. It does not
/// help while the server is stopped or disconnected.
pub const USB_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(2);

/// T155: name of the keep-alive thread (tests attribute transport calls by it).
pub const USB_KEEPALIVE_THREAD: &str = "usb-keepalive";

/// T155: while output is not DISARMED the keep-alive sends nothing and looks
/// again this often, so a link left idle while ARMED is read soon after
/// DISARMED rather than up to an interval later.
const KEEPALIVE_HELD_POLL: Duration = Duration::from_millis(100);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// T155: one open USB link, shared by the session thread, which owns the
/// transport and uses it through [`LinkedTransport`], and the keep-alive
/// thread, which only ever `try_lock`s it for one status read.
struct UsbLink {
    /// The cube's transport. `None` before the open and once the session has
    /// dropped it; a link is never reopened (each connect makes a new one).
    transport: Mutex<Option<Box<dyn LaserCubeTransport>>>,
    /// Start or end of the latest call on this link, failed or not, from
    /// either thread, or a keep-alive that found the link in use. The
    /// keep-alive waits until this is [`USB_KEEPALIVE_INTERVAL`] old.
    last_activity: Mutex<Instant>,
    /// End of the last successful transfer (open, command, read-back, data
    /// write or keep-alive read): `idle_ms_before_fault` (T159).
    last_ok: Mutex<Option<Instant>>,
    /// Set by the fault path before its safe-off and when the session drops
    /// the transport: the keep-alive stops for good.
    closing: AtomicBool,
    /// The session has sent `SET_OUTPUT(1)` (set before it goes out) and no
    /// `SET_OUTPUT(0)` has succeeded since. Changed only under the transport
    /// lock, so no keep-alive read is ever in flight once the session has
    /// enabled output, and none can delay the `SET_OUTPUT(0)` that ends it.
    cube_output_on: AtomicBool,
}

/// What one keep-alive step did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeepAliveStep {
    /// The link was used less than an interval ago: nothing sent.
    NotDue,
    /// Output is not DISARMED (the safety state, or the session has the
    /// cube's output enabled): nothing sent.
    NotDisarmed,
    /// The session holds the link right now (it is awake): nothing sent.
    Busy,
    /// The link is closed or closing: the keep-alive ends.
    Closed,
    /// One status read went out; `ok` is whether it succeeded.
    Read { ok: bool },
}

impl UsbLink {
    fn new() -> Self {
        Self {
            transport: Mutex::new(None),
            last_activity: Mutex::new(Instant::now()),
            last_ok: Mutex::new(None),
            closing: AtomicBool::new(false),
            cube_output_on: AtomicBool::new(false),
        }
    }

    /// The keep-alive may read: the safety state is DISARMED and the session
    /// has not left the cube's output enabled.
    fn disarmed(&self, safety: &SharedSafety) -> bool {
        safety.output_state() == OutputState::Disarmed && !self.cube_output_on.load(Ordering::SeqCst)
    }

    fn touch(&self) {
        let now = Instant::now();
        let mut at = lock(&self.last_activity);
        *at = (*at).max(now);
    }

    fn last_activity(&self) -> Instant {
        *lock(&self.last_activity)
    }

    fn mark_ok(&self) {
        *lock(&self.last_ok) = Some(Instant::now());
    }

    fn last_ok(&self) -> Option<Instant> {
        *lock(&self.last_ok)
    }

    /// One keep-alive step, the only USB traffic the keep-alive makes: one
    /// read-only status read ([`LaserCubeTransport::read_status`], the live
    /// monitor's read-back) once output is DISARMED and the link has been
    /// unused for `interval`. Never waits on the session, never sends any
    /// other command, and records the result in `live` before it releases
    /// the link, so a later session read-back always lands after it. A read
    /// already in flight when the state leaves DISARMED finishes; no new one
    /// starts until DISARMED again.
    fn keepalive_step(&self, live: &SharedLive, safety: &SharedSafety, interval: Duration) -> KeepAliveStep {
        if self.closing.load(Ordering::SeqCst) {
            return KeepAliveStep::Closed;
        }
        if !self.disarmed(safety) {
            return KeepAliveStep::NotDisarmed;
        }
        let mut slot = match self.transport.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(p)) => p.into_inner(),
            Err(TryLockError::WouldBlock) => {
                // A transfer is in flight: the cube is awake. Check again an
                // interval from now (its end also counts as activity).
                self.touch();
                return KeepAliveStep::Busy;
            }
        };
        if self.closing.load(Ordering::SeqCst) {
            return KeepAliveStep::Closed;
        }
        let Some(transport) = slot.as_deref_mut() else {
            return KeepAliveStep::Closed;
        };
        // Re-checked under the lock: the session may have just armed or used the link.
        if !self.disarmed(safety) {
            return KeepAliveStep::NotDisarmed;
        }
        if self.last_activity().elapsed() < interval {
            return KeepAliveStep::NotDue;
        }
        self.touch();
        let result = transport.read_status().map_err(|e| e.to_string());
        let ok = result.is_ok();
        if ok {
            self.mark_ok();
        }
        self.touch();
        live.record_keepalive(result);
        KeepAliveStep::Read { ok }
    }
}

/// The transport the backend holds: every call takes the link's lock for its
/// own duration and stamps the link's activity, so the keep-alive never runs
/// inside or within an interval of a session transfer. Dropping it (any
/// disconnect or fault) closes the link and drops the real transport on the
/// dropping thread, after any in-flight keep-alive read.
struct LinkedTransport {
    link: Arc<UsbLink>,
}

impl LinkedTransport {
    /// Put a freshly opened transport on `link`. Opening read the device info
    /// back over the control endpoint: a successful transfer.
    fn install(link: Arc<UsbLink>, transport: Box<dyn LaserCubeTransport>) -> Self {
        *lock(&link.transport) = Some(transport);
        link.mark_ok();
        link.touch();
        Self { link }
    }

    fn call<T>(
        &self,
        f: impl FnOnce(&mut dyn LaserCubeTransport) -> Result<T, TransportError>,
    ) -> Result<T, TransportError> {
        let mut slot = lock(&self.link.transport);
        self.link.touch();
        let result = match slot.as_deref_mut() {
            Some(transport) => f(transport),
            None => Err(TransportError::Fatal("LaserCube USB link is closed".to_string())),
        };
        if result.is_ok() {
            self.link.mark_ok();
        }
        self.link.touch();
        result
    }
}

impl LaserCubeTransport for LinkedTransport {
    fn max_dac_rate(&self) -> u32 {
        lock(&self.link.transport).as_ref().map_or(0, |t| t.max_dac_rate())
    }

    fn enable_output(&mut self) -> Result<(), TransportError> {
        self.call(|t| {
            // Before it goes out: if it fails, output may be on anyway.
            self.link.cube_output_on.store(true, Ordering::SeqCst);
            t.enable_output()
        })
    }

    fn disable_output(&mut self) -> Result<(), TransportError> {
        self.call(|t| {
            t.disable_output()?;
            self.link.cube_output_on.store(false, Ordering::SeqCst);
            Ok(())
        })
    }

    fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
        self.call(|t| t.read_output_enabled())
    }

    fn write_frame(
        &mut self,
        samples: &[LaserCubeUsbSample],
        pps: u32,
    ) -> Result<u32, TransportError> {
        self.call(|t| t.write_frame(samples, pps))
    }

    fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
        self.call(|t| t.clear_ringbuffer())
    }

    fn stop(&mut self) -> Result<(), TransportError> {
        self.call(|t| t.stop())
    }

    fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
        self.call(|t| t.read_status())
    }
}

impl Drop for LinkedTransport {
    fn drop(&mut self) {
        self.link.closing.store(true, Ordering::SeqCst);
        // Waits for an in-flight keep-alive read; the real transport (whose
        // own drop sends SET_OUTPUT(0) and releases the interfaces) is then
        // dropped here, on the session's thread, never on the keep-alive's.
        let transport = lock(&self.link.transport).take();
        drop(transport);
    }
}

/// T155: the keep-alive thread's loop. Sleeps until the link has been unused
/// for [`USB_KEEPALIVE_INTERVAL`] (and, while output is not DISARMED, polls
/// every [`KEEPALIVE_HELD_POLL`]), then takes one [`UsbLink::keepalive_step`].
/// Ends when `stop` is dropped or the link closes.
fn keepalive_loop(link: &UsbLink, live: &SharedLive, safety: &SharedSafety, stop: &mpsc::Receiver<()>) {
    let mut failing = false;
    let mut held_until: Option<Instant> = None;
    loop {
        let due = link.last_activity() + USB_KEEPALIVE_INTERVAL;
        let wake = held_until.map_or(due, |h| h.max(due));
        match stop.recv_timeout(wake.saturating_duration_since(Instant::now())) {
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
        let step = link.keepalive_step(live, safety, USB_KEEPALIVE_INTERVAL);
        held_until = (step == KeepAliveStep::NotDisarmed).then(|| Instant::now() + KEEPALIVE_HELD_POLL);
        match step {
            KeepAliveStep::Closed => return,
            KeepAliveStep::NotDue | KeepAliveStep::NotDisarmed | KeepAliveStep::Busy => {}
            KeepAliveStep::Read { ok: true } => {
                if failing {
                    log::info!("USB keep-alive status read OK again");
                }
                failing = false;
            }
            KeepAliveStep::Read { ok: false } => {
                if !failing {
                    log::warn!(
                        "USB keep-alive status read failed (in last_usb_error; output, safety \
                         and the session unchanged); retrying every {} ms",
                        USB_KEEPALIVE_INTERVAL.as_millis()
                    );
                }
                failing = true;
            }
        }
    }
}

/// T155: the running keep-alive thread of one session.
struct KeepAlive {
    stop: Option<mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl KeepAlive {
    fn spawn(link: Arc<UsbLink>, live: SharedLive, safety: SharedSafety) -> Self {
        let (tx, rx) = mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name(USB_KEEPALIVE_THREAD.to_string())
            .spawn(move || keepalive_loop(&link, &live, &safety, &rx));
        match spawned {
            Ok(thread) => Self { stop: Some(tx), thread: Some(thread) },
            Err(e) => {
                log::error!("USB keep-alive thread did not start ({e}): an idle cube may be suspended by the OS");
                Self { stop: None, thread: None }
            }
        }
    }

    /// Stop the thread and wait for it: at most one in-flight status read.
    fn stop(&mut self) {
        self.stop.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for KeepAlive {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Safety-verified LaserCube USB backend for `laser-dac` `FrameSession`.
///
/// Guarantees:
/// 1. `connect()` NEVER sends `SET_OUTPUT(1)`. It opens the stream, sends
///    `SET_OUTPUT(0)`, reads `0x81` back, and refuses to stay connected unless
///    read-back is `0`.
/// 2. `set_shutter(false)` sends `SET_OUTPUT(0)`, reads `0x81` back, and on
///    any mismatch or error immediately disarms `SharedSafety`, drops the
///    transport, records the error, and signals disconnect.
/// 3. `set_shutter(true)` refuses to send `SET_OUTPUT(1)` unless `SharedSafety`
///    is armed.
pub struct VerifiedLaserCubeBackend {
    opener: Option<TransportOpener>,
    transport: Option<Box<dyn LaserCubeTransport>>,
    caps: DacCapabilities,
    point_buffer: Vec<LaserCubeUsbSample>,
    estimator: SoftwareDecayEstimator,
    safety: SharedSafety,
    disconnected_flag: Arc<AtomicBool>,
    shared_error: Arc<Mutex<Option<String>>>,
    /// Live monitor telemetry (read-only observer; never affects output).
    live: LiveRecorder,
    /// T155: this backend's USB link, shared with the keep-alive. `transport`
    /// is a [`LinkedTransport`] on it, which also stamps the end of every
    /// successful transfer there: `idle_ms_before_fault`.
    link: Arc<UsbLink>,
}

impl VerifiedLaserCubeBackend {
    pub fn with_opener(
        opener: TransportOpener,
        safety: SharedSafety,
        disconnected_flag: Arc<AtomicBool>,
        shared_error: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            opener: Some(opener),
            transport: None,
            caps: default_capabilities(),
            point_buffer: Vec::new(),
            estimator: SoftwareDecayEstimator::new(),
            safety,
            disconnected_flag,
            shared_error,
            live: LiveRecorder::new(SharedLive::new(true)),
            link: Arc::new(UsbLink::new()),
        }
    }

    /// Publish this backend's live telemetry into `live`.
    pub fn set_live(&mut self, live: SharedLive) {
        self.live = LiveRecorder::new(live);
    }

    fn for_usb_device(
        device: rusb::Device<rusb::Context>,
        safety: SharedSafety,
        disconnected_flag: Arc<AtomicBool>,
        shared_error: Arc<Mutex<Option<String>>>,
    ) -> Self {
        let opener: TransportOpener = Box::new(move || {
            let real = RealLaserCubeTransport::open(device)?;
            Ok(Box::new(real) as Box<dyn LaserCubeTransport>)
        });
        Self::with_opener(opener, safety, disconnected_flag, shared_error)
    }

    fn record_fault(&mut self, msg: String) -> DacError {
        self.fault(msg, false)
    }

    /// The fault path. Order matters (T160): DISARMED first so no lit sample
    /// can follow, then the drop is counted, then (`stalled`: the cube is
    /// probably still on the bus) `SET_OUTPUT(0)`, a ring clear even if that
    /// failed, and a `0x81` read-back, each logged; then the handle is dropped
    /// (the real stream's drop also sends `SET_OUTPUT(0)` and a ring clear,
    /// best effort, and releases the interfaces). Never re-enables output.
    fn fault(&mut self, msg: String, stalled: bool) -> DacError {
        self.safety.disarm();
        // T155: no keep-alive read from here on, so none can slip in between
        // the safe-off steps below.
        self.link.closing.store(true, Ordering::SeqCst);
        // A fault that ends an open session is a USB drop. A failed open is
        // only a failed connect.
        let idle_ms = self.link.last_ok().map(|t| t.elapsed().as_millis() as u64);
        if self.transport.is_some() {
            let drops = self.live.live().record_drop(idle_ms);
            let idle = idle_ms.map_or_else(|| "?".to_string(), |ms| ms.to_string());
            log::error!("{msg} (usb_drops={drops}, idle_ms_before_fault={idle})");
        } else {
            log::error!("{msg}");
        }
        self.live.live().record_error(&msg);
        self.live.live().set_connected(false);
        if let Ok(mut slot) = self.shared_error.lock() {
            *slot = Some(msg.clone());
        }
        self.disconnected_flag.store(true, Ordering::SeqCst);
        if let Some(mut transport) = self.transport.take() {
            if stalled {
                self.safe_off_after_stall(transport.as_mut());
            }
        }
        DacError::disconnected(msg)
    }

    /// Best-effort safe-off on a stalled cube, each step bounded by the
    /// control-endpoint timeout and logged. Read-only for the session state.
    fn safe_off_after_stall(&mut self, transport: &mut dyn LaserCubeTransport) {
        match transport.disable_output() {
            Ok(()) => log::warn!("USB stall: SET_OUTPUT(0) sent"),
            Err(e) => log::error!("USB stall: SET_OUTPUT(0) failed: {e}"),
        }
        match transport.clear_ringbuffer() {
            Ok(()) => log::warn!("USB stall: ring buffer cleared (0x8D)"),
            Err(e) => log::error!("USB stall: ring buffer clear (0x8D) failed: {e}"),
        }
        match transport.read_output_enabled() {
            Ok(false) => {
                log::warn!("USB stall: GET_OUTPUT (0x81) read back 0");
                self.live.live().set_cube_output(false);
                self.live.live().output_blanked();
            }
            Ok(true) => {
                let msg = "USB stall: GET_OUTPUT (0x81) still reports 1 after SET_OUTPUT(0); \
                           the cube's output may still be enabled: use the E-stop";
                log::error!("{msg}");
                self.live.live().set_cube_output(true);
                self.live.live().record_error(msg);
            }
            Err(e) => log::error!("USB stall: GET_OUTPUT (0x81) read-back failed: {e}"),
        }
    }

    fn disable_and_verify_zero(&mut self, context: &str) -> DacResult<()> {
        let Some(transport) = self.transport.as_mut() else {
            return Ok(());
        };

        if let Err(err) = transport.disable_output() {
            return Err(self.record_fault(format!(
                "LaserCube SET_OUTPUT(0) failed during {context}: {err}"
            )));
        }

        match transport.read_output_enabled() {
            Ok(false) => {
                self.live.live().set_cube_output(false);
                self.live.live().output_blanked();
                Ok(())
            }
            Ok(true) => Err(self.record_fault(format!(
                "LaserCube safety read-back mismatch during {context}: GET_OUTPUT (0x81) reported 1 after SET_OUTPUT(0)"
            ))),
            Err(err) => Err(self.record_fault(format!(
                "LaserCube GET_OUTPUT (0x81) read-back failed during {context}: {err}"
            ))),
        }
    }

    fn handle_transport_error(&mut self, err: TransportError) -> DacError {
        match err {
            TransportError::Fatal(msg) => self.record_fault(msg),
            TransportError::Stalled(msg) => self.fault(msg, true),
            TransportError::Transient(msg) => {
                self.live.live().record_error(&msg);
                DacError::disconnected(msg)
            }
        }
    }
}

impl DacBackend for VerifiedLaserCubeBackend {
    fn dac_type(&self) -> DacType {
        DacType::LaserCubeUsb
    }

    fn caps(&self) -> &DacCapabilities {
        &self.caps
    }

    fn connect(&mut self) -> DacResult<()> {
        if self.transport.is_some() {
            return Ok(());
        }

        let opener = self
            .opener
            .take()
            .ok_or_else(|| DacError::disconnected("No USB device handle available"))?;

        let transport = opener().map_err(|err| {
            self.record_fault(format!("Failed to open LaserCube USB stream: {err}"))
        })?;

        let max_rate = transport.max_dac_rate();
        if max_rate > 0 {
            self.caps.pps_max = max_rate;
        }
        // T155: every call from here on goes through the shared link.
        self.transport = Some(Box::new(LinkedTransport::install(self.link.clone(), transport)));

        // Mandatory safety check: explicitly send SET_OUTPUT(0) and verify
        // GET_OUTPUT (0x81) == 0 before allowing the session to proceed.
        // Never send SET_OUTPUT(1) on connect.
        self.disable_and_verify_zero("connect")?;
        self.live.connected();
        // The verification above just read 0x81 == 0.
        self.live.live().set_cube_output(false);
        Ok(())
    }

    fn disconnect(&mut self) -> DacResult<()> {
        if let Some(mut transport) = self.transport.take() {
            let _ = transport.stop();
        }
        self.live.live().set_connected(false);
        Ok(())
    }

    fn is_connected(&self) -> bool {
        self.transport.is_some()
    }

    fn stop(&mut self) -> DacResult<()> {
        if self.transport.is_none() {
            return Ok(());
        }
        self.disable_and_verify_zero("stop")?;
        if let Some(transport) = self.transport.as_mut() {
            if let Err(err) = transport.clear_ringbuffer() {
                return Err(self.handle_transport_error(err));
            }
        }
        Ok(())
    }

    fn set_shutter(&mut self, open: bool) -> DacResult<()> {
        if self.transport.is_none() {
            return Ok(());
        }

        if !open {
            return self.disable_and_verify_zero("disarm");
        }

        // Defense-in-depth: never send SET_OUTPUT(1) unless SharedSafety is armed.
        if !self.safety.is_armed() {
            return self.disable_and_verify_zero("arm-rejected-while-disarmed");
        }

        let result = self
            .transport
            .as_mut()
            .expect("transport checked above")
            .enable_output();
        result.map_err(|err| self.handle_transport_error(err))
    }
}

impl FifoBackend for VerifiedLaserCubeBackend {
    fn try_write_points(&mut self, pps: u32, points: &[LaserPoint]) -> DacResult<WriteOutcome> {
        let Some(transport) = self.transport.as_mut() else {
            return Err(DacError::disconnected("Not connected"));
        };

        self.point_buffer.clear();
        self.point_buffer
            .extend(points.iter().map(LaserCubeUsbSample::from));

        let n = self.point_buffer.len();
        match transport.write_frame(&self.point_buffer, pps) {
            Ok(effective_pps) => {
                let now = Instant::now();
                self.estimator.record_send(now, n as u64, effective_pps);
                self.live.record_write(&self.point_buffer, now);
                // Live monitor read-back: read-only, and a failure only
                // records the error; it never touches output or the session.
                if self.live.status_due(now) {
                    let status = transport.read_status().map_err(|e| e.to_string());
                    self.live.record_status(status, now);
                }
                Ok(WriteOutcome::Written)
            }
            Err(err) => Err(self.handle_transport_error(err)),
        }
    }

    fn estimator(&self) -> &dyn BufferEstimator {
        &self.estimator
    }

    fn reset_device_buffer(&mut self) -> DacResult<()> {
        let Some(transport) = self.transport.as_mut() else {
            return Ok(());
        };
        match transport.clear_ringbuffer() {
            Ok(()) => {
                self.estimator.reset(Instant::now());
                Ok(())
            }
            Err(err) => Err(self.handle_transport_error(err)),
        }
    }
}

/// The frame sent whenever output must be dark: one blanked point at the
/// origin.
///
/// Never send an empty `Frame` to the `FrameSession`. laser-dac 0.14's
/// `PresentationEngine::fill_chunk` returns idle-blank early when the current
/// drawable is empty and only promotes a pending frame at a seam of a
/// non-empty drawable, so once an empty frame becomes current every later
/// frame stays pending forever and the cube receives only black samples.
/// A one-point blanked frame has a seam on every point, so the next real
/// frame is picked up immediately.
fn blank_frame() -> Frame {
    Frame::new(vec![LaserPoint::blanked(0.0, 0.0)])
}

pub struct UsbOutputManager {
    allowed: bool,
    safety: SharedSafety,
    disconnected_flag: Arc<AtomicBool>,
    shared_error: Arc<Mutex<Option<String>>>,
    session: Option<ActiveSession>,
    last_error: Option<String>,
    live: SharedLive,
}

struct ActiveSession {
    session: FrameSession,
    device_id: String,
    device_name: String,
    hardware_max_pps: u32,
    /// T22: the rate last requested of the DAC (before clamping).
    requested_pps: u32,
    /// T155: reads the cube's status while DISARMED and the link is otherwise idle.
    keepalive: KeepAlive,
}

impl UsbOutputManager {
    pub fn new(allowed: bool, safety: SharedSafety) -> Self {
        Self {
            allowed,
            safety,
            disconnected_flag: Arc::new(AtomicBool::new(false)),
            shared_error: Arc::new(Mutex::new(None)),
            session: None,
            last_error: None,
            live: SharedLive::new(allowed),
        }
    }

    /// Shared live-monitor telemetry (lock-free of the USB manager mutex).
    pub fn live(&self) -> SharedLive {
        self.live.clone()
    }

    fn current_error(&self) -> Option<String> {
        self.shared_error
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .or_else(|| self.last_error.clone())
    }

    pub fn status(&self) -> UsbStatusSnapshot {
        let err = self.current_error();
        match &self.session {
            Some(active) => UsbStatusSnapshot {
                allowed: self.allowed,
                connected: active.session.metrics().connected() && !active.session.is_finished(),
                device_id: Some(active.device_id.clone()),
                device_name: Some(active.device_name.clone()),
                hardware_max_pps: Some(active.hardware_max_pps),
                last_error: err,
            },
            None => UsbStatusSnapshot {
                allowed: self.allowed,
                connected: false,
                device_id: None,
                device_name: None,
                hardware_max_pps: None,
                last_error: err,
            },
        }
    }

    pub fn hardware_max_pps(&self) -> Option<u32> {
        self.session.as_ref().map(|s| s.hardware_max_pps)
    }

    /// Returns true once when a USB disconnect or safety read-back fault occurred.
    #[cfg(test)]
    pub fn take_disconnect_event(&self) -> bool {
        self.disconnected_flag.swap(false, Ordering::SeqCst)
    }

    /// Returns the disconnect/fault reason once when the USB session drops or
    /// fails a `GET_OUTPUT` (`0x81`) read-back check.
    pub fn take_disconnect_reason(&self) -> Option<String> {
        if self.disconnected_flag.swap(false, Ordering::SeqCst) {
            Some(
                self.current_error()
                    .unwrap_or_else(|| "USB disconnected — auto-blackout".to_string()),
            )
        } else {
            None
        }
    }

    /// Discover and open the first connected LaserCube USB device in verified
    /// DISARMED state (`SET_OUTPUT(0)` + `GET_OUTPUT (0x81) == 0`).
    pub fn connect(&mut self, initial_pps: u32) -> Result<(), String> {
        let result = self.connect_inner(initial_pps);
        if let Err(e) = &result {
            self.live.record_error(e);
        }
        result
    }

    fn connect_inner(&mut self, initial_pps: u32) -> Result<(), String> {
        if !self.allowed {
            let msg = "USB output is disabled (start with --allow-usb to enable)".to_string();
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        // Always disarm before opening hardware.
        self.safety.disarm();
        self.disconnect();
        self.disconnected_flag.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = self.shared_error.lock() {
            *slot = None;
        }
        self.last_error = None;

        let controller = DacController::new().map_err(|e| {
            let msg = format!("USB controller init failed: {e}");
            self.last_error = Some(msg.clone());
            msg
        })?;
        let devices = controller.list_devices().map_err(|e| {
            let msg = format!("USB scan failed: {e}");
            self.last_error = Some(msg.clone());
            msg
        })?;

        let device = devices.into_iter().next().ok_or_else(|| {
            let msg = "No LaserCube USB (0x1fc9:0x04d8) device found".to_string();
            self.last_error = Some(msg.clone());
            msg
        })?;

        let serial = get_serial_number(&device)
            .unwrap_or_else(|| format!("bus{}-addr{}", device.bus_number(), device.address()));
        let device_id = format!("lasercube-usb-{serial}");
        let device_name = format!("LaserCube USB ({serial})");

        let backend = VerifiedLaserCubeBackend::for_usb_device(
            device,
            self.safety.clone(),
            self.disconnected_flag.clone(),
            self.shared_error.clone(),
        );
        self.connect_with_backend(device_id, device_name, backend, initial_pps)
    }

    /// Connect using an injected transport opener (for simulator/fault-injection tests).
    /// Runs the exact same verified connect path as hardware USB: disarms safety,
    /// sends `SET_OUTPUT(0)`, verifies `GET_OUTPUT (0x81) == 0`, starts `FrameSession`
    /// with `SafetyFilter`, and never sends `SET_OUTPUT(1)`.
    pub fn connect_with_opener(
        &mut self,
        device_id: String,
        device_name: String,
        opener: TransportOpener,
        initial_pps: u32,
    ) -> Result<(), String> {
        let result = self.connect_with_opener_inner(device_id, device_name, opener, initial_pps);
        if let Err(e) = &result {
            self.live.record_error(e);
        }
        result
    }

    fn connect_with_opener_inner(
        &mut self,
        device_id: String,
        device_name: String,
        opener: TransportOpener,
        initial_pps: u32,
    ) -> Result<(), String> {
        if !self.allowed {
            let msg = "USB output is disabled (start with --allow-usb to enable)".to_string();
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        // Always disarm before opening hardware.
        self.safety.disarm();
        self.disconnect();
        self.disconnected_flag.store(false, Ordering::SeqCst);
        if let Ok(mut slot) = self.shared_error.lock() {
            *slot = None;
        }
        self.last_error = None;

        let backend = VerifiedLaserCubeBackend::with_opener(
            opener,
            self.safety.clone(),
            self.disconnected_flag.clone(),
            self.shared_error.clone(),
        );
        self.connect_with_backend(device_id, device_name, backend, initial_pps)
    }

    fn connect_with_backend(
        &mut self,
        device_id: String,
        device_name: String,
        mut backend: VerifiedLaserCubeBackend,
        initial_pps: u32,
    ) -> Result<(), String> {
        backend.set_live(self.live.clone());
        let link = backend.link.clone();
        let info = DacInfo {
            id: device_id.clone(),
            name: device_name.clone(),
            kind: DacType::LaserCubeUsb,
            caps: default_capabilities(),
        };
        let backend_kind = BackendKind::fifo(Box::new(backend)).map_err(|e| {
            let msg = format!("Failed to initialize FIFO backend: {e}");
            self.last_error = Some(msg.clone());
            msg
        })?;
        let dac = Dac::new(info, backend_kind);

        let clamped_pps = self.safety.config().clamp_pps(initial_pps, None);
        let config = FrameSessionConfig::new(clamped_pps)
            .with_startup_blank(Duration::from_millis(2))
            .with_idle_policy(IdlePolicy::Blank)
            .with_output_filter(Box::new(SafetyFilter::new(self.safety.clone())));

        let (session, info) = dac.start_frame_session(config).map_err(|e| {
            let msg = self
                .current_error()
                .unwrap_or_else(|| format!("Failed to start verified USB FrameSession: {e}"));
            self.last_error = Some(msg.clone());
            msg
        })?;

        // Explicitly ensure hardware session starts disarmed and blanked.
        let _ = session.control().disarm();
        session.send_frame(blank_frame());

        let hw_max = info.caps.pps_max;
        let final_pps = self.safety.config().clamp_pps(clamped_pps, Some(hw_max));
        if final_pps != clamped_pps {
            let _ = session.control().set_pps(final_pps);
        }

        log::info!(
            "Connected to {} (hw_max_pps={}, state=DISARMED, GET_OUTPUT 0x81 verified 0)",
            device_name,
            hw_max
        );

        self.last_error = None;
        self.session = Some(ActiveSession {
            session,
            device_id,
            device_name,
            hardware_max_pps: hw_max,
            requested_pps: initial_pps,
            keepalive: KeepAlive::spawn(link, self.live.clone(), self.safety.clone()),
        });
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.safety.disarm();
        if let Some(mut active) = self.session.take() {
            // T155: first, so no keep-alive read runs during the teardown.
            active.keepalive.stop();
            active.session.send_frame(blank_frame());
            let _ = active.session.control().disarm();
            let _ = active.session.control().stop();
            let _ = active.session.join();
        }
        self.live.set_connected(false);
    }

    /// Arm the USB session. In simulator mode (`--allow-usb` not passed) this
    /// is a no-op. With USB allowed, arming fails unless a live, verified
    /// session exists, so LASER ON can never report success with no device
    /// (for example after an auto-disconnect cleared the session).
    pub fn arm(&mut self) -> Result<(), String> {
        if !self.allowed {
            return Ok(());
        }
        let Some(active) = &self.session else {
            return Err("Cannot arm USB: no LaserCube connected".to_string());
        };
        if !active.session.metrics().connected() || active.session.is_finished() {
            return Err("Cannot arm USB: device is disconnected".to_string());
        }
        active
            .session
            .control()
            .arm()
            .map_err(|e| format!("Failed to arm USB session: {e}"))
    }

    pub fn disarm(&mut self) {
        self.safety.disarm();
        // The filter blanks from here on: clear the lit picture at once (T65).
        self.live.output_blanked();
        if let Some(active) = &self.session {
            active.session.send_frame(blank_frame());
            let _ = active.session.control().disarm();
        }
    }

    pub fn set_pps(&mut self, requested_pps: u32) -> u32 {
        let clamped = self
            .safety
            .config()
            .clamp_pps(requested_pps, self.hardware_max_pps());
        if let Some(active) = &mut self.session {
            if let Err(e) = active.session.control().set_pps(clamped) {
                log::warn!("set_pps({clamped}) rejected by DAC: {e}");
            }
            active.requested_pps = requested_pps;
        }
        clamped
    }

    /// T22: the rate last requested of the connected DAC, before clamping
    /// (`None` when not connected).
    pub fn requested_pps(&self) -> Option<u32> {
        self.session.as_ref().map(|a| a.requested_pps)
    }

    /// Queue a frame for output. An empty `points` is sent as a blanked
    /// frame (see `blank_frame`).
    pub fn send_frame(&self, points: Vec<LaserPoint>) {
        if let Some(active) = &self.session {
            let frame = if points.is_empty() {
                blank_frame()
            } else {
                Frame::new(points)
            };
            active.session.send_frame(frame);
        }
    }
}

impl Drop for UsbOutputManager {
    fn drop(&mut self) {
        self.disconnect();
    }
}

/// T165: the supervisor's post-kill blackout link. Interface 0 only (bulk
/// `0x01` / `0x81`), like `probe.rs`: it never claims Interface 1, never writes
/// samples to `0x03`, never sends `0xC0` runner mode or `SET_OUTPUT(1)`
/// (`laser-dac`'s `Stream::open` would claim Interface 1 and send `0xC0`).
/// Generic over `laser-dac`'s `UsbEndpoints` seam so tests can check the bytes.
pub struct ControlOnlyCube<H: UsbEndpoints> {
    handle: H,
}

/// Replies to skip while looking for ours. A server killed between a command
/// and its reply can leave one reply queued on `0x81`; byte 0 of a reply
/// echoes its command (`81 00 01 ...`, probe of 2026-12-17, GET opcodes), so
/// stale ones are told apart and dropped.
const STALE_REPLIES_MAX: usize = 4;
/// Short read used to empty `0x81` of stale replies before the first command.
const STALE_DRAIN_TIMEOUT: Duration = Duration::from_millis(20);

impl<H: UsbEndpoints> ControlOnlyCube<H> {
    /// Wrap a handle whose Interface 0 is already claimed.
    pub fn new(handle: H) -> Self {
        Self { handle }
    }

    /// Read and drop whatever replies a killed server left queued on `0x81`
    /// (short reads until one times out). Returns how many were dropped.
    pub fn drain_stale_replies(&self) -> usize {
        let mut dropped = 0;
        for _ in 0..STALE_REPLIES_MAX {
            let mut reply = [0u8; CONTROL_PACKET_SIZE];
            match self.handle.read_bulk(ENDPOINT_CONTROL_IN, &mut reply, STALE_DRAIN_TIMEOUT) {
                Ok(n) => {
                    dropped += 1;
                    log::warn!("supervisor: drained a stale 0x81 reply {:02X?}", &reply[..n.min(8)]);
                }
                Err(rusb::Error::Timeout) => break,
                Err(e) => {
                    log::warn!("supervisor: draining 0x81 stopped: {e}");
                    break;
                }
            }
        }
        dropped
    }

    /// One control round trip: write `packet` to `0x01`, then read `0x81` until
    /// the reply that echoes `packet[0]` arrives. Returns that reply.
    fn command(&self, packet: &[u8]) -> Result<[u8; CONTROL_PACKET_SIZE], String> {
        let cmd = packet[0];
        let sent = self
            .handle
            .write_bulk(ENDPOINT_CONTROL_OUT, packet, CONTROL_TIMEOUT)
            .map_err(|e| format!("write 0x{cmd:02X}: {e}"))?;
        if sent != packet.len() {
            return Err(format!("write 0x{cmd:02X}: short write ({sent} of {} bytes)", packet.len()));
        }
        for _ in 0..=STALE_REPLIES_MAX {
            let mut reply = [0u8; CONTROL_PACKET_SIZE];
            let n = self
                .handle
                .read_bulk(ENDPOINT_CONTROL_IN, &mut reply, CONTROL_TIMEOUT)
                .map_err(|e| format!("reply to 0x{cmd:02X}: {e}"))?;
            if n < 3 || reply[0] != cmd {
                log::warn!(
                    "supervisor: dropped a stale or short 0x81 reply {:02X?} while waiting for 0x{cmd:02X}",
                    &reply[..n.min(8)]
                );
                continue;
            }
            if reply[1] != 0 {
                return Err(format!("reply to 0x{cmd:02X}: status byte {}", reply[1]));
            }
            return Ok(reply);
        }
        Err(format!("no reply echoing 0x{cmd:02X} after {} stale replies", STALE_REPLIES_MAX + 1))
    }
}

impl<H: UsbEndpoints> crate::supervisor::CubeControl for ControlOnlyCube<H> {
    fn set_output_off(&mut self) -> Result<(), String> {
        self.command(&[CMD_SET_OUTPUT, 0x00]).map(|_| ())
    }

    fn clear_ring(&mut self) -> Result<(), String> {
        self.command(&[CMD_CLEAR_RINGBUFFER, 0x00]).map(|_| ())
    }

    fn read_output_enabled(&mut self) -> Result<bool, String> {
        self.command(&[CMD_GET_OUTPUT]).map(|reply| reply[2] != 0)
    }
}

impl<H: UsbEndpoints> Drop for ControlOnlyCube<H> {
    fn drop(&mut self) {
        let _ = self.handle.release_interface(CONTROL_INTERFACE);
    }
}

/// T165: opens the first LaserCube on the bus (the one `connect` uses) for the
/// supervisor's blackout, claiming Interface 0 only.
pub struct UsbCubeOpener;

fn classify_open_error(what: &str, err: rusb::Error) -> crate::supervisor::CubeOpenError {
    use crate::supervisor::CubeOpenError;
    match err {
        rusb::Error::Busy | rusb::Error::Access => CubeOpenError::Busy(format!("{what}: {err}")),
        rusb::Error::NoDevice | rusb::Error::NotFound => CubeOpenError::NotFound(format!("{what}: {err}")),
        other => CubeOpenError::Other(format!("{what}: {other}")),
    }
}

impl crate::supervisor::CubeOpener for UsbCubeOpener {
    fn open(
        &mut self,
    ) -> Result<Box<dyn crate::supervisor::CubeControl>, crate::supervisor::CubeOpenError> {
        use crate::supervisor::CubeOpenError;
        let controller = DacController::new()
            .map_err(|e| CubeOpenError::Other(format!("USB controller init failed: {e}")))?;
        let device = controller
            .list_devices()
            .map_err(|e| CubeOpenError::Other(format!("USB scan failed: {e}")))?
            .into_iter()
            .next()
            .ok_or_else(|| {
                CubeOpenError::NotFound("no LaserCube USB (0x1fc9:0x04d8) device found".to_string())
            })?;
        let handle = device.open().map_err(|e| classify_open_error("open", e))?;
        handle
            .claim_interface(CONTROL_INTERFACE)
            .map_err(|e| classify_open_error("claim Interface 0", e))?;
        let cube = ControlOnlyCube::new(handle);
        cube.drain_stale_replies();
        Ok(Box::new(cube))
    }
}

#[cfg(test)]
mod control_only_tests {
    use super::*;
    use crate::supervisor::CubeControl;
    use std::collections::VecDeque;

    /// Records every write and plays back scripted replies on `0x81`.
    #[derive(Default)]
    struct FakeEndpoints {
        writes: Mutex<Vec<(u8, Vec<u8>)>>,
        replies: Mutex<VecDeque<Vec<u8>>>,
        released: Mutex<Vec<u8>>,
    }

    impl UsbEndpoints for &FakeEndpoints {
        fn write_bulk(&self, endpoint: u8, buf: &[u8], _t: Duration) -> rusb::Result<usize> {
            self.writes.lock().unwrap().push((endpoint, buf.to_vec()));
            Ok(buf.len())
        }
        fn read_bulk(&self, endpoint: u8, buf: &mut [u8], _t: Duration) -> rusb::Result<usize> {
            assert_eq!(endpoint, ENDPOINT_CONTROL_IN);
            let reply = self.replies.lock().unwrap().pop_front().ok_or(rusb::Error::Timeout)?;
            buf[..reply.len()].copy_from_slice(&reply);
            Ok(reply.len())
        }
        fn write_interrupt(&self, _e: u8, _b: &[u8], _t: Duration) -> rusb::Result<usize> {
            unreachable!("no interrupt transfers")
        }
        fn read_interrupt(&self, _e: u8, _b: &mut [u8], _t: Duration) -> rusb::Result<usize> {
            unreachable!("no interrupt transfers")
        }
        fn clear_halt(&self, _e: u8) -> rusb::Result<()> {
            Ok(())
        }
        fn release_interface(&self, iface: u8) -> rusb::Result<()> {
            self.released.lock().unwrap().push(iface);
            Ok(())
        }
    }

    fn reply(cmd: u8, status: u8, value: u8) -> Vec<u8> {
        let mut r = vec![0u8; CONTROL_PACKET_SIZE];
        r[0] = cmd;
        r[1] = status;
        r[2] = value;
        r
    }

    #[test]
    fn safe_off_sends_exactly_set_output_zero_clear_and_get_output_on_interface_0() {
        let fake = FakeEndpoints::default();
        fake.replies.lock().unwrap().extend([
            reply(CMD_SET_OUTPUT, 0, 0),
            reply(CMD_CLEAR_RINGBUFFER, 0, 0),
            reply(CMD_GET_OUTPUT, 0, 0),
        ]);
        {
            let mut cube = ControlOnlyCube::new(&fake);
            cube.set_output_off().unwrap();
            cube.clear_ring().unwrap();
            assert!(!cube.read_output_enabled().unwrap());
        }
        let writes = fake.writes.lock().unwrap().clone();
        assert_eq!(
            writes,
            vec![
                (ENDPOINT_CONTROL_OUT, vec![0x80, 0x00]),
                (ENDPOINT_CONTROL_OUT, vec![0x8D, 0x00]),
                (ENDPOINT_CONTROL_OUT, vec![0x81]),
            ]
        );
        assert!(writes.iter().all(|(ep, _)| *ep != 0x03), "never the sample endpoint");
        assert_eq!(*fake.released.lock().unwrap(), vec![CONTROL_INTERFACE]);
    }

    #[test]
    fn stale_replies_from_the_killed_server_are_skipped() {
        let fake = FakeEndpoints::default();
        fake.replies.lock().unwrap().extend([
            reply(0x8A, 0, 0x40), // the killed server's ring-free query
            reply(CMD_GET_OUTPUT, 0, 1),
        ]);
        let mut cube = ControlOnlyCube::new(&fake);
        assert!(cube.read_output_enabled().unwrap(), "0x81 reads 1");
    }

    #[test]
    fn queued_replies_are_drained_before_the_first_command() {
        let fake = FakeEndpoints::default();
        fake.replies.lock().unwrap().extend([reply(0x8A, 0, 0x40), reply(0x83, 0, 0xA8)]);
        let mut cube = ControlOnlyCube::new(&fake);
        assert_eq!(cube.drain_stale_replies(), 2);
        assert_eq!(cube.drain_stale_replies(), 0, "empty: one timed-out read");
        assert!(fake.writes.lock().unwrap().is_empty(), "draining writes nothing");
        fake.replies.lock().unwrap().push_back(reply(CMD_GET_OUTPUT, 0, 0));
        assert!(!cube.read_output_enabled().unwrap());
    }

    #[test]
    fn a_failed_status_byte_or_no_reply_is_an_error() {
        let fake = FakeEndpoints::default();
        fake.replies.lock().unwrap().push_back(reply(CMD_SET_OUTPUT, 1, 0));
        let mut cube = ControlOnlyCube::new(&fake);
        assert!(cube.set_output_off().unwrap_err().contains("status byte 1"));
        assert!(cube.clear_ring().unwrap_err().contains("reply to 0x8D"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq, Eq)]
    enum MockOp {
        SetOutput(u8),
        GetOutput(u8),
        ClearRingbuffer,
        Stop,
    }

    #[derive(Clone)]
    struct MockState {
        output_enabled: bool,
        /// When true, SET_OUTPUT(0) fails to clear the simulated firmware register
        /// so GET_OUTPUT (0x81) still reads back 1.
        stuck_output_high: bool,
        /// When true, every data write fails fatally (simulated unplug).
        fail_writes: bool,
        ops: Vec<MockOp>,
        /// Every LaserCube USB sample written to the data endpoint, in order.
        samples: Vec<LaserCubeUsbSample>,
        /// Simulated ring-buffer free space; changes on every status read
        /// unless `ring_stuck`.
        ring_free: u32,
        ring_stuck: bool,
        /// When true, status read-backs fail (output must be unaffected).
        fail_status: bool,
        status_reads: u32,
        /// Every data write: completion time, sample count and the highest
        /// R/G/B byte in it.
        writes: Vec<MockWrite>,
        /// T159: the cube stops accepting data (NAKs forever, still on the
        /// bus). A data write blocks for the transfer bound the real transport
        /// sets, then fails as a timed-out libusb transfer does.
        stall_writes: bool,
        /// T159: when the stalled write started.
        stalled_at: Option<Instant>,
        /// T159: SET_OUTPUT(0) fails (control endpoint wedged too).
        fail_set_output_zero: bool,
        /// T159: the per-transfer bound, tracked exactly as the real transport does.
        bound: DataWriteBound,
        /// T159: worst-case cube ring instead of plain pacing (None = pacing).
        ring: Option<MockRing>,
        /// T159: longest a single 64-sample transfer waited for ring room, and
        /// the largest bound in force.
        max_transfer_wait: Duration,
        max_bound: Duration,
        /// T159: (op, output state, usb_drops) at each SET_OUTPUT(0), ring
        /// clear and 0x81 read-back, when `observe` is set.
        seen: Vec<(MockOp, OutputState, u64)>,
        observe: Option<(SharedSafety, SharedLive)>,
        /// T155: every transport call, in order, with the thread it came from.
        calls: Vec<MockCall>,
    }

    /// T155: one transport call: when it started (a data write's completion
    /// is in `writes`), whether the keep-alive thread made it, and which call.
    #[derive(Clone, Copy, Debug)]
    struct MockCall {
        at: Instant,
        keepalive: bool,
        what: &'static str,
    }

    /// The Gen 1 ring (768 samples) under the worst acceptance the T160 note
    /// allows for: a transfer that does not fit waits until the ring has
    /// drained empty, so one transfer can block (ring) / rate (768 ms at 1 kpps).
    /// Drains at the written rate, only while output is enabled.
    #[derive(Clone, Debug)]
    struct MockRing {
        fill: f64,
        at: Instant,
    }

    const MOCK_RING: u32 = 768;
    const MOCK_PACKET: usize = 64;

    impl MockState {
        fn record_call(&mut self, what: &'static str) {
            let keepalive = std::thread::current().name() == Some(USB_KEEPALIVE_THREAD);
            self.calls.push(MockCall { at: Instant::now(), keepalive, what });
        }

        fn observe(&mut self, op: MockOp) {
            if let Some((safety, live)) = &self.observe {
                let seen = (op, safety.output_state(), live.snapshot().usb_drops);
                self.seen.push(seen);
            }
        }

        /// Drain the ring model up to now at `rate`.
        fn drain(&mut self, rate: u32) {
            let enabled = self.output_enabled;
            if let Some(r) = self.ring.as_mut() {
                let now = Instant::now();
                if enabled {
                    let drained = now.saturating_duration_since(r.at).as_secs_f64() * rate as f64;
                    r.fill = (r.fill - drained).max(0.0);
                }
                r.at = now;
            }
        }
    }

    #[derive(Clone, Copy, Debug)]
    struct MockWrite {
        at: Instant,
        samples: usize,
        peak: u8,
    }

    struct MockTransport {
        state: Arc<Mutex<MockState>>,
    }

    impl MockTransport {
        fn new(initial_output_enabled: bool, stuck_output_high: bool) -> (Self, Arc<Mutex<MockState>>) {
            let state = Arc::new(Mutex::new(MockState {
                output_enabled: initial_output_enabled,
                stuck_output_high,
                fail_writes: false,
                ops: Vec::new(),
                samples: Vec::new(),
                ring_free: 400,
                ring_stuck: false,
                fail_status: false,
                status_reads: 0,
                writes: Vec::new(),
                stall_writes: false,
                stalled_at: None,
                fail_set_output_zero: false,
                bound: DataWriteBound::new(0),
                ring: None,
                max_transfer_wait: Duration::ZERO,
                max_bound: Duration::ZERO,
                seen: Vec::new(),
                observe: None,
                calls: Vec::new(),
            }));
            (
                Self {
                    state: state.clone(),
                },
                state,
            )
        }
    }

    impl LaserCubeTransport for MockTransport {
        fn max_dac_rate(&self) -> u32 {
            64_000
        }

        fn enable_output(&mut self) -> Result<(), TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("enable_output");
            s.output_enabled = true;
            s.ops.push(MockOp::SetOutput(1));
            Ok(())
        }

        fn disable_output(&mut self) -> Result<(), TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("disable_output");
            s.observe(MockOp::SetOutput(0));
            s.ops.push(MockOp::SetOutput(0));
            if s.fail_set_output_zero {
                return Err(TransportError::Stalled("mock: SET_OUTPUT(0) timed out".into()));
            }
            if !s.stuck_output_high {
                s.output_enabled = false;
            }
            Ok(())
        }

        fn read_output_enabled(&mut self) -> Result<bool, TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("read_output_enabled");
            let val = s.output_enabled;
            let op = MockOp::GetOutput(if val { 1 } else { 0 });
            s.observe(op.clone());
            s.ops.push(op);
            Ok(val)
        }

        fn write_frame(
            &mut self,
            samples: &[LaserCubeUsbSample],
            pps: u32,
        ) -> Result<u32, TransportError> {
            {
                let mut s = self.state.lock().unwrap();
                s.record_call("write_frame");
                if s.fail_writes {
                    return Err(TransportError::Fatal(
                        "mock: LaserCube unplugged mid-write".to_string(),
                    ));
                }
            }
            let rate = pps.min(64_000);
            // T159: the bound the real transport would set for this write.
            let (bound, stall, ring_model) = {
                let mut s = self.state.lock().unwrap();
                let bound = s.bound.for_write(MOCK_RING, MOCK_PACKET, rate);
                s.max_bound = s.max_bound.max(bound);
                (bound, s.stall_writes, s.ring.is_some())
            };
            let timed_out = || classify_write_error(UsbError::Usb(rusb::Error::Timeout));
            if stall {
                self.state.lock().unwrap().stalled_at = Some(Instant::now());
                std::thread::sleep(bound);
                return Err(timed_out());
            }
            if ring_model {
                // One transfer per 64-sample bulk packet, each bounded like libusb.
                for packet in samples.chunks(MOCK_PACKET) {
                    let n = packet.len() as f64;
                    let wait = {
                        let mut s = self.state.lock().unwrap();
                        s.drain(rate);
                        let fill = s.ring.as_ref().map_or(0.0, |r| r.fill);
                        if fill + n <= MOCK_RING as f64 {
                            Duration::ZERO
                        } else if !s.output_enabled {
                            Duration::MAX
                        } else {
                            Duration::from_secs_f64(fill / rate.max(1) as f64)
                        }
                    };
                    if wait > bound {
                        std::thread::sleep(bound);
                        return Err(timed_out());
                    }
                    std::thread::sleep(wait);
                    let mut s = self.state.lock().unwrap();
                    s.drain(rate);
                    if let Some(r) = s.ring.as_mut() {
                        r.fill += n;
                    }
                    s.max_transfer_wait = s.max_transfer_wait.max(wait);
                }
            } else {
                // T141: block for `samples / pps` (at least 1 ms), like the real
                // cube's bulk endpoint, which only accepts data as the ring drains.
                // Unpaced, the BlockingFifo session thread wrote 512-sample chunks
                // back to back: one core spinning per lit test and hundreds of MB
                // of recorded samples, which starved the timing-sensitive tests
                // running beside it on a 3- or 4-core CI runner. Sleep outside the
                // lock so the test thread can always read the counters.
                std::thread::sleep(
                    Duration::from_secs_f64(samples.len() as f64 / rate.max(1) as f64)
                        .max(Duration::from_millis(1)),
                );
            }
            let peak = samples
                .iter()
                .map(|x| x.red().max(x.green()).max(x.blue()))
                .max()
                .unwrap_or(0);
            let mut s = self.state.lock().unwrap();
            s.samples.extend_from_slice(samples);
            s.writes.push(MockWrite { at: Instant::now(), samples: samples.len(), peak });
            Ok(rate)
        }

        fn clear_ringbuffer(&mut self) -> Result<(), TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("clear_ringbuffer");
            s.observe(MockOp::ClearRingbuffer);
            s.ops.push(MockOp::ClearRingbuffer);
            s.bound.ring_cleared();
            if let Some(r) = s.ring.as_mut() {
                r.fill = 0.0;
                r.at = Instant::now();
            }
            Ok(())
        }

        fn stop(&mut self) -> Result<(), TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("stop");
            if !s.stuck_output_high {
                s.output_enabled = false;
            }
            s.ops.push(MockOp::Stop);
            Ok(())
        }

        fn read_status(&mut self) -> Result<CubeStatus, TransportError> {
            let mut s = self.state.lock().unwrap();
            s.record_call("read_status");
            s.status_reads += 1;
            if s.fail_status {
                return Err(TransportError::Transient("mock: status read failed".into()));
            }
            if !s.ring_stuck {
                s.ring_free = (s.ring_free + 37) % 768;
            }
            Ok(CubeStatus {
                output_enabled: s.output_enabled,
                dac_rate: 25_000,
                ring_free: s.ring_free,
                ring_capacity: 768,
                min_dac_value: 0,
                max_dac_value: 4095,
                firmware: "3.7".into(),
            })
        }
    }

    #[test]
    fn refuses_usb_connect_when_not_allowed() {
        let safety = SharedSafety::default();
        let mut mgr = UsbOutputManager::new(false, safety);
        let res = mgr.connect(25_000);
        assert!(res.is_err());
        assert!(!mgr.status().connected);
    }

    #[test]
    fn disconnect_callback_disarms_safety_immediately() {
        let safety = SharedSafety::default();
        safety.set_armed(true);
        let mgr = UsbOutputManager::new(true, safety.clone());
        safety.disarm();
        mgr.disconnected_flag.store(true, Ordering::SeqCst);
        assert!(!safety.is_armed());
        assert!(mgr.take_disconnect_event());
        assert!(!mgr.take_disconnect_event());
    }

    #[test]
    fn connect_sends_set_output_zero_never_one_and_verifies_readback() {
        // Firmware 3.7 boots with output_enabled = 1.
        let (transport, state) = MockTransport::new(true, false);
        let safety = SharedSafety::default();
        let disc = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));

        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            disc.clone(),
            err.clone(),
        );

        backend.connect().expect("connect should succeed when 0x81 reads back 0");
        assert!(backend.is_connected());
        assert_eq!(backend.caps().pps_max, 64_000);

        let st = state.lock().unwrap();
        assert!(!st.output_enabled, "connect must leave firmware output at 0");
        assert!(
            !st.ops.contains(&MockOp::SetOutput(1)),
            "connect must NEVER send SET_OUTPUT(1)"
        );
        assert_eq!(st.ops, vec![MockOp::SetOutput(0), MockOp::GetOutput(0)]);
        assert!(!disc.load(Ordering::SeqCst));
        assert!(err.lock().unwrap().is_none());
    }

    #[test]
    fn disarm_sends_set_output_zero_and_verifies_readback() {
        let (transport, state) = MockTransport::new(true, false);
        let safety = SharedSafety::default();
        let disc = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));

        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            disc.clone(),
            err.clone(),
        );
        backend.connect().unwrap();

        // Arm via SharedSafety, open shutter, then disarm.
        safety.set_armed(true);
        backend.set_shutter(true).unwrap();
        assert!(state.lock().unwrap().output_enabled);

        safety.disarm();
        backend.set_shutter(false).expect("disarm should verify 0x81 == 0");
        assert!(backend.is_connected());

        let st = state.lock().unwrap();
        assert!(!st.output_enabled);
        assert_eq!(
            st.ops,
            vec![
                MockOp::SetOutput(0),
                MockOp::GetOutput(0),
                MockOp::SetOutput(1),
                MockOp::SetOutput(0),
                MockOp::GetOutput(0),
            ]
        );
    }

    #[test]
    fn connect_readback_mismatch_disarms_disconnects_and_errors() {
        let (transport, state) = MockTransport::new(true, true);
        let safety = SharedSafety::default();
        safety.set_armed(true);
        let disc = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));

        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            disc.clone(),
            err.clone(),
        );

        let res = backend.connect();
        assert!(res.is_err(), "connect must fail if 0x81 stays 1");
        assert!(!backend.is_connected(), "backend must disconnect on mismatch");
        assert!(!safety.is_armed(), "safety must be disarmed on mismatch");
        assert!(disc.load(Ordering::SeqCst));
        assert!(
            err.lock()
                .unwrap()
                .as_deref()
                .unwrap_or("")
                .contains("read-back mismatch"),
            "shared error should describe read-back mismatch"
        );
        assert_eq!(
            state.lock().unwrap().ops,
            vec![MockOp::SetOutput(0), MockOp::GetOutput(1)]
        );
    }

    #[test]
    fn disarm_readback_mismatch_disarms_disconnects_and_errors() {
        let (transport, state) = MockTransport::new(true, false);
        let safety = SharedSafety::default();
        let disc = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));

        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            disc.clone(),
            err.clone(),
        );
        backend.connect().unwrap();

        safety.set_armed(true);
        backend.set_shutter(true).unwrap();

        // Simulate firmware failing to clear output_enabled on disarm.
        state.lock().unwrap().stuck_output_high = true;

        let res = backend.set_shutter(false);
        assert!(res.is_err(), "disarm must error when 0x81 reads back 1");
        assert!(!backend.is_connected(), "backend must disconnect on mismatch");
        assert!(!safety.is_armed(), "safety must be disarmed on mismatch");
        assert!(disc.load(Ordering::SeqCst));
        assert!(err
            .lock()
            .unwrap()
            .as_deref()
            .unwrap_or("")
            .contains("GET_OUTPUT (0x81) reported 1"));
    }

    #[test]
    fn frame_session_connect_and_disarm_verified_end_to_end() {
        let (transport, state) = MockTransport::new(true, false);
        let safety = SharedSafety::default();
        let mut mgr = UsbOutputManager::new(true, safety.clone());
        let backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            mgr.disconnected_flag.clone(),
            mgr.shared_error.clone(),
        );

        mgr.connect_with_backend(
            "mock-lc".to_string(),
            "Mock LaserCube".to_string(),
            backend,
            25_000,
        )
        .expect("FrameSession connect should succeed");
        assert!(mgr.status().connected);
        assert_eq!(mgr.hardware_max_pps(), Some(64_000));

        // Ensure connect never sent SET_OUTPUT(1) and verified output == 0.
        {
            let st = state.lock().unwrap();
            assert!(!st.output_enabled);
            assert!(!st.ops.contains(&MockOp::SetOutput(1)));
            assert!(st.ops.contains(&MockOp::GetOutput(0)));
        }

        mgr.disconnect();
        assert!(!mgr.status().connected);
    }

    /// No-light investigation: with LASER ON at a 30% cap, a lit test grid sent through the
    /// FrameSession must reach the transport as lit samples (non-zero R/G/B bytes).
    #[test]
    fn laser_on_test_grid_reaches_transport_lit() {
        let (transport, state) = MockTransport::new(false, false);
        let safety = SharedSafety::default();
        safety.set_dimmer(0.30);
        let mut mgr = UsbOutputManager::new(true, safety.clone());
        let backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            mgr.disconnected_flag.clone(),
            mgr.shared_error.clone(),
        );
        mgr.connect_with_backend("mock-lc".into(), "Mock".into(), backend, 25_000)
            .expect("connect");
        safety.set_armed(true);
        mgr.arm().expect("arm");
        safety.set_output_state(OutputState::LaserOn);
        let grid = crate::patterns::generate_pattern(crate::patterns::PatternKind::TestGrid, 0.0);
        assert!(grid.iter().any(crate::safety::is_lit), "pattern itself has lit points");
        let counts = || {
            let s = state.lock().unwrap();
            (s.samples.iter().filter(|x| x.red() > 0 || x.green() > 0 || x.blue() > 0).count(), s.samples.len())
        };
        // Keep feeding frames until a lit sample lands (or the deadline passes).
        wait_until(WAIT, || {
            mgr.send_frame(grid.clone());
            counts().0 > 0
        });
        let (lit, total) = counts();
        mgr.disconnect();
        assert!(total > 0, "nothing written");
        assert!(lit > 0, "LASER ON at 30% wrote {total} samples, none lit");
    }

    // --- LASER ON arm-failure path (server::AppState::laser_on) ---

    use crate::safety::OutputState;
    use crate::server::AppState;
    use std::sync::mpsc;

    /// Runs `AppState::laser_on` on another thread and fails the test if it
    /// does not return promptly (the pre-fix code self-deadlocked here).
    fn laser_on_must_return(state: &Arc<AppState>) {
        let (tx, rx) = mpsc::channel();
        let s = state.clone();
        std::thread::spawn(move || {
            s.laser_on();
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(3))
            .expect("LASER ON hung: arm-failure path deadlocked on the USB mutex");
        // The USB and engine locks must be free again so the watchdog,
        // blackout and disconnect can still run. Other threads (the
        // multi-DAC USB worker) take these locks for single writes, so
        // "free" means free again within a short deadline, not free at
        // this exact instant: a deadlock never frees them.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut usb_free = false;
        let mut engine_free = false;
        while Instant::now() < deadline && !(usb_free && engine_free) {
            usb_free = usb_free || state.usb.try_lock().is_ok();
            engine_free = engine_free || state.inner.try_lock().is_ok();
            if !(usb_free && engine_free) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        assert!(usb_free, "USB mutex still held 2 s after LASER ON");
        assert!(engine_free, "engine mutex still held 2 s after LASER ON");
    }

    fn last_event(state: &AppState) -> String {
        let inner = state.inner.lock().unwrap();
        inner.last_event.clone().unwrap_or_default()
    }

    fn connect_mock(state: &AppState) -> Arc<Mutex<MockState>> {
        connect_mock_at(state, 25_000)
    }

    fn connect_mock_at(state: &AppState, pps: u32) -> Arc<Mutex<MockState>> {
        let (transport, mock) = MockTransport::new(true, false);
        let mut usb = state.usb.lock().unwrap();
        let backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            state.safety.clone(),
            usb.disconnected_flag.clone(),
            usb.shared_error.clone(),
        );
        usb.connect_with_backend("mock-lc".into(), "Mock LaserCube".into(), backend, pps)
            .expect("mock connect");
        assert!(usb.status().connected);
        mock
    }

    /// T22: a running Burn job drops the USB DAC to the Burn point rate
    /// (2 kpps at the 0.02 units/s floor), a cooldown keeps it, and the Show
    /// rate comes back as soon as the job stops. Framing stays at the Show rate.
    #[test]
    fn burn_job_streams_at_the_burn_rate_and_restores_the_show_rate() {
        use crate::burn::BurnStatus;
        use crate::server::OperatorMode;
        let state = AppState::new(true, 0);
        let _mock = connect_mock(&state);
        let tick = |s: &AppState| {
            s.touch_heartbeat();
            s.feeder_tick();
        };
        let set = |s: &AppState, status: BurnStatus, speed: f32| {
            let mut inner = s.inner.lock().unwrap();
            inner.op_mode = OperatorMode::Burn;
            inner.burn.gate_confirmed = true;
            inner.burn.config.speed_units_per_sec = speed;
            inner.burn.status = status;
            inner.burn.current_pass = 1;
        };
        let pps = |s: &AppState| s.usb.lock().unwrap().requested_pps();
        tick(&state);
        assert_eq!(pps(&state), Some(25_000), "Show rate at rest");

        set(&state, BurnStatus::FramingPreview, 0.02);
        tick(&state);
        assert_eq!(pps(&state), Some(25_000), "framing runs at the Show rate");

        set(&state, BurnStatus::Running, 0.02);
        tick(&state);
        assert_eq!(pps(&state), Some(2_000), "0.02 units/s job at 2 kpps");
        assert_eq!(state.safety.burn_motion(), Some(0.02), "stall guard sees the real speed");

        set(&state, BurnStatus::Cooldown, 0.02);
        tick(&state);
        assert_eq!(pps(&state), Some(2_000), "cooldown keeps the Burn rate");

        set(&state, BurnStatus::Running, 0.15);
        tick(&state);
        assert_eq!(pps(&state), Some(15_000), "0.15 units/s honoured at 15 kpps");

        state.inner.lock().unwrap().burn.reset_idle();
        tick(&state);
        assert_eq!(pps(&state), Some(25_000), "Show rate restored when the job stops");
    }

    /// Safety audit 2026-12-17: the PAUSED guard holds at `laser_on_by`
    /// itself, not only at the HTTP handler, even with a cube connected.
    #[test]
    fn paused_cube_never_lights_through_any_laser_on_path() {
        let dir = std::env::temp_dir().join(format!("lc-audit-paused-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::pause::cli(&dir, "set", Some("AUDIT"), None, false).unwrap();
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        state.safety.set_dimmer(1.0);
        state.inner.lock().unwrap().pattern = crate::patterns::PatternKind::TestGrid;
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_ne!(state.safety.output_state(), OutputState::LaserOn, "PAUSED cube went LASER ON");
        for _ in 0..20 {
            state.touch_heartbeat();
            state.feeder_tick();
            std::thread::sleep(Duration::from_millis(8));
        }
        let lit = mock.lock().unwrap().samples.iter().filter(|x| x.red() > 0 || x.green() > 0 || x.blue() > 0).count();
        assert_eq!(lit, 0, "lit samples reached a PAUSED cube");
        // T143: ARMED under a pause is live, so the feeder's first pause poll blacked it out.
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        // Lock cleared: the same path lights again (ARM first, as the operator would).
        crate::pause::cli(&dir, "clear", Some("AUDIT"), None, false).unwrap();
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- T143 (D1 option B): a pause appearing while live blacks out ---

    /// A fresh, unlocked lock folder for one test (never the repo's own PAUSE.json).
    fn pause_root(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("lc-t143-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::pause::cli(&dir, "clear", Some("TEST"), None, false).unwrap();
        dir
    }

    fn write_pause_json(dir: &std::path::Path) {
        let st = crate::pause::PauseState { paused: true, set_at: "2026-12-17 20:00:00Z".into(), set_by: "TEST".into(), reason: "private why".into() };
        crate::pause::write_state(dir, &st).unwrap();
    }

    /// The session log's pause blackouts.
    fn pause_blackouts(state: &AppState) -> Vec<crate::events::SessionEvent> {
        let events = state.events.lock().unwrap().since(0);
        events
            .into_iter()
            .filter(|e| e.kind == "blackout" && e.message.starts_with("Blackout: hardware locked"))
            .collect()
    }

    /// Run the feeder (heartbeat kept fresh) until `pred` holds; false once `timeout` has passed.
    fn feed_until(state: &AppState, timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            state.touch_heartbeat();
            state.feeder_tick();
            if pred() {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Run the feeder for at least `span` (for checks that something does NOT happen).
    fn feed_for(state: &AppState, span: Duration) {
        let _ = feed_until(state, span, || false);
    }

    fn wait_for_set_output_zero(mock: &Arc<Mutex<MockState>>) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !mock.lock().unwrap().ops.contains(&MockOp::SetOutput(0)) {
            assert!(Instant::now() < deadline, "pause blackout never sent SET_OUTPUT(0)");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// POST `path` through the real HTTP handler on an ephemeral loopback
    /// port; returns the status line.
    fn post_status(state: &Arc<AppState>, path: &str) -> String {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv = state.clone();
        let server = std::thread::spawn(move || {
            if let Ok((stream, _)) = listener.accept() {
                let _ = crate::server::handle_connection(stream, &srv, port, &[]);
            }
        });
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        server.join().unwrap();
        out.lines().next().unwrap_or("").to_string()
    }

    /// Spec: PAUSE.json written while LASER ON with lit output blacks the cube
    /// out within 1.5 s through the normal hard blackout (SET_OUTPUT(0), USB
    /// left connected), logs one event naming the source, and ARM stays refused.
    #[test]
    fn t143_pause_appearing_while_laser_on_blacks_out_within_1_5_s() {
        let dir = pause_root("live");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        live_on(&state);
        assert!(
            feed_until(&state, Duration::from_secs(5), || lit_samples(&mock) > 0),
            "LASER ON never wrote lit samples"
        );
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        mock.lock().unwrap().ops.clear();

        write_pause_json(&dir);
        let spec = crate::server::LOCK_BLACKOUT_SPEC;
        assert!(
            feed_until(&state, spec, || state.safety.output_state() == OutputState::Disarmed),
            "still {:?} {:?} after PAUSE.json appeared", spec,
            state.safety.output_state()
        );
        // The normal hard blackout reached the cube, and USB stays connected.
        wait_for_set_output_zero(&mock);
        assert!(!mock.lock().unwrap().output_enabled, "cube output still enabled");
        assert!(state.usb.lock().unwrap().status().connected, "the pause blackout disconnected USB");
        // Nothing lit goes out after it.
        feed_for(&state, Duration::from_millis(100));
        mock.lock().unwrap().samples.clear();
        feed_for(&state, Duration::from_millis(100));
        assert_eq!(lit_samples(&mock), 0, "lit samples after the pause blackout");
        // One event, through the same log every blackout uses, naming the source.
        let ev = pause_blackouts(&state);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert_eq!(ev[0].source, crate::events::EventSource::Engine);
        assert_eq!(ev[0].message, "Blackout: hardware locked (PAUSE.json) · was LASER ON");
        assert_eq!(ev[0].count, 1);
        // ARM (real HTTP route) and LASER ON stay refused while paused.
        let status = post_status(&state, "/api/arm_step");
        assert!(status.contains("423"), "ARM not refused while paused: {status}");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let status = post_status(&state, "/api/laser_on");
        assert!(status.contains("423"), "LASER ON not refused while paused: {status}");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// While the pause stays, the feeder never blacks out again (nothing is
    /// live, and ARM / LASER ON are refused); the log names the source, never
    /// a STATUS.md reason. A pause that clears and appears again counts anew.
    #[test]
    fn t143_pause_blacks_out_once_per_appearance_not_every_poll() {
        let dir = pause_root("once");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        live_on(&state);
        feed_for(&state, Duration::from_millis(50));
        mock.lock().unwrap().ops.clear();

        write_pause_json(&dir);
        assert!(
            feed_until(&state, Duration::from_secs(5), || state.safety.output_state() == OutputState::Disarmed),
            "pause never blacked out"
        );
        wait_for_set_output_zero(&mock);
        mock.lock().unwrap().ops.clear();

        // Pause stays for more than two polls, with ARM and LASER ON tried in between.
        feed_for(&state, crate::server::PAUSE_POLL + Duration::from_millis(200));
        assert!(post_status(&state, "/api/arm_step").contains("423"));
        laser_on_must_return(&state);
        feed_for(&state, crate::server::PAUSE_POLL + Duration::from_millis(200));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let ev = pause_blackouts(&state);
        assert_eq!(ev.len(), 1, "repeated pause blackouts: {ev:?}");
        assert_eq!(ev[0].count, 1, "{ev:?}");
        assert_eq!(ev[0].message, "Blackout: hardware locked (PAUSE.json) · was LASER ON");
        assert!(!ev[0].message.contains("private why"));
        let ops = mock.lock().unwrap().ops.clone();
        assert!(!ops.contains(&MockOp::SetOutput(0)), "SET_OUTPUT(0) repeated while paused and dark: {ops:?}");
        assert!(state.usb.lock().unwrap().status().connected);

        // Cleared, live again, then the file is deleted (fail-safe): one more blackout.
        crate::pause::cli(&dir, "clear", Some("TEST"), None, false).unwrap();
        live_on(&state);
        std::fs::remove_file(dir.join(crate::pause::PAUSE_FILE)).unwrap();
        assert!(
            feed_until(&state, Duration::from_secs(5), || state.safety.output_state() == OutputState::Disarmed),
            "second pause never blacked out"
        );
        let ev = pause_blackouts(&state);
        assert_eq!(ev.len(), 2, "{ev:?}");
        assert_eq!(ev[1].message, "Blackout: hardware locked (PAUSE.json missing) · was LASER ON");
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The simulator (no `--allow-usb`) is never paused, so a pause never
    /// blacks it out; a USB engine on the same pause root does go dark.
    #[test]
    fn t143_simulator_is_not_blacked_out_by_a_pause() {
        let dir = pause_root("sim");
        write_pause_json(&dir);
        let sim = AppState::new(false, 0);
        *sim.pause_dir.lock().unwrap() = Some(dir.clone());
        sim.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&sim);
        assert_eq!(sim.safety.output_state(), OutputState::LaserOn);

        // Control: a USB engine that was live when this pause appeared goes dark.
        let usb = AppState::new(true, 0);
        *usb.pause_dir.lock().unwrap() = Some(dir.clone());
        usb.safety.set_output_state(OutputState::LaserOn);
        assert!(feed_until(&usb, Duration::from_secs(5), || usb.safety.output_state() == OutputState::Disarmed));
        assert_eq!(pause_blackouts(&usb).len(), 1);

        // The simulator, fed past a whole poll period, stays LASER ON.
        feed_for(&sim, crate::server::PAUSE_POLL + Duration::from_millis(300));
        assert!(!sim.check_pause_blackout());
        assert_eq!(sim.safety.output_state(), OutputState::LaserOn);
        assert!(pause_blackouts(&sim).is_empty());
        assert_eq!(sim.paused_reason(), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- PROPOSAL: lock-watch thread (docs/proposals/lock-watch-thread.md) ----
    // `LOCK_WATCH_THREAD` is false, so nothing below changes how `serve` runs.

    /// Lit until the feeder hangs, then lock-watch tests start from LASER ON.
    fn live_then_hang_feeder(tag: &str) -> (std::path::PathBuf, Arc<AppState>, Arc<Mutex<MockState>>) {
        let dir = pause_root(tag);
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        live_on(&state);
        let _feeder = crate::server::spawn_feeder_with_hang(state.clone(), Some(Duration::from_millis(300)));
        let t0 = Instant::now();
        while lit_samples(&mock) == 0 {
            assert!(t0.elapsed() < Duration::from_secs(3), "LASER ON never wrote lit samples");
            std::thread::sleep(Duration::from_millis(5));
        }
        // Past the hang point, plus a margin for the last tick in flight.
        std::thread::sleep(Duration::from_millis(500));
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        (dir, state, mock)
    }

    /// The gap the proposal closes: the lock check runs only inside the
    /// feeder, so a lock written after the feeder hangs is never seen and the
    /// engine stays LASER ON. (The cube is then fed nothing; what it emits
    /// with output still enabled is a hardware question, see the proposal.)
    #[test]
    fn lock_watch_gap_today_a_hung_feeder_never_sees_a_new_lock() {
        let (dir, state, _mock) = live_then_hang_feeder("gap");
        write_pause_json(&dir);
        std::thread::sleep(crate::server::LOCK_BLACKOUT_SPEC * 3);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn, "today's feeder-only check should miss this");
        assert!(pause_blackouts(&state).is_empty());
        // The proposed pass catches it.
        assert!(state.lock_watch_pass());
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With the lock-watch thread, a hung feeder no longer matters: DISARMED
    /// within `LOCK_BLACKOUT_SPEC`, SET_OUTPUT(0) reaches the cube, USB stays
    /// connected, one event naming the source and the lock-watch path.
    #[test]
    fn lock_watch_blacks_out_within_spec_while_the_feeder_is_hung() {
        let (dir, state, mock) = live_then_hang_feeder("hung");
        let _watch = crate::server::spawn_lock_watch(state.clone());
        mock.lock().unwrap().ops.clear();
        let t0 = Instant::now();
        write_pause_json(&dir);
        while state.safety.output_state() != OutputState::Disarmed {
            assert!(t0.elapsed() < Duration::from_secs(3), "lock watch never blacked out");
            std::thread::sleep(Duration::from_millis(1));
        }
        let took = t0.elapsed();
        eprintln!("lock-watch latency with a hung feeder: {} ms", took.as_millis());
        assert!(took <= crate::server::LOCK_BLACKOUT_SPEC, "{took:?} > {:?}", crate::server::LOCK_BLACKOUT_SPEC);
        wait_for_set_output_zero(&mock);
        assert!(!mock.lock().unwrap().output_enabled, "cube output still enabled");
        assert!(state.usb.lock().unwrap().status().connected, "lock watch disconnected USB");
        let ev = pause_blackouts(&state);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert_eq!(ev[0].message, "Blackout: hardware locked (PAUSE.json) · was LASER ON · lock watch");
        // Locked and dark: later passes do nothing.
        std::thread::sleep(crate::server::PAUSE_POLL * 2);
        assert_eq!(pause_blackouts(&state).len(), 1);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The software blank does not wait for locks: with `usb` held by another
    /// thread (a stuck USB write), the pass disarms the SafetyFilter at once;
    /// SET_OUTPUT(0) follows as soon as the lock is free.
    #[test]
    fn lock_watch_disarms_before_waiting_on_a_held_usb_lock() {
        let dir = pause_root("held");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        live_on(&state);
        assert!(feed_until(&state, Duration::from_secs(5), || lit_samples(&mock) > 0), "never lit");
        mock.lock().unwrap().ops.clear();
        // The feeder's own lock check just used the shared PAUSE_POLL slot.
        std::thread::sleep(crate::server::PAUSE_POLL);
        write_pause_json(&dir);
        let guard = state.usb.lock().unwrap();
        let s = state.clone();
        let pass = std::thread::spawn(move || s.lock_watch_pass());
        let t0 = Instant::now();
        while state.safety.output_state() != OutputState::Disarmed {
            assert!(t0.elapsed() < Duration::from_millis(500), "not disarmed while usb was held");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(!mock.lock().unwrap().ops.contains(&MockOp::SetOutput(0)), "SET_OUTPUT(0) can't have gone out yet");
        drop(guard);
        assert!(pass.join().unwrap());
        // The hard cut goes out on the next feeder pass, as for every blackout.
        feed_for(&state, Duration::from_millis(100));
        wait_for_set_output_zero(&mock);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Fail-safe: an unreadable PAUSE.json and a deleted one both lock, so
    /// both black out a live cube through the lock-watch pass.
    #[test]
    fn lock_watch_treats_unreadable_or_missing_lock_files_as_locked() {
        for (tag, corrupt) in [("corrupt", true), ("missing", false)] {
            let dir = pause_root(tag);
            let state = AppState::new(true, 0);
            *state.pause_dir.lock().unwrap() = Some(dir.clone());
            let mock = connect_mock(&state);
            live_on(&state);
            assert!(feed_until(&state, Duration::from_secs(5), || lit_samples(&mock) > 0), "{tag}: never lit");
            mock.lock().unwrap().ops.clear();
            let file = dir.join(crate::pause::PAUSE_FILE);
            if corrupt {
                std::fs::write(&file, b"{ not json").unwrap();
            } else {
                std::fs::remove_file(&file).unwrap();
            }
            std::thread::sleep(crate::server::PAUSE_POLL);
            assert!(state.lock_watch_pass(), "{tag}: no blackout");
            assert_eq!(state.safety.output_state(), OutputState::Disarmed, "{tag}");
            feed_for(&state, Duration::from_millis(100));
            wait_for_set_output_zero(&mock);
            state.usb.lock().unwrap().disconnect();
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Never in the simulator, never while DISARMED, and never more than one
    /// file read per `PAUSE_POLL`.
    #[test]
    fn lock_watch_ignores_the_simulator_and_disarmed_engines() {
        let dir = pause_root("idle");
        write_pause_json(&dir);
        let sim = AppState::new(false, 0);
        *sim.pause_dir.lock().unwrap() = Some(dir.clone());
        sim.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&sim);
        assert!(!sim.lock_watch_pass());
        assert_eq!(sim.safety.output_state(), OutputState::LaserOn);
        let usb = AppState::new(true, 0);
        *usb.pause_dir.lock().unwrap() = Some(dir.clone());
        assert_eq!(usb.safety.output_state(), OutputState::Disarmed);
        assert!(!usb.lock_watch_pass());
        assert!(pause_blackouts(&usb).is_empty());
        // Rate limit: a pass right after another reads nothing and does nothing.
        usb.safety.set_output_state(OutputState::LaserOn);
        assert!(usb.lock_watch_pass());
        usb.safety.set_output_state(OutputState::LaserOn);
        assert!(!usb.lock_watch_pass(), "second pass inside PAUSE_POLL must not read again");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With `--multi-dac`, the pause blackout is the same T133 hard cut the
    /// UI's BLACKOUT runs: every DAC disarmed and cut, SET_OUTPUT(0) to the cube.
    #[test]
    fn t143_pause_blackout_hard_cuts_every_dac_with_multi_dac() {
        let dir = pause_root("multi");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        state.enable_multi_dac();
        live_on(&state);
        feed_for(&state, Duration::from_millis(50));
        mock.lock().unwrap().ops.clear();

        write_pause_json(&dir);
        assert!(
            feed_until(&state, Duration::from_secs(5), || state.safety.output_state() == OutputState::Disarmed),
            "pause never blacked out the multi-DAC engine"
        );
        let all_cut = || {
            let router = state.multi_dac.lock().unwrap();
            let sts = router.as_ref().unwrap().statuses();
            sts.len() == 3 && sts.iter().all(|s| !s.armed && s.hard_cuts >= 1)
        };
        let deadline = Instant::now() + Duration::from_secs(3);
        while !all_cut() {
            assert!(Instant::now() < deadline, "not every DAC was hard cut");
            std::thread::sleep(Duration::from_millis(5));
        }
        wait_for_set_output_zero(&mock);
        assert_eq!(pause_blackouts(&state).len(), 1);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- T195: the universal hardware lock ---

    /// T195 latency: with the real feeder thread (not hand-driven ticks), a
    /// lock written while LASER ON blacks out within `LOCK_BLACKOUT_SPEC`
    /// (PAUSE_POLL 250 ms + one 16 ms feeder tick + the hard blackout).
    /// Measured over 12 appearances; the worst is printed for the record.
    #[test]
    fn t195_lock_detection_latency_is_bounded_with_the_real_feeder() {
        let dir = pause_root("latency");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        let _feeder = crate::server::spawn_feeder(state.clone());
        let beat = {
            let s = state.clone();
            std::thread::spawn(move || {
                for _ in 0..4000 {
                    s.touch_heartbeat();
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        let mut worst = Duration::ZERO;
        let mut all = Vec::new();
        for i in 0..12 {
            crate::pause::cli(&dir, "clear", Some("TEST"), None, false).unwrap();
            live_on(&state);
            // Vary the phase against the poll clock.
            std::thread::sleep(Duration::from_millis(40 + 23 * i));
            assert_eq!(state.safety.output_state(), OutputState::LaserOn);
            let t0 = Instant::now();
            write_pause_json(&dir);
            while state.safety.output_state() != OutputState::Disarmed {
                assert!(t0.elapsed() < Duration::from_secs(3), "lock never blacked out (trial {i})");
                std::thread::sleep(Duration::from_millis(1));
            }
            let took = t0.elapsed();
            all.push(took.as_millis());
            worst = worst.max(took);
        }
        eprintln!("T195 lock->blackout latency over 12 trials (ms): {all:?}, worst {} ms", worst.as_millis());
        assert!(worst <= crate::server::LOCK_BLACKOUT_SPEC, "worst {worst:?} > {:?}", crate::server::LOCK_BLACKOUT_SPEC);
        wait_for_set_output_zero(&mock);
        drop(beat);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T195: no control path lights a locked cube. Locked while LASER ON, the
    /// cube blacks out; then the UI/API, OSC, DMX, MIDI, timecode, mode and
    /// burn paths are all driven, and nothing arms and no lit sample is written.
    #[test]
    fn t195_every_control_path_leaves_a_locked_cube_dark() {
        use crate::events::EventSource as Src;
        let dir = pause_root("paths");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        state.enable_multi_dac();
        live_on(&state);
        assert!(feed_until(&state, Duration::from_secs(5), || lit_samples(&mock) > 0));
        mock.lock().unwrap().ops.clear();
        crate::pause::cli(&dir, "set", Some("DAVE"), Some("test"), false).unwrap();
        assert!(feed_until(&state, crate::server::LOCK_BLACKOUT_SPEC, || state.safety.output_state() == OutputState::Disarmed));
        // Count from the moment the lock blackout reached the cube (the USB
        // worker closed the shutter), not from the engine state flip: under a
        // loaded CI runner the worker could still write one chunk it had
        // filled before the disarm, and that chunk is not a control path.
        // How fast the lock blacks out is t195_lock_detection_latency_*'s job.
        wait_for_set_output_zero(&mock);
        feed_for(&state, Duration::from_millis(60));
        mock.lock().unwrap().samples.clear();

        // HTTP (the console and any script): ARM and LASER ON are 423.
        for path in ["/api/arm_step", "/api/laser_on"] {
            assert!(post_status(&state, path).contains("423"), "{path} not refused");
        }
        // Direct engine calls from every source.
        for src in [Src::Ui, Src::Osc, Src::Engine] {
            state.laser_on_by(src);
        }
        // An ARMED state forced underneath (as a bug elsewhere might) still never lights.
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_ne!(state.safety.output_state(), OutputState::LaserOn);
        // OSC, DMX, MIDI and timecode: cues, gain, mode, tempo.
        state.trigger_cue_by(Src::Osc, 2);
        crate::dmx::apply_dmx_actions(&state, &[crate::dmx::DmxAction::SetGain(1.0), crate::dmx::DmxAction::SelectCue(3)]);
        crate::midi::apply_midi_actions(&state, &[crate::midi::MidiAction::SelectCue(1), crate::midi::MidiAction::SetGain(1.0), crate::midi::MidiAction::TempoBpm(128.0)]);
        crate::timecode::apply_timecode_actions(&state, &[crate::timecode::TimecodeAction::FireCue { cue_id: 2, crossfade_ms: 0, at_tc_ms: 0 }]);
        state.safety.set_dimmer(1.0);
        feed_for(&state, Duration::from_millis(600));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed, "something re-armed a locked cube");
        assert_eq!(lit_samples(&mock), 0, "lit samples reached a locked cube");
        assert!(!mock.lock().unwrap().output_enabled, "cube output enabled while locked");
        let router = state.multi_dac.lock().unwrap();
        assert!(router.as_ref().unwrap().statuses().iter().all(|s| !s.armed), "a DAC is armed while locked");
        drop(router);
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T195 reboot: a fresh engine (a restart or a reboot of Nick's PC) on a
    /// locked folder starts locked: DISARMED, ARM 423. Clearing unlocks without a restart.
    #[test]
    fn t195_lock_survives_an_engine_restart() {
        let dir = pause_root("reboot");
        crate::pause::cli(&dir, "set", Some("DAVE"), None, false).unwrap();
        let first = AppState::new(true, 0);
        *first.pause_dir.lock().unwrap() = Some(dir.clone());
        assert!(first.paused_reason().is_some());
        drop(first);
        let second = AppState::new(true, 0);
        *second.pause_dir.lock().unwrap() = Some(dir.clone());
        let _mock = connect_mock(&second);
        assert_eq!(second.safety.output_state(), OutputState::Disarmed);
        assert!(post_status(&second, "/api/arm_step").contains("423"));
        crate::pause::cli(&dir, "clear", Some("DAVE"), None, false).unwrap();
        assert!(post_status(&second, "/api/arm_step").contains("200"));
        second.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T195: a lock that arrives from origin/main (the background watcher's
    /// verdict) while live blacks out through the same path, naming the source.
    #[test]
    fn t195_origin_main_lock_appearing_while_live_blacks_out() {
        let dir = pause_root("origin-live");
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(dir.clone());
        let mock = connect_mock(&state);
        live_on(&state);
        feed_for(&state, Duration::from_millis(50));
        *state.origin_lock.lock().unwrap() = crate::pause::OriginLock::Locked(crate::pause::LockSource::OriginSet {
            set_at: "2026-12-18 09:00:00Z".into(),
            set_by: "MICKEY".into(),
            reason: String::new(),
        });
        assert!(feed_until(&state, crate::server::LOCK_BLACKOUT_SPEC, || state.safety.output_state() == OutputState::Disarmed));
        wait_for_set_output_zero(&mock);
        let ev = pause_blackouts(&state);
        assert_eq!(ev.len(), 1, "{ev:?}");
        assert_eq!(ev[0].message, "Blackout: hardware locked (origin/main PAUSE.json) · was LASER ON");
        state.usb.lock().unwrap().disconnect();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T195: the background watcher starts Pending (locked), then lands the
    /// real origin/main verdict from a temp git remote.
    #[test]
    fn t195_origin_watcher_lands_its_first_verdict() {
        use std::process::Command;
        let d = std::env::temp_dir().join(format!("lc-t195-watch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("up")).unwrap();
        let git = |dir: &std::path::Path, args: &[&str]| {
            assert!(Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success());
        };
        let up = d.join("up");
        git(&up, &["init", "-q"]);
        crate::pause::cli(&up, "set", Some("MICKEY"), None, false).unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "lock"]);
        git(&d, &["clone", "-q", "up", "work"]);
        let work = d.join("work");
        crate::pause::cli(&work, "clear", Some("NICK-PC"), None, false).unwrap(); // local copy says unlocked
        let state = AppState::new(true, 0);
        *state.pause_dir.lock().unwrap() = Some(work.clone());
        let _w = crate::server::spawn_origin_lock_watcher(state.clone(), work.clone());
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let o = state.origin_lock.lock().unwrap().clone();
            match o {
                crate::pause::OriginLock::Pending => {}
                crate::pause::OriginLock::Locked(_) => break,
                other => panic!("unexpected origin verdict {other:?}"),
            }
            assert!(Instant::now() < deadline, "watcher never answered");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(state.paused_reason().unwrap().starts_with("Hardware locked on origin/main by MICKEY"));
        let _ = std::fs::remove_dir_all(&d);
    }

    /// Safety audit: soft blank never turns anything on. From DISARMED or
    /// ARMED it changes nothing; from LASER ON it only goes to ARMED.
    #[test]
    fn soft_blank_never_raises_the_output_state() {
        let state = AppState::new(true, 0);
        let _mock = connect_mock(&state);
        state.safety.disarm();
        assert!(!state.soft_blank_by(crate::events::EventSource::Ui, None));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        state.safety.set_output_state(OutputState::Armed);
        assert!(!state.soft_blank_by(crate::events::EventSource::Ui, None));
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        state.safety.set_output_state(OutputState::LaserOn);
        assert!(state.soft_blank_by(crate::events::EventSource::Ui, None));
        assert_eq!(state.safety.output_state(), OutputState::Armed);
    }

    /// No-light investigation, full server path: AppState LASER ON with the test grid at 30%,
    /// driven by feeder_tick like the live engine, must write lit samples to the transport.
    #[test]
    fn feeder_laser_on_test_grid_writes_lit_samples() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        state.safety.set_dimmer(0.30);
        state.inner.lock().unwrap().pattern = crate::patterns::PatternKind::TestGrid;
        state.safety.set_armed(true);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        tick_until(&state, WAIT, || lit_samples(&mock) > 0);
        let (lit, total) = {
            let s = mock.lock().unwrap();
            (s.samples.iter().filter(|x| x.red() > 0 || x.green() > 0 || x.blue() > 0).count(), s.samples.len())
        };
        state.usb.lock().unwrap().disconnect();
        assert!(total > 0, "nothing written");
        assert!(lit > 0, "feeder LASER ON at 30% wrote {total} samples, none lit");
    }

    fn lit_samples(mock: &Arc<Mutex<MockState>>) -> usize {
        mock.lock()
            .unwrap()
            .samples
            .iter()
            .filter(|x| x.red() > 0 || x.green() > 0 || x.blue() > 0)
            .count()
    }

    fn live_on(state: &Arc<AppState>) {
        state.safety.set_dimmer(0.30);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    #[test]
    fn soft_blank_cue_change_and_dimmer_zero_never_send_set_output_zero() {
        // T59: stage transitions never send SET_OUTPUT(0) (suspected US re-latch).
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        live_on(&state);
        // Lit samples only flow once the arm sequence (clear ring, SET_OUTPUT(1)) is done.
        assert!(tick_until(&state, WAIT, || lit_samples(&mock) > 0), "LASER ON never lit");
        mock.lock().unwrap().ops.clear();

        for id in [2, 4, 11, 1] {
            state.trigger_cue_by(crate::events::EventSource::Ui, id);
            run_feeder(&state, 3);
        }
        state.safety.set_dimmer(0.0);
        run_feeder(&state, 5);
        state.safety.set_dimmer(0.30);
        assert!(state.soft_blank_by(crate::events::EventSource::Ui, Some("stage change")));
        let soft_at = Instant::now();
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        let lit_before = lit_samples(&mock);
        // Settled: a dark chunk landed after the soft blank. Only the chunk in
        // flight at the soft blank may still be lit; every later one is
        // produced blanked.
        let settled = tick_until(&state, WAIT, || {
            mock.lock().unwrap().writes.iter().any(|w| w.at > soft_at && w.peak == 0)
        });
        assert!(settled, "no dark chunk after the soft blank");
        // Blanked: nothing lit went out after the soft blank settled (over at
        // least three more chunks, so the check is never vacuous on a slow runner).
        mock.lock().unwrap().samples.clear();
        let n0 = write_count(&mock);
        assert!(tick_until(&state, WAIT, || write_count(&mock) >= n0 + 3), "output stopped after the soft blank");
        assert_eq!(lit_samples(&mock), 0, "soft blank still wrote lit samples");
        assert!(lit_before > 0);

        // Resume is LASER ON again, still without SET_OUTPUT(0).
        laser_on_must_return(&state);
        tick_until(&state, WAIT, || lit_samples(&mock) > 0);
        assert!(lit_samples(&mock) > 0, "LASER ON after a soft blank wrote nothing lit");

        let m = mock.lock().unwrap();
        assert!(
            !m.ops.contains(&MockOp::SetOutput(0)),
            "soft blank / cue / dimmer sent SET_OUTPUT(0): {:?}",
            m.ops
        );
        assert!(m.output_enabled, "cube output was switched off");
        drop(m);
        assert!(state.live_snapshot().relatch_risk.is_none());
        state.usb.lock().unwrap().disconnect();
    }

    #[test]
    fn hard_blackout_still_sends_set_output_zero_and_flags_relatch() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        live_on(&state);
        // Lit and streaming: the arm sequence is done before the blackout.
        assert!(tick_until(&state, WAIT, || lit_samples(&mock) > 0), "LASER ON never lit");
        assert!(state.live_snapshot().relatch_risk.is_none());
        mock.lock().unwrap().ops.clear();

        state.blackout_by(crate::events::EventSource::Ui, None);
        let sent = wait_until(WAIT, || mock.lock().unwrap().ops.contains(&MockOp::SetOutput(0)));
        assert!(sent, "hard BLACKOUT never sent SET_OUTPUT(0)");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(!mock.lock().unwrap().output_enabled);
        let note = state.live_snapshot().relatch_risk.expect("relatch note after hard blackout");
        assert!(note.contains("green RESET"), "{note}");
        assert!(!note.contains("Use Blank"), "stale T59 advice: {note}");
        assert!(note.contains("BLACKOUT stays the safety stop"), "{note}");
        state.usb.lock().unwrap().disconnect();
    }

    #[test]
    fn soft_blank_never_arms_and_is_a_no_op_when_not_lit() {
        let state = AppState::new(false, 0);
        assert!(!state.soft_blank_by(crate::events::EventSource::Ui, None));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        state.safety.set_output_state(OutputState::Armed);
        assert!(!state.soft_blank_by(crate::events::EventSource::Osc, None));
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        // The simulator never sets the relatch note.
        state.blackout_by(crate::events::EventSource::Ui, None);
        assert!(state.live_snapshot().relatch_risk.is_none());
    }

    struct FakeCam(Mutex<Option<crate::live::CamTelemetry>>);
    impl crate::live::EmissionSensor for FakeCam {
        fn read(&self, _now_ms: u64) -> Option<crate::live::CamTelemetry> {
            self.0.lock().unwrap().clone()
        }
    }

    #[test]
    fn relatch_note_clears_only_on_camera_light_after_the_blackout() {
        let cam = Arc::new(FakeCam(Mutex::new(None)));
        struct Shared(Arc<FakeCam>);
        impl crate::live::EmissionSensor for Shared {
            fn read(&self, now_ms: u64) -> Option<crate::live::CamTelemetry> {
                self.0.read(now_ms)
            }
        }
        let state = AppState::with_camera(true, 0, Box::new(Shared(cam.clone())));
        let _mock = connect_mock(&state);
        live_on(&state);
        let light = |age_s: f64| crate::live::CamTelemetry {
            verdict: "LIGHT".into(),
            detail: String::new(),
            peak: 200,
            ts: String::new(),
            age_s,
            stale: false,
        };
        state.blackout_by(crate::events::EventSource::Ui, None);
        std::thread::sleep(Duration::from_millis(30));
        // A LIGHT frame taken before the blackout doesn't clear it.
        *cam.0.lock().unwrap() = Some(light(5.0));
        assert!(state.live_snapshot().relatch_risk.is_some());
        // A DARK frame after it doesn't either.
        *cam.0.lock().unwrap() = Some(crate::live::CamTelemetry { verdict: "DARK".into(), ..light(0.0) });
        assert!(state.live_snapshot().relatch_risk.is_some());
        // A fresh LIGHT frame does, and it stays cleared.
        *cam.0.lock().unwrap() = Some(light(0.0));
        assert!(state.live_snapshot().relatch_risk.is_none());
        *cam.0.lock().unwrap() = None;
        assert!(state.live_snapshot().relatch_risk.is_none());
        state.usb.lock().unwrap().disconnect();
    }

    /// Light the cube on a mock, then make its next write fail (an unplug) and
    /// let the feeder handle the fault. Returns the start of the feeder tick
    /// that handled it (and armed any reconnect backoff): a lower bound on the
    /// fault time that holds however late this thread is scheduled.
    fn fault_out(state: &Arc<AppState>, mock: &Arc<Mutex<MockState>>) -> Instant {
        live_on(state);
        mock.lock().unwrap().fail_writes = true;
        let deadline = Instant::now() + WAIT;
        loop {
            let tick_at = Instant::now();
            state.touch_heartbeat();
            state.feeder_tick();
            // The feeder drops the session once it has handled the fault.
            if state.usb.lock().unwrap().session.is_none() {
                assert_eq!(state.safety.output_state(), OutputState::Disarmed);
                return tick_at;
            }
            assert!(Instant::now() < deadline, "mock session never dropped");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    type Mocks = Arc<Mutex<Vec<Arc<Mutex<MockState>>>>>;

    /// Connector that fails `fail_first` times, then opens a fresh mock cube.
    fn mock_connector(state: &Arc<AppState>, fail_first: usize) -> (Mocks, Arc<Mutex<Vec<Instant>>>) {
        let mocks: Mocks = Arc::new(Mutex::new(Vec::new()));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (m, c) = (mocks.clone(), calls.clone());
        *state.usb_connector.lock().unwrap() = Box::new(move |usb: &mut UsbOutputManager, pps| {
            c.lock().unwrap().push(Instant::now());
            if c.lock().unwrap().len() <= fail_first {
                return Err("No LaserCube USB (0x1fc9:0x04d8) device found".into());
            }
            usb.safety.disarm();
            let (transport, mock) = MockTransport::new(true, false);
            m.lock().unwrap().push(mock);
            let backend = VerifiedLaserCubeBackend::with_opener(
                Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
                usb.safety.clone(),
                usb.disconnected_flag.clone(),
                usb.shared_error.clone(),
            );
            usb.connect_with_backend("mock-lc2".into(), "Mock LaserCube 2".into(), backend, pps)
        });
        (mocks, calls)
    }

    #[test]
    fn auto_reconnect_on_by_default() {
        // T47: Dave chose auto-reconnect; a fresh engine starts with it on.
        let state = AppState::new(true, 0);
        assert!(state.usb_auto_reconnect.load(Ordering::SeqCst));
    }

    #[test]
    fn auto_reconnect_switched_off_keeps_manual_reconnect() {
        let state = AppState::new(true, 0);
        state.usb_auto_reconnect.store(false, Ordering::SeqCst);
        let mock = connect_mock(&state);
        let (_mocks, calls) = mock_connector(&state, 0);
        *state.reconnect.lock().unwrap() = crate::reconnect::ReconnectPolicy::new(5, 20);
        fault_out(&state, &mock);
        run_feeder(&state, 10);
        assert!(calls.lock().unwrap().is_empty(), "reconnected with the flag off");
        assert!(!state.usb.lock().unwrap().status().connected);
    }

    #[test]
    fn auto_reconnect_backs_off_reconnects_disarmed_and_verifies_readback() {
        let state = AppState::new(true, 0);
        state.usb_auto_reconnect.store(true, Ordering::SeqCst);
        *state.reconnect.lock().unwrap() = crate::reconnect::ReconnectPolicy::new(40, 400);
        let mock = connect_mock(&state);
        let (mocks, calls) = mock_connector(&state, 2);
        let fault_tick = fault_out(&state, &mock);

        let deadline = Instant::now() + WAIT;
        let mut ticks = Vec::new();
        while !state.usb.lock().unwrap().status().connected {
            assert!(Instant::now() < deadline, "never reconnected");
            assert_ne!(state.safety.output_state(), OutputState::LaserOn);
            ticks.push(Instant::now());
            state.touch_heartbeat();
            state.feeder_tick();
            std::thread::sleep(Duration::from_millis(4));
        }
        // Two failures then success, spaced 40 ms, 80 ms, 160 ms apart (backoff).
        // T141: each gap is measured from the start of the feeder tick that made
        // the previous attempt. The policy stamps its clock inside that tick, so
        // the gap is at least the backoff however long this thread was
        // preempted between the stamp and the connector call (the old reference,
        // the previous call itself, failed a correct policy under load).
        let calls = calls.lock().unwrap().clone();
        assert_eq!(calls.len(), 3);
        let tick_of = |c: Instant| *ticks.iter().rev().find(|&&t| t <= c).expect("call outside a feeder tick");
        assert!(calls[0].duration_since(fault_tick) >= Duration::from_millis(30));
        assert!(calls[1].duration_since(tick_of(calls[0])) >= Duration::from_millis(75));
        assert!(calls[2].duration_since(tick_of(calls[1])) >= Duration::from_millis(155));

        // Never armed: DISARMED, SET_OUTPUT(0) + 0x81 == 0 on the new cube, no SET_OUTPUT(1).
        run_feeder(&state, 5);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let m = mocks.lock().unwrap()[0].clone();
        let st = m.lock().unwrap();
        assert!(!st.output_enabled, "reconnect left cube output on");
        assert!(st.ops.contains(&MockOp::SetOutput(0)));
        assert!(st.ops.contains(&MockOp::GetOutput(0)), "no 0x81 read-back: {:?}", st.ops);
        assert!(!st.ops.contains(&MockOp::SetOutput(1)), "reconnect armed the cube: {:?}", st.ops);
        drop(st);
        assert!(!state.reconnect.lock().unwrap().pending());
        state.usb.lock().unwrap().disconnect();
    }

    #[test]
    fn manual_disconnect_never_triggers_auto_reconnect() {
        let state = AppState::new(true, 0);
        state.usb_auto_reconnect.store(true, Ordering::SeqCst);
        *state.reconnect.lock().unwrap() = crate::reconnect::ReconnectPolicy::new(5, 20);
        let _mock = connect_mock(&state);
        let (_mocks, calls) = mock_connector(&state, 0);
        state.usb.lock().unwrap().disconnect();
        run_feeder(&state, 10);
        assert!(calls.lock().unwrap().is_empty(), "an operator disconnect was undone");
    }

    #[test]
    fn live_shows_output_off_and_nothing_lit_within_200ms_of_blackout() {
        // T65: /api/live kept the last lit frame and output=on after a blackout.
        for osc in [false, true] {
            let state = AppState::new(true, 0);
            let _mock = connect_mock(&state);
            live_on(&state);
            tick_until(&state, WAIT, || {
                let live = state.live_snapshot();
                live.cube_output_enabled == Some(true) && live.last_frame_lit > 0
            });
            let before = state.live_snapshot();
            assert_eq!(before.cube_output_enabled, Some(true), "{before:?}");
            assert!(before.last_frame_lit > 0);
            let src = if osc { crate::events::EventSource::Osc } else { crate::events::EventSource::Ui };
            let t0 = Instant::now();
            state.blackout_by(src, None);
            // No feeder ticks: the read-back on disarm alone must update the monitor.
            loop {
                let live = state.live_snapshot();
                if live.cube_output_enabled == Some(false) && live.last_frame_lit == 0 && live.peak_g == 0 {
                    break;
                }
                assert!(
                    t0.elapsed() < Duration::from_millis(200),
                    "osc={osc}: /api/live still shows output={:?} lit={} peak_g={} after {:?}",
                    live.cube_output_enabled,
                    live.last_frame_lit,
                    live.peak_g,
                    t0.elapsed()
                );
                std::thread::sleep(Duration::from_millis(5));
            }
            state.usb.lock().unwrap().disconnect();
        }
    }

    #[test]
    fn laser_on_after_usb_fault_blacks_out_without_deadlock() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);

        // Go live, then simulate an unplug: the session's next data write fails
        // fatally, which records the fault, disarms safety and ends the
        // session. There is no feeder thread in this test, so the dead session
        // is never cleared, which holds open the ~16 ms window the Gate 3 run
        // hit (operator re-arms and presses LASER ON before the feeder runs).
        state.safety.set_output_state(OutputState::LaserOn);
        let armed = state.usb.lock().unwrap().arm();
        armed.expect("arm live mock session");
        mock.lock().unwrap().fail_writes = true;
        state
            .usb
            .lock()
            .unwrap()
            .send_frame(vec![LaserPoint::blanked(0.0, 0.0); 64]);
        let deadline = Instant::now() + WAIT;
        while state.usb.lock().unwrap().status().connected {
            assert!(Instant::now() < deadline, "mock session never dropped");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let flagged = state.usb.lock().unwrap().disconnected_flag.clone();
        assert!(flagged.load(Ordering::SeqCst));
        mock.lock().unwrap().ops.clear();

        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);

        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let event = last_event(&state);
        assert!(event.contains("Cannot arm USB"), "last_event: {event}");
        assert!(
            !mock.lock().unwrap().ops.contains(&MockOp::SetOutput(1)),
            "a failed LASER ON must never send SET_OUTPUT(1)"
        );
    }

    #[test]
    fn laser_on_after_auto_disconnect_fails_with_no_device() {
        let state = AppState::new(true, 0);
        let _mock = connect_mock(&state);
        // What the feeder does after a fault: drop the session entirely.
        state.usb.lock().unwrap().disconnect();
        assert!(!state.usb.lock().unwrap().status().connected);

        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);

        assert_eq!(
            state.safety.output_state(),
            OutputState::Disarmed,
            "LASER ON must not succeed with no USB device"
        );
        let event = last_event(&state);
        assert!(event.contains("no LaserCube"), "last_event: {event}");
    }

    #[test]
    fn laser_on_with_live_mock_session_goes_live() {
        let state = AppState::new(true, 0);
        let _mock = connect_mock(&state);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        state.blackout(None);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    #[test]
    fn laser_on_in_simulator_mode_still_works_without_device() {
        let state = AppState::new(false, 0);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    #[test]
    fn laser_on_is_ignored_unless_armed() {
        let state = AppState::new(false, 0);
        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    // --- Server feeder -> USB sample path (black-samples regression) ---

    fn sample_is_lit(s: &LaserCubeUsbSample) -> bool {
        s.red() > 0 || s.green() > 0 || s.blue() > 0
    }

    /// Drives the real server path: AppState with USB allowed + mock transport,
    /// ARM, LASER ON, dimmer 30%, then the 60 Hz feeder for several ticks, and
    /// checks that lit samples actually reach the USB data endpoint.
    fn run_feeder(state: &AppState, ticks: usize) {
        for _ in 0..ticks {
            state.touch_heartbeat();
            state.feeder_tick();
            std::thread::sleep(Duration::from_millis(16));
        }
    }

    /// T141: deadline for "this must happen" waits. Generous for a loaded
    /// 3-core CI runner; a passing wait returns as soon as its condition holds.
    const WAIT: Duration = Duration::from_secs(5);

    /// Poll `pred` every 5 ms until it holds or `timeout` passes. Checks once
    /// more after the deadline, so a thread descheduled past it still sees a
    /// condition that became true meanwhile.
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

    /// Run the 60 Hz feeder (heartbeat + tick) until `pred` holds or `timeout`
    /// passes, instead of a fixed tick count that assumes a fast machine.
    fn tick_until(state: &AppState, timeout: Duration, mut pred: impl FnMut() -> bool) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            state.touch_heartbeat();
            state.feeder_tick();
            if pred() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(16));
        }
        pred()
    }

    /// Number of data writes recorded so far (an index into `writes`).
    fn write_count(mock: &Arc<Mutex<MockState>>) -> usize {
        mock.lock().unwrap().writes.len()
    }

    /// (total samples written, lit samples written) since the last clear.
    fn written(mock: &Arc<Mutex<MockState>>) -> (usize, usize) {
        let st = mock.lock().unwrap();
        let lit = st.samples.iter().filter(|s| sample_is_lit(s)).count();
        (st.samples.len(), lit)
    }

    /// ARM, feeder blanks while ARMED, LASER ON, dimmer 30%: lit samples
    /// must reach the USB data endpoint, and none may be lit before LASER ON.
    #[test]
    fn feeder_with_laser_on_writes_lit_samples_to_usb() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        state.safety.set_dimmer(0.1);

        state.safety.set_output_state(OutputState::Armed);
        run_feeder(&state, 5);
        let (_, armed_lit) = written(&mock);
        assert_eq!(armed_lit, 0, "ARMED (not LASER ON) wrote {armed_lit} lit samples");

        laser_on_must_return(&state);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        state.safety.set_dimmer(0.3);
        mock.lock().unwrap().samples.clear();
        tick_until(&state, WAIT, || written(&mock).1 > 0);

        let (total, lit) = written(&mock);
        state.blackout(None);
        assert!(total > 0, "feeder wrote no samples at all");
        assert!(lit > 0, "LASER ON at 30% dimmer wrote {total} samples, all black");
    }

    /// Blackout sends a blank frame; a later ARM + LASER ON must light again.
    #[test]
    fn feeder_relights_after_blackout_and_rearm() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);

        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        assert!(tick_until(&state, WAIT, || written(&mock).1 > 0), "LASER ON never lit");
        mock.lock().unwrap().ops.clear();
        state.blackout(None);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        // The session thread handles the disarm (SET_OUTPUT(0)) only after the
        // chunk it was writing has landed, so from here nothing lit can follow.
        let disarmed = tick_until(&state, WAIT, || mock.lock().unwrap().ops.contains(&MockOp::SetOutput(0)));
        assert!(disarmed, "blackout never reached the session");
        mock.lock().unwrap().samples.clear();
        run_feeder(&state, 5);
        assert_eq!(written(&mock).1, 0, "DISARMED must write only black samples");

        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        state.safety.set_dimmer(0.3);
        mock.lock().unwrap().samples.clear();
        tick_until(&state, WAIT, || written(&mock).1 > 0);
        let (total, lit) = written(&mock);
        state.blackout(None);
        assert!(lit > 0, "re-armed LASER ON wrote {total} samples, all black");
    }

    // --- Live monitor telemetry through the mock transport ---

    use crate::live;

    #[test]
    fn live_telemetry_follows_the_mock_session() {
        let state = AppState::new(true, 0);
        assert_eq!(state.live.snapshot().verdict, live::V_NOT_CONNECTED);
        let mock = connect_mock(&state);
        let s = state.live.snapshot();
        assert!(s.usb_connected);

        // Connected, ARMED but not LASER ON: the session sends nothing and the
        // connect-time 0x81 read-back says output is off at the cube.
        state.safety.set_output_state(OutputState::Armed);
        run_feeder(&state, 10);
        let s = state.live.snapshot();
        assert_eq!(s.cube_output_enabled, Some(false), "{s:?}");
        assert_eq!(s.verdict, live::V_OUTPUT_OFF);
        assert!(!s.fault);

        laser_on_must_return(&state);
        state.safety.set_dimmer(0.3);
        // Stream until the monitor has seen lit writes and two status
        // read-backs (one every 400 ms), however slowly this runner goes.
        let mut s = state.live.snapshot();
        tick_until(&state, WAIT, || {
            s = state.live.snapshot();
            s.cube_output_enabled == Some(true)
                && s.peak_r.max(s.peak_g).max(s.peak_b) > 0
                && s.lit_fraction > 0.0
                && s.ring_draining == Some(true)
                && s.samples_per_sec > 0.0
                && mock.lock().unwrap().status_reads >= 2
                && s.verdict == live::V_CONSUMING
        });
        assert_eq!(s.cube_output_enabled, Some(true));
        assert!(s.peak_r.max(s.peak_g).max(s.peak_b) > 0, "{s:?}");
        assert!(s.lit_fraction > 0.0);
        assert_eq!(s.ring_capacity, Some(768));
        assert_eq!(s.ring_draining, Some(true));
        assert_eq!(s.dac_rate, Some(25_000));
        assert!(s.samples_per_sec > 0.0, "{s:?}");
        assert!(mock.lock().unwrap().status_reads >= 2);
        assert_eq!(s.verdict, live::V_CONSUMING);
        assert!(!s.fault);

        // Blackout: SET_OUTPUT(0) is verified by a 0x81 read-back, which the
        // live monitor reports straight away.
        state.blackout(None);
        let off = wait_until(WAIT, || state.live.snapshot().cube_output_enabled == Some(false));
        assert!(off, "blackout read-back never reached telemetry");
        assert_eq!(state.live.snapshot().verdict, live::V_OUTPUT_OFF);

        state.usb.lock().unwrap().disconnect();
        let s = state.live.snapshot();
        assert!(!s.usb_connected);
        assert_eq!(s.verdict, live::V_NOT_CONNECTED);
    }

    #[test]
    fn live_telemetry_flags_a_stuck_ring_buffer() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        mock.lock().unwrap().ring_stuck = true;
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        state.safety.set_dimmer(0.3);
        // Needs two status read-backs (400 ms apart) that show no drain.
        let mut s = state.live.snapshot();
        tick_until(&state, WAIT, || {
            s = state.live.snapshot();
            s.ring_draining == Some(false) && s.verdict == live::V_STUCK
        });
        state.blackout(None);
        assert_eq!(s.ring_draining, Some(false), "{s:?}");
        assert_eq!(s.verdict, live::V_STUCK);
        assert!(s.fault);
    }

    #[test]
    fn failed_status_readback_only_records_the_error() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        mock.lock().unwrap().fail_status = true;
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        state.safety.set_dimmer(0.3);
        // Lit samples only flow once the arm sequence (clear ring, SET_OUTPUT(1)) is done.
        assert!(tick_until(&state, WAIT, || written(&mock).1 > 0), "LASER ON never lit");
        let reads_before = {
            let mut m = mock.lock().unwrap();
            m.ops.clear();
            m.samples.clear();
            m.status_reads
        };
        // At least two failed read-backs (one every 400 ms) inside the window.
        tick_until(&state, WAIT, || {
            mock.lock().unwrap().status_reads >= reads_before + 2 && written(&mock).1 > 0
        });
        let s = state.live.snapshot();
        let (total, lit) = written(&mock);
        let ops = mock.lock().unwrap().ops.clone();
        let connected = state.usb.lock().unwrap().status().connected;
        let output_state = state.safety.output_state();
        state.blackout(None);
        assert!(s.last_usb_error.as_deref().unwrap_or("").contains("status read failed"), "{s:?}");
        assert!(s.last_usb_error_age_ms.is_some());
        assert!(connected, "a failed read-back must not drop the session");
        assert_eq!(output_state, OutputState::LaserOn, "a failed read-back must not disarm");
        assert!(ops.is_empty(), "read-back failure sent commands: {ops:?}");
        assert!(total > 0 && lit > 0, "output stopped: {total} samples, {lit} lit");
    }

    /// Engine-level guard: a frame sent after a blank one must be promoted.
    #[test]
    fn frame_after_blank_frame_is_not_stuck_pending() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);
        mock.lock().unwrap().samples.clear();
        state.usb.lock().unwrap().send_frame(vec![
            LaserPoint::new(0.1, 0.1, 65535, 0, 0, 65535),
            LaserPoint::new(0.2, 0.1, 65535, 0, 0, 65535),
        ]);
        // A stuck frame never lights, however long we wait.
        wait_until(WAIT, || written(&mock).1 > 0);
        let (total, lit) = written(&mock);
        state.blackout(None);
        assert!(lit > 0, "single frame after connect wrote {total} samples, all black");
    }

    // --- Brightness changes mid-stream (dimmer-stall regression) ---

    /// Highest R/G/B byte the cube receives for a full-scale lit point at `cap`.
    fn peak_byte_at(cap: f32) -> u8 {
        let intensity = (65535.0 * cap).round() as u16;
        LaserCubeUsbSample::from(&LaserPoint::new(0.0, 0.0, 65535, 65535, 65535, intensity)).red()
    }

    /// Serve the real operator HTTP API for `state` on an ephemeral port.
    fn serve_http(state: &Arc<AppState>) -> u16 {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().unwrap().port();
        let s = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = s.clone();
                std::thread::spawn(move || {
                    let _ = crate::server::handle_connection(stream, &s, port, &[]);
                });
            }
        });
        port
    }

    #[derive(Clone, Copy, Debug)]
    enum DimmerVia {
        /// Walkthrough `set_safety`: read state, POST `{ "safety": ... }`.
        Walkthrough,
        /// Operator UI slider: POST `{ "pps": ..., "safety": ... }`.
        Ui,
        /// OSC `/lasercube/dimmer`.
        Osc,
        /// UI post whose config writer then stalls for 1 s holding the
        /// safety config lock (a preempted thread on a busy PC).
        UiThenStalledWriter,
    }

    /// Dimmer changes while LASER ON must apply live: USB chunks keep landing
    /// back to back (the cube's 768-sample ring never runs dry), the session is
    /// never disarmed, re-armed or cleared, no blank frame is inserted, and
    /// each new brightness reaches the samples within two chunks without ever
    /// exceeding the cap in force.
    #[test]
    fn brightness_changes_apply_live_without_stalling_usb_output() {
        use crate::walkthrough::http::{at, Api};
        use serde_json::json;

        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        // The mock paces like the real cube: a 512-point chunk takes ~20 ms
        // to drain at 25 kpps.
        let api = Api::new(serve_http(&state));
        state.inner.lock().unwrap().pattern = crate::patterns::PatternKind::TestGrid;
        state.safety.set_dimmer(0.10);
        state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&state);

        // The live engine: 60 Hz feeder plus a UI heartbeat.
        let stop = Arc::new(AtomicBool::new(false));
        let feeder = {
            let (s, stop) = (state.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::SeqCst) {
                    s.touch_heartbeat();
                    s.feeder_tick();
                    std::thread::sleep(Duration::from_millis(16));
                }
            })
        };
        // T141: a scheduling witness. It takes no engine lock, so nothing the
        // engine does can hold it up; it only records when this test process
        // got CPU time. The stall check below discounts the stretches where
        // even the witness was not scheduled (a loaded CI runner or VM pause,
        // not the engine).
        let witness = {
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut ran = Vec::new();
                while !stop.load(Ordering::SeqCst) {
                    ran.push(Instant::now());
                    std::thread::sleep(Duration::from_millis(5));
                }
                ran.push(Instant::now());
                ran
            })
        };
        // Arm sequence done, stream steady: lit chunks at 10% are landing.
        let lit_at_10 = peak_byte_at(0.10);
        let steady = wait_until(WAIT, || mock.lock().unwrap().writes.iter().filter(|w| w.peak == lit_at_10).count() >= 3);
        assert!(steady, "LASER ON at 10% never streamed");
        let ops_before = mock.lock().unwrap().ops.len();

        // T141: hold each value until at least `DWELL_CHUNKS` chunks landed
        // after its ack, and at least 250 ms as before, giving up after 3 s.
        // A fixed 250 ms sleep assumed ~12 chunks; a loaded CI runner sometimes
        // wrote 2 or fewer, leaving no settled chunk to check. If chunks
        // really stop, the stall check below reports it.
        const DWELL_MIN: Duration = Duration::from_millis(250);
        const DWELL_CHUNKS: usize = 6;
        let dwell = |since: Instant| {
            let deadline = since + Duration::from_secs(3);
            loop {
                let now = Instant::now();
                let landed = mock.lock().unwrap().writes.iter().filter(|w| w.at > since).count();
                if (now >= since + DWELL_MIN && landed >= DWELL_CHUNKS) || now >= deadline {
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        let t0 = Instant::now();
        // T51: each change is known only to land somewhere between the request
        // (`req`) and the reply (`ack`); under load the feeder can write chunks
        // with the new value before this thread reads the clock again.
        let mut marks: Vec<(Instant, Instant, f32)> = vec![(t0, t0, 0.10)];
        let steps = [
            (0.15, DimmerVia::Walkthrough),
            (0.20, DimmerVia::Ui),
            (0.30, DimmerVia::Walkthrough),
            (0.05, DimmerVia::Osc),
            (0.25, DimmerVia::UiThenStalledWriter),
            (0.10, DimmerVia::Ui),
        ];
        for (cap, via) in steps {
            dwell(marks.last().expect("t0 mark").1);
            let req = Instant::now();
            let post = |with_pps: bool| {
                let st = api.state().expect("GET /api/state");
                let mut cfg = at(&st, "safety").cloned().expect("safety");
                cfg["brightness_cap"] = json!(cap);
                let body = if with_pps {
                    json!({ "pps": at(&st, "pps").cloned().unwrap(), "safety": cfg })
                } else {
                    json!({ "safety": cfg })
                };
                let back = api.post("/api/config", &body).expect("POST /api/config");
                let got = at(&back, "safety.brightness_cap").and_then(|v| v.as_f64());
                assert!((got.unwrap() - cap as f64).abs() < 1e-6, "{via:?} {cap}: read back {got:?}");
            };
            match via {
                DimmerVia::Walkthrough => post(false),
                DimmerVia::Ui => post(true),
                DimmerVia::Osc => state.safety.set_dimmer(cap),
                DimmerVia::UiThenStalledWriter => {
                    post(true);
                    marks.push((req, Instant::now(), cap));
                    let _held = state.safety.hold_config_lock();
                    std::thread::sleep(Duration::from_millis(1000));
                    continue;
                }
            }
            marks.push((req, Instant::now(), cap));
        }
        dwell(marks.last().expect("last mark").1);
        let t_end = Instant::now();
        stop.store(true, Ordering::SeqCst);
        feeder.join().unwrap();
        let ran = witness.join().unwrap();
        let (writes, ops) = {
            let m = mock.lock().unwrap();
            let w: Vec<MockWrite> = m.writes.iter().copied().filter(|w| w.at >= t0 && w.at <= t_end).collect();
            (w, m.ops[ops_before..].to_vec())
        };
        let still_on = state.safety.output_state();
        let connected = state.usb.lock().unwrap().status().connected;
        state.blackout(None);

        assert!(connected, "the USB session dropped");
        assert_eq!(still_on, OutputState::LaserOn, "a dimmer change left LASER ON");
        assert!(ops.is_empty(), "a dimmer change touched the session: {ops:?}");

        // 1. No stall: chunks keep landing about every 20 ms. A 1 s stall (the
        //    hardware symptom) is far outside the margin for test scheduling.
        //    T141: a gap counts only for the time the process was demonstrably
        //    running, i.e. minus the witness's own silences of 50 ms or more
        //    inside it. A real stall (the session thread blocked while the
        //    process runs, as in the 1 s held config lock) still counts in full.
        let unscheduled = |a: Instant, b: Instant| -> Duration {
            ran.windows(2)
                .filter(|p| p[1] - p[0] >= Duration::from_millis(50))
                .map(|p| p[1].min(b).saturating_duration_since(p[0].max(a)))
                .sum()
        };
        let mut prev = t0;
        let mut worst = (Duration::ZERO, Duration::ZERO, t0);
        for w in writes.iter().map(|w| w.at).chain([t_end]) {
            let scheduled = (w - prev).saturating_sub(unscheduled(prev, w));
            if scheduled > worst.0 {
                worst = (scheduled, w - prev, prev);
            }
            prev = w;
        }
        assert!(
            worst.0 < Duration::from_millis(250),
            "USB output stalled for {:?} of scheduled time ({:?} wall) starting {:?} into the dimmer steps",
            worst.0,
            worst.1,
            worst.2 - t0
        );
        let sent: usize = writes.iter().map(|w| w.samples).sum();
        assert!(sent > 0);

        // 2. No blank frame inserted: every chunk carries light.
        assert!(
            writes.iter().all(|w| w.peak > 0),
            "a dark chunk was sent while LASER ON: {:?}",
            writes.iter().filter(|w| w.peak == 0).count()
        );

        // 3. Each brightness reaches the samples within two chunks (the chunk
        //    in flight may still carry the previous value), and no chunk is
        //    ever brighter than the cap in force.
        for (i, &(_, ack_i, cap)) in marks.iter().enumerate() {
            let until = marks.get(i + 1).map(|m| m.0).unwrap_or(t_end);
            let prior = if i == 0 { cap } else { marks[i - 1].2 };
            // While the next change is in flight, either value may be on the wire.
            if let Some(&(req_n, ack_n, next)) = marks.get(i + 1) {
                let ceiling = peak_byte_at(cap.max(next).max(prior));
                let between: Vec<u8> = writes.iter().filter(|w| w.at > req_n && w.at <= ack_n).map(|w| w.peak).collect();
                assert!(between.iter().all(|&p| p <= ceiling), "above the cap while changing {cap} -> {next}: {between:?}");
            }
            let window: Vec<&MockWrite> = writes.iter().filter(|w| w.at > ack_i && w.at <= until).collect();
            let ceiling = peak_byte_at(cap.max(prior));
            assert!(
                window.iter().all(|w| w.peak <= ceiling),
                "above the cap after the change to {cap}: {:?}",
                window.iter().map(|w| w.peak).collect::<Vec<_>>()
            );
            let settled = &window[window.len().min(2)..];
            assert!(!settled.is_empty(), "no chunks written after the change to {cap}");
            let want = peak_byte_at(cap);
            assert!(
                settled.iter().all(|w| w.peak == want),
                "dimmer {cap}: want peak byte {want}, chunks had {:?}",
                settled.iter().map(|w| w.peak).collect::<Vec<_>>()
            );
        }
    }

    // --- T159: bounded USB data writes, usb_drops, idle_ms_before_fault ---

    #[test]
    fn t159_write_bound_is_500ms_at_show_rates_and_scales_at_low_rates() {
        // Gen 1: ring 768, bulk packet 64.
        assert_eq!(data_write_timeout(768, 64, 25_000), USB_DATA_WRITE_TIMEOUT);
        assert_eq!(data_write_timeout(768, 64, 30_000), USB_DATA_WRITE_TIMEOUT);
        let at_1k = data_write_timeout(768, 64, 1_000);
        assert!((at_1k.as_secs_f64() - 3.328).abs() < 1e-6, "{at_1k:?}");
        // A fixed 500 ms would fault at the 1 kpps floor: the longest
        // legitimate block there (ring + packet) is 832 ms.
        assert!(Duration::from_millis(832) > USB_DATA_WRITE_TIMEOUT);
        for rate in [crate::safety::MIN_PPS, 1_664, 3_000, 6_656, 10_000, 25_000, 64_000] {
            let longest = Duration::from_secs_f64(832.0 / rate as f64);
            let t = data_write_timeout(768, 64, rate);
            assert!(t >= USB_DATA_WRITE_TIMEOUT && t >= longest * 4, "{rate} pps: {t:?} vs {longest:?}");
        }
        // An unreported ring errs long; no packet size means one whole-write transfer.
        assert!(data_write_timeout(0, 64, 1_000) > at_1k);
        assert!(data_write_timeout(768, 512, 1_000) > at_1k);

        // Recomputed on every write: a slower rate still in the ring holds
        // the bound up until the ring is cleared (every ARM clears it).
        let mut b = DataWriteBound::new(0);
        assert_eq!(b.for_write(768, 64, 25_000), USB_DATA_WRITE_TIMEOUT);
        assert_eq!(b.for_write(768, 64, 1_000), at_1k);
        assert_eq!(b.for_write(768, 64, 25_000), at_1k, "1 kpps samples may still be queued");
        b.ring_cleared();
        assert_eq!(b.for_write(768, 64, 25_000), USB_DATA_WRITE_TIMEOUT);
        // Leftover samples at the cube's rate when opened count too.
        assert_eq!(DataWriteBound::new(1_000).for_write(768, 64, 25_000), at_1k);
    }

    /// Spec (T159): a data write that never completes (the cube stops
    /// accepting data) faults the session within the bound plus a margin:
    /// DISARMED, `usb_drops` = 1, `idle_ms_before_fault` set, the T160
    /// safe-off order, the feeder's blackout, and no sample after it.
    #[test]
    fn t159_stalled_data_write_faults_disarms_counts_and_never_lights_again() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        mock.lock().unwrap().observe = Some((state.safety.clone(), state.live.clone()));
        live_on(&state);
        assert!(tick_until(&state, WAIT, || lit_samples(&mock) > 0), "LASER ON never lit");
        let before = state.live_snapshot();
        assert_eq!((before.usb_drops, before.idle_ms_before_fault), (0, None));

        let bound = data_write_timeout(MOCK_RING, MOCK_PACKET, 25_000);
        assert_eq!(bound, USB_DATA_WRITE_TIMEOUT);
        {
            let mut m = mock.lock().unwrap();
            m.ops.clear();
            m.seen.clear();
            m.stall_writes = true;
        }
        // The writer thread is now stuck in the stalled transfer; the feeder
        // (heartbeat kept fresh) runs on. Margin: the chunk in flight (about
        // 20 ms) plus scheduling on a loaded runner.
        let margin = Duration::from_millis(1000);
        let t0 = Instant::now();
        let faulted = feed_until(&state, bound + margin, || state.live.snapshot().usb_drops >= 1);
        assert!(faulted, "no USB fault {:?} after the cube stopped accepting data", t0.elapsed());
        assert_eq!(state.safety.output_state(), OutputState::Disarmed, "the fault did not disarm");
        let stalled_at = mock.lock().unwrap().stalled_at.expect("no data write stalled");

        // The feeder drops the session (joining the writer, so the safe-off
        // has finished) and blacks out with the stall as the reason.
        assert!(
            feed_until(&state, WAIT, || state.usb.lock().unwrap().session.is_none()),
            "the feeder never dropped the faulted session"
        );
        let s = state.live_snapshot();
        assert_eq!(s.usb_drops, 1, "{s:?}");
        let idle = s.idle_ms_before_fault.expect("idle_ms_before_fault not set");
        assert!(idle >= bound.as_millis() as u64, "faulted {idle} ms after the last transfer, inside the {bound:?} bound");
        assert!(idle < (bound + margin).as_millis() as u64, "faulted only after {idle} ms");
        assert!(s.last_usb_error.as_deref().unwrap_or("").contains("write timeout"), "{s:?}");
        assert!(!s.usb_connected);
        assert_eq!(s.cube_output_enabled, Some(false), "safe-off read-back not reported");
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["usb_drops"], 1);
        assert_eq!(json["idle_ms_before_fault"], idle);
        let events = state.events.lock().unwrap().since(0);
        assert!(
            events.iter().any(|e| e.kind == "blackout" && e.message.contains("write timeout")),
            "{events:?}"
        );

        // T160 order: DISARMED and counted before SET_OUTPUT(0), then the
        // ring clear, then the 0x81 read-back. Never SET_OUTPUT(1).
        let (ops, seen) = {
            let m = mock.lock().unwrap();
            (m.ops.clone(), m.seen.clone())
        };
        assert_eq!(ops, vec![MockOp::SetOutput(0), MockOp::ClearRingbuffer, MockOp::GetOutput(0)]);
        for (op, out, drops) in &seen {
            assert_eq!(*out, OutputState::Disarmed, "{op:?} sent while {out:?}");
            assert_eq!(*drops, 1, "{op:?} sent before usb_drops counted");
        }

        // No sample of any kind after the stall, and nothing re-arms.
        assert!(mock.lock().unwrap().writes.iter().all(|w| w.at <= stalled_at), "a write landed after the stall");
        let (n, lit) = (write_count(&mock), lit_samples(&mock));
        feed_for(&state, Duration::from_millis(300));
        assert_eq!((write_count(&mock), lit_samples(&mock)), (n, lit), "samples sent after the fault");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(!state.usb.lock().unwrap().status().connected);
        assert!(!mock.lock().unwrap().ops.contains(&MockOp::SetOutput(1)));
    }

    /// The T160 order holds on the backend alone (no feeder to disarm for
    /// it), and the ring clear and `0x81` read-back still run when
    /// SET_OUTPUT(0) itself fails.
    #[test]
    fn t159_stall_safe_off_disarms_first_and_clears_even_if_set_output_zero_fails() {
        let (transport, mock) = MockTransport::new(true, false);
        let safety = SharedSafety::default();
        let live = SharedLive::new(true);
        let disc = Arc::new(AtomicBool::new(false));
        let err = Arc::new(Mutex::new(None));
        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            safety.clone(),
            disc.clone(),
            err.clone(),
        );
        backend.set_live(live.clone());
        backend.connect().unwrap();
        safety.set_armed(true);
        backend.set_shutter(true).unwrap();
        {
            let mut m = mock.lock().unwrap();
            m.ops.clear();
            m.observe = Some((safety.clone(), live.clone()));
            m.stall_writes = true;
            m.fail_set_output_zero = true;
        }
        let lit = vec![LaserPoint::new(0.1, 0.1, 65535, 0, 0, 65535); 64];
        let t0 = Instant::now();
        let res = backend.try_write_points(25_000, &lit);
        assert!(res.is_err(), "a stalled write must fail");
        assert!(t0.elapsed() >= USB_DATA_WRITE_TIMEOUT, "returned before the bound");
        assert!(!safety.is_armed());
        assert!(!backend.is_connected());
        assert!(disc.load(Ordering::SeqCst));
        assert!(err.lock().unwrap().as_deref().unwrap_or("").contains("write timeout"));

        let m = mock.lock().unwrap();
        // SET_OUTPUT(0) failed, so the clear still ran and 0x81 still reads 1.
        assert_eq!(m.ops, vec![MockOp::SetOutput(0), MockOp::ClearRingbuffer, MockOp::GetOutput(1)]);
        let order: Vec<MockOp> = m.seen.iter().map(|x| x.0.clone()).collect();
        assert_eq!(order, m.ops);
        assert!(
            m.seen.iter().all(|(_, out, drops)| *out == OutputState::Disarmed && *drops == 1),
            "safe-off ran before the disarm or the drop count: {:?}",
            m.seen
        );
        assert!(m.samples.is_empty(), "the stalled write recorded samples");
        drop(m);
        let s = live.snapshot();
        assert_eq!(s.usb_drops, 1);
        assert!(s.idle_ms_before_fault.unwrap() >= USB_DATA_WRITE_TIMEOUT.as_millis() as u64);
        // 0x81 still 1 after a stall: shown, so the operator reaches for the E-stop.
        assert_eq!(s.cube_output_enabled, Some(true));
        assert!(s.last_usb_error.as_deref().unwrap_or("").contains("still reports 1"), "{s:?}");
    }

    /// An unplug is a drop too (no stall safe-off); a failed open is not.
    #[test]
    fn t159_unplug_counts_a_drop_but_a_failed_open_does_not() {
        let refused_state = AppState::new(true, 0);
        let refused = refused_state.usb.lock().unwrap().connect_with_opener(
            "mock-x".into(),
            "Mock".into(),
            Box::new(|| Err(TransportError::Fatal("mock: open refused".into()))),
            25_000,
        );
        assert!(refused.is_err());
        let s = refused_state.live.snapshot();
        assert_eq!(s.usb_drops, 0, "a failed open counted as a drop");
        assert!(s.last_usb_error.as_deref().unwrap_or("").contains("open refused"), "{s:?}");

        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        fault_out(&state, &mock);
        let s = state.live_snapshot();
        assert_eq!(s.usb_drops, 1, "{s:?}");
        assert!(s.idle_ms_before_fault.is_some());

        // The count is since start: a second session's drop adds to it.
        let mock2 = connect_mock(&state);
        assert_eq!(state.live.snapshot().usb_drops, 1, "reconnect reset usb_drops");
        fault_out(&state, &mock2);
        assert_eq!(state.live.snapshot().usb_drops, 2);
    }

    /// Normal paced streaming for several seconds never trips the bound, on
    /// a cube with the worst acceptance T160 allows for (a transfer that does
    /// not fit waits for the whole 768-sample ring to drain).
    fn paced_stream_never_times_out(pps: u32, run: Duration) -> Duration {
        let state = AppState::new(true, 0);
        let mock = connect_mock_at(&state, pps);
        mock.lock().unwrap().ring = Some(MockRing { fill: 0.0, at: Instant::now() });
        state.inner.lock().unwrap().pattern = crate::patterns::PatternKind::TestGrid;
        live_on(&state);
        assert!(feed_until(&state, WAIT, || write_count(&mock) > 0), "{pps} pps: LASER ON never streamed");
        let sent0 = mock.lock().unwrap().samples.len();
        let t0 = Instant::now();
        feed_for(&state, run);
        let elapsed = t0.elapsed();
        let s = state.live_snapshot();
        let connected = state.usb.lock().unwrap().status().connected;
        let out = state.safety.output_state();
        let (sent, max_wait, max_bound) = {
            let m = mock.lock().unwrap();
            (m.samples.len() - sent0, m.max_transfer_wait, m.max_bound)
        };
        state.blackout(None);
        assert_eq!(s.usb_drops, 0, "{pps} pps: normal streaming faulted: {:?}", s.last_usb_error);
        assert_eq!(s.idle_ms_before_fault, None);
        assert!(connected, "{pps} pps: the session dropped");
        assert_eq!(out, OutputState::LaserOn);
        // Kept streaming (the ring absorbs the jitter). Loaded CI runners
        // starve this thread for whole stretches, so this only checks the
        // stream kept moving; the timing claim is the bound check below.
        let expected = pps as f64 * elapsed.as_secs_f64();
        assert!(sent as f64 >= 0.2 * expected, "{pps} pps: {sent} samples in {elapsed:?}");
        assert_eq!(max_bound, data_write_timeout(MOCK_RING, MOCK_PACKET, pps));
        assert!(max_wait < max_bound, "{pps} pps: a transfer waited {max_wait:?} of a {max_bound:?} bound");
        max_wait
    }

    #[test]
    fn t159_paced_streaming_at_25_kpps_never_trips_the_bound() {
        let max_wait = paced_stream_never_times_out(25_000, Duration::from_secs(3));
        // Full-ring waits of about 31 ms against the 500 ms bound.
        assert!(max_wait < Duration::from_millis(100), "{max_wait:?}");
    }

    #[test]
    fn t159_paced_streaming_at_1_kpps_never_trips_the_bound() {
        let max_wait = paced_stream_never_times_out(1_000, Duration::from_secs(4));
        // The model really did block longer than a fixed 500 ms bound allows
        // (about 768 ms per full ring at 1 kpps): only the rate term saves it.
        assert!(max_wait > USB_DATA_WRITE_TIMEOUT, "{max_wait:?}");
    }

    // --- T155: read-only USB keep-alive while connected and idle ---

    /// Start times of the keep-alive's status reads.
    fn keepalive_reads(mock: &Arc<Mutex<MockState>>) -> Vec<Instant> {
        let m = mock.lock().unwrap();
        m.calls.iter().filter(|c| c.keepalive && c.what == "read_status").map(|c| c.at).collect()
    }

    /// Everything the keep-alive ever asked the transport for.
    fn keepalive_call_kinds(mock: &Arc<Mutex<MockState>>) -> std::collections::BTreeSet<&'static str> {
        mock.lock().unwrap().calls.iter().filter(|c| c.keepalive).map(|c| c.what).collect()
    }

    /// Deterministic T155 contract, checked on the mock's call log: the
    /// keep-alive only ever reads status, and each read comes a full interval
    /// after every other USB call (session command, read-back or data write),
    /// so it never runs inside or beside a session transfer.
    fn assert_keepalive_only_reads_after_an_idle_interval(mock: &Arc<Mutex<MockState>>) {
        let m = mock.lock().unwrap();
        let others: Vec<Instant> = m
            .calls
            .iter()
            .filter(|c| !c.keepalive)
            .map(|c| c.at)
            .chain(m.writes.iter().map(|w| w.at))
            .collect();
        let mut prev_read: Option<Instant> = None;
        for c in m.calls.iter().filter(|c| c.keepalive) {
            assert_eq!(c.what, "read_status", "the keep-alive sent {}", c.what);
            if let Some(last) = others.iter().copied().filter(|&t| t <= c.at).max() {
                let idle = c.at - last;
                assert!(idle >= USB_KEEPALIVE_INTERVAL, "keep-alive read only {idle:?} after a session USB call");
            }
            if let Some(p) = prev_read {
                assert!(c.at - p >= USB_KEEPALIVE_INTERVAL, "keep-alive reads {:?} apart", c.at - p);
            }
            prev_read = Some(c.at);
        }
    }

    /// The live engine (60 Hz feeder plus UI heartbeat) on its own thread, as
    /// `serve` runs it, and a T141 scheduling witness that takes no engine
    /// lock and records when this test process got CPU time.
    struct Engine {
        stop: Arc<AtomicBool>,
        feeder: std::thread::JoinHandle<()>,
        witness: std::thread::JoinHandle<Vec<Instant>>,
    }

    impl Engine {
        fn start(state: &Arc<AppState>) -> Self {
            let stop = Arc::new(AtomicBool::new(false));
            let feeder = {
                let (s, stop) = (state.clone(), stop.clone());
                std::thread::spawn(move || {
                    while !stop.load(Ordering::SeqCst) {
                        s.touch_heartbeat();
                        s.feeder_tick();
                        std::thread::sleep(Duration::from_millis(16));
                    }
                })
            };
            let witness = {
                let stop = stop.clone();
                std::thread::spawn(move || {
                    let mut ran = vec![Instant::now()];
                    while !stop.load(Ordering::SeqCst) {
                        std::thread::sleep(Duration::from_millis(5));
                        ran.push(Instant::now());
                    }
                    ran
                })
            };
            Self { stop, feeder, witness }
        }

        /// Stop both threads; returns when the witness ran.
        fn stop(self) -> Vec<Instant> {
            self.stop.store(true, Ordering::SeqCst);
            self.feeder.join().unwrap();
            self.witness.join().unwrap()
        }
    }

    /// T141: how much of `a..b` this process was demonstrably not scheduled
    /// (the witness's own silences of 50 ms or more).
    fn unscheduled(ran: &[Instant], a: Instant, b: Instant) -> Duration {
        ran.windows(2)
            .filter(|p| p[1] - p[0] >= Duration::from_millis(50))
            .map(|p| p[1].min(b).saturating_duration_since(p[0].max(a)))
            .sum()
    }

    /// Spec margin: a keep-alive read lands within 0.5 s of being due.
    const KEEPALIVE_LATE: Duration = Duration::from_millis(500);

    /// Spec (T155): connected and DISARMED, the keep-alive reads the status
    /// every 2 s (+/- 0.5 s) and sends nothing else: no SET_OUTPUT, no
    /// sample, no other read-back; `/api/live` shows it.
    #[test]
    fn t155_keepalive_reads_every_2_s_while_disarmed_and_sends_nothing_else() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        let connected_at = Instant::now();
        let (ops0, calls0) = {
            let m = mock.lock().unwrap();
            (m.ops.clone(), m.calls.len())
        };
        let engine = Engine::start(&state);
        let got = wait_until(3 * USB_KEEPALIVE_INTERVAL + WAIT, || keepalive_reads(&mock).len() >= 3);
        let ran = engine.stop();
        let snap = state.live_snapshot();
        let reads = keepalive_reads(&mock);
        let (ops, others, writes) = {
            let m = mock.lock().unwrap();
            let others: Vec<&'static str> = m.calls[calls0..].iter().filter(|c| !c.keepalive).map(|c| c.what).collect();
            (m.ops.clone(), others, m.writes.len())
        };
        let out = state.safety.output_state();
        let connected = state.usb.lock().unwrap().status().connected;
        state.usb.lock().unwrap().disconnect();

        assert!(got, "only {} keep-alive reads in {:?}", reads.len(), connected_at.elapsed());
        // First read: due 2 s after the connect's 0x81 read-back.
        let first = reads[0] - connected_at;
        assert!(first >= USB_KEEPALIVE_INTERVAL - Duration::from_millis(100), "first read after {first:?}");
        for pair in reads.windows(2) {
            let gap = pair[1] - pair[0];
            assert!(gap >= USB_KEEPALIVE_INTERVAL, "reads only {gap:?} apart");
            let scheduled = gap.saturating_sub(unscheduled(&ran, pair[0], pair[1]));
            assert!(
                scheduled <= USB_KEEPALIVE_INTERVAL + KEEPALIVE_LATE,
                "reads {gap:?} apart ({scheduled:?} of it scheduled)"
            );
        }
        // Read-only: nothing else went to the cube, and nothing changed.
        assert_eq!(keepalive_call_kinds(&mock).into_iter().collect::<Vec<_>>(), vec!["read_status"]);
        assert_keepalive_only_reads_after_an_idle_interval(&mock);
        assert_eq!(ops, ops0, "SET_OUTPUT or another command went out while idle");
        assert!(others.is_empty(), "session USB calls while DISARMED: {others:?}");
        assert_eq!(writes, 0, "samples written while DISARMED");
        assert_eq!(out, OutputState::Disarmed);
        assert!(connected);
        // /api/live (additive fields).
        let json = serde_json::to_value(&snap).unwrap();
        assert!(json["keepalive_reads"].as_u64().unwrap() >= 3, "{json}");
        let ago = json["keepalive_last_ms_ago"].as_u64().expect("keepalive_last_ms_ago");
        assert!(ago <= (USB_KEEPALIVE_INTERVAL + WAIT).as_millis() as u64, "{ago}");
        assert!(json.get("keepalive_last_at_ms").is_none(), "internal timestamp served");
        assert_eq!(snap.cube_output_enabled, Some(false), "{snap:?}");
        assert_eq!(snap.verdict, live::V_OUTPUT_OFF);
        assert!(!snap.fault);
        assert!(snap.last_usb_error.is_none(), "{snap:?}");
        assert_eq!(snap.usb_drops, 0);
    }

    /// Spec (T155): no keep-alive read while LASER ON streams (the data
    /// writes keep the cube awake); after BLACKOUT the reads resume 2 s
    /// after the disarm's last transfer.
    #[test]
    fn t155_keepalive_stops_while_laser_on_streams_and_resumes_after_blackout() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        let engine = Engine::start(&state);
        live_on(&state);
        assert!(wait_until(WAIT, || lit_samples(&mock) > 0), "LASER ON never lit");

        // Stream for well over an interval, with plenty of chunks landing.
        let t0 = Instant::now();
        let n0 = write_count(&mock);
        let streamed = wait_until(2 * WAIT, || {
            t0.elapsed() >= USB_KEEPALIVE_INTERVAL + Duration::from_secs(1) && write_count(&mock) >= n0 + 50
        });
        let t1 = Instant::now();
        assert!(streamed, "LASER ON did not keep streaming");
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        let during: Vec<Instant> = keepalive_reads(&mock).into_iter().filter(|&t| t >= t0 && t <= t1).collect();

        mock.lock().unwrap().ops.clear();
        let blackout_at = Instant::now();
        state.blackout(None);
        assert!(
            wait_until(WAIT, || mock.lock().unwrap().ops.contains(&MockOp::SetOutput(0))),
            "BLACKOUT never reached the cube"
        );
        let resumed = wait_until(USB_KEEPALIVE_INTERVAL + WAIT, || {
            keepalive_reads(&mock).iter().any(|&t| t > blackout_at)
        });
        let ran = engine.stop();
        let reads = keepalive_reads(&mock);
        let (last_session, ops) = {
            let m = mock.lock().unwrap();
            let first = reads.iter().copied().find(|&t| t > blackout_at);
            let last = first.and_then(|f| {
                m.calls.iter().filter(|c| !c.keepalive && c.at < f).map(|c| c.at).chain(m.writes.iter().map(|w| w.at)).max()
            });
            (last, m.ops.clone())
        };
        let out = state.safety.output_state();
        state.usb.lock().unwrap().disconnect();

        // While streaming: none, unless this whole process was descheduled
        // for the idle stretch before it (a VM pause stops the stream too).
        for &at in &during {
            let prev = mock
                .lock()
                .unwrap()
                .writes
                .iter()
                .map(|w| w.at)
                .filter(|&w| w < at)
                .max()
                .expect("a write before the read");
            let scheduled = (at - prev).saturating_sub(unscheduled(&ran, prev, at));
            assert!(scheduled < Duration::from_millis(250), "keep-alive read while LASER ON streamed ({scheduled:?} scheduled idle)");
        }
        // After BLACKOUT: resumes about one interval after the last session transfer.
        assert!(resumed, "no keep-alive read after BLACKOUT");
        let first = reads.iter().copied().find(|&t| t > blackout_at).unwrap();
        let last_session = last_session.expect("the blackout's SET_OUTPUT(0) and 0x81");
        let idle = first - last_session;
        assert!(idle >= USB_KEEPALIVE_INTERVAL, "resumed {idle:?} after the last transfer");
        let scheduled = idle.saturating_sub(unscheduled(&ran, last_session, first));
        assert!(scheduled <= USB_KEEPALIVE_INTERVAL + KEEPALIVE_LATE, "resumed {idle:?} ({scheduled:?} scheduled) after the blackout");
        // Never touched output.
        assert_eq!(out, OutputState::Disarmed);
        assert!(!ops.contains(&MockOp::SetOutput(1)), "{ops:?}");
        assert_eq!(ops.iter().filter(|o| **o == MockOp::SetOutput(0)).count(), 1, "{ops:?}");
        assert_eq!(keepalive_call_kinds(&mock).into_iter().collect::<Vec<_>>(), vec!["read_status"]);
        assert_keepalive_only_reads_after_an_idle_interval(&mock);
    }

    /// Spec (T155): a failing keep-alive read sets `last_usb_error` and
    /// nothing else: no drop, no disconnect, no arm (DISARMED stays
    /// DISARMED), no command, no faster retry; it counts again once reads work.
    #[test]
    fn t155_failing_keepalive_read_only_sets_last_usb_error() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let (ops0, writes0) = {
            let mut m = mock.lock().unwrap();
            m.fail_status = true;
            (m.ops.clone(), m.writes.len())
        };
        let engine = Engine::start(&state);
        let failed = wait_until(2 * USB_KEEPALIVE_INTERVAL + WAIT, || {
            keepalive_reads(&mock).len() >= 2
                && state.live.snapshot().last_usb_error.is_some_and(|e| e.contains("keep-alive"))
        });
        let s = state.live_snapshot();
        let flagged = state.usb.lock().unwrap().disconnected_flag.load(Ordering::SeqCst);
        let connected = state.usb.lock().unwrap().status().connected;
        let out = state.safety.output_state();
        let tries = keepalive_reads(&mock);

        // Reads work again: the next one counts.
        mock.lock().unwrap().fail_status = false;
        let recovered = wait_until(USB_KEEPALIVE_INTERVAL + WAIT, || state.live.snapshot().keepalive_reads >= 1);
        let ran = engine.stop();
        let after = state.live_snapshot();
        let out_after = state.safety.output_state();
        let (ops, writes) = {
            let m = mock.lock().unwrap();
            (m.ops.clone(), m.writes.len())
        };
        state.usb.lock().unwrap().disconnect();

        assert!(failed, "no failed keep-alive read recorded: {:?}", s.last_usb_error);
        let err = s.last_usb_error.as_deref().unwrap_or("");
        assert!(err.contains("cube status read-back failed (keep-alive)") && err.contains("mock: status read failed"), "{err}");
        assert!(s.last_usb_error_age_ms.is_some());
        assert_eq!(s.usb_drops, 0, "a failed keep-alive read counted as a drop");
        assert_eq!(s.idle_ms_before_fault, None);
        assert!(!flagged, "a failed keep-alive read flagged a disconnect");
        assert!(connected, "a failed keep-alive read dropped the session");
        assert!(s.usb_connected);
        assert_eq!(out, OutputState::Disarmed, "a failed keep-alive read changed the output state");
        assert_eq!((s.keepalive_reads, s.keepalive_last_ms_ago), (0, None), "a failed read counted");
        // Retried an interval later, not hammered.
        let gap = tries[1] - tries[0];
        assert!(gap >= USB_KEEPALIVE_INTERVAL, "retried after {gap:?}");
        assert!(
            gap.saturating_sub(unscheduled(&ran, tries[0], tries[1])) <= USB_KEEPALIVE_INTERVAL + KEEPALIVE_LATE,
            "retried after {gap:?}"
        );
        assert!(recovered, "keep-alive never recovered: {after:?}");
        assert!(after.keepalive_last_ms_ago.is_some());
        assert_eq!(out_after, OutputState::Disarmed);
        assert_eq!(ops, ops0, "commands sent: {ops:?}");
        assert_eq!(writes, writes0);
        assert_eq!(keepalive_call_kinds(&mock).into_iter().collect::<Vec<_>>(), vec!["read_status"]);
        assert_keepalive_only_reads_after_an_idle_interval(&mock);
    }

    /// Spec (T155, coordinator): the keep-alive runs only while DISARMED, so
    /// one is never in flight when a disarm needs the link. ARMED and idle
    /// for 3 s (over an interval): no read. Back to DISARMED: reads resume.
    #[test]
    fn t155_no_keepalive_while_armed_and_idle() {
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        state.safety.set_output_state(OutputState::Armed);
        let armed_at = Instant::now();
        let (ops0, calls0) = {
            let m = mock.lock().unwrap();
            (m.ops.clone(), m.calls.len())
        };
        let engine = Engine::start(&state);
        let held = wait_until(Duration::from_secs(3) + WAIT, || armed_at.elapsed() >= Duration::from_secs(3));
        let out = state.safety.output_state();
        let during = keepalive_reads(&mock);
        let others: Vec<&'static str> =
            mock.lock().unwrap().calls[calls0..].iter().filter(|c| !c.keepalive).map(|c| c.what).collect();

        state.safety.disarm();
        let disarmed_at = Instant::now();
        let resumed = wait_until(WAIT, || keepalive_reads(&mock).iter().any(|&t| t >= disarmed_at));
        let ran = engine.stop();
        let first = keepalive_reads(&mock).into_iter().find(|&t| t >= disarmed_at);
        let ops = mock.lock().unwrap().ops.clone();
        state.usb.lock().unwrap().disconnect();

        assert!(held);
        assert_eq!(out, OutputState::Armed, "left ARMED during the check");
        assert!(during.is_empty(), "keep-alive read while ARMED: {:?} after ARM", during.iter().map(|t| *t - armed_at).collect::<Vec<_>>());
        assert!(others.is_empty(), "USB calls while ARMED and idle: {others:?}");
        // The link sat idle for over an interval, so DISARMED reads at the next poll.
        assert!(resumed, "no keep-alive read after DISARMED");
        let first = first.unwrap();
        let late = (first - disarmed_at).saturating_sub(unscheduled(&ran, disarmed_at, first));
        assert!(late <= KEEPALIVE_HELD_POLL + KEEPALIVE_LATE, "resumed {late:?} (scheduled) after DISARMED");
        assert_eq!(ops, ops0, "commands sent: {ops:?}");
        assert_eq!(keepalive_call_kinds(&mock).into_iter().collect::<Vec<_>>(), vec!["read_status"]);
        assert_keepalive_only_reads_after_an_idle_interval(&mock);
    }

    /// Spec (T155): nothing runs when disconnected, whether the operator
    /// disconnected or a fault ended the session (before the feeder has
    /// cleaned up), and nothing runs before a connect.
    #[test]
    fn t155_no_keepalive_when_disconnected() {
        // Operator disconnect: the thread is stopped and joined.
        let state = AppState::new(true, 0);
        let mock = connect_mock(&state);
        state.usb.lock().unwrap().disconnect();
        let off_at = Instant::now();

        // A fault (an unplug mid-stream), with no feeder to clean up after it.
        let faulted = AppState::new(true, 0);
        let mock2 = connect_mock(&faulted);
        faulted.safety.set_output_state(OutputState::LaserOn);
        faulted.usb.lock().unwrap().arm().expect("arm the mock session");
        mock2.lock().unwrap().fail_writes = true;
        faulted.usb.lock().unwrap().send_frame(vec![LaserPoint::blanked(0.0, 0.0); 64]);
        assert!(
            wait_until(WAIT, || !faulted.usb.lock().unwrap().status().connected),
            "mock session never dropped"
        );
        let fault_at = Instant::now();
        assert!(faulted.usb.lock().unwrap().session.is_some(), "the session was cleaned up");

        // Never connected: an allowed manager with no session.
        let idle = AppState::new(true, 0);

        // Watch for more than an interval past both.
        let watched = wait_until(USB_KEEPALIVE_INTERVAL + Duration::from_secs(1) + WAIT, || {
            off_at.elapsed() >= USB_KEEPALIVE_INTERVAL + Duration::from_secs(1)
                && fault_at.elapsed() >= USB_KEEPALIVE_INTERVAL + Duration::from_secs(1)
        });
        assert!(watched);
        assert!(keepalive_reads(&mock).is_empty(), "keep-alive read after disconnect");
        assert!(keepalive_call_kinds(&mock2).is_empty(), "keep-alive ran on a faulted session");
        assert_eq!(state.live.snapshot().keepalive_reads, 0);
        assert_eq!(faulted.live.snapshot().keepalive_reads, 0);
        assert_eq!(idle.live.snapshot().keepalive_reads, 0);
        assert!(idle.live.snapshot().keepalive_last_ms_ago.is_none());
        faulted.usb.lock().unwrap().disconnect();
    }

    /// The keep-alive step on its own (no waiting): never waits on a held
    /// link, reads only while DISARMED with the cube's output not enabled by
    /// the session and once the link is due, and stops for good once the
    /// fault path or the transport's drop closes the link.
    #[test]
    fn t155_keepalive_step_never_waits_and_stops_once_the_link_closes() {
        let (transport, mock) = MockTransport::new(false, false);
        let link = Arc::new(UsbLink::new());
        let live = SharedLive::new(true);
        let safety = SharedSafety::default();
        let mut linked = LinkedTransport::install(link.clone(), Box::new(transport));

        // Just opened: not due yet.
        assert_eq!(link.keepalive_step(&live, &safety, USB_KEEPALIVE_INTERVAL), KeepAliveStep::NotDue);
        // Due (a zero interval): one read, counted.
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Read { ok: true });
        assert_eq!(live.snapshot().keepalive_reads, 1);
        // A session call holds the link: the step returns at once, sends nothing.
        {
            let _session = lock(&link.transport);
            assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Busy);
        }
        // ARMED or LASER ON: nothing, however long the link has been idle.
        for st in [OutputState::Armed, OutputState::LaserOn] {
            safety.set_output_state(st);
            assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::NotDisarmed);
        }
        // The session enabled the cube's output: nothing even if DISARMED,
        // until its SET_OUTPUT(0) has succeeded.
        linked.enable_output().unwrap();
        safety.disarm();
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::NotDisarmed);
        linked.disable_output().unwrap();
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Read { ok: true });
        // A failed read is reported as such and only recorded.
        mock.lock().unwrap().fail_status = true;
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Read { ok: false });
        let s = live.snapshot();
        assert_eq!((s.keepalive_reads, s.usb_drops), (2, 0));
        assert!(s.last_usb_error.as_deref().unwrap_or("").contains("(keep-alive)"));
        // The session dropped its transport: closed for good.
        drop(linked);
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Closed);
        // Only the three reads went out from the step; the rest is the session's.
        let kinds: Vec<&str> = mock.lock().unwrap().calls.iter().map(|c| c.what).collect();
        assert_eq!(kinds, vec!["read_status", "enable_output", "disable_output", "read_status", "read_status"]);

        // The fault path closes the link before its safe-off.
        let (transport, _mock) = MockTransport::new(false, false);
        let mut backend = VerifiedLaserCubeBackend::with_opener(
            Box::new(move || Ok(Box::new(transport) as Box<dyn LaserCubeTransport>)),
            SharedSafety::default(),
            Arc::new(AtomicBool::new(false)),
            Arc::new(Mutex::new(None)),
        );
        backend.connect().unwrap();
        let link = backend.link.clone();
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Read { ok: true });
        let _ = backend.record_fault("mock fault".into());
        assert!(link.closing.load(Ordering::SeqCst));
        assert_eq!(link.keepalive_step(&live, &safety, Duration::ZERO), KeepAliveStep::Closed);
    }
}
