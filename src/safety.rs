//! Deterministic software safety filter for LaserCube output.
//!
//! Runs on every point slice immediately before hardware transmission AND
//! before the simulator preview renders, so the operator always sees the
//! exact safety-filtered beam.

use laser_dac::{LaserPoint, OutputFilter, OutputFilterContext, OutputResetReason};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

/// Default maximum scan rate for Gen 1 1.2W AT-25K galvos.
pub const DEFAULT_MAX_PPS: u32 = 25_000;
/// Minimum valid scan rate.
pub const MIN_PPS: u32 = 1_000;

/// Operator-configurable safety limits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SafetyConfig {
    /// Master brightness multiplier (`0.0..=1.0`). Defaults to `0.10` (10%).
    pub brightness_cap: f32,
    /// Allowed horizontal scan minimum (`-1.0..=1.0`).
    pub x_min: f32,
    /// Allowed horizontal scan maximum (`-1.0..=1.0`).
    pub x_max: f32,
    /// Allowed vertical scan minimum / horizon floor (`-1.0..=1.0`).
    pub y_min: f32,
    /// Allowed vertical scan maximum (`-1.0..=1.0`).
    pub y_max: f32,
    /// Enable static-beam dwell blanking guard.
    pub dwell_guard_enabled: bool,
    /// Normalized radius considered "stationary" for dwell guard.
    pub dwell_radius: f32,
    /// Maximum continuous lit dwell time in milliseconds before blanking.
    pub dwell_max_ms: f32,
    /// Maximum allowed PPS (clamped to `DEFAULT_MAX_PPS` and device max).
    pub max_pps: u32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            brightness_cap: 0.10,
            x_min: -0.50,
            x_max: 0.50,
            y_min: -0.50,
            y_max: 0.50,
            dwell_guard_enabled: true,
            dwell_radius: 0.015,
            dwell_max_ms: 10.0,
            max_pps: DEFAULT_MAX_PPS,
        }
    }
}

impl SafetyConfig {
    /// Clamp all fields into valid, safe bounds.
    pub fn sanitized(mut self) -> Self {
        self.brightness_cap = self.brightness_cap.clamp(0.0, 1.0);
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
        self.dwell_radius = self.dwell_radius.clamp(0.001, 0.25);
        self.dwell_max_ms = self.dwell_max_ms.clamp(1.0, 100.0);
        self.max_pps = self.max_pps.clamp(MIN_PPS, DEFAULT_MAX_PPS);
        self
    }

    /// Clamp a requested PPS to both software and hardware ceilings.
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

/// Snapshot of safety filter telemetry counters.
#[derive(Clone, Debug, Default, Serialize)]
pub struct SafetyTelemetrySnapshot {
    pub armed: bool,
    pub total_points: u64,
    pub zone_clipped_points: u64,
    pub dwell_blanked_points: u64,
}

/// Thread-safe handle shared between the engine, web UI, and `SafetyFilter`.
#[derive(Clone)]
pub struct SharedSafety {
    armed: Arc<AtomicBool>,
    config: Arc<RwLock<SafetyConfig>>,
    total_points: Arc<AtomicU64>,
    zone_clipped_points: Arc<AtomicU64>,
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
            armed: Arc::new(AtomicBool::new(false)), // ALWAYS boots disarmed
            config: Arc::new(RwLock::new(config.sanitized())),
            total_points: Arc::new(AtomicU64::new(0)),
            zone_clipped_points: Arc::new(AtomicU64::new(0)),
            dwell_blanked_points: Arc::new(AtomicU64::new(0)),
        }
    }

    pub fn is_armed(&self) -> bool {
        self.armed.load(Ordering::SeqCst)
    }

    pub fn set_armed(&self, armed: bool) {
        self.armed.store(armed, Ordering::SeqCst);
    }

    pub fn disarm(&self) {
        self.armed.store(false, Ordering::SeqCst);
    }

    pub fn config(&self) -> SafetyConfig {
        self.config.read().unwrap().clone()
    }

    pub fn set_config(&self, config: SafetyConfig) {
        *self.config.write().unwrap() = config.sanitized();
    }

    pub fn telemetry(&self) -> SafetyTelemetrySnapshot {
        SafetyTelemetrySnapshot {
            armed: self.is_armed(),
            total_points: self.total_points.load(Ordering::Relaxed),
            zone_clipped_points: self.zone_clipped_points.load(Ordering::Relaxed),
            dwell_blanked_points: self.dwell_blanked_points.load(Ordering::Relaxed),
        }
    }
}

