//! v1.5 groundwork (T46): the seam an audio-reactive source will plug into.
//!
//! No audio code exists yet and nothing here is active: the engine always runs
//! with [`NoModulation`], which leaves every frame exactly as it was.
//!
//! Safety boundary for whatever comes later: a modulation source may only move
//! pattern *timing* (the phase a cue is drawn at). It never touches arming,
//! brightness, colour or geometry limits; those stay with `SafetyFilter`, the
//! master dimmer and the operator's two-step ARM.

/// One reading from a modulation source.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Modulation {
    /// Overall level, 0.0..=1.0 (for example audio RMS). Unused in v1.
    pub level: f32,
    /// True on a detected beat. Unused in v1.
    pub beat: bool,
}

impl Modulation {
    pub const NEUTRAL: Modulation = Modulation { level: 0.0, beat: false };
}

pub trait ModulationSource: Send + Sync {
    /// Current reading at `now_ms` (engine clock).
    fn read(&self, now_ms: u64) -> Modulation;

    /// The phase a Show pattern is drawn at, given the engine's own phase
    /// (0.0..1.0). The default keeps it unchanged.
    fn shape_phase(&self, base_phase: f32, _m: Modulation) -> f32 {
        base_phase
    }
}

/// The only source in v1: always neutral, never changes a frame.
pub struct NoModulation;

impl ModulationSource for NoModulation {
    fn read(&self, _now_ms: u64) -> Modulation {
        Modulation::NEUTRAL
    }
}

/// Apply a source to the engine phase, keeping the result in 0.0..1.0 so a
/// misbehaving source can't hand a pattern NaN or an out-of-range phase.
pub fn modulated_phase(src: &dyn ModulationSource, base_phase: f32, now_ms: u64) -> f32 {
    let p = src.shape_phase(base_phase, src.read(now_ms));
    if p.is_finite() {
        p.rem_euclid(1.0)
    } else {
        base_phase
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
            Modulation { level: 1.0, beat: true }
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
