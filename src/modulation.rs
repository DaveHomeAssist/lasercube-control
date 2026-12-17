//! v1.5 modulation seam (T46 + T113): timing and geometry modulation only.
//!
//! Safety boundary:
//! - A modulation source may only move pattern *timing* (phase, rotation speed),
//!   *geometry* (rotation, scale pulse inside `-1..=1`, always clipped by
//!   `SafetyFilter` afterwards), and Show cue advance on beat.
//! - It NEVER touches arming, brightness up, colour balance, or `SafetyConfig`.
//!   Brightness stays strictly under the T110 down-only `audio_gain` inside
//!   `SafetyFilter::apply`.

use crate::audio::SharedAudio;
use laser_dac::LaserPoint;
use std::f32::consts::TAU;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};

/// One reading from a modulation source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modulation {
    /// Overall level, 0.0..=1.0 (for example audio RMS).
    pub level: f32,
    /// True on a detected beat.
    pub beat: bool,
}

impl Modulation {
    pub const NEUTRAL: Modulation = Modulation {
        level: 0.0,
        beat: false,
    };
}

/// Geometry and timing modulation for one Show frame (T113).
/// Intentionally contains NO brightness or arm fields.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SceneModulation {
    /// Additive phase offset in cycles (`0.0` when static/silent).
    pub phase_offset: f32,
    /// Scale pulse multiplier clamped to `0.5..=1.25` (`1.0` when static/silent).
    pub scale_pulse: f32,
    /// Rotation angle in radians around `(0, 0)` (`0.0` when static/silent).
    pub rotation_rad: f32,
}

impl SceneModulation {
    pub const NEUTRAL: SceneModulation = SceneModulation {
        phase_offset: 0.0,
        scale_pulse: 1.0,
        rotation_rad: 0.0,
    };
}

pub trait ModulationSource: Send + Sync {
    /// Current reading at `now_ms` (engine clock).
    fn read(&self, now_ms: u64) -> Modulation;

    /// The phase a Show pattern is drawn at, given the engine's own phase
    /// (0.0..1.0). The default keeps it unchanged.
    fn shape_phase(&self, base_phase: f32, _m: Modulation) -> f32 {
        base_phase
    }

    /// Geometry and timing modulation for the current frame (T113).
    /// Default is neutral (leaves v1 `NoModulation` byte-identical).
    fn scene(&self, _now_ms: u64) -> SceneModulation {
        SceneModulation::NEUTRAL
    }

    /// Returns true once when a beat/onset requests advancing to the next Show cue.
    fn take_cue_advance(&self) -> bool {
        false
    }

    /// Set how many beats/onsets trigger a Show cue advance (`0` = off).
    fn set_cue_advance_every_beats(&self, _beats: u64) {}

    /// Current beat cadence for Show cue advance (`0` = off).
    fn cue_advance_every_beats(&self) -> u64 {
        0
    }
}

/// The neutral source (default when audio modulation is off): never changes a frame.
pub struct NoModulation;

impl ModulationSource for NoModulation {
    fn read(&self, _now_ms: u64) -> Modulation {
        Modulation::NEUTRAL
    }
}

/// Apply a source to the engine phase, keeping the result in 0.0..1.0 so a
/// misbehaving source can't hand a pattern NaN or an out-of-range phase.
pub fn modulated_phase(src: &dyn ModulationSource, base_phase: f32, now_ms: u64) -> f32 {
    let m = src.read(now_ms);
    let sm = src.scene(now_ms);
    let offset = if sm.phase_offset.is_finite() {
        sm.phase_offset
    } else {
        0.0
    };
    let p = src.shape_phase(base_phase, m) + offset;
    if p.is_finite() {
        p.rem_euclid(1.0)
    } else {
        base_phase
    }
}

/// Apply geometry-only modulation (scale pulse + rotation) to Show points.
/// NEVER modifies `r`, `g`, `b`, or `intensity`. `SafetyFilter` runs afterwards
/// to enforce keep-in zone, keep-out masks, dwell guard, and master dimmer.
pub fn apply_scene_geometry(points: &mut [LaserPoint], sm: SceneModulation) {
    let scale = if sm.scale_pulse.is_finite() {
        sm.scale_pulse.clamp(0.5, 1.25)
    } else {
        1.0
    };
    let rot = if sm.rotation_rad.is_finite() {
        sm.rotation_rad
    } else {
        0.0
    };
    if (scale - 1.0).abs() < 1e-6 && rot.abs() < 1e-6 {
        return;
    }
    let (s, c) = rot.sin_cos();
    for p in points.iter_mut() {
        let rx = p.x * c - p.y * s;
        let ry = p.x * s + p.y * c;
        p.x = (rx * scale).clamp(-1.0, 1.0);
        p.y = (ry * scale).clamp(-1.0, 1.0);
    }
}

/// Configuration for `AudioSceneModulation` (T113).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioSceneConfig {
    /// Scale pulse depth driven by sub-bass (0.0..=0.25).
    pub scale_pulse_amount: f32,
    /// Rotation speed multiplier in rad/s at full mid+high energy.
    pub rotation_speed_rad_s: f32,
    /// Advance Show cue pad every N detected onsets (`0` disables cue advance).
    pub cue_advance_every_beats: u64,
}

impl Default for AudioSceneConfig {
    fn default() -> Self {
        Self {
            scale_pulse_amount: 0.20,
            rotation_speed_rad_s: 1.5,
            cue_advance_every_beats: 1,
        }
    }
}

