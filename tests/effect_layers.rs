//! T131: v2.0 per-cue effect layers in the render path.
//! Covers:
//! 1. Every layer alone, a combination stack and a full 8-layer stack at
//!    25 kpps build (frame + SafetyFilter) inside `FRAME_BUILD_BUDGET` and stay
//!    at or above the flicker floor, for every built-in cue (and mid-fade).
//! 2. No channel or intensity above the base cue's frame; colour cycle only
//!    uses the frame's own colours and never brightens a point.
//! 3. Blanked points stay blanked.
//! 4. Keep-out still blanks (points and crossing segments) after effects.
//! 5. Mirror inserts blanked transits: no lit-to-lit step longer than the base
//!    pattern's largest step, the frame wrap included.
//! 6. An old `.lcc` without layers loads, plays byte-identical frames, and a
//!    show with layers round-trips.

use laser_dac::LaserPoint;
use lasercube_control::crossfade::max_lit_step;
use lasercube_control::effects::{
    apply_effects, EffectLayer, MirrorAxis, MAX_EFFECT_LAYERS, MAX_EFFECT_POINTS, TRANSIT_POINTS,
};
use lasercube_control::events::EventSource;
use lasercube_control::live::NoCamera;
use lasercube_control::patterns::{generate_pattern, PatternKind};
use lasercube_control::safety::{is_lit, OutputState, SafetyConfig, SafetyFilter, ZoneRect};
use lasercube_control::server::{frame_rate_hz, AppState, FLICKER_WARN_HZ, FRAME_BUILD_BUDGET};
use lasercube_control::showfile::ShowFile;
use std::sync::Arc;
use std::time::{Duration, Instant};

const PATTERNS: [PatternKind; 9] = [
    PatternKind::TestGrid,
    PatternKind::Circle,
    PatternKind::HorizonFan,
    PatternKind::Tunnel,
    PatternKind::LiquidSheet,
    PatternKind::Polygon,
    PatternKind::RgbBars,
    PatternKind::VectorText,
    PatternKind::IldaTest,
];

/// Engine times (s) to sample, including a long-running clock.
const TIMES: [f64; 7] = [0.0, 0.37, 1.1, 2.9, 7.3, 31.7, 100_000.123];

fn single_layers() -> Vec<(&'static str, EffectLayer)> {
    vec![
        ("rotate", EffectLayer::Rotate { speed: 0.7 }),
        ("scale", EffectLayer::Scale { min: 0.4, max: 1.2, speed: 0.9 }),
        ("mirror x", EffectLayer::Mirror { axis: MirrorAxis::X }),
        ("mirror y", EffectLayer::Mirror { axis: MirrorAxis::Y }),
        ("mirror xy", EffectLayer::Mirror { axis: MirrorAxis::Xy }),
        ("wave", EffectLayer::Wave { amplitude: 0.1, frequency: 3.0, speed: 1.3 }),
        ("colour cycle", EffectLayer::ColourCycle { speed: 0.8 }),
    ]
}

fn combo_stack() -> Vec<EffectLayer> {
    vec![
        EffectLayer::Rotate { speed: 0.3 },
        EffectLayer::Scale { min: 0.5, max: 1.0, speed: 0.6 },
        EffectLayer::Wave { amplitude: 0.06, frequency: 2.5, speed: 0.7 },
        EffectLayer::Mirror { axis: MirrorAxis::X },
        EffectLayer::ColourCycle { speed: 1.1 },
    ]
}

/// Eight layers, two mirrors: the heaviest stack a cue may carry.
fn full_stack() -> Vec<EffectLayer> {
    let s = vec![
        EffectLayer::Mirror { axis: MirrorAxis::Y },
        EffectLayer::Rotate { speed: -1.7 },
        EffectLayer::Wave { amplitude: 0.25, frequency: 8.0, speed: 10.0 },
        EffectLayer::Mirror { axis: MirrorAxis::X },
        EffectLayer::Scale { min: 0.25, max: 1.25, speed: 10.0 },
        EffectLayer::ColourCycle { speed: -10.0 },
        EffectLayer::Rotate { speed: 10.0 },
        EffectLayer::ColourCycle { speed: 3.3 },
    ];
    assert_eq!(s.len(), MAX_EFFECT_LAYERS);
    s
}

