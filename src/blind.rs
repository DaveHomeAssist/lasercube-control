//! Blind mode (like the Blind key on an ETC Eos console).
//!
//! Entering Blind copies the editable show content (cue pads, the active cue
//! and pattern, the scan rate, the media on each pad, the Forge/Burn settings and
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
//! - Apply merges only what Blind edited. Cue-pad edits land on those pads.
//!   The active cue, pattern and scan rate are written only when Blind changed
//!   them and that live value is still the snapshot from enter. If OSC, MIDI,
//!   DMX, timecode or audio moved the live cue, Apply keeps it and says so.

use crate::burn::BurnConfig;
use crate::clip::{Clip, ClipSnapshot, Playback};
use crate::cues::{assign_media, assign_pattern, CuePad};
use crate::effects::{apply_effects, carry_phases, EffectUnit};
use crate::media::MediaRef;
use crate::patterns::{generate_pattern, PatternKind};
use crate::svg_path::{burn_paths, parse_svg_polylines_with_warnings, Polyline};
use laser_dac::LaserPoint;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

/// Show and Forge content staged while Blind is on.
#[derive(Clone)]
pub struct BlindStage {
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pattern: PatternKind,
    pub pps: u32,
    /// Decoded media for the staged pads, by item id.
    pub media: HashMap<String, Arc<Clip>>,
    /// When the staged look last started, for the Blind preview.
    pub media_started_at: Instant,
    pub burn_config: BurnConfig,
    pub burn_polylines: Vec<Polyline>,
    /// True once a new Forge config was staged (applied on Apply).
    pub burn_config_staged: bool,
    /// True once new Forge artwork was staged (applied on Apply).
    pub svg_staged: bool,
    /// Staged rate and playback mode per media item (written on Apply).
    pub media_settings: BTreeMap<String, (f32, Playback)>,
    /// How many edits are staged, for the console.
    pub edits: u32,
    /// Active cue, pattern and scan rate at the moment Blind was entered.
    pub base_active_cue: usize,
    pub base_pattern: PatternKind,
    pub base_pps: u32,
    /// The operator changed the staged active cue or pattern.
    pub look_edited: bool,
    /// The operator changed the staged scan rate.
    pub pps_edited: bool,
    /// Cue pads whose content Blind edited, in edit order.
    pub edited_cues: Vec<usize>,
    /// Cue pads whose media Blind assigned or cleared, in edit order.
    pub edited_media: Vec<usize>,
    /// Cue pads Blind put a built-in pattern on, in edit order. A pad is in
    /// this list or in `edited_media`, whichever came last.
    pub edited_patterns: Vec<usize>,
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
        media: HashMap<String, Arc<Clip>>,
        burn_config: BurnConfig,
        burn_polylines: Vec<Polyline>,
    ) -> Self {
        Self {
            cues,
            active_cue,
            pattern,
            pps,
            media,
            media_started_at: Instant::now(),
            burn_config,
            burn_polylines,
            burn_config_staged: false,
            svg_staged: false,
            media_settings: BTreeMap::new(),
            edits: 0,
            base_active_cue: active_cue,
            base_pattern: pattern,
            base_pps: pps,
            look_edited: false,
            pps_edited: false,
            edited_cues: Vec::new(),
            edited_media: Vec::new(),
            edited_patterns: Vec::new(),
        }
    }

    fn note_edit(&mut self) {
        self.edits = self.edits.saturating_add(1);
    }

    fn note_cue(&mut self, cue_id: usize) {
        if !self.edited_cues.contains(&cue_id) {
            self.edited_cues.push(cue_id);
        }
    }

    pub fn snapshot(&self) -> BlindSnapshot {
        BlindSnapshot {
            edits: self.edits,
            cues: self.cues.clone(),
            active_cue: self.active_cue,
            pattern: self.pattern,
            pps: self.pps,
            clip: self.clip_player_media().map(|c| c.snapshot()),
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
        self.look_edited = true;
        self.media_started_at = Instant::now();
        self.note_edit();
        Ok(label)
    }

    fn clip_player_media(&self) -> Option<&Arc<Clip>> {
        let pad = self.cues.iter().find(|c| c.pattern == PatternKind::Clip)?;
        self.media.get(&pad.media.as_ref()?.id)
    }

    /// Stage a media item on a cue pad, or clear it. Returns the pad's label.
    pub fn set_cue_media(&mut self, cue_id: usize, media: Option<(MediaRef, Arc<Clip>)>) -> Result<String, String> {
        let (media_ref, clip) = media.unzip();
        let label = assign_media(&mut self.cues, cue_id, media_ref.clone())?;
        if let (Some(r), Some(clip)) = (media_ref, clip) {
            // An item already staged keeps its staged rate and mode.
            self.media.entry(r.id).or_insert(clip);
        }
        self.edited_patterns.retain(|&id| id != cue_id);
        if !self.edited_media.contains(&cue_id) {
            self.edited_media.push(cue_id);
        }
        self.pad_content_changed(cue_id);
        Ok(label)
    }

    /// Stage a built-in pattern on a cue pad. Returns the pad's label.
    pub fn set_cue_pattern(&mut self, cue_id: usize, pattern: PatternKind) -> Result<String, String> {
        let label = assign_pattern(&mut self.cues, cue_id, pattern)?;
        self.edited_media.retain(|&id| id != cue_id);
        if !self.edited_patterns.contains(&cue_id) {
            self.edited_patterns.push(cue_id);
        }
        self.pad_content_changed(cue_id);
        Ok(label)
    }

    fn pad_content_changed(&mut self, cue_id: usize) {
        if cue_id == self.active_cue {
            // The staged look is this pad, so Apply puts its new content on air,
            // the same picture the Blind preview shows.
            self.pattern = self.cues.iter().find(|c| c.id == cue_id).map_or(self.pattern, |c| c.pattern);
            self.look_edited = true;
            self.media_started_at = Instant::now();
        }
        self.note_edit();
    }

    /// Stage a rate or playback change for an item a staged pad plays.
    /// `false` when no staged pad holds it.
    pub fn set_media_settings(&mut self, id: &str, fps: Option<f32>, playback: Option<Playback>) -> bool {
        let Some(clip) = self.media.get_mut(id) else {
            return false;
        };
        let next = clip.with_settings(fps, playback);
        self.media_settings.insert(id.to_string(), (next.fps, next.playback));
        *clip = Arc::new(next);
        if playback.is_some() {
            self.media_started_at = Instant::now();
        }
        self.note_edit();
        true
    }

    /// Stage one cue pad's effect stack (already checked by the caller) at
    /// engine time `fx_t`. The Blind preview does not jump (T282).
    pub fn set_cue_effects(&mut self, cue_id: usize, mut effects: Vec<EffectUnit>, fx_t: f64) -> Result<String, String> {
        let label = {
            let cue = self
                .cues
                .iter_mut()
                .find(|c| c.id == cue_id)
                .ok_or_else(|| format!("no cue pad {cue_id}"))?;
            carry_phases(&cue.effects, &mut effects, fx_t);
            cue.effects = effects;
            cue.label.clone()
        };
        self.note_cue(cue_id);
        self.note_edit();
        Ok(label)
    }

    pub fn set_pattern(&mut self, pattern: PatternKind) {
        if self.pattern != pattern {
            self.pattern = pattern;
            self.look_edited = true;
            self.note_edit();
        }
    }

    pub fn set_pps(&mut self, pps: u32) {
        if self.pps != pps {
            self.pps = pps;
            self.pps_edited = true;
            self.note_edit();
        }
    }

    pub fn set_burn_config(&mut self, cfg: BurnConfig) {
        self.burn_config = cfg.sanitized();
        self.burn_config_staged = true;
        self.note_edit();
    }

    /// Stage new Forge artwork. Returns how many paths it holds and the
    /// import warnings (same set Forge surfaces on a live SVG load).
    pub fn set_svg(&mut self, svg: &str) -> Result<(usize, Vec<String>), String> {
        let (pls, warnings) = parse_svg_polylines_with_warnings(svg, 0.35)?;
        let n = pls.len();
        self.burn_polylines = pls;
        self.svg_staged = true;
        self.note_edit();
        Ok((n, warnings))
    }

    /// Copy cue-pad content Blind actually edited onto the live pads.
    ///
    /// Pads Blind did not edit are left as they are live, so a cue change from
    /// outside Blind is not overwritten by the enter snapshot. Effects go on
    /// from where the live ones are at engine time `fx_t` (T282).
    pub fn merge_edited_cues(&self, live: &mut Vec<CuePad>, fx_t: f64) -> Vec<String> {
        let mut notes = Vec::new();
        for &id in &self.edited_media {
            let media = self.cues.iter().find(|c| c.id == id).and_then(|c| c.media.clone());
            if let Err(e) = assign_media(live, id, media) {
                notes.push(format!("Cue {id} media not applied: {e}"));
            }
        }
        for &id in &self.edited_patterns {
            let staged = self.cues.iter().find(|c| c.id == id).map(|c| c.pattern);
            if let Err(e) = assign_pattern(live, id, staged.unwrap_or_default()) {
                notes.push(format!("Cue {id} pattern not applied: {e}"));
            }
        }
        for &id in &self.edited_cues {
            let Some(staged) = self.cues.iter().find(|c| c.id == id) else {
                notes.push(format!(
                    "Cue {id} left the Blind draft; its staged edit was not applied"
                ));
                continue;
            };
            match live.iter_mut().find(|c| c.id == id) {
                Some(slot) => {
                    let mut effects = staged.effects.clone();
                    carry_phases(&slot.effects, &mut effects, fx_t);
                    slot.effects = effects;
                }
                None => notes.push(format!(
                    "Cue {id} is gone from the live show; its staged edit was not applied"
                )),
            }
        }
        notes
    }

    /// The staged cue and pattern, when Apply may write them onto the live look.
    ///
    /// `None` when Blind did not edit the look, or when the live cue or pattern
    /// has moved since enter. The caller keeps the live look in both cases.
    pub fn staged_look_for_live(
        &self,
        live_active_cue: usize,
        live_pattern: PatternKind,
    ) -> Option<(usize, PatternKind)> {
        if self.look_edited
            && live_active_cue == self.base_active_cue
            && live_pattern == self.base_pattern
        {
            Some((self.active_cue, self.pattern))
        } else {
            None
        }
    }

    /// Blind edited the look, and the live cue or pattern has since moved.
    pub fn live_look_blocked_staged(
        &self,
        live_active_cue: usize,
        live_pattern: PatternKind,
    ) -> bool {
        self.look_edited
            && (live_active_cue != self.base_active_cue || live_pattern != self.base_pattern)
    }

    /// The staged scan rate, when Apply may write it. `None` when Blind did
    /// not edit it, the live rate moved, or the staged rate already matches.
    pub fn staged_pps_for_live(&self, live_pps: u32) -> Option<u32> {
        if self.pps_edited && live_pps == self.base_pps && self.pps != live_pps {
            Some(self.pps)
        } else {
            None
        }
    }

    /// Blind edited the scan rate, and the live rate has since moved.
    pub fn live_pps_blocked_staged(&self, live_pps: u32) -> bool {
        self.pps_edited && live_pps != self.base_pps
    }

    /// The staged look, for the Blind preview only. Never sent to a DAC.
    ///
    /// `forge` draws the staged Forge artwork (outline and hatch) instead of
    /// the Show cue. `phase` and `fx_t` follow the live engine clock so a
    /// moving pattern moves in the preview too.
    pub fn preview_frame(
        &self,
        forge: bool,
        phase: f32,
        fx_t: f64,
    ) -> Vec<LaserPoint> {
        if forge {
            return forge_preview(&self.burn_polylines, &self.burn_config);
        }
        let (pts, effects) = self.staged_look(phase);
        apply_effects(pts, &effects, fx_t)
    }

    /// The staged look's own points and the effects drawn on them.
    pub fn staged_look(&self, phase: f32) -> (Vec<LaserPoint>, Vec<EffectUnit>) {
        let pad = self
            .cues
            .iter()
            .find(|c| c.id == self.active_cue && c.pattern == self.pattern);
        let effects = pad.map(|c| c.effects.clone()).unwrap_or_default();
        let media = pad
            .filter(|c| c.pattern.is_media())
            .and_then(|c| self.media.get(&c.media.as_ref()?.id));
        let pts = match media {
            Some(clip) => clip.frame_at(self.media_started_at.elapsed().as_secs_f32()),
            None => generate_pattern(self.pattern, phase),
        };
        (pts, effects)
    }
}

