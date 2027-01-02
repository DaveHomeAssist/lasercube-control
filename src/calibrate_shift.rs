//! `lasercube-control calibrate-shift` (T175): measure the blanking/colour
//! shift with a webcam. It suggests a value and changes nothing.
//!
//! **Not tried on a real cube yet.** Simulator and made-up pictures only.
//!
//! How it works (research note
//! `docs/research/gen1-webcam-blanking-colour-shift-calibration.md`): the
//! mirrors lag the light, so a dash drawn left to right lands left of where it
//! should and one drawn right to left lands right of it. The comb
//! (`PatternKind::ShiftComb`) draws the same dashes both ways. One flat-wall
//! perspective plus one shift, in points, is fitted to the dash centres, so the
//! camera may stand at an angle, be mirrored or lie on its side.
//!
//! How the comb gets on air: three reserved ids on the existing `POST
//! /api/cue`. The comb is a built-in pattern, not a pad and not a clip, so the
//! show, the media library and the settings stay as they are, and the engine
//! itself holds the earlier look and puts it back. The engine draws the comb at
//! framing level (at most 12%, never above the dimmer), takes it only while the
//! laser is off, and puts the earlier look back only while the laser is off.
//!
//! The client below ([`Engine`]) can send a cue, Blackout and Disarm. It has no
//! call that arms, turns the laser on, keeps the watchdog fed or edits a setting.

use crate::cam;
use crate::patterns::{shift_comb_dashes, SHIFT_COMB_DASH, SHIFT_COMB_DASHES, SHIFT_COMB_ROWS};
use crate::walkthrough::http::Api;
use serde::Serialize;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Reserved `POST /api/cue` ids, above the last pad number (999).
pub const CUE_PUT_BACK: usize = 9000;
pub const CUE_COMB: usize = 9001;
pub const CUE_COMB_RGB: usize = 9002;

pub fn is_calibration_cue(id: usize) -> bool {
    (CUE_PUT_BACK..=CUE_COMB_RGB).contains(&id)
}

/// Camera pictures averaged for each comb, and dark ones taken before it.
pub const LIT_FRAMES: usize = 10;
pub const DARK_FRAMES: usize = 5;
/// The smallest picture that is measured. Smaller ones blur the dashes.
pub const MIN_W: usize = 1280;
pub const MIN_H: usize = 720;
/// The range the note calls plausible, and the one it expects at 25 kpps.
pub const SHIFT_LIMIT: i64 = 9;
pub const EXPECTED: std::ops::RangeInclusive<i64> = 2..=6;
/// Colours this far apart (points) are worth a look.
pub const SKEW_NOTABLE: f64 = 0.75;

/// Shifts tried by the fit, in points either way.
const FIT_REACH: f64 = 15.0;
/// What the note expects of a 720p camera at best, in points. A neat fit cannot
/// see mirrors that do not move evenly.
const BEST_UNCERTAINTY: f64 = 0.25;
/// Dimmest usable dash, in camera levels above the dark picture.
const MIN_PEAK: f32 = 25.0;
/// Fewest camera pixels per laser point.
const MIN_PX_PER_POINT: f64 = 3.0;
/// Most a straight picture of a flat wall changes scale across the comb.
const MAX_SCALE_RATIO: f64 = 2.5;

// ---------------------------------------------------------------------------
// Measurement: pure functions over camera pictures.
// ---------------------------------------------------------------------------

/// One decoded camera picture, RGB24.
#[derive(Clone, Debug)]
pub struct Frame {
    pub w: usize,
    pub h: usize,
    pub rgb: Vec<u8>,
}

/// Why there is no number. `code` is stable for scripts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Failure {
    pub code: &'static str,
    pub message: String,
}

fn fail<T>(code: &'static str, message: impl Into<String>) -> Result<T, Failure> {
    Err(Failure { code, message: message.into() })
}

/// What the white comb shows.
#[derive(Clone, Debug, Serialize)]
pub struct Measurement {
    /// Points the light still has to be delayed by. Comes on top of the shift
    /// the engine already applies.
    pub offset_points: f64,
    /// How far off the answer may be: the fit's own spread, and never better
    /// than [`BEST_UNCERTAINTY`].
    pub uncertainty_points: f64,
    /// Smallest camera scale across the comb.
    pub px_per_point: f64,
    /// How far the dashes sit from the fitted comb.
    pub fit_error_px: f64,
    /// `good` or `fair`.
    pub confidence: &'static str,
    #[serde(skip)]
    plane: [f64; 8],
}

/// Extra delay red and blue need compared with green, in points.
#[derive(Clone, Debug, Serialize)]
pub struct Skew {
    pub red_vs_green_points: f64,
    pub blue_vs_green_points: f64,
    /// At least one of them is [`SKEW_NOTABLE`] or more.
    pub notable: bool,
}

#[derive(Clone, Copy)]
enum Light {
    /// White comb: luma keeps the full picture sharpness of a 4:2:0 camera.
    Luma,
    /// Colour comb: each dash is one colour, and blue hardly shows in luma.
    Brightest,
}

fn level(p: [f32; 3], light: Light) -> f32 {
    match light {
        Light::Luma => 0.299 * p[0] + 0.587 * p[1] + 0.114 * p[2],
        Light::Brightest => p[0].max(p[1]).max(p[2]),
    }
}

/// Mean picture, three floats a pixel.
fn average(frames: &[Frame]) -> Vec<f32> {
    let mut sum = vec![0f32; frames[0].rgb.len()];
    for f in frames {
        for (s, &v) in sum.iter_mut().zip(&f.rgb) {
            *s += v as f32;
        }
    }
    let n = frames.len() as f32;
    sum.iter_mut().for_each(|s| *s /= n);
    sum
}

