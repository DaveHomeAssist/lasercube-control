//! SVG motion bake (T202, spec `media-picker-and-svg-motion-spec-v2.md` 5.4, 5.5).
//!
//! A drawing plus a recipe becomes an ordered list of laser frames. The
//! drawing may bring motion of its own ([`crate::smil`], T203); the recipe then
//! works on top of it. The bake is a pure function: the same input gives the same frames, bit for bit. It
//! never sees the output: baked frames play like any clip, through effects,
//! crossfade and the SafetyFilter.
//!
//! Three rules keep a bake calm on 25 kpps scanners:
//! - one mapping into laser units for the whole bake, so motion survives,
//! - one distance between lit points, taken from the full drawing: half a
//!   drawing has half the points, not the same light on half the line,
//! - one drawing order, so the blanked jumps do not reshuffle.

use crate::clip::{sanitize_fps, svg_show_frame_with, svg_show_layout, Playback, ShowFrameOptions, DEFAULT_CLIP_FPS, MAX_FRAME_POINTS, SVG_FRAME_POINTS};
use crate::ilda::BIG_FRAME_POINTS;
use crate::safety::{is_lit, ColorBalance, OutputState, SafetyConfig, SafetyFilter, SharedSafety};
use crate::smil::Timeline;
use crate::svg_doc::{import_tagged, parse_rgb, TaggedPath};
use crate::svg_path::{compute_bounds, no_shapes_message, normalize_polylines, union_bounds, Bounds, Polyline};
use crate::svg_xml::{parse_xml, XmlElement, XmlNode};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

pub const RECIPE_FORMAT: &str = "lasercube-motion";
pub const RECIPE_VERSION: u32 = 1;
pub const MAX_DURATION_S: f64 = 60.0;
pub const MAX_MOTION_FRAMES: usize = 1_500;
pub const MAX_ELEMENTS: usize = 2_000;
pub const MAX_BAKE_TIME: Duration = Duration::from_secs(10);
pub const MAX_TRACKS: usize = 64;
pub const MAX_KEYS: usize = 256;
/// Slack for frame times that should land exactly on a key.
const EPS: f64 = 1e-9;
/// Chord error of flattened curves, in laser units.
const FLATTEN_TOLERANCE: f64 = 0.002;
/// Slower redraw than this is seen as flicker.
const FLICKER_HZ: f32 = 20.0;
/// Largest scale, shift or pivot a recipe may ask for.
const MAX_FACTOR: f32 = 100.0;

// ---------------------------------------------------------------- recipe

/// What to do with a drawing, as saved in `recipe.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MotionRecipe {
    pub format: String,
    pub version: u32,
    /// Left out: until the last track ends and the drawing's own motion is
    /// through, at most [`MAX_DURATION_S`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_s: Option<f64>,
    #[serde(default = "default_fps")]
    pub fps: f32,
    #[serde(default)]
    pub playback: Playback,
    /// Points of a frame that shows the whole drawing.
    #[serde(default = "default_points")]
    pub points_per_frame: usize,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

fn default_fps() -> f32 {
    DEFAULT_CLIP_FPS
}
fn default_points() -> usize {
    SVG_FRAME_POINTS
}

impl Default for MotionRecipe {
    fn default() -> Self {
        Self {
            format: RECIPE_FORMAT.into(),
            version: RECIPE_VERSION,
            duration_s: None,
            fps: DEFAULT_CLIP_FPS,
            playback: Playback::Loop,
            points_per_frame: SVG_FRAME_POINTS,
            tracks: Vec::new(),
        }
    }
}

/// One change over time, aimed at an element id, a group id or `*`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    #[serde(default = "everything")]
    pub target: String,
    #[serde(flatten)]
    pub kind: TrackKind,
}

fn everything() -> String {
    "*".into()
}

/// Tracks on the same path add up: reveals overlap, fades multiply,
/// transforms follow one another, and the last colour wins.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TrackKind {
    /// Hidden until its time, then drawn from start to end.
    DrawOn(Reveal),
    /// Drawn until its time, then removed from start to end.
    DrawOff(Reveal),
    /// Only a piece `window` long is lit, travelling along the path. Changes
    /// nothing outside its time.
    Trace {
        #[serde(default = "default_window")]
        window: f32,
        #[serde(flatten)]
        reveal: Reveal,
    },
    /// Laser units, Y up, positive angles turn anticlockwise. Applied after
    /// the SVG's own transforms: scale, skew, turn around `pivot`, then shift.
    Transform {
        #[serde(default)]
        pivot: [f32; 2],
        keys: Vec<TransformKey>,
    },
    Fade { keys: Vec<FadeKey> },
    Color { keys: Vec<ColorKey> },
    /// Drawn only from the first to the second time of any window.
    Visible { windows: Vec<[f64; 2]> },
}

