//! v2.0 per-cue effect layers in the render path (T131).
//!
//! A cue pad carries an ordered stack of effect layers (rotate, scale, mirror,
//! wave, colour cycle), each with its own speed. The stack is applied to the
//! cue's frame in order, after the frame is generated and BEFORE the crossfade
//! blend and `SafetyFilter::apply`, so keep-in, keep-out (segment aware),
//! dwell guard, master dimmer and every gain still apply to the result.
//!
//! Safety boundary (the same rules as `modulation::apply_scene_geometry`):
//! - Geometry layers (rotate, scale, wave) only move points. Every coordinate
//!   is clamped to `-1..=1` and the colour fields are never touched, so a
//!   blanked point stays blanked.
//! - Mirror adds a reflected copy of the path. The two halves are joined by
//!   blanked transit points (blank, travel, dwell) in both directions, the
//!   frame wrap included, so no lit line is drawn across the field. A mirror
//!   that would take the frame past [`MAX_EFFECT_POINTS`] is skipped, which
//!   keeps a 25 kpps frame at or above the 20 Hz flicker floor.
//! - Colour cycle only moves lit points through the colours already present
//!   in the frame, scaled down uniformly so that at every point no channel
//!   exceeds the point's own brightest channel AND the channel sum (total
//!   optical power) does not exceed the point's own sum: a red point taking
//!   white comes out a third-brightness white. Intensity is never changed.
//!   No layer raises brightness, per point or per frame.
//! - The stack is empty by default, and an empty stack returns the frame
//!   unchanged, byte for byte.
//!
//! T282, the effect rack: a pad holds [`EffectUnit`]s, a layer plus what the
//! rack needs. A unit can be off and keep its settings. Its runtime `phase`
//! keeps the picture where it is when its speed changes ([`carry_phases`]).

use crate::safety::is_lit;
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::f32::consts::TAU;

/// Most layers one cue may carry.
pub const MAX_EFFECT_LAYERS: usize = 8;
/// A mirror is skipped when the doubled frame would exceed this many points
/// (25 kpps / 1250 points = 20 Hz, the flicker warning floor).
pub const MAX_EFFECT_POINTS: usize = 1250;
/// Fastest per-layer speed, in cycles per second (either direction).
pub const MAX_SPEED: f32 = 10.0;
/// Scale layer bounds (the same 1.25 ceiling as the audio scale pulse).
pub const SCALE_MIN: f32 = 0.25;
pub const SCALE_MAX: f32 = 1.25;
/// Wave layer bounds: displacement in normalized units, cycles across the field.
pub const WAVE_MAX_AMPLITUDE: f32 = 0.25;
pub const WAVE_MAX_FREQUENCY: f32 = 8.0;
/// Interpolated blanked points per mirror transit (as `patterns::blank_jump`).
const TRANSIT_STEPS: usize = 6;
/// Points one transit adds: blank at the start, the travel steps, two dwells.
pub const TRANSIT_POINTS: usize = TRANSIT_STEPS + 3;

/// Which coordinate a mirror layer flips for its copy of the path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MirrorAxis {
    /// Copy with X flipped: a left/right mirror (as `flip_x`).
    #[default]
    X,
    /// Copy with Y flipped: a top/bottom mirror (as `flip_y`).
    Y,
    /// Copy with both flipped: a 180 degree point reflection.
    Xy,
}

/// One effect layer. JSON: `{"kind": "rotate", "speed": 0.25}`; omitted
/// fields take the defaults below. Speeds are cycles per second.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EffectLayer {
    /// Spin around the centre, `speed` turns per second (negative = clockwise).
    Rotate {
        #[serde(default = "default_rotate_speed")]
        speed: f32,
    },
    /// Breathe between `max` and `min` size, `speed` pulses per second.
    Scale {
        #[serde(default = "default_scale_min")]
        min: f32,
        #[serde(default = "default_scale_max")]
        max: f32,
        #[serde(default = "default_speed")]
        speed: f32,
    },
    /// Add a mirrored copy of the path (no speed: it is static).
    Mirror {
        #[serde(default)]
        axis: MirrorAxis,
    },
    /// Vertical sine displacement along X: `frequency` cycles across the
    /// field, travelling at `speed` cycles per second.
    Wave {
        #[serde(default = "default_wave_amplitude")]
        amplitude: f32,
        #[serde(default = "default_wave_frequency")]
        frequency: f32,
        #[serde(default = "default_speed")]
        speed: f32,
    },
    /// Rotate lit points through the frame's own colours, `speed` full trips
    /// round the palette per second.
    #[serde(alias = "color_cycle")]
    ColourCycle {
        #[serde(default = "default_speed")]
        speed: f32,
    },
}