/// 3x3 mean, which takes camera noise down before anything is thresholded.
fn smooth(src: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut out = vec![0f32; src.len()];
    for y in 1..h.saturating_sub(1) {
        for x in 1..w.saturating_sub(1) {
            let mut s = 0.0;
            for r in [y - 1, y, y + 1] {
                let i = r * w + x;
                s += src[i - 1] + src[i] + src[i + 1];
            }
            out[y * w + x] = s / 9.0;
        }
    }
    out
}

fn check_frames(frames: &[Frame], need: usize, what: &str) -> Result<(), Failure> {
    if frames.len() < need {
        return fail("camera_stopped", format!("only {} of {need} {what} pictures arrived", frames.len()));
    }
    let (w, h) = (frames[0].w, frames[0].h);
    if w < MIN_W || h < MIN_H {
        return fail("camera_too_small", format!("the camera sends {w}x{h}; set it to {MIN_W}x{MIN_H} or more"));
    }
    if frames.iter().any(|f| (f.w, f.h) != (w, h) || f.rgb.len() != w * h * 3) {
        return fail("camera_changed", "the camera changed its picture size while measuring");
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
struct Spot {
    x: f64,
    y: f64,
    /// Second moments about the centre.
    xx: f64,
    xy: f64,
    yy: f64,
}

const WANTED: usize = SHIFT_COMB_ROWS * SHIFT_COMB_DASHES.len() + 1;

/// The lit dashes in `frames`, compared with the dark picture. Exactly
/// [`WANTED`] of them, or the reason why not.
fn find_dashes(dark: &[f32], frames: &[Frame], light: Light) -> Result<Vec<Spot>, Failure> {
    let (w, h) = (frames[0].w, frames[0].h);
    let lit = average(frames);
    let diff: Vec<f32> = lit
        .as_chunks::<3>()
        .0
        .iter()
        .zip(dark.as_chunks::<3>().0)
        .map(|(a, b)| level([a[0] - b[0], a[1] - b[1], a[2] - b[2]], light))
        .collect();
    let map = smooth(&diff, w, h);

    let changed = map.iter().filter(|v| v.abs() > MIN_PEAK).count();
    if changed * 100 > map.len() * 6 {
        return fail(
            "scene_changed",
            "most of the picture changed since the dark pictures: the camera moved, or the room light or the exposure changed. Fix the camera, lock its exposure and try again",
        );
    }
    let peak = map.iter().copied().fold(0f32, f32::max);
    if peak < MIN_PEAK {
        return fail(
            "too_dark",
            format!("no comb in the picture (brightest spot {peak:.0} of 255, need {MIN_PEAK:.0}). Check the camera sees the wall, or raise the exposure or the dimmer a little"),
        );
    }

    let floor = (0.25 * peak).max(0.5 * MIN_PEAK);
    let mut seen = vec![false; map.len()];
    let mut stack = Vec::new();
    let mut spots = Vec::new();
    let (mut lit_px, mut clipped_px) = (0usize, 0usize);
    let mut at_edge = false;
    for start in 0..map.len() {
        if seen[start] || map[start] < floor {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let mut px = Vec::new();
        while let Some(i) = stack.pop() {
            px.push(i);
            let (x, y) = (i % w, i / w);
            for ny in y.saturating_sub(1)..=(y + 1).min(h - 1) {
                for nx in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                    let q = ny * w + nx;
                    if !seen[q] && map[q] >= floor {
                        seen[q] = true;
                        stack.push(q);
                    }
                }
            }
        }
        if px.len() < 12 {
            continue; // a hot pixel, not a dash
        }
        let top = px.iter().map(|&i| map[i]).fold(0f32, f32::max);
        let cut = floor.max(0.3 * top);
        let (mut m, mut sx, mut sy) = (0f64, 0f64, 0f64);
        for &i in &px {
            let (x, y) = (i % w, i / w);
            at_edge |= x < 3 || y < 3 || x + 3 >= w || y + 3 >= h;
            lit_px += 1;
            clipped_px += usize::from(level([lit[i * 3], lit[i * 3 + 1], lit[i * 3 + 2]], Light::Brightest) >= 250.0);
            let v = (map[i] - cut).max(0.0) as f64;
            m += v;
            sx += v * x as f64;
            sy += v * y as f64;
        }
        if m <= 0.0 {
            continue;
        }
        let mut s = Spot { x: sx / m, y: sy / m, xx: 0.0, xy: 0.0, yy: 0.0 };
        for &i in &px {
            let v = (map[i] - cut).max(0.0) as f64 / m;
            let (dx, dy) = ((i % w) as f64 - s.x, (i / w) as f64 - s.y);
            s.xx += v * dx * dx;
            s.xy += v * dx * dy;
            s.yy += v * dy * dy;
        }
        spots.push(s);
    }

    if clipped_px * 20 > lit_px {
        return fail(
            "too_bright",
            "the comb is overexposed, so its edges are gone. Lower the camera exposure (or the dimmer) and try again",
        );
    }
    if at_edge {
        return fail("out_of_frame", "the comb runs off the edge of the picture. Aim or zoom the camera so all of it shows");
    }
    match spots.len() {
        WANTED => Ok(spots),
        n if n < WANTED => fail(
            "comb_incomplete",
            format!("found {n} of {WANTED} dashes. Part of the comb is out of the picture, covered, or blanked by a safety zone, or the dashes run together (move the camera closer or sharpen it)"),
        ),
        n => fail("extra_light", format!("found {n} bright spots instead of {WANTED} dashes. Remove reflections and other lights")),
    }
}

/// A dash with its place on the comb: `s` along the row in points, from the
/// left, and the row from the top.
#[derive(Clone, Copy, Debug)]
struct Dash {
    s: f64,
    row: usize,
    x: f64,
    y: f64,
}

fn centre(start: usize) -> f64 {
    start as f64 + (SHIFT_COMB_DASH - 1) as f64 / 2.0
}

fn sweep_dir(row: usize) -> f64 {
    if row.is_multiple_of(2) { 1.0 } else { -1.0 }
}

/// Spots in rows, each row sorted along the sweep axis. The axis comes from the
/// dashes themselves, so the camera may be turned. The row with the extra dash
/// is row 0; which end of the rows is left is still open.
fn sort_rows(spots: &[Spot]) -> Result<Vec<Vec<Spot>>, Failure> {
    let lost = || fail("not_the_comb", "the bright spots do not form the comb. Check that nothing else is lit and the picture is sharp");
    let (c, s) = spots.iter().fold((0.0, 0.0), |(c, s), p| (c + p.xx - p.yy, s + 2.0 * p.xy));
    let spread: f64 = spots.iter().map(|p| p.xx + p.yy).sum();
    if c.hypot(s) < 0.25 * spread {
        return lost();
    }
    let (sin, cos) = (0.5 * s.atan2(c)).sin_cos();
    let along = |p: &Spot| p.x * cos + p.y * sin;
    let across = |p: &Spot| p.y * cos - p.x * sin;
    let mut order = spots.to_vec();
    order.sort_by(|a, b| across(a).total_cmp(&across(b)));
    let mut cuts: Vec<usize> = (1..order.len()).collect();
    cuts.sort_by(|&a, &b| {
        let gap = |i: usize| across(&order[i]) - across(&order[i - 1]);
        gap(b).total_cmp(&gap(a))
    });
    cuts.truncate(SHIFT_COMB_ROWS - 1);
    cuts.sort_unstable();
    let mut rows = Vec::new();
    let mut from = 0;
    for to in cuts.into_iter().chain([order.len()]) {
        let mut row = order[from..to].to_vec();
        row.sort_by(|a, b| along(a).total_cmp(&along(b)));
        rows.push(row);
        from = to;
    }
    if rows[0].len() < rows[SHIFT_COMB_ROWS - 1].len() {
        rows.reverse();
    }
    if (0..SHIFT_COMB_ROWS).any(|r| rows[r].len() != shift_comb_dashes(r).len()) {
        return lost();
    }
    Ok(rows)
}

/// Name every spot, reading the rows left to right or (`flip`) right to left.
fn name_dashes(rows: &[Vec<Spot>], flip: bool) -> Vec<Dash> {
    let mut out = Vec::with_capacity(WANTED);
    for (row, spots) in rows.iter().enumerate() {
        let mut starts = shift_comb_dashes(row);
        if flip {
            starts.reverse();
        }
        out.extend(starts.iter().zip(spots).map(|(&d, p)| Dash { s: centre(d), row, x: p.x, y: p.y }));
    }
    out
}

/// Comb coordinates scaled to about one.
fn plane_xy(s: f64, row: usize) -> (f64, f64) {
    ((s - 49.5) / 25.0, row as f64 - 1.5)
}

fn project(p: &[f64; 8], s: f64, row: usize) -> (f64, f64) {
    let (u, v) = plane_xy(s, row);
    let d = p[6] * u + p[7] * v + 1.0;
    ((p[0] * u + p[1] * v + p[2]) / d, (p[3] * u + p[4] * v + p[5]) / d)
}

/// The flat-wall perspective that best maps the comb, shifted by `shift`
/// points, onto the picture, and its squared error in pixels.
fn fit_plane(dashes: &[Dash], shift: f64) -> Option<([f64; 8], f64)> {
    let n = dashes.len() as f64;
    let (cx, cy) = (dashes.iter().map(|d| d.x).sum::<f64>() / n, dashes.iter().map(|d| d.y).sum::<f64>() / n);
    const K: f64 = 200.0;
    let mut a = [[0f64; 9]; 8]; // normal equations, right side in column 8
    for d in dashes {
        let (u, v) = plane_xy(d.s - sweep_dir(d.row) * shift, d.row);
        let (x, y) = ((d.x - cx) / K, (d.y - cy) / K);
        for eq in [
            [u, v, 1.0, 0.0, 0.0, 0.0, -u * x, -v * x, x],
            [0.0, 0.0, 0.0, u, v, 1.0, -u * y, -v * y, y],
        ] {
            for i in 0..8 {
                for j in 0..9 {
                    a[i][j] += eq[i] * eq[j];
                }
            }
        }
    }
    for i in 0..8 {
        let best = (i..8).max_by(|&p, &q| a[p][i].abs().total_cmp(&a[q][i].abs()))?;
        a.swap(i, best);
        if a[i][i].abs() < 1e-12 {
            return None;
        }
        let pivot = a[i];
        for (r, line) in a.iter_mut().enumerate() {
            if r != i {
                let f = line[i] / pivot[i];
                line.iter_mut().zip(&pivot).for_each(|(v, p)| *v -= f * p);
            }
        }
    }
    let q: Vec<f64> = (0..8).map(|i| a[i][8] / a[i][i]).collect();
    // Back to pixels: x = K * x' + cx.
    let p = [
        K * q[0] + cx * q[6],
        K * q[1] + cx * q[7],
        K * q[2] + cx,
        K * q[3] + cy * q[6],
        K * q[4] + cy * q[7],
        K * q[5] + cy,
        q[6],
        q[7],
    ];
    let sse = dashes
        .iter()
        .map(|d| {
            let (x, y) = project(&p, d.s - sweep_dir(d.row) * shift, d.row);
            (x - d.x).powi(2) + (y - d.y).powi(2)
        })
        .sum::<f64>();
    sse.is_finite().then_some((p, sse))
}

struct Fit {
    shift: f64,
    sigma: f64,
    rms: f64,
    plane: [f64; 8],
    scale: (f64, f64),
}

fn fit_shift(dashes: &[Dash]) -> Option<Fit> {
    let sse = |m: f64| fit_plane(dashes, m).map_or(f64::INFINITY, |f| f.1);
    let steps = (FIT_REACH * 4.0) as i32;
    let best = (-steps..=steps).map(|i| i as f64 * 0.25).min_by(|a, b| sse(*a).total_cmp(&sse(*b)))?;
    let (mut lo, mut hi) = (best - 0.25, best + 0.25);
    for _ in 0..40 {
        let (a, b) = (lo + (hi - lo) / 3.0, hi - (hi - lo) / 3.0);
        if sse(a) < sse(b) { hi = b } else { lo = a }
    }
    let shift = (lo + hi) / 2.0;
    let (plane, err) = fit_plane(dashes, shift)?;
    let bend = (sse(shift + 0.5) + sse(shift - 0.5) - 2.0 * err) / 0.25;
    let free = (2 * dashes.len() - 9) as f64;
    // No camera centres a dash better than a twentieth of a pixel.
    let var = (err / free).max(0.05f64.powi(2));
    let sigma = if bend > 0.0 { (2.0 * var / bend).sqrt() } else { f64::INFINITY };
    let mut scale = (f64::INFINITY, 0f64);
    for d in dashes {
        let (a, b) = (project(&plane, d.s - 0.5, d.row), project(&plane, d.s + 0.5, d.row));
        let px = (a.0 - b.0).hypot(a.1 - b.1);
        scale = (scale.0.min(px), scale.1.max(px));
    }
    Some(Fit { shift, sigma, rms: (err / dashes.len() as f64).sqrt(), plane, scale })
}

fn read_comb(spots: &[Spot]) -> Result<Fit, Failure> {
    let rows = sort_rows(spots)?;
    let mut fits: Vec<Fit> = [false, true]
        .into_iter()
        .filter_map(|flip| fit_shift(&name_dashes(&rows, flip)))
        .filter(|f| f.scale.1 <= MAX_SCALE_RATIO * f.scale.0)
        .collect();
    fits.sort_by(|a, b| a.rms.total_cmp(&b.rms));
    let mut fits = fits.into_iter();
    let Some(best) = fits.next() else {
        return fail("not_the_comb", "the dashes do not fit the comb, or the camera looks at the wall from too far to the side");
    };
    if best.rms > 0.3 * best.scale.0 {
        return fail("not_the_comb", format!("the dashes do not fit the comb (off by {:.1} px)", best.rms));
    }
    if fits.next().is_some_and(|other| other.rms < 2.0 * best.rms + 0.5) {
        return fail("unclear", "cannot tell left from right on the comb. Point the camera more squarely at the wall");
    }
    if best.scale.0 < MIN_PX_PER_POINT {
        return fail(
            "comb_too_small",
            format!("one point is only {:.1} px wide, need {MIN_PX_PER_POINT:.0}. Move the camera closer so the comb fills about half the picture", best.scale.0),
        );
    }
    Ok(best)
}

/// The comb must sit still: the two halves of the series have to agree.
fn check_steady(dark: &[f32], frames: &[Frame], light: Light, px_per_point: f64) -> Result<(), Failure> {
    let moved = |why: String| fail("camera_moved", format!("the picture was not steady while measuring ({why}). Fix the camera in place and try again"));
    let (a, b) = frames.split_at(frames.len() / 2);
    let (Ok(a), Ok(b)) = (find_dashes(dark, a, light), find_dashes(dark, b, light)) else {
        return moved("the comb was not whole all the time".into());
    };
    let off = a
        .iter()
        .map(|p| b.iter().map(|q| (p.x - q.x).hypot(p.y - q.y)).fold(f64::INFINITY, f64::min))
        .fold(0f64, f64::max);
    if off > (0.25 * px_per_point).max(1.5) {
        return moved(format!("the comb moved {off:.1} px"));
    }
    Ok(())
}

/// Measure the shift on the white comb. `dark` is the same view with the laser off.
pub fn measure_shift(dark: &[Frame], lit: &[Frame]) -> Result<Measurement, Failure> {
    check_frames(dark, DARK_FRAMES, "dark")?;
    check_frames(lit, LIT_FRAMES, "lit")?;
    if (dark[0].w, dark[0].h) != (lit[0].w, lit[0].h) {
        return fail("camera_changed", "the camera changed its picture size while measuring");
    }
    let base = average(dark);
    let fit = read_comb(&find_dashes(&base, lit, Light::Luma)?)?;
    check_steady(&base, lit, Light::Luma, fit.scale.0)?;
    if fit.sigma > 0.5 {
        return fail("unclear", format!("the dashes are too ragged for a clear answer (+/- {:.1} points)", fit.sigma));
    }
    if fit.shift.abs() > FIT_REACH - 1.0 {
        return fail("out_of_range", "the forward and back dashes are too far apart to be a timing shift");
    }
    Ok(Measurement {
        offset_points: fit.shift,
        uncertainty_points: fit.sigma.max(BEST_UNCERTAINTY),
        px_per_point: fit.scale.0,
        fit_error_px: fit.rms,
        confidence: if fit.sigma <= BEST_UNCERTAINTY && fit.scale.0 >= 4.0 { "good" } else { "fair" },
        plane: fit.plane,
    })
}

/// Compare the colours on the red/green/blue comb. Needs the same view as `white`.
pub fn measure_skew(dark: &[Frame], lit: &[Frame], white: &Measurement) -> Result<Skew, Failure> {
    check_frames(dark, DARK_FRAMES, "dark")?;
    check_frames(lit, LIT_FRAMES, "lit")?;
    if (dark[0].w, dark[0].h) != (lit[0].w, lit[0].h) {
        return fail("camera_changed", "the camera changed its picture size while measuring");
    }
    let base = average(dark);
    let spots = find_dashes(&base, lit, Light::Brightest)?;
    check_steady(&base, lit, Light::Brightest, white.px_per_point)?;
    let rows = sort_rows(&spots)?;
    // The white comb already told left from right.
    let off = |dashes: &[Dash]| {
        dashes
            .iter()
            .map(|d| {
                let (x, y) = project(&white.plane, d.s - sweep_dir(d.row) * white.offset_points, d.row);
                (x - d.x).hypot(y - d.y)
            })
            .fold(0f64, f64::max)
    };
    let dashes = [false, true].map(|flip| name_dashes(&rows, flip)).into_iter().min_by(|a, b| off(a).total_cmp(&off(b)));
    let dashes = dashes.expect("two readings");
    if off(&dashes) > 6.0 * white.px_per_point {
        return fail("camera_moved", "the colour comb is not where the white comb was");
    }
    // A picture from before the colours came up shows three white columns, which
    // would read as "all in step".
    let (w, h) = (lit[0].w, lit[0].h);
    let now = average(lit);
    for (colour, start) in SHIFT_COMB_DASHES.into_iter().enumerate() {
        let mut sum = [0f32; 3];
        for d in dashes.iter().filter(|d| d.s == centre(start)) {
            let (cx, cy) = (d.x.round() as usize, d.y.round() as usize);
            for y in cy.saturating_sub(2)..=(cy + 2).min(h - 1) {
                for x in cx.saturating_sub(2)..=(cx + 2).min(w - 1) {
                    let i = (y * w + x) * 3;
                    (0..3).for_each(|c| sum[c] += now[i + c] - base[i + c]);
                }
            }
        }
        if (0..3).any(|c| c != colour && sum[c] >= sum[colour]) {
            return fail("stale_picture", "the picture does not show a red, a green and a blue column. The camera may be running late");
        }
    }
    // Each colour has its own column. Forward and back rows move apart by twice
    // the shift, whatever small drift there was in between.
    let column = |start: usize| {
        let (mut sum, mut n) = ([0f64; 2], [0f64; 2]);
        for d in dashes.iter().filter(|d| d.s == centre(start)) {
            let (a, b) = (project(&white.plane, d.s - 0.5, d.row), project(&white.plane, d.s + 0.5, d.row));
            let (ax, ay) = (b.0 - a.0, b.1 - a.1);
            let (px, py) = project(&white.plane, d.s, d.row);
            let along = ((d.x - px) * ax + (d.y - py) * ay) / (ax * ax + ay * ay);
            sum[d.row % 2] += along;
            n[d.row % 2] += 1.0;
        }
        (sum[1] / n[1] - sum[0] / n[0]) / 2.0
    };
    let [red, green, blue] = SHIFT_COMB_DASHES.map(column);
    let (r, b) = (red - green, blue - green);
    Ok(Skew { red_vs_green_points: r, blue_vs_green_points: b, notable: r.abs().max(b.abs()) >= SKEW_NOTABLE })
}

// ---------------------------------------------------------------------------
// Camera: newest picture of an MJPEG stream at its own size.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Newest {
    seq: u64,
    at: Option<Instant>,
    jpeg: Arc<Vec<u8>>,
    ended: Option<String>,
}

/// A thin reader next to the 320x180 watcher in `cam.rs`. It shares that
/// file's URL, JPEG splitting and decoding, and nothing else.
struct Camera {
    newest: Arc<(Mutex<Newest>, Condvar)>,
    quit: Arc<AtomicBool>,
}

impl Camera {
    fn open(url: &str) -> Result<Self, Failure> {
        let gone = |e: String| Failure { code: "no_camera", message: format!("cannot read the camera at {url}: {e}") };
        let (host, port, path) = cam::parse_http_url(url).map_err(gone)?;
        let addr = (host.as_str(), port)
            .to_socket_addrs()
            .map_err(|e| gone(e.to_string()))?
            .next()
            .ok_or_else(|| gone("no such host".into()))?;
        let mut s = TcpStream::connect_timeout(&addr, cam::STREAM_IO_TIMEOUT).map_err(|e| gone(e.to_string()))?;
        s.set_read_timeout(Some(cam::STREAM_IO_TIMEOUT)).ok();
        s.set_write_timeout(Some(cam::STREAM_IO_TIMEOUT)).ok();
        s.write_all(format!("GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n").as_bytes())
            .map_err(|e| gone(e.to_string()))?;
        let newest = Arc::new((Mutex::new(Newest::default()), Condvar::new()));
        let quit = Arc::new(AtomicBool::new(false));
        let (shared, stop) = (newest.clone(), quit.clone());
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 65_536];
            let why = loop {
                if stop.load(Ordering::SeqCst) {
                    break "closed".to_string();
                }
                match s.read(&mut chunk) {
                    Ok(0) => break "the stream ended".to_string(),
                    Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    Err(e) => break e.to_string(),
                }
                while let Some(jpeg) = cam::extract_next_jpeg(&mut buf) {
                    let mut g = shared.0.lock().unwrap();
                    g.seq += 1;
                    g.at = Some(Instant::now());
                    g.jpeg = Arc::new(jpeg);
                    shared.1.notify_all();
                }
                if buf.len() > cam::MAX_JPEG_BYTES {
                    buf.clear();
                }
            };
            shared.0.lock().unwrap().ended = Some(why);
            shared.1.notify_all();
        });
        Ok(Self { newest, quit })
    }

    /// The next `n` pictures that arrive after `settle` from now.
    fn take(&self, n: usize, settle: Duration, stop: &AtomicBool) -> Result<Vec<Frame>, Failure> {
        let from = Instant::now() + settle;
        let limit = from + Duration::from_secs(15);
        let mut jpegs = Vec::with_capacity(n);
        let mut last = 0;
        let mut g = self.newest.0.lock().unwrap();
        while jpegs.len() < n {
            if stop.load(Ordering::SeqCst) {
                return stopped();
            }
            if g.seq != last && g.at.is_some_and(|t| t >= from) {
                last = g.seq;
                jpegs.push(g.jpeg.clone());
                continue;
            }
            if let Some(e) = &g.ended {
                return fail("camera_stopped", format!("the camera stream stopped: {e}"));
            }
            if Instant::now() > limit {
                return fail("camera_stopped", "the camera sends no new pictures");
            }
            g = self.newest.1.wait_timeout(g, Duration::from_millis(200)).unwrap().0;
        }
        drop(g);
        jpegs
            .iter()
            .map(|j| {
                let (rgb, w, h) = cam::decode_jpeg_native(j).map_err(|e| Failure { code: "bad_picture", message: e })?;
                Ok(Frame { w, h, rgb })
            })
            .collect()
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.quit.store(true, Ordering::SeqCst);
    }
}