fn all_configs() -> Vec<(String, Vec<EffectLayer>)> {
    let mut v: Vec<(String, Vec<EffectLayer>)> = single_layers()
        .into_iter()
        .map(|(n, l)| (n.to_string(), vec![l]))
        .collect();
    v.push(("combo".into(), combo_stack()));
    v.push(("full 8-layer".into(), full_stack()));
    v
}

fn engine() -> Arc<AppState> {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.safety.set_output_state(OutputState::LaserOn);
    state
}

fn cue_ids(state: &AppState) -> Vec<usize> {
    state.inner.lock().unwrap().cues.iter().map(|c| c.id).collect()
}

fn peaks(pts: &[LaserPoint]) -> [u16; 4] {
    let mut m = [0u16; 4];
    for p in pts.iter().filter(|p| is_lit(p)) {
        m[0] = m[0].max(p.r);
        m[1] = m[1].max(p.g);
        m[2] = m[2].max(p.b);
        m[3] = m[3].max(p.intensity);
    }
    m
}

fn max_channel(p: &LaserPoint) -> u16 {
    p.r.max(p.g).max(p.b)
}

/// r + g + b: the point's total optical power, before the intensity scale.
fn channel_sum(p: &LaserPoint) -> u32 {
    p.r as u32 + p.g as u32 + p.b as u32
}

/// Largest distance the galvo travels into a lit point (from the previous
/// point, lit or blanked; the frame wrap counts too). Stricter than
/// `max_lit_step`: a blanked point far away followed by a lit one is a lit line.
fn max_lit_arrival(pts: &[LaserPoint]) -> f32 {
    let n = pts.len();
    (0..n)
        .filter(|&i| is_lit(&pts[i]) && n > 1)
        .map(|i| {
            let prev = &pts[(i + n - 1) % n];
            (pts[i].x - prev.x).hypot(pts[i].y - prev.y)
        })
        .fold(0.0, f32::max)
}

#[test]
fn every_layer_and_stack_builds_inside_the_frame_budget_at_25kpps() {
    // Frame build + SafetyFilter, best of 15 runs per cue (as the T45 server
    // test), so a busy CI box does not fail it; a real regression is slow every run.
    let state = engine();
    let ids = cue_ids(&state);
    let mut worst = (Duration::ZERO, String::new());
    for (name, stack) in all_configs() {
        for &id in &ids {
            state.set_cue_effects(EventSource::Ui, id, stack.clone()).unwrap();
            state.trigger_cue_by(EventSource::Ui, id);
            let mut best = Duration::MAX;
            let mut points = 0;
            for _ in 0..15 {
                let t0 = Instant::now();
                let (mut raw, pps) = state.current_raw_frame();
                SafetyFilter::new(state.safety.clone()).apply(&mut raw, pps);
                best = best.min(t0.elapsed());
                assert_eq!(pps, 25_000);
                points = raw.len();
            }
            assert!(best <= FRAME_BUILD_BUDGET, "{name} on cue {id} took {best:?} (> {FRAME_BUILD_BUDGET:?})");
            assert!(points <= MAX_EFFECT_POINTS, "{name} on cue {id}: {points} points");
            assert!(
                frame_rate_hz(25_000, points) >= FLICKER_WARN_HZ,
                "{name} on cue {id}: {points} points flickers at 25 kpps"
            );
            if best > worst.0 {
                worst = (best, format!("{name} on cue {id} ({points} pts)"));
            }
        }
    }
    // Mid-fade between two cues that both carry the full stack.
    state.set_cue_effects(EventSource::Ui, 1, full_stack()).unwrap();
    state.set_cue_effects(EventSource::Ui, 4, combo_stack()).unwrap();
    state.trigger_cue_by(EventSource::Ui, 1);
    state.trigger_cue_with_fade(EventSource::Ui, 4, 10_000);
    let mut best = Duration::MAX;
    for _ in 0..15 {
        let t0 = Instant::now();
        let (mut raw, pps) = state.current_raw_frame();
        SafetyFilter::new(state.safety.clone()).apply(&mut raw, pps);
        best = best.min(t0.elapsed());
    }
    assert!(state.inner.lock().unwrap().crossfade.is_some(), "fade still running");
    assert!(best <= FRAME_BUILD_BUDGET, "mid-fade with layers took {best:?}");
    eprintln!("effect layers: slowest {} at {} us; mid-fade {} us", worst.1, worst.0.as_micros(), best.as_micros());
}

