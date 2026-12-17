//! v1.5 groundwork (T107): a tap-tempo clock.
//!
//! The clock only keeps time. Nothing reads it to change output yet; a later
//! audio-reactive or beat-synced source will plug in through the T46
//! modulation seam, under the same rule: timing only, never arming,
//! brightness, colour or geometry.

use serde::Serialize;

pub const BPM_MIN: f32 = 40.0;
pub const BPM_MAX: f32 = 240.0;
/// A gap longer than this starts a new tap run (old taps are dropped).
pub const TAP_RESET_MS: u64 = 2000;
/// Taps averaged for the tempo.
const TAP_WINDOW: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct TempoSnapshot {
    /// Beats per minute, or `None` until set or tapped.
    pub bpm: Option<f32>,
    /// Position inside the current beat, 0.0..1.0 (0 = on the beat).
    pub beat_phase: Option<f32>,
    /// Taps in the current run.
    pub taps: usize,
}

#[derive(Clone, Debug, Default)]
pub struct TapTempo {
    taps: Vec<u64>,
    bpm: Option<f32>,
    /// Engine time (ms) of a beat; phase is measured from here.
    anchor_ms: u64,
}

impl TapTempo {
    /// Register a tap at `now_ms`. Returns the tempo once two or more taps
    /// land within range. A tap is always a downbeat.
    pub fn tap(&mut self, now_ms: u64) -> Option<f32> {
        if let Some(&last) = self.taps.last() {
            if now_ms <= last || now_ms - last > TAP_RESET_MS {
                self.taps.clear();
            }
        }
        self.taps.push(now_ms);
        if self.taps.len() > TAP_WINDOW {
            self.taps.remove(0);
        }
        self.anchor_ms = now_ms;
        if self.taps.len() >= 2 {
            let span = (self.taps[self.taps.len() - 1] - self.taps[0]) as f32;
            let bpm = 60_000.0 * (self.taps.len() - 1) as f32 / span;
            if (BPM_MIN..=BPM_MAX).contains(&bpm) {
                self.bpm = Some(bpm);
            }
        }
        self.bpm
    }

    /// Set the tempo directly. Out-of-range or non-finite values are refused
    /// and leave the clock unchanged.
    pub fn set_bpm(&mut self, bpm: f32, now_ms: u64) -> Result<f32, String> {
        if !bpm.is_finite() || !(BPM_MIN..=BPM_MAX).contains(&bpm) {
            return Err(format!("BPM must be {BPM_MIN} to {BPM_MAX}"));
        }
        self.bpm = Some(bpm);
        self.anchor_ms = now_ms;
        self.taps.clear();
        Ok(bpm)
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn beat_phase(&self, now_ms: u64) -> Option<f32> {
        let bpm = self.bpm?;
        let beat_ms = 60_000.0 / bpm as f64;
        let since = now_ms.saturating_sub(self.anchor_ms) as f64;
        Some(((since / beat_ms).fract()) as f32)
    }

    pub fn snapshot(&self, now_ms: u64) -> TempoSnapshot {
        let taps = match self.taps.last() {
            Some(&last) if now_ms.saturating_sub(last) <= TAP_RESET_MS => self.taps.len(),
            _ => 0,
        };
        TempoSnapshot { bpm: self.bpm, beat_phase: self.beat_phase(now_ms), taps }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap_at(t: &mut TapTempo, bpm: f32, n: usize, start: u64) -> Option<f32> {
        let gap = (60_000.0 / bpm) as u64;
        let mut out = None;
        for i in 0..n {
            out = t.tap(start + i as u64 * gap);
        }
        out
    }

    #[test]
    fn four_taps_at_140_read_140() {
        let mut t = TapTempo::default();
        let bpm = tap_at(&mut t, 140.0, 4, 10_000).unwrap();
        assert!((bpm - 140.0).abs() <= 1.0, "{bpm}");
    }

    #[test]
    fn stale_taps_start_a_new_run() {
        let mut t = TapTempo::default();
        tap_at(&mut t, 140.0, 4, 0);
        // 2.5 s later the old run is gone; two taps at 90 BPM set 90.
        let bpm = tap_at(&mut t, 90.0, 2, 3 * 428 + 2_500).unwrap();
        assert!((bpm - 90.0).abs() <= 1.0, "{bpm}");
        assert_eq!(t.snapshot(3 * 428 + 2_500 + 667 + 2_001).taps, 0);
    }

    #[test]
    fn out_of_range_is_rejected() {
        let mut t = TapTempo::default();
        assert!(t.set_bpm(20.0, 0).is_err());
        assert!(t.set_bpm(300.0, 0).is_err());
        assert!(t.set_bpm(f32::NAN, 0).is_err());
        assert_eq!(t.snapshot(0).bpm, None);
        // Taps faster than 240 BPM don't set a tempo either.
        assert_eq!(tap_at(&mut t, 400.0, 4, 0), None);
        assert_eq!(t.set_bpm(128.0, 0), Ok(128.0));
        assert_eq!(tap_at(&mut t, 400.0, 4, 5_000), Some(128.0));
    }

    #[test]
    fn beat_phase_runs_from_the_last_tap() {
        let mut t = TapTempo::default();
        t.set_bpm(120.0, 1_000).unwrap();
        assert_eq!(t.beat_phase(1_000), Some(0.0));
        assert!((t.beat_phase(1_250).unwrap() - 0.5).abs() < 1e-6);
        assert!((t.beat_phase(1_500).unwrap()).abs() < 1e-6);
    }
}
