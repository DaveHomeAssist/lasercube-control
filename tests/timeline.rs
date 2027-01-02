//! Show timeline on a simulator `AppState` (no USB, no server socket):
//! fires the shared timecode cue list through the normal cue path, holds for
//! GO, pauses itself on blackout and when external timecode owns the list,
//! never arms, and round-trips through `.lcc` show files.

use lasercube_control::events::EventSource;
use lasercube_control::live::NoCamera;
use lasercube_control::osc::TimelineOsc;
use lasercube_control::safety::OutputState;
use lasercube_control::server::{AppState, OperatorMode};
use lasercube_control::showfile::ShowFile;
use lasercube_control::timecode::TimecodeCueEntry;
use lasercube_control::timeline::TransportState;
use std::time::Duration;

fn entry(start_ms: u64, cue_id: usize, crossfade_ms: u32) -> TimecodeCueEntry {
    TimecodeCueEntry {
        start_ms,
        cue_id,
        crossfade_ms,
        ..Default::default()
    }
}

fn sim() -> std::sync::Arc<AppState> {
    AppState::with_camera(false, 0, Box::new(NoCamera))
}

fn active_cue(s: &AppState) -> usize {
    s.inner.lock().unwrap().active_cue
}

fn log_has(s: &AppState, needle: &str) -> bool {
    s.events
        .lock()
        .unwrap()
        .since(0)
        .iter()
        .any(|e| e.message.contains(needle))
}

/// Tick the feeder for `ms` (16 ms steps, like the real feeder thread).
fn run_for(s: &AppState, ms: u64) {
    let end = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < end {
        s.tick_timeline();
        std::thread::sleep(Duration::from_millis(16));
    }
    // A loaded runner can spend the last slice inside sleep, so the loop
    // exits before the playhead is sampled at the deadline. Tick once more.
    s.tick_timeline();
}

/// Tick until `cue` is live, however long a loaded runner takes.
fn run_until(s: &AppState, cue: usize) {
    let end = std::time::Instant::now() + Duration::from_secs(20);
    while active_cue(s) != cue && std::time::Instant::now() < end {
        s.tick_timeline();
        std::thread::sleep(Duration::from_millis(16));
    }
    assert_eq!(active_cue(s), cue);
}

#[test]
fn plays_the_shared_cue_list_on_the_simulator_and_never_arms() {
    let s = sim();
    s.set_timeline_entries(
        EventSource::Ui,
        // Entry 3 is far off, so one slow sleep cannot jump over entry 2.
        vec![entry(0, 3, 0), entry(150, 4, 2_000), entry(2_000, 6, 0)],
    )
    .unwrap();
    assert_eq!(
        s.timecode.lock().unwrap().cues().len(),
        3,
        "one list, owned by the timecode engine"
    );

    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    assert_eq!(active_cue(&s), 3, "entry at 0 fires on Play");
    run_until(&s, 4);
    assert!(
        s.inner.lock().unwrap().crossfade.is_some(),
        "entry 2 fades in through the normal crossfade path"
    );
    run_until(&s, 6);
    assert_eq!(
        s.safety.output_state(),
        OutputState::Disarmed,
        "the timeline never arms"
    );
    assert!(log_has(&s, "Timeline Reached entry 2"));
}

#[test]
fn holds_for_go_then_plays_on() {
    let s = sim();
    let mut held = entry(100, 5, 0);
    held.wait_for_go = true;
    held.label = "Drop".into();
    s.set_timeline_entries(
        EventSource::Ui,
        vec![entry(0, 1, 0), held, entry(200, 7, 0)],
    )
    .unwrap();
    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    run_for(&s, 400);
    assert_eq!(active_cue(&s), 1, "held entry has not fired");
    let snap = s.timeline_snapshot(true);
    assert_eq!(snap.state, TransportState::Holding);
    assert_eq!((snap.hold_index, snap.position_ms), (Some(1), 100));
    assert!(log_has(&s, "holding at entry 2"));

    s.timeline_command(EventSource::Osc, TimelineOsc::Go)
        .unwrap();
    assert_eq!(active_cue(&s), 5);
    assert!(log_has(&s, "Timeline Go entry 2 \"Drop\""));
    run_for(&s, 150);
    assert_eq!(active_cue(&s), 7);
}