fn stopped<T>() -> Result<T, Failure> {
    fail("stopped", "stopped by you")
}

// ---------------------------------------------------------------------------
// Engine client and the run itself.
// ---------------------------------------------------------------------------

/// Everything this tool can ask of the engine. Keep it this short.
struct Engine(Api);

impl Engine {
    fn state(&self) -> Result<Value, Failure> {
        self.0.state().map_err(|e| Failure { code: "no_engine", message: format!("the engine does not answer: {e}") })
    }

    fn cue(&self, id: usize) -> Result<Value, Failure> {
        debug_assert!(is_calibration_cue(id));
        self.0
            .post("/api/cue", &json!({ "id": id }))
            .map_err(|e| Failure { code: "cue_refused", message: format!("the engine did not take the comb: {e}") })
    }

    fn disarm(&self) -> Result<Value, String> {
        self.0.post("/api/disarm", &json!({}))
    }

    fn blackout(&self) -> Result<Value, String> {
        self.0.post("/api/blackout", &json!({}))
    }
}

fn output(state: &Value) -> &str {
    state["output_state"].as_str().unwrap_or("unknown")
}

fn comb_on_air(state: &Value) -> bool {
    state["active_cue"].as_u64().is_some_and(|id| is_calibration_cue(id as usize))
        && matches!(state["pattern"].as_str(), Some("shift_comb" | "shift_comb_rgb"))
}

