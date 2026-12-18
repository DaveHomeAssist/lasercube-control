//! Pure-Rust SVG vector importer and constant-velocity path planner.
//!
//! Supports basic SVG vector primitives (`<line>`, `<polyline>`, `<polygon>`,
//! `<rect>`, and `<path d="M/L/H/V/Z">`) normalized to `-1.0..=1.0`, plus
//! constant-velocity resampling for Burn / Engraving Mode and low-power
//! bounding-box Framing Preview generation.

use laser_dac::LaserPoint;
use crate::burn::{BURN_SPEED_MAX, BURN_SPEED_MIN};

#[derive(Clone, Debug)]
pub struct Polyline {
    pub points: Vec<(f32, f32)>,
    pub color: (u16, u16, u16),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
}

/// Extract polylines from an SVG string and normalize coordinates into `-scale..=scale`.
pub fn parse_svg_polylines(svg: &str, target_half_extent: f32) -> Result<Vec<Polyline>, String> {
    let mut raw: Vec<Polyline> = Vec::new();
    let bytes = svg.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if let Some(end) = svg[i..].find('>') {
                let tag = &svg[i + 1..i + end];
                let trimmed = tag.trim();
                let color = parse_stroke_color(trimmed).unwrap_or((65535, 65535, 65535));

                if trimmed.starts_with("line ") {
                    if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
                        attr_f32(trimmed, "x1"),
                        attr_f32(trimmed, "y1"),
                        attr_f32(trimmed, "x2"),
                        attr_f32(trimmed, "y2"),
                    ) {
                        raw.push(Polyline {
                            points: vec![(x1, y1), (x2, y2)],
                            color,
                        });
                    }
                } else if trimmed.starts_with("rect ") {
                    let x = attr_f32(trimmed, "x").unwrap_or(0.0);
                    let y = attr_f32(trimmed, "y").unwrap_or(0.0);
                    if let (Some(w), Some(h)) = (attr_f32(trimmed, "width"), attr_f32(trimmed, "height")) {
                        raw.push(Polyline {
                            points: vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h), (x, y)],
                            color,
                        });
                    }
                } else if trimmed.starts_with("polyline ") || trimmed.starts_with("polygon ") {
                    if let Some(pts_str) = attr_str(trimmed, "points") {
                        let mut pts = parse_point_list(&pts_str);
                        if trimmed.starts_with("polygon ") && pts.len() >= 2 {
                            pts.push(pts[0]);
                        }
                        if pts.len() >= 2 {
                            raw.push(Polyline { points: pts, color });
                        }
                    }
                } else if trimmed.starts_with("path ") {
                    if let Some(d) = attr_str(trimmed, "d") {
                        for sub in parse_path_d(&d) {
                            if sub.len() >= 2 {
                                raw.push(Polyline { points: sub, color });
                            }
                        }
                    }
                }
                i += end + 1;
                continue;
            }
        }
        i += 1;
    }

    if raw.is_empty() {
        return Err("No supported SVG vector primitives found".to_string());
    }

    // Normalize into [-target_half_extent, target_half_extent] with Y flipped (SVG Y-down -> Laser Y-up).
    let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f32::INFINITY, f32::NEG_INFINITY);
    for pl in &raw {
        for &(x, y) in &pl.points {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_y = min_y.min(y);
            max_y = max_y.max(y);
        }
    }
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let span = (max_x - min_x).max(max_y - min_y).max(1e-5);
    let scale = (2.0 * target_half_extent.clamp(0.05, 0.95)) / span;

    for pl in &mut raw {
        for p in &mut pl.points {
            p.0 = (p.0 - cx) * scale;
            p.1 = -((p.1 - cy) * scale);
        }
    }

    Ok(raw)
}

/// Compute axis-aligned bounding box for Framing Preview.
pub fn compute_bounds(polylines: &[Polyline]) -> Option<Bounds> {
    let mut b = Bounds {
        x_min: f32::INFINITY,
        x_max: f32::NEG_INFINITY,
        y_min: f32::INFINITY,
        y_max: f32::NEG_INFINITY,
    };
    let mut any = false;
    for pl in polylines {
        for &(x, y) in &pl.points {
            b.x_min = b.x_min.min(x);
            b.x_max = b.x_max.max(x);
            b.y_min = b.y_min.min(y);
            b.y_max = b.y_max.max(y);
            any = true;
        }
    }
    any.then_some(b)
}