#[test]
fn disarm_and_faults_pause_a_running_timeline_and_keep_its_place() {
    // A5 (Dave, 2026-12-21): Disarm and every fault disarm pause the timeline.
    let s = sim();
    s.set_timeline_entries(EventSource::Ui, vec![entry(0, 1, 0), entry(5_000, 2, 0)])
        .unwrap();
    assert!(
        s.safety.transition(OutputState::Disarmed, OutputState::Armed),
        "simulator arm for the test"
    );
    s.timeline_command(EventSource::Ui, TimelineOsc::Play).unwrap();
    run_for(&s, 100);
    s.disarm_by(EventSource::Ui, None);
    s.tick_timeline();
    let snap = s.timeline_snapshot(false);
    assert_eq!(snap.state, TransportState::Paused);
    assert!(
        snap.position_ms > 0 && snap.position_ms < 1_000,
        "{}",
        snap.position_ms
    );
    assert!(log_has(&s, "Timeline paused: output went DISARMED"));
    assert_eq!(
        s.safety.output_state(),
        OutputState::Disarmed,
        "and resuming never re-arms"
    );
    s.timeline_command(EventSource::Ui, TimelineOsc::Play).unwrap();
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);

    // A fault blackout (watchdog, USB, lock) disarms too, so it pauses as well.
    assert!(s.safety.transition(OutputState::Disarmed, OutputState::Armed));
    s.tick_timeline();
    s.blackout_by(EventSource::Watchdog, Some("test fault"));
    s.tick_timeline();
    assert_eq!(s.timeline_snapshot(false).state, TransportState::Paused);
}

#[test]
fn operator_blackout_keeps_the_timeline_running_dark() {
    // A5: Blackout stays ARMED (T235), so the show keeps time in the dark and
    // LASER ON relights in sync.
    let s = sim();
    s.set_timeline_entries(
        EventSource::Ui,
        vec![entry(0, 1, 0), entry(150, 2, 0), entry(300, 3, 0)],
    )
    .unwrap();
    assert!(s.safety.transition(OutputState::Disarmed, OutputState::Armed));
    assert!(s.safety.transition(OutputState::Armed, OutputState::LaserOn));
    s.timeline_command(EventSource::Ui, TimelineOsc::Play).unwrap();
    run_for(&s, 50);
    s.operator_blackout_by(EventSource::Ui, None);
    assert_eq!(s.safety.output_state(), OutputState::Armed);
    run_for(&s, 350);
    let snap = s.timeline_snapshot(false);
    assert_eq!(snap.state, TransportState::Playing, "keeps running dark");
    assert_eq!(active_cue(&s), 3, "cues kept advancing while dark");
    assert!(!log_has(&s, "Timeline paused"));
    assert!(s.safety.transition(OutputState::Armed, OutputState::LaserOn));
    assert!(snap.position_ms >= 300, "relights in sync at {}", snap.position_ms);
}

#[test]
fn stop_fires_the_blank_pad_and_pause_keeps_the_look() {
    // A4 (Dave, 2026-12-21).
    let s = sim();
    s.set_timeline_entries(EventSource::Ui, vec![entry(0, 4, 0), entry(5_000, 2, 0)])
        .unwrap();
    s.timeline_command(EventSource::Ui, TimelineOsc::Play).unwrap();
    assert_eq!(active_cue(&s), 4);
    s.timeline_command(EventSource::Ui, TimelineOsc::Pause).unwrap();
    assert_eq!(active_cue(&s), 4, "Pause keeps the current look");
    s.timeline_command(EventSource::Osc, TimelineOsc::Stop).unwrap();
    assert_eq!(active_cue(&s), 9, "Stop fires Blank (pad 9)");
    let snap = s.timeline_snapshot(false);
    assert_eq!((snap.state, snap.position_ms), (TransportState::Stopped, 0));
    assert_eq!(s.safety.output_state(), OutputState::Disarmed, "never arms");
}

#[test]
fn external_timecode_owns_the_list_and_burn_mode_blocks_play() {
    let s = sim();
    s.set_timeline_entries(EventSource::Ui, vec![entry(0, 1, 0)])
        .unwrap();
    s.timecode.lock().unwrap().enabled = true;
    let err = s
        .timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap_err();
    assert!(err.contains("external timecode"), "{err}");
    assert_eq!(s.timeline_snapshot(false).clock, "external");
    s.timecode.lock().unwrap().enabled = false;

    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    s.timecode.lock().unwrap().enabled = true;
    s.tick_timeline();
    assert_eq!(
        s.timeline_snapshot(false).state,
        TransportState::Paused,
        "external clock takes over: pause"
    );
    s.timecode.lock().unwrap().enabled = false;

    s.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
    assert!(s
        .timeline_command(EventSource::Ui, TimelineOsc::Go)
        .unwrap_err()
        .contains("Show mode"));
    assert!(
        s.timeline_command(EventSource::Ui, TimelineOsc::Stop)
            .is_ok(),
        "Stop always works"
    );
}

