//! Blind mode (like the Blind key on an ETC Eos console).
//!
//! Entering Blind copies the editable show content (cue pads, the active cue
//! and pattern, the scan rate, the loaded clip, the Forge/Burn settings and
//! artwork) into a [`BlindStage`]. Edits made from the operator console while
//! Blind is on change only that copy. The live show keeps running from the
//! engine's own state, untouched.
//!
//! The safety rules this module keeps:
//! - Nothing in a `BlindStage` is ever handed to the output path. The feeder,
//!   the DAC router and the USB session read only the live engine state; the
//!   stage is drawn only into the Blind preview, which is never sent.
//! - The safety settings (master dimmer, zones, masks, flips, colour balance)
//!   are not staged: they always act on the live output, so an operator in
//!   Blind can still turn the laser down.
//! - Entering, applying or discarding Blind never changes the output state
//!   (DISARMED / ARMED / LASER ON). Leaving Blind never arms the laser.

use crate::burn::BurnConfig;
use crate::clip::{load_clip, sanitize_fps, Clip, ClipFile, ClipSnapshot};
use crate::cues::CuePad;
use crate::effects::{apply_effects, EffectLayer};
use crate::patterns::{generate_pattern, PatternKind};
use crate::svg_path::{burn_paths, parse_svg_polylines, Polyline};
use laser_dac::LaserPoint;
use serde::Serialize;
use std::sync::Arc;

/// Show and Forge content staged while Blind is on.
#[derive(Clone)]
pub struct BlindStage {
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pattern: PatternKind,
    pub pps: u32,
    pub clip: Option<Arc<Clip>>,
    pub burn_config: BurnConfig,
    pub burn_polylines: Vec<Polyline>,
    /// True once a new Forge config was staged (applied on Apply).
    pub burn_config_staged: bool,
    /// True once new Forge artwork was staged (applied on Apply).
    pub svg_staged: bool,
    /// True once a clip load, rate change or clear was staged.
    pub clip_staged: bool,
    /// How many edits are staged, for the console.
    pub edits: u32,
}

/// `/api/state.blind`: what the console edits while Blind is on.
#[derive(Clone, Debug, Serialize)]
pub struct BlindSnapshot {
    pub edits: u32,
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pattern: PatternKind,
    pub pps: u32,
    pub clip: Option<ClipSnapshot>,
    pub burn_config: BurnConfig,
    pub burn_paths: usize,
    pub svg_staged: bool,
}

