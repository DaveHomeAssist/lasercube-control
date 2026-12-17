//! Deterministic software safety filter for LaserCube output (v1).
//!
//! Enforces:
//! - Explicit 3-state output machine: `Disarmed` -> `Armed` (blanked) -> `LaserOn`
//! - Geometry transform: X/Y flip, scale, and offset
//! - Keep-in safety zone AND arbitrary keep-out blanking masks
//! - Master dimmer (0–100%, default 10%)
//! - Show-mode static-beam dwell guard
//! - 25 kpps default scan-rate cap for Gen 1 AT-25K galvos

use laser_dac::{LaserPoint, OutputFilter, OutputFilterContext, OutputResetReason};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, RwLock};

pub const DEFAULT_MAX_PPS: u32 = 25_000;
pub const MIN_PPS: u32 = 1_000;

/// 3-state output machine: only `LaserOn` emits non-blanked points.
#[repr(u8)]
#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutputState {
    #[default]
    Disarmed = 0,
    Armed = 1,
    LaserOn = 2,
}

impl OutputState {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Armed,
            2 => Self::LaserOn,
            _ => Self::Disarmed,
        }
    }
}

/// Axis-aligned rectangle in normalized laser space (`-1.0..=1.0`).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ZoneRect {
    pub label: String,
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
}

impl ZoneRect {
    pub fn sanitized(mut self) -> Self {
        self.x_min = self.x_min.clamp(-1.0, 1.0);
        self.x_max = self.x_max.clamp(-1.0, 1.0);
        if self.x_min > self.x_max {
            std::mem::swap(&mut self.x_min, &mut self.x_max);
        }
        self.y_min = self.y_min.clamp(-1.0, 1.0);
        self.y_max = self.y_max.clamp(-1.0, 1.0);
        if self.y_min > self.y_max {
            std::mem::swap(&mut self.y_min, &mut self.y_max);
        }
        self
    }

    #[inline]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x_min && x <= self.x_max && y >= self.y_min && y <= self.y_max
    }
}

/// Operator-configurable safety and geometry limits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SafetyConfig {
    /// Master dimmer (`0.0..=1.0`). Defaults to `0.10` (10%).
    pub brightness_cap: f32,
    pub flip_x: bool,
    pub flip_y: bool,
    pub scale_x: f32,
    pub scale_y: f32,
    pub offset_x: f32,
    pub offset_y: f32,
    /// Keep-in bounding box (horizon floor = `y_min`).
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
    /// Keep-out masks (e.g., camera lens, doorway, audience zone).
    #[serde(default)]
    pub keep_out_masks: Vec<ZoneRect>,
    pub dwell_guard_enabled: bool,
    pub dwell_radius: f32,
    pub dwell_max_ms: f32,
    pub max_pps: u32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            brightness_cap: 0.10,
            flip_x: false,
            flip_y: false,
            scale_x: 1.0,
            scale_y: 1.0,
            offset_x: 0.0,
            offset_y: 0.0,
            x_min: -0.60,
            x_max: 0.60,
            y_min: -0.50,
            y_max: 0.60,
            keep_out_masks: Vec::new(),
            dwell_guard_enabled: true,
            dwell_radius: 0.015,
            dwell_max_ms: 10.0,
            max_pps: DEFAULT_MAX_PPS,
        }
    }
}

impl SafetyConfig {
    pub fn sanitized(mut self) -> Self {
        self.brightness_cap = self.brightness_cap.clamp(0.0, 1.0);
        self.scale_x = self.scale_x.clamp(0.1, 1.5);
        self.scale_y = self.scale_y.clamp(0.1, 1.5);
        self.offset_x = self.offset_x.clamp(-0.8, 0.8);
        self.offset_y = self.offset_y.clamp(-0.8, 0.8);
        self.x_min = self.x_min.clamp(-1.0, 1.0);
        self.x_max = self.x_max.clamp(-1.0, 1.0);
        if self.x_min > self.x_max {
            std::mem::swap(&mut self.x_min, &mut self.x_max);
        }
        self.y_min = self.y_min.clamp(-1.0, 1.0);
        self.y_max = self.y_max.clamp(-1.0, 1.0);
        if self.y_min > self.y_max {
            std::mem::swap(&mut self.y_min, &mut self.y_max);
        }
        self.keep_out_masks = self
            .keep_out_masks
            .into_iter()
            .take(8)
            .map(ZoneRect::sanitized)
            .collect();
        self.dwell_radius = self.dwell_radius.clamp(0.001, 0.25);
        self.dwell_max_ms = self.dwell_max_ms.clamp(1.0, 100.0);
        self.max_pps = self.max_pps.clamp(MIN_PPS, DEFAULT_MAX_PPS);
        self
    }

