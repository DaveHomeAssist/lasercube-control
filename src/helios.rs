//! v2.0 Helios USB DAC behind `DacOutput` (T126, per LASERBOT T118).
//!
//! Safety invariants:
//! - Off unless `--multi-dac` and `--allow-usb` are both active and a Helios is found.
//! - Connect and reconnect ALWAYS enforce safe-off (`STOP` 0x01 + `SET_SHUTTER(0)`)
//!   and leave the DAC DISARMED; never re-arms or reopens the shutter on reconnect.
//! - Two-stage blackout: `disarm()` stops new lit frames immediately (stage 1),
//!   then `hard_cut()` sends `STOP` (0x01) followed by `SET_SHUTTER(0)` (stage 2)
//!   so any playing/queued frame stops immediately.
//! - Every frame polls `GET_STATUS` (0x03) before writing, clamps PPS to 7..=65535,
//!   caps frames to 4095 points, and encodes with `WriteFrameFlags::SINGLE_MODE`.
//! - `GET_STATUS` failures are transient or fatal errors, distinct from NotReady.
//!   [`HELIOS_STATUS_ERROR_LIMIT`] consecutive transient failures run the
//!   two-stage blackout (`STOP` then `SET_SHUTTER(0)`), then disarm and fault.
//! - `clear_fault` reopens a replugged DAC through [`HeliosOutput::reconnect`]:
//!   `HeliosBackend::connect` (same USB port), then `STOP` and `SET_SHUTTER(0)`.
//!   It does not use laser-dac's presentation reconnect, which would open the
//!   shutter again. The DAC stays DISARMED until an explicit ARM.

use crate::dac_router::{BlackoutPlane, DacOutput, DacOutputKind, DacOutputStatus};
use crate::safety::is_lit;
use laser_dac::backend::{DacBackend, FrameSwapBackend};
use laser_dac::protocols::helios::{
    encode_frame_into, HeliosBackend, HeliosDac, Point as HeliosPoint, WriteFrameFlags,
    HELIOS_MAX_POINTS as SDK_MAX_POINTS,
};
use laser_dac::{Error as LaserDacError, LaserPoint};
use std::fmt;

/// Helios SDK point-rate bounds (T118 §1).
pub const HELIOS_PPS_MIN: u32 = 7;
pub const HELIOS_PPS_MAX: u32 = 65_535;
/// Maximum points per Helios frame (double-buffered frame-swap limit).
pub const HELIOS_MAX_POINTS: usize = SDK_MAX_POINTS;
/// Consecutive non-fatal `GET_STATUS` failures before closing and faulting
/// (matches `laser-dac`'s `STATUS_ERROR_LIMIT`).
pub const HELIOS_STATUS_ERROR_LIMIT: u32 = 50;

/// Encode normalized `LaserPoint`s into the Helios wire format (7 bytes/point:
/// 12-bit inverted XY packed into 3 bytes + 8-bit R, G, B, I, plus the 5-byte
/// PPS/count/`SINGLE_MODE` trailer).
pub fn encode_helios_wire_frame(pps: u32, points: &[LaserPoint]) -> Vec<u8> {
    let clamped_pps = pps.clamp(HELIOS_PPS_MIN, HELIOS_PPS_MAX);
    let capped = &points[..points.len().min(HELIOS_MAX_POINTS)];
    let helios_pts: Vec<HeliosPoint> = capped.iter().map(HeliosPoint::from).collect();
    let mut buf = Vec::with_capacity(helios_pts.len() * 7 + 5);
    encode_frame_into(clamped_pps, &helios_pts, WriteFrameFlags::SINGLE_MODE, &mut buf);
    buf
}

/// Transport-level error from a Helios USB DAC (or fake test transport).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeliosTransportError {
    /// Physical unplug or fatal USB error (`NoDevice`, `Io`, `Pipe`).
    Disconnected(String),
    /// Transient / non-fatal transfer or status error.
    Transient(String),
}

impl HeliosTransportError {
    pub fn is_fatal(&self) -> bool {
        matches!(self, Self::Disconnected(_))
    }
}

impl fmt::Display for HeliosTransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Disconnected(msg) | Self::Transient(msg) => f.write_str(msg),
        }
    }
}

impl std::error::Error for HeliosTransportError {}

