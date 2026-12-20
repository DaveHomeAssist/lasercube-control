//! SVG import overhaul (T196, T197, T200) acceptance on the public API.
//!
//! 1. Golden compatibility: line art the old importer read correctly comes
//!    out bit for bit the same (polylines at both half extents and the
//!    500-point Show frame). Goldens were captured from main at b37072d.
//! 2. The probes that reproduced G1 to G4 and C1 on b37072d.
//! 3. Representative editor exports (Inkscape-, Illustrator- and Figma-style).
//! 4. SVG clip frames still go through the SafetyFilter: dimmer cap and the
//!    Show dwell guard hold for adversarial SVGs.

use laser_dac::LaserPoint;
use lasercube_control::clip::{load_clip, load_clip_with, svg_show_frame, ClipFile, ClipOptions, Framing, Playback, SVG_FRAME_POINTS};
use lasercube_control::safety::{is_lit, OutputState, SafetyConfig, SafetyFilter, SharedSafety};
use lasercube_control::svg_path::{parse_svg, parse_svg_polylines};
use std::path::Path;

const PPS: u32 = 25_000;

fn b64(bytes: &[u8]) -> String {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut o = String::new();
    for c in bytes.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            o.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    o
}

fn file(name: &str, svg: &str) -> ClipFile {
    ClipFile { name: name.into(), data: b64(svg.as_bytes()) }
}

fn render_golden(svg: &str) -> String {
    use std::fmt::Write;
    let mut s = String::new();
    for half in [0.5f32, 0.35] {
        let pls = parse_svg_polylines(svg, half).unwrap();
        writeln!(s, "half {half}").unwrap();
        for pl in &pls {
            writeln!(s, "pl {} {} {}", pl.color.0, pl.color.1, pl.color.2).unwrap();
            for (x, y) in &pl.points {
                writeln!(s, "{:08x} {:08x}", x.to_bits(), y.to_bits()).unwrap();
            }
        }
    }
    let pls = parse_svg_polylines(svg, 0.5).unwrap();
    writeln!(s, "frame {}", SVG_FRAME_POINTS).unwrap();
    for p in svg_show_frame(&pls, SVG_FRAME_POINTS) {
        writeln!(s, "{:08x} {:08x} {} {} {} {}", p.x.to_bits(), p.y.to_bits(), p.r, p.g, p.b, p.intensity).unwrap();
    }
    s
}

#[test]
fn golden_line_art_is_bit_identical_to_the_old_importer() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/svg");
    let mut n = 0;
    let mut names: Vec<_> = std::fs::read_dir(dir.join("compat")).unwrap().map(|e| e.unwrap().path()).collect();
    names.sort();
    for path in names {
        let svg = std::fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
        let stem = path.file_stem().unwrap().to_str().unwrap();
        // Windows checkouts may turn LF into CRLF; the golden is about the numbers, not line ends.
        let golden = std::fs::read_to_string(dir.join("golden").join(format!("{stem}.golden")))
            .unwrap()
            .replace("\r\n", "\n");
        let got = render_golden(&svg);
        if got != golden {
            let line = got.lines().zip(golden.lines()).position(|(a, b)| a != b);
            panic!("{stem}: differs from the b37072d golden at line {line:?}");
        }
        n += 1;
    }
    assert_eq!(n, 5, "all compat fixtures checked");
}