fn default_rotate_speed() -> f32 {
    0.25
}
fn default_speed() -> f32 {
    0.5
}
fn default_scale_min() -> f32 {
    0.6
}
fn default_scale_max() -> f32 {
    1.0
}
fn default_wave_amplitude() -> f32 {
    0.05
}
fn default_wave_frequency() -> f32 {
    2.0
}

#[inline]
fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

#[inline]
fn clamp_speed(s: f32) -> f32 {
    finite_or(s, 0.0).clamp(-MAX_SPEED, MAX_SPEED)
}

#[inline]
fn clamp_unit(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

impl EffectLayer {
    /// Every parameter clamped to its safe range (non-finite values fall back
    /// to neutral). Called on every edit, every show load and every frame.
    pub fn sanitized(self) -> EffectLayer {
        match self {
            EffectLayer::Rotate { speed } => EffectLayer::Rotate { speed: clamp_speed(speed) },
            EffectLayer::Scale { min, max, speed } => {
                let a = finite_or(min, 1.0).clamp(SCALE_MIN, SCALE_MAX);
                let b = finite_or(max, 1.0).clamp(SCALE_MIN, SCALE_MAX);
                EffectLayer::Scale {
                    min: a.min(b),
                    max: a.max(b),
                    speed: clamp_speed(speed),
                }
            }
            EffectLayer::Mirror { axis } => EffectLayer::Mirror { axis },
            EffectLayer::Wave {
                amplitude,
                frequency,
                speed,
            } => EffectLayer::Wave {
                amplitude: finite_or(amplitude, 0.0).clamp(0.0, WAVE_MAX_AMPLITUDE),
                frequency: finite_or(frequency, 0.0).clamp(0.0, WAVE_MAX_FREQUENCY),
                speed: clamp_speed(speed),
            },
            EffectLayer::ColourCycle { speed } => EffectLayer::ColourCycle { speed: clamp_speed(speed) },
        }
    }

    /// Short name for event log lines.
    pub fn label(&self) -> &'static str {
        match self {
            EffectLayer::Rotate { .. } => "rotate",
            EffectLayer::Scale { .. } => "scale",
            EffectLayer::Mirror { axis: MirrorAxis::X } => "mirror x",
            EffectLayer::Mirror { axis: MirrorAxis::Y } => "mirror y",
            EffectLayer::Mirror { axis: MirrorAxis::Xy } => "mirror xy",
            EffectLayer::Wave { .. } => "wave",
            EffectLayer::ColourCycle { .. } => "color cycle",
        }
    }
}

fn yes() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}

/// One unit of a cue's effect rack (T282). JSON: the layer's own fields, plus
/// `"on": false` while it is switched off. A build from before T282 ignores
/// `on` and `key`, so it draws an off unit as on.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct EffectUnit {
    #[serde(flatten)]
    pub layer: EffectLayer,
    /// Off: the layer is skipped and keeps its settings.
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub on: bool,
    /// The page's name for this unit, so an edit that moves or removes one does
    /// not restart its neighbors. Not written to show files.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<u32>,
    /// Runtime only: cycles added to `speed * time`, `0.0..1.0`. Never saved.
    #[serde(skip)]
    pub phase: f64,
}

impl From<EffectLayer> for EffectUnit {
    fn from(layer: EffectLayer) -> Self {
        Self { layer, on: true, key: None, phase: 0.0 }
    }
}

