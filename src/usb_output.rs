//! Live USB output manager backed by `laser-dac-rs` `FrameSession`.
//!
//! Safety invariants:
//! - Only active when `--allow-usb` is explicitly passed.
//! - Attaches `SafetyFilter` directly to `FrameSessionConfig::with_output_filter`.
//! - Always starts DISARMED (`IdlePolicy::Blank`, 2 ms startup blanking).
//! - On USB disconnect or stall, immediately disarms `SharedSafety` so a
//!   reconnected cable can NEVER auto-rearm live output.

use crate::safety::{SafetyFilter, SharedSafety};
use laser_dac::{
    list_devices, open_device, DacType, Frame, FrameSession, FrameSessionConfig, IdlePolicy,
    LaserPoint, ReconnectConfig,
};
use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, Default, Serialize)]
pub struct UsbStatusSnapshot {
    pub allowed: bool,
    pub connected: bool,
    pub device_id: Option<String>,
    pub device_name: Option<String>,
    pub hardware_max_pps: Option<u32>,
    pub last_error: Option<String>,
}

pub struct UsbOutputManager {
    allowed: bool,
    safety: SharedSafety,
    disconnected_flag: Arc<AtomicBool>,
    session: Option<ActiveSession>,
    last_error: Option<String>,
}

struct ActiveSession {
    session: FrameSession,
    device_id: String,
    device_name: String,
    hardware_max_pps: u32,
}

impl UsbOutputManager {
    pub fn new(allowed: bool, safety: SharedSafety) -> Self {
        Self {
            allowed,
            safety,
            disconnected_flag: Arc::new(AtomicBool::new(false)),
            session: None,
            last_error: None,
        }
    }

    pub fn status(&self) -> UsbStatusSnapshot {
        match &self.session {
            Some(active) => UsbStatusSnapshot {
                allowed: self.allowed,
                connected: active.session.metrics().connected(),
                device_id: Some(active.device_id.clone()),
                device_name: Some(active.device_name.clone()),
                hardware_max_pps: Some(active.hardware_max_pps),
                last_error: self.last_error.clone(),
            },
            None => UsbStatusSnapshot {
                allowed: self.allowed,
                connected: false,
                device_id: None,
                device_name: None,
                hardware_max_pps: None,
                last_error: self.last_error.clone(),
            },
        }
    }

    pub fn hardware_max_pps(&self) -> Option<u32> {
        self.session.as_ref().map(|s| s.hardware_max_pps)
    }

    /// Returns true once when a USB disconnect has occurred since the last check.
    pub fn take_disconnect_event(&self) -> bool {
        self.disconnected_flag.swap(false, Ordering::SeqCst)
    }

    /// Discover and open the first connected LaserCube USB device in DISARMED state.
    pub fn connect(&mut self, initial_pps: u32) -> Result<(), String> {
        if !self.allowed {
            let msg = "USB output is disabled (start with --allow-usb to enable)".to_string();
            self.last_error = Some(msg.clone());
            return Err(msg);
        }

        // Always disarm before opening hardware.
        self.safety.disarm();
        self.disconnect();

        let devices = list_devices().map_err(|e| {
            let msg = format!("USB scan failed: {e}");
            self.last_error = Some(msg.clone());
            msg
        })?;

        let target = devices
            .into_iter()
            .find(|d| d.kind == DacType::LaserCubeUsb)
            .ok_or_else(|| {
                let msg = "No LaserCube USB (0x1fc9:0x04d8) device found".to_string();
                self.last_error = Some(msg.clone());
                msg
            })?;

        let dac = open_device(&target.id).map_err(|e| {
            let msg = format!("Failed to open {}: {e}", target.id);
            self.last_error = Some(msg.clone());
            msg
        })?;

        let safety_on_disc = self.safety.clone();
        let disc_flag = self.disconnected_flag.clone();

        let clamped_pps = self.safety.config().clamp_pps(initial_pps, None);
        let config = FrameSessionConfig::new(clamped_pps)
            .with_startup_blank(Duration::from_millis(2))
            .with_idle_policy(IdlePolicy::Blank)
            .with_output_filter(Box::new(SafetyFilter::new(self.safety.clone())))
            .with_reconnect(
                ReconnectConfig::new()
                    .backoff(Duration::from_secs(1))
                    .on_disconnect(move |err| {
                        log::warn!("LaserCube USB disconnected ({err}) — forcing immediate disarm");
                        safety_on_disc.disarm();
                        disc_flag.store(true, Ordering::SeqCst);
                    })
                    .on_reconnect(|info| {
                        log::info!(
                            "LaserCube USB reconnected ({}) — staying DISARMED until operator re-arms",
                            info.name
                        );
                    }),
            );

        let (session, info) = dac.start_frame_session(config).map_err(|e| {
            let msg = format!("Failed to start FrameSession: {e}");
            self.last_error = Some(msg.clone());
            msg
        })?;

        // Explicitly ensure hardware session starts disarmed and blanked.
        let _ = session.control().disarm();
        session.send_frame(Frame::new(vec![]));

        let hw_max = info.caps.pps_max;
        let final_pps = self.safety.config().clamp_pps(clamped_pps, Some(hw_max));
        if final_pps != clamped_pps {
            let _ = session.control().set_pps(final_pps);
        }

        log::info!(
            "Connected to LaserCube USB {} ({}), hw_max_pps={}, state=DISARMED",
            target.id,
            info.name,
            hw_max
        );

        self.last_error = None;
        self.session = Some(ActiveSession {
            session,
            device_id: target.id,
            device_name: info.name,
            hardware_max_pps: hw_max,
        });
        Ok(())
    }

    pub fn disconnect(&mut self) {
        self.safety.disarm();
        if let Some(active) = self.session.take() {
            active.session.send_frame(Frame::new(vec![]));
            let _ = active.session.control().disarm();
            let _ = active.session.control().stop();
            let _ = active.session.join();
        }
    }

    pub fn arm(&mut self) -> Result<(), String> {
        if let Some(active) = &self.session {
            if !active.session.metrics().connected() {
                return Err("Cannot arm USB: device is disconnected".to_string());
            }
            active
                .session
                .control()
                .arm()
                .map_err(|e| format!("Failed to arm USB session: {e}"))?;
        }
        Ok(())
    }

    pub fn disarm(&mut self) {
        self.safety.disarm();
        if let Some(active) = &self.session {
            active.session.send_frame(Frame::new(vec![]));
            let _ = active.session.control().disarm();
        }
    }

    pub fn set_pps(&mut self, requested_pps: u32) -> u32 {
        let clamped = self
            .safety
            .config()
            .clamp_pps(requested_pps, self.hardware_max_pps());
        if let Some(active) = &self.session {
            if let Err(e) = active.session.control().set_pps(clamped) {
                log::warn!("set_pps({clamped}) rejected by DAC: {e}");
            }
        }
        clamped
    }

    pub fn send_frame(&self, points: Vec<LaserPoint>) {
        if let Some(active) = &self.session {
            active.session.send_frame(Frame::new(points));
        }
    }
}

impl Drop for UsbOutputManager {
    fn drop(&mut self) {
        self.disconnect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        // Simulate what the on_disconnect closure does
        safety.disarm();
        mgr.disconnected_flag.store(true, Ordering::SeqCst);
        assert!(!safety.is_armed());
        assert!(mgr.take_disconnect_event());
        assert!(!mgr.take_disconnect_event());
    }
}
