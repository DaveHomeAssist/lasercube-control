//! T113: Tests for v1.5 audio-to-scene modulation through the T46 seam
//! (rotation speed, scale pulse, and cue advance on beat; geometry and timing
//! only, never brightness up).

use laser_dac::LaserPoint;
use lasercube_control::audio::{apply_audio_snapshot, AudioAnalyzer};
use lasercube_control::live::NoCamera;
use lasercube_control::modulation::{
    apply_scene_geometry, AudioSceneConfig, AudioSceneModulation, ModulationSource,
    SceneModulation,
};
use lasercube_control::safety::{OutputState, SafetyFilter};
use lasercube_control::server::AppState;
use std::f32::consts::TAU;

#[test]
fn silence_leaves_scene_static() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let mod_src = AudioSceneModulation::new(state.audio.clone(), AudioSceneConfig::default());

    let mut analyzer = AudioAnalyzer::new(48_000);
    let silence = vec![0.0_f32; 48_000 * 3];
    let snap = analyzer.push_interleaved(&silence, 1);
    apply_audio_snapshot(&state, &snap);

    let sm1 = mod_src.scene(1_000);
    let sm2 = mod_src.scene(2_000);
    assert_eq!(sm1, SceneModulation::NEUTRAL);
    assert_eq!(sm2, SceneModulation::NEUTRAL);
    assert!(!mod_src.take_cue_advance());

    let orig = vec![
        LaserPoint::new(0.25, -0.15, 65535, 32768, 0, 65535),
        LaserPoint::new(-0.30, 0.20, 0, 65535, 65535, 40000),
    ];
    let mut after = orig.clone();
    apply_scene_geometry(&mut after, sm2);
    assert_eq!(after, orig);
}

#[test]
fn clicks_at_140_bpm_advance_cues_on_beat_in_simulator() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    *state.modulation.lock().unwrap() = Box::new(AudioSceneModulation::new(
        state.audio.clone(),
        AudioSceneConfig::default(),
    ));
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);

    let sr = 48_000;
    let mut analyzer = AudioAnalyzer::new(sr);
    let total_samples = (sr as f32 * 6.5) as usize;
    let mut buf = vec![0.0_f32; total_samples];
    let beat_samples = (sr as f32 * 60.0 / 140.0) as usize;
    let burst_len = (sr as f32 * 0.012) as usize;
    let mut pos = sr as usize / 4;
    while pos + burst_len < total_samples {
        for i in 0..burst_len {
            let env = 1.0 - (i as f32 / burst_len as f32);
            let t = i as f32 / sr as f32;
            buf[pos + i] =
                env * (0.6 * (TAU * 90.0 * t).sin() + 0.4 * (TAU * 1_200.0 * t).sin());
        }
        pos += beat_samples;
    }

    let mut cue_changes = 0usize;
    let mut prev_cue = state.inner.lock().unwrap().active_cue;
    // Feed in 1024-sample chunks and tick the feeder so each beat advances the cue.
    for chunk in buf.chunks(1024) {
        let snap = analyzer.push_interleaved(chunk, 1);
        apply_audio_snapshot(&state, &snap);
        state.feeder_tick();
        let cur = state.inner.lock().unwrap().active_cue;
        if cur != prev_cue {
            cue_changes += 1;
            prev_cue = cur;
        }
    }

    assert!(
        cue_changes >= 8,
        "expected 140 BPM clicks over 6.5 s to advance cues repeatedly, got {cue_changes}"
    );
    // Modulation never arms the laser.
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}

