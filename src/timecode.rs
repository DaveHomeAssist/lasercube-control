//! v2.0 timecode-synced cue stack groundwork (T121): MTC (Quarter-Frame +
//! Full-Frame SysEx), LTC (T152, decoded in [`crate::ltc`]) and OSC timecode
//! input, off by default.
//!
//! Safety invariants:
//! - Off by default.
//! - Drives Show cue selection (`trigger_cue_by(EventSource::Timecode, ...)`)
//!   with per-cue start times and crossfade durations.
//! - Lost timecode holds the current cue and logs the loss once.
//! - **Never arms, never turns LASER ON, never writes `SafetyConfig`.**
//! - T239: MTC, OSC and the internal show-timeline clock all sit behind
//!   [`TimecodeSource`]. External and internal sources stay mutually exclusive.
//! - T152: LTC and MTC go through one lock, jump and freewheel gate,
//!   [`crate::chase::Chase`]. OSC stays direct: each message is a whole label.

use crate::chase::{Chase, ChaseOptions, Reading};
use crate::events::EventSource;
use crate::server::AppState;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// If no timecode frame arrives for this long, emit a one-shot Lost event and
/// hold the current cue.
pub const TIMECODE_LOSS_MS: u64 = 1_000;
pub const MAX_TIMECODE_CUES: usize = 256;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeMode {
    Mtc,
    Osc,
    Ltc,
}

/// External timecode settings from the command line (T152).
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct TimecodeFlags {
    pub chase: ChaseOptions,
    /// 1-based LTC channel. `None` takes the first one that carries LTC.
    pub ltc_channel: Option<u8>,
    /// Fixed LTC rate. `None` reads it from the signal.
    pub ltc_fps: Option<TimecodeFps>,
}

/// Wall clock in ms that never steps: read once, then counted on. Timecode is
/// fitted against it, and a clock correction mid-show must not look like a
/// dropout.
pub fn clock_ms_f64() -> f64 {
    static START: std::sync::OnceLock<(Instant, f64)> = std::sync::OnceLock::new();
    let (at, wall) = START.get_or_init(|| (Instant::now(), crate::live::now_ms() as f64));
    wall + at.elapsed().as_secs_f64() * 1_000.0
}

pub fn clock_ms() -> u64 {
    clock_ms_f64() as u64
}

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeFps {
    Fps24,
    Fps25,
    Fps2997Drop,
    #[default]
    Fps30,
}

impl TimecodeFps {
    pub fn rate(self) -> f64 {
        match self {
            Self::Fps24 => 24.0,
            Self::Fps25 => 25.0,
            Self::Fps2997Drop => 30_000.0 / 1_001.0,
            Self::Fps30 => 30.0,
        }
    }

    pub fn nominal_int(self) -> u8 {
        match self {
            Self::Fps24 => 24,
            Self::Fps25 => 25,
            Self::Fps2997Drop | Self::Fps30 => 30,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Fps24 => "24",
            Self::Fps25 => "25",
            Self::Fps2997Drop => "29.97df",
            Self::Fps30 => "30",
        }
    }

    pub fn frames_per_day(self) -> i64 {
        match self {
            // 2 labels dropped in 9 of every 10 minutes.
            Self::Fps2997Drop => 30 * 86_400 - 2 * 9 * 6 * 24,
            _ => i64::from(self.nominal_int()) * 86_400,
        }
    }

    fn from_mtc_bits(bits: u8) -> Self {
        match bits & 0x03 {
            0 => Self::Fps24,
            1 => Self::Fps25,
            2 => Self::Fps2997Drop,
            _ => Self::Fps30,
        }
    }

