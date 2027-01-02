//! A made-up camera looking at a made-up wall (T175): draws a laser point
//! stream as a webcam would see it, with mirror lag, perspective, blur, noise
//! and clipping, and packs pictures as JPEG with a webcam's 4:2:0 colour.

use lasercube_control::calibrate_shift::Frame;

pub const W: usize = 1280;
pub const H: usize = 720;

/// One point as sent: position -1..1, colour 0..1.
#[derive(Clone, Copy, Debug)]
pub struct Pt {
    pub x: f64,
    pub y: f64,
    pub rgb: [f64; 3],
}

#[derive(Clone, Debug)]
pub struct View {
    /// Pixels for one unit on the wall, seen straight on.
    pub zoom: f64,
    /// Camera angles in degrees.
    pub yaw: f64,
    pub pitch: f64,
    pub roll: f64,
    pub mirrored: bool,
    /// Picture centre offset in pixels.
    pub pan: (f64, f64),
    /// Lens distortion: how much the picture shrinks at its left and right edge.
    pub barrel: f64,
    /// Beam width on the picture (sigma, pixels).
    pub blur: f64,
    /// Camera levels in the middle of a full-white dash.
    pub gain: f64,
    pub noise: f64,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 711.0, yaw: 0.0, pitch: 0.0, roll: 0.0, mirrored: false, pan: (0.0, 0.0), barrel: 0.0, blur: 2.0, gain: 170.0, noise: 4.0 }
    }
}

impl View {
    pub fn project(&self, x: f64, y: f64) -> (f64, f64) {
        let x = if self.mirrored { -x } else { x };
        let (sr, cr) = self.roll.to_radians().sin_cos();
        let (x, y) = (x * cr - y * sr, x * sr + y * cr);
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (x, z) = (x * cy, x * sy);
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let (y, z) = (y * cp - z * sp, y * sp + z * cp);
        let d = 2.0; // wall distance, in half pattern widths
        let k = self.zoom * d / (d + z);
        let (px, py) = (self.pan.0 + k * x, self.pan.1 - k * y);
        let bend = 1.0 - self.barrel * (px * px + py * py) / (W as f64 / 2.0).powi(2);
        (W as f64 / 2.0 + px * bend, H as f64 / 2.0 + py * bend)
    }
}

pub struct Rng(pub u64);