/// Audio-driven scene modulation through the T46 seam (T113).
/// Drives rotation speed, scale pulse, and Show cue advance on beat.
/// On silence, returns `SceneModulation::NEUTRAL` (scene stays static).
pub struct AudioSceneModulation {
    audio: SharedAudio,
    cfg: AudioSceneConfig,
    cue_advance_every_beats: AtomicU64,
    last_ms: AtomicU64,
    angle_bits: AtomicU32,
    last_onset_seq: AtomicU64,
    onset_accum: AtomicU64,
    pending_advance: AtomicBool,
}

impl AudioSceneModulation {
    pub fn new(audio: SharedAudio, cfg: AudioSceneConfig) -> Self {
        Self {
            audio,
            cue_advance_every_beats: AtomicU64::new(cfg.cue_advance_every_beats),
            cfg,
            last_ms: AtomicU64::new(0),
            angle_bits: AtomicU32::new(0.0_f32.to_bits()),
            last_onset_seq: AtomicU64::new(0),
            onset_accum: AtomicU64::new(0),
            pending_advance: AtomicBool::new(false),
        }
    }

    fn poll_onsets(&self, onset_seq: u64) -> bool {
        let prev = self.last_onset_seq.swap(onset_seq, Ordering::SeqCst);
        if onset_seq > prev {
            let delta = onset_seq - prev;
            let every = self.cue_advance_every_beats.load(Ordering::SeqCst);
            if every > 0 {
                let acc = self.onset_accum.fetch_add(delta, Ordering::SeqCst) + delta;
                if acc >= every {
                    self.onset_accum.store(acc % every, Ordering::SeqCst);
                    self.pending_advance.store(true, Ordering::SeqCst);
                }
            }
            return true;
        }
        false
    }
}

impl ModulationSource for AudioSceneModulation {
    fn read(&self, _now_ms: u64) -> Modulation {
        let snap = self.audio.snapshot();
        if !snap.active || snap.silent {
            return Modulation::NEUTRAL;
        }
        let beat = self.poll_onsets(snap.onset_seq);
        Modulation {
            level: snap.gain.clamp(0.0, 1.0),
            beat,
        }
    }

    fn scene(&self, now_ms: u64) -> SceneModulation {
        let snap = self.audio.snapshot();
        if !snap.active || snap.silent {
            self.last_ms.store(now_ms, Ordering::Relaxed);
            return SceneModulation::NEUTRAL;
        }
        self.poll_onsets(snap.onset_seq);

        let prev_ms = self.last_ms.swap(now_ms, Ordering::Relaxed);
        let dt_s = if prev_ms == 0 || now_ms <= prev_ms {
            0.0
        } else {
            ((now_ms - prev_ms) as f32 / 1000.0).min(0.25)
        };

        let energy = ((snap.mid + snap.high) * 0.5).clamp(0.0, 1.0);
        let prev_angle = f32::from_bits(self.angle_bits.load(Ordering::Relaxed));
        let next_angle = (prev_angle + energy * self.cfg.rotation_speed_rad_s * dt_s).rem_euclid(TAU);
        self.angle_bits.store(next_angle.to_bits(), Ordering::Relaxed);

        let pulse_depth = self.cfg.scale_pulse_amount.clamp(0.0, 0.25);
        let scale_pulse = (1.0 + snap.sub_bass.clamp(0.0, 1.0) * pulse_depth).clamp(0.5, 1.25);

        SceneModulation {
            phase_offset: (next_angle / TAU).rem_euclid(1.0),
            scale_pulse,
            rotation_rad: next_angle,
        }
    }

    fn take_cue_advance(&self) -> bool {
        let snap = self.audio.snapshot();
        if snap.active && !snap.silent {
            self.poll_onsets(snap.onset_seq);
        }
        if self.cue_advance_every_beats.load(Ordering::SeqCst) == 0 {
            self.pending_advance.store(false, Ordering::SeqCst);
            return false;
        }
        self.pending_advance.swap(false, Ordering::SeqCst)
    }

    fn set_cue_advance_every_beats(&self, beats: u64) {
        self.cue_advance_every_beats.store(beats, Ordering::SeqCst);
        if beats == 0 {
            self.onset_accum.store(0, Ordering::SeqCst);
            self.pending_advance.store(false, Ordering::SeqCst);
        }
    }

    fn cue_advance_every_beats(&self) -> u64 {
        self.cue_advance_every_beats.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_modulation_leaves_the_phase_alone() {
        for i in 0..100 {
            let base = i as f32 / 100.0;
            assert_eq!(modulated_phase(&NoModulation, base, i * 7), base);
        }
    }

    struct Wild(f32);
    impl ModulationSource for Wild {
        fn read(&self, _: u64) -> Modulation {
            Modulation {
                level: 1.0,
                beat: true,
            }
        }
        fn shape_phase(&self, _: f32, _: Modulation) -> f32 {
            self.0
        }
    }

    #[test]
    fn a_misbehaving_source_is_kept_in_range() {
        assert_eq!(modulated_phase(&Wild(f32::NAN), 0.3, 0), 0.3);
        assert_eq!(modulated_phase(&Wild(f32::INFINITY), 0.3, 0), 0.3);
        let p = modulated_phase(&Wild(-2.25), 0.3, 0);
        assert!((p - 0.75).abs() < 1e-6, "{p}");
        assert!((0.0..1.0).contains(&modulated_phase(&Wild(7.5), 0.3, 0)));
    }
}
