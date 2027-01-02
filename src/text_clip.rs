//! Text clips (T256): typed words drawn with single-stroke letters.
//!
//! The media library stores the recipe (`.lltext`, JSON): the words, letters,
//! colour, size and motion. The frames are baked from it, so a text clip can
//! be opened and changed later. Frames fit the same field as SVG art (-0.5 to
//! 0.5) and reach the laser like any clip: through effects and the
//! SafetyFilter.
//!
//! The letters are the Hershey single-stroke fonts (public domain), kept in
//! `fonts/hershey.txt`. A laser draws each stroke once, where an outline font
//! would need every edge.

use crate::clip::{corner_points, Clip, Framing, Playback, DEFAULT_CLIP_FPS};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

pub const TEXT_FORMAT: &str = "lasercube-text";
pub const TEXT_VERSION: u32 = 1;
pub const TEXT_FILE: &str = "text.lltext";
pub const MAX_TEXT: usize = 120;
pub const MAX_LINES: usize = 4;
pub const MIN_SECS: f32 = 0.5;
pub const MAX_SECS: f32 = 30.0;
/// About 50 redraws a second at 25 kpps, like a rendered SVG.
pub const FRAME_POINTS: usize = 500;
/// Longer frames than this (about 40 redraws a second) come with a warning.
const FLICKER_POINTS: usize = 600;
/// Distance between lit points: the first that keeps every frame inside
/// [`FRAME_POINTS`] is used for the whole clip, so letters stay equally bright.
const SPACINGS: [f32; 7] = [0.010, 0.013, 0.017, 0.022, 0.028, 0.034, 0.040];
/// Font units: capitals are 21 high.
const LINE_HEIGHT: f32 = 32.0;
/// Letter height of scrolling text at full size, in laser units.
const SCROLL_HEIGHT: f32 = 0.6;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Font {
    #[default]
    Plain,
    Script,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Motion {
    #[default]
    Still,
    /// Right to left through the field, on one line.
    Scroll,
    /// One word at a time.
    Words,
    /// Letters appear one by one, then hold.
    Type,
    /// The beam writes every stroke, then holds.
    Write,
    Wave,
    /// Turns around its upright axis, like a sign.
    Spin,
    Pulse,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    pub text: String,
    #[serde(default)]
    pub font: Font,
    /// `#rrggbb`, `rainbow` (a hue per letter) or `rainbow_move`.
    pub color: String,
    /// Part of the field the text fills, 0.2 to 1.
    pub size: f32,
    #[serde(default)]
    pub motion: Motion,
    /// Length of one pass of the motion.
    pub secs: f32,
}

/// `.lltext` on disk.
#[derive(Serialize, Deserialize)]
struct TextFile {
    format: String,
    version: u32,
    /// Makes two clips with the same words two items.
    #[serde(default)]
    made: String,
    #[serde(flatten)]
    recipe: Recipe,
}

pub fn is_text_clip_name(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".lltext")
}

pub fn to_bytes(recipe: &Recipe, made: &str) -> Result<Vec<u8>, String> {
    let file = TextFile { format: TEXT_FORMAT.into(), version: TEXT_VERSION, made: made.into(), recipe: recipe.clone() };
    serde_json::to_vec_pretty(&file).map_err(|e| format!("text clip: {e}"))
}

pub fn recipe_from_bytes(bytes: &[u8]) -> Result<Recipe, String> {
    let file: TextFile = serde_json::from_slice(bytes).map_err(|e| format!("not a text clip: {e}"))?;
    if file.format != TEXT_FORMAT || file.version != TEXT_VERSION {
        return Err(format!("text clip version {} is not supported here", file.version));
    }
    Ok(file.recipe)
}

pub fn clip_from_bytes(bytes: &[u8]) -> Result<Clip, String> {
    bake(&recipe_from_bytes(bytes)?)
}

