//! Show Mode Cue Pad Grid (addressable by UI click or OSC `/lasercube/cue/<n>`).

use crate::effects::EffectUnit;
use crate::media::MediaRef;
use crate::patterns::PatternKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CuePad {
    pub id: usize,
    pub label: String,
    pub pattern: PatternKind,
    pub color: String,
    /// T131 v2.0 effect layers applied to this cue's frame, in order, before
    /// the crossfade blend and the SafetyFilter. Empty (and left out of the
    /// JSON) by default, so shows saved before T131 load unchanged.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<EffectUnit>,
    /// T199: the media library item this pad plays. Left out of the JSON when
    /// there is none, so shows saved before T199 load unchanged.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<MediaRef>,
}

impl CuePad {
    /// A pad with no effect layers.
    pub fn new(id: usize, label: &str, pattern: PatternKind, color: &str) -> Self {
        Self {
            id,
            label: label.into(),
            pattern,
            color: color.into(),
            effects: Vec::new(),
            media: None,
        }
    }

    /// The pad as a show file keeps it, without the effect rack's own keys.
    pub fn for_file(mut self) -> Self {
        for u in &mut self.effects {
            u.key = None;
        }
        self
    }
}

/// Most pads one show can hold.
pub const MAX_CUES: usize = 64;

/// Point a pad at a media item, or clear it. A free pad number gets a new pad
/// named after the item. The Clip Player pad stays the Clip Player; any other
/// pad becomes a media pad, and a blank one when cleared. Returns its label.
pub fn assign_media(cues: &mut Vec<CuePad>, id: usize, media: Option<MediaRef>) -> Result<String, String> {
    if !cues.iter().any(|c| c.id == id) {
        let Some(m) = &media else {
            return Err(format!("no cue pad {id}"));
        };
        if id == 0 || id > 999 {
            return Err(format!("cue id {id} is outside 1..999"));
        }
        if cues.len() >= MAX_CUES {
            return Err(format!("the show already has {MAX_CUES} cue pads"));
        }
        cues.push(CuePad::new(id, &m.name, PatternKind::Media, "#e3b341"));
    }
    let pad = cues.iter_mut().find(|c| c.id == id).expect("pad exists");
    pad.pattern = match (pad.pattern, &media) {
        (PatternKind::Clip, _) => PatternKind::Clip,
        (_, Some(_)) => PatternKind::Media,
        (PatternKind::Media, None) => PatternKind::Blank,
        (other, None) => other,
    };
    pad.media = media;
    Ok(pad.label.clone())
}

/// Put a built-in pattern on a pad, in place of what it held. The pad takes the
/// pattern's name, so it never reads as something else. The Clip Player pad
/// stays the Clip Player. A free pad number gets a new pad. Returns its label.
pub fn assign_pattern(cues: &mut Vec<CuePad>, id: usize, pattern: PatternKind) -> Result<String, String> {
    let name = pattern.built_in_name().ok_or("choose one of the built-in patterns")?;
    let full = cues.len() >= MAX_CUES;
    match cues.iter_mut().find(|c| c.id == id) {
        Some(pad) if pad.pattern == PatternKind::Clip => {
            return Err(format!("pad {id} is the Clip Player; choose another pad for a pattern"));
        }
        Some(pad) => {
            pad.pattern = pattern;
            pad.media = None;
            pad.label = name.to_string();
        }
        None if id == 0 || id > 999 => return Err(format!("cue id {id} is outside 1..999")),
        None if full => return Err(format!("the show already has {MAX_CUES} cue pads")),
        None => cues.push(CuePad::new(id, name, pattern, "#e3b341")),
    }
    Ok(name.to_string())
}

pub fn default_cue_pads() -> Vec<CuePad> {
    vec![
        CuePad::new(1, "Test Grid", PatternKind::TestGrid, "#58a6ff"),
        CuePad::new(2, "RGB Circle", PatternKind::Circle, "#3fb950"),
        CuePad::new(3, "Horizon Fan", PatternKind::HorizonFan, "#39c5cf"),
        CuePad::new(4, "Tunnel", PatternKind::Tunnel, "#bc8cff"),
        CuePad::new(5, "Liquid Sheet", PatternKind::LiquidSheet, "#f778ba"),
        CuePad::new(6, "Hex Polygon", PatternKind::Polygon, "#d29922"),
        CuePad::new(7, "RGB Bars", PatternKind::RgbBars, "#f85149"),
        CuePad::new(8, "LASER Text", PatternKind::VectorText, "#56d364"),
        CuePad::new(9, "Blank / Park", PatternKind::Blank, "#8b949e"),
        CuePad::new(11, "ILDA Test", PatternKind::IldaTest, "#c9d1d9"),
        CuePad::new(10, "Clip Player", PatternKind::Clip, "#e3b341"),
    ]
}