/// Build a low-power Framing Preview rectangle around `bounds`.
/// Green framing outline at an absolute `level` of full output (T64). The
/// safety filter multiplies every lit point by the master `dimmer`, so the
/// points carry `level / dimmer` and come out at `min(level, dimmer)`: visible,
/// never brighter than the dimmer, and dark when the dimmer is 0.
pub fn build_framing_preview(bounds: Bounds, level: f32, dimmer: f32) -> Vec<LaserPoint> {
    let level = level.clamp(crate::burn::FRAMING_LEVEL_MIN, crate::burn::FRAMING_LEVEL_MAX);
    let rel = if dimmer > 0.0 { (level / dimmer).min(1.0) } else { 0.0 };
    let inten = (rel * 65535.0).round() as u16;
    let corners = [
        (bounds.x_min, bounds.y_max),
        (bounds.x_max, bounds.y_max),
        (bounds.x_max, bounds.y_min),
        (bounds.x_min, bounds.y_min),
        (bounds.x_min, bounds.y_max),
    ];
    let mut pts = Vec::with_capacity(140);
    for seg in corners.windows(2) {
        let (x0, y0) = seg[0];
        let (x1, y1) = seg[1];
        for s in 0..=28 {
            let t = s as f32 / 28.0;
            pts.push(LaserPoint::new(
                x0 + (x1 - x0) * t,
                y0 + (y1 - y0) * t,
                0,
                65535, // green framing box
                0,
                inten,
            ));
        }
    }
    pts
}

/// Smallest distance between planner points (normalized units). It bounds the
/// point count of a job: below it, slower speeds come from a lower Burn point
/// rate (`burn_pps`), not from more points.
pub const PLANNER_STEP_MIN: f32 = 1e-5;

/// Lowest point rate a running Burn job drops the DAC to (T22). With the
/// `PLANNER_STEP_MIN` step this reaches exactly `BURN_SPEED_MIN` (0.02 units/s).
pub const BURN_PPS_MIN: u32 = 2_000;

/// Distance between consecutive planner points (normalized units).
fn planned_step(speed_units_per_sec: f32, pps: u32) -> f32 {
    (clamp_burn_speed(speed_units_per_sec) / pps.max(1000) as f32).max(PLANNER_STEP_MIN)
}

/// T22: the engine-wide Burn speed range. Never slower than `BURN_SPEED_MIN`,
/// whatever the UI, API, show file or OSC asked for (NaN = the floor).
pub fn clamp_burn_speed(speed_units_per_sec: f32) -> f32 {
    if speed_units_per_sec.is_finite() {
        speed_units_per_sec.clamp(BURN_SPEED_MIN, BURN_SPEED_MAX)
    } else {
        BURN_SPEED_MIN
    }
}

/// T22: the point rate a running Burn job streams at, so the requested speed
/// is honoured without growing the point count: `speed / PLANNER_STEP_MIN`,
/// never below `BURN_PPS_MIN` and never above the Show rate (`show_pps`).
pub fn burn_pps(speed_units_per_sec: f32, show_pps: u32) -> u32 {
    let want = (clamp_burn_speed(speed_units_per_sec) / PLANNER_STEP_MIN).round() as u32;
    want.clamp(BURN_PPS_MIN.min(show_pps), show_pps.max(1))
}

/// The beam speed the planner actually emits (units/s) for a requested
/// speed at `pps`. At the rate `burn_pps` picks, this equals the request
/// (down to `BURN_SPEED_MIN`); at a faster rate the step floor can make it
/// higher (for example 0.25 units/s at 25 kpps for any request below that).
pub fn planned_speed(speed_units_per_sec: f32, pps: u32) -> f32 {
    planned_step(speed_units_per_sec, pps) * pps.max(1000) as f32
}

