//! Deterministic software safety filter for LaserCube output (v1).
//!
//! Enforces:
//! - Explicit 3-state output machine: `Disarmed` -> `Armed` (blanked) -> `LaserOn`
//! - Geometry transform: X/Y flip, scale, and offset
//! - Keep-in safety zone AND arbitrary keep-out blanking masks
//! - Master dimmer (0–100%, default 10%)
//! - Static-beam dwell guard (Show: fixed 10 ms; running Burn job: stall guard
//!   scaled to the planned vector speed, see `BURN_STALL_FACTOR`)
//! - Multi-point hot-spot guard (T139): a beam shared between up to 3 spots
//!   is blanked after the same dwell limit, see `HOTSPOT_MIN_CELLS`
//! - 25 kpps default scan-rate cap for Gen 1 AT-25K galvos

use laser_dac::{LaserPoint, OutputFilter, OutputFilterContext, OutputResetReason};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, RwLock, TryLockError};
use std::time::Instant;

pub const DEFAULT_MAX_PPS: u32 = 25_000;
pub const MIN_PPS: u32 = 1_000;

/// While a Burn job runs, the beam is meant to move slowly, so the dwell
/// guard becomes a stall guard: it blanks once the beam has stayed inside
/// `dwell_radius` for longer than this many times the planned time to cross
/// that radius at the job's vector speed. Never looser than `dwell_max_ms`.
pub const BURN_STALL_FACTOR: f32 = 1.5;

/// Multi-point hot-spot guard (T139, R12 of the v2 audience-scanning
/// requirements): radius of one dwell cell, in normalized field units. A lit
/// sample within this distance of a cell's anchor (the first sample that
/// opened it) is the same spot. A third of the default `dwell_radius`
/// (0.015), so the new guard stays out of the way of moving beams: a straight
/// path never trips it (no cell is visited twice), and on a hairpin (a 180
/// degree turn back over its own path) the beam stays in the last 3 cells for
/// about 7 cell radii (0.035, measured), so Show content trips it only below
/// about 3.5 units/s, inside the 1.5 to 4.5 units/s below which the
/// single-anchor guard already blanks such a hairpin (depending on where its
/// anchor falls). Built-in patterns move at hundreds of units/s. Spots more
/// than 0.005 apart (about 0.3 mm at a 25 cm burn distance) are told apart;
/// spots closer than `dwell_radius` are caught by the single-anchor guard.
pub const HOTSPOT_CELL_RADIUS: f32 = 0.005;

/// Multi-point hot-spot guard: lit output is blanked once the recent run of
/// lit samples has stayed inside fewer than this many distinct cells, and
/// come back to one of them, for longer than the dwell limit. 4 means a beam
/// shared between up to 3 spots (the two-point and few-dot cases the
/// single-anchor guard misses). It is the smallest value that catches a
/// 3-spot alternation; R12's example of 3 would only catch 2 spots. Each
/// extra cell adds about 2 cell radii to the hairpin a moving beam is
/// allowed, so a larger value would start to blank slow, legitimate scans.
pub const HOTSPOT_MIN_CELLS: usize = 4;

/// Burn allowance for the hot-spot guard, in field units of planned travel:
/// the longest path planned motion takes while staying in the last
/// `HOTSPOT_MIN_CELLS - 1` cells is a hairpin into them and back out (about
/// 7 cell radii plus the hatch spacing; at most 0.043 units measured over
/// hatch fills 0.004 to 0.3 wide, spacing 0.002 to 0.012, any angle), so
/// 2 radii per cell. While a Burn job runs the hot-spot window is
/// `BURN_STALL_FACTOR` x the time to travel this at the planned speed
/// (240 ms at 0.25 units/s, 3 s at the 0.02 units/s T22 floor), never shorter than `dwell_max_ms`,
/// the same scaling as the single-anchor stall guard. This keeps a snaking
/// hatch fill lit at its planned speed (worst case 0.71 of the window).
pub const HOTSPOT_BURN_SPAN: f32 = 2.0 * HOTSPOT_MIN_CELLS as f32 * HOTSPOT_CELL_RADIUS;

/// Single-anchor static-beam dwell guard (Show) / path-progress stall guard (Burn, T142).
///
/// In Show mode (`show_guard == true`), the guard tracks a single anchor and blanks
/// any lit run staying within `dwell_radius` for more than `max_dwell_pts` samples,
/// keeping the anchor across blanked gaps, at the same spot (T34) or anywhere
/// else (T286).
///
/// In Burn mode (`show_guard == false`), planned slow motion around a sharp corner
/// or narrow U-turn can stay within `dwell_radius` of an anchor for longer than
/// `BURN_STALL_FACTOR * dwell_radius / v` even while moving at full planned speed.
/// Burn mode therefore also tracks continuous lit arc-length (`burn_arc`) and the
/// farthest distance reached from the anchor (`burn_max_r2`): a fresh window opens
/// once the beam either leaves `dwell_radius` OR covers at least `dwell_radius` of
/// path length while having moved outside one `HOTSPOT_CELL_RADIUS` cell (so
/// single-cell jitter never resets the guard, and multi-cell oscillation is caught
/// by `HotSpotGuard`).
#[derive(Clone, Copy, Debug, Default)]
struct DwellGuard {
    anchor: Option<(f32, f32)>,
    points: u32,
    burn_prev_lit: Option<(f32, f32)>,
    burn_arc: f32,
    burn_max_r2: f32,
}

impl DwellGuard {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// Record a non-lit sample (blank, zone-clipped, or keep-out masked). In
    /// Show only light somewhere else ends a dwell, so a dark trip away and
    /// back does not (T286).
    #[inline]
    fn dark(&mut self, show_guard: bool) {
        if !show_guard {
            self.reset();
        }
    }

    /// Track one lit sample. Returns `true` if this sample must be blanked.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn lit(
        &mut self,
        x: f32,
        y: f32,
        dwell_radius: f32,
        r2: f32,
        cell_r2: f32,
        max_dwell_pts: u32,
        show_guard: bool,
    ) -> bool {
        match self.anchor {
            Some((ax, ay)) => {
                let dx = x - ax;
                let dy = y - ay;
                let d2 = dx * dx + dy * dy;
                let moved_on = if show_guard {
                    d2 > r2
                } else {
                    self.burn_max_r2 = self.burn_max_r2.max(d2);
                    if let Some((lx, ly)) = self.burn_prev_lit {
                        let sx = x - lx;
                        let sy = y - ly;
                        self.burn_arc += (sx * sx + sy * sy).sqrt();
                    }
                    self.burn_prev_lit = Some((x, y));
                    d2 > r2 || (self.burn_arc >= dwell_radius && self.burn_max_r2 > cell_r2)
                };
                if moved_on {
                    self.anchor = Some((x, y));
                    self.points = 1;
                    self.burn_prev_lit = Some((x, y));
                    self.burn_arc = 0.0;
                    self.burn_max_r2 = 0.0;
                    false
                } else {
                    self.points = self.points.saturating_add(1);
                    self.points > max_dwell_pts
                }
            }
            None => {
                self.anchor = Some((x, y));
                self.points = 1;
                self.burn_prev_lit = Some((x, y));
                self.burn_arc = 0.0;
                self.burn_max_r2 = 0.0;
                false
            }
        }
    }
}

/// One dwell cell of the hot-spot guard.
#[derive(Clone, Copy, Debug, Default)]
struct HotCell {
    /// Anchor: the first lit sample that opened the cell.
    x: f32,
    y: f32,
    /// Index of the last lit sample in the cell.
    last: u64,
    /// Index of the latest lit sample that came back to the cell after
    /// leaving it (for another cell, or through a gap). 0 = never.
    back: u64,
}

/// Multi-point hot-spot tracker (T139): the current run of lit samples that
/// stayed inside fewer than `HOTSPOT_MIN_CELLS` cells. Fixed size and `Copy`,
/// so tracking never allocates. Blank samples between the spots do not end
/// the run (a two-spot pattern with blanked jumps is still one hot spot);
/// while a Burn job runs, a dark gap as long as the window does (a cooldown
/// between passes), as blanks do for the single-anchor stall guard.
#[derive(Clone, Copy, Debug, Default)]
struct HotSpotGuard {
    /// Up to `HOTSPOT_MIN_CELLS` cells, most recently lit first.
    cells: [HotCell; HOTSPOT_MIN_CELLS],
    len: usize,
    /// Lit samples tracked since the last reset (index of the latest one).
    lit: u64,
    /// Samples that were not lit since the last lit one.
    dark: u32,
}

impl HotSpotGuard {
    fn reset(&mut self) {
        *self = Self::default();
    }

    /// A sample that is not lit (blank, clipped or masked).
    #[inline]
    fn dark(&mut self) {
        self.dark = self.dark.saturating_add(1);
    }

    /// Track one lit sample. Returns true when it must be blanked: more than
    /// `max_pts` lit samples in a row sat in fewer than `HOTSPOT_MIN_CELLS`
    /// cells, and this sample's cell is one the beam came back to during that
    /// run. A cell visited once, in one continuous pass (a slow sweep, one
    /// parked spot, the first samples on a new spot), is left to the
    /// single-anchor guard, so a beam that moves on lights again at once.
    /// `dark_resets` (Burn) lets a gap of `max_pts` dark samples start a
    /// fresh run.
    #[inline]
    fn lit(&mut self, x: f32, y: f32, max_pts: u32, dark_resets: bool) -> bool {
        if dark_resets && self.dark >= max_pts {
            self.reset();
        }
        let after_gap = self.dark > 0;
        self.dark = 0;
        self.lit += 1;
        let t = self.lit;
        let r2 = HOTSPOT_CELL_RADIUS * HOTSPOT_CELL_RADIUS;
        let hit = self.cells[..self.len]
            .iter()
            .position(|c| (x - c.x) * (x - c.x) + (y - c.y) * (y - c.y) <= r2);
        match hit {
            Some(i) => {
                self.cells[..=i].rotate_right(1);
                let cell = &mut self.cells[0];
                cell.last = t;
                if i > 0 || after_gap {
                    cell.back = t;
                }
            }
            None => {
                self.len = (self.len + 1).min(HOTSPOT_MIN_CELLS);
                self.cells[..self.len].rotate_right(1);
                self.cells[0] = HotCell { x, y, last: t, back: 0 };
            }
        }
        // Every lit sample after the oldest tracked cell was last lit sits in
        // the other, newer cells: fewer than HOTSPOT_MIN_CELLS of them.
        let since = if self.len == HOTSPOT_MIN_CELLS {
            self.cells[HOTSPOT_MIN_CELLS - 1].last
        } else {
            0
        };
        t - since > u64::from(max_pts) && self.cells[0].back > since
    }
}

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

    /// True if the straight line segment `(x0, y0) -> (x1, y1)` crosses through
    /// the interior of this keep-out rectangle (Liang-Barsky). Segments that only
    /// touch the outer boundary or corner without entering the interior return `false`.
    #[inline]
    pub fn segment_crosses_interior(&self, x0: f32, y0: f32, x1: f32, y1: f32) -> bool {
        let mut t0 = 0.0_f32;
        let mut t1 = 1.0_f32;
        let dx = x1 - x0;
        let dy = y1 - y0;

        for (p0, d, min, max) in [
            (x0, dx, self.x_min, self.x_max),
            (y0, dy, self.y_min, self.y_max),
        ] {
            if d.abs() < 1e-9 {
                if p0 <= min || p0 >= max {
                    return false;
                }
            } else {
                let mut t_enter = (min - p0) / d;
                let mut t_exit = (max - p0) / d;
                if t_enter > t_exit {
                    std::mem::swap(&mut t_enter, &mut t_exit);
                }
                t0 = t0.max(t_enter);
                t1 = t1.min(t_exit);
                if t0 >= t1 {
                    return false;
                }
            }
        }
        t0 < t1 - 1e-6
    }
}

/// Insert blanked transit points (`blank at prev`, `blank dwell at target`) around
/// any segment ending on a lit point whose straight path from the previous galvo
/// position (lit or blank) crosses the interior of any keep-out mask.
pub fn insert_keepout_transits(points: Vec<LaserPoint>, masks: &[ZoneRect]) -> Vec<LaserPoint> {
    if masks.is_empty() || points.len() < 2 {
        return points;
    }
    let mut out = Vec::with_capacity(points.len() + 8);
    let mut prev_pos: Option<(f32, f32)> = None;
    for p in points {
        let lit = p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0);
        if lit {
            if let Some((px, py)) = prev_pos {
                if masks.iter().any(|m| m.segment_crosses_interior(px, py, p.x, p.y)) {
                    out.push(LaserPoint::blanked(px, py));
                    out.push(LaserPoint::blanked(p.x, p.y));
                    out.push(LaserPoint::blanked(p.x, p.y));
                }
            }
        }
        prev_pos = Some((p.x, p.y));
        out.push(p);
    }
    out
}

/// Most beam attenuation zones kept (T98).
pub const ATTENUATION_ZONES_MAX: usize = 8;

/// Beam attenuation zone (T98, soft-dim): lit samples inside are scaled by
/// `factor` (`0..=1`) after the dimmer and colour balance. Never brightens.
/// Hard keep-out masks still blank first; use those for eyes and mirrors.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AttenuationZone {
    pub label: String,
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
    pub factor: f32,
}

impl AttenuationZone {
    pub fn sanitized(self) -> Self {
        let r = ZoneRect { label: self.label, x_min: self.x_min, x_max: self.x_max, y_min: self.y_min, y_max: self.y_max }.sanitized();
        Self {
            label: r.label,
            x_min: r.x_min,
            x_max: r.x_max,
            y_min: r.y_min,
            y_max: r.y_max,
            // Not finite = fully dark, never full power.
            factor: if self.factor.is_finite() { self.factor.clamp(0.0, 1.0) } else { 0.0 },
        }
    }

    #[inline]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x_min && x <= self.x_max && y >= self.y_min && y <= self.y_max
    }
}

/// Maximum allowed per-channel minimum floor (20%, matching LaserOS).
pub const COLOR_MIN_LIMIT: f32 = 0.20;
pub const COLOR_GAMMA_MIN: f32 = 0.20;
pub const COLOR_GAMMA_MAX: f32 = 4.00;

