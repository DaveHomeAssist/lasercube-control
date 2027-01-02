//! Scanner path optimizer (T186): an opt-in profile that re-times a Show frame
//! so the mirrors can follow it. Off by default (`SafetyConfig::path_optimizer`);
//! off means no frame passes through here.
//!
//! The numbers are inferred (docs/research/v1-gen1-galvo-limits-path-optimizer.md),
//! not measured on a cube. T187 does that.
//!
//! What it does to a frame, in order:
//! - a lit step longer than `max_lit_step` is split; a blanked jump is redrawn in
//!   steps of `max_blank_step`, with `end_wait` dark samples before it leaves and
//!   `start_wait` after it lands;
//! - the ends of a line, and its corners by angle, are held until they have the
//!   asked number of extra samples (samples the frame already holds there count);
//! - a frame shorter than `min_frame_points` is slowed down evenly.
//!
//! What it never does:
//! - light a blanked gap, make up a colour (an added sample copies the one it
//!   leads to) or leave the bounds of its input;
//! - shorten a dark gap, so text that rests in the dark keeps its brightness;
//! - push a frame into flicker ([`FLICKER_HZ`]). A frame that would get there
//!   first loses samples that sit on a straight line between two others, which
//!   does not change its shape. If that is not enough it plays as drawn and
//!   [`Optimized::too_dense`] says so. Nothing is cut out of it.
//!
//! Runs on the finished Show frame, after effects, scene geometry and crossfade
//! and BEFORE [`crate::safety::SafetyFilter`], which stays the final authority.
//! The waits settle the mirrors; `PathTiming` lines light up with the mirrors.
//! The two are separate, and neither knows about the other.

use crate::safety::{is_lit, DEFAULT_MAX_PPS};
use laser_dac::LaserPoint;

/// A frame drawn less often than this visibly flickers (T82).
pub const FLICKER_HZ: u32 = 20;
/// Samples closer than this are the same spot.
const SAME_SPOT: f32 = 1e-5;
/// How far a dropped sample may sit off the line that replaces it: about one
/// step of the cube's 12-bit converters.
const STRAIGHT: f32 = 0.0005;
/// Most samples dropped in a row, so a frame of tiny steps stays cheap.
const THIN_MAX: usize = 32;
/// Keeps a right angle that is off by rounding in the right angle class.
const ANGLE_SLACK_DEG: f32 = 0.1;

/// Steps are in field units per sample, the larger of X and Y (each axis has
/// its own mirror). Counts are samples at 25,000 pps and shrink with the scan
/// rate, so a hold keeps its length in time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PathProfile {
    pub max_lit_step: f32,
    pub max_blank_step: f32,
    /// Dark samples where a line starts, before the light comes on.
    pub start_wait: usize,
    /// Dark samples where a line ends, before the mirrors leave.
    pub end_wait: usize,
    /// Extra lit samples on the first and the last point of a line.
    pub start_dwell: usize,
    pub end_dwell: usize,
    /// Extra lit samples on a turn of under 15, 15 to 30, 30 to 90 and over 90
    /// degrees.
    pub corner_dwell: [usize; 4],
    pub min_frame_points: usize,
}

/// The starting defaults of T184, "Graphics" column.
pub const GRAPHICS: PathProfile = PathProfile {
    max_lit_step: 0.03,
    max_blank_step: 0.05,
    start_wait: 6,
    end_wait: 2,
    start_dwell: 2,
    end_dwell: 2,
    corner_dwell: [0, 1, 3, 5],
    min_frame_points: 200,
};

pub struct Optimized {
    pub points: Vec<LaserPoint>,
    /// The frame would have flickered, so `points` is the input, unchanged.
    pub too_dense: bool,
}

type Pos = (f32, f32);

fn pos(p: &LaserPoint) -> Pos {
    (p.x, p.y)
}

fn step(a: Pos, b: Pos) -> f32 {
    (b.0 - a.0).abs().max((b.1 - a.1).abs())
}

fn lerp(a: Pos, b: Pos, t: f32) -> Pos {
    // Clamped, so rounding never steps out of the bounds of the two.
    let mix = |a: f32, b: f32| (a + (b - a) * t).clamp(a.min(b), a.max(b));
    (mix(a.0, b.0), mix(a.1, b.1))
}

fn steps_for(distance: f32, max: f32) -> usize {
    // A hair of slack, so 0.3 / 0.03 is ten steps and not eleven.
    (distance / max - 1e-4).ceil().max(0.0) as usize
}

fn at(p: &LaserPoint, (x, y): Pos) -> LaserPoint {
    LaserPoint { x, y, ..*p }
}

/// Optimize one frame for `pps`.
pub fn optimize(points: Vec<LaserPoint>, pps: u32) -> Optimized {
    GRAPHICS.optimize(points, pps)
}

impl PathProfile {
    pub fn optimize(&self, points: Vec<LaserPoint>, pps: u32) -> Optimized {
        let sound = |p: &LaserPoint| p.x.abs() <= 1.0 && p.y.abs() <= 1.0;
        // Nothing to draw, or coordinates only the SafetyFilter should judge.
        if !points.iter().any(is_lit) || !points.iter().all(sound) {
            return Optimized { points, too_dense: false };
        }
        let limit = (pps / FLICKER_HZ) as usize;
        match self.build(&points, pps, limit).or_else(|| self.build(&self.thin(&points), pps, limit)) {
            Some(points) => Optimized { points, too_dense: false },
            None => Optimized { points, too_dense: true },
        }
    }