/// Constant-velocity vector path resampler for Burn / Engraving Mode.
/// `speed_units_per_sec`: normalized laser units/second (e.g., `0.15` = traverses 15% of field/s).
/// `blue_only`: if true, emits only 445 nm Blue channel (`r=0, g=0, b=65535`).
pub fn resample_constant_velocity(
    polylines: &[Polyline],
    pps: u32,
    speed_units_per_sec: f32,
    blue_only: bool,
) -> Vec<LaserPoint> {
    let step = planned_step(speed_units_per_sec, pps);
    let mut out = Vec::new();
    let mut last_pos = (0.0f32, 0.0f32);

    for pl in polylines {
        if pl.points.len() < 2 {
            continue;
        }
        // Blanked jump to start of polyline
        let start = pl.points[0];
        for j in 1..=8 {
            let t = j as f32 / 8.0;
            out.push(LaserPoint::blanked(
                last_pos.0 + (start.0 - last_pos.0) * t,
                last_pos.1 + (start.1 - last_pos.1) * t,
            ));
        }
        let (r, g, b) = if blue_only {
            (0, 0, 65535)
        } else {
            pl.color
        };

        for seg in pl.points.windows(2) {
            let (x0, y0) = seg[0];
            let (x1, y1) = seg[1];
            let dist = ((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt();
            let steps = (dist / step).ceil().max(1.0) as usize;
            for s in 0..=steps {
                let t = s as f32 / steps as f32;
                out.push(LaserPoint::new(
                    x0 + (x1 - x0) * t,
                    y0 + (y1 - y0) * t,
                    r,
                    g,
                    b,
                    65535,
                ));
            }
            last_pos = (x1, y1);
        }
    }
    out
}

/// Most scan lines one hatch fill may add (T106). Finer spacing is widened
/// to stay under this, so a tiny spacing can't build a huge job.
pub const HATCH_MAX_LINES: usize = 2000;

fn is_closed(pl: &Polyline) -> bool {
    pl.points.len() >= 4 && {
        let a = pl.points[0];
        let b = pl.points[pl.points.len() - 1];
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }
}

/// Even-odd point-in-polygon test over every closed polyline.
pub fn inside_even_odd(polylines: &[Polyline], p: (f32, f32)) -> bool {
    let mut inside = false;
    for pl in polylines.iter().filter(|pl| is_closed(pl)) {
        for e in pl.points.windows(2) {
            let ((x0, y0), (x1, y1)) = (e[0], e[1]);
            if (y0 > p.1) != (y1 > p.1) {
                let x = x0 + (p.1 - y0) * (x1 - x0) / (y1 - y0);
                if p.0 < x {
                    inside = !inside;
                }
            }
        }
    }
    inside
}

/// Hatch-fill planner (T106): parallel scan lines `spacing` apart at
/// `angle_deg`, clipped to the closed polylines with the even-odd rule (a
/// hole stays empty). Open polylines are ignored. Lines alternate direction
/// so the beam snakes instead of flying back. Returns no lines when
/// `spacing <= 0`. The fill uses the colour of the first closed shape.
pub fn hatch_fill(polylines: &[Polyline], spacing: f32, angle_deg: f32) -> Vec<Polyline> {
    if spacing.is_nan() || spacing <= 0.0 || !angle_deg.is_finite() {
        return Vec::new();
    }
    let closed: Vec<&Polyline> = polylines.iter().filter(|pl| is_closed(pl)).collect();
    let Some(first) = closed.first() else {
        return Vec::new();
    };
    let color = first.color;
    let (sin, cos) = angle_deg.to_radians().sin_cos();
    // Rotate by -angle so the scan lines are horizontal.
    let rot = |(x, y): (f32, f32)| (x * cos + y * sin, -x * sin + y * cos);
    let unrot = |(u, v): (f32, f32)| (u * cos - v * sin, u * sin + v * cos);
    let edges: Vec<((f32, f32), (f32, f32))> = closed
        .iter()
        .flat_map(|pl| pl.points.windows(2).map(|e| (rot(e[0]), rot(e[1]))))
        .collect();
    let (mut v_min, mut v_max) = (f32::INFINITY, f32::NEG_INFINITY);
    for (a, b) in &edges {
        v_min = v_min.min(a.1).min(b.1);
        v_max = v_max.max(a.1).max(b.1);
    }
    let height = v_max - v_min;
    if height.is_nan() || height <= 0.0 {
        return Vec::new();
    }
    let spacing = spacing.max(height / HATCH_MAX_LINES as f32);
    let mut out = Vec::new();
    let mut v = v_min + spacing * 0.5;
    let mut flip = false;
    while v < v_max {
        let mut xs: Vec<f32> = edges
            .iter()
            .filter(|(a, b)| (a.1 > v) != (b.1 > v))
            .map(|(a, b)| a.0 + (v - a.1) * (b.0 - a.0) / (b.1 - a.1))
            .collect();
        xs.sort_by(|a, b| a.total_cmp(b));
        let mut spans: Vec<(f32, f32)> = xs
            .as_chunks::<2>()
            .0
            .iter()
            .filter(|c| c[1] - c[0] > 1e-6)
            .map(|c| (c[0], c[1]))
            .collect();
        if flip {
            spans.reverse();
        }
        for (u0, u1) in spans {
            let (a, b) = if flip { (u1, u0) } else { (u0, u1) };
            out.push(Polyline {
                points: vec![unrot((a, v)), unrot((b, v))],
                color,
            });
        }
        flip = !flip;
        v += spacing;
    }
    out
}

/// Paths a burn job traces: the hatch fill first (when on), then the outlines.
pub fn burn_paths(polylines: &[Polyline], hatch_spacing: f32, hatch_angle_deg: f32) -> Vec<Polyline> {
    let mut out = hatch_fill(polylines, hatch_spacing, hatch_angle_deg);
    out.extend(polylines.iter().cloned());
    out
}

fn attr_str(tag: &str, name: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{name}={quote}");
        if let Some(pos) = tag.find(&pat) {
            let rest = &tag[pos + pat.len()..];
            if let Some(end) = rest.find(quote) {
                return Some(rest[..end].to_string());
            }
        }
    }
    None
}

fn attr_f32(tag: &str, name: &str) -> Option<f32> {
    attr_str(tag, name)?.trim().parse::<f32>().ok()
}

fn parse_stroke_color(tag: &str) -> Option<(u16, u16, u16)> {
    let val = attr_str(tag, "stroke")?;
    let hex = val.trim().strip_prefix('#')?;
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        return Some(((r as u16) * 257, (g as u16) * 257, (b as u16) * 257));
    }
    None
}

