//! Native pure-Rust MJPEG camera watcher (`--cam-url`).
//!
//! Reads JPEG frames from an HTTP MJPEG stream (splitting on SOI/EOI markers)
//! in a background thread, decodes at most ~1 frame every 2 seconds with
//! `jpeg-decoder`, and runs the same dark-baseline + green-excess/blob/flood/
//! camera-move detector as `tools/camwatch/camwatch.py`.
//!
//! Feeds `CamTelemetry` into its own `SharedCam` mutex (never shared with the
//! USB output filter or streaming thread). Read-only, non-blocking on the
//! output path, and tolerant of dropped streams or corrupt frames.

use crate::live::{now_ms, CamTelemetry, EmissionSensor, CAM_STALE_AFTER_SECS};
use jpeg_decoder::{Decoder, PixelFormat};
use std::io::{Cursor, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const CAM_W: usize = 320;
pub const CAM_H: usize = 180;
pub const CAM_NPX: usize = CAM_W * CAM_H;
const BLOCK_W: usize = 8;
const BLOCK_H: usize = 9;
const SHIFT_CELL: usize = 4;
const MAX_JPEG_BYTES: usize = 8 * 1024 * 1024;
const MIN_DECODE_INTERVAL: Duration = Duration::from_secs(2);
const STREAM_IO_TIMEOUT: Duration = Duration::from_secs(3);
const RECONNECT_BACKOFF: Duration = Duration::from_secs(1);
const BASELINE_FRAMES: usize = 5;

pub const DARK: &str = "DARK";
pub const LIGHT: &str = "LIGHT";
pub const MOVED: &str = "CAMERA MOVED";
pub const NOSIG: &str = "NO SIGNAL";

#[derive(Clone, Debug)]
pub struct CamConfig {
    pub green_min: u8,
    pub green_margin: i16,
    pub up_min: i16,
    pub up_margin: i16,
    pub hot_frac: f32,
    pub mask_grow: usize,
    pub min_blob: usize,
    pub strong: u8,
    pub near_px: usize,
    pub near_frac: f32,
    pub light_px: usize,
    pub beam_px: usize,
    pub abs_blob_px: usize,
    pub flood_cast: f64,
    pub flood_delta: f64,
    pub moved_ncc: f64,
    pub moved_frac: f64,
    pub block_thr: f64,
    pub shift_px: f64,
    pub shift_fit: f64,
    pub blank_luma: f64,
    pub blank_std: f64,
}

impl Default for CamConfig {
    fn default() -> Self {
        Self {
            green_min: 60,
            green_margin: 30,
            up_min: 30,
            up_margin: 20,
            hot_frac: 0.8,
            mask_grow: 3,
            min_blob: 3,
            strong: 55,
            near_px: 6,
            near_frac: 0.75,
            light_px: 8,
            beam_px: 40,
            abs_blob_px: 3000,
            flood_cast: 30.0,
            flood_delta: 12.0,
            moved_ncc: 0.6,
            moved_frac: 0.45,
            block_thr: 28.0,
            shift_px: 8.0,
            shift_fit: 1.15,
            blank_luma: 4.0,
            blank_std: 3.0,
        }
    }
}

/// Shared camera state read by `GET /api/live`. Never locked by the USB output thread.
#[derive(Clone, Debug, Default)]
pub struct SharedCam(Arc<Mutex<Option<(CamTelemetry, u64)>>>);

impl SharedCam {
    pub fn new() -> Self {
        Self(Arc::new(Mutex::new(None)))
    }

    pub fn update(&self, telemetry: CamTelemetry, updated_at_ms: u64) {
        if let Ok(mut guard) = self.0.lock() {
            *guard = Some((telemetry, updated_at_ms));
        }
    }

    pub fn snapshot_at(&self, now: u64) -> CamTelemetry {
        let guard = self.0.lock().ok().and_then(|g| g.clone());
        match guard {
            Some((mut t, updated_ms)) => {
                let raw_age = now.saturating_sub(updated_ms) as f64 / 1000.0;
                t.age_s = (raw_age * 10.0).round() / 10.0;
                t.stale = t.stale || raw_age > CAM_STALE_AFTER_SECS;
                t
            }
            None => CamTelemetry {
                verdict: NOSIG.into(),
                detail: "waiting for camera stream".into(),
                peak: 0,
                ts: String::new(),
                age_s: 0.0,
                stale: true,
            },
        }
    }
}

/// Decode a JPEG byte slice into a `320x180` RGB24 buffer (`320 * 180 * 3` bytes).
pub fn decode_jpeg_rgb(jpeg: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = Decoder::new(Cursor::new(jpeg));
    let pixels = decoder.decode().map_err(|e| format!("jpeg decode: {e}"))?;
    let info = decoder
        .info()
        .ok_or_else(|| "jpeg missing header info".to_string())?;
    let src_w = info.width as usize;
    let src_h = info.height as usize;
    if src_w == 0 || src_h == 0 {
        return Err("jpeg has zero dimension".into());
    }

    let rgb: Vec<u8> = match info.pixel_format {
        PixelFormat::RGB24 => pixels,
        PixelFormat::L8 => {
            let mut out = Vec::with_capacity(src_w * src_h * 3);
            for g in pixels {
                out.push(g);
                out.push(g);
                out.push(g);
            }
            out
        }
        PixelFormat::CMYK32 => {
            let mut out = Vec::with_capacity(src_w * src_h * 3);
            for chunk in pixels.as_chunks::<4>().0 {
                let c = chunk[0] as u32;
                let m = chunk[1] as u32;
                let y = chunk[2] as u32;
                let k = chunk[3] as u32;
                out.push(((c * k) / 255) as u8);
                out.push(((m * k) / 255) as u8);
                out.push(((y * k) / 255) as u8);
            }
            out
        }
        other => return Err(format!("unsupported jpeg pixel format: {other:?}")),
    };

    if rgb.len() < src_w * src_h * 3 {
        return Err("decoded jpeg buffer shorter than expected".into());
    }

    if src_w == CAM_W && src_h == CAM_H {
        return Ok(rgb[..CAM_NPX * 3].to_vec());
    }

    Ok(resize_rgb_box(&rgb, src_w, src_h, CAM_W, CAM_H))
}

/// Area/box downscale (or nearest upscale) into `dst_w x dst_h` RGB24.
fn resize_rgb_box(src: &[u8], src_w: usize, src_h: usize, dst_w: usize, dst_h: usize) -> Vec<u8> {
    let mut dst = vec![0u8; dst_w * dst_h * 3];
    for dy in 0..dst_h {
        let y0 = dy * src_h / dst_h;
        let y1 = ((dy + 1) * src_h / dst_h).max(y0 + 1).min(src_h);
        for dx in 0..dst_w {
            let x0 = dx * src_w / dst_w;
            let x1 = ((dx + 1) * src_w / dst_w).max(x0 + 1).min(src_w);
            let mut sr = 0u32;
            let mut sg = 0u32;
            let mut sb = 0u32;
            let mut count = 0u32;
            for sy in y0..y1 {
                let row = sy * src_w;
                for sx in x0..x1 {
                    let idx = (row + sx) * 3;
                    sr += src[idx] as u32;
                    sg += src[idx + 1] as u32;
                    sb += src[idx + 2] as u32;
                    count += 1;
                }
            }
            let out_idx = (dy * dst_w + dx) * 3;
            dst[out_idx] = (sr / count) as u8;
            dst[out_idx + 1] = (sg / count) as u8;
            dst[out_idx + 2] = (sb / count) as u8;
        }
    }
    dst
}

fn split_channels(rgb: &[u8]) -> (Vec<u8>, Vec<u8>, Vec<u8>) {
    let mut r = Vec::with_capacity(CAM_NPX);
    let mut g = Vec::with_capacity(CAM_NPX);
    let mut b = Vec::with_capacity(CAM_NPX);
    for px in rgb.as_chunks::<3>().0 {
        r.push(px[0]);
        g.push(px[1]);
        b.push(px[2]);
    }
    (r, g, b)
}

fn luma_of(r: &[u8], g: &[u8], b: &[u8]) -> Vec<u8> {
    (0..r.len())
        .map(|i| ((77u32 * r[i] as u32 + 150u32 * g[i] as u32 + 29u32 * b[i] as u32) >> 8) as u8)
        .collect()
}

fn block_means(luma: &[u8], bw: usize, bh: usize) -> Vec<f64> {
    let nbx = CAM_W / bw;
    let nby = CAM_H / bh;
    let mut out = vec![0.0f64; nbx * nby];
    for y in 0..(nby * bh) {
        let row = &luma[y * CAM_W..(y + 1) * CAM_W];
        let base = (y / bh) * nbx;
        for bx in 0..nbx {
            let sum: u32 = row[bx * bw..(bx + 1) * bw].iter().map(|&v| v as u32).sum();
            out[base + bx] += sum as f64;
        }
    }
    let denom = (bw * bh) as f64;
    for v in &mut out {
        *v /= denom;
    }
    out
}

fn compare_blocks(cur: &[f64], ref_b: &[f64], thr: f64) -> (f64, f64) {
    let n = cur.len() as f64;
    let mc: f64 = cur.iter().sum::<f64>() / n;
    let mr: f64 = ref_b.iter().sum::<f64>() / n;
    let mut sab = 0.0;
    let mut saa = 0.0;
    let mut sbb = 0.0;
    for (&x, &y) in cur.iter().zip(ref_b.iter()) {
        let dx = x - mc;
        let dy = y - mr;
        sab += dx * dy;
        saa += dx * dx;
        sbb += dy * dy;
    }
    let ncc = if saa > 1e-6 && sbb > 1e-6 {
        sab / (saa * sbb).sqrt()
    } else {
        0.0
    };
    let mut ratios: Vec<f64> = cur
        .iter()
        .zip(ref_b.iter())
        .filter(|(_, &y)| y > 8.0)
        .map(|(&x, &y)| x / y)
        .collect();
    ratios.sort_by(|a, b| a.total_cmp(b));
    let gain = if !ratios.is_empty() {
        ratios[ratios.len() / 2]
    } else if mr > 1e-6 {
        mc / mr
    } else {
        1.0
    };
    let changed = cur
        .iter()
        .zip(ref_b.iter())
        .filter(|(&x, &y)| (x - y * gain).abs() > thr)
        .count() as f64
        / n;
    (ncc, changed)
}

fn sad_overlap(a: &[f64], b: &[f64], w: usize, h: usize, dx: isize, dy: isize, step: usize) -> f64 {
    let x0 = (-dx).max(0) as usize;
    let x1 = (w as isize - dx).min(w as isize).max(0) as usize;
    let y0 = (-dy).max(0) as usize;
    let y1 = (h as isize - dy).min(h as isize).max(0) as usize;
    if x1.saturating_sub(x0) < w / 2 || y1.saturating_sub(y0) < h / 2 {
        return f64::INFINITY;
    }
    let mut sum_a = 0.0;
    let mut sum_b = 0.0;
    let mut count = 0usize;
    let mut y = y0;
    while y < y1 {
        let row_a = y * w;
        let row_b = (y as isize + dy) as usize * w;
        let mut x = x0;
        while x < x1 {
            sum_a += a[row_a + x];
            sum_b += b[row_b + (x as isize + dx) as usize];
            count += 1;
            x += step;
        }
        y += step;
    }
    let off = (sum_b - sum_a) / count as f64;
    let mut abs_sum = 0.0;
    let mut y = y0;
    while y < y1 {
        let row_a = y * w;
        let row_b = (y as isize + dy) as usize * w;
        let mut x = x0;
        while x < x1 {
            abs_sum += (a[row_a + x] + off - b[row_b + (x as isize + dx) as usize]).abs();
            x += step;
        }
        y += step;
    }
    abs_sum / count as f64
}

fn estimate_shift(cur: &[f64], ref_s: &[f64]) -> (isize, isize, f64) {
    let w = CAM_W / SHIFT_CELL;
    let h = CAM_H / SHIFT_CELL;
    let rx: isize = 10;
    let ry: isize = 6;
    let sad0 = sad_overlap(cur, ref_s, w, h, 0, 0, 1);
    let mut best = (sad0, 0isize, 0isize);
    let mut dy = -ry;
    while dy <= ry {
        let mut dx = -rx;
        while dx <= rx {
            if dx != 0 || dy != 0 {
                let v = sad_overlap(cur, ref_s, w, h, dx, dy, 2);
                if v < best.0 {
                    best = (v, dx, dy);
                }
            }
            dx += 2;
        }
        dy += 2;
    }
    let (_, cx, cy) = best;
    best = (sad0, 0, 0);
    for dy in (cy - 1)..=(cy + 1) {
        for dx in (cx - 1)..=(cx + 1) {
            let v = if dx == 0 && dy == 0 {
                sad0
            } else {
                sad_overlap(cur, ref_s, w, h, dx, dy, 1)
            };
            if v < best.0 {
                best = (v, dx, dy);
            }
        }
    }
    let (v, dx, dy) = best;
    let fit = if v > 1e-6 { sad0 / v } else { 1.0 };
    (dx * SHIFT_CELL as isize, dy * SHIFT_CELL as isize, fit)
}

fn green_dom_map(r: &[u8], g: &[u8], b: &[u8], cfg: &CamConfig) -> Vec<u8> {
    (0..CAM_NPX)
        .map(|i| {
            let gg = g[i];
            let other = r[i].max(b[i]);
            if gg >= cfg.green_min && (gg as i16 - other as i16) >= cfg.green_margin {
                1
            } else {
                0
            }
        })
        .collect()
}

fn grow_mask(mask: &[u8], radius: usize) -> Vec<u8> {
    if radius == 0 {
        return mask.to_vec();
    }
    let mut out = vec![0u8; CAM_NPX];
    for (i, &v) in mask.iter().enumerate() {
        if v == 0 {
            continue;
        }
        let y = i / CAM_W;
        let x = i % CAM_W;
        let y0 = y.saturating_sub(radius);
        let y1 = (y + radius + 1).min(CAM_H);
        let x0 = x.saturating_sub(radius);
        let x1 = (x + radius + 1).min(CAM_W);
        for ny in y0..y1 {
            let row = ny * CAM_W;
            out[row + x0..row + x1].fill(1);
        }
    }
    out
}

#[derive(Clone, Debug)]
struct Blob {
    area: usize,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    peak: u8,
    near: usize,
}

impl Blob {
    fn elongation(&self) -> f64 {
        let w = (self.x1 - self.x0 + 1) as f64;
        let h = (self.y1 - self.y0 + 1) as f64;
        w.max(h) / w.min(h).max(1.0)
    }
}

fn find_blobs(map: &[u8], near: Option<&[u8]>) -> Vec<Blob> {
    let mut seen = vec![0u8; CAM_NPX];
    let mut blobs = Vec::new();
    let mut stack = Vec::new();
    for i in 0..CAM_NPX {
        if map[i] == 0 || seen[i] != 0 {
            continue;
        }
        seen[i] = 1;
        stack.push(i);
        let mut area = 0usize;
        let mut x0 = CAM_W;
        let mut y0 = CAM_H;
        let mut x1 = 0usize;
        let mut y1 = 0usize;
        let mut peak = 0u8;
        let mut near_cnt = 0usize;
        while let Some(p) = stack.pop() {
            area += 1;
            if map[p] > peak {
                peak = map[p];
            }
            if let Some(nm) = near {
                if nm[p] != 0 {
                    near_cnt += 1;
                }
            }
            let py = p / CAM_W;
            let px = p % CAM_W;
            if px < x0 {
                x0 = px;
            }
            if px > x1 {
                x1 = px;
            }
            if py < y0 {
                y0 = py;
            }
            if py > y1 {
                y1 = py;
            }
            let ny0 = py.saturating_sub(1);
            let ny1 = (py + 1).min(CAM_H - 1);
            let nx0 = px.saturating_sub(1);
            let nx1 = (px + 1).min(CAM_W - 1);
            for ny in ny0..=ny1 {
                let row = ny * CAM_W;
                for nx in nx0..=nx1 {
                    let q = row + nx;
                    if map[q] != 0 && seen[q] == 0 {
                        seen[q] = 1;
                        stack.push(q);
                    }
                }
            }
        }
        blobs.push(Blob {
            area,
            x0,
            y0,
            x1,
            y1,
            peak,
            near: near_cnt,
        });
    }
    blobs.sort_by_key(|a| std::cmp::Reverse(a.area));
    blobs
}

struct FrameStats {
    r: Vec<u8>,
    g: Vec<u8>,
    b: Vec<u8>,
    luma: Vec<u8>,
    luma_mean: f64,
    luma_std: f64,
    cast: f64,
}

fn frame_stats(rgb: &[u8]) -> FrameStats {
    let (r, g, b) = split_channels(rgb);
    let n = CAM_NPX as f64;
    let mr = r.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mg = g.iter().map(|&v| v as f64).sum::<f64>() / n;
    let mb = b.iter().map(|&v| v as f64).sum::<f64>() / n;
    let luma = luma_of(&r, &g, &b);
    let ml = luma.iter().map(|&v| v as f64).sum::<f64>() / n;
    let var = (luma.iter().map(|&v| (v as f64) * (v as f64)).sum::<f64>() / n - ml * ml).max(0.0);
    FrameStats {
        r,
        g,
        b,
        luma,
        luma_mean: ml,
        luma_std: var.sqrt(),
        cast: mg - (mr + mb) / 2.0,
    }
}

#[derive(Clone, Debug)]
pub struct CamBaseline {
    br: Vec<u8>,
    bg: Vec<u8>,
    bb: Vec<u8>,
    mask: Vec<u8>,
    near: Vec<u8>,
    blocks: Vec<f64>,
    small: Vec<f64>,
    cast: f64,
    noise_max: usize,
}

impl CamBaseline {
    pub fn build(frames: &[Vec<u8>], cfg: &CamConfig) -> Result<Self, String> {
        if frames.is_empty() {
            return Err("no frames for baseline".into());
        }
        let k = frames.len();
        let med: Vec<u8> = if k == 1 {
            frames[0].clone()
        } else {
            let mid = k / 2;
            let mut vals = vec![0u8; k];
            let mut out = vec![0u8; CAM_NPX * 3];
            for i in 0..(CAM_NPX * 3) {
                for (j, fr) in frames.iter().enumerate() {
                    vals[j] = fr[i];
                }
                vals.sort_unstable();
                out[i] = vals[mid];
            }
            out
        };
        let need = ((cfg.hot_frac * k as f32).ceil() as usize).max(1);
        let mut counts = vec![0usize; CAM_NPX];
        let mut cast_sum = 0.0;
        for fr in frames {
            let st = frame_stats(fr);
            cast_sum += st.cast;
            let gd = green_dom_map(&st.r, &st.g, &st.b, cfg);
            for i in 0..CAM_NPX {
                if gd[i] != 0 {
                    counts[i] += 1;
                }
            }
        }
        let hot: Vec<u8> = counts.iter().map(|&c| u8::from(c >= need)).collect();
        let mask = grow_mask(&hot, cfg.mask_grow);
        let ring = grow_mask(&mask, cfg.near_px);
        let near: Vec<u8> = (0..CAM_NPX)
            .map(|i| u8::from(ring[i] != 0 && mask[i] == 0))
            .collect();
        let (br, bg, bb) = split_channels(&med);
        let lum = luma_of(&br, &bg, &bb);
        let blocks = block_means(&lum, BLOCK_W, BLOCK_H);
        let small = block_means(&lum, SHIFT_CELL, SHIFT_CELL);
        let mut bl = Self {
            br,
            bg,
            bb,
            mask,
            near,
            blocks,
            small,
            cast: cast_sum / k as f64,
            noise_max: 0,
        };
        let mut noise_max = 0usize;
        for fr in frames {
            let m = analyze_frame(fr, cfg, Some(&bl));
            if m.light_px > noise_max {
                noise_max = m.light_px;
            }
        }
        bl.noise_max = noise_max;
        Ok(bl)
    }
}

struct Measures {
    blank: bool,
    cast: f64,
    cast_delta: f64,
    abs_blob: usize,
    light_px: usize,
    max_blob: usize,
    elongation: f64,
    peak: u8,
    moved: bool,
    ncc: f64,
    changed: f64,
    shift_dx: isize,
    shift_dy: isize,
}

fn analyze_frame(rgb: &[u8], cfg: &CamConfig, baseline: Option<&CamBaseline>) -> Measures {
    let st = frame_stats(rgb);
    let gdom = green_dom_map(&st.r, &st.g, &st.b, cfg);
    let abs_blobs = find_blobs(&gdom, None);
    let abs_blob = abs_blobs.first().map(|b| b.area).unwrap_or(0);
    let blank = st.luma_mean < cfg.blank_luma || st.luma_std < cfg.blank_std;

    let Some(bl) = baseline else {
        return Measures {
            blank,
            cast: st.cast,
            cast_delta: 0.0,
            abs_blob,
            light_px: 0,
            max_blob: 0,
            elongation: 0.0,
            peak: 0,
            moved: false,
            ncc: 1.0,
            changed: 0.0,
            shift_dx: 0,
            shift_dy: 0,
        };
    };

    let mut lm = vec![0u8; CAM_NPX];
    for i in 0..CAM_NPX {
        if bl.mask[i] != 0 {
            continue;
        }
        let rr = st.r[i] as i16;
        let gg = st.g[i] as i16;
        let bbv = st.b[i] as i16;
        let mut s: i16 = 0;
        if gdom[i] != 0 {
            s = gg - rr.max(bbv);
        }
        let dg = gg - bl.bg[i] as i16;
        if dg >= cfg.up_min {
            let dr = rr - bl.br[i] as i16;
            let db = bbv - bl.bb[i] as i16;
            let other = dr.max(db).max(0);
            let up = dg - other;
            if up >= cfg.up_margin && up > s {
                s = up;
            }
        }
        if s > 0 {
            lm[i] = s.min(255) as u8;
        }
    }

    let kept: Vec<Blob> = find_blobs(&lm, Some(&bl.near))
        .into_iter()
        .filter(|b| {
            b.area >= cfg.min_blob
                && (b.near as f32) < cfg.near_frac * (b.area as f32)
                && b.peak >= cfg.strong
        })
        .collect();

    let blocks = block_means(&st.luma, BLOCK_W, BLOCK_H);
    let (ncc, changed) = compare_blocks(&blocks, &bl.blocks, cfg.block_thr);
    let whole = ncc < cfg.moved_ncc && changed > cfg.moved_frac;
    let small = block_means(&st.luma, SHIFT_CELL, SHIFT_CELL);
    let (dx, dy, fit) = estimate_shift(&small, &bl.small);
    let shifted = ((dx * dx + dy * dy) as f64).sqrt() >= cfg.shift_px && fit >= cfg.shift_fit;

    Measures {
        blank,
        cast: st.cast,
        cast_delta: st.cast - bl.cast,
        abs_blob,
        light_px: kept.iter().map(|b| b.area).sum(),
        max_blob: kept.first().map(|b| b.area).unwrap_or(0),
        elongation: kept.first().map(Blob::elongation).unwrap_or(0.0),
        peak: kept.iter().map(|b| b.peak).max().unwrap_or(0),
        moved: whole || shifted,
        ncc,
        changed,
        shift_dx: dx,
        shift_dy: dy,
    }
}

/// Judge a decoded `320x180` RGB24 frame and return `(verdict, detail, peak)`.
pub fn judge_rgb(
    rgb: &[u8],
    cfg: &CamConfig,
    baseline: Option<&CamBaseline>,
) -> (String, String, u32) {
    let m = analyze_frame(rgb, cfg, baseline);
    if m.blank {
        return (NOSIG.into(), "blank frame".into(), 0);
    }
    let flood_abs = m.cast >= cfg.flood_cast;
    let big_abs = m.abs_blob >= cfg.abs_blob_px;
    if baseline.is_none() || m.moved {
        if flood_abs {
            return (LIGHT.into(), "flood".into(), m.peak as u32);
        }
        if big_abs {
            return (LIGHT.into(), "beam".into(), m.peak as u32);
        }
        if baseline.is_none() {
            return (DARK.into(), "no baseline: absolute checks only".into(), 0);
        }
        let mut why = format!(
            "ncc {:.2}, {:.0}% of blocks changed",
            m.ncc,
            m.changed * 100.0
        );
        if m.shift_dx != 0 || m.shift_dy != 0 {
            let dist = ((m.shift_dx * m.shift_dx + m.shift_dy * m.shift_dy) as f64).sqrt();
            why.push_str(&format!(", view shifted ~{dist:.0}px"));
        }
        return (MOVED.into(), why, m.peak as u32);
    }
    let bl = baseline.unwrap();
    if flood_abs || m.cast_delta >= cfg.flood_delta {
        return (LIGHT.into(), "flood".into(), m.peak as u32);
    }
    if m.light_px >= cfg.light_px + bl.noise_max {
        if m.max_blob >= cfg.beam_px || (m.max_blob >= 12 && m.elongation >= 4.0) {
            return (LIGHT.into(), "beam".into(), m.peak as u32);
        }
        return (LIGHT.into(), "dots".into(), m.peak as u32);
    }
    (DARK.into(), String::new(), 0)
}

/// Extract the next complete JPEG (`0xFF 0xD8` .. `0xFF 0xD9`) from `buf`,
/// draining consumed bytes (and any leading junk before SOI).
pub fn extract_next_jpeg(buf: &mut Vec<u8>) -> Option<Vec<u8>> {
    let soi = buf.windows(2).position(|w| w == [0xFF, 0xD8])?;
    if soi > 0 {
        buf.drain(..soi);
    }
    let rel_eoi = buf[2..].windows(2).position(|w| w == [0xFF, 0xD9])?;
    let end = 2 + rel_eoi + 2;
    let frame: Vec<u8> = buf.drain(..end).collect();
    Some(frame)
}

/// Parse `http://host[:port][/path]` into `(host, port, path)`.
fn parse_http_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .trim()
        .strip_prefix("http://")
        .ok_or_else(|| format!("--cam-url must start with http:// (got {url:?})"))?;
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err("empty host in --cam-url".into());
    }
    let (host, port) = if let Some((h, p)) = authority.rsplit_once(':') {
        let port: u16 = p.parse().map_err(|_| format!("invalid port in {url:?}"))?;
        (h.to_string(), port)
    } else {
        (authority.to_string(), 80)
    };
    Ok((host, port, path.to_string()))
}

