//! Movie frame to laser outline tracing.
//!
//! Pure functions over RGB pixels: no engine state, no device, no clock. The
//! Video studio (`video_studio.rs`) and the standalone preview worker
//! (`examples/video_sim.rs`) both trace with this module, so a look tuned in
//! one matches the other.
//!
//! With a [`Scene`] the tracer knows which part of the canvas holds picture.
//! It then drops the edges of the picture itself, traces holes, ranks strong
//! edges first, and fits the picture to the same +/-0.5 field `.svg` art uses,
//! so a clip sits inside the default safety zone instead of being cut by it.

use crate::clip::svg_show_frame;
use crate::svg_path::Polyline;
use serde::{Deserialize, Serialize};

type P = (f32, f32);
/// Points a traced frame may hold.
pub const MAX_POINTS: usize = 500;
/// Brightness steps up to the first are camera noise, and from the second on
/// they are movement.
const NOISE: (f32, f32) = (16., 40.);
/// Half width of the output field the longest picture side fills.
pub const FIT: f32 = 0.5;

/// How to trace. The first six fields are the v1 recipe.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub width: usize,
    pub look: String,
    pub threshold: u16,
    pub blur: f32,
    pub detail: f32,
    pub stability: f32,
    /// Trace only what differs from the clip's still background.
    #[serde(default)]
    pub moving: bool,
    /// `source`, `vivid` or `#rrggbb`.
    #[serde(default = "source_colour")]
    pub colour: String,
    /// Shortest outline kept, in analysis pixels.
    #[serde(default = "min_outline")]
    pub clean: usize,
}
fn source_colour() -> String {
    "source".into()
}
fn min_outline() -> usize {
    6
}
/// `#rrggbb` as RGB bytes.
fn hex_colour(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let at = |i| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([at(0)?, at(2)?, at(4)?])
}
impl Recipe {
    pub fn valid(&self) -> bool {
        matches!(self.width, 320 | 640)
            && matches!(
                self.look.as_str(),
                "Outline" | "Silhouette" | "Colour Outline" | "Stable Colour"
            )
            && (1..=1000).contains(&self.threshold)
            && (0.0..=3.).contains(&self.blur)
            && (0.25..=8.).contains(&self.detail)
            && (0.0..=0.5).contains(&self.stability)
            && (6..=200).contains(&self.clean)
            && (matches!(self.colour.as_str(), "source" | "vivid") || hex_colour(&self.colour).is_some())
    }
    /// Only the v1 fields are in use, within their v1 ranges.
    pub fn is_v1(&self) -> bool {
        self.threshold <= 255 && !self.moving && self.colour == "source" && self.clean == 6
    }
    fn is_fill(&self) -> bool {
        matches!(self.look.as_str(), "Silhouette" | "Stable Colour")
    }
    /// Bytes of one RGB frame at this width (16:9 canvas).
    pub fn frame_bytes(&self) -> usize {
        frame_bytes(self.width)
    }
    fn paint(&self, c: [u8; 3]) -> [u8; 3] {
        if let Some(fixed) = hex_colour(&self.colour) {
            return fixed;
        }
        if self.colour != "vivid" {
            return c;
        }
        // Full drive in the source's hue. Near-black and grey have none: white.
        let (hi, lo) = (c[0].max(c[1]).max(c[2]) as i32, c[0].min(c[1]).min(c[2]) as i32);
        if hi < 28 || (hi - lo) * 100 < hi * 18 {
            return [255; 3];
        }
        // Take out most of the grey part, then scale the peak to full.
        let base = lo * 7 / 10;
        c.map(|v| ((v as i32 - base) * 255 / (hi - base)).clamp(0, 255) as u8)
    }
}
pub fn frame_bytes(width: usize) -> usize {
    width * width * 9 / 16 * 3
}

/// Where the picture sits on the canvas (x, y, w, h in pixels).
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Content {
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
}
impl Content {
    pub fn valid(&self, width: usize) -> bool {
        self.w >= 16 && self.h >= 16 && self.x + self.w <= width && self.y + self.h <= width * 9 / 16
    }
    fn holds(&self, i: usize, w: usize, inset: usize) -> bool {
        let (x, y) = (i % w, i / w);
        x >= self.x + inset && y >= self.y + inset && x + inset < self.x + self.w && y + inset < self.y + self.h
    }
}
/// What a whole clip tells the tracer about each of its frames.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub content: Content,
    /// The still background, for `moving` recipes.
    pub background: Option<&'a [u8]>,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct Traced {
    /// x and y times 10000, then r, g, b, lit.
    pub points: Vec<[i32; 6]>,
    pub warning: &'static str,
    pub input: usize,
    pub kept: usize,
    pub specks: usize,
    pub filtered: usize,
    pub rank_drops: usize,
    pub budget_drops: usize,
    /// Length of every outline before ranking, for the automatic level.
    #[serde(skip)]
    pub length: f32,
}