/// The Forge path drawn as lines between its vertices, with blanked jumps.
pub(crate) fn forge_preview(polylines: &[Polyline], cfg: &BurnConfig) -> Vec<LaserPoint> {
    let blue_only = cfg.spectrum == crate::burn::BeamSpectrum::BlueOnly445nm;
    let mut out = Vec::new();
    for pl in burn_paths(polylines, cfg.hatch_spacing, cfg.hatch_angle_deg) {
        let Some(&(sx, sy)) = pl.points.first() else {
            continue;
        };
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
    use crate::effects::EffectLayer;
    use crate::cues::default_cue_pads;
    use crate::safety::is_lit;

    fn stage() -> BlindStage {
        BlindStage::new(
            default_cue_pads(),
            1,
            PatternKind::Blank,
            25_000,
            HashMap::new(),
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
        assert_eq!(
            s.preview_frame(false, 0.0, 0.0)
                .iter()
                .filter(|p| is_lit(p))
                .count(),
            0
        );
        s.trigger_cue(lit_cue).unwrap();
        assert_eq!(s.edits, 1);
        assert!(s.preview_frame(false, 0.0, 0.0).iter().any(is_lit));
        assert!(s.trigger_cue(999).is_err());
        assert_eq!(s.edits, 1, "a refused edit is not counted");
    }

    #[test]
    fn staged_forge_artwork_draws_in_the_forge_preview() {
        let mut s = stage();
        let (n, warnings) = s
            .set_svg(r##"<svg><rect x="0" y="0" width="10" height="10" stroke="#0000ff"/></svg>"##)
            .unwrap();
        assert_eq!(n, 1);
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(s.svg_staged);
        assert!(s.preview_frame(true, 0.0, 0.0).iter().any(is_lit));
    }

    #[test]
    fn staged_forge_artwork_keeps_svg_import_warnings() {
        let mut s = stage();
        let (n, warnings) = s
            .set_svg(r##"<svg><circle cx="5" cy="5" r="4" fill="#ff0000"/></svg>"##)
            .unwrap();
        assert_eq!(n, 1);
        assert!(
            warnings.iter().any(|w| w.contains("filled shapes drawn as outlines")),
            "{warnings:?}"
        );
        assert!(s.svg_staged);
    }

    #[test]
    fn apply_merges_edited_pads_and_leaves_an_untouched_live_look() {
        let mut staged = stage();
        let mut live = staged.cues.clone();
        // A dirty snapshot of an unedited pad must not be written back.
        staged.cues[0].effects = vec![EffectLayer::Rotate { speed: 1.0 }.into()];
        staged
            .set_cue_effects(2, vec![EffectLayer::Rotate { speed: 0.5 }.into()], 0.0)
            .unwrap();
        assert!(!staged.look_edited);
        assert_eq!(staged.edited_cues, vec![2]);
        assert!(staged.staged_look_for_live(1, PatternKind::Blank).is_none());
        assert!(staged.merge_edited_cues(&mut live, 0.0).is_empty());
        assert!(live.iter().find(|c| c.id == 1).unwrap().effects.is_empty());
        assert_eq!(live.iter().find(|c| c.id == 2).unwrap().effects.len(), 1);

        staged.set_pattern(PatternKind::Circle);
        staged.set_pps(30_000);
        assert_eq!(
            staged.staged_look_for_live(1, PatternKind::Blank),
            Some((1, PatternKind::Circle))
        );
        assert_eq!(staged.staged_pps_for_live(25_000), Some(30_000));
        // The live cue moved after enter: the staged look and rate stay off the output.
        assert!(staged.live_look_blocked_staged(4, PatternKind::Tunnel));
        assert!(staged
            .staged_look_for_live(4, PatternKind::Tunnel)
            .is_none());
        assert!(staged.live_pps_blocked_staged(20_000));
        assert!(staged.staged_pps_for_live(20_000).is_none());
    }
}
