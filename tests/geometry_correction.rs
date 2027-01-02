//! T179: pincushion bow and wide-angle flat field in Stage 1 of `SafetyFilter`.
//! Tests `case_1` to `case_9` are the nine cases of
//! `docs/research/v1-calibration-wizard-geometry-correction.md`, section 4, in
//! order. The rest cover long steps, folding and changes while lit.

use laser_dac::LaserPoint;
use lasercube_control::clip::{load_files, ClipOptions, SourceFile};
use lasercube_control::patterns::{generate_pattern, PatternKind};
use lasercube_control::safety::{
    bow_warp, is_lit, keystone_warp, FlatField, Keystone, OutputState, PathTiming, SafetyConfig, SafetyFilter, SharedSafety,
    ZoneRect,
};

const PPS: u32 = 25_000;

fn white(x: f32, y: f32) -> LaserPoint {
    LaserPoint::new(x, y, 65535, 65535, 65535, 65535)
}

/// Keep-in wide open, full level, no dwell guard.
fn open() -> SafetyConfig {
    SafetyConfig {
        brightness_cap: 1.0,
        x_min: -1.0,
        x_max: 1.0,
        y_min: -1.0,
        y_max: 1.0,
        dwell_guard_enabled: false,
        ..SafetyConfig::default()
    }
}

fn lit_shared(cfg: SafetyConfig) -> SharedSafety {
    let s = SharedSafety::new(cfg);
    s.set_output_state(OutputState::LaserOn);
    s
}

fn run(cfg: &SafetyConfig, pts: &[LaserPoint]) -> Vec<LaserPoint> {
    let mut out = pts.to_vec();
    SafetyFilter::new(lit_shared(cfg.clone())).apply(&mut out, PPS);
    out
}

fn mask(x_min: f32, x_max: f32, y_min: f32, y_max: f32) -> ZoneRect {
    ZoneRect { label: "mask".into(), x_min, x_max, y_min, y_max }
}

fn quad() -> Keystone {
    Keystone { tl: [-0.6, 0.8], tr: [0.7, 0.9], br: [0.9, -0.7], bl: [-0.9, -0.8] }
}

fn random(mut seed: u32) -> impl FnMut(f32, f32) -> f32 {
    move |lo, hi| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        lo + (hi - lo) * (seed as f32 / u32::MAX as f32)
    }
}

/// Any light on the straight way the beam takes between two output points,
/// inside the mask? Looked at point by point, not with the filter's own check.
fn light_in_mask(out: &[LaserPoint], m: &ZoneRect) -> Option<usize> {
    let e = 1e-3;
    let inside = |x: f32, y: f32| x > m.x_min + e && x < m.x_max - e && y > m.y_min + e && y < m.y_max - e;
    (0..out.len()).find(|&i| {
        is_lit(&out[i])
            && (inside(out[i].x, out[i].y)
                || i > 0
                    && (0..=500).any(|k| {
                        let (a, b, t) = (&out[i - 1], &out[i], k as f32 / 500.0);
                        inside(a.x + (b.x - a.x) * t, a.y + (b.y - a.y) * t)
                    }))
    })
}

/// Every built-in pattern at three phases, and a clip of every SVG fixture.
fn patterns_and_clips() -> Vec<Vec<LaserPoint>> {
    use PatternKind::*;
    let mut frames = Vec::new();
    for kind in [Blank, TestGrid, Circle, HorizonFan, Tunnel, LiquidSheet, Polygon, RgbBars, VectorText, Clip, Media, IldaTest, ShiftComb, ShiftCombRgb] {
        for phase in [0.0, 0.25, 0.7] {
            frames.push(generate_pattern(kind, phase));
        }
    }
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/svg/compat");
    let mut clips = 0;
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let file = SourceFile { name: path.file_name().unwrap().to_string_lossy().into(), bytes: std::fs::read(&path).unwrap() };
        frames.push(load_files(vec![file], ClipOptions::default()).unwrap().frame_at(0.0));
        clips += 1;
    }
    assert!(clips >= 5);
    frames
}