fn luminance(c: &[u8]) -> i32 {
    (54 * c[0] as i32 + 183 * c[1] as i32 + 19 * c[2] as i32) >> 8
}
/// Outline pixels, and the edge strength per pixel (empty for filled looks).
fn mask(gray: &[i32], r: &Recipe, scene: Option<Scene>) -> (Vec<bool>, Vec<i32>) {
    let w = r.width;
    let n = gray.len();
    let mut a = gray.to_vec();
    if r.blur > 0. {
        let radius = (r.blur * 2.).ceil() as i32;
        let kernel: Vec<_> = (-radius..=radius)
            .map(|x| (x, (-0.5 * (x as f32 / r.blur).powi(2)).exp()))
            .collect();
        let sum: f32 = kernel.iter().map(|k| k.1).sum();
        // Rows, then columns, holding the edge pixels past the border.
        let nearest = |v: f32| (v / sum + 0.5) as i32;
        let pad = radius as usize;
        let mut line = vec![0f32; w + 2 * pad];
        for row in a.chunks_exact_mut(w) {
            for (x, v) in line.iter_mut().enumerate() {
                *v = row[x.saturating_sub(pad).min(w - 1)] as f32;
            }
            for (x, v) in row.iter_mut().enumerate() {
                *v = nearest(kernel.iter().zip(&line[x..]).map(|(k, v)| k.1 * v).sum());
            }
        }
        let rows = n / w;
        let mut b = vec![0; n];
        let mut acc = vec![0f32; w];
        for (y, out) in b.chunks_exact_mut(w).enumerate() {
            acc.fill(0.);
            for &(d, k) in &kernel {
                let from = (y as i32 + d).clamp(0, rows as i32 - 1) as usize * w;
                for (s, &v) in acc.iter_mut().zip(&a[from..from + w]) {
                    *s += v as f32 * k;
                }
            }
            for (o, &v) in out.iter_mut().zip(&acc) {
                *o = nearest(v);
            }
        }
        a = b;
    }
    let mut out = vec![false; n];
    let mut mag = vec![];
    if r.is_fill() && scene.is_some() {
        // Every border of the bright area, holes included.
        let t = r.threshold as i32;
        for i in w + 1..n - w - 1 {
            out[i] = a[i] >= t && [i - 1, i + 1, i - w, i + w].iter().any(|&j| a[j] < t);
        }
    } else if r.is_fill() {
        // Only foreground bordering exterior background, ignoring holes.
        let mut seen = vec![false; n];
        let mut stack = vec![];
        for i in 0..n {
            if i < w || i >= n - w || i % w == 0 || i % w == w - 1 {
                stack.push(i)
            }
        }
        while let Some(i) = stack.pop() {
            if seen[i] {
                continue;
            }
            seen[i] = true;
            if a[i] >= r.threshold as i32 {
                out[i] = true;
                continue;
            }
            if i >= w {
                stack.push(i - w)
            }
            if i + w < n {
                stack.push(i + w)
            }
            if i % w > 0 {
                stack.push(i - 1)
            }
            if i % w < w - 1 {
                stack.push(i + 1)
            }
        }
    } else {
        // Sobel gradient, non-maximum suppression and connected hysteresis.
        mag = vec![0; n];
        let mut dir = vec![1; n];
        for i in w + 1..n - w - 1 {
            if i % w == 0 || i % w == w - 1 {
                continue;
            }
            let dx = a[i - w + 1] + 2 * a[i + 1] + a[i + w + 1]
                - a[i - w - 1]
                - 2 * a[i - 1]
                - a[i + w - 1];
            let dy = a[i + w - 1] + 2 * a[i + w] + a[i + w + 1]
                - a[i - w - 1]
                - 2 * a[i - w]
                - a[i - w + 1];
            mag[i] = dx.abs() + dy.abs();
            dir[i] = if dy.abs() * 5 < dx.abs() * 2 {
                1
            } else if dx.abs() * 5 < dy.abs() * 2 {
                w
            } else if dx * dy > 0 {
                w + 1
            } else {
                w - 1
            };
        }
        let mut weak = vec![false; n];
        let mut stack = vec![];
        for i in w + 1..n - w - 1 {
            let d = dir[i];
            let m = mag[i];
            if m >= mag[i - d] && m > mag[i + d] && m * 5 >= 2 * r.threshold as i32 {
                weak[i] = true;
                if m >= r.threshold as i32 {
                    stack.push(i)
                }
            }
        }
        while let Some(i) = stack.pop() {
            if !weak[i] {
                continue;
            }
            weak[i] = false;
            out[i] = true;
            for j in neighbours(i, w) {
                if weak[j] {
                    stack.push(j)
                }
            }
        }
    }
    if let Some(s) = scene {
        // The picture's own border is not an outline.
        for (i, v) in out.iter_mut().enumerate() {
            *v &= s.content.holds(i, w, 3);
        }
    }
    (out, mag)
}
fn neighbours(i: usize, w: usize) -> [usize; 8] {
    [
        i + 1,
        i + w,
        i - 1,
        i - w,
        i + w + 1,
        i + w - 1,
        i - w - 1,
        i - w + 1,
    ]
}
fn distance(a: P, b: P) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}
fn simplify(p: &[P], eps: f32) -> Vec<P> {
    let end = p.len() - 1;
    let mut keep = vec![false; p.len()];
    keep[0] = true;
    keep[end] = true;
    let mut todo = vec![(0, end)];
    while let Some((l, h)) = todo.pop() {
        let (x, y) = p[l];
        let dx = p[h].0 - x;
        let dy = p[h].1 - y;
        let mut best = eps;
        let mut mid = l;
        for (j, &(u, v)) in p.iter().enumerate().take(h).skip(l + 1) {
            let t = (((u - x) * dx + (v - y) * dy) / (dx * dx + dy * dy).max(0.001)).clamp(0., 1.);
            let d = distance((u, v), (x + t * dx, y + t * dy));
            if d > best {
                best = d;
                mid = j
            }
        }
        if mid != l {
            keep[mid] = true;
            todo.extend([(l, mid), (mid, h)])
        }
    }
    p.iter()
        .zip(keep)
        .filter_map(|(&a, b)| b.then_some(a))
        .collect()
}
struct Path {
    pts: Vec<P>,
    /// Rank: length, weighted by edge strength when the scene is known.
    score: f32,
    center: P,
    len: f32,
    color: (u16, u16, u16),
}
#[derive(Default)]
pub struct Trace {
    gray: Vec<i32>,
    signal: Vec<i32>,
    paths: Vec<Path>,
}
impl Trace {
    /// `rgb` must hold exactly [`Recipe::frame_bytes`] bytes.
    pub fn frame(&mut self, r: &Recipe, rgb: &[u8], scene: Option<Scene>) -> Traced {
        let w = r.width;
        let mut gray: Vec<_> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| luminance(c))
            .collect();
        let n = gray.len();
        // Reject isolated source specks before blur can inflate their edge walks.
        // Ignore near-black bridges for connectivity only. Keep shadow values
        // in the image and use peak RGB so saturated blue stays connected.
        let mut seen: Vec<_> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|c| c.iter().all(|&v| v <= 12))
            .collect();
        let mut component = Vec::new();
        let mut specks = 0;
        for seed in 0..n {
            if seen[seed] || gray[seed] == 0 {
                continue;
            }
            component.clear();
            component.push(seed);
            seen[seed] = true;
            let mut cursor = 0;
            while cursor < component.len() {
                let i = component[cursor];
                cursor += 1;
                let (x, y) = (i % w, i / w);
                for row in y.saturating_sub(1)..=(y + 1).min(n / w - 1) {
                    for col in x.saturating_sub(1)..=(x + 1).min(w - 1) {
                        let j = row * w + col;
                        if !seen[j] && gray[j] != 0 {
                            seen[j] = true;
                            component.push(j);
                        }
                    }
                }
            }
            if component.len() < 6 {
                specks += 1;
                for &i in &component {
                    gray[i] = 0;
                }
            }
        }
        // Luma-only Sobel misses saturated blue against black at the default threshold.
        let mut signal: Vec<i32> = match (r.look.as_str(), scene.and_then(|s| s.background)) {
            (_, Some(bg)) if r.moving => rgb
                .iter()
                .zip(bg)
                .map(|(a, b)| i32::from(a.abs_diff(*b)))
                .collect::<Vec<_>>()
                .as_chunks::<3>()
                .0
                .iter()
                .map(|d| (2 * d[0].max(d[1]).max(d[2])).min(255))
                .collect(),
            // A single exterior boundary avoids paired gradient ridges.
            // Preserve blue subjects that have little luminance.
            ("Stable Colour", _) => rgb
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&gray)
                .map(|(c, &y)| if y == 0 { 0 } else { y.max(i32::from(c[2]) * 3 / 4) })
                .collect(),
            ("Colour Outline", _) => rgb
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&gray)
                .map(|(c, &y)| if y == 0 { 0 } else { (y + i32::from(c[0].max(c[1]).max(c[2]))) / 2 })
                .collect(),
            _ => gray.clone(),
        };
        let cut = self.gray.len() != n
            || gray
                .iter()
                .zip(&self.gray)
                .map(|(a, b)| (a - b).unsigned_abs() as usize)
                .sum::<usize>()
                > 64 * n;
        if let Some(s) = scene {
            for (i, v) in signal.iter_mut().enumerate() {
                if !s.content.holds(i, w, 0) {
                    *v = 0;
                }
            }
            // Camera noise makes edges flicker: lean on the previous frame, but
            // only for differences the size of noise. A bigger one is a shape
            // that moved, and blending it would leave its old outline behind.
            if !cut && self.signal.len() == n {
                for (v, &old) in signal.iter_mut().zip(&self.signal) {
                    let d = (old - *v) as f32;
                    *v += (d * r.stability * ((NOISE.1 - d.abs()) / (NOISE.1 - NOISE.0)).clamp(0., 1.)) as i32;
                }
            }
        }
        let (mut m, mag) = mask(&signal, r, scene);
        self.signal = signal;
        if cut {
            self.paths.clear()
        }
        self.gray = gray;
        // Replicate the outer edge one pixel inward before reserving a guard border.
        for i in 0..n {
            if i < w || i >= n - w || i % w == 0 || i % w == w - 1 {
                if m[i] {
                    m[(i / w).clamp(1, n / w - 2) * w + (i % w).clamp(1, w - 2)] = true;
                }
                m[i] = false;
            }
        }
        let mut paths = vec![];
        let mut count = 0;
        let mut vertices = 0;
        for i in 0..n {
            if !m[i] {
                continue;
            }
            let mut j = i;
            let mut p = vec![];
            let mut colors = vec![];
            loop {
                m[j] = false;
                p.push(((j % w) as f32, (j / w) as f32));
                let best = neighbours(j, w)
                    .into_iter()
                    .chain([j])
                    .max_by_key(|&k| self.gray[k])
                    .unwrap();
                colors.push(best);
                if p.len() > 4096 {
                    break;
                }
                match neighbours(j, w).into_iter().find(|&k| m[k]) {
                    Some(k) => j = k,
                    None => break,
                }
            }
            count += 1;
            vertices += p.len();
            if count > 4096 || vertices > 100000 {
                self.paths.clear();
                return Traced { warning: "complexity limit", input: count, length: f32::MAX, ..Default::default() };
            }
            if p.len() < r.clean {
                continue;
            }
            let edge = if scene.is_some() && !mag.is_empty() {
                (p.iter().map(|&(x, y)| mag[y as usize * w + x as usize] as f32).sum::<f32>() / p.len() as f32).sqrt()
            } else {
                1.
            };
            if distance(p[0], *p.last().unwrap()) <= 1.5 {
                p.push(p[0]);
            }
            let pts = simplify(&p, r.detail);
            let len = pts.windows(2).map(|a| distance(a[0], a[1])).sum::<f32>();
            if len < 2. {
                continue;
            }
            let center = pts.iter().fold((0., 0.), |(x, y), a| {
                (x + a.0 / pts.len() as f32, y + a.1 / pts.len() as f32)
            });
            colors.sort_by_key(|&k| self.gray[k]);
            let k = colors[colors.len() / 2];
            let g = self.gray[k] as u16 * 257;
            let color = if r.look == "Colour Outline" {
                let c = r.paint([rgb[k * 3], rgb[k * 3 + 1], rgb[k * 3 + 2]]);
                (c[0] as u16 * 257, c[1] as u16 * 257, c[2] as u16 * 257)
            } else if scene.is_some() {
                (65535, 65535, 65535)
            } else {
                (g, g, g)
            };
            if color != (0, 0, 0) {
                paths.push(Path {
                    pts,
                    len,
                    score: len * edge,
                    center,
                    color,
                });
            }
        }
        paths.sort_by(|a, b| b.score.total_cmp(&a.score));
        let length = paths.iter().map(|p| p.len).sum::<f32>();
        let eligible = paths.len();
        paths.truncate(32);
        let ranked = paths.len();
        // Canvas pixels to output field.
        let (cx, cy, scale) = match scene.map(|s| s.content) {
            Some(c) => (c.x as f32 + c.w as f32 / 2., c.y as f32 + c.h as f32 / 2., 2. * FIT / c.w.max(c.h) as f32),
            None => (w as f32 / 2., (n / w) as f32 / 2., 2. / w as f32),
        };
        let mut lines = vec![];
        for path in &mut paths {
            if let Some((id, _)) = self
                .paths
                .iter()
                .enumerate()
                .filter(|(_, q)| {
                    (0.5..=2.).contains(&(q.len / path.len))
                        && distance(q.center, path.center) <= 8.
                })
                .min_by(|(_, a), (_, b)| {
                    distance(a.center, path.center).total_cmp(&distance(b.center, path.center))
                })
            {
                let old = self.paths.remove(id);
                if distance(old.pts[0], path.pts[0])
                    > distance(old.pts[0], *path.pts.last().unwrap())
                {
                    path.pts.reverse()
                }
                if path.pts.len() == old.pts.len() {
                    for (a, b) in path.pts.iter_mut().zip(old.pts) {
                        if distance(*a, b) <= 8. {
                            a.0 += (b.0 - a.0) * r.stability;
                            a.1 += (b.1 - a.1) * r.stability;
                        }
                    }
                }
            }
            lines.push(Polyline {
                points: path
                    .pts
                    .iter()
                    .map(|&(x, y)| {
                        ((x - cx) * scale, (cy - y) * scale)
                    })
                    .collect(),
                color: path.color,
            });
        }
        // Avoid stretching short contours to fill the entire frame.
        let cap = (paths
            .iter()
            .map(|p| p.len.ceil() as usize * 3)
            .sum::<usize>())
        .clamp(32, MAX_POINTS);
        let mut budget = cap;
        let pts = loop {
            let frame = svg_show_frame(&lines, budget);
            if frame.len() <= MAX_POINTS {
                break frame;
            }
            // Allow rounding slack before sacrificing a whole contour.
            if budget == cap {
                budget = cap - 30
            } else {
                lines.pop();
                budget = cap
            }
        };
        paths.truncate(lines.len());
        self.paths = paths;
        // Resolve colour after resampling, without changing blanking or point count.
        let mut pts = pts;
        if r.look == "Stable Colour" {
            for p in pts.iter_mut().filter(|p| p.intensity > 0) {
                let x = (p.x / scale + cx).round() as usize;
                let y = (cy - p.y / scale).round() as usize;
                let mut score = 0;
                let mut colour = [0u8; 3];
                for row in y.saturating_sub(2)..=(y + 2).min(n / w - 1) {
                    for col in x.saturating_sub(2)..=(x + 2).min(w - 1) {
                        let k = row * w + col;
                        if self.gray[k] == 0 {
                            continue;
                        }
                        let c = &rgb[3 * k..3 * k + 3];
                        let value = i32::from(c[0].max(c[1]).max(c[2]))
                            - 8 * (row.abs_diff(y).pow(2) + col.abs_diff(x).pow(2)) as i32;
                        if value > score {
                            score = value;
                            colour.copy_from_slice(c);
                        }
                    }
                }
                [p.r, p.g, p.b] = r.paint(colour).map(|v| u16::from(v) * 257);
            }
        }
        let points = pts
            .iter()
            .map(|p| {
                [
                    (p.x * 10000.).round() as i32,
                    (p.y * 10000.).round() as i32,
                    (p.r >> 8) as i32,
                    (p.g >> 8) as i32,
                    (p.b >> 8) as i32,
                    i32::from(p.intensity > 0),
                ]
            })
            .collect();
        Traced {
            points,
            input: count,
            kept: lines.len(),
            specks,
            filtered: count - eligible,
            rank_drops: eligible - ranked,
            budget_drops: ranked - lines.len(),
            warning: if eligible > 0 && lines.is_empty() {
                "no path fits"
            } else if eligible > lines.len() {
                "reduced"
            } else {
                ""
            },
            length,
        }
    }
}