/// Stateful `OutputFilter` enforcing all software laser safety invariants.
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

    /// Apply safety filtering to a slice of points at the given `pps`.
    /// Used both by `OutputFilter::filter` and by the offline simulator preview.
    pub fn apply(&mut self, points: &mut [LaserPoint], pps: u32) {
        let armed = self.shared.is_armed();
        let cfg = self.shared.config();

        self.shared
            .total_points
            .fetch_add(points.len() as u64, Ordering::Relaxed);

        if !armed {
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
        let mut dwell_blanked = 0u64;

        for p in points.iter_mut() {
            // 1. Zone & horizon check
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

            // 2. Master brightness cap
            if is_lit(p) {
                let scaled = ((p.intensity as f32) * cfg.brightness_cap).round() as u16;
                p.intensity = scaled;
                if scaled == 0 {
                    p.r = 0;
                    p.g = 0;
                    p.b = 0;
                }
            }

            // 3. Static-beam / dwell guard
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
    fn boots_disarmed_and_blanks_all_points() {
        let shared = SharedSafety::default();
        assert!(!shared.is_armed());
        let mut filter = SafetyFilter::new(shared);
        let mut pts = vec![white(0.0, 0.0), white(0.1, 0.1)];
        filter.apply(&mut pts, 25_000);
        assert!(pts.iter().all(|p| !is_lit(p) && p.x == 0.0 && p.y == 0.0));
    }

    #[test]
    fn brightness_cap_scales_intensity() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 0.10,
            ..SafetyConfig::default()
        });
        shared.set_armed(true);
        let mut filter = SafetyFilter::new(shared);
        let mut pts = vec![white(0.0, 0.0)];
        filter.apply(&mut pts, 25_000);
        // 10% of 65535 = 6554
        assert!((pts[0].intensity as i32 - 6554).abs() <= 1);
    }

    #[test]
    fn zone_and_horizon_blanks_out_of_bounds_points() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            x_min: -0.4,
            x_max: 0.4,
            y_min: 0.0, // horizon floor at center
            y_max: 0.8,
            ..SafetyConfig::default()
        });
        shared.set_armed(true);
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts = vec![
            white(0.0, 0.2),  // inside
            white(0.0, -0.2), // below horizon -> blanked & clamped to y=0.0
            white(0.9, 0.2),  // past x_max -> blanked & clamped to x=0.4
        ];
        filter.apply(&mut pts, 25_000);
        assert!(is_lit(&pts[0]));
        assert!(!is_lit(&pts[1]) && pts[1].y == 0.0);
        assert!(!is_lit(&pts[2]) && pts[2].x == 0.4);
        assert_eq!(shared.telemetry().zone_clipped_points, 2);
    }

    #[test]
    fn static_beam_dwell_guard_blanks_stationary_beam_and_recovers_on_move() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: true,
            dwell_radius: 0.01,
            dwell_max_ms: 1.0, // at 10_000 pps => 10 points allowed
            ..SafetyConfig::default()
        });
        shared.set_armed(true);
        let mut filter = SafetyFilter::new(shared.clone());

        let mut pts: Vec<LaserPoint> = (0..15).map(|_| white(0.1, 0.1)).collect();
        pts.push(white(0.3, 0.3)); // move far outside dwell_radius

        filter.apply(&mut pts, 10_000);
        assert!(pts[..10].iter().all(is_lit), "first 10 points allowed");
        assert!(pts[10..15].iter().all(|p| !is_lit(p)), "excess dwell blanked");
        assert!(is_lit(&pts[15]), "moving beam resumes output");
        assert_eq!(shared.telemetry().dwell_blanked_points, 5);
    }

    #[test]
    fn pps_clamp_respects_software_and_hardware_caps() {
        let cfg = SafetyConfig::default();
        assert_eq!(cfg.clamp_pps(40_000, Some(35_000)), 25_000);
        assert_eq!(cfg.clamp_pps(40_000, Some(20_000)), 20_000);
        assert_eq!(cfg.clamp_pps(500, Some(35_000)), MIN_PPS);
    }
}