/// Per-channel LaserOS-style output transfer curve:
/// `out = min + (max - min) * (in^gamma)` applied to non-zero lit channels.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct ChannelBalance {
    /// Minimum lit output floor (`0.0..=0.20`). Defaults to `0.0`.
    #[serde(default)]
    pub min: f32,
    /// Maximum lit output ceiling (`0.0..=1.0`). Defaults to `1.0`.
    #[serde(default = "default_channel_max")]
    pub max: f32,
    /// Response curve exponent (`0.20..=4.0`). Defaults to `1.0` (linear).
    #[serde(default = "default_channel_gamma")]
    pub gamma: f32,
}

fn default_channel_max() -> f32 {
    1.0
}

fn default_channel_gamma() -> f32 {
    1.0
}

impl Default for ChannelBalance {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 1.0,
            gamma: 1.0,
        }
    }
}

impl ChannelBalance {
    pub fn sanitized(mut self) -> Self {
        self.min = if self.min.is_finite() {
            self.min.clamp(0.0, COLOR_MIN_LIMIT)
        } else {
            0.0
        };
        self.max = if self.max.is_finite() {
            self.max.clamp(0.0, 1.0)
        } else {
            1.0
        };
        if self.min > self.max {
            self.min = self.max;
        }
        self.gamma = if self.gamma.is_finite() {
            self.gamma.clamp(COLOR_GAMMA_MIN, COLOR_GAMMA_MAX)
        } else {
            1.0
        };
        self
    }

    #[inline]
    pub fn is_identity(&self) -> bool {
        self.min == 0.0 && self.max == 1.0 && self.gamma == 1.0
    }

    #[inline]
    pub fn map_channel(&self, raw: u16, inten: f32) -> u16 {
        if raw == 0 || inten <= 0.0 {
            return 0;
        }
        let input = ((raw as f32 / 65535.0) * inten).clamp(0.0, 1.0);
        if input <= 0.0 {
            return 0;
        }
        let out = (self.min + (self.max - self.min) * input.powf(self.gamma)).clamp(0.0, 1.0);
        (out * 65535.0).round() as u16
    }
}

/// Per-channel R/G/B color balance block applied after the master dimmer and
/// clamped to it: the dimmer is a hard cap on every channel (D2).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct ColorBalance {
    #[serde(default)]
    pub r: ChannelBalance,
    #[serde(default)]
    pub g: ChannelBalance,
    #[serde(default)]
    pub b: ChannelBalance,
}

impl ColorBalance {
    pub fn sanitized(self) -> Self {
        Self {
            r: self.r.sanitized(),
            g: self.g.sanitized(),
            b: self.b.sanitized(),
        }
    }

    #[inline]
    pub fn is_identity(&self) -> bool {
        self.r.is_identity() && self.g.is_identity() && self.b.is_identity()
    }

    /// Map a lit point through the balance curves, then clamp every channel
    /// to `ceiling` (`0.0..=1.0`, the effective master dimmer). D2, Dave's
    /// call on 2026-12-18: the dimmer wins. A `min` floor or a gamma below 1
    /// can lift a channel above the dimmer; the clamp flattens it back, so
    /// no channel ever leaves at more than the dimmer and 0% stays dark.
    /// Pass `1.0` to apply the curves with no extra cap.
    #[inline]
    pub fn apply_point(&self, p: &mut LaserPoint, ceiling: f32) {
        if !is_lit(p) || self.is_identity() {
            return;
        }
        let ceiling = if ceiling.is_finite() { ceiling.clamp(0.0, 1.0) } else { 0.0 };
        let cap = (ceiling * 65535.0).floor() as u16;
        let inten = p.intensity as f32 / 65535.0;
        p.r = self.r.map_channel(p.r, inten).min(cap);
        p.g = self.g.map_channel(p.g, inten).min(cap);
        p.b = self.b.map_channel(p.b, inten).min(cap);
        p.intensity = if p.r == 0 && p.g == 0 && p.b == 0 {
            0
        } else {
            65535
        };
    }
}

/// Smallest quad area accepted for a keystone (full frame is 4.0).
pub const KEYSTONE_MIN_AREA: f32 = 0.05;

/// Corner-pin / keystone (T77): where the four corners of the full frame
/// land, in output units (`-1..=1`, +Y up). Applied after scale, offset and
/// flip and BEFORE the keep-in box and keep-out masks, so the zones always
/// bound the warped beam.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Keystone {
    pub tl: [f32; 2],
    pub tr: [f32; 2],
    pub br: [f32; 2],
    pub bl: [f32; 2],
}

impl Keystone {
    /// Corners in the identity position (no visible warp).
    #[cfg(test)]
    pub fn identity() -> Self {
        Self {
            tl: [-1.0, 1.0],
            tr: [1.0, 1.0],
            br: [1.0, -1.0],
            bl: [-1.0, -1.0],
        }
    }

    /// Clamps corners to the frame; returns `None` for a quad that is not
    /// finite, degenerate, self-intersecting or concave.
    pub fn sanitized(self) -> Option<Self> {
        let pts = [self.tl, self.tr, self.br, self.bl];
        if pts.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        let c = |p: [f32; 2]| [p[0].clamp(-1.0, 1.0), p[1].clamp(-1.0, 1.0)];
        let k = Self {
            tl: c(self.tl),
            tr: c(self.tr),
            br: c(self.br),
            bl: c(self.bl),
        };
        let q = [k.tl, k.tr, k.br, k.bl];
        let mut sign = 0.0f32;
        let mut area2 = 0.0f32;
        for i in 0..4 {
            let a = q[i];
            let b = q[(i + 1) % 4];
            let n = q[(i + 2) % 4];
            let cross = (b[0] - a[0]) * (n[1] - b[1]) - (b[1] - a[1]) * (n[0] - b[0]);
            if cross.abs() < 1e-6 {
                return None;
            }
            if sign != 0.0 && cross.signum() != sign {
                return None;
            }
            sign = cross.signum();
            area2 += a[0] * b[1] - b[0] * a[1];
        }
        if area2.abs() / 2.0 < KEYSTONE_MIN_AREA {
            return None;
        }
        Some(k)
    }

    /// Square-to-quad projective matrix `[a,b,c,d,e,f,g,h]` (Heckbert) for
    /// `u,v` in `0..=1` (u right, v up).
    pub fn matrix(&self) -> Option<[f32; 8]> {
        let (x0, y0) = (self.bl[0], self.bl[1]);
        let (x1, y1) = (self.br[0], self.br[1]);
        let (x2, y2) = (self.tr[0], self.tr[1]);
        let (x3, y3) = (self.tl[0], self.tl[1]);
        let sx = x0 - x1 + x2 - x3;
        let sy = y0 - y1 + y2 - y3;
        let (dx1, dx2, dy1, dy2) = (x1 - x2, x3 - x2, y1 - y2, y3 - y2);
        let det = dx1 * dy2 - dx2 * dy1;
        if det.abs() < 1e-9 || !det.is_finite() {
            return None;
        }
        let g = (sx * dy2 - dx2 * sy) / det;
        let h = (dx1 * sy - sx * dy1) / det;
        Some([
            x1 - x0 + g * x1,
            x3 - x0 + h * x3,
            x0,
            y1 - y0 + g * y1,
            y3 - y0 + h * y3,
            y0,
            g,
            h,
        ])
    }
}

/// Warps one point in `-1..=1` through a keystone matrix.
#[inline]
pub fn keystone_warp(m: &[f32; 8], x: f32, y: f32) -> (f32, f32) {
    let u = (x.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let v = (y.clamp(-1.0, 1.0) + 1.0) * 0.5;
    let w = m[6] * u + m[7] * v + 1.0;
    if w.abs() < 1e-6 || !w.is_finite() {
        return (x, y);
    }
    (
        (m[0] * u + m[1] * v + m[2]) / w,
        (m[3] * u + m[4] * v + m[5]) / w,
    )
}

/// Largest pincushion / barrel bow, either way (T179).
pub const BOW_LIMIT: f32 = 0.25;
/// Largest flat-field half angle in degrees (T179).
pub const FLAT_FIELD_MAX_DEG: f32 = 35.0;
/// Below this the flat-field correction moves nothing and is off (it also
/// keeps the division by the angle well away from zero).
const FLAT_FIELD_MIN_DEG: f32 = 0.01;

/// Pincushion / barrel bow (T179) on the placed picture, before the
/// keystone. Minus pulls the corners in, plus pushes them out. The point is
/// held inside the field first: within it, a bow up to [`BOW_LIMIT`] cannot
/// fold the picture over itself. Further out it could.
#[inline]
pub fn bow_warp(bow_x: f32, bow_y: f32, x: f32, y: f32) -> (f32, f32) {
    let (x, y) = (x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0));
    (x * (1.0 + bow_x * y * y), y * (1.0 + bow_y * x * x))
}

/// Wide-angle flat-field inverse (T179), after the keystone: turns a place on a
/// flat wall into the two mirror angles that reach it. X is taken as the first
/// mirror (not yet checked on a cube).
#[derive(Clone, Copy, Debug)]
pub struct FlatField {
    alpha: f32,
    tan: f32,
}

impl FlatField {
    /// `None` when the angle is 0 (off).
    pub fn new(half_angle_deg: f32) -> Option<Self> {
        (half_angle_deg >= FLAT_FIELD_MIN_DEG).then(|| {
            let alpha = half_angle_deg.min(FLAT_FIELD_MAX_DEG).to_radians();
            Self { alpha, tan: alpha.tan() }
        })
    }

    #[inline]
    pub fn warp(&self, x: f32, y: f32) -> (f32, f32) {
        let (xt, yt) = (x.clamp(-1.0, 1.0) * self.tan, y.clamp(-1.0, 1.0) * self.tan);
        (xt.atan() / self.alpha, (yt / (1.0 + xt * xt).sqrt()).atan() / self.alpha)
    }
}

/// Maximum allowed blanking or per-channel colour timing shift (samples, +/-32 = +/-1.28 ms @ 25 kpps).
pub const TIMING_SHIFT_LIMIT: i16 = 32;
/// Delay-line history depth across chunks (covers max `blanking_shift + channel_shift`).
const TIMING_HISTORY_CAP: usize = (TIMING_SHIFT_LIMIT as usize) * 2;

/// 25 kpps galvo timing offsets (T40): shifts blanking and per-channel R/G/B
/// colour timing relative to X/Y scanner positions after the safety chain's
/// geometry and zone stages. Defaults (all 0) are a no-op (byte-identical).
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathTiming {
    /// Blank/lit shift in samples (`-32..=32`). Positive delays light relative to X/Y.
    #[serde(default)]
    pub blanking_shift: i16,
    /// Additional Red channel shift in samples (`-32..=32`).
    #[serde(default)]
    pub r_shift: i16,
    /// Additional Green channel shift in samples (`-32..=32`).
    #[serde(default)]
    pub g_shift: i16,
    /// Additional Blue channel shift in samples (`-32..=32`).
    #[serde(default)]
    pub b_shift: i16,
}

impl PathTiming {
    pub fn sanitized(mut self) -> Self {
        self.blanking_shift = self.blanking_shift.clamp(-TIMING_SHIFT_LIMIT, TIMING_SHIFT_LIMIT);
        self.r_shift = self.r_shift.clamp(-TIMING_SHIFT_LIMIT, TIMING_SHIFT_LIMIT);
        self.g_shift = self.g_shift.clamp(-TIMING_SHIFT_LIMIT, TIMING_SHIFT_LIMIT);
        self.b_shift = self.b_shift.clamp(-TIMING_SHIFT_LIMIT, TIMING_SHIFT_LIMIT);
        self
    }

    #[inline]
    pub fn is_identity(&self) -> bool {
        self.blanking_shift == 0 && self.r_shift == 0 && self.g_shift == 0 && self.b_shift == 0
    }

    /// Apply blanking and per-channel RGB shifts to `points` in place, carrying
    /// positive-delay samples across chunk boundaries via `history`.
    /// `blocked[i] == true` forces index `i` to stay blanked so timing shifts
    /// can never relight points blanked by keep-in zones, keep-out masks, or
    /// the static-beam dwell guard.
    pub fn apply_slice(
        &self,
        points: &mut [LaserPoint],
        blocked: &[bool],
        history: &mut VecDeque<(u16, u16, u16)>,
    ) {
        if self.is_identity() || points.is_empty() {
            history.clear();
            return;
        }
        let n = points.len();
        // Pre-bake effective (r, g, b) with intensity so each channel can shift independently.
        let src: Vec<(u16, u16, u16)> = points
            .iter()
            .map(|p| {
                if !is_lit(p) {
                    (0, 0, 0)
                } else if p.intensity == 65535 {
                    (p.r, p.g, p.b)
                } else {
                    let s = |ch: u16| ((u32::from(ch) * u32::from(p.intensity)) / 65535) as u16;
                    (s(p.r), s(p.g), s(p.b))
                }
            })
            .collect();

        let hist_len = history.len();
        let pick = |dst: usize, shift: i16| -> Option<(u16, u16, u16)> {
            let idx = dst as isize - shift as isize;
            if idx >= 0 {
                let u = idx as usize;
                if u < n {
                    Some(src[u])
                } else {
                    None
                }
            } else {
                let back = (-idx) as usize;
                if back <= hist_len {
                    Some(history[hist_len - back])
                } else {
                    None
                }
            }
        };

        let r_off = self.blanking_shift.saturating_add(self.r_shift);
        let g_off = self.blanking_shift.saturating_add(self.g_shift);
        let b_off = self.blanking_shift.saturating_add(self.b_shift);

        for (i, p) in points.iter_mut().enumerate() {
            if blocked.get(i).copied().unwrap_or(false) {
                p.r = 0;
                p.g = 0;
                p.b = 0;
                p.intensity = 0;
                continue;
            }
            let r = pick(i, r_off).map(|c| c.0).unwrap_or(0);
            let g = pick(i, g_off).map(|c| c.1).unwrap_or(0);
            let b = pick(i, b_off).map(|c| c.2).unwrap_or(0);
            p.r = r;
            p.g = g;
            p.b = b;
            p.intensity = if r == 0 && g == 0 && b == 0 { 0 } else { 65535 };
        }

        // Retain the tail of `src` as the cross-chunk delay line for the next chunk.
        let keep_start = n.saturating_sub(TIMING_HISTORY_CAP);
        for &sample in &src[keep_start..] {
            history.push_back(sample);
        }
        while history.len() > TIMING_HISTORY_CAP {
            history.pop_front();
        }
    }
}

