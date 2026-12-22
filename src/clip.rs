//! Show Mode `.ild` / `.svg` clip player.
//!
//! A clip is an ordered list of frames played at a fixed rate:
//! - one `.ild` file (one or many frames),
//! - several `.ild` files (their frames are concatenated in numbered order),
//! - one `.svg` file (a single still frame),
//! - a numbered `.svg` sequence (`logo_001.svg`, `logo_002.svg`, ...),
//! - one converted video clip (`.llvclip` or `.preview` from `tools/video_sim/`).
//!
//! Files are sorted by the last number in their name, so `f2.svg` plays
//! before `f10.svg`. SVG frames are rendered for the 25 kpps scanners with a
//! fixed point budget; ILDA frames are played as authored. Every frame still
//! passes through the SafetyFilter (zones, masks, dimmer, dwell guard) before
//! it can reach the laser.
//!
//! All SVG files of one clip share one mapping into laser units (T196), so
//! motion drawn across a numbered sequence survives: by default the union of
//! every file's drawn bounds ([`Framing::Content`]; a single still maps
//! exactly as before), or the first file's `viewBox` ([`Framing::Viewbox`]).
//! SVG reading itself (shapes, curves, transforms, styles) is
//! [`crate::svg_doc`] (T197); its warnings join the clip's warnings.
//!
//! [`Playback`] (T200) decides what happens after the last frame: loop
//! (default), play once then blank, hold the last frame, or ping-pong.
//!
//! Loading can raise warnings that do not stop the clip (T182): frames over
//! [`crate::ilda::BIG_FRAME_POINTS`] that will flicker at 25 kpps, colour
//! indices past the palette, ignored trailing bytes. They travel on
//! [`Clip::warnings`] and [`ClipSnapshot::warnings`] to the operator.

use crate::ilda::{big_frame_warning, parse_ilda, ParseLimits};
use crate::svg_path::{compute_bounds, no_shapes_message, normalize_polylines, parse_svg, union_bounds, Polyline, SvgImport};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Points per rendered SVG frame (~50 fps at 25 kpps).
pub const SVG_FRAME_POINTS: usize = 500;
pub const MAX_CLIP_FRAMES: usize = 5_000;
pub const MAX_FRAME_POINTS: usize = 8_000;
pub const DEFAULT_CLIP_FPS: f32 = 25.0;

#[derive(Clone, Debug, Deserialize)]
pub struct ClipFile {
    pub name: String,
    /// File contents, base64 encoded (standard alphabet, padding optional).
    pub data: String,
}

/// One source file, decoded from the upload or read from the media library.
#[derive(Clone, Debug)]
pub struct SourceFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// Decode uploaded files (base64) into source files.
pub fn decode_files(files: Vec<ClipFile>) -> Result<Vec<SourceFile>, String> {
    files
        .into_iter()
        .map(|f| match decode_base64(&f.data) {
            Ok(bytes) => Ok(SourceFile { name: f.name, bytes }),
            Err(e) => Err(format!("{}: {e}", f.name)),
        })
        .collect()
}

/// What a clip does after its last frame (T200).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Playback {
    /// Start again from the first frame (the behaviour before T200).
    #[default]
    Loop,
    /// Play once, then blank.
    Once,
    /// Play once, then stay on the last frame (`once_hold` in `.llvclip` files).
    #[serde(alias = "once_hold")]
    Hold,
    /// Forward, then back, ends not repeated.
    PingPong,
}

/// How SVG files are mapped into laser units (T196).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Framing {
    /// Union of every SVG file's drawn bounds, largest side to +/-0.5.
    #[default]
    Content,
    /// The first SVG file's `viewBox` (else its `width`/`height`).
    Viewbox,
}

/// Load options; `Default` is the behaviour before T196/T200.
#[derive(Clone, Copy, Debug, Default)]
pub struct ClipOptions {
    pub fps: Option<f32>,
    pub playback: Playback,
    pub framing: Framing,
}

#[derive(Clone, Debug)]
pub struct Clip {
    pub name: String,
    /// Shared, so a rate or playback change does not copy every frame.
    pub frames: Arc<Vec<Vec<LaserPoint>>>,
    pub fps: f32,
    pub files: usize,
    /// Load warnings for the operator; the clip still plays (T182).
    pub warnings: Vec<String>,
    pub playback: Playback,
    pub framing: Framing,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClipSnapshot {
    pub name: String,
    pub frames: usize,
    pub files: usize,
    pub fps: f32,
    pub max_points: usize,
    pub warnings: Vec<String>,
    pub playback: Playback,
    pub framing: Framing,
}

impl Clip {
    pub fn snapshot(&self) -> ClipSnapshot {
        ClipSnapshot {
            name: self.name.clone(),
            frames: self.frames.len(),
            files: self.files,
            fps: self.fps,
            max_points: self.frames.iter().map(Vec::len).max().unwrap_or(0),
            warnings: self.warnings.clone(),
            playback: self.playback,
            framing: self.framing,
        }
    }

    /// The same frames at another rate or with another playback mode.
    pub fn with_settings(&self, fps: Option<f32>, playback: Option<Playback>) -> Clip {
        Clip {
            fps: fps.map_or(self.fps, sanitize_fps),
            playback: playback.unwrap_or(self.playback),
            ..self.clone()
        }
    }

