//! T152: the gaps the T172 note lists in T121's MTC input
//! (`docs/research/v2-mtc-timecode-input-go-no-go.md`, sections 1, 2 and 7).
//! `gap_N_` is the numbered gap. MIDI bytes are made here; no MIDI device used.

use lasercube_control::live::NoCamera;
use lasercube_control::safety::OutputState;
use lasercube_control::server::AppState;
use lasercube_control::timecode::{
    apply_timecode_actions, encode_mtc_quarter_frames, MtcDecoder, Timecode, TimecodeAction, TimecodeCueEntry,
    TimecodeEngine, TimecodeFps,
};
use TimecodeFps::{Fps24, Fps25, Fps2997Drop, Fps30};

fn tc(h: u8, m: u8, s: u8, f: u8, fps: TimecodeFps) -> Timecode {
    Timecode { hours: h, minutes: m, seconds: s, frames: f, fps }
}

fn cue(at: Timecode, cue_id: usize, crossfade_ms: u32) -> TimecodeCueEntry {
    TimecodeCueEntry { start_ms: at.to_ms(), cue_id, crossfade_ms, ..Default::default() }
}

fn full_frame(tc: Timecode) -> [u8; 10] {
    [0xF0, 0x7F, 0x7F, 1, 1, tc.fps.to_mtc_bits() << 5 | tc.hours, tc.minutes, tc.seconds, tc.frames, 0xF7]
}

fn fires(actions: &[TimecodeAction]) -> Vec<usize> {
    actions.iter().filter_map(|a| if let TimecodeAction::FireCue { cue_id, .. } = a { Some(*cue_id) } else { None }).collect()
}

#[test]
fn gap_1_a_dropped_quarter_frame_never_makes_a_label() {
    let mut d = MtcDecoder::default();
    for msg in encode_mtc_quarter_frames(tc(1, 0, 0, 0, Fps30)) {
        d.push_bytes(&msg);
    }
    // The next set jumps to minute 20, and its minute piece is lost.
    for (i, msg) in encode_mtc_quarter_frames(tc(1, 20, 0, 2, Fps30)).iter().enumerate() {
        if i != 5 {
            let got = d.push_bytes(msg);
            assert!(i < 5 || got.is_none(), "a label put together from two sets: {got:?}");
        }
    }
    // A full set after that reads again.
    let got = encode_mtc_quarter_frames(tc(1, 20, 0, 4, Fps30)).iter().filter_map(|m| d.push_bytes(m)).last();
    assert_eq!(got, Some(tc(1, 20, 0, 6, Fps30)));
}

#[test]
fn gap_2_drop_frame_minutes_skip_two_labels() {
    for (set, end) in [
        (tc(0, 0, 59, 28, Fps2997Drop), "00:01:00:02"),
        (tc(0, 9, 59, 28, Fps2997Drop), "00:10:00:00"),
    ] {
        let mut d = MtcDecoder::default();
        let got = encode_mtc_quarter_frames(set).iter().filter_map(|m| d.push_bytes(m)).last();
        assert_eq!(got.unwrap().format_smpte(), end);
    }
}

#[test]
fn gap_3_backwards_quarter_frames_read_as_going_back() {
    let mut d = MtcDecoder::default();
    let mut got = Vec::new();
    for set in [20, 18, 16] {
        for msg in encode_mtc_quarter_frames(tc(1, 0, 0, set, Fps25)).iter().rev() {
            got.extend(d.push_bytes(msg).map(|t| t.frames));
        }
    }
    assert_eq!(got, [18, 17, 16, 15, 14], "a set takes 2 frames to send, going down");
}

#[test]
fn gap_4_half_a_cycle_or_one_stray_label_fires_nothing() {
    let a = tc(1, 0, 0, 0, Fps30);
    let cues = vec![cue(a, 2, 0), cue(tc(5, 0, 0, 0, Fps30), 7, 0)];
    // One whole set is two frames: not a lock.
    let mut e = TimecodeEngine::new(true, cues.clone());
    for (i, msg) in encode_mtc_quarter_frames(a).iter().enumerate() {
        assert!(e.handle_mtc(msg, 1_000 + i as u64 * 8).is_empty());
    }
    // A locate alone fires nothing.
    let mut e = TimecodeEngine::new(true, cues);
    assert!(e.handle_mtc(&full_frame(a), 1_000).is_empty());
}

// --- the rest needs what T152 added -----------------------------------------

use lasercube_control::chase::ChaseOptions;
use lasercube_control::timecode::TimecodeLockState::{self, *};

/// Quarter frames on a made-up clock, polled every 5 ms in between.
struct Rig {
    e: TimecodeEngine,
    at: f64,
    actions: Vec<(f64, TimecodeAction)>,
    states: Vec<TimecodeLockState>,
}

impl Rig {
    fn new(cues: Vec<TimecodeCueEntry>, opts: ChaseOptions) -> Self {
        let mut e = TimecodeEngine::new(true, cues);
        e.set_options(opts);
        Self { e, at: 1_000_000.0, actions: Vec::new(), states: Vec::new() }
    }

