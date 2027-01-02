//! T152: LTC input, the 12 steps of section 7 in
//! `docs/research/v2-ltc-timecode-input-go-no-go.md`. Each `step_NN_` test is
//! that step of the note.
//!
//! The signal is made here, by an encoder that shares no code with the decoder,
//! plus two WAV files made with libltc as a second opinion (see
//! `tests/fixtures/ltc/README.md`). Steps 10 to 12 are hardware steps in the
//! note: what runs here is their simulated stand-in. No sound card, LTC
//! generator or laser was used.

use lasercube_control::chase::ChaseOptions;
use lasercube_control::live::NoCamera;
use lasercube_control::ltc::{run_decoder, Capture, LtcBlock, LtcSource, TimecodeToolsLtc};
use lasercube_control::safety::OutputState;
use lasercube_control::server::AppState;
use lasercube_control::timecode::{
    apply_timecode_actions, clock_ms_f64, Timecode, TimecodeAction, TimecodeCueEntry, TimecodeEngine, TimecodeFps,
    TimecodeLockState, TIMECODE_LOSS_MS,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::Arc;
use std::time::{Duration, Instant};
use TimecodeFps::{Fps24, Fps25, Fps2997Drop, Fps30};

const RATES: [TimecodeFps; 4] = [Fps24, Fps25, Fps2997Drop, Fps30];

// ---- the made-up LTC source ------------------------------------------------

/// The 80 bits of one frame, in the order they are sent (SMPTE 12M).
fn bits(tc: Timecode) -> [bool; 80] {
    let mut b = [false; 80];
    let mut put = |at: usize, len: usize, v: u8| (0..len).for_each(|i| b[at + i] = v >> i & 1 == 1);
    put(0, 4, tc.frames % 10);
    put(8, 2, tc.frames / 10);
    put(10, 1, u8::from(tc.fps == Fps2997Drop));
    put(16, 4, tc.seconds % 10);
    put(24, 3, tc.seconds / 10);
    put(32, 4, tc.minutes % 10);
    put(40, 3, tc.minutes / 10);
    put(48, 4, tc.hours % 10);
    put(56, 2, tc.hours / 10);
    // User bits with something in them, as real generators send.
    put(4, 4, 0b1010);
    put(12, 4, 0b0110);
    put(64, 8, 0b1111_1100);
    put(72, 8, 0b1011_1111);
    b
}

/// Biphase mark audio for `labels`, `level` 0 to 1. `speed` gives the play
/// speed of each frame.
struct Gen {
    sr: u32,
    level: f32,
    high: bool,
    /// Fraction of a sample carried to the next frame.
    t: f64,
}

impl Gen {
    fn new(sr: u32) -> Self {
        Self { sr, level: 0.5, high: false, t: 0.0 }
    }

    fn frame(&mut self, tc: Timecode, speed: f64, out: &mut Vec<f32>) {
        let half = f64::from(self.sr) / (tc.fps.rate() * speed) / 160.0;
        for bit in bits(tc) {
            self.high = !self.high;
            self.half(half, out);
            if bit {
                self.high = !self.high;
            }
            self.half(half, out);
        }
    }

    fn half(&mut self, len: f64, out: &mut Vec<f32>) {
        self.t += len;
        while self.t >= 1.0 {
            out.push(if self.high { self.level } else { -self.level });
            self.t -= 1.0;
        }
    }

    fn run(&mut self, start: Timecode, frames: usize) -> Vec<f32> {
        self.run_at(start, frames, |_| 1.0)
    }

    fn run_at(&mut self, start: Timecode, frames: usize, speed: impl Fn(usize) -> f64) -> Vec<f32> {
        let mut out = Vec::new();
        for i in 0..frames {
            self.frame(Timecode::from_frame_index(start.frame_index() + i as i64, start.fps), speed(i), &mut out);
        }
        out
    }
}

/// Repeatable noise, roughly normal, with this RMS.
struct Noise(u64);
impl Noise {
    fn next(&mut self, rms: f32) -> f32 {
        let mut sum = 0.0;
        for _ in 0..6 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            sum += (self.0 >> 40) as f32 / (1u64 << 24) as f32 - 0.5;
        }
        sum * std::f32::consts::SQRT_2 * rms
    }
}

fn tc(h: u8, m: u8, s: u8, f: u8, fps: TimecodeFps) -> Timecode {
    Timecode::checked(h, m, s, f, fps).expect("a real label")
}

fn cue(at: Timecode, cue_id: usize, crossfade_ms: u32) -> TimecodeCueEntry {
    TimecodeCueEntry { start_ms: at.to_ms(), cue_id, crossfade_ms, ..Default::default() }
}

// ---- the listening side, on a made-up clock --------------------------------

/// Audio blocks in, cues out. Blocks arrive late by a buffer and with up to
/// 2 ms of jitter on their stamps, and the engine is polled every 5 ms.
struct Rig {
    engine: TimecodeEngine,
    source: TimecodeToolsLtc,
    sr: u32,
    channels: u16,
    captured: u64,
    noise: Noise,
    /// (time heard in ms since the start, action)
    actions: Vec<(f64, TimecodeAction)>,
    states: Vec<TimecodeLockState>,
}

const T0: f64 = 1_000_000.0;

impl Rig {
    fn new(sr: u32, cues: Vec<TimecodeCueEntry>) -> Self {
        Self::with(sr, 1, None, cues, ChaseOptions::default())
    }

