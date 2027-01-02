//! `.lcc` show files: the cue pads, scan rate and the whole safety config
//! (master brightness, colour balance, keep-in zone and horizon floor,
//! keep-out masks, flips / scale / offset calibration, dwell guard) as one
//! versioned JSON document.
//!
//! Loading a show is a configuration change only: the engine blacks out first
//! and stays DISARMED, so the operator re-arms (ARM, then LASER ON) on purpose.
//! The safety config goes through the same `sanitized()` clamps as any UI edit.
//! A cue that plays media saves the item's id and name (T199), not its bytes: on
//! a machine without that item the show still loads and the cue plays blank.
//!
//! T131: each cue may carry an `effects` layer stack. It is optional (absent
//! = none, and left out when empty), so files from before T131 load as they
//! were; every layer is clamped like a UI edit and more than
//! `effects::MAX_EFFECT_LAYERS` on one cue refuses the file.

use crate::cues::{CuePad, MAX_CUES};
use crate::patterns::PatternKind;
use crate::midi::{MidiMapping, MAX_MIDI_MAPPINGS};
use crate::safety::SafetyConfig;
use crate::timecode::{TimecodeCueEntry, MAX_TIMECODE_CUES};
use serde::{Deserialize, Serialize};

pub const FORMAT: &str = "lasercube-show";
pub const VERSION: u32 = 1;
/// Larger request bodies are refused before parsing.
pub const MAX_BYTES: usize = 256 * 1024;
const MAX_LABEL: usize = 40;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShowFile {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub saved_utc: String,
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pps: u32,
    pub safety: SafetyConfig,
    /// Optional v1.5 MIDI learn mappings saved alongside the show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub midi_mappings: Vec<MidiMapping>,
    /// Optional v2.0 timecode cue stack saved alongside the show.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timecode_cues: Vec<TimecodeCueEntry>,
    /// Optional show timeline loop and length (left out when default).
    #[serde(default, skip_serializing_if = "crate::timeline::TimelineSettings::is_default")]
    pub timeline: crate::timeline::TimelineSettings,
}