/// The still background of a clip: the median of its frames, channel by channel.
pub fn background(frames: &[&[u8]]) -> Vec<u8> {
    let Some(first) = frames.first() else { return vec![] };
    let mut v = vec![0u8; frames.len()];
    (0..first.len())
        .map(|i| {
            for (slot, f) in v.iter_mut().zip(frames) {
                *slot = f[i];
            }
            *v.select_nth_unstable(frames.len() / 2).1
        })
        .collect()
}

/// Shrink `content` past black bars that are part of the movie itself. Only a
/// bar with a mostly bright line of picture beside it counts, so artwork
/// floating on black keeps its margins.
pub fn trim_bars(frames: &[&[u8]], width: usize, content: Content) -> Content {
    let lit = |x: usize, y: usize| {
        frames.iter().any(|f| {
            let k = 3 * (y * width + x);
            f[k..k + 3].iter().any(|&v| v > 24)
        })
    };
    let row = |y: usize| (content.x..content.x + content.w).filter(|&x| lit(x, y)).count() * 100 / content.w;
    let col = |x: usize| (content.y..content.y + content.h).filter(|&y| lit(x, y)).count() * 100 / content.h;
    // Bar size from one side: dark lines, then picture within two lines.
    let bar = |at: &dyn Fn(usize) -> usize, len: usize| {
        let dark = (0..len / 2).take_while(|&i| at(i) < 2).count();
        if dark >= 2 && dark + 2 < len / 2 && at(dark + 2) >= 80 {
            dark
        } else {
            0
        }
    };
    let top = bar(&|i| row(content.y + i), content.h);
    let bottom = bar(&|i| row(content.y + content.h - 1 - i), content.h);
    let left = bar(&|i| col(content.x + i), content.w);
    let right = bar(&|i| col(content.x + content.w - 1 - i), content.w);
    let out = Content { x: content.x + left, y: content.y + top, w: content.w - left - right, h: content.h - top - bottom };
    if out.valid(width) {
        out
    } else {
        content
    }
}

