//! v1.5 MIDI learn and MIDI clock receiver using `midir`, off by default.
//!
//! Safety invariants (T96 / T103):
//! - Off by default behind `--midi-port <NAME>` (polls every 2 s for hotplug).
//! - Learnable targets are strictly allow-listed: `Cue(n)`, `Blackout`, `Disarm`, `Gain`, `TapTempo`,
//!   `TimelineGo`, `TimelineBack`. `Blackout` cuts the light and stays ARMED; `Disarm` is the full
//!   stop (T235). Timeline GO / BACK never arm; GO shares the cue rate limit.
//! - **Never arms, never turns LASER ON, never writes `SafetyConfig`.**
//! - `Gain` is a down-only multiplier (`0.0..=1.0`) under the operator master dimmer,
//!   with soft takeover so a fader left at the top cannot jump output level.
//! - Mappings persist inside `.lcc` show files (`ShowFile::midi_mappings`).

use crate::events::EventSource;
use crate::server::AppState;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const LEARN_TIMEOUT_MS: u64 = 10_000;
pub const MAX_MIDI_MAPPINGS: usize = 64;
const TAKEOVER_EPS: f32 = 0.03;
const CLOCK_GAP_RESET_MS: u64 = 1_500;
const CLOCK_PPQN: f32 = 24.0;
/// Cue presses and timeline GO share this floor (same 100 ms as DMX cues).
pub const MIDI_CUE_MIN_INTERVAL_MS: u64 = 100;

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MidiMsgKind {
    Note,
    Cc,
    Cc14,
}

/// Strictly allow-listed learnable targets. ARM, LASER ON, Burn mode, and
/// `SafetyConfig` fields are intentionally absent and unrepresentable.
#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum MidiTarget {
    Cue(usize),
    /// Laser off, output stays ARMED (T235).
    Blackout,
    /// Blackout and DISARM (T235).
    Disarm,
    Gain,
    TapTempo,
    /// Show timeline GO (T237). Never arms.
    TimelineGo,
    /// Show timeline BACK (T237). Never arms.
    TimelineBack,
}

#[derive(Copy, Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MidiControlMode {
    Momentary,
    Toggle,
    Absolute,
    Relative,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct MidiMapping {
    pub port_name: String,
    /// MIDI channel `0..=15`.
    pub channel: u8,
    pub kind: MidiMsgKind,
    /// Note number or CC number `0..=127`.
    pub number: u8,
    pub target: MidiTarget,
    pub mode: MidiControlMode,
}

impl MidiMapping {
    pub fn validated(mut self) -> Result<Self, String> {
        self.port_name = self.port_name.trim().chars().take(80).collect();
        if self.channel >= 16 {
            return Err(format!("MIDI channel {} out of range (0..=15)", self.channel));
        }
        if self.number >= 128 {
            return Err(format!("MIDI note/CC number {} out of range (0..=127)", self.number));
        }
        if let MidiTarget::Cue(id) = self.target {
            if id == 0 || id > 999 {
                return Err(format!("MIDI cue target {id} out of range (1..=999)"));
            }
        }
        Ok(self)
    }
}

/// Decoded MIDI message (channel voice or real-time clock).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MidiEvent {
    NoteOn { channel: u8, note: u8, velocity: u8 },
    NoteOff { channel: u8, note: u8 },
    Cc { channel: u8, cc: u8, value: u8 },
    Clock,
}

/// Parse raw MIDI 1.0 bytes (1 to 3 bytes). Ignores active sensing (0xFE) and
/// unsupported system messages.
pub fn parse_midi_bytes(bytes: &[u8]) -> Option<MidiEvent> {
    let &status = bytes.first()?;
    if status == 0xF8 {
        return Some(MidiEvent::Clock);
    }
    if status >= 0xF0 {
        return None;
    }
    let kind = status & 0xF0;
    let channel = status & 0x0F;
    let d1 = *bytes.get(1)? & 0x7F;
    let d2 = *bytes.get(2)? & 0x7F;
    match kind {
        0x80 => Some(MidiEvent::NoteOff { channel, note: d1 }),
        0x90 => {
            if d2 == 0 {
                Some(MidiEvent::NoteOff { channel, note: d1 })
            } else {
                Some(MidiEvent::NoteOn {
                    channel,
                    note: d1,
                    velocity: d2,
                })
            }
        }
        0xB0 => Some(MidiEvent::Cc {
            channel,
            cc: d1,
            value: d2,
        }),
        _ => None,
    }
}