    /// Frame to show `elapsed_secs` after Play, or `None` once a
    /// [`Playback::Once`] clip has finished (the player then sends blank).
    pub fn frame_slot(&self, elapsed_secs: f32) -> Option<usize> {
        let n = self.frames.len();
        if n == 0 {
            return None;
        }
        let e = if elapsed_secs.is_finite() { elapsed_secs.max(0.0) } else { 0.0 };
        let step = (e * self.fps) as usize;
        match self.playback {
            Playback::Loop => Some(step % n),
            Playback::Once => (step < n).then_some(step),
            Playback::Hold => Some(step.min(n - 1)),
            Playback::PingPong => {
                if n == 1 {
                    return Some(0);
                }
                let period = 2 * n - 2;
                let k = step % period;
                Some(if k < n { k } else { period - k })
            }
        }
    }

    /// True once a [`Playback::Once`] clip has played its last frame.
    pub fn finished(&self, elapsed_secs: f32) -> bool {
        self.frame_slot(elapsed_secs).is_none()
    }

    /// Frame index for telemetry (the last frame once a Once clip is done).
    pub fn frame_index(&self, elapsed_secs: f32) -> usize {
        self.frame_slot(elapsed_secs).unwrap_or(self.frames.len().saturating_sub(1))
    }

    pub fn frame_at(&self, elapsed_secs: f32) -> Vec<LaserPoint> {
        self.frame_slot(elapsed_secs)
            .and_then(|i| self.frames.get(i))
            .cloned()
            .unwrap_or_else(|| vec![LaserPoint::blanked(0.0, 0.0)])
    }
}

pub fn sanitize_fps(fps: f32) -> f32 {
    if fps.is_finite() {
        fps.clamp(1.0, 60.0)
    } else {
        DEFAULT_CLIP_FPS
    }
}

/// Build a clip from uploaded files (any mix of `.ild` and `.svg`), loop
/// playback, content framing.
pub fn load_clip(files: Vec<ClipFile>, fps: Option<f32>) -> Result<Clip, String> {
    load_clip_with(files, ClipOptions { fps, ..ClipOptions::default() })
}

/// Build a clip with explicit playback and framing options.
pub fn load_clip_with(files: Vec<ClipFile>, opts: ClipOptions) -> Result<Clip, String> {
    load_files(decode_files(files)?, opts)
}

/// Put files in play order: by the last number in the name.
pub fn sort_sequence(files: &mut [SourceFile]) {
    files.sort_by_cached_key(|f| sequence_key(&f.name));
}

/// Short name for a set of files in play order: the file name, `logo_###.svg`
/// for a numbered sequence, else the first name and how many follow.
pub fn sequence_name(files: &[SourceFile]) -> String {
    let first = &files[0].name;
    if files.len() == 1 {
        return first.clone();
    }
    let key = sequence_key(first).0;
    let last_digit = first.rsplit_once('.').map_or(first.as_str(), |(stem, _)| stem).rfind(|c: char| c.is_ascii_digit());
    match last_digit {
        Some(end) if files.iter().all(|f| sequence_key(&f.name).0 == key) => {
            let start = first[..end].rfind(|c: char| !c.is_ascii_digit()).map_or(0, |i| {
                i + first[i..].chars().next().map_or(1, char::len_utf8)
            });
            format!("{}{}{}", &first[..start], "#".repeat(end + 1 - start), &first[end + 1..])
        }
        _ => format!("{first} + {} more", files.len() - 1),
    }
}

/// Build a clip from decoded source files.
pub fn load_files(mut files: Vec<SourceFile>, opts: ClipOptions) -> Result<Clip, String> {
    if files.is_empty() {
        return Err("No files selected".into());
    }
    sort_sequence(&mut files);

    let mut frames = Vec::new();
    let mut warnings = Vec::new();
    // SVG files are read first and rendered after every file is known, so
    // they can share one mapping (T196). Index into `frames` + the import.
    let mut svgs: Vec<(usize, String, SvgImport)> = Vec::new();
    // First non-empty ILDA frame name, shown next to the file name.
    let mut title: Option<String> = None;
    if files.iter().any(|f| crate::video_clip::is_video_clip_name(&f.name)) {
        if files.len() != 1 {
            return Err("Import one video clip file at a time".into());
        }
        // Video clips keep the converter frame rate (the request fps is
        // ignored) and their baked framing, but honour the playback mode.
        let mut clip = crate::video_clip::clip_from_bytes(&files[0].name, &files[0].bytes)?;
        clip.playback = opts.playback;
        return Ok(clip);
    }
    for f in &files {
        let lower = f.name.to_ascii_lowercase();
        if lower.ends_with(".ild") {
            // ParseLimits refuse oversize files before any point is decoded.
            let parsed = parse_ilda(&f.bytes, &ParseLimits::default()).map_err(|e| format!("{}: {e}", f.name))?;
            if title.is_none() {
                title = parsed.frames.iter().map(|fr| fr.name.clone()).find(|n| !n.is_empty());
            }
            warnings.extend(parsed.warnings.into_iter().map(|w| format!("{}: {w}", f.name)));
            frames.extend(parsed.frames.into_iter().map(|fr| fr.points));
        } else if lower.ends_with(".svg") {
            let text = std::str::from_utf8(&f.bytes).map_err(|_| format!("{}: not UTF-8 text", f.name))?;
            let imp = parse_svg(text).map_err(|e| format!("{}: {e}", f.name))?;
            if imp.polylines.is_empty() && files.len() == 1 {
                return Err(format!("{}: {}", f.name, no_shapes_message(&imp.warnings)));
            }
            svgs.push((frames.len(), f.name.clone(), imp));
            frames.push(Vec::new());
        } else {
            return Err(format!(
                "{}: only .ild, .svg, .llvclip and .preview files are supported",
                f.name
            ));
        }
        if frames.len() > MAX_CLIP_FRAMES {
            return Err(format!("Clip has more than {MAX_CLIP_FRAMES} frames"));
        }
    }
    render_svg_frames(&mut frames, &mut warnings, svgs, opts.framing)?;
    if let Some((i, fr)) = frames.iter().enumerate().find(|(_, fr)| fr.len() > MAX_FRAME_POINTS) {
        return Err(format!(
            "Frame {} has {} points (limit {MAX_FRAME_POINTS})",
            i + 1,
            fr.len()
        ));
    }
    // Long frames play as authored; the operator is told they will flicker.
    warnings.extend(big_frame_warning(frames.iter().map(Vec::len)));
    for fr in frames.iter_mut().filter(|fr| fr.is_empty()) {
        fr.push(LaserPoint::blanked(0.0, 0.0));
    }

    let mut name = if files.len() == 1 {
        files[0].name.clone()
    } else {
        format!("{} … {} ({} files)", files[0].name, files[files.len() - 1].name, files.len())
    };
    if let Some(t) = title {
        name.push_str(&format!(" [{t}]"));
    }
    Ok(Clip {
        name,
        frames: Arc::new(frames),
        fps: sanitize_fps(opts.fps.unwrap_or(DEFAULT_CLIP_FPS)),
        files: files.len(),
        warnings,
        playback: opts.playback,
        framing: opts.framing,
    })
}

/// Map every SVG of the clip with one shared mapping and render its frame.
fn render_svg_frames(
    frames: &mut [Vec<LaserPoint>],
    warnings: &mut Vec<String>,
    svgs: Vec<(usize, String, SvgImport)>,
    framing: Framing,
) -> Result<(), String> {
    if svgs.is_empty() {
        return Ok(());
    }
    if svgs.iter().all(|(_, _, imp)| imp.polylines.is_empty()) {
        let (_, name, imp) = &svgs[0];
        return Err(format!("{name}: {}", no_shapes_message(&imp.warnings)));
    }
    let content = union_bounds(svgs.iter().filter_map(|(_, _, imp)| compute_bounds(&imp.polylines)));
    let bounds = match framing {
        Framing::Content => content,
        Framing::Viewbox => match svgs[0].2.viewbox {
            Some((x, y, w, h)) => Some(crate::svg_path::Bounds {
                x_min: x as f32,
                x_max: (x + w) as f32,
                y_min: y as f32,
                y_max: (y + h) as f32,
            }),
            None => {
                warnings.push(format!("{}: no viewBox or size; framed by content instead", svgs[0].1));
                content
            }
        },
    };
    let Some(bounds) = bounds else { return Ok(()) };
    // Same warning from many files of a sequence: say it once, with the count.
    let mut agg: Vec<(String, String, usize)> = Vec::new();
    for (idx, name, imp) in svgs {
        for w in &imp.warnings {
            match agg.iter_mut().find(|(t, _, _)| t == w) {
                Some(e) => e.2 += 1,
                None => agg.push((w.clone(), name.clone(), 1)),
            }
        }
        if imp.polylines.is_empty() {
            agg.push(("nothing to draw; frame is blank".into(), name.clone(), 1));
            frames[idx] = vec![LaserPoint::blanked(0.0, 0.0)];
            continue;
        }
        let mut pls = imp.polylines;
        normalize_polylines(&mut pls, bounds, 0.5);
        frames[idx] = svg_show_frame(&pls, SVG_FRAME_POINTS);
    }
    for (w, first, n) in agg {
        warnings.push(if n == 1 { format!("{first}: {w}") } else { format!("{first} and {} more: {w}", n - 1) });
    }
    Ok(())
}

/// Sort key for numbered sequences: the text without the last number, then
/// the last number's value, then the full name.
fn sequence_key(name: &str) -> (String, u64, String) {
    let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
    let bytes = stem.as_bytes();
    let end = bytes.iter().rposition(u8::is_ascii_digit).map(|i| i + 1);
    match end {
        Some(end) => {
            let start = bytes[..end]
                .iter()
                .rposition(|b| !b.is_ascii_digit())
                .map(|i| i + 1)
                .unwrap_or(0);
            let n = stem[start..end].parse::<u64>().unwrap_or(u64::MAX);
            (
                format!("{}{}", &stem[..start], &stem[end..]).to_ascii_lowercase(),
                n,
                name.to_string(),
            )
        }
        None => (stem.to_ascii_lowercase(), 0, name.to_string()),
    }
}

/// Most extra points held on one vertex (4 at 25 kpps = 0.16 ms, far below
/// the 10 ms dwell guard).
pub const CORNER_DWELL_MAX: usize = 4;

/// Extra lit points to hold on a vertex for a turn of `deg` degrees (T88):
/// none under 30°, then one more per 30°, capped at [`CORNER_DWELL_MAX`].
pub fn corner_dwell_for_turn(deg: f32) -> usize {
    if !deg.is_finite() || deg < 30.0 {
        0
    } else {
        ((deg / 30.0) as usize).min(CORNER_DWELL_MAX)
    }
}

/// Per-vertex corner dwell counts for a polyline (index-aligned with its
/// points). End points get none, except the closing vertex of a closed path.
pub fn corner_points(pts: &[(f32, f32)]) -> Vec<usize> {
    let n = pts.len();
    let mut out = vec![0; n];
    let turn = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| {
        let (ux, uy, vx, vy) = (b.0 - a.0, b.1 - a.1, c.0 - b.0, c.1 - b.1);
        let (lu, lv) = ((ux * ux + uy * uy).sqrt(), (vx * vx + vy * vy).sqrt());
        if lu < 1e-6 || lv < 1e-6 {
            return 0.0;
        }
        ((ux * vx + uy * vy) / (lu * lv)).clamp(-1.0, 1.0).acos().to_degrees()
    };
    for i in 1..n.saturating_sub(1) {
        out[i] = corner_dwell_for_turn(turn(pts[i - 1], pts[i], pts[i + 1]));
    }
    let closed = n >= 4 && (pts[0].0 - pts[n - 1].0).abs() < 1e-6 && (pts[0].1 - pts[n - 1].1).abs() < 1e-6;
    if closed {
        out[n - 1] = corner_dwell_for_turn(turn(pts[n - 2], pts[0], pts[1]));
    }
    out
}

/// Greedy nearest-neighbour drawing order (T81): from `start`, repeatedly take
/// the undrawn path whose nearer end is closest, running it reversed when its
/// last point is the nearer end. Returns `(index, reversed)`. Ties keep file
/// order, so the result is deterministic. O(n^2), fine for Show frames.
pub fn order_paths_nearest(paths: &[&Polyline], start: (f32, f32)) -> Vec<(usize, bool)> {
    let d2 = |a: (f32, f32), b: (f32, f32)| (a.0 - b.0).powi(2) + (a.1 - b.1).powi(2);
    let mut left: Vec<usize> = (0..paths.len()).collect();
    let mut out = Vec::with_capacity(paths.len());
    let mut pos = start;
    while !left.is_empty() {
        let mut best = (0usize, false, f32::INFINITY);
        for (k, &i) in left.iter().enumerate() {
            let pts = &paths[i].points;
            let (f, l) = (pts[0], pts[pts.len() - 1]);
            let (df, dl) = (d2(pos, f), d2(pos, l));
            if df < best.2 {
                best = (k, false, df);
            }
            if dl < best.2 {
                best = (k, true, dl);
            }
        }
        let i = left.remove(best.0);
        let pts = &paths[i].points;
        pos = if best.1 { pts[0] } else { pts[pts.len() - 1] };
        out.push((i, best.1));
    }
    out
}

/// Total blanked travel for a drawing order, starting at `start`.
pub fn jump_travel(paths: &[&Polyline], order: &[(usize, bool)], start: (f32, f32)) -> f32 {
    let mut pos = start;
    let mut sum = 0.0;
    for &(i, rev) in order {
        let pts = &paths[i].points;
        let (f, l) = if rev { (pts[pts.len() - 1], pts[0]) } else { (pts[0], pts[pts.len() - 1]) };
        sum += ((f.0 - pos.0).powi(2) + (f.1 - pos.1).powi(2)).sqrt();
        pos = l;
    }
    sum
}

/// Options for [`svg_show_frame_with`]. `Default` is today's clip renderer:
/// spacing from this frame's length, order chosen per frame. Motion bakes
/// lock both from the full artwork so a half-drawn frame stays dimmer and
/// blanked jumps do not reshuffle (spec 5.5).
#[derive(Clone, Debug, Default)]
pub struct ShowFrameOptions {
    /// Lit-point spacing in the same units as the polylines. `None` computes
    /// spacing from this frame so the point count sits near `budget`.
    pub lit_spacing: Option<f32>,
    /// Drawing order as `(index into the input slice, reversed)`. `None`
    /// keeps the nearest-neighbour / file-order choice of [`svg_show_frame`].
    pub path_order: Option<Vec<(usize, bool)>>,
}

/// Lit spacing [`svg_show_frame`] would use for this artwork at `budget`.
pub fn svg_show_spacing(polylines: &[Polyline], budget: usize) -> f32 {
    const JUMP: usize = 6;
    let paths: Vec<&Polyline> = polylines.iter().filter(|p| p.points.len() >= 2).collect();
    if paths.is_empty() {
        return 1.0;
    }
    let seg_len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let total: f32 = paths
        .iter()
        .flat_map(|p| p.points.windows(2).map(|w| seg_len(w[0], w[1])))
        .sum::<f32>()
        .max(1e-6);
    let corner_total: usize = paths.iter().map(|p| corner_points(&p.points).iter().sum::<usize>()).sum();
    let lit_budget = budget
        .saturating_sub(paths.len() * (JUMP + 1) + corner_total)
        .max(paths.len() * 2);
    total / lit_budget as f32
}

/// Drawing order [`svg_show_frame`] would use, as indices into `polylines`.
pub fn svg_show_order(polylines: &[Polyline]) -> Vec<(usize, bool)> {
    let mut kept: Vec<usize> = Vec::new();
    let mut paths: Vec<&Polyline> = Vec::new();
    for (i, p) in polylines.iter().enumerate() {
        if p.points.len() >= 2 {
            kept.push(i);
            paths.push(p);
        }
    }
    if paths.is_empty() {
        return Vec::new();
    }
    let start = (0.0f32, 0.0f32);
    let file_order: Vec<(usize, bool)> = (0..paths.len()).map(|i| (i, false)).collect();
    let nn = order_paths_nearest(&paths, start);
    let order = if jump_travel(&paths, &nn, start) <= jump_travel(&paths, &file_order, start) {
        nn
    } else {
        file_order
    };
    order.into_iter().map(|(i, rev)| (kept[i], rev)).collect()
}

/// Render SVG polylines as one Show frame of about `budget` points: lit points
/// spread evenly by path length, 6-point blanked jumps between paths, paths
/// drawn in nearest-neighbour order (T81).
pub fn svg_show_frame(polylines: &[Polyline], budget: usize) -> Vec<LaserPoint> {
    svg_show_frame_with(polylines, budget, &ShowFrameOptions::default())
}

/// [`svg_show_frame`] with optional locked spacing and path order.
pub fn svg_show_frame_with(polylines: &[Polyline], budget: usize, opts: &ShowFrameOptions) -> Vec<LaserPoint> {
    const JUMP: usize = 6;
    let mut kept: Vec<usize> = Vec::new();
    let mut paths: Vec<&Polyline> = Vec::new();
    for (i, p) in polylines.iter().enumerate() {
        if p.points.len() >= 2 {
            kept.push(i);
            paths.push(p);
        }
    }
    if paths.is_empty() {
        return vec![LaserPoint::blanked(0.0, 0.0)];
    }
    let seg_len = |a: (f32, f32), b: (f32, f32)| ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
    let spacing = match opts.lit_spacing {
        Some(s) if s.is_finite() && s > 0.0 => s,
        _ => svg_show_spacing(polylines, budget),
    };

    let mut out = Vec::with_capacity(budget + 16);
    let mut pos = (0.0f32, 0.0f32);
    let order: Vec<(usize, bool)> = if let Some(locked) = &opts.path_order {
        locked
            .iter()
            .copied()
            .filter(|(i, _)| polylines.get(*i).is_some_and(|p| p.points.len() >= 2))
            .collect()
    } else {
        // Greedy is not optimal, so never ship an order worse than the file's.
        let file_order: Vec<(usize, bool)> = (0..paths.len()).map(|i| (kept[i], false)).collect();
        let nn_local = order_paths_nearest(&paths, pos);
        let nn: Vec<(usize, bool)> = nn_local.into_iter().map(|(i, rev)| (kept[i], rev)).collect();
        let as_local = |ord: &[(usize, bool)]| -> Vec<(usize, bool)> {
            ord.iter()
                .filter_map(|&(orig, rev)| kept.iter().position(|&k| k == orig).map(|j| (j, rev)))
                .collect()
        };
        if jump_travel(&paths, &as_local(&nn), pos) <= jump_travel(&paths, &as_local(&file_order), pos) {
            nn
        } else {
            file_order
        }
    };
    for (i, rev) in order {
        let Some(pl) = polylines.get(i) else { continue };
        if pl.points.len() < 2 {
            continue;
        }
        let reversed: Vec<(f32, f32)>;
        let pts: &[(f32, f32)] = if rev {
            reversed = pl.points.iter().rev().copied().collect();
            &reversed
        } else {
            &pl.points
        };
        let start = pts[0];
        for j in 1..=JUMP {
            let t = j as f32 / JUMP as f32;
            out.push(LaserPoint::blanked(pos.0 + (start.0 - pos.0) * t, pos.1 + (start.1 - pos.1) * t));
        }
        let (r, g, b) = pl.color;
        out.push(LaserPoint::new(start.0, start.1, r, g, b, 65535));
        let dwell = corner_points(pts);
        for (k, w) in pts.windows(2).enumerate() {
            let (a, c) = (w[0], w[1]);
            let n = (seg_len(a, c) / spacing).round().max(1.0) as usize;
            for s in 1..=n {
                let t = s as f32 / n as f32;
                out.push(LaserPoint::new(a.0 + (c.0 - a.0) * t, a.1 + (c.1 - a.1) * t, r, g, b, 65535));
            }
            // T88: hold the beam on a sharp vertex so the galvos reach it.
            for _ in 0..dwell[k + 1] {
                out.push(LaserPoint::new(c.0, c.1, r, g, b, 65535));
            }
        }
        pos = *pts.last().unwrap();
    }
    out
}

/// Standard base64 decoder (RFC 4648 alphabet; whitespace ignored, padding optional).
pub fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0u32;
    for c in s.bytes() {
        if c.is_ascii_whitespace() {
            continue;
        }
        if c == b'=' {
            break;
        }
        let v = val(c).ok_or_else(|| "invalid base64 data".to_string())?;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::is_lit;

    fn b64(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    /// Format 5 ILDA file with one frame per entry in `frames` (points per frame).
    fn ilda(frames: &[usize]) -> Vec<u8> {
        let mut buf = Vec::new();
        for (fi, &n) in frames.iter().enumerate() {
            buf.extend_from_slice(b"ILDA");
            buf.extend_from_slice(&[0, 0, 0, 5]);
            buf.extend_from_slice(b"CLIP    ");
            buf.extend_from_slice(b"TEST    ");
            buf.extend_from_slice(&(n as u16).to_be_bytes());
            buf.extend_from_slice(&(fi as u16).to_be_bytes());
            buf.extend_from_slice(&(frames.len() as u16).to_be_bytes());
            buf.extend_from_slice(&[0, 0]);
            for i in 0..n {
                buf.extend_from_slice(&((i % 300) as i16 * 100 + fi as i16).to_be_bytes());
                buf.extend_from_slice(&0i16.to_be_bytes());
                buf.extend_from_slice(&[0x00, 255, 0, 0]);
            }
        }
        // End-of-file header (0 records).
        buf.extend_from_slice(b"ILDA");
        buf.extend_from_slice(&[0, 0, 0, 5]);
        buf.extend_from_slice(&[0u8; 24]);
        buf
    }

    fn svg_file(name: &str, x: u32) -> ClipFile {
        // The stroke's blue channel carries `x`, so tests can see the play order.
        let svg = format!(r##"<svg><path d="M {x} 0 L {} 100" stroke="#ff00{x:02x}"/></svg>"##, x + 10);
        ClipFile { name: name.into(), data: b64(svg.as_bytes()) }
    }

    #[test]
    fn base64_round_trip() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"\x00\xff\x10ILDA"] {
            assert_eq!(decode_base64(&b64(data)).unwrap(), data);
        }
        assert!(decode_base64("ab$d").is_err());
    }

    #[test]
    fn ild_file_plays_all_frames_in_order() {
        let clip = load_clip(
            vec![ClipFile { name: "show.ild".into(), data: b64(&ilda(&[3, 4, 5])) }],
            Some(10.0),
        )
        .unwrap();
        assert_eq!(clip.frames.iter().map(Vec::len).collect::<Vec<_>>(), vec![3, 4, 5]);
        assert_eq!(clip.frame_index(0.0), 0);
        assert_eq!(clip.frame_index(0.15), 1);
        assert_eq!(clip.frame_index(0.25), 2);
        assert_eq!(clip.frame_index(0.35), 0, "loops");
        assert!(clip.frame_at(0.0).iter().all(is_lit));
        assert_eq!(clip.name, "show.ild [CLIP]");
    }

    #[test]
    fn numbered_sequences_sort_by_number_not_text() {
        let files = vec![
            svg_file("logo_10.svg", 10),
            svg_file("logo_2.svg", 2),
            svg_file("logo_1.svg", 1),
        ];
        let clip = load_clip(files, None).unwrap();
        assert_eq!(clip.frames.len(), 3);
        assert_eq!(clip.fps, DEFAULT_CLIP_FPS);
        // Play order follows 1, 2, 10 (blue channel = file number).
        let order: Vec<u16> = clip
            .frames
            .iter()
            .map(|f| f.iter().find(|p| is_lit(p)).unwrap().b / 257)
            .collect();
        assert_eq!(order, vec![1, 2, 10]);
        assert!(clip.name.starts_with("logo_1.svg"));
        assert!(clip.name.contains("logo_10.svg"));

        let ilds = vec![
            ClipFile { name: "b_002.ild".into(), data: b64(&ilda(&[2])) },
            ClipFile { name: "b_001.ild".into(), data: b64(&ilda(&[1])) },
        ];
        let clip = load_clip(ilds, None).unwrap();
        assert_eq!(clip.frames.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn single_svg_is_a_still_within_the_25kpps_budget() {
        let clip = load_clip(vec![svg_file("still.svg", 0)], None).unwrap();
        assert_eq!(clip.frames.len(), 1);
        assert_eq!(clip.frame_index(123.4), 0);
        let n = clip.frames[0].len();
        assert!((SVG_FRAME_POINTS / 2..=SVG_FRAME_POINTS + 16).contains(&n), "{n} points");
    }

    fn svg_named(name: &str, svg: &str) -> ClipFile {
        ClipFile { name: name.into(), data: b64(svg.as_bytes()) }
    }

    fn lit_x_range(frame: &[LaserPoint]) -> (f32, f32) {
        frame.iter().filter(|p| is_lit(p)).fold((f32::INFINITY, f32::NEG_INFINITY), |(a, b), p| (a.min(p.x), b.max(p.x)))
    }

    /// T196 / G1: a square that moves right across a 2-file sequence moves on
    /// the laser too (before: both frames were rescaled to the same place).
    #[test]
    fn g1_sequence_shares_one_mapping_so_motion_survives() {
        let f = |x: u32| format!(r##"<svg viewBox="0 0 100 100"><rect x="{x}" y="40" width="20" height="20" stroke="#ffffff"/></svg>"##);
        let clip = load_clip(vec![svg_named("seq_001.svg", &f(10)), svg_named("seq_002.svg", &f(60))], None).unwrap();
        let (a0, a1) = lit_x_range(&clip.frames[0]);
        let (b0, b1) = lit_x_range(&clip.frames[1]);
        // Union bounds x 10..80 (span 70) -> 1/70 per unit; square 20 wide = 0.2857.
        assert!((a1 - a0 - 0.2857).abs() < 1e-3 && (b1 - b0 - 0.2857).abs() < 1e-3, "same size: {a0} {a1} {b0} {b1}");
        assert!((a0 + 0.5).abs() < 1e-4, "first square starts at the left edge: {a0}");
        assert!((b1 - 0.5).abs() < 1e-4, "second square ends at the right edge: {b1}");
        assert!(b0 - a0 > 0.7, "moved right by 50/70");

        let vb = load_clip_with(
            vec![svg_named("seq_001.svg", &f(10)), svg_named("seq_002.svg", &f(60))],
            ClipOptions { framing: Framing::Viewbox, ..ClipOptions::default() },
        )
        .unwrap();
        let (a0, a1) = lit_x_range(&vb.frames[0]);
        assert!((a0 + 0.4).abs() < 1e-4 && (a1 + 0.2).abs() < 1e-4, "viewBox framing keeps absolute placement: {a0} {a1}");
        assert_eq!(vb.snapshot().framing, Framing::Viewbox);
    }

    #[test]
    fn single_still_keeps_its_own_bounds_and_matches_the_renderer() {
        let svg = r##"<svg><polyline points="0,0 30,10 60,0" stroke="#ff0000"/></svg>"##;
        let clip = load_clip(vec![svg_named("still.svg", svg)], None).unwrap();
        let direct = svg_show_frame(&crate::svg_path::parse_svg_polylines(svg, 0.5).unwrap(), SVG_FRAME_POINTS);
        assert_eq!(clip.frames[0].len(), direct.len());
        assert!(clip.frames[0].iter().zip(&direct).all(|(a, b)| a.x.to_bits() == b.x.to_bits() && a.y.to_bits() == b.y.to_bits() && (a.r, a.g, a.b) == (b.r, b.g, b.b)));
    }

    #[test]
    fn svg_warnings_reach_the_clip_once_per_sequence() {
        let f = |i: u32| svg_named(&format!("w_{i}.svg"), &format!(r##"<svg><text>x</text><line x2="{}" stroke="bogus"/></svg>"##, i + 1));
        let clip = load_clip((1..=3).map(f).collect(), None).unwrap();
        let w = clip.warnings.join(" | ");
        assert!(w.contains("w_1.svg and 2 more: <text> is not supported"), "{w}");
        assert!(w.contains("unreadable colour 'bogus'"), "{w}");
        // A blank frame inside a sequence is allowed and said.
        let clip = load_clip(vec![svg_named("b_1.svg", r##"<svg><line x2="1"/></svg>"##), svg_named("b_2.svg", "<svg/>")], None).unwrap();
        assert_eq!(clip.frames.len(), 2);
        assert!(clip.frames[1].iter().all(|p| !is_lit(p)));
        assert!(clip.warnings.iter().any(|w| w.contains("b_2.svg: nothing to draw")), "{:?}", clip.warnings);
        // A single file with nothing drawable is refused, with the reason.
        let e = load_clip(vec![svg_named("t.svg", "<svg><text>hi</text></svg>")], None).err().unwrap();
        assert!(e.contains("No drawable SVG shapes") && e.contains("<text>"), "{e}");
        let e = load_clip(vec![svg_named("bad.svg", "<svg><g></svg>")], None).err().unwrap();
        assert!(e.starts_with("bad.svg: XML error at line 1"), "{e}");
    }

    fn numbered(n: usize, playback: Playback) -> Clip {
        let clip = load_clip(vec![ClipFile { name: "p.ild".into(), data: b64(&ilda(&vec![2; n])) }], Some(10.0)).unwrap();
        clip.with_settings(None, Some(playback))
    }

    /// T200 / G5: every playback mode, at 10 fps (one frame per 0.1 s).
    #[test]
    fn playback_modes() {
        let at = |c: &Clip, t: f32| c.frame_slot(t);
        let l = numbered(3, Playback::Loop);
        assert_eq!([0.0, 0.1, 0.2, 0.3, 0.45].map(|t| at(&l, t)), [Some(0), Some(1), Some(2), Some(0), Some(1)]);
        let o = numbered(3, Playback::Once);
        assert_eq!([0.0, 0.25, 0.3, 5.0].map(|t| at(&o, t)), [Some(0), Some(2), None, None]);
        assert!(o.finished(0.31) && !o.finished(0.29));
        assert!(o.frame_at(0.31).iter().all(|p| !is_lit(p)), "once blanks after the last frame");
        assert_eq!(o.frame_index(0.31), 2, "telemetry shows the last frame");
        let h = numbered(3, Playback::Hold);
        assert_eq!([0.0, 0.25, 0.3, 99.0].map(|t| at(&h, t)), [Some(0), Some(2), Some(2), Some(2)]);
        assert!(h.frame_at(99.0).iter().all(is_lit));
        let p = numbered(4, Playback::PingPong);
        let seq: Vec<_> = (0..9).map(|i| at(&p, i as f32 * 0.1 + 0.01).unwrap()).collect();
        assert_eq!(seq, [0, 1, 2, 3, 2, 1, 0, 1, 2], "ends not repeated");
        // One-frame clips: loop, hold and ping-pong stay; once blanks after one period.
        assert_eq!(numbered(1, Playback::PingPong).frame_slot(5.0), Some(0));
        assert_eq!(numbered(1, Playback::Once).frame_slot(0.05), Some(0));
        assert_eq!(numbered(1, Playback::Once).frame_slot(0.15), None);
        // Rate change keeps the mode; NaN time is time zero.
        assert_eq!(o.with_settings(Some(20.0), None).playback, Playback::Once);
        assert_eq!(o.frame_slot(f32::NAN), Some(0));
        // Default and JSON names.
        assert_eq!(load_clip(vec![svg_file("a.svg", 1)], None).unwrap().playback, Playback::Loop);
        assert_eq!(serde_json::to_string(&Playback::PingPong).unwrap(), "\"ping_pong\"");
    }

    #[test]
    fn bad_uploads_are_rejected() {
        assert!(load_clip(vec![], None).is_err());
        assert!(load_clip(vec![ClipFile { name: "a.png".into(), data: b64(b"x") }], None).is_err());
        assert!(load_clip(vec![ClipFile { name: "a.ild".into(), data: b64(b"NOPE") }], None).is_err());
        assert!(load_clip(
            vec![ClipFile { name: "big.ild".into(), data: b64(&ilda(&[MAX_FRAME_POINTS + 1])) }],
            None
        )
        .is_err());
        assert_eq!(sanitize_fps(f32::NAN), DEFAULT_CLIP_FPS);
        assert_eq!(sanitize_fps(500.0), 60.0);
    }

    #[test]
    fn big_ild_frames_play_as_authored_with_a_flicker_warning() {
        use crate::ilda::BIG_FRAME_POINTS;
        let ild = |name: &str, frames: &[usize]| ClipFile { name: name.into(), data: b64(&ilda(frames)) };

        let clip = load_clip(vec![ild("big.ild", &[1_200, 10, 1_001])], None).unwrap();
        assert_eq!(clip.frames.iter().map(Vec::len).collect::<Vec<_>>(), vec![1_200, 10, 1_001], "not decimated");
        assert_eq!(clip.warnings.len(), 1, "{:?}", clip.warnings);
        let w = &clip.warnings[0];
        assert!(w.starts_with("2 of 3 frames over 1000 points") && w.contains("frame 1, 1200 points"), "{w}");
        assert_eq!(clip.snapshot().warnings, clip.warnings, "reaches the status API");

        let at_limit = load_clip(vec![ild("ok.ild", &[BIG_FRAME_POINTS, 3])], None).unwrap();
        assert!(at_limit.warnings.is_empty(), "{:?}", at_limit.warnings);
        assert!(load_clip(vec![svg_file("still.svg", 0)], None).unwrap().warnings.is_empty());

        // One warning for a whole numbered sequence, frames counted across files.
        let seq = load_clip(vec![ild("s_2.ild", &[1_500]), ild("s_1.ild", &[5])], None).unwrap();
        assert_eq!(seq.warnings.len(), 1, "{:?}", seq.warnings);
        assert!(seq.warnings[0].contains("1 of 2 frames") && seq.warnings[0].contains("frame 2, 1500 points"));

        // Parser warnings name their file.
        let mut padded = ilda(&[3]);
        padded.extend_from_slice(&[0; 5]);
        let clip = load_clip(vec![ClipFile { name: "pad.ild".into(), data: b64(&padded) }], None).unwrap();
        assert_eq!(clip.warnings, ["pad.ild: ignored 5 byte(s) after the end-of-file header"]);
    }

    fn pl(pts: &[(f32, f32)]) -> Polyline {
        Polyline { points: pts.to_vec(), color: (65535, 65535, 65535) }
    }

    #[test]
    fn nearest_order_cuts_travel_and_keeps_lit_geometry() {
        // Drawn in a bad file order: far, near, middle, and one path stored
        // "backwards" relative to where the beam ends up.
        let src = vec![
            pl(&[(0.8, 0.8), (0.9, 0.8)]),
            pl(&[(0.0, 0.1), (0.1, 0.1)]),
            pl(&[(0.5, 0.4), (0.3, 0.3)]),
            pl(&[(-0.6, -0.6), (-0.5, -0.5), (-0.4, -0.6)]),
        ];
        let refs: Vec<&Polyline> = src.iter().collect();
        let file: Vec<(usize, bool)> = (0..refs.len()).map(|i| (i, false)).collect();
        let nn = order_paths_nearest(&refs, (0.0, 0.0));
        let (a, b) = (jump_travel(&refs, &file, (0.0, 0.0)), jump_travel(&refs, &nn, (0.0, 0.0)));
        assert!(b < a * 0.8, "nearest {b} vs file {a}");
        assert_eq!(nn[0], (1, false));
        assert_eq!(nn[1], (2, true), "middle path runs reversed from its near end");
        assert_eq!(order_paths_nearest(&refs, (0.0, 0.0)), nn, "deterministic");

        // Same lit points as drawing the paths one by one in file order.
        let key = |p: &LaserPoint| ((p.x * 1e4).round() as i32, (p.y * 1e4).round() as i32);
        let lit = |v: &[LaserPoint]| {
            let mut k: Vec<_> = v.iter().filter(|p| p.r > 0 || p.g > 0 || p.b > 0).map(key).collect();
            k.sort();
            k.dedup();
            k
        };
        let frame = svg_show_frame(&src, 400);
        let mut each: Vec<LaserPoint> = Vec::new();
        // Per-path frames use the same spacing only for one path, so compare
        // the vertex set, which must appear lit in both.
        for p in &src {
            for &(x, y) in &p.points {
                each.push(LaserPoint::new(x, y, 65535, 65535, 65535, 65535));
            }
        }
        let got = lit(&frame);
        for v in lit(&each) {
            assert!(got.binary_search(&v).is_ok(), "vertex {v:?} missing");
        }
    }

    #[test]
    fn nearest_order_never_longer_than_file_order_on_random_sets() {
        let mut seed = 0x2545F491u32;
        let mut rnd = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32) * 1.6 - 0.8
        };
        for _ in 0..50 {
            let src: Vec<Polyline> = (0..12).map(|_| pl(&[(rnd(), rnd()), (rnd(), rnd())])).collect();
            let refs: Vec<&Polyline> = src.iter().collect();
            let file: Vec<(usize, bool)> = (0..refs.len()).map(|i| (i, false)).collect();
            let nn = order_paths_nearest(&refs, (0.0, 0.0));
            let mut seen: Vec<usize> = nn.iter().map(|o| o.0).collect();
            seen.sort();
            assert_eq!(seen, (0..12).collect::<Vec<_>>(), "every path drawn once");
            assert!(jump_travel(&refs, &nn, (0.0, 0.0)) <= jump_travel(&refs, &file, (0.0, 0.0)) + 1e-4);
        }
    }

    #[test]
    fn corner_dwell_holds_sharp_vertices_only() {
        assert_eq!(corner_dwell_for_turn(0.0), 0);
        assert_eq!(corner_dwell_for_turn(20.0), 0);
        assert_eq!(corner_dwell_for_turn(90.0), 3);
        assert_eq!(corner_dwell_for_turn(180.0), CORNER_DWELL_MAX);
        assert_eq!(corner_dwell_for_turn(f32::NAN), 0);
        // Straight line: no dwell anywhere.
        assert_eq!(corner_points(&[(0.0, 0.0), (0.2, 0.0), (0.4, 0.0)]), vec![0, 0, 0]);
        // Closed square: every corner, including the closing one, gets 3.
        let sq = [(-0.4, -0.4), (0.4, -0.4), (0.4, 0.4), (-0.4, 0.4), (-0.4, -0.4)];
        assert_eq!(corner_points(&sq), vec![0, 3, 3, 3, 3]);

        // In a frame: the 90° vertex appears 1 + 3 times, the budget holds.
        let frame = svg_show_frame(&[pl(&sq)], SVG_FRAME_POINTS);
        let at = |x: f32, y: f32| frame.iter().filter(|p| p.r > 0 && (p.x - x).abs() < 1e-6 && (p.y - y).abs() < 1e-6).count();
        assert_eq!(at(0.4, 0.4), 4, "corner held");
        assert!(frame.len() <= SVG_FRAME_POINTS + 16, "{} points", frame.len());

        // Never near the Show dwell guard: the longest run of identical lit
        // points lasts well under 10 ms at 25 kpps.
        let mut run = 1;
        let mut longest = 1;
        for w in frame.windows(2) {
            if w[0].x == w[1].x && w[0].y == w[1].y && w[1].r > 0 {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 1;
            }
        }
        assert!(longest as f32 / 25_000.0 * 1000.0 < 1.0, "{longest} points held");
    }
}