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
            ..Default::default()
        },
        TimecodeCueEntry {
            start_ms: 3_500, // 00:00:03:15
            cue_id: 5,
            crossfade_ms: 0,
            ..Default::default()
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
                ..Default::default()
            },
            TimecodeCueEntry {
                start_ms: 5_000,
                cue_id: 7,
                crossfade_ms: 0,
                ..Default::default()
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
                ..Default::default()
            },
            TimecodeCueEntry {
                start_ms: 5_000,
                cue_id: 6,
                crossfade_ms: 0,
                ..Default::default()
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

#[cfg(unix)]
#[test]
fn mtc_virtual_midir_port_fires_show_cues_and_loss_holds_cue() {
    // T136: Linux needs an ALSA sequencer for virtual MIDI ports. Cloud
    // containers have no /dev/snd, so skip there (loudly) instead of failing.
    if cfg!(target_os = "linux") && !std::path::Path::new("/dev/snd/seq").exists() {
        eprintln!("SKIPPED mtc_virtual_midir_port_fires_show_cues_and_loss_holds_cue: no ALSA sequencer (/dev/snd/seq missing)");
        return;
    }
    use lasercube_control::cues::default_cue_pads;
    use lasercube_control::events::EventSource;
    use lasercube_control::safety::SafetyConfig;
    use lasercube_control::showfile::{ShowFile, FORMAT, VERSION};
    use lasercube_control::timecode::spawn_mtc_listener;
    use midir::os::unix::VirtualOutput;
    use std::time::{Duration, Instant};

    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    // Load timecode cue stack from a .lcc ShowFile.
    let show = ShowFile {
        format: FORMAT.to_string(),
        version: VERSION,
        name: "mtc-live-test".to_string(),
        saved_utc: "2026-12-17T17:40:00Z".to_string(),
        cues: default_cue_pads(),
        active_cue: 1,
        pps: 25_000,
        safety: SafetyConfig::default(),
        midi_mappings: Vec::new(),
        timecode_cues: vec![
            TimecodeCueEntry {
                start_ms: 500, // 00:00:00:15
                cue_id: 2,
                crossfade_ms: 100,
                ..Default::default()
            },
            TimecodeCueEntry {
                start_ms: 1_000, // 00:00:01:00
                cue_id: 5,
                crossfade_ms: 0,
                ..Default::default()
            },
        ],
        timeline: Default::default(),
    };
    state.load_show(EventSource::Ui, show).expect("load show with timecode_cues");
    assert_eq!(state.inputs_snapshot().timecode.cue_count, 2);

    let port_name = format!("LaserCube MTC Test {}", std::process::id());
    let midi_out = midir::MidiOutput::new("mtc-test-out").expect("midi out");
    let mut conn = midi_out
        .create_virtual(&port_name)
        .expect("create virtual MTC port");

    let _handle = spawn_mtc_listener(state.clone(), port_name.clone());

    // Wait for spawn_mtc_listener to connect to the virtual port.
    let connect_deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < connect_deadline {
        let evs = state.events.lock().unwrap().since(0);
        if evs.iter().any(|e| e.kind == "timecode" && e.message.contains("MTC connected")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    // Stream 30 fps MTC Quarter-Frame bytes from 00:00:00:00 through 00:00:01:06.
    // Each message goes out at its own time, so a slow machine's long sleeps do
    // not add up to timecode at the wrong speed.
    let (started, mut sent) = (Instant::now(), 0u32);
    let mut frame_idx = 0u32;
    while frame_idx < 36 {
        let tc = Timecode::new(0, 0, (frame_idx / 30) as u8, (frame_idx % 30) as u8, TimecodeFps::Fps30);
        for msg in encode_mtc_quarter_frames(tc) {
            let due = started + Duration::from_micros(u64::from(sent) * 1_000_000 / 120);
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            conn.send(&msg).expect("send MTC QF");
            sent += 1;
        }
        frame_idx += 2;
    }

    // Wait briefly for callbacks to settle, then verify Cue 5 fired and output stayed DISARMED.
    let cue_deadline = Instant::now() + Duration::from_secs(2);
    while state.inner.lock().unwrap().active_cue != 5 && Instant::now() < cue_deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(state.inner.lock().unwrap().active_cue, 5);
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    let snap_live = state.inputs_snapshot().timecode;
    assert!(snap_live.enabled);
    assert_eq!(snap_live.active_cue_id, Some(5));
    assert!(snap_live.signal_age_ms.is_some());
    assert!(!snap_live.lost);

    // Stop MTC stream (drop virtual port), wait > TIMECODE_LOSS_MS, tick feeder:
    // Cue 5 must stay held and exactly one Lost event must be logged.
    drop(conn);
    std::thread::sleep(Duration::from_millis(TIMECODE_LOSS_MS + 100));
    state.feeder_tick();
    state.feeder_tick();

    assert_eq!(state.inner.lock().unwrap().active_cue, 5);
    let snap_lost = state.inputs_snapshot().timecode;
    assert!(snap_lost.lost);
    assert_eq!(snap_lost.active_cue_id, Some(5));
    let loss_logs: Vec<_> = state
        .events
        .lock()
        .unwrap()
        .since(0)
        .into_iter()
        .filter(|e| e.kind == "timecode" && e.message.contains("holding Cue 5"))
        .collect();
    assert_eq!(loss_logs.len(), 1, "expected exactly one timecode-lost log entry");
}

#[test]
fn internal_clock_is_a_timecode_source_exclusive_with_external() {
    use lasercube_control::timecode::{
        clocks_exclusive, select_clock_kind, InternalClockSource, OscClockSource, TimecodeLockState,
        TimecodeSource, TimecodeSourceKind,
    };

    let internal = InternalClockSource::new(1_250, true);
    assert_eq!(internal.kind(), TimecodeSourceKind::Internal);
    assert!(!internal.is_external());
    assert_eq!(internal.predicted_ms(0), Some(1_250));
    assert_eq!(internal.lock_state(), TimecodeLockState::Locked);
    assert_eq!(internal.name(), "internal");

    assert_eq!(select_clock_kind(false, false), TimecodeSourceKind::Internal);
    assert_eq!(select_clock_kind(true, true), TimecodeSourceKind::Mtc);
    assert_eq!(select_clock_kind(true, false), TimecodeSourceKind::Osc);
    assert!(clocks_exclusive(TimecodeSourceKind::Internal, true));
    assert!(clocks_exclusive(TimecodeSourceKind::Mtc, false));
    assert!(!clocks_exclusive(TimecodeSourceKind::Osc, true));

    let mut osc = OscClockSource::new(TimecodeFps::Fps30);
    osc.ingest(&build_osc_string("/lasercube/timecode", "00:00:01:00"));
    let ev = osc.poll(100);
    assert_eq!(ev.len(), 1);
    assert_eq!(osc.predicted_ms(100), Some(1_000));
    assert!(osc.is_external());

    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    assert_eq!(
        state.active_timecode_source_kind(),
        TimecodeSourceKind::Internal
    );
    state.timecode.lock().unwrap().enabled = true;
    assert!(state.active_timecode_source_kind().is_external());
    assert!(state.timeline_blocked().unwrap().contains("external timecode"));
}