    pub fn to_mtc_bits(self) -> u8 {
        match self {
            Self::Fps24 => 0,
            Self::Fps25 => 1,
            Self::Fps2997Drop => 2,
            Self::Fps30 => 3,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timecode {
    pub hours: u8,
    pub minutes: u8,
    pub seconds: u8,
    pub frames: u8,
    pub fps: TimecodeFps,
}

impl Timecode {
    pub fn format_smpte(&self) -> String {
        format!(
            "{:02}:{:02}:{:02}:{:02}",
            self.hours, self.minutes, self.seconds, self.frames
        )
    }

    pub fn new(hours: u8, minutes: u8, seconds: u8, frames: u8, fps: TimecodeFps) -> Self {
        Self {
            hours: hours.min(23),
            minutes: minutes.min(59),
            seconds: seconds.min(59),
            frames: frames.min(fps.nominal_int().saturating_sub(1)),
            fps,
        }
    }

    /// A label as received: `None` if that time does not exist at this rate.
    pub fn checked(hours: u8, minutes: u8, seconds: u8, frames: u8, fps: TimecodeFps) -> Option<Self> {
        let dropped = fps == TimecodeFps::Fps2997Drop && seconds == 0 && frames < 2 && !minutes.is_multiple_of(10);
        (hours < 24 && minutes < 60 && seconds < 60 && frames < fps.nominal_int() && !dropped)
            .then_some(Self { hours, minutes, seconds, frames, fps })
    }

    /// Frames since 00:00:00:00. 29.97 drop-frame skips labels, not frames.
    pub fn frame_index(&self) -> i64 {
        let minutes = i64::from(self.hours) * 60 + i64::from(self.minutes);
        let labels = (minutes * 60 + i64::from(self.seconds)) * i64::from(self.fps.nominal_int()) + i64::from(self.frames);
        match self.fps {
            TimecodeFps::Fps2997Drop => labels - 2 * (minutes - minutes / 10),
            _ => labels,
        }
    }

    /// The label `index` frames after 00:00:00:00, wrapping at midnight.
    pub fn from_frame_index(index: i64, fps: TimecodeFps) -> Self {
        let mut n = index.rem_euclid(fps.frames_per_day());
        if fps == TimecodeFps::Fps2997Drop {
            // Put the dropped labels back: 2 per minute, none in each tenth.
            let (tens, rest) = (n / 17_982, n % 17_982);
            n += 18 * tens + if rest < 1_800 { 0 } else { 2 * ((rest - 1_800) / 1_798 + 1) };
        }
        let nom = i64::from(fps.nominal_int());
        let secs = n / nom;
        Self {
            hours: (secs / 3_600) as u8,
            minutes: (secs / 60 % 60) as u8,
            seconds: (secs % 60) as u8,
            frames: (n % nom) as u8,
            fps,
        }
    }

    pub fn to_ms(&self) -> u64 {
        let whole_s = (self.hours as u64) * 3600 + (self.minutes as u64) * 60 + (self.seconds as u64);
        let frame_ms = (self.frames as f64 * 1000.0 / self.fps.rate()).round() as u64;
        whole_s * 1000 + frame_ms
    }

    pub fn from_seconds(secs: f64, fps: TimecodeFps) -> Option<Self> {
        if !secs.is_finite() || secs < 0.0 {
            return None;
        }
        Some(Self::from_frame_index((secs * fps.rate()).floor() as i64, fps))
    }

    /// Parse `"HH:MM:SS:FF"` or `"HH:MM:SS;FF"` SMPTE string.
    pub fn parse_smpte(s: &str, fps: TimecodeFps) -> Option<Self> {
        let parts: Vec<&str> = s.trim().split([':', ';']).collect();
        if parts.len() != 4 {
            return None;
        }
        let h: u8 = parts[0].parse().ok()?;
        let m: u8 = parts[1].parse().ok()?;
        let sec: u8 = parts[2].parse().ok()?;
        let f: u8 = parts[3].parse().ok()?;
        if h > 23 || m > 59 || sec > 59 || f >= fps.nominal_int() {
            return None;
        }
        Some(Self {
            hours: h,
            minutes: m,
            seconds: sec,
            frames: f,
            fps,
        })
    }

    fn advanced(&self, delta: i64) -> Self {
        Self::from_frame_index(self.frame_index() + delta, self.fps)
    }
}

/// What one MIDI message meant to [`MtcDecoder`].
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum MtcMessage {
    /// Quarter frames from a running transport, forwards or backwards.
    Running { tc: Timecode, reverse: bool },
    /// Full Frame SysEx: a stopped transport named a position.
    Locate(Timecode),
}

/// Stateful MIDI Timecode (MTC) decoder supporting both 2-byte Quarter-Frame
/// (`0xF1 dd`) and 10-byte Full-Frame SysEx (`F0 7F cc 01 01 hr mn sc fr F7`).
///
/// A label needs 8 quarter frames in a row, 0 to 7 or (source running
/// backwards) 7 to 0. A missing or repeated piece starts the count again, so a
/// label is never put together from two different sets (T152).
#[derive(Clone, Debug, Default)]
pub struct MtcDecoder {
    nibbles: [u8; 8],
    last_piece: Option<u8>,
    reverse: bool,
    /// Pieces in a row in the current direction.
    run: u8,
    /// Label at the end of the last complete set, while the run is unbroken.
    at_set: Option<Timecode>,
    current: Option<Timecode>,
}

impl MtcDecoder {
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Option<Timecode> {
        self.decode(bytes).map(|m| match m {
            MtcMessage::Running { tc, .. } | MtcMessage::Locate(tc) => tc,
        })
    }

    pub fn decode(&mut self, bytes: &[u8]) -> Option<MtcMessage> {
        let found = match *bytes {
            // Quarter-Frame message: 0xF1 <piece_type:3 | data:4>
            [0xF1, data] => {
                let tc = self.quarter_frame((data >> 4) & 0x07, data & 0x0F)?;
                MtcMessage::Running { tc, reverse: self.reverse }
            }
            // Full-Frame SysEx: F0 7F <chan> 01 01 <hr|fps> <mn> <sc> <fr> F7
            [0xF0, 0x7F, _, 0x01, 0x01, hr, mn, sc, fr, 0xF7] => {
                let tc = Timecode::checked(hr & 0x1F, mn, sc, fr, TimecodeFps::from_mtc_bits(hr >> 5))?;
                self.last_piece = None;
                self.run = 0;
                self.at_set = None;
                MtcMessage::Locate(tc)
            }
            _ => return None,
        };
        let (MtcMessage::Running { tc, .. } | MtcMessage::Locate(tc)) = found;
        self.current = Some(tc);
        Some(found)
    }

    fn quarter_frame(&mut self, piece: u8, data: u8) -> Option<Timecode> {
        let step = self.last_piece.replace(piece).map(|last| (piece + 8 - last) % 8);
        match step {
            Some(1) | Some(7) if self.run > 0 => {
                let reverse = step == Some(7);
                if reverse != self.reverse {
                    // Turned round: only the last piece belongs to this run.
                    self.reverse = reverse;
                    self.run = 1;
                    self.at_set = None;
                }
                self.run = self.run.saturating_add(1);
            }
            _ => {
                self.run = 1;
                self.at_set = None;
            }
        }
        self.nibbles[piece as usize] = data;
        let n = self.nibbles;
        let (last, middle) = if self.reverse { (0, 4) } else { (7, 3) };

        if piece == last && self.run >= 8 {
            let set = Timecode::checked(
                n[6] | (n[7] & 0x01) << 4,
                n[4] | (n[5] & 0x03) << 4,
                n[2] | (n[3] & 0x03) << 4,
                n[0] | (n[1] & 0x01) << 4,
                TimecodeFps::from_mtc_bits(n[7] >> 1),
            );
            // The set names the frame at its start and took 2 frames to send.
            self.at_set = set.map(|tc| tc.advanced(if self.reverse { -2 } else { 2 }));
            return self.at_set;
        }
        // Halfway through the next set one more frame has gone by. Forwards,
        // the pieces so far must agree that the source simply ran on.
        if piece == middle {
            let set = self.at_set?;
            let ran_on = self.reverse
                || (n[0] == set.frames & 0x0F
                    && n[1] & 0x01 == set.frames >> 4
                    && n[2] == set.seconds & 0x0F
                    && n[3] & 0x03 == set.seconds >> 4);
            return ran_on.then(|| set.advanced(if self.reverse { -1 } else { 1 }));
        }
        None
    }

    pub fn current(&self) -> Option<Timecode> {
        self.current
    }
}

/// Encode a `Timecode` into 8 MTC Quarter-Frame 2-byte messages (`0xF1`).
pub fn encode_mtc_quarter_frames(tc: Timecode) -> [[u8; 2]; 8] {
    let fps_bits = tc.fps.to_mtc_bits();
    [
        [0xF1, tc.frames & 0x0F],
        [0xF1, 0x10 | ((tc.frames >> 4) & 0x01)],
        [0xF1, 0x20 | (tc.seconds & 0x0F)],
        [0xF1, 0x30 | ((tc.seconds >> 4) & 0x03)],
        [0xF1, 0x40 | (tc.minutes & 0x0F)],
        [0xF1, 0x50 | ((tc.minutes >> 4) & 0x03)],
        [0xF1, 0x60 | (tc.hours & 0x0F)],
        [0xF1, 0x70 | ((fps_bits & 0x03) << 1) | ((tc.hours >> 4) & 0x01)],
    ]
}

/// Parse an OSC timecode packet at `/lasercube/timecode` carrying either a
/// SMPTE string (`"00:01:02:15"`) or a float seconds argument.
pub fn parse_osc_timecode(buf: &[u8], default_fps: TimecodeFps) -> Option<Timecode> {
    let nul = buf.iter().position(|&b| b == 0)?;
    let addr = std::str::from_utf8(&buf[..nul]).ok()?;
    if addr != "/lasercube/timecode" {
        return None;
    }
    let tag_start = (nul + 4) & !3;
    let rest = buf.get(tag_start..)?;
    let tag_nul = rest.iter().position(|&b| b == 0)?;
    let tags = std::str::from_utf8(&rest[..tag_nul]).ok()?;
    let arg_start = tag_start + ((tag_nul + 4) & !3);
    let args = buf.get(arg_start..)?;

    match tags {
        ",s" => {
            let s_nul = args.iter().position(|&b| b == 0)?;
            let s = std::str::from_utf8(&args[..s_nul]).ok()?;
            Timecode::parse_smpte(s, default_fps)
        }
        ",f" => {
            if args.len() < 4 {
                return None;
            }
            let secs = f32::from_be_bytes([args[0], args[1], args[2], args[3]]) as f64;
            Timecode::from_seconds(secs, default_fps)
        }
        _ => None,
    }
}

/// One entry in a timecode-synced cue stack. The same list is played by
/// external timecode (MTC/OSC) or by the internal show timeline
/// (`crate::timeline`), never both at once.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct TimecodeCueEntry {
    /// Start position in milliseconds on the timecode timeline.
    pub start_ms: u64,
    /// Show cue pad ID (`1..=11`).
    pub cue_id: usize,
    /// Crossfade duration in milliseconds (`0` = instant cut).
    #[serde(default)]
    pub crossfade_ms: u32,
    /// Show timeline: optional operator label (left out of the JSON when empty,
    /// so show files without it stay byte-identical).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// Show timeline: park the internal playhead at this entry's start until
    /// GO. External timecode ignores it (it chases the clock it is sent).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub wait_for_go: bool,
}

/// Safe actions emitted by `TimecodeEngine`. Never includes ARM or LASER ON.
#[derive(Clone, Debug, PartialEq)]
pub enum TimecodeAction {
    FireCue {
        cue_id: usize,
        crossfade_ms: u32,
        at_tc_ms: u64,
    },
    Lost(String),
    /// Opt-in: timecode has been gone for long. Darken with the Blank pad, if
    /// `held` is still the live cue.
    Blank { held: usize, message: String },
}

/// The external clock as `/api/state.inputs.timecode` shows it (T152).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ClockStatus {
    pub lock_state: TimecodeLockState,
    pub fps: Option<TimecodeFps>,
    pub offset_frames: i32,
    pub next_cue_id: Option<usize>,
}

/// Deterministic timecode cue-stack player (MTC, LTC and OSC timecode).
pub struct TimecodeEngine {
    pub enabled: bool,
    cues: Vec<TimecodeCueEntry>,
    options: ChaseOptions,
    mtc: MtcClockSource,
    ltc: LtcClockSource,
    /// The gated source (MTC or LTC) that has been feeding the engine.
    gated: Option<TimecodeSourceKind>,
    position_ms: Option<u64>,
    blanked: bool,
    active_index: Option<usize>,
    last_tc: Option<Timecode>,
    last_rx_ms: Option<u64>,
    lost_logged: bool,
    crossfade_progress: f32,
}

impl TimecodeEngine {
    pub fn new(enabled: bool, mut cues: Vec<TimecodeCueEntry>) -> Self {
        cues.sort_by_key(|c| c.start_ms);
        Self {
            enabled,
            cues,
            options: ChaseOptions::default(),
            mtc: MtcClockSource::default(),
            ltc: LtcClockSource::default(),
            gated: None,
            position_ms: None,
            blanked: false,
            active_index: None,
            last_tc: None,
            last_rx_ms: None,
            lost_logged: false,
            crossfade_progress: 1.0,
        }
    }

