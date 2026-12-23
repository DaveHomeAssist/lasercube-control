//! Built-in 25 kpps Show Mode vector generators (fans, tunnels, sheets, polygons, text).

use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PatternKind {
    #[default]
    Blank,
    TestGrid,
    Circle,
    HorizonFan,
    Tunnel,
    LiquidSheet,
    Polygon,
    RgbBars,
    VectorText,
    /// The Clip Player pad: plays the media loaded into it (built by the
    /// engine, not here).
    Clip,
    /// Any other pad that plays a media library item (T199).
    Media,
    /// ILDA-style calibration frame: square with an inscribed circle (scan
    /// linearity / aspect), corner dwell marks (corner overshoot) and a centre
    /// cross. Static, white/green/red, evenly spaced points.
    IldaTest,
}

impl PatternKind {
    /// Draws a media library item instead of a built-in pattern.
    pub fn is_media(self) -> bool {
        matches!(self, PatternKind::Clip | PatternKind::Media)
    }

    /// What the console calls a built-in pattern. `None`: nothing to draw, or
    /// a pad that plays media.
    pub fn built_in_name(self) -> Option<&'static str> {
        Some(match self {
            PatternKind::TestGrid => "Test Grid",
            PatternKind::Circle => "RGB Circle",
            PatternKind::HorizonFan => "Horizon Fan",
            PatternKind::Tunnel => "Tunnel",
            PatternKind::LiquidSheet => "Liquid Sheet",
            PatternKind::Polygon => "Polygon",
            PatternKind::RgbBars => "RGB Bars",
            PatternKind::VectorText => "LASER Text",
            PatternKind::IldaTest => "ILDA Test",
            PatternKind::Blank | PatternKind::Clip | PatternKind::Media => return None,
        })
    }
}

pub fn generate_pattern(kind: PatternKind, phase: f32) -> Vec<LaserPoint> {
    match kind {
        PatternKind::Blank => vec![LaserPoint::blanked(0.0, 0.0)],
        PatternKind::TestGrid => build_test_grid(),
        PatternKind::Circle => build_circle(phase),
        PatternKind::HorizonFan => build_horizon_fan(phase),
        PatternKind::Tunnel => build_tunnel(phase),
        PatternKind::LiquidSheet => build_liquid_sheet(phase),
        PatternKind::Polygon => build_polygon(phase, 6),
        PatternKind::RgbBars => build_rgb_bars(),
        PatternKind::VectorText => build_vector_text("LASER"),
        // Media frames come from the engine; without an item the pad is blank.
        PatternKind::Clip | PatternKind::Media => vec![LaserPoint::blanked(0.0, 0.0)],
        PatternKind::IldaTest => build_ilda_test(),
    }
}

fn blank_jump(out: &mut Vec<LaserPoint>, tx: f32, ty: f32) {
    let (fx, fy) = out.last().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
    for i in 1..=6 {
        let t = i as f32 / 6.0;
        out.push(LaserPoint::blanked(fx + (tx - fx) * t, fy + (ty - fy) * t));
    }
    out.push(LaserPoint::blanked(tx, ty));
    out.push(LaserPoint::blanked(tx, ty));
}

#[allow(clippy::too_many_arguments)]
fn lit_line(
    out: &mut Vec<LaserPoint>,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    steps: usize,
    r: u16,
    g: u16,
    b: u16,
) {
    for i in 0..=steps {
        let t = i as f32 / steps.max(1) as f32;
        out.push(LaserPoint::new(
            x0 + (x1 - x0) * t,
            y0 + (y1 - y0) * t,
            r,
            g,
            b,
            65535,
        ));
    }
    out.push(LaserPoint::new(x1, y1, r, g, b, 65535));
    out.push(LaserPoint::new(x1, y1, r, g, b, 65535));
}

fn build_test_grid() -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(260);
    let s = 0.45;
    blank_jump(&mut pts, -s, s);
    lit_line(&mut pts, -s, s, s, s, 28, 65535, 65535, 65535);
    lit_line(&mut pts, s, s, s, -s, 28, 0, 65535, 0);
    lit_line(&mut pts, s, -s, -s, -s, 28, 0, 0, 65535);
    lit_line(&mut pts, -s, -s, -s, s, 28, 65535, 0, 0);
    blank_jump(&mut pts, -0.25, 0.0);
    lit_line(&mut pts, -0.25, 0.0, 0.25, 0.0, 20, 0, 65535, 65535);
    blank_jump(&mut pts, 0.0, -0.25);
    lit_line(&mut pts, 0.0, -0.25, 0.0, 0.25, 20, 65535, 65535, 0);
    pts
}

