//! Show Mode Cue Pad Grid (addressable by UI click or OSC `/lasercube/cue/<n>`).

use crate::effects::EffectLayer;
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
    pub effects: Vec<EffectLayer>,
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
        }
    }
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