fn default_window() -> f32 {
    0.2
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reveal {
    pub from_s: f64,
    pub to_s: f64,
    #[serde(default)]
    pub easing: Easing,
    /// Each path starts this much after the one before.
    #[serde(default)]
    pub stagger_s: f64,
    #[serde(default)]
    pub order: PathOrder,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PathOrder {
    #[default]
    Document,
    /// The order the beam draws them in.
    Nearest,
    Reverse,
}

/// A value left out of a key is not touched by that key: it runs on between
/// the keys that do have it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TransformKey {
    pub t: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translate: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scale_xy: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotate_deg: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skew_deg: Option<f32>,
    /// How the value gets here from the key before.
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FadeKey {
    pub t: f64,
    pub opacity: f32,
    #[serde(default)]
    pub easing: Easing,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ColorKey {
    pub t: f64,
    pub stroke: String,
    #[serde(default)]
    pub easing: Easing,
}

/// JSON: `"ease_out"`, or `{"cubic_bezier": [0.4, 0, 0.2, 1]}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Easing {
    #[default]
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    /// Stay, then jump at the end.
    Step,
    CubicBezier([f32; 4]),
}

impl Easing {
    pub fn at(self, u: f64) -> f64 {
        let u = u.clamp(0.0, 1.0);
        match self {
            Easing::Linear => u,
            Easing::EaseIn => u * u,
            Easing::EaseOut => 1.0 - (1.0 - u) * (1.0 - u),
            Easing::EaseInOut if u < 0.5 => 2.0 * u * u,
            Easing::EaseInOut => 1.0 - 2.0 * (1.0 - u) * (1.0 - u),
            Easing::Step => u.floor(),
            Easing::CubicBezier([x1, y1, x2, y2]) => cubic_bezier([x1 as f64, y1 as f64, x2 as f64, y2 as f64], u),
        }
    }
}

/// y at `x` on the CSS / SMIL timing curve from (0,0) to (1,1). With x1 and x2
/// inside 0..1 the curve never turns back, so halving always finds the point.
pub(crate) fn cubic_bezier([x1, y1, x2, y2]: [f64; 4], x: f64) -> f64 {
    if x <= 0.0 || x >= 1.0 {
        return x.clamp(0.0, 1.0);
    }
    let coord = |a: f64, b: f64, s: f64| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    let (mut lo, mut hi) = (0.0f64, 1.0f64);
    for _ in 0..48 {
        let mid = (lo + hi) / 2.0;
        if coord(x1, x2, mid) < x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    coord(y1, y2, (lo + hi) / 2.0)
}

impl MotionRecipe {
    pub fn from_json(bytes: &[u8]) -> Result<Self, String> {
        let r: Self = serde_json::from_slice(bytes).map_err(|e| format!("motion recipe: {e}"))?;
        r.check()?;
        Ok(r)
    }

    /// Everything that can be refused without the drawing.
    pub fn check(&self) -> Result<(), String> {
        if self.format != RECIPE_FORMAT || self.version != RECIPE_VERSION {
            return Err(format!("motion recipe '{}' version {} is not supported here", self.format, self.version));
        }
        if let Some(d) = self.duration_s {
            check_duration(d)?;
        }
        if !self.fps.is_finite() {
            return Err("fps must be a number".into());
        }
        if !(2..=MAX_FRAME_POINTS).contains(&self.points_per_frame) {
            return Err(format!("points_per_frame must be 2 to {MAX_FRAME_POINTS}"));
        }
        if self.tracks.len() > MAX_TRACKS {
            return Err(format!("more than {MAX_TRACKS} tracks"));
        }
        for (i, t) in self.tracks.iter().enumerate() {
            t.kind.check().map_err(|e| format!("track {}: {e}", i + 1))?;
        }
        Ok(())
    }

    /// When the last track is done.
    fn tracks_end(&self) -> f64 {
        let last = |ts: &mut dyn Iterator<Item = f64>| ts.fold(0.0, f64::max);
        last(&mut self.tracks.iter().map(|t| match &t.kind {
            TrackKind::DrawOn(r) | TrackKind::DrawOff(r) | TrackKind::Trace { reveal: r, .. } => r.to_s,
            TrackKind::Transform { keys, .. } => last(&mut keys.iter().map(|k| k.t)),
            TrackKind::Fade { keys } => last(&mut keys.iter().map(|k| k.t)),
            TrackKind::Color { keys } => last(&mut keys.iter().map(|k| k.t)),
            TrackKind::Visible { windows } => last(&mut windows.iter().map(|w| w[1])),
        }))
    }

    /// Largest scale any track reaches: curves are flattened finely enough
    /// for it.
    fn max_scale(&self) -> f64 {
        let mut max = 1.0f32;
        for t in &self.tracks {
            if let TrackKind::Transform { keys, .. } = &t.kind {
                for k in keys {
                    let [x, y] = k.scale_pair().unwrap_or([1.0, 1.0]);
                    max = max.max(x.abs()).max(y.abs());
                }
            }
        }
        max as f64
    }
}

fn check_duration(d: f64) -> Result<(), String> {
    if !(d.is_finite() && d > 0.0) {
        return Err("duration must be more than 0 s".into());
    }
    if d > MAX_DURATION_S {
        return Err(format!("motion is {d} s long (limit {MAX_DURATION_S} s)"));
    }
    Ok(())
}

fn check_times(ts: impl Iterator<Item = f64>) -> Result<(), String> {
    let mut before = 0.0f64;
    let mut n = 0;
    for t in ts {
        if !(t.is_finite() && t >= 0.0) {
            return Err("key times must be 0 or more".into());
        }
        if t < before {
            return Err("keys must be in time order".into());
        }
        before = t;
        n += 1;
    }
    match n {
        0 => Err("needs at least one key".into()),
        n if n > MAX_KEYS => Err(format!("more than {MAX_KEYS} keys")),
        _ => Ok(()),
    }
}

impl TrackKind {
    fn check(&self) -> Result<(), String> {
        let reveal = |r: &Reveal| {
            if ![r.from_s, r.to_s, r.stagger_s].iter().all(|v| v.is_finite() && *v >= 0.0) || r.to_s < r.from_s {
                return Err("from_s, to_s and stagger_s must be 0 or more, with to_s after from_s".to_string());
            }
            r.easing.check()
        };
        match self {
            TrackKind::DrawOn(r) | TrackKind::DrawOff(r) => reveal(r),
            TrackKind::Trace { window, reveal: r } => {
                if !(*window > 0.0 && *window <= 1.0) {
                    return Err("window must be more than 0 and at most 1".into());
                }
                reveal(r)
            }
            TrackKind::Transform { pivot, keys } => {
                check_times(keys.iter().map(|k| k.t))?;
                for k in keys {
                    k.easing.check()?;
                    if k.scale.is_some() && k.scale_xy.is_some() {
                        return Err("a key has scale or scale_xy, not both".into());
                    }
                    let sizes = pivot.iter().chain(k.translate.iter().flatten()).chain(k.scale.iter()).chain(k.scale_xy.iter().flatten());
                    if !sizes.copied().all(|v| v.is_finite() && v.abs() <= MAX_FACTOR) {
                        return Err(format!("pivot, translate and scale must stay within {MAX_FACTOR}"));
                    }
                    if !k.rotate_deg.unwrap_or(0.0).is_finite() {
                        return Err("rotate_deg must be a number".into());
                    }
                    if !k.skew_deg.is_none_or(|s| s.abs() <= 80.0) {
                        return Err("skew_deg must be -80 to 80".into());
                    }
                }
                Ok(())
            }
            TrackKind::Fade { keys } => {
                check_times(keys.iter().map(|k| k.t))?;
                for k in keys {
                    k.easing.check()?;
                    if !(0.0..=1.0).contains(&k.opacity) {
                        return Err("opacity must be 0 to 1".into());
                    }
                }
                Ok(())
            }
            TrackKind::Color { keys } => {
                check_times(keys.iter().map(|k| k.t))?;
                for k in keys {
                    k.easing.check()?;
                    if parse_rgb(&k.stroke).is_none() {
                        return Err(format!("'{}' is not a color", k.stroke));
                    }
                }
                Ok(())
            }
            TrackKind::Visible { windows } => {
                check_times(windows.iter().map(|w| w[0]))?;
                if windows.iter().any(|w| !(w[1].is_finite() && w[1] >= w[0])) {
                    return Err("a visible window must end after it starts".into());
                }
                Ok(())
            }
        }
    }
}

impl Easing {
    fn check(self) -> Result<(), String> {
        match self {
            Easing::CubicBezier([x1, y1, x2, y2])
                if !([x1, x2].iter().all(|x| (0.0..=1.0).contains(x)) && y1.is_finite() && y2.is_finite()) =>
            {
                Err("cubic_bezier needs x1 and x2 from 0 to 1".into())
            }
            _ => Ok(()),
        }
    }
}

impl TransformKey {
    fn scale_pair(&self) -> Option<[f32; 2]> {
        self.scale_xy.or(self.scale.map(|s| [s, s]))
    }
}

// ---------------------------------------------------------------- tracks

/// Value of a keyed property at `t`: held before the first key that has it and
/// after the last, eased in between. `None` when no key has it.
fn key_value<K, const N: usize>(keys: &[K], t: f64, time: impl Fn(&K) -> f64, easing: impl Fn(&K) -> Easing, get: impl Fn(&K) -> Option<[f64; N]>) -> Option<[f64; N]> {
    let mut before: Option<(f64, [f64; N])> = None;
    for k in keys {
        let Some(v) = get(k) else { continue };
        let at = time(k);
        if t < at - EPS {
            let Some((t0, v0)) = before else { return Some(v) };
            let u = easing(k).at((t - t0) / (at - t0));
            return Some(std::array::from_fn(|i| v0[i] + (v[i] - v0[i]) * u));
        }
        before = Some((at, v));
    }
    before.map(|b| b.1)
}

/// `x' = a x + c y + e`, `y' = b x + d y + f`.
type Matrix = [f64; 6];

fn transform_at(pivot: [f32; 2], keys: &[TransformKey], t: f64) -> Matrix {
    let pair = |v: [f32; 2]| v.map(f64::from);
    let one = |v: f32| [v as f64];
    let (time, ease) = (|k: &TransformKey| k.t, |k: &TransformKey| k.easing);
    let [sx, sy] = key_value(keys, t, time, ease, |k| k.scale_pair().map(pair)).unwrap_or([1.0, 1.0]);
    let [turn] = key_value(keys, t, time, ease, |k| k.rotate_deg.map(one)).unwrap_or([0.0]);
    let [skew] = key_value(keys, t, time, ease, |k| k.skew_deg.map(one)).unwrap_or([0.0]);
    let [tx, ty] = key_value(keys, t, time, ease, |k| k.translate.map(pair)).unwrap_or([0.0, 0.0]);
    // No turn, no trigonometry: plain moves and scales stay exact.
    let (sin, cos) = if turn == 0.0 { (0.0, 1.0) } else { turn.to_radians().sin_cos() };
    let lean = if skew == 0.0 { 0.0 } else { skew.to_radians().tan() };
    let (a, b) = (cos * sx, sin * sx);
    let (c, d) = ((cos * lean - sin) * sy, (sin * lean + cos) * sy);
    let [px, py] = pair(pivot);
    [a, b, c, d, px + tx - a * px - c * py, py + ty - b * px - d * py]
}

fn apply_matrix(points: &mut [(f32, f32)], [a, b, c, d, e, f]: Matrix) {
    for p in points {
        let (x, y) = (p.0 as f64, p.1 as f64);
        *p = ((a * x + c * y + e) as f32, (b * x + d * y + f) as f32);
    }
}

/// Lit parts of a path as fractions of its length, in order.
type Windows = Vec<(f32, f32)>;

fn overlap(a: &Windows, b: (f32, f32)) -> Windows {
    a.iter().map(|w| (w.0.max(b.0), w.1.min(b.1))).filter(|w| w.1 > w.0).collect()
}

/// How far a path is through its reveal, 0 to 1. `rank` is its turn.
fn reveal_progress(r: &Reveal, rank: usize, t: f64) -> f64 {
    let start = r.from_s + rank as f64 * r.stagger_s;
    let len = r.to_s - r.from_s;
    if t < start - EPS {
        0.0
    } else if t >= start + len - EPS {
        1.0
    } else {
        r.easing.at((t - start) / len)
    }
}

fn distance(p: (f32, f32), q: (f32, f32)) -> f64 {
    // `hypot` differs in the last bit between platforms; a square root does not.
    let (dx, dy) = ((q.0 - p.0) as f64, (q.1 - p.1) as f64);
    (dx * dx + dy * dy).sqrt()
}

fn length(points: &[(f32, f32)]) -> f64 {
    points.windows(2).map(|w| distance(w[0], w[1])).sum()
}

/// The piece of a polyline between two fractions of its length.
fn cut(points: &[(f32, f32)], (a, b): (f32, f32)) -> Vec<(f32, f32)> {
    if a <= 0.0 && b >= 1.0 {
        return points.to_vec();
    }
    let total = length(points);
    let (from, to) = (a as f64 * total, b as f64 * total);
    let mut out: Vec<(f32, f32)> = Vec::new();
    let mut at = 0.0;
    for w in points.windows(2) {
        let (p, q) = (w[0], w[1]);
        let l = distance(p, q);
        let end = at + l;
        if l > 0.0 && end > from && at < to {
            let mix = |s: f64| {
                let u = ((s - at) / l).clamp(0.0, 1.0) as f32;
                (p.0 + (q.0 - p.0) * u, p.1 + (q.1 - p.1) * u)
            };
            if out.is_empty() {
                out.push(if from <= at { p } else { mix(from) });
            }
            out.push(if to >= end { q } else { mix(to) });
        }
        at = end;
    }
    out
}

// ---------------------------------------------------------------- bake

/// Frames of a motion clip, ready to play.
#[derive(Clone, Debug)]
pub struct Baked {
    pub frames: Vec<Vec<LaserPoint>>,
    pub fps: f32,
    pub playback: Playback,
    pub duration_s: f64,
    pub warnings: Vec<String>,
}

/// Bake every frame. `pps` is the scan rate the flicker warning is for; it
/// changes no frame.
pub fn bake(svg: &str, recipe: &MotionRecipe, pps: u32) -> Result<Baked, String> {
    bake_within(svg, recipe, pps, MAX_BAKE_TIME)
}

fn bake_within(svg: &str, recipe: &MotionRecipe, pps: u32, time: Duration) -> Result<Baked, String> {
    let clock = Clock { start: Instant::now(), limit: time };
    let mut scene = Scene::new(svg, recipe, &clock)?;
    let mut frames = Vec::with_capacity(scene.frames);
    let (mut outside, mut big, mut slow) = (Vec::new(), Vec::new(), Vec::new());
    for i in 0..scene.frames {
        clock.check()?;
        let (frame, cut_off) = scene.frame(i)?;
        if cut_off {
            outside.push(i);
        }
        if frame.len() > BIG_FRAME_POINTS {
            big.push(i);
        }
        if (pps as f32) < FLICKER_HZ * frame.len() as f32 {
            slow.push(i);
        }
        frames.push(frame);
    }
    if !outside.is_empty() {
        scene.warn(format!("{}: art moves outside the laser field and is cut off there", frame_ranges(&outside)));
    }
    if !big.is_empty() {
        scene.warn(format!("{}: over {BIG_FRAME_POINTS} points, expect flicker", frame_ranges(&big)));
    }
    if !slow.is_empty() {
        let most = frames.iter().map(Vec::len).max().unwrap_or(1);
        let hz = pps as f32 / most as f32;
        scene.warn(format!("{}: redrawn less than {FLICKER_HZ} times a second at {pps} points a second (at worst {hz:.1})", frame_ranges(&slow)));
    }
    Ok(Baked { frames, fps: scene.fps, playback: recipe.playback, duration_s: scene.duration_s, warnings: scene.warnings })
}

/// One moment of a motion, for the editor.
#[derive(Clone, Debug)]
pub struct Preview {
    pub points: Vec<LaserPoint>,
    /// The frame that plays at the time asked for, from 0, and how many there are.
    pub frame: usize,
    pub frames: usize,
    pub duration_s: f64,
    pub fps: f32,
}

/// Draw the frame that plays at `t` seconds, without baking the rest.
pub fn preview(svg: &str, recipe: &MotionRecipe, t: f64) -> Result<Preview, String> {
    let clock = Clock { start: Instant::now(), limit: MAX_BAKE_TIME };
    let scene = Scene::new(svg, recipe, &clock)?;
    let at = if t.is_finite() { (t * scene.fps as f64 + EPS).max(0.0) as usize } else { 0 };
    let frame = at.min(scene.frames - 1);
    let (points, _) = scene.frame(frame)?;
    Ok(Preview { points, frame, frames: scene.frames, duration_s: scene.duration_s, fps: scene.fps })
}

/// A few frames in a row, so the editor can play a motion before it is baked.
#[derive(Clone, Debug)]
pub struct Run {
    /// Frames `from`, `from + 1` and so on, as the bake makes them.
    pub frames: Vec<Vec<LaserPoint>>,
    pub from: usize,
    /// Frames in the whole motion.
    pub total: usize,
    pub duration_s: f64,
    pub fps: f32,
    pub warnings: Vec<String>,
}

/// Draw up to `count` frames starting at frame `from`, without baking the rest.
pub fn run(svg: &str, recipe: &MotionRecipe, from: usize, count: usize) -> Result<Run, String> {
    let clock = Clock { start: Instant::now(), limit: MAX_BAKE_TIME };
    let scene = Scene::new(svg, recipe, &clock)?;
    let from = from.min(scene.frames - 1);
    let mut frames = Vec::new();
    for i in from..from.saturating_add(count.max(1)).min(scene.frames) {
        clock.check()?;
        frames.push(scene.frame(i)?.0);
    }
    Ok(Run { frames, from, total: scene.frames, duration_s: scene.duration_s, fps: scene.fps, warnings: scene.warnings })
}

/// `frame` as the output filter leaves it once it has been drawn over and over
/// for as long as a frame stays up. Runs on a filter of its own: the real one,
/// and the output, never see it.
pub fn filtered(frame: &[LaserPoint], fps: f32, cfg: &SafetyConfig, pps: u32) -> Vec<LaserPoint> {
    let mut filter = lit_filter(cfg.clone());
    let mut out = frame.to_vec();
    for _ in 0..redraws(frame.len(), fps, pps) {
        out.copy_from_slice(frame);
        filter.apply(&mut out, pps);
    }
    out
}

fn lit_filter(cfg: SafetyConfig) -> SafetyFilter {
    let safety = SharedSafety::new(cfg);
    safety.set_output_state(OutputState::LaserOn);
    SafetyFilter::new(safety)
}

/// How often a frame is drawn before the next one is due.
fn redraws(points: usize, fps: f32, pps: u32) -> usize {
    ((pps as f32 / fps / points.max(1) as f32).ceil() as usize).max(1)
}

/// Play the frames once through a filter of its own and name the ones it would
/// mostly blank. Advice only: the output filter decides again, live, on every
/// frame. The dimmer and the colour settings do not count as blanking.
pub fn dry_run(frames: &[Vec<LaserPoint>], fps: f32, cfg: &SafetyConfig, pps: u32) -> Vec<String> {
    let cfg = SafetyConfig { brightness_cap: 1.0, color_balance: ColorBalance::default(), attenuation_zones: Vec::new(), ..cfg.clone() };
    let safety = SharedSafety::new(cfg);
    safety.set_output_state(OutputState::LaserOn);
    let mut filter = SafetyFilter::new(safety.clone());
    let causes = [
        "stays on one spot, so the dwell guard blanks most of it",
        "lies in a keep-out zone, which blanks most of it",
        "lies outside the keep-in zone, which blanks most of it",
    ];
    let mut hit = [Vec::new(), Vec::new(), Vec::new()];
    let mut out = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let before = safety.telemetry();
        let (mut sent, mut kept) = (0usize, 0usize);
        for _ in 0..redraws(frame.len(), fps, pps) {
            out.clear();
            out.extend_from_slice(frame);
            sent += out.iter().filter(|p| is_lit(p)).count();
            filter.apply(&mut out, pps);
            kept += out.iter().filter(|p| is_lit(p)).count();
        }
        if kept * 2 >= sent {
            continue;
        }
        let now = safety.telemetry();
        let counts = [
            now.dwell_blanked_points - before.dwell_blanked_points,
            now.keep_out_blanked_points - before.keep_out_blanked_points,
            now.zone_clipped_points - before.zone_clipped_points,
        ];
        let most = (0..3).rev().max_by_key(|c| counts[*c]).unwrap_or(0);
        hit[most].push(i);
    }
    causes.iter().zip(&hit).filter(|(_, f)| !f.is_empty()).map(|(cause, f)| format!("{}: the light {cause}", frame_ranges(f))).collect()
}

/// What the editor needs to know about a drawing.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Inspection {
    pub elements: Vec<Element>,
    /// The drawing's own animations, one line each.
    pub animations: Vec<String>,
    /// How long those take; 0 without any.
    pub duration_s: f64,
    pub warnings: Vec<String>,
}

/// A shape or group that a track may aim at.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Element {
    /// `None`: only `*` or a group around it reaches this one.
    pub id: Option<String>,
    pub tag: String,
    /// Groups around it.
    pub depth: usize,
    /// Drawn length in the drawing's own units.
    pub path_length: f64,
    pub has_animation: bool,
}