impl EffectLayer {
    /// Cycles per second (0 for a mirror, which does not move).
    pub fn speed(&self) -> f32 {
        match *self {
            EffectLayer::Rotate { speed }
            | EffectLayer::Scale { speed, .. }
            | EffectLayer::Wave { speed, .. }
            | EffectLayer::ColourCycle { speed } => speed,
            EffectLayer::Mirror { .. } => 0.0,
        }
    }

    fn same_kind(&self, other: &EffectLayer) -> bool {
        std::mem::discriminant(self) == std::mem::discriminant(other)
    }
}

/// Give an edited stack the positions the old one has reached at engine time
/// `t_s`, so changing a speed never makes the picture jump and moving, adding
/// or removing a unit leaves the others where they are.
///
/// A unit is the same one when its `key` matches. Without a key on either side
/// it is an identical layer (its own place first), then the same place and
/// kind. Anything else is new and starts at the engine clock.
pub fn carry_phases(old: &[EffectUnit], new: &mut [EffectUnit], t_s: f64) {
    let t_s = if t_s.is_finite() { t_s.max(0.0) } else { 0.0 };
    let mut from: Vec<Option<usize>> = vec![None; new.len()];
    let mut used = vec![false; old.len()];
    type Same = fn(usize, &EffectUnit, usize, &EffectUnit) -> bool;
    let rules: [Same; 4] = [
        |_, o, _, n| o.key.is_some() && o.key == n.key,
        |i, o, j, n| i == j && o.layer == n.layer,
        |_, o, _, n| o.layer == n.layer,
        |i, o, j, n| i == j && o.layer.same_kind(&n.layer),
    ];
    for (rule, same) in rules.iter().enumerate() {
        for j in 0..new.len() {
            if from[j].is_some() {
                continue;
            }
            // Two keyed units with different keys are different units.
            let hit = (0..old.len()).find(|&i| {
                !used[i]
                    && old[i].layer.same_kind(&new[j].layer)
                    && (rule == 0 || old[i].key.is_none() || new[j].key.is_none())
                    && same(i, &old[i], j, &new[j])
            });
            if let Some(i) = hit {
                used[i] = true;
                from[j] = Some(i);
            }
        }
    }
    for (n, i) in new.iter_mut().zip(from) {
        let Some(o) = i.map(|i| &old[i]) else {
            n.phase = 0.0;
            continue;
        };
        let (was, now) = (o.layer.sanitized().speed(), n.layer.sanitized().speed());
        n.phase = if was == now { o.phase } else { (o.phase + (was as f64 - now as f64) * t_s).rem_euclid(1.0) };
        if !n.phase.is_finite() {
            n.phase = 0.0;
        }
    }
}

/// Check a whole stack: at most [`MAX_EFFECT_LAYERS`] (units that are off
/// count), every layer clamped.
pub fn sanitize_stack<L: Into<EffectUnit>>(layers: Vec<L>) -> Result<Vec<EffectUnit>, String> {
    if layers.len() > MAX_EFFECT_LAYERS {
        return Err(format!(
            "{} effect layers (a cue takes at most {MAX_EFFECT_LAYERS})",
            layers.len()
        ));
    }
    Ok(layers
        .into_iter()
        .map(|l| {
            let u: EffectUnit = l.into();
            EffectUnit { layer: u.layer.sanitized(), ..u }
        })
        .collect())
}

