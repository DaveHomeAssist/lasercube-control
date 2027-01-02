//! Read converted video clips: `.llvclip` v2 from the Video studio, and v1
//! `.llvclip` / `.preview` files from the old standalone converter.
//!
//! Movies are decoded by the web view (see `video_studio.rs`). This maps already-baked integer points onto
//! [`laser_dac::LaserPoint`] frames and returns a [`crate::clip::Clip`] that
//! plays through the existing Clip Player path. Every frame still goes through
//! effects, crossfade and [`crate::safety::SafetyFilter`] at play time.

use crate::clip::{sanitize_fps, Clip, Framing, Playback, MAX_CLIP_FRAMES};
use laser_dac::LaserPoint;
use serde::Deserialize;
use serde_json::Value;

/// Longest clip the Video studio makes, and its frames at 30 fps.
pub const MAX_VIDEO_SECS: u64 = 30;
pub const MAX_VIDEO_FRAMES: usize = 900;
/// The old converter's own limits.
const V1_FRAMES: usize = 300;
const V1_SECS: u64 = 10;
/// Converter point budget per frame.
pub const MAX_VIDEO_POINTS: usize = 500;
/// File cap. In base64 it fits the media import body (`server::MAX_MEDIA_BODY`).
pub const MAX_VIDEO_BYTES: usize = 24 * 1024 * 1024;
pub const CLIP_FORMAT: &str = "lasercube-video-clip";
pub const CLIP_VERSION: u32 = 1;
/// What the Video studio writes.
pub const STUDIO_VERSION: u32 = 2;
const NAME_MAX: usize = 40;
pub const RATES: [u32; 5] = [10, 15, 20, 25, 30];

/// True when `name` is a converter clip file Laser Live can import.
pub fn is_video_clip_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(".llvclip") || lower.ends_with(".preview")
}

pub fn clip_from_bytes(name: &str, bytes: &[u8]) -> Result<Clip, String> {
    if bytes.len() > MAX_VIDEO_BYTES {
        return Err(format!(
            "{name}: file is {} bytes (limit {MAX_VIDEO_BYTES})",
            bytes.len()
        ));
    }
    if bytes.is_empty() {
        return Err(format!("{name}: empty file"));
    }
    let value: Value =
        serde_json::from_slice(bytes).map_err(|e| format!("{name}: not valid JSON ({e})"))?;
    let parsed = parse_document(name, &value)?;
    frames_to_clip(name, parsed)
}

struct ParsedClip {
    name: String,
    fps: f32,
    playback: Playback,
    frames: Vec<ParsedFrame>,
}

struct ParsedFrame {
    points: Vec<LaserPoint>,
    warning: String,
}

fn parse_document(file_name: &str, value: &Value) -> Result<ParsedClip, String> {
    let obj = value
        .as_object()
        .ok_or_else(|| format!("{file_name}: clip must be a JSON object"))?;
    if obj.get("format").and_then(Value::as_str) == Some(CLIP_FORMAT) {
        match obj.get("version").and_then(Value::as_u64) {
            Some(v) if v == u64::from(STUDIO_VERSION) => parse_studio(file_name, obj),
            _ => parse_llvclip(file_name, obj),
        }
    } else if obj.get("version").and_then(Value::as_u64) == Some(1) && obj.contains_key("recipe") {
        parse_preview(file_name, obj)
    } else {
        Err(format!(
            "{file_name}: not a lasercube-video-clip v1 or video_sim .preview file"
        ))
    }
}

