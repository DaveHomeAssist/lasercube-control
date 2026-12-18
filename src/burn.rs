//! Separately gated Burn / Engraving Mode controller.
//!
//! Safety invariants:
//! - Boots disabled (`gate_confirmed = false`, `status = Idle`).
//! - Framing Preview enforces low-power cap (`<= 5%`).
//! - Hard job watchdog timer (`max_job_secs`) automatically aborts and blackouts.

use serde::{Deserialize, Serialize};
use std::time::Instant;

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BeamSpectrum {
    #[default]
    BlueOnly445nm,
    FullRgb,
}

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BurnStatus {
    #[default]
    Idle,
    FramingPreview,
    Running,
    Cooldown,
    Completed,
    Aborted,
    /// T100: job held mid-pass, output blanked. Resume needs a fresh
    /// low-power re-frame (LASER ON for `MIN_FRAMING_SECS`).
    Paused,
}

/// T64: framing used to be 5% *of the dimmer* (6/255 at 50%), too dim to see.
/// It is now an absolute level: 12% of full output (31/255 green), above the
/// lowest level the camera saw lit in the 12-17 sweep (26/255), and still
/// capped by the master dimmer, so it is never brighter than Show output.
pub const FRAMING_LEVEL_DEFAULT: f32 = 0.12;
pub const FRAMING_LEVEL_MIN: f32 = 0.04;
pub const FRAMING_LEVEL_MAX: f32 = 0.15;

/// T22 (Dave, 2026-12-18): hard Burn speed floor, in field units/s. The engine
/// never plans or runs a job slower than this, whatever was requested. About
/// 1.2 mm/s at the estimated 60 mm per unit with the 25 cm burn lens
/// (unmeasured; restate as about 1 mm/s once mm per unit is measured).
pub const BURN_SPEED_MIN: f32 = 0.02;
/// T22: below this (and at or above `BURN_SPEED_MIN`) the speed is allowed
/// but flagged slow: smoulder and flare-up risk, stay with the job.
pub const BURN_SPEED_WARN: f32 = 0.05;
/// Fastest Burn speed, in field units/s.
pub const BURN_SPEED_MAX: f32 = 2.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BurnConfig {
    pub spectrum: BeamSpectrum,
    pub speed_units_per_sec: f32,
    pub passes: u32,
    pub cooldown_secs: f32,
    pub max_job_secs: f32,
    /// Framing outline level as an absolute fraction of full output (T64),
    /// never brighter than the master dimmer.
    pub framing_power_cap: f32,
    /// Hatch-fill scan line spacing in field units (T106). `0` = outlines only.
    #[serde(default)]
    pub hatch_spacing: f32,
    /// Hatch-fill scan line angle in degrees (T106).
    #[serde(default)]
    pub hatch_angle_deg: f32,
}

impl Default for BurnConfig {
    fn default() -> Self {
        Self {
            spectrum: BeamSpectrum::BlueOnly445nm,
            speed_units_per_sec: 0.15,
            passes: 1,
            cooldown_secs: 3.0,
            max_job_secs: 60.0,
            framing_power_cap: FRAMING_LEVEL_DEFAULT,
            hatch_spacing: 0.0,
            hatch_angle_deg: 0.0,
        }
    }
}

impl BurnConfig {
    /// T22 warning band: slow enough to smoulder or flare, still allowed.
    pub fn speed_is_slow(&self) -> bool {
        crate::svg_path::clamp_burn_speed(self.speed_units_per_sec) < BURN_SPEED_WARN
    }

    pub fn sanitized(mut self) -> Self {
        self.speed_units_per_sec = crate::svg_path::clamp_burn_speed(self.speed_units_per_sec);
        self.passes = self.passes.clamp(1, 20);
        self.cooldown_secs = self.cooldown_secs.clamp(0.5, 60.0);
        self.max_job_secs = self.max_job_secs.clamp(5.0, 300.0);
        self.framing_power_cap = self.framing_power_cap.clamp(FRAMING_LEVEL_MIN, FRAMING_LEVEL_MAX);
        // T106: 0 (or junk) = fill off; otherwise 0.002..=0.2 field units.
        self.hatch_spacing = if self.hatch_spacing.is_finite() && self.hatch_spacing > 0.0 {
            self.hatch_spacing.clamp(0.002, 0.2)
        } else {
            0.0
        };
        self.hatch_angle_deg = if self.hatch_angle_deg.is_finite() {
            self.hatch_angle_deg.clamp(-90.0, 90.0)
        } else {
            0.0
        };
        self
    }
}