    fn with(sr: u32, channels: u16, channel: Option<u8>, cues: Vec<TimecodeCueEntry>, opts: ChaseOptions) -> Self {
        let mut engine = TimecodeEngine::new(true, cues);
        engine.set_options(opts);
        Self {
            engine,
            source: TimecodeToolsLtc::new(channel),
            sr,
            channels,
            captured: 0,
            noise: Noise(7),
            actions: Vec::new(),
            states: Vec::new(),
        }
    }

    /// Ms since the start at which the next sample is captured.
    fn now(&self) -> f64 {
        self.captured as f64 * 1_000.0 / f64::from(self.sr)
    }

    fn note(&mut self, at: f64, actions: Vec<TimecodeAction>) {
        self.actions.extend(actions.into_iter().map(|a| (at, a)));
        let s = self.engine.clock_status().lock_state;
        if self.states.last() != Some(&s) {
            self.states.push(s);
        }
    }

    fn hear(&mut self, samples: &[f32]) {
        let ch = usize::from(self.channels);
        let block = self.sr as usize / 100 * ch;
        for chunk in samples.chunks(block) {
            let at_ms = T0 + self.now() + f64::from(self.noise.next(0.5).clamp(-1.0, 1.0));
            let frames = self
                .source
                .push(&LtcBlock {
                    samples: chunk.to_vec(),
                    sample_rate: self.sr,
                    channels: self.channels,
                    first: self.captured,
                    at_ms,
                })
                .unwrap();
            self.captured += (chunk.len() / ch) as u64;
            let heard = self.now();
            let acts = self.engine.handle_ltc(&frames, (T0 + heard) as u64);
            self.note(heard, acts);
            let acts = self.engine.tick((T0 + heard + 5.0) as u64);
            self.note(heard + 5.0, acts);
        }
    }

    /// The cable is out: the device still delivers, but only silence.
    fn silence(&mut self, ms: f64) {
        self.hear(&vec![0.0; (f64::from(self.sr) * ms / 1_000.0) as usize * usize::from(self.channels)]);
    }

    fn fired(&self) -> Vec<usize> {
        self.actions.iter().filter_map(|(_, a)| if let TimecodeAction::FireCue { cue_id, .. } = a { Some(*cue_id) } else { None }).collect()
    }

    fn fired_at(&self, cue: usize) -> f64 {
        self.actions
            .iter()
            .find_map(|(at, a)| matches!(a, TimecodeAction::FireCue { cue_id, .. } if *cue_id == cue).then_some(*at))
            .unwrap_or_else(|| panic!("cue {cue} did not fire: {:?}", self.actions))
    }

    fn losses(&self) -> Vec<&str> {
        self.actions.iter().filter_map(|(_, a)| if let TimecodeAction::Lost(m) = a { Some(m.as_str()) } else { None }).collect()
    }

    fn state(&self) -> TimecodeLockState {
        self.engine.clock_status().lock_state
    }

    fn label(&self) -> Option<Timecode> {
        self.engine.last_timecode()
    }

    /// The label on display is the one playing now, give or take a frame.
    fn assert_label_near(&self, now: Timecode, why: &str) {
        let shown = self.label().expect("a label");
        assert_eq!(shown.fps, now.fps, "{why}");
        let off = shown.frame_index() - now.frame_index();
        assert!(off.abs() <= 1, "{why}: shows {} while {} plays", shown.format_smpte(), now.format_smpte());
    }
}

fn after(start: Timecode, frames: i64) -> Timecode {
    Timecode::from_frame_index(start.frame_index() + frames, start.fps)
}

/// Raw frames from a whole recording, in blocks of an odd size.
fn decode(samples: &[f32], sr: u32, channels: u16, channel: Option<u8>) -> Vec<String> {
    let mut source = TimecodeToolsLtc::new(channel);
    let mut first = 0;
    let mut out = Vec::new();
    for chunk in samples.chunks(441 * usize::from(channels)) {
        let block = LtcBlock { samples: chunk.to_vec(), sample_rate: sr, channels, first, at_ms: 0.0 };
        first += (chunk.len() / usize::from(channels)) as u64;
        for f in source.push(&block).unwrap() {
            let sep = if f.drop_frame { ';' } else { ':' };
            out.push(format!("{:02}:{:02}:{:02}{sep}{:02}", f.hours, f.minutes, f.seconds, f.frames));
        }
    }
    out
}

fn wav(name: &str) -> (u32, Vec<f32>) {
    let path = format!("{}/tests/fixtures/ltc/{name}", env!("CARGO_MANIFEST_DIR"));
    let bytes = std::fs::read(path).unwrap();
    assert_eq!(&bytes[36..40], b"data");
    let sr = u32::from_le_bytes(bytes[24..28].try_into().unwrap());
    (sr, bytes[44..].iter().map(|&b| (f32::from(b) - 128.0) / 128.0).collect())
}

// ---- the 12 steps ----------------------------------------------------------