/// `.llvclip` v2, written by the Video studio.
fn parse_studio(file_name: &str, obj: &serde_json::Map<String, Value>) -> Result<ParsedClip, String> {
    const KEYS: &[&str] = &[
        "converter", "end", "format", "fps", "frames", "movie", "name", "playback", "recipe", "start", "version",
    ];
    if obj.len() != KEYS.len() || KEYS.iter().any(|k| !obj.contains_key(*k)) {
        return Err(format!("{file_name}: unexpected or missing clip fields"));
    }
    if obj.get("converter").and_then(Value::as_str) != Some("laser_live") {
        return Err(format!("{file_name}: converter must be laser_live"));
    }
    if obj.get("movie").and_then(Value::as_str).is_none_or(|m| m.chars().count() > 120) {
        return Err(format!("{file_name}: invalid movie name"));
    }
    let (name, fps, playback) = parse_label(file_name, obj)?;
    parse_timing(file_name, obj, MAX_VIDEO_SECS)?;
    let recipe: crate::video_trace::Recipe = serde_json::from_value(obj["recipe"].clone())
        .map_err(|_| format!("{file_name}: invalid recipe"))?;
    if !recipe.valid() {
        return Err(format!("{file_name}: invalid recipe"));
    }
    let frames = parse_frames(file_name, obj.get("frames"), fps, obj, MAX_VIDEO_FRAMES)?;
    Ok(ParsedClip { name, fps, playback, frames })
}

/// The old converter mapped the picture edge to edge (+/-1), so the default
/// safety zone cut its sides off. Bring it to the field `.svg` art uses.
fn fit_v1(mut frames: Vec<ParsedFrame>) -> Vec<ParsedFrame> {
    for p in frames.iter_mut().flat_map(|f| f.points.iter_mut()) {
        p.x *= crate::video_trace::FIT;
        p.y *= crate::video_trace::FIT;
    }
    frames
}

fn parse_llvclip(
    file_name: &str,
    obj: &serde_json::Map<String, Value>,
) -> Result<ParsedClip, String> {
    const KEYS: &[&str] = &[
        "converter",
        "end",
        "format",
        "fps",
        "frames",
        "name",
        "playback",
        "recipe",
        "source",
        "start",
        "version",
    ];
    if obj.len() != KEYS.len() || KEYS.iter().any(|k| !obj.contains_key(*k)) {
        return Err(format!("{file_name}: unexpected or missing clip fields"));
    }
    if obj.get("format").and_then(Value::as_str) != Some(CLIP_FORMAT) {
        return Err(format!("{file_name}: unsupported clip format"));
    }
    if obj.get("version").and_then(Value::as_u64) != Some(u64::from(CLIP_VERSION)) {
        return Err(format!("{file_name}: unsupported clip version"));
    }
    if obj.get("converter").and_then(Value::as_str) != Some("video_sim") {
        return Err(format!("{file_name}: converter must be video_sim"));
    }
    let (name, fps, playback) = parse_label(file_name, obj)?;
    validate_timing_and_recipe(file_name, obj)?;
    let frames = fit_v1(parse_frames(file_name, obj.get("frames"), fps, obj, V1_FRAMES)?);
    Ok(ParsedClip { name, fps, playback, frames })
}

fn parse_label(file_name: &str, obj: &serde_json::Map<String, Value>) -> Result<(String, f32, Playback), String> {
    let name = sanitize_name(
        obj.get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("{file_name}: missing clip name"))?,
    )
    .map_err(|e| format!("{file_name}: {e}"))?;
    let fps = require_rate(file_name, obj.get("fps"))?;
    let playback = match obj.get("playback").and_then(Value::as_str) {
        Some("loop") => Playback::Loop,
        Some("once") => Playback::Once,
        Some("once_hold") => Playback::Hold,
        Some("ping_pong") => Playback::PingPong,
        Some(_) => return Err(format!("{file_name}: invalid playback")),
        None => return Err(format!("{file_name}: missing playback")),
    };
    Ok((name, fps, playback))
}

fn parse_preview(
    file_name: &str,
    obj: &serde_json::Map<String, Value>,
) -> Result<ParsedClip, String> {
    if obj.get("version").and_then(Value::as_u64) != Some(1) {
        return Err(format!("{file_name}: unsupported preview version"));
    }
    validate_timing_and_recipe(file_name, obj)?;
    let fps = require_rate(file_name, obj.get("rate"))?;
    let frames = fit_v1(parse_frames(file_name, obj.get("frames"), fps, obj, V1_FRAMES)?);
    let stem = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name);
    let name = sanitize_name(stem).unwrap_or_else(|_| "video preview".into());
    Ok(ParsedClip { name, fps, playback: Playback::Loop, frames })
}