/// Lit framing time required before Start Burn is accepted.
pub const MIN_FRAMING_SECS: f32 = 2.0;

#[derive(Clone, Debug, Serialize)]
pub struct BurnSnapshot {
    pub gate_confirmed: bool,
    pub status: BurnStatus,
    pub config: BurnConfig,
    pub current_pass: u32,
    pub elapsed_secs: f32,
    /// Seconds the framing outline has been shown with LASER ON.
    pub framing_secs: f32,
    pub framing_required_secs: f32,
    /// True once Start Burn will be accepted. Also true when a paused job
    /// has finished its re-frame and Resume will be accepted.
    pub framing_ready: bool,
    /// True while a paused job is showing its low-power re-frame.
    pub reframing: bool,
    /// Progress through the current pass (`0.0..=1.0`).
    pub pass_progress: f32,
    pub cooldown_left_secs: f32,
    /// Whole-job estimate (T99): passes x one pass + the cooldowns between
    /// them. `None` until a path is loaded.
    pub estimate_secs: Option<f32>,
    /// Time left while a job runs or cools down (lit time only, like passes).
    pub remaining_secs: Option<f32>,
}

/// Whole-job time for `passes` passes of `pass_secs` with `cooldown_secs` between them.
pub fn estimate_job_secs(pass_secs: f32, passes: u32, cooldown_secs: f32) -> f32 {
    let n = passes.max(1) as f32;
    n * pass_secs.max(0.0) + (n - 1.0) * cooldown_secs.max(0.0)
}

pub struct BurnController {
    pub gate_confirmed: bool,
    pub status: BurnStatus,
    pub config: BurnConfig,
    pub current_pass: u32,
    pub started_at: Option<Instant>,
    framing_lit_secs: f32,
    pass_lit_secs: f32,
    pass_secs: f32,
    cooldown_left_secs: f32,
    /// T100: phase to return to on resume (Running or Cooldown).
    paused_from: Option<BurnStatus>,
    paused_at: Option<Instant>,
    /// True while the paused job shows its low-power re-frame outline.
    pub reframing: bool,
    reframe_lit_secs: f32,
}

impl Default for BurnController {
    fn default() -> Self {
        Self {
            gate_confirmed: false,
            status: BurnStatus::Idle,
            config: BurnConfig::default(),
            current_pass: 0,
            started_at: None,
            framing_lit_secs: 0.0,
            pass_lit_secs: 0.0,
            pass_secs: 0.0,
            cooldown_left_secs: 0.0,
            paused_from: None,
            paused_at: None,
            reframing: false,
            reframe_lit_secs: 0.0,
        }
    }
}

impl BurnController {
    pub fn abort(&mut self) {
        self.status = BurnStatus::Aborted;
        self.started_at = None;
        self.framing_lit_secs = 0.0;
        self.clear_pause();
    }

    fn clear_pause(&mut self) {
        self.paused_from = None;
        self.paused_at = None;
        self.reframing = false;
        self.reframe_lit_secs = 0.0;
    }

    /// A job exists (running, cooling down or paused): artwork must not change under it.
    pub fn has_job(&self) -> bool {
        self.is_job_active() || self.status == BurnStatus::Paused
    }

    /// T100: hold the job where it is. Output is blank from the next frame;
    /// pass progress and cooldown time are kept.
    pub fn pause(&mut self) -> Result<(), String> {
        if !self.is_job_active() {
            return Err("Pause refused: no burn job is running".into());
        }
        self.paused_from = Some(self.status);
        self.paused_at = Some(Instant::now());
        self.status = BurnStatus::Paused;
        self.reframing = false;
        self.reframe_lit_secs = 0.0;
        Ok(())
    }