/// Half-size of the ILDA test square (and radius of its inscribed circle).
pub const ILDA_TEST_HALF: f32 = 0.45;
/// Spacing between lit points on the ILDA test frame (normalized units).
const ILDA_TEST_STEP: f32 = 0.03;
/// Extra points held at each square corner so a scanner that rounds or
/// overshoots corners shows it as a bright dot (the ILDA corner check).
const ILDA_TEST_CORNER_DWELL: usize = 4;

fn build_ilda_test() -> Vec<LaserPoint> {
    let s = ILDA_TEST_HALF;
    let w = 65535;
    let mut pts = Vec::with_capacity(400);
    let lit = |pts: &mut Vec<LaserPoint>, x: f32, y: f32, r: u16, g: u16, b: u16| {
        pts.push(LaserPoint::new(x, y, r, g, b, w));
    };

    // 1. Square, clockwise from the top-left, constant point spacing, with a
    //    dwell at every corner.
    let corners = [(-s, s), (s, s), (s, -s), (-s, -s), (-s, s)];
    blank_jump(&mut pts, -s, s);
    for pair in corners.windows(2) {
        let ((x0, y0), (x1, y1)) = (pair[0], pair[1]);
        for _ in 0..ILDA_TEST_CORNER_DWELL {
            lit(&mut pts, x0, y0, w, w, w);
        }
        let len = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
        let n = (len / ILDA_TEST_STEP).round().max(1.0) as usize;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            lit(&mut pts, x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, w, w, w);
        }
    }
    for _ in 0..ILDA_TEST_CORNER_DWELL {
        lit(&mut pts, -s, s, w, w, w);
    }

    // 2. Inscribed circle, tangent to the square at the four edge midpoints:
    //    on a linear, square-aspect scanner it touches all four sides.
    blank_jump(&mut pts, 0.0, s);
    let n = ((TAU * s) / ILDA_TEST_STEP).round() as usize;
    for i in 0..=n {
        let a = std::f32::consts::FRAC_PI_2 - TAU * i as f32 / n as f32;
        lit(&mut pts, s * a.cos(), s * a.sin(), 0, w, 0);
    }

    // 3. Centre cross (a quarter of the square), red.
    let c = s * 0.25;
    blank_jump(&mut pts, -c, 0.0);
    lit_line(&mut pts, -c, 0.0, c, 0.0, 8, w, 0, 0);
    blank_jump(&mut pts, 0.0, -c);
    lit_line(&mut pts, 0.0, -c, 0.0, c, 8, w, 0, 0);
    blank_jump(&mut pts, 0.0, 0.0);
    pts
}

fn build_circle(phase: f32) -> Vec<LaserPoint> {
    let n = 180;
    let r = 0.45;
    (0..n)
        .map(|i| {
            let frac = i as f32 / n as f32;
            let a = (frac + phase) * TAU;
            let (cr, cg, cb) = hue_rgb((frac + phase) % 1.0);
            LaserPoint::new(r * a.cos(), r * a.sin(), cr, cg, cb, 65535)
        })
        .collect()
}

fn build_horizon_fan(phase: f32) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(180);
    let y = 0.20 + 0.14 * (phase * TAU).sin();
    blank_jump(&mut pts, -0.50, y);
    lit_line(&mut pts, -0.50, y, 0.50, y, 80, 0, 65535, 65535);
    blank_jump(&mut pts, -0.38, y + 0.16);
    lit_line(&mut pts, -0.38, y + 0.16, 0.38, y + 0.16, 60, 65535, 0, 65535);
    pts
}

fn build_tunnel(phase: f32) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(280);
    for ring in 0..3 {
        let p = (phase + ring as f32 / 3.0) % 1.0;
        let rad = 0.12 + p * 0.42;
        let (cr, cg, cb) = hue_rgb(p);
        let n = 72;
        blank_jump(&mut pts, rad, 0.0);
        for i in 0..=n {
            let a = (i as f32 / n as f32) * TAU;
            pts.push(LaserPoint::new(rad * a.cos(), rad * a.sin(), cr, cg, cb, 65535));
        }
    }
    pts
}

