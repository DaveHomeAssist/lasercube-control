//! T112: Tests for `/api/state.inputs` unified DMX, MIDI, and audio telemetry block.

use lasercube_control::audio::{apply_audio_snapshot, AudioAnalyzer};
use lasercube_control::dmx::{apply_dmx_actions, DmxAction};
use lasercube_control::live::NoCamera;
use lasercube_control::midi::{
    apply_midi_actions, MidiAction, MidiControlMode, MidiMapping, MidiMsgKind, MidiTarget,
};
use lasercube_control::server::AppState;
use std::f32::consts::TAU;

#[test]
fn inputs_defaults_all_off_and_gain_one() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let inputs = state.inputs_snapshot();

    assert!(!inputs.dmx.enabled);
    assert_eq!(inputs.dmx.source, None);
    assert_eq!(inputs.dmx.signal_age_ms, None);
    assert_eq!(inputs.dmx.gain, 1.0);
    assert_eq!(inputs.dmx.last_loss_event, None);

    assert!(!inputs.midi.enabled);
    assert_eq!(inputs.midi.source, None);
    assert_eq!(inputs.midi.signal_age_ms, None);
    assert_eq!(inputs.midi.gain, 1.0);
    assert_eq!(inputs.midi.mapping_count, 0);
    assert_eq!(inputs.midi.last_loss_event, None);

    assert!(!inputs.audio.enabled);
    assert_eq!(inputs.audio.source, None);
    assert_eq!(inputs.audio.signal_age_ms, None);
    assert_eq!(inputs.audio.gain, 1.0);
    assert_eq!(inputs.audio.bpm, None);
    assert_eq!(inputs.audio.onsets, 0);
    assert_eq!(inputs.audio.last_loss_event, None);

    // JSON serialization check for T114 UI contract.
    let v = serde_json::to_value(&inputs).unwrap();
    assert_eq!(v["dmx"]["enabled"], false);
    assert_eq!(v["dmx"]["gain"], 1.0);
    assert_eq!(v["midi"]["enabled"], false);
    assert_eq!(v["midi"]["gain"], 1.0);
    assert_eq!(v["audio"]["enabled"], false);
    assert_eq!(v["audio"]["gain"], 1.0);
}

#[test]
fn inputs_updates_from_synthetic_dmx_midi_and_audio() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));

    // Synthetic DMX signal + loss event.
    {
        let mut inp = state.inputs.lock().unwrap();
        inp.dmx_enabled = true;
        inp.dmx_source = Some("Artnet u0 a1".to_string());
        inp.dmx.last_packet_at_ms = Some(lasercube_control::live::now_ms());
    }
    apply_dmx_actions(&state, &[DmxAction::SetGain(0.5), DmxAction::SelectCue(2)]);
    let snap1 = state.inputs_snapshot();
    assert!(snap1.dmx.enabled);
    assert_eq!(snap1.dmx.source.as_deref(), Some("Artnet u0 a1"));
    assert!(snap1.dmx.signal_age_ms.is_some());
    assert!((snap1.dmx.gain - 0.5).abs() < 1e-6);

    apply_dmx_actions(
        &state,
        &[DmxAction::BlackoutDisarm(
            "DMX signal lost for 10 s: blackout and disarm".to_string(),
        )],
    );
    let snap2 = state.inputs_snapshot();
    assert_eq!(snap2.dmx.gain, 0.0);
    assert!(snap2
        .dmx
        .last_loss_event
        .as_deref()
        .unwrap_or("")
        .contains("10 s"));

    // Synthetic MIDI mapping + gain + blackout.
    {
        let mut inp = state.inputs.lock().unwrap();
        inp.midi_enabled = true;
        inp.midi_source = Some("APC mini mk2".to_string());
        inp.midi_last_signal_ms = Some(lasercube_control::live::now_ms());
    }
    state.midi.lock().unwrap().mappings.push(MidiMapping {
        port_name: "APC mini mk2".to_string(),
        channel: 0,
        kind: MidiMsgKind::Note,
        number: 36,
        target: MidiTarget::Cue(3),
        mode: MidiControlMode::Momentary,
    });
    apply_midi_actions(&state, &[MidiAction::SetGain(0.75)]);
    let snap3 = state.inputs_snapshot();
    assert!(snap3.midi.enabled);
    assert_eq!(snap3.midi.mapping_count, 1);
    assert!(snap3.midi.signal_age_ms.is_some());
    assert!((snap3.midi.gain - 0.75).abs() < 1e-6);

    // Synthetic 140 BPM audio buffer updates gain, onsets, and BPM.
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
    let audio_snap = analyzer.push_interleaved(&buf, 1);
    apply_audio_snapshot(&state, &audio_snap);

    let snap4 = state.inputs_snapshot();
    assert!(snap4.audio.enabled);
    assert!(snap4.audio.onsets >= 10);
    assert!(snap4.audio.bpm.is_some());
}