/// The hardware lock, by the shared rule: with USB output on a lock stops the
/// run, and the simulator is never locked. An engine that does not say which
/// it is counts as hardware.
fn locked(state: &Value, dir: &Path, first: bool) -> Option<String> {
    if state["allow_usb"] == json!(false) {
        return None;
    }
    if let Some(line) = state["live"]["paused"].as_str() {
        return Some(line.to_string());
    }
    if first {
        let c = crate::walkthrough::pause::check(dir, true);
        return c.paused.first().map(|(_, line)| line.clone());
    }
    crate::pause::local_sources(dir).first().map(crate::pause::describe)
}

fn check_lock(state: &Value, dir: &Path, first: bool) -> Result<(), Failure> {
    match locked(state, dir, first) {
        Some(line) => fail("paused", format!("{line}. Nothing was measured")),
        None => Ok(()),
    }
}

/// The comb is up. Takes it down again on every way out.
struct CombUp<'a> {
    engine: &'a Engine,
    /// DISARMED before the run, so DISARMED after it.
    was_disarmed: bool,
    done: bool,
}

impl CombUp<'_> {
    /// Laser off first, then the earlier look. The engine refuses the second
    /// step while the laser is on, so the order cannot be lost to a race.
    fn take_down(&mut self) -> Result<String, String> {
        if self.done {
            return Ok(String::new());
        }
        self.done = true;
        let mut why = String::new();
        for attempt in 0..5 {
            if attempt > 0 {
                std::thread::sleep(Duration::from_millis(300));
            }
            match self.try_take_down() {
                Ok(line) => return Ok(line),
                Err(e) => why = e,
            }
        }
        Err(format!("could not put the earlier cue back: {why}. Press Disarm in the console, then fire a cue"))
    }

    fn try_take_down(&self) -> Result<String, String> {
        let now = self.engine.0.state()?;
        if !comb_on_air(&now) {
            return Ok("Someone changed the cue meanwhile, so it was left alone.".into());
        }
        if self.was_disarmed && output(&now) != "disarmed" {
            self.engine.disarm()?;
        } else if output(&now) == "laser_on" {
            self.engine.blackout()?;
        }
        let after = self.engine.0.post("/api/cue", &json!({ "id": CUE_PUT_BACK }))?;
        if comb_on_air(&after) {
            return Err("the comb is still up".into());
        }
        let state = match output(&after) {
            "disarmed" => "DISARMED",
            "armed" => "ARMED, laser off",
            other => other,
        };
        Ok(format!("The earlier cue is back. Output: {state}."))
    }
}