fn format_unix_iso(unix_ms: u64) -> String {
    let secs = (unix_ms / 1000) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let hh = rem / 3600;
    let mm = (rem % 3600) / 60;
    let ss = rem % 60;
    // Civil date from days since 1970-01-01 (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let y = y + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}Z")
}

/// Native pure-Rust MJPEG camera sensor (`--cam-url`) implementing [`EmissionSensor`].
/// Runs its reader on a background thread and never shares locks with the output path.
#[derive(Clone, Debug)]
pub struct MjpegCamera {
    shared: SharedCam,
}

impl MjpegCamera {
    /// Spawn the background MJPEG watcher thread for `url` and return an [`EmissionSensor`].
    pub fn spawn(url: String) -> Self {
        let shared = SharedCam::new();
        spawn_cam_watcher(url, shared.clone());
        Self { shared }
    }
}

impl EmissionSensor for MjpegCamera {
    fn read(&self, now_ms: u64) -> Option<CamTelemetry> {
        Some(self.shared.snapshot_at(now_ms))
    }
}

/// Spawn the background MJPEG watcher thread for `--cam-url`.
pub fn spawn_cam_watcher(url: String, shared: SharedCam) {
    std::thread::Builder::new()
        .name("cam-watcher".into())
        .spawn(move || run_cam_loop(&url, &shared))
        .expect("spawn cam-watcher thread");
}