    /// A count at 25,000 pps as samples at `pps`.
    fn samples(&self, count: usize, pps: u32) -> usize {
        let full = DEFAULT_MAX_PPS as usize;
        (count * (pps as usize).min(full)).div_ceil(full)
    }

    fn corner_class(&self, before: Pos, here: Pos, after: Pos) -> usize {
        let (ax, ay) = (here.0 - before.0, here.1 - before.1);
        let (bx, by) = (after.0 - here.0, after.1 - here.1);
        let turn = (ax * by - ay * bx).atan2(ax * bx + ay * by).abs().to_degrees();
        let limits = [15.0, 30.0, 90.0 + ANGLE_SLACK_DEG];
        self.corner_dwell[match turn {
            t if t < limits[0] => 0,
            t if t < limits[1] => 1,
            t if t <= limits[2] => 2,
            _ => 3,
        }]
    }

    /// The optimized frame, or `None` when it needs more than `limit` points.
    fn build(&self, src: &[LaserPoint], pps: u32, limit: usize) -> Option<Vec<LaserPoint>> {
        // Start at a line's first lit sample, so the frame's own seam is
        // either inside a dark gap or between two lit samples.
        let n = src.len();
        let first = (0..n).find(|&i| is_lit(&src[i]) && !is_lit(&src[(i + n - 1) % n])).unwrap_or(0);
        let src: Vec<LaserPoint> = (0..n).map(|i| src[(first + i) % n]).collect();

        // Lit runs, each with the dark samples that follow it.
        let mut runs: Vec<(&[LaserPoint], usize)> = Vec::new();
        let mut i = 0;
        while i < n {
            let lit = src[i..].iter().take_while(|p| is_lit(p)).count();
            let dark = src[i + lit..].iter().take_while(|p| !is_lit(p)).count();
            runs.push((&src[i..i + lit], dark));
            i += lit + dark;
        }
        // No dark sample at all and the ends meet: a loop, drawn without a stop.
        // Ends that do not meet are two line ends: the way back is a jump.
        let ring = runs.len() == 1 && runs[0].1 == 0 && step(pos(&src[n - 1]), pos(&src[0])) <= self.max_lit_step;

        let scaled = |c| self.samples(c, pps);
        let (start_wait, end_wait) = (scaled(self.start_wait), scaled(self.end_wait));
        let mut out: Vec<LaserPoint> = Vec::with_capacity(limit.min(4 * n + 200));
        if !ring {
            out.extend(std::iter::repeat_n(LaserPoint::blanked(src[0].x, src[0].y), start_wait));
        }
        for (r, &(run, dark)) in runs.iter().enumerate() {
            self.draw_run(run, ring, pps, limit, &mut out)?;
            if ring {
                break;
            }
            let (from, to) = (pos(&run[run.len() - 1]), pos(&runs[(r + 1) % runs.len()].0[0]));
            let waits = start_wait + end_wait;
            let travel = steps_for(step(from, to), self.max_blank_step).max(dark.saturating_sub(waits));
            if out.len() + waits + travel > limit + start_wait {
                return None;
            }
            out.extend(std::iter::repeat_n(LaserPoint::blanked(from.0, from.1), end_wait));
            out.extend((1..=travel).map(|i| {
                let (x, y) = lerp(from, to, i as f32 / travel as f32);
                LaserPoint::blanked(x, y)
            }));
            if r + 1 < runs.len() {
                out.extend(std::iter::repeat_n(LaserPoint::blanked(to.0, to.1), start_wait));
            }
        }
        slow_down(&mut out, scaled(self.min_frame_points));
        (out.len() <= limit).then_some(out)
    }

    /// One lit run: every sample of it, the steps between them split, and the
    /// holds on its ends and corners.
    fn draw_run(&self, run: &[LaserPoint], ring: bool, pps: u32, limit: usize, out: &mut Vec<LaserPoint>) -> Option<()> {
        // Spots: samples in a row on the same place.
        let mut spots: Vec<&[LaserPoint]> = Vec::new();
        let mut from = 0;
        for i in 1..=run.len() {
            if i == run.len() || step(pos(&run[from]), pos(&run[i])) > SAME_SPOT {
                spots.push(&run[from..i]);
                from = i;
            }
        }
        let last = spots.len() - 1;
        let place = |s: usize| pos(&spots[s][0]);
        // A loop whose last spot is its first again: one corner, held once.
        let doubled = ring && last > 0 && step(place(last), place(0)) <= SAME_SPOT;
        for (s, spot) in spots.iter().enumerate() {
            let held = spot.len() - 1;
            let (want, held) = if ring {
                let around = last + 1 - usize::from(doubled);
                if around < 3 || (doubled && s == last) {
                    (0, held)
                } else {
                    let held = held + if doubled && s == 0 { spots[last].len() } else { 0 };
                    (self.corner_class(place((s + around - 1) % around), place(s), place((s + 1) % around)), held)
                }
            } else if s == 0 || s == last {
                let ends = [(s == 0, self.start_dwell), (s == last, self.end_dwell)];
                (ends.iter().filter(|e| e.0).map(|e| e.1).sum(), held)
            } else {
                (self.corner_class(place(s - 1), place(s), place(s + 1)), held)
            };
            let split = if s == 0 { 1 } else { steps_for(step(place(s - 1), place(s)), self.max_lit_step).max(1) };
            let hold = self.samples(want, pps).saturating_sub(held);
            if out.len() + split + spot.len() + hold > limit + 1 {
                return None;
            }
            for i in 1..split {
                out.push(at(&spot[0], lerp(place(s - 1), place(s), i as f32 / split as f32)));
            }
            out.extend_from_slice(spot);
            out.extend(std::iter::repeat_n(spot[spot.len() - 1], hold));
        }
        Some(())
    }

