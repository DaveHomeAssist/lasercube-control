//! T139: multi-point hot-spot guard in `SafetyFilter`.
//! Covers:
//! 1. Two-spot and three-spot alternation at 25 kpps get no more than the 10 ms
//!    dwell limit of light, with or without blanked jumps, at any chunk size.
//! 2. The beam lights again as soon as it moves on.
//! 3. Built-in patterns, a crossfade and an SVG clip frame at 25 kpps are never
//!    blanked over several seconds of chunks.
//! 4. A hatch-fill burn job at its planned speed stays lit; a stalled two-spot
//!    burn is still blanked once its allowance runs out.
//! 5. 25 kpps frame build with the guard stays well inside the frame budget.

use laser_dac::LaserPoint;
use lasercube_control::clip::{svg_show_frame, SVG_FRAME_POINTS};
use lasercube_control::crossfade::blend_frames;
use lasercube_control::patterns::{generate_pattern, PatternKind};
use lasercube_control::safety::{
    is_lit, OutputState, SafetyConfig, SafetyFilter, SharedSafety, BURN_STALL_FACTOR,
    HOTSPOT_BURN_SPAN,
};
use lasercube_control::svg_path::{burn_paths, planned_speed, resample_constant_velocity, Polyline};
use std::time::{Duration, Instant};

const PPS: u32 = 25_000;
/// The default 10 ms dwell limit at 25 kpps, in lit samples.
const LIMIT: usize = 250;

fn white(x: f32, y: f32) -> LaserPoint {
    LaserPoint::new(x, y, 65535, 65535, 65535, 65535)
}

fn live(cfg: SafetyConfig) -> SharedSafety {
    let shared = SharedSafety::new(cfg);
    shared.set_output_state(OutputState::LaserOn);
    shared
}

