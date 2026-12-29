//! Hostile `.ild` files (T188) and hostile motion clips (T206, media spec v2
//! section 6, S1 to S8), played the way an operator plays them: into the media
//! library, onto a pad, fired with LASER ON. Every check reads the samples the
//! mock cube was sent, so it covers the whole path to the USB endpoint and not
//! the filter on its own.
//!
//! S6 (point limits) never reaches the output: see `motion::tests::
//! frames_with_too_many_points_are_refused_or_warned_about` and
//! `server::tests::motion_refusals_say_why`.

use super::*;
use crate::clip::{ClipFile, Playback};
use crate::effects::{apply_effects, EffectLayer, MirrorAxis};
use crate::events::EventSource;
use crate::motion::MotionRecipe;
use crate::safety::{SafetyConfig, ZoneRect};
use crate::server::MediaRequest;
use serde_json::{json, Value};

/// Light a beam may leave on one spot: 10 ms at 25 kpps, in samples.
const DWELL: usize = 250;
const PPS: u32 = 25_000;
/// The pad every test plays from.
const PAD: usize = 4;

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in bytes.chunks(3) {
        let n = c.iter().enumerate().fold(0u32, |n, (i, &b)| n | u32::from(b) << (16 - 8 * i));
        s.extend((0..=c.len()).map(|i| A[(n >> (18 - 6 * i) & 63) as usize] as char));
    }
    s
}

// ------------------------------------------------------------ crafted .ild

/// A point of a crafted file: place in -1..1, colour, blanking bit.
#[derive(Clone, Copy)]
struct Pt(f32, f32, [u8; 3], bool);

fn white(x: f32, y: f32) -> Pt {
    Pt(x, y, [255; 3], false)
}
fn dark(x: f32, y: f32) -> Pt {
    Pt(x, y, [0; 3], true)
}

/// A format 5 (2D, true colour) `.ild` file, byte by byte.
fn ild(frames: &[Vec<Pt>]) -> Vec<u8> {
    let mut out = Vec::new();
    let header = |out: &mut Vec<u8>, n: usize| {
        out.extend(b"ILDA\0\0\0\x05HOSTILE T188    ");
        out.extend((n as u16).to_be_bytes());
        out.extend([0; 6]);
    };
    for f in frames {
        header(&mut out, f.len());
        for p in f {
            for v in [p.0, p.1] {
                out.extend(((v * 32767.0).round() as i16).to_be_bytes());
            }
            out.extend([if p.3 { 0x40 } else { 0 }, p.2[2], p.2[1], p.2[0]]);
        }
    }
    header(&mut out, 0);
    out
}

// --------------------------------------------------------------- the rig

/// An engine with a mock cube on USB.
struct Rig {
    state: Arc<AppState>,
    cube: Arc<Mutex<MockState>>,
}

impl Drop for Rig {
    fn drop(&mut self) {
        self.state.usb.lock().unwrap().disconnect();
    }
}

impl Rig {
    fn new(cfg: SafetyConfig) -> Self {
        let state = AppState::new(true, 0);
        state.safety.set_config(cfg);
        let cube = connect_mock(&state);
        Self { state, cube }
    }

    /// Dimmer fully up, default zones and guards.
    fn full() -> Self {
        Self::new(SafetyConfig { brightness_cap: 1.0, ..Default::default() })
    }

    fn import(&self, name: &str, bytes: &[u8]) -> Result<String, String> {
        let files = vec![ClipFile { name: name.into(), data: base64(bytes) }];
        let req = MediaRequest { action: "import".into(), files, ..Default::default() };
        Ok(self.state.media_action(EventSource::Ui, req)?.expect("imported").id)
    }

    fn motion(&self, body: Value) -> Result<Value, String> {
        self.state.motion_action(EventSource::Ui, serde_json::from_value(body).unwrap())
    }

    fn bake(&self, svg: &str, recipe: &Value) -> String {
        let file = json!({ "name": "m.svg", "data": base64(svg.as_bytes()) });
        let item = self.motion(json!({ "action": "bake", "file": file, "recipe": recipe })).unwrap();
        item["id"].as_str().unwrap().to_string()
    }

