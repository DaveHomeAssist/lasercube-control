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
}

#[test]
fn plays_the_shared_cue_list_on_the_simulator_and_never_arms() {
    let s = sim();
    s.set_timeline_entries(
        EventSource::Ui,
        vec![entry(0, 3, 0), entry(150, 4, 200), entry(300, 6, 0)],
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
    run_for(&s, 200);
    assert_eq!(active_cue(&s), 4);
    assert!(
        s.inner.lock().unwrap().crossfade.is_some(),
        "entry 2 fades in through the normal crossfade path"
    );
    run_for(&s, 200);
    assert_eq!(active_cue(&s), 6);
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
fn blackout_pauses_a_running_timeline_and_keeps_its_place() {
    let s = sim();
    s.set_timeline_entries(EventSource::Ui, vec![entry(0, 1, 0), entry(5_000, 2, 0)])
        .unwrap();
    assert!(
        s.safety
            .transition(OutputState::Disarmed, OutputState::Armed),
        "simulator arm for the test"
    );
    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    run_for(&s, 100);
    s.blackout_by(EventSource::Ui, None);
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
    s.timeline_command(EventSource::Ui, TimelineOsc::Play)
        .unwrap();
    assert_eq!(s.safety.output_state(), OutputState::Disarmed);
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