/// MIDI clock (0xF8, 24 PPQN) tempo estimator.
#[derive(Clone, Debug, Default)]
pub struct MidiClockTracker {
    last_tick_ms: Option<f64>,
    intervals_ms: VecDeque<f64>,
    bpm: Option<f32>,
}

impl MidiClockTracker {
    pub fn on_clock(&mut self, now_ms: f64) -> Option<f32> {
        if let Some(prev) = self.last_tick_ms {
            let dt = now_ms - prev;
            if dt <= 0.0 || dt > CLOCK_GAP_RESET_MS as f64 {
                self.intervals_ms.clear();
                self.bpm = None;
            } else {
                self.intervals_ms.push_back(dt);
                if self.intervals_ms.len() > 24 {
                    self.intervals_ms.pop_front();
                }
                if self.intervals_ms.len() >= 6 {
                    let avg = self.intervals_ms.iter().sum::<f64>()
                        / self.intervals_ms.len() as f64;
                    let raw = (60_000.0 / (avg * CLOCK_PPQN as f64)) as f32;
                    if raw.is_finite() && (20.0..=300.0).contains(&raw) {
                        self.bpm = Some(raw);
                    }
                }
            }
        }
        self.last_tick_ms = Some(now_ms);
        self.bpm
    }

    pub fn bpm(&self) -> Option<f32> {
        self.bpm
    }

