//! Dedicated stdin RGB -> stdout preview process. No AppState, transport or show.
use lasercube_control::{clip::svg_show_frame, svg_path::Polyline};
use serde::Deserialize;
use std::io::{self, BufRead, Read, Write};
type P = (f32, f32);
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Recipe {
    width: usize,
    look: String,
    threshold: u8,
    blur: f32,
    detail: f32,
    stability: f32,
}
impl Recipe {
    fn valid(&self) -> bool {
        matches!(self.width, 320 | 640)
            && matches!(
                self.look.as_str(),
                "Outline" | "Silhouette" | "Colour Outline" | "Stable Colour"
            )
            && self.threshold > 0
            && (0.0..=3.).contains(&self.blur)
            && (0.25..=8.).contains(&self.detail)
            && (0.0..=0.5).contains(&self.stability)
    }
}
fn luminance(c: &[u8]) -> i32 {
    (54 * c[0] as i32 + 183 * c[1] as i32 + 19 * c[2] as i32) >> 8
}
fn mask(gray: &[i32], r: &Recipe) -> Vec<bool> {
    let w = r.width;
    let n = gray.len();
    let mut a = gray.to_vec();
    if r.blur > 0. {
        let radius = (r.blur * 2.).ceil() as i32;
        let kernel: Vec<_> = (-radius..=radius)
            .map(|x| (x, (-0.5 * (x as f32 / r.blur).powi(2)).exp()))
            .collect();
        let sum: f32 = kernel.iter().map(|k| k.1).sum();
        for stride in [1, w] {
            let mut b = vec![0; n];
            for (i, v) in b.iter_mut().enumerate() {
                let pos = if stride == 1 { i % w } else { i / w } as i32;
                let end = if stride == 1 { w } else { n / w } as i32 - 1;
                *v = (kernel
                    .iter()
                    .map(|&(d, k)| {
                        a[(i as i32 + ((pos + d).clamp(0, end) - pos) * stride as i32) as usize]
                            as f32
                            * k
                    })
                    .sum::<f32>()
                    / sum)
                    .round() as i32;
            }
            a = b;
        }
    }
    let mut out = vec![false; n];
    if matches!(r.look.as_str(), "Silhouette" | "Stable Colour") {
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
        let mut mag = vec![0; n];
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
    out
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
    center: P,
    len: f32,
    color: (u16, u16, u16),
}
#[derive(Default)]
struct Trace {
    gray: Vec<i32>,
    paths: Vec<Path>,
}
impl Trace {
    fn frame(&mut self, r: &Recipe, rgb: &[u8]) -> serde_json::Value {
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
        let mut m = if r.look == "Stable Colour" {
            // A single exterior boundary avoids paired gradient ridges.
            // Preserve blue subjects that have little luminance.
            let signal: Vec<_> = rgb
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&gray)
                .map(|(c, &y)| {
                    if y == 0 {
                        0
                    } else {
                        y.max(i32::from(c[2]) * 3 / 4)
                    }
                })
                .collect();
            mask(&signal, r)
        } else if r.look == "Colour Outline" {
            let signal: Vec<_> = rgb
                .as_chunks::<3>()
                .0
                .iter()
                .zip(&gray)
                .map(|(c, y)| {
                    if *y == 0 {
                        0
                    } else {
                        (*y + i32::from(c[0].max(c[1]).max(c[2]))) / 2
                    }
                })
                .collect();
            mask(&signal, r)
        } else {
            mask(&gray, r)
        };
        if self.gray.len() != n
            || gray
                .iter()
                .zip(&self.gray)
                .map(|(a, b)| (a - b).unsigned_abs() as usize)
                .sum::<usize>()
                > 64 * n
        {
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
                return serde_json::json!({"points":[],"warning":"complexity limit","input":count,"kept":0});
            }
            if p.len() < 6 {
                continue;
            }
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
                (
                    rgb[k * 3] as u16 * 257,
                    rgb[k * 3 + 1] as u16 * 257,
                    rgb[k * 3 + 2] as u16 * 257,
                )
            } else {
                (g, g, g)
            };
            if color != (0, 0, 0) {
                paths.push(Path {
                    pts,
                    len,
                    center,
                    color,
                });
            }
        }
        paths.sort_by(|a, b| b.len.total_cmp(&a.len));
        let eligible = paths.len();
        paths.truncate(32);
        let ranked = paths.len();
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
                        (
                            2. * x / w as f32 - 1.,
                            (n / w) as f32 / w as f32 - 2. * y / w as f32,
                        )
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
        .clamp(32, 500);
        let mut budget = cap;
        let pts = loop {
            let frame = svg_show_frame(&lines, budget);
            if frame.len() <= 500 {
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
                let x = ((1. + p.x) * w as f32 * 0.5).round() as usize;
                let y = ((n / w) as f32 * 0.5 - p.y * w as f32 * 0.5).round() as usize;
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
                [p.r, p.g, p.b] = colour.map(|v| u16::from(v) * 257);
            }
        }
        let points: Vec<_> = pts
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
        serde_json::json!({"points":points,"input":count,"kept":lines.len(),"specks":specks,"filtered":count-eligible,"rank_drops":eligible-ranked,"budget_drops":ranked-lines.len(),"warning":if eligible>0&&lines.is_empty(){"no path fits"}else if eligible>lines.len(){"reduced"}else{""}})
    }
}
fn main() -> io::Result<()> {
    let mut source = io::stdin().lock();
    let mut header = String::new();
    source.by_ref().take(1024).read_line(&mut header)?;
    let r: Recipe = serde_json::from_str(&header)?;
    if !r.valid() {
        return Err(io::Error::other("invalid recipe"));
    }
    let mut bytes = vec![0; r.width * r.width * 9 / 16 * 3];
    let mut state = Trace::default();
    let mut out = io::stdout().lock();
    while !source.fill_buf()?.is_empty() {
        source.read_exact(&mut bytes)?;
        writeln!(out, "{}", state.frame(&r, &bytes))?;
        out.flush()?;
    }
    Ok(())
}