    fn note(&mut self, acts: Vec<TimecodeAction>) {
        self.actions.extend(acts.into_iter().map(|a| (self.at, a)));
        let s = self.e.clock_status().lock_state;
        if self.states.last() != Some(&s) {
            self.states.push(s);
        }
    }

    fn send(&mut self, bytes: &[u8]) {
        let acts = self.e.handle_mtc_at(bytes, self.at);
        self.note(acts);
    }

    fn wait(&mut self, ms: f64) {
        let end = self.at + ms;
        while self.at + 5.0 < end {
            self.at += 5.0;
            let acts = self.e.tick(self.at as u64);
            self.note(acts);
        }
        self.at = end;
    }

    /// `frames` from `start` (an even count). `speed` 1.0 is real time.
    fn play(&mut self, start: Timecode, frames: i64, speed: f64) {
        for n in (0..frames).step_by(2) {
            for msg in encode_mtc_quarter_frames(Timecode::from_frame_index(start.frame_index() + n, start.fps)) {
                self.send(&msg);
                self.wait(250.0 / start.fps.rate() / speed);
            }
        }
    }

    fn play_back(&mut self, start: Timecode, frames: i64) {
        for n in (0..frames).step_by(2) {
            for msg in encode_mtc_quarter_frames(Timecode::from_frame_index(start.frame_index() - n, start.fps)).iter().rev() {
                self.send(msg);
                self.wait(250.0 / start.fps.rate());
            }
        }
    }

    fn fired(&self) -> Vec<usize> {
        fires(&self.actions.iter().map(|a| a.1.clone()).collect::<Vec<_>>())
    }

    fn losses(&self) -> usize {
        self.actions.iter().filter(|(_, a)| matches!(a, TimecodeAction::Lost(_))).count()
    }
}

#[test]
fn gap_4_locks_after_five_frames_and_jumps_after_two() {
    for fps in [Fps24, Fps25, Fps2997Drop, Fps30] {
        let (a, b) = (tc(1, 0, 0, 0, fps), tc(2, 0, 0, 0, fps));
        let mut rig = Rig::new(vec![cue(a, 2, 0), cue(tc(1, 0, 2, 0, fps), 3, 0), cue(b, 5, 300)], ChaseOptions::default());
        let t0 = rig.at;
        let frame = 1_000.0 / fps.rate();
        rig.play(a, 100, 1.0);
        assert_eq!(rig.fired(), [2, 3], "{}", fps.name());
        let (locked, second) = (rig.actions[0].0 - t0, rig.actions[1].0 - t0);
        // The first label takes two frames to arrive, then one each.
        assert!((5.0 * frame..=6.5 * frame).contains(&locked), "{}: locked at {locked:.0} ms", fps.name());
        let due = (tc(1, 0, 2, 0, fps).frame_index() - a.frame_index()) as f64 * frame;
        assert!((second - due).abs() <= frame / 2.0, "{}: due {due:.0} ms, fired {second:.0} ms", fps.name());

        let jump = rig.at;
        rig.play(b, 20, 1.0);
        assert_eq!(rig.fired(), [2, 3, 5]);
        let took = rig.actions[2].0 - jump;
        assert!((2.0 * frame..=3.5 * frame).contains(&took), "{}: jumped after {took:.0} ms", fps.name());
        assert_eq!((rig.states.clone(), rig.losses()), (vec![Unlocked, Locked], 0));

        // One stray set from elsewhere is not a jump.
        let mut rig = Rig::new(vec![cue(a, 2, 0), cue(tc(9, 0, 0, 0, fps), 5, 0)], ChaseOptions::default());
        rig.play(a, 30, 1.0);
        rig.play(tc(9, 0, 0, 0, fps), 2, 1.0);
        rig.play(tc(1, 0, 1, 8, fps), 30, 1.0);
        assert_eq!(rig.fired(), [2], "{}", fps.name());
    }
}

#[test]
fn gap_4_a_locate_moves_the_display_until_quarter_frames_lock() {
    let (a, b) = (tc(1, 0, 0, 0, Fps25), tc(2, 0, 0, 0, Fps25));
    let cues = || vec![cue(a, 2, 0), cue(b, 5, 300), cue(tc(2, 0, 1, 0, Fps25), 6, 0)];
    let mut rig = Rig::new(cues(), ChaseOptions::default());
    rig.send(&full_frame(b));
    assert_eq!(rig.e.last_timecode(), Some(b));
    rig.wait(3_000.0);
    assert!(rig.actions.is_empty(), "{:?}", rig.actions);
    assert_eq!(rig.e.last_timecode(), Some(b), "a locate does not run on");
    rig.play(b, 10, 1.0);
    assert_eq!(rig.fired(), [5]);

    // Chase on locate: the cue is picked at once, and still does not run on.
    let opts = ChaseOptions { chase_on_locate: true, ..Default::default() };
    let mut rig = Rig::new(cues(), opts);
    for at in [b, a] {
        rig.send(&full_frame(at));
        rig.wait(3_000.0);
    }
    assert_eq!(rig.fired(), [5, 2]);

    // Labels that don't exist are ignored.
    for bad in [tc(1, 0, 0, 25, Fps25), tc(1, 60, 0, 0, Fps25), tc(0, 1, 0, 0, Fps2997Drop)] {
        rig.send(&full_frame(bad));
        assert_eq!(rig.e.last_timecode(), Some(a));
    }
}

