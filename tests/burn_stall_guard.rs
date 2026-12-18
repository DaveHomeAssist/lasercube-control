//! T142: Burn stall guard tells planned slow corner / narrow-outline motion
//! from a real stall without weakening stall or hot-spot detection.

use laser_dac::LaserPoint;
use lasercube_control::burn::BURN_SPEED_MIN;
use lasercube_control::safety::{
    is_lit, OutputState, PathTiming, SafetyConfig, SafetyFilter, SharedSafety, BURN_STALL_FACTOR,
    HOTSPOT_BURN_SPAN,
};
use lasercube_control::svg_path::{burn_pps, planned_speed, resample_constant_velocity, Polyline};

const SHOW_PPS: u32 = 25_000;

fn white(x: f32, y: f32) -> LaserPoint {
    LaserPoint::new(x, y, 65535, 65535, 65535, 65535)
}

fn live(cfg: SafetyConfig) -> SharedSafety {
    let shared = SharedSafety::new(cfg);
    shared.set_output_state(OutputState::LaserOn);
    shared
}

fn lit_count(pts: &[LaserPoint]) -> usize {
    pts.iter().filter(|p| is_lit(p)).count()
}

fn run(filter: &mut SafetyFilter, pts: &[LaserPoint], chunk: usize, pps: u32) -> Vec<LaserPoint> {
    let mut out = Vec::with_capacity(pts.len());
    for c in pts.chunks(chunk) {
        let mut c = c.to_vec();
        filter.apply(&mut c, pps);
        out.extend(c);
    }
    out
}

fn run_two_passes(shapes: &[Polyline], speed: f32, pps: u32, cfg: SafetyConfig) -> (usize, usize, u64) {
    let job = resample_constant_velocity(shapes, pps, speed, true);
    let v = planned_speed(speed, pps);
    let shared = live(cfg);
    let mut filter = SafetyFilter::new(shared.clone());
    let mut lit_in = 0;
    let mut lit_out = 0;
    // Cooldown long enough to exceed the hot-spot burn window, matching real
    // multi-pass jobs (at least 0.5 s at 25 kpps, 3.5 s at 2 kpps).
    let cooldown_secs = (BURN_STALL_FACTOR * HOTSPOT_BURN_SPAN / v + 0.5).max(0.5);
    let cooldown = vec![LaserPoint::blanked(0.0, 0.0); (cooldown_secs * pps as f32).ceil() as usize];
    for _pass in 0..2 {
        shared.set_burn_motion(Some(v));
        let out = run(&mut filter, &job, 1_024, pps);
        lit_in += lit_count(&job);
        lit_out += lit_count(&out);
        shared.set_burn_motion(None);
        run(&mut filter, &cooldown, 1_024, pps);
    }
    (lit_in, lit_out, shared.telemetry().dwell_blanked_points)
}

fn base_cfg() -> SafetyConfig {
    SafetyConfig {
        brightness_cap: 1.0,
        ..SafetyConfig::default()
    }
}

#[test]
fn triangle_burn_keeps_every_outline_sample_at_floor_speeds() {
    // Isosceles triangle with ~63.4 degree base angles (height = base).
    let tri_63 = Polyline {
        points: vec![(-0.10, -0.05), (0.10, -0.05), (0.0, 0.15), (-0.10, -0.05)],
        color: (0, 0, 65535),
    };
    // Acute ~28 degree tip triangle.
    let tri_acute = Polyline {
        points: vec![(-0.05, -0.10), (0.05, -0.10), (0.0, 0.10), (-0.05, -0.10)],
        color: (0, 0, 65535),
    };
    for (name, shape) in [("63-deg triangle", tri_63), ("acute triangle", tri_acute)] {
        for (speed, pps) in [
            (BURN_SPEED_MIN, burn_pps(BURN_SPEED_MIN, SHOW_PPS)),
            (0.15, burn_pps(0.15, SHOW_PPS)),
            (0.25, SHOW_PPS),
        ] {
            let (lit_in, lit_out, blanked) =
                run_two_passes(std::slice::from_ref(&shape), speed, pps, base_cfg());
            assert_eq!(
                lit_out, lit_in,
                "{name} at speed={speed} pps={pps}: dropped {} of {lit_in} samples",
                lit_in - lit_out
            );
            assert_eq!(blanked, 0, "{name} at speed={speed} pps={pps}");
        }
    }
}

#[test]
fn star_burn_keeps_every_outline_sample_at_floor_speeds() {
    let star_pts: Vec<(f32, f32)> = (0..=10)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 10.0;
            let r = if i % 2 == 0 { 0.12 } else { 0.045 };
            (r * a.sin(), r * a.cos())
        })
        .collect();
    let star = Polyline {
        points: star_pts,
        color: (0, 0, 65535),
    };
    for (speed, pps) in [
        (BURN_SPEED_MIN, burn_pps(BURN_SPEED_MIN, SHOW_PPS)),
        (0.15, burn_pps(0.15, SHOW_PPS)),
        (0.25, SHOW_PPS),
    ] {
        let (lit_in, lit_out, blanked) =
            run_two_passes(std::slice::from_ref(&star), speed, pps, base_cfg());
        assert_eq!(
            lit_out, lit_in,
            "star at speed={speed} pps={pps}: dropped {} of {lit_in} samples",
            lit_in - lit_out
        );
        assert_eq!(blanked, 0, "star at speed={speed} pps={pps}");
    }
}