fn parse_point_list(s: &str) -> Vec<(f32, f32)> {
    let nums: Vec<f32> = s
        .split(|c: char| c == ',' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .filter_map(|t| t.parse::<f32>().ok())
        .collect();
    nums.as_chunks::<2>().0.iter().map(|&[a, b]| (a, b)).collect()
}

fn parse_path_d(d: &str) -> Vec<Vec<(f32, f32)>> {
    let mut paths: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut current: Vec<(f32, f32)> = Vec::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut buf = String::new();
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
            tokens.push(ch.to_string());
        } else if ch == ',' || ch.is_whitespace() {
            if !buf.is_empty() {
                tokens.push(std::mem::take(&mut buf));
            }
        } else {
            buf.push(ch);
        }
    }
    if !buf.is_empty() {
        tokens.push(buf);
    }

    let mut idx = 0;
    let mut cmd = 'M';
    let mut cur = (0.0f32, 0.0f32);
    let mut start = (0.0f32, 0.0f32);

    while idx < tokens.len() {
        let t = &tokens[idx];
        if t.len() == 1 && t.chars().next().unwrap().is_ascii_alphabetic() {
            cmd = t.chars().next().unwrap();
            idx += 1;
            if cmd == 'Z' || cmd == 'z' {
                if !current.is_empty() {
                    current.push(start);
                    cur = start;
                }
                continue;
            }
        }
        match cmd {
            'M' | 'm' => {
                if idx + 1 >= tokens.len() {
                    break;
                }
                let x: f32 = tokens[idx].parse().unwrap_or(0.0);
                let y: f32 = tokens[idx + 1].parse().unwrap_or(0.0);
                idx += 2;
                if !current.is_empty() {
                    paths.push(std::mem::take(&mut current));
                }
                cur = if cmd == 'm' { (cur.0 + x, cur.1 + y) } else { (x, y) };
                start = cur;
                current.push(cur);
                cmd = if cmd == 'm' { 'l' } else { 'L' };
            }
            'L' | 'l' => {
                if idx + 1 >= tokens.len() {
                    break;
                }
                let x: f32 = tokens[idx].parse().unwrap_or(0.0);
                let y: f32 = tokens[idx + 1].parse().unwrap_or(0.0);
                idx += 2;
                cur = if cmd == 'l' { (cur.0 + x, cur.1 + y) } else { (x, y) };
                current.push(cur);
            }
            'H' | 'h' => {
                let x: f32 = tokens[idx].parse().unwrap_or(0.0);
                idx += 1;
                cur.0 = if cmd == 'h' { cur.0 + x } else { x };
                current.push(cur);
            }
            'V' | 'v' => {
                let y: f32 = tokens[idx].parse().unwrap_or(0.0);
                idx += 1;
                cur.1 = if cmd == 'v' { cur.1 + y } else { y };
                current.push(cur);
            }
            _ => {
                idx += 1;
            }
        }
    }
    if !current.is_empty() {
        paths.push(current);
    }
    paths
}