    pub fn cues(&self) -> &[TimecodeCueEntry] {
        &self.cues
    }

    pub fn set_cues(&mut self, mut cues: Vec<TimecodeCueEntry>) {
        cues.sort_by_key(|c| c.start_ms);
        self.cues = cues;
        self.active_index = None;
    }

    pub fn active_cue_id(&self) -> Option<usize> {
        self.active_index.map(|i| self.cues[i].cue_id)
    }

    pub fn crossfade_progress(&self) -> f32 {
        self.crossfade_progress
    }

    pub fn last_timecode(&self) -> Option<Timecode> {
        self.last_tc
    }

    pub fn is_lost(&self) -> bool {
        self.lost_logged
    }

    pub fn set_options(&mut self, options: ChaseOptions) {
        self.options = options;
        self.mtc.chase.set_options(options);
        self.ltc.chase.set_options(options);
    }

    /// When a followed label last arrived.
    pub fn last_signal_ms(&self) -> Option<u64> {
        self.last_rx_ms
    }

    pub fn clock_status(&self) -> ClockStatus {
        let (lock_state, fps) = match self.gated {
            Some(kind) => {
                let source = self.gated_source(kind);
                (source.lock_state(), source.detected_fps())
            }
            None if self.lost_logged => (TimecodeLockState::Lost, self.last_tc.map(|t| t.fps)),
            None if self.last_tc.is_some() => (TimecodeLockState::Locked, self.last_tc.map(|t| t.fps)),
            None => (TimecodeLockState::Unlocked, None),
        };
        let next = self.position_ms.and_then(|at| self.cues.iter().find(|c| c.start_ms > at));
        ClockStatus { lock_state, fps, offset_frames: self.options.offset_frames, next_cue_id: next.map(|c| c.cue_id) }
    }