#[test]
fn narrow_outline_burns_keep_every_sample_at_floor_speeds() {
    let rect = |w: f32, h: f32| Polyline {
        points: vec![
            (-w / 2.0, -h / 2.0),
            (w / 2.0, -h / 2.0),
            (w / 2.0, h / 2.0),
            (-w / 2.0, h / 2.0),
            (-w / 2.0, -h / 2.0),
        ],
        color: (0, 0, 65535),
    };
    for (name, w, h) in [
        ("0.008x0.06 bar", 0.008f32, 0.06f32),
        ("0.010x0.04 bar", 0.010, 0.04),
        ("0.006x0.05 bar", 0.006, 0.05),
        ("0.010x0.010 box", 0.010, 0.010),
    ] {
        let shape = rect(w, h);
        for (speed, pps) in [
            (BURN_SPEED_MIN, burn_pps(BURN_SPEED_MIN, SHOW_PPS)),
            (0.25, SHOW_PPS),
        ] {
            let (lit_in, lit_out, blanked) =
                run_two_passes(std::slice::from_ref(&shape), speed, pps, base_cfg());
            assert_eq!(
                lit_out, lit_in,
                "{name} at speed={speed} pps={pps}: dropped {} of {lit_in} samples",
                lit_in - lit_out
            );
            assert_eq!(blanked, 0, "{name} at speed={speed} pps={pps}");
        }
    }
}

#[test]
fn sharp_corner_burn_keeps_every_sample_with_path_timing_shift() {
    let tri = Polyline {
        points: vec![(-0.10, -0.05), (0.10, -0.05), (0.0, 0.15), (-0.10, -0.05)],
        color: (0, 0, 65535),
    };
    let cfg = SafetyConfig {
        brightness_cap: 1.0,
        path_timing: PathTiming {
            blanking_shift: 4,
            ..PathTiming::default()
        },
        ..SafetyConfig::default()
    };
    let (lit_in, lit_out, blanked) = run_two_passes(&[tri], 0.25, SHOW_PPS, cfg);
    // PathTiming delays light by 4 samples per pass into the cooldown chunk (2 passes -> 8),
    // and the post-shift dwell guard must not blank any outline samples.
    assert_eq!(blanked, 0, "post-shift dwell guard blanked {blanked} samples");
    assert_eq!(lit_out, lit_in - 8);
}

#[test]
fn stalled_and_jittering_burns_are_still_blanked_within_current_limit() {
    let cfg = base_cfg();

    // 1. Parked beam at floor speed (0.02 @ 2 kpps) and 0.25 @ 25 kpps.
    for (speed, pps) in [
        (BURN_SPEED_MIN, burn_pps(BURN_SPEED_MIN, SHOW_PPS)),
        (0.25, SHOW_PPS),
    ] {
        let shared = live(cfg.clone());
        shared.set_burn_motion(Some(speed));
        let mut filter = SafetyFilter::new(shared.clone());
        let expected_limit =
            ((BURN_STALL_FACTOR * cfg.dwell_radius / speed) * pps as f32).ceil() as usize;
        let input: Vec<LaserPoint> = (0..expected_limit + 2_000).map(|_| white(0.1, 0.1)).collect();
        let out = run(&mut filter, &input, 1_024, pps);
        assert_eq!(lit_count(&out), expected_limit, "parked beam at speed={speed}");
        assert!(out[expected_limit..].iter().all(|p| !is_lit(p)));
    }

    // 2. Micro-jitter inside one HotSpotGuard cell (amplitude 0.004 <= 0.005):
    //    even though raw arc length is large, it never leaves the cell so it
    //    must still blank at the exact single-anchor limit.
    {
        let speed = 0.25;
        let shared = live(cfg.clone());
        shared.set_burn_motion(Some(speed));
        let mut filter = SafetyFilter::new(shared.clone());
        let expected_limit =
            ((BURN_STALL_FACTOR * cfg.dwell_radius / speed) * SHOW_PPS as f32).ceil() as usize;
        let mut input = Vec::with_capacity(expected_limit + 2_000);
        for i in 0..(expected_limit + 2_000) {
            // Triangle wave oscillating 0.0 -> 0.004 -> 0.0 at speed 0.25 u/s.
            let phase = (i as f32 * (speed / SHOW_PPS as f32)) % 0.008;
            let x = if phase <= 0.004 { phase } else { 0.008 - phase };
            input.push(white(x, 0.0));
        }
        let out = run(&mut filter, &input, 1_024, SHOW_PPS);
        assert_eq!(lit_count(&out), expected_limit, "micro-jitter inside one cell must blank at dwell limit");
        assert!(out[expected_limit..].iter().all(|p| !is_lit(p)));
    }

    // 3. Back-and-forth sweep larger than one HotSpotGuard cell (0.0 <-> 0.008):
    //    HotSpotGuard catches the repeated cell visits within its burn window.
    {
        let speed = 0.25;
        let shared = live(cfg.clone());
        shared.set_burn_motion(Some(speed));
        let mut filter = SafetyFilter::new(shared.clone());
        let hot_limit =
            ((BURN_STALL_FACTOR * HOTSPOT_BURN_SPAN / speed) * SHOW_PPS as f32).ceil() as usize;
        let mut input = Vec::with_capacity(hot_limit + 3_000);
        for i in 0..(hot_limit + 3_000) {
            let phase = (i as f32 * (speed / SHOW_PPS as f32)) % 0.016;
            let x = if phase <= 0.008 { phase } else { 0.016 - phase };
            input.push(white(x, 0.0));
        }
        let out = run(&mut filter, &input, 1_024, SHOW_PPS);
        assert!(
            lit_count(&out) <= hot_limit,
            "oscillating sweep got {} lit samples, expected <= {hot_limit}",
            lit_count(&out)
        );
        assert!(out[hot_limit..].iter().all(|p| !is_lit(p)));
    }
}
