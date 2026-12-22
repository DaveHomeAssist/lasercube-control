//! v2.0 cue crossfades in the render path (T125).
//!
//! Blends an outgoing and incoming laser frame point-wise with progress
//! `alpha` in `[0.0, 1.0]`:
//! - Preserves blanking: blanked points never light up and blanked jumps are
//!   never dragged lit.
//! - Inserts blanked transit points (blank, dwell, relight) whenever consecutive
//!   lit points switch source (`OutOnly`, `InOnly`, `Both`) or jump further than
//!   the larger of the two cues' own largest lit-to-lit steps.
//! - Brightness ceiling: no lit point is ever brighter than `max(outgoing, incoming)`
//!   in any channel or intensity.
//! - Fade into Blank darkens monotonically from 1.0 down to 0.0.
//! - Runs BEFORE `SafetyFilter::apply`, so keep-in zone, keep-out masks,
//!   master dimmer, DMX/MIDI/audio gains, and dwell guard always apply to the
//!   blended frame.

use crate::clip::Clip;
use crate::effects::EffectLayer;
use crate::patterns::PatternKind;
use laser_dac::LaserPoint;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Maximum allowed crossfade duration (10 seconds).
pub const MAX_CROSSFADE_MS: u32 = 10_000;

#[derive(Clone, Debug)]
pub struct ActiveCrossfade {
    pub from_pattern: PatternKind,
    /// T131: the outgoing cue's effect layers, so the outgoing frame keeps its
    /// look while it fades (empty when it had none).
    pub from_effects: Vec<EffectLayer>,
    /// T199: the outgoing cue's media and when it started, so it keeps playing
    /// while it fades.
    pub from_media: Option<(Arc<Clip>, Instant)>,
    pub started_at: Instant,
    pub duration: Duration,
}

impl ActiveCrossfade {
    pub fn new(from_pattern: PatternKind, fade_ms: u32) -> Option<Self> {
        let clamped = fade_ms.min(MAX_CROSSFADE_MS);
        if clamped == 0 {
            return None;
        }
        Some(Self {
            from_pattern,
            from_effects: Vec::new(),
            from_media: None,
            started_at: Instant::now(),
            duration: Duration::from_millis(clamped as u64),
        })
    }

    /// The same fade, drawing the outgoing frame with `effects` (T131).
    pub fn with_effects(mut self, effects: Vec<EffectLayer>) -> Self {
        self.from_effects = effects;
        self
    }

    /// The same fade, with the outgoing frame drawn from `media` (T199).
    pub fn with_media(mut self, media: Option<(Arc<Clip>, Instant)>) -> Self {
        self.from_media = media;
        self
    }

    /// Progress in `[0.0, 1.0]` at `now`. Returns `None` once complete (`>= 1.0`).
    pub fn alpha_at(&self, now: Instant) -> Option<f32> {
        let dur_s = self.duration.as_secs_f32();
        if dur_s <= 0.0 {
            return None;
        }
        let elapsed_s = now.saturating_duration_since(self.started_at).as_secs_f32();
        let a = elapsed_s / dur_s;
        if a >= 1.0 {
            None
        } else {
            Some(a.clamp(0.0, 1.0))
        }
    }
}

#[inline]
fn is_lit(p: &LaserPoint) -> bool {
    p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0)
}

/// Largest Euclidean distance between any two consecutive lit points in `pts`.
pub fn max_lit_step(pts: &[LaserPoint]) -> f32 {
    let mut best = 0.0_f32;
    let mut prev: Option<(f32, f32)> = None;
    for p in pts {
        if is_lit(p) {
            if let Some((px, py)) = prev {
                let d = (p.x - px).hypot(p.y - py);
                if d.is_finite() && d > best {
                    best = d;
                }
            }
            prev = Some((p.x, p.y));
        } else {
            prev = None;
        }
    }
    best
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    (a * (1.0 - t) + b * t).clamp(-1.0, 1.0)
}

#[inline]
fn lerp_u16_floor(a: u16, b: u16, t: f32) -> u16 {
    let hi = a.max(b);
    let v = (a as f32 * (1.0 - t) + b as f32 * t).floor() as u16;
    v.min(hi)
}