/// Transport seam for a Helios USB DAC so tests can exercise connect, point
/// format, `GET_STATUS` polling, two-stage blackout (`STOP` + shutter), unplug,
/// and disarmed-on-reconnect without physical hardware.
pub trait HeliosTransport: Send {
    fn connect(&mut self) -> Result<(), HeliosTransportError>;
    fn disconnect(&mut self) -> Result<(), HeliosTransportError>;
    fn is_connected(&self) -> bool;
    /// Poll `GET_STATUS` (0x03).
    ///
    /// `Ok(true)` is Ready (`0x83, 1`). `Ok(false)` is NotReady (`0x83, 0`).
    /// `Err(Transient)` is a failed poll (timeout, short read, bad reply).
    /// `Err(Disconnected)` is a fatal USB error or a closed handle.
    fn poll_status(&mut self) -> Result<bool, HeliosTransportError>;
    /// Send `SET_SHUTTER` (0x02).
    fn set_shutter(&mut self, open: bool) -> Result<(), HeliosTransportError>;
    /// Send `STOP` (0x01).
    fn stop(&mut self) -> Result<(), HeliosTransportError>;
    /// Send a frame (`pps` already clamped to `7..=65535`, `points.len() <= 4095`).
    fn write_frame(&mut self, pps: u32, points: &[LaserPoint]) -> Result<(), HeliosTransportError>;
    /// Firmware version probed on connect, if available.
    fn firmware_version(&self) -> Option<u32> {
        None
    }
}

/// Production Helios USB transport backed by `laser-dac`'s `HeliosBackend`
/// (`helios` feature with `default-features = false`, vendored `rusb`).
pub struct LaserDacHeliosTransport {
    backend: HeliosBackend,
}

impl LaserDacHeliosTransport {
    pub fn from_dac(dac: HeliosDac) -> Self {
        Self {
            backend: HeliosBackend::from_dac(dac),
        }
    }

    fn map_err(err: LaserDacError) -> HeliosTransportError {
        if err.is_disconnected() {
            HeliosTransportError::Disconnected(err.to_string())
        } else {
            HeliosTransportError::Transient(err.to_string())
        }
    }
}

impl HeliosTransport for LaserDacHeliosTransport {
    fn connect(&mut self) -> Result<(), HeliosTransportError> {
        self.backend.connect().map_err(Self::map_err)
    }

    fn disconnect(&mut self) -> Result<(), HeliosTransportError> {
        self.backend.disconnect().map_err(Self::map_err)
    }

    fn is_connected(&self) -> bool {
        self.backend.is_connected()
    }

    fn poll_status(&mut self) -> Result<bool, HeliosTransportError> {
        // `is_ready_for_frame` returns false for both NotReady and a failed
        // GET_STATUS, then closes the handle at its own limit of 50. That
        // hides the fault until the DAC looks unplugged, with the shutter
        // still open. `poll_status` returns the error and leaves a non-fatal
        // failure's handle open so we can still send STOP and SET_SHUTTER(0).
        self.backend.poll_status().map_err(Self::map_err)
    }

    fn set_shutter(&mut self, open: bool) -> Result<(), HeliosTransportError> {
        self.backend.set_shutter(open).map_err(Self::map_err)
    }

    fn stop(&mut self) -> Result<(), HeliosTransportError> {
        self.backend.stop().map_err(Self::map_err)
    }

    fn write_frame(&mut self, pps: u32, points: &[LaserPoint]) -> Result<(), HeliosTransportError> {
        self.backend
            .write_frame_after_ready(pps, points)
            .map(|_| ())
            .map_err(Self::map_err)
    }

    fn firmware_version(&self) -> Option<u32> {
        self.backend.firmware_version()
    }
}

/// Helios USB DAC output implementing `DacOutput` for `DacRouter`.
pub struct HeliosOutput<T: HeliosTransport> {
    id: String,
    transport: T,
    plane: BlackoutPlane,
    pps: u32,
    armed: bool,
    faulted: bool,
    hard_cuts: u64,
    chunks_sent: u64,
    lit_chunks_sent: u64,
    last_peak_intensity: u16,
    last_error: Option<String>,
    consecutive_status_errors: u32,
    not_ready_skips: u64,
}

impl<T: HeliosTransport> HeliosOutput<T> {
    pub fn new(id: impl Into<String>, transport: T, plane: BlackoutPlane, pps: u32) -> Self {
        Self {
            id: id.into(),
            transport,
            plane,
            pps: pps.clamp(HELIOS_PPS_MIN, HELIOS_PPS_MAX),
            armed: false,
            faulted: false,
            hard_cuts: 0,
            chunks_sent: 0,
            lit_chunks_sent: 0,
            last_peak_intensity: 0,
            last_error: None,
            consecutive_status_errors: 0,
            not_ready_skips: 0,
        }
    }

