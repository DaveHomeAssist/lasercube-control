//! T111: Validate `tools/fixtures/LaserCube_Control_16ch.gdtf`, `description.xml`,
//! and `LaserCube_Control_16ch_MA2.xml` against GDTF 1.2 structure and `src/dmx.rs`.

use lasercube_control::dmx::{DmxAudioMode, DmxColourMode, DmxShowLayer, DMX_FOOTPRINT};
use std::fs;
use std::path::Path;

#[test]
fn gdtf_description_and_archive_exist_and_match_dmx_decoder() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/fixtures");
    let xml = fs::read_to_string(root.join("description.xml"))
        .expect("tools/fixtures/description.xml must exist");
    let ma2 = fs::read_to_string(root.join("LaserCube_Control_16ch_MA2.xml"))
        .expect("tools/fixtures/LaserCube_Control_16ch_MA2.xml must exist");
    let gdtf_bytes = fs::read(root.join("LaserCube_Control_16ch.gdtf"))
        .expect("tools/fixtures/LaserCube_Control_16ch.gdtf must exist");

    // GDTF archive is a valid ZIP (PK\x03\x04 header) containing description.xml.
    assert!(gdtf_bytes.starts_with(b"PK\x03\x04"), "GDTF file must be a ZIP archive");
    assert!(
        gdtf_bytes.windows(b"description.xml".len()).any(|w| w == b"description.xml"),
        "GDTF ZIP archive must contain description.xml"
    );

    // GDTF 1.2 root and required top-level elements.
    assert!(xml.contains("<GDTF DataVersion=\"1.2\">"));
    assert!(xml.contains("<FixtureType "));
    assert!(xml.contains("<AttributeDefinitions>"));
    assert!(xml.contains("<DMXModes>"));
    assert!(xml.contains("<DMXMode "));

    // Verify all 16 channel offsets 1..=16 are declared in both GDTF and MA2 XML.
    for ch in 1..=DMX_FOOTPRINT {
        let gdtf_needle = format!("Offset=\"{ch}\"");
        assert!(xml.contains(&gdtf_needle), "GDTF missing {gdtf_needle}");
        let ma2_needle = format!("coarse=\"{ch}\"");
        assert!(ma2.contains(&ma2_needle), "MA2 XML missing {ma2_needle}");
    }

    // Verify channel range boundaries in GDTF match src/dmx.rs DmxShowLayer::decode.
    // Ch 1: 0-31 dark, 32-223 enabled, 224-255 disarm hold.
    assert!(xml.contains("DMXFrom=\"0/1\""));
    assert!(xml.contains("DMXFrom=\"32/1\""));
    assert!(xml.contains("DMXFrom=\"224/1\""));
    let mut ch = [0u8; DMX_FOOTPRINT];
    ch[0] = 31;
    assert!(!DmxShowLayer::decode(&ch).enable_gate);
    ch[0] = 32;
    assert!(DmxShowLayer::decode(&ch).enable_gate);
    ch[0] = 223;
    assert!(DmxShowLayer::decode(&ch).enable_gate);
    ch[0] = 224;
    assert!(!DmxShowLayer::decode(&ch).enable_gate);

    // Ch 3: Cues 1..=11 at 10..=119, reserved at 120..=255.
    for cue in 1..=11usize {
        let dmx_from = cue * 10;
        let needle = format!("DMXFrom=\"{dmx_from}/1\" Name=\"Cue {cue} ");
        assert!(xml.contains(&needle), "GDTF missing cue range: {needle}");
        ch[2] = dmx_from as u8;
        assert_eq!(DmxShowLayer::decode(&ch).cue_select, Some(cue));
    }
    ch[2] = 120;
    assert_eq!(DmxShowLayer::decode(&ch).cue_select, None);

    // Ch 4: Strobe 10..=249, open 0..=9 and 250..=255.
    assert!(xml.contains("Name=\"Strobe\""));
    assert!(xml.contains("DMXFrom=\"250/1\""));
    ch[3] = 9;
    assert!(DmxShowLayer::decode(&ch).strobe_hz.is_none());
    ch[3] = 10;
    assert!(DmxShowLayer::decode(&ch).strobe_hz.is_some());
    ch[3] = 250;
    assert!(DmxShowLayer::decode(&ch).strobe_hz.is_none());

    // Ch 5: Colour modes 0..=80+.
    for (v, expected) in [
        (0u8, DmxColourMode::CueDefault),
        (10, DmxColourMode::White),
        (20, DmxColourMode::Red),
        (30, DmxColourMode::Green),
        (40, DmxColourMode::Blue),
        (50, DmxColourMode::Cyan),
        (60, DmxColourMode::Magenta),
        (70, DmxColourMode::Yellow),
        (80, DmxColourMode::Rgb),
    ] {
        ch[4] = v;
        assert_eq!(DmxShowLayer::decode(&ch).colour_mode, expected);
    }

    // Ch 14: Audio modes 0..=9 Off, 10..=49 AudioGain, 50..=89 BeatStepCues, 90..=255 Reserved.
    for (v, expected) in [
        (0u8, DmxAudioMode::Off),
        (10, DmxAudioMode::AudioGain),
        (50, DmxAudioMode::BeatStepCues),
        (90, DmxAudioMode::Reserved),
    ] {
        ch[13] = v;
        assert_eq!(DmxShowLayer::decode(&ch).audio_mode, expected);
    }
}