#[test]
fn probes_from_the_gap_report_now_import_correctly() {
    // G2: a cubic that used to be dropped now passes through its end point.
    let c = parse_svg(r##"<svg><path d="M0,0 C0,100 100,100 100,0 L100,50"/></svg>"##).unwrap();
    assert!(c.polylines[0].points.contains(&(100.0, 0.0)));
    assert!(c.polylines[0].points.len() > 8);
    // G2: a path of only Q used to be refused.
    assert!(parse_svg_polylines(r##"<svg><path d="M0,0 Q50,100 100,0"/></svg>"##, 0.5).is_ok());
    // G3: exponent and compact minus.
    let e = parse_svg(r##"<svg><path d="M0,0 L1e2,0 L100,100"/></svg>"##).unwrap();
    assert_eq!(e.polylines[0].points, [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
    let m = parse_svg(r##"<svg><path d="M0,0 L100-50 L100,100"/></svg>"##).unwrap();
    assert_eq!(m.polylines[0].points[1], (100.0, -50.0));
    // G4: circle, group transform, style / named / inherited colours.
    assert!(parse_svg_polylines(r##"<svg><circle cx="50" cy="50" r="40" stroke="#ff0000"/></svg>"##, 0.5).is_ok());
    let g = parse_svg(r##"<svg><line x1="0" y1="0" x2="10" y2="0"/><g transform="translate(100,0)"><rect x="0" y="0" width="10" height="10"/></g></svg>"##).unwrap();
    assert_eq!(g.polylines[1].points[0], (100.0, 0.0));
    let s = parse_svg(r##"<svg><line x2="10" style="stroke:#ff0000"/><line x2="10" stroke="red"/><g stroke="#00ff00"><line x2="10"/></g></svg>"##).unwrap();
    let cols: Vec<_> = s.polylines.iter().map(|p| p.color).collect();
    assert_eq!(cols, [(65535, 0, 0), (65535, 0, 0), (0, 65535, 0)]);
    // C1: an unreadable colour is reported, not silently full white.
    let u = parse_svg(r##"<svg><line x2="10" stroke="notacolour"/></svg>"##).unwrap();
    assert!(u.warnings.iter().any(|w| w.contains("unreadable colour 'notacolour'")), "{:?}", u.warnings);
    // N2: shapes in defs and comments are not drawn.
    let d = parse_svg(r##"<svg><!-- <line x2="5"/> --><defs><line x2="5"/></defs><line x2="9"/></svg>"##).unwrap();
    assert_eq!(d.polylines.len(), 1);
}

#[test]
fn inkscape_style_export() {
    let svg = r##"<?xml version="1.0" encoding="UTF-8" standalone="no"?>
<!-- Created with Inkscape (http://www.inkscape.org/) -->
<svg width="210mm" height="297mm" viewBox="0 0 210 297" version="1.1" id="svg5"
   xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape"
   xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd"
   xmlns="http://www.w3.org/2000/svg" xmlns:svg="http://www.w3.org/2000/svg">
  <sodipodi:namedview id="namedview7" pagecolor="#ffffff" inkscape:zoom="0.7"/>
  <defs id="defs2"/>
  <g inkscape:label="Layer 1" inkscape:groupmode="layer" id="layer1" transform="matrix(1.2,0,0,1.2,-10,-20)">
    <path style="fill:none;stroke:#00ff00;stroke-width:0.264583px;stroke-opacity:1"
       d="m 50.270833,80.697916 c 23.8125,-31.75 47.625,31.75 71.437497,0 l 10,10 h -20 v 5 z"
       id="path111" sodipodi:nodetypes="cccc"/>
    <ellipse style="fill:none;stroke:#ff0000" id="path222" cx="100" cy="150" rx="40" ry="20"/>
  </g>
</svg>"##;
    let imp = parse_svg(svg).unwrap();
    assert_eq!(imp.polylines.len(), 2, "path and ellipse, namedview ignored");
    assert_eq!(imp.polylines[0].color, (0, 65535, 0));
    assert_eq!(imp.polylines[1].color, (65535, 0, 0));
    assert!(imp.warnings.is_empty(), "{:?}", imp.warnings);
    assert_eq!(imp.viewbox, Some((0.0, 0.0, 210.0, 297.0)));
    // matrix(1.2 ...) applied: the path start 50.27 -> 50.27*1.2-10.
    let (x, y) = imp.polylines[0].points[0];
    assert!((x - 50.325).abs() < 1e-3 && (y - 76.8375).abs() < 1e-3, "{x} {y}");
    assert!(load_clip(vec![file("drawing.svg", svg)], None).is_ok());
}

#[test]
fn illustrator_style_export() {
    let svg = r##"<?xml version="1.0" encoding="utf-8"?>
<!-- Generator: Adobe Illustrator 28.0.0, SVG Export Plug-In . SVG Version: 6.00 Build 0)  -->
<svg version="1.1" id="Layer_1" xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" x="0px" y="0px"
	 viewBox="0 0 200 100" style="enable-background:new 0 0 200 100;" xml:space="preserve">
<style type="text/css">
	.st0{fill:none;stroke:#2E3192;stroke-miterlimit:10;}
	.st1{fill:#ED1C24;}
</style>
<polygon class="st0" points="10,90 50,10 90,90 "/>
<circle class="st1" cx="150" cy="50" r="30"/>
<rect x="5" y="5" class="st0" width="190" height="90"/>
</svg>"##;
    let imp = parse_svg(svg).unwrap();
    let cols: Vec<_> = imp.polylines.iter().map(|p| p.color).collect();
    assert_eq!(cols, [(0x2E * 257, 0x31 * 257, 0x92 * 257), (0xED * 257, 0x1C * 257, 0x24 * 257), (0x2E * 257, 0x31 * 257, 0x92 * 257)]);
    assert!(imp.warnings.iter().any(|w| w.contains("filled shapes drawn as outlines")), "{:?}", imp.warnings);
}

#[test]
fn figma_style_export() {
    let svg = r##"<svg width="64" height="64" viewBox="0 0 64 64" fill="none" xmlns="http://www.w3.org/2000/svg">
<path fill-rule="evenodd" clip-rule="evenodd" d="M32 4C16.536 4 4 16.536 4 32s12.536 28 28 28 28-12.536 28-28S47.464 4 32 4zm0 8a20 20 0 100 40 20 20 0 000-40z" fill="#18A0FB"/>
<path d="M20 32h24M32 20v24" stroke="white" stroke-width="4" stroke-linecap="round"/>
</svg>"##;
    let imp = parse_svg(svg).unwrap();
    assert_eq!(imp.polylines.len(), 4, "ring outer + inner, cross two strokes: {:?}", imp.warnings);
    assert_eq!(imp.polylines[0].color, (0x18 * 257, 0xA0 * 257, 0xFB * 257));
    assert_eq!(imp.polylines[2].color, (65535, 65535, 65535));
    // Outer circle radius 28 about (32,32).
    for &(x, y) in &imp.polylines[0].points {
        let r = ((x - 32.0).powi(2) + (y - 32.0).powi(2)).sqrt();
        assert!((r - 28.0).abs() < 0.1, "r={r}");
    }
}

#[test]
fn sequence_motion_and_playback_through_the_loader() {
    let f = |x: u32| format!(r##"<svg viewBox="0 0 100 100"><circle cx="{x}" cy="50" r="5" stroke="#00ff00"/></svg>"##);
    let files: Vec<_> = (0..10).map(|i| file(&format!("dot_{i:03}.svg"), &f(10 + i * 8))).collect();
    let clip = load_clip_with(files, ClipOptions { fps: Some(10.0), playback: Playback::Once, framing: Framing::Content }).unwrap();
    let centre = |fr: &[LaserPoint]| {
        let lit: Vec<_> = fr.iter().filter(|p| is_lit(p)).collect();
        lit.iter().map(|p| p.x).sum::<f32>() / lit.len() as f32
    };
    let xs: Vec<f32> = clip.frames.iter().map(|f| centre(f)).collect();
    assert!(xs.windows(2).all(|w| w[1] > w[0] + 0.05), "moves right every frame: {xs:?}");
    assert!(clip.frame_at(1.05).iter().all(|p| !is_lit(p)), "once: blank after the last frame");
}

fn run_filter(shared: &SharedSafety, frame: &[LaserPoint], secs: f32) -> Vec<LaserPoint> {
    let mut f = SafetyFilter::new(shared.clone());
    let mut out = Vec::new();
    let need = (PPS as f32 * secs) as usize;
    while out.len() < need {
        for c in frame.chunks(64) {
            let mut c = c.to_vec();
            f.apply(&mut c, PPS);
            out.extend(c);
        }
    }
    out
}

#[test]
fn svg_clip_frames_stay_under_the_dimmer_and_dwell_guard() {
    let shared = SharedSafety::new(SafetyConfig { brightness_cap: 0.1, ..SafetyConfig::default() });
    shared.set_output_state(OutputState::LaserOn);
    // Full white art, colours now read from styles: the dimmer still caps.
    let clip = load_clip(vec![file("w.svg", r##"<svg><style>.a{stroke:#fff}</style><circle class="a" cx="0" cy="0" r="10"/></svg>"##)], None).unwrap();
    let out = run_filter(&shared, &clip.frames[0], 0.5);
    assert!(out.iter().filter(|p| is_lit(p)).count() > 1000, "the circle is drawn");
    // Effective emission per channel = channel x intensity, the same measure
    // the safety module's own dimmer tests use (safety.rs keep-in fuzz test).
    let eff = |c: u16, i: u16| u32::from(c) * u32::from(i) / 65535;
    let peak = out.iter().map(|p| eff(p.r, p.intensity).max(eff(p.g, p.intensity)).max(eff(p.b, p.intensity))).max().unwrap();
    assert!(peak as f32 <= 0.1 * 65535.0 + 2.0, "dimmer caps emission: peak {peak}");

    // A zero-length path collapses to one spot: the Show dwell guard blanks it.
    let shared = SharedSafety::new(SafetyConfig { brightness_cap: 1.0, ..SafetyConfig::default() });
    shared.set_output_state(OutputState::LaserOn);
    let dot = load_clip(vec![file("dot.svg", r##"<svg><path d="M5 5 L5 5" stroke="#ff0000"/></svg>"##)], None).unwrap();
    let out = run_filter(&shared, &dot.frames[0], 1.0);
    let lit = out.iter().filter(|p| is_lit(p)).count();
    assert!(lit <= 250, "a static spot gets at most the 10 ms dwell allowance: {lit} lit samples");
}

#[test]
fn hold_stalled_on_a_static_last_frame_is_blanked_by_the_dwell_guard() {
    // T200: Hold keeps the last frame after the sequence ends. If that frame
    // is a static spot, the Show dwell guard still blanks it.
    let moving = r##"<svg viewBox="0 0 100 100"><line x1="10" y1="10" x2="90" y2="90" stroke="#00ff00"/></svg>"##;
    let spot = r##"<svg viewBox="0 0 100 100"><path d="M50 50 L50 50" stroke="#ff0000"/></svg>"##;
    let clip = load_clip_with(
        vec![file("hold_1.svg", moving), file("hold_2.svg", spot)],
        ClipOptions { fps: Some(10.0), playback: Playback::Hold, framing: Framing::Content },
    )
    .unwrap();
    assert_eq!(clip.frame_slot(0.05), Some(0));
    assert_eq!(clip.frame_slot(1.0), Some(1), "Hold stays on the last frame");
    let stalled = clip.frame_at(1.0);
    assert!(stalled.iter().any(is_lit), "Hold keeps the last frame lit before the filter");
    assert_eq!(clip.frame_at(5.0), stalled, "Hold does not blank on its own");

    let shared = SharedSafety::new(SafetyConfig { brightness_cap: 1.0, ..SafetyConfig::default() });
    shared.set_output_state(OutputState::LaserOn);
    let out = run_filter(&shared, &stalled, 1.0);
    let lit = out.iter().filter(|p| is_lit(p)).count();
    assert!(lit <= 250, "Hold stall on a static last frame gets at most the 10 ms dwell allowance: {lit} lit samples");
}

#[test]
fn hostile_svgs_are_refused_or_warned_never_panic() {
    for (svg, want_err) in [
        ("<svg>", true),
        ("<!DOCTYPE svg [<!ENTITY a \"aaaaaaaaaa\"><!ENTITY b \"&a;&a;&a;\">]><svg>&b;</svg>", true),
        ("<svg><use href=\"#u\" id=\"u\"/></svg>", true), // nothing drawable after the cycle is cut
        ("<svg><line x1=\"NaN\" x2=\"1\"/></svg>", true),
        ("<svg><path d=\"M0 0 L1e39 0\"/></svg>", true),
        ("<svg><g transform=\"scale(1e200)\"><g transform=\"scale(1e200)\"><line x2=\"1\"/></g></g></svg>", true),
        ("<svg><polyline points=\"0,0 1,1 2\"/></svg>", false),
    ] {
        let r = parse_svg_polylines(svg, 0.5);
        assert_eq!(r.is_err(), want_err, "{svg}: {r:?}");
    }
    let clipped = parse_svg(r##"<svg><circle cx="0" cy="0" r="10" stroke="#ff0000" clip-path="url(#c)"/><line x2="4" stroke="#00ff00"/></svg>"##).unwrap();
    assert_eq!(clipped.polylines.len(), 1, "clip-path skips the circle rather than drawing it unclipped");
    assert!(clipped.warnings.iter().any(|w| w.contains("clip-path is not supported")), "{:?}", clipped.warnings);
}