#[test]
fn no_channel_or_intensity_above_the_base_cue() {
    for kind in PATTERNS {
        for phase in [0.0_f32, 0.3, 0.77] {
            let base = generate_pattern(kind, phase);
            let base_peak = peaks(&base);
            let palette: Vec<(u16, u16, u16)> = base.iter().filter(|p| is_lit(p)).map(|p| (p.r, p.g, p.b)).collect();
            for (name, stack) in all_configs() {
                for t in TIMES {
                    let out = apply_effects(base.clone(), &stack, t);
                    let peak = peaks(&out);
                    for ch in 0..4 {
                        assert!(
                            peak[ch] <= base_peak[ch],
                            "{kind:?} {name} t={t}: channel {ch} peak {} > base {}",
                            peak[ch],
                            base_peak[ch]
                        );
                    }
                    // Every lit colour is one of the cue's own colours, or one
                    // scaled down uniformly (same hue, never up) to fit a dimmer
                    // point. Two colour-cycle layers scale twice, so allow a few
                    // units of integer rounding per channel.
                    for p in out.iter().filter(|p| is_lit(p)) {
                        let m = max_channel(p) as i64;
                        let own = palette.iter().any(|&(r, g, b)| {
                            let pm = r.max(g).max(b) as i64;
                            pm >= m
                                && [(p.r, r), (p.g, g), (p.b, b)]
                                    .iter()
                                    .all(|&(o, c)| (o as i64 * pm - c as i64 * m).abs() <= 3 * pm)
                        });
                        assert!(own, "{kind:?} {name} t={t}: colour {:?} is not the cue's own", (p.r, p.g, p.b));
                    }
                    // Per point: never brighter than the point it came from.
                    let n = base.len();
                    let source = |i: usize| -> Option<&LaserPoint> {
                        if out.len() == n {
                            Some(&base[i])
                        } else if out.len() == 2 * n + 2 * TRANSIT_POINTS {
                            match i {
                                i if i < n => Some(&base[i]),
                                i if (n + TRANSIT_POINTS..2 * n + TRANSIT_POINTS).contains(&i) => {
                                    Some(&base[i - n - TRANSIT_POINTS])
                                }
                                _ => None,
                            }
                        } else {
                            None
                        }
                    };
                    if out.len() == n || out.len() == 2 * n + 2 * TRANSIT_POINTS {
                        for (i, p) in out.iter().enumerate().filter(|(_, p)| is_lit(p)) {
                            let src = source(i).unwrap_or_else(|| panic!("{kind:?} {name}: lit transit point {i}"));
                            assert!(is_lit(src), "{kind:?} {name}: point {i} lit from a blanked source");
                            assert!(max_channel(p) <= max_channel(src), "{kind:?} {name} t={t}: point {i} brighter");
                            assert!(
                                channel_sum(p) <= channel_sum(src),
                                "{kind:?} {name} t={t}: point {i} total power {} > its own {}",
                                channel_sum(p),
                                channel_sum(src)
                            );
                            assert!(p.intensity <= src.intensity, "{kind:?} {name} t={t}: point {i} intensity up");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn colour_cycle_really_cycles_and_dims_never_brightens() {
    // The test grid has white, green, blue, red, cyan and yellow sides: over a
    // cycle some red point must take another colour, and no point may come out
    // with a brighter channel than its own brightest one, or with more total
    // power (r + g + b) than it had.
    let base = generate_pattern(PatternKind::TestGrid, 0.0);
    let layer = [EffectLayer::ColourCycle { speed: 1.0 }];
    let mut changed = false;
    for step in 0..24 {
        let out = apply_effects(base.clone(), &layer, step as f64 / 24.0);
        assert_eq!(out.len(), base.len());
        for (a, b) in base.iter().zip(&out) {
            assert_eq!((a.x, a.y, a.intensity), (b.x, b.y, b.intensity));
            if is_lit(a) {
                assert!(max_channel(b) <= max_channel(a), "{a:?} -> {b:?}");
                assert!(channel_sum(b) <= channel_sum(a), "total power up: {a:?} -> {b:?}");
                changed |= (a.r, a.g, a.b) != (b.r, b.g, b.b);
            } else {
                assert_eq!(a, b);
            }
        }
    }
    assert!(changed, "colour cycle never changed a colour");

    // Palette order white, green, blue, red, cyan, yellow: halfway round, the
    // red side takes white, dimmed to the red's own total (a third each).
    let out = apply_effects(base.clone(), &layer, 0.55);
    let mut reds = 0;
    for (a, b) in base.iter().zip(&out) {
        if is_lit(a) && (a.r, a.g, a.b) == (65535, 0, 0) {
            assert_eq!((b.r, b.g, b.b), (21845, 21845, 21845), "red -> white must be dimmed");
            assert!(channel_sum(b) <= 65535);
            reds += 1;
        }
    }
    assert!(reds > 0);

    // The same in 8-bit terms: (255, 0, 0) taking (255, 255, 255) comes out
    // (85, 85, 85), total 255, not 765.
    let frame = vec![
        LaserPoint::new(-0.2, 0.0, 255, 0, 0, 65535),
        LaserPoint::new(0.2, 0.0, 255, 255, 255, 65535),
    ];
    let out = apply_effects(frame.clone(), &[EffectLayer::ColourCycle { speed: 1.0 }], 0.5);
    assert_eq!((out[0].r, out[0].g, out[0].b), (85, 85, 85));
    assert!(channel_sum(&out[0]) <= 255);
    assert_eq!((out[1].r, out[1].g, out[1].b), (255, 0, 0), "white -> red is already dimmer");
}

#[test]
fn blanked_points_stay_blanked() {
    for kind in PATTERNS {
        let base = generate_pattern(kind, 0.4);
        let base_lit = base.iter().filter(|p| is_lit(p)).count();
        for (name, stack) in all_configs() {
            for t in TIMES {
                let out = apply_effects(base.clone(), &stack, t);
                let lit = out.iter().filter(|p| is_lit(p)).count();
                if out.len() == base.len() {
                    for (i, (a, b)) in base.iter().zip(&out).enumerate() {
                        assert_eq!(is_lit(a), is_lit(b), "{kind:?} {name} t={t}: point {i} changed lit state");
                        if !is_lit(a) {
                            assert_eq!((a.r, a.g, a.b, a.intensity), (b.r, b.g, b.b, b.intensity));
                        }
                    }
                } else {
                    // Mirrored copies: exactly one or more whole copies of the
                    // lit points, never a new one.
                    assert_eq!(lit % base_lit, 0, "{kind:?} {name}: {lit} lit vs base {base_lit}");
                    assert!(lit > base_lit);
                }
                for p in &out {
                    assert!((-1.0..=1.0).contains(&p.x) && (-1.0..=1.0).contains(&p.y), "{kind:?} {name}: off field");
                }
            }
        }
    }
    // Points that are dark either way (no intensity, or no colour) stay dark
    // through the heaviest stack, raw fields untouched.
    let odd = vec![
        LaserPoint::new(0.1, 0.1, 65535, 0, 0, 0),
        LaserPoint::new(0.2, 0.1, 0, 0, 0, 65535),
        LaserPoint::new(0.3, 0.1, 65535, 65535, 0, 65535),
        LaserPoint::new(0.4, 0.1, 0, 65535, 65535, 65535),
    ];
    for t in TIMES {
        let out = apply_effects(odd.clone(), &full_stack(), t);
        // Both mirrors fit here: 4 copies of the 2 lit points, nothing more.
        assert_eq!(out.iter().filter(|p| is_lit(p)).count(), 8);
        let dark: Vec<_> = out.iter().filter(|p| !is_lit(p) && (p.intensity > 0 || p.r > 0)).map(|p| (p.r, p.g, p.b, p.intensity)).collect();
        assert_eq!(dark.len(), 8, "4 copies of the 2 dark points");
        assert!(dark.iter().all(|&f| f == (65535, 0, 0, 0) || f == (0, 0, 0, 65535)), "{dark:?}");
    }
}

#[test]
fn keep_out_still_blanks_after_effects() {
    let keep_out = ZoneRect {
        label: "Centre camera".into(),
        x_min: -0.15,
        x_max: 0.15,
        y_min: -0.15,
        y_max: 0.15,
    };
    let state = engine();
    let mut cfg = state.safety.config();
    cfg.brightness_cap = 0.5;
    cfg.keep_out_masks = vec![keep_out.clone()];
    state.safety.set_config(cfg);
    state.safety.set_output_state(OutputState::LaserOn);
    // The test grid's centre cross runs through the mask at every rotation.
    state.set_cue_effects(EventSource::Ui, 1, combo_stack()).unwrap();
    state.set_cue_effects(EventSource::Ui, 2, vec![EffectLayer::Rotate { speed: 2.0 }, EffectLayer::Mirror { axis: MirrorAxis::Xy }]).unwrap();
    state.trigger_cue_by(EventSource::Ui, 1);

    let check = |raw: &[LaserPoint], what: &str| {
        for (i, p) in raw.iter().enumerate().filter(|(_, p)| is_lit(p)) {
            assert!(!keep_out.contains(p.x, p.y), "{what}: lit point {i} at ({}, {}) inside keep-out", p.x, p.y);
            if i > 0 {
                let q = &raw[i - 1];
                assert!(
                    !keep_out.segment_crosses_interior(q.x, q.y, p.x, p.y),
                    "{what}: lit segment {} -> {i} sweeps through keep-out",
                    i - 1
                );
            }
        }
    };
    let mut filter = SafetyFilter::new(state.safety.clone());
    for frame in 0..12 {
        let (mut raw, pps) = state.current_raw_frame();
        let lit_in_mask_before = raw.iter().filter(|p| is_lit(p) && keep_out.contains(p.x, p.y)).count();
        assert!(lit_in_mask_before > 0, "frame {frame}: effects frame should cross the mask");
        filter.apply(&mut raw, pps);
        check(&raw, &format!("cue 1 frame {frame}"));
        std::thread::sleep(Duration::from_millis(7));
    }
    assert!(state.safety.telemetry().keep_out_blanked_points > 0);

    // Mid-fade between two cues that both carry layers.
    state.trigger_cue_with_fade(EventSource::Ui, 2, 10_000);
    for frame in 0..6 {
        let (mut raw, pps) = state.current_raw_frame();
        filter.apply(&mut raw, pps);
        check(&raw, &format!("fade frame {frame}"));
        std::thread::sleep(Duration::from_millis(7));
    }
}

#[test]
fn mirror_inserts_blanked_transits_between_the_halves() {
    let axes = [MirrorAxis::X, MirrorAxis::Y, MirrorAxis::Xy];
    for kind in PATTERNS {
        for phase in [0.0_f32, 0.45] {
            let raw = generate_pattern(kind, phase);
            for t in [0.0, 0.8, 3.3] {
                // Rotation first is isometric, so the base it mirrors keeps its steps.
                for pre in [vec![], vec![EffectLayer::Rotate { speed: 0.4 }]] {
                    let base = apply_effects(raw.clone(), &pre, t);
                    let limit = max_lit_step(&base);
                    let arrival = max_lit_arrival(&base);
                    for axis in axes {
                        let mut stack = pre.clone();
                        stack.push(EffectLayer::Mirror { axis });
                        let out = apply_effects(raw.clone(), &stack, t);
                        let n = base.len();
                        assert_eq!(out.len(), 2 * n + 2 * TRANSIT_POINTS, "{kind:?} {axis:?}");
                        assert!(
                            max_lit_step(&out) <= limit + 1e-4,
                            "{kind:?} {axis:?} t={t}: lit-to-lit step {} > base {limit}",
                            max_lit_step(&out)
                        );
                        assert!(
                            max_lit_arrival(&out) <= arrival + 1e-4,
                            "{kind:?} {axis:?} t={t}: lit arrival {} > base {arrival}",
                            max_lit_arrival(&out)
                        );
                        let transits = out[n..n + TRANSIT_POINTS].iter().chain(&out[2 * n + TRANSIT_POINTS..]);
                        for p in transits {
                            assert_eq!((p.r, p.g, p.b, p.intensity), (0, 0, 0, 0), "{kind:?} {axis:?}: transit lit");
                        }
                    }
                }
            }
        }
    }

    // A single lit stroke on the right: mirrored without transits it would
    // draw a lit line across the middle of the field; with them it never does.
    let stroke: Vec<LaserPoint> = (0..=30)
        .map(|i| LaserPoint::new(0.2 + 0.02 * i as f32, 0.1, 0, 65535, 0, 65535))
        .collect();
    let limit = max_lit_step(&stroke);
    let mut naive = stroke.clone();
    naive.extend(stroke.iter().map(|p| LaserPoint { x: -p.x, ..*p }));
    assert!(max_lit_step(&naive) > 0.5, "the naive mirror really does jump");
    let out = apply_effects(stroke.clone(), &[EffectLayer::Mirror { axis: MirrorAxis::X }], 0.0);
    assert!(max_lit_step(&out) <= limit + 1e-5, "{} > {limit}", max_lit_step(&out));
    assert!(max_lit_arrival(&out) <= limit + 1e-5, "{} > {limit}", max_lit_arrival(&out));
    assert!(out.iter().any(|p| !is_lit(p) && p.x < 0.0), "blanked travel to the mirrored half");

    // A mirror that would push the frame past the point cap is skipped, not decimated.
    let big: Vec<LaserPoint> = (0..700)
        .map(|i| LaserPoint::new(-0.5 + i as f32 / 700.0, 0.0, 65535, 0, 0, 65535))
        .collect();
    let out = apply_effects(big.clone(), &[EffectLayer::Mirror { axis: MirrorAxis::Y }], 0.0);
    assert_eq!(out, big);
}

#[test]
fn old_lcc_without_layers_loads_and_plays_unchanged() {
    // A show file as saved before T131: cues have no `effects` key.
    let safety = serde_json::to_value(SafetyConfig::default()).unwrap();
    let old = serde_json::json!({
        "format": "lasercube-show",
        "version": 1,
        "name": "Before effect layers",
        "saved_utc": "2026-12-01 20:00:00Z",
        "cues": [
            { "id": 1, "label": "Test Grid", "pattern": "test_grid", "color": "#58a6ff" },
            { "id": 2, "label": "RGB Circle", "pattern": "circle", "color": "#3fb950" },
            { "id": 7, "label": "RGB Bars", "pattern": "rgb_bars", "color": "#f85149" }
        ],
        "active_cue": 7,
        "pps": 25000,
        "safety": safety
    });
    let show = ShowFile::parse(&serde_json::to_vec(&old).unwrap()).expect("old show loads");
    assert!(show.cues.iter().all(|c| c.effects.is_empty()));
    let state = engine();
    state.load_show(EventSource::Ui, show).unwrap();
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    let (frame, _) = state.current_raw_frame();
    assert_eq!(frame, generate_pattern(PatternKind::RgbBars, 0.0), "no layers = the frame as before");
    // Saving it again writes no `effects` keys: an old build reads it unchanged.
    let saved = serde_json::to_string(&state.export_show("again", "t")).unwrap();
    assert!(!saved.contains("effects"), "{saved}");

    // A show with layers round-trips, and plays the same frame after loading.
    let a = engine();
    let stack = vec![EffectLayer::Mirror { axis: MirrorAxis::X }, EffectLayer::Scale { min: 0.7, max: 0.7, speed: 0.0 }];
    a.set_cue_effects(EventSource::Ui, 1, stack.clone()).unwrap();
    a.trigger_cue_by(EventSource::Ui, 1);
    let file = serde_json::to_vec_pretty(&a.export_show("fx", "t")).unwrap();
    let b = engine();
    b.load_show(EventSource::Ui, ShowFile::parse(&file).unwrap()).unwrap();
    assert_eq!(b.inner.lock().unwrap().cues[0].effects.iter().map(|u| u.layer).collect::<Vec<_>>(), stack);
    assert_eq!(a.current_raw_frame().0, b.current_raw_frame().0);
    assert_ne!(b.current_raw_frame().0, generate_pattern(PatternKind::TestGrid, 0.0));

    // Too many layers on one cue refuses the file whole.
    let mut v: serde_json::Value = serde_json::from_slice(&file).unwrap();
    v["cues"][0]["effects"] = serde_json::json!(vec![serde_json::json!({ "kind": "rotate" }); MAX_EFFECT_LAYERS + 1]);
    let err = ShowFile::parse(&serde_json::to_vec(&v).unwrap()).unwrap_err();
    assert!(err.contains("cue 1"), "{err}");
}