fn show() -> SharedSafety {
    live(SafetyConfig { brightness_cap: 1.0, ..SafetyConfig::default() })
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

/// `spots` visited in turn: `hold` lit samples on each, then `jump` blanked
/// samples moving to the next one, `n` samples in all.
fn alternation(spots: &[(f32, f32)], hold: usize, jump: usize, n: usize) -> Vec<LaserPoint> {
    let mut out = Vec::with_capacity(n);
    let mut k = 0;
    while out.len() < n {
        let (x, y) = spots[k % spots.len()];
        let (nx, ny) = spots[(k + 1) % spots.len()];
        out.extend((0..hold).map(|_| white(x, y)));
        out.extend((1..=jump).map(|j| {
            let t = j as f32 / jump as f32;
            LaserPoint::blanked(x + (nx - x) * t, y + (ny - y) * t)
        }));
        k += 1;
    }
    out.truncate(n);
    out
}

fn circle_frames(secs: f32) -> Vec<LaserPoint> {
    let n = (secs * PPS as f32) as usize;
    let mut out = Vec::with_capacity(n);
    let mut phase = 0.0f32;
    while out.len() < n {
        out.extend(generate_pattern(PatternKind::Circle, phase));
        phase += 0.02;
    }
    out.truncate(n);
    out
}

#[test]
fn two_and_three_spot_alternation_blank_within_the_dwell_limit() {
    // All spots are further apart than the 0.015 dwell radius, so the
    // single-anchor guard alone never blanks any of these.
    let cases: [(&str, Vec<(f32, f32)>); 4] = [
        ("two spots", vec![(-0.2, 0.1), (0.2, 0.1)]),
        ("two nearby spots", vec![(0.1, 0.1), (0.12, 0.1)]),
        ("three spots", vec![(0.0, 0.0), (0.03, 0.0), (0.015, 0.026)]),
        ("three spread spots", vec![(-0.3, -0.2), (0.3, -0.2), (0.0, 0.4)]),
    ];
    for (name, spots) in &cases {
        for (hold, jump) in [(1usize, 0usize), (3, 0), (1, 4), (5, 8)] {
            for chunk in [64usize, 500, 4096] {
                let input = alternation(spots, hold, jump, PPS as usize); // 1 s
                let shared = show();
                let mut filter = SafetyFilter::new(shared.clone());
                let out = run(&mut filter, &input, chunk, PPS);
                let lit = lit_count(&out);
                let what = format!("{name}, hold {hold}, jump {jump}, chunk {chunk}");
                assert_eq!(lit, LIMIT, "{what}: {lit} lit samples, dwell limit {LIMIT}");
                // The light that got through is the first 10 ms of it.
                let first_lit_in = input.iter().enumerate().filter(|(_, p)| is_lit(p)).nth(LIMIT).unwrap().0;
                assert_eq!(lit_count(&out[first_lit_in..]), 0, "{what}: lit after the limit");
                // Same operator counter as the dwell guard.
                assert_eq!(
                    shared.telemetry().dwell_blanked_points as usize,
                    lit_count(&input) - LIMIT,
                    "{what}"
                );
                // Only blanked, never moved.
                for (a, b) in input.iter().zip(&out) {
                    assert!((a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6, "{what}: point moved");
                }
            }
        }
    }
}

#[test]
fn the_beam_lights_again_as_soon_as_it_moves_on() {
    let shared = show();
    let mut filter = SafetyFilter::new(shared.clone());
    let stuck = alternation(&[(-0.2, 0.1), (0.2, 0.1)], 2, 3, 2_500); // 0.1 s
    let out = run(&mut filter, &stuck, 500, PPS);
    assert_eq!(lit_count(&out), LIMIT);

    // Moving content right after: every lit sample of it stays lit.
    let moving = circle_frames(0.1);
    let out = run(&mut filter, &moving, 500, PPS);
    assert_eq!(lit_count(&out), lit_count(&moving), "moving beam stayed blanked");

    // The same two spots again later start a fresh dwell allowance.
    let out = run(&mut filter, &stuck, 500, PPS);
    let lit = lit_count(&out);
    assert!((LIMIT - 5..=LIMIT).contains(&lit), "second visit: {lit} lit samples");
}

/// Lit output with the dwell guards on vs. off for the same input, plus the
/// dwell counter (zones and dimmer are the same in both).
fn lit_with_and_without_guards(frames: &[Vec<LaserPoint>]) -> (usize, usize, u64) {
    let on = show();
    let off = live(SafetyConfig { brightness_cap: 1.0, dwell_guard_enabled: false, ..SafetyConfig::default() });
    let (mut f_on, mut f_off) = (SafetyFilter::new(on.clone()), SafetyFilter::new(off));
    let (mut lit_on, mut lit_off) = (0, 0);
    for frame in frames {
        let mut a = frame.clone();
        let mut b = frame.clone();
        f_on.apply(&mut a, PPS);
        f_off.apply(&mut b, PPS);
        lit_on += lit_count(&a);
        lit_off += lit_count(&b);
    }
    (lit_on, lit_off, on.telemetry().dwell_blanked_points)
}

/// Frames of `make(phase)` covering `secs` of output at 25 kpps.
fn frames_for(secs: f32, mut make: impl FnMut(f32) -> Vec<LaserPoint>) -> Vec<Vec<LaserPoint>> {
    let (mut total, mut phase, mut frames) = (0usize, 0.0f32, Vec::new());
    while total < (secs * PPS as f32) as usize {
        let f = make(phase);
        total += f.len();
        frames.push(f);
        phase += 0.02;
    }
    frames
}

#[test]
fn normal_patterns_at_25kpps_are_never_blanked() {
    for kind in [
        PatternKind::TestGrid,
        PatternKind::Circle,
        PatternKind::VectorText,
        PatternKind::IldaTest,
        PatternKind::Polygon,
        PatternKind::Tunnel,
        PatternKind::LiquidSheet,
        PatternKind::HorizonFan,
        PatternKind::RgbBars,
    ] {
        let frames = frames_for(4.0, |phase| generate_pattern(kind, phase));
        let (lit_on, lit_off, blanked) = lit_with_and_without_guards(&frames);
        assert!(lit_off > 50_000, "{kind:?}: test must draw lit output ({lit_off})");
        assert_eq!(lit_on, lit_off, "{kind:?}: the dwell guards blanked {} samples", lit_off - lit_on);
        assert_eq!(blanked, 0, "{kind:?}");
    }

    // A 2 s crossfade from the test grid to the circle and back.
    let frames = frames_for(2.0, |phase| {
        let alpha = (phase * 25.0).sin() * 0.5 + 0.5;
        blend_frames(&generate_pattern(PatternKind::TestGrid, 0.0), &generate_pattern(PatternKind::Circle, phase), alpha)
    });
    let (lit_on, lit_off, blanked) = lit_with_and_without_guards(&frames);
    assert_eq!((lit_on, blanked), (lit_off, 0), "crossfade was blanked");

    // An SVG clip frame (star and small text-sized box, corner dwells).
    let star: Vec<(f32, f32)> = (0..=10)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / 10.0;
            let r = if i % 2 == 0 { 0.4 } else { 0.15 };
            (r * a.sin(), r * a.cos())
        })
        .collect();
    let svg = svg_show_frame(
        &[
            Polyline { points: star, color: (65535, 0, 0) },
            Polyline { points: vec![(0.3, -0.3), (0.36, -0.3), (0.36, -0.22), (0.3, -0.22), (0.3, -0.3)], color: (0, 65535, 0) },
        ],
        SVG_FRAME_POINTS,
    );
    let frames = frames_for(2.0, |_| svg.clone());
    let (lit_on, lit_off, blanked) = lit_with_and_without_guards(&frames);
    assert_eq!((lit_on, blanked), (lit_off, 0), "SVG clip frame was blanked");
}

/// The planned burn job and the stall-guard speed the server sets for it.
fn burn_job(shapes: &[Polyline], spacing: f32, angle: f32, speed: f32) -> (Vec<LaserPoint>, f32) {
    let paths = burn_paths(shapes, spacing, angle);
    (resample_constant_velocity(&paths, PPS, speed, true), planned_speed(speed, PPS))
}