    /// Connect to the Helios DAC and immediately enforce safe-off state:
    /// `STOP` (0x01) + `SET_SHUTTER(0)`, always staying DISARMED.
    pub fn connect(&mut self) -> Result<(), String> {
        self.armed = false;
        self.consecutive_status_errors = 0;
        self.transport.connect().map_err(|e| {
            let msg = format!("Helios '{}' connect failed: {e}", self.id);
            self.last_error = Some(msg.clone());
            msg
        })?;
        self.enforce_safe_off()?;
        self.last_error = None;
        Ok(())
    }

    /// Reconnect after an unplug or fault. Mirrors T118 section 3 item 1:
    /// always disarms and never reopens the shutter on return.
    ///
    /// Uses this transport's `disconnect` + `connect` (Helios: `HeliosBackend::connect`,
    /// which re-binds the same USB port and does not touch the shutter) and
    /// then [`Self::enforce_safe_off`]. It does not call laser-dac's
    /// presentation `reconnect()`, which would run the arm sequence and
    /// `set_shutter(true)`.
    pub fn reconnect(&mut self) -> Result<(), String> {
        self.armed = false;
        let _ = self.transport.disconnect();
        self.connect()
    }

    fn enforce_safe_off(&mut self) -> Result<(), String> {
        self.armed = false;
        let stop_res = self.transport.stop();
        let shutter_res = self.transport.set_shutter(false);
        match (stop_res, shutter_res) {
            (Ok(()), Ok(())) => Ok(()),
            (Err(e), Ok(())) => {
                let msg = format!("Helios '{}' STOP failed: {e}", self.id);
                self.faulted = true;
                self.last_error = Some(msg.clone());
                Err(msg)
            }
            (Ok(()), Err(e)) => {
                let msg = format!("Helios '{}' SET_SHUTTER(0) failed: {e}", self.id);
                self.faulted = true;
                self.last_error = Some(msg.clone());
                Err(msg)
            }
            (Err(e1), Err(e2)) => {
                let msg = format!(
                    "Helios '{}' hard cut failed (STOP: {e1}; SET_SHUTTER(0): {e2})",
                    self.id
                );
                self.faulted = true;
                self.last_error = Some(msg.clone());
                Err(msg)
            }
        }
    }

    fn fault_disconnect(&mut self, msg: String) -> String {
        self.armed = false;
        self.faulted = true;
        self.last_peak_intensity = 0;
        self.last_error = Some(msg.clone());
        let _ = self.transport.disconnect();
        msg
    }

    /// Fifty transient `GET_STATUS` failures: two-stage blackout while the
    /// handle is still open, then close it and fault. A fatal unplug uses
    /// [`Self::fault_disconnect`] instead, because the handle is already gone.
    fn fault_status_limit(&mut self, detail: &HeliosTransportError) -> String {
        let poll_msg = format!(
            "Helios '{}' closed after {} consecutive status poll failures: {detail}",
            self.id, self.consecutive_status_errors
        );
        let cut = self.hard_cut();
        let _ = self.transport.disconnect();
        self.armed = false;
        self.faulted = true;
        self.last_peak_intensity = 0;
        let msg = match cut {
            Ok(()) => poll_msg,
            Err(cut_err) => format!("{poll_msg}; blackout: {cut_err}"),
        };
        self.last_error = Some(msg.clone());
        msg
    }

    pub fn not_ready_skips(&self) -> u64 {
        self.not_ready_skips
    }

    pub fn firmware_version(&self) -> Option<u32> {
        self.transport.firmware_version()
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }
}

impl<T: HeliosTransport> DacOutput for HeliosOutput<T> {
    fn id(&self) -> &str {
        &self.id
    }

    fn kind(&self) -> DacOutputKind {
        DacOutputKind::HeliosUsb
    }