#[test]
fn step_01_our_encoder_and_the_libltc_recordings_both_decode() {
    for sr in [44_100, 48_000, 96_000] {
        let start = tc(12, 34, 56, 10, Fps25);
        let got = decode(&Gen::new(sr).run(start, 12), sr, 1, None);
        // The last frame ends with an edge that only a next frame would bring.
        let want: Vec<String> = (0..11).map(|i| format!("12:34:56:{:02}", 10 + i)).collect();
        assert_eq!(got, want, "{sr} Hz");
    }

    let (sr, pcm) = wav("libltc_25_48k.wav");
    assert_eq!(sr, 48_000);
    let got = decode(&pcm, sr, 1, None);
    assert!(got.len() >= 28, "{got:?}");
    assert!(got.contains(&"01:00:00:24".to_string()) && got.contains(&"01:00:01:00".to_string()), "{got:?}");

    let (sr, pcm) = wav("libltc_2997df_44k1.wav");
    assert_eq!(sr, 44_100);
    let got = decode(&pcm, sr, 1, None);
    let at = got.iter().position(|l| l == "00:00:59;29").expect("the last label of the minute");
    assert_eq!(got[at + 1], "00:01:00;02", "libltc drops two labels here too");

    let mut rig = Rig::new(sr, vec![cue(tc(0, 1, 0, 2, Fps2997Drop), 3, 0)]);
    rig.hear(&pcm);
    assert_eq!(rig.fired(), [3], "a libltc recording drives the cue list");
}

#[test]
fn step_02_every_rate_polarity_level_noise_and_channel() {
    for fps in RATES {
        for sr in [44_100, 48_000, 96_000] {
            let start = tc(1, 0, 0, 5, fps);
            let list = || vec![cue(tc(1, 0, 1, 10, fps), 2, 0)];
            let frames = 60;
            let plain = Gen::new(sr).run(start, frames);
            let mut noise = Noise(99);
            let quiet = 10f32.powf(-30.0 / 20.0) / 0.5;
            let cases: [(&str, Vec<f32>); 5] = [
                ("as is", plain.clone()),
                ("polarity flipped", plain.iter().map(|s| -s).collect()),
                ("-30 dBFS", plain.iter().map(|s| s * quiet).collect()),
                ("noise at 20 dB SNR", plain.iter().map(|s| s + noise.next(0.05)).collect()),
                // 20 dB down and up again, a quarter of the way in and half way.
                ("level steps", {
                    let n = plain.len();
                    plain.iter().enumerate().map(|(i, s)| if (n / 4..n / 2).contains(&i) { s * 0.1 } else { *s }).collect()
                }),
            ];
            for (name, pcm) in cases {
                let why = format!("{} fps, {sr} Hz, {name}", fps.name());
                let mut rig = Rig::new(sr, list());
                rig.hear(&pcm);
                assert_eq!(rig.engine.clock_status().fps, Some(fps), "{why}");
                assert_eq!(rig.state(), TimecodeLockState::Locked, "{why}");
                assert_eq!(rig.fired(), [2], "{why}");
                assert!(rig.losses().is_empty(), "{why}");
                rig.assert_label_near(after(start, frames as i64), &why);
            }
        }
    }

    // LTC on channel 2 of a stereo stream, a tone on channel 1.
    let ltc = Gen::new(48_000).run(tc(1, 0, 0, 0, Fps25), 50);
    let stereo: Vec<f32> = ltc.iter().enumerate().flat_map(|(i, &s)| [(i as f32 * 0.05).sin() * 0.5, s]).collect();
    let list = || vec![cue(tc(1, 0, 1, 0, Fps25), 4, 0)];
    let mut auto = Rig::with(48_000, 2, None, list(), ChaseOptions::default());
    auto.hear(&stereo);
    assert_eq!((auto.fired(), auto.source.channel()), (vec![4], Some(2)));
    let mut wrong = Rig::with(48_000, 2, Some(1), list(), ChaseOptions::default());
    wrong.hear(&stereo);
    assert!(wrong.fired().is_empty(), "channel 1 has no LTC on it");
}

#[test]
fn step_03_drop_frame_labels_skip_two_except_each_tenth_minute() {
    for (from, next) in [
        (tc(0, 0, 59, 29, Fps2997Drop), "00:01:00:02"),
        (tc(0, 9, 59, 29, Fps2997Drop), "00:10:00:00"),
        (tc(23, 59, 59, 29, Fps2997Drop), "00:00:00:00"),
    ] {
        assert_eq!(after(from, 1).format_smpte(), next);
        // The same step heard as audio: no jump, no relock, nothing lost.
        let start = after(from, -30);
        let mut rig = Rig::new(48_000, vec![]);
        rig.hear(&Gen::new(48_000).run(start, 60));
        rig.assert_label_near(after(start, 60), next);
        assert_eq!(rig.states, [TimecodeLockState::Unlocked, TimecodeLockState::Locked], "{next}");
    }

    // A whole day, counted by hand.
    for fps in RATES {
        let (mut h, mut m, mut s, mut f) = (0u8, 0u8, 0u8, 0u8);
        for i in 0..fps.frames_per_day() {
            let want = Timecode { hours: h, minutes: m, seconds: s, frames: f, fps };
            assert_eq!(Timecode::from_frame_index(i, fps), want);
            assert_eq!(want.frame_index(), i);
            f += 1;
            if f == fps.nominal_int() {
                (f, s) = (0, s + 1);
            }
            if s == 60 {
                (s, m) = (0, m + 1);
                if fps == Fps2997Drop && m % 10 != 0 {
                    f = 2;
                }
            }
            if m == 60 {
                (m, h) = (0, h + 1);
            }
        }
        assert_eq!((h, m, s, f), (24, 0, 0, 0));
    }
}