#[cfg(test)]
mod tests {

    /// T22: the 0.02 units/s floor is hard, the Burn rate honours every speed
    /// from the floor to the Show rate's step floor, and the point count stays
    /// bounded by `PLANNER_STEP_MIN`.
    #[test]
    fn burn_speed_floor_and_burn_rate() {
        use crate::burn::BURN_SPEED_MIN;
        assert_eq!(clamp_burn_speed(0.0), BURN_SPEED_MIN);
        assert_eq!(clamp_burn_speed(0.001), BURN_SPEED_MIN);
        assert_eq!(clamp_burn_speed(-1.0), BURN_SPEED_MIN);
        assert_eq!(clamp_burn_speed(f32::NAN), BURN_SPEED_MIN);
        assert_eq!(clamp_burn_speed(f32::INFINITY), BURN_SPEED_MIN);
        assert_eq!(clamp_burn_speed(9.0), 2.0);

        assert_eq!(burn_pps(0.02, 25_000), 2_000);
        assert_eq!(burn_pps(0.001, 25_000), 2_000, "below the floor runs at the floor");
        assert_eq!(burn_pps(0.15, 25_000), 15_000);
        assert_eq!(burn_pps(0.25, 25_000), 25_000);
        assert_eq!(burn_pps(1.0, 25_000), 25_000, "never above the Show rate");
        assert_eq!(burn_pps(0.15, 10_000), 10_000);
        assert_eq!(burn_pps(0.02, 1_000), 1_000, "a Show rate under 2 kpps is never raised");

        for speed in [0.02_f32, 0.03, 0.05, 0.1, 0.15, 0.25, 0.5, 1.0, 2.0] {
            let p = burn_pps(speed, 25_000);
            let got = planned_speed(speed, p);
            assert!((got - speed).abs() <= speed * 0.01, "{speed} units/s planned as {got} at {p} pps");
        }
        // Anything slower than the floor plans exactly the floor.
        let p = burn_pps(0.005, 25_000);
        assert!((planned_speed(0.005, p) - BURN_SPEED_MIN).abs() < 1e-6);

        // Point count: a 1-unit line at the floor stays near 1 / PLANNER_STEP_MIN.
        let line = vec![Polyline { points: vec![(0.0, 0.0), (1.0, 0.0)], color: (0, 0, 65535) }];
        let n = resample_constant_velocity(&line, burn_pps(0.02, 25_000), 0.02, true).len();
        assert!(n <= (1.0 / PLANNER_STEP_MIN) as usize + 20, "{n} points");
    }

    use super::*;

    fn square(h: f32) -> Polyline {
        Polyline {
            points: vec![(-h, -h), (h, -h), (h, h), (-h, h), (-h, -h)],
            color: (0, 0, 65535),
        }
    }