fn require_rate(file_name: &str, value: Option<&Value>) -> Result<f32, String> {
    let n = value
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{file_name}: fps must be an integer"))?;
    if !RATES.contains(&(n as u32)) {
        return Err(format!("{file_name}: fps must be 10, 15, 20, 25 or 30"));
    }
    Ok(n as f32)
}

fn validate_timing_and_recipe(
    file_name: &str,
    obj: &serde_json::Map<String, Value>,
) -> Result<(), String> {
    let source = obj
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{file_name}: missing source fingerprint"))?;
    if source.len() != 64
        || !source
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(format!("{file_name}: invalid source fingerprint"));
    }
    parse_timing(file_name, obj, V1_SECS)?;
    let recipe = obj
        .get("recipe")
        .ok_or_else(|| format!("{file_name}: missing recipe"))?;
    validate_recipe(file_name, recipe)
}

fn parse_timing(file_name: &str, obj: &serde_json::Map<String, Value>, max_secs: u64) -> Result<(), String> {
    let start = obj
        .get("start")
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{file_name}: invalid start"))?;
    let end = obj
        .get("end")
        .and_then(Value::as_i64)
        .ok_or_else(|| format!("{file_name}: invalid end"))?;
    if start < 0 || end <= start || end - start > max_secs as i64 * 1_000_000 {
        return Err(format!(
            "{file_name}: trim must be a positive interval of at most {max_secs} s"
        ));
    }
    Ok(())
}

fn validate_recipe(file_name: &str, recipe: &Value) -> Result<(), String> {
    let obj = recipe
        .as_object()
        .ok_or_else(|| format!("{file_name}: invalid recipe"))?;
    const KEYS: &[&str] = &["blur", "detail", "look", "stability", "threshold", "width"];
    if obj.len() != KEYS.len() || KEYS.iter().any(|k| !obj.contains_key(*k)) {
        return Err(format!("{file_name}: invalid recipe"));
    }
    let look = obj.get("look").and_then(Value::as_str).unwrap_or("");
    if !matches!(
        look,
        "Outline" | "Silhouette" | "Colour Outline" | "Stable Colour"
    ) {
        return Err(format!("{file_name}: invalid look"));
    }
    let width = obj.get("width").and_then(Value::as_u64).unwrap_or(0);
    if width != 320 && width != 640 {
        return Err(format!("{file_name}: invalid recipe width"));
    }
    let threshold = obj.get("threshold").and_then(Value::as_u64).unwrap_or(0);
    if !(1..=255).contains(&threshold) {
        return Err(format!("{file_name}: invalid threshold"));
    }
    range_f(file_name, obj.get("blur"), 0.0, 3.0, "blur")?;
    range_f(file_name, obj.get("detail"), 0.25, 8.0, "detail")?;
    range_f(file_name, obj.get("stability"), 0.0, 0.5, "stability")?;
    Ok(())
}

fn range_f(
    file_name: &str,
    value: Option<&Value>,
    low: f64,
    high: f64,
    field: &str,
) -> Result<(), String> {
    let n = value
        .and_then(Value::as_f64)
        .ok_or_else(|| format!("{file_name}: invalid {field}"))?;
    if !n.is_finite() || n < low || n > high {
        return Err(format!("{file_name}: invalid {field}"));
    }
    Ok(())
}

fn expected_frames(start: i64, end: i64, fps: f32) -> usize {
    (((end - start) as u64 * fps as u64) + 999_999) as usize / 1_000_000
}