pub fn inspect(svg: &str) -> Result<Inspection, String> {
    let root = parse_xml(svg)?;
    check_elements(&root)?;
    let line = Timeline::read(&root);
    let import = import_tagged(&root, None)?;
    let mut lengths: HashMap<u32, f64> = HashMap::new();
    for p in &import.paths {
        let len = length(&p.points);
        for n in &p.key[..p.key.len() - 1] {
            *lengths.entry(*n).or_default() += len;
        }
    }
    let mut elements = Vec::new();
    list_elements(&root, &mut 0, &mut Vec::new(), 0, &lengths, &line, &mut elements);
    let mut warnings = line.warnings.clone();
    warnings.extend(import.warnings);
    Ok(Inspection { elements, animations: line.labels(), duration_s: line.duration(), warnings })
}

/// Shapes and groups below `el`. `number` counts like [`import_tagged`] does.
fn list_elements(el: &XmlElement, number: &mut u32, place: &mut Vec<usize>, depth: usize, lengths: &HashMap<u32, f64>, line: &Timeline, out: &mut Vec<Element>) {
    for (i, c) in el.children.iter().enumerate() {
        let XmlNode::Element(c) = c else { continue };
        *number += 1;
        let tag = c.local();
        let path_length = lengths.get(number).copied().unwrap_or(0.0);
        place.push(i);
        let has_animation = line.animates(place);
        let listed = matches!(tag, "g" | "a" | "use" | "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse")
            && (path_length > 0.0 || has_animation);
        if listed {
            out.push(Element { id: c.attr("id").map(str::to_string), tag: tag.to_string(), depth, path_length, has_animation });
        }
        list_elements(c, number, place, depth + listed as usize, lengths, line, out);
        place.pop();
    }
}

struct Clock {
    start: Instant,
    limit: Duration,
}

impl Clock {
    fn check(&self) -> Result<(), String> {
        if self.start.elapsed() > self.limit {
            return Err(format!("this motion takes more than {} s to bake; make it shorter or simpler", self.limit.as_secs()));
        }
        Ok(())
    }
}

/// `frames 1 to 6, 12`, counting from 1.
fn frame_ranges(frames: &[usize]) -> String {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for &f in frames {
        match runs.last_mut() {
            Some(r) if r.1 + 1 == f => r.1 = f,
            _ => runs.push((f, f)),
        }
    }
    let more = runs.len().saturating_sub(4);
    let mut text: Vec<String> = runs.iter().take(4).map(|&(a, b)| if a == b { format!("{}", a + 1) } else { format!("{} to {}", a + 1, b + 1) }).collect();
    if more > 0 {
        text.push(format!("{more} more"));
    }
    format!("frame{} {}", if frames.len() == 1 { "" } else { "s" }, text.join(", "))
}

/// A drawing and its recipe with everything that stays the same from frame to
/// frame worked out. [`Scene::frame`] then draws any moment on its own.
struct Scene<'r> {
    recipe: &'r MotionRecipe,
    source: Source,
    /// Place of each path (by key) in `order`, and its turn per [`PathOrder`].
    slots: HashMap<Vec<u32>, Slot>,
    bounds: Bounds,
    spacing: f32,
    duration_s: f64,
    fps: f32,
    frames: usize,
    warnings: Vec<String>,
}