    /// T100: show the low-power outline while paused (re-check alignment).
    pub fn start_reframe(&mut self) -> Result<(), String> {
        if self.status != BurnStatus::Paused {
            return Err("Re-frame refused: the job is not paused".into());
        }
        self.reframing = true;
        self.reframe_lit_secs = 0.0;
        Ok(())
    }

    pub fn reframe_ready(&self) -> bool {
        self.status == BurnStatus::Paused && self.reframing && self.reframe_lit_secs >= MIN_FRAMING_SECS
    }

    /// T100: continue from the held position, only after a fresh re-frame.
    /// The job watchdog does not count the paused time.
    pub fn resume(&mut self) -> Result<(), String> {
        if self.status != BurnStatus::Paused {
            return Err("Resume refused: the job is not paused".into());
        }
        if !self.reframe_ready() {
            return Err(format!(
                "Resume refused: run the low-power re-frame with LASER ON for at least {MIN_FRAMING_SECS:.0} s first"
            ));
        }
        if let (Some(t0), Some(p)) = (self.started_at, self.paused_at) {
            self.started_at = Some(t0 + p.elapsed());
        }
        self.status = self.paused_from.unwrap_or(BurnStatus::Running);
        self.clear_pause();
        Ok(())
    }

    pub fn reset_idle(&mut self) {
        self.status = BurnStatus::Idle;
        self.current_pass = 0;
        self.started_at = None;
        self.framing_lit_secs = 0.0;
        self.pass_lit_secs = 0.0;
        self.cooldown_left_secs = 0.0;
        self.clear_pause();
    }

    /// Back to Idle with the safety gate cleared (mode switch).
    pub fn reset_gate(&mut self) {
        self.reset_idle();
        self.gate_confirmed = false;
    }

    pub fn is_job_active(&self) -> bool {
        matches!(self.status, BurnStatus::Running | BurnStatus::Cooldown)
    }

    /// Start the low-power framing outline. Needs the gate, and never
    /// interrupts a running job (Stop it first).
    pub fn start_framing(&mut self) -> Result<(), String> {
        if !self.gate_confirmed {
            return Err("Framing refused: confirm the Burn safety gate first".into());
        }
        if self.has_job() {
            return Err("Framing refused: a burn job is running or paused (Stop it first, or use Re-frame while paused)".into());
        }
        self.status = BurnStatus::FramingPreview;
        self.started_at = Some(Instant::now());
        self.framing_lit_secs = 0.0;
        Ok(())
    }

    /// The artwork changed: any framing already shown no longer matches it.
    pub fn invalidate_framing(&mut self) {
        self.framing_lit_secs = 0.0;
    }

    pub fn framing_ready(&self) -> bool {
        self.gate_confirmed
            && self.status == BurnStatus::FramingPreview
            && self.framing_lit_secs >= MIN_FRAMING_SECS
    }

    /// Start pass 1 for a job whose single pass takes `pass_secs` (T108).
    /// Refused, with both times in the message, when the planned job
    /// (passes, plus cooldowns between them) can't finish inside
    /// `max_job_secs`, so the job watchdog never has to stop it halfway.
    pub fn start_burn_planned(&mut self, pass_secs: f32) -> Result<(), String> {
        if self.gate_confirmed && self.framing_ready() {
            let c = &self.config;
            let planned = estimate_job_secs(pass_secs, c.passes, c.cooldown_secs);
            if !pass_secs.is_finite() || !planned.is_finite() || planned > c.max_job_secs {
                return Err(format!(
                    "Start refused: this job needs about {planned:.0} s ({} pass(es) of {pass_secs:.1} s plus cooldowns) but the job limit is {:.0} s. Raise the job limit, cut passes or speed it up",
                    c.passes, c.max_job_secs
                ));
            }
        }
        self.start_burn()
    }