/// Pick the level for `recipe` from sample frames of the clip. Filled looks
/// split the picture's own bright and dark halves (Otsu). Outlines take the
/// most sensitive level whose lines still fit the point budget.
pub fn auto_threshold(recipe: &Recipe, frames: &[&[u8]], scene: Scene) -> u16 {
    let mut r = recipe.clone();
    if !r.is_fill() {
        const LEVELS: [u16; 11] = [40, 60, 90, 130, 180, 250, 340, 460, 620, 800, 1000];
        let room = 5.5 * r.width as f32;
        for t in LEVELS {
            r.threshold = t;
            let mut len: Vec<f32> = frames.iter().map(|f| Trace::default().frame(&r, f, Some(scene)).length).collect();
            len.sort_by(f32::total_cmp);
            if len.get(len.len() * 3 / 4).is_none_or(|&l| l <= room) {
                return t;
            }
        }
        return 1000;
    }
    let mut hist = [0u64; 256];
    for f in frames {
        let mut t = Trace::default();
        r.threshold = 1000;
        t.frame(&r, f, Some(scene));
        for (i, &v) in t.signal.iter().enumerate() {
            if scene.content.holds(i, r.width, 2) {
                hist[v.clamp(0, 255) as usize] += 1;
            }
        }
    }
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, &c)| i as f64 * c as f64).sum();
    let (mut below, mut sum_below, mut best, mut at) = (0u64, 0f64, 0f64, 128usize);
    for (i, &c) in hist.iter().enumerate() {
        below += c;
        sum_below += i as f64 * c as f64;
        let above = total - below;
        if below == 0 || above == 0 {
            continue;
        }
        let gap = sum_below / below as f64 - (sum - sum_below) / above as f64;
        let score = below as f64 * above as f64 * gap * gap;
        if score > best {
            (best, at) = (score, i + 1);
        }
    }
    // Movement is mostly small differences over noise, so keep off the floor.
    if r.moving { at.clamp(36, 110) as u16 } else { at.clamp(16, 240) as u16 }
}

