//! Per-diode colour calibration presets on top of [`ColorBalance`].
//!
//! A preset only fills in the colour balance the operator then sends with the
//! normal config update; it never arms and never changes the dimmer. The
//! values come from the LaserCube 1.2W diode powers (about 200 mW red,
//! 300 mW green, 700 mW blue), so they are ratios, not guesses. Per-diode
//! thresholds (`min`) stay at 0 until LaserOS defaults are researched (T32).

use crate::safety::{ChannelBalance, ColorBalance};
use serde::Serialize;

/// Nominal optical power per diode on the LaserCube 1.2W, in mW.
pub const DIODE_MW: (f32, f32, f32) = (200.0, 300.0, 700.0);

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ColorPreset {
    pub id: &'static str,
    pub label: &'static str,
    pub note: &'static str,
    pub color_balance: ColorBalance,
}

fn ch(max: f32, gamma: f32) -> ChannelBalance {
    ChannelBalance { min: 0.0, max, gamma }
}

/// Trim each channel down to the weakest diode, rounded to whole percent the
/// way the UI shows it: red 100%, green 67%, blue 29%.
fn power_ratio(mw: f32) -> f32 {
    let weakest = DIODE_MW.0.min(DIODE_MW.1).min(DIODE_MW.2);
    ((weakest / mw) * 100.0).round() / 100.0
}

pub fn presets() -> Vec<ColorPreset> {
    let (r, g, b) = (power_ratio(DIODE_MW.0), power_ratio(DIODE_MW.1), power_ratio(DIODE_MW.2));
    vec![
        ColorPreset {
            id: "default",
            label: "Default (no balance)",
            note: "Full output on every diode, linear. Byte-identical to no colour balance.",
            color_balance: ColorBalance::default(),
        },
        ColorPreset {
            id: "white_power",
            label: "White balance (diode power)",
            note: "Trims green and blue to the red diode's power (200/300/700 mW), so white looks neutral. Linear.",
            color_balance: ColorBalance { r: ch(r, 1.0), g: ch(g, 1.0), b: ch(b, 1.0) },
        },
        ColorPreset {
            id: "white_power_soft",
            label: "White balance + soft fades",
            note: "Same trims with gamma 2.2 on every channel, so low dimmer and fade levels drop off smoothly instead of staying bright.",
            color_balance: ColorBalance { r: ch(r, 2.2), g: ch(g, 2.2), b: ch(b, 2.2) },
        },
        ColorPreset {
            id: "blue_tamed",
            label: "Blue tamed",
            note: "Red and green untouched, blue capped at its white-balance level. For shows that are mostly blue and too hot.",
            color_balance: ColorBalance { r: ch(1.0, 1.0), g: ch(1.0, 1.0), b: ch(b, 1.0) },
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use laser_dac::LaserPoint;

    #[test]
    fn default_preset_is_byte_identical_to_no_balance() {
        let p = &presets()[0];
        assert_eq!(p.id, "default");
        assert!(p.color_balance.is_identity());
        assert_eq!(p.color_balance, ColorBalance::default());
        let mut a = LaserPoint::new(0.1, -0.2, 65535, 40000, 1234, 65535);
        let b = a;
        p.color_balance.apply_point(&mut a, 1.0);
        assert_eq!((a.r, a.g, a.b), (b.r, b.g, b.b));
    }

    #[test]
    fn white_balance_follows_the_diode_powers() {
        let wb = presets().into_iter().find(|p| p.id == "white_power").unwrap().color_balance;
        assert_eq!((wb.r.max, wb.g.max, wb.b.max), (1.0, 0.67, 0.29));
        assert!(wb.g.max * DIODE_MW.1 - DIODE_MW.0 < 2.0, "green trimmed to about red's power");
        assert!((wb.b.max * DIODE_MW.2 - DIODE_MW.0).abs() < 4.0, "blue trimmed to about red's power");
    }

    #[test]
    fn presets_survive_sanitizing_and_never_raise_output() {
        let mut ids = std::collections::HashSet::new();
        for p in presets() {
            assert!(ids.insert(p.id), "duplicate id {}", p.id);
            assert_eq!(p.color_balance.sanitized(), p.color_balance, "{} changes when sanitized", p.id);
            for c in [p.color_balance.r, p.color_balance.g, p.color_balance.b] {
                assert!(c.max <= 1.0 && c.min == 0.0, "{}: presets only trim", p.id);
            }
        }
    }
}