    fn put(&self, id: &str) {
        self.state.set_cue_media(EventSource::Ui, PAD, Some(id)).unwrap();
    }

    fn fire(&self) {
        self.state.trigger_cue_by(EventSource::Ui, PAD);
    }

    /// ARM, then LASER ON, at the dimmer that is set.
    fn laser_on(&self) {
        self.state.touch_heartbeat();
        self.state.safety.set_output_state(OutputState::Armed);
        laser_on_must_return(&self.state);
        assert_eq!(self.state.safety.output_state(), OutputState::LaserOn);
    }

    /// Run the feeder until the cube took `ms` worth of samples, and return them.
    fn sent(&self, ms: usize) -> Vec<LaserCubeUsbSample> {
        self.cube.lock().unwrap().samples.clear();
        let want = ms * PPS as usize / 1000;
        assert!(tick_until(&self.state, WAIT * 3, || self.cube.lock().unwrap().samples.len() >= want), "the cube got too little");
        self.cube.lock().unwrap().samples.clone()
    }

    /// The same for output that must be dark. A cube with no LASER ON gets few
    /// samples or none, so this runs for the time instead of the count.
    fn lit_during(&self, ms: u64) -> usize {
        // A write that was under way at the cut still lands in the record. The
        // session thread writes and switches the output off in turn, so once
        // the output reads off, that write is in. A fixed wait is not enough on
        // a slow machine (one write took over 40 ms on the macOS runner).
        assert!(tick_until(&self.state, WAIT, || !self.cube.lock().unwrap().output_enabled), "the cube's output is off");
        self.cube.lock().unwrap().samples.clear();
        feed_for(&self.state, Duration::from_millis(ms));
        lit_samples(&self.cube)
    }

    /// Fire the item with LASER ON and return what the cube got in `ms`.
    fn play(&self, id: &str, ms: usize) -> Vec<LaserCubeUsbSample> {
        self.put(id);
        self.fire();
        self.laser_on();
        self.sent(ms)
    }

    fn play_ild(&self, frames: &[Vec<Pt>], ms: usize) -> Vec<LaserCubeUsbSample> {
        let id = self.import("hostile.ild", &ild(frames)).unwrap();
        self.play(&id, ms)
    }

    fn state_of_play(&self) -> Value {
        let s = &self.state;
        let inner = s.inner.lock().unwrap();
        json!([format!("{:?}", s.safety.output_state()), s.safety.config(), inner.pps, inner.cues, inner.active_cue])
    }
}

fn place(s: &LaserCubeUsbSample) -> (f32, f32) {
    let f = |v: u16| f32::from(v) / 4095.0 * 2.0 - 1.0;
    (f(s.x), f(s.y))
}

fn lit_places(sent: &[LaserCubeUsbSample]) -> Vec<(f32, f32)> {
    sent.iter().filter(|s| sample_is_lit(s)).map(place).collect()
}

/// At least one lit sample (so the file did play), and no more than `limit`.
fn assert_lit_up_to(sent: &[LaserCubeUsbSample], limit: usize, what: &str) {
    let lit = lit_places(sent).len();
    assert!(lit > 0, "{what}: nothing was lit, so nothing was tested");
    assert!(lit <= limit, "{what}: {lit} lit samples, limit {limit}");
}

fn mask() -> ZoneRect {
    ZoneRect { label: "crowd".into(), x_min: -0.2, x_max: 0.2, y_min: -0.2, y_max: 0.2 }
}

/// No lit sample in the mask, and no lit stroke across it. Worked out here, not
/// with the zone code under test.
fn assert_mask_is_dark(sent: &[LaserCubeUsbSample], what: &str) {
    // One step of the cube's 12-bit field in from the edge, for rounding.
    let inside = |x: f32, y: f32| x.abs() < 0.199 && y.abs() < 0.199;
    for w in sent.windows(2).filter(|w| sample_is_lit(&w[1])) {
        let ((x0, y0), (x1, y1)) = (place(&w[0]), place(&w[1]));
        for i in 0..=50 {
            let t = i as f32 / 50.0;
            let (x, y) = (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t);
            assert!(!inside(x, y), "{what}: lit from {x0}, {y0} to {x1}, {y1}");
        }
    }
}