#[test]
fn edits_are_validated_and_refused_in_blind() {
    let s = sim();
    let err = s
        .set_timeline_entries(EventSource::Ui, vec![entry(0, 77, 0)])
        .unwrap_err();
    assert!(err.contains("no cue pad 77"), "{err}");
    s.blind_enter_by(EventSource::Ui);
    let err = s
        .set_timeline_entries(EventSource::Ui, vec![entry(0, 1, 0)])
        .unwrap_err();
    assert!(err.contains("Blind"), "{err}");
}

#[test]
fn show_file_round_trip_keeps_labels_and_holds_and_old_files_load() {
    let s = sim();
    let mut held = entry(2_000, 4, 300);
    held.wait_for_go = true;
    held.label = "Chorus".into();
    s.set_timeline_entries(EventSource::Ui, vec![entry(0, 1, 0), held.clone()])
        .unwrap();
    let doc = serde_json::to_value(s.export_show("tl", "2026-12-20T00:00:00Z")).unwrap();
    let tc = &doc["timecode_cues"];
    assert_eq!(tc[1]["label"], "Chorus");
    assert_eq!(tc[1]["wait_for_go"], true);
    assert!(
        tc[0].get("label").is_none() && tc[0].get("wait_for_go").is_none(),
        "defaults left out"
    );

    let back = ShowFile::parse(&serde_json::to_vec(&doc).unwrap()).unwrap();
    assert_eq!(back.timecode_cues[1], held);

    // A pre-timeline file (no label / wait_for_go keys) still loads.
    let mut old = doc.clone();
    old["timecode_cues"] = serde_json::json!([{ "start_ms": 0, "cue_id": 2, "crossfade_ms": 0 }]);
    let parsed = ShowFile::parse(&serde_json::to_vec(&old).unwrap()).unwrap();
    assert_eq!(parsed.timecode_cues[0], entry(0, 2, 0));

    // A7: loop and length are saved; defaults are left out of the file.
    assert!(doc.get("timeline").is_none(), "default settings not written");
    s.timeline_settings(Some(true), Some(42_000));
    let doc2 = serde_json::to_value(s.export_show("tl", "2026-12-21T00:00:00Z")).unwrap();
    assert_eq!(doc2["timeline"], serde_json::json!({ "loop": true, "length_ms": 42_000 }));
    s.timeline_settings(Some(false), Some(0));
    let saved = ShowFile::parse(&serde_json::to_vec(&doc2).unwrap()).unwrap();
    s.load_show(EventSource::Ui, saved).unwrap();
    let snap = s.timeline_snapshot(false);
    assert!(snap.loop_enabled && snap.length_ms == 42_000 && !snap.length_auto);
    let mut bad = doc2.clone();
    bad["timeline"]["length_ms"] = serde_json::json!(5);
    assert_eq!(
        ShowFile::parse(&serde_json::to_vec(&bad).unwrap()).unwrap().timeline.length_ms,
        Some(1_000),
        "length clamped like a UI edit"
    );

    // Loading a show rewinds the timeline and bumps the entries revision.
    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    let rev = s.timeline_snapshot(false).entries_rev;
    s.load_show(EventSource::Ui, parsed).unwrap();
    let snap = s.timeline_snapshot(true);
    assert_eq!(snap.state, TransportState::Stopped);
    assert!(snap.entries_rev > rev);
    assert_eq!(snap.entries.len(), 1);
}

fn map_note(port: &str, note: u8, target: lasercube_control::midi::MidiTarget) -> lasercube_control::midi::MidiMapping {
    lasercube_control::midi::MidiMapping {
        port_name: port.to_string(),
        channel: 0,
        kind: lasercube_control::midi::MidiMsgKind::Note,
        number: note,
        target,
        mode: lasercube_control::midi::MidiControlMode::Momentary,
    }
}

