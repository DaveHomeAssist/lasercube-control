//! Pure-Rust SVG vector importer and constant-velocity path planner.
//!
//! Supports basic SVG vector primitives (`<line>`, `<polyline>`, `<polygon>`,
//! `<rect>`, and `<path d="M/L/H/V/Z">`) normalized to `-1.0..=1.0`, plus
//! constant-velocity resampling for Burn / Engraving Mode and low-power
//! bounding-box Framing Preview generation.

use laser_dac::LaserPoint;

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

/// Distance between consecutive planner points (normalized units).
fn planned_step(speed_units_per_sec: f32, pps: u32) -> f32 {
    (speed_units_per_sec.clamp(0.01, 2.0) / pps.max(1000) as f32).max(1e-5)
}

/// The beam speed the planner actually emits (units/s) for a requested
/// speed at `pps`. The 1e-5 step floor makes this higher than the request
/// at low speeds (for example 0.25 units/s at 25 kpps for any request below that).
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
    use super::*;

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