#[cfg(test)]
mod tests {
    use super::*;
    const W: usize = 320;
    const FULL: Content = Content { x: 0, y: 0, w: 320, h: 180 };

    fn recipe(look: &str) -> Recipe {
        Recipe { width: W, look: look.into(), threshold: 100, blur: 1.0, detail: 1.25, stability: 0.25, moving: false, colour: "vivid".into(), clean: 14 }
    }
    fn canvas(back: [u8; 3]) -> Vec<u8> {
        back.repeat(W * 180)
    }
    fn fill(f: &mut [u8], (x0, y0, w, h): (usize, usize, usize, usize), c: [u8; 3]) {
        for y in y0..y0 + h {
            for x in x0..x0 + w {
                f[3 * (y * W + x)..][..3].copy_from_slice(&c);
            }
        }
    }
    fn lit(t: &Traced) -> Vec<[i32; 6]> {
        t.points.iter().filter(|p| p[5] == 1).copied().collect()
    }
    fn trace(r: &Recipe, f: &[u8], content: Content, bg: Option<&[u8]>) -> Traced {
        Trace::default().frame(r, f, Some(Scene { content, background: bg }))
    }

    #[test]
    fn black_and_plain_pictures_draw_nothing() {
        for look in ["Colour Outline", "Stable Colour"] {
            for back in [[0; 3], [255; 3], [90, 120, 30]] {
                let t = trace(&recipe(look), &canvas(back), FULL, None);
                assert_eq!((t.kept, lit(&t).len()), (0, 0), "{look} {back:?}");
            }
        }
    }