    pub fn clamp_pps(&self, requested: u32, device_max_pps: Option<u32>) -> u32 {
        let mut cap = self.max_pps.min(DEFAULT_MAX_PPS);
        if let Some(hw_max) = device_max_pps {
            if hw_max > 0 {
                cap = cap.min(hw_max);
            }
        }
        requested.clamp(MIN_PPS, cap.max(MIN_PPS))
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SafetyTelemetrySnapshot {
    pub output_state: OutputState,
    pub armed: bool,
    pub total_points: u64,
    pub zone_clipped_points: u64,
    pub keep_out_blanked_points: u64,
    pub dwell_blanked_points: u64,
}

#[derive(Clone)]
pub struct SharedSafety {
    state: Arc<AtomicU8>,
    config: Arc<RwLock<SafetyConfig>>,
    total_points: Arc<AtomicU64>,
    zone_clipped_points: Arc<AtomicU64>,
    keep_out_blanked_points: Arc<AtomicU64>,
    dwell_blanked_points: Arc<AtomicU64>,
}

impl Default for SharedSafety {
    fn default() -> Self {
        Self::new(SafetyConfig::default())
    }
}

impl SharedSafety {
    pub fn new(config: SafetyConfig) -> Self {
        Self {
            state: Arc::new(AtomicU8::new(OutputState::Disarmed as u8)),
            config: Arc::new(RwLock::new(config.sanitized())),
            total_points: Arc::new(AtomicU64::new(0)),
            zone_clipped_points: Arc::new(AtomicU64::new(0)),
            keep_out_blanked_points: Arc::new(AtomicU64::new(0)),
            dwell_blanked_points: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn output_state(&self) -> OutputState {
        OutputState::from_u8(self.state.load(Ordering::SeqCst))
    }

    pub fn set_output_state(&self, st: OutputState) {
        self.state.store(st as u8, Ordering::SeqCst);
    }

    /// True only when emission is live (`OutputState::LaserOn`).
    pub fn is_laser_on(&self) -> bool {
        self.output_state() == OutputState::LaserOn
    }

    pub fn is_armed(&self) -> bool {
        self.output_state() != OutputState::Disarmed
    }

    /// Atomically move from `from` to `to`; returns false (and changes
    /// nothing) if the current state is not `from`.
    pub fn transition(&self, from: OutputState, to: OutputState) -> bool {
        self.state
            .compare_exchange(from as u8, to as u8, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok()
    }

    #[cfg(test)]
    pub fn set_armed(&self, on: bool) {
        self.set_output_state(if on {
            OutputState::LaserOn
        } else {
            OutputState::Disarmed
        });
    }

    pub fn disarm(&self) {
        self.set_output_state(OutputState::Disarmed);
    }

    pub fn config(&self) -> SafetyConfig {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(&self, config: SafetyConfig) {
        *self.config.write().unwrap() = config.sanitized();
    }

    pub fn set_dimmer(&self, dimmer: f32) {
        let mut cfg = self.config.write().unwrap();
        cfg.brightness_cap = dimmer.clamp(0.0, 1.0);
    }

    pub fn telemetry(&self) -> SafetyTelemetrySnapshot {
        let st = self.output_state();
        SafetyTelemetrySnapshot {
            output_state: st,
            armed: st == OutputState::LaserOn,
            total_points: self.total_points.load(Ordering::Relaxed),
            zone_clipped_points: self.zone_clipped_points.load(Ordering::Relaxed),
            keep_out_blanked_points: self.keep_out_blanked_points.load(Ordering::Relaxed),
            dwell_blanked_points: self.dwell_blanked_points.load(Ordering::Relaxed),
        }
    }
}

pub struct SafetyFilter {
    shared: SharedSafety,
    dwell_anchor: Option<(f32, f32)>,
    dwell_points: u32,
}

impl SafetyFilter {
    pub fn new(shared: SharedSafety) -> Self {
        Self {
            shared,
            dwell_anchor: None,
            dwell_points: 0,
        }
    }

    pub fn apply(&mut self, points: &mut [LaserPoint], pps: u32) {
        let laser_on = self.shared.is_laser_on();
        let cfg = self.shared.config();

        self.shared
            .total_points
            .fetch_add(points.len() as u64, Ordering::Relaxed);

        if !laser_on {
            self.dwell_anchor = None;
            self.dwell_points = 0;
            for p in points.iter_mut() {
                *p = LaserPoint::blanked(0.0, 0.0);
            }
            return;
        }

        let max_dwell_pts = ((cfg.dwell_max_ms / 1000.0) * pps.max(MIN_PPS) as f32).ceil() as u32;
        let r2 = cfg.dwell_radius * cfg.dwell_radius;
        let mut clipped = 0u64;
        let mut keep_out_hits = 0u64;
        let mut dwell_blanked = 0u64;

        for p in points.iter_mut() {
            // 1. Geometry transform: flip, scale, offset
            let mut x = p.x * cfg.scale_x + cfg.offset_x;
            let mut y = p.y * cfg.scale_y + cfg.offset_y;
            if cfg.flip_x {
                x = -x;
            }
            if cfg.flip_y {
                y = -y;
            }
            p.x = x.clamp(-1.0, 1.0);
            p.y = y.clamp(-1.0, 1.0);

            // 2. Keep-in safety zone
            let out_of_zone =
                p.x < cfg.x_min || p.x > cfg.x_max || p.y < cfg.y_min || p.y > cfg.y_max;
            if out_of_zone {
                let cx = p.x.clamp(cfg.x_min, cfg.x_max);
                let cy = p.y.clamp(cfg.y_min, cfg.y_max);
                if is_lit(p) {
                    clipped += 1;
                }
                *p = LaserPoint::blanked(cx, cy);
                self.dwell_anchor = None;
                self.dwell_points = 0;
                continue;
            }

            // 3. Keep-out blanking masks
            if cfg.keep_out_masks.iter().any(|m| m.contains(p.x, p.y)) {
                if is_lit(p) {
                    keep_out_hits += 1;
                }
                *p = LaserPoint::blanked(p.x, p.y);
                self.dwell_anchor = None;
                self.dwell_points = 0;
                continue;
            }

            // 4. Master dimmer
            if is_lit(p) {
                let scaled = ((p.intensity as f32) * cfg.brightness_cap).round() as u16;
                p.intensity = scaled;
                if scaled == 0 {
                    p.r = 0;
                    p.g = 0;
                    p.b = 0;
                }
            }

            // 5. Static-beam dwell guard
            if cfg.dwell_guard_enabled && is_lit(p) {
                match self.dwell_anchor {
                    Some((ax, ay)) => {
                        let dx = p.x - ax;
                        let dy = p.y - ay;
                        if dx * dx + dy * dy <= r2 {
                            self.dwell_points = self.dwell_points.saturating_add(1);
                            if self.dwell_points > max_dwell_pts {
                                *p = LaserPoint::blanked(p.x, p.y);
                                dwell_blanked += 1;
                            }
                        } else {
                            self.dwell_anchor = Some((p.x, p.y));
                            self.dwell_points = 1;
                        }
                    }
                    None => {
                        self.dwell_anchor = Some((p.x, p.y));
                        self.dwell_points = 1;
                    }
                }
            } else {
                self.dwell_anchor = None;
                self.dwell_points = 0;
            }
        }

        if clipped > 0 {
            self.shared
                .zone_clipped_points
                .fetch_add(clipped, Ordering::Relaxed);
        }
        if keep_out_hits > 0 {
            self.shared
                .keep_out_blanked_points
                .fetch_add(keep_out_hits, Ordering::Relaxed);
        }
        if dwell_blanked > 0 {
            self.shared
                .dwell_blanked_points
                .fetch_add(dwell_blanked, Ordering::Relaxed);
        }
    }
}

impl OutputFilter for SafetyFilter {
    fn reset(&mut self, _reason: OutputResetReason) {
        self.dwell_anchor = None;
        self.dwell_points = 0;
    }

    fn filter(&mut self, points: &mut [LaserPoint], ctx: &OutputFilterContext) {
        self.apply(points, ctx.pps);
    }
}

#[inline]
pub fn is_lit(p: &LaserPoint) -> bool {
    p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(x: f32, y: f32) -> LaserPoint {
        LaserPoint::new(x, y, 65535, 65535, 65535, 65535)
    }

    #[test]
    fn boots_disarmed_and_armed_still_blanks_until_laser_on() {
        let shared = SharedSafety::default();
        assert_eq!(shared.output_state(), OutputState::Disarmed);
        let mut filter = SafetyFilter::new(shared.clone());

        let mut pts = vec![white(0.0, 0.0)];
        filter.apply(&mut pts, 25_000);
        assert!(!is_lit(&pts[0]));

        // Armed (step 1) must still stay blanked until LaserOn (step 2)
        shared.set_output_state(OutputState::Armed);
        let mut pts2 = vec![white(0.0, 0.0)];
        filter.apply(&mut pts2, 25_000);
        assert!(!is_lit(&pts2[0]));

        shared.set_output_state(OutputState::LaserOn);
        let mut pts3 = vec![white(0.0, 0.0)];
        filter.apply(&mut pts3, 25_000);
        assert!(is_lit(&pts3[0]));
    }

    #[test]
    fn keep_out_mask_blanks_points_inside_mask() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            keep_out_masks: vec![ZoneRect {
                label: "Camera".into(),
                x_min: -0.1,
                x_max: 0.1,
                y_min: -0.1,
                y_max: 0.1,
            }],
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts = vec![white(0.0, 0.0), white(0.3, 0.3)];
        filter.apply(&mut pts, 25_000);
        assert!(!is_lit(&pts[0]), "inside keep-out mask must be blanked");
        assert!(is_lit(&pts[1]), "outside keep-out mask remains lit");
        assert_eq!(shared.telemetry().keep_out_blanked_points, 1);
    }

    #[test]
    fn brightness_cap_and_flip_work() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 0.10,
            flip_x: true,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);
        let mut pts = vec![white(0.25, 0.10)];
        filter.apply(&mut pts, 25_000);
        assert!((pts[0].x + 0.25).abs() < 1e-4);
        assert!((pts[0].intensity as i32 - 6554).abs() <= 1);
    }

    #[test]
    fn static_beam_dwell_guard_blanks_and_recovers() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: true,
            dwell_radius: 0.01,
            dwell_max_ms: 1.0,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());

        let mut pts: Vec<LaserPoint> = (0..15).map(|_| white(0.1, 0.1)).collect();
        pts.push(white(0.3, 0.3));
        filter.apply(&mut pts, 10_000);
        assert!(pts[..10].iter().all(is_lit));
        assert!(pts[10..15].iter().all(|p| !is_lit(p)));
        assert!(is_lit(&pts[15]));
        assert_eq!(shared.telemetry().dwell_blanked_points, 5);
    }

    #[test]
    fn pps_clamp_respects_software_and_hardware_caps() {
        let cfg = SafetyConfig::default();
        assert_eq!(cfg.clamp_pps(40_000, Some(64_000)), 25_000);
        assert_eq!(cfg.clamp_pps(40_000, Some(20_000)), 20_000);
        assert_eq!(cfg.clamp_pps(500, Some(64_000)), MIN_PPS);
    }
}