#[test]
fn case_1_zero_correction_is_bit_identical() {
    // Stage 1 exactly as it was before T179.
    let old_stage_1 = |cfg: &SafetyConfig, p: &LaserPoint| {
        let (mut x, mut y) = (p.x * cfg.scale_x, p.y * cfg.scale_y);
        if cfg.rotation_deg != 0.0 {
            let (sin, cos) = cfg.rotation_deg.to_radians().sin_cos();
            (x, y) = (x * cos - y * sin, x * sin + y * cos);
        }
        x += cfg.offset_x;
        y += cfg.offset_y;
        if cfg.flip_x {
            x = -x;
        }
        if cfg.flip_y {
            y = -y;
        }
        if let Some(m) = cfg.keystone.as_ref().and_then(Keystone::matrix) {
            (x, y) = keystone_warp(&m, x, y);
        }
        LaserPoint { x: x.clamp(-1.0, 1.0), y: y.clamp(-1.0, 1.0), ..*p }
    };
    // `+ 0.0` only folds the sign of a zero, which the second pass drops.
    let bits = |pts: &[LaserPoint]| -> Vec<_> {
        pts.iter().map(|p| ((p.x + 0.0).to_bits(), (p.y + 0.0).to_bits(), p.r, p.g, p.b, p.intensity)).collect()
    };
    let mut lit = 0;
    for keystone in [None, Some(quad())] {
        for placed in [false, true] {
            let mut cfg = SafetyConfig { brightness_cap: 0.8, keystone, keep_out_masks: vec![mask(-0.1, 0.2, 0.0, 0.3)], ..SafetyConfig::default() };
            let zones = SafetyConfig { keystone: None, ..cfg.clone() };
            if placed {
                (cfg.scale_x, cfg.scale_y, cfg.rotation_deg, cfg.offset_x, cfg.flip_y) = (1.3, 0.7, 17.0, 0.2, true);
            }
            assert_eq!((cfg.bow_x, cfg.bow_y, cfg.flat_field_half_angle_deg), (0.0, 0.0, 0.0), "off by default");
            for frame in patterns_and_clips() {
                let moved: Vec<_> = frame.iter().map(|p| old_stage_1(&cfg, p)).collect();
                let out = run(&cfg, &frame);
                lit += out.iter().filter(|p| is_lit(p)).count();
                assert_eq!(bits(&out), bits(&run(&zones, &moved)));
            }
        }
    }
    assert!(lit > 10_000, "{lit} lit points compared");
}

#[test]
fn case_2_bad_values_are_cleaned() {
    let clean = |v: f32| {
        let c = SafetyConfig { bow_x: v, bow_y: v, flat_field_half_angle_deg: v, ..SafetyConfig::default() }.sanitized();
        (c.bow_x, c.bow_y, c.flat_field_half_angle_deg)
    };
    for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(clean(bad), (0.0, 0.0, 0.0), "{bad}");
    }
    assert_eq!(clean(99.0), (0.25, 0.25, 35.0));
    assert_eq!(clean(-99.0), (-0.25, -0.25, 0.0));
    assert_eq!(clean(0.125), (0.125, 0.125, 0.125));
    // An angle too small to matter is off, not a division by zero.
    for tiny in [f32::from_bits(1), 1e-30, 1e-4] {
        let cfg = SafetyConfig { flat_field_half_angle_deg: tiny, ..open() };
        let out = run(&cfg, &[white(0.0, 0.0), white(0.5, -0.5)]);
        assert_eq!((out[1].x, out[1].y), (0.5, -0.5), "{tiny}");
    }
}

