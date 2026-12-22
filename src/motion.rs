//! SVG motion bake (T202 to T204, spec `media-picker-and-svg-motion-spec-v2.md` 5).
//!
//! A static SVG plus a recipe, or an SVG that already carries a SMIL subset,
//! becomes an ordered list of laser frames. Bake is a pure function: the same
//! inputs give byte-identical frames. Nothing here talks to the DAC or the
//! live SafetyFilter; the advisory dry run uses a fresh filter copy.

use crate::clip::{
    sanitize_fps, svg_show_frame_with, svg_show_order, svg_show_spacing, Playback, ShowFrameOptions,
    MAX_FRAME_POINTS, SVG_FRAME_POINTS,
};
use crate::ilda::BIG_FRAME_POINTS;
use crate::safety::{is_lit, OutputState, SafetyConfig, SafetyFilter, SharedSafety};
use crate::sha256::sha256_hex;
use crate::svg_doc::{import_parsed_tagged, PathTag, TaggedImport};
use crate::svg_path::{compute_bounds, normalize_polylines, union_bounds, Bounds, Polyline};
use crate::svg_xml::{parse_xml, XmlElement, XmlNode};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

pub const RECIPE_FORMAT: &str = "lasercube-motion";
pub const RECIPE_VERSION: u32 = 1;
pub const MAX_DURATION_S: f32 = 60.0;
pub const MAX_MOTION_FRAMES: usize = 1_500;
pub const MAX_ELEMENTS: usize = 2_000;
pub const MAX_FLAT_POINTS: usize = 200_000;
pub const BAKE_CPU: Duration = Duration::from_secs(10);
pub const FLICKER_WARN_HZ: f32 = 20.0;
const DEFAULT_PPS: u32 = 25_000;

/// Hard limits, overridable in tests.
#[derive(Clone, Copy, Debug)]
pub struct BakeLimits {
    pub max_duration_s: f32,
    pub max_frames: usize,
    pub max_elements: usize,
    pub max_flat_points: usize,
    pub cpu: Duration,
}