#[inline]
fn scale_point_intensity(p: &LaserPoint, factor: f32) -> LaserPoint {
    if !is_lit(p) {
        return LaserPoint::blanked(p.x, p.y);
    }
    let f = if factor.is_finite() {
        factor.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let intensity = ((p.intensity as f32) * f).floor() as u16;
    if intensity == 0 {
        LaserPoint::blanked(p.x, p.y)
    } else {
        LaserPoint::new(p.x, p.y, p.r, p.g, p.b, intensity.min(p.intensity))
    }
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum PointSource {
    OutOnly,
    InOnly,
    Both,
}

/// Point-wise laser-safe crossfade from `outgoing` (`alpha = 0.0`) to `incoming` (`alpha = 1.0`).
/// Inserts blanked transit points (blank, dwell, relight) whenever consecutive
/// lit points switch source or jump further than `max(max_lit_step(outgoing), max_lit_step(incoming))`.
pub fn blend_frames(outgoing: &[LaserPoint], incoming: &[LaserPoint], alpha: f32) -> Vec<LaserPoint> {
    let t = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        1.0
    };
    if t <= 0.0 {
        return outgoing.to_vec();
    }
    if t >= 1.0 {
        return incoming.to_vec();
    }

    let out_blank = outgoing.is_empty() || outgoing.iter().all(|p| !is_lit(p));
    let in_blank = incoming.is_empty() || incoming.iter().all(|p| !is_lit(p));

    if out_blank && in_blank {
        return vec![LaserPoint::blanked(0.0, 0.0)];
    }
    if in_blank {
        // Fade into Blank: preserve outgoing geometry/blanking and monotonically darken.
        return outgoing
            .iter()
            .map(|p| scale_point_intensity(p, 1.0 - t))
            .collect();
    }
    if out_blank {
        // Fade from Blank: preserve incoming geometry/blanking and monotonically brighten up to incoming.
        return incoming
            .iter()
            .map(|p| scale_point_intensity(p, t))
            .collect();
    }

    let max_step = max_lit_step(outgoing).max(max_lit_step(incoming));
    let len = outgoing.len().max(incoming.len());
    let mut out = Vec::with_capacity(len + 16);
    let mut prev_lit: Option<(f32, f32, PointSource)> = None;

    let push_lit = |out: &mut Vec<LaserPoint>,
                    prev_lit: &mut Option<(f32, f32, PointSource)>,
                    pt: LaserPoint,
                    src: PointSource| {
        if !is_lit(&pt) {
            out.push(LaserPoint::blanked(pt.x, pt.y));
            *prev_lit = None;
            return;
        }
        if let Some((px, py, prev_src)) = *prev_lit {
            let step = (pt.x - px).hypot(pt.y - py);
            if prev_src != src || step > max_step + 1e-5 {
                // Blank at previous position, dwell/transit blanked at target, then relight.
                out.push(LaserPoint::blanked(px, py));
                out.push(LaserPoint::blanked(pt.x, pt.y));
                out.push(LaserPoint::blanked(pt.x, pt.y));
            }
        }
        out.push(pt);
        *prev_lit = Some((pt.x, pt.y, src));
    };

    for i in 0..len {
        let a = &outgoing[i * outgoing.len() / len];
        let b = &incoming[i * incoming.len() / len];
        let a_lit = is_lit(a);
        let b_lit = is_lit(b);
        match (a_lit, b_lit) {
            (false, false) => {
                out.push(LaserPoint::blanked(
                    lerp_f32(a.x, b.x, t),
                    lerp_f32(a.y, b.y, t),
                ));
                prev_lit = None;
            }
            (true, false) => {
                push_lit(&mut out, &mut prev_lit, scale_point_intensity(a, 1.0 - t), PointSource::OutOnly);
            }
            (false, true) => {
                push_lit(&mut out, &mut prev_lit, scale_point_intensity(b, t), PointSource::InOnly);
            }
            (true, true) => {
                let intensity = lerp_u16_floor(a.intensity, b.intensity, t);
                if intensity == 0 {
                    out.push(LaserPoint::blanked(
                        lerp_f32(a.x, b.x, t),
                        lerp_f32(a.y, b.y, t),
                    ));
                    prev_lit = None;
                } else {
                    let pt = LaserPoint::new(
                        lerp_f32(a.x, b.x, t),
                        lerp_f32(a.y, b.y, t),
                        lerp_u16_floor(a.r, b.r, t),
                        lerp_u16_floor(a.g, b.g, t),
                        lerp_u16_floor(a.b, b.b, t),
                        intensity,
                    );
                    push_lit(&mut out, &mut prev_lit, pt, PointSource::Both);
                }
            }
        }
    }
    out
}