fn parse_frames(
    file_name: &str,
    frames: Option<&Value>,
    fps: f32,
    obj: &serde_json::Map<String, Value>,
    max: usize,
) -> Result<Vec<ParsedFrame>, String> {
    let list = frames
        .and_then(Value::as_array)
        .ok_or_else(|| format!("{file_name}: frames must be a list"))?;
    if list.is_empty() || list.len() > max || list.len() > MAX_CLIP_FRAMES {
        return Err(format!(
            "{file_name}: clip has {} frames (limit {max})",
            list.len()
        ));
    }
    let start = obj.get("start").and_then(Value::as_i64).unwrap_or(0);
    let end = obj.get("end").and_then(Value::as_i64).unwrap_or(0);
    let expect = expected_frames(start, end, fps);
    if list.len() != expect {
        return Err(format!(
            "{file_name}: expected {expect} frames for this trim and rate, got {}",
            list.len()
        ));
    }
    let mut out = Vec::with_capacity(list.len());
    for (i, frame) in list.iter().enumerate() {
        out.push(parse_frame(file_name, i, frame)?);
    }
    Ok(out)
}

#[derive(Deserialize)]
struct FrameIn {
    points: Vec<Vec<i64>>,
    kept: i64,
    warning: String,
    #[serde(default)]
    specks: Option<i64>,
    #[serde(default)]
    filtered: Option<i64>,
    #[serde(default)]
    rank_drops: Option<i64>,
    #[serde(default)]
    budget_drops: Option<i64>,
}

fn parse_frame(file_name: &str, index: usize, frame: &Value) -> Result<ParsedFrame, String> {
    let parsed: FrameIn = serde_json::from_value(frame.clone())
        .map_err(|_| format!("{file_name}: frame {} is invalid", index + 1))?;
    if parsed.points.len() > MAX_VIDEO_POINTS {
        return Err(format!(
            "{file_name}: frame {} has {} points (limit {MAX_VIDEO_POINTS})",
            index + 1,
            parsed.points.len()
        ));
    }
    if !(0..=32).contains(&parsed.kept) {
        return Err(format!(
            "{file_name}: frame {} has invalid kept count",
            index + 1
        ));
    }
    if !matches!(
        parsed.warning.as_str(),
        "" | "complexity limit" | "reduced" | "no path fits"
    ) {
        return Err(format!(
            "{file_name}: frame {} has invalid warning",
            index + 1
        ));
    }
    for extra in [
        parsed.specks,
        parsed.filtered,
        parsed.rank_drops,
        parsed.budget_drops,
    ]
    .into_iter()
    .flatten()
    {
        if !(0..=640 * 360).contains(&extra) {
            return Err(format!(
                "{file_name}: frame {} has invalid diagnostics",
                index + 1
            ));
        }
    }
    let mut points = Vec::with_capacity(parsed.points.len().max(1));
    for (pi, p) in parsed.points.iter().enumerate() {
        points.push(map_point(file_name, index, pi, p)?);
    }
    if points.is_empty() {
        points.push(LaserPoint::blanked(0.0, 0.0));
    }
    Ok(ParsedFrame {
        points,
        warning: parsed.warning,
    })
}

fn map_point(file_name: &str, frame: usize, index: usize, p: &[i64]) -> Result<LaserPoint, String> {
    if p.len() != 6 {
        return Err(format!(
            "{file_name}: frame {} point {} must have 6 integers",
            frame + 1,
            index + 1
        ));
    }
    let (x, y, r, g, b, lit) = (p[0], p[1], p[2], p[3], p[4], p[5]);
    if x.abs() > 10_000 || y.abs() > 10_000 {
        return Err(format!(
            "{file_name}: frame {} point {} is outside the field",
            frame + 1,
            index + 1
        ));
    }
    if !(0..=255).contains(&r) || !(0..=255).contains(&g) || !(0..=255).contains(&b) {
        return Err(format!(
            "{file_name}: frame {} point {} has invalid color",
            frame + 1,
            index + 1
        ));
    }
    if lit != 0 && lit != 1 {
        return Err(format!(
            "{file_name}: frame {} point {} has invalid lit flag",
            frame + 1,
            index + 1
        ));
    }
    let xf = x as f32 / 10_000.0;
    let yf = y as f32 / 10_000.0;
    if lit == 0 || (r == 0 && g == 0 && b == 0) {
        Ok(LaserPoint::blanked(xf, yf))
    } else {
        Ok(LaserPoint::new(
            xf,
            yf,
            (r as u16) * 257,
            (g as u16) * 257,
            (b as u16) * 257,
            65535,
        ))
    }
}