    /// Without the samples that only repeat a straight line: same color on both
    /// sides, no hold, and the step that replaces them within `max_lit_step`.
    fn thin(&self, src: &[LaserPoint]) -> Vec<LaserPoint> {
        let ink = |p: &LaserPoint| (p.r, p.g, p.b, p.intensity);
        let mut out: Vec<LaserPoint> = Vec::with_capacity(src.len());
        let mut kept = 0; // index of the last sample in `out`
        for i in 0..src.len() {
            let drop = i > 0 && i + 1 < src.len() && i - kept < THIN_MAX && {
                let (a, b) = (&src[kept], &src[i + 1]);
                let plain = |p: &LaserPoint| is_lit(p) && ink(p) == ink(a);
                let (pa, pb) = (pos(a), pos(b));
                let off_line = |p: &LaserPoint| {
                    let (dx, dy) = (pb.0 - pa.0, pb.1 - pa.1);
                    let t = ((p.x - pa.0) * dx + (p.y - pa.1) * dy) / (dx * dx + dy * dy).max(1e-12);
                    step(pos(p), lerp(pa, pb, t.clamp(0.0, 1.0))) > STRAIGHT
                };
                src[kept..=i + 1].iter().all(plain)
                    && step(pa, pb) <= self.max_lit_step
                    && step(pos(&src[i - 1]), pos(&src[i])) > SAME_SPOT
                    && step(pos(&src[i]), pb) > SAME_SPOT
                    && !src[kept + 1..=i].iter().any(off_line)
            };
            if !drop {
                out.push(src[i]);
                kept = i;
            }
        }
        out
    }
}

