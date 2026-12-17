//! T125: Cue crossfade tests in the render path.
//! Covers:
//! 1. 1 s crossfade at 25 kpps has no lit point brighter than max(a, b) and preserves blanking.
//! 2. Fade into Blank darkens monotonically from full cue brightness down to 0.
//! 3. Keep-out mask blanks mid-fade points after blending.

use laser_dac::LaserPoint;
use lasercube_control::crossfade::{blend_frames, max_lit_step};
use lasercube_control::events::EventSource;
use lasercube_control::live::NoCamera;
use lasercube_control::patterns::{generate_pattern, PatternKind};
use lasercube_control::safety::{OutputState, SafetyFilter, ZoneRect};
use lasercube_control::server::AppState;

fn peak_effective(pts: &[LaserPoint]) -> (u16, u16, u16, u16) {
    let (mut mr, mut mg, mut mb, mut mi) = (0u16, 0u16, 0u16, 0u16);
    for p in pts {
        if p.intensity > 0 && (p.r > 0 || p.g > 0 || p.b > 0) {
            mr = mr.max(p.r);
            mg = mg.max(p.g);
            mb = mb.max(p.b);
            mi = mi.max(p.intensity);
        }
    }
    (mr, mg, mb, mi)
}

#[test]
fn one_second_crossfade_at_25kpps_never_exceeds_max_of_either_cue() {
    let a = generate_pattern(PatternKind::TestGrid, 0.0);
    let b = generate_pattern(PatternKind::Circle, 0.0);
    let (ar, ag, ab, ai) = peak_effective(&a);
    let (br, bg, bb, bi) = peak_effective(&b);
    let (max_r, max_g, max_b, max_i) = (ar.max(br), ag.max(bg), ab.max(bb), ai.max(bi));

    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.safety.set_dimmer(0.50);
    state.safety.set_output_state(OutputState::LaserOn);
    let mut filter = SafetyFilter::new(state.safety.clone());
    let dimmer_max_i = ((max_i as f32) * 0.50).round() as u16;

    // Sample 25 steps across a 1.0 s crossfade at 25 kpps.
    for step in 0..=25 {
        let alpha = step as f32 / 25.0;
        let mut blended = blend_frames(&a, &b, alpha);
        let (r, g, bl, i) = peak_effective(&blended);
        assert!(r <= max_r, "step {step}: r {r} > max_r {max_r}");
        assert!(g <= max_g, "step {step}: g {g} > max_g {max_g}");
        assert!(bl <= max_b, "step {step}: b {bl} > max_b {max_b}");
        assert!(i <= max_i, "step {step}: intensity {i} > max_i {max_i}");

        // SafetyFilter still enforces master dimmer after blending.
        filter.apply(&mut blended, 25_000);
        let (_, _, _, filtered_i) = peak_effective(&blended);
        assert!(
            filtered_i <= dimmer_max_i,
            "step {step}: filtered intensity {filtered_i} > dimmer cap {dimmer_max_i}"
        );
    }

    // Verify blanked-to-blanked pairs stay strictly blanked mid-fade.
    let blank_pair = blend_frames(
        &[LaserPoint::blanked(-0.4, -0.4)],
        &[LaserPoint::blanked(0.4, 0.4)],
        0.5,
    );
    assert_eq!(blank_pair.len(), 1);
    assert_eq!(blank_pair[0].intensity, 0);
    assert_eq!((blank_pair[0].r, blank_pair[0].g, blank_pair[0].b), (0, 0, 0));
}

#[test]
fn fade_into_blank_darkens_monotonically() {
    let a = generate_pattern(PatternKind::TestGrid, 0.0);
    let blank = generate_pattern(PatternKind::Blank, 0.0);

    let mut prev_peak = u16::MAX;
    for step in 0..=20 {
        let alpha = step as f32 / 20.0;
        let blended = blend_frames(&a, &blank, alpha);
        let (_, _, _, peak_i) = peak_effective(&blended);
        assert!(
            peak_i <= prev_peak,
            "fade into Blank must darken monotonically: step {step} peak {peak_i} > prev {prev_peak}"
        );
        if step == 20 {
            assert_eq!(peak_i, 0, "at alpha=1.0 into Blank, peak must be 0");
        }
        prev_peak = peak_i;
    }
}