impl Rng {
    pub fn unit(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The light on the picture, in camera levels. The mirrors run `lag` points
/// behind the light, which may differ per colour.
pub fn light(points: &[Pt], lag: [f64; 3], view: &View) -> Vec<f32> {
    let mut out = vec![0f32; W * H * 3];
    let n = points.len() as f64;
    let at = |t: f64| {
        let t = t.rem_euclid(n);
        let (i, f) = (t as usize % points.len(), t.fract());
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        view.project(a.x + (b.x - a.x) * f, a.y + (b.y - a.y) * f)
    };
    let reach = (3.0 * view.blur).ceil() as i64;
    const SUB: usize = 4;
    for (i, p) in points.iter().enumerate() {
        for c in 0..3 {
            if p.rgb[c] <= 0.0 {
                continue;
            }
            for k in 0..SUB {
                let t = i as f64 + (k as f64 + 0.5) / SUB as f64 - 0.5 - lag[c];
                let (x, y) = at(t);
                let (x1, y1) = at(t + 0.5);
                // Level in the middle of a line does not depend on speed.
                let step = 2.0 * (x1 - x).hypot(y1 - y) / SUB as f64;
                let amp = view.gain * p.rgb[c] * step / (view.blur * (2.0 * std::f64::consts::PI).sqrt());
                let (cx, cy) = (x.round() as i64, y.round() as i64);
                for yy in (cy - reach).max(0)..=(cy + reach).min(H as i64 - 1) {
                    for xx in (cx - reach).max(0)..=(cx + reach).min(W as i64 - 1) {
                        let r2 = (xx as f64 - x).powi(2) + (yy as f64 - y).powi(2);
                        let v = amp * (-r2 / (2.0 * view.blur * view.blur)).exp();
                        out[(yy as usize * W + xx as usize) * 3 + c] += v as f32;
                    }
                }
            }
        }
    }
    out
}

/// A dim room: a slope, a shelf edge and a small lamp. `shift` moves it all.
pub fn room(shift: i64, level: f32) -> Vec<f32> {
    let mut out = Vec::with_capacity(W * H * 3);
    for y in 0..H as i64 {
        for x in 0..W as i64 {
            let (x, y) = (x + shift, y + shift / 2);
            let mut v = 12.0 + 10.0 * (x as f32 / W as f32);
            if (x / 90 + y / 70) % 2 == 0 {
                v += 30.0;
            }
            if (60..80).contains(&x) && (40..60).contains(&y) {
                v += 120.0;
            }
            let v = v * level;
            out.extend([v, v * 0.9, v * 0.8]);
        }
    }
    out
}

/// `n` camera pictures of `light` over `room`.
pub fn shoot(n: usize, light: &[f32], room: &[f32], noise: f64, rng: &mut Rng) -> Vec<Frame> {
    // One noise field, read from a new place for every picture.
    let len = 1 << 20;
    let field: Vec<f32> = (0..len).map(|_| ((0..4).map(|_| rng.unit() - 0.5).sum::<f64>() * noise * 3f64.sqrt()) as f32).collect();
    (0..n)
        .map(|_| {
            let from = (rng.unit() * len as f64) as usize;
            let rgb = light.iter().zip(room).enumerate().map(|(i, (a, b))| (a + b + field[(from + i) & (len - 1)]).round().clamp(0.0, 255.0) as u8).collect();
            Frame { w: W, h: H, rgb }
        })
        .collect()
}

// --- a small baseline JPEG writer (Annex K tables, 4:2:0) ---

const ZIGZAG: [usize; 64] = [
    0, 1, 8, 16, 9, 2, 3, 10, 17, 24, 32, 25, 18, 11, 4, 5, 12, 19, 26, 33, 40, 48, 41, 34, 27, 20, 13, 6, 7, 14, 21, 28, 35, 42, 49, 56, 57, 50, 43, 36, 29, 22,
    15, 23, 30, 37, 44, 51, 58, 59, 52, 45, 38, 31, 39, 46, 53, 60, 61, 54, 47, 55, 62, 63,
];
const DC_BITS: [u8; 16] = [0, 1, 5, 1, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0, 0, 0];
const AC_BITS: [u8; 16] = [0, 2, 1, 3, 3, 2, 4, 3, 5, 5, 4, 4, 0, 0, 1, 0x7d];
const AC_VALS: [u8; 162] = [
    0x01, 0x02, 0x03, 0x00, 0x04, 0x11, 0x05, 0x12, 0x21, 0x31, 0x41, 0x06, 0x13, 0x51, 0x61, 0x07, 0x22, 0x71, 0x14, 0x32, 0x81, 0x91, 0xa1, 0x08, 0x23, 0x42,
    0xb1, 0xc1, 0x15, 0x52, 0xd1, 0xf0, 0x24, 0x33, 0x62, 0x72, 0x82, 0x09, 0x0a, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x25, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x34, 0x35,
    0x36, 0x37, 0x38, 0x39, 0x3a, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4a, 0x53, 0x54, 0x55, 0x56, 0x57, 0x58, 0x59, 0x5a, 0x63, 0x64, 0x65, 0x66, 0x67,
    0x68, 0x69, 0x6a, 0x73, 0x74, 0x75, 0x76, 0x77, 0x78, 0x79, 0x7a, 0x83, 0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8a, 0x92, 0x93, 0x94, 0x95, 0x96, 0x97, 0x98,
    0x99, 0x9a, 0xa2, 0xa3, 0xa4, 0xa5, 0xa6, 0xa7, 0xa8, 0xa9, 0xaa, 0xb2, 0xb3, 0xb4, 0xb5, 0xb6, 0xb7, 0xb8, 0xb9, 0xba, 0xc2, 0xc3, 0xc4, 0xc5, 0xc6, 0xc7,
    0xc8, 0xc9, 0xca, 0xd2, 0xd3, 0xd4, 0xd5, 0xd6, 0xd7, 0xd8, 0xd9, 0xda, 0xe1, 0xe2, 0xe3, 0xe4, 0xe5, 0xe6, 0xe7, 0xe8, 0xe9, 0xea, 0xf1, 0xf2, 0xf3, 0xf4,
    0xf5, 0xf6, 0xf7, 0xf8, 0xf9, 0xfa,
];
/// One flat quantiser, about webcam quality.
const Q: f32 = 10.0;

struct Bits {
    out: Vec<u8>,
    acc: u32,
    n: u32,
}

impl Bits {
    fn put(&mut self, code: u32, len: u32) {
        for i in (0..len).rev() {
            self.acc = self.acc << 1 | (code >> i & 1);
            self.n += 1;
            if self.n == 8 {
                self.out.push(self.acc as u8);
                if self.acc == 0xff {
                    self.out.push(0);
                }
                (self.acc, self.n) = (0, 0);
            }
        }
    }
}

fn codes(bits: &[u8; 16], vals: &[u8]) -> Vec<(u32, u32)> {
    let mut table = vec![(0, 0); 256];
    let (mut code, mut k) = (0u32, 0);
    for (len, &count) in bits.iter().enumerate() {
        for _ in 0..count {
            table[vals[k] as usize] = (code, len as u32 + 1);
            code += 1;
            k += 1;
        }
        code <<= 1;
    }
    table
}

pub fn jpeg(f: &Frame) -> Vec<u8> {
    let dc_vals: Vec<u8> = (0..12).collect();
    let (dc, ac) = (codes(&DC_BITS, &dc_vals), codes(&AC_BITS, &AC_VALS));
    let mut cos = [[0f32; 8]; 8];
    for (u, line) in cos.iter_mut().enumerate() {
        for (x, v) in line.iter_mut().enumerate() {
            let k = if u == 0 { 0.5f32.sqrt() } else { 1.0 };
            *v = 0.5 * k * ((2 * x + 1) as f32 * u as f32 * std::f32::consts::PI / 16.0).cos();
        }
    }
    let mut out = vec![0xff, 0xd8, 0xff, 0xdb, 0, 67, 0];
    out.extend([Q as u8; 64]);
    let (h, w) = ((f.h as u16).to_be_bytes(), (f.w as u16).to_be_bytes());
    out.extend([0xff, 0xc0, 0, 17, 8, h[0], h[1], w[0], w[1], 3, 1, 0x22, 0, 2, 0x11, 0, 3, 0x11, 0]);
    out.extend([0xff, 0xc4, 0, 31, 0x00]);
    out.extend(DC_BITS);
    out.extend(&dc_vals);
    out.extend([0xff, 0xc4, 0, 181, 0x10]);
    out.extend(AC_BITS);
    out.extend(AC_VALS);
    out.extend([0xff, 0xda, 0, 12, 3, 1, 0, 2, 0, 3, 0, 0, 63, 0]);

    let px = |x: usize, y: usize| {
        let i = (y.min(f.h - 1) * f.w + x.min(f.w - 1)) * 3;
        let (r, g, b) = (f.rgb[i] as f32, f.rgb[i + 1] as f32, f.rgb[i + 2] as f32);
        [0.299 * r + 0.587 * g + 0.114 * b - 128.0, -0.1687 * r - 0.3313 * g + 0.5 * b, 0.5 * r - 0.4187 * g - 0.0813 * b]
    };
    let mut bits = Bits { out, acc: 0, n: 0 };
    let mut last = [0i32; 3];
    let mut block = |bits: &mut Bits, comp: usize, s: &[f32; 64]| {
        let mut half = [0f32; 64];
        for y in 0..8 {
            for u in 0..8 {
                half[y * 8 + u] = (0..8).map(|x| s[y * 8 + x] * cos[u][x]).sum();
            }
        }
        let coef = |i: usize| {
            let (v, u) = (i / 8, i % 8);
            ((0..8).map(|y| half[y * 8 + u] * cos[v][y]).sum::<f32>() / Q).round() as i32
        };
        let size = |v: i32| 32 - v.unsigned_abs().leading_zeros();
        let extra = |v: i32, n: u32| if v < 0 { (v + (1 << n) - 1) as u32 } else { v as u32 };
        let d = coef(0);
        let diff = d - last[comp];
        last[comp] = d;
        let n = size(diff);
        bits.put(dc[n as usize].0, dc[n as usize].1);
        bits.put(extra(diff, n), n);
        let mut run = 0;
        for &z in &ZIGZAG[1..] {
            let v = coef(z);
            if v == 0 {
                run += 1;
                continue;
            }
            while run > 15 {
                bits.put(ac[0xf0].0, ac[0xf0].1);
                run -= 16;
            }
            let n = size(v);
            let sym = (run << 4 | n) as usize;
            bits.put(ac[sym].0, ac[sym].1);
            bits.put(extra(v, n), n);
            run = 0;
        }
        if run > 0 {
            bits.put(ac[0].0, ac[0].1);
        }
    };
    for my in (0..f.h).step_by(16) {
        for mx in (0..f.w).step_by(16) {
            let mut mcu = vec![[0f32; 3]; 256];
            for (i, v) in mcu.iter_mut().enumerate() {
                *v = px(mx + i % 16, my + i / 16);
            }
            for (ox, oy) in [(0, 0), (8, 0), (0, 8), (8, 8)] {
                let s: [f32; 64] = std::array::from_fn(|i| mcu[(oy + i / 8) * 16 + ox + i % 8][0]);
                block(&mut bits, 0, &s);
            }
            for c in 1..3 {
                let s: [f32; 64] = std::array::from_fn(|i| {
                    let (x, y) = (i % 8 * 2, i / 8 * 2);
                    (mcu[y * 16 + x][c] + mcu[y * 16 + x + 1][c] + mcu[(y + 1) * 16 + x][c] + mcu[(y + 1) * 16 + x + 1][c]) / 4.0
                });
                block(&mut bits, c, &s);
            }
        }
    }
    bits.put(0x7f, 7);
    bits.out.extend([0xff, 0xd9]);
    bits.out
}
