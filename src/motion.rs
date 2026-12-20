//! T202, first source-only bake. No access to the active clip, cues or output.
use crate::clip::{
    full_spacing, render_paths, Clip, Framing, Playback, MAX_FRAME_POINTS, SVG_FRAME_POINTS,
};
use crate::ilda::big_frame_warning;
use crate::svg_path::{compute_bounds, normalize_polylines, parse_svg, Bounds, Polyline};
use laser_dac::LaserPoint;
use std::time::{Duration, Instant};

fn distance(a: (f32, f32), b: (f32, f32)) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

// Interpolate the cut inside the last segment. Never join separate subpaths.
fn reveal(path: &Polyline, mut remaining: f32) -> Polyline {
    let mut points = vec![path.points[0]];
    for pair in path.points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let length = distance(a, b);
        if remaining <= 0.0 {
            break;
        }
        if length > remaining {
            let t = remaining / length;
            points.push((a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t));
            break;
        }
        points.push(b);
        remaining -= length;
    }
    Polyline {
        points,
        color: path.color,
    }
}

/// Linear, all paths in document order. Hold the complete drawing for the
/// last quarter of the loop. This preset only produces pre-filter previews.
pub fn draw_on(svg: &str, duration_s: f32, fps: u32) -> Result<Clip, String> {
    let start = Instant::now();
    let count = (duration_s * fps as f32).ceil() as usize;
    if !(0.0..=60.0).contains(&duration_s)
        || !(1..=60).contains(&fps)
        || !(4..=1500).contains(&count)
    {
        return Err("Draw-on needs 4–1500 frames at 1–60 fps, up to 60 s".into());
    }
    let doc = parse_svg(svg)?;
    let mut paths = doc.polylines;
    if paths.len() > 2000 || paths.iter().map(|p| p.points.len()).sum::<usize>() > 200_000 {
        return Err("Draw-on limit is 2000 paths and 200000 flattened points".into());
    }
    paths.retain(|p| p.points.len() >= 2);
    let (bounds, framing) = match doc.viewbox {
        Some((x, y, w, h)) => (
            Bounds {
                x_min: x as f32,
                y_min: y as f32,
                x_max: (x + w) as f32,
                y_max: (y + h) as f32,
            },
            Framing::Viewbox,
        ),
        None => (
            compute_bounds(&paths).ok_or("No drawable paths")?,
            Framing::Content,
        ),
    };
    normalize_polylines(&mut paths, bounds, 0.5);
    if paths
        .iter()
        .flat_map(|p| &p.points)
        .any(|(x, y)| !x.is_finite() || !y.is_finite() || x.abs() > 1.0 || y.abs() > 1.0)
    {
        return Err("Motion artwork outside preview bounds".into());
    }
    paths.retain(|p| p.points.windows(2).any(|w| w[0] != w[1]));
    if paths.is_empty() {
        return Err("No drawable paths".into());
    }
    let lengths: Vec<f32> = paths
        .iter()
        .map(|p| p.points.windows(2).map(|w| distance(w[0], w[1])).sum())
        .collect();
    let spacing = full_spacing(&paths.iter().collect::<Vec<_>>(), SVG_FRAME_POINTS);
    let mut frames = Vec::with_capacity(count);
    let mut total = 0;
    for i in 0..count {
        if start.elapsed() > Duration::from_secs(10) {
            return Err("Draw-on exceeded 10 seconds".into());
        }
        if i == 0 {
            frames.push(vec![LaserPoint::blanked(0.0, 0.0)]);
            continue;
        }
        let progress = i as f32 / fps as f32 / (0.75 * duration_s);
        let partial;
        let visible = if progress >= 1.0 {
            &paths
        } else {
            partial = paths
                .iter()
                .zip(&lengths)
                .map(|(p, len)| reveal(p, progress * len))
                .collect();
            &partial
        };
        let order = (0..paths.len()).map(|i| (i, false)).collect();
        let frame = render_paths(
            &visible.iter().collect::<Vec<_>>(),
            order,
            spacing,
            SVG_FRAME_POINTS,
        );
        if frame.len() > MAX_FRAME_POINTS {
            return Err("Motion frame exceeds 8000 points".into());
        }
        total += frame.len();
        if total > 1_000_000 {
            return Err("Motion preview exceeds one million points".into());
        }
        frames.push(frame);
    }
    let mut warnings = doc.warnings;
    warnings.extend(big_frame_warning(frames.iter().map(Vec::len)));
    Ok(Clip {
        name: "Draw-on".into(),
        frames,
        fps: fps as f32,
        files: 1,
        warnings,
        playback: Playback::Loop,
        framing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::is_lit;
    const SVG: &str = r#"<svg viewBox="0 0 100 100"><path d="M0 0L10 0L100 0 M0 100L100 100" stroke="red"/></svg>"#;

    #[test]
    fn half_length_has_fixed_scale_spacing_and_pen_up() {
        let clip = draw_on(SVG, 2.0, 4).unwrap();
        assert_eq!(clip.frames.len(), 8);
        assert!(!clip.frames[0].iter().any(is_lit));
        let mid = &clip.frames[3];
        let end = &clip.frames[6];
        assert!(mid.last().unwrap().x.abs() < 1e-5);
        assert!((end.last().unwrap().x - 0.5).abs() < 1e-5);
        assert_eq!(mid.iter().filter(|p| !is_lit(p)).count(), 12);
        assert!((mid.len() * 2).abs_diff(end.len()) < 20);
        assert_eq!(clip.frames, draw_on(SVG, 2.0, 4).unwrap().frames);
    }

    #[test]
    fn invalid_motion_is_refused() {
        for (duration, fps) in [(61.0, 1), (60.0, 26), (1.0, 61), (f32::NAN, 25), (2.0, 0)] {
            assert!(draw_on(SVG, duration, fps).is_err());
        }
        assert!(draw_on("<svg/>", 2.0, 25).is_err());
    }
}