fn frames_to_clip(_file_name: &str, parsed: ParsedClip) -> Result<Clip, String> {
    let mut warnings = Vec::new();
    for (i, fr) in parsed.frames.iter().enumerate() {
        if !fr.warning.is_empty() && warnings.len() < 8 {
            let line = format!("frame {}: {}", i + 1, fr.warning);
            if !warnings.iter().any(|w| w == &line) {
                warnings.push(line);
            }
        }
    }
    let frames = std::sync::Arc::new(parsed.frames.into_iter().map(|f| f.points).collect());
    Ok(Clip {
        name: parsed.name,
        frames,
        fps: sanitize_fps(parsed.fps),
        files: 1,
        warnings,
        playback: parsed.playback,
        framing: Framing::default(),
        ilda: false,
    })
}

/// Trim, drop control characters, and cap at 40 characters.
pub fn sanitize_name(name: &str) -> Result<String, String> {
    let trimmed: String = name
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string();
    if trimmed.is_empty() {
        return Err("clip name is empty".into());
    }
    if trimmed.chars().count() > NAME_MAX {
        return Err(format!("clip name is longer than {NAME_MAX} characters"));
    }
    Ok(trimmed)
}

/// Default clip name from a file name stem.
pub fn name_from_file(file_name: &str) -> String {
    let stem = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(file_name);
    sanitize_name(stem).unwrap_or_else(|_| "video clip".into())
}

#[cfg(test)]
pub fn fixture_llvclip() -> Vec<u8> {
    fixture_llvclip_named("logo")
}