fn build_liquid_sheet(phase: f32) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(180);
    let n = 150;
    blank_jump(&mut pts, -0.50, 0.15);
    for i in 0..=n {
        let frac = i as f32 / n as f32;
        let x = -0.50 + frac * 1.0;
        let y = 0.15 + 0.18 * ((frac * 2.5 + phase) * TAU).sin() * ((frac * 1.0 - phase) * TAU).cos();
        let (cr, cg, cb) = hue_rgb((frac + phase) % 1.0);
        pts.push(LaserPoint::new(x, y, cr, cg, cb, 65535));
    }
    pts
}

fn build_polygon(phase: f32, sides: usize) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(240);
    let rad = 0.44;
    let rot = phase * TAU;
    let verts: Vec<(f32, f32)> = (0..=sides)
        .map(|i| {
            let a = rot + (i as f32 / sides as f32) * TAU;
            (rad * a.cos(), rad * a.sin())
        })
        .collect();
    blank_jump(&mut pts, verts[0].0, verts[0].1);
    for (idx, seg) in verts.windows(2).enumerate() {
        let (cr, cg, cb) = hue_rgb(idx as f32 / sides as f32);
        lit_line(&mut pts, seg[0].0, seg[0].1, seg[1].0, seg[1].1, 28, cr, cg, cb);
    }
    pts
}

fn build_rgb_bars() -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(160);
    blank_jump(&mut pts, -0.42, 0.30);
    lit_line(&mut pts, -0.42, 0.30, 0.42, 0.30, 36, 65535, 0, 0);
    blank_jump(&mut pts, -0.42, 0.0);
    lit_line(&mut pts, -0.42, 0.0, 0.42, 0.0, 36, 0, 65535, 0);
    blank_jump(&mut pts, -0.42, -0.30);
    lit_line(&mut pts, -0.42, -0.30, 0.42, -0.30, 36, 0, 0, 65535);
    pts
}

/// Minimal single-stroke vector font (budgeted <= 400 pts for 5-letter label).
fn build_vector_text(text: &str) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(320);
    let chars: Vec<char> = text.chars().take(6).collect();
    let w = 0.14;
    let gap = 0.04;
    let total_w = chars.len() as f32 * (w + gap) - gap;
    let mut x0 = -total_w * 0.5;
    let y0 = -0.12;
    let h = 0.24;

    for ch in chars {
        let strokes: &[&[(f32, f32)]] = match ch {
            'L' => &[&[(0.0, 1.0), (0.0, 0.0), (1.0, 0.0)]],
            'A' => &[&[(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)], &[(0.2, 0.4), (0.8, 0.4)]],
            'S' => &[&[(1.0, 1.0), (0.0, 1.0), (0.0, 0.5), (1.0, 0.5), (1.0, 0.0), (0.0, 0.0)]],
            'E' => &[&[(1.0, 1.0), (0.0, 1.0), (0.0, 0.0), (1.0, 0.0)], &[(0.0, 0.5), (0.8, 0.5)]],
            'R' => &[&[(0.0, 0.0), (0.0, 1.0), (0.9, 1.0), (0.9, 0.5), (0.0, 0.5)], &[(0.4, 0.5), (1.0, 0.0)]],
            _ => &[&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (0.0, 0.0)]],
        };
        for stroke in strokes {
            let p0 = stroke[0];
            blank_jump(&mut pts, x0 + p0.0 * w, y0 + p0.1 * h);
            for seg in stroke.windows(2) {
                lit_line(
                    &mut pts,
                    x0 + seg[0].0 * w,
                    y0 + seg[0].1 * h,
                    x0 + seg[1].0 * w,
                    y0 + seg[1].1 * h,
                    8,
                    0,
                    65535,
                    20000,
                );
            }
        }
        x0 += w + gap;
    }
    pts
}