    /// Start pass 1. Only accepted straight from a framing preview that has
    /// been visible (LASER ON) for at least `MIN_FRAMING_SECS`.
    pub fn start_burn(&mut self) -> Result<(), String> {
        if !self.gate_confirmed {
            return Err("Start refused: confirm the Burn safety gate first".into());
        }
        if !self.framing_ready() {
            return Err(format!(
                "Start refused: run the Framing preview with LASER ON for at least {MIN_FRAMING_SECS:.0} s first"
            ));
        }
        self.status = BurnStatus::Running;
        self.current_pass = 1;
        self.pass_lit_secs = 0.0;
        self.cooldown_left_secs = 0.0;
        self.started_at = Some(Instant::now());
        Ok(())
    }

    /// Advance framing, pass and cooldown timers by `dt` seconds.
    ///
    /// `pass_secs` is how long one full traverse of the planned path takes at
    /// the current PPS. Framing and pass time only count while `laser_on`, so a
    /// pass is complete only once the whole path was actually emitted.
    /// Returns an operator event when the job changes phase.
    pub fn tick(&mut self, dt: f32, laser_on: bool, pass_secs: f32) -> Option<String> {
        let dt = dt.max(0.0);
        self.pass_secs = pass_secs.max(0.0);
        match self.status {
            BurnStatus::FramingPreview if laser_on => {
                self.framing_lit_secs += dt;
                None
            }
            BurnStatus::Paused if laser_on && self.reframing => {
                self.reframe_lit_secs += dt;
                None
            }
            BurnStatus::Running => {
                if laser_on {
                    self.pass_lit_secs += dt;
                }
                if self.pass_lit_secs < self.pass_secs {
                    return None;
                }
                let total = self.config.passes.max(1);
                if self.current_pass < total {
                    self.status = BurnStatus::Cooldown;
                    self.cooldown_left_secs = self.config.cooldown_secs;
                    Some(format!(
                        "Pass {}/{} complete, cooling down {:.1} s",
                        self.current_pass, total, self.config.cooldown_secs
                    ))
                } else {
                    self.status = BurnStatus::Completed;
                    self.started_at = None;
                    Some(format!("Burn complete ({total} pass{})", if total == 1 { "" } else { "es" }))
                }
            }
            BurnStatus::Cooldown => {
                self.cooldown_left_secs -= dt;
                if self.cooldown_left_secs > 0.0 {
                    return None;
                }
                self.cooldown_left_secs = 0.0;
                self.current_pass += 1;
                self.pass_lit_secs = 0.0;
                self.status = BurnStatus::Running;
                Some(format!("Pass {}/{} started", self.current_pass, self.config.passes.max(1)))
            }
            _ => None,
        }
    }

    /// Returns true if the hard job watchdog timer has expired.
    pub fn check_watchdog_expired(&mut self) -> bool {
        if self.is_job_active() {
            if let Some(t0) = self.started_at {
                if t0.elapsed().as_secs_f32() >= self.config.max_job_secs {
                    self.abort();
                    return true;
                }
            }
        }
        false
    }

    pub fn snapshot(&self) -> BurnSnapshot {
        self.snapshot_with(self.pass_secs)
    }

    /// Time left in the job for a pass of `pass_secs`, or `None` when no job runs.
    pub fn remaining_secs(&self, pass_secs: f32) -> Option<f32> {
        let total = self.config.passes.max(1);
        let cool = self.config.cooldown_secs.max(0.0);
        let after = total.saturating_sub(self.current_pass) as f32;
        let rest = after * (pass_secs + cool);
        match self.status {
            BurnStatus::Running => Some((pass_secs - self.pass_lit_secs).max(0.0) + rest),
            BurnStatus::Cooldown => Some(self.cooldown_left_secs.max(0.0) + pass_secs + (after - 1.0).max(0.0) * (pass_secs + cool)),
            _ => None,
        }
    }