#[cfg(test)]
pub fn fixture_llvclip_named(name: &str) -> Vec<u8> {
    let frames: Vec<Value> = (0..2)
        .map(|i| {
            serde_json::json!({
                "points": [
                    [i * 100, 0, 255, 0, 0, 1],
                    [i * 100, 500, 0, 0, 0, 0]
                ],
                "kept": 1,
                "warning": if i == 1 { "reduced" } else { "" }
            })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({
        "format": CLIP_FORMAT,
        "version": 1,
        "name": name,
        "fps": 10,
        "playback": "loop",
        "converter": "video_sim",
        "source": "0".repeat(64),
        "start": 0,
        "end": 200_000,
        "recipe": {
            "width": 320,
            "look": "Colour Outline",
            "threshold": 100,
            "blur": 1.0,
            "detail": 1.25,
            "stability": 0.25
        },
        "frames": frames
    }))
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::ClipFile;
    use crate::clip::{decode_base64, load_clip};
    use crate::safety::{is_lit, OutputState, SafetyFilter, SharedSafety};

    fn b64(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk
                .iter()
                .enumerate()
                .fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    #[test]
    fn imports_llvclip_points_colours_and_blanking() {
        let clip = clip_from_bytes("logo.llvclip", &fixture_llvclip()).unwrap();
        assert_eq!(clip.name, "logo");
        assert_eq!(clip.frames.len(), 2);
        assert_eq!(clip.fps, 10.0);
        let p = clip.frames[0][0];
        assert!(is_lit(&p));
        assert_eq!(p.r, 255 * 257);
        assert_eq!(p.g, 0);
        assert!((p.x - 0.0).abs() < 1e-6);
        assert!(!is_lit(&clip.frames[0][1]));
        assert!(clip.warnings.iter().any(|w| w.contains("reduced")));
    }

    #[test]
    fn load_clip_accepts_one_video_file_and_refuses_a_mix() {
        let file = ClipFile {
            name: "logo.llvclip".into(),
            data: b64(&fixture_llvclip()),
        };
        let clip = load_clip(vec![file.clone()], Some(25.0)).unwrap();
        assert_eq!(clip.fps, 10.0, "video load keeps the converter rate");
        let svg = ClipFile {
            name: "a.svg".into(),
            data: b64(b"<svg><path d=\"M 0 0 L 10 10\" stroke=\"#ff0000\"/></svg>"),
        };
        match load_clip(vec![file, svg], None) {
            Err(err) => assert!(err.contains("one video clip"), "{err}"),
            Ok(_) => panic!("mixed video and svg must be refused"),
        }
    }

    #[test]
    fn rejects_oversize_points_bad_json_and_wrong_frame_count() {
        assert!(clip_from_bytes("x.llvclip", b"not json").is_err());
        let mut v: Value = serde_json::from_slice(&fixture_llvclip()).unwrap();
        v["frames"][0]["points"] = serde_json::json!(vec![vec![0, 0, 1, 2, 3, 1]; 501]);
        match clip_from_bytes("x.llvclip", &serde_json::to_vec(&v).unwrap()) {
            Err(err) => assert!(err.contains("500"), "{err}"),
            Ok(_) => panic!("501 points must be refused"),
        }
        v = serde_json::from_slice(&fixture_llvclip()).unwrap();
        v["frames"] = serde_json::json!([]);
        assert!(clip_from_bytes("x.llvclip", &serde_json::to_vec(&v).unwrap()).is_err());
        let huge = vec![b'x'; MAX_VIDEO_BYTES + 1];
        match clip_from_bytes("x.llvclip", &huge) {
            Err(err) => assert!(err.contains("limit"), "{err}"),
            Ok(_) => panic!("oversize file must be refused"),
        }
    }

    #[test]
    fn preview_snapshot_imports_with_stem_name() {
        let preview = serde_json::json!({
            "version": 1,
            "recipe": {
                "width": 320,
                "look": "Colour Outline",
                "threshold": 100,
                "blur": 1.0,
                "detail": 1.25,
                "stability": 0.25
            },
            "start": 0,
            "end": 100_000,
            "rate": 10,
            "source": "a".repeat(64),
            "frames": [{
                "points": [[1000, -2000, 0, 255, 0, 1]],
                "kept": 1,
                "warning": ""
            }]
        });
        let clip = clip_from_bytes("abcd.preview", &serde_json::to_vec(&preview).unwrap()).unwrap();
        assert_eq!(clip.name, "abcd");
        assert_eq!(clip.fps, 10.0);
        assert_eq!(clip.frames[0][0].g, 255 * 257);
        // Half size: the old converter filled +/-1, wider than the safety zone.
        assert!((clip.frames[0][0].x - 0.05).abs() < 1e-6);
        assert!((clip.frames[0][0].y + 0.1).abs() < 1e-6);
    }

    #[test]
    fn imported_frame_is_capped_by_the_safety_filter() {
        let clip = clip_from_bytes("logo.llvclip", &fixture_llvclip()).unwrap();
        let mut pts = clip.frame_at(0.0);
        let shared = SharedSafety::default();
        shared.set_dimmer(0.10);
        shared.set_output_state(OutputState::LaserOn);
        let mut filter = SafetyFilter::new(shared);
        filter.apply(&mut pts, 25_000);
        for p in &pts {
            let peak = (u32::from(p.r.max(p.g).max(p.b)) * u32::from(p.intensity)) / 65535;
            assert!(peak <= 6553 + 2, "dimmer cap must hold, peak={peak}");
        }
    }

    #[test]
    fn decode_round_trip_base64_fixture() {
        let raw = fixture_llvclip();
        let decoded = decode_base64(&b64(&raw)).unwrap();
        assert_eq!(decoded, raw);
    }
}