impl Default for BakeLimits {
    fn default() -> Self {
        Self {
            max_duration_s: MAX_DURATION_S,
            max_frames: MAX_MOTION_FRAMES,
            max_elements: MAX_ELEMENTS,
            max_flat_points: MAX_FLAT_POINTS,
            cpu: BAKE_CPU,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MotionRecipe {
    pub format: String,
    pub version: u32,
    #[serde(default = "default_duration")]
    pub duration_s: f32,
    #[serde(default = "default_fps")]
    pub fps: f32,
    #[serde(default)]
    pub playback: Playback,
    #[serde(default = "default_points")]
    pub points_per_frame: usize,
    #[serde(default)]
    pub tracks: Vec<Track>,
}

fn default_duration() -> f32 {
    6.0
}
fn default_fps() -> f32 {
    25.0
}
fn default_points() -> usize {
    SVG_FRAME_POINTS
}

impl Default for MotionRecipe {
    fn default() -> Self {
        Self {
            format: RECIPE_FORMAT.into(),
            version: RECIPE_VERSION,
            duration_s: 6.0,
            fps: 25.0,
            playback: Playback::Loop,
            points_per_frame: SVG_FRAME_POINTS,
            tracks: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track {
    #[serde(default = "star")]
    pub target: String,
    pub kind: String,
    #[serde(default)]
    pub from_s: f32,
    #[serde(default)]
    pub to_s: f32,
    #[serde(default)]
    pub easing: Easing,
    #[serde(default)]
    pub stagger_s: f32,
    #[serde(default = "document_order")]
    pub order: String,
    #[serde(default)]
    pub window: f32,
    #[serde(default)]
    pub pivot: [f32; 2],
    #[serde(default)]
    pub keys: Vec<Key>,
}

fn star() -> String {
    "*".into()
}
fn document_order() -> String {
    "document".into()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Key {
    pub t: f32,
    #[serde(default)]
    pub translate: Option<[f32; 2]>,
    #[serde(default)]
    pub scale: Option<f32>,
    #[serde(default)]
    pub scale_xy: Option<[f32; 2]>,
    #[serde(default)]
    pub rotate_deg: Option<f32>,
    #[serde(default)]
    pub skew_deg: Option<f32>,
    #[serde(default)]
    pub opacity: Option<f32>,
    #[serde(default)]
    pub stroke: Option<String>,
    #[serde(default)]
    pub easing: Option<Easing>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Easing {
    Named(String),
    Bezier([f32; 4]),
}

impl Default for Easing {
    fn default() -> Self {
        Easing::Named("linear".into())
    }
}

#[derive(Clone, Debug)]
pub struct BakedMotion {
    pub frames: Vec<Vec<LaserPoint>>,
    pub fps: f32,
    pub playback: Playback,
    pub warnings: Vec<String>,
    pub duration_s: f32,
    pub max_points: usize,
}

#[derive(Clone, Debug, Serialize)]
pub struct InspectElement {
    pub id: Option<String>,
    pub tag: String,
    pub path_length: f32,
    pub has_animation: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct InspectResult {
    pub elements: Vec<InspectElement>,
    pub animations: Vec<String>,
    pub duration_s: f32,
    pub warnings: Vec<String>,
}

/// Parse and check a recipe JSON document.
pub fn parse_recipe(json: &str) -> Result<MotionRecipe, String> {
    let r: MotionRecipe = serde_json::from_str(json).map_err(|e| format!("recipe JSON: {e}"))?;
    check_recipe(&r)?;
    Ok(r)
}

pub fn check_recipe(r: &MotionRecipe) -> Result<(), String> {
    if r.format != RECIPE_FORMAT {
        return Err(format!("recipe format must be {RECIPE_FORMAT}"));
    }
    if r.version != RECIPE_VERSION {
        return Err(format!("recipe version must be {RECIPE_VERSION}"));
    }
    if !r.duration_s.is_finite() || r.duration_s <= 0.0 {
        return Err("recipe duration_s must be a positive number".into());
    }
    if r.duration_s > MAX_DURATION_S {
        return Err(format!("bake duration is over {MAX_DURATION_S} s"));
    }
    let fps = sanitize_fps(r.fps);
    let frames = frame_count(r.duration_s, fps);
    if frames > MAX_MOTION_FRAMES {
        return Err(format!("bake is over {MAX_MOTION_FRAMES} frames"));
    }
    if r.points_per_frame == 0 || r.points_per_frame > MAX_FRAME_POINTS {
        return Err(format!("points_per_frame must be 1..={MAX_FRAME_POINTS}"));
    }
    for t in &r.tracks {
        match t.kind.as_str() {
            "draw_on" | "draw_off" | "trace" | "transform" | "fade" | "color" | "visible" => {}
            other => return Err(format!("unknown track kind '{other}'")),
        }
        easing_ok(&t.easing)?;
        for k in &t.keys {
            if let Some(e) = &k.easing {
                easing_ok(e)?;
            }
        }
    }
    Ok(())
}

fn easing_ok(e: &Easing) -> Result<(), String> {
    match e {
        Easing::Named(n) => match n.as_str() {
            "linear" | "ease_in" | "ease_out" | "ease_in_out" | "step" => Ok(()),
            other => Err(format!("unknown easing '{other}'")),
        },
        Easing::Bezier(p) => {
            if p.iter().all(|v| v.is_finite()) {
                Ok(())
            } else {
                Err("cubic-bezier easing is not finite".into())
            }
        }
    }
}

fn frame_count(duration_s: f32, fps: f32) -> usize {
    ((duration_s * fps).round() as usize).max(1)
}

/// Canonical JSON used in the media id (sorted keys via serde).
pub fn canonical_recipe(r: &MotionRecipe) -> Result<String, String> {
    serde_json::to_string(r).map_err(|e| format!("recipe json: {e}"))
}

pub fn motion_id(svg: &[u8], recipe: &MotionRecipe) -> Result<String, String> {
    let mut data = svg.to_vec();
    data.push(0);
    data.extend_from_slice(canonical_recipe(recipe)?.as_bytes());
    Ok(sha256_hex(&data)[..12].to_string())
}

pub fn frames_hash(frames: &[Vec<LaserPoint>]) -> String {
    let mut data = Vec::new();
    for f in frames {
        data.extend_from_slice(&(f.len() as u32).to_le_bytes());
        for p in f {
            data.extend_from_slice(&p.x.to_le_bytes());
            data.extend_from_slice(&p.y.to_le_bytes());
            for c in [p.r, p.g, p.b, p.intensity] {
                data.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    sha256_hex(&data)
}

// ---------------------------------------------------------------- inspect

pub fn inspect(svg: &str) -> Result<InspectResult, String> {
    let root = parse_xml(svg)?;
    if root.local() != "svg" {
        return Err(format!("root element is <{}>, not <svg>", root.local()));
    }
    let n = count_elements(&root);
    if n > MAX_ELEMENTS {
        return Err(format!("SVG has more than {MAX_ELEMENTS} elements"));
    }
    let mut warnings = Vec::new();
    let anims = collect_smil(&root, &mut warnings);
    let tagged = import_parsed_tagged(&root).unwrap_or_default();
    warnings.extend(tagged.warnings.iter().cloned());
    let mut elements = Vec::new();
    walk_inspect(&root, &tagged, &anims, &mut elements);
    let duration_s = smil_duration(&anims).unwrap_or(0.0).min(MAX_DURATION_S);
    Ok(InspectResult { elements, animations: anims.iter().map(|a| a.label.clone()).collect(), duration_s, warnings })
}

fn walk_inspect(el: &XmlElement, tagged: &TaggedImport, anims: &[SmilAnim], out: &mut Vec<InspectElement>) {
    let tag = el.local();
    if matches!(tag, "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse" | "g" | "svg") {
        let id = el.attr("id").map(|s| s.to_string());
        let path_length = tagged
            .polylines
            .iter()
            .zip(tagged.tags.iter())
            .filter(|(_, t)| id.as_ref().is_some_and(|i| t.id.as_ref() == Some(i) || t.ancestors.iter().any(|a| a == i)))
            .map(|(p, _)| poly_len(&p.points))
            .sum();
        let has_animation = anims.iter().any(|a| match (&a.target_id, &id) {
            (Some(tid), Some(i)) => tid == i,
            (None, _) => a.parent_is(el),
            _ => false,
        });
        out.push(InspectElement { id, tag: tag.into(), path_length, has_animation });
    }
    for c in el.elements() {
        walk_inspect(c, tagged, anims, out);
    }
}

fn count_elements(el: &XmlElement) -> usize {
    1 + el.elements().map(count_elements).sum::<usize>()
}

// ---------------------------------------------------------------- SMIL

#[derive(Clone, Debug)]
struct SmilAnim {
    kind: SmilKind,
    target_id: Option<String>,
    attr: String,
    transform_type: String,
    begin: Vec<f32>,
    dur: f32,
    end: Option<f32>,
    repeat_count: Repeat,
    fill_freeze: bool,
    values: Vec<String>,
    key_times: Vec<f32>,
    calc: CalcMode,
    splines: Vec<[f32; 4]>,
    path: Option<String>,
    rotate: MotionRotate,
    additive_sum: bool,
    label: String,
    unsupported: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SmilKind {
    Animate,
    Transform,
    Motion,
    Set,
}

#[derive(Clone, Copy, Debug)]
enum Repeat {
    Count(f32),
    Indefinite,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum CalcMode {
    Linear,
    Discrete,
    Paced,
    Spline,
}

#[derive(Clone, Copy, Debug)]
enum MotionRotate {
    None,
    Auto,
    AutoReverse,
    Deg(f32),
}

impl SmilAnim {
    fn parent_is(&self, _el: &XmlElement) -> bool {
        self.target_id.is_none()
    }
}

fn collect_smil(root: &XmlElement, warnings: &mut Vec<String>) -> Vec<SmilAnim> {
    let mut out = Vec::new();
    collect_smil_walk(root, None, warnings, &mut out);
    out
}

fn collect_smil_walk(el: &XmlElement, parent_id: Option<&str>, warnings: &mut Vec<String>, out: &mut Vec<SmilAnim>) {
    let name = el.local();
    if matches!(name, "animate" | "animateTransform" | "animateMotion" | "set" | "animateColor") {
        if let Some(a) = parse_smil(el, parent_id, warnings) {
            out.push(a);
        }
    }
    let next_parent = el.attr("id").or(parent_id);
    for c in el.elements() {
        collect_smil_walk(c, next_parent, warnings, out);
    }
}

fn parse_smil(el: &XmlElement, parent_id: Option<&str>, warnings: &mut Vec<String>) -> Option<SmilAnim> {
    let name = el.local();
    if name == "animateColor" {
        warnings.push("animateColor is not supported; ignored".into());
        return None;
    }
    if el.attr("accumulate").is_some_and(|v| v == "sum") {
        warnings.push("accumulate=\"sum\" is not supported; ignored".into());
    }
    let href = el.attr("href").or_else(|| el.attr("xlink:href")).map(|h| h.trim().trim_start_matches('#').to_string());
    let target_id = href.or_else(|| parent_id.map(|s| s.to_string()));
    let begin_raw = el.attr("begin").unwrap_or("0s");
    if begin_is_event(begin_raw) {
        warnings.push(format!("SMIL begin '{begin_raw}' is an event or syncbase; animation ignored"));
        return Some(SmilAnim {
            kind: SmilKind::Animate,
            target_id,
            attr: String::new(),
            transform_type: String::new(),
            begin: vec![0.0],
            dur: 0.0,
            end: None,
            repeat_count: Repeat::Count(1.0),
            fill_freeze: false,
            values: Vec::new(),
            key_times: Vec::new(),
            calc: CalcMode::Linear,
            splines: Vec::new(),
            path: None,
            rotate: MotionRotate::None,
            additive_sum: false,
            label: format!("{name} ignored"),
            unsupported: true,
        });
    }
    let begin = parse_begin_list(begin_raw, warnings);
    let dur = el.attr("dur").and_then(|s| parse_clock(s).ok()).unwrap_or(0.0);
    let end = el.attr("end").and_then(|s| {
        if begin_is_event(s) {
            warnings.push(format!("SMIL end '{s}' is an event or syncbase; ignored"));
            None
        } else {
            parse_clock(s).ok()
        }
    });
    let repeat_count = match el.attr("repeatCount") {
        Some("indefinite") => Repeat::Indefinite,
        Some(v) => Repeat::Count(v.parse().unwrap_or(1.0)),
        None => {
            if let Some(rd) = el.attr("repeatDur").and_then(|s| parse_clock(s).ok()) {
                if dur > 0.0 {
                    Repeat::Count((rd / dur).max(1.0))
                } else {
                    Repeat::Count(1.0)
                }
            } else {
                Repeat::Count(1.0)
            }
        }
    };
    let fill_freeze = el.attr("fill").unwrap_or("remove") == "freeze";
    let mut values: Vec<String> = if let Some(v) = el.attr("values") {
        v.split(';').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect()
    } else {
        let from = el.attr("from").map(|s| s.to_string());
        let to = el.attr("to").map(|s| s.to_string());
        let by = el.attr("by").map(|s| s.to_string());
        match (from, to, by) {
            (Some(f), Some(t), _) => vec![f, t],
            (None, Some(t), _) => vec![t.clone(), t],
            (Some(f), None, Some(b)) => vec![f.clone(), add_numeric(&f, &b).unwrap_or(b)],
            (None, None, Some(b)) => vec!["0".into(), b],
            (Some(f), None, None) => vec![f.clone(), f],
            _ => el.attr("to").map(|t| vec![t.to_string()]).unwrap_or_default(),
        }
    };
    if name == "set" {
        if let Some(t) = el.attr("to") {
            values = vec![t.to_string()];
        }
    }
    let key_times = el
        .attr("keyTimes")
        .map(|s| s.split(';').filter_map(|p| p.trim().parse().ok()).collect())
        .unwrap_or_default();
    let calc = match el.attr("calcMode").unwrap_or(if name == "animateMotion" { "paced" } else { "linear" }) {
        "discrete" => CalcMode::Discrete,
        "paced" => CalcMode::Paced,
        "spline" => CalcMode::Spline,
        _ => CalcMode::Linear,
    };
    let splines = el
        .attr("keySplines")
        .map(|s| {
            s.split(';')
                .filter_map(|p| {
                    let n: Vec<f32> = p.split(|c: char| c.is_whitespace() || c == ',').filter_map(|x| x.parse().ok()).collect();
                    (n.len() == 4).then_some([n[0], n[1], n[2], n[3]])
                })
                .collect()
        })
        .unwrap_or_default();
    let path = el.attr("path").map(|s| s.to_string()).or_else(|| {
        el.elements().find(|c| c.local() == "mpath").and_then(|m| {
            m.attr("href").or_else(|| m.attr("xlink:href")).map(|h| h.trim().trim_start_matches('#').to_string())
        })
    });
    let rotate = match el.attr("rotate").unwrap_or("") {
        "auto" => MotionRotate::Auto,
        "auto-reverse" => MotionRotate::AutoReverse,
        "" => MotionRotate::None,
        other => other.parse().map(MotionRotate::Deg).unwrap_or(MotionRotate::None),
    };
    let kind = match name {
        "animateTransform" => SmilKind::Transform,
        "animateMotion" => SmilKind::Motion,
        "set" => SmilKind::Set,
        _ => SmilKind::Animate,
    };
    Some(SmilAnim {
        kind,
        target_id,
        attr: el.attr("attributeName").unwrap_or("").to_string(),
        transform_type: el.attr("type").unwrap_or("translate").to_string(),
        begin,
        dur,
        end,
        repeat_count,
        fill_freeze,
        values,
        key_times,
        calc,
        splines,
        path,
        rotate,
        additive_sum: el.attr("additive").unwrap_or("replace") == "sum",
        label: format!("{name} {}", el.attr("attributeName").unwrap_or(el.attr("type").unwrap_or(""))),
        unsupported: false,
    })
}

fn begin_is_event(s: &str) -> bool {
    let t = s.trim();
    t.contains("click")
        || t.contains("begin")
        || t.contains("end")
        || t.contains("repeat")
        || t.contains("accesskey")
        || t.chars().any(|c| c.is_ascii_alphabetic() && !matches!(c, 's' | 'm' | 'h' | 'i' | 'n'))
            && !t.ends_with('s')
            && parse_clock(t).is_err()
}

fn parse_begin_list(s: &str, warnings: &mut Vec<String>) -> Vec<f32> {
    let mut out = Vec::new();
    for part in s.split(';') {
        let p = part.trim();
        if p.is_empty() {
            continue;
        }
        if begin_is_event(p) {
            warnings.push(format!("SMIL begin '{p}' is an event or syncbase; ignored"));
            continue;
        }
        match parse_clock(p) {
            Ok(t) => out.push(t),
            Err(_) => warnings.push(format!("SMIL begin '{p}' is not a clock value; ignored")),
        }
    }
    if out.is_empty() {
        out.push(0.0);
    }
    out
}

fn parse_clock(s: &str) -> Result<f32, ()> {
    let t = s.trim();
    if t.is_empty() || t == "indefinite" {
        return Err(());
    }
    if let Some(n) = t.strip_suffix("ms") {
        return n.parse::<f32>().map(|v| v / 1000.0).map_err(|_| ());
    }
    if let Some(n) = t.strip_suffix("min") {
        return n.parse::<f32>().map(|v| v * 60.0).map_err(|_| ());
    }
    if let Some(n) = t.strip_suffix('h') {
        return n.parse::<f32>().map(|v| v * 3600.0).map_err(|_| ());
    }
    if let Some(n) = t.strip_suffix('s') {
        return n.parse().map_err(|_| ());
    }
    t.parse().map_err(|_| ())
}

fn add_numeric(a: &str, b: &str) -> Option<String> {
    let pa: Vec<f32> = a.split(|c: char| c.is_whitespace() || c == ',').filter_map(|s| s.parse().ok()).collect();
    let pb: Vec<f32> = b.split(|c: char| c.is_whitespace() || c == ',').filter_map(|s| s.parse().ok()).collect();
    if pa.is_empty() || pa.len() != pb.len() {
        return None;
    }
    Some(pa.iter().zip(pb.iter()).map(|(x, y)| (x + y).to_string()).collect::<Vec<_>>().join(" "))
}

fn smil_duration(anims: &[SmilAnim]) -> Option<f32> {
    let mut max = 0.0f32;
    let mut any = false;
    for a in anims.iter().filter(|a| !a.unsupported) {
        any = true;
        let start = a.begin.iter().copied().fold(0.0f32, f32::min);
        let span = match a.repeat_count {
            Repeat::Indefinite => a.dur.max(0.001),
            Repeat::Count(n) => a.dur * n.max(1.0),
        };
        let end = a.end.unwrap_or(start + span);
        max = max.max(end);
    }
    any.then_some(max.max(0.04))
}

fn local_time(a: &SmilAnim, t: f32) -> Option<f32> {
    if a.unsupported || a.dur < 0.0 {
        return None;
    }
    if a.unsupported || a.dur < 0.0 {
        return None;
    }
    let mut started = None;
    for &b in &a.begin {
        if t + 1e-6 >= b {
            started = Some(b);
        }
    }
    let start = started?;
    if let Some(end) = a.end {
        if t >= end && !a.fill_freeze {
            return None;
        }
    }
    let elapsed = (t - start).max(0.0);
    let dur = if a.dur > 0.0 { a.dur } else { 0.001 };
    match a.repeat_count {
        Repeat::Count(n) => {
            let total = dur * n.max(1.0);
            if elapsed >= total {
                if a.fill_freeze {
                    Some(dur)
                } else {
                    None
                }
            } else {
                Some(elapsed % dur)
            }
        }
        Repeat::Indefinite => Some(elapsed % dur),
    }
}

fn interpolate_smil(a: &SmilAnim, local: f32) -> String {
    if a.kind == SmilKind::Set || a.values.len() <= 1 {
        return a.values.first().cloned().unwrap_or_default();
    }
    let n = a.values.len();
    let times: Vec<f32> = if a.key_times.len() == n {
        a.key_times.clone()
    } else {
        (0..n).map(|i| i as f32 / (n - 1) as f32).collect()
    };
    let u = if a.dur > 0.0 { (local / a.dur).clamp(0.0, 1.0) } else { 1.0 };
    if a.calc == CalcMode::Discrete {
        let mut i = 0;
        for (k, &kt) in times.iter().enumerate() {
            if u + 1e-6 >= kt {
                i = k;
            }
        }
        return a.values[i].clone();
    }
    let mut i = 0;
    while i + 1 < n && u > times[i + 1] {
        i += 1;
    }
    let t0 = times[i];
    let t1 = times[(i + 1).min(n - 1)];
    let mut f = if (t1 - t0).abs() < 1e-9 { 1.0 } else { ((u - t0) / (t1 - t0)).clamp(0.0, 1.0) };
    if a.calc == CalcMode::Spline {
        if let Some(sp) = a.splines.get(i) {
            f = cubic_bezier(sp[0], sp[1], sp[2], sp[3], f);
        }
    }
    if a.calc == CalcMode::Paced {
        return paced_value(&a.values, u);
    }
    lerp_value(&a.values[i], &a.values[(i + 1).min(n - 1)], f)
}

fn paced_value(values: &[String], u: f32) -> String {
    if values.len() < 2 {
        return values.first().cloned().unwrap_or_default();
    }
    let nums: Vec<Vec<f32>> = values.iter().map(|v| parse_nums(v)).collect();
    if nums.iter().any(|n| n.is_empty()) {
        return lerp_value(&values[0], values.last().unwrap(), u);
    }
    let mut dist = vec![0.0f32];
    for w in nums.windows(2) {
        dist.push(dist.last().unwrap() + num_dist(&w[0], &w[1]));
    }
    let total = *dist.last().unwrap();
    if total < 1e-9 {
        return values[0].clone();
    }
    let target = u.clamp(0.0, 1.0) * total;
    let mut i = 0;
    while i + 1 < dist.len() && dist[i + 1] < target {
        i += 1;
    }
    let span = (dist[i + 1] - dist[i]).max(1e-9);
    let f = ((target - dist[i]) / span).clamp(0.0, 1.0);
    lerp_value(&values[i], &values[i + 1], f)
}

fn parse_nums(s: &str) -> Vec<f32> {
    s.split(|c: char| c.is_whitespace() || c == ',').filter_map(|p| p.parse().ok()).collect()
}

fn num_dist(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b.iter()).map(|(x, y)| (x - y).powi(2)).sum::<f32>().sqrt()
}

fn lerp_value(a: &str, b: &str, t: f32) -> String {
    if a.starts_with('#') || b.starts_with('#') {
        return lerp_color(a, b, t);
    }
    let na = parse_nums(a);
    let nb = parse_nums(b);
    if !na.is_empty() && na.len() == nb.len() {
        return na.iter().zip(nb.iter()).map(|(x, y)| (x + (y - x) * t).to_string()).collect::<Vec<_>>().join(" ");
    }
    if t < 0.5 {
        a.to_string()
    } else {
        b.to_string()
    }
}

fn lerp_color(a: &str, b: &str, t: f32) -> String {
    let pa = parse_hex(a).unwrap_or((255, 255, 255));
    let pb = parse_hex(b).unwrap_or((255, 255, 255));
    let m = |x: u8, y: u8| ((x as f32) + (y as f32 - x as f32) * t).round().clamp(0.0, 255.0) as u8;
    format!("#{:02x}{:02x}{:02x}", m(pa.0, pb.0), m(pa.1, pb.1), m(pa.2, pb.2))
}

fn parse_hex(s: &str) -> Option<(u8, u8, u8)> {
    let h = s.trim().strip_prefix('#')?;
    if h.len() == 3 {
        let n = |i: usize| u8::from_str_radix(&h[i..i + 1].repeat(2), 16).ok();
        Some((n(0)?, n(1)?, n(2)?))
    } else if h.len() >= 6 {
        Some((
            u8::from_str_radix(&h[0..2], 16).ok()?,
            u8::from_str_radix(&h[2..4], 16).ok()?,
            u8::from_str_radix(&h[4..6], 16).ok()?,
        ))
    } else {
        None
    }
}

fn apply_smil(root: &mut XmlElement, anims: &[SmilAnim], t: f32, warnings: &mut Vec<String>) {
    // Resolve mpath ids to path data.
    let mut paths = std::collections::HashMap::new();
    collect_path_d(root, &mut paths);
    for a in anims {
        let Some(local) = local_time(a, t) else { continue };
        let Some(id) = a.target_id.as_deref() else { continue };
        let Some(el) = find_id_mut(root, id) else { continue };
        match a.kind {
            SmilKind::Set | SmilKind::Animate => {
                if matches!(a.attr.as_str(), "opacity" | "stroke-opacity") {
                    continue; // applied as colour multiply after flatten
                }
                if matches!(a.attr.as_str(), "d" | "points") && !same_structure(&a.values) {
                    warnings.push(format!("{} animation ignored: values do not share a command structure", a.attr));
                    continue;
                }
                if a.attr.is_empty() {
                    continue;
                }
                let v = interpolate_smil(a, local);
                set_attr(el, &a.attr, v);
            }
            SmilKind::Transform => {
                let v = interpolate_smil(a, local);
                let piece = format!("{}({v})", a.transform_type);
                let cur = el.attr("transform").unwrap_or("").to_string();
                let next = if a.additive_sum && !cur.is_empty() { format!("{cur} {piece}") } else { piece };
                set_attr(el, "transform", next);
            }
            SmilKind::Motion => {
                let d = a.path.clone().and_then(|p| {
                    if p.starts_with('M') || p.starts_with('m') {
                        Some(p)
                    } else {
                        paths.get(&p).cloned()
                    }
                });
                let Some(d) = d else {
                    warnings.push("animateMotion without a path; ignored".into());
                    continue;
                };
                if let Some((x, y, ang)) = sample_path(&d, if a.dur > 0.0 { local / a.dur } else { 1.0 }) {
                    let rot = match a.rotate {
                        MotionRotate::None => 0.0,
                        MotionRotate::Auto => ang,
                        MotionRotate::AutoReverse => ang + 180.0,
                        MotionRotate::Deg(d) => d,
                    };
                    let piece = if rot.abs() > 1e-4 {
                        format!("translate({x} {y}) rotate({rot})")
                    } else {
                        format!("translate({x} {y})")
                    };
                    let cur = el.attr("transform").unwrap_or("").to_string();
                    let next = if cur.is_empty() { piece } else { format!("{cur} {piece}") };
                    set_attr(el, "transform", next);
                }
            }
        }
    }
}

fn collect_path_d(el: &XmlElement, out: &mut std::collections::HashMap<String, String>) {
    if el.local() == "path" {
        if let (Some(id), Some(d)) = (el.attr("id"), el.attr("d")) {
            out.insert(id.to_string(), d.to_string());
        }
    }
    for c in el.elements() {
        collect_path_d(c, out);
    }
}

fn same_structure(values: &[String]) -> bool {
    let cmds = |s: &str| s.chars().filter(|c| c.is_ascii_alphabetic()).collect::<String>();
    values.windows(2).all(|w| cmds(&w[0]) == cmds(&w[1]))
}

fn find_id_mut<'a>(el: &'a mut XmlElement, id: &str) -> Option<&'a mut XmlElement> {
    if el.attr("id") == Some(id) {
        return Some(el);
    }
    for c in &mut el.children {
        if let XmlNode::Element(e) = c {
            if let Some(found) = find_id_mut(e, id) {
                return Some(found);
            }
        }
    }
    None
}

fn set_attr(el: &mut XmlElement, name: &str, value: String) {
    if let Some((_, v)) = el.attrs.iter_mut().find(|(k, _)| k == name) {
        *v = value;
    } else {
        el.attrs.push((name.to_string(), value));
    }
}

fn sample_path(d: &str, u: f32) -> Option<(f32, f32, f32)> {
    let svg = format!(r##"<svg><path d="{d}" stroke="#fff"/></svg>"##);
    let imp = crate::svg_doc::import_svg(&svg).ok()?;
    let pts = &imp.polylines.first()?.points;
    if pts.len() < 2 {
        return None;
    }
    let total = poly_len(pts);
    let target = u.clamp(0.0, 1.0) * total;
    let mut acc = 0.0;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let len = ((b.0 - a.0).powi(2) + (b.1 - a.1).powi(2)).sqrt();
        if acc + len >= target || (w[1] == *pts.last().unwrap() && acc + len >= target - 1e-4) {
            let f = if len < 1e-9 { 0.0 } else { ((target - acc) / len).clamp(0.0, 1.0) };
            let x = a.0 + (b.0 - a.0) * f;
            let y = a.1 + (b.1 - a.1) * f;
            let ang = (b.1 - a.1).atan2(b.0 - a.0).to_degrees();
            return Some((x, y, ang));
        }
        acc += len;
    }
    let last = *pts.last()?;
    Some((last.0, last.1, 0.0))
}

// ---------------------------------------------------------------- easing

pub fn ease(e: &Easing, t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    match e {
        Easing::Named(n) => match n.as_str() {
            "ease_in" => t * t,
            "ease_out" => 1.0 - (1.0 - t) * (1.0 - t),
            "ease_in_out" => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
            "step" => {
                if t < 1.0 {
                    0.0
                } else {
                    1.0
                }
            }
            _ => t,
        },
        Easing::Bezier(p) => cubic_bezier(p[0], p[1], p[2], p[3], t),
    }
}

fn cubic_bezier(x1: f32, y1: f32, x2: f32, y2: f32, x: f32) -> f32 {
    // Solve x(s) = x for s, then return y(s). Same maths as CSS / SMIL keySplines.
    let mut s = x;
    for _ in 0..8 {
        let xs = bezier_coord(x1, x2, s) - x;
        let dx = bezier_deriv(x1, x2, s);
        if dx.abs() < 1e-6 {
            break;
        }
        s = (s - xs / dx).clamp(0.0, 1.0);
    }
    bezier_coord(y1, y2, s)
}

fn bezier_coord(a: f32, b: f32, s: f32) -> f32 {
    let u = 1.0 - s;
    3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
}

fn bezier_deriv(a: f32, b: f32, s: f32) -> f32 {
    let u = 1.0 - s;
    3.0 * u * u * a + 6.0 * u * s * (b - a) + 3.0 * s * s * (1.0 - b)
}

// ---------------------------------------------------------------- bake

pub fn bake(svg: &str, recipe: &MotionRecipe) -> Result<BakedMotion, String> {
    bake_with(svg, recipe, BakeLimits::default(), DEFAULT_PPS, None)
}

pub fn bake_with(
    svg: &str,
    recipe: &MotionRecipe,
    limits: BakeLimits,
    pps: u32,
    safety: Option<&SafetyConfig>,
) -> Result<BakedMotion, String> {
    check_recipe(recipe)?;
    if recipe.duration_s > limits.max_duration_s {
        return Err(format!("bake duration is over {} s", limits.max_duration_s));
    }
    let fps = sanitize_fps(recipe.fps);
    let nframes = frame_count(recipe.duration_s, fps);
    if nframes > limits.max_frames {
        return Err(format!("bake is over {} frames", limits.max_frames));
    }
    let root = parse_xml(svg)?;
    if root.local() != "svg" {
        return Err(format!("root element is <{}>, not <svg>", root.local()));
    }
    let nelem = count_elements(&root);
    if nelem > limits.max_elements {
        return Err(format!("SVG has more than {} elements", limits.max_elements));
    }

    let t0 = Instant::now();
    let mut warnings = Vec::new();
    let anims = collect_smil(&root, &mut warnings);
    if recipe.tracks.iter().all(|t| t.kind == "transform") && !recipe.tracks.is_empty() && anims.is_empty() {
        warnings.push("this recipe is only a whole-frame transform; an effect layer can do the same".into());
    }

    // Fully drawn rest pose of the authored SVG (no SMIL, no reveal, no
    // recipe transform) for spacing and order. A later scale-up keeps that
    // spacing, so the frame can grow and the 8,000-point cap still means
    // something. Sampling t=0 would drop a path that SMIL hides at the start.
    let mut rest_recipe = recipe.clone();
    rest_recipe.tracks.clear();
    let full = sample_user(&root, &[], &rest_recipe, 0.0, &mut warnings)?;
    if full.polylines.iter().map(|p| p.points.len()).sum::<usize>() > limits.max_flat_points {
        return Err(format!("SVG has more than {} flattened points", limits.max_flat_points));
    }

    let mut samples: Vec<Sampled> = Vec::with_capacity(nframes);
    for i in 0..nframes {
        if t0.elapsed() > limits.cpu {
            return Err(format!("bake CPU budget of {} s exceeded", limits.cpu.as_secs()));
        }
        let t = i as f32 / fps;
        samples.push(sample_user(&root, &anims, recipe, t, &mut warnings)?);
    }

    let viewbox = full.viewbox;
    let bounds = if let Some((x, y, w, h)) = viewbox {
        Bounds { x_min: x as f32, x_max: (x + w) as f32, y_min: y as f32, y_max: (y + h) as f32 }
    } else {
        let mut all: Vec<Bounds> = samples.iter().filter_map(|s| compute_bounds(&s.polylines)).collect();
        if let Some(b) = compute_bounds(&full.polylines) {
            all.push(b);
        }
        union_bounds(all).ok_or_else(|| "No drawable SVG shapes found".to_string())?
    };

    let mut full_n = full.polylines.clone();
    normalize_polylines(&mut full_n, bounds, 0.5);
    let spacing = svg_show_spacing(&full_n, recipe.points_per_frame);
    let order = svg_show_order(&full_n);
    let opts = ShowFrameOptions { lit_spacing: Some(spacing), path_order: Some(order) };

    let mut frames = Vec::with_capacity(nframes);
    let mut max_points = 0usize;
    let mut over_big = Vec::new();
    let mut under_hz = Vec::new();
    for (i, mut s) in samples.into_iter().enumerate() {
        if t0.elapsed() > limits.cpu {
            return Err(format!("bake CPU budget of {} s exceeded", limits.cpu.as_secs()));
        }
        normalize_polylines(&mut s.polylines, bounds, 0.5);
        apply_recipe_space(&mut s, recipe, i as f32 / fps);
        let frame = svg_show_frame_with(&s.polylines, recipe.points_per_frame, &opts);
        if frame.len() > MAX_FRAME_POINTS {
            return Err(format!("frame {i} has {} points (limit {MAX_FRAME_POINTS})", frame.len()));
        }
        if frame.len() > BIG_FRAME_POINTS {
            over_big.push(i);
        }
        let hz = pps as f32 / frame.len().max(1) as f32;
        if hz < FLICKER_WARN_HZ {
            under_hz.push(i);
        }
        max_points = max_points.max(frame.len());
        frames.push(frame);
    }
    if !over_big.is_empty() {
        warnings.push(format!(
            "frames {} to {}: over {BIG_FRAME_POINTS} points",
            over_big[0],
            over_big[over_big.len() - 1]
        ));
    }
    if !under_hz.is_empty() {
        warnings.push(format!(
            "frames {} to {}: under {FLICKER_WARN_HZ} Hz at {pps} pps",
            under_hz[0],
            under_hz[under_hz.len() - 1]
        ));
    }
    if let Some(cfg) = safety {
        warnings.extend(dry_run(&frames, cfg, pps));
    }
    warnings.sort();
    warnings.dedup();
    Ok(BakedMotion {
        frames,
        fps,
        playback: recipe.playback,
        warnings,
        duration_s: recipe.duration_s,
        max_points,
    })
}

struct Sampled {
    polylines: Vec<Polyline>,
    tags: Vec<PathTag>,
    viewbox: Option<(f64, f64, f64, f64)>,
}

fn sample_user(
    root: &XmlElement,
    anims: &[SmilAnim],
    recipe: &MotionRecipe,
    t: f32,
    warnings: &mut Vec<String>,
) -> Result<Sampled, String> {
    let mut tree = root.clone();
    apply_smil(&mut tree, anims, t, warnings);
    apply_smil_paint(&mut tree, anims, t);
    let tagged = import_parsed_tagged(&tree)?;
    if tagged.polylines.iter().map(|p| p.points.len()).sum::<usize>() > MAX_FLAT_POINTS {
        return Err(format!("SVG has more than {MAX_FLAT_POINTS} flattened points"));
    }
    let mut polylines = tagged.polylines;
    let tags = tagged.tags;
    apply_reveals(&mut polylines, &tags, recipe, t);
    apply_recipe_paint(&mut polylines, &tags, recipe, t);
    apply_smil_opacity(&mut polylines, &tags, anims, t);
    Ok(Sampled { polylines, tags, viewbox: tagged.viewbox })
}

fn apply_smil_paint(tree: &mut XmlElement, anims: &[SmilAnim], t: f32) {
    for a in anims {
        if a.kind != SmilKind::Animate && a.kind != SmilKind::Set {
            continue;
        }
        if !matches!(a.attr.as_str(), "stroke" | "display" | "visibility") {
            continue;
        }
        let Some(local) = local_time(a, t) else { continue };
        let Some(id) = a.target_id.as_deref() else { continue };
        if let Some(el) = find_id_mut(tree, id) {
            set_attr(el, &a.attr, interpolate_smil(a, local));
        }
    }
}

fn apply_smil_opacity(pls: &mut [Polyline], tags: &[PathTag], anims: &[SmilAnim], t: f32) {
    for a in anims {
        if !matches!(a.attr.as_str(), "opacity" | "stroke-opacity") {
            continue;
        }
        let Some(local) = local_time(a, t) else { continue };
        let v: f32 = interpolate_smil(a, local).parse().unwrap_or(1.0);
        let v = v.clamp(0.0, 1.0);
        for (pl, tag) in pls.iter_mut().zip(tags.iter()) {
            if target_hit(tag, a.target_id.as_deref().unwrap_or("*")) {
                mul_color(&mut pl.color, v);
            }
        }
    }
}

fn apply_recipe_space(s: &mut Sampled, recipe: &MotionRecipe, t: f32) {
    for track in recipe.tracks.iter().filter(|tr| tr.kind == "transform") {
        let xf = transform_at(track, t);
        for (pl, tag) in s.polylines.iter_mut().zip(s.tags.iter()) {
            if target_hit(tag, &track.target) {
                apply_xf(pl, &xf, track.pivot);
            }
        }
    }
}

fn apply_recipe_paint(pls: &mut [Polyline], tags: &[PathTag], recipe: &MotionRecipe, t: f32) {
    for track in &recipe.tracks {
        match track.kind.as_str() {
            "fade" => {
                let op = fade_at(track, t);
                for (pl, tag) in pls.iter_mut().zip(tags.iter()) {
                    if target_hit(tag, &track.target) {
                        mul_color(&mut pl.color, op);
                    }
                }
            }
            "color" => {
                if let Some(rgb) = color_at(track, t) {
                    for (pl, tag) in pls.iter_mut().zip(tags.iter()) {
                        if target_hit(tag, &track.target) {
                            pl.color = rgb;
                        }
                    }
                }
            }
            "visible" => {
                let on = visible_at(track, t);
                if !on {
                    for (pl, tag) in pls.iter_mut().zip(tags.iter()) {
                        if target_hit(tag, &track.target) {
                            pl.points.clear();
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

fn apply_reveals(pls: &mut [Polyline], tags: &[PathTag], recipe: &MotionRecipe, t: f32) {
    let mut order: Vec<usize> = (0..pls.len()).collect();
    for track in &recipe.tracks {
        if !matches!(track.kind.as_str(), "draw_on" | "draw_off" | "trace") {
            continue;
        }
        if track.order == "reverse" {
            order.reverse();
        } else if track.order == "nearest" {
            let refs: Vec<&Polyline> = pls.iter().collect();
            order = crate::clip::order_paths_nearest(&refs, (0.0, 0.0)).into_iter().map(|(i, _)| i).collect();
        }
        let mut rank = 0usize;
        for &i in &order {
            if i >= pls.len() || !target_hit(&tags[i], &track.target) {
                continue;
            }
            let start = track.from_s + rank as f32 * track.stagger_s;
            let end = track.to_s + rank as f32 * track.stagger_s;
            rank += 1;
            let u = progress(t, start, end, &track.easing);
            match track.kind.as_str() {
                "draw_on" => pls[i] = clip_poly(&pls[i], 0.0, u),
                "draw_off" => pls[i] = clip_poly(&pls[i], 0.0, 1.0 - u),
                "trace" => {
                    let w = track.window.clamp(0.01, 1.0);
                    let head = u;
                    let tail = (u - w).max(0.0);
                    pls[i] = clip_poly(&pls[i], tail, head);
                }
                _ => {}
            }
        }
    }
}

fn progress(t: f32, from: f32, to: f32, easing: &Easing) -> f32 {
    if to <= from {
        return if t >= to { 1.0 } else { 0.0 };
    }
    if t <= from {
        0.0
    } else if t >= to {
        1.0
    } else {
        ease(easing, (t - from) / (to - from))
    }
}

fn clip_poly(pl: &Polyline, a: f32, b: f32) -> Polyline {
    let a = a.clamp(0.0, 1.0);
    let b = b.clamp(0.0, 1.0);
    if b <= a + 1e-6 || pl.points.len() < 2 {
        return Polyline { points: Vec::new(), color: pl.color };
    }
    let total = poly_len(&pl.points);
    if total < 1e-9 {
        return pl.clone();
    }
    let (s0, s1) = (a * total, b * total);
    let mut out = Vec::new();
    let mut acc = 0.0;
    for w in pl.points.windows(2) {
        let (p, q) = (w[0], w[1]);
        let len = ((q.0 - p.0).powi(2) + (q.1 - p.1).powi(2)).sqrt();
        let next = acc + len;
        if next >= s0 && acc <= s1 && len > 1e-9 {
            let t0 = ((s0 - acc) / len).clamp(0.0, 1.0);
            let t1 = ((s1 - acc) / len).clamp(0.0, 1.0);
            let a_pt = (p.0 + (q.0 - p.0) * t0, p.1 + (q.1 - p.1) * t0);
            let b_pt = (p.0 + (q.0 - p.0) * t1, p.1 + (q.1 - p.1) * t1);
            if out.is_empty() {
                out.push(a_pt);
            }
            out.push(b_pt);
        }
        acc = next;
    }
    Polyline { points: out, color: pl.color }
}

fn poly_len(pts: &[(f32, f32)]) -> f32 {
    pts.windows(2).map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt()).sum()
}

fn target_hit(tag: &PathTag, target: &str) -> bool {
    if target == "*" || target.is_empty() {
        return true;
    }
    let id = target.trim().trim_start_matches('#');
    tag.id.as_deref() == Some(id) || tag.ancestors.iter().any(|a| a == id)
}

fn mul_color(c: &mut (u16, u16, u16), op: f32) {
    let op = op.clamp(0.0, 1.0);
    c.0 = ((c.0 as f32) * op).round() as u16;
    c.1 = ((c.1 as f32) * op).round() as u16;
    c.2 = ((c.2 as f32) * op).round() as u16;
}

struct Xf {
    tx: f32,
    ty: f32,
    sx: f32,
    sy: f32,
    rot: f32,
    skew: f32,
}

fn transform_at(track: &Track, t: f32) -> Xf {
    let keys = &track.keys;
    if keys.is_empty() {
        return Xf { tx: 0.0, ty: 0.0, sx: 1.0, sy: 1.0, rot: 0.0, skew: 0.0 };
    }
    if t <= keys[0].t {
        return key_xf(&keys[0]);
    }
    if t >= keys[keys.len() - 1].t {
        return key_xf(&keys[keys.len() - 1]);
    }
    let mut i = 0;
    while i + 1 < keys.len() && t > keys[i + 1].t {
        i += 1;
    }
    let a = &keys[i];
    let b = &keys[i + 1];
    let span = (b.t - a.t).max(1e-6);
    let e = b.easing.as_ref().unwrap_or(&track.easing);
    let u = ease(e, (t - a.t) / span);
    let xa = key_xf(a);
    let xb = key_xf(b);
    Xf {
        tx: xa.tx + (xb.tx - xa.tx) * u,
        ty: xa.ty + (xb.ty - xa.ty) * u,
        sx: xa.sx + (xb.sx - xa.sx) * u,
        sy: xa.sy + (xb.sy - xa.sy) * u,
        rot: xa.rot + (xb.rot - xa.rot) * u,
        skew: xa.skew + (xb.skew - xa.skew) * u,
    }
}

fn key_xf(k: &Key) -> Xf {
    let (sx, sy) = if let Some(xy) = k.scale_xy {
        (xy[0], xy[1])
    } else {
        let s = k.scale.unwrap_or(1.0);
        (s, s)
    };
    let tr = k.translate.unwrap_or([0.0, 0.0]);
    Xf { tx: tr[0], ty: tr[1], sx, sy, rot: k.rotate_deg.unwrap_or(0.0), skew: k.skew_deg.unwrap_or(0.0) }
}

fn apply_xf(pl: &mut Polyline, xf: &Xf, pivot: [f32; 2]) {
    let (px, py) = (pivot[0], pivot[1]);
    let (s, c) = xf.rot.to_radians().sin_cos();
    let sk = xf.skew.to_radians().tan();
    for p in &mut pl.points {
        let mut x = p.0 - px;
        let mut y = p.1 - py;
        x *= xf.sx;
        y *= xf.sy;
        x += sk * y;
        let xr = x * c - y * s;
        let yr = x * s + y * c;
        p.0 = xr + px + xf.tx;
        p.1 = yr + py + xf.ty;
    }
}

fn fade_at(track: &Track, t: f32) -> f32 {
    interp_key(track, t, |k| k.opacity.unwrap_or(1.0), 1.0)
}

fn color_at(track: &Track, t: f32) -> Option<(u16, u16, u16)> {
    if track.keys.is_empty() {
        return None;
    }
    let hex = if t <= track.keys[0].t {
        track.keys[0].stroke.clone()
    } else if t >= track.keys[track.keys.len() - 1].t {
        track.keys[track.keys.len() - 1].stroke.clone()
    } else {
        let mut i = 0;
        while i + 1 < track.keys.len() && t > track.keys[i + 1].t {
            i += 1;
        }
        let a = track.keys[i].stroke.clone().unwrap_or_else(|| "#ffffff".into());
        let b = track.keys[i + 1].stroke.clone().unwrap_or_else(|| "#ffffff".into());
        let span = (track.keys[i + 1].t - track.keys[i].t).max(1e-6);
        let e = track.keys[i + 1].easing.as_ref().unwrap_or(&track.easing);
        let u = ease(e, (t - track.keys[i].t) / span);
        Some(lerp_color(&a, &b, u))
    };
    hex.and_then(|h| parse_hex(&h)).map(|(r, g, b)| {
        ((r as u16) * 257, (g as u16) * 257, (b as u16) * 257)
    })
}

fn visible_at(track: &Track, t: f32) -> bool {
    if track.keys.is_empty() {
        return t >= track.from_s && t < track.to_s.max(track.from_s + 1e-6) || (track.to_s <= track.from_s && t >= track.from_s);
    }
    let mut on = true;
    for k in &track.keys {
        if t + 1e-6 >= k.t {
            on = k.opacity.unwrap_or(1.0) > 0.0;
        }
    }
    on
}

fn interp_key(track: &Track, t: f32, get: impl Fn(&Key) -> f32, default: f32) -> f32 {
    let keys = &track.keys;
    if keys.is_empty() {
        return default;
    }
    if t <= keys[0].t {
        return get(&keys[0]);
    }
    if t >= keys[keys.len() - 1].t {
        return get(&keys[keys.len() - 1]);
    }
    let mut i = 0;
    while i + 1 < keys.len() && t > keys[i + 1].t {
        i += 1;
    }
    let span = (keys[i + 1].t - keys[i].t).max(1e-6);
    let e = keys[i + 1].easing.as_ref().unwrap_or(&track.easing);
    let u = ease(e, (t - keys[i].t) / span);
    let a = get(&keys[i]);
    a + (get(&keys[i + 1]) - a) * u
}

/// One frame at time `t`, optionally through a SafetyFilter copy.
pub fn preview_frame(
    svg: &str,
    recipe: &MotionRecipe,
    t: f32,
    filtered: bool,
    cfg: &SafetyConfig,
    pps: u32,
) -> Result<Vec<LaserPoint>, String> {
    let baked = bake_with(svg, recipe, BakeLimits::default(), pps, None)?;
    if baked.frames.is_empty() {
        return Err("bake produced no frames".into());
    }
    let idx = ((t * baked.fps).floor() as usize).min(baked.frames.len() - 1);
    let mut frame = baked.frames[idx].clone();
    if filtered {
        let shared = SharedSafety::new(cfg.clone());
        shared.set_output_state(OutputState::LaserOn);
        SafetyFilter::new(shared).apply(&mut frame, pps);
    }
    Ok(frame)
}

/// Advisory: frames where dwell, hot-spot or keep-out would blank most lit points.
pub fn dry_run(frames: &[Vec<LaserPoint>], cfg: &SafetyConfig, pps: u32) -> Vec<String> {
    let shared = SharedSafety::new(cfg.clone());
    shared.set_output_state(OutputState::LaserOn);
    let mut filter = SafetyFilter::new(shared);
    let mut flagged = Vec::new();
    for (i, frame) in frames.iter().enumerate() {
        let lit_before = frame.iter().filter(|p| is_lit(p)).count();
        if lit_before == 0 {
            let mut copy = frame.clone();
            filter.apply(&mut copy, pps);
            continue;
        }
        let mut copy = frame.clone();
        filter.apply(&mut copy, pps);
        let lit_after = copy.iter().filter(|p| is_lit(p)).count();
        let span = {
            let lit: Vec<_> = frame.iter().filter(|p| is_lit(p)).collect();
            if lit.is_empty() {
                0.0
            } else {
                let (mut x0, mut x1, mut y0, mut y1) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
                for p in &lit {
                    x0 = x0.min(p.x);
                    x1 = x1.max(p.x);
                    y0 = y0.min(p.y);
                    y1 = y1.max(p.y);
                }
                (x1 - x0).max(y1 - y0)
            }
        };
        // Most lit points gone, or a near-static head the dwell guard ate.
        if lit_after * 2 < lit_before || (lit_after < lit_before && span <= cfg.dwell_radius * 2.0) {
            flagged.push(i);
        }
    }
    if flagged.is_empty() {
        return Vec::new();
    }
    vec![format!(
        "frames {} to {}: draw-on head is a near-static spot, the dwell, hot-spot or keep-out guard will blank it",
        flagged[0],
        flagged[flagged.len() - 1]
    )]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clip::{svg_show_frame, svg_show_frame_with, ShowFrameOptions, SVG_FRAME_POINTS};
    use crate::safety::SafetyConfig;
    use crate::svg_path::parse_svg_polylines;

    const LINE: &str = r##"<svg viewBox="0 0 100 100"><path id="logo" d="M 10 50 L 90 50" stroke="#00ff66"/></svg>"##;

    fn recipe_draw() -> MotionRecipe {
        parse_recipe(
            r#"{
              "format": "lasercube-motion", "version": 1,
              "duration_s": 2.0, "fps": 25, "playback": "loop",
              "points_per_frame": 500,
              "tracks": [
                { "target": "*", "kind": "draw_on", "from_s": 0.0, "to_s": 2.0, "easing": "linear" }
              ]
            }"#,
        )
        .unwrap()
    }

    fn lit_count(frame: &[LaserPoint]) -> usize {
        frame.iter().filter(|p| is_lit(p)).count()
    }

    #[test]
    fn golden_hash_is_deterministic() {
        let r = recipe_draw();
        let a = bake(LINE, &r).unwrap();
        let b = bake(LINE, &r).unwrap();
        assert_eq!(frames_hash(&a.frames), frames_hash(&b.frames));
        assert_eq!(a.frames.len(), 50);
    }

    #[test]
    fn half_drawn_frame_has_about_half_the_lit_points() {
        let baked = bake(LINE, &recipe_draw()).unwrap();
        let full = lit_count(baked.frames.last().unwrap());
        let half = lit_count(&baked.frames[25]);
        assert!(full > 20, "full {full}");
        let ratio = half as f32 / full as f32;
        assert!((0.35..0.70).contains(&ratio), "half {half} / full {full} = {ratio}");
    }

    #[test]
    fn path_order_is_identical_across_frames() {
        let svg = r##"<svg viewBox="0 0 100 100">
            <path id="a" d="M 10 10 L 40 10" stroke="#ff0000"/>
            <path id="b" d="M 10 80 L 40 80" stroke="#00ff00"/>
            <path id="c" d="M 70 40 L 90 40" stroke="#0000ff"/>
        </svg>"##;
        let mut r = recipe_draw();
        r.duration_s = 1.0;
        r.tracks[0].to_s = 1.0;
        let baked = bake(svg, &r).unwrap();
        let colors = |f: &[LaserPoint]| {
            let mut v = Vec::new();
            for p in f {
                if is_lit(p) {
                    let c = (p.r, p.g, p.b);
                    if v.last() != Some(&c) {
                        v.push(c);
                    }
                }
            }
            v
        };
        let last = colors(baked.frames.last().unwrap());
        assert!(last.len() >= 2, "{last:?}");
        for f in baked.frames.iter().skip(baked.frames.len() / 2) {
            let c = colors(f);
            assert!(c.windows(2).all(|w| {
                last.iter().position(|x| x == &w[0]).unwrap_or(0) <= last.iter().position(|x| x == &w[1]).unwrap_or(0)
                    || w[0] == w[1]
            }) || c == last, "order drifted: {c:?} vs {last:?}");
            // Stronger: the colour run order is a prefix or equal of the full order.
            assert!(last.starts_with(&c) || c == last || last.iter().filter(|x| c.contains(x)).cloned().collect::<Vec<_>>() == c,
                "path order {c:?} vs {last:?}");
        }
    }

    #[test]
    fn default_show_frame_options_are_byte_identical() {
        let svg = r##"<svg viewBox="0 0 10 10"><path d="M 0 0 L 10 0 L 10 10 Z" stroke="#ffffff"/></svg>"##;
        let pls = parse_svg_polylines(svg, 0.5).unwrap();
        let a = svg_show_frame(&pls, SVG_FRAME_POINTS);
        let b = svg_show_frame_with(&pls, SVG_FRAME_POINTS, &ShowFrameOptions::default());
        assert_eq!(a.len(), b.len());
        for (p, q) in a.iter().zip(b.iter()) {
            assert_eq!(p.x.to_bits(), q.x.to_bits());
            assert_eq!(p.y.to_bits(), q.y.to_bits());
            assert_eq!((p.r, p.g, p.b, p.intensity), (q.r, q.g, q.b, q.intensity));
        }
        let loaded = crate::svg_path::parse_svg_polylines(svg, 0.5).unwrap();
        let clip_frame = svg_show_frame(&loaded, SVG_FRAME_POINTS);
        assert_eq!(clip_frame.len(), a.len());
    }

    #[test]
    fn limits_are_refused() {
        let mut r = recipe_draw();
        r.duration_s = 61.0;
        assert!(bake(LINE, &r).unwrap_err().contains("60"));
        r = recipe_draw();
        r.duration_s = 60.0;
        r.fps = 60.0;
        assert!(bake(LINE, &r).unwrap_err().contains("frames"));
        let mut many = String::from(r##"<svg viewBox="0 0 10 10">"##);
        for i in 0..2001 {
            many.push_str(&format!(r##"<line x1="0" y1="0" x2="1" y2="{i}" stroke="#fff"/>"##));
        }
        many.push_str("</svg>");
        assert!(bake(&many, &recipe_draw()).unwrap_err().contains("elements"));
        let err = bake_with(LINE, &recipe_draw(), BakeLimits { cpu: Duration::from_nanos(1), ..BakeLimits::default() }, 25_000, None)
            .unwrap_err();
        assert!(err.contains("CPU"), "{err}");
    }

    #[test]
    fn cubic_bezier_easing_is_accepted() {
        let r = parse_recipe(
            r#"{
              "format":"lasercube-motion","version":1,"duration_s":1.0,"fps":25,
              "tracks":[{"target":"*","kind":"draw_on","from_s":0.0,"to_s":1.0,"easing":[0.42,0.0,0.58,1.0]}]
            }"#,
        )
        .unwrap();
        bake(LINE, &r).unwrap();
        let y = ease(&Easing::Bezier([0.42, 0.0, 0.58, 1.0]), 0.5);
        assert!((y - 0.5).abs() < 0.05, "{y}");
    }

    // ---- T203 SMIL ----

    fn first_lit(frame: &[LaserPoint]) -> (f32, f32) {
        frame.iter().find(|p| is_lit(p)).map(|p| (p.x, p.y)).unwrap_or((0.0, 0.0))
    }

    fn bake_smil(svg: &str, dur: f32) -> BakedMotion {
        let r = MotionRecipe { duration_s: dur, fps: 10.0, tracks: Vec::new(), ..MotionRecipe::default() };
        bake(svg, &r).unwrap()
    }

    #[test]
    fn smil_animate_moves_x_linearly() {
        let svg = r##"<svg viewBox="0 0 100 100">
            <rect id="box" x="0" y="40" width="10" height="10" stroke="#ffffff">
              <animate attributeName="x" from="0" to="80" dur="1s" fill="freeze"/>
            </rect></svg>"##;
        let b = bake_smil(svg, 1.0);
        let x0 = first_lit(&b.frames[0]).0;
        let x1 = first_lit(&b.frames[b.frames.len() / 2]).0;
        let x2 = first_lit(b.frames.last().unwrap()).0;
        assert!(x1 > x0 + 0.1, "mid {x1} start {x0}");
        assert!(x2 > x1 + 0.1, "end {x2} mid {x1}");
    }

    #[test]
    fn smil_animate_transform_translate() {
        let svg = r##"<svg viewBox="0 0 100 100">
            <rect id="box" x="10" y="40" width="10" height="10" stroke="#ffffff">
              <animateTransform attributeName="transform" type="translate" from="0 0" to="50 0" dur="1s" fill="freeze"/>
            </rect></svg>"##;
        let b = bake_smil(svg, 1.0);
        assert!(first_lit(b.frames.last().unwrap()).0 > first_lit(&b.frames[0]).0 + 0.1);
    }

    #[test]
    fn smil_animate_motion_rotate_auto() {
        let svg = r##"<svg viewBox="0 0 100 100">
            <path id="rail" d="M 10 50 L 90 50" stroke="none"/>
            <rect id="box" x="-5" y="-5" width="10" height="10" stroke="#ffffff">
              <animateMotion dur="1s" rotate="auto" fill="freeze" path="M 10 50 L 90 50"/>
            </rect></svg>"##;
        let b = bake_smil(svg, 1.0);
        assert!(first_lit(b.frames.last().unwrap()).0 > first_lit(&b.frames[0]).0);
    }

    #[test]
    fn smil_set_hides_then_shows() {
        let svg = r##"<svg viewBox="0 0 100 100">
            <path id="logo" d="M 10 50 L 90 50" stroke="#ffffff">
              <set attributeName="visibility" to="hidden" begin="0s" dur="0.4s" fill="remove"/>
            </path></svg>"##;
        let b = bake_smil(svg, 1.0);
        assert_eq!(lit_count(&b.frames[0]), 0);
        assert!(lit_count(&b.frames[8]) > 0);
    }

    #[test]
    fn smil_calc_modes_match_hand_values() {
        // linear: at 0.5s of 1s, x = 50
        let linear = r##"<svg viewBox="0 0 100 100"><rect id="b" x="0" y="40" width="8" height="8" stroke="#fff">
            <animate attributeName="x" values="0;100" dur="1s" calcMode="linear" fill="freeze"/></rect></svg>"##;
        let discrete = r##"<svg viewBox="0 0 100 100"><rect id="b" x="0" y="40" width="8" height="8" stroke="#fff">
            <animate attributeName="x" values="0;100" dur="1s" calcMode="discrete" fill="freeze"/></rect></svg>"##;
        let paced = r##"<svg viewBox="0 0 100 100"><rect id="b" x="0" y="40" width="8" height="8" stroke="#fff">
            <animate attributeName="x" values="0;50;100" dur="1s" calcMode="paced" fill="freeze"/></rect></svg>"##;
        let spline = r##"<svg viewBox="0 0 100 100"><rect id="b" x="0" y="40" width="8" height="8" stroke="#fff">
            <animate attributeName="x" values="0;100" keyTimes="0;1" calcMode="spline" keySplines="0 0 1 1" dur="1s" fill="freeze"/></rect></svg>"##;
        let lx = first_lit(&bake_smil(linear, 1.0).frames[5]).0;
        let dx = first_lit(&bake_smil(discrete, 1.0).frames[4]).0;
        let px = first_lit(&bake_smil(paced, 1.0).frames[5]).0;
        let sx = first_lit(&bake_smil(spline, 1.0).frames[5]).0;
        // viewBox 0..100 maps to about -0.5..0.5, so x=50 is near 0.
        assert!(lx.abs() < 0.15, "linear mid {lx}");
        assert!(dx < -0.2, "discrete holds first value, got {dx}");
        assert!(px.abs() < 0.2, "paced mid {px}");
        assert!(sx.abs() < 0.15, "spline linear keys {sx}");
    }

    #[test]
    fn event_begin_imports_with_a_warning() {
        let svg = r##"<svg viewBox="0 0 100 100"><path id="logo" d="M 10 50 L 90 50" stroke="#fff">
            <animate attributeName="opacity" from="0" to="1" begin="click" dur="1s"/>
        </path></svg>"##;
        let info = inspect(svg).unwrap();
        assert!(info.warnings.iter().any(|w| w.contains("event") || w.contains("click")), "{:?}", info.warnings);
        let r = MotionRecipe { duration_s: 0.4, ..MotionRecipe::default() };
        let baked = bake(svg, &r).unwrap();
        assert!(!baked.frames.is_empty());
        assert!(baked.warnings.iter().any(|w| w.contains("event") || w.contains("click")), "{:?}", baked.warnings);
    }

    #[test]
    fn tiny_draw_on_head_is_flagged() {
        let svg = r##"<svg viewBox="0 0 100 100"><path id="logo" d="M 49.6 50 L 50.4 50" stroke="#00ff66"/></svg>"##;
        let mut r = recipe_draw();
        r.duration_s = 1.0;
        r.tracks[0].to_s = 1.0;
        let baked = bake_with(svg, &r, BakeLimits::default(), 25_000, Some(&SafetyConfig::default())).unwrap();
        assert!(
            baked.warnings.iter().any(|w| w.contains("draw-on") || w.contains("dwell") || w.contains("blank")),
            "{:?}",
            baked.warnings
        );
    }

    #[test]
    fn over_8000_points_refused() {
        let mut r = recipe_draw();
        r.points_per_frame = 8_000;
        r.duration_s = 0.2;
        // Force a dense frame by asking for 8000 points on a long path with tiny spacing...
        // points_per_frame max is 8000; svg_show_frame may still exceed with jumps.
        // Build many paths so the locked spacing from 8000 still overflows? 
        // Spec S6: lit points over 8000 refuses. Use a recipe that renders huge.
        r.points_per_frame = 8_000;
        r.duration_s = 0.4;
        r.fps = 25.0;
        r.tracks = vec![Track {
            target: "*".into(),
            kind: "transform".into(),
            from_s: 0.0,
            to_s: 0.4,
            easing: Easing::default(),
            stagger_s: 0.0,
            order: "document".into(),
            window: 0.0,
            pivot: [0.0, 0.0],
            keys: vec![
                Key { t: 0.0, translate: None, scale: Some(1.0), scale_xy: None, rotate_deg: None, skew_deg: None, opacity: None, stroke: None, easing: None },
                Key { t: 0.4, translate: None, scale: Some(3.0), scale_xy: None, rotate_deg: None, skew_deg: None, opacity: None, stroke: None, easing: None },
            ],
        }];
        let err = bake(LINE, &r).unwrap_err();
        assert!(err.contains("8000") || err.contains("points"), "{err}");
    }
}