impl Drop for CombUp<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.take_down() {
            eprintln!("{e}");
        }
    }
}

#[derive(Clone, Debug, clap::Args)]
pub struct CliArgs {
    /// MJPEG camera stream, e.g. http://127.0.0.1:8770/stream (1280x720 or larger)
    #[arg(long = "cam-url", value_name = "URL")]
    pub cam_url: String,
    /// Port of the running engine
    #[arg(long, default_value_t = 8765)]
    pub port: u16,
    /// Print the result as JSON on stdout (prompts go to stderr)
    #[arg(long, default_value_t = false)]
    pub json: bool,
    /// How long to wait for you to arm and turn the laser on
    #[arg(long = "wait-secs", default_value_t = 120, value_name = "SECONDS")]
    pub wait_secs: u64,
    /// Folder holding PAUSE.json (default: found the same way as for `serve`)
    #[arg(long = "lock-dir", value_name = "DIR")]
    pub lock_dir: Option<PathBuf>,
}

/// The answer, also the `--json` output.
#[derive(Debug, Serialize)]
pub struct Report {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<Failure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pps: Option<u64>,
    /// Shared shift the engine applied while measuring.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub current_shift_points: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub measured: Option<Measurement>,
    /// Current shift plus what was measured, in whole points.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub suggested_shift_points: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rgb_skew: Option<Skew>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rgb_skew_error: Option<Failure>,
    pub notes: Vec<String>,
    /// Always false: this tool only suggests.
    pub settings_changed: bool,
    /// Whether this tool has been checked on a real cube.
    pub checked_on_hardware: bool,
}