    pub fn reset(&mut self) {
        self.last_tick_ms = None;
        self.intervals_ms.clear();
        self.bpm = None;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MidiLearnState {
    Idle,
    Listening {
        target: MidiTarget,
        started_ms: u64,
    },
    Captured(MidiMapping),
}

/// Safe actions emitted by `MidiEngine`. Never includes ARM or LASER ON.
#[derive(Clone, Debug, PartialEq)]
pub enum MidiAction {
    SelectCue(usize),
    Blackout(String),
    Disarm(String),
    SetGain(f32),
    TempoBpm(f32),
    TimelineGo,
    TimelineBack,
}

/// Deterministic MIDI learn, soft-takeover fader, clock, and mapping engine.
/// Tested directly with mocked MIDI byte streams (no hardware required).
pub struct MidiEngine {
    pub mappings: Vec<MidiMapping>,
    pub learn: MidiLearnState,
    pub clock: MidiClockTracker,
    current_gain: f32,
    fader_caught: bool,
    last_fader_raw: Option<f32>,
    last_tap_ms: Option<u64>,
    last_cue_or_go_ms: Option<u64>,
}

impl Default for MidiEngine {
    fn default() -> Self {
        Self::new(Vec::new())
    }
}

impl MidiEngine {
    pub fn new(mappings: Vec<MidiMapping>) -> Self {
        Self {
            mappings,
            learn: MidiLearnState::Idle,
            clock: MidiClockTracker::default(),
            current_gain: 1.0,
            fader_caught: false,
            last_fader_raw: None,
            last_tap_ms: None,
            last_cue_or_go_ms: None,
        }
    }

    /// Set the current gain baseline (e.g. when switching shows) and require
    /// soft takeover before an absolute fader can move it.
    pub fn set_current_gain(&mut self, gain: f32) {
        self.current_gain = if gain.is_finite() { gain.clamp(0.0, 1.0) } else { 0.0 };
        self.fader_caught = false;
        self.last_fader_raw = None;
    }

    pub fn current_gain(&self) -> f32 {
        self.current_gain
    }

    pub fn start_learn(&mut self, target: MidiTarget, now_ms: u64) {
        self.learn = MidiLearnState::Listening {
            target,
            started_ms: now_ms,
        };
    }

    pub fn cancel_learn(&mut self) {
        self.learn = MidiLearnState::Idle;
    }

    /// Confirm a captured mapping and save it (replacing any existing mapping for the same target).
    pub fn confirm_learn(&mut self) -> Option<MidiMapping> {
        let captured = match std::mem::replace(&mut self.learn, MidiLearnState::Idle) {
            MidiLearnState::Captured(m) => m,
            other => {
                self.learn = other;
                return None;
            }
        };
        self.mappings.retain(|m| m.target != captured.target);
        if self.mappings.len() < MAX_MIDI_MAPPINGS {
            self.mappings.push(captured.clone());
        }
        Some(captured)
    }

    /// Process raw MIDI bytes from `port_name` at timestamp `now_ms`.
    pub fn handle_bytes(&mut self, port_name: &str, bytes: &[u8], now_ms: f64) -> Vec<MidiAction> {
        let Some(ev) = parse_midi_bytes(bytes) else {
            return Vec::new();
        };
        let now_u64 = now_ms.max(0.0) as u64;

        // Clock is always tracked and never captured by learn.
        if ev == MidiEvent::Clock {
            if let Some(bpm) = self.clock.on_clock(now_ms) {
                return vec![MidiAction::TempoBpm(bpm)];
            }
            return Vec::new();
        }

        // Expire stale learn session.
        if let MidiLearnState::Listening { started_ms, .. } = self.learn {
            if now_u64.saturating_sub(started_ms) >= LEARN_TIMEOUT_MS {
                self.learn = MidiLearnState::Idle;
            }
        }

        // If learning, capture the first NoteOn or CC message.
        if let MidiLearnState::Listening { target, .. } = self.learn {
            let captured = match ev {
                MidiEvent::NoteOn { channel, note, .. } => Some(MidiMapping {
                    port_name: port_name.to_string(),
                    channel,
                    kind: MidiMsgKind::Note,
                    number: note,
                    target,
                    mode: MidiControlMode::Momentary,
                }),
                MidiEvent::Cc { channel, cc, .. } => Some(MidiMapping {
                    port_name: port_name.to_string(),
                    channel,
                    kind: MidiMsgKind::Cc,
                    number: cc,
                    target,
                    mode: if target == MidiTarget::Gain {
                        MidiControlMode::Absolute
                    } else {
                        MidiControlMode::Momentary
                    },
                }),
                MidiEvent::NoteOff { .. } | MidiEvent::Clock => None,
            };
            if let Some(m) = captured {
                self.learn = MidiLearnState::Captured(m);
            }
            return Vec::new();
        }

        let mut actions = Vec::new();
        for m in self.mappings.clone() {
            if !m.port_name.is_empty() && m.port_name != port_name {
                continue;
            }
            match (m.kind, ev) {
                (MidiMsgKind::Note, MidiEvent::NoteOn { channel, note, .. })
                    if channel == m.channel && note == m.number =>
                {
                    self.dispatch_trigger(m.target, now_u64, &mut actions);
                }
                (MidiMsgKind::Cc, MidiEvent::Cc { channel, cc, value })
                    if channel == m.channel && cc == m.number =>
                {
                    match m.target {
                        MidiTarget::Gain => {
                            let raw = value as f32 / 127.0;
                            if self.apply_soft_takeover(raw) {
                                actions.push(MidiAction::SetGain(self.current_gain));
                            }
                        }
                        other if value >= 64 => {
                            self.dispatch_trigger(other, now_u64, &mut actions);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        actions
    }

    fn dispatch_trigger(&mut self, target: MidiTarget, now_ms: u64, actions: &mut Vec<MidiAction>) {
        match target {
            MidiTarget::Cue(id) => {
                if self.allow_cue_or_go(now_ms) {
                    actions.push(MidiAction::SelectCue(id));
                }
            }
            MidiTarget::Blackout => {
                actions.push(MidiAction::SetGain(0.0));
                actions.push(MidiAction::Blackout("MIDI blackout".to_string()));
            }
            MidiTarget::Disarm => {
                actions.push(MidiAction::SetGain(0.0));
                actions.push(MidiAction::Disarm("MIDI disarm".to_string()));
            }
            MidiTarget::Gain => {
                self.current_gain = 1.0;
                actions.push(MidiAction::SetGain(1.0));
            }
            MidiTarget::TapTempo => {
                if let Some(prev) = self.last_tap_ms {
                    let dt = now_ms.saturating_sub(prev);
                    if (200..=3_000).contains(&dt) {
                        let bpm = 60_000.0 / dt as f32;
                        actions.push(MidiAction::TempoBpm(bpm));
                    }
                }
                self.last_tap_ms = Some(now_ms);
            }
            MidiTarget::TimelineGo => {
                if self.allow_cue_or_go(now_ms) {
                    actions.push(MidiAction::TimelineGo);
                }
            }
            MidiTarget::TimelineBack => actions.push(MidiAction::TimelineBack),
        }
    }

    fn allow_cue_or_go(&mut self, now_ms: u64) -> bool {
        let allowed = self
            .last_cue_or_go_ms
            .is_none_or(|t| now_ms.saturating_sub(t) >= MIDI_CUE_MIN_INTERVAL_MS);
        if allowed {
            self.last_cue_or_go_ms = Some(now_ms);
        }
        allowed
    }

    fn apply_soft_takeover(&mut self, raw: f32) -> bool {
        let raw = raw.clamp(0.0, 1.0);
        if !self.fader_caught {
            let close = (raw - self.current_gain).abs() <= TAKEOVER_EPS;
            let crossed = self.last_fader_raw.is_some_and(|prev| {
                (prev < self.current_gain && raw >= self.current_gain)
                    || (prev > self.current_gain && raw <= self.current_gain)
            });
            self.last_fader_raw = Some(raw);
            if !close && !crossed {
                return false;
            }
            self.fader_caught = true;
        }
        self.current_gain = raw;
        true
    }
}

/// Apply MIDI actions to `AppState`. Never arms, never turns LASER ON, never writes `SafetyConfig`.
pub fn apply_midi_actions(state: &AppState, actions: &[MidiAction]) {
    let now = crate::live::now_ms();
    if !actions.is_empty() {
        state.inputs.lock().unwrap().midi_last_signal_ms = Some(now);
    }
    for action in actions {
        match action {
            MidiAction::SelectCue(id) => state.trigger_cue_by(EventSource::Midi, *id),
            MidiAction::Blackout(reason) => {
                state.safety.set_midi_gain(0.0);
                state.inputs.lock().unwrap().midi_last_loss = Some(reason.clone());
                state.operator_blackout_by(EventSource::Midi, Some(reason));
            }
            MidiAction::Disarm(reason) => {
                state.safety.set_midi_gain(0.0);
                state.inputs.lock().unwrap().midi_last_loss = Some(reason.clone());
                state.disarm_by(EventSource::Midi, Some(reason));
            }
            MidiAction::SetGain(g) => state.safety.set_midi_gain(*g),
            MidiAction::TempoBpm(_) => {}
            MidiAction::TimelineGo => {
                let _ = state.timeline_command(EventSource::Midi, crate::osc::TimelineOsc::Go);
            }
            MidiAction::TimelineBack => {
                let _ = state.timeline_command(EventSource::Midi, crate::osc::TimelineOsc::Back);
            }
        }
    }
}

/// Spawn a background `midir` listener for a saved port name (off by default).
/// Polls `ports()` every 2 s to handle hotplug reconnect on WinMM/ALSA/CoreMIDI.
pub fn spawn_midi_listener(
    state: Arc<AppState>,
    engine: Arc<Mutex<MidiEngine>>,
    port_name: String,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut connected_port: Option<String> = None;
        let mut _conn: Option<midir::MidiInputConnection<()>> = None;

        loop {
            let Ok(midi_in) = midir::MidiInput::new("lasercube-control") else {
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
                    let eng = engine.clone();
                    let pname = resolved.clone();
                    match midi_in.connect(
                        &port,
                        "lasercube-midi-in",
                        move |_stamp, msg, _| {
                            let now_ms = started.elapsed().as_secs_f64() * 1000.0;
                            let actions = eng.lock().unwrap().handle_bytes(&pname, msg, now_ms);
                            apply_midi_actions(&s, &actions);
                        },
                        (),
                    ) {
                        Ok(c) => {
                            {
                                let mut inp = state.inputs.lock().unwrap();
                                inp.midi_enabled = true;
                                inp.midi_source = Some(resolved.clone());
                            }
                            state.log_event(
                                EventSource::Midi,
                                "midi",
                                format!("MIDI connected: {resolved}"),
                            );
                            connected_port = Some(resolved);
                            _conn = Some(c);
                        }
                        Err(e) => {
                            log::warn!("MIDI port '{resolved}' unavailable: {e}");
                        }
                    }
                }
                (Some(prev), None) => {
                    let msg = format!("MIDI LOST: {prev} (waiting for reconnect)");
                    state.inputs.lock().unwrap().midi_last_loss = Some(msg.clone());
                    state.log_event(EventSource::Midi, "midi", msg);
                    _conn = None;
                    connected_port = None;
                }
                _ => {}
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    })
}

/// Run a virtual MIDI output sender (Unix/macOS CoreMIDI or ALSA) for stress
/// testing `--midi-port` end-to-end with real MIDI CC 7 sweeps and 140 BPM
/// `0xF8` clock ticks.
#[cfg(unix)]
pub fn run_virtual_midi_stress(port_name: &str, seconds: u64) -> Result<(), String> {
    use midir::os::unix::VirtualOutput;
    let midi_out = midir::MidiOutput::new("lasercube-stress-midi")
        .map_err(|e| format!("midir output init failed: {e}"))?;
    let mut conn = midi_out
        .create_virtual(port_name)
        .map_err(|e| format!("failed to create virtual MIDI output '{port_name}': {e}"))?;

    let start = Instant::now();
    let dur = Duration::from_secs(seconds.max(1));
    // 140 BPM * 24 PPQN = 56 ticks/s (~17.857 ms per clock tick).
    let tick_dur = Duration::from_secs_f64(60.0 / (140.0 * 24.0));
    let mut tick: u64 = 0;
    let mut cc_val: u8 = 127;
    let mut going_down = true;
    while start.elapsed() < dur {
        let _ = conn.send(&[0xF8]);
        if tick.is_multiple_of(8) {
            let _ = conn.send(&[0xB0, 7, cc_val]);
            if going_down {
                if cc_val <= 40 {
                    going_down = false;
                } else {
                    cc_val = cc_val.saturating_sub(5);
                }
            } else if cc_val >= 122 {
                going_down = true;
            } else {
                cc_val = cc_val.saturating_add(5);
            }
        }
        tick += 1;
        std::thread::sleep(tick_dur);
    }
    Ok(())
}

#[cfg(not(unix))]
pub fn run_virtual_midi_stress(_port_name: &str, _seconds: u64) -> Result<(), String> {
    Err("virtual MIDI output ports are only supported on macOS/Linux (use loopMIDI on Windows)".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cues::default_cue_pads;
    use crate::safety::{OutputState, SafetyConfig, SafetyFilter};
    use crate::showfile::{ShowFile, FORMAT, VERSION};
    use laser_dac::LaserPoint;

    #[test]
    fn learn_note_and_cc_ignores_clock_and_persists_in_showfile() {
        let mut eng = MidiEngine::default();
        let port = "APC mini mk2";

        // Learn Cue 3 from Note On (ignoring MIDI clock 0xF8 and active sensing 0xFE).
        eng.start_learn(MidiTarget::Cue(3), 1_000);
        assert!(eng.handle_bytes(port, &[0xF8], 1_010.0).is_empty());
        assert!(eng.handle_bytes(port, &[0xFE], 1_020.0).is_empty());
        assert!(matches!(eng.learn, MidiLearnState::Listening { .. }));
        assert!(eng.handle_bytes(port, &[0x90, 36, 127], 1_050.0).is_empty());
        let m_cue = eng.confirm_learn().expect("captured cue mapping");
        assert_eq!(m_cue.kind, MidiMsgKind::Note);
        assert_eq!(m_cue.number, 36);
        assert_eq!(m_cue.target, MidiTarget::Cue(3));

        // Learn Gain from CC 7.
        eng.start_learn(MidiTarget::Gain, 2_000);
        let _ = eng.handle_bytes(port, &[0xB0, 7, 64], 2_050.0);
        let m_gain = eng.confirm_learn().expect("captured gain mapping");
        assert_eq!(m_gain.kind, MidiMsgKind::Cc);
        assert_eq!(m_gain.number, 7);
        assert_eq!(m_gain.mode, MidiControlMode::Absolute);

        // Learn Blackout from Note On 40.
        eng.start_learn(MidiTarget::Blackout, 3_000);
        let _ = eng.handle_bytes(port, &[0x90, 40, 127], 3_050.0);
        let _ = eng.confirm_learn().expect("captured blackout mapping");

        // Persist in .lcc ShowFile and round-trip through JSON parse + validation.
        let show = ShowFile {
            format: FORMAT.to_string(),
            version: VERSION,
            name: "midi-test".to_string(),
            saved_utc: "2026-12-17T16:00:00Z".to_string(),
            cues: default_cue_pads(),
            active_cue: 1,
            pps: 25_000,
            safety: SafetyConfig::default(),
            midi_mappings: eng.mappings.clone(),
            timecode_cues: Vec::new(),
            timeline: Default::default(),
        };
        let bytes = serde_json::to_vec(&show).expect("serialize showfile");
        let parsed = ShowFile::parse(&bytes).expect("parse showfile");
        assert_eq!(parsed.midi_mappings.len(), 3);
        assert_eq!(parsed.midi_mappings, eng.mappings);

        // Replay persisted mappings in a fresh engine.
        let mut reloaded = MidiEngine::new(parsed.midi_mappings);
        let acts = reloaded.handle_bytes(port, &[0x90, 36, 100], 4_000.0);
        assert_eq!(acts, vec![MidiAction::SelectCue(3)]);
    }

    #[test]
    fn soft_takeover_prevents_fader_jump_and_stays_under_master_dimmer() {
        let mut eng = MidiEngine::new(vec![MidiMapping {
            port_name: "Fader".to_string(),
            channel: 0,
            kind: MidiMsgKind::Cc,
            number: 7,
            target: MidiTarget::Gain,
            mode: MidiControlMode::Absolute,
        }]);
        eng.set_current_gain(0.5);

        // Fader left at top (127 -> 1.0) must NOT jump gain immediately.
        assert!(eng.handle_bytes("Fader", &[0xB0, 7, 127], 100.0).is_empty());
        assert!((eng.current_gain() - 0.5).abs() < 1e-6);

        // Moving down past 0.5 catches the fader cleanly.
        let caught = eng.handle_bytes("Fader", &[0xB0, 7, 60], 150.0);
        assert_eq!(caught.len(), 1);

        // Apply to AppState at 20% master dimmer: even CC 127 stays <= 20%.
        let state = AppState::new(false, 0);
        state.safety.set_dimmer(0.20);
        state.safety.set_output_state(OutputState::LaserOn);
        let max_acts = eng.handle_bytes("Fader", &[0xB0, 7, 127], 200.0);
        apply_midi_actions(&state, &max_acts);

        let mut filter = SafetyFilter::new(state.safety.clone());
        let mut pts = vec![LaserPoint::new(0.0, 0.0, 65535, 65535, 65535, 65535)];
        filter.apply(&mut pts, 25_000);
        let max_allowed = (65535.0_f32 * 0.20).round() as u16;
        assert_eq!(pts[0].intensity, max_allowed);
    }

    #[test]
    fn midi_clock_tracks_120_bpm_and_resets_on_gap() {
        let mut eng = MidiEngine::default();
        // 120 BPM = 2 beats/s * 24 PPQN = 48 ticks/s => 20.8333 ms per tick.
        let tick_ms = 60_000.0 / (120.0 * 24.0);
        let mut last_bpm = None;
        for i in 0..30 {
            let acts = eng.handle_bytes("Clock", &[0xF8], i as f64 * tick_ms);
            if let Some(MidiAction::TempoBpm(b)) = acts.first() {
                last_bpm = Some(*b);
            }
        }
        let bpm = last_bpm.expect("clock should lock tempo");
        assert!((bpm - 120.0).abs() < 1.0, "expected ~120 BPM, got {bpm}");

        // Long gap (> 1.5 s) resets clock tracking.
        let after_gap = eng.handle_bytes("Clock", &[0xF8], 10_000.0);
        assert!(after_gap.is_empty());
        assert!(eng.clock.bpm().is_none());
    }

    #[test]
    fn midi_never_arms_blackout_stays_armed_and_disarm_disarms() {
        let state = AppState::new(false, 0);
        let cfg_before = state.safety.config();
        let mut eng = MidiEngine::new(vec![
            MidiMapping {
                port_name: "Deck".to_string(),
                channel: 0,
                kind: MidiMsgKind::Note,
                number: 1,
                target: MidiTarget::Cue(2),
                mode: MidiControlMode::Momentary,
            },
            MidiMapping {
                port_name: "Deck".to_string(),
                channel: 0,
                kind: MidiMsgKind::Note,
                number: 2,
                target: MidiTarget::Blackout,
                mode: MidiControlMode::Momentary,
            },
        ]);

        // Firing cues while DISARMED never arms and never alters SafetyConfig.
        let cue_acts = eng.handle_bytes("Deck", &[0x90, 1, 127], 100.0);
        apply_midi_actions(&state, &cue_acts);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert_eq!(state.inner.lock().unwrap().active_cue, 2);
        assert_eq!(state.safety.config(), cfg_before);

        // Operator arms to LASER ON; MIDI blackout cuts the light, stays ARMED (T235).
        state.safety.set_output_state(OutputState::LaserOn);
        let bo_acts = eng.handle_bytes("Deck", &[0x90, 2, 127], 200.0);
        apply_midi_actions(&state, &bo_acts);
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        assert!(!state.safety.is_laser_on());
        assert_eq!(state.safety.midi_gain(), 0.0);

        // MIDI blackout never arms a DISARMED engine.
        state.safety.set_output_state(OutputState::Disarmed);
        apply_midi_actions(&state, &eng.handle_bytes("Deck", &[0x90, 2, 127], 300.0));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        // MIDI Disarm is the full stop.
        let mut eng2 = MidiEngine::new(vec![MidiMapping {
            port_name: "Deck".to_string(),
            channel: 0,
            kind: MidiMsgKind::Note,
            number: 3,
            target: MidiTarget::Disarm,
            mode: MidiControlMode::Momentary,
        }]);
        state.safety.set_output_state(OutputState::LaserOn);
        apply_midi_actions(&state, &eng2.handle_bytes("Deck", &[0x90, 3, 127], 400.0));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    #[test]
    fn timeline_go_and_back_are_learnable_and_never_arm() {
        let mut eng = MidiEngine::default();
        eng.start_learn(MidiTarget::TimelineGo, 1_000);
        let _ = eng.handle_bytes("Deck", &[0x90, 50, 127], 1_050.0);
        let go = eng.confirm_learn().expect("GO mapping");
        assert_eq!(go.target, MidiTarget::TimelineGo);

        eng.start_learn(MidiTarget::TimelineBack, 2_000);
        let _ = eng.handle_bytes("Deck", &[0x90, 51, 127], 2_050.0);
        let back = eng.confirm_learn().expect("BACK mapping");
        assert_eq!(back.target, MidiTarget::TimelineBack);

        let mut armed_try = MidiEngine::new(vec![go, back]);
        assert_eq!(
            armed_try.handle_bytes("Deck", &[0x90, 50, 127], 3_000.0),
            vec![MidiAction::TimelineGo]
        );
        // GO shares the cue floor: a second GO inside 100 ms is dropped.
        assert!(armed_try.handle_bytes("Deck", &[0x90, 50, 127], 3_050.0).is_empty());
        assert_eq!(
            armed_try.handle_bytes("Deck", &[0x90, 51, 127], 3_060.0),
            vec![MidiAction::TimelineBack]
        );

        let state = AppState::new(false, 0);
        apply_midi_actions(&state, &[MidiAction::TimelineGo, MidiAction::TimelineBack]);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(!state.safety.is_laser_on());
    }
}