enum Source {
    /// The drawing has no motion of its own: read once.
    Still(Vec<TaggedPath>),
    /// Read again for every frame, with one flattening tolerance.
    Moving { root: XmlElement, line: Timeline, tolerance: Option<f64> },
}

impl Source {
    fn at(&self, t: f64) -> Result<Cow<'_, [TaggedPath]>, String> {
        match self {
            Source::Still(paths) => Ok(Cow::Borrowed(paths)),
            Source::Moving { root, line, tolerance } => {
                let mut now = root.clone();
                line.apply(&mut now, t);
                import_tagged(&now, *tolerance).map(|i| Cow::Owned(i.paths))
            }
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    /// Position in the drawing order, and whether the beam runs it backwards.
    turn: usize,
    reversed: bool,
    document: usize,
}

impl<'r> Scene<'r> {
    fn new(svg: &str, recipe: &'r MotionRecipe, clock: &Clock) -> Result<Self, String> {
        recipe.check()?;
        let root = parse_xml(svg)?;
        check_elements(&root)?;
        let line = Timeline::read(&root);
        let mut warnings = line.warnings.clone();
        let fps = sanitize_fps(recipe.fps);
        let duration_s = match recipe.duration_s {
            Some(d) => d,
            None => {
                let own = line.duration();
                if own > MAX_DURATION_S {
                    warnings.push(format!("the drawing's own motion takes {own} s; cut at {MAX_DURATION_S} s"));
                }
                recipe.tracks_end().max(own.min(MAX_DURATION_S)).max(1.0 / fps as f64)
            }
        };
        check_duration(duration_s)?;
        let frames = frame_count(duration_s, fps, recipe.playback);
        if frames > MAX_MOTION_FRAMES {
            return Err(format!("motion has {frames} frames (limit {MAX_MOTION_FRAMES}); use a shorter time or a lower rate"));
        }

        // One tolerance for the whole bake, or curves would shimmer.
        let first = import_tagged(&root, None)?;
        warnings.extend(first.warnings.iter().cloned());
        let viewbox = first.viewbox;
        let span = match viewbox {
            Some((_, _, w, h)) => Some(w.max(h)),
            None => path_bounds(&first.paths).map(|b| ((b.x_max - b.x_min).max(b.y_max - b.y_min)) as f64),
        };
        let tolerance = span.filter(|s| *s > 0.0).map(|s| s * FLATTEN_TOLERANCE / recipe.max_scale());
        clock.check()?;
        let source = if line.is_empty() {
            Source::Still(if tolerance.is_some() { import_tagged(&root, tolerance)?.paths } else { first.paths })
        } else {
            Source::Moving { root, line, tolerance }
        };

        // Every path that shows up at any time, each at its longest: that is
        // the whole drawing, which sets the spacing and the drawing order.
        let mut whole: BTreeMap<Vec<u32>, (f64, TaggedPath)> = BTreeMap::new();
        let mut content: Option<Bounds> = None;
        let looks = if matches!(source, Source::Still(_)) { 1 } else { frames };
        for i in 0..looks {
            clock.check()?;
            let paths = source.at(i as f64 / fps as f64)?;
            content = union_bounds(content.into_iter().chain(path_bounds(&paths)));
            for p in paths.iter() {
                let len = length(&p.points);
                match whole.get_mut(&p.key) {
                    Some(longest) if longest.0 >= len => {}
                    Some(longest) => *longest = (len, p.clone()),
                    None => {
                        whole.insert(p.key.clone(), (len, p.clone()));
                    }
                }
            }
        }
        let content = content.ok_or_else(|| no_shapes_message(&warnings))?;
        let bounds = match viewbox {
            Some((x, y, w, h)) => Bounds { x_min: x as f32, x_max: (x + w) as f32, y_min: y as f32, y_max: (y + h) as f32 },
            None => content,
        };
        // Keys sort in document order.
        let whole: Vec<TaggedPath> = whole.into_values().map(|p| p.1).collect();
        let mut lines: Vec<Polyline> = whole.iter().map(|p| Polyline { points: p.points.clone(), color: p.color }).collect();
        normalize_polylines(&mut lines, bounds, 0.5);
        let (spacing, order) = svg_show_layout(&lines, recipe.points_per_frame);
        let slots = order
            .into_iter()
            .enumerate()
            .map(|(turn, (i, reversed))| (whole[i].key.clone(), Slot { turn, reversed, document: i }))
            .collect();

        let mut scene = Scene { recipe, source, slots, bounds, spacing, duration_s, fps, frames, warnings: Vec::new() };
        for w in warnings {
            scene.warn(w);
        }
        scene.check_targets(&whole);
        Ok(scene)
    }

    fn warn(&mut self, w: String) {
        if !self.warnings.contains(&w) {
            self.warnings.push(w);
        }
    }

    fn check_targets(&mut self, whole: &[TaggedPath]) {
        for (i, t) in self.recipe.tracks.iter().enumerate() {
            if !whole.iter().any(|p| aims_at(&t.target, p)) {
                self.warn(format!("track {}: nothing in the drawing is called '{}'", i + 1, t.target));
            }
        }
        let turns_only = |t: &Track| {
            matches!(&t.kind, TrackKind::Transform { keys, .. } if keys.iter().all(|k| k.translate.is_none() && k.skew_deg.is_none()))
        };
        let still = matches!(self.source, Source::Still(_));
        if still && !self.recipe.tracks.is_empty() && self.recipe.tracks.iter().all(|t| t.target == "*" && turns_only(t)) {
            self.warn("this only turns or scales the whole drawing; a Rotate or Scale effect layer on the pad does that live".into());
        }
    }

    /// Frame `i`, and whether any of it left the laser field.
    fn frame(&self, i: usize) -> Result<(Vec<LaserPoint>, bool), String> {
        let t = i as f64 / self.fps as f64;
        let count = self.slots.len();
        let mut pieces: Vec<(Slot, Vec<Polyline>)> = Vec::with_capacity(count);
        for path in self.source.at(t)?.iter() {
            let slot = self.slots[&path.key];
            pieces.push((slot, self.draw(path, slot, t)));
        }
        pieces.sort_by_key(|p| p.0.turn);
        let mut lines = Vec::new();
        for (slot, mut parts) in pieces {
            if slot.reversed {
                parts.reverse();
                parts.iter_mut().for_each(|p| p.points.reverse());
            }
            lines.extend(parts);
        }
        let opts = ShowFrameOptions { spacing: Some(self.spacing), keep_order: true };
        let mut frame = svg_show_frame_with(&lines, self.recipe.points_per_frame, opts);
        if frame.len() > MAX_FRAME_POINTS {
            return Err(format!("frame {} has {} points (limit {MAX_FRAME_POINTS}); use fewer points or a smaller scale", i + 1, frame.len()));
        }
        let mut cut_off = false;
        for p in &mut frame {
            if p.x.abs() > 1.0 || p.y.abs() > 1.0 {
                cut_off |= is_lit(p);
                // Dark at the edge: a clamped line would run along it, lit.
                *p = LaserPoint::blanked(p.x.clamp(-1.0, 1.0), p.y.clamp(-1.0, 1.0));
            }
        }
        Ok((frame, cut_off))
    }