    fn status(&self) -> DacOutputStatus {
        let connected = self.transport.is_connected();
        DacOutputStatus {
            id: self.id.clone(),
            kind: DacOutputKind::HeliosUsb,
            connected,
            armed: connected && self.armed && !self.faulted && !self.plane.is_blacked_out(),
            faulted: self.faulted,
            hard_cuts: self.hard_cuts,
            chunks_sent: self.chunks_sent,
            lit_chunks_sent: self.lit_chunks_sent,
            last_peak_intensity: self.last_peak_intensity,
            last_error: self.last_error.clone(),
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
        if !self.transport.is_connected() {
            self.armed = false;
            return Err(format!("Helios '{}' is not connected", self.id));
        }
        if let Err(e) = self.transport.set_shutter(true) {
            let msg = format!("Helios '{}' SET_SHUTTER(1) failed: {e}", self.id);
            if e.is_fatal() {
                return Err(self.fault_disconnect(msg));
            }
            self.armed = false;
            self.last_error = Some(msg.clone());
            return Err(msg);
        }
        self.armed = true;
        Ok(())
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.last_peak_intensity = 0;
    }

    fn hard_cut(&mut self) -> Result<(), String> {
        self.armed = false;
        self.last_peak_intensity = 0;
        self.hard_cuts += 1;
        if !self.transport.is_connected() {
            return Ok(());
        }
        self.enforce_safe_off()
    }

    fn send_frame(&mut self, points: &[LaserPoint]) -> Result<(), String> {
        self.chunks_sent += 1;
        if self.plane.is_blacked_out() || !self.armed {
            self.armed = false;
            self.last_peak_intensity = 0;
            return Ok(());
        }
        if !self.transport.is_connected() {
            return Err(self.fault_disconnect(format!("Helios '{}' disconnected", self.id)));
        }

        // Poll GET_STATUS (0x03) before every frame (T118 §1).
        match self.transport.poll_status() {
            Ok(true) => {
                self.consecutive_status_errors = 0;
            }
            Ok(false) => {
                self.consecutive_status_errors = 0;
                self.not_ready_skips += 1;
                return Ok(());
            }
            Err(e) if e.is_fatal() => {
                return Err(self.fault_disconnect(format!(
                    "Helios '{}' fatal status poll error: {e}",
                    self.id
                )));
            }
            Err(e) => {
                self.consecutive_status_errors += 1;
                if self.consecutive_status_errors >= HELIOS_STATUS_ERROR_LIMIT {
                    return Err(self.fault_status_limit(&e));
                }
                self.last_error = Some(format!("Helios '{}' status poll: {e}", self.id));
                return Ok(());
            }
        }

        let capped = &points[..points.len().min(HELIOS_MAX_POINTS)];
        let peak = capped
            .iter()
            .filter(|p| is_lit(p))
            .map(|p| p.intensity)
            .max()
            .unwrap_or(0);
        if let Err(e) = self.transport.write_frame(self.pps, capped) {
            let msg = format!("Helios '{}' write_frame failed: {e}", self.id);
            if e.is_fatal() {
                return Err(self.fault_disconnect(msg));
            }
            self.last_error = Some(msg.clone());
            return Err(msg);
        }
        self.last_peak_intensity = peak;
        if peak > 0 {
            self.lit_chunks_sent += 1;
        }
        Ok(())
    }

    fn set_pps(&mut self, pps: u32) -> u32 {
        self.pps = pps.clamp(HELIOS_PPS_MIN, HELIOS_PPS_MAX);
        self.pps
    }

    fn clear_fault(&mut self) {
        self.consecutive_status_errors = 0;
        // Reopen a replugged DAC. `reconnect` stays DISARMED and sends
        // STOP + SET_SHUTTER(0). It does not use laser-dac's session
        // reconnect, which would open the shutter. A failed reopen keeps
        // the fault so the operator can try again once the DAC is back.
        match self.reconnect() {
            Ok(()) => {
                self.faulted = false;
                self.armed = false;
                self.last_error = None;
            }
            Err(e) => {
                self.armed = false;
                self.faulted = true;
                self.last_error = Some(e);
            }
        }
    }
}

/// Discover any connected Helios USB DACs for `--multi-dac --allow-usb`.
/// Each opened DAC is immediately placed in safe-off (`STOP` + shutter closed)
/// and returned DISARMED. Returns an empty list if none are connected.
pub fn discover_helios_outputs(plane: BlackoutPlane) -> Vec<HeliosOutput<LaserDacHeliosTransport>> {
    let dacs = match HeliosBackend::discover() {
        Ok(dacs) => dacs,
        Err(e) => {
            log::debug!("helios: discovery unavailable: {e}");
            return Vec::new();
        }
    };
    let mut outputs = Vec::new();
    for (idx, dac) in dacs.into_iter().enumerate() {
        let id = format!("helios-usb-{idx}");
        let mut out = HeliosOutput::new(
            id.clone(),
            LaserDacHeliosTransport::from_dac(dac),
            plane.clone(),
            crate::safety::DEFAULT_MAX_PPS,
        );
        match out.connect() {
            Ok(()) => {
                log::info!(
                    "helios: attached '{id}' (fw={:?}, disarmed, shutter closed)",
                    out.firmware_version()
                );
                outputs.push(out);
            }
            Err(e) => {
                log::warn!("helios: skipping '{id}': {e}");
            }
        }
    }
    outputs
}