#[test]
fn midi_go_and_back_fire_on_the_simulator_and_arm_stays_refused() {
    use lasercube_control::midi::{apply_midi_actions, MidiTarget};
    use lasercube_control::safety::OutputState;

    let s = sim();
    s.set_timeline_entries(
        EventSource::Ui,
        vec![entry(0, 1, 0), entry(1_000, 2, 0), entry(2_000, 3, 0)],
    )
    .unwrap();
    {
        let mut midi = s.midi.lock().unwrap();
        midi.mappings = vec![
            map_note("Deck", 50, MidiTarget::TimelineGo),
            map_note("Deck", 51, MidiTarget::TimelineBack),
        ];
    }

    let go = s.midi.lock().unwrap().handle_bytes("Deck", &[0x90, 50, 127], 1_000.0);
    apply_midi_actions(&s, &go);
    assert_eq!(active_cue(&s), 1, "MIDI GO fires the first entry");
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);

    let go2 = s.midi.lock().unwrap().handle_bytes("Deck", &[0x90, 50, 127], 1_200.0);
    apply_midi_actions(&s, &go2);
    assert_eq!(active_cue(&s), 2, "MIDI GO fires the next entry");
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);

    let back = s.midi.lock().unwrap().handle_bytes("Deck", &[0x90, 51, 127], 1_400.0);
    apply_midi_actions(&s, &back);
    assert_eq!(active_cue(&s), 1, "MIDI BACK cuts to the previous entry");
    assert_eq!(
        s.safety.output_state(),
        OutputState::Disarmed,
        "MIDI GO / BACK never arm"
    );
    assert!(!s.safety.is_laser_on());

    // ARM is not a MIDI target: flooding notes cannot leave DISARMED.
    for n in 0..16u8 {
        let acts = s.midi.lock().unwrap().handle_bytes("Deck", &[0x90, n, 127], 2_000.0 + n as f64);
        apply_midi_actions(&s, &acts);
        assert_eq!(s.safety.output_state(), OutputState::Disarmed);
    }
}

#[test]
fn dmx_go_and_back_fire_on_the_simulator_and_arm_stays_refused() {
    use lasercube_control::dmx::{
        apply_dmx_actions, DmxConfig, DmxProcessor, DmxProtocol,
    };
    use lasercube_control::safety::OutputState;
    use std::net::{IpAddr, Ipv4Addr};

    fn artnet(slots: &[u8]) -> Vec<u8> {
        let mut p = Vec::with_capacity(18 + slots.len());
        p.extend_from_slice(b"Art-Net\0");
        p.extend_from_slice(&0x5000u16.to_le_bytes());
        p.extend_from_slice(&14u16.to_be_bytes());
        p.push(1);
        p.push(0);
        p.push(0);
        p.push(0);
        p.extend_from_slice(&(slots.len() as u16).to_be_bytes());
        p.extend_from_slice(slots);
        p
    }

    let s = sim();
    s.set_timeline_entries(
        EventSource::Ui,
        vec![entry(0, 1, 0), entry(1_000, 4, 0), entry(2_000, 6, 0)],
    )
    .unwrap();
    let cfg = DmxConfig {
        protocol: DmxProtocol::Artnet,
        universe: 0,
        start_address: 1,
        bind_ip: Ipv4Addr::UNSPECIFIED,
    }
    .validated()
    .unwrap();
    let mut proc = DmxProcessor::new(cfg);
    let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
    let mut slots = [0u8; 16];
    slots[0] = 100;
    slots[1] = 255;

    let _ = proc.handle_artnet(&artnet(&slots), ip, 900); // the desk connects with GO down
    slots[15] = 15;
    let (acts, _) = proc.handle_artnet(&artnet(&slots), ip, 1_000);
    apply_dmx_actions(&s, &acts);
    assert_eq!(active_cue(&s), 1, "DMX GO fires the first entry");
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);

    slots[15] = 0;
    let (idle, _) = proc.handle_artnet(&artnet(&slots), ip, 1_150);
    apply_dmx_actions(&s, &idle);
    slots[15] = 15;
    let (acts2, _) = proc.handle_artnet(&artnet(&slots), ip, 1_200);
    apply_dmx_actions(&s, &acts2);
    assert_eq!(active_cue(&s), 4, "DMX GO fires the next entry");

    slots[15] = 0;
    let _ = proc.handle_artnet(&artnet(&slots), ip, 1_250);
    slots[15] = 25;
    let (back, _) = proc.handle_artnet(&artnet(&slots), ip, 1_300);
    apply_dmx_actions(&s, &back);
    assert_eq!(active_cue(&s), 1, "DMX BACK cuts to the previous entry");
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);
    assert!(!s.safety.is_laser_on());

    // Extreme frames, including a held GO, never arm.
    for (i, ch1) in [0u8, 32, 128, 223, 255].into_iter().enumerate() {
        let mut flood = [0xFFu8; 16];
        flood[0] = ch1;
        flood[15] = 15;
        let (acts, _) = proc.handle_artnet(&artnet(&flood), ip, 2_000 + i as u64 * 200);
        apply_dmx_actions(&s, &acts);
        assert_eq!(s.safety.output_state(), OutputState::Disarmed);
    }
}