/// Bring a short frame to `min` samples by drawing all of its light slower by
/// the same factor. The dark samples stay as they are: with dark padding a tiny
/// shape would stay on for longer before the dwell guard (which counts lit
/// samples) takes it dark (T286).
fn slow_down(frame: &mut Vec<LaserPoint>, min: usize) {
    let lit = frame.iter().filter(|p| is_lit(p)).count();
    let extra = min.saturating_sub(frame.len());
    if extra == 0 || lit == 0 {
        return;
    }
    let mut out: Vec<LaserPoint> = Vec::with_capacity(min);
    let mut seen = 0;
    for p in frame.iter() {
        if is_lit(p) {
            let add = (seen + 1) * extra / lit - seen * extra / lit;
            seen += 1;
            let from = out.last().filter(|q| is_lit(q)).map_or(pos(p), pos);
            for i in 1..=add {
                out.push(at(p, lerp(from, pos(p), i as f32 / (add + 1) as f32)));
            }
        }
        out.push(*p);
    }
    *frame = out;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::{load_files, Clip, ClipOptions, SourceFile};
    use crate::crossfade::{blend_frames, ActiveCrossfade};
    use crate::media::MediaRef;
    use crate::patterns::{generate_pattern, PatternKind};
    use crate::safety::{OutputState, PathTiming, SafetyConfig, SafetyFilter, SharedSafety, ZoneRect};
    use crate::server::{AppState, PlayingMedia};
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const PPS: u32 = DEFAULT_MAX_PPS;
    const W: u16 = 65535;
    const EPS: f32 = 1e-5;
    const BUILT_INS: [PatternKind; 9] = [
        PatternKind::TestGrid,
        PatternKind::Circle,
        PatternKind::HorizonFan,
        PatternKind::Tunnel,
        PatternKind::LiquidSheet,
        PatternKind::Polygon,
        PatternKind::RgbBars,
        PatternKind::VectorText,
        PatternKind::IldaTest,
    ];
    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 200 200"><g fill="none">
        <rect x="30" y="30" width="60" height="60" stroke="#ff0000"/><circle cx="140" cy="140" r="30" stroke="#00ff00"/></g></svg>"##;

    fn white(x: f32, y: f32) -> LaserPoint {
        LaserPoint::new(x, y, W, W, W, W)
    }

    /// A line through `corners`, one sample on each, dark before and after.
    fn line(corners: &[Pos]) -> Vec<LaserPoint> {
        let dark = |&(x, y): &Pos| LaserPoint::blanked(x, y);
        let mut v = vec![dark(&corners[0])];
        v.extend(corners.iter().map(|&(x, y)| white(x, y)));
        v.push(dark(&corners[corners.len() - 1]));
        v
    }

    /// No slow-down, so counts are the ones the profile asked for.
    fn plain() -> PathProfile {
        PathProfile { min_frame_points: 0, ..GRAPHICS }
    }

    fn lit_on(f: &[LaserPoint], x: f32, y: f32) -> usize {
        f.iter().filter(|p| is_lit(p) && step(pos(p), (x, y)) <= EPS).count()
    }

    /// Largest lit and dark step, the repeat of the frame included.
    fn steps(f: &[LaserPoint]) -> (f32, f32) {
        let (mut lit, mut dark) = (0.0f32, 0.0f32);
        for i in 0..f.len() {
            let (a, b) = (&f[i], &f[(i + 1) % f.len()]);
            let d = step(pos(a), pos(b));
            if is_lit(a) && is_lit(b) { lit = lit.max(d) } else { dark = dark.max(d) }
        }
        (lit, dark)
    }

    fn assert_limits(f: &[LaserPoint], what: &str) {
        let (lit, dark) = steps(f);
        assert!(lit <= GRAPHICS.max_lit_step + EPS, "{what}: lit step {lit}");
        assert!(dark <= GRAPHICS.max_blank_step + EPS, "{what}: dark step {dark}");
    }

    type Ink = (u16, u16, u16, u16);
    fn inks(f: &[LaserPoint]) -> BTreeSet<Ink> {
        f.iter().filter(|p| is_lit(p)).map(|p| (p.r, p.g, p.b, p.intensity)).collect()
    }

    /// Dark gaps in the repeating frame.
    fn gaps(f: &[LaserPoint]) -> usize {
        (0..f.len()).filter(|&i| is_lit(&f[i]) && !is_lit(&f[(i + 1) % f.len()])).count()
    }

    fn assert_same_picture(src: &[LaserPoint], out: &[LaserPoint], what: &str) {
        assert_eq!(inks(src), inks(out), "{what}: colors");
        assert_eq!(gaps(src).max(gaps(out).min(1)), gaps(out), "{what}: dark gaps");
        for axis in [|p: &LaserPoint| p.x, |p: &LaserPoint| p.y] {
            let ends = |f: &[LaserPoint]| f.iter().filter(|p| is_lit(p)).map(axis).fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v), b.max(v)));
            assert_eq!(ends(src), ends(out), "{what}: lit bounds");
            assert!(out.iter().map(axis).all(|v| v >= ends(src).0 && v <= ends(src).1), "{what}: left the picture");
        }
        // Every added lit sample sits on a line the input already lights.
        let lit_lines: Vec<(Pos, Pos)> = (0..src.len())
            .filter(|&i| is_lit(&src[i]))
            .map(|i| {
                let before = &src[(i + src.len() - 1) % src.len()];
                (if is_lit(before) { pos(before) } else { pos(&src[i]) }, pos(&src[i]))
            })
            .collect();
        for p in out.iter().filter(|p| is_lit(p)) {
            let near = |&(a, b): &(Pos, Pos)| {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let t = (((p.x - a.0) * dx + (p.y - a.1) * dy) / (dx * dx + dy * dy).max(1e-12)).clamp(0.0, 1.0);
                step(pos(p), lerp(a, b, t)) < 2.0 * STRAIGHT
            };
            assert!(lit_lines.iter().any(near), "{what}: new light at {}, {}", p.x, p.y);
        }
    }

    fn svg_clip() -> Clip {
        let file = SourceFile { name: "art.svg".into(), bytes: SVG.into() };
        load_files(vec![file], ClipOptions::default()).unwrap()
    }

    /// A one-frame format 5 ILDA file: a coarse red square.
    fn ild_clip() -> Clip {
        let square: [(i16, i16, u8); 6] =
            [(-9000, 9000, 0x40), (-9000, 9000, 0), (9000, 9000, 0), (9000, -9000, 0), (-9000, -9000, 0), (-9000, 9000, 0x80)];
        let mut b = b"ILDA\0\0\0\x05CLIP    TEST    \0\x06\0\0\0\x01\0\0".to_vec();
        for (x, y, status) in square {
            b.extend([x.to_be_bytes(), y.to_be_bytes()].concat());
            b.extend([status, 0, 0, 255]);
        }
        load_files(vec![SourceFile { name: "a.ild".into(), bytes: b }], ClipOptions::default()).unwrap()
    }

    fn text_clip() -> Clip {
        let recipe = serde_json::json!({ "text": "LASER", "color": "#00ff50", "size": 0.9, "secs": 2.0 });
        crate::text_clip::bake(&serde_json::from_value(recipe).unwrap()).unwrap()
    }

    /// An engine with the pattern clock held at 0.
    fn engine(on: bool) -> Arc<AppState> {
        let state = AppState::new(false, 0);
        state.inner.lock().unwrap().start_time = Instant::now() + Duration::from_secs(3600);
        set_optimizer(&state, on);
        state
    }

    fn set_optimizer(state: &AppState, on: bool) {
        state.safety.set_config(SafetyConfig { path_optimizer: on, ..state.safety.config() });
    }

    fn show(state: &AppState, kind: PatternKind) {
        let mut inner = state.inner.lock().unwrap();
        inner.pattern = kind;
        inner.playing = None;
    }

    fn play(state: &AppState, clip: Clip) {
        let mut inner = state.inner.lock().unwrap();
        inner.pattern = PatternKind::Clip;
        let media = MediaRef { id: "0123456789ab".into(), name: clip.name.clone() };
        inner.playing = Some(PlayingMedia { media, clip: Arc::new(clip), started_at: Instant::now(), changed: false });
    }

    fn lit_filter(cfg: SafetyConfig) -> (SafetyFilter, SharedSafety) {
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        (SafetyFilter::new(shared.clone()), shared)
    }

    // ---- One test per parameter ----

    #[test]
    fn max_lit_step_splits_long_lit_steps() {
        let src = line(&[(-0.3, 0.0), (0.3, 0.0)]);
        let out = plain().optimize(src.clone(), PPS).points;
        let (lit, _) = steps(&out);
        assert!(lit <= 0.03 + EPS && lit > 0.029, "{lit}");
        // 20 steps, and 2 extra on each end.
        assert_eq!(out.iter().filter(|p| is_lit(p)).count(), 21 + 4);
        let wide = PathProfile { max_lit_step: 0.06, ..plain() }.optimize(src, PPS).points;
        assert_eq!(wide.iter().filter(|p| is_lit(p)).count(), 11 + 4);
    }

    #[test]
    fn max_blank_step_scales_a_jump_with_its_length() {
        let two = |gap: f32| {
            let mut v = line(&[(-0.5, 0.0), (-0.48, 0.0)]);
            v.extend(line(&[(-0.48 + gap, 0.0), (-0.5 + gap, 0.0)]));
            plain().optimize(v, PPS).points
        };
        let dark = |f: &[LaserPoint]| f.iter().filter(|p| !is_lit(p)).count();
        for (gap, there, back) in [(0.5, 10, 10), (1.0, 20, 20)] {
            let f = two(gap);
            assert!(steps(&f).1 <= 0.05 + EPS, "{gap}: {}", steps(&f).1);
            assert_eq!(dark(&f), there + back + 2 * (6 + 2), "{gap}");
        }
    }

    #[test]
    fn start_wait_and_end_wait_hold_the_mirrors_dark() {
        let mut src = line(&[(-0.4, 0.0), (-0.2, 0.0)]);
        src.extend(line(&[(0.2, 0.1), (0.4, 0.1)]));
        let out = plain().optimize(src, PPS).points;
        let dark_on = |x, y| out.iter().filter(|p| !is_lit(p) && step(pos(p), (x, y)) <= EPS).count();
        // The last step of a jump lands on the start, then 6 wait.
        assert_eq!((dark_on(0.2, 0.1), dark_on(-0.4, 0.0)), (1 + 6, 1 + 6));
        assert_eq!((dark_on(-0.2, 0.0), dark_on(0.4, 0.1)), (2, 2));
        assert!(out[..6].iter().all(|p| !is_lit(p) && pos(p) == (-0.4, 0.0)) && is_lit(&out[6]), "a frame starts settled");
    }

    #[test]
    fn start_dwell_and_end_dwell_hold_the_line_ends_lit() {
        let src = line(&[(-0.3, 0.0), (0.3, 0.0)]);
        let ends = |p: PathProfile, src: &[LaserPoint]| {
            let f = p.optimize(src.to_vec(), PPS).points;
            (lit_on(&f, -0.3, 0.0), lit_on(&f, 0.3, 0.0))
        };
        assert_eq!(ends(plain(), &src), (3, 3));
        assert_eq!(ends(PathProfile { start_dwell: 4, ..plain() }, &src), (5, 3));
        assert_eq!(ends(PathProfile { end_dwell: 0, ..plain() }, &src), (3, 1));
        // A hold the frame already has counts, and is never cut.
        let mut held = src.clone();
        held.splice(1..1, [white(-0.3, 0.0); 9]);
        assert_eq!(ends(plain(), &held), (10, 3));
    }

    #[test]
    fn corner_dwell_follows_the_angle() {
        for (deg, extra) in [(0.0, 0), (10.0, 0), (20.0, 1), (29.0, 1), (45.0, 3), (90.0, 3), (100.0, 5), (180.0, 5)] {
            for side in [1.0f32, -1.0] {
                let a = (side * deg as f32).to_radians();
                let src = line(&[(-0.2, 0.0), (0.0, 0.0), (0.1 * a.cos(), 0.1 * a.sin())]);
                let out = plain().optimize(src, PPS).points;
                assert_eq!(lit_on(&out, 0.0, 0.0), 1 + extra, "{deg} degrees");
            }
        }
    }

    #[test]
    fn min_frame_points_slows_a_short_frame_evenly() {
        let src = line(&[(-0.1, 0.0), (0.1, 0.0)]);
        let short = plain().optimize(src.clone(), PPS).points;
        let out = optimize(src.clone(), PPS).points;
        assert_eq!(out.len(), 200);
        let dark = |f: &[LaserPoint]| f.iter().filter(|p| !is_lit(p)).count();
        assert_eq!(dark(&out), dark(&short), "only the light is slowed");
        assert_same_picture(&src, &out, "slowed line");
        // 8 ms is 100 samples at half the rate.
        assert_eq!(optimize(src, PPS / 2).points.len(), 100);
        // A longer frame is left at its own length.
        let long = generate_pattern(PatternKind::TestGrid, 0.0);
        assert_eq!(optimize(long.clone(), PPS).points, plain().optimize(long, PPS).points);
    }

    #[test]
    fn counts_keep_their_time_at_a_lower_rate() {
        let p = plain();
        assert_eq!([PPS, PPS / 2, 1_000].map(|r| p.samples(6, r)), [6, 3, 1]);
        assert_eq!([PPS, PPS / 2, 1_000].map(|r| p.samples(0, r)), [0, 0, 0]);
    }

    // ---- The picture ----

    #[test]
    fn built_ins_keep_their_picture_and_fit_500_points() {
        for kind in BUILT_INS {
            for k in 0..40 {
                let src = generate_pattern(kind, k as f32 / 40.0);
                let o = optimize(src.clone(), PPS);
                let what = format!("{kind:?} {k}");
                assert!(!o.too_dense, "{what}");
                assert!((200..=500).contains(&o.points.len()), "{what}: {} points", o.points.len());
                assert_limits(&o.points, &what);
                assert_same_picture(&src, &o.points, &what);
            }
        }
    }

    #[test]
    fn a_dark_gap_is_never_shortened() {
        let mut src = line(&[(-0.1, 0.0), (0.1, 0.0)]);
        src.extend([LaserPoint::blanked(0.1, 0.0); 300]);
        let out = optimize(src.clone(), PPS).points;
        assert_eq!(out.iter().filter(|p| !is_lit(p)).count(), 302);
    }

    #[test]
    fn a_lit_frame_with_apart_ends_goes_back_dark() {
        let src = vec![white(-0.4, 0.0), white(0.4, 0.0)];
        let out = optimize(src, PPS).points;
        assert_limits(&out, "open line");
        assert_eq!(gaps(&out), 1);
    }

    #[test]
    fn dark_and_out_of_field_frames_pass_untouched() {
        let odd = [f32::NAN, f32::INFINITY, 1e30, 1.5].map(|x| vec![white(x, 0.0), white(0.0, 0.0)]);
        let dark = vec![LaserPoint::blanked(0.2, 0.2); 3];
        for src in odd.into_iter().chain([dark, Vec::new()]) {
            let o = optimize(src.clone(), PPS);
            assert_eq!(format!("{:?}", o.points), format!("{src:?}"));
            assert!(!o.too_dense);
        }
    }

    #[test]
    fn a_dense_frame_is_thinned_or_plays_as_drawn_but_never_flickers_more() {
        // 1,201 samples on one line: straight ones go, the shape stays.
        let mut fine = vec![LaserPoint::blanked(-0.5, 0.0)];
        fine.extend((0..=1_200).map(|i| white(-0.5 + i as f32 / 1_200.0, 0.0)));
        fine.extend([LaserPoint::blanked(0.5, 0.0); 30]);
        let o = optimize(fine.clone(), PPS);
        assert!(!o.too_dense && o.points.len() <= 1_250, "{}", o.points.len());
        assert_limits(&o.points, "fine line");
        assert_same_picture(&fine, &o.points, "fine line");

        // 150 separate strokes: nothing to thin. Left exactly as drawn.
        let mut busy = Vec::new();
        for i in 0..150 {
            let (x, y) = (-0.5 + (i % 15) as f32 / 15.0, -0.4 + (i / 15) as f32 / 12.0);
            busy.extend(line(&[(x, y), (x + 0.03, y)]));
        }
        let o = optimize(busy.clone(), PPS);
        assert!(o.too_dense);
        assert_eq!(o.points, busy);
    }

    #[test]
    fn crossfades_keep_the_limits_or_play_as_blended() {
        let mut dense = 0;
        for a in BUILT_INS {
            for b in BUILT_INS {
                for t in [0.1, 0.5, 0.9] {
                    let src = blend_frames(&generate_pattern(a, 0.2), &generate_pattern(b, 0.2), t);
                    let o = optimize(src.clone(), PPS);
                    if o.too_dense {
                        dense += 1;
                        assert_eq!(o.points, src);
                    } else {
                        assert!(o.points.len() <= 1_250);
                        assert_limits(&o.points, &format!("{a:?} to {b:?} at {t}"));
                        assert_eq!(inks(&src), inks(&o.points));
                    }
                }
            }
        }
        println!("crossfades left as blended: {dense} of 243");
    }

    // ---- The guards ----

    #[test]
    fn the_guards_pass_ordinary_shapes_from_the_optimizer() {
        for pps in [PPS, 12_500] {
            for kind in BUILT_INS {
                // The whole field, so only the guards can take light away.
                let (mut filter, shared) = lit_filter(SafetyConfig { x_min: -1.0, x_max: 1.0, y_min: -1.0, y_max: 1.0, ..Default::default() });
                let (mut sent, mut kept) = (0, 0);
                for k in 0..60 {
                    let mut f = optimize(generate_pattern(kind, k as f32 / 240.0), pps).points;
                    sent += f.iter().filter(|p| is_lit(p)).count();
                    filter.apply(&mut f, pps);
                    kept += f.iter().filter(|p| is_lit(p)).count();
                }
                assert_eq!((shared.telemetry().dwell_blanked_points, kept), (0, sent), "{kind:?} at {pps}");
            }
        }
    }

    #[test]
    fn the_guards_take_no_more_from_moving_text_than_before() {
        for motion in ["still", "scroll", "words", "type", "write", "wave", "spin", "pulse"] {
            let recipe = serde_json::json!({ "text": "Hi LASER", "color": "#00ff50", "size": 0.9, "secs": 2.0, "motion": motion });
            let clip = crate::text_clip::bake(&serde_json::from_value(recipe).unwrap()).unwrap();
            let cut = |on: bool| {
                let (mut filter, shared) = lit_filter(SafetyConfig::default());
                let mut lit = 0;
                for f in clip.frames.iter() {
                    let f = if on { optimize(f.clone(), PPS).points } else { f.clone() };
                    for _ in 0..2 {
                        lit += f.iter().filter(|p| is_lit(p)).count();
                        filter.apply(&mut f.clone(), PPS);
                    }
                }
                shared.telemetry().dwell_blanked_points as f64 / lit as f64
            };
            let (off, on) = (cut(false), cut(true));
            assert!(on <= off + 0.005, "{motion}: {on:.4} of the light cut, {off:.4} without");
        }
    }

    #[test]
    fn a_lone_tiny_shape_still_goes_dark_after_10_ms() {
        let r = 0.004;
        let dot = line(&[(0.0, 0.0)]);
        let square = line(&[(-r, -r), (r, -r), (r, r), (-r, r), (-r, -r)]);
        for pps in [PPS, 5_000] {
            for (name, src) in [("dot", dot.clone()), ("square", square.clone())] {
                let frame = optimize(src, pps).points;
                let (mut filter, _) = lit_filter(SafetyConfig::default());
                let mut out: Vec<LaserPoint> = std::iter::repeat_n(frame, 40).flatten().collect();
                filter.apply(&mut out, pps);
                let limit = pps as usize / 100;
                assert_eq!(out.iter().filter(|p| is_lit(p)).count(), limit, "{name} at {pps}: 10 ms of light");
                let last = out.iter().rposition(is_lit).unwrap();
                assert!(last < limit * 13 / 10, "{name} at {pps}: dark {last} samples in");
            }
        }
    }

    #[test]
    fn the_hot_spot_guard_and_the_masks_still_cut_the_output() {
        // Two dots take turns: only the hot-spot guard sees that.
        let mut dots = line(&[(-0.1, 0.0)]);
        dots.extend(line(&[(0.1, 0.0)]));
        let (mut filter, shared) = lit_filter(SafetyConfig::default());
        let mut out: Vec<LaserPoint> = std::iter::repeat_n(optimize(dots, PPS).points, 20).flatten().collect();
        filter.apply(&mut out, PPS);
        assert!(shared.telemetry().dwell_blanked_points > 0);
        assert!(out[out.len() - 2_000..].iter().all(|p| !is_lit(p)), "stays dark");

        let mask = ZoneRect { label: "door".into(), x_min: -0.05, x_max: 0.05, y_min: -0.1, y_max: 0.1 };
        let (mut filter, _) = lit_filter(SafetyConfig { keep_out_masks: vec![mask.clone()], ..Default::default() });
        let mut out = optimize(line(&[(-0.3, 0.0), (0.3, 0.0)]), PPS).points;
        filter.apply(&mut out, PPS);
        assert!(out.iter().any(is_lit));
        assert!(out.iter().filter(|p| is_lit(p)).all(|p| !mask.contains(p.x, p.y)));
    }

    #[test]
    fn path_timing_shifts_the_optimized_frame_and_changes_no_wait() {
        let src = line(&[(-0.3, 0.0), (0.3, 0.0)]);
        let frame = optimize(src, PPS).points;
        let run = |shift: i16| {
            let timing = PathTiming { blanking_shift: shift, ..Default::default() };
            let (mut filter, _) = lit_filter(SafetyConfig { path_timing: timing, ..Default::default() });
            let mut out = frame.clone();
            filter.apply(&mut out, PPS);
            out
        };
        let (still, moved) = (run(0), run(4));
        let first = |f: &[LaserPoint]| f.iter().position(is_lit).unwrap();
        assert_eq!((first(&still), first(&moved)), (6, 10));
        assert!(still.iter().zip(&moved).all(|(a, b)| pos(a) == pos(b)), "the path is the same");
    }

    // ---- In the engine ----

    #[test]
    fn off_is_the_default_and_every_frame_is_byte_identical() {
        assert!(!SafetyConfig::default().path_optimizer);
        let bits = |f: &[LaserPoint]| -> Vec<_> { f.iter().map(|p| (p.x.to_bits(), p.y.to_bits(), p.r, p.g, p.b, p.intensity)).collect() };
        let state = AppState::new(false, 0);
        state.inner.lock().unwrap().start_time = Instant::now() + Duration::from_secs(3600);
        for kind in BUILT_INS.into_iter().chain([PatternKind::Blank]) {
            show(&state, kind);
            assert_eq!(bits(&state.current_raw_frame().0), bits(&generate_pattern(kind, 0.0)), "{kind:?}");
        }
        for clip in [text_clip(), ild_clip(), svg_clip()] {
            let (name, want) = (clip.name.clone(), clip.frames[0].clone());
            play(&state, clip);
            assert_eq!(bits(&state.current_raw_frame().0), bits(&want), "{name}");
        }
    }

    #[test]
    fn square_circle_and_text_meet_the_limits_as_the_filter_gets_them() {
        let state = engine(true);
        let mut cues: Vec<(&str, Vec<LaserPoint>)> = Vec::new();
        for (name, kind) in [("grid square", PatternKind::TestGrid), ("circle", PatternKind::Circle), ("LASER text", PatternKind::VectorText)] {
            show(&state, kind);
            cues.push((name, state.current_raw_frame().0));
        }
        let clip = |name: &str, body: &str| {
            let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><g fill="none" stroke="white">{body}</g></svg>"#);
            load_files(vec![SourceFile { name: name.into(), bytes: svg.into() }], ClipOptions::default()).unwrap()
        };
        for (name, clip) in [
            ("square", clip("s.svg", r#"<rect x="10" y="10" width="80" height="80"/>"#)),
            ("circle clip", clip("c.svg", r#"<circle cx="50" cy="50" r="40"/>"#)),
            ("text clip", text_clip()),
            ("svg", svg_clip()),
        ] {
            play(&state, clip);
            cues.push((name, state.current_raw_frame().0));
        }
        // What the DAC session makes of a frame that repeats: its own dark seam.
        let seam = laser_dac::presentation::default_transition();
        for (name, f) in cues {
            assert_limits(&f, name);
            let plan = seam(&f[f.len() - 1], &f[0], &laser_dac::presentation::TransitionContext { pps: PPS });
            let laser_dac::presentation::TransitionPlan::Transition(dark) = plan else { panic!("{name}") };
            let sent = [f.clone(), dark, f].concat();
            assert_limits(&sent, &format!("{name} on repeat"));
            println!("{name}: {} points", (sent.len()) / 2);
        }
    }

    #[test]
    fn ilda_clips_combs_and_forge_play_as_drawn() {
        let state = engine(true);
        let clip = ild_clip();
        let want = clip.frames[0].clone();
        assert!(steps(&want).0 > 0.1, "a coarse clip would change");
        play(&state, clip);
        assert_eq!(state.current_raw_frame().0, want);

        // Also while it fades to a cue that would be optimized.
        {
            let mut inner = state.inner.lock().unwrap();
            let p = inner.playing.take().unwrap();
            inner.pattern = PatternKind::TestGrid;
            let fade = ActiveCrossfade::new(PatternKind::Clip, 10_000).unwrap();
            inner.crossfade = Some(fade.with_media(Some((p.clip, p.started_at))));
        }
        let f = state.current_raw_frame().0;
        assert!(steps(&f).0 > 0.1);
        state.inner.lock().unwrap().crossfade = None;

        let combs = [PatternKind::ShiftComb, PatternKind::ShiftCombRgb];
        let frames = |state: &AppState| combs.map(|kind| {
            show(state, kind);
            state.current_raw_frame().0
        });
        assert_eq!(frames(&state), frames(&engine(false)));

        let forge = |on| {
            let state = engine(on);
            let mut all = Vec::new();
            for status in [crate::burn::BurnStatus::Idle, crate::burn::BurnStatus::FramingPreview, crate::burn::BurnStatus::Running] {
                let mut inner = state.inner.lock().unwrap();
                inner.op_mode = crate::server::OperatorMode::Burn;
                inner.burn.status = status;
                drop(inner);
                all.push(state.current_raw_frame());
            }
            all
        };
        assert!(forge(true) == forge(false));
    }

    #[test]
    fn it_switches_live_and_leaves_the_output_state_alone() {
        let state = engine(false);
        show(&state, PatternKind::TestGrid);
        state.safety.set_output_state(OutputState::LaserOn);
        let before = state.current_raw_frame().0;
        set_optimizer(&state, true);
        assert_ne!(state.current_raw_frame().0, before);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        set_optimizer(&state, false);
        assert_eq!(state.current_raw_frame().0, before);
    }

    #[test]
    fn a_show_file_keeps_it_and_an_older_one_loads_with_it_off() {
        let state = engine(true);
        let mut show = serde_json::to_value(state.export_show("x", "")).unwrap();
        let load = |v: &serde_json::Value| crate::showfile::ShowFile::parse(v.to_string().as_bytes()).unwrap();
        assert!(load(&show).safety.path_optimizer);
        show["safety"].as_object_mut().unwrap().remove("path_optimizer").unwrap();
        assert!(!load(&show).safety.path_optimizer);
    }

    /// `cargo test --release path_optimizer_cost -- --ignored --nocapture`
    #[test]
    #[ignore = "a measurement, not a check"]
    fn path_optimizer_cost() {
        let time = |name: &str, src: &[LaserPoint]| {
            let n = 2_000u32;
            let t = Instant::now();
            for _ in 0..n {
                std::hint::black_box(optimize(std::hint::black_box(src.to_vec()), PPS));
            }
            let o = optimize(src.to_vec(), PPS);
            println!("{name}: {} -> {} points, {:.1} us{}", src.len(), o.points.len(), t.elapsed().as_secs_f64() * 1e6 / f64::from(n), if o.too_dense { ", as drawn" } else { "" });
        };
        for kind in BUILT_INS {
            time(&format!("{kind:?}"), &generate_pattern(kind, 0.2));
        }
        for (name, clip) in [("text clip", text_clip()), ("svg clip", svg_clip())] {
            time(name, &clip.frames[0]);
        }
        let tiny_steps: Vec<_> = (0..8_000).map(|i| white(-0.5 + i as f32 / 8_000.0, 0.0)).collect();
        time("8000 points", &tiny_steps);
    }
}