#[test]
fn audio_scene_modulation_never_raises_brightness() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.safety.set_dimmer(0.20);
    state.safety.set_output_state(OutputState::LaserOn);

    let mod_src = AudioSceneModulation::new(state.audio.clone(), AudioSceneConfig::default());
    let sr = 48_000;
    let mut analyzer = AudioAnalyzer::new(sr);
    let loud: Vec<f32> = (0..sr / 2)
        .map(|i| {
            let t = i as f32 / sr as f32;
            0.7 * (TAU * 80.0 * t).sin() + 0.3 * (TAU * 1_500.0 * t).sin()
        })
        .collect();
    let snap = analyzer.push_interleaved(&loud, 1);
    apply_audio_snapshot(&state, &snap);

    let _ = mod_src.scene(1_000);
    let sm = mod_src.scene(1_200);
    assert!(sm.scale_pulse > 1.0, "sub-bass should pulse scale: {sm:?}");
    assert!(sm.rotation_rad > 0.0, "mid/high should rotate scene: {sm:?}");

    let mut pts = vec![LaserPoint::new(0.2, 0.1, 65535, 32768, 16384, 50000)];
    let (r0, g0, b0, i0) = (pts[0].r, pts[0].g, pts[0].b, pts[0].intensity);
    apply_scene_geometry(&mut pts, sm);
    // Geometry modulation never touches colour or intensity.
    assert_eq!((pts[0].r, pts[0].g, pts[0].b, pts[0].intensity), (r0, g0, b0, i0));

    // After SafetyFilter, emitted peak never exceeds master dimmer (20%).
    let mut filter = SafetyFilter::new(state.safety.clone());
    filter.apply(&mut pts, 25_000);
    let max_allowed = (65535.0_f32 * 0.20).round() as u16;
    assert!(pts[0].intensity <= max_allowed);
}

#[test]
fn sixty_seconds_140_bpm_throttles_cue_logs_and_zero_stops_advances() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    *state.modulation.lock().unwrap() = Box::new(AudioSceneModulation::new(
        state.audio.clone(),
        AudioSceneConfig::default(),
    ));

    // Simulate 60 seconds at 140 BPM = 140 beats (~428.57 ms per beat).
    let beat_ms = 60_000.0 / 140.0;
    for beat in 0..140u64 {
        let now_ms = (beat as f64 * beat_ms) as u64;
        let cue_id = ((beat % 8) + 1) as usize;
        state.advance_audio_cue_at(cue_id, now_ms);
    }

    let events = state.events.lock().unwrap().since(0);
    let cue_events: Vec<_> = events.into_iter().filter(|e| e.kind == "cue").collect();
    assert!(
        cue_events.len() <= 7,
        "60 s at 140 BPM must log at most 7 cue events (1st + <=6 10s summaries), got {}",
        cue_events.len()
    );
    assert!(
        cue_events.iter().any(|e| e.message.starts_with("audio advanced ")),
        "expected 10 s summary event, got: {:?}",
        cue_events.iter().map(|e| &e.message).collect::<Vec<_>>()
    );

    // Setting cue_advance_every_beats = 0 stops all future beat cue advances.
    state.modulation.lock().unwrap().set_cue_advance_every_beats(0);
    assert_eq!(state.modulation.lock().unwrap().cue_advance_every_beats(), 0);
    let before_cue = state.inner.lock().unwrap().active_cue;

    let sr = 48_000u32;
    let mut analyzer = AudioAnalyzer::new(sr);
    let mut buf = vec![0.0_f32; sr as usize * 2];
    let beat_samples = (sr as f32 * 60.0 / 140.0) as usize;
    let burst_len = (sr as f32 * 0.012) as usize;
    let mut pos = sr as usize / 8;
    while pos + burst_len < buf.len() {
        for i in 0..burst_len {
            let env = 1.0 - (i as f32 / burst_len as f32);
            let t = i as f32 / sr as f32;
            buf[pos + i] = env * (0.6 * (TAU * 90.0 * t).sin() + 0.4 * (TAU * 1_200.0 * t).sin());
        }
        pos += beat_samples;
    }
    for chunk in buf.chunks(1024) {
        let snap = analyzer.push_interleaved(chunk, 1);
        apply_audio_snapshot(&state, &snap);
        state.feeder_tick();
    }
    assert_eq!(
        state.inner.lock().unwrap().active_cue,
        before_cue,
        "cue_advance_every_beats=0 must stop all audio cue advances"
    );
}