impl Report {
    fn new() -> Self {
        Report {
            ok: false,
            error: None,
            pps: None,
            current_shift_points: None,
            measured: None,
            suggested_shift_points: None,
            rgb_skew: None,
            rgb_skew_error: None,
            notes: Vec::new(),
            settings_changed: false,
            checked_on_hardware: false,
        }
    }

    pub fn text(&self) -> String {
        let mut out = Vec::new();
        if let Some(e) = &self.error {
            out.push(format!("NOT MEASURED: {}.", e.message.trim_end_matches('.')));
        }
        if let (Some(m), Some(now), Some(want)) = (&self.measured, self.current_shift_points, self.suggested_shift_points) {
            out.push(format!("Suggested blanking/colour shift: {want:+} points at {} points per second", self.pps.unwrap_or(0)));
            out.push(format!(
                "  measured {:+.2} +/- {:.2} points on top of the current {now:+} ({} confidence, {:.1} px per point)",
                m.offset_points, m.uncertainty_points, m.confidence, m.px_per_point
            ));
        }
        if let Some(s) = &self.rgb_skew {
            out.push(format!(
                "Colours against green: red {:+.2}, blue {:+.2} points ({})",
                s.red_vs_green_points,
                s.blue_vs_green_points,
                if s.notable { "worth a look, reported only" } else { "one shared shift is enough" }
            ));
        }
        if let Some(e) = &self.rgb_skew_error {
            out.push(format!("Colours not compared: {}.", e.message.trim_end_matches('.')));
        }
        out.extend(self.notes.iter().cloned());
        if self.ok {
            out.push("No setting was changed. This tool has not been checked on a real cube yet: confirm by eye.".into());
        }
        out.join("\n")
    }
}