/// "rotate, mirror x (off)" (or "none") for the event log.
pub fn summary(layers: &[EffectUnit]) -> String {
    if layers.is_empty() {
        return "none".into();
    }
    layers
        .iter()
        .map(|u| format!("{}{}", u.layer.label(), if u.on { "" } else { " (off)" }))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Fraction of a cycle `speed * t + phase` has reached, in `0.0..1.0`. Worked in
/// f64 so a long-running engine clock does not lose the fractional part.
#[inline]
fn cycles(speed: f32, t_s: f64, phase: f64) -> f32 {
    let c = (speed as f64 * t_s + phase).rem_euclid(1.0);
    if c.is_finite() {
        c as f32
    } else {
        0.0
    }
}

/// Apply a cue's layer stack to its frame at engine time `t_s` (seconds).
/// An empty stack returns `pts` untouched, and so does one with every unit off.
pub fn apply_effects<L: Copy + Into<EffectUnit>>(pts: Vec<LaserPoint>, layers: &[L], t_s: f64) -> Vec<LaserPoint> {
    apply_effects_noting(pts, layers, t_s, |_| {})
}

/// [`apply_effects`], calling `skipped` with the place of each mirror that was
/// not drawn because the frame would pass [`MAX_EFFECT_POINTS`].
pub fn apply_effects_noting<L: Copy + Into<EffectUnit>>(
    mut pts: Vec<LaserPoint>,
    layers: &[L],
    t_s: f64,
    mut skipped: impl FnMut(usize),
) -> Vec<LaserPoint> {
    if layers.is_empty() || pts.is_empty() {
        return pts;
    }
    let t_s = if t_s.is_finite() { t_s.max(0.0) } else { 0.0 };
    for (place, unit) in layers.iter().take(MAX_EFFECT_LAYERS).enumerate() {
        let unit: EffectUnit = (*unit).into();
        if !unit.on {
            continue;
        }
        let at = |speed: f32| cycles(speed, t_s, unit.phase);
        match unit.layer.sanitized() {
            EffectLayer::Rotate { speed } => rotate(&mut pts, TAU * at(speed)),
            EffectLayer::Scale { min, max, speed } => {
                // Starts at full `max` size and dips to `min` once per cycle.
                let dip = 0.5 * (1.0 - (TAU * at(speed)).cos());
                scale(&mut pts, max - (max - min) * dip);
            }
            EffectLayer::Mirror { axis } => {
                if mirror_fits(&pts) {
                    pts = mirror(pts, axis);
                } else {
                    skipped(place);
                }
            }
            EffectLayer::Wave {
                amplitude,
                frequency,
                speed,
            } => wave(&mut pts, amplitude, frequency, at(speed)),
            EffectLayer::ColourCycle { speed } => colour_cycle(&mut pts, at(speed)),
        }
    }
    pts
}

/// False when a mirrored copy would take the frame past [`MAX_EFFECT_POINTS`].
fn mirror_fits(pts: &[LaserPoint]) -> bool {
    2 * pts.len() + 2 * TRANSIT_POINTS <= MAX_EFFECT_POINTS || !pts.iter().any(is_lit)
}

fn rotate(pts: &mut [LaserPoint], angle: f32) {
    if angle == 0.0 {
        return;
    }
    let (s, c) = angle.sin_cos();
    for p in pts.iter_mut() {
        let (x, y) = (p.x, p.y);
        p.x = clamp_unit(x * c - y * s);
        p.y = clamp_unit(x * s + y * c);
    }
}

fn scale(pts: &mut [LaserPoint], factor: f32) {
    if (factor - 1.0).abs() < 1e-6 {
        return;
    }
    for p in pts.iter_mut() {
        p.x = clamp_unit(p.x * factor);
        p.y = clamp_unit(p.y * factor);
    }
}

fn wave(pts: &mut [LaserPoint], amplitude: f32, frequency: f32, phase: f32) {
    if amplitude <= 0.0 {
        return;
    }
    for p in pts.iter_mut() {
        let d = amplitude * (TAU * (frequency * (p.x + 1.0) * 0.5 + phase)).sin();
        p.y = clamp_unit(p.y + d);
    }
}

/// Blank at `from`, travel blanked to `to`, dwell blanked at `to`: the next
/// point may relight there without drawing a line from `from`.
fn push_transit(out: &mut Vec<LaserPoint>, from: (f32, f32), to: (f32, f32)) {
    out.push(LaserPoint::blanked(from.0, from.1));
    for i in 1..=TRANSIT_STEPS {
        let t = i as f32 / TRANSIT_STEPS as f32;
        out.push(LaserPoint::blanked(
            from.0 + (to.0 - from.0) * t,
            from.1 + (to.1 - from.1) * t,
        ));
    }
    out.push(LaserPoint::blanked(to.0, to.1));
    out.push(LaserPoint::blanked(to.0, to.1));
}

/// The path, a blanked transit, the mirrored path, and a blanked transit back
/// to the start so the frame wrap is never a lit jump either.
fn mirror(pts: Vec<LaserPoint>, axis: MirrorAxis) -> Vec<LaserPoint> {
    if !pts.iter().any(is_lit) {
        return pts;
    }
    let n = pts.len();
    let total = 2 * n + 2 * TRANSIT_POINTS;
    let (fx, fy) = match axis {
        MirrorAxis::X => (-1.0, 1.0),
        MirrorAxis::Y => (1.0, -1.0),
        MirrorAxis::Xy => (-1.0, -1.0),
    };
    let flip = |p: &LaserPoint| LaserPoint {
        x: clamp_unit(p.x * fx),
        y: clamp_unit(p.y * fy),
        ..*p
    };
    let (first, last) = (pts[0], pts[n - 1]);
    let (m_first, m_last) = (flip(&first), flip(&last));
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&pts);
    push_transit(&mut out, (last.x, last.y), (m_first.x, m_first.y));
    out.extend(pts.iter().map(flip));
    push_transit(&mut out, (m_last.x, m_last.y), (first.x, first.y));
    out
}