impl ShowFile {
    /// Check the document and normalise what can be normalised. Anything that
    /// would leave the engine in an unclear state is refused as a whole.
    pub fn validated(mut self) -> Result<ShowFile, String> {
        if self.format != FORMAT {
            return Err(format!("not a show file (format is '{}', expected '{FORMAT}')", self.format));
        }
        if self.version != VERSION {
            return Err(format!("show file version {} is not supported (this build reads version {VERSION})", self.version));
        }
        if self.cues.is_empty() || self.cues.len() > MAX_CUES {
            return Err(format!("a show needs 1 to {MAX_CUES} cue pads (this one has {})", self.cues.len()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for c in &mut self.cues {
            if c.id == 0 || c.id > 999 {
                return Err(format!("cue id {} is outside 1..999", c.id));
            }
            if !seen.insert(c.id) {
                return Err(format!("cue id {} appears twice", c.id));
            }
            c.label = c.label.trim().chars().take(MAX_LABEL).collect();
            if c.label.is_empty() {
                return Err(format!("cue {} has no label", c.id));
            }
            let hex = c.color.strip_prefix('#').unwrap_or("");
            if hex.len() != 6 || !hex.chars().all(|h| h.is_ascii_hexdigit()) {
                return Err(format!("cue {} color '{}' is not #rrggbb", c.id, c.color));
            }
            c.effects = crate::effects::sanitize_stack(std::mem::take(&mut c.effects))
                .map_err(|e| format!("cue {}: {e}", c.id))?;
            if let Some(m) = c.media.take() {
                c.media = Some(m.validated().map_err(|e| format!("cue {}: {e}", c.id))?);
                if !c.pattern.is_media() {
                    c.pattern = PatternKind::Media;
                }
            }
        }
        if !self.cues.iter().any(|c| c.id == self.active_cue) {
            self.active_cue = self.cues[0].id;
        }
        self.name = self.name.trim().chars().take(80).collect();
        self.safety = self.safety.sanitized();
        if self.midi_mappings.len() > MAX_MIDI_MAPPINGS {
            return Err(format!(
                "show file has {} MIDI mappings (max {MAX_MIDI_MAPPINGS})",
                self.midi_mappings.len()
            ));
        }
        let mut validated_midi = Vec::with_capacity(self.midi_mappings.len());
        for m in self.midi_mappings {
            validated_midi.push(m.validated()?);
        }
        self.midi_mappings = validated_midi;
        if self.timecode_cues.len() > MAX_TIMECODE_CUES {
            return Err(format!(
                "show file has {} timecode cues (max {MAX_TIMECODE_CUES})",
                self.timecode_cues.len()
            ));
        }
        for tc in &self.timecode_cues {
            if tc.cue_id == 0 || tc.cue_id > 999 {
                return Err(format!("timecode cue id {} is outside 1..999", tc.cue_id));
            }
        }
        self.timecode_cues.sort_by_key(|c| c.start_ms);
        self.timeline = std::mem::take(&mut self.timeline).sanitized();
        Ok(self)
    }

    /// Parse a request body or file: `{ "show": {...} }` or the bare document.
    pub fn parse(body: &[u8]) -> Result<ShowFile, String> {
        if body.len() > MAX_BYTES {
            return Err(format!("show file is larger than {} KiB", MAX_BYTES / 1024));
        }
        let v: serde_json::Value = serde_json::from_slice(body).map_err(|e| format!("show file is not JSON: {e}"))?;
        let doc = match v.get("show") {
            Some(inner) if v.get("format").is_none() => inner.clone(),
            _ => v,
        };
        let show: ShowFile = serde_json::from_value(doc).map_err(|e| format!("show file: {e}"))?;
        show.validated()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cues::default_cue_pads;

    fn base() -> ShowFile {
        ShowFile {
            format: FORMAT.into(),
            version: VERSION,
            name: "t".into(),
            saved_utc: String::new(),
            cues: default_cue_pads(),
            active_cue: 1,
            pps: 25_000,
            safety: SafetyConfig::default(),
            midi_mappings: Vec::new(),
            timecode_cues: Vec::new(),
            timeline: Default::default(),
        }
    }

    #[test]
    fn bad_documents_are_refused_whole() {
        let mut wrong_format = base();
        wrong_format.format = "x".into();
        assert!(wrong_format.validated().is_err());
        let mut future = base();
        future.version = 2;
        assert!(future.validated().unwrap_err().contains("version"));
        let mut dup = base();
        dup.cues[1].id = 1;
        assert!(dup.validated().unwrap_err().contains("twice"));
        let mut colour = base();
        colour.cues[0].color = "red".into();
        assert!(colour.validated().is_err());
        let mut empty = base();
        empty.cues.clear();
        assert!(empty.validated().is_err());
        assert!(ShowFile::parse(b"{\"format\":\"lasercube-show\",\"version\":1,\"extra\":1}").is_err());
        assert!(ShowFile::parse(&vec![b' '; MAX_BYTES + 1]).is_err());
    }

    #[test]
    fn media_refs_round_trip_and_older_files_have_none() {
        let mut s = base();
        let text = serde_json::to_string(&s).unwrap();
        assert!(!text.contains("media"), "pads without media write what they always did");
        assert!(ShowFile::parse(text.as_bytes()).unwrap().cues.iter().all(|c| c.media.is_none()));
        let media = crate::media::MediaRef { id: "0123456789ab".into(), name: "Logo".into() };
        s.cues[3].media = Some(media.clone());
        let back = ShowFile::parse(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(back.cues[3].media, Some(media));
        assert_eq!(back.cues[3].pattern, PatternKind::Media, "a pad with media plays it");
        s.cues[3].media.as_mut().unwrap().id = "../../etc".into();
        let e = ShowFile::parse(&serde_json::to_vec(&s).unwrap()).unwrap_err();
        assert!(e.contains("cue 4") && e.contains("hex"), "{e}");
    }

    #[test]
    fn keystone_round_trips_and_old_files_still_load() {
        let mut s = base();
        let k = crate::safety::Keystone {
            tl: [-0.6, 0.8],
            tr: [0.6, 0.8],
            br: [0.9, -0.7],
            bl: [-0.9, -0.7],
        };
        s.safety.keystone = Some(k);
        s.safety.attenuation_zones = vec![crate::safety::AttenuationZone {
            label: "camera".into(),
            x_min: -0.2,
            x_max: 0.2,
            y_min: -0.2,
            y_max: 0.2,
            factor: 0.3,
        }];
        let body = serde_json::to_vec(&s).unwrap();
        let back = ShowFile::parse(&body).unwrap();
        assert_eq!(back.safety.keystone, Some(k));
        assert_eq!(back.safety.attenuation_zones, s.safety.attenuation_zones, "T98 zones saved in .lcc");
        // A bad quad in a file is dropped to no warp, never applied.
        let mut bad = base();
        bad.safety.keystone = Some(crate::safety::Keystone { tr: [1.0, -1.0], br: [1.0, 1.0], ..k });
        let body = serde_json::to_vec(&bad).unwrap();
        assert_eq!(ShowFile::parse(&body).unwrap().safety.keystone, None);
        // Files saved before T77 have no keystone field.
        let mut v = serde_json::to_value(base()).unwrap();
        v["safety"].as_object_mut().unwrap().remove("keystone");
        v["safety"].as_object_mut().unwrap().remove("attenuation_zones");
        let old = ShowFile::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(old.safety.keystone, None);
    }

    #[test]
    fn bow_and_wide_angle_round_trip_are_bounded_and_old_files_still_load() {
        let mut s = base();
        (s.safety.bow_x, s.safety.bow_y, s.safety.flat_field_half_angle_deg) = (-0.125, 0.25, 22.5);
        let back = ShowFile::parse(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!(back.safety, s.safety);
        // Out of range, and a number too big for the field (it reads as infinite).
        let mut v = serde_json::to_value(base()).unwrap();
        v["safety"]["bow_x"] = serde_json::json!(-9.0);
        v["safety"]["bow_y"] = serde_json::json!(1e300);
        v["safety"]["flat_field_half_angle_deg"] = serde_json::json!(90.0);
        let back = ShowFile::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!((back.safety.bow_x, back.safety.bow_y, back.safety.flat_field_half_angle_deg), (-0.25, 0.0, 35.0));
        // Files saved before T179 have none of the three.
        for k in ["bow_x", "bow_y", "flat_field_half_angle_deg"] {
            v["safety"].as_object_mut().unwrap().remove(k).unwrap();
        }
        let old = ShowFile::parse(&serde_json::to_vec(&v).unwrap()).unwrap();
        assert_eq!(old.safety, base().safety);
    }

    #[test]
    fn values_are_clamped_like_any_ui_edit() {
        let mut s = base();
        s.safety.brightness_cap = 7.0;
        s.safety.scale_x = 9.0;
        s.active_cue = 77;
        let v = s.validated().unwrap();
        assert!(v.safety.brightness_cap <= 1.0);
        assert!(v.safety.scale_x <= 1.5);
        assert_eq!(v.active_cue, 1);
    }

    #[test]
    fn parse_accepts_wrapped_and_bare_documents() {
        let bare = serde_json::to_vec(&base()).unwrap();
        assert!(ShowFile::parse(&bare).is_ok());
        let wrapped = serde_json::to_vec(&serde_json::json!({ "show": base() })).unwrap();
        assert!(ShowFile::parse(&wrapped).is_ok());
    }
}