pub(crate) fn hue_rgb(h: f32) -> (u16, u16, u16) {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let c = 1.0;
    let x = 1.0 - (h6 % 2.0 - 1.0).abs();
    let (r, g, b) = match h6 as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    ((r * 65535.0) as u16, (g * 65535.0) as u16, (b * 65535.0) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_fit_25kpps_budget() {
        for kind in [
            PatternKind::Blank,
            PatternKind::TestGrid,
            PatternKind::Circle,
            PatternKind::HorizonFan,
            PatternKind::Tunnel,
            PatternKind::LiquidSheet,
            PatternKind::Polygon,
            PatternKind::RgbBars,
            PatternKind::VectorText,
            PatternKind::IldaTest,
        ] {
            let pts = generate_pattern(kind, 0.25);
            assert!(!pts.is_empty());
            assert!(
                pts.len() <= 500,
                "{kind:?} has {} pts (> 500 budget for 25 kpps @ 50 FPS)",
                pts.len()
            );
        }
    }

    fn lit_pts(kind: PatternKind) -> Vec<LaserPoint> {
        generate_pattern(kind, 0.0)
            .into_iter()
            .filter(|p| p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0))
            .collect()
    }

    #[test]
    fn ilda_test_pattern_point_count_and_bounds() {
        let pts = generate_pattern(PatternKind::IldaTest, 0.0);
        assert!(
            (200..=500).contains(&pts.len()),
            "IldaTest has {} pts (want 200..=500 for 25 kpps at >= 50 fps)",
            pts.len()
        );
        // Static frame: the phase must not move it.
        let later = generate_pattern(PatternKind::IldaTest, 0.6);
        assert_eq!(pts.len(), later.len());
        let eps = 1e-4;
        for p in &pts {
            assert!(p.x.abs() <= ILDA_TEST_HALF + eps && p.y.abs() <= ILDA_TEST_HALF + eps, "({}, {}) out of bounds", p.x, p.y);
        }
        // Starts and ends blanked so the cue never draws a line from the last frame.
        assert_eq!(pts[0].intensity, 0);
        assert_eq!(pts.last().unwrap().intensity, 0);
    }

    #[test]
    fn ilda_test_pattern_has_corners_square_circle_and_cross() {
        let s = ILDA_TEST_HALF;
        let lit = lit_pts(PatternKind::IldaTest);
        let near = |x: f32, y: f32| lit.iter().filter(|p| (p.x - x).abs() < 1e-4 && (p.y - y).abs() < 1e-4).count();
        // Corner check: every corner is dwelled on (several coincident lit points).
        for (x, y) in [(-s, s), (s, s), (s, -s), (-s, -s)] {
            assert!(near(x, y) >= 4, "corner ({x}, {y}) has {} lit points", near(x, y));
        }
        // Square edges: white points lie on the square outline.
        let white: Vec<_> = lit.iter().filter(|p| p.r > 0 && p.g > 0 && p.b > 0).collect();
        assert!(white.len() >= 100);
        for p in &white {
            let on_edge = (p.x.abs() - s).abs() < 1e-4 || (p.y.abs() - s).abs() < 1e-4;
            assert!(on_edge, "white point ({}, {}) is off the square", p.x, p.y);
        }
        // Linearity: green points are on the inscribed circle and evenly spaced.
        let green: Vec<_> = lit.iter().filter(|p| p.g > 0 && p.r == 0 && p.b == 0).collect();
        assert!(green.len() >= 80);
        for p in &green {
            let r = (p.x * p.x + p.y * p.y).sqrt();
            assert!((r - s).abs() < 1e-3, "green point radius {r}, want {s}");
        }
        let gaps: Vec<f32> = green.windows(2).map(|w| ((w[1].x - w[0].x).powi(2) + (w[1].y - w[0].y).powi(2)).sqrt()).collect();
        let (lo, hi) = gaps.iter().fold((f32::MAX, 0.0f32), |(lo, hi), &g| (lo.min(g), hi.max(g)));
        assert!(hi - lo < 1e-3, "circle spacing varies {lo}..{hi}");
        // The circle touches all four sides of the square.
        for (x, y) in [(0.0, s), (s, 0.0), (0.0, -s), (-s, 0.0)] {
            assert!(green.iter().any(|p| (p.x - x).abs() < 0.02 && (p.y - y).abs() < 0.02), "circle misses ({x}, {y})");
        }
        // Centre cross: red points through the origin on both axes.
        let red: Vec<_> = lit.iter().filter(|p| p.r > 0 && p.g == 0 && p.b == 0).collect();
        assert!(red.iter().any(|p| p.y.abs() < 1e-4 && p.x > 0.1));
        assert!(red.iter().any(|p| p.x.abs() < 1e-4 && p.y > 0.1));
    }
}