    /// Snapshot with the planned pass time from the caller (known before a
    /// job starts, so the estimate shows while framing).
    pub fn snapshot_with(&self, pass_secs: f32) -> BurnSnapshot {
        let has_path = pass_secs > 0.0;
        BurnSnapshot {
            estimate_secs: has_path.then(|| estimate_job_secs(pass_secs, self.config.passes, self.config.cooldown_secs)),
            remaining_secs: if has_path { self.remaining_secs(pass_secs) } else { None },
            gate_confirmed: self.gate_confirmed,
            status: self.status,
            config: self.config.clone(),
            current_pass: self.current_pass,
            elapsed_secs: self.started_at.map(|t| t.elapsed().as_secs_f32()).unwrap_or(0.0),
            framing_secs: if self.reframing { self.reframe_lit_secs } else { self.framing_lit_secs },
            framing_required_secs: MIN_FRAMING_SECS,
            framing_ready: self.framing_ready() || self.reframe_ready(),
            reframing: self.reframing,
            pass_progress: match self.status {
                BurnStatus::Running if self.pass_secs > 0.0 => {
                    (self.pass_lit_secs / self.pass_secs).clamp(0.0, 1.0)
                }
                BurnStatus::Cooldown | BurnStatus::Completed => 1.0,
                _ => 0.0,
            },
            cooldown_left_secs: self.cooldown_left_secs,
        }
    }
}

#[cfg(test)]
mod tests {

    /// T22: configs below 0.02 units/s are raised to the floor, and the
    /// 0.02 to 0.05 band is flagged slow.
    #[test]
    fn burn_speed_floor_is_hard_and_slow_band_is_flagged() {
        let at = |v: f32| BurnConfig { speed_units_per_sec: v, ..BurnConfig::default() }.sanitized();
        assert_eq!(at(0.01).speed_units_per_sec, BURN_SPEED_MIN);
        assert_eq!(at(0.0).speed_units_per_sec, BURN_SPEED_MIN);
        assert_eq!(at(f32::NAN).speed_units_per_sec, BURN_SPEED_MIN);
        assert_eq!(at(0.15).speed_units_per_sec, 0.15, "default honoured");
        assert!(at(0.02).speed_is_slow());
        assert!(at(0.049).speed_is_slow());
        assert!(!at(0.05).speed_is_slow());
        assert!(!BurnConfig::default().speed_is_slow());
    }

    use super::*;

    #[test]
    fn start_is_refused_when_the_plan_overruns_the_job_limit() {
        let mut b = gated();
        b.config = BurnConfig { passes: 2, cooldown_secs: 5.0, max_job_secs: 60.0, ..BurnConfig::default() }.sanitized();
        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        // 2 x 30 s + 5 s cooldown = 65 s > 60 s.
        let e = b.start_burn_planned(30.0).unwrap_err();
        assert!(e.contains("65 s") && e.contains("60 s"), "{e}");
        assert_eq!(b.status, BurnStatus::FramingPreview, "refusal leaves framing as it was");
        assert!(b.start_burn_planned(f32::NAN).is_err());
        // 2 x 20 s + 5 s = 45 s fits.
        b.start_burn_planned(20.0).unwrap();
        assert_eq!(b.status, BurnStatus::Running);
    }

    #[test]
    fn hatch_settings_are_sanitized() {
        let c = BurnConfig { hatch_spacing: 5.0, hatch_angle_deg: 400.0, ..BurnConfig::default() }.sanitized();
        assert_eq!((c.hatch_spacing, c.hatch_angle_deg), (0.2, 90.0));
        let c = BurnConfig { hatch_spacing: -1.0, hatch_angle_deg: f32::NAN, ..BurnConfig::default() }.sanitized();
        assert_eq!((c.hatch_spacing, c.hatch_angle_deg), (0.0, 0.0));
        let c = BurnConfig { hatch_spacing: 0.0001, ..BurnConfig::default() }.sanitized();
        assert_eq!(c.hatch_spacing, 0.002);
        // Old saved configs without the fields still load with fill off.
        let old = r#"{"spectrum":"blue_only445nm","speed_units_per_sec":0.15,"passes":1,"cooldown_secs":3.0,"max_job_secs":60.0,"framing_power_cap":0.12}"#;
        let c: BurnConfig = serde_json::from_str(old).unwrap();
        assert_eq!(c.hatch_spacing, 0.0);
    }