/// Operator-configurable safety and geometry limits.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SafetyConfig {
    /// Master dimmer (`0.0..=1.0`). Defaults to `0.10` (10%).
    pub brightness_cap: f32,
    /// Per-channel LaserOS-style color balance (min floor, max cap, gamma).
    #[serde(default)]
    pub color_balance: ColorBalance,
    /// 25 kpps path optimizer blanking and RGB colour-shift timing offsets (T40).
    #[serde(default)]
    pub path_timing: PathTiming,
    /// Run Show frames through [`crate::path_optimizer`] before this filter
    /// (T186). The filter itself never reads it.
    #[serde(default)]
    pub path_optimizer: bool,
    pub flip_x: bool,
    pub flip_y: bool,
    pub scale_x: f32,
    pub scale_y: f32,
    /// Turn of the picture around its own middle, in degrees. Positive turns
    /// left, before any flip, as in the motion editor (T281).
    #[serde(default)]
    pub rotation_deg: f32,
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
    /// Soft-dim beam attenuation zones (T98). Empty = no change.
    #[serde(default)]
    pub attenuation_zones: Vec<AttenuationZone>,
    /// Optional corner-pin / keystone warp (T77). `None` = no warp.
    #[serde(default)]
    pub keystone: Option<Keystone>,
    /// Pincushion / barrel bow (T179), `-0.25..=0.25`. 0 = off.
    #[serde(default)]
    pub bow_x: f32,
    #[serde(default)]
    pub bow_y: f32,
    /// Wide-angle flat-field correction (T179): half the scan angle in
    /// degrees, `0..=35`. 0 = off.
    #[serde(default)]
    pub flat_field_half_angle_deg: f32,
    pub dwell_guard_enabled: bool,
    pub dwell_radius: f32,
    pub dwell_max_ms: f32,
    pub max_pps: u32,
}

impl Default for SafetyConfig {
    fn default() -> Self {
        Self {
            brightness_cap: 0.10,
            color_balance: ColorBalance::default(),
            path_timing: PathTiming::default(),
            path_optimizer: false,
            flip_x: false,
            flip_y: false,
            scale_x: 1.0,
            scale_y: 1.0,
            rotation_deg: 0.0,
            offset_x: 0.0,
            offset_y: 0.0,
            x_min: -0.60,
            x_max: 0.60,
            y_min: -0.50,
            y_max: 0.60,
            keep_out_masks: Vec::new(),
            attenuation_zones: Vec::new(),
            keystone: None,
            bow_x: 0.0,
            bow_y: 0.0,
            flat_field_half_angle_deg: 0.0,
            dwell_guard_enabled: true,
            dwell_radius: 0.015,
            dwell_max_ms: 10.0,
            max_pps: DEFAULT_MAX_PPS,
        }
    }
}