    fn gated_source(&self, kind: TimecodeSourceKind) -> &dyn TimecodeSource {
        if kind == TimecodeSourceKind::Ltc { &self.ltc } else { &self.mtc }
    }

    pub fn handle_mtc(&mut self, bytes: &[u8], now_ms: u64) -> Vec<TimecodeAction> {
        self.handle_mtc_at(bytes, now_ms as f64)
    }

    /// One MIDI message that arrived at `at_ms`.
    pub fn handle_mtc_at(&mut self, bytes: &[u8], at_ms: f64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        self.mtc.ingest_at(bytes, at_ms);
        self.chase(TimecodeSourceKind::Mtc, at_ms as u64)
    }

    /// The LTC frames decoded from one audio block. `now_ms` is the time of
    /// this call; the frames carry their own, earlier times.
    pub fn handle_ltc(&mut self, frames: &[crate::ltc::LtcFrame], now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        self.ltc.ingest(frames);
        self.chase(TimecodeSourceKind::Ltc, now_ms)
    }

    /// Fixed LTC rate, or `None` to read it from the signal.
    pub fn set_ltc_fps(&mut self, fps: Option<TimecodeFps>) {
        self.ltc.set_fixed_fps(fps);
    }

    /// Move the cue stack to where the gated source is at `now_ms`.
    fn chase(&mut self, kind: TimecodeSourceKind, now_ms: u64) -> Vec<TimecodeAction> {
        self.gated = Some(kind);
        let (events, position, label, last_good) = {
            let source: &mut dyn TimecodeSource = if kind == TimecodeSourceKind::Ltc { &mut self.ltc } else { &mut self.mtc };
            (source.poll(now_ms), source.predicted_ms(now_ms), source.label(), source.last_good_ms())
        };
        self.last_tc = label.or(self.last_tc);
        self.last_rx_ms = last_good.or(self.last_rx_ms);
        let mut actions = Vec::new();
        for event in events {
            match event {
                TimecodeEvent::Lock(_) => {
                    self.lost_logged = false;
                    self.blanked = false;
                }
                TimecodeEvent::Locate(tc) => {
                    // Display only, unless the operator asked for more.
                    if self.options.chase_on_locate {
                        let at = self.mtc.chase.with_offset(tc.frame_index() as f64, tc.fps);
                        actions.extend(self.select(at));
                    }
                }
                TimecodeEvent::Lost => {
                    let limit = TIMECODE_LOSS_MS.max(self.options.freewheel_ms);
                    actions.push(self.lose(&format!("Timecode lost (>{limit} ms)")));
                }
                TimecodeEvent::OffSpeed(percent) => {
                    actions.push(self.lose(&format!(
                        "Timecode runs at {percent}% speed (90 to 110% is followed; check the frame rate)"
                    )));
                }
                TimecodeEvent::Frame { .. } | TimecodeEvent::Jump(_) => {}
            }
        }
        if let Some(at) = position {
            actions.extend(self.select(at));
        }
        actions
    }