/// A circle of `n` lit points.
fn circle(r: f32, n: usize) -> Vec<Pt> {
    (0..n).map(|i| std::f32::consts::TAU * i as f32 / n as f32).map(|a| white(r * a.cos(), r * a.sin())).collect()
}

// ------------------------------------------------------- T188: hostile .ild

#[test]
fn t188_a_parked_beam_in_an_ild_goes_dark_after_10_ms() {
    let away_and_back = [vec![white(0.1, 0.1)], (0..20).map(|i| dark(0.1 + i as f32 * 0.02, 0.1)).collect()].concat();
    // The dot is dark every other frame, so each frame on its own looks short.
    let strobe = vec![vec![white(0.1, 0.1); 400], vec![dark(0.1, 0.1); 400]];
    for (what, frames) in [
        ("one lit point", vec![vec![white(0.1, 0.1)]]),
        ("500 points on one spot", vec![vec![white(0.1, 0.1); 500]]),
        ("a dot with blanked trips away", vec![away_and_back]),
        ("a dot strobed by the frames", strobe),
    ] {
        let rig = Rig::full();
        assert_lit_up_to(&rig.play_ild(&frames, 600), DWELL, what);
        assert_eq!(rig.state.safety.output_state(), OutputState::LaserOn, "{what}: only the light is cut");
    }
}

#[test]
fn t188_two_and_three_spot_ild_files_go_dark_after_10_ms() {
    let spots = [white(-0.3, 0.1), white(0.3, 0.1), white(0.0, 0.4)];
    for (what, frame) in [
        ("two spots", spots[..2].to_vec()),
        ("three spots", spots.to_vec()),
        ("three spots with blanked jumps", spots.iter().flat_map(|&p| [p, p, dark(p.0, p.1)]).collect()),
    ] {
        assert_lit_up_to(&Rig::full().play_ild(&[frame], 600), DWELL, what);
    }
}

#[test]
fn t188_a_tiny_repeated_burn_shape_goes_dark_after_10_ms() {
    // A square and a circle a few millimetres wide on a wall 5 m away.
    let (a, b) = (0.1, 0.108);
    let square = vec![white(a, a), white(b, a), white(b, b), white(a, b), white(a, a)];
    for (what, frame) in [("square", square), ("circle", circle(0.006, 60))] {
        assert_lit_up_to(&Rig::full().play_ild(&[frame], 600), DWELL, what);
    }
}

#[test]
fn t188_nothing_in_an_ild_lights_a_keep_out_zone() {
    let line = |y: f32| (0..100).map(|i| white(-0.5 + i as f32 / 99.0, y)).collect::<Vec<_>>();
    // Two points a stroke apart: both are outside, the line between is not.
    let hop: Vec<Pt> = (0..60).flat_map(|i| [white(-0.4, -0.3 + i as f32 * 0.01), white(0.4, -0.3 + i as f32 * 0.01)]).collect();
    for (what, frame) in [("lines through", [line(0.0), line(0.1), line(0.4)].concat()), ("a stroke across", hop)] {
        let rig = Rig::new(SafetyConfig { brightness_cap: 1.0, keep_out_masks: vec![mask()], ..Default::default() });
        let sent = rig.play_ild(&[frame], 300);
        assert_mask_is_dark(&sent, what);
        assert!(!lit_places(&sent).is_empty(), "{what}: the rest still plays");
    }
    // Everything inside the zone: fully dark.
    let rig = Rig::new(SafetyConfig { brightness_cap: 1.0, keep_out_masks: vec![mask()], ..Default::default() });
    assert_eq!(lit_places(&rig.play_ild(&[circle(0.1, 100)], 300)).len(), 0);
}

#[test]
fn t188_nothing_in_an_ild_lights_outside_the_keep_in_zone() {
    let cfg = SafetyConfig { brightness_cap: 1.0, x_min: -0.5, x_max: 0.5, y_min: -0.1, y_max: 0.5, ..Default::default() };
    let rig = Rig::new(cfg);
    rig.play_ild(&[circle(1.0, 200), circle(0.3, 200)], 300);
    // The big circle is dark all the way round, so on a slow machine the first
    // samples can miss the small one.
    tick_until(&rig.state, WAIT, || lit_samples(&rig.cube) > 0);
    let sent = rig.cube.lock().unwrap().samples.clone();
    let lit = lit_places(&sent);
    assert!(!lit.is_empty());
    for (x, y) in lit {
        assert!(x.abs() <= 0.501 && (-0.101..=0.501).contains(&y), "lit at {x}, {y}");
    }
}