#[test]
fn case_3_keystone_keeps_lines_straight() {
    let mut rnd = random(0x1234_5678);
    let mut tried = 0;
    while tried < 200 {
        let Some(k) = (Keystone {
            tl: [rnd(-1.0, 0.0), rnd(0.0, 1.0)],
            tr: [rnd(0.0, 1.0), rnd(0.0, 1.0)],
            br: [rnd(0.0, 1.0), rnd(-1.0, 0.0)],
            bl: [rnd(-1.0, 0.0), rnd(-1.0, 0.0)],
        })
        .sanitized() else {
            continue;
        };
        tried += 1;
        let m = k.matrix().unwrap();
        let (a, b) = ((rnd(-0.9, 0.9), rnd(-0.9, 0.9)), (rnd(-0.9, 0.9), rnd(-0.9, 0.9)));
        let at = |t: f32| keystone_warp(&m, a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        let (p, q) = (at(0.0), at(1.0));
        for i in 0..20 {
            let r = at(i as f32 / 19.0);
            let cross = (q.0 - p.0) * (r.1 - p.1) - (q.1 - p.1) * (r.0 - p.0);
            assert!(cross.abs() < 1e-5, "{k:?}: {cross}");
        }
    }
}

#[test]
fn case_4_bow_pulls_corners_in_and_does_not_fold() {
    let cfg = SafetyConfig { bow_y: -0.10, ..open() };
    for (sx, sy) in [(1.0, 1.0), (-1.0, 1.0), (1.0, -1.0), (-1.0, -1.0)] {
        let out = run(&cfg, &[white(sx, sy), white(0.0, sy)]);
        assert!((out[0].x - sx).abs() < 1e-6 && (out[0].y - sy * 0.9).abs() < 1e-6, "{:?}", out[0]);
        assert_eq!((out[1].x, out[1].y), (0.0, sy), "the middle of the edge stays");
    }
    // The Jacobian of the bow, worked out by hand, on a 21x21 grid.
    for bx in [-0.25f32, -0.1, 0.0, 0.1, 0.25] {
        for by in [-0.25f32, -0.1, 0.0, 0.1, 0.25] {
            for i in 0..21 {
                for j in 0..21 {
                    let (x, y) = (i as f32 / 10.0 - 1.0, j as f32 / 10.0 - 1.0);
                    let det = (1.0 + bx * y * y) * (1.0 + by * x * x) - (2.0 * bx * x * y) * (2.0 * by * x * y);
                    assert!(det > 0.3, "bow {bx} {by} at {x} {y}: {det}");
                }
            }
        }
    }
}

#[test]
fn case_5_flat_field_undoes_the_optics() {
    for deg in [1.0f32, 10.0, 25.0, 35.0] {
        let f = FlatField::new(deg).unwrap();
        let alpha = (deg as f64).to_radians();
        let mut worst = 0.0f64;
        for i in 0..21 {
            for j in 0..21 {
                let (x, y) = (i as f32 / 10.0 - 1.0, j as f32 / 10.0 - 1.0);
                let (ox, oy) = f.warp(x, y);
                assert!(ox.abs() <= 1.0 + 1e-6 && oy.abs() <= 1.0 + 1e-6);
                let (tx, ty) = (ox as f64 * alpha, oy as f64 * alpha);
                worst = worst.max((tx.tan() / alpha.tan() - x as f64).abs());
                worst = worst.max((ty.tan() / tx.cos() / alpha.tan() - y as f64).abs());
            }
        }
        assert!(worst < 1e-5, "{deg} degrees: off by {worst}");
    }
}

#[test]
fn case_6_keep_out_holds_after_correction() {
    let m = mask(0.2, 0.5, 0.2, 0.5);
    let cfg = SafetyConfig {
        keep_out_masks: vec![m.clone()],
        keystone: Some(Keystone { tl: [-1.0, 1.0], tr: [0.6, 0.6], br: [1.0, -1.0], bl: [-1.0, -1.0] }),
        bow_x: -0.25,
        bow_y: -0.25,
        flat_field_half_angle_deg: 35.0,
        ..open()
    };
    let bare = SafetyConfig { keep_out_masks: Vec::new(), ..cfg.clone() };
    // A dense raster of the field without the mask's own square, then a zigzag
    // across it in long steps: every point starts outside the mask.
    let mut pts = Vec::new();
    for i in 0..=100 {
        for j in 0..=100 {
            let (x, y) = (i as f32 / 50.0 - 1.0, j as f32 / 50.0 - 1.0);
            if !m.contains(x, y) {
                pts.push(white(x, y));
            }
        }
    }
    for i in 0..40 {
        let t = i as f32 / 40.0;
        pts.push(white(t, 1.0));
        pts.push(white(1.0, t - 0.2));
    }
    let without = run(&bare, &pts);
    let in_mask = without.iter().filter(|p| is_lit(p) && m.contains(p.x, p.y)).count();
    assert!(in_mask > 200, "the correction must move points into the mask, got {in_mask}");
    assert!(light_in_mask(&without, &m).is_some());
    let out = run(&cfg, &pts);
    assert!(out.iter().any(is_lit));
    assert_eq!(out.iter().filter(|p| is_lit(p) && m.contains(p.x, p.y)).count(), 0);
    assert_eq!(light_in_mask(&out, &m), None);
    assert!(out.windows(2).all(|w| !is_lit(&w[1]) || !m.segment_crosses_interior(w[0].x, w[0].y, w[1].x, w[1].y)));
}

#[test]
fn case_7_keep_in_holds_after_correction() {
    let cfg = SafetyConfig { x_min: -0.6, x_max: 0.6, bow_x: 0.25, bow_y: 0.25, scale_x: 1.2, scale_y: 1.2, ..open() };
    let pts: Vec<_> = (0..=100).flat_map(|i| (0..=100).map(move |j| white(i as f32 / 50.0 - 1.0, j as f32 / 50.0 - 1.0))).collect();
    let out = run(&cfg, &pts);
    assert!(out.iter().filter(|p| is_lit(p)).count() > 1000);
    assert!(out.iter().all(|p| p.x.abs() <= 0.6 && p.y.abs() <= 1.0), "no point, lit or dark, leaves the box");
}

#[test]
fn case_8_dwell_guard_sees_the_compressed_line() {
    // A short line swept to and fro: wide enough to be safe as drawn, squeezed
    // under the dwell radius by a quad of area 0.06 with bow and flat field.
    let half = 0.06f32.sqrt() / 2.0;
    let small = Keystone { tl: [-half, half], tr: [half, half], br: [half, -half], bl: [-half, -half] };
    let line: Vec<_> = (0..1000)
        .map(|i| {
            let t = (i % 100) as f32 / 50.0;
            white(-0.04 + 0.08 * if t < 1.0 { t } else { 2.0 - t }, 0.0)
        })
        .collect();
    let guarded = SafetyConfig { dwell_guard_enabled: true, ..open() };
    assert!(run(&guarded, &line).iter().all(is_lit), "as drawn the line is not a dwell");
    let cfg = SafetyConfig { keystone: Some(small), bow_x: -0.2, bow_y: 0.2, flat_field_half_angle_deg: 25.0, ..guarded };
    let max = (cfg.dwell_max_ms / 1000.0 * PPS as f32).ceil() as usize;
    let out = run(&cfg, &line);
    let lit = out.iter().take_while(|p| is_lit(p)).count();
    assert!(lit <= max, "{lit} lit points before the guard, limit {max}");
    assert!(out[lit..].iter().all(|p| !is_lit(p)), "and it stays dark");
}

#[test]
fn case_9_timing_shift_cannot_leak_into_the_mask() {
    let m = mask(0.2, 0.5, 0.2, 0.5);
    let cfg = SafetyConfig {
        keep_out_masks: vec![m.clone()],
        keystone: Some(quad()),
        bow_x: -0.25,
        bow_y: 0.25,
        flat_field_half_angle_deg: 30.0,
        path_timing: PathTiming { blanking_shift: 4, ..PathTiming::default() },
        dwell_guard_enabled: true,
        ..open()
    };
    // Dashes, so the shift has dark points to move light onto.
    let mut rnd = random(0xBEEF_CAFE);
    let mut pts: Vec<_> = (0..3000)
        .map(|i| {
            let p = white(rnd(-1.0, 1.0), rnd(-1.0, 1.0));
            if i % 7 < 3 { LaserPoint::blanked(p.x, p.y) } else { p }
        })
        .collect();
    let hold = pts.len();
    pts.extend((0..600).map(|_| white(-0.5, -0.5)));
    let shared = lit_shared(cfg.clone());
    let mut filter = SafetyFilter::new(shared);
    let mut out = pts.clone();
    for chunk in out.chunks_mut(128) {
        filter.apply(chunk, PPS);
    }
    assert!(out.iter().filter(|p| is_lit(p)).count() > 500);
    assert_eq!(light_in_mask(&out, &m), None);
    let max = (cfg.dwell_max_ms / 1000.0 * PPS as f32).ceil() as usize;
    let held = out[hold..].iter().filter(|p| is_lit(p)).count();
    assert!(held > 0 && held <= max, "{held} lit on one spot after the shift, limit {max}");
}

/// A straight side becomes a curve only through its sample points. Between two
/// of them the beam still runs straight, and that straight way is what the
/// keep-out check tests, so a long step cannot cut a mask corner unseen.
#[test]
fn long_steps_cannot_cut_a_mask_corner() {
    // As drawn, this line passes above the mask. Corrected, its ends drop and
    // the straight way between them clips the top of the mask; the ideal curve
    // (0, 0.8) would still clear it.
    let m = mask(-0.2, 0.2, 0.4, 0.7);
    let ends = [white(-1.0, 0.8), white(1.0, 0.8)];
    let plain = SafetyConfig { keep_out_masks: vec![m.clone()], ..open() };
    assert!(is_lit(&run(&plain, &ends)[1]), "clear of the mask as drawn");
    let bowed = SafetyConfig { bow_y: -0.25, ..plain.clone() };
    assert_eq!(bow_warp(0.0, -0.25, 0.0, 0.8), (0.0, 0.8));
    let out = run(&bowed, &ends);
    assert!((out[1].y - 0.6).abs() < 1e-6 && !is_lit(&out[1]), "the long step is dark");
    // In small steps the line follows the curve, clears the mask and stays lit.
    let fine: Vec<_> = (0..=200).map(|i| white(i as f32 / 100.0 - 1.0, 0.8)).collect();
    let out = run(&bowed, &fine);
    assert!(out.iter().all(is_lit));
    assert_eq!(light_in_mask(&out, &m), None);

    // Random long steps under random corrections, with and without a shift.
    let mut rnd = random(0x0BAD_F00D);
    let (mut lit, mut dark) = (0, 0);
    for case in 0..300 {
        let (x, y) = (rnd(-0.7, 0.4), rnd(-0.7, 0.4));
        let m = mask(x, x + rnd(0.05, 0.5), y, y + rnd(0.05, 0.5));
        let cfg = SafetyConfig {
            keep_out_masks: vec![m.clone()],
            bow_x: rnd(-0.25, 0.25),
            bow_y: rnd(-0.25, 0.25),
            flat_field_half_angle_deg: rnd(0.0, 35.0),
            keystone: (case % 2 == 0).then(quad),
            rotation_deg: rnd(-180.0, 180.0),
            scale_x: rnd(0.5, 1.5),
            path_timing: PathTiming { blanking_shift: if case % 3 == 0 { 4 } else { 0 }, ..PathTiming::default() },
            ..open()
        };
        let pts: Vec<_> = (0..60).map(|_| white(rnd(-1.0, 1.0), rnd(-1.0, 1.0))).collect();
        let out = run(&cfg, &pts);
        assert_eq!(light_in_mask(&out, &m), None, "case {case}: {cfg:?}");
        lit += out.iter().filter(|p| is_lit(p)).count();
        dark += out.iter().filter(|p| !is_lit(p)).count();
    }
    assert!(lit > 1000 && dark > 1000, "{lit} lit, {dark} dark");
}

/// Bow, keystone and flat field together: no point leaves the field, and the
/// picture is not folded over itself at any setting in range.
#[test]
fn corrected_points_stay_in_the_field_and_never_fold() {
    let mut rnd = random(0x5EED_1234);
    for case in 0..200 {
        let edge = |v: f32, hi: f32| if case % 4 == 0 { hi * v.signum() } else { v };
        let cfg = SafetyConfig {
            bow_x: edge(rnd(-0.25, 0.25), 0.25),
            bow_y: edge(rnd(-0.25, 0.25), 0.25),
            flat_field_half_angle_deg: rnd(0.0, 35.0),
            keystone: (case % 2 == 0).then(quad),
            ..open()
        };
        // Twice the field: an oversized picture must not fold back in either.
        let wide = SafetyConfig { scale_x: 1.5, scale_y: 1.5, offset_x: 0.8, offset_y: -0.8, ..cfg.clone() };
        let grid: Vec<_> = (0..=20).flat_map(|i| (0..=20).map(move |j| white(i as f32 / 10.0 - 1.0, j as f32 / 10.0 - 1.0))).collect();
        for c in [&cfg, &wide] {
            assert!(run(c, &grid).iter().all(|p| p.x.abs() <= 1.0 && p.y.abs() <= 1.0));
        }
        // Each small square of the picture keeps its handedness. Shrunk a
        // little, so the edge of the field itself does not flatten it.
        let small = SafetyConfig { scale_x: 0.79, scale_y: 0.79, ..cfg.clone() };
        let out = run(&small, &grid);
        for i in 0..20 {
            for j in 0..20 {
                let (a, b, c) = (&out[i * 21 + j], &out[(i + 1) * 21 + j], &out[i * 21 + j + 1]);
                let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
                assert!(area > 1e-5, "case {case} folds at {i} {j}: {area}");
            }
        }
    }
}

/// The settings can be changed while lit, like the keystone: the next chunk
/// follows, the output stays on, and the masked area stays dark throughout,
/// the step from the old shape to the new one included.
#[test]
fn changing_the_correction_while_lit_keeps_the_mask_dark() {
    let m = mask(0.2, 0.5, 0.2, 0.5);
    let shared = lit_shared(SafetyConfig { keep_out_masks: vec![m.clone()], ..open() });
    let mut filter = SafetyFilter::new(shared.clone());
    let chunk: Vec<_> = (0..125).map(|i| { let a = i as f32 / 125.0 * std::f32::consts::TAU; white(0.45 + 0.4 * a.cos(), 0.45 + 0.4 * a.sin()) }).collect();
    let mut all = Vec::new();
    for step in 0..50 {
        let t = step as f32 / 49.0;
        let cfg = SafetyConfig { bow_x: 0.5 * t - 0.25, bow_y: 0.25 - 0.5 * t, flat_field_half_angle_deg: 35.0 * t, ..shared.config() };
        shared.set_config(cfg);
        assert!(shared.is_laser_on());
        let mut out = chunk.clone();
        filter.apply(&mut out, PPS);
        assert!(out.iter().any(is_lit));
        all.extend(out);
    }
    assert_eq!(light_in_mask(&all, &m), None);
}