    /// One path at `t`: the parts that are lit, in laser units.
    fn draw(&self, path: &TaggedPath, slot: Slot, t: f64) -> Vec<Polyline> {
        let paths = self.slots.len();
        // Something that runs to the end of the motion is not over on its last frame.
        let over = |end: f64| t >= end - EPS && end < self.duration_s - EPS;
        let begun = |start: f64| t >= start - EPS;
        let mut windows: Windows = path.dashes.clone().unwrap_or_else(|| vec![(0.0, 1.0)]);
        let mut matrices: Vec<Matrix> = Vec::new();
        let mut own_color = path.color;
        let mut opacity = 1.0;
        for track in self.recipe.tracks.iter().filter(|k| aims_at(&k.target, path)) {
            let turn = |r: &Reveal| match r.order {
                PathOrder::Document => slot.document,
                PathOrder::Reverse => paths - 1 - slot.document,
                PathOrder::Nearest => slot.turn,
            };
            match &track.kind {
                TrackKind::DrawOn(r) => windows = overlap(&windows, (0.0, reveal_progress(r, turn(r), t) as f32)),
                TrackKind::DrawOff(r) => windows = overlap(&windows, (reveal_progress(r, turn(r), t) as f32, 1.0)),
                TrackKind::Trace { window, reveal: r } => {
                    let start = r.from_s + turn(r) as f64 * r.stagger_s;
                    let last_end = r.to_s + (paths - 1) as f64 * r.stagger_s;
                    if begun(start) && !over(start + r.to_s - r.from_s) {
                        let a = (reveal_progress(r, turn(r), t) as f32).clamp(0.0, 1.0) * (1.0 - window);
                        windows = overlap(&windows, (a, a + window));
                    } else if begun(r.from_s) && !over(last_end) {
                        windows.clear();
                    }
                }
                TrackKind::Transform { pivot, keys } => matrices.push(transform_at(*pivot, keys, t)),
                TrackKind::Fade { keys } => {
                    let [o] = key_value(keys, t, |k| k.t, |k| k.easing, |k| Some([k.opacity as f64])).unwrap_or([1.0]);
                    opacity *= o.clamp(0.0, 1.0);
                }
                TrackKind::Color { keys } => {
                    let rgb = |k: &ColorKey| parse_rgb(&k.stroke).map(|(r, g, b)| [r as f64, g as f64, b as f64]);
                    if let Some(c) = key_value(keys, t, |k| k.t, |k| k.easing, rgb) {
                        let [r, g, b] = c.map(|v| (v.clamp(0.0, 65535.0) * path.alpha as f64).round() as u16);
                        own_color = (r, g, b);
                    }
                }
                TrackKind::Visible { windows: on } => {
                    if !on.iter().any(|w| begun(w[0]) && !over(w[1])) {
                        windows.clear();
                    }
                }
            }
        }
        let dim = |c: u16| if opacity >= 1.0 { c } else { (c as f64 * opacity) as u16 };
        let color = (dim(own_color.0), dim(own_color.1), dim(own_color.2));
        if windows.is_empty() || color == (0, 0, 0) {
            return Vec::new();
        }
        let mut whole = [Polyline { points: path.points.clone(), color }];
        normalize_polylines(&mut whole, self.bounds, 0.5);
        windows
            .into_iter()
            .map(|w| {
                let mut points = cut(&whole[0].points, w);
                for m in &matrices {
                    apply_matrix(&mut points, *m);
                }
                Polyline { points, color }
            })
            .filter(|p| p.points.len() >= 2)
            .collect()
    }
}

fn aims_at(target: &str, path: &TaggedPath) -> bool {
    target == "*" || path.ids.iter().any(|id| id == target.strip_prefix('#').unwrap_or(target))
}

fn path_bounds(paths: &[TaggedPath]) -> Option<Bounds> {
    union_bounds(paths.iter().filter_map(|p| compute_bounds(&[Polyline { points: p.points.clone(), color: p.color }])))
}

fn check_elements(root: &XmlElement) -> Result<(), String> {
    fn count(el: &XmlElement) -> usize {
        1 + el.elements().map(count).sum::<usize>()
    }
    let elements = count(root);
    if elements > MAX_ELEMENTS {
        return Err(format!("SVG has {elements} elements (limit {MAX_ELEMENTS})"));
    }
    Ok(())
}

/// Frames at `i / fps`. A loop leaves out the end, which is its start again;
/// the other modes stop on it, so a drawing that ends whole is held whole.
fn frame_count(duration_s: f64, fps: f32, playback: Playback) -> usize {
    let n = ((duration_s * fps as f64).round() as usize).max(1);
    match playback {
        Playback::Loop => n,
        Playback::Once | Playback::Hold | Playback::PingPong => n + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::svg_show_frame;
    use crate::safety::ZoneRect;
    use crate::svg_path::parse_svg_polylines;

    /// The recipe printed in the spec (5.4), word for word.
    const SPEC_RECIPE: &str = r##"{
      "format": "lasercube-motion", "version": 1,
      "duration_s": 6.0, "fps": 25, "playback": "loop",
      "points_per_frame": 500,
      "tracks": [
        { "target": "*", "kind": "draw_on", "from_s": 0.0, "to_s": 2.0,
          "easing": "ease_out", "stagger_s": 0.08, "order": "document" },
        { "target": "#logo", "kind": "transform", "pivot": [0.0, 0.0],
          "keys": [ { "t": 2.0, "scale": 1.0, "rotate_deg": 0 },
                    { "t": 4.0, "scale": 1.15, "rotate_deg": 15, "easing": "ease_in_out" } ] },
        { "target": "*", "kind": "trace", "from_s": 4.0, "to_s": 5.5, "window": 0.2 },
        { "target": "*", "kind": "draw_off", "from_s": 5.5, "to_s": 6.0 }
      ]
    }"##;

    const PPS: u32 = 25_000;
    const LINE: &str = r##"<svg viewBox="0 0 100 100"><path id="logo" d="M0,50 L100,50" stroke="#00ff66"/></svg>"##;
    /// Three strokes; file order red, green, blue. The beam starts at the
    /// centre, so it draws blue first.
    const THREE: &str = r##"<svg viewBox="0 0 100 100">
        <path d="M10,10 L40,10" stroke="#ff0000"/>
        <path d="M10,90 L40,90" stroke="#00ff00"/>
        <g id="near"><path d="M55,50 L85,50" stroke="#0000ff"/></g></svg>"##;

    fn recipe(duration_s: f64, tracks: serde_json::Value) -> MotionRecipe {
        let r = serde_json::json!({ "format": RECIPE_FORMAT, "version": 1, "duration_s": duration_s, "fps": 10, "tracks": tracks });
        MotionRecipe::from_json(r.to_string().as_bytes()).unwrap()
    }
    fn frames(svg: &str, r: &MotionRecipe) -> Vec<Vec<LaserPoint>> {
        bake(svg, r, PPS).unwrap().frames
    }
    fn lit(frame: &[LaserPoint]) -> Vec<LaserPoint> {
        frame.iter().filter(|p| is_lit(p)).copied().collect()
    }
    fn lit_x(frame: &[LaserPoint]) -> (f32, f32) {
        lit(frame).iter().fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)))
    }
    /// Colours in drawing order.
    fn colors(frame: &[LaserPoint]) -> Vec<(u16, u16, u16)> {
        let mut out: Vec<_> = lit(frame).iter().map(|p| (p.r, p.g, p.b)).collect();
        out.dedup();
        out
    }
    fn bits(frames: &[Vec<LaserPoint>]) -> Vec<u8> {
        let mut out = Vec::new();
        for f in frames {
            out.extend_from_slice(&(f.len() as u32).to_le_bytes());
            for p in f {
                out.extend_from_slice(&p.x.to_bits().to_le_bytes());
                out.extend_from_slice(&p.y.to_bits().to_le_bytes());
                for c in [p.r, p.g, p.b, p.intensity] {
                    out.extend_from_slice(&c.to_le_bytes());
                }
            }
        }
        out
    }
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 2e-3
    }

    #[test]
    fn the_spec_recipe_reads_bakes_and_survives_a_round_trip() {
        let r = MotionRecipe::from_json(SPEC_RECIPE.as_bytes()).unwrap();
        let again = MotionRecipe::from_json(serde_json::to_string(&r).unwrap().as_bytes()).unwrap();
        assert_eq!(r, again);
        let f = frames(LINE, &r);
        assert_eq!(f.len(), 150);
        assert!(lit(&f[0]).is_empty(), "nothing drawn yet");
        let (a, b) = lit_x(&f[75]);
        assert!(b - a > 1.0, "drawn whole between draw-on and trace: {a} {b}");
        let (a, b) = lit_x(&f[118]);
        assert!(b - a < 0.3, "only the trace window is lit: {a} {b}");
        assert!(lit(&f[149]).len() < lit(&f[75]).len() / 4, "nearly gone at the end");
    }

    /// Plain moves only, so every platform gives the same bits.
    #[test]
    fn a_bake_is_the_same_bits_every_time() {
        let svg = r##"<svg viewBox="0 0 100 100"><path id="a" d="M10,20 C30,80 60,80 90,20" stroke="#ff8800"/><rect x="20" y="60" width="50" height="25" stroke="#00aaff"/></svg>"##;
        let r = recipe(1.0, serde_json::json!([
            { "kind": "draw_on", "from_s": 0, "to_s": 0.6, "easing": "ease_out", "stagger_s": 0.2 },
            { "target": "a", "kind": "transform", "keys": [ { "t": 0, "scale": 1, "translate": [0, 0] }, { "t": 1, "scale": 0.5, "translate": [0.25, 0.125] } ] },
            { "kind": "fade", "keys": [ { "t": 0, "opacity": 0.25 }, { "t": 1, "opacity": 1 } ] },
        ]));
        let a = bits(&frames(svg, &r));
        assert_eq!(a, bits(&frames(svg, &r)));
        assert_eq!(crate::sha256::sha256_hex(&a), GOLDEN);
    }
    const GOLDEN: &str = "6a41cced693b58bdc5288615fd9b46ac37a18fe0b8a7b903ff18fd043bf34bba";

    #[test]
    fn a_whole_drawing_at_rest_is_the_still_clip_frame() {
        let svg = r##"<svg><path d="M0,0 L60,0 L60,40 Z" stroke="#ffffff"/><circle cx="90" cy="20" r="15" stroke="#ff0000"/><line x1="0" y1="60" x2="90" y2="60" stroke="#00ff00"/></svg>"##;
        let r = recipe(0.1, serde_json::json!([]));
        let got = &frames(svg, &r)[0];
        let still = svg_show_frame(&parse_svg_polylines(svg, 0.5).unwrap(), SVG_FRAME_POINTS);
        assert_eq!(colors(got), colors(&still), "same order");
        assert!(got.len().abs_diff(still.len()) <= 8, "{} vs {}", got.len(), still.len());
        // Lines alone are the same bits: curves differ by the flattening tolerance.
        let lines = r##"<svg><path d="M0,0 L60,0 L60,40 Z" stroke="#ffffff"/><line x1="0" y1="60" x2="90" y2="60" stroke="#00ff00"/></svg>"##;
        let still = svg_show_frame(&parse_svg_polylines(lines, 0.5).unwrap(), SVG_FRAME_POINTS);
        assert_eq!(bits(&frames(lines, &r)), bits(&[still]));
    }

    #[test]
    fn half_a_drawing_has_half_the_points_at_the_same_spacing() {
        let r = recipe(1.0, serde_json::json!([{ "kind": "draw_on", "from_s": 0, "to_s": 1 }]));
        let f = frames(LINE, &r);
        let whole = 494.0;
        for (i, frame) in f.iter().enumerate().skip(1) {
            let n = lit(frame).len() as f32;
            let want = whole * i as f32 / 10.0;
            assert!((n - want).abs() < 6.0, "frame {i}: {n} lit, want about {want}");
            let p = lit(frame);
            let gap = p[n as usize - 1].x - p[n as usize - 2].x;
            assert!((gap - 1.0 / 493.0).abs() < 1e-4, "frame {i}: lit points {gap} apart");
        }
    }

    #[test]
    fn the_drawing_order_never_changes() {
        let (red, green, blue) = ((65535, 0, 0), (0, 65535, 0), (0, 0, 65535));
        // Green would be the nearest once blue has not started.
        let r = recipe(1.0, serde_json::json!([
            { "kind": "draw_on", "from_s": 0, "to_s": 0.2, "stagger_s": 0.3 },
            { "target": "near", "kind": "transform", "keys": [ { "t": 0, "translate": [0, 0] }, { "t": 1, "translate": [-0.6, 0.45] } ] },
        ]));
        let f = frames(THREE, &r);
        let order = colors(&f[9]);
        assert_eq!(order.len(), 3);
        assert_eq!(order[0], blue);
        for (i, frame) in f.iter().enumerate() {
            let shown = colors(frame);
            let want: Vec<_> = order.iter().copied().filter(|c| shown.contains(c)).collect();
            assert_eq!(shown, want, "frame {i}");
        }
        assert_eq!(colors(&f[1]), [red], "document order staggers red first");
        assert!(colors(&f[4]).contains(&green) && !colors(&f[4]).contains(&blue));
    }

    #[test]
    fn stagger_follows_the_chosen_order() {
        let first = |order: &str| {
            let r = recipe(1.0, serde_json::json!([{ "kind": "draw_on", "from_s": 0, "to_s": 0.2, "stagger_s": 0.3, "order": order }]));
            colors(&frames(THREE, &r)[1])
        };
        assert_eq!(first("document"), [(65535, 0, 0)]);
        assert_eq!(first("reverse"), [(0, 0, 65535)]);
        assert_eq!(first("nearest"), [(0, 0, 65535)]);
    }

    #[test]
    fn draw_off_and_trace_light_the_right_piece() {
        // Laser x runs -0.5 to 0.5 along the line.
        let off = frames(LINE, &recipe(1.0, serde_json::json!([{ "kind": "draw_off", "from_s": 0, "to_s": 1 }])));
        let (a, b) = lit_x(&off[5]);
        assert!(close(a, 0.0) && close(b, 0.5), "erased from the start: {a} {b}");
        let trace = frames(LINE, &recipe(1.0, serde_json::json!([{ "kind": "trace", "from_s": 0, "to_s": 1, "window": 0.2 }])));
        for (i, frame) in trace.iter().enumerate() {
            let (a, b) = lit_x(frame);
            let want = -0.5 + 0.8 * i as f32 / 10.0;
            assert!(close(a, want) && close(b, want + 0.2), "frame {i}: {a} {b}");
        }
        // Paths that wait for their turn, or had it, stay dark.
        let r = recipe(1.0, serde_json::json!([{ "kind": "trace", "from_s": 0, "to_s": 0.3, "stagger_s": 0.3 }]));
        let f = frames(THREE, &r);
        assert_eq!([1, 4, 7].map(|i| colors(&f[i]).len()), [1, 1, 1]);
        assert_eq!(colors(&f[9]).len(), 3, "over: all drawn again");
    }

    #[test]
    fn transforms_hit_only_their_target_and_leave_unset_values_alone() {
        let r = recipe(1.0, serde_json::json!([{ "target": "#near", "kind": "transform", "pivot": [0.05, 0], "keys": [
            { "t": 0, "rotate_deg": 0, "scale": 1 }, { "t": 0.5, "scale": 1 }, { "t": 1, "rotate_deg": 180 } ] }]));
        let f = frames(THREE, &r);
        let blue = |frame: &[LaserPoint]| lit(frame).into_iter().filter(|p| p.b > 0).collect::<Vec<_>>();
        let rest = blue(&f[0]);
        assert!(close(rest[0].x, 0.05) && close(rest[rest.len() - 1].x, 0.35));
        // Half way through the turn at 0.5 s, though that key sets only scale.
        let up = blue(&f[5]);
        let end = up[up.len() - 1];
        assert!(close(end.x, 0.05) && close(end.y, 0.3), "anticlockwise, Y up: {} {}", end.x, end.y);
        let red = |frame: &[LaserPoint]| lit(frame).into_iter().filter(|p| p.r > 0).map(|p| (p.x.to_bits(), p.y.to_bits())).collect::<Vec<_>>();
        assert_eq!(red(&f[0]), red(&f[9]), "the others stay put");
    }

    #[test]
    fn fade_color_and_visible() {
        let r = recipe(1.0, serde_json::json!([
            { "kind": "fade", "keys": [ { "t": 0, "opacity": 0 }, { "t": 1, "opacity": 1 } ] } ]));
        let f = frames(LINE, &r);
        assert!(lit(&f[0]).is_empty());
        let p = lit(&f[5])[0];
        assert_eq!((p.r, p.g, p.b), (0, 32767, 13107));

        let half = r##"<svg viewBox="0 0 100 100"><path d="M0,50 L100,50" stroke="#ffffff" stroke-opacity="0.5"/></svg>"##;
        let r = recipe(1.0, serde_json::json!([
            { "kind": "color", "keys": [ { "t": 0, "stroke": "red" }, { "t": 1, "stroke": "#0000ff", "easing": "step" } ] } ]));
        let p = lit(&frames(half, &r)[9])[0];
        assert_eq!((p.r, p.g, p.b), (32768, 0, 0), "keeps the drawing's own opacity");

        let r = recipe(1.0, serde_json::json!([{ "kind": "visible", "windows": [[0.2, 0.4], [0.8, 1.0]] }]));
        let on: Vec<usize> = frames(LINE, &r).iter().enumerate().filter(|(_, f)| !lit(f).is_empty()).map(|(i, _)| i).collect();
        assert_eq!(on, [2, 3, 8, 9]);
    }

    /// S4: tracks other than colour can only take light away.
    #[test]
    fn no_random_recipe_is_brighter_than_the_drawing() {
        let mut seed = 0x9E37_79B9u32;
        let mut rnd = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        let svg = r##"<svg viewBox="0 0 100 100"><path d="M10,10 L90,30 L20,80" stroke="#804020" opacity="0.7"/></svg>"##;
        let source = import_tagged(&parse_xml(svg).unwrap(), None).unwrap().paths[0].color;
        for _ in 0..60 {
            let mut tracks = Vec::new();
            for _ in 0..1 + rnd(5) {
                let mut s = |n: u32| rnd(n) as f32 / 10.0;
                let (a, b) = (s(5), s(5));
                tracks.push(match rnd(5) {
                    0 => serde_json::json!({ "kind": "draw_on", "from_s": a, "to_s": a + b, "easing": { "cubic_bezier": [0.2, -1.5, 0.8, 2.5] } }),
                    1 => serde_json::json!({ "kind": "draw_off", "from_s": a, "to_s": a + b }),
                    2 => serde_json::json!({ "kind": "trace", "from_s": a, "to_s": a + b, "window": 0.1 + b }),
                    3 => serde_json::json!({ "kind": "fade", "keys": [ { "t": a, "opacity": b }, { "t": a + 0.3, "opacity": a, "easing": { "cubic_bezier": [0.2, -1.5, 0.8, 2.5] } } ] }),
                    _ => serde_json::json!({ "kind": "transform", "keys": [ { "t": a, "scale": 1.0 + b, "rotate_deg": b * 700.0 }, { "t": a + 0.4, "scale": 0.2, "skew_deg": 40 } ] }),
                });
            }
            for f in frames(svg, &recipe(1.0, serde_json::Value::Array(tracks.clone()))) {
                assert!(f.iter().all(|p| p.r <= source.0 && p.g <= source.1 && p.b <= source.2), "{tracks:?}");
                assert!(f.iter().all(|p| p.x.abs() <= 1.0 && p.y.abs() <= 1.0), "{tracks:?}");
            }
        }
    }

    #[test]
    fn art_that_leaves_the_field_goes_dark_there() {
        let r = recipe(1.0, serde_json::json!([{ "kind": "transform", "keys": [ { "t": 0, "translate": [0, 0] }, { "t": 1, "translate": [1.0, 0] } ] }]));
        let b = bake(LINE, &r, PPS).unwrap();
        assert!(b.frames.iter().flatten().all(|p| p.x <= 1.0));
        let edge = lit(&b.frames[9]).iter().filter(|p| p.x > 0.999).count();
        assert!(edge <= 1, "{edge} lit points piled up on the edge");
        assert!(b.warnings.iter().any(|w| w.starts_with("frames 7 to 10: art moves outside")), "{:?}", b.warnings);
    }

    #[test]
    fn dashes_split_the_path_as_drawn() {
        // 100 long: on 20, off 30, on 20, off 30.
        let svg = r##"<svg viewBox="0 0 100 100"><path d="M0,50 L100,50" stroke="#fff" stroke-dasharray="20 30"/></svg>"##;
        let f = &frames(svg, &recipe(0.1, serde_json::json!([])))[0];
        let xs: Vec<f32> = lit(f).iter().map(|p| p.x).collect();
        assert!(xs.iter().all(|x| (-0.501..=-0.299).contains(x) || (-0.001..=0.201).contains(x)), "{xs:?}");
        assert!(xs.iter().any(|x| *x < -0.4) && xs.iter().any(|x| *x > 0.1));
        // The still importer never looked at dashes and still does not.
        let still = crate::clip::load_files(vec![crate::clip::SourceFile { name: "d.svg".into(), bytes: svg.as_bytes().to_vec() }], Default::default()).unwrap();
        assert!(lit(&still.frames[0]).iter().any(|p| p.x > -0.29 && p.x < -0.01));
    }

    #[test]
    fn dash_offsets_path_length_and_scaled_shapes() {
        let windows = |attrs: &str| {
            let svg = format!(r##"<svg><path d="M0,0 L100,0" stroke="#fff" {attrs}/></svg>"##);
            import_tagged(&parse_xml(&svg).unwrap(), None).unwrap().paths[0].dashes.clone()
        };
        assert_eq!(windows(""), None);
        assert_eq!(windows(r#"stroke-dasharray="none""#), None);
        assert_eq!(windows(r#"stroke-dasharray="5 -1""#), None);
        assert_eq!(windows(r#"stroke-dasharray="100" stroke-dashoffset="100""#), Some(vec![]), "the usual draw-on start");
        assert_eq!(windows(r#"stroke-dasharray="1" stroke-dashoffset="1" pathLength="1""#), Some(vec![]));
        assert_eq!(windows(r#"stroke-dasharray="1" stroke-dashoffset="0.75" pathLength="1""#), Some(vec![(0.0, 0.25)]));
        assert_eq!(windows(r#"stroke-dasharray="50" stroke-dashoffset="-25""#), Some(vec![(0.25, 0.75)]));
        // Dashes are measured before the transform, on each side of the corner.
        let svg = r##"<svg><path transform="scale(3 1)" d="M0,0 L10,0 L10,10" stroke="#fff" stroke-dasharray="10"/></svg>"##;
        let w = import_tagged(&parse_xml(svg).unwrap(), None).unwrap().paths[0].dashes.clone().unwrap();
        assert_eq!(w, [(0.0, 0.75)], "30 of 40 drawn units");
        let fine = r##"<svg><path d="M0,0 L100,0" stroke="#fff" stroke-dasharray="0.001"/></svg>"##;
        let t = import_tagged(&parse_xml(fine).unwrap(), None).unwrap();
        assert_eq!(t.paths[0].dashes, None);
        assert!(t.warnings.iter().any(|w| w.contains("drawn solid")), "{:?}", t.warnings);
    }

    #[test]
    fn paths_keep_their_key_and_ids_through_groups_and_use() {
        let svg = r##"<svg><defs><g id="part"><path id="leaf" d="M0,0 L1,0 M0,1 L1,1"/></g></defs><use id="left" href="#part"/><use href="#part" x="5"/></svg>"##;
        let t = import_tagged(&parse_xml(svg).unwrap(), None).unwrap();
        assert_eq!(t.paths.len(), 4);
        let keys: std::collections::HashSet<_> = t.paths.iter().map(|p| p.key.clone()).collect();
        assert_eq!(keys.len(), 4, "every copy is its own path");
        assert_eq!(t.paths[0].ids, ["left", "part", "leaf"]);
        assert_eq!(t.paths[2].ids, ["part", "leaf"]);
    }

    /// T203: the drawing's own motion, baked.
    fn own_motion(svg: &str) -> Baked {
        bake(svg, &MotionRecipe { fps: 10.0, ..MotionRecipe::default() }, PPS).unwrap()
    }

    #[test]
    fn a_moving_drawing_keeps_its_place_and_needs_no_id() {
        // 20 wide, x from 0 to 80 of 100: laser x starts at -0.5 and moves 0.08 a frame.
        let b = own_motion(r##"<svg viewBox="0 0 100 100"><rect y="40" width="20" height="20" stroke="#fff"><animate attributeName="x" from="0" to="80" dur="1s" repeatCount="indefinite"/></rect></svg>"##);
        assert_eq!((b.duration_s, b.frames.len()), (1.0, 10));
        for (i, f) in b.frames.iter().enumerate() {
            let (x0, x1) = lit_x(f);
            let want = -0.5 + 0.08 * i as f32;
            assert!(close(x0, want) && close(x1, want + 0.2), "frame {i}: {x0} {x1}");
        }
        assert_eq!(b.warnings, Vec::<String>::new());
        // Without a viewBox the whole trip sets the frame, not each frame alone.
        let b = own_motion(r##"<svg><line y2="10" stroke="#fff"><animate attributeName="x1" values="0;100" dur="1s"/><animate attributeName="x2" values="0;100" dur="1s"/></line></svg>"##);
        assert!(close(lit_x(&b.frames[0]).0, -0.5) && close(lit_x(&b.frames[9]).0, 0.5));
    }

    #[test]
    fn a_growing_shape_keeps_its_point_spacing_and_a_late_one_its_turn() {
        let b = own_motion(r##"<svg viewBox="0 0 100 100"><path d="M0,50 H1" stroke="#fff"><animate attributeName="d" values="M0,50 H1;M0,50 H100" dur="1s" fill="freeze"/></path>
            <path d="M0,60 H100" stroke="#f00" display="none"><set attributeName="display" to="inline" begin="0.5s"/></path></svg>"##);
        assert!(b.frames.iter().all(|f| f.len() <= 520), "{:?}", b.frames.iter().map(Vec::len).collect::<Vec<_>>());
        let n = |f: &[LaserPoint], red: bool| lit(f).iter().filter(|p| (p.g == 0) == red).count();
        assert!(n(&b.frames[8], false) > 3 * n(&b.frames[2], false));
        assert_eq!((n(&b.frames[4], true), n(&b.frames[5], true) > 100), (0, true));
    }

    #[test]
    fn the_common_line_drawing_trick_draws_on() {
        for (extra, dash) in [("", "100"), ("pathLength=\"1\"", "1")] {
            let b = own_motion(&format!(r##"<svg viewBox="0 0 100 100"><path d="M0,50 H100" stroke="#fff" {extra} stroke-dasharray="{dash}" stroke-dashoffset="{dash}"><animate attributeName="stroke-dashoffset" to="0" dur="1s" fill="freeze"/></path></svg>"##));
            assert!(lit(&b.frames[0]).is_empty(), "{extra}");
            for (i, f) in b.frames.iter().enumerate().skip(1) {
                let (a, z) = lit_x(f);
                assert!(close(a, -0.5) && close(z, -0.5 + i as f32 / 10.0), "{extra} frame {i}: {a} {z}");
            }
        }
    }

    #[test]
    fn a_recipe_adds_to_the_drawings_own_motion() {
        let svg = r##"<svg viewBox="0 0 100 100"><g id="box"><path d="M0,50 H50" stroke="#fff"><animateTransform attributeName="transform" type="translate" to="50" dur="1s" fill="freeze"/></path></g></svg>"##;
        let b = bake(svg, &recipe(1.0, serde_json::json!([{ "target": "#box", "kind": "draw_on", "from_s": 0, "to_s": 1 }])), PPS).unwrap();
        let (a, z) = lit_x(&b.frames[5]);
        assert!(close(a, -0.25) && close(z, 0.0), "moved half way, half drawn: {a} {z}");
        assert!(b.warnings.is_empty(), "{:?}", b.warnings);
    }

    #[test]
    fn unsupported_timing_warns_and_still_bakes() {
        let b = own_motion(r##"<svg viewBox="0 0 100 100"><path d="M0,50 H100" stroke="#fff"><animate attributeName="opacity" to="0" begin="click" dur="1s"/></path></svg>"##);
        assert_eq!(b.frames.len(), 1);
        assert!(lit(&b.frames[0]).len() > 400);
        assert!(b.warnings.iter().any(|w| w.contains("begin=\"click\"")), "{:?}", b.warnings);
        let b = own_motion(r##"<svg viewBox="0 0 9 9"><path d="M0,5 H9" stroke="#fff"><animate attributeName="opacity" to="0" dur="2min"/></path></svg>"##);
        assert_eq!(b.duration_s, 60.0);
        assert!(b.warnings.iter().any(|w| w.contains("cut at 60 s")), "{:?}", b.warnings);
        // CSS animations and scripts are named too, not dropped in silence.
        let b = own_motion(r##"<svg viewBox="0 0 9 9"><style>@keyframes spin { to { opacity: 0 } }</style><script>go()</script><path d="M0,5 H9" stroke="#fff"/></svg>"##);
        for want in ["@keyframes", "<script>"] {
            assert!(b.warnings.iter().any(|w| w.contains(want)), "{want}: {:?}", b.warnings);
        }
    }

    /// S6: refused over 8,000 points, warned over 1,000 or under 20 Hz.
    #[test]
    fn frames_with_too_many_points_are_refused_or_warned_about() {
        let grow = |to: f32, points: usize| {
            let mut r = recipe(1.0, serde_json::json!([{ "target": "logo", "kind": "transform", "keys": [ { "t": 0, "scale": 1 }, { "t": 1, "scale": to } ] }]));
            r.points_per_frame = points;
            r
        };
        let e = bake(LINE, &grow(1.5, 7_000), PPS).unwrap_err();
        assert!(e.starts_with("frame 4 has 8") && e.contains("limit 8000"), "{e}");
        assert!(bake(LINE, &grow(1.0, 8_000), PPS).is_ok());
        let w = |r: &MotionRecipe, pps: u32| bake(LINE, r, pps).unwrap().warnings;
        assert!(w(&grow(1.5, 500), PPS).is_empty());
        let big = w(&grow(1.25, 900), PPS);
        assert!(big.len() == 1 && big[0].starts_with("frames 6 to 10: over 1000 points"), "{big:?}");
        // At half the scan rate the same frames redraw too slowly.
        let slow = w(&grow(1.0, 900), 12_500);
        assert!(slow.len() == 1 && slow[0].starts_with("frames 1 to 10: redrawn less than 20 times a second at 12500"), "{slow:?}");
    }

    #[test]
    fn the_dry_run_names_the_frames_a_guard_would_blank() {
        let cfg = SafetyConfig::default();
        let run = |svg: &str, r: &MotionRecipe, cfg: &SafetyConfig| {
            let b = bake(svg, r, PPS).unwrap();
            dry_run(&b.frames, b.fps, cfg, PPS)
        };
        // The first frames of a slow draw-on are little more than a dot. The very
        // first is too short to add up to a dwell.
        let mut slow = recipe(10.0, serde_json::json!([{ "kind": "draw_on", "from_s": 0, "to_s": 10 }]));
        slow.fps = 25.0;
        let w = run(LINE, &slow, &cfg);
        assert!(w.len() == 1 && w[0].starts_with("frames 3 to ") && w[0].contains("dwell guard"), "{w:?}");
        let whole = recipe(0.5, serde_json::json!([]));
        assert_eq!(run(LINE, &whole, &cfg), Vec::<String>::new());
        assert_eq!(run(LINE, &whole, &SafetyConfig { brightness_cap: 0.0, ..cfg.clone() }), Vec::<String>::new(), "a dimmer at 0 is not a blanked frame");
        // The line moves up into a keep-out zone, then out of the keep-in zone.
        let up = recipe(1.0, serde_json::json!([{ "target": "logo", "kind": "transform", "keys": [ { "t": 0, "translate": [0, 0] }, { "t": 1, "translate": [0, 1] } ] }]));
        let zone = ZoneRect { x_min: -0.6, x_max: 0.6, y_min: 0.15, y_max: 0.45, label: String::new() };
        let w = run(LINE, &up, &SafetyConfig { keep_out_masks: vec![zone], ..cfg.clone() });
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].starts_with("frames 3 to 5: ") && w[0].contains("keep-out"), "{w:?}");
        assert!(w[1].starts_with("frames 8 to 10: ") && w[1].contains("keep-in"), "{w:?}");
    }

    #[test]
    fn a_preview_is_the_baked_frame() {
        let mut r = MotionRecipe::from_json(SPEC_RECIPE.as_bytes()).unwrap();
        r.fps = 10.0;
        let all = frames(LINE, &r);
        for (t, i) in [(0.0, 0), (1.25, 12), (3.0, 30), (5.99, 59), (99.0, 59), (-1.0, 0), (f64::NAN, 0)] {
            let p = preview(LINE, &r, t).unwrap();
            assert_eq!((p.frame, p.frames, p.duration_s), (i, 60, 6.0));
            assert_eq!(bits(&[p.points]), bits(&all[i..=i]), "{t}");
        }
        // Through the filter: at the dimmer's level, and a dot goes dark.
        let cfg = SafetyConfig::default();
        let line = &all[30];
        let out = filtered(line, 10.0, &cfg, PPS);
        assert_eq!(out.len(), line.len());
        assert!(lit(&out).len() * 10 > lit(line).len() * 9);
        assert!(out.iter().all(|p| p.g as u32 * p.intensity as u32 / 65535 <= 6_554), "10 % dimmer");
        let dot = vec![LaserPoint::new(0.1, 0.1, 65535, 0, 0, 65535); 20];
        assert!(lit(&filtered(&dot, 10.0, &cfg, PPS)).is_empty());
    }

    #[test]
    fn inspect_lists_what_a_track_can_aim_at() {
        let svg = r##"<svg><defs><path id="unused" d="M0,0 H9"/></defs><g id="logo"><path id="a" d="M0,0 H30"/><line y2="10"><animate attributeName="y2" to="40" dur="3s"/></line></g><circle id="gone" r="0"/></svg>"##;
        let i = inspect(svg).unwrap();
        let row = |id: Option<&str>, tag: &str, depth, path_length, has_animation| Element { id: id.map(str::to_string), tag: tag.into(), depth, path_length, has_animation };
        assert_eq!(i.elements, [row(Some("logo"), "g", 0, 40.0, false), row(Some("a"), "path", 1, 30.0, false), row(None, "line", 1, 10.0, true)]);
        assert_eq!(i.animations, ["animate y2 on <line>"]);
        assert_eq!(i.duration_s, 3.0);
        assert!(inspect("<svg><g></svg>").unwrap_err().contains("XML error"));
    }

    #[test]
    fn easing_curves() {
        for e in [Easing::Linear, Easing::EaseIn, Easing::EaseOut, Easing::EaseInOut, Easing::Step, Easing::CubicBezier([0.42, 0.0, 0.58, 1.0])] {
            assert_eq!((e.at(0.0), e.at(1.0)), (0.0, 1.0), "{e:?}");
        }
        assert_eq!(Easing::EaseIn.at(0.5), 0.25);
        assert_eq!(Easing::EaseOut.at(0.5), 0.75);
        assert_eq!(Easing::Step.at(0.99), 0.0);
        // CSS `ease` at 0.25, 0.5 and 0.75.
        let ease = Easing::CubicBezier([0.25, 0.1, 0.25, 1.0]);
        for (x, y) in [(0.25, 0.4085), (0.5, 0.8024), (0.75, 0.9604)] {
            assert!((ease.at(x) - y).abs() < 1e-3, "{x}: {}", ease.at(x));
        }
        // Steepest legal curve.
        let y = Easing::CubicBezier([1.0, 0.0, 0.0, 1.0]).at(0.5);
        assert!((y - 0.5).abs() < 1e-4, "{y}");
    }

    #[test]
    fn a_held_motion_ends_on_the_whole_drawing() {
        let mut r = recipe(1.0, serde_json::json!([{ "kind": "draw_on", "from_s": 0, "to_s": 1 }]));
        assert_eq!(frames(LINE, &r).len(), 10);
        for mode in [Playback::Hold, Playback::Once, Playback::PingPong] {
            r.playback = mode;
            let f = frames(LINE, &r);
            assert_eq!(f.len(), 11);
            let (a, b) = lit_x(&f[10]);
            assert!(close(a, -0.5) && close(b, 0.5), "{mode:?}: {a} {b}");
        }
        // A trace or window that runs to the end is still on in the last frame.
        r.tracks = recipe(1.0, serde_json::json!([{ "kind": "trace", "from_s": 0, "to_s": 1 }, { "kind": "visible", "windows": [[0, 1]] }])).tracks;
        let (a, b) = lit_x(&frames(LINE, &r)[10]);
        assert!(close(a, 0.3) && close(b, 0.5), "{a} {b}");
        // Without a duration the tracks say how long it is.
        r.duration_s = None;
        assert_eq!(bake(LINE, &r, PPS).unwrap().duration_s, 1.0);
    }

    #[test]
    fn limits_and_bad_recipes_are_refused_with_the_reason() {
        let none = || serde_json::json!([]);
        let mut r = recipe(1.0, none());
        let refused = |svg: &str, r: &MotionRecipe, want: &str| {
            let e = bake(svg, r, PPS).unwrap_err();
            assert!(e.contains(want), "{e}");
        };
        r.duration_s = Some(60.1);
        refused(LINE, &r, "limit 60 s");
        r.duration_s = Some(60.0);
        r.fps = 30.0;
        refused(LINE, &r, "1800 frames (limit 1500)");
        r.fps = 25.0;
        assert_eq!(bake(LINE, &r, PPS).unwrap().frames.len(), MAX_MOTION_FRAMES);
        r.duration_s = Some(1.0);
        let many = |n: usize| format!("<svg>{}</svg>", r##"<line x2="9" stroke="#fff"/>"##.repeat(n));
        // One element fewer gets past that limit and meets the next one.
        assert!(bake(&many(1_999), &recipe(0.1, none()), PPS).unwrap_err().contains("points (limit 8000)"));
        refused(&many(2_000), &r, "2001 elements (limit 2000)");
        let e = bake_within(LINE, &r, PPS, Duration::ZERO).unwrap_err();
        assert!(e.contains("to bake"), "{e}");
        refused("<svg><text>hi</text></svg>", &r, "No drawable SVG shapes");

        for (track, want) in [
            (serde_json::json!({ "kind": "spin" }), "unknown variant"),
            (serde_json::json!({ "kind": "draw_on", "from_s": 2, "to_s": 1 }), "to_s after from_s"),
            (serde_json::json!({ "kind": "draw_on", "from_s": 0, "to_s": 1, "stagger_s": -1 }), "0 or more"),
            (serde_json::json!({ "kind": "trace", "from_s": 0, "to_s": 1, "window": 0 }), "window"),
            (serde_json::json!({ "kind": "fade", "keys": [] }), "at least one key"),
            (serde_json::json!({ "kind": "fade", "keys": [{ "t": 0, "opacity": 1.5 }] }), "opacity"),
            (serde_json::json!({ "kind": "fade", "keys": [{ "t": 1, "opacity": 1 }, { "t": 0, "opacity": 1 }] }), "time order"),
            (serde_json::json!({ "kind": "color", "keys": [{ "t": 0, "stroke": "mauveish" }] }), "'mauveish' is not a color"),
            (serde_json::json!({ "kind": "transform", "keys": [{ "t": 0, "scale": 1e39 }] }), ""),
            (serde_json::json!({ "kind": "transform", "keys": [{ "t": 0, "scale": 1, "scale_xy": [1, 1] }] }), "not both"),
            (serde_json::json!({ "kind": "draw_on", "from_s": 0, "to_s": 1, "easing": { "cubic_bezier": [2, 0, 1, 1] } }), "cubic_bezier"),
        ] {
            let json = serde_json::json!({ "format": RECIPE_FORMAT, "version": 1, "tracks": [track] }).to_string();
            let e = MotionRecipe::from_json(json.as_bytes()).unwrap_err();
            assert!(e.contains(want), "{json}: {e}");
        }
        assert!(MotionRecipe::from_json(br#"{"format":"lasercube-motion","version":2}"#).unwrap_err().contains("version 2"));
    }

    #[test]
    fn warnings_name_what_is_wrong() {
        let warnings = |tracks: serde_json::Value| bake(LINE, &recipe(1.0, tracks), PPS).unwrap().warnings;
        let key = serde_json::json!([{ "t": 0, "rotate_deg": 0 }, { "t": 1, "rotate_deg": 90 }]);
        let w = warnings(serde_json::json!([{ "target": "#lgo", "kind": "transform", "keys": key }]));
        assert_eq!(w, ["track 1: nothing in the drawing is called '#lgo'"]);
        let w = warnings(serde_json::json!([{ "kind": "transform", "keys": key }]));
        assert!(w.len() == 1 && w[0].contains("Rotate or Scale effect layer"), "{w:?}");
        assert!(warnings(serde_json::json!([{ "target": "logo", "kind": "transform", "keys": key }])).is_empty());
        assert_eq!(frame_ranges(&[0, 1, 2, 5]), "frames 1 to 3, 6");
        assert_eq!(frame_ranges(&[3]), "frame 4");
    }
}