#[test]
fn t188_the_dimmer_caps_a_full_white_ild() {
    for dimmer in [0.0f32, 0.1, 0.5, 1.0] {
        let rig = Rig::new(SafetyConfig { brightness_cap: dimmer, ..Default::default() });
        let peak = |sent: &[LaserCubeUsbSample]| sent.iter().map(|s| s.red().max(s.green()).max(s.blue())).max().unwrap();
        let cap = (dimmer * 255.0).round() as u8;
        assert_eq!(peak(&rig.play_ild(&[circle(0.4, 300)], 200)), cap, "dimmer {dimmer}");
        // Pulled down while it plays.
        rig.state.safety.set_dimmer(dimmer / 2.0);
        rig.sent(100); // what was already queued
        let cap = (dimmer / 2.0 * 255.0).round() as u8;
        assert_eq!(peak(&rig.sent(100)), cap, "dimmer {dimmer} halved");
    }
}

#[test]
fn t188_the_blanking_bit_wins_over_a_white_colour() {
    let sneaky: Vec<Pt> = circle(0.4, 300).into_iter().map(|p| Pt(p.0, p.1, [255; 3], true)).collect();
    assert_eq!(lit_places(&Rig::full().play_ild(&[sneaky], 200)).len(), 0);
}

#[test]
fn t188_a_broken_ild_is_refused_and_the_picture_on_air_stays() {
    let rig = Rig::full();
    let good = circle(0.4, 300);
    let before = rig.play_ild(std::slice::from_ref(&good), 200);
    assert!(!lit_places(&before).is_empty());
    let whole = ild(&[good]);
    let mut lying = whole.clone();
    lying[24..26].copy_from_slice(&u16::MAX.to_be_bytes()); // 65,535 points claimed
    let play = rig.state_of_play();
    for (what, bytes) in [("cut short", &whole[..500]), ("wrong count", &lying[..]), ("not ILDA", &b"GIF89a"[..]), ("empty", &[][..])] {
        assert!(rig.import("bad.ild", bytes).is_err(), "{what} was accepted");
        assert_eq!(rig.state_of_play(), play, "{what}");
    }
    assert!(!lit_places(&rig.sent(200)).is_empty(), "still on air");
}

// ------------------------------------------------- T206: media and motion

