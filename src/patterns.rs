//! Deterministic vector test patterns sized for Gen 1 1.2W AT-25K scanners.
//!
//! At 25 kpps, staying under ~400 points/frame keeps frame rate >= 60 FPS
//! with crisp corners and clean blanking jumps.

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
    RgbBars,
}

/// Generate a complete frame for the requested pattern.
/// `phase` is an animation phase in `0.0..1.0`.
pub fn generate_pattern(kind: PatternKind, phase: f32) -> Vec<LaserPoint> {
    match kind {
        PatternKind::Blank => vec![LaserPoint::blanked(0.0, 0.0)],
        PatternKind::TestGrid => build_test_grid(),
        PatternKind::Circle => build_circle(phase),
        PatternKind::HorizonFan => build_horizon_fan(phase),
        PatternKind::RgbBars => build_rgb_bars(),
    }
}

/// Append a blanked jump from the last point to `(tx, ty)` plus a short settle dwell.
fn blank_jump(out: &mut Vec<LaserPoint>, tx: f32, ty: f32) {
    let (fx, fy) = out.last().map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0));
    let steps = 6;
    for i in 1..=steps {
        let t = i as f32 / steps as f32;
        out.push(LaserPoint::blanked(fx + (tx - fx) * t, fy + (ty - fy) * t));
    }
    // 2-point settle dwell before lighting
    out.push(LaserPoint::blanked(tx, ty));
    out.push(LaserPoint::blanked(tx, ty));
}

/// Append a lit line segment with interpolated points and end-corner dwell.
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
    // 2-point corner dwell
    out.push(LaserPoint::new(x1, y1, r, g, b, 65535));
    out.push(LaserPoint::new(x1, y1, r, g, b, 65535));
}

fn build_test_grid() -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(260);
    let s = 0.45;
    // Outer square: white top, green right, blue bottom, red left
    blank_jump(&mut pts, -s, s);
    lit_line(&mut pts, -s, s, s, s, 28, 65535, 65535, 65535);
    lit_line(&mut pts, s, s, s, -s, 28, 0, 65535, 0);
    lit_line(&mut pts, s, -s, -s, -s, 28, 0, 0, 65535);
    lit_line(&mut pts, -s, -s, -s, s, 28, 65535, 0, 0);

    // Horizontal crosshair (cyan)
    blank_jump(&mut pts, -0.25, 0.0);
    lit_line(&mut pts, -0.25, 0.0, 0.25, 0.0, 20, 0, 65535, 65535);

    // Vertical crosshair (yellow)
    blank_jump(&mut pts, 0.0, -0.25);
    lit_line(&mut pts, 0.0, -0.25, 0.0, 0.25, 20, 65535, 65535, 0);
    pts
}

fn build_circle(phase: f32) -> Vec<LaserPoint> {
    let n = 180;
    let r = 0.42;
    let mut pts = Vec::with_capacity(n);
    for i in 0..n {
        let frac = i as f32 / n as f32;
        let a = (frac + phase) * TAU;
        let (cr, cg, cb) = hue_rgb((frac + phase) % 1.0);
        pts.push(LaserPoint::new(r * a.cos(), r * a.sin(), cr, cg, cb, 65535));
    }
    pts
}

fn build_horizon_fan(phase: f32) -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(180);
    let y = 0.25 + 0.12 * (phase * TAU).sin();
    blank_jump(&mut pts, -0.45, y);
    lit_line(&mut pts, -0.45, y, 0.45, y, 90, 0, 65535, 65535);
    blank_jump(&mut pts, -0.35, y + 0.15);
    lit_line(&mut pts, -0.35, y + 0.15, 0.35, y + 0.15, 60, 65535, 0, 65535);
    pts
}

fn build_rgb_bars() -> Vec<LaserPoint> {
    let mut pts = Vec::with_capacity(160);
    blank_jump(&mut pts, -0.4, 0.3);
    lit_line(&mut pts, -0.4, 0.3, 0.4, 0.3, 36, 65535, 0, 0);
    blank_jump(&mut pts, -0.4, 0.0);
    lit_line(&mut pts, -0.4, 0.0, 0.4, 0.0, 36, 0, 65535, 0);
    blank_jump(&mut pts, -0.4, -0.3);
    lit_line(&mut pts, -0.4, -0.3, 0.4, -0.3, 36, 0, 0, 65535);
    pts
}

fn hue_rgb(h: f32) -> (u16, u16, u16) {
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
    (
        (r * 65535.0) as u16,
        (g * 65535.0) as u16,
        (b * 65535.0) as u16,
    )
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
            PatternKind::RgbBars,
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
}