    #[test]
    fn hatch_fills_a_square_with_evenly_spaced_lines() {
        let lines = hatch_fill(&[square(0.5)], 0.1, 0.0);
        assert_eq!(lines.len(), 10);
        for (i, l) in lines.iter().enumerate() {
            let y = -0.5 + 0.05 + 0.1 * i as f32;
            assert!((l.points[0].1 - y).abs() < 1e-4 && (l.points[1].1 - y).abs() < 1e-4);
            let len = (l.points[1].0 - l.points[0].0).abs();
            assert!((len - 1.0).abs() < 1e-4, "line {i} spans the square");
        }
        // Serpentine: consecutive lines run in opposite directions.
        assert!(lines[0].points[0].0 < lines[0].points[1].0);
        assert!(lines[1].points[0].0 > lines[1].points[1].0);
    }

    #[test]
    fn hatch_leaves_a_hole_empty_and_stays_inside_the_shape() {
        let shapes = [square(0.5), square(0.2)];
        for angle in [0.0, 30.0, 45.0, -60.0, 90.0] {
            let lines = hatch_fill(&shapes, 0.02, angle);
            assert!(!lines.is_empty());
            for l in &lines {
                let (a, b) = (l.points[0], l.points[1]);
                for t in [0.1f32, 0.5, 0.9] {
                    let p = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                    assert!(inside_even_odd(&shapes, p), "angle {angle}: {p:?} outside the fill");
                    assert!(
                        p.0.abs() >= 0.2 - 1e-3 || p.1.abs() >= 0.2 - 1e-3,
                        "angle {angle}: {p:?} lit inside the hole"
                    );
                }
            }
        }
    }

    #[test]
    fn hatch_off_or_open_paths_change_nothing() {
        let shapes = vec![square(0.5)];
        let base = resample_constant_velocity(&shapes, 25_000, 0.15, true);
        let off = resample_constant_velocity(&burn_paths(&shapes, 0.0, 45.0), 25_000, 0.15, true);
        assert_eq!(base.len(), off.len());
        assert!(base.iter().zip(&off).all(|(a, b)| a.x == b.x && a.y == b.y && a.b == b.b));
        let open = Polyline { points: vec![(-0.5, 0.0), (0.5, 0.0), (0.5, 0.5)], color: (0, 0, 1) };
        assert!(hatch_fill(&[open], 0.05, 0.0).is_empty());
        assert!(hatch_fill(&shapes, f32::NAN, 0.0).is_empty());
    }

    #[test]
    fn hatch_line_count_is_capped() {
        let lines = hatch_fill(&[square(1.0)], 1e-6, 0.0);
        assert!(lines.len() <= HATCH_MAX_LINES);
        assert!(lines.len() > HATCH_MAX_LINES / 2);
    }

    #[test]
    fn parses_svg_and_resamples_constant_velocity_blue_only() {
        let svg = r##"<svg><path d="M 0 0 L 100 0 L 100 100 Z" stroke="#ff0000" /></svg>"##;
        let pls = parse_svg_polylines(svg, 0.4).unwrap();
        assert_eq!(pls.len(), 1);
        let bounds = compute_bounds(&pls).unwrap();
        assert!((bounds.x_max - 0.4).abs() < 1e-3);
        // 12% framing under a 50% dimmer: points carry 24% so the output is 12%.
        let preview = build_framing_preview(bounds, 0.12, 0.5);
        assert!(preview.iter().all(|p| p.intensity == (0.24f32 * 65535.0).round() as u16));
        // Under a 10% dimmer it can't exceed the dimmer.
        assert!(build_framing_preview(bounds, 0.12, 0.10).iter().all(|p| p.intensity == 65535));
        assert!(build_framing_preview(bounds, 0.12, 0.0).iter().all(|p| p.intensity == 0));

        let burn_pts = resample_constant_velocity(&pls, 5000, 0.5, true);
        assert!(burn_pts.iter().filter(|p| p.intensity > 0).all(|p| p.r == 0 && p.g == 0 && p.b == 65535));
    }
}