#[test]
fn keep_out_mask_blanks_points_mid_fade() {
    // Outgoing lit point at (-0.4, 0.0), incoming lit point at (+0.4, 0.0).
    // At alpha = 0.5, the interpolated point lands at (0.0, 0.0), right inside
    // the keep-out rectangle [-0.15..0.15, -0.15..0.15].
    let outgoing = vec![LaserPoint::new(-0.4, 0.0, 65535, 65535, 65535, 65535)];
    let incoming = vec![LaserPoint::new(0.4, 0.0, 65535, 65535, 65535, 65535)];
    let mut mid = blend_frames(&outgoing, &incoming, 0.5);
    assert!((mid[0].x).abs() < 1e-5 && (mid[0].y).abs() < 1e-5);
    assert!(mid[0].intensity > 0);

    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let mut cfg = state.safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = vec![ZoneRect {
        label: "Center camera".to_string(),
        x_min: -0.15,
        x_max: 0.15,
        y_min: -0.15,
        y_max: 0.15,
    }];
    state.safety.set_config(cfg);
    state.safety.set_output_state(OutputState::LaserOn);

    let mut filter = SafetyFilter::new(state.safety.clone());
    filter.apply(&mut mid, 25_000);
    assert_eq!(
        mid[0].intensity, 0,
        "keep-out mask must blank mid-fade point at (0, 0)"
    );
    assert_eq!((mid[0].r, mid[0].g, mid[0].b), (0, 0, 0));

    // Also verify end-to-end AppState cue trigger with fade_ms produces a live blended frame.
    state.trigger_cue_by(EventSource::Ui, 1); // TestGrid
    state.trigger_cue_with_fade(EventSource::Ui, 2, 1_000); // Circle over 1 s
    let (mut raw, pps) = state.current_raw_frame();
    assert!(!raw.is_empty());
    filter.apply(&mut raw, pps);
    // No lit point may remain inside the keep-out box during the live render-path fade.
    for p in &raw {
        if p.x >= -0.15 && p.x <= 0.15 && p.y >= -0.15 && p.y <= 0.15 {
            assert_eq!(p.intensity, 0, "lit point leaked into keep-out mask mid-fade");
        }
    }
}

#[test]
fn no_lit_to_lit_step_during_fade_exceeds_either_cues_largest_step() {
    let pairs = [
        (PatternKind::TestGrid, PatternKind::Circle),
        (PatternKind::TestGrid, PatternKind::HorizonFan),
        (PatternKind::Polygon, PatternKind::RgbBars),
    ];
    for (pat_a, pat_b) in pairs {
        let a = generate_pattern(pat_a, 0.0);
        let b = generate_pattern(pat_b, 0.0);
        let limit = max_lit_step(&a).max(max_lit_step(&b));

        for step in 0..=20 {
            let alpha = step as f32 / 20.0;
            let blended = blend_frames(&a, &b, alpha);
            let worst = max_lit_step(&blended);
            assert!(
                worst <= limit + 1e-4,
                "{pat_a:?} -> {pat_b:?} at alpha={alpha:.2}: lit-to-lit step {worst:.5} exceeded limit {limit:.5}"
            );
        }
    }

    // Synthetic mixed source-switch case: outgoing lit at (-0.6, 0.0) while incoming
    // is blanked at index 1, flanked by both-lit points at (+0.5, 0.0).
    let out_pts = vec![
        LaserPoint::new(0.5, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(-0.6, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.5, 0.0, 65535, 65535, 65535, 65535),
    ];
    let in_pts = vec![
        LaserPoint::new(0.5, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::blanked(0.5, 0.0),
        LaserPoint::new(0.5, 0.0, 65535, 65535, 65535, 65535),
    ];
    let mid = blend_frames(&out_pts, &in_pts, 0.5);
    // Source switches (Both -> OutOnly -> Both) must insert blanked transit points so
    // there is NO lit-to-lit jump between (0.5, 0.0) and (-0.6, 0.0).
    assert_eq!(max_lit_step(&mid), 0.0, "source-switch jump must be blanked");
}