/// Run the check. `say` shows prompts; `stop` ends it early (Ctrl-C, `kill`, a closed terminal).
pub fn run(args: &CliArgs, say: &mut dyn FnMut(&str), stop: &AtomicBool) -> Report {
    let mut report = Report::new();
    match run_inner(args, say, stop, &mut report) {
        Ok(()) => report.ok = true,
        Err(e) => {
            report.measured = None;
            report.suggested_shift_points = None;
            report.error = Some(e);
        }
    }
    report
}

/// The camera and the buffers need a moment after the picture on the wall changes.
const SETTLE: Duration = Duration::from_millis(700);

fn run_inner(args: &CliArgs, say: &mut dyn FnMut(&str), stop: &AtomicBool, report: &mut Report) -> Result<(), Failure> {
    let engine = Engine(Api::new(args.port));
    let lock_dir = crate::pause::resolve_dir(args.lock_dir.as_deref());
    let start = engine.state()?;
    check_lock(&start, &lock_dir, true)?;
    if start["op_mode"] != "show" {
        return fail("not_ready", "the console is in Forge. Switch it to Live and start again");
    }
    if !start["blind"].is_null() {
        return fail("not_ready", "Blind is on. Apply or Discard it and start again");
    }
    if start["timeline"]["state"] == "playing" {
        return fail("not_ready", "the timeline is playing. Stop it and start again");
    }
    // These fire pads by themselves, and a pad goes out at the full dimmer.
    if start["inputs"]["timecode"]["enabled"] == true {
        return fail("not_ready", "timecode is on and can fire a cue at full level. Start the engine without --timecode and try again");
    }
    if start["cue_advance_every_beats"].as_u64().unwrap_or(0) > 0 {
        return fail("not_ready", "cues change on the beat. Turn that off and start again");
    }
    if !matches!(output(&start), "disarmed" | "armed") {
        return fail("not_ready", "the laser is on. Press BLACKOUT in the console and start again");
    }

    let camera = Camera::open(&args.cam_url)?;
    say("Taking dark pictures. Leave the camera and the room light alone from here on.");
    let dark = camera.take(DARK_FRAMES, Duration::ZERO, stop)?;
    check_frames(&dark, DARK_FRAMES, "dark")?;

    // In place before the cue goes out: an answer that gets lost must not leave
    // the comb up.
    let mut comb = CombUp { engine: &engine, was_disarmed: output(&start) == "disarmed", done: false };
    engine.cue(CUE_COMB)?;
    let result = measure_on_air(args, say, stop, report, &engine, &camera, &dark, &lock_dir);
    match comb.take_down() {
        Ok(line) => report.notes.push(line),
        Err(e) => report.notes.push(e),
    }
    result
}