fn run_cam_loop(url: &str, shared: &SharedCam) {
    let cfg = CamConfig::default();
    let mut baseline: Option<CamBaseline> = None;
    let mut learn_buf: Vec<Vec<u8>> = Vec::with_capacity(BASELINE_FRAMES);
    let mut last_decode: Option<Instant> = None;

    let (host, port, path) = match parse_http_url(url) {
        Ok(parts) => parts,
        Err(e) => {
            log::warn!("cam-watcher invalid URL: {e}");
            shared.update(
                CamTelemetry {
                    verdict: NOSIG.into(),
                    detail: e,
                    peak: 0,
                    ts: format_unix_iso(now_ms()),
                    age_s: 0.0,
                    stale: true,
                },
                now_ms(),
            );
            return;
        }
    };

    log::info!("Native camera watcher started for http://{host}:{port}{path}");

    loop {
        let addr_str = format!("{host}:{port}");
        let sock_addr = match addr_str.to_socket_addrs().ok().and_then(|mut it| it.next()) {
            Some(a) => a,
            None => {
                log::warn!("cam-watcher could not resolve {addr_str}");
                std::thread::sleep(RECONNECT_BACKOFF);
                continue;
            }
        };

        let mut stream = match TcpStream::connect_timeout(&sock_addr, STREAM_IO_TIMEOUT) {
            Ok(s) => s,
            Err(e) => {
                log::debug!("cam-watcher connect failed ({addr_str}): {e}");
                std::thread::sleep(RECONNECT_BACKOFF);
                continue;
            }
        };
        let _ = stream.set_read_timeout(Some(STREAM_IO_TIMEOUT));
        let _ = stream.set_write_timeout(Some(STREAM_IO_TIMEOUT));

        let req = format!(
            "GET {path} HTTP/1.0\r\nHost: {host}:{port}\r\nConnection: close\r\n\r\n"
        );
        if stream.write_all(req.as_bytes()).is_err() {
            std::thread::sleep(RECONNECT_BACKOFF);
            continue;
        }

        let mut buf: Vec<u8> = Vec::with_capacity(65_536);
        let mut chunk = [0u8; 16_384];
        loop {
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => {
                    buf.extend_from_slice(&chunk[..n]);
                    while let Some(jpeg) = extract_next_jpeg(&mut buf) {
                        let due = last_decode
                            .map(|t| t.elapsed() >= MIN_DECODE_INTERVAL)
                            .unwrap_or(true);
                        if !due {
                            continue;
                        }
                        last_decode = Some(Instant::now());
                        let ts_ms = now_ms();
                        match decode_jpeg_rgb(&jpeg) {
                            Ok(rgb) => {
                                if baseline.is_none() {
                                    learn_buf.push(rgb.clone());
                                    if learn_buf.len() >= BASELINE_FRAMES {
                                        match CamBaseline::build(&learn_buf, &cfg) {
                                            Ok(bl) => {
                                                log::info!(
                                                    "cam-watcher learned baseline from {} frames (noise_max={})",
                                                    learn_buf.len(),
                                                    bl.noise_max
                                                );
                                                baseline = Some(bl);
                                            }
                                            Err(e) => {
                                                log::warn!("cam-watcher baseline build failed: {e}");
                                            }
                                        }
                                        learn_buf.clear();
                                    }
                                }
                                let (verdict, detail, peak) =
                                    judge_rgb(&rgb, &cfg, baseline.as_ref());
                                shared.update(
                                    CamTelemetry {
                                        verdict,
                                        detail,
                                        peak,
                                        ts: format_unix_iso(ts_ms),
                                        age_s: 0.0,
                                        stale: false,
                                    },
                                    ts_ms,
                                );
                            }
                            Err(e) => {
                                log::debug!("cam-watcher skipped bad JPEG frame: {e}");
                            }
                        }
                    }
                    if buf.len() > MAX_JPEG_BYTES {
                        // Drop runaway garbage so a malformed stream cannot grow unbounded.
                        buf.clear();
                    }
                }
                Err(_) => break,
            }
        }
        std::thread::sleep(RECONNECT_BACKOFF);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fixture_path(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tools")
            .join("camwatch")
            .join("fixtures")
            .join(name)
    }

    #[test]
    fn fixtures_match_camwatch_py_verdicts() {
        let cfg = CamConfig::default();
        let base_names = [
            "dark_led_a.jpg",
            "dark_led_b.jpg",
            "dark_led_c.jpg",
            "dark_led_d.jpg",
        ];
        let base_frames: Vec<Vec<u8>> = base_names
            .iter()
            .map(|n| {
                let bytes = std::fs::read(fixture_path(n)).expect("read baseline fixture");
                decode_jpeg_rgb(&bytes).expect("decode baseline fixture")
            })
            .collect();
        let bl = CamBaseline::build(&base_frames, &cfg).expect("build baseline");

        let cases: [(&str, &str, Option<&str>); 5] = [
            ("dark_led_e.jpg", DARK, None),
            ("dark_led_f.jpg", DARK, None),
            ("lit_flood_closeup.jpg", LIGHT, Some("flood")),
            ("lit_fan_sideways.jpg", MOVED, None),
            ("lit_fan_moving.jpg", MOVED, None),
        ];

        for (file, want_verdict, want_detail) in cases {
            let bytes = std::fs::read(fixture_path(file)).expect("read case fixture");
            let rgb = decode_jpeg_rgb(&bytes).expect("decode case fixture");
            let (verdict, detail, _peak) = judge_rgb(&rgb, &cfg, Some(&bl));
            assert_eq!(
                verdict, want_verdict,
                "{file}: expected {want_verdict}, got {verdict} ({detail})"
            );
            if let Some(d) = want_detail {
                assert_eq!(detail, d, "{file}: expected detail {d}, got {detail}");
            }
        }
    }

    #[test]
    fn synthetic_beam_dots_flood_and_blank() {
        let cfg = CamConfig::default();
        // Neutral textured dark room so luma_std >= blank_std
        let make_room = || -> Vec<u8> {
            let mut rgb = vec![0u8; CAM_NPX * 3];
            for y in 0..CAM_H {
                for x in 0..CAM_W {
                    let v = 40u8.wrapping_add(((x * 7 + y * 13) % 30) as u8);
                    let idx = (y * CAM_W + x) * 3;
                    rgb[idx] = v;
                    rgb[idx + 1] = v;
                    rgb[idx + 2] = v;
                }
            }
            rgb
        };
        let bl = CamBaseline::build(&[make_room(), make_room(), make_room()], &cfg).unwrap();

        // Blank frame -> NO SIGNAL
        let (v, _, _) = judge_rgb(&vec![0u8; CAM_NPX * 3], &cfg, Some(&bl));
        assert_eq!(v, NOSIG);

        // Dots -> LIGHT(dots)
        let mut dots = make_room();
        for &(cx, cy) in &[(60usize, 100usize), (180, 120), (240, 80)] {
            for dy in 0..3 {
                for dx in 0..3 {
                    let idx = ((cy + dy) * CAM_W + (cx + dx)) * 3;
                    dots[idx] = 20;
                    dots[idx + 1] = 240;
                    dots[idx + 2] = 20;
                }
            }
        }
        let (v, d, pk) = judge_rgb(&dots, &cfg, Some(&bl));
        assert_eq!((v.as_str(), d.as_str()), (LIGHT, "dots"));
        assert!(pk >= 100);

        // Beam -> LIGHT(beam)
        let mut beam = make_room();
        for x in 80..220 {
            let idx = (90 * CAM_W + x) * 3;
            beam[idx] = 20;
            beam[idx + 1] = 240;
            beam[idx + 2] = 20;
        }
        let (v, d, _) = judge_rgb(&beam, &cfg, Some(&bl));
        assert_eq!((v.as_str(), d.as_str()), (LIGHT, "beam"));

        // Green flood -> LIGHT(flood)
        let mut flooded = make_room();
        for px in flooded.as_chunks_mut::<3>().0 {
            px[1] = px[1].saturating_add(90);
        }
        let (v, d, _) = judge_rgb(&flooded, &cfg, Some(&bl));
        assert_eq!((v.as_str(), d.as_str()), (LIGHT, "flood"));
    }

    #[test]
    fn mjpeg_soi_eoi_splitter_and_corrupt_jpeg_never_panic() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"--frame\r\nContent-Type: image/jpeg\r\n\r\n");
        let f1 = vec![0xFF, 0xD8, 0x01, 0x02, 0x03, 0xFF, 0xD9];
        let f2 = vec![0xFF, 0xD8, 0xAA, 0xBB, 0xFF, 0xD9];
        buf.extend_from_slice(&f1);
        buf.extend_from_slice(b"\r\n--frame\r\n\r\n");
        buf.extend_from_slice(&f2);
        buf.extend_from_slice(b"\xFF\xD8partial");

        assert_eq!(extract_next_jpeg(&mut buf), Some(f1));
        assert_eq!(extract_next_jpeg(&mut buf), Some(f2));
        assert_eq!(extract_next_jpeg(&mut buf), None);

        // Corrupt JPEG returns Err cleanly, never panics.
        assert!(decode_jpeg_rgb(&[0xFF, 0xD8, 0x00, 0x01, 0xFF, 0xD9]).is_err());
    }

    #[test]
    fn shared_cam_marks_stale_after_5s() {
        let sc = SharedCam::new();
        assert!(sc.snapshot_at(10_000).stale);
        sc.update(
            CamTelemetry {
                verdict: LIGHT.into(),
                detail: "beam".into(),
                peak: 160,
                ts: "2026-12-17T14:10:00Z".into(),
                age_s: 0.0,
                stale: false,
            },
            10_000,
        );
        let fresh = sc.snapshot_at(12_000);
        assert!(!fresh.stale);
        assert!((fresh.age_s - 2.0).abs() < 1e-6);

        let stale = sc.snapshot_at(16_500);
        assert!(stale.stale);
        assert!((stale.age_s - 6.5).abs() < 1e-6);
    }
}