    fn gated() -> BurnController {
        BurnController {
            gate_confirmed: true,
            ..BurnController::default()
        }
    }

    fn frame_for(b: &mut BurnController, secs: f32, laser_on: bool) {
        let steps = (secs / 0.016).ceil() as usize;
        for _ in 0..steps {
            b.tick(0.016, laser_on, 0.0);
        }
    }

    #[test]
    fn start_burn_requires_a_lit_framing_preview() {
        let mut b = BurnController::default();
        assert!(b.start_framing().is_err(), "no gate, no framing");
        assert!(b.start_burn().is_err(), "no gate, no burn");

        let mut b = gated();
        assert!(b.start_burn().is_err(), "gate alone must not start a burn");
        assert_eq!(b.status, BurnStatus::Idle);

        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 1.0, false);
        assert!(b.start_burn().is_err(), "framing while blanked does not count");

        frame_for(&mut b, MIN_FRAMING_SECS * 0.5, true);
        assert!(b.start_burn().is_err(), "framing too short");

        frame_for(&mut b, MIN_FRAMING_SECS * 0.6, true);
        assert!(b.framing_ready());
        b.start_burn().unwrap();
        assert_eq!(b.status, BurnStatus::Running);
        assert_eq!(b.current_pass, 1);
    }

    #[test]
    fn framing_is_lost_on_artwork_change_abort_and_gate_reset() {
        let mut b = gated();
        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        b.invalidate_framing();
        assert!(b.start_burn().is_err(), "new SVG needs new framing");

        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        b.abort();
        assert!(b.start_burn().is_err(), "blackout aborts framing");

        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        b.reset_gate();
        assert!(!b.gate_confirmed);
        assert!(b.start_burn().is_err(), "mode switch clears gate and framing");
    }

    #[test]
    fn multi_pass_with_cooldown_advances_and_completes() {
        let mut b = gated();
        b.config = BurnConfig {
            passes: 3,
            cooldown_secs: 0.5,
            ..BurnConfig::default()
        }
        .sanitized();
        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        b.start_burn().unwrap();

        let pass_secs = 1.0;
        let mut events = Vec::new();
        let mut seen = vec![(b.status, b.current_pass)];
        for _ in 0..1000 {
            if let Some(e) = b.tick(0.016, true, pass_secs) {
                events.push(e);
            }
            let cur = (b.status, b.current_pass);
            if seen.last() != Some(&cur) {
                seen.push(cur);
            }
            if b.status == BurnStatus::Completed {
                break;
            }
        }
        assert_eq!(
            seen,
            vec![
                (BurnStatus::Running, 1),
                (BurnStatus::Cooldown, 1),
                (BurnStatus::Running, 2),
                (BurnStatus::Cooldown, 2),
                (BurnStatus::Running, 3),
                (BurnStatus::Completed, 3),
            ]
        );
        assert_eq!(events.len(), 5);
        assert!(events.last().unwrap().contains("complete"));
    }

    #[test]
    fn pass_time_only_counts_while_laser_on() {
        let mut b = gated();
        b.start_framing().unwrap();
        frame_for(&mut b, MIN_FRAMING_SECS + 0.1, true);
        b.start_burn().unwrap();
        for _ in 0..200 {
            b.tick(0.016, false, 1.0);
        }
        assert_eq!(b.status, BurnStatus::Running);
        assert_eq!(b.snapshot().pass_progress, 0.0);
        for _ in 0..70 {
            b.tick(0.016, true, 1.0);
        }
        assert_eq!(b.status, BurnStatus::Completed, "single pass completes");
    }

    #[test]
    fn job_watchdog_covers_cooldown() {
        let mut b = gated();
        b.config.passes = 2;
        b.status = BurnStatus::Cooldown;
        b.started_at = Some(Instant::now() - std::time::Duration::from_secs(120));
        assert!(b.check_watchdog_expired());
        assert_eq!(b.status, BurnStatus::Aborted);
    }

    #[test]
    fn job_estimate_and_remaining_follow_passes_and_cooldowns() {
        assert_eq!(estimate_job_secs(4.0, 3, 2.0), 3.0 * 4.0 + 2.0 * 2.0);
        assert_eq!(estimate_job_secs(4.0, 1, 9.0), 4.0, "one pass has no cooldown");
        let mut b = BurnController { gate_confirmed: true, ..Default::default() };
        b.config.passes = 3;
        b.config.cooldown_secs = 2.0;
        assert_eq!(b.snapshot_with(0.0).estimate_secs, None, "no path loaded");
        let s = b.snapshot_with(4.0);
        assert_eq!((s.estimate_secs, s.remaining_secs), (Some(16.0), None), "idle: estimate only");
        b.start_framing().unwrap();
        b.tick(3.0, true, 0.0);
        b.start_burn().unwrap();
        assert_eq!(b.remaining_secs(4.0), Some(16.0));
        b.tick(1.0, true, 4.0);
        assert_eq!(b.remaining_secs(4.0), Some(15.0));
        b.tick(1.0, false, 4.0);
        assert_eq!(b.remaining_secs(4.0), Some(15.0), "dark time does not count");
        b.tick(3.0, true, 4.0); // pass 1 done -> cooldown
        assert_eq!(b.status, BurnStatus::Cooldown);
        assert_eq!(b.remaining_secs(4.0), Some(2.0 + 4.0 + 6.0));
        b.tick(2.0, true, 4.0); // pass 2 starts
        assert_eq!(b.remaining_secs(4.0), Some(4.0 + 6.0));
        b.tick(4.0, true, 4.0);
        b.tick(2.0, true, 4.0);
        b.tick(4.0, true, 4.0);
        assert_eq!(b.status, BurnStatus::Completed);
        assert_eq!(b.remaining_secs(4.0), None);
    }

    #[test]
    fn pause_holds_position_and_resume_needs_a_fresh_reframe() {
        let mut b = BurnController { gate_confirmed: true, ..Default::default() };
        b.config.passes = 2;
        b.config.cooldown_secs = 1.0;
        assert!(b.pause().is_err(), "nothing to pause");
        b.start_framing().unwrap();
        b.tick(3.0, true, 0.0);
        b.start_burn().unwrap();
        b.tick(1.5, true, 4.0);
        let before = b.snapshot_with(4.0).pass_progress;
        b.pause().unwrap();
        assert_eq!(b.status, BurnStatus::Paused);
        assert!(!b.is_job_active() && b.has_job());
        // Paused time never advances the pass, lit or not.
        b.tick(10.0, true, 4.0);
        assert_eq!(b.pass_lit_secs, 1.5);
        // Resume refused without a re-frame, and with one that was dark or short.
        assert!(b.resume().is_err());
        b.start_reframe().unwrap();
        b.tick(5.0, false, 4.0);
        assert!(b.resume().is_err(), "dark re-frame does not count");
        b.tick(1.0, true, 4.0);
        assert!(b.resume().is_err(), "1 s is too short");
        b.tick(1.5, true, 4.0);
        b.resume().unwrap();
        assert_eq!(b.status, BurnStatus::Running);
        assert_eq!(b.snapshot_with(4.0).pass_progress, before, "position kept");
        assert!(!b.reframing);
        // A new framing preview can't hijack a paused job.
        b.pause().unwrap();
        assert!(b.start_framing().is_err());
        // Pause during cooldown returns to cooldown.
        b.start_reframe().unwrap();
        b.tick(2.5, true, 4.0);
        b.resume().unwrap();
        b.tick(2.5, true, 4.0);
        assert_eq!(b.status, BurnStatus::Cooldown);
        b.pause().unwrap();
        b.start_reframe().unwrap();
        b.tick(2.5, true, 4.0);
        b.resume().unwrap();
        assert_eq!(b.status, BurnStatus::Cooldown);
        // Abort clears the pause.
        b.pause().unwrap();
        b.abort();
        assert!(!b.has_job() && !b.reframing);
    }
}