#[test]
fn gap_3_scrubbing_back_picks_the_earlier_cue_as_a_cut() {
    let cues = vec![cue(tc(1, 0, 0, 0, Fps30), 2, 500), cue(tc(1, 0, 2, 0, Fps30), 3, 500)];
    let mut rig = Rig::new(cues, ChaseOptions::default());
    rig.play(tc(1, 0, 1, 20, Fps30), 30, 1.0);
    assert_eq!(rig.fired(), [2, 3]);
    rig.play_back(tc(1, 0, 2, 20, Fps30), 40);
    assert_eq!(rig.fired(), [2, 3, 2]);
    let TimecodeAction::FireCue { crossfade_ms, .. } = rig.actions.last().unwrap().1 else { panic!() };
    assert_eq!(crossfade_ms, 0);
    rig.play(tc(1, 0, 1, 10, Fps30), 40, 1.0);
    assert_eq!(rig.fired(), [2, 3, 2, 3]);
}

#[test]
fn gap_5_runs_through_a_short_dropout_and_loses_a_long_one_once() {
    let a = tc(1, 0, 0, 0, Fps30);
    let cues = vec![cue(a, 2, 0), cue(tc(1, 0, 2, 5, Fps30), 3, 0), cue(tc(1, 0, 9, 0, Fps30), 4, 0)];
    let mut rig = Rig::new(cues.clone(), ChaseOptions::default());
    rig.play(a, 60, 1.0);
    rig.wait(300.0);
    assert_eq!(rig.fired(), [2, 3], "cue 3 was in the hole");
    rig.play(Timecode::from_frame_index(a.frame_index() + 69, Fps30), 30, 1.0);
    assert_eq!(rig.losses(), 0);
    assert_eq!(rig.states, [Unlocked, Locked, Freewheel, Locked]);
    rig.wait(1_200.0);
    assert_eq!(rig.losses(), 1);
    assert_eq!(rig.states[4..], [Freewheel, Hold, Lost]);
    rig.play(Timecode::from_frame_index(a.frame_index() + 135, Fps30), 30, 1.0);
    assert_eq!((rig.fired(), rig.losses()), (vec![2, 3], 1));

    // The offset fires early without moving the label.
    let fired_at = |offset_frames| {
        let mut rig = Rig::new(cues.clone(), ChaseOptions { offset_frames, ..Default::default() });
        rig.play(a, 90, 1.0);
        rig.actions[1].0
    };
    let early = fired_at(0) - fired_at(3);
    assert!((early - 100.0).abs() <= 7.0, "3 frames at 30 fps are 100 ms, got {early:.0}");
}

/// `tests/timecode.rs` plays MTC through a virtual port at about twice real
/// time, and skips where there is no ALSA sequencer. The same stream here, so
/// the case also runs on Linux. This is why MTC has no speed limit.
#[test]
fn fast_mtc_is_still_followed() {
    let cues = vec![cue(tc(0, 0, 0, 15, Fps30), 2, 100), cue(tc(0, 0, 1, 0, Fps30), 5, 0)];
    for speed in [0.8, 1.6, 2.08] {
        let mut rig = Rig::new(cues.clone(), ChaseOptions::default());
        rig.play(tc(0, 0, 0, 0, Fps30), 36, speed);
        assert_eq!(rig.fired(), [2, 5], "{speed}x");
        rig.at += 1_100.0;
        let acts = rig.e.tick(rig.at as u64);
        assert!(matches!(&acts[..], [TimecodeAction::Lost(m)] if m.contains("holding Cue 5")), "{acts:?}");
        assert!(rig.e.tick(rig.at as u64 + 16).is_empty());
    }
}

#[test]
fn mtc_never_arms_and_blackout_stays_dark() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let limits = state.safety.config();
    state.safety.set_output_state(OutputState::LaserOn);
    state.blackout_by(lasercube_control::events::EventSource::Ui, None);
    let dark = state.safety.output_state();
    assert_ne!(dark, OutputState::LaserOn);
    let opts = ChaseOptions { chase_on_locate: true, blank_after_ms: Some(1_500), ..Default::default() };
    let mut rig = Rig::new(vec![cue(tc(1, 0, 0, 0, Fps25), 2, 0), cue(tc(1, 0, 1, 0, Fps25), 5, 0)], opts);
    rig.send(&full_frame(tc(1, 0, 1, 0, Fps25)));
    rig.play(tc(1, 0, 0, 0, Fps25), 50, 1.0);
    rig.wait(2_000.0);
    assert_eq!(rig.fired(), [5, 2, 5]);
    for (_, a) in &rig.actions {
        apply_timecode_actions(&state, std::slice::from_ref(a));
        assert_eq!(state.safety.output_state(), dark);
        assert_eq!(state.safety.config(), limits);
    }
    assert_eq!(state.inner.lock().unwrap().active_cue, 9, "blanked after the long loss");
}