    /// Latest cue at or before `at_ms`, fired when it is a new one. Going back
    /// is a cut: a crossfade is never run backwards.
    fn select(&mut self, at_ms: u64) -> Option<TimecodeAction> {
        let back = self.position_ms.replace(at_ms).is_some_and(|p| at_ms < p);
        let idx = self.cues.iter().rposition(|c| c.start_ms <= at_ms)?;
        let entry = &self.cues[idx];
        let new = self.active_index != Some(idx);
        let fade = if back && new { 0 } else { entry.crossfade_ms };
        if fade == 0 {
            self.crossfade_progress = 1.0;
        } else {
            let into = (at_ms - entry.start_ms) as f32;
            let progress = (into / fade as f32).clamp(0.0, 1.0);
            // Once in a cue its fade only runs forwards.
            self.crossfade_progress = if new { progress } else { progress.max(self.crossfade_progress) };
        }
        self.active_index = Some(idx);
        new.then_some(TimecodeAction::FireCue { cue_id: entry.cue_id, crossfade_ms: fade, at_tc_ms: at_ms })
    }

    fn lose(&mut self, why: &str) -> TimecodeAction {
        self.lost_logged = true;
        TimecodeAction::Lost(match self.active_cue_id() {
            Some(id) => format!("{why}: holding Cue {id}"),
            None => format!("{why}: holding current cue"),
        })
    }

    pub fn handle_osc(&mut self, buf: &[u8], default_fps: TimecodeFps, now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        let mut src = OscClockSource::new(default_fps);
        src.last = self.last_tc;
        src.last_rx_ms = self.last_rx_ms;
        src.lost = self.lost_logged;
        src.ingest(buf);
        match src.pending.take() {
            Some(tc) => self.on_timecode(tc, now_ms),
            None => Vec::new(),
        }
    }

    pub fn on_timecode(&mut self, tc: Timecode, now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        self.last_tc = Some(tc);
        self.last_rx_ms = Some(now_ms);
        self.lost_logged = false;
        self.blanked = false;

        let tc_ms = tc.to_ms();
        self.position_ms = Some(tc_ms);
        let target_idx = self.cues.iter().rposition(|c| c.start_ms <= tc_ms);
        let mut actions = Vec::new();
        if let Some(idx) = target_idx {
            let entry = &self.cues[idx];
            self.crossfade_progress = if entry.crossfade_ms == 0 {
                1.0
            } else {
                let into = tc_ms.saturating_sub(entry.start_ms) as f32;
                (into / entry.crossfade_ms as f32).clamp(0.0, 1.0)
            };
            if self.active_index != Some(idx) {
                self.active_index = Some(idx);
                actions.push(TimecodeAction::FireCue {
                    cue_id: entry.cue_id,
                    crossfade_ms: entry.crossfade_ms,
                    at_tc_ms: tc_ms,
                });
            }
        }
        actions
    }