#[allow(clippy::too_many_arguments)]
fn measure_on_air(
    args: &CliArgs,
    say: &mut dyn FnMut(&str),
    stop: &AtomicBool,
    report: &mut Report,
    engine: &Engine,
    camera: &Camera,
    dark: &[Frame],
    lock_dir: &Path,
) -> Result<(), Failure> {
    say(&format!(
        "The comb is ready, at framing level (at most 12%). Goggles on, area clear. In the console press ARM, then LASER ON. Waiting up to {} s.",
        args.wait_secs
    ));
    wait_for_light(args, stop, engine, lock_dir)?;
    say("Laser on. Measuring.");
    let (lit, state) = capture(stop, engine, camera, lock_dir)?;
    let m = measure_shift(dark, &lit)?;

    let timing = &state["safety"]["path_timing"];
    let now = timing["blanking_shift"].as_i64().unwrap_or(0);
    let pps = state["pps"].as_u64().unwrap_or(0);
    let want = (now as f64 + m.offset_points).round() as i64;
    report.pps = Some(pps);
    report.current_shift_points = Some(now);
    if want.abs() > SHIFT_LIMIT {
        return fail("out_of_range", format!("the result ({want:+} points) is outside -{SHIFT_LIMIT} to +{SHIFT_LIMIT}, so it is not a believable timing shift"));
    }
    if pps != 25_000 {
        report.notes.push(format!("The scan rate is {pps}, not 25000. A shift in points only holds at the rate it was measured at."));
    } else if !EXPECTED.contains(&want) {
        report.notes.push(format!("Expected {:+} to {:+} at 25000. Look at the comb by eye before you trust this.", EXPECTED.start(), EXPECTED.end()));
    }
    if ["r_shift", "g_shift", "b_shift"].iter().any(|k| timing[*k].as_i64().unwrap_or(0) != 0) {
        report.notes.push("The engine also shifts single colours. The numbers here come on top of that.".into());
    }
    report.suggested_shift_points = Some(want);

    // The colour pass only adds information, so its trouble never costs the answer.
    let skew = engine.cue(CUE_COMB_RGB).and_then(|_| capture(stop, engine, camera, lock_dir)).and_then(|(lit, _)| measure_skew(dark, &lit, &m));
    match skew {
        Ok(s) => report.rgb_skew = Some(s),
        Err(e) if e.code == "stopped" => return Err(e),
        Err(e) => report.rgb_skew_error = Some(e),
    }
    report.measured = Some(m);
    Ok(())
}

/// Wait until the person has turned the laser on and the comb really goes out.
fn wait_for_light(args: &CliArgs, stop: &AtomicBool, engine: &Engine, lock_dir: &Path) -> Result<(), Failure> {
    let limit = Instant::now() + Duration::from_secs(args.wait_secs);
    let mut on = false;
    while Instant::now() < limit {
        if stop.load(Ordering::SeqCst) {
            return stopped();
        }
        let s = engine.state()?;
        check_lock(&s, lock_dir, false)?;
        if !comb_on_air(&s) {
            return fail("cue_changed", "another cue was fired, so nothing was measured");
        }
        on = output(&s) == "laser_on";
        if on && s["preview"].as_array().is_some_and(|p| p.iter().any(|p| p["lit"] == json!(true))) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if on {
        fail("not_lit", "LASER ON is set but every point is dark. Check the dimmer and the safety zones. Nothing was measured")
    } else {
        fail("not_lit", "the laser was not turned on, so nothing was measured")
    }
}

/// Ten pictures of the comb now on air, and proof that nothing changed meanwhile.
fn capture(stop: &AtomicBool, engine: &Engine, camera: &Camera, lock_dir: &Path) -> Result<(Vec<Frame>, Value), Failure> {
    let began = Instant::now();
    let before = engine.state()?;
    let frames = camera.take(LIT_FRAMES, SETTLE, stop)?;
    let span = began.elapsed().as_millis() as u64;
    let after = engine.state()?;
    check_lock(&after, lock_dir, false)?;
    // A short blackout in the middle restarts the engine's output clock.
    if output(&before) != "laser_on" || output(&after) != "laser_on" || after["output_state_ms"].as_u64().unwrap_or(0) < span {
        return fail("not_lit", "the laser went off while measuring");
    }
    if !comb_on_air(&after) || before["active_cue"] != after["active_cue"] {
        return fail("cue_changed", "another cue was fired while measuring");
    }
    if before["pps"] != after["pps"] || before["safety"] != after["safety"] {
        return fail("settings_changed", "a setting changed while measuring. Leave the console alone and try again");
    }
    Ok((frames, after))
}

static STOP: AtomicBool = AtomicBool::new(false);

/// A plain `kill` or a closed terminal ends the check as Ctrl-C does, so the
/// comb comes down. Here and not in the `ctrlc` crate's settings, because those
/// would also change how `serve` reacts when its terminal closes.
#[cfg(unix)]
fn stop_on_kill_and_hangup() {
    extern "C" fn stop(_: libc::c_int) {
        STOP.store(true, Ordering::SeqCst);
    }
    for sig in [libc::SIGTERM, libc::SIGHUP] {
        // SAFETY: the handler only stores to an atomic, which is allowed there.
        unsafe {
            // Under `nohup` a hangup stays ignored.
            if libc::signal(sig, stop as extern "C" fn(libc::c_int) as libc::sighandler_t) == libc::SIG_IGN {
                libc::signal(sig, libc::SIG_IGN);
            }
        }
    }
}

/// Entry point for `main`. Returns the exit code: 0 measured, 1 not.
pub fn run_cli(args: CliArgs) -> i32 {
    #[cfg(unix)]
    stop_on_kill_and_hangup();
    if let Err(e) = ctrlc::set_handler(|| STOP.store(true, Ordering::SeqCst)) {
        eprintln!("Ctrl-C will not clean up: {e}");
    }
    let report = run(&args, &mut |line| eprintln!("{line}"), &STOP);
    if args.json {
        println!("{}", serde_json::to_string_pretty(&report).expect("report is plain data"));
    } else if report.ok {
        println!("{}", report.text());
    } else {
        eprintln!("{}", report.text());
    }
    i32::from(!report.ok)
}