impl BlindStage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        cues: Vec<CuePad>,
        active_cue: usize,
        pattern: PatternKind,
        pps: u32,
        clip: Option<Arc<Clip>>,
        burn_config: BurnConfig,
        burn_polylines: Vec<Polyline>,
    ) -> Self {
        Self {
            cues,
            active_cue,
            pattern,
            pps,
            clip,
            burn_config,
            burn_polylines,
            burn_config_staged: false,
            svg_staged: false,
            clip_staged: false,
            edits: 0,
        }
    }

    pub fn snapshot(&self) -> BlindSnapshot {
        BlindSnapshot {
            edits: self.edits,
            cues: self.cues.clone(),
            active_cue: self.active_cue,
            pattern: self.pattern,
            pps: self.pps,
            clip: self.clip.as_ref().map(|c| c.snapshot()),
            burn_config: self.burn_config.clone(),
            burn_paths: self.burn_polylines.len(),
            svg_staged: self.svg_staged,
        }
    }

    /// Stage a cue pad as the active look. Returns its label.
    pub fn trigger_cue(&mut self, cue_id: usize) -> Result<String, String> {
        let (pattern, label) = self
            .cues
            .iter()
            .find(|c| c.id == cue_id)
            .map(|c| (c.pattern, c.label.clone()))
            .ok_or_else(|| format!("no cue pad {cue_id}"))?;
        self.active_cue = cue_id;
        self.pattern = pattern;
        self.edits += 1;
        Ok(label)
    }

    /// Stage one cue pad's effect stack (already checked by the caller).
    pub fn set_cue_effects(&mut self, cue_id: usize, effects: Vec<EffectLayer>) -> Result<String, String> {
        let cue = self
            .cues
            .iter_mut()
            .find(|c| c.id == cue_id)
            .ok_or_else(|| format!("no cue pad {cue_id}"))?;
        cue.effects = effects;
        self.edits += 1;
        Ok(cue.label.clone())
    }

    pub fn set_pattern(&mut self, pattern: PatternKind) {
        if self.pattern != pattern {
            self.pattern = pattern;
            self.edits += 1;
        }
    }

    pub fn set_pps(&mut self, pps: u32) {
        if self.pps != pps {
            self.pps = pps;
            self.edits += 1;
        }
    }

    pub fn set_burn_config(&mut self, cfg: BurnConfig) {
        self.burn_config = cfg.sanitized();
        self.burn_config_staged = true;
        self.edits += 1;
    }

    /// Stage new Forge artwork. Returns how many paths it holds.
    pub fn set_svg(&mut self, svg: &str) -> Result<usize, String> {
        let pls = parse_svg_polylines(svg, 0.35)?;
        let n = pls.len();
        self.burn_polylines = pls;
        self.svg_staged = true;
        self.edits += 1;
        Ok(n)
    }

    /// Stage a Clip Player action ("load", "fps", "clear" or "play").
    pub fn clip_action(&mut self, action: &str, files: Vec<ClipFile>, fps: Option<f32>) -> Result<String, String> {
        match action {
            "load" => {
                let clip = load_clip(files, fps)?;
                let snap = clip.snapshot();
                self.clip = Some(Arc::new(clip));
                self.clip_staged = true;
                self.edits += 1;
                Ok(format!("clip {} staged ({} frames)", snap.name, snap.frames))
            }
            "fps" => {
                let clip = self.clip.clone().ok_or("no clip staged")?;
                let fps = sanitize_fps(fps.unwrap_or(0.0));
                self.clip = Some(Arc::new(Clip {
                    name: clip.name.clone(),
                    frames: clip.frames.clone(),
                    fps,
                    files: clip.files,
                    warnings: clip.warnings.clone(),
                }));
                self.clip_staged = true;
                self.edits += 1;
                Ok(format!("clip rate {fps:.0} fps staged"))
            }
            "clear" => {
                self.clip = None;
                self.clip_staged = true;
                self.edits += 1;
                Ok("clip clear staged".to_string())
            }
            "play" => {
                if self.clip.is_none() {
                    return Err("no clip staged".to_string());
                }
                let id = self
                    .cues
                    .iter()
                    .find(|c| c.pattern == PatternKind::Clip)
                    .map(|c| c.id)
                    .ok_or("no Clip Player pad")?;
                self.trigger_cue(id).map(|l| format!("Cue {id}: {l} staged"))
            }
            other => Err(format!("clip action '{other}' ignored")),
        }
    }

    /// The staged look, for the Blind preview only. Never sent to a DAC.
    ///
    /// `forge` draws the staged Forge artwork (outline and hatch) instead of
    /// the Show cue. `phase` and `fx_t` follow the live engine clock so a
    /// moving pattern moves in the preview too.
    pub fn preview_frame(&self, forge: bool, phase: f32, fx_t: f64, clip_secs: f32) -> Vec<LaserPoint> {
        if forge {
            return forge_preview(&self.burn_polylines, &self.burn_config);
        }
        let effects = self
            .cues
            .iter()
            .find(|c| c.id == self.active_cue && c.pattern == self.pattern)
            .map(|c| c.effects.clone())
            .unwrap_or_default();
        let pts = match (self.pattern, &self.clip) {
            (PatternKind::Clip, Some(clip)) => clip.frame_at(clip_secs),
            (PatternKind::Clip, None) => vec![LaserPoint::blanked(0.0, 0.0)],
            (kind, _) => generate_pattern(kind, phase),
        };
        apply_effects(pts, &effects, fx_t)
    }
}

/// The Forge path drawn as lines between its vertices, with blanked jumps.
fn forge_preview(polylines: &[Polyline], cfg: &BurnConfig) -> Vec<LaserPoint> {
    let blue_only = cfg.spectrum == crate::burn::BeamSpectrum::BlueOnly445nm;
    let mut out = Vec::new();
    for pl in burn_paths(polylines, cfg.hatch_spacing, cfg.hatch_angle_deg) {
        let Some(&(sx, sy)) = pl.points.first() else { continue };
        out.push(LaserPoint::blanked(sx, sy));
        let (r, g, b) = if blue_only { (0, 0, 65535) } else { pl.color };
        for &(x, y) in &pl.points {
            out.push(LaserPoint::new(x, y, r, g, b, 65535));
        }
    }
    if out.is_empty() {
        out.push(LaserPoint::blanked(0.0, 0.0));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cues::default_cue_pads;
    use crate::safety::is_lit;

    fn stage() -> BlindStage {
        BlindStage::new(
            default_cue_pads(),
            1,
            PatternKind::Blank,
            25_000,
            None,
            BurnConfig::default(),
            Vec::new(),
        )
    }

    #[test]
    fn staged_cue_draws_in_the_preview_and_counts_an_edit() {
        let mut s = stage();
        let lit_cue = s
            .cues
            .iter()
            .find(|c| !matches!(c.pattern, PatternKind::Blank | PatternKind::Clip))
            .unwrap()
            .id;
        assert_eq!(s.preview_frame(false, 0.0, 0.0, 0.0).iter().filter(|p| is_lit(p)).count(), 0);
        s.trigger_cue(lit_cue).unwrap();
        assert_eq!(s.edits, 1);
        assert!(s.preview_frame(false, 0.0, 0.0, 0.0).iter().any(is_lit));
        assert!(s.trigger_cue(999).is_err());
        assert_eq!(s.edits, 1, "a refused edit is not counted");
    }

    #[test]
    fn staged_forge_artwork_draws_in_the_forge_preview() {
        let mut s = stage();
        let n = s
            .set_svg(r##"<svg><rect x="0" y="0" width="10" height="10" stroke="#0000ff"/></svg>"##)
            .unwrap();
        assert_eq!(n, 1);
        assert!(s.svg_staged);
        assert!(s.preview_frame(true, 0.0, 0.0, 0.0).iter().any(is_lit));
    }
}