    /// Periodic tick. MTC and LTC run on through their freewheel here. If
    /// timecode stops arriving for >= `TIMECODE_LOSS_MS`, holds the current cue
    /// and logs a one-shot `Lost` event.
    pub fn tick(&mut self, now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        let mut actions = match self.gated {
            Some(kind) => self.chase(kind, now_ms),
            None => match self.last_rx_ms {
                Some(last) if now_ms.saturating_sub(last) >= TIMECODE_LOSS_MS && !self.lost_logged => {
                    vec![self.lose(&format!("Timecode lost (>{TIMECODE_LOSS_MS} ms)"))]
                }
                _ => Vec::new(),
            },
        };
        if let (Some(after), Some(last), true, false) =
            (self.options.blank_after_ms, self.last_rx_ms, self.lost_logged, self.blanked)
        {
            if now_ms.saturating_sub(last) >= after {
                self.blanked = true;
                if let Some(held) = self.active_cue_id() {
                    // The next lock fires its cue again, even the same one.
                    self.active_index = None;
                    actions.push(TimecodeAction::Blank { held, message: format!("Timecode gone for {after} ms") });
                }
            }
        }
        actions
    }
}

/// Lock / freewheel / lost, shared by every [`TimecodeSource`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeLockState {
    Unlocked,
    Locked,
    Freewheel,
    /// The freewheel ran out: the position has stopped and the cue is held.
    Hold,
    Lost,
}

/// Events a [`TimecodeSource`] emits. The engine turns `Frame` / `Lock` /
/// `Jump` / `Locate` into cue-stack work; `Lost` holds the current cue.
#[derive(Clone, Debug, PartialEq)]
pub enum TimecodeEvent {
    Lock(Timecode),
    Frame { tc: Timecode, at_ms: u64 },
    Jump(Timecode),
    Locate(Timecode),
    /// The source runs too fast or too slow to follow (percent of normal).
    OffSpeed(u32),
    Lost,
}

/// Which clock is allowed to drive the shared cue list.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeSourceKind {
    Internal,
    Mtc,
    Osc,
    Ltc,
}

impl TimecodeSourceKind {
    pub fn is_external(self) -> bool {
        !matches!(self, Self::Internal)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Internal => "internal",
            Self::Mtc => "mtc",
            Self::Osc => "osc",
            Self::Ltc => "ltc",
        }
    }
}

/// T152 / T239 seam: one clock for the shared cue list. Implementations never
/// arm, never turn LASER ON, and never write `SafetyConfig`.
pub trait TimecodeSource: Send {
    fn name(&self) -> &'static str;
    fn kind(&self) -> TimecodeSourceKind;
    fn lock_state(&self) -> TimecodeLockState;
    fn detected_fps(&self) -> Option<TimecodeFps>;
    fn poll(&mut self, now_ms: u64) -> Vec<TimecodeEvent>;
    fn predicted_ms(&self, now_ms: u64) -> Option<u64>;
    /// The label to show the operator.
    fn label(&self) -> Option<Timecode> {
        None
    }
    /// When a followed label last arrived.
    fn last_good_ms(&self) -> Option<u64> {
        None
    }
    fn is_external(&self) -> bool {
        self.kind().is_external()
    }
}

/// Pick the one clock that may drive the list. External wins whenever
/// `--timecode` is on; the internal show clock is the default otherwise.
pub fn select_clock_kind(external_enabled: bool, mtc: bool) -> TimecodeSourceKind {
    if !external_enabled {
        TimecodeSourceKind::Internal
    } else if mtc {
        TimecodeSourceKind::Mtc
    } else {
        TimecodeSourceKind::Osc
    }
}

/// External and internal clocks never run together.
pub fn clocks_exclusive(kind: TimecodeSourceKind, internal_running: bool) -> bool {
    !(kind.is_external() && internal_running)
}

/// Internal show-timeline clock as one more [`TimecodeSource`] (T239).
/// Reports the playhead; cue firing stays on the timeline transport.
#[derive(Clone, Debug)]
pub struct InternalClockSource {
    position_ms: u64,
    running: bool,
}

impl InternalClockSource {
    pub fn new(position_ms: u64, running: bool) -> Self {
        Self { position_ms, running }
    }
}

impl TimecodeSource for InternalClockSource {
    fn name(&self) -> &'static str {
        "internal"
    }
    fn kind(&self) -> TimecodeSourceKind {
        TimecodeSourceKind::Internal
    }
    fn lock_state(&self) -> TimecodeLockState {
        if self.running {
            TimecodeLockState::Locked
        } else {
            TimecodeLockState::Unlocked
        }
    }
    fn detected_fps(&self) -> Option<TimecodeFps> {
        None
    }
    fn poll(&mut self, _now_ms: u64) -> Vec<TimecodeEvent> {
        Vec::new()
    }
    fn predicted_ms(&self, _now_ms: u64) -> Option<u64> {
        Some(self.position_ms)
    }
}

