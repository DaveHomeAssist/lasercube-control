//! v2.0 timecode-synced cue stack groundwork (T121): MTC (Quarter-Frame +
//! Full-Frame SysEx) and OSC timecode input, off by default.
//!
//! Safety invariants:
//! - Off by default.
//! - Drives Show cue selection (`trigger_cue_by(EventSource::Timecode, ...)`)
//!   with per-cue start times and crossfade durations.
//! - Lost timecode holds the current cue and logs the loss once.
//! - **Never arms, never turns LASER ON, never writes `SafetyConfig`.**
//! - T239: MTC, OSC and the internal show-timeline clock all sit behind
//!   [`TimecodeSource`]. External and internal sources stay mutually exclusive.

use crate::events::EventSource;
use crate::server::AppState;
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

/// If no timecode frame arrives for this long, emit a one-shot Lost event and
/// hold the current cue.
pub const TIMECODE_LOSS_MS: u64 = 1_000;
pub const MAX_TIMECODE_CUES: usize = 256;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeMode {
    Mtc,
    Osc,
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

    pub fn to_ms(&self) -> u64 {
        let whole_s = (self.hours as u64) * 3600 + (self.minutes as u64) * 60 + (self.seconds as u64);
        let frame_ms = (self.frames as f64 * 1000.0 / self.fps.rate()).round() as u64;
        whole_s * 1000 + frame_ms
    }

    pub fn from_seconds(secs: f64, fps: TimecodeFps) -> Option<Self> {
        if !secs.is_finite() || secs < 0.0 {
            return None;
        }
        let total_frames = (secs * fps.rate()).floor() as u64;
        let nom = fps.nominal_int() as u64;
        let frames = (total_frames % nom) as u8;
        let total_s = total_frames / nom;
        let seconds = (total_s % 60) as u8;
        let minutes = ((total_s / 60) % 60) as u8;
        let hours = ((total_s / 3600) % 24) as u8;
        Some(Self {
            hours,
            minutes,
            seconds,
            frames,
            fps,
        })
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

    fn advance_frames(&mut self, delta: u32) {
        let nom = self.fps.nominal_int() as u32;
        let mut f = self.frames as u32 + delta;
        let mut s = self.seconds as u32 + f / nom;
        f %= nom;
        let mut m = self.minutes as u32 + s / 60;
        s %= 60;
        let h = (self.hours as u32 + m / 60) % 24;
        m %= 60;
        self.hours = h as u8;
        self.minutes = m as u8;
        self.seconds = s as u8;
        self.frames = f as u8;
    }
}

/// Stateful MIDI Timecode (MTC) decoder supporting both 2-byte Quarter-Frame
/// (`0xF1 dd`) and 10-byte Full-Frame SysEx (`F0 7F cc 01 01 hr mn sc fr F7`).
#[derive(Clone, Debug, Default)]
pub struct MtcDecoder {
    nibbles: [u8; 8],
    seen_mask: u8,
    current: Option<Timecode>,
}

impl MtcDecoder {
    pub fn push_bytes(&mut self, bytes: &[u8]) -> Option<Timecode> {
        // Quarter-Frame message: 0xF1 <piece_type:3 | data:4>
        if bytes.len() == 2 && bytes[0] == 0xF1 {
            let piece = ((bytes[1] >> 4) & 0x07) as usize;
            let data = bytes[1] & 0x0F;
            self.nibbles[piece] = data;
            self.seen_mask |= 1 << piece;

            // Piece 7 completes an 8-quarter-frame (2-frame) cycle.
            if piece == 7 && self.seen_mask == 0xFF {
                let frames = (self.nibbles[0] & 0x0F) | ((self.nibbles[1] & 0x01) << 4);
                let seconds = (self.nibbles[2] & 0x0F) | ((self.nibbles[3] & 0x03) << 4);
                let minutes = (self.nibbles[4] & 0x0F) | ((self.nibbles[5] & 0x03) << 4);
                let hours = (self.nibbles[6] & 0x0F) | ((self.nibbles[7] & 0x01) << 4);
                let fps = TimecodeFps::from_mtc_bits((self.nibbles[7] >> 1) & 0x03);
                let mut tc = Timecode::new(hours, minutes, seconds, frames, fps);
                // Per MTC spec, the 8 quarter-frames take 2 frames to transmit, so
                // the time at piece 7 is 2 frames ahead of the encoded start.
                tc.advance_frames(2);
                self.current = Some(tc);
                return Some(tc);
            }
            // Mid-cycle piece 3: 1 frame elapsed since previous full lock.
            if piece == 3 {
                if let Some(mut tc) = self.current {
                    tc.advance_frames(1);
                    self.current = Some(tc);
                    return Some(tc);
                }
            }
            return None;
        }

        // Full-Frame SysEx: F0 7F <chan> 01 01 <hr|fps> <mn> <sc> <fr> F7
        if bytes.len() == 10
            && bytes[0] == 0xF0
            && bytes[1] == 0x7F
            && bytes[3] == 0x01
            && bytes[4] == 0x01
            && bytes[9] == 0xF7
        {
            let fps = TimecodeFps::from_mtc_bits((bytes[5] >> 5) & 0x03);
            let hours = bytes[5] & 0x1F;
            let minutes = bytes[6] & 0x3F;
            let seconds = bytes[7] & 0x3F;
            let frames = bytes[8] & 0x1F;
            let tc = Timecode::new(hours, minutes, seconds, frames, fps);
            self.current = Some(tc);
            self.seen_mask = 0;
            return Some(tc);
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
}

/// Deterministic timecode cue-stack player (MTC + OSC timecode).
pub struct TimecodeEngine {
    pub enabled: bool,
    cues: Vec<TimecodeCueEntry>,
    mtc: MtcDecoder,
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
            mtc: MtcDecoder::default(),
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

    pub fn handle_mtc(&mut self, bytes: &[u8], now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        // Decode through the MTC source so every clock uses the same seam.
        // Fire timing stays on `on_timecode`, matching the T121 tests.
        let mut src = MtcClockSource { decoder: self.mtc.clone(), pending: None, last_rx_ms: self.last_rx_ms, lost: self.lost_logged };
        src.ingest(bytes);
        self.mtc = src.decoder.clone();
        match src.pending.take() {
            Some(tc) => self.on_timecode(tc, now_ms),
            None => Vec::new(),
        }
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

        let tc_ms = tc.to_ms();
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

    /// Periodic tick: if timecode stops arriving for >= `TIMECODE_LOSS_MS`,
    /// holds the current cue and logs a one-shot `Lost` event.
    pub fn tick(&mut self, now_ms: u64) -> Vec<TimecodeAction> {
        if !self.enabled {
            return Vec::new();
        }
        if let Some(last) = self.last_rx_ms {
            if now_ms.saturating_sub(last) >= TIMECODE_LOSS_MS && !self.lost_logged {
                self.lost_logged = true;
                let held = match self.active_cue_id() {
                    Some(id) => format!("Timecode lost (>{TIMECODE_LOSS_MS} ms): holding Cue {id}"),
                    None => format!("Timecode lost (>{TIMECODE_LOSS_MS} ms): holding current cue"),
                };
                return vec![TimecodeAction::Lost(held)];
            }
        }
        Vec::new()
    }
}

/// Lock / freewheel / lost, shared by every [`TimecodeSource`].
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeLockState {
    Unlocked,
    Locked,
    Freewheel,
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
    Lost,
}

/// Which clock is allowed to drive the shared cue list.
#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimecodeSourceKind {
    Internal,
    Mtc,
    Osc,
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

/// MTC bytes behind the seam. Decode stays in [`MtcDecoder`] so T121 tests
/// keep the same fire times.
#[derive(Clone, Debug, Default)]
pub struct MtcClockSource {
    decoder: MtcDecoder,
    pending: Option<Timecode>,
    last_rx_ms: Option<u64>,
    lost: bool,
}

impl MtcClockSource {
    pub fn ingest(&mut self, bytes: &[u8]) {
        if let Some(tc) = self.decoder.push_bytes(bytes) {
            self.pending = Some(tc);
        }
    }

    pub fn decoder(&self) -> &MtcDecoder {
        &self.decoder
    }
}

impl TimecodeSource for MtcClockSource {
    fn name(&self) -> &'static str {
        "mtc"
    }
    fn kind(&self) -> TimecodeSourceKind {
        TimecodeSourceKind::Mtc
    }
    fn lock_state(&self) -> TimecodeLockState {
        if self.lost {
            TimecodeLockState::Lost
        } else if self.decoder.current().is_some() {
            TimecodeLockState::Locked
        } else {
            TimecodeLockState::Unlocked
        }
    }
    fn detected_fps(&self) -> Option<TimecodeFps> {
        self.decoder.current().map(|t| t.fps)
    }
    fn poll(&mut self, now_ms: u64) -> Vec<TimecodeEvent> {
        if let Some(tc) = self.pending.take() {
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
        self.decoder.current().map(|t| t.to_ms())
    }
}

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
                            let now_ms = crate::live::now_ms();
                            let (acts, got_tc) = {
                                let mut tc = s.timecode.lock().unwrap();
                                let prev = tc.last_timecode();
                                let acts = tc.handle_mtc(msg, now_ms);
                                let got = tc.last_timecode() != prev || !acts.is_empty();
                                (acts, got)
                            };
                            if got_tc {
                                s.inputs.lock().unwrap().timecode_last_signal_ms = Some(now_ms);
                            }
                            apply_timecode_actions(&s, &acts);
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