/// Move every lit point `phase` of the way round the frame's own palette
/// (distinct lit colours in order of first appearance). The new colour is
/// scaled down uniformly by `min(1, own max / new max, own sum / new sum)`, so
/// neither its brightest channel nor its r+g+b total exceeds the point's own.
/// Intensity and blanked points are left alone. A point whose new colour
/// would round to black keeps its own colour (dimming to dark is not a cycle).
fn colour_cycle(pts: &mut [LaserPoint], phase: f32) {
    let mut palette: Vec<(u16, u16, u16)> = Vec::new();
    let mut index: HashMap<(u16, u16, u16), usize> = HashMap::new();
    for p in pts.iter().filter(|p| is_lit(p)) {
        index.entry((p.r, p.g, p.b)).or_insert_with(|| {
            palette.push((p.r, p.g, p.b));
            palette.len() - 1
        });
    }
    let len = palette.len();
    if len < 2 {
        return;
    }
    let shift = ((phase * len as f32) as usize) % len;
    if shift == 0 {
        return;
    }
    for p in pts.iter_mut().filter(|p| is_lit(p)) {
        let Some(&i) = index.get(&(p.r, p.g, p.b)) else { continue };
        let (r, g, b) = palette[(i + shift) % len];
        let own_max = p.r.max(p.g).max(p.b) as u64;
        let own_sum = p.r as u64 + p.g as u64 + p.b as u64;
        let new_max = r.max(g).max(b) as u64;
        let new_sum = r as u64 + g as u64 + b as u64;
        // Uniform scale num/den = min(1, own_max/new_max, own_sum/new_sum);
        // flooring each channel keeps both the max and the sum at or under.
        let (mut num, mut den) = (1u64, 1u64);
        if own_max * den < new_max * num {
            (num, den) = (own_max, new_max);
        }
        if own_sum * den < new_sum * num {
            (num, den) = (own_sum, new_sum);
        }
        let fit = |v: u16| (v as u64 * num / den) as u16;
        let (nr, ng, nb) = (fit(r), fit(g), fit(b));
        if nr == 0 && ng == 0 && nb == 0 {
            continue;
        }
        p.r = nr;
        p.g = ng;
        p.b = nb;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lit(x: f32, y: f32, r: u16, g: u16, b: u16) -> LaserPoint {
        LaserPoint::new(x, y, r, g, b, 65535)
    }

    #[test]
    fn an_empty_stack_is_byte_identical() {
        let pts = vec![lit(0.1, 0.2, 1, 2, 3), LaserPoint::blanked(0.5, 0.5)];
        assert_eq!(apply_effects(pts.clone(), &[] as &[EffectUnit], 12.3), pts);
    }

    #[test]
    fn json_shape_defaults_and_aliases() {
        let v: Vec<EffectLayer> = serde_json::from_str(
            r#"[{"kind":"rotate"},{"kind":"mirror","axis":"y"},{"kind":"color_cycle","speed":1.5},
                {"kind":"scale","min":2.0,"max":0.1},{"kind":"wave","amplitude":9,"frequency":-1}]"#,
        )
        .unwrap();
        let v = sanitize_stack(v).unwrap();
        assert_eq!(v[0].layer, EffectLayer::Rotate { speed: 0.25 });
        assert_eq!(v[1].layer, EffectLayer::Mirror { axis: MirrorAxis::Y });
        assert_eq!(v[2].layer, EffectLayer::ColourCycle { speed: 1.5 });
        assert_eq!(v[3].layer, EffectLayer::Scale { min: SCALE_MIN, max: SCALE_MAX, speed: 0.5 });
        assert_eq!(
            v[4].layer,
            EffectLayer::Wave { amplitude: WAVE_MAX_AMPLITUDE, frequency: 0.0, speed: 0.5 }
        );
        let out = serde_json::to_value(EffectLayer::ColourCycle { speed: 1.0 }).unwrap();
        assert_eq!(out, serde_json::json!({ "kind": "colour_cycle", "speed": 1.0 }));
        assert!(serde_json::from_str::<EffectLayer>(r#"{"kind":"strobe"}"#).is_err());
        assert!(sanitize_stack(vec![EffectLayer::Rotate { speed: 1.0 }; MAX_EFFECT_LAYERS + 1]).is_err());
        assert_eq!(
            EffectLayer::Rotate { speed: f32::NAN }.sanitized(),
            EffectLayer::Rotate { speed: 0.0 }
        );
    }

    /// A lit ring, close enough together that no step hides a jump.
    fn ring(n: usize) -> Vec<LaserPoint> {
        (0..n)
            .map(|i| {
                let a = TAU * i as f32 / n as f32;
                let c = if i % 2 == 0 { (65535, 0, 0) } else { (0, 30000, 0) };
                lit(0.6 * a.cos(), 0.6 * a.sin(), c.0, c.1, c.2)
            })
            .collect()
    }

    fn farthest(a: &[LaserPoint], b: &[LaserPoint]) -> f32 {
        assert_eq!(a.len(), b.len());
        a.iter().zip(b).map(|(p, q)| (p.x - q.x).hypot(p.y - q.y)).fold(0.0, f32::max)
    }

    #[test]
    fn t282_a_speed_sweep_never_jumps_at_5_seconds_or_10_hours() {
        // One frame at 60 Hz between edits. A point at radius r turns at most
        // 2 pi * |speed| * r a second; pulse and wave move less than that.
        let dt = 1.0 / 60.0;
        let kinds: [fn(f32) -> EffectLayer; 3] = [
            |speed| EffectLayer::Rotate { speed },
            |speed| EffectLayer::Scale { min: 0.3, max: 1.2, speed },
            |speed| EffectLayer::Wave { amplitude: 0.25, frequency: 3.0, speed },
        ];
        for start in [5.0, 36_000.0] {
            for kind in kinds {
                let mut rack = sanitize_stack(vec![kind(-MAX_SPEED)]).unwrap();
                let mut t = start;
                let mut last = apply_effects(ring(200), &rack, t);
                for step in 1..=400 {
                    let speed = -MAX_SPEED + 2.0 * MAX_SPEED * step as f32 / 400.0;
                    let mut next = sanitize_stack(vec![kind(speed)]).unwrap();
                    let top = speed.abs().max(rack[0].layer.speed().abs());
                    t += dt;
                    // The edit lands between two frames.
                    carry_phases(&rack, &mut next, t);
                    let same = apply_effects(ring(200), &rack, t);
                    let now = apply_effects(ring(200), &next, t);
                    assert!(farthest(&same, &now) < 1e-4, "{:?} jumped at {t}", next[0].layer);
                    let bound = TAU * top * 0.6 * dt as f32 + 1e-3;
                    assert!(farthest(&last, &now) <= bound, "{:?} at {t}: {} > {bound}", next[0].layer, farthest(&last, &now));
                    (rack, last) = (next, now);
                }
            }
        }
    }

    #[test]
    fn t282_color_cycle_keeps_its_place_through_a_speed_change() {
        let old = sanitize_stack(vec![EffectLayer::ColourCycle { speed: 0.5 }]).unwrap();
        let t = 36_000.7;
        let mut new = sanitize_stack(vec![EffectLayer::ColourCycle { speed: 0.51 }]).unwrap();
        carry_phases(&old, &mut new, t);
        assert_eq!(apply_effects(ring(40), &old, t), apply_effects(ring(40), &new, t));
    }

    #[test]
    fn t282_moving_or_removing_a_unit_leaves_the_others_where_they_were() {
        let t = 7_200.3;
        let unit = |layer: EffectLayer, key: Option<u32>, phase: f64| EffectUnit { layer, on: true, key, phase };
        let (a, b, c) = (
            EffectLayer::Rotate { speed: 0.3 },
            EffectLayer::Rotate { speed: 0.7 },
            EffectLayer::Wave { amplitude: 0.1, frequency: 2.0, speed: 0.4 },
        );
        for keys in [[Some(1), Some(2), Some(3)], [None, None, None]] {
            let old = [unit(a, keys[0], 0.11), unit(b, keys[1], 0.22), unit(c, keys[2], 0.33)];
            // Reordered, with one gone.
            let mut new = vec![unit(c, keys[2], 0.0), unit(b, keys[1], 0.0)];
            carry_phases(&old, &mut new, t);
            assert_eq!((new[0].phase, new[1].phase), (0.33, 0.22), "{keys:?}");
            // A new unit in front starts fresh and moves nothing.
            let mut new = vec![unit(EffectLayer::Scale { min: 0.5, max: 1.0, speed: 1.0 }, Some(9), 0.5)];
            new.extend([unit(a, keys[0], 0.0), unit(b, keys[1], 0.0), unit(c, keys[2], 0.0)]);
            carry_phases(&old, &mut new, t);
            let phases: Vec<f64> = new.iter().map(|u| u.phase).collect();
            assert_eq!(phases, [0.0, 0.11, 0.22, 0.33], "{keys:?}");
        }
        // Moved and turned in one edit: the key still finds it.
        let old = [unit(a, Some(1), 0.11), unit(b, Some(2), 0.22)];
        let faster = EffectLayer::Rotate { speed: 0.9 };
        let mut new = vec![unit(b, Some(2), 0.0), unit(faster, Some(1), 0.0)];
        carry_phases(&old, &mut new, t);
        assert_eq!(new[0].phase, 0.22);
        assert!((cycles(0.9, t, new[1].phase) - cycles(0.3, t, 0.11)).abs() < 1e-4);
        // Removed and added again under another key: a new unit, not the old one.
        let mut new = vec![unit(a, Some(7), 0.0)];
        carry_phases(&old[..1], &mut new, t);
        assert_eq!(new[0].phase, 0.0);
    }

    #[test]
    fn t282_an_off_unit_draws_nothing_and_keeps_its_settings() {
        let spin: EffectUnit = EffectLayer::Rotate { speed: 0.3 }.into();
        let fold = EffectUnit { on: false, ..EffectLayer::Mirror { axis: MirrorAxis::Xy }.into() };
        assert_eq!(apply_effects(ring(20), &[fold], 3.0), ring(20));
        assert_eq!(apply_effects(ring(20), &[spin, fold], 3.0), apply_effects(ring(20), &[spin], 3.0));
        assert_eq!(summary(&[spin, fold]), "rotate, mirror xy (off)");
        // On is left out of the JSON, and so are the phase and a missing key.
        let on = serde_json::to_string(&EffectUnit { phase: 0.4, ..spin }).unwrap();
        assert_eq!(on, serde_json::to_string(&spin.layer).unwrap());
        let off = serde_json::to_value(fold).unwrap();
        assert_eq!(off, serde_json::json!({ "kind": "mirror", "axis": "xy", "on": false }));
        let back: EffectUnit = serde_json::from_value(off.clone()).unwrap();
        assert_eq!(back, fold);
        // What a build from before T282 reads: the same layer, on.
        assert_eq!(serde_json::from_value::<EffectLayer>(off).unwrap(), fold.layer);
    }

    #[test]
    fn t282_a_mirror_without_room_is_reported_and_clears_when_there_is() {
        let fold = EffectLayer::Mirror { axis: MirrorAxis::X };
        let run = |n: usize, stack: &[EffectUnit]| {
            let mut skipped = Vec::new();
            let len = apply_effects_noting(ring(n), stack, 1.0, |i| skipped.push(i)).len();
            (len, skipped)
        };
        let two: [EffectUnit; 2] = [fold.into(), fold.into()];
        assert_eq!(run(400, &two), (818, vec![1]));
        assert_eq!(run(200, &two).1, Vec::<usize>::new());
        assert_eq!(run(700, &two), (700, vec![0, 1]));
        let mut first_off = two;
        first_off[0].on = false;
        assert_eq!(run(400, &first_off), (818, vec![]));
    }

    #[test]
    fn t282_the_order_of_units_is_the_order_they_are_drawn() {
        let (spin, fold): (EffectUnit, EffectUnit) =
            (EffectLayer::Rotate { speed: 0.1 }.into(), EffectLayer::Mirror { axis: MirrorAxis::X }.into());
        let line = vec![lit(0.1, 0.1, 65535, 0, 0), lit(0.5, 0.1, 65535, 0, 0)];
        assert_ne!(apply_effects(line.clone(), &[spin, fold], 1.0), apply_effects(line, &[fold, spin], 1.0));
    }

    #[test]
    fn t282_no_stack_lights_a_blank_point_or_raises_a_channel() {
        let mut frame = ring(60);
        for i in (0..60).step_by(7) {
            frame[i] = LaserPoint::blanked(frame[i].x, frame[i].y);
        }
        let top = |f: &[LaserPoint]| f.iter().map(|p| p.r.max(p.g).max(p.b)).max().unwrap();
        let all: Vec<EffectUnit> = vec![
            EffectLayer::Rotate { speed: 0.3 }.into(),
            EffectLayer::Scale { min: 0.2, max: 1.25, speed: 1.1 }.into(),
            EffectLayer::Wave { amplitude: 0.25, frequency: 8.0, speed: 0.4 }.into(),
            EffectLayer::Mirror { axis: MirrorAxis::Xy }.into(),
            EffectLayer::ColourCycle { speed: 2.0 }.into(),
        ];
        let lit_in = frame.iter().filter(|p| is_lit(p)).count();
        for i in 0..40 {
            let out = apply_effects(frame.clone(), &all, i as f64 * 0.13);
            assert_eq!(out.iter().filter(|p| is_lit(p)).count(), 2 * lit_in);
            assert!(top(&out) <= top(&frame));
            assert!(out.iter().all(|p| p.x.abs() <= 1.0 && p.y.abs() <= 1.0));
        }
    }

    #[test]
    fn colour_cycle_only_uses_frame_colours_and_never_brightens_a_point() {
        let pts = vec![
            lit(0.0, 0.0, 65535, 0, 0),
            lit(0.1, 0.0, 0, 20000, 0),
            LaserPoint::blanked(0.2, 0.0),
            lit(0.3, 0.0, 65535, 65535, 65535),
        ];
        for step in 0..12 {
            let out = colour_cycle_at(&pts, step as f32 / 12.0);
            assert_eq!(out[2], pts[2], "blanked point untouched");
            for (a, b) in pts.iter().zip(&out) {
                if !is_lit(a) {
                    continue;
                }
                let cap = a.r.max(a.g).max(a.b);
                assert!(b.r <= cap && b.g <= cap && b.b <= cap, "{a:?} -> {b:?}");
                let sum = |p: &LaserPoint| p.r as u32 + p.g as u32 + p.b as u32;
                assert!(sum(b) <= sum(a), "total power up: {a:?} -> {b:?}");
                assert_eq!(b.intensity, a.intensity);
                assert!(is_lit(b));
            }
        }
        // Green (20000 total) taking white: a 20000-total white, not 3 x 20000.
        let out = colour_cycle_at(&pts, 0.4);
        assert_eq!((out[1].r, out[1].g, out[1].b), (6666, 6666, 6666));
        // Red taking white: a third-brightness white (same total as the red).
        let out = colour_cycle_at(&pts, 0.7);
        assert_eq!((out[0].r, out[0].g, out[0].b), (21845, 21845, 21845));
    }

    fn colour_cycle_at(pts: &[LaserPoint], phase: f32) -> Vec<LaserPoint> {
        let mut v = pts.to_vec();
        colour_cycle(&mut v, phase);
        v
    }
}
