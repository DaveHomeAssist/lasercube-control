//! T121: Timecode-synced cue stack groundwork tests (MTC 30 fps, OSC timecode,
//! crossfade progress, lost-timecode hold + log, never arms).

use lasercube_control::live::NoCamera;
use lasercube_control::safety::OutputState;
use lasercube_control::server::AppState;
use lasercube_control::timecode::{
    apply_timecode_actions, encode_mtc_quarter_frames, Timecode, TimecodeAction, TimecodeCueEntry,
    TimecodeEngine, TimecodeFps, TIMECODE_LOSS_MS,
};

fn build_osc_string(addr: &str, s: &str) -> Vec<u8> {
    fn pad(mut v: Vec<u8>) -> Vec<u8> {
        v.push(0);
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
        v
    }
    let mut out = pad(addr.as_bytes().to_vec());
    out.extend_from_slice(&pad(b",s".to_vec()));
    out.extend_from_slice(&pad(s.as_bytes().to_vec()));
    out
}

fn build_osc_float(addr: &str, val: f32) -> Vec<u8> {
    fn pad(mut v: Vec<u8>) -> Vec<u8> {
        v.push(0);
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
        v
    }
    let mut out = pad(addr.as_bytes().to_vec());
    out.extend_from_slice(&pad(b",f".to_vec()));
    out.extend_from_slice(&val.to_be_bytes());
    out
}

#[test]
fn mtc_30fps_stream_fires_cues_within_one_frame() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let cues = vec![
        TimecodeCueEntry {
            start_ms: 1_000, // 00:00:01:00
            cue_id: 2,
            crossfade_ms: 500,
        },
        TimecodeCueEntry {
            start_ms: 3_500, // 00:00:03:15
            cue_id: 5,
            crossfade_ms: 0,
        },
    ];
    let mut engine = TimecodeEngine::new(true, cues);

    let mut fired: Vec<(usize, u64)> = Vec::new();
    let mut mid_crossfade_seen = false;

    // Stream 30 fps MTC in 2-frame (8 quarter-frame) cycles from 00:00:00:00 to 00:00:04:10.
    let mut frame_idx = 0u32;
    while frame_idx < 130 {
        let secs = frame_idx / 30;
        let fr = frame_idx % 30;
        let tc = Timecode::new(0, 0, secs as u8, fr as u8, TimecodeFps::Fps30);
        let qfs = encode_mtc_quarter_frames(tc);
        for (q, msg) in qfs.iter().enumerate() {
            let now_ms = ((frame_idx as f64 + q as f64 * 0.25) * (1000.0 / 30.0)) as u64;
            let acts = engine.handle_mtc(msg, now_ms);
            for a in &acts {
                if let TimecodeAction::FireCue { cue_id, at_tc_ms, .. } = a {
                    fired.push((*cue_id, *at_tc_ms));
                }
            }
            apply_timecode_actions(&state, &acts);
            if engine.active_cue_id() == Some(2)
                && engine.crossfade_progress() > 0.0
                && engine.crossfade_progress() < 1.0
            {
                mid_crossfade_seen = true;
            }
        }
        frame_idx += 2;
    }

    assert_eq!(fired.len(), 2, "expected 2 cues fired, got {fired:?}");
    assert_eq!(fired[0].0, 2);
    assert!(
        fired[0].1 >= 1_000 && fired[0].1 <= 1_034,
        "Cue 2 should fire within 1 frame (33.3 ms) of 1000 ms, fired at {} ms",
        fired[0].1
    );
    assert_eq!(fired[1].0, 5);
    assert!(
        fired[1].1 >= 3_500 && fired[1].1 <= 3_534,
        "Cue 5 should fire within 1 frame (33.3 ms) of 3500 ms, fired at {} ms",
        fired[1].1
    );
    assert!(mid_crossfade_seen, "expected smooth crossfade progress between 0 and 1");
    assert_eq!(state.inner.lock().unwrap().active_cue, 5);
    // Timecode never arms the laser.
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}

#[test]
fn osc_timecode_fires_cues_and_never_arms() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let mut engine = TimecodeEngine::new(
        true,
        vec![
            TimecodeCueEntry {
                start_ms: 2_000,
                cue_id: 3,
                crossfade_ms: 200,
            },
            TimecodeCueEntry {
                start_ms: 5_000,
                cue_id: 7,
                crossfade_ms: 0,
            },
        ],
    );

    let p1 = build_osc_string("/lasercube/timecode", "00:00:02:00");
    let acts1 = engine.handle_osc(&p1, TimecodeFps::Fps30, 100);
    apply_timecode_actions(&state, &acts1);
    assert_eq!(state.inner.lock().unwrap().active_cue, 3);

    let p2 = build_osc_float("/lasercube/timecode", 5.0);
    let acts2 = engine.handle_osc(&p2, TimecodeFps::Fps30, 200);
    apply_timecode_actions(&state, &acts2);
    assert_eq!(state.inner.lock().unwrap().active_cue, 7);
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}

#[test]
fn lost_timecode_holds_current_cue_and_logs_it() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let mut engine = TimecodeEngine::new(
        true,
        vec![
            TimecodeCueEntry {
                start_ms: 1_000,
                cue_id: 4,
                crossfade_ms: 0,
            },
            TimecodeCueEntry {
                start_ms: 5_000,
                cue_id: 6,
                crossfade_ms: 0,
            },
        ],
    );

    // Lock onto Cue 4 at 00:00:01:00.
    let pkt = build_osc_string("/lasercube/timecode", "00:00:01:00");
    let acts = engine.handle_osc(&pkt, TimecodeFps::Fps30, 1_000);
    apply_timecode_actions(&state, &acts);
    assert_eq!(state.inner.lock().unwrap().active_cue, 4);

    // Before timeout: no lost event.
    assert!(engine.tick(1_000 + TIMECODE_LOSS_MS - 1).is_empty());

    // At timeout: logs Lost once and holds Cue 4.
    let lost_acts = engine.tick(1_000 + TIMECODE_LOSS_MS);
    assert_eq!(lost_acts.len(), 1);
    assert!(matches!(lost_acts[0], TimecodeAction::Lost(_)));
    apply_timecode_actions(&state, &lost_acts);
    assert!(engine.is_lost());
    assert_eq!(engine.active_cue_id(), Some(4));
    assert_eq!(state.inner.lock().unwrap().active_cue, 4);

    // Subsequent ticks do not spam Lost events.
    assert!(engine.tick(5_000).is_empty());

    // Verify the loss event was written to the session event log.
    let events = state.events.lock().unwrap().since(0);
    assert!(
        events
            .iter()
            .any(|e| e.kind == "timecode" && e.message.contains("holding Cue 4")),
        "expected timecode loss event in log"
    );
}