    #[test]
    fn a_letterboxed_picture_has_no_frame_around_it() {
        // Bright picture on a padded canvas, one dark square inside.
        let content = Content { x: 100, y: 0, w: 120, h: 180 };
        let mut f = canvas([0; 3]);
        fill(&mut f, (100, 0, 120, 180), [200; 3]);
        fill(&mut f, (140, 60, 40, 40), [10; 3]);
        for look in ["Colour Outline", "Stable Colour"] {
            let pts = lit(&trace(&recipe(look), &f, content, None));
            assert!(!pts.is_empty(), "{look}");
            // The square spans 40 of 180 pixels: about +/-0.11 round the middle.
            assert!(pts.iter().all(|p| p[0].abs() < 1500 && p[1].abs() < 1900), "{look}: only the square");
        }
    }

    #[test]
    fn the_picture_fits_the_same_field_as_svg_art() {
        let mut f = canvas([0; 3]);
        fill(&mut f, (6, 6, 308, 168), [255; 3]);
        let pts = lit(&trace(&recipe("Stable Colour"), &f, FULL, None));
        let (x, y) = (pts.iter().map(|p| p[0].abs()).max().unwrap(), pts.iter().map(|p| p[1].abs()).max().unwrap());
        assert!((4700..=5000).contains(&x), "{x}");
        assert!((2500..=2813).contains(&y), "{y}");
    }