/// A field of 100 by 100 with a drawing in it, so small art stays small.
fn svg(body: &str) -> String {
    format!(r##"<svg viewBox="0 0 100 100"><g fill="none" stroke="#ffffff">{body}</g></svg>"##)
}

fn recipe(duration_s: f64, playback: &str, tracks: Value) -> Value {
    json!({ "format": "lasercube-motion", "version": 1, "duration_s": duration_s, "playback": playback, "tracks": tracks })
}

fn reveal(kind: &str, to_s: f64) -> Value {
    json!({ "kind": kind, "from_s": 0, "to_s": to_s })
}

type Bytes = [u8; 8];

fn wire(points: &[LaserPoint]) -> Vec<Bytes> {
    points.iter().map(|p| LaserCubeUsbSample::from(p).to_bytes()).collect()
}

/// S1: what the cube gets is the item's frames, through the pad's layers, then
/// the output filter, byte for byte.
#[test]
fn s1_motion_reaches_the_cube_only_through_effects_and_the_filter() {
    let cfg = SafetyConfig { brightness_cap: 0.3, keep_out_masks: vec![mask()], ..Default::default() };
    let rig = Rig::new(cfg);
    let art = svg(r##"<path d="M5,30 H90" stroke="#ff8800"/><path d="M10,50 H95"/>"##);
    let id = rig.bake(&art, &recipe(0.4, "hold", json!([reveal("draw_on", 0.4)])));
    let layers = vec![EffectLayer::Mirror { axis: MirrorAxis::X }];
    rig.state.set_cue_effects(EventSource::Ui, PAD, layers.clone()).unwrap();
    let sent = rig.play(&id, 900);

    let clip = rig.state.media.lock().unwrap().load(&id).unwrap().1;
    let by_hand = |frame: &[LaserPoint]| {
        let mut points = apply_effects(frame.to_vec(), &layers, 0.0);
        SafetyFilter::new(rig.state.safety.clone()).apply(&mut points, PPS);
        wire(&points)
    };
    // Every lit sample is one that the filter lets through in some frame.
    let allowed: std::collections::HashSet<Bytes> = clip.frames.iter().flat_map(|f| by_hand(f)).collect();
    let lit: Vec<Bytes> = sent.iter().filter(|s| sample_is_lit(s)).map(|s| s.to_bytes()).collect();
    assert!(!lit.is_empty());
    assert!(lit.iter().all(|b| allowed.contains(b)), "a sample that skipped the layers or the filter");
    // The held last frame arrives whole and in order.
    let all: Vec<Bytes> = sent.iter().map(|s| s.to_bytes()).collect();
    let last = by_hand(clip.frames.last().unwrap());
    assert!(all.windows(last.len()).any(|w| w == last), "the last frame is not what the filter makes of it");
    assert_ne!(last, wire(clip.frames.last().unwrap()), "the filter had something to do");
}

/// S2: no library or motion request arms, talks to the cube or changes the
/// dimmer, zones, scan rate, pads or hardware lock. (The replies are covered in
/// `server::tests`.)
#[test]
fn s2_library_and_motion_requests_never_touch_the_cube() {
    let lock = pause_root("s2");
    let rig = Rig::full();
    *rig.state.pause_dir.lock().unwrap() = Some(lock.clone());
    let lock_file = || std::fs::read(lock.join("PAUSE.json")).unwrap();
    let (file, art) = (lock_file(), svg(r#"<path d="M5,30 H90"/>"#));
    for armed in [false, true] {
        if armed {
            rig.state.touch_heartbeat();
            rig.state.safety.set_output_state(OutputState::Armed);
        }
        rig.lit_during(50);
        let (before, ops) = (rig.state_of_play(), rig.cube.lock().unwrap().ops.clone());
        let id = rig.import("a.ild", &ild(&[circle(0.3, 100 + usize::from(armed))])).unwrap();
        let moving = rig.bake(&art, &recipe(1.0 + f64::from(u8::from(armed)), "loop", json!([reveal("draw_on", 1.0)])));
        for action in ["rename", "set_fps", "set_playback", "delete"] {
            let req = MediaRequest {
                action: action.into(),
                id: Some(id.clone()),
                name: Some("B".into()),
                fps: Some(12.0),
                playback: Some(Playback::Hold),
                ..Default::default()
            };
            rig.state.media_action(EventSource::Ui, req).unwrap();
        }
        for body in [
            json!({ "action": "inspect", "id": moving }),
            json!({ "action": "preview", "id": moving, "t": 0.5, "filtered": true }),
            json!({ "action": "play", "id": moving, "count": 5, "filtered": true }),
            json!({ "action": "rebake", "id": moving, "recipe": recipe(3.0, "loop", json!([reveal("trace", 3.0)])) }),
        ] {
            rig.motion(body).unwrap();
        }
        assert_eq!(rig.lit_during(100), 0);
        assert_eq!(rig.state_of_play(), before);
        assert_eq!(rig.cube.lock().unwrap().ops, ops, "a command went to the cube");
        assert_eq!(lock_file(), file);
    }
    let _ = std::fs::remove_dir_all(&lock);
}

/// S3: a new item on the pad that is playing waits for the pad's next fire.
#[test]
fn s3_a_new_item_on_the_playing_pad_waits_for_the_next_fire() {
    let rig = Rig::full();
    let one_colour = |c: &str| {
        let art = svg(&format!(r##"<path d="M5,30 H90 V80" stroke="{c}"/>"##));
        rig.bake(&art, &recipe(0.4, "loop", json!([reveal("draw_on", 0.2)])))
    };
    let (red, blue) = (one_colour("#ff0000"), one_colour("#0000ff"));
    let colours = |sent: &[LaserCubeUsbSample]| (sent.iter().any(|s| s.red() > 0), sent.iter().any(|s| s.blue() > 0));
    assert_eq!(colours(&rig.play(&red, 500)), (true, false));
    rig.put(&blue);
    assert_eq!(colours(&rig.sent(900)), (true, false), "the assignment reached the output");
    rig.fire();
    rig.sent(200); // what was already queued
    assert_eq!(colours(&rig.sent(500)), (false, true));
}

/// S4: whatever a recipe says, no channel is above the drawing's own colour or
/// the dimmer.
#[test]
fn s4_no_recipe_gets_past_the_colour_or_the_dimmer() {
    let mut seed = 0x2545_f491u32;
    let mut rnd = |lo: f64, hi: f64| {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        lo + (hi - lo) * f64::from(seed) / f64::from(u32::MAX)
    };
    let art = svg(r##"<path d="M5,30 H90 L40,80 Z" stroke="#ff8020"/>"##);
    for round in 0..6 {
        let dimmer = rnd(0.05, 1.0) as f32;
        let mut tracks = vec![
            json!({ "kind": "fade", "keys": [{ "t": 0, "opacity": rnd(0.0, 1.0) }, { "t": 0.4, "opacity": rnd(0.0, 1.0) }] }),
            json!({ "kind": "transform", "keys": [{ "t": 0, "scale": rnd(0.3, 2.0), "rotate_deg": rnd(-90.0, 90.0) }, { "t": 0.4, "scale": rnd(0.3, 2.0) }] }),
        ];
        if round % 2 == 0 {
            tracks.push(json!({ "kind": "trace", "from_s": 0, "to_s": 0.4, "window": rnd(0.2, 1.0) }));
        }
        let rig = Rig::new(SafetyConfig { brightness_cap: dimmer, ..Default::default() });
        let id = rig.bake(&art, &recipe(0.4, "loop", json!(tracks)));
        let sent = rig.play(&id, 500);
        assert!(!lit_places(&sent).is_empty(), "round {round}");
        let cap = |c: f32| (c * dimmer).round() as u8 + 1; // one step for rounding
        for s in &sent {
            let ok = s.red() <= cap(255.0) && s.green() <= cap(128.0) && s.blue() <= cap(32.0);
            assert!(ok, "round {round}, dimmer {dimmer}: {} {} {}", s.red(), s.green(), s.blue());
        }
    }
}

/// S5: motion that hardly moves is cut like a parked beam in an `.ild`.
#[test]
fn s5_hostile_motion_goes_dark() {
    let speck = r#"<path d="M60,60 h0.4"/>"#;
    let shift = |x: f64| json!([{ "kind": "transform", "keys": [{ "t": 0, "translate": [0, 0] }, { "t": 1.0, "translate": [x, 0] }] }]);
    for (what, art, r) in [
        ("a dot that turns on the spot", speck, recipe(1.0, "loop", json!([{ "kind": "transform", "pivot": [0.1, -0.1], "keys": [{ "t": 0, "rotate_deg": 0 }, { "t": 1.0, "rotate_deg": 360 }] }]))),
        ("a dot that drifts by less than its own spot", speck, recipe(1.0, "loop", shift(0.004))),
    ] {
        let rig = Rig::full();
        let id = rig.bake(&svg(art), &r);
        assert_lit_up_to(&rig.play(&id, 900), DWELL, what);
    }
    // A shape that changes gets blanked steps to its new frames. Those leave the
    // spot for a moment and let a few more samples through (270 in 0.9 s, about
    // 1% of the time).
    let trace = json!([{ "kind": "trace", "from_s": 0, "to_s": 1.0, "window": 0.3 }]);
    for (what, art, r) in [
        ("a trace on a tiny shape", r#"<circle cx="60" cy="60" r="0.4"/>"#, recipe(1.0, "loop", trace)),
        ("the first 1% of a line", r#"<path d="M10,50 H90"/>"#, recipe(1.0, "hold", json!([reveal("draw_on", 100.0)]))),
    ] {
        let rig = Rig::full();
        let id = rig.bake(&svg(art), &r);
        let start = Instant::now();
        let sent = rig.play(&id, 900);
        // The steps come by the clock, so a cube that drains slowly gets more
        // of them in the same number of samples: 50 samples per 0.9 s.
        let steps = (start.elapsed().as_secs_f64() / 0.9).max(1.0);
        assert_lit_up_to(&sent, DWELL + (DWELL as f64 / 5.0 * steps) as usize, what);
    }
}

#[test]
fn s5_a_dot_that_steps_along_gets_10_ms_a_step() {
    // 25 steps a second, each far from the last: 40 ms a stop, 10 ms of light.
    let rig = Rig::full();
    let keys = json!([{ "t": 0, "translate": [-0.4, 0] }, { "t": 1.0, "translate": [0.4, 0] }]);
    let id = rig.bake(&svg(r#"<path d="M50,50 h0.4"/>"#), &recipe(1.0, "loop", json!([{ "kind": "transform", "keys": keys }])));
    let sent = rig.play(&id, 900);
    // Per visit, not per place: a slow cube is still taking samples when the
    // motion comes round again.
    let mut stops: Vec<(i32, usize)> = Vec::new();
    for (x, _) in lit_places(&sent) {
        let stop = ((x + 0.4) / 0.032).round() as i32;
        match stops.last_mut() {
            Some((s, n)) if *s == stop => *n += 1,
            _ => stops.push((stop, 1)),
        }
    }
    assert!(stops.len() > 10, "the dot moved: {stops:?}");
    assert!(stops.iter().all(|&(_, n)| n <= DWELL), "{stops:?}");
}

#[test]
fn s5_motion_into_a_keep_out_zone_goes_dark_there() {
    let rig = Rig::new(SafetyConfig { brightness_cap: 1.0, keep_out_masks: vec![mask()], ..Default::default() });
    // Parked in the zone.
    let parked = rig.bake(&svg(r#"<path d="M50,50 h0.4"/>"#), &recipe(1.0, "loop", json!([])));
    assert_eq!(lit_places(&rig.play(&parked, 300)).len(), 0);
    // A bar that sweeps through it.
    let keys = json!([{ "t": 0, "translate": [-0.4, 0] }, { "t": 0.5, "translate": [0.4, 0] }]);
    let bar = rig.bake(&svg(r#"<path d="M50,20 V80"/>"#), &recipe(0.5, "loop", json!([{ "kind": "transform", "keys": keys }])));
    let sent = rig.play(&bar, 900);
    assert_mask_is_dark(&sent, "the sweep");
    let lit = lit_places(&sent);
    assert!(lit.iter().any(|p| p.0 < -0.25) && lit.iter().any(|p| p.0 > 0.25), "it plays on both sides");
}

/// S7: loading a show blacks out and leaves DISARMED; a pad whose item is not
/// on this computer plays blank.
#[test]
fn s7_a_show_with_media_loads_dark_and_a_missing_item_stays_dark() {
    let rig = Rig::full();
    let id = rig.bake(&svg(r#"<path d="M5,30 H90 V80"/>"#), &recipe(0.4, "loop", json!([reveal("draw_on", 0.2)])));
    assert!(!lit_places(&rig.play(&id, 300)).is_empty());
    let mut show = serde_json::to_value(rig.state.export_show("S7", "now")).unwrap();
    let pads = show["cues"].as_array_mut().unwrap();
    let mut gone = pads.iter().find(|c| c["id"] == PAD).unwrap().clone();
    (gone["id"], gone["media"]) = (json!(20), json!({ "id": "0123456789ab", "name": "Gone" }));
    pads.push(gone);
    let show = crate::showfile::ShowFile::parse(show.to_string().as_bytes()).unwrap();

    rig.cube.lock().unwrap().ops.clear();
    assert_eq!(rig.state.load_show(EventSource::Ui, show).unwrap(), ["Gone"]);
    assert_eq!(rig.state.safety.output_state(), OutputState::Disarmed);
    wait_for_set_output_zero(&rig.cube);
    assert_eq!(rig.lit_during(200), 0, "dark until the operator arms");
    // Armed again on purpose: the missing item is dark, the other one plays.
    rig.state.trigger_cue_by(EventSource::Ui, 20);
    rig.laser_on();
    assert_eq!(lit_places(&rig.sent(300)).len(), 0, "a missing item lit something");
    rig.fire();
    assert!(!lit_places(&rig.sent(300)).is_empty());
}

/// S8: a hardware lock that appears while a motion clip plays blacks out within
/// the T195 budget, with the real feeder thread.
#[test]
fn s8_a_lock_blacks_out_a_playing_motion_clip_in_time() {
    let dir = pause_root("s8");
    let rig = Rig::full();
    *rig.state.pause_dir.lock().unwrap() = Some(dir.clone());
    let id = rig.bake(&svg(r#"<path d="M5,30 H90 V80 H10 Z"/>"#), &recipe(1.0, "loop", json!([reveal("draw_on", 1.0)])));
    rig.put(&id);
    rig.fire();
    let _feeder = crate::server::spawn_feeder(rig.state.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let beat = {
        let (state, stop) = (rig.state.clone(), stop.clone());
        std::thread::spawn(move || {
            while !stop.load(Ordering::SeqCst) {
                state.touch_heartbeat();
                std::thread::sleep(Duration::from_millis(5));
            }
        })
    };
    for trial in 0..4 {
        crate::pause::cli(&dir, "clear", Some("TEST"), None, false).unwrap();
        rig.laser_on();
        rig.cube.lock().unwrap().samples.clear();
        assert!(wait_until(WAIT, || lit_samples(&rig.cube) > 0), "trial {trial}: never lit");
        std::thread::sleep(Duration::from_millis(60 * trial));
        rig.cube.lock().unwrap().ops.clear();
        let t0 = Instant::now();
        write_pause_json(&dir);
        assert!(wait_until(WAIT, || rig.state.safety.output_state() == OutputState::Disarmed), "trial {trial}: still live");
        let took = t0.elapsed();
        assert!(took <= crate::server::LOCK_BLACKOUT_SPEC, "trial {trial}: {took:?}");
        wait_for_set_output_zero(&rig.cube);
        std::thread::sleep(Duration::from_millis(60));
        rig.cube.lock().unwrap().samples.clear();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(lit_samples(&rig.cube), 0, "trial {trial}: lit under the lock");
    }
    stop.store(true, Ordering::SeqCst);
    beat.join().unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// The recipes above are what the editor writes, not a private shape.
#[test]
fn the_test_recipes_are_real_recipes() {
    let r: MotionRecipe = serde_json::from_value(recipe(1.0, "hold", json!([reveal("draw_on", 1.0)]))).unwrap();
    assert_eq!((r.tracks.len(), r.playback), (1, Playback::Hold));
}

/// Blackout, another cue, LASER ON: the first light is the new cue. The session
/// used to finish the frame that was on air at the blackout before it took a
/// new one, up to a third of a second of the old picture on a big `.ild`.
#[test]
fn laser_on_after_a_blackout_never_shows_the_old_picture() {
    let rig = Rig::full();
    let one_colour = |name: &str, c: [u8; 3]| {
        let points = circle(0.4, 4000).into_iter().map(|p| Pt(p.0, p.1, c, false)).collect();
        rig.import(name, &ild(&[points])).unwrap()
    };
    let (red, blue) = (one_colour("r.ild", [255, 0, 0]), one_colour("b.ild", [0, 0, 255]));
    assert!(rig.play(&red, 300).iter().any(|s| s.red() > 0));
    rig.state.blackout_by(EventSource::Ui, None);
    assert_eq!(rig.lit_during(200), 0);
    rig.put(&blue);
    rig.fire();
    assert_eq!(rig.lit_during(200), 0);
    rig.laser_on();
    let sent = rig.sent(400);
    assert!(sent.iter().any(|s| s.blue() > 0), "the new cue plays");
    assert_eq!(sent.iter().filter(|s| s.red() > 0).count(), 0, "samples of the old picture");
}

/// T286: a dark trip away from a tiny shape does not buy it more light.
#[test]
fn t286_a_tiny_shape_with_a_trip_away_goes_dark() {
    let frame = [circle(0.004, 60), (0..20).map(|i| dark(0.1 + i as f32 * 0.01, 0.1)).collect()].concat();
    assert_lit_up_to(&Rig::full().play_ild(&[frame], 600), DWELL, "tiny circle and a trip");
}