/// MTC bytes behind the seam: [`MtcDecoder`] reads labels, [`Chase`] gates them.
#[derive(Clone, Debug, Default)]
pub struct MtcClockSource {
    decoder: MtcDecoder,
    chase: Chase,
}

impl MtcClockSource {
    pub fn ingest_at(&mut self, bytes: &[u8], at_ms: f64) {
        match self.decoder.decode(bytes) {
            // Forwards, the label begins one quarter frame after the message
            // that completed it.
            Some(MtcMessage::Running { tc, reverse }) => self.chase.push(Reading {
                tc,
                past: if reverse { 0.0 } else { -0.25 },
                at_ms,
                media_s: None,
                reverse,
            }),
            Some(MtcMessage::Locate(tc)) => self.chase.locate(tc),
            None => {}
        }
    }

    pub fn decoder(&self) -> &MtcDecoder {
        &self.decoder
    }
}

/// LTC frames behind the seam. The audio side is [`crate::ltc::LtcSource`].
#[derive(Clone, Debug, Default)]
pub struct LtcClockSource {
    rate: crate::ltc::RateFinder,
    chase: Chase,
}

impl LtcClockSource {
    pub fn set_fixed_fps(&mut self, fps: Option<TimecodeFps>) {
        self.rate = crate::ltc::RateFinder::new(fps);
    }

    pub fn ingest(&mut self, frames: &[crate::ltc::LtcFrame]) {
        for frame in frames {
            for (tc, frame) in self.rate.resolve(*frame) {
                // A frame can only be read once it is over.
                self.chase.push(Reading { tc, past: 1.0, at_ms: frame.end_ms, media_s: Some(frame.end_s), reverse: false });
            }
        }
    }
}

/// MTC and LTC differ in how labels arrive, not in how they are followed.
macro_rules! chased_source {
    ($source:ty, $kind:expr) => {
        impl TimecodeSource for $source {
            fn name(&self) -> &'static str {
                $kind.name()
            }
            fn kind(&self) -> TimecodeSourceKind {
                $kind
            }
            fn lock_state(&self) -> TimecodeLockState {
                self.chase.state()
            }
            fn detected_fps(&self) -> Option<TimecodeFps> {
                self.chase.fps()
            }
            fn poll(&mut self, now_ms: u64) -> Vec<TimecodeEvent> {
                self.chase.poll(now_ms as f64)
            }
            fn predicted_ms(&self, now_ms: u64) -> Option<u64> {
                self.chase.position_ms(now_ms as f64)
            }
            fn label(&self) -> Option<Timecode> {
                self.chase.label()
            }
            fn last_good_ms(&self) -> Option<u64> {
                self.chase.last_good_ms()
            }
        }
    };
}
chased_source!(MtcClockSource, TimecodeSourceKind::Mtc);
chased_source!(LtcClockSource, TimecodeSourceKind::Ltc);

/// OSC `/lasercube/timecode` behind the seam.
#[derive(Clone, Debug, Default)]
pub struct OscClockSource {
    pending: Option<Timecode>,
    last: Option<Timecode>,
    last_rx_ms: Option<u64>,
    lost: bool,
    default_fps: TimecodeFps,
}

impl OscClockSource {
    pub fn new(default_fps: TimecodeFps) -> Self {
        Self { default_fps, ..Self::default() }
    }

    pub fn ingest(&mut self, buf: &[u8]) {
        if let Some(tc) = parse_osc_timecode(buf, self.default_fps) {
            self.pending = Some(tc);
        }
    }
}

impl TimecodeSource for OscClockSource {
    fn name(&self) -> &'static str {
        "osc"
    }
    fn kind(&self) -> TimecodeSourceKind {
        TimecodeSourceKind::Osc
    }
    fn lock_state(&self) -> TimecodeLockState {
        if self.lost {
            TimecodeLockState::Lost
        } else if self.last.is_some() {
            TimecodeLockState::Locked
        } else {
            TimecodeLockState::Unlocked
        }
    }
    fn detected_fps(&self) -> Option<TimecodeFps> {
        self.last.map(|t| t.fps).or(Some(self.default_fps))
    }
    fn poll(&mut self, now_ms: u64) -> Vec<TimecodeEvent> {
        if let Some(tc) = self.pending.take() {
            self.last = Some(tc);
            self.last_rx_ms = Some(now_ms);
            self.lost = false;
            return vec![TimecodeEvent::Frame { tc, at_ms: now_ms }];
        }
        if let Some(last) = self.last_rx_ms {
            if now_ms.saturating_sub(last) >= TIMECODE_LOSS_MS && !self.lost {
                self.lost = true;
                return vec![TimecodeEvent::Lost];
            }
        }
        Vec::new()
    }
    fn predicted_ms(&self, _now_ms: u64) -> Option<u64> {
        self.last.map(|t| t.to_ms())
    }
}