    #[test]
    fn fills_trace_holes_and_keep_colour() {
        let mut f = canvas([0; 3]);
        fill(&mut f, (100, 40, 100, 100), [0, 60, 0]);
        fill(&mut f, (130, 70, 40, 40), [0; 3]);
        let mut r = recipe("Stable Colour");
        r.threshold = 20;
        let t = trace(&r, &f, FULL, None);
        assert_eq!(t.kept, 2, "outside and hole");
        assert!(lit(&t).iter().all(|p| p[2..5] == [0, 255, 0]), "vivid green");
        r.colour = "source".into();
        assert!(lit(&trace(&r, &f, FULL, None)).iter().all(|p| p[2..5] == [0, 60, 0]));
        r.colour = "#ff8000".into();
        assert!(lit(&trace(&r, &f, FULL, None)).iter().all(|p| p[2..5] == [255, 128, 0]));
    }

    #[test]
    fn moving_ignores_everything_that_stands_still() {
        let frame = |x: usize| {
            let mut f = canvas([120; 3]);
            fill(&mut f, (0, 150, 320, 30), [250; 3]);
            fill(&mut f, (x, 60, 24, 50), [20, 20, 200]);
            f
        };
        let clip: Vec<_> = (0..9).map(|i| frame(10 + 32 * i)).collect();
        let bg = background(&clip.iter().map(|f| &f[..]).collect::<Vec<_>>());
        assert_eq!(bg[3 * (80 * W + 80)..][..3], [120; 3]);
        let mut r = recipe("Stable Colour");
        r.moving = true;
        let pts = lit(&trace(&r, &clip[2], FULL, Some(&bg)));
        // x 74 to 98 of 320: -0.27 to -0.19.
        assert!(pts.len() > 20 && pts.iter().all(|p| (-2800..=-1850).contains(&p[0]) && p[1] > -700), "{:?}", pts.first());
    }

    #[test]
    fn a_hard_cut_leaves_no_ghost() {
        let (mut a, mut b) = (canvas([0; 3]), canvas([255; 3]));
        fill(&mut a, (20, 20, 60, 60), [255; 3]);
        fill(&mut b, (200, 90, 60, 60), [0; 3]);
        let r = recipe("Colour Outline");
        let scene = Some(Scene { content: FULL, background: None });
        let mut t = Trace::default();
        t.frame(&r, &a, scene);
        assert_eq!(t.frame(&r, &b, scene).points, Trace::default().frame(&r, &b, scene).points);
    }

    #[test]
    fn a_shape_that_moves_leaves_no_ghost() {
        let square = |x| {
            let mut f = canvas([0; 3]);
            fill(&mut f, (x, 60, 50, 50), [255; 3]);
            f
        };
        let scene = Some(Scene { content: FULL, background: None });
        for look in ["Colour Outline", "Stable Colour"] {
            for stability in [0.25, 0.5] {
                let mut r = recipe(look);
                (r.threshold, r.stability) = (16, stability);
                let mut t = Trace::default();
                t.frame(&r, &square(40), scene);
                let pts = lit(&t.frame(&r, &square(220), scene));
                // x 40 to 90 is left of the middle, 220 to 270 right of it.
                assert!(!pts.is_empty() && pts.iter().all(|p| p[0] > 0), "{look} at {stability}");
            }
        }
    }

