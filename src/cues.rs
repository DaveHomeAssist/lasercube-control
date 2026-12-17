//! Show Mode Cue Pad Grid (addressable by UI click or OSC `/lasercube/cue/<n>`).

use crate::patterns::PatternKind;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CuePad {
    pub id: usize,
    pub label: String,
    pub pattern: PatternKind,
    pub color: String,
}

pub fn default_cue_pads() -> Vec<CuePad> {
    vec![
        CuePad { id: 1, label: "Test Grid".into(), pattern: PatternKind::TestGrid, color: "#58a6ff".into() },
        CuePad { id: 2, label: "RGB Circle".into(), pattern: PatternKind::Circle, color: "#3fb950".into() },
        CuePad { id: 3, label: "Horizon Fan".into(), pattern: PatternKind::HorizonFan, color: "#39c5cf".into() },
        CuePad { id: 4, label: "Tunnel".into(), pattern: PatternKind::Tunnel, color: "#bc8cff".into() },
        CuePad { id: 5, label: "Liquid Sheet".into(), pattern: PatternKind::LiquidSheet, color: "#f778ba".into() },
        CuePad { id: 6, label: "Hex Polygon".into(), pattern: PatternKind::Polygon, color: "#d29922".into() },
        CuePad { id: 7, label: "RGB Bars".into(), pattern: PatternKind::RgbBars, color: "#f85149".into() },
        CuePad { id: 8, label: "LASER Text".into(), pattern: PatternKind::VectorText, color: "#56d364".into() },
        CuePad { id: 9, label: "Blank / Park".into(), pattern: PatternKind::Blank, color: "#8b949e".into() },
        CuePad { id: 11, label: "ILDA Test".into(), pattern: PatternKind::IldaTest, color: "#c9d1d9".into() },
        CuePad { id: 10, label: "Clip Player".into(), pattern: PatternKind::Clip, color: "#e3b341".into() },
    ]
}