fn burn_shapes() -> Vec<Polyline> {
    let rect = |x0: f32, y0: f32, w: f32, h: f32| Polyline {
        points: vec![(x0, y0), (x0 + w, y0), (x0 + w, y0 + h), (x0, y0 + h), (x0, y0)],
        color: (0, 0, 65535),
    };
    let hexagon = Polyline {
        points: (0..=6)
            .map(|i| {
                let a = std::f32::consts::TAU * i as f32 / 6.0;
                (0.05 + 0.025 * a.cos(), -0.01 + 0.025 * a.sin())
            })
            .collect(),
        color: (0, 0, 65535),
    };
    // Corners turn by 90 degrees or less: the single-anchor stall guard
    // already blanks part of a sharper corner at the floor speed.
    vec![rect(-0.05, -0.03, 0.06, 0.04), hexagon]
}

#[test]
fn hatch_fill_burn_at_planned_speed_is_not_blanked() {
    // 0.2 mm is about 0.0033 units at a 25 cm burn distance; 0.002 is the
    // finest spacing the planner accepts.
    for (spacing, angle) in [(0.0033f32, 0.0f32), (0.0033, 45.0), (0.002, 90.0), (0.01, 30.0)] {
        for speed in [0.15f32, 1.0] {
            let (job, v) = burn_job(&burn_shapes(), spacing, angle, speed);
            let shared = show();
            let mut filter = SafetyFilter::new(shared.clone());
            // Two passes with a cooldown between, as the server runs them:
            // burn motion is set only while the job is Running.
            let mut lit_in = 0;
            let mut lit_out = 0;
            for _pass in 0..2 {
                shared.set_burn_motion(Some(v));
                let out = run(&mut filter, &job, 1_024, PPS);
                lit_in += lit_count(&job);
                lit_out += lit_count(&out);
                shared.set_burn_motion(None);
                let cooldown = vec![LaserPoint::blanked(0.0, 0.0); PPS as usize / 2];
                run(&mut filter, &cooldown, 1_024, PPS);
            }
            assert_eq!(
                lit_out, lit_in,
                "spacing {spacing} angle {angle} speed {speed}: {} planned samples blanked",
                lit_in - lit_out
            );
            assert_eq!(shared.telemetry().dwell_blanked_points, 0);
        }
    }
}

#[test]
fn stalled_two_spot_burn_is_blanked_after_its_allowance() {
    // Two zero-length paths: the planner alternates between two dots with
    // blanked jumps, which the stall guard's reset-on-blank never catches.
    let dots = [
        Polyline { points: vec![(0.0, 0.0), (0.0, 0.0)], color: (0, 0, 65535) },
        Polyline { points: vec![(0.05, 0.0), (0.05, 0.0)], color: (0, 0, 65535) },
    ];
    let (frame, v) = burn_job(&dots, 0.0, 0.0, 0.15);
    let input: Vec<LaserPoint> = frame.iter().cycle().take(2 * PPS as usize).cloned().collect(); // 2 s
    let shared = show();
    shared.set_burn_motion(Some(v));
    let mut filter = SafetyFilter::new(shared.clone());
    let out = run(&mut filter, &input, 1_024, PPS);
    let cfg = SafetyConfig::default();
    let hot_ms = cfg.dwell_max_ms.max(BURN_STALL_FACTOR * HOTSPOT_BURN_SPAN / v * 1000.0);
    let allowance = ((hot_ms / 1000.0) * PPS as f32).ceil() as usize;
    assert!(lit_count(&input) > allowance, "the stall must outlast the allowance");
    assert_eq!(lit_count(&out), allowance, "a stalled two-dot burn gets its allowance, then dark");
}

#[test]
fn hotspot_guard_stays_well_within_25kpps_frame_budget() {
    let shared = show();
    let mut filter = SafetyFilter::new(shared);
    let template = generate_pattern(PatternKind::TestGrid, 0.0);
    let t0 = Instant::now();
    for _ in 0..20 {
        let mut frame = template.clone();
        filter.apply(&mut frame, PPS);
    }
    let avg = t0.elapsed() / 20;
    assert!(avg < Duration::from_millis(4), "25 kpps TestGrid frame took {avg:?} (budget 16 ms)");

    // Worst case for the new guard: one second of a tripped two-spot
    // alternation plus moving frames, in 500-point (50 fps) frames.
    let mut second = alternation(&[(-0.2, 0.1), (0.2, 0.1)], 1, 0, 12_500);
    second.extend(circle_frames(0.5));
    let t0 = Instant::now();
    let frames = second.chunks(500).count() as u32;
    run(&mut filter, &second, 500, PPS);
    let avg = t0.elapsed() / frames;
    assert!(avg < Duration::from_millis(4), "25 kpps 500-point frame took {avg:?} (budget 16 ms)");
}