#[test]
fn step_04_one_corrupted_frame_changes_nothing() {
    for bad in [tc(5, 0, 0, 0, Fps30), tc(0, 0, 0, 29, Fps30), tc(1, 0, 0, 2, Fps30)] {
        let start = tc(1, 0, 0, 0, Fps30);
        let cues = vec![cue(tc(0, 0, 0, 0, Fps30), 9, 0), cue(start, 2, 0), cue(tc(4, 0, 0, 0, Fps30), 5, 0)];
        let mut rig = Rig::new(48_000, cues);
        let (mut gen, mut pcm) = (Gen::new(48_000), Vec::new());
        for i in 0..60 {
            gen.frame(if i == 30 { bad } else { after(start, i) }, 1.0, &mut pcm);
        }
        rig.hear(&pcm);
        assert_eq!(rig.fired(), [2], "misread as {}", bad.format_smpte());
        assert_eq!(rig.states, [TimecodeLockState::Unlocked, TimecodeLockState::Locked]);
        rig.assert_label_near(after(start, 60), "after the bad frame");
    }
}

#[test]
fn step_05_a_jump_needs_two_frames_and_going_back_is_a_cut() {
    let (a, b) = (tc(1, 0, 0, 0, Fps25), tc(2, 0, 0, 0, Fps25));
    let mut rig = Rig::new(48_000, vec![cue(a, 2, 400), cue(b, 5, 400)]);
    let mut gen = Gen::new(48_000);

    // Locking: not before the fifth contiguous frame.
    rig.hear(&gen.run(a, 4));
    rig.silence(20.0);
    assert!(rig.fired().is_empty(), "4 frames are not a lock");
    let mut rig = Rig::new(48_000, vec![cue(a, 2, 400), cue(b, 5, 400)]);
    let mut gen = Gen::new(48_000);
    rig.hear(&gen.run(a, 25));
    assert_eq!(rig.fired(), [2]);
    let locked = rig.fired_at(2);
    assert!((200.0..=215.0).contains(&locked), "5 frames at 25 fps are 200 ms, fired at {locked:.0} ms");

    // Forward. One frame on the new timeline is not enough, two are.
    let jump = rig.now();
    rig.hear(&gen.run(b, 25));
    assert_eq!(rig.fired(), [2, 5]);
    let took = rig.fired_at(5) - jump;
    assert!((80.0..=95.0).contains(&took), "2 frames at 25 fps are 80 ms, took {took:.0} ms");

    // Back: the earlier cue, as a cut. Its fade is not run backwards.
    rig.hear(&gen.run(after(a, 2), 10));
    assert_eq!(rig.fired(), [2, 5, 2]);
    let TimecodeAction::FireCue { crossfade_ms, .. } = rig.actions.last().unwrap().1 else { panic!() };
    assert_eq!(crossfade_ms, 0);
    assert_eq!(rig.engine.crossfade_progress(), 1.0);
    assert!(rig.losses().is_empty());
}

#[test]
fn step_06_a_short_dropout_runs_on_and_a_long_one_is_lost_once() {
    let start = tc(1, 0, 0, 0, Fps25);
    let sr = 48_000;
    // Cue 3 falls inside the 300 ms hole.
    let cues = vec![cue(start, 2, 0), cue(tc(1, 0, 1, 4, Fps25), 3, 0), cue(tc(1, 0, 20, 0, Fps25), 4, 0)];
    let mut rig = Rig::new(sr, cues);
    let mut pcm = Gen::new(sr).run(start, 50);
    let hole = sr as usize..sr as usize * 13 / 10;
    pcm[hole.clone()].fill(0.0);
    rig.hear(&pcm);
    assert!(rig.losses().is_empty());
    assert_eq!(rig.fired(), [2, 3]);
    let at = rig.fired_at(3);
    assert!((1_150.0..=1_172.0).contains(&at), "1 s and 4 frames is 1160 ms, fired at {at:.0} ms, in the hole");
    assert!(rig.states.contains(&TimecodeLockState::Freewheel));
    assert!(!rig.states.contains(&TimecodeLockState::Hold));
    assert_eq!(rig.state(), TimecodeLockState::Locked);

    // 1.2 s: runs on for 0.5 s, stops, one Lost at 1 s, cue held.
    let gone = rig.now();
    rig.silence(700.0);
    assert_eq!(rig.state(), TimecodeLockState::Hold);
    let stopped = rig.label().unwrap();
    let ran = stopped.frame_index() - after(start, 50).frame_index();
    assert!((10..=13).contains(&ran), "0.5 s at 25 fps is 12.5 frames, ran {ran}");
    rig.silence(500.0);
    assert_eq!(rig.label(), Some(stopped));
    assert_eq!(rig.state(), TimecodeLockState::Lost);
    assert_eq!(rig.losses(), ["Timecode lost (>1000 ms): holding Cue 3"]);
    let lost_at = rig.actions.last().unwrap().0 - gone;
    assert!((950.0..=1_010.0).contains(&lost_at), "{lost_at:.0} ms");

    // Back again, in the same cue: no second fire.
    rig.hear(&Gen::new(sr).run(after(start, 80), 25));
    assert_eq!(rig.state(), TimecodeLockState::Locked);
    assert!(!rig.engine.is_lost());
    assert_eq!(rig.fired(), [2, 3]);
    assert_eq!(rig.losses().len(), 1);
}

