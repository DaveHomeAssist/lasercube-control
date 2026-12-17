//! T128: Segment-aware keep-out blanking tests in `SafetyFilter`.
//! Covers:
//! 1. A lit segment between two points outside a keep-out square is blanked across it.
//! 2. Segments that only touch the outside edge or corner stay lit.
//! 3. 25 kpps frame build with 8 keep-out zones stays well inside the 16 ms budget.

use laser_dac::LaserPoint;
use lasercube_control::patterns::{generate_pattern, PatternKind};
use lasercube_control::safety::{
    insert_keepout_transits, OutputState, SafetyFilter, SharedSafety, ZoneRect,
};
use std::time::{Duration, Instant};

fn center_keepout() -> ZoneRect {
    ZoneRect {
        label: "Camera lens".to_string(),
        x_min: -0.15,
        x_max: 0.15,
        y_min: -0.15,
        y_max: 0.15,
    }
}

#[test]
fn crossing_lit_segment_is_blanked_across_keepout_square() {
    let safety = SharedSafety::default();
    let mut cfg = safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = vec![center_keepout()];
    safety.set_config(cfg);
    safety.set_output_state(OutputState::LaserOn);

    // Two lit points BOTH outside [-0.15..0.15]^2, but the straight line between
    // them crosses straight through the center of the keep-out square.
    let mut pts = vec![
        LaserPoint::new(-0.40, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
    ];
    let mut filter = SafetyFilter::new(safety.clone());
    filter.apply(&mut pts, 25_000);

    assert!(pts[0].intensity > 0, "start point outside keep-out stays lit");
    assert_eq!(
        pts[1].intensity, 0,
        "end point of crossing segment must be blanked so beam does not sweep across keep-out"
    );
    assert_eq!((pts[1].r, pts[1].g, pts[1].b), (0, 0, 0));
    assert!(safety.telemetry().keep_out_blanked_points >= 1);

    // Also verify insert_keepout_transits inserts blanked transit points around the crossing.
    let raw = vec![
        LaserPoint::new(-0.40, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
    ];
    let with_transits = insert_keepout_transits(raw, &[center_keepout()]);
    assert!(with_transits.len() > 2, "must insert blanked transit points");
    assert_eq!(with_transits[1].intensity, 0);
    assert_eq!(with_transits[2].intensity, 0);
}

#[test]
fn segments_touching_outside_stay_lit() {
    let safety = SharedSafety::default();
    let mut cfg = safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = vec![center_keepout()];
    safety.set_config(cfg);
    safety.set_output_state(OutputState::LaserOn);

    // Segment running just outside the top edge (y = 0.20) + diagonal grazing outside corner.
    let mut pts = vec![
        LaserPoint::new(-0.40, 0.20, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.40, 0.20, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.20, 0.40, 65535, 65535, 65535, 65535),
    ];
    let mut filter = SafetyFilter::new(safety.clone());
    filter.apply(&mut pts, 25_000);

    for (i, p) in pts.iter().enumerate() {
        assert!(p.intensity > 0, "point {i} outside keep-out must stay lit");
    }
    assert_eq!(safety.telemetry().keep_out_blanked_points, 0);
}

#[test]
fn keepout_segment_check_stays_well_within_25kpps_frame_budget() {
    let safety = SharedSafety::default();
    let mut cfg = safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = (0..8)
        .map(|i| {
            let x = -0.5 + i as f32 * 0.12;
            ZoneRect {
                label: format!("Mask {i}"),
                x_min: x,
                x_max: x + 0.05,
                y_min: -0.10,
                y_max: 0.10,
            }
        })
        .collect();
    safety.set_config(cfg);
    safety.set_output_state(OutputState::LaserOn);

    let mut filter = SafetyFilter::new(safety);
    let template = generate_pattern(PatternKind::TestGrid, 0.0);

    let t0 = Instant::now();
    for _ in 0..20 {
        let mut frame = template.clone();
        filter.apply(&mut frame, 25_000);
    }
    let avg = t0.elapsed() / 20;
    assert!(
        avg < Duration::from_millis(4),
        "25 kpps frame filter with 8 keep-out masks took {:?} (budget 16 ms)",
        avg
    );
}

#[test]
fn blank_to_lit_jump_across_keepout_is_blanked() {
    let safety = SharedSafety::default();
    let mut cfg = safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = vec![center_keepout()];
    safety.set_config(cfg);
    safety.set_output_state(OutputState::LaserOn);

    // Galvos start blanked on the left (-0.4, 0.0), then turn lit on the right
    // (+0.4, 0.0) without dwelling blanked at (+0.4, 0.0) first: the beam would
    // sweep lit across the keep-out square, so point 1 MUST be blanked.
    let mut pts = vec![
        LaserPoint::blanked(-0.40, 0.0),
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
    ];
    let mut filter = SafetyFilter::new(safety.clone());
    filter.apply(&mut pts, 25_000);
    assert_eq!(
        pts[1].intensity, 0,
        "blank-to-lit jump across keep-out must be blanked"
    );
    assert_eq!((pts[1].r, pts[1].g, pts[1].b), (0, 0, 0));

    // When the galvos properly transit blanked to (+0.4, 0.0) first and then light up
    // at (+0.4, 0.0), the lit point is NOT crossing the zone and stays lit.
    let mut settled = vec![
        LaserPoint::blanked(-0.40, 0.0),
        LaserPoint::blanked(0.40, 0.0),
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
    ];
    let mut filter2 = SafetyFilter::new(safety);
    filter2.apply(&mut settled, 25_000);
    assert!(
        settled[2].intensity > 0,
        "lit point after settled blank transit to target stays lit"
    );
}

#[test]
fn two_crossings_in_a_row_both_blanked() {
    let safety = SharedSafety::default();
    let mut cfg = safety.config();
    cfg.brightness_cap = 0.50;
    cfg.keep_out_masks = vec![center_keepout()];
    safety.set_config(cfg);
    safety.set_output_state(OutputState::LaserOn);

    // Lit right -> lit left -> lit right across center keep-out square.
    // Point 0 (right) stays lit; BOTH point 1 (right->left) and point 2 (left->right)
    // must be blanked because the galvo position stays at (-0.4, 0.0) after blanking point 1.
    let mut pts = vec![
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(-0.40, 0.0, 65535, 65535, 65535, 65535),
        LaserPoint::new(0.40, 0.0, 65535, 65535, 65535, 65535),
    ];
    let mut filter = SafetyFilter::new(safety.clone());
    filter.apply(&mut pts, 25_000);

    assert!(pts[0].intensity > 0, "initial lit point outside keep-out stays lit");
    assert_eq!(pts[1].intensity, 0, "first crossing (right -> left) must be blanked");
    assert_eq!(pts[2].intensity, 0, "second crossing (left -> right) must ALSO be blanked");
    assert_eq!(safety.telemetry().keep_out_blanked_points, 2);
}
