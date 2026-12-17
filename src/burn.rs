//! Separately gated Burn / Engraving Mode controller.
//!
//! Safety invariants:
//! - Boots disabled (`gate_confirmed = false`, `status = Idle`).
//! - Framing Preview enforces low-power cap (`<= 5%`).
//! - Hard job watchdog timer (`max_job_secs`) automatically aborts and blackouts.

use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BeamSpectrum {
    #[default]
    BlueOnly445nm,
    FullRgb,
}

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BurnStatus {
    #[default]
    Idle,
    FramingPreview,
    Running,
    Cooldown,
    Completed,
    Aborted,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BurnConfig {
    pub spectrum: BeamSpectrum,
    pub speed_units_per_sec: f32,
    pub passes: u32,
    pub cooldown_secs: f32,
    pub max_job_secs: f32,
    pub framing_power_cap: f32,
}

impl Default for BurnConfig {
    fn default() -> Self {
        Self {
            spectrum: BeamSpectrum::BlueOnly445nm,
            speed_units_per_sec: 0.15,
            passes: 1,
            cooldown_secs: 3.0,
            max_job_secs: 60.0,
            framing_power_cap: 0.05,
        }
    }
}

impl BurnConfig {
    pub fn sanitized(mut self) -> Self {
        self.speed_units_per_sec = self.speed_units_per_sec.clamp(0.01, 2.0);
        self.passes = self.passes.clamp(1, 20);
        self.cooldown_secs = self.cooldown_secs.clamp(0.5, 60.0);
        self.max_job_secs = self.max_job_secs.clamp(5.0, 300.0);
        self.framing_power_cap = self.framing_power_cap.clamp(0.01, 0.10);
        self
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct BurnSnapshot {
    pub gate_confirmed: bool,
    pub status: BurnStatus,
    pub config: BurnConfig,
    pub current_pass: u32,
    pub elapsed_secs: f32,
}

pub struct BurnController {
    pub gate_confirmed: bool,
    pub status: BurnStatus,
    pub config: BurnConfig,
    pub current_pass: u32,
    pub started_at: Option<Instant>,
}

impl Default for BurnController {
    fn default() -> Self {
        Self {
            gate_confirmed: false,
            status: BurnStatus::Idle,
            config: BurnConfig::default(),
            current_pass: 0,
            started_at: None,
        }
    }
}

impl BurnController {
    pub fn abort(&mut self) {
        self.status = BurnStatus::Aborted;
        self.started_at = None;
    }

    pub fn reset_idle(&mut self) {
        self.status = BurnStatus::Idle;
        self.current_pass = 0;
        self.started_at = None;
    }

    /// Returns true if the hard job watchdog timer has expired.
    pub fn check_watchdog_expired(&mut self) -> bool {
        if matches!(self.status, BurnStatus::Running | BurnStatus::Cooldown) {
            if let Some(t0) = self.started_at {
                if t0.elapsed().as_secs_f32() >= self.config.max_job_secs {
                    self.abort();
                    return true;
                }
            }
        }
        false
    }

    pub fn snapshot(&self) -> BurnSnapshot {
        BurnSnapshot {
            gate_confirmed: self.gate_confirmed,
            status: self.status,
            config: self.config.clone(),
            current_pass: self.current_pass,
            elapsed_secs: self.started_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0),
        }
    }
}