#[test]
fn step_06b_freewheel_length_and_blank_after_long_loss_are_options() {
    let start = tc(1, 0, 0, 0, Fps25);
    let later = || vec![cue(start, 2, 0), cue(tc(1, 0, 2, 10, Fps25), 3, 0)];
    let play = |opts| {
        let mut rig = Rig::with(48_000, 1, None, later(), opts);
        rig.hear(&Gen::new(48_000).run(start, 50));
        rig.silence(3_500.0);
        rig
    };
    // Cue 3 is 0.4 s into the silence.
    assert_eq!(play(ChaseOptions::default()).fired(), [2, 3]);
    assert_eq!(play(ChaseOptions { freewheel_ms: 0, ..Default::default() }).fired(), [2]);
    let long = play(ChaseOptions { freewheel_ms: 2_000, ..Default::default() });
    assert_eq!(long.losses(), ["Timecode lost (>2000 ms): holding Cue 3"]);

    // Off by default: 3.5 s of silence and the cue is still held.
    let off = play(ChaseOptions::default());
    assert!(!off.actions.iter().any(|(_, a)| matches!(a, TimecodeAction::Blank { .. })));
    // On: once, and the next lock brings the cue back.
    let mut on = play(ChaseOptions { blank_after_ms: Some(3_000), ..Default::default() });
    let blanks: Vec<_> = on.actions.iter().filter(|(_, a)| matches!(a, TimecodeAction::Blank { held: 3, .. })).collect();
    assert_eq!(blanks.len(), 1);
    on.hear(&Gen::new(48_000).run(after(start, 100), 10));
    assert_eq!(on.fired(), [2, 3, 3]);

    // What the action does: the Blank pad, unless someone picked another cue.
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let blank = TimecodeAction::Blank { held: 3, message: "Timecode gone for 3000 ms".into() };
    state.trigger_cue_by(lasercube_control::events::EventSource::Ui, 4);
    apply_timecode_actions(&state, std::slice::from_ref(&blank));
    assert_eq!(state.inner.lock().unwrap().active_cue, 4, "the operator's cue stays");
    state.trigger_cue_by(lasercube_control::events::EventSource::Ui, 3);
    apply_timecode_actions(&state, &[blank]);
    assert_eq!(state.inner.lock().unwrap().active_cue, 9, "pad 9 is Blank / Park");
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}

#[test]
fn step_07_a_cue_fires_within_one_frame_of_its_label() {
    for fps in RATES {
        let start = tc(1, 0, 8, 0, fps);
        let target = tc(1, 0, 10, 0, fps);
        let mut rig = Rig::new(48_000, vec![cue(target, 6, 0)]);
        rig.hear(&Gen::new(48_000).run(start, 90));
        let due = (target.frame_index() - start.frame_index()) as f64 * 1_000.0 / fps.rate();
        let late = rig.fired_at(6) - due;
        println!("{} fps: fired {late:+.1} ms from its label", fps.name());
        assert!(late.abs() <= 1_000.0 / fps.rate(), "{} fps: {late:+.1} ms", fps.name());
        // Better than that: the one-frame read delay and the buffer are gone.
        assert!(late.abs() <= 12.0, "{} fps: {late:+.1} ms", fps.name());
    }
}

#[test]
fn step_08_ltc_never_arms_lights_or_changes_the_limits() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.safety.set_dimmer(0.2);
    let limits = state.safety.config();
    let a = tc(1, 0, 0, 0, Fps30);
    let opts = ChaseOptions { blank_after_ms: Some(1_500), ..Default::default() };
    let cues = vec![cue(a, 2, 0), cue(tc(1, 0, 1, 0, Fps30), 5, 200)];
    for output in [OutputState::Disarmed, OutputState::Armed] {
        state.safety.set_output_state(output);
        let mut rig = Rig::with(48_000, 1, None, cues.clone(), opts);
        rig.hear(&Gen::new(48_000).run(a, 60));
        rig.silence(2_000.0);
        rig.hear(&Gen::new(48_000).run(a, 20));
        assert_eq!(rig.fired(), [2, 5, 2]);
        for (_, action) in &rig.actions {
            // Everything timecode can ask for. A new action fails to compile
            // here until someone decides it is safe.
            match action {
                TimecodeAction::FireCue { .. } | TimecodeAction::Lost(_) | TimecodeAction::Blank { .. } => {}
            }
            apply_timecode_actions(&state, std::slice::from_ref(action));
            assert_eq!(state.safety.output_state(), output);
            assert_eq!(state.safety.config(), limits);
        }
        assert_eq!(state.inner.lock().unwrap().active_cue, 2);
    }
}