/// Run `step` on the engine and apply what it asks for. MTC and LTC threads use
/// this; one at a time, so two cues can't be applied in the wrong order. Returns
/// without waiting when `wait` is false and another thread is at it (the feeder:
/// it comes round again in 16 ms).
pub fn drive(state: &AppState, wait: bool, step: impl FnOnce(&mut TimecodeEngine, f64) -> Vec<TimecodeAction>) {
    let _order = if wait {
        state.timecode_order.lock().unwrap_or_else(|e| e.into_inner())
    } else {
        match state.timecode_order.try_lock() {
            Ok(guard) => guard,
            Err(std::sync::TryLockError::Poisoned(e)) => e.into_inner(),
            Err(std::sync::TryLockError::WouldBlock) => return,
        }
    };
    let (actions, signal) = {
        let mut tc = state.timecode.lock().unwrap();
        let before = tc.last_signal_ms();
        let actions = step(&mut tc, clock_ms_f64());
        (actions, tc.last_signal_ms() != before)
    };
    if signal {
        state.inputs.lock().unwrap().timecode_last_signal_ms = Some(crate::live::now_ms());
    }
    apply_timecode_actions(state, &actions);
}

/// Apply timecode actions to `AppState`. Never arms, never turns LASER ON, never writes `SafetyConfig`.
pub fn apply_timecode_actions(state: &AppState, actions: &[TimecodeAction]) {
    let now = crate::live::now_ms();
    for action in actions {
        match action {
            TimecodeAction::FireCue { cue_id, crossfade_ms, .. } => {
                state.inputs.lock().unwrap().timecode_last_signal_ms = Some(now);
                state.trigger_cue_with_fade(EventSource::Timecode, *cue_id, *crossfade_ms);
            }
            TimecodeAction::Lost(msg) => {
                state.inputs.lock().unwrap().timecode_last_loss = Some(msg.clone());
                state.log_event(EventSource::Timecode, "timecode", msg.clone());
            }
            TimecodeAction::Blank { held, message } => {
                let pad = {
                    let inner = state.inner.lock().unwrap();
                    (inner.active_cue == *held)
                        .then(|| inner.cues.iter().find(|c| c.pattern == crate::patterns::PatternKind::Blank).map(|c| c.id))
                };
                let outcome = match pad {
                    Some(Some(id)) => {
                        state.trigger_cue_with_fade(EventSource::Timecode, id, 0);
                        "Blank pad fired"
                    }
                    Some(None) => "the show has no Blank pad, current look stays",
                    None => "another cue is live, it stays",
                };
                state.log_event(EventSource::Timecode, "timecode", format!("{message}: {outcome}"));
            }
        }
    }
}

/// Spawn a background `midir` MTC listener for `port_name` (off by default;
/// started by `--timecode mtc`). Polls `ports()` every 2 s for hotplug.
pub fn spawn_mtc_listener(
    state: Arc<AppState>,
    port_name: String,
) -> std::thread::JoinHandle<()> {
    {
        let mut tc = state.timecode.lock().unwrap();
        tc.enabled = true;
    }
    {
        let mut inp = state.inputs.lock().unwrap();
        inp.timecode_enabled = true;
        inp.timecode_source = Some(format!("mtc:{port_name}"));
    }

    std::thread::spawn(move || {
        let mut connected_port: Option<String> = None;
        let mut _conn: Option<midir::MidiInputConnection<()>> = None;

        loop {
            let Ok(midi_in) = midir::MidiInput::new("lasercube-mtc-in") else {
                std::thread::sleep(Duration::from_secs(2));
                continue;
            };
            let ports = midi_in.ports();
            let matching = ports.into_iter().find(|p| {
                midi_in
                    .port_name(p)
                    .map(|n| n.contains(&port_name))
                    .unwrap_or(false)
            });

            match (&connected_port, matching) {
                (None, Some(port)) => {
                    let resolved = midi_in
                        .port_name(&port)
                        .unwrap_or_else(|_| port_name.clone());
                    let s = state.clone();
                    match midi_in.connect(
                        &port,
                        "lasercube-mtc",
                        move |_stamp, msg, _| {
                            drive(&s, true, |tc, now| tc.handle_mtc_at(msg, now));
                        },
                        (),
                    ) {
                        Ok(c) => {
                            {
                                let mut inp = state.inputs.lock().unwrap();
                                inp.timecode_enabled = true;
                                inp.timecode_source = Some(format!("mtc:{resolved}"));
                            }
                            state.log_event(
                                EventSource::Timecode,
                                "timecode",
                                format!("MTC connected: {resolved}"),
                            );
                            connected_port = Some(resolved);
                            _conn = Some(c);
                        }
                        Err(e) => {
                            log::warn!("MTC port '{resolved}' unavailable: {e}");
                        }
                    }
                }
                (Some(prev), None) => {
                    state.log_event(
                        EventSource::Timecode,
                        "timecode",
                        format!("MTC port disconnected: {prev} (holding current cue)"),
                    );
                    _conn = None;
                    connected_port = None;
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    })
}