/// The words on one line, as a name for the item.
pub fn default_name(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn bake(recipe: &Recipe) -> Result<Clip, String> {
    let (lines, mut warnings) = clean(&recipe.text)?;
    if !recipe.size.is_finite() || !recipe.secs.is_finite() {
        return Err("size and time must be numbers".into());
    }
    let size = recipe.size.clamp(0.2, 1.0);
    let color = Color::parse(&recipe.color)?;
    let count = match recipe.motion {
        Motion::Still if color != Color::RainbowMove => 1,
        _ => (recipe.secs.clamp(MIN_SECS, MAX_SECS) * DEFAULT_CLIP_FPS).round() as usize,
    };
    let scenes = Scenes::new(&lines, recipe.font, recipe.motion, size);
    let shapes: Vec<Vec<Stroke>> = (0..count).map(|i| scenes.frame(i, count, &color)).collect();

    let render_all = |spacing: f32| -> Vec<Vec<LaserPoint>> { shapes.iter().map(|s| render(s, spacing)).collect() };
    let longest = |frames: &[Vec<LaserPoint>]| frames.iter().map(Vec::len).max().unwrap_or(0);
    let mut frames = Vec::new();
    for spacing in SPACINGS {
        frames = render_all(spacing);
        if longest(&frames) <= FRAME_POINTS {
            break;
        }
    }
    let most = longest(&frames);
    if most > FLICKER_POINTS {
        warnings.push(format!(
            "A lot to draw at once: {most} points, about {} redraws a second at 25 kpps, so it can flicker. Use fewer letters, Scroll or Words",
            25_000 / most
        ));
    }
    // Every frame takes equally long, so a word that is half there is as
    // bright as the whole one, and one dot is not redrawn on the spot.
    let length = most.max(FRAME_POINTS / 2);
    for f in &mut frames {
        rest(f, length);
    }
    Ok(Clip {
        name: default_name(&recipe.text),
        frames: Arc::new(frames),
        fps: DEFAULT_CLIP_FPS,
        files: 1,
        warnings,
        playback: Playback::Loop,
        framing: Framing::Content,
        ilda: false,
    })
}

/// Lines of drawable characters. What the letters do not cover is left out
/// and named.
fn clean(text: &str) -> Result<(Vec<String>, Vec<String>), String> {
    if text.chars().count() > MAX_TEXT {
        return Err(format!("Text is longer than {MAX_TEXT} characters"));
    }
    let mut unknown: Vec<char> = Vec::new();
    let mut lines = Vec::new();
    for line in text.lines() {
        let mut kept = String::new();
        for c in line.chars() {
            match c {
                '\u{2018}' | '\u{2019}' => kept.push('\''),
                '\u{201c}' | '\u{201d}' => kept.push('"'),
                '\u{2013}' | '\u{2014}' => kept.push('-'),
                '\u{2026}' => kept.push_str("..."),
                c if c.is_whitespace() => kept.push(' '),
                ' '..='~' => kept.push(c),
                c if !unknown.contains(&c) => unknown.push(c),
                _ => {}
            }
        }
        let kept = kept.trim();
        if !kept.is_empty() {
            lines.push(kept.to_string());
        }
    }
    let left_out: String = unknown.iter().filter(|c| !c.is_control()).map(char::to_string).collect::<Vec<_>>().join(" ");
    if lines.is_empty() {
        return Err(if left_out.is_empty() { "Type some text".into() } else { format!("The letters have no {left_out}") });
    }
    if lines.len() > MAX_LINES {
        return Err(format!("Text has more than {MAX_LINES} lines"));
    }
    let warnings = if left_out.is_empty() { vec![] } else { vec![format!("Left out, the letters have no: {left_out}")] };
    Ok((lines, warnings))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Color {
    Fixed((u16, u16, u16)),
    Rainbow,
    RainbowMove,
}

impl Color {
    fn parse(s: &str) -> Result<Color, String> {
        match s {
            "rainbow" => return Ok(Color::Rainbow),
            "rainbow_move" => return Ok(Color::RainbowMove),
            _ => {}
        }
        let hex = s.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
        let n = hex.and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or_else(|| format!("'{s}' is not a color"))?;
        if n == 0 {
            return Err("Black is no light. Pick another color".into());
        }
        let c = |shift: u32| ((n >> shift) & 255) as u16 * 257;
        Ok(Color::Fixed((c(16), c(8), c(0))))
    }

    /// Colour of letter `i` of `n`, `t` (0..1) into the clip.
    fn at(&self, i: usize, n: usize, t: f32) -> (u16, u16, u16) {
        let hue = i as f32 / n.max(1) as f32;
        match self {
            Color::Fixed(c) => *c,
            Color::Rainbow => crate::patterns::hue_rgb(hue),
            Color::RainbowMove => crate::patterns::hue_rgb(hue - t),
        }
    }
}

struct Glyph {
    advance: f32,
    strokes: Vec<Vec<(f32, f32)>>,
}

fn glyphs() -> &'static HashMap<(Font, char), Glyph> {
    static GLYPHS: OnceLock<HashMap<(Font, char), Glyph>> = OnceLock::new();
    GLYPHS.get_or_init(|| {
        let point = |p: &str| p.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
        include_str!("fonts/hershey.txt")
            .lines()
            .filter(|l| !l.starts_with("# "))
            .filter_map(|l| {
                let mut part = l.split('\t');
                let font = if part.next()? == "script" { Font::Script } else { Font::Plain };
                let c = part.next()?.chars().next()?;
                let advance = part.next()?.parse().ok()?;
                let strokes = part.next()?.split('|').filter(|s| !s.is_empty());
                let strokes = strokes.map(|s| s.split(' ').filter_map(point).collect()).collect();
                Some(((font, c), Glyph { advance, strokes }))
            })
            .collect()
    })
}

/// One letter placed in font units.
struct Letter {
    strokes: Vec<Vec<(f32, f32)>>,
    center_x: f32,
}

#[derive(Clone, Copy)]
struct Area {
    x0: f32,
    x1: f32,
    y0: f32,
    y1: f32,
}

/// Letters that show together, and the box they fill.
struct Block {
    letters: Vec<Letter>,
    area: Area,
    /// Number of the first letter in the whole text, for the rainbow.
    first: usize,
}

impl Block {
    fn new(lines: &[String], font: Font, first: usize) -> Block {
        let table = glyphs();
        let mut letters = Vec::new();
        for (row, line) in lines.iter().enumerate() {
            let set: Vec<&Glyph> = line.chars().filter_map(|c| table.get(&(font, c))).collect();
            let mut x = -set.iter().map(|g| g.advance).sum::<f32>() / 2.0;
            let y = -(row as f32) * LINE_HEIGHT;
            for g in set {
                if !g.strokes.is_empty() {
                    letters.push(Letter {
                        strokes: g.strokes.iter().map(|s| s.iter().map(|p| (p.0 + x, p.1 + y)).collect()).collect(),
                        center_x: x + g.advance / 2.0,
                    });
                }
                x += g.advance;
            }
        }
        // Capitals height at least, so "..." is not blown up to fill the field.
        let mut area = Area { x0: f32::MAX, x1: f32::MIN, y0: -((lines.len() - 1) as f32) * LINE_HEIGHT, y1: 21.0 };
        for &(x, y) in letters.iter().flat_map(|l| l.strokes.iter().flatten()) {
            area = Area { x0: area.x0.min(x), x1: area.x1.max(x), y0: area.y0.min(y), y1: area.y1.max(y) };
        }
        Block { letters, area, first }
    }

    fn width(&self) -> f32 {
        self.area.x1 - self.area.x0
    }

    fn height(&self) -> f32 {
        self.area.y1 - self.area.y0
    }
}

struct Stroke {
    points: Vec<(f32, f32)>,
    color: (u16, u16, u16),
}

/// The laid out text, ready to give the strokes of any frame.
struct Scenes {
    blocks: Vec<Block>,
    letters: usize,
    scale: f32,
    motion: Motion,
}

/// Height of a wave, in font units.
const WAVE: f32 = 7.0;

impl Scenes {
    fn new(lines: &[String], font: Font, motion: Motion, size: f32) -> Scenes {
        let mut blocks: Vec<Block> = Vec::new();
        let mut letters = 0;
        let groups: Vec<Vec<String>> = match motion {
            Motion::Words => lines.iter().flat_map(|l| l.split_whitespace()).map(|w| vec![w.to_string()]).collect(),
            Motion::Scroll => vec![vec![lines.join(" ")]],
            _ => vec![lines.to_vec()],
        };
        for g in groups {
            let b = Block::new(&g, font, letters);
            letters += b.letters.len();
            blocks.push(b);
        }
        let extra = if motion == Motion::Wave { 2.0 * WAVE } else { 0.0 };
        // One scale for every word, so they do not jump in size.
        let scale = blocks
            .iter()
            .map(|b| match motion {
                Motion::Scroll => SCROLL_HEIGHT / b.height(),
                _ => 1.0 / b.width().max(b.height() + extra),
            })
            .fold(f32::MAX, f32::min);
        Scenes { blocks, letters, scale: scale * size, motion }
    }

    fn frame(&self, i: usize, count: usize, color: &Color) -> Vec<Stroke> {
        use std::f32::consts::TAU;
        let t = i as f32 / count as f32;
        let block = &self.blocks[if self.motion == Motion::Words { i * self.blocks.len() / count } else { 0 }];
        let (cx, cy) = ((block.area.x0 + block.area.x1) / 2.0, (block.area.y0 + block.area.y1) / 2.0);
        let shown = match self.motion {
            // All there after 70% of the time.
            Motion::Type => ((t / 0.7) * block.letters.len() as f32) as usize + 1,
            _ => usize::MAX,
        };
        let (sx, sy) = match self.motion {
            Motion::Spin => ((t * TAU).cos(), 1.0),
            Motion::Pulse => {
                let s = 0.775 - 0.225 * (t * TAU).cos();
                (s, s)
            }
            _ => (1.0, 1.0),
        };
        let slide = match self.motion {
            Motion::Scroll => {
                let half = block.width() * self.scale / 2.0;
                (0.5 + half) - t * (1.0 + 2.0 * half)
            }
            _ => 0.0,
        };
        let mut out = Vec::new();
        for (k, letter) in block.letters.iter().take(shown).enumerate() {
            let color = color.at(block.first + k, self.letters, t);
            let lift = match self.motion {
                Motion::Wave => WAVE * (TAU * (letter.center_x / 90.0 - t)).sin(),
                _ => 0.0,
            };
            for s in &letter.strokes {
                let points = s
                    .iter()
                    .map(|&(x, y)| ((x - cx) * self.scale * sx + slide, (y - cy + lift) * self.scale * sy))
                    .collect();
                out.push(Stroke { points, color });
            }
        }
        match self.motion {
            Motion::Scroll => out.iter().flat_map(cut_to_field).collect(),
            Motion::Write => written(out, ((i + 1) as f32 / count as f32 / 0.8).min(1.0)),
            _ => out,
        }
    }
}

fn dist(a: (f32, f32), b: (f32, f32)) -> f32 {
    (b.0 - a.0).hypot(b.1 - a.1)
}

fn between(a: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

/// The parts of a stroke between x = -0.5 and 0.5.
fn cut_to_field(s: &Stroke) -> Vec<Stroke> {
    let mut parts: Vec<Vec<(f32, f32)>> = Vec::new();
    let mut open = false;
    for w in s.points.windows(2) {
        let (a, b) = (w[0], w[1]);
        let dx = b.0 - a.0;
        let (t0, t1) = if dx.abs() < 1e-9 {
            if a.0.abs() > 0.5 { (1.0, 0.0) } else { (0.0, 1.0) }
        } else {
            let (p, q) = ((-0.5 - a.0) / dx, (0.5 - a.0) / dx);
            (p.min(q).max(0.0), p.max(q).min(1.0))
        };
        if t0 >= t1 {
            open = false;
            continue;
        }
        if !open || t0 > 0.0 {
            parts.push(vec![between(a, b, t0)]);
        }
        if let Some(part) = parts.last_mut() {
            part.push(between(a, b, t1));
        }
        open = t1 >= 1.0;
    }
    parts.into_iter().map(|points| Stroke { points, color: s.color }).collect()
}

/// The first `part` of the drawing, by length.
fn written(strokes: Vec<Stroke>, part: f32) -> Vec<Stroke> {
    if part >= 1.0 {
        return strokes;
    }
    let length = |s: &Stroke| s.points.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>();
    let mut left = strokes.iter().map(length).sum::<f32>() * part;
    let mut out = Vec::new();
    for s in strokes {
        let mut points = vec![s.points[0]];
        for w in s.points.windows(2) {
            let d = dist(w[0], w[1]);
            if d >= left {
                points.push(between(w[0], w[1], left / d.max(1e-9)));
                out.push(Stroke { points, color: s.color });
                return out;
            }
            left -= d;
            points.push(w[1]);
        }
        out.push(Stroke { points, color: s.color });
    }
    out
}

/// Blanked travel to `to`: longer jumps get more points, and the mirrors get
/// two to settle on before the light comes on.
fn jump(out: &mut Vec<LaserPoint>, from: (f32, f32), to: (f32, f32)) {
    let n = 4 + (dist(from, to) * 8.0) as usize;
    for i in 1..=n {
        let p = between(from, to, i as f32 / n as f32);
        out.push(LaserPoint::blanked(p.0, p.1));
    }
    out.extend([LaserPoint::blanked(to.0, to.1); 2]);
}

/// Strokes in reading order, lit points `spacing` apart. Starts where it ends,
/// because the frame is drawn over and over.
fn render(strokes: &[Stroke], spacing: f32) -> Vec<LaserPoint> {
    let mut out = Vec::new();
    let Some(mut pos) = strokes.last().and_then(|s| s.points.last()).copied() else {
        return out;
    };
    for s in strokes {
        let pts = thin(&s.points, spacing);
        let (r, g, b) = s.color;
        let lit = |p: (f32, f32), out: &mut Vec<LaserPoint>| out.push(LaserPoint::new(p.0, p.1, r, g, b, 65535));
        jump(&mut out, pos, pts[0]);
        lit(pts[0], &mut out);
        let hold = corner_points(&pts);
        for (k, w) in pts.windows(2).enumerate() {
            let n = (dist(w[0], w[1]) / spacing).round().max(1.0) as usize;
            for i in 1..=n {
                lit(between(w[0], w[1], i as f32 / n as f32), &mut out);
            }
            for _ in 0..hold[k + 1] {
                lit(w[1], &mut out);
            }
        }
        // The end of a stroke gets a point more, or its tip stays dim.
        pos = pts[pts.len() - 1];
        lit(pos, &mut out);
    }
    out
}

/// Drop points of a curve that lie closer together than the lit points will.
fn thin(points: &[(f32, f32)], spacing: f32) -> Vec<(f32, f32)> {
    let corners = corner_points(points);
    let mut out = vec![points[0]];
    for (i, &p) in points.iter().enumerate().skip(1) {
        let last = i == points.len() - 1;
        if last || corners[i] > 1 || dist(out[out.len() - 1], p) >= spacing * 0.7 {
            out.push(p);
        }
    }
    out
}

/// Fill a frame to `length` points, dark, on the way back to its start.
fn rest(frame: &mut Vec<LaserPoint>, length: usize) {
    let at = |p: Option<&LaserPoint>| p.map_or((0.0, 0.0), |p| (p.x, p.y));
    let (from, to) = (at(frame.last()), at(frame.first()));
    let n = length.saturating_sub(frame.len());
    for i in 1..=n {
        let p = between(from, to, i as f32 / n as f32);
        frame.push(LaserPoint::blanked(p.0, p.1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{is_lit, OutputState, SafetyConfig, SafetyFilter, SharedSafety};

    const MOTIONS: [Motion; 8] =
        [Motion::Still, Motion::Scroll, Motion::Words, Motion::Type, Motion::Write, Motion::Wave, Motion::Spin, Motion::Pulse];

    fn recipe(text: &str, motion: Motion) -> Recipe {
        Recipe { text: text.into(), font: Font::Plain, color: "#00ff50".into(), size: 0.9, motion, secs: 2.0 }
    }

    fn lit_width(f: &[LaserPoint]) -> f32 {
        let xs = || f.iter().filter(|p| is_lit(p)).map(|p| p.x);
        xs().fold(f32::MIN, f32::max) - xs().fold(f32::MAX, f32::min)
    }

    #[test]
    fn both_fonts_have_every_typed_character() {
        for font in [Font::Plain, Font::Script] {
            for c in ' '..='~' {
                let g = glyphs().get(&(font, c)).unwrap_or_else(|| panic!("{font:?} {c}"));
                assert!(g.advance > 0.0 && (c == ' ') == g.strokes.is_empty(), "{font:?} {c}");
                assert!(g.strokes.iter().all(|s| s.len() > 1), "{font:?} {c}");
            }
        }
    }

    #[test]
    fn every_motion_fits_the_field_and_the_point_budget() {
        for motion in MOTIONS {
            for font in [Font::Plain, Font::Script] {
                for text in ["LASER", "Happy Birthday", "i", "OK\nGO!"] {
                    let clip = bake(&Recipe { font, size: 1.0, ..recipe(text, motion) }).unwrap();
                    assert_eq!(clip.frames.len(), if motion == Motion::Still { 1 } else { 50 });
                    assert!(clip.warnings.is_empty(), "{motion:?} {font:?} {text}: {:?}", clip.warnings);
                    for f in clip.frames.iter() {
                        assert!((FRAME_POINTS / 2..=FLICKER_POINTS).contains(&f.len()), "{motion:?} {text}: {}", f.len());
                        assert!(f.iter().all(|p| p.x.abs() <= 0.5001 && p.y.abs() <= 0.5001), "{motion:?} {text}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_default_guards_let_the_letters_through() {
        for motion in MOTIONS {
            for text in ["LASER", "Hi", "Happy Birthday", "i.", "8%&@"] {
                let clip = bake(&recipe(text, motion)).unwrap();
                let shared = SharedSafety::new(SafetyConfig::default());
                shared.set_output_state(OutputState::LaserOn);
                let mut filter = SafetyFilter::new(shared);
                let (mut sent, mut kept) = (0, 0);
                for f in clip.frames.iter() {
                    // Two redraws per clip frame, about what 25 kpps gives.
                    for _ in 0..2 {
                        let mut out = f.clone();
                        filter.apply(&mut out, 25_000);
                        sent += f.iter().filter(|p| is_lit(p)).count();
                        kept += out.iter().filter(|p| is_lit(p)).count();
                    }
                }
                assert!(kept * 100 >= sent * 97, "{motion:?} {text}: {kept} of {sent}");
            }
        }
    }

    #[test]
    fn motions_do_what_they_say() {
        let lit = |f: &[LaserPoint]| f.iter().filter(|p| is_lit(p)).count();
        let frames = |m| bake(&recipe("LASER SHOW", m)).unwrap().frames;
        for m in [Motion::Type, Motion::Write] {
            let f = frames(m);
            assert!(lit(&f[0]) * 5 < lit(&f[49]) && lit(&f[40]) == lit(&f[49]), "{m:?} grows, then holds");
            assert!(f.windows(2).all(|w| lit(&w[0]) <= lit(&w[1])), "{m:?} never loses a stroke");
        }
        let words = frames(Motion::Words);
        assert!(words[0] == words[24] && words[25] == words[49] && words[0] != words[25]);
        let spin = frames(Motion::Spin);
        assert!(lit_width(&spin[0]) > 0.8 && lit_width(&spin[12]) < 0.1);
        let scroll = frames(Motion::Scroll);
        let middle = |f: &[LaserPoint]| {
            let l: Vec<f32> = f.iter().filter(|p| is_lit(p)).map(|p| p.x).collect();
            l.iter().sum::<f32>() / l.len() as f32
        };
        assert!(middle(&scroll[2]) > 0.2 && middle(&scroll[48]) < -0.2, "right to left");
    }

    #[test]
    fn colours_are_checked_and_rainbow_changes_by_letter() {
        let with = |c: &str| bake(&Recipe { color: c.into(), ..recipe("ABC", Motion::Still) });
        for bad in ["#000000", "red", "#12", "#gggggg", "#é123"] {
            assert!(with(bad).is_err(), "{bad}");
        }
        let hues = |c: &Clip, i: usize| {
            let mut v: Vec<_> = c.frames[i].iter().filter(|p| is_lit(p)).map(|p| (p.r, p.g, p.b)).collect();
            v.dedup();
            v
        };
        assert_eq!(hues(&with("#ff0080").unwrap(), 0), [(65535, 0, 128 * 257)]);
        assert_eq!(hues(&with("rainbow").unwrap(), 0).len(), 3);
        let moving = with("rainbow_move").unwrap();
        assert!(moving.frames.len() == 50 && hues(&moving, 0) != hues(&moving, 10));
    }

    #[test]
    fn odd_text_is_refused_or_named() {
        for bad in ["", "  \n ", "é", &"x".repeat(MAX_TEXT + 1), "a\nb\nc\nd\ne"] {
            assert!(bake(&recipe(bad, Motion::Still)).is_err(), "{bad:?}");
        }
        assert!(bake(&Recipe { size: f32::NAN, ..recipe("A", Motion::Still) }).is_err());
        let clip = bake(&recipe("Caf\u{e9} \u{201c}8\u{201d}", Motion::Still)).unwrap();
        assert!(clip.warnings[0].contains('\u{e9}'), "{:?}", clip.warnings);
        let long = bake(&recipe(&"WORDS AND ".repeat(12), Motion::Still)).unwrap();
        assert!(long.warnings[0].contains("flicker"), "{:?}", long.warnings);
        assert!(bake(&recipe(&"WORDS AND ".repeat(12), Motion::Scroll)).unwrap().warnings.is_empty());
    }

    #[test]
    fn the_file_keeps_the_recipe() {
        let r = Recipe { font: Font::Script, ..recipe("Hey\nyou", Motion::Wave) };
        let bytes = to_bytes(&r, "x").unwrap();
        assert_eq!(recipe_from_bytes(&bytes).unwrap(), r);
        assert!(recipe_from_bytes(br##"{"format":"other","version":1,"text":"a","color":"#fff","size":1,"secs":1}"##).is_err());
        assert_eq!(clip_from_bytes(&bytes).unwrap().name, "Hey you");
    }
}