#[test]
fn step_09_no_audio_device_is_opened_without_the_flag() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::process::{Command, Stdio};
    let dir = std::env::temp_dir().join(format!("lc-t152-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |extra: &[&str], ready: &dyn Fn(&serde_json::Value, &str) -> bool| {
        let log = dir.join("server.log");
        let mut child = Command::new(env!("CARGO_BIN_EXE_lasercube-control"))
            .args(["serve", "--port", "0", "--osc-port", "0", "--media-dir"])
            .arg(&dir)
            .args(extra)
            .current_dir(&dir)
            .env("RUST_LOG", "info")
            .env("LASERCUBE_INPUTS_FILE", "no-saved-inputs.json")
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(&log).unwrap())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        let line = lines.by_ref().map(|l| l.unwrap()).find(|l| l.contains("http://")).expect("the server says where it is");
        let addr = line.rsplit("http://").next().unwrap().trim().to_string();
        let deadline = Instant::now() + Duration::from_secs(30);
        let result = loop {
            let mut s = std::net::TcpStream::connect(&addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
            write!(s, "GET /api/state HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").unwrap();
            let mut raw = Vec::new();
            let _ = s.read_to_end(&mut raw);
            let text = String::from_utf8_lossy(&raw).into_owned();
            let body: serde_json::Value = serde_json::from_str(text.split_once("\r\n\r\n").map_or("", |p| p.1)).unwrap_or_default();
            let log = std::fs::read_to_string(&log).unwrap();
            if ready(&body, &log) || Instant::now() > deadline {
                break (body, log);
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        child.kill().unwrap();
        child.wait().unwrap();
        result
    };

    let (state, log) = run(&[], &|s, _| s["inputs"]["timecode"].is_object());
    let tc = &state["inputs"]["timecode"];
    assert_eq!(tc["enabled"], false);
    assert!(tc["source"].is_null() && tc["lock_state"].is_null(), "{tc}");
    assert!(!log.contains("LTC"), "{log}");

    let (state, log) = run(&["--timecode", "ltc", "--audio-device", "no such input"], &|_, log| log.contains("LTC"));
    let tc = &state["inputs"]["timecode"];
    assert_eq!(tc["enabled"], true);
    assert_eq!(tc["source"], "ltc:no such input");
    assert_eq!(tc["lock_state"], "unlocked");
    assert!(log.contains("LTC audio input not open"), "{log}");
    assert_eq!(state["output_state"], "disarmed");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hardware step in the note (an LTC file into a real line input). Here: 30 s at
/// 25 and 29.97 drop-frame, over a minute boundary, label checked every second.
#[test]
fn step_10_simulated_thirty_seconds_without_a_false_jump() {
    for fps in [Fps25, Fps2997Drop] {
        let sr = 44_100;
        let start = tc(0, 0, 45, 0, fps);
        let per_second = fps.nominal_int() as usize;
        let mut rig = Rig::new(sr, vec![cue(tc(0, 0, 50, 0, fps), 2, 0), cue(tc(0, 1, 10, 0, fps), 3, 0)]);
        let mut gen = Gen::new(sr);
        for s in 0..30 {
            rig.hear(&gen.run(after(start, s * per_second as i64), per_second));
            rig.assert_label_near(after(start, (s + 1) * per_second as i64), "each second");
        }
        assert_eq!(rig.states, [TimecodeLockState::Unlocked, TimecodeLockState::Locked]);
        assert_eq!(rig.fired(), [2, 3]);
        assert!(rig.losses().is_empty());
    }
}

/// Hardware step in the note (pull the cable and put it back). Here: hum and
/// hiss on the open input, then no blocks at all, as when the device is gone.
#[test]
fn step_11_simulated_cable_pull_and_replug() {
    let start = tc(1, 0, 0, 0, Fps30);
    let sr = 48_000;
    let mut rig = Rig::new(sr, vec![cue(start, 2, 0), cue(tc(1, 0, 30, 0, Fps30), 3, 0)]);
    rig.hear(&Gen::new(sr).run(start, 60));
    let mut noise = Noise(3);
    let open: Vec<f32> = (0..sr * 2).map(|i| (i as f32 * 50.0 * std::f32::consts::TAU / sr as f32).sin() * 0.05 + noise.next(0.02)).collect();
    rig.hear(&open);
    use TimecodeLockState::*;
    assert_eq!(rig.states, [Unlocked, Locked, Freewheel, Hold, Lost]);
    assert_eq!(rig.losses(), ["Timecode lost (>1000 ms): holding Cue 2"]);
    rig.hear(&Gen::new(sr).run(after(start, 120), 30));
    assert_eq!(rig.state(), Locked);

    // The device goes: no callbacks, only the engine's own tick.
    let gone = rig.now();
    for ms in (0..1_500).step_by(16) {
        let acts = rig.engine.tick((T0 + gone) as u64 + ms);
        rig.note(gone + ms as f64, acts);
    }
    assert_eq!((rig.state(), rig.losses().len()), (Lost, 2));
    // And comes back 10 s later, as a new stream counting from 0.
    rig.captured = 0;
    rig.source = TimecodeToolsLtc::new(None);
    let back = Gen::new(sr).run(after(start, 450), 30);
    let mut first = 0;
    for chunk in back.chunks(480) {
        let at_ms = T0 + gone + 10_000.0 + first as f64 / 48.0;
        let frames = rig
            .source
            .push(&LtcBlock { samples: chunk.to_vec(), sample_rate: sr, channels: 1, first, at_ms })
            .unwrap();
        first += chunk.len() as u64;
        let acts = rig.engine.handle_ltc(&frames, at_ms as u64 + 10);
        rig.note(at_ms, acts);
    }
    assert_eq!(rig.state(), Locked);
    assert_eq!(rig.fired(), [2], "the held cue is not fired again");
}

/// Hardware step in the note (film the output to measure the offset). Here: the
/// offset moves the cue by exactly the frames asked for, either way.
#[test]
fn step_12_simulated_output_offset_moves_the_cue_by_whole_frames() {
    let start = tc(1, 0, 0, 0, Fps25);
    let target = tc(1, 0, 2, 0, Fps25);
    let at = |offset_frames| {
        let opts = ChaseOptions { offset_frames, ..Default::default() };
        let mut rig = Rig::with(48_000, 1, None, vec![cue(target, 6, 0)], opts);
        rig.hear(&Gen::new(48_000).run(start, 75));
        rig.assert_label_near(after(start, 75), "the display keeps the source's own label");
        assert_eq!(rig.engine.clock_status().offset_frames, offset_frames);
        rig.fired_at(6)
    };
    let plain = at(0);
    for (offset, want) in [(3, -120.0), (-2, 80.0)] {
        let moved = at(offset) - plain;
        assert!((moved - want).abs() <= 7.0, "{offset} frames moved it {moved:+.0} ms, want {want:+.0}");
    }

    // At midnight a late offset stays at the top of the list, not the end.
    let opts = ChaseOptions { offset_frames: -10, ..Default::default() };
    let midnight = tc(0, 0, 0, 0, Fps25);
    let mut rig = Rig::with(48_000, 1, None, vec![cue(midnight, 1, 0), cue(tc(20, 0, 0, 0, Fps25), 8, 0)], opts);
    rig.hear(&Gen::new(48_000).run(midnight, 20));
    assert_eq!(rig.fired(), [1]);
}

// ---- asked for beyond the 12 steps -----------------------------------------

#[test]
fn speed_changes_are_followed_to_ten_percent_then_held() {
    let start = tc(1, 0, 0, 0, Fps25);
    for (to, sr) in [(0.94, 48_000), (1.06, 44_100), (1000.0 / 1001.0, 96_000)] {
        let target = tc(1, 0, 3, 0, Fps25);
        let mut rig = Rig::new(sr, vec![cue(target, 2, 0)]);
        // One second at normal speed, one easing over, then steady.
        let speed = |i: usize| 1.0 + (to - 1.0) * ((i as f64 - 25.0) / 25.0).clamp(0.0, 1.0);
        rig.hear(&Gen::new(sr).run_at(start, 100, speed));
        let due: f64 = (0..75).map(|i| 40.0 / speed(i)).sum();
        let late = rig.fired_at(2) - due;
        assert!(late.abs() <= 12.0, "{to}: {late:+.1} ms");
        assert_eq!(rig.states, [TimecodeLockState::Unlocked, TimecodeLockState::Locked], "{to}");
        rig.assert_label_near(after(start, 100), "varispeed");
    }

    // From the start at another speed: 25 fps at 96% measures as 24.
    let mut slow = Rig::new(48_000, vec![cue(tc(1, 0, 3, 0, Fps25), 2, 0)]);
    slow.hear(&Gen::new(48_000).run_at(start, 100, |_| 0.96));
    assert_eq!(slow.engine.clock_status().fps, Some(Fps25), "label 24 settles it");
    assert_eq!(slow.fired(), [2]);

    // Too fast: said once, nothing fires, and normal speed locks again.
    let cues = vec![cue(start, 2, 0), cue(tc(1, 0, 3, 0, Fps25), 3, 0), cue(tc(1, 0, 6, 0, Fps25), 4, 0)];
    let mut rig = Rig::new(48_000, cues);
    rig.hear(&Gen::new(48_000).run_at(start, 125, |i| if i < 50 { 1.0 } else { 1.5 }));
    assert_eq!(rig.fired(), [2]);
    assert_eq!(rig.losses().len(), 1, "{:?}", rig.losses());
    assert!(rig.losses()[0].starts_with("Timecode runs at 150% speed"), "{:?}", rig.losses());
    assert!(rig.losses()[0].ends_with("holding Cue 2"));
    rig.hear(&Gen::new(48_000).run(after(start, 125), 50));
    assert_eq!(rig.fired(), [2, 3, 4]);
}

#[test]
fn played_backwards_it_holds_and_never_reads_a_false_label() {
    for fps in RATES {
        let start = tc(1, 0, 10, 0, fps);
        let cues = vec![cue(tc(1, 0, 0, 0, fps), 2, 0), cue(tc(1, 0, 9, 0, fps), 3, 0), cue(tc(1, 0, 30, 0, fps), 4, 0)];
        let mut rig = Rig::new(48_000, cues);
        rig.hear(&Gen::new(48_000).run(start, 60));
        let mut back = Gen::new(48_000).run(start, 60);
        back.reverse();
        assert!(decode(&back, 48_000, 1, None).is_empty());
        rig.hear(&back);
        assert_eq!(rig.fired(), [3]);
        assert_eq!(rig.losses(), ["Timecode lost (>1000 ms): holding Cue 3"]);
        rig.hear(&Gen::new(48_000).run(tc(1, 0, 5, 0, fps), 20));
        assert_eq!(rig.fired(), [3, 2], "forwards again, from an earlier place");
    }
}

#[test]
fn noise_and_music_never_lock() {
    let sr = 48_000;
    let mut noise = Noise(11);
    let hiss: Vec<f32> = (0..sr * 20).map(|_| noise.next(0.2)).collect();
    // A square wave in the LTC band is the worst music can do.
    let tone: Vec<f32> = (0..sr * 5).map(|i| if i / 12 % 2 == 0 { 0.4 } else { -0.4 }).collect();
    for pcm in [hiss, tone] {
        let mut rig = Rig::new(sr, vec![cue(tc(0, 0, 0, 0, Fps24), 1, 0)]);
        rig.hear(&pcm);
        assert!(rig.actions.is_empty(), "{:?}", rig.actions);
        assert_eq!(rig.state(), TimecodeLockState::Unlocked);
    }
}

#[test]
fn a_source_that_changes_rate_is_read_again() {
    for (first, second) in [(Fps30, Fps25), (Fps25, Fps30), (Fps2997Drop, Fps24), (Fps30, Fps2997Drop)] {
        let mut rig = Rig::new(48_000, vec![]);
        rig.hear(&Gen::new(48_000).run(tc(1, 0, 0, 0, first), 45));
        assert_eq!(rig.engine.clock_status().fps, Some(first));
        // No gap: the worst case. It may take up to a second of labels.
        let start = tc(2, 0, 0, 0, second);
        rig.hear(&Gen::new(48_000).run(start, 75));
        assert_eq!(rig.engine.clock_status().fps, Some(second), "{first:?} to {second:?}");
        assert_eq!(rig.state(), TimecodeLockState::Locked);
        rig.assert_label_near(after(start, 75), "the new source");
    }
}

#[test]
fn the_audio_callback_and_the_feeder_never_wait_for_timecode() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    state.timecode.lock().unwrap().enabled = true;
    let (done_tx, done_rx) = sync_channel(1);

    // The callback, with every lock it could want taken and nobody draining.
    let locks = (state.timecode_order.lock().unwrap(), state.timecode.lock().unwrap(), state.inputs.lock().unwrap());
    let (tx, rx) = sync_channel(4);
    let (spare_tx, spare_rx) = sync_channel(4);
    (0..4).for_each(|_| spare_tx.try_send(Vec::with_capacity(960)).unwrap());
    let mut capture = Capture::new(tx, spare_rx, 48_000, 2);
    let done = done_tx.clone();
    std::thread::spawn(move || {
        for _ in 0..1_000 {
            capture.take(&[0.25f32; 960], clock_ms_f64());
        }
        done.send(capture).unwrap();
    });
    let mut capture = done_rx.recv_timeout(Duration::from_secs(20)).expect("the callback waited for a lock or a full queue");
    drop(locks);
    let kept: Vec<u64> = rx.try_iter().map(|b: LtcBlock| b.first).collect();
    assert_eq!(kept, [0, 480, 960, 1_440], "the rest was dropped, not queued");
    spare_tx.try_send(Vec::new()).unwrap();
    capture.take(&[0.25f32; 960], 0.0);
    assert_eq!(rx.try_recv().unwrap().first, 480_000, "and the gap is counted");

    // The feeder, while another thread is applying timecode actions.
    let order = state.timecode_order.lock().unwrap();
    let (s, (ticked, ticked_rx)) = (state.clone(), sync_channel(1));
    std::thread::spawn(move || {
        s.feeder_tick();
        ticked.send(()).unwrap();
    });
    ticked_rx.recv_timeout(Duration::from_secs(20)).expect("the feeder waited for timecode");
    drop(order);
}

/// The real thread, queue and clock, with the feeder running beside it.
#[test]
fn blocks_from_a_callback_drive_the_show_through_the_decoder_thread() {
    let state = AppState::with_camera(false, 0, Box::new(NoCamera));
    let start = tc(1, 0, 0, 0, Fps25);
    {
        let mut engine = state.timecode.lock().unwrap();
        engine.enabled = true;
        engine.set_cues(vec![cue(start, 2, 0), cue(tc(1, 0, 1, 0, Fps25), 5, 0), cue(tc(1, 0, 9, 0, Fps25), 6, 0)]);
    }
    state.inputs.lock().unwrap().timecode_source = Some("ltc:test".into());
    let (tx, rx) = sync_channel(32);
    let (spare_tx, spare_rx) = sync_channel(32);
    (0..32).for_each(|_| spare_tx.try_send(Vec::new()).unwrap());
    let stop = Arc::new(AtomicBool::new(false));
    let feeder = {
        let (s, stop) = (state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                s.feeder_tick();
                std::thread::sleep(Duration::from_millis(16));
            }
        })
    };
    let decoder = {
        let (s, stop) = (state.clone(), stop.clone());
        std::thread::spawn(move || run_decoder(&s, &rx, Some(&spare_tx), &mut TimecodeToolsLtc::new(None), &stop))
    };
    let mut capture = Capture::new(tx, spare_rx, 48_000, 1);
    let pcm = Gen::new(48_000).run(start, 75);
    let (from, t0) = (Instant::now(), clock_ms_f64());
    for (i, block) in pcm.chunks(480).enumerate() {
        let due = Duration::from_millis(10 * (i as u64 + 1));
        std::thread::sleep(due.saturating_sub(from.elapsed()));
        capture.take(block, t0 + 10.0 * i as f64);
    }
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !ok() {
            assert!(Instant::now() < deadline, "{what}: {:?}", state.inputs_snapshot().timecode);
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    wait("cue 5", &|| state.inner.lock().unwrap().active_cue == 5);
    let shown = state.inputs_snapshot().timecode;
    assert!(shown.enabled && shown.signal_age_ms.is_some());
    assert_eq!((shown.fps, shown.active_cue_id, shown.next_cue_id), (Some("25"), Some(5), Some(6)));
    assert!(state.timeline_blocked().unwrap().contains("external timecode"));
    wait("lost", &|| state.inputs_snapshot().timecode.lock_state == Some(TimecodeLockState::Lost));
    stop.store(true, Ordering::SeqCst);
    decoder.join().unwrap();
    feeder.join().unwrap();

    let log = state.events.lock().unwrap().since(0);
    let lost: Vec<_> = log.iter().filter(|e| e.message.contains("Timecode lost")).collect();
    // Once is step 6. A runner that stalls for a second can lose it earlier too.
    assert_eq!(lost.last().unwrap().message, format!("Timecode lost (>{TIMECODE_LOSS_MS} ms): holding Cue 5"));
    assert_eq!(log.iter().filter(|e| e.message.starts_with("Cue ")).count(), 2, "each cue once: {log:?}");
    assert_eq!(state.safety.output_state(), OutputState::Disarmed);
}