    #[test]
    fn steady_calms_camera_noise() {
        // A soft edge with noise on it: the outline must move less than it
        // does without the setting.
        let noisy = |seed: u32| {
            let mut s = seed * 7919 + 1;
            let mut f = canvas([60; 3]);
            fill(&mut f, (100, 40, 120, 100), [150; 3]);
            for c in f.as_chunks_mut::<3>().0 {
                s = s.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let d = (s >> 24) as i32 % 21 - 10;
                c.iter_mut().for_each(|v| *v = (i32::from(*v) + d) as u8);
            }
            f
        };
        let change = |stability: f32| {
            let mut r = recipe("Colour Outline");
            r.stability = stability;
            let mut t = Trace::default();
            let mut last: Option<Vec<i32>> = None;
            let mut sum = 0u64;
            for i in 0..12 {
                t.frame(&r, &noisy(i), Some(Scene { content: FULL, background: None }));
                if let Some(l) = &last {
                    sum += l.iter().zip(&t.signal).map(|(a, b)| u64::from((a - b).unsigned_abs())).sum::<u64>();
                }
                last = Some(t.signal.clone());
            }
            sum
        };
        let (off, on) = (change(0.0), change(0.25));
        assert!(on * 10 < off * 8, "{on} against {off}");
    }

    #[test]
    fn black_bars_are_trimmed_but_dark_artwork_keeps_its_margins() {
        let mut film = canvas([0; 3]);
        fill(&mut film, (0, 24, 320, 132), [80, 90, 100]);
        assert_eq!(trim_bars(&[&film], W, FULL), Content { x: 0, y: 24, w: 320, h: 132 });
        let mut logo = canvas([0; 3]);
        fill(&mut logo, (60, 50, 200, 80), [255; 3]);
        assert_eq!(trim_bars(&[&logo], W, FULL), FULL);
        assert_eq!(trim_bars(&[&canvas([0; 3])], W, FULL), FULL);
    }

    #[test]
    fn auto_level_splits_a_fill_and_fits_a_busy_outline() {
        let mut dim = canvas([20; 3]);
        fill(&mut dim, (100, 50, 90, 90), [70; 3]);
        let scene = Scene { content: FULL, background: None };
        let level = auto_threshold(&recipe("Stable Colour"), &[&dim], scene);
        assert!((21..=70).contains(&level), "{level}");
        // A bold square over fine low-contrast texture: keep the square only.
        let mut busy = canvas([60; 3]);
        for y in (4..176).step_by(8) {
            for x in (4..316).step_by(8) {
                fill(&mut busy, (x, y, 4, 4), [84; 3]);
            }
        }
        fill(&mut busy, (120, 50, 80, 80), [255; 3]);
        let mut r = recipe("Colour Outline");
        r.threshold = auto_threshold(&r, &[&busy], scene);
        let t = trace(&r, &busy, FULL, None);
        assert!(t.kept >= 1 && t.warning.is_empty(), "level {} kept {} {}", r.threshold, t.kept, t.warning);
    }

    #[test]
    fn every_frame_stays_inside_the_point_budget() {
        let mut noise = canvas([0; 3]);
        let mut s = 7u32;
        for v in noise.iter_mut() {
            s = s.wrapping_mul(1664525).wrapping_add(1013904223);
            *v = (s >> 24) as u8;
        }
        for look in ["Colour Outline", "Stable Colour", "Outline", "Silhouette"] {
            for threshold in [1, 100, 1000] {
                let mut r = recipe(look);
                r.threshold = threshold;
                for scene in [None, Some(Scene { content: FULL, background: None })] {
                    let t = Trace::default().frame(&r, &noise, scene);
                    assert!(t.points.len() <= MAX_POINTS);
                    assert!(t.points.iter().all(|p| p[0].abs() <= 10000 && p[1].abs() <= 10000));
                }
            }
        }
    }

    #[test]
    fn vivid_colour_is_full_drive_and_greys_are_white() {
        let r = recipe("Colour Outline");
        assert_eq!(r.paint([60, 0, 0]), [255, 0, 0]);
        assert_eq!(r.paint([90, 92, 88]), [255; 3]);
        assert_eq!(r.paint([3, 0, 9]), [255; 3]);
        let skin = r.paint([180, 120, 90]);
        assert!(skin[0] == 255 && skin[1] < 170 && skin[2] < 120, "{skin:?}");
        let mut bad = r.clone();
        bad.colour = "#12345é".into();
        assert!(!bad.valid());
    }
}