/// Master dimmer clamp: `0.0..=1.0`, and anything that is not a finite number
/// (an OSC float can be NaN) is treated as 0 (dark), never as full power.
pub fn sanitize_brightness(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

impl SafetyConfig {
    pub fn sanitized(mut self) -> Self {
        self.brightness_cap = sanitize_brightness(self.brightness_cap);
        self.color_balance = self.color_balance.sanitized();
        self.path_timing = self.path_timing.sanitized();
        self.scale_x = self.scale_x.clamp(0.1, 1.5);
        self.scale_y = self.scale_y.clamp(0.1, 1.5);
        self.rotation_deg = if self.rotation_deg.is_finite() {
            self.rotation_deg.clamp(-180.0, 180.0)
        } else {
            0.0
        };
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
        self.keystone = self.keystone.and_then(Keystone::sanitized);
        let bounded = |v: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { 0.0 };
        self.bow_x = bounded(self.bow_x, -BOW_LIMIT, BOW_LIMIT);
        self.bow_y = bounded(self.bow_y, -BOW_LIMIT, BOW_LIMIT);
        self.flat_field_half_angle_deg = bounded(self.flat_field_half_angle_deg, 0.0, FLAT_FIELD_MAX_DEG);
        self.attenuation_zones = self
            .attenuation_zones
            .into_iter()
            .take(ATTENUATION_ZONES_MAX)
            .map(AttenuationZone::sanitized)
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
    /// When `state` last changed, in ms since `clock`. Display only (T280).
    changed_ms: Arc<AtomicU64>,
    clock: Instant,
    config: Arc<RwLock<SafetyConfig>>,
    /// Master dimmer (f32 bits, already sanitized). The output filter reads it
    /// lock-free on every chunk, so a dimmer change lands on the next chunk and
    /// never makes the streaming thread wait on the config lock. Always equal
    /// to `config.brightness_cap`: both are written together under the lock.
    brightness_bits: Arc<AtomicU32>,
    /// Bumped after a `set_config` that changed anything besides the dimmer,
    /// so the output filter refreshes its geometry/zone snapshot only then.
    config_gen: Arc<AtomicU64>,
    total_points: Arc<AtomicU64>,
    zone_clipped_points: Arc<AtomicU64>,
    keep_out_blanked_points: Arc<AtomicU64>,
    dwell_blanked_points: Arc<AtomicU64>,
    /// Same as `config.path_optimizer`, so building a frame takes no lock (T186).
    path_optimizer: Arc<AtomicBool>,
    /// Planned vector speed (f32 bits, units/s) of the running Burn job, or 0
    /// when no job is running. Selects the stall guard in the dwell check.
    burn_speed_bits: Arc<AtomicU32>,
    /// External DMX intensity multiplier (f32 bits in `0.0..=1.0`; 1.0 when DMX is off).
    /// Always multiplied with `brightness_cap`, so DMX can never exceed the master dimmer.
    dmx_gain_bits: Arc<AtomicU32>,
    /// External MIDI intensity multiplier (f32 bits in `0.0..=1.0`; 1.0 when MIDI is off).
    /// Always multiplied with `brightness_cap`, so MIDI can never exceed the master dimmer.
    midi_gain_bits: Arc<AtomicU32>,
    /// External audio-reactive gain multiplier (f32 bits in `0.0..=1.0`; 1.0 when audio is off).
    /// Always multiplied with `brightness_cap`, so audio can only dim and never brighten.
    audio_gain_bits: Arc<AtomicU32>,
}

impl Default for SharedSafety {
    fn default() -> Self {
        Self::new(SafetyConfig::default())
    }
}

impl SharedSafety {
    pub fn new(config: SafetyConfig) -> Self {
        let config = config.sanitized();
        Self {
            state: Arc::new(AtomicU8::new(OutputState::Disarmed as u8)),
            changed_ms: Arc::new(AtomicU64::new(0)),
            clock: Instant::now(),
            brightness_bits: Arc::new(AtomicU32::new(config.brightness_cap.to_bits())),
            config_gen: Arc::new(AtomicU64::new(0)),
            path_optimizer: Arc::new(AtomicBool::new(config.path_optimizer)),
            config: Arc::new(RwLock::new(config)),
            total_points: Arc::new(AtomicU64::new(0)),
            zone_clipped_points: Arc::new(AtomicU64::new(0)),
            keep_out_blanked_points: Arc::new(AtomicU64::new(0)),
            dwell_blanked_points: Arc::new(AtomicU64::new(0)),
            burn_speed_bits: Arc::new(AtomicU32::new(0)),
            dmx_gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            midi_gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
            audio_gain_bits: Arc::new(AtomicU32::new(1.0_f32.to_bits())),
        }
    }

    /// Tell the filter a Burn job is running at this planned speed
    /// (`Some`), or that none is (`None`, the Show dwell guard).
    pub fn set_burn_motion(&self, planned_speed: Option<f32>) {
        let bits = match planned_speed {
            Some(v) if v.is_finite() && v > 0.0 => v.to_bits(),
            _ => 0,
        };
        self.burn_speed_bits.store(bits, Ordering::SeqCst);
    }

    pub fn burn_motion(&self) -> Option<f32> {
        match self.burn_speed_bits.load(Ordering::SeqCst) {
            0 => None,
            bits => Some(f32::from_bits(bits)),
        }
    }

    pub fn output_state(&self) -> OutputState {
        OutputState::from_u8(self.state.load(Ordering::SeqCst))
    }

    pub fn set_output_state(&self, st: OutputState) {
        if self.state.swap(st as u8, Ordering::SeqCst) != st as u8 {
            self.mark_change();
        }
    }

    fn mark_change(&self) {
        self.changed_ms.store(self.clock.elapsed().as_millis() as u64, Ordering::SeqCst);
    }

    /// How long the output has been in its present state. Asking for the state
    /// it is already in (a second Blackout, Arm while armed) does not restart it.
    /// For the console's timer and reminder only: nothing here acts on it.
    pub fn output_state_ms(&self) -> u64 {
        (self.clock.elapsed().as_millis() as u64).saturating_sub(self.changed_ms.load(Ordering::SeqCst))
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
        let moved = self
            .state
            .compare_exchange(from as u8, to as u8, Ordering::SeqCst, Ordering::SeqCst)
            .is_ok();
        if moved && from != to {
            self.mark_change();
        }
        moved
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

    /// Tests: hold the config write lock, as a config writer that gets
    /// preempted mid-write would.
    #[cfg(test)]
    pub fn hold_config_lock(&self) -> std::sync::RwLockWriteGuard<'_, SafetyConfig> {
        self.config.write().unwrap()
    }

    pub fn config(&self) -> SafetyConfig {
        self.config.read().unwrap().clone()
    }

    /// Replace the whole config. Takes effect on the next output chunk; the
    /// stream is never paused, re-armed or re-buffered for it.
    pub fn set_config(&self, config: SafetyConfig) {
        let config = config.sanitized();
        let mut probe = config.clone();
        let geometry_changed = {
            let mut cfg = self.config.write().unwrap();
            self.brightness_bits
                .store(config.brightness_cap.to_bits(), Ordering::SeqCst);
            self.path_optimizer.store(config.path_optimizer, Ordering::SeqCst);
            probe.brightness_cap = cfg.brightness_cap;
            let changed = probe != *cfg;
            *cfg = config;
            changed
        };
        if geometry_changed {
            self.config_gen.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Change only the master dimmer (UI slider, OSC `/lasercube/dimmer`,
    /// walkthrough brightness steps). Takes effect on the next output chunk.
    pub fn set_dimmer(&self, dimmer: f32) {
        let dimmer = sanitize_brightness(dimmer);
        let mut cfg = self.config.write().unwrap();
        self.brightness_bits.store(dimmer.to_bits(), Ordering::SeqCst);
        cfg.brightness_cap = dimmer;
    }

    /// The master dimmer the output filter applies (lock-free).
    pub fn brightness_cap(&self) -> f32 {
        // Stored values are always sanitized; clamp again so a corrupted value
        // can only ever dim, never brighten.
        sanitize_brightness(f32::from_bits(self.brightness_bits.load(Ordering::SeqCst)))
    }

    /// Set the external DMX gain multiplier (`0.0..=1.0`, NaN -> `0.0`).
    /// Never modifies `SafetyConfig` and never exceeds `brightness_cap`.
    pub fn set_dmx_gain(&self, gain: f32) {
        let g = sanitize_brightness(gain);
        self.dmx_gain_bits.store(g.to_bits(), Ordering::SeqCst);
    }

    /// External DMX gain multiplier (`0.0..=1.0`, default `1.0` when DMX is off).
    pub fn dmx_gain(&self) -> f32 {
        sanitize_brightness(f32::from_bits(self.dmx_gain_bits.load(Ordering::SeqCst)))
    }

    /// Set the external MIDI gain multiplier (`0.0..=1.0`, NaN -> `0.0`).
    /// Never modifies `SafetyConfig` and never exceeds `brightness_cap`.
    pub fn set_midi_gain(&self, gain: f32) {
        let g = sanitize_brightness(gain);
        self.midi_gain_bits.store(g.to_bits(), Ordering::SeqCst);
    }

    /// External MIDI gain multiplier (`0.0..=1.0`, default `1.0` when MIDI is off).
    pub fn midi_gain(&self) -> f32 {
        sanitize_brightness(f32::from_bits(self.midi_gain_bits.load(Ordering::SeqCst)))
    }

    /// Set the external audio-reactive gain multiplier (`0.0..=1.0`, NaN -> `0.0`).
    /// Never modifies `SafetyConfig` and never exceeds `brightness_cap`.
    pub fn set_audio_gain(&self, gain: f32) {
        let g = sanitize_brightness(gain);
        self.audio_gain_bits.store(g.to_bits(), Ordering::SeqCst);
    }

    /// External audio-reactive gain multiplier (`0.0..=1.0`, default `1.0` when audio is off).
    pub fn audio_gain(&self) -> f32 {
        sanitize_brightness(f32::from_bits(self.audio_gain_bits.load(Ordering::SeqCst)))
    }

    /// Whether Show frames go through the path optimizer (T186).
    pub fn path_optimizer(&self) -> bool {
        self.path_optimizer.load(Ordering::SeqCst)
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
    /// Snapshot of the geometry / zone / dwell config, refreshed when
    /// `config_gen` moves. The master dimmer is not taken from here: it is
    /// read from `SharedSafety::brightness_cap` on every chunk.
    cfg: SafetyConfig,
    cfg_gen: u64,
    dwell: DwellGuard,
    /// Second dwell pass after path timing: a shift moves colour in time and
    /// can relight parked samples, so the final lit stream is checked again.
    post_dwell: DwellGuard,
    /// Multi-point hot-spot guard (T139) on the stage-5 stream, and its
    /// second pass after path timing (mirrors `post_anchor`). Carried across
    /// chunks; cleared with the dwell anchors.
    hotspot: HotSpotGuard,
    post_hotspot: HotSpotGuard,
    /// Cross-chunk per-channel colour delay line for `PathTiming` (cleared on
    /// `reset()` and whenever output leaves `LaserOn`).
    timing_history: VecDeque<(u16, u16, u16)>,
    /// Previous post-transform galvo position (lit or blank) for segment-aware
    /// keep-out blanking (T128). Kept across blank points and blanked crossings.
    prev_pos: Option<(f32, f32)>,
}

impl SafetyFilter {
    pub fn new(shared: SharedSafety) -> Self {
        // Generation first: a write landing in between only makes the next
        // chunk refresh again.
        let cfg_gen = shared.config_gen.load(Ordering::SeqCst);
        let cfg = shared.config();
        Self {
            shared,
            cfg,
            cfg_gen,
            dwell: DwellGuard::default(),
            post_dwell: DwellGuard::default(),
            hotspot: HotSpotGuard::default(),
            post_hotspot: HotSpotGuard::default(),
            timing_history: VecDeque::with_capacity(TIMING_HISTORY_CAP),
            prev_pos: None,
        }
    }

    /// Pick up a committed geometry/zone change without ever blocking the
    /// streaming thread. Returns false when a newer config has been committed
    /// but another writer holds the lock right now: the caller then sends this
    /// chunk dark rather than lit under the older zones, and retries on the
    /// next chunk.
    fn refresh_config(&mut self) -> bool {
        let gen = self.shared.config_gen.load(Ordering::SeqCst);
        if gen == self.cfg_gen {
            return true;
        }
        let fresh = match self.shared.config.try_read() {
            Ok(guard) => guard.clone(),
            Err(TryLockError::Poisoned(p)) => p.into_inner().clone(),
            Err(TryLockError::WouldBlock) => return false,
        };
        self.cfg = fresh;
        self.cfg_gen = gen;
        true
    }

    pub fn apply(&mut self, points: &mut [LaserPoint], pps: u32) {
        let laser_on = self.shared.is_laser_on();
        let config_current = self.refresh_config();
        // Lock-free, read once per chunk: a dimmer, DMX, MIDI, or audio gain
        // change lands on the next chunk without pausing the stream.
        let brightness = self.shared.brightness_cap()
            * self.shared.dmx_gain()
            * self.shared.midi_gain()
            * self.shared.audio_gain();
        let cfg = &self.cfg;

        self.shared
            .total_points
            .fetch_add(points.len() as u64, Ordering::Relaxed);

        if !laser_on {
            self.dwell.reset();
            self.post_dwell.reset();
            self.hotspot.reset();
            self.post_hotspot.reset();
            self.timing_history.clear();
            self.prev_pos = None;
            for p in points.iter_mut() {
                *p = LaserPoint::blanked(0.0, 0.0);
            }
            return;
        }

        // Show: the configured limit (default 10 ms). Running Burn job: a stall
        // guard at BURN_STALL_FACTOR x the planned time to cross the radius,
        // never shorter than the Show limit.
        // Read once so both guards see the same mode for the whole chunk.
        let burn = self.shared.burn_motion();
        let dwell_ms = match burn {
            Some(v) => cfg
                .dwell_max_ms
                .max(BURN_STALL_FACTOR * cfg.dwell_radius / v * 1000.0),
            None => cfg.dwell_max_ms,
        };
        let max_dwell_pts = ((dwell_ms / 1000.0) * pps.max(MIN_PPS) as f32).ceil() as u32;
        // Hot-spot guard (T139) window: the same Show limit; while a Burn job
        // runs, the stall allowance for a hairpin through the guarded cells.
        let hot_ms = match burn {
            Some(v) => cfg
                .dwell_max_ms
                .max(BURN_STALL_FACTOR * HOTSPOT_BURN_SPAN / v * 1000.0),
            None => cfg.dwell_max_ms,
        };
        let max_hot_pts = ((hot_ms / 1000.0) * pps.max(MIN_PPS) as f32).ceil() as u32;
        let r2 = cfg.dwell_radius * cfg.dwell_radius;
        let cell_r = HOTSPOT_CELL_RADIUS.min(cfg.dwell_radius);
        let cell_r2 = cell_r * cell_r;
        // Show static-beam guard (T34): in Show, a blanked point only ends a dwell
        // when the beam has actually moved off the spot. Otherwise a stalled frame
        // that flickers lit / blank on one coordinate (or is partly masked there)
        // would restart the count every gap and never be caught. A running Burn
        // job keeps the old reset, because a closed path resumes on the same
        // spot after each cooldown.
        let show_guard = burn.is_none();
        if !cfg.dwell_guard_enabled {
            self.hotspot.reset();
            self.post_hotspot.reset();
        }
        // Keystone matrix computed once per chunk; `None` skips the warp.
        let warp = cfg.keystone.as_ref().and_then(Keystone::matrix);
        // Bow and flat field (T179): at 0 they are skipped, so the output is exact.
        let bow = (cfg.bow_x != 0.0 || cfg.bow_y != 0.0).then_some((cfg.bow_x, cfg.bow_y));
        let flat = FlatField::new(cfg.flat_field_half_angle_deg);
        // No turn, no trigonometry: an unturned picture stays exact.
        let turn = (cfg.rotation_deg != 0.0).then(|| cfg.rotation_deg.to_radians().sin_cos());
        let mut clipped = 0u64;
        let mut keep_out_hits = 0u64;
        let mut dwell_blanked = 0u64;
        let track_blocked = !cfg.path_timing.is_identity();
        let mut blocked = if track_blocked {
            vec![false; points.len()]
        } else {
            Vec::new()
        };

        for (i, p) in points.iter_mut().enumerate() {
            // 1. Geometry transform: scale, turn, offset, flip
            let mut x = p.x * cfg.scale_x;
            let mut y = p.y * cfg.scale_y;
            if let Some((sin, cos)) = turn {
                (x, y) = (x * cos - y * sin, x * sin + y * cos);
            }
            x += cfg.offset_x;
            y += cfg.offset_y;
            if cfg.flip_x {
                x = -x;
            }
            if cfg.flip_y {
                y = -y;
            }
            // 1b. Bow, 1c. corner-pin / keystone, 1d. flat field: all before any
            // zone check. The beam runs straight between two corrected points, and
            // that straight line is what the keep-out check below tests.
            if let Some((bx, by)) = bow {
                (x, y) = bow_warp(bx, by, x, y);
            }
            if let Some(m) = &warp {
                (x, y) = keystone_warp(m, x, y);
            }
            if let Some(f) = &flat {
                (x, y) = f.warp(x, y);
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
                self.prev_pos = Some((cx, cy));
                if track_blocked {
                    blocked[i] = true;
                }
                self.dwell.dark(show_guard);
                self.hotspot.dark();
                continue;
            }

            // 3. Keep-out blanking masks (point-in-rect AND segment-crossing-rect, T128).
            // Check any segment ending on a lit point from the previous galvo position
            // (whether the previous point was lit or blank), and keep the current
            // position as `prev_pos` even when blanked so back-to-back crossings are caught.
            // With a path timing shift, light from a neighbour can land on a point that is
            // blank here, so its crossings count too.
            let point_in_keepout = cfg.keep_out_masks.iter().any(|m| m.contains(p.x, p.y));
            let segment_crosses_keepout = !point_in_keepout
                && (is_lit(p) || track_blocked)
                && self.prev_pos.is_some_and(|(px, py)| {
                    cfg.keep_out_masks
                        .iter()
                        .any(|m| m.segment_crosses_interior(px, py, p.x, p.y))
                });
            if point_in_keepout || segment_crosses_keepout {
                if is_lit(p) {
                    keep_out_hits += 1;
                }
                *p = LaserPoint::blanked(p.x, p.y);
                self.prev_pos = Some((p.x, p.y));
                if track_blocked {
                    blocked[i] = true;
                }
                self.dwell.dark(show_guard);
                self.hotspot.dark();
                continue;
            }

            // 4. Master dimmer
            if is_lit(p) {
                let scaled = ((p.intensity as f32) * brightness).round() as u16;
                p.intensity = scaled;
                if scaled == 0 {
                    p.r = 0;
                    p.g = 0;
                    p.b = 0;
                }
            }

            // 4b. Per-channel Color Balance (lit points only; blanks stay 0),
            // clamped to the effective dimmer so a floor never exceeds it (D2).
            if is_lit(p) && !cfg.color_balance.is_identity() {
                cfg.color_balance.apply_point(p, brightness);
            }

            // 4c. Beam attenuation zones (T98): the lowest factor of any zone
            // the sample sits in. Scales the final emission, never raises it.
            if is_lit(p) && !cfg.attenuation_zones.is_empty() {
                let f = cfg
                    .attenuation_zones
                    .iter()
                    .filter(|z| z.contains(p.x, p.y))
                    .map(|z| z.factor)
                    .fold(1.0f32, f32::min);
                if f < 1.0 {
                    p.intensity = ((p.intensity as f32) * f).round() as u16;
                    if p.intensity == 0 {
                        p.r = 0;
                        p.g = 0;
                        p.b = 0;
                    }
                }
            }

            // 5. Static-beam dwell guard (Show) / path-progress stall guard (Burn, T142)
            if cfg.dwell_guard_enabled && is_lit(p) {
                let mut blank = self.dwell.lit(
                    p.x,
                    p.y,
                    cfg.dwell_radius,
                    r2,
                    cell_r2,
                    max_dwell_pts,
                    show_guard,
                );
                // 5b. Multi-point hot-spot guard (T139): a beam shared between
                // up to 3 spots. Tracks every lit sample (blanked here or not)
                // so the hot spot stays dark while the content stays on it.
                if self.hotspot.lit(p.x, p.y, max_hot_pts, !show_guard) {
                    blank = true;
                }
                if blank {
                    *p = LaserPoint::blanked(p.x, p.y);
                    if track_blocked {
                        blocked[i] = true;
                    }
                    dwell_blanked += 1;
                }
            } else {
                self.dwell.dark(cfg.dwell_guard_enabled && show_guard);
                self.hotspot.dark();
            }

            self.prev_pos = Some((p.x, p.y));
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

        // A newer geometry/zone config exists that could not be read without
        // waiting: keep the scanners moving on the same path, but dark.
        if !config_current {
            for p in points.iter_mut() {
                *p = LaserPoint::blanked(p.x, p.y);
            }
            self.dwell.reset();
            self.post_dwell.reset();
            self.hotspot.reset();
            self.post_hotspot.reset();
            self.timing_history.clear();
        } else if !cfg.path_timing.is_identity() {
            cfg.path_timing
                .apply_slice(points, &blocked, &mut self.timing_history);
            // Post-shift static-beam guard: no shift may stretch a hold past
            // the dwell limit (safety audit 2026-12-17, item 3).
            if cfg.dwell_guard_enabled {
                for p in points.iter_mut() {
                    if is_lit(p) {
                        let mut blank = self.post_dwell.lit(
                            p.x,
                            p.y,
                            cfg.dwell_radius,
                            r2,
                            cell_r2,
                            max_dwell_pts,
                            show_guard,
                        );
                        // A shift can also pull light onto alternating parked
                        // samples, so the hot-spot guard runs here too.
                        if self.post_hotspot.lit(p.x, p.y, max_hot_pts, !show_guard) {
                            blank = true;
                        }
                        if blank {
                            *p = LaserPoint::blanked(p.x, p.y);
                            self.shared.dwell_blanked_points.fetch_add(1, Ordering::Relaxed);
                        }
                    } else {
                        self.post_dwell.dark(show_guard);
                        self.post_hotspot.dark();
                    }
                }
            }
        } else {
            self.timing_history.clear();
            // The post-shift pass is idle: start it fresh when timing returns.
            self.post_dwell.reset();
            self.post_hotspot.reset();
        }
    }
}

impl OutputFilter for SafetyFilter {
    fn reset(&mut self, _reason: OutputResetReason) {
        self.dwell.reset();
        self.post_dwell.reset();
        self.hotspot.reset();
        self.post_hotspot.reset();
        self.timing_history.clear();
        self.prev_pos = None;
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

    fn warped_shared(k: Option<Keystone>) -> SharedSafety {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            x_min: -1.0,
            x_max: 1.0,
            y_min: -1.0,
            y_max: 1.0,
            dwell_guard_enabled: false,
            keystone: k,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        shared
    }

    fn trapezoid() -> Keystone {
        Keystone {
            tl: [-0.6, 0.8],
            tr: [0.6, 0.8],
            br: [0.9, -0.7],
            bl: [-0.9, -0.7],
        }
    }

    #[test]
    fn keystone_none_and_identity_leave_points_unchanged() {
        let input: Vec<LaserPoint> = (0..50)
            .map(|i| white(-0.9 + i as f32 * 0.036, 0.7 - i as f32 * 0.03))
            .collect();
        let mut base = input.clone();
        SafetyFilter::new(warped_shared(None)).apply(&mut base, 25_000);
        let mut ident = input.clone();
        SafetyFilter::new(warped_shared(Some(Keystone::identity()))).apply(&mut ident, 25_000);
        for (a, b) in base.iter().zip(ident.iter()) {
            assert!((a.x - b.x).abs() < 1e-5 && (a.y - b.y).abs() < 1e-5);
            assert_eq!(a.intensity, b.intensity);
        }
        // Default config carries no keystone, so the old path is untouched.
        assert_eq!(SafetyConfig::default().keystone, None);
        assert_eq!(SafetyConfig::default().sanitized().keystone, None);
    }

    #[test]
    fn keystone_corners_map_exactly_and_center_moves() {
        let k = trapezoid();
        let m = k.matrix().unwrap();
        for (inp, want) in [
            ((-1.0, 1.0), k.tl),
            ((1.0, 1.0), k.tr),
            ((1.0, -1.0), k.br),
            ((-1.0, -1.0), k.bl),
        ] {
            let (x, y) = keystone_warp(&m, inp.0, inp.1);
            assert!((x - want[0]).abs() < 1e-5 && (y - want[1]).abs() < 1e-5, "{inp:?}");
        }
        // Through the filter as well (zones wide open).
        let mut pts = vec![white(-1.0, 1.0), white(1.0, -1.0), white(0.0, 0.0)];
        SafetyFilter::new(warped_shared(Some(k))).apply(&mut pts, 25_000);
        assert!((pts[0].x + 0.6).abs() < 1e-5 && (pts[0].y - 0.8).abs() < 1e-5);
        assert!((pts[1].x - 0.9).abs() < 1e-5 && (pts[1].y + 0.7).abs() < 1e-5);
        // Projective, not affine: the frame center lands on the crossing of
        // the quad's diagonals (y = 0.2), not on the bilinear midpoint (0.05).
        assert!(pts[2].x.abs() < 1e-5);
        assert!((pts[2].y - 0.2).abs() < 1e-4, "center y {}", pts[2].y);
    }

    #[test]
    fn keystone_runs_before_keep_in_and_keep_out() {
        // Corner (1,1) warps to (0.5,0.5): inside a keep-out mask there.
        let k = Keystone {
            tl: [-1.0, 1.0],
            tr: [0.5, 0.5],
            br: [1.0, -1.0],
            bl: [-1.0, -1.0],
        };
        let shared = warped_shared(Some(k));
        let mut cfg = shared.config();
        cfg.keep_out_masks = vec![ZoneRect {
            label: "warp".into(),
            x_min: 0.4,
            x_max: 0.6,
            y_min: 0.4,
            y_max: 0.6,
        }];
        shared.set_config(cfg);
        let mut pts = vec![white(1.0, 1.0)];
        SafetyFilter::new(shared.clone()).apply(&mut pts, 25_000);
        assert!(!is_lit(&pts[0]), "warped point inside keep-out must blank");
        assert_eq!(shared.telemetry().keep_out_blanked_points, 1);

        // Keep-in still clips the warped beam: box x <= 0.2, the warped TR
        // corner (0.5,0.5) is outside it and must not be emitted lit there.
        let mut cfg = shared.config();
        cfg.keep_out_masks.clear();
        cfg.x_max = 0.2;
        shared.set_config(cfg);
        let mut pts = vec![white(1.0, 1.0)];
        SafetyFilter::new(shared).apply(&mut pts, 25_000);
        assert!(pts[0].x <= 0.2 + 1e-6);
        assert!(!is_lit(&pts[0]) || pts[0].x <= 0.2);
    }

    #[test]
    fn bad_keystone_quads_are_rejected() {
        let bad = [
            // Bow-tie (TR and BR swapped).
            Keystone { tl: [-1.0, 1.0], tr: [1.0, -1.0], br: [1.0, 1.0], bl: [-1.0, -1.0] },
            // Concave (TR pushed inside).
            Keystone { tl: [-1.0, 1.0], tr: [-0.5, 0.5], br: [1.0, -1.0], bl: [-1.0, -1.0] },
            // Three corners collinear.
            Keystone { tl: [-1.0, 1.0], tr: [0.0, 0.0], br: [1.0, -1.0], bl: [-1.0, -1.0] },
            // Collapsed to a point.
            Keystone { tl: [0.1, 0.1], tr: [0.1, 0.1], br: [0.1, 0.1], bl: [0.1, 0.1] },
            // Too small.
            Keystone { tl: [-0.05, 0.05], tr: [0.05, 0.05], br: [0.05, -0.05], bl: [-0.05, -0.05] },
            // Not finite.
            Keystone { tl: [f32::NAN, 1.0], tr: [1.0, 1.0], br: [1.0, -1.0], bl: [-1.0, -1.0] },
        ];
        for k in bad {
            assert_eq!(k.sanitized(), None, "{k:?}");
            let cfg = SafetyConfig { keystone: Some(k), ..SafetyConfig::default() }.sanitized();
            assert_eq!(cfg.keystone, None);
        }
        assert!(trapezoid().sanitized().is_some());
        // Out-of-frame corners are clamped, not rejected.
        let big = Keystone { tl: [-3.0, 3.0], tr: [3.0, 3.0], br: [3.0, -3.0], bl: [-3.0, -3.0] };
        assert_eq!(big.sanitized(), Some(Keystone::identity()));
    }

    /// Safety audit 2026-12-17: every emission-path feature added today
    /// (keystone, path timing, corner-dwelled SVG frames, flips, scale,
    /// offset, masks) at once, over random frames and dimmers. A lit sample
    /// must sit inside keep-in, outside every keep-out, at or under the
    /// dimmer, and nothing may light unless LASER ON.
    #[test]
    fn audit_feature_combos_keep_zones_dimmer_and_blackout() {
        let mut seed = 0x9E37_79B9u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let svg = crate::clip::svg_show_frame(
            &[crate::svg_path::Polyline {
                points: vec![(-0.9, -0.9), (0.9, -0.9), (0.9, 0.9), (-0.9, 0.9), (-0.9, -0.9)],
                color: (65535, 65535, 65535),
            }],
            crate::clip::SVG_FRAME_POINTS,
        );
        let mut total_lit = 0usize;
        for case in 0..200 {
            let dim = (rnd() * 1.0).min(1.0);
            let mask = ZoneRect {
                label: "a".into(),
                x_min: rnd() - 0.8,
                x_max: rnd() - 0.2,
                y_min: rnd() - 0.8,
                y_max: rnd() - 0.2,
            }
            .sanitized();
            let cfg = SafetyConfig {
                brightness_cap: dim,
                flip_x: case % 2 == 0,
                flip_y: case % 3 == 0,
                scale_x: 0.5 + rnd(),
                scale_y: 0.5 + rnd(),
                rotation_deg: if case % 5 == 0 { 0.0 } else { rnd() * 360.0 - 180.0 },
                offset_x: rnd() * 0.6 - 0.3,
                offset_y: rnd() * 0.6 - 0.3,
                x_min: -0.7,
                x_max: 0.6,
                y_min: -0.5,
                y_max: 0.7,
                keep_out_masks: vec![mask.clone()],
                keystone: if case % 4 == 0 {
                    None
                } else {
                    Keystone {
                        tl: [-1.0 + rnd() * 0.3, 1.0 - rnd() * 0.3],
                        tr: [1.0 - rnd() * 0.3, 1.0 - rnd() * 0.3],
                        br: [1.0 - rnd() * 0.3, -1.0 + rnd() * 0.3],
                        bl: [-1.0 + rnd() * 0.3, -1.0 + rnd() * 0.3],
                    }
                    .sanitized()
                },
                path_timing: PathTiming {
                    blanking_shift: (rnd() * 64.0 - 32.0) as i16,
                    r_shift: (rnd() * 16.0 - 8.0) as i16,
                    g_shift: 0,
                    b_shift: (rnd() * 16.0 - 8.0) as i16,
                },
                ..SafetyConfig::default()
            };
            let shared = SharedSafety::new(cfg.clone());
            let cfg = shared.config();
            let mut filter = SafetyFilter::new(shared.clone());
            let frame: Vec<LaserPoint> = if case % 2 == 0 {
                svg.clone()
            } else {
                (0..400).map(|_| white(rnd() * 2.0 - 1.0, rnd() * 2.0 - 1.0)).collect()
            };
            for st in [OutputState::Disarmed, OutputState::Armed] {
                shared.set_output_state(st);
                let mut pts = frame.clone();
                filter.apply(&mut pts, 25_000);
                assert!(pts.iter().all(|p| !is_lit(p)), "case {case}: lit while {st:?}");
            }
            shared.set_output_state(OutputState::LaserOn);
            for chunk in frame.chunks(128) {
                let mut pts = chunk.to_vec();
                filter.apply(&mut pts, 25_000);
                total_lit += pts.iter().filter(|p| is_lit(p)).count();
                for p in pts.iter().filter(|p| is_lit(p)) {
                    let e = 1e-5;
                    assert!(
                        p.x >= cfg.x_min - e && p.x <= cfg.x_max + e && p.y >= cfg.y_min - e && p.y <= cfg.y_max + e,
                        "case {case}: lit outside keep-in ({}, {})", p.x, p.y
                    );
                    let m = &cfg.keep_out_masks[0];
                    assert!(
                        !(p.x > m.x_min + e && p.x < m.x_max - e && p.y > m.y_min + e && p.y < m.y_max - e),
                        "case {case}: lit inside keep-out ({}, {}) {m:?}", p.x, p.y
                    );
                    // Effective emission per channel = channel x intensity
                    // (path timing pre-bakes intensity into the channels).
                    let eff = |c: u16| u32::from(c) * u32::from(p.intensity) / 65535;
                    let peak = eff(p.r).max(eff(p.g)).max(eff(p.b)) as f32;
                    assert!(
                        peak <= cfg.brightness_cap * 65535.0 + 2.0,
                        "case {case}: emission {peak} over dimmer {}", cfg.brightness_cap
                    );
                }
            }
            // Blackout mid-stream: the very next chunk is dark.
            shared.disarm();
            let mut pts = frame[..64].to_vec();
            filter.apply(&mut pts, 25_000);
            assert!(pts.iter().all(|p| !is_lit(p)), "case {case}: lit after blackout");
        }
        assert!(total_lit > 10_000, "audit must exercise lit output ({total_lit})");
    }

    /// Audit item 3: a negative blanking shift pulls light from moving
    /// samples back onto parked ones. The final lit hold on one spot must
    /// still stop at the 10 ms dwell limit.
    #[test]
    fn blanking_shift_never_stretches_a_static_hold_past_the_dwell_limit() {
        for shift in [-32i16, -16, 16, 32] {
            let shared = SharedSafety::new(SafetyConfig {
                brightness_cap: 1.0,
                path_timing: PathTiming { blanking_shift: shift, ..PathTiming::default() },
                ..SafetyConfig::default()
            });
            shared.set_output_state(OutputState::LaserOn);
            let cfg = shared.config();
            let max_pts = ((cfg.dwell_max_ms / 1000.0) * 25_000.0).ceil() as usize;
            // 40 parked blanks, max_pts parked lit (allowed), then a lit line away.
            let mut frame: Vec<LaserPoint> = (0..40).map(|_| LaserPoint::blanked(0.1, 0.1)).collect();
            frame.extend((0..max_pts).map(|_| white(0.1, 0.1)));
            frame.extend((0..200).map(|i| white(0.1 + 0.002 * (i + 1) as f32, 0.1)));
            frame.extend((0..40).map(|_| LaserPoint::blanked(0.5, 0.1)));
            for chunk_len in [97usize, 1024] {
            let mut filter = SafetyFilter::new(shared.clone());
            let mut out = Vec::new();
            for chunk in frame.chunks(chunk_len) {
                let mut pts = chunk.to_vec();
                filter.apply(&mut pts, 25_000);
                out.extend(pts);
            }
            let r2 = cfg.dwell_radius * cfg.dwell_radius;
            let (mut run, mut longest) = (0usize, 0usize);
            let mut anchor: Option<(f32, f32)> = None;
            for p in &out {
                let near = anchor.is_some_and(|(ax, ay)| (p.x - ax).powi(2) + (p.y - ay).powi(2) <= r2);
                if is_lit(p) {
                    if near {
                        run += 1;
                    } else {
                        anchor = Some((p.x, p.y));
                        run = 1;
                    }
                    longest = longest.max(run);
                } else if !near {
                    anchor = None;
                    run = 0;
                }
            }
            assert!(longest <= max_pts, "shift {shift} chunk {chunk_len}: held {longest} lit samples on one spot, limit {max_pts}");
            assert!(out.iter().filter(|p| is_lit(p)).count() > max_pts, "shift {shift}: output still lit");
            }
        }
    }

    #[test]
    fn attenuation_zones_soft_dim_inside_only_and_never_brighten() {
        let zone = |f: f32| AttenuationZone { label: "cam".into(), x_min: -0.2, x_max: 0.2, y_min: -0.2, y_max: 0.2, factor: f };
        let run = |zones: Vec<AttenuationZone>, masks: Vec<ZoneRect>| {
            let shared = SharedSafety::new(SafetyConfig {
                brightness_cap: 0.5,
                attenuation_zones: zones,
                keep_out_masks: masks,
                dwell_guard_enabled: false,
                ..SafetyConfig::default()
            });
            shared.set_output_state(OutputState::LaserOn);
            let mut pts = vec![white(0.0, 0.0), white(0.4, 0.4)];
            SafetyFilter::new(shared).apply(&mut pts, 25_000);
            pts
        };
        let base = run(vec![], vec![]);
        let dim = run(vec![zone(0.25)], vec![]);
        assert_eq!(dim[0].intensity, (base[0].intensity as f32 * 0.25).round() as u16, "inside dimmed by factor");
        assert_eq!(dim[1], base[1], "outside untouched");
        // Overlap: the lowest factor wins; factor > 1 or NaN never brightens.
        let both = run(vec![zone(0.5), zone(0.1)], vec![]);
        assert_eq!(both[0].intensity, (base[0].intensity as f32 * 0.1).round() as u16);
        let cfg = SafetyConfig { attenuation_zones: vec![zone(7.0), zone(f32::NAN)], ..SafetyConfig::default() }.sanitized();
        assert_eq!(cfg.attenuation_zones[0].factor, 1.0);
        assert_eq!(cfg.attenuation_zones[1].factor, 0.0, "NaN = dark, never full power");
        let zero = run(vec![zone(0.0)], vec![]);
        assert!(!is_lit(&zero[0]), "factor 0 is dark");
        // Hard keep-out still wins over a soft zone.
        let mask = ZoneRect { label: "eyes".into(), x_min: -0.1, x_max: 0.1, y_min: -0.1, y_max: 0.1 };
        let ko = run(vec![zone(1.0)], vec![mask]);
        assert!(!is_lit(&ko[0]));
        // Capped at 8 zones; default empty is byte-identical.
        let many = SafetyConfig { attenuation_zones: (0..12).map(|_| zone(0.5)).collect(), ..SafetyConfig::default() }.sanitized();
        assert_eq!(many.attenuation_zones.len(), ATTENUATION_ZONES_MAX);
        assert_eq!(run(vec![zone(1.0)], vec![]), base);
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
        // Outside point first, then inside point (an immediate lit move out of
        // the mask is also blanked by segment checking until the galvos settle
        // dark outside the zone).
        let mut pts = vec![white(0.3, 0.3), white(0.0, 0.0)];
        filter.apply(&mut pts, 25_000);
        assert!(is_lit(&pts[0]), "outside keep-out mask remains lit");
        assert!(!is_lit(&pts[1]), "inside keep-out mask must be blanked");
        assert_eq!(shared.telemetry().keep_out_blanked_points, 1);
    }

    #[test]
    fn rotation_turns_the_picture_around_its_own_middle() {
        let run = |cfg: SafetyConfig, x: f32, y: f32| {
            let shared = SharedSafety::new(SafetyConfig { x_min: -1.0, x_max: 1.0, y_min: -1.0, y_max: 1.0, ..cfg });
            shared.set_output_state(OutputState::LaserOn);
            let mut pts = vec![white(x, y)];
            SafetyFilter::new(shared).apply(&mut pts, 25_000);
            (pts[0].x, pts[0].y)
        };
        let near = |a: (f32, f32), b: (f32, f32)| assert!((a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5, "{a:?} is not {b:?}");
        let turned = |deg: f32| SafetyConfig { rotation_deg: deg, ..SafetyConfig::default() };
        // Positive turns left: a point on the right goes to the top.
        near(run(turned(90.0), 0.4, 0.0), (0.0, 0.4));
        near(run(turned(-90.0), 0.4, 0.0), (0.0, -0.4));
        near(run(turned(180.0), 0.4, 0.2), (-0.4, -0.2));
        // An X/Y trim belongs to the picture and turns with it; the position does not move.
        let placed = SafetyConfig { scale_x: 0.5, offset_x: 0.3, offset_y: -0.1, ..turned(90.0) };
        near(run(placed.clone(), 0.4, 0.0), (0.3, 0.1));
        near(run(placed.clone(), 0.0, 0.0), (0.3, -0.1));
        // A flip mirrors the finished picture, turn and position included.
        near(run(SafetyConfig { flip_x: true, ..placed }, 0.4, 0.0), (-0.3, 0.1));
        // No turn is bit for bit the old path.
        assert_eq!(run(turned(0.0), 0.123, -0.456), (0.123, -0.456));
    }

    #[test]
    fn zones_are_checked_after_the_turn() {
        // Inside the default keep-in (x to 0.6) until it is turned over the horizon (y -0.5).
        let shared = SharedSafety::new(SafetyConfig { rotation_deg: -90.0, ..SafetyConfig::default() });
        shared.set_output_state(OutputState::LaserOn);
        let mut pts = vec![white(0.55, 0.0)];
        SafetyFilter::new(shared.clone()).apply(&mut pts, 25_000);
        assert!(!is_lit(&pts[0]), "turned out of the keep-in zone but lit");
        shared.set_config(SafetyConfig {
            rotation_deg: 90.0,
            keep_out_masks: vec![ZoneRect { label: "lens".into(), x_min: -0.1, x_max: 0.1, y_min: 0.3, y_max: 0.5 }],
            ..SafetyConfig::default()
        });
        let mut pts = vec![white(0.4, 0.0)];
        SafetyFilter::new(shared).apply(&mut pts, 25_000);
        assert!(!is_lit(&pts[0]), "turned into a keep-out mask but lit");
    }

    #[test]
    fn rotation_is_bounded_and_missing_in_older_shows() {
        let deg = |v: f32| SafetyConfig { rotation_deg: v, ..SafetyConfig::default() }.sanitized().rotation_deg;
        assert_eq!((deg(720.0), deg(-181.0), deg(f32::NAN), deg(37.5)), (180.0, -180.0, 0.0, 37.5));
        let mut old = serde_json::to_value(SafetyConfig::default()).unwrap();
        old.as_object_mut().unwrap().remove("rotation_deg");
        assert_eq!(serde_json::from_value::<SafetyConfig>(old).unwrap(), SafetyConfig::default());
    }

    #[test]
    fn output_state_time_restarts_only_on_a_change() {
        let s = SharedSafety::default();
        let pause = || std::thread::sleep(std::time::Duration::from_millis(60));
        s.set_output_state(OutputState::LaserOn);
        pause();
        assert!(s.output_state_ms() >= 60);
        assert!(s.transition(OutputState::LaserOn, OutputState::Armed));
        let fresh = s.output_state_ms();
        assert!(fresh < 60, "Blackout starts the dark time at 0, got {fresh}");
        pause();
        s.set_output_state(OutputState::Armed); // Arm again
        assert!(!s.transition(OutputState::LaserOn, OutputState::Armed)); // Blackout again
        assert!(s.output_state_ms() >= 60, "asking again must not restart it");
        s.disarm();
        assert!(s.output_state_ms() < 60);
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
    fn dimmer_changes_apply_on_the_next_chunk() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());
        let chunk = |filter: &mut SafetyFilter| {
            let mut pts = vec![white(0.0, 0.0), white(0.2, 0.2)];
            filter.apply(&mut pts, 25_000);
            pts[1].intensity
        };
        assert_eq!(chunk(&mut filter), 65535);
        shared.set_dimmer(0.25);
        assert_eq!(chunk(&mut filter), 16384);
        // Whole-config posts (UI, walkthrough) dim live as well, up or down.
        shared.set_config(SafetyConfig {
            brightness_cap: 0.10,
            ..shared.config()
        });
        assert_eq!(chunk(&mut filter), 6554);
        assert_eq!(shared.config().brightness_cap, 0.10);
        assert_eq!(shared.brightness_cap(), 0.10);
        // Geometry changes are picked up too (flip X).
        shared.set_config(SafetyConfig {
            flip_x: true,
            ..shared.config()
        });
        let mut pts = vec![white(0.2, 0.1)];
        filter.apply(&mut pts, 25_000);
        assert!((pts[0].x + 0.2).abs() < 1e-4);
        assert_eq!(pts[0].intensity, 6554);
    }

    #[test]
    fn output_filter_never_waits_on_the_config_lock() {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        // Run one chunk on another thread; fail if it waits on the lock.
        let chunk = |filter: SafetyFilter, x: f32| {
            let (tx, rx) = std::sync::mpsc::channel();
            let worker = std::thread::spawn(move || {
                let mut filter = filter;
                let mut pts = vec![white(0.0, 0.0), white(x, 0.1)];
                filter.apply(&mut pts, 25_000);
                let _ = tx.send(pts[1]);
                filter
            });
            let got = rx.recv_timeout(std::time::Duration::from_secs(1));
            (got, worker)
        };
        let filter = SafetyFilter::new(shared.clone());

        // A dimmer writer stalls holding the lock (preempted on a busy PC,
        // say) right after it stored the new value: the chunk still goes out,
        // at the new brightness.
        let guard = shared.hold_config_lock();
        shared.brightness_bits.store(0.5f32.to_bits(), Ordering::SeqCst);
        let (got, worker) = chunk(filter, 0.2);
        drop(guard);
        let filter = worker.join().unwrap();
        let p = got.expect("the output filter blocked on the config lock");
        assert_eq!(p.intensity, 32768, "the new dimmer applies on the very next chunk");

        // A zone change is committed, then another writer stalls holding the
        // lock: the chunk goes out dark (never lit under the older zones) and
        // the stream does not wait.
        shared.set_config(SafetyConfig {
            flip_x: true,
            ..shared.config()
        });
        let guard = shared.hold_config_lock();
        let (got, worker) = chunk(filter, 0.2);
        drop(guard);
        let filter = worker.join().unwrap();
        let p = got.expect("the output filter blocked on the config lock");
        assert!(!is_lit(&p), "lit under a superseded config: {p:?}");

        // Lock free again: the new zones apply, lit.
        let (got, worker) = chunk(filter, 0.2);
        worker.join().unwrap();
        let p = got.expect("chunk");
        assert!(is_lit(&p));
        assert!((p.x + 0.2).abs() < 1e-4, "flip_x not applied: {p:?}");
    }

    #[test]
    fn dimmer_is_clamped_and_never_brighter_than_full() {
        let shared = SharedSafety::default();
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());
        for (asked, want) in [(5.0, 1.0), (-1.0, 0.0), (f32::NAN, 0.0), (f32::INFINITY, 0.0), (0.3, 0.3)] {
            shared.set_dimmer(asked);
            assert_eq!(shared.brightness_cap(), want, "set_dimmer({asked})");
            assert_eq!(shared.config().brightness_cap, want, "set_dimmer({asked})");
            shared.set_config(SafetyConfig {
                brightness_cap: asked,
                ..SafetyConfig::default()
            });
            assert_eq!(shared.brightness_cap(), want, "set_config({asked})");
            let mut pts = vec![white(0.0, 0.0), white(0.2, 0.2)];
            filter.apply(&mut pts, 25_000);
            let cap = (65535.0 * want).round() as u16;
            assert!(pts.iter().all(|p| p.intensity <= cap), "set_config({asked})");
        }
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

    fn show_shared() -> SharedSafety {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        shared
    }

    /// A stalled Show frame: one coordinate, lit every `period`-th point, blank otherwise.
    fn flicker_frame(x: f32, y: f32, n: usize, period: usize) -> Vec<LaserPoint> {
        (0..n)
            .map(|i| if i % period == 0 { white(x, y) } else { LaserPoint::blanked(x, y) })
            .collect()
    }

    #[test]
    fn show_static_beam_guard_blanks_a_flickering_stalled_frame() {
        // 50% and 20% duty on one spot: the old reset-on-blank guard let all of it through.
        for period in [2usize, 5] {
            let shared = show_shared();
            let mut filter = SafetyFilter::new(shared.clone());
            let max_lit = (0.010 * 25_000.0_f32).ceil() as usize; // default 10 ms of lit points
            let mut lit_total = 0;
            for _ in 0..20 {
                let mut pts = flicker_frame(0.2, -0.1, 500, period);
                filter.apply(&mut pts, 25_000);
                lit_total += lit_count(&pts);
            }
            assert!(lit_total <= max_lit, "period {period}: {lit_total} lit points on one spot");
            assert!(shared.telemetry().dwell_blanked_points > 0);
        }
    }

    #[test]
    fn show_static_beam_guard_catches_a_spot_split_by_a_keep_out_mask_edge() {
        // Half the stalled points fall inside a keep-out mask a hair away: still one spot.
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            keep_out_masks: vec![ZoneRect { label: "edge".into(), x_min: 0.201, x_max: 0.3, y_min: -0.2, y_max: 0.0 }],
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts: Vec<LaserPoint> =
            (0..2_000).map(|i| white(if i % 2 == 0 { 0.2 } else { 0.205 }, -0.1)).collect();
        filter.apply(&mut pts, 25_000);
        assert!(lit_count(&pts) <= 251, "lit={}", lit_count(&pts));
    }

    #[test]
    fn show_static_beam_guard_recovers_when_the_beam_moves() {
        let shared = show_shared();
        let mut filter = SafetyFilter::new(shared.clone());
        let mut stalled = flicker_frame(0.0, 0.0, 2_000, 2);
        filter.apply(&mut stalled, 25_000);
        assert!(!is_lit(stalled.last().unwrap()) && !is_lit(&stalled[1_998]));
        // A blank jump far away, then normal motion: lit again at once.
        let mut moving = vec![LaserPoint::blanked(-0.4, 0.0)];
        moving.extend(sweep(-0.4, 20.0, 0.01, 25_000));
        filter.apply(&mut moving, 25_000);
        assert!(moving[1..].iter().all(is_lit), "beam stayed blanked after moving");
        // Coming back to the old spot starts a fresh count, it is not still blanked.
        let mut back = vec![white(0.0, 0.0)];
        filter.apply(&mut back, 25_000);
        assert!(is_lit(&back[0]));
    }

    #[test]
    fn show_static_beam_guard_never_blanks_the_built_in_cues() {
        use crate::patterns::{generate_pattern, PatternKind};
        for kind in [
            PatternKind::TestGrid,
            PatternKind::Circle,
            PatternKind::HorizonFan,
            PatternKind::Tunnel,
            PatternKind::LiquidSheet,
            PatternKind::Polygon,
            PatternKind::RgbBars,
            PatternKind::VectorText,
            PatternKind::IldaTest,
        ] {
            let shared = show_shared();
            let mut filter = SafetyFilter::new(shared.clone());
            let (mut total, mut phase) = (0usize, 0.0f32);
            while total < 25_000 {
                let mut pts = generate_pattern(kind, phase);
                total += pts.len();
                filter.apply(&mut pts, 25_000);
                phase += 0.02;
            }
            assert_eq!(shared.telemetry().dwell_blanked_points, 0, "{kind:?} was blanked");
        }
    }

    #[test]
    fn burn_job_keeps_the_reset_on_blank_dwell() {
        // A closed burn path resumes on the same spot after a cooldown; the Show
        // rule would add the two visits together and blank a good pass.
        let shared = burn_shared();
        shared.set_burn_motion(Some(0.15));
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts = sweep(0.0, 0.15, 0.1, 25_000);
        pts.extend((0..100).map(|_| LaserPoint::blanked(0.015, 0.0)));
        pts.extend(sweep(0.0, 0.15, 0.1, 25_000));
        filter.apply(&mut pts, 25_000);
        assert_eq!(shared.telemetry().dwell_blanked_points, 0);
    }

    /// Points moving along +X at `speed` units/s, sampled at `pps`.
    fn sweep(x0: f32, speed: f32, secs: f32, pps: u32) -> Vec<LaserPoint> {
        let n = (secs * pps as f32) as usize;
        (0..n)
            .map(|i| white(x0 + speed * i as f32 / pps as f32, 0.0))
            .collect()
    }

    fn lit_count(pts: &[LaserPoint]) -> usize {
        pts.iter().filter(|p| is_lit(p)).count()
    }

    fn burn_shared() -> SharedSafety {
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        shared
    }

    #[test]
    fn show_mode_dwell_guard_is_unchanged_for_slow_beams() {
        // No burn job: a beam crawling at 0.15 units/s is a dwell hazard and
        // most of it must still be blanked by the default 10 ms guard.
        let shared = burn_shared();
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts = sweep(-0.3, 0.15, 1.0, 25_000);
        filter.apply(&mut pts, 25_000);
        let lit = lit_count(&pts) as f32 / pts.len() as f32;
        assert!(lit < 0.15, "show guard must still blank a slow beam, lit={lit}");
        assert_eq!(SafetyConfig::default().dwell_max_ms, 10.0);
        assert_eq!(SafetyConfig::default().dwell_radius, 0.015);
        assert!(SafetyConfig::default().dwell_guard_enabled);
    }

    #[test]
    fn burn_stall_guard_keeps_planned_motion_lit() {
        for speed in [0.25_f32, 0.5, 1.0, 2.0] {
            let shared = burn_shared();
            shared.set_burn_motion(Some(speed));
            let mut filter = SafetyFilter::new(shared.clone());
            let mut pts = sweep(-0.5, speed, 0.5_f32.min(0.9 / speed), 25_000);
            filter.apply(&mut pts, 25_000);
            assert_eq!(lit_count(&pts), pts.len(), "speed {speed}: planned motion blanked");
            assert_eq!(shared.telemetry().dwell_blanked_points, 0);
        }
    }

    #[test]
    fn burn_stall_guard_blanks_a_stopped_beam() {
        let shared = burn_shared();
        shared.set_burn_motion(Some(0.25));
        let mut filter = SafetyFilter::new(shared.clone());
        // 0.4 s parked on one spot during a burn at 0.25 units/s.
        let mut pts: Vec<LaserPoint> = (0..10_000).map(|_| white(0.1, 0.1)).collect();
        filter.apply(&mut pts, 25_000);
        // Allowed: 1.5 x 0.015 / 0.25 = 90 ms = 2250 points at 25 kpps.
        assert_eq!(lit_count(&pts), 2250);
        assert!(pts[2250..].iter().all(|p| !is_lit(p)));
    }

    #[test]
    fn burn_stall_guard_blanks_a_beam_slower_than_planned() {
        let shared = burn_shared();
        shared.set_burn_motion(Some(0.5));
        let mut filter = SafetyFilter::new(shared.clone());
        // Moving at a quarter of the planned speed: 120 ms per radius vs 45 ms allowed.
        let mut pts = sweep(-0.5, 0.125, 0.5, 25_000);
        filter.apply(&mut pts, 25_000);
        let lit = lit_count(&pts) as f32 / pts.len() as f32;
        assert!(lit < 0.5, "stalling burn must be partly blanked, lit={lit}");
    }

    #[test]
    fn burn_stall_guard_is_never_looser_than_show_limit_and_clears() {
        let shared = burn_shared();
        shared.set_burn_motion(Some(1000.0));
        assert_eq!(shared.burn_motion(), Some(1000.0));
        let mut filter = SafetyFilter::new(shared.clone());
        let mut pts: Vec<LaserPoint> = (0..1000).map(|_| white(0.0, 0.0)).collect();
        filter.apply(&mut pts, 25_000);
        assert_eq!(lit_count(&pts), 250, "floor is the 10 ms Show limit");

        shared.set_burn_motion(None);
        assert_eq!(shared.burn_motion(), None);
        shared.set_burn_motion(Some(f32::NAN));
        assert_eq!(shared.burn_motion(), None);
    }

    #[test]
    fn pps_clamp_respects_software_and_hardware_caps() {
        let cfg = SafetyConfig::default();
        assert_eq!(cfg.clamp_pps(40_000, Some(64_000)), 25_000);
        assert_eq!(cfg.clamp_pps(40_000, Some(20_000)), 20_000);
        assert_eq!(cfg.clamp_pps(500, Some(64_000)), MIN_PPS);
    }

    fn usb_byte(ch: u16, intensity: u16) -> u8 {
        let scaled = ((u32::from(ch) * u32::from(intensity)) / 65535) as u16;
        (scaled >> 8) as u8
    }

    #[test]
    fn color_balance_defaults_are_byte_identical() {
        let cfg = SafetyConfig {
            brightness_cap: 0.35,
            dwell_guard_enabled: false,
            color_balance: ColorBalance::default(),
            ..SafetyConfig::default()
        };
        assert!(cfg.color_balance.is_identity());
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        let mut pts = vec![
            LaserPoint::new(0.0, 0.0, 65535, 32768, 12345, 65535),
            LaserPoint::new(0.1, 0.1, 0, 65535, 0, 40000),
            LaserPoint::blanked(0.2, 0.2),
        ];
        let expected_intensities = [
            ((65535.0_f32 * 0.35).round()) as u16,
            ((40000.0_f32 * 0.35).round()) as u16,
            0u16,
        ];
        filter.apply(&mut pts, 25_000);

        assert_eq!(pts[0].r, 65535);
        assert_eq!(pts[0].g, 32768);
        assert_eq!(pts[0].b, 12345);
        assert_eq!(pts[0].intensity, expected_intensities[0]);
        assert_eq!(pts[1].r, 0);
        assert_eq!(pts[1].g, 65535);
        assert_eq!(pts[1].b, 0);
        assert_eq!(pts[1].intensity, expected_intensities[1]);
        assert_eq!((pts[2].r, pts[2].g, pts[2].b, pts[2].intensity), (0, 0, 0, 0));
    }

    /// D2 (Dave, 2026-12-18): the dimmer wins. A floor above the dimmer is
    /// clamped to the dimmer, never lifted past it. On hardware this was 71
    /// bytes at 10% with min 0.2 (T2); now it stops at the 10% byte.
    #[test]
    fn color_balance_floor_above_the_dimmer_is_clamped_to_the_dimmer() {
        let mut cb = ColorBalance::default();
        cb.g.min = 0.15;
        let cfg = SafetyConfig {
            brightness_cap: 0.10,
            dwell_guard_enabled: false,
            color_balance: cb,
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        let mut pts = vec![LaserPoint::new(0.0, 0.0, 0, 65535, 0, 65535)];
        filter.apply(&mut pts, 25_000);

        let p = pts[0];
        assert_eq!(usb_byte(p.r, p.intensity), 0);
        assert_eq!(usb_byte(p.b, p.intensity), 0);
        let g_eff = u32::from(p.g) * u32::from(p.intensity) / 65535;
        assert!(g_eff > 0, "still lit at 10%");
        assert!(g_eff as f32 <= 0.10 * 65535.0, "green {g_eff} over the 10% dimmer");
        assert_eq!(usb_byte(p.g, p.intensity), 25, "10% dimmer byte, not the 15% floor (38)");
    }

    /// Below the dimmer the floor still does its job: a dim green line is
    /// lifted to the floor, and stays under the dimmer.
    #[test]
    fn color_balance_floor_below_the_dimmer_still_lifts_dim_channels() {
        let mut cb = ColorBalance::default();
        cb.g.min = 0.15;
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 0.50,
            dwell_guard_enabled: false,
            color_balance: cb,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        // 10% green at a 50% dimmer = 5% in; the floor maps it to 19.25%.
        let mut pts = vec![LaserPoint::new(0.0, 0.0, 0, 6554, 0, 65535)];
        filter.apply(&mut pts, 25_000);
        let p = pts[0];
        let g = u32::from(p.g) * u32::from(p.intensity) / 65535;
        assert!(g as f32 >= 0.15 * 65535.0, "floor applied: {g}");
        assert!(g as f32 <= 0.50 * 65535.0, "under the dimmer: {g}");
    }

    /// Property test for D2: for any sanitized balance (floor up to 20%,
    /// gamma down to 0.2, any max), any dimmer and any DMX / MIDI / audio
    /// gain, no channel's emission exceeds the effective dimmer, and a zero
    /// dimmer or gain is dark.
    #[test]
    fn color_balance_never_exceeds_the_effective_dimmer() {
        let mut seed = 0x2545_F491u32;
        let mut rnd = move || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32
        };
        let mut lit_total = 0usize;
        for case in 0..400 {
            let mut ch = |_: ()| ChannelBalance {
                min: rnd() * COLOR_MIN_LIMIT,
                max: rnd(),
                gamma: COLOR_GAMMA_MIN + rnd() * (COLOR_GAMMA_MAX - COLOR_GAMMA_MIN),
            };
            let cb = ColorBalance { r: ch(()), g: ch(()), b: ch(()) }.sanitized();
            let dim = match case % 10 {
                0 => 0.0,
                1 => 1.0,
                _ => rnd(),
            };
            let shared = SharedSafety::new(SafetyConfig {
                brightness_cap: dim,
                dwell_guard_enabled: false,
                color_balance: cb,
                ..SafetyConfig::default()
            });
            let (dmx, midi, audio) = if case % 3 == 0 {
                (rnd(), rnd(), rnd())
            } else {
                (1.0, 1.0, 1.0)
            };
            shared.set_dmx_gain(dmx);
            shared.set_midi_gain(midi);
            shared.set_audio_gain(audio);
            shared.set_output_state(OutputState::LaserOn);
            let ceiling = shared.brightness_cap() * shared.dmx_gain() * shared.midi_gain() * shared.audio_gain();
            let mut filter = SafetyFilter::new(shared);
            let mut pts: Vec<LaserPoint> = (0..64)
                .map(|i| {
                    let mut c = || (rnd() * 65535.0) as u16;
                    let x = (i as f32 / 32.0) - 1.0;
                    LaserPoint::new(x, 0.0, c(), c(), c(), c().max(1))
                })
                .collect();
            filter.apply(&mut pts, 25_000);
            for p in pts.iter().filter(|p| is_lit(p)) {
                let eff = |c: u16| u32::from(c) * u32::from(p.intensity) / 65535;
                let peak = eff(p.r).max(eff(p.g)).max(eff(p.b)) as f32;
                assert!(
                    peak <= ceiling * 65535.0 + 1.0,
                    "case {case}: emission {peak} over dimmer {ceiling} ({cb:?})"
                );
                lit_total += 1;
            }
            if ceiling == 0.0 {
                assert!(pts.iter().all(|p| !is_lit(p)), "case {case}: lit at a 0 dimmer");
            }
        }
        assert!(lit_total > 5_000, "property test must exercise lit output ({lit_total})");
    }

    #[test]
    fn color_balance_apply_point_clamps_to_the_ceiling_it_is_given() {
        let cb = ColorBalance {
            r: ChannelBalance { min: 0.20, max: 1.0, gamma: 0.2 },
            g: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
            b: ChannelBalance::default(),
        };
        let mut p = LaserPoint::new(0.0, 0.0, 6554, 6554, 6554, 65535);
        cb.apply_point(&mut p, 0.05);
        let cap = (0.05f32 * 65535.0).floor() as u16;
        assert_eq!((p.r, p.g), (cap, cap), "floor and low gamma flattened to the ceiling");
        assert!(p.b <= cap);
        let mut q = LaserPoint::new(0.0, 0.0, 6554, 0, 0, 65535);
        cb.apply_point(&mut q, f32::NAN);
        assert!(!is_lit(&q), "a NaN ceiling is dark, never full power");
    }

    #[test]
    fn color_balance_blanks_and_zero_dimmer_stay_zero() {
        let cb = ColorBalance {
            r: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
            g: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
            b: ChannelBalance { min: 0.20, max: 1.0, gamma: 1.0 },
        };
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 0.10,
            dwell_guard_enabled: false,
            color_balance: cb,
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());

        // Blanked point stays 0 even with 20% min floor on all channels.
        let mut pts = vec![LaserPoint::blanked(0.0, 0.0)];
        filter.apply(&mut pts, 25_000);
        assert_eq!((pts[0].r, pts[0].g, pts[0].b, pts[0].intensity), (0, 0, 0, 0));

        // 0% master dimmer stays 0 even on a lit input point.
        shared.set_dimmer(0.0);
        let mut lit = vec![LaserPoint::new(0.0, 0.0, 0, 65535, 0, 65535)];
        filter.apply(&mut lit, 25_000);
        assert_eq!((lit[0].r, lit[0].g, lit[0].b, lit[0].intensity), (0, 0, 0, 0));
    }

    #[test]
    fn color_balance_sanitizes_nan_inf_and_out_of_range() {
        let dirty = ColorBalance {
            r: ChannelBalance {
                min: f32::NAN,
                max: f32::INFINITY,
                gamma: f32::NEG_INFINITY,
            },
            g: ChannelBalance {
                min: 0.95,
                max: 5.0,
                gamma: 0.01,
            },
            b: ChannelBalance {
                min: 0.18,
                max: 0.05,
                gamma: 99.0,
            },
        };
        let clean = dirty.sanitized();
        assert_eq!(clean.r, ChannelBalance { min: 0.0, max: 1.0, gamma: 1.0 });
        assert_eq!(clean.g, ChannelBalance { min: COLOR_MIN_LIMIT, max: 1.0, gamma: COLOR_GAMMA_MIN });
        assert_eq!(clean.b, ChannelBalance { min: 0.05, max: 0.05, gamma: COLOR_GAMMA_MAX });
    }

    #[test]
    fn path_timing_defaults_are_byte_identical() {
        let cfg = SafetyConfig {
            brightness_cap: 0.40,
            dwell_guard_enabled: false,
            path_timing: PathTiming::default(),
            ..SafetyConfig::default()
        };
        assert!(cfg.path_timing.is_identity());
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        let mut pts = vec![
            LaserPoint::blanked(-0.2, 0.0),
            LaserPoint::new(0.0, 0.0, 65535, 32768, 12345, 65535),
            LaserPoint::blanked(0.2, 0.0),
        ];
        filter.apply(&mut pts, 25_000);
        assert_eq!((pts[0].r, pts[0].g, pts[0].b, pts[0].intensity), (0, 0, 0, 0));
        assert_eq!(pts[1].r, 65535);
        assert_eq!(pts[1].g, 32768);
        assert_eq!(pts[1].b, 12345);
        assert_eq!(pts[1].intensity, ((65535.0_f32 * 0.40).round()) as u16);
        assert_eq!((pts[2].r, pts[2].g, pts[2].b, pts[2].intensity), (0, 0, 0, 0));
    }

    #[test]
    fn path_timing_blanking_shift_moves_lit_index_and_respects_keep_out() {
        let cfg = SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: false,
            keep_out_masks: vec![ZoneRect {
                label: "cam".into(),
                x_min: 0.25,
                x_max: 0.35,
                y_min: -0.1,
                y_max: 0.1,
            }],
            path_timing: PathTiming {
                blanking_shift: 2,
                r_shift: 0,
                g_shift: 0,
                b_shift: 0,
            },
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        // 8 points across X = -0.3..0.4; lit pulse at index 2 (x = -0.1) shifts to index 4 (x = 0.1).
        // Second lit pulse at index 4 would shift to index 6 (x = 0.3, inside keep-out) -> must stay blanked.
        let mut pts: Vec<LaserPoint> = (0..8)
            .map(|i| {
                let x = -0.3 + i as f32 * 0.1;
                if i == 2 || i == 4 {
                    LaserPoint::new(x, 0.0, 0, 65535, 0, 65535)
                } else {
                    LaserPoint::blanked(x, 0.0)
                }
            })
            .collect();
        filter.apply(&mut pts, 25_000);

        assert!(!is_lit(&pts[2]), "original index 2 must now be blanked");
        assert!(is_lit(&pts[4]) && pts[4].g == 65535, "pulse from index 2 must land at index 4");
        assert!(!is_lit(&pts[6]), "index 6 is inside keep-out mask and must stay blanked");
    }

    /// Audit 2026-12-23: a shift put light on points that were blank before it,
    /// and their moves across a mask had not been checked.
    #[test]
    fn path_timing_never_lights_a_move_across_a_mask() {
        let shared = SharedSafety::default();
        let mask = ZoneRect { label: "m".into(), x_min: -0.1, x_max: 0.1, y_min: -0.5, y_max: 0.5 };
        let mut cfg = SafetyConfig { brightness_cap: 1.0, dwell_guard_enabled: false, keep_out_masks: vec![mask.clone()], ..SafetyConfig::default() };
        cfg.path_timing.blanking_shift = 1;
        shared.set_config(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut f = SafetyFilter::new(shared);
        // Lit on the left, then a blank jump over the mask.
        let mut pts = vec![white(-0.4, 0.0), white(-0.3, 0.0), LaserPoint::blanked(0.3, 0.0), LaserPoint::blanked(0.4, 0.0)];
        f.apply(&mut pts, 25_000);
        assert!(is_lit(&pts[1]), "the shift still works away from the mask");
        for w in pts.windows(2) {
            assert!(!is_lit(&w[1]) || !mask.segment_crosses_interior(w[0].x, w[0].y, w[1].x, w[1].y), "{w:?}");
        }
    }

    #[test]
    fn path_timing_rgb_shifts_move_channels_independently() {
        let cfg = SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: false,
            path_timing: PathTiming {
                blanking_shift: 0,
                r_shift: 1,
                g_shift: 0,
                b_shift: -1,
            },
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        let mut pts: Vec<LaserPoint> = (0..7)
            .map(|i| {
                let x = -0.3 + i as f32 * 0.1;
                if i == 3 {
                    LaserPoint::new(x, 0.0, 65535, 65535, 65535, 65535)
                } else {
                    LaserPoint::blanked(x, 0.0)
                }
            })
            .collect();
        filter.apply(&mut pts, 25_000);

        assert_eq!((pts[2].r, pts[2].g, pts[2].b), (0, 0, 65535), "blue shifted -1 to index 2");
        assert_eq!((pts[3].r, pts[3].g, pts[3].b), (0, 65535, 0), "green stayed at index 3");
        assert_eq!((pts[4].r, pts[4].g, pts[4].b), (65535, 0, 0), "red shifted +1 to index 4");
    }

    #[test]
    fn path_timing_clamps_out_of_range_offsets() {
        let clean = PathTiming {
            blanking_shift: 100,
            r_shift: -99,
            g_shift: 50,
            b_shift: -40,
        }
        .sanitized();
        assert_eq!(clean.blanking_shift, TIMING_SHIFT_LIMIT);
        assert_eq!(clean.r_shift, -TIMING_SHIFT_LIMIT);
        assert_eq!(clean.g_shift, TIMING_SHIFT_LIMIT);
        assert_eq!(clean.b_shift, -TIMING_SHIFT_LIMIT);
    }

    #[test]
    fn path_timing_never_relights_dwell_blanked_points() {
        let cfg = SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: true,
            dwell_max_ms: 10.0, // 250 pts at 25 kpps
            path_timing: PathTiming {
                blanking_shift: 4,
                r_shift: 0,
                g_shift: 0,
                b_shift: 0,
            },
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);

        // 400 lit points parked at (0.0, 0.0): indices 0..250 allowed, 250..400 dwell-blanked.
        // With blanking_shift = 4, indices 250..254 would be relit if dwell-blanked indices
        // were not marked blocked.
        let mut pts: Vec<LaserPoint> = (0..400).map(|_| white(0.0, 0.0)).collect();
        filter.apply(&mut pts, 25_000);

        assert!(
            pts[250..].iter().all(|p| !is_lit(p)),
            "PathTiming must never relight dwell-blanked indices"
        );
    }

    #[test]
    fn path_timing_delay_line_carries_across_chunks_and_clears_on_disarm_and_reset() {
        let cfg = SafetyConfig {
            brightness_cap: 1.0,
            dwell_guard_enabled: false,
            path_timing: PathTiming {
                blanking_shift: 3,
                r_shift: 1,
                g_shift: 0,
                b_shift: 0,
            },
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());

        // Chunk 1: 6 points, last 3 are lit white.
        let mut c1: Vec<LaserPoint> = (0..6)
            .map(|i| {
                if i >= 3 {
                    white(0.0, 0.0)
                } else {
                    LaserPoint::blanked(0.0, 0.0)
                }
            })
            .collect();
        filter.apply(&mut c1, 25_000);

        // Chunk 2: 6 blank points; delay line must carry the 3 green/blue tail samples
        // into indices 0..3 and the 4-shifted red into indices 1..4 (no dropped tail colours).
        let mut c2: Vec<LaserPoint> = (0..6).map(|_| LaserPoint::blanked(0.0, 0.0)).collect();
        filter.apply(&mut c2, 25_000);
        assert_eq!((c2[0].r, c2[0].g, c2[0].b), (0, 65535, 65535));
        assert_eq!((c2[1].r, c2[1].g, c2[1].b), (65535, 65535, 65535));
        assert_eq!((c2[2].r, c2[2].g, c2[2].b), (65535, 65535, 65535));
        assert_eq!((c2[3].r, c2[3].g, c2[3].b), (65535, 0, 0));
        assert!(!is_lit(&c2[4]));

        // Leaving LaserOn must clear the delay line to black.
        let mut c3 = vec![white(0.0, 0.0); 5];
        filter.apply(&mut c3, 25_000);
        shared.set_output_state(OutputState::Disarmed);
        let mut dark = vec![LaserPoint::blanked(0.0, 0.0); 4];
        filter.apply(&mut dark, 25_000);
        shared.set_output_state(OutputState::LaserOn);
        let mut after_disarm = vec![LaserPoint::blanked(0.0, 0.0); 6];
        filter.apply(&mut after_disarm, 25_000);
        assert!(
            after_disarm.iter().all(|p| !is_lit(p)),
            "delay line must be cleared to black when leaving LaserOn"
        );

        // OutputFilter::reset() must also clear the delay line to black.
        let mut c4 = vec![white(0.0, 0.0); 5];
        filter.apply(&mut c4, 25_000);
        filter.reset(OutputResetReason::Disarm);
        let mut after_reset = vec![LaserPoint::blanked(0.0, 0.0); 6];
        filter.apply(&mut after_reset, 25_000);
        assert!(
            after_reset.iter().all(|p| !is_lit(p)),
            "delay line must be cleared to black in reset()"
        );
    }

    /// T139: two spots further apart than the dwell radius, one lit sample each in turn.
    fn two_spots(n: usize) -> Vec<LaserPoint> {
        (0..n)
            .map(|i| if i % 2 == 0 { white(-0.2, 0.1) } else { white(0.2, 0.1) })
            .collect()
    }

    /// The 10 ms default dwell limit at 25 kpps, in lit samples.
    const HOT_LIMIT: usize = 250;

    #[test]
    fn hotspot_state_carries_across_chunks_and_clears_on_reset_and_leaving_laser_on() {
        let shared = show_shared();
        let input = two_spots(1_000);
        let mut big = input.clone();
        SafetyFilter::new(shared.clone()).apply(&mut big, 25_000);
        // One sample per chunk gives exactly the same output as one chunk.
        let mut filter = SafetyFilter::new(shared.clone());
        let small: Vec<LaserPoint> = input
            .iter()
            .map(|p| {
                let mut c = [*p];
                filter.apply(&mut c, 25_000);
                c[0]
            })
            .collect();
        assert_eq!(big, small);
        assert_eq!(lit_count(&big), HOT_LIMIT);
        // The next chunk is still dark: the run carries over.
        let mut more = two_spots(100);
        filter.apply(&mut more, 25_000);
        assert_eq!(lit_count(&more), 0);
        // reset() starts a fresh run.
        filter.reset(OutputResetReason::Disarm);
        let mut again = two_spots(1_000);
        filter.apply(&mut again, 25_000);
        assert_eq!(lit_count(&again), HOT_LIMIT);
        // So does leaving LaserOn.
        shared.set_output_state(OutputState::Armed);
        let mut dark = two_spots(10);
        filter.apply(&mut dark, 25_000);
        shared.set_output_state(OutputState::LaserOn);
        let mut again = two_spots(1_000);
        filter.apply(&mut again, 25_000);
        assert_eq!(lit_count(&again), HOT_LIMIT);
        // Turning the dwell guard off turns the hot-spot guard off too.
        shared.set_config(SafetyConfig { dwell_guard_enabled: false, ..shared.config() });
        let mut off = two_spots(1_000);
        filter.apply(&mut off, 25_000);
        assert_eq!(lit_count(&off), 1_000);
    }

    #[test]
    fn hotspot_guard_only_blanks_and_never_moves_or_brightens() {
        let cfg = SafetyConfig {
            brightness_cap: 0.4,
            flip_x: true,
            scale_x: 0.8,
            offset_y: 0.05,
            ..SafetyConfig::default()
        };
        let on = SharedSafety::new(cfg.clone());
        on.set_output_state(OutputState::LaserOn);
        let off = SharedSafety::new(SafetyConfig { dwell_guard_enabled: false, ..cfg });
        off.set_output_state(OutputState::LaserOn);
        let spots = [(0.1, 0.1), (0.3, 0.1), (0.2, 0.3)];
        let input: Vec<LaserPoint> = (0..5_000)
            .map(|i| {
                let (x, y) = spots[i % 3];
                LaserPoint::new(x, y, 65535, 30000, 1000, 50000)
            })
            .collect();
        let (mut a, mut b) = (input.clone(), input);
        SafetyFilter::new(on).apply(&mut a, 25_000);
        SafetyFilter::new(off).apply(&mut b, 25_000);
        assert_eq!(lit_count(&b), 5_000);
        assert_eq!(lit_count(&a), HOT_LIMIT);
        for (x, y) in a.iter().zip(&b) {
            assert_eq!((x.x, x.y), (y.x, y.y), "a point moved");
            if is_lit(x) {
                assert_eq!(x, y, "a lit point changed");
            } else {
                assert_eq!((x.r, x.g, x.b, x.intensity), (0, 0, 0, 0));
            }
        }
    }

    #[test]
    fn hotspot_guard_also_runs_after_path_timing() {
        // Lit samples race round a circle; the blanks between them alternate
        // between two parked spots. A +1 blanking shift moves every lit
        // colour onto the parked spot after it: a two-spot hot spot that only
        // exists after the shift.
        let shared = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            path_timing: PathTiming { blanking_shift: 1, ..PathTiming::default() },
            ..SafetyConfig::default()
        });
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared.clone());
        let spots = [(-0.2, 0.1), (0.2, 0.1)];
        let input: Vec<LaserPoint> = (0..10_000)
            .map(|i| {
                if i % 2 == 0 {
                    let a = i as f32 * 0.05;
                    white(0.4 * a.cos(), 0.4 * a.sin())
                } else {
                    let (x, y) = spots[(i / 2) % 2];
                    LaserPoint::blanked(x, y)
                }
            })
            .collect();
        let mut out = Vec::new();
        for c in input.chunks(500) {
            let mut c = c.to_vec();
            filter.apply(&mut c, 25_000);
            out.extend(c);
        }
        let on_spots = out
            .iter()
            .filter(|p| is_lit(p) && spots.iter().any(|s| (p.x - s.0).abs() < 1e-6 && (p.y - s.1).abs() < 1e-6))
            .count();
        assert_eq!(on_spots, HOT_LIMIT, "lit samples on the two spots after the shift");
        assert_eq!(lit_count(&out), HOT_LIMIT);
    }

    #[test]
    fn one_spot_revisited_between_excursions_is_a_hot_spot() {
        // The single-anchor guard restarts whenever the beam leaves the spot,
        // so a spot relit after a blanked trip, or after a point clipped by
        // the keep-in zone, never trips it.
        let blank_trips: Vec<LaserPoint> = (0..4_000)
            .map(|i| if i % 4 == 0 { white(0.1, 0.1) } else { LaserPoint::blanked(0.4, -0.3) })
            .collect();
        let clipped_trips: Vec<LaserPoint> = (0..2_000)
            .map(|i| if i % 2 == 0 { white(0.1, 0.1) } else { white(0.9, 0.9) })
            .collect();
        for (name, input) in [("blanked", blank_trips), ("clipped", clipped_trips)] {
            let shared = show_shared();
            let mut pts = input;
            SafetyFilter::new(shared.clone()).apply(&mut pts, 25_000);
            assert_eq!(lit_count(&pts), HOT_LIMIT, "{name} excursions");
            assert_eq!(shared.telemetry().dwell_blanked_points as usize, 1_000 - HOT_LIMIT, "{name}");
        }
    }

    #[test]
    fn burn_cooldown_starts_a_fresh_hotspot_run_but_a_hatch_jump_does_not() {
        // Two 4000-sample bursts on two spots. Burn window at 0.25 units/s:
        // 1.5 x 0.04 / 0.25 = 240 ms = 6000 samples at 25 kpps.
        let burst = |gap: usize| {
            let mut v = two_spots(4_000);
            v.extend((0..gap).map(|_| LaserPoint::blanked(0.0, 0.0)));
            v.extend(two_spots(4_000));
            v
        };
        let run = |shared: &SharedSafety, input: Vec<LaserPoint>| {
            let mut filter = SafetyFilter::new(shared.clone());
            let mut pts = input;
            for c in pts.chunks_mut(1_000) {
                filter.apply(c, 25_000);
            }
            lit_count(&pts)
        };
        let burn = burn_shared();
        burn.set_burn_motion(Some(0.25));
        // A 1 s cooldown is longer than the window: each pass starts fresh.
        assert_eq!(run(&burn, burst(25_000)), 8_000);
        // An 8-sample blanked jump (as between hatch lines) is not.
        assert_eq!(run(&burn, burst(8)), 6_000);
        // Show never forgets on a gap, like the Show static-beam guard.
        assert_eq!(run(&show_shared(), burst(25_000)), HOT_LIMIT);
    }

    #[test]
    fn hotspot_constants_are_the_documented_choice() {
        assert_eq!(HOTSPOT_CELL_RADIUS, 0.005);
        assert!((HOTSPOT_CELL_RADIUS * 3.0 - SafetyConfig::default().dwell_radius).abs() < 1e-6);
        assert_eq!(HOTSPOT_MIN_CELLS, 4);
        assert!((HOTSPOT_BURN_SPAN - 0.04).abs() < 1e-6);
    }
}

