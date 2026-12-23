//! SMIL subset for the motion bake (T203, spec `media-picker-and-svg-motion-spec-v2.md` 5.3).
//!
//! Reads `<animate>`, `<animateTransform>`, `<animateMotion>` and `<set>`, then
//! writes the values of any moment into a copy of the document, which the SVG
//! reader draws like a still. Animations find their element by its place in
//! the document, so shapes need no id.
//!
//! Timing follows SMIL 3: begin and end offsets, `dur`, `repeatCount`,
//! `repeatDur`, `fill`, and the later animation winning. Outside the subset
//! (event and syncbase begins, `accumulate`, `animateColor`, other attributes)
//! the operator gets a warning and that part is left out.

use crate::motion::cubic_bezier;
use crate::svg_doc::{length, number_list, parse_color, path_pieces, path_tokens, Paint, PathTokens};
use crate::svg_xml::{XmlElement, XmlNode};
use std::collections::HashMap;

/// Slack for frame times that should land exactly on a beat.
const EPS: f64 = 1e-9;

/// Every animation of one document.
#[derive(Debug, Default)]
pub struct Timeline {
    anims: Vec<Anim>,
    pub warnings: Vec<String>,
}

/// Child numbers from the root down to an element.
type Place = Vec<usize>;

#[derive(Debug)]
struct Anim {
    target: Place,
    what: What,
    pace: Pace,
    /// Adds to the value below it instead of replacing it.
    sum: bool,
    begins: Vec<f64>,
    ends: Vec<f64>,
    dur: Option<f64>,
    /// Length of the active time before `end` cuts it; may be infinite.
    active: f64,
    freeze: bool,
    label: String,
}

#[derive(Debug)]
enum What {
    /// An attribute, or a style property when `style` is set.
    Value { name: String, style: bool, values: Vec<Value> },
    /// From whatever the value is without this animation, to the one given.
    To { name: String, style: bool, to: Value },
    Transform { name: &'static str, values: Vec<Value> },
    Motion(MotionPath),
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Numbers(Vec<f64>),
    Path(PathTokens),
    Color([f64; 4]),
    Word(String),
}

#[derive(Debug)]
struct MotionPath {
    /// Flattened pieces of the path, one per segment.
    pieces: Vec<Vec<(f64, f64)>>,
    total: f64,
    /// Distances along the path the animation goes through.
    stops: Vec<Value>,
    turn: Turn,
}

#[derive(Clone, Copy, Debug)]
enum Turn {
    Fixed(f64),
    /// Along the path, plus this many degrees.
    Auto(f64),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Mode {
    Linear,
    Discrete,
    Paced,
    Spline,
}

#[derive(Debug)]
struct Pace {
    mode: Mode,
    times: Vec<f64>,
    splines: Vec<[f64; 4]>,
}

/// Where an animation stands at some moment.
struct Now {
    began: f64,
    /// Part of the simple duration, 0 to 1.
    u: f64,
}

impl Timeline {
    pub fn read(root: &XmlElement) -> Self {
        let mut ids = HashMap::new();
        find_ids(root, &mut Vec::new(), &mut ids);
        let mut line = Timeline::default();
        line.collect(root, root, &mut Vec::new(), &ids);
        line
    }

    pub fn is_empty(&self) -> bool {
        self.anims.is_empty()
    }

    /// One line per animation for the editor.
    pub fn labels(&self) -> Vec<String> {
        self.anims.iter().map(|a| a.label.clone()).collect()
    }

    /// Whether an animation works on the element at `place`.
    pub fn animates(&self, place: &[usize]) -> bool {
        self.anims.iter().any(|a| a.target == place)
    }

    /// How long the drawing takes: to the end of the last animation, and round
    /// to where every endless one starts over. In seconds, not capped.
    pub fn duration(&self) -> f64 {
        let (mut last, mut loops_from) = (0.0f64, 0.0f64);
        let mut cycle_ms: Option<u64> = None;
        for a in &self.anims {
            for (i, &b) in a.begins.iter().enumerate() {
                let Some(active) = a.active_from(b) else { continue };
                // A restart cuts the run before it short.
                let active = a.begins.get(i + 1).map_or(active, |next| active.min(next - b));
                if active.is_finite() {
                    last = last.max(b + active);
                } else if let Some(d) = a.dur {
                    loops_from = loops_from.max(b);
                    let ms = ((d * 1000.0).round() as u64).max(1);
                    cycle_ms = Some(cycle_ms.map_or(ms, |c| (c / gcd(c, ms)).saturating_mul(ms)));
                } else {
                    last = last.max(b);
                }
            }
        }
        match cycle_ms {
            None => last,
            Some(ms) => {
                let cycle = ms as f64 / 1000.0;
                let rounds = ((last - loops_from) / cycle - EPS).ceil().max(1.0);
                loops_from + rounds * cycle
            }
        }
    }

    /// Write the values at `t` seconds into `root`, a copy of the document
    /// this was read from.
    pub fn apply(&self, root: &mut XmlElement, t: f64) {
        let mut now: Vec<(Now, &Anim)> = self.anims.iter().filter_map(|a| Some((a.at(t)?, a))).collect();
        // The later start wins; the document order breaks a tie.
        now.sort_by(|a, b| a.0.began.total_cmp(&b.0.began));
        let mut moved: HashMap<&[usize], String> = HashMap::new();
        for (n, a) in now {
            match &a.what {
                What::Value { name, style, values } => {
                    let mut v = a.pace.value(values, n.u, false);
                    if a.sum {
                        let below = below(root, &a.target, name, *style, values);
                        v = below.and_then(|b| b.plus(&v)).unwrap_or(v);
                    }
                    write(root, &a.target, name, *style, &v.text());
                }
                What::To { name, style, to } => {
                    let from = below(root, &a.target, name, *style, std::slice::from_ref(to)).unwrap_or_else(|| to.clone());
                    let v = a.pace.value(&[from, to.clone()], n.u, false);
                    write(root, &a.target, name, *style, &v.text());
                }
                What::Transform { name, values } => {
                    let step = format!("{name}({})", a.pace.value(values, n.u, *name == "rotate").text());
                    let Some(el) = element_mut(root, &a.target) else { continue };
                    let next = match el.attr("transform") {
                        Some(own) if a.sum => format!("{own} {step}"),
                        _ => step,
                    };
                    set_attr(el, "transform", next);
                }
                What::Motion(path) => {
                    let Value::Numbers(at) = a.pace.value(&path.stops, n.u, false) else { continue };
                    let step = path.place(at[0]);
                    let own = moved.entry(&a.target).or_default();
                    *own = if a.sum && !own.is_empty() { format!("{own} {step}") } else { step };
                }
            }
        }
        // Motion moves the element after its own transform has been applied.
        for (place, step) in moved {
            if let Some(el) = element_mut(root, place) {
                let next = format!("{step} {}", el.attr("transform").unwrap_or(""));
                set_attr(el, "transform", next);
            }
        }
    }

    fn collect(&mut self, root: &XmlElement, el: &XmlElement, place: &mut Place, ids: &HashMap<&str, Place>) {
        for (i, c) in el.children.iter().enumerate() {
            let XmlNode::Element(c) = c else { continue };
            if matches!(c.local(), "animate" | "animateTransform" | "animateMotion" | "set" | "animateColor") {
                match read_anim(root, c, place, ids, &mut self.warnings) {
                    Ok(a) => self.anims.push(a),
                    Err(e) => self.warnings.push(format!("<{}> left out: {e}", c.local())),
                }
            } else {
                place.push(i);
                self.collect(root, c, place, ids);
                place.pop();
            }
        }
    }
}

fn gcd(a: u64, b: u64) -> u64 {
    if b == 0 {
        a
    } else {
        gcd(b, a % b)
    }
}

impl Anim {
    /// Active time of the run that begins at `b`. `None`: every `end` has
    /// passed, so it never runs.
    fn active_from(&self, b: f64) -> Option<f64> {
        if self.ends.is_empty() {
            return Some(self.active);
        }
        let end = self.ends.iter().copied().filter(|e| *e > b).fold(f64::INFINITY, f64::min);
        end.is_finite().then(|| self.active.min(end - b))
    }

    fn at(&self, t: f64) -> Option<Now> {
        let (began, active) = self.begins.iter().rev().filter(|b| **b <= t + EPS).find_map(|&b| Some((b, self.active_from(b)?)))?;
        let since = t - began + EPS;
        let Some(dur) = self.dur else {
            // No simple duration: the first value, for as long as it is active.
            return (since < active || self.freeze).then_some(Now { began, u: 0.0 });
        };
        if since < active {
            return Some(Now { began, u: ((since / dur).fract() - EPS / dur).max(0.0) });
        }
        if !self.freeze {
            return None;
        }
        let rounds = active / dur;
        let part = rounds.fract();
        // A whole number of rounds ends on the last value, not the first.
        let whole = !(EPS..=1.0 - EPS).contains(&part) && rounds > 0.5;
        Some(Now { began, u: if whole { 1.0 } else { part } })
    }
}

impl Pace {
    /// The value at `u`. `angle` measures a paced turn by its first number.
    fn value(&self, values: &[Value], u: f64, angle: bool) -> Value {
        let n = values.len();
        if n == 1 {
            return values[0].clone();
        }
        let mixes = values.windows(2).all(|w| w[0].mixes_with(&w[1]));
        if self.mode == Mode::Discrete || !mixes {
            let i = if self.times.is_empty() { (u * n as f64 + EPS) as usize } else { self.times.partition_point(|k| *k <= u + EPS).max(1) - 1 };
            return values[i.min(n - 1)].clone();
        }
        let even = |i: usize| i as f64 / (n - 1) as f64;
        let mut times: Vec<f64> = if self.times.is_empty() || self.mode == Mode::Paced { (0..n).map(even).collect() } else { self.times.clone() };
        if self.mode == Mode::Paced {
            let mut sum = 0.0;
            let mut far = vec![0.0];
            for w in values.windows(2) {
                sum += w[0].distance(&w[1], angle);
                far.push(sum);
            }
            if sum > 0.0 {
                times = far.iter().map(|f| f / sum).collect();
            }
        }
        let i = times.partition_point(|k| *k <= u).clamp(1, n - 1) - 1;
        let span = times[i + 1] - times[i];
        let mut f = if span > 0.0 { ((u - times[i]) / span).clamp(0.0, 1.0) } else { 1.0 };
        if let (Mode::Spline, Some(s)) = (self.mode, self.splines.get(i)) {
            f = cubic_bezier(*s, f);
        }
        values[i].mix(&values[i + 1], f)
    }
}

impl Value {
    fn mixes_with(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Numbers(a), Value::Numbers(b)) => a.len() == b.len(),
            (Value::Path(a), Value::Path(b)) => a.same_commands(b),
            (Value::Color(_), Value::Color(_)) => true,
            _ => false,
        }
    }

    /// `f(self, other)` number by number. Only for values that mix.
    fn combine(&self, other: &Value, f: impl Fn(f64, f64) -> f64) -> Value {
        match (self, other) {
            (Value::Numbers(a), Value::Numbers(b)) => Value::Numbers(a.iter().zip(b).map(|(a, b)| f(*a, *b)).collect()),
            (Value::Path(a), Value::Path(b)) => Value::Path(a.combine(b, f)),
            (Value::Color(a), Value::Color(b)) => Value::Color(std::array::from_fn(|i| f(a[i], b[i]))),
            _ => self.clone(),
        }
    }

    fn mix(&self, other: &Value, u: f64) -> Value {
        self.combine(other, |a, b| a + (b - a) * u)
    }

    fn plus(&self, other: &Value) -> Option<Value> {
        self.mixes_with(other).then(|| self.combine(other, |a, b| a + b))
    }

    fn zero(&self) -> Value {
        self.combine(self, |_, _| 0.0)
    }

    fn distance(&self, other: &Value, angle: bool) -> f64 {
        let d2 = |a: &[f64], b: &[f64]| a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt();
        match (self, other) {
            (Value::Numbers(a), Value::Numbers(b)) if angle => (a[0] - b[0]).abs(),
            (Value::Numbers(a), Value::Numbers(b)) => d2(a, b),
            (Value::Color(a), Value::Color(b)) => d2(&a[..3], &b[..3]),
            // No distance between two paths: every step takes the same time.
            _ => 1.0,
        }
    }

    fn text(&self) -> String {
        match self {
            Value::Numbers(n) => n.iter().map(f64::to_string).collect::<Vec<_>>().join(" "),
            Value::Path(p) => p.text(),
            Value::Color([r, g, b, a]) => format!("rgba({r},{g},{b},{a})"),
            Value::Word(w) => w.clone(),
        }
    }
}

impl MotionPath {
    /// Transform that puts the element `s` along the path.
    fn place(&self, s: f64) -> String {
        let mut left = s.clamp(0.0, self.total);
        let mut at = self.pieces[0][0];
        let mut heading = (1.0, 0.0);
        'found: for piece in &self.pieces {
            at = piece[0];
            for w in piece.windows(2) {
                let (dx, dy) = (w[1].0 - w[0].0, w[1].1 - w[0].1);
                let len = dx.hypot(dy);
                if len <= 0.0 {
                    continue;
                }
                heading = (dx, dy);
                if left <= len {
                    at = (w[0].0 + dx * left / len, w[0].1 + dy * left / len);
                    break 'found;
                }
                left -= len;
                at = w[1];
            }
        }
        let deg = match self.turn {
            Turn::Fixed(d) => d,
            Turn::Auto(d) => heading.1.atan2(heading.0).to_degrees() + d,
        };
        if deg == 0.0 {
            format!("translate({} {})", at.0, at.1)
        } else {
            format!("translate({} {}) rotate({deg})", at.0, at.1)
        }
    }
}

// ---------------------------------------------------------------- reading

fn find_ids<'a>(el: &'a XmlElement, place: &mut Place, ids: &mut HashMap<&'a str, Place>) {
    if let Some(id) = el.attr("id") {
        ids.entry(id).or_insert_with(|| place.clone());
    }
    for (i, c) in el.children.iter().enumerate() {
        if let XmlNode::Element(c) = c {
            place.push(i);
            find_ids(c, place, ids);
            place.pop();
        }
    }
}

fn element_at<'a>(root: &'a XmlElement, place: &[usize]) -> Option<&'a XmlElement> {
    place.iter().try_fold(root, |el, &i| match el.children.get(i)? {
        XmlNode::Element(e) => Some(e),
        XmlNode::Text(_) => None,
    })
}

fn element_mut<'a>(root: &'a mut XmlElement, place: &[usize]) -> Option<&'a mut XmlElement> {
    place.iter().try_fold(root, |el, &i| match el.children.get_mut(i)? {
        XmlNode::Element(e) => Some(e),
        XmlNode::Text(_) => None,
    })
}

fn set_attr(el: &mut XmlElement, name: &str, value: String) {
    match el.attrs.iter_mut().find(|(k, _)| k == name) {
        Some((_, v)) => *v = value,
        None => el.attrs.push((name.to_string(), value)),
    }
}

/// An animated style property beats stylesheets and `style=""`, so it goes
/// last in `style`, where the reader takes the last word.
fn write(root: &mut XmlElement, place: &[usize], name: &str, style: bool, value: &str) {
    let Some(el) = element_mut(root, place) else { return };
    if style {
        let own = el.attr("style").unwrap_or("").to_string();
        set_attr(el, "style", format!("{own};{name}:{value}"));
    } else {
        set_attr(el, name, value.to_string());
    }
}

/// The value an animation starts from or adds to, in the shape of `like`.
fn below(root: &XmlElement, place: &[usize], name: &str, style: bool, like: &[Value]) -> Option<Value> {
    let own = |el: &XmlElement| -> Option<String> {
        let from_style = el.attr("style").and_then(|s| {
            s.split(';').rev().filter_map(|d| d.split_once(':')).find(|(k, _)| k.trim() == name).map(|(_, v)| v.trim().to_string())
        });
        from_style.filter(|_| style).or_else(|| el.attr(name).map(str::to_string))
    };
    let found = if style && name != "opacity" {
        (0..=place.len()).rev().find_map(|n| own(element_at(root, &place[..n])?))
    } else {
        own(element_at(root, place)?)
    };
    let text = match (found, name) {
        (Some(v), _) => v,
        (None, "opacity" | "stroke-opacity") => "1".to_string(),
        (None, _) if matches!(like[0], Value::Numbers(ref n) if n.len() == 1) => "0".to_string(),
        (None, _) => return None,
    };
    read_value(name, &text).ok()
}

/// Attributes that may move, and whether each is a style property.
fn known_attribute(name: &str) -> Option<bool> {
    match name {
        "x" | "y" | "width" | "height" | "cx" | "cy" | "r" | "rx" | "ry" | "x1" | "y1" | "x2" | "y2" | "points" | "d" => Some(false),
        "stroke" | "stroke-opacity" | "opacity" | "stroke-dashoffset" | "stroke-dasharray" | "display" | "visibility" => Some(true),
        _ => None,
    }
}

fn read_value(name: &str, text: &str) -> Result<Value, String> {
    let t = text.trim();
    let bad = || format!("{name} value '{t}' cannot be read");
    match name {
        "d" => path_tokens(t).map(Value::Path).ok_or_else(bad),
        "points" => number_list(t).map(Value::Numbers).map_err(|_| bad()),
        "display" | "visibility" => Ok(Value::Word(t.to_string())),
        "stroke" => match parse_color(t) {
            Ok(Paint::Color(r, g, b, a)) => Ok(Value::Color([r as f64, g as f64, b as f64, a])),
            Ok(_) => Ok(Value::Word(t.to_string())),
            Err(()) => Err(bad()),
        },
        "stroke-dasharray" if t == "none" => Ok(Value::Word(t.to_string())),
        "stroke-dasharray" => t
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(length)
            .collect::<Result<_, _>>()
            .map(Value::Numbers)
            .map_err(|_| bad()),
        "opacity" | "stroke-opacity" if t.ends_with('%') => {
            t[..t.len() - 1].trim().parse::<f64>().map(|v| Value::Numbers(vec![v / 100.0])).map_err(|_| bad())
        }
        _ => length(t).map(|v| Value::Numbers(vec![v])).map_err(|_| bad()),
    }
}

/// A SMIL clock value: `2s`, `250ms`, `1.5min`, `1h`, `2`, `01:30`, `0:01:30.5`.
fn clock(text: &str) -> Option<f64> {
    let t = text.trim();
    let (sign, t) = match t.as_bytes().first()? {
        b'-' => (-1.0, t[1..].trim_start()),
        b'+' => (1.0, t[1..].trim_start()),
        _ => (1.0, t),
    };
    if !t.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    let v = if t.contains(':') {
        let parts: Vec<f64> = t.split(':').map(|p| p.parse::<f64>().ok()).collect::<Option<_>>()?;
        if !(2..=3).contains(&parts.len()) || parts[1..].iter().any(|p| *p >= 60.0) {
            return None;
        }
        parts.iter().fold(0.0, |sum, p| sum * 60.0 + p)
    } else {
        let cut = t.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(t.len());
        let unit = match &t[cut..] {
            "" | "s" => 1.0,
            "ms" => 0.001,
            "min" => 60.0,
            "h" => 3600.0,
            _ => return None,
        };
        t[..cut].parse::<f64>().ok()? * unit
    };
    v.is_finite().then_some(v * sign)
}

/// The clock values of a `begin` or `end` list. Anything else in it waits for
/// something a bake does not have.
fn offsets(el: &XmlElement, name: &str, warnings: &mut Vec<String>) -> Vec<f64> {
    let mut out = Vec::new();
    for part in el.attr(name).unwrap_or("").split(';').map(str::trim).filter(|p| !p.is_empty()) {
        match clock(part) {
            Some(v) => out.push(v),
            None => warnings.push(format!("{name}=\"{part}\" is not supported (only times are); ignored")),
        }
    }
    out.sort_by(f64::total_cmp);
    out.dedup();
    out
}

fn read_anim(root: &XmlElement, el: &XmlElement, parent: &Place, ids: &HashMap<&str, Place>, warnings: &mut Vec<String>) -> Result<Anim, String> {
    let tag = el.local();
    if tag == "animateColor" {
        return Err("not supported; use <animate>".into());
    }
    let link = |e: &XmlElement| e.attr("href").or_else(|| e.attr("xlink:href")).map(|h| h.trim().trim_start_matches('#').to_string());
    let target = match link(el) {
        Some(id) => ids.get(id.as_str()).cloned().ok_or_else(|| format!("nothing is called '#{id}'"))?,
        None => parent.clone(),
    };
    let told = warnings.len();
    let mut begins = offsets(el, "begin", warnings);
    if begins.is_empty() {
        if let Some(b) = el.attr("begin").map(str::trim).filter(|b| !b.is_empty()) {
            warnings.truncate(told);
            return Err(format!("begin=\"{b}\" is not supported (only times are)"));
        }
        begins.push(0.0);
    }
    let ends = offsets(el, "end", warnings);
    let span = |name: &str| -> Result<Option<f64>, String> {
        match el.attr(name).map(str::trim) {
            None | Some("indefinite" | "media") => Ok(None),
            Some(v) => clock(v).filter(|d| *d > 0.0).map(Some).ok_or_else(|| format!("{name} '{v}' is not a time")),
        }
    };
    let dur = span("dur")?;
    let count = match el.attr("repeatCount").map(str::trim) {
        None => None,
        Some("indefinite") => Some(f64::INFINITY),
        Some(v) => Some(v.parse::<f64>().ok().filter(|n| *n > 0.0 && n.is_finite()).ok_or_else(|| format!("repeatCount '{v}' is not a number"))?),
    };
    let repeat_dur = match el.attr("repeatDur") {
        None => None,
        Some(_) => Some(span("repeatDur")?.unwrap_or(f64::INFINITY)),
    };
    let active = match (dur, count, repeat_dur) {
        (None, _, r) => r.unwrap_or(f64::INFINITY),
        (Some(d), None, None) => d,
        (Some(d), c, r) => c.map_or(f64::INFINITY, |c| c * d).min(r.unwrap_or(f64::INFINITY)),
    };
    if el.attr("accumulate") == Some("sum") {
        warnings.push("accumulate=\"sum\" is not supported; every repeat starts over".into());
    }

    let mut sum = el.attr("additive") == Some("sum");
    let name = el.attr("attributeName").map_or("", str::trim);
    let what = match tag {
        "animateMotion" => What::Motion(read_motion(root, el, ids, link)?),
        "animateTransform" => {
            if !matches!(name, "" | "transform") {
                return Err(format!("animating '{name}' is not supported"));
            }
            let kind = el.attr("type").unwrap_or("translate").trim();
            let read = |t: &str| transform_value(kind, t);
            let values = match endpoints(el, read)? {
                Ends::Values(v) => v,
                // The neutral start: no shift, no turn, full size.
                Ends::To(v) => vec![if kind == "scale" { Value::Numbers(vec![1.0; 2]) } else { v.zero() }, v],
                Ends::By(_) if kind == "scale" => return Err("scale with only 'by' is not supported".into()),
                Ends::By(v) => {
                    sum = true;
                    vec![v.zero(), v]
                }
            };
            let name = match kind {
                "translate" => "translate",
                "scale" => "scale",
                "rotate" => "rotate",
                "skewX" => "skewX",
                _ => "skewY",
            };
            What::Transform { name, values }
        }
        _ => {
            let style = known_attribute(name).ok_or_else(|| format!("animating '{name}' is not supported"))?;
            let read = |t: &str| read_value(name, t);
            let name = name.to_string();
            if tag == "set" {
                let to = el.attr("to").ok_or("it has no 'to'")?;
                What::Value { values: vec![read(to)?], name, style }
            } else {
                match endpoints(el, read)? {
                    Ends::Values(values) => {
                        if matches!(name.as_str(), "d" | "points") && !values.windows(2).all(|w| w[0].mixes_with(&w[1])) {
                            return Err(format!("the {name} values do not have the same commands"));
                        }
                        What::Value { name, style, values }
                    }
                    Ends::To(to) => What::To { name, style, to },
                    Ends::By(by) => {
                        sum = true;
                        What::Value { name, style, values: vec![by.zero(), by] }
                    }
                }
            }
        }
    };
    let steps = match &what {
        What::Value { values, .. } | What::Transform { values, .. } => values.len(),
        What::To { .. } => 2,
        What::Motion(m) => m.stops.len(),
    };
    let aimed = element_at(root, &target).map_or(String::new(), |t| match t.attr("id") {
        Some(id) => format!("#{id}"),
        None => format!("<{}>", t.local()),
    });
    let label = match &what {
        What::Value { name, .. } | What::To { name, .. } => format!("{tag} {name} on {aimed}"),
        What::Transform { name, .. } => format!("{tag} {name} on {aimed}"),
        What::Motion(_) => format!("{tag} on {aimed}"),
    };
    Ok(Anim { target, what, pace: read_pace(el, steps)?, sum, begins, ends, dur, active, freeze: el.attr("fill") == Some("freeze"), label })
}

enum Ends {
    Values(Vec<Value>),
    To(Value),
    By(Value),
}

/// `values`, else `from` with `to` or `by`, else `to` or `by` alone.
fn endpoints(el: &XmlElement, read: impl Fn(&str) -> Result<Value, String>) -> Result<Ends, String> {
    if let Some(v) = el.attr("values") {
        let v = v.split(';').map(str::trim).filter(|s| !s.is_empty()).map(read).collect::<Result<Vec<_>, _>>()?;
        return if v.is_empty() { Err("its values are empty".into()) } else { Ok(Ends::Values(v)) };
    }
    let get = |k: &str| el.attr(k).map(&read).transpose();
    match (get("from")?, get("to")?, get("by")?) {
        (Some(a), Some(b), _) => Ok(Ends::Values(vec![a, b])),
        (Some(a), None, Some(d)) => {
            let b = a.plus(&d).ok_or("'from' and 'by' do not fit together")?;
            Ok(Ends::Values(vec![a, b]))
        }
        (None, Some(b), _) => Ok(Ends::To(b)),
        (None, None, Some(d)) if !matches!(d, Value::Word(_)) => Ok(Ends::By(d)),
        _ => Err("it has no values".into()),
    }
}

/// Transform numbers with the ones left out filled in, so any two mix.
fn transform_value(kind: &str, text: &str) -> Result<Value, String> {
    let n = number_list(text).map_err(|_| format!("{kind} value '{text}' cannot be read"))?;
    Ok(Value::Numbers(match (kind, n.as_slice()) {
        ("translate", [x]) => vec![*x, 0.0],
        ("scale", [k]) => vec![*k, *k],
        ("translate" | "scale", [x, y]) => vec![*x, *y],
        ("rotate", [a]) => vec![*a, 0.0, 0.0],
        ("rotate", [a, x, y]) => vec![*a, *x, *y],
        ("skewX" | "skewY", [a]) => vec![*a],
        _ => return Err(format!("{kind} value '{text}' cannot be read")),
    }))
}

fn read_pace(el: &XmlElement, steps: usize) -> Result<Pace, String> {
    let motion = el.local() == "animateMotion";
    let mode = match el.attr("calcMode").map(str::trim) {
        None if motion && el.attr("keyPoints").is_none() => Mode::Paced,
        None => Mode::Linear,
        Some("linear") => Mode::Linear,
        Some("discrete") => Mode::Discrete,
        Some("paced") => Mode::Paced,
        Some("spline") => Mode::Spline,
        Some(m) => return Err(format!("calcMode '{m}' is not known")),
    };
    let list = |name: &str| -> Vec<&str> { el.attr(name).map_or(Vec::new(), |v| v.split(';').map(str::trim).filter(|s| !s.is_empty()).collect()) };
    let mut times = Vec::new();
    // `set` has no use for key times, and a paced animation makes its own.
    if el.local() != "set" && mode != Mode::Paced {
        times = list("keyTimes").into_iter().map(|t| t.parse::<f64>()).collect::<Result<Vec<_>, _>>().map_err(|_| "keyTimes cannot be read")?;
        let ok = times.len() == steps
            && times[0] == 0.0
            && times.windows(2).all(|w| w[0] <= w[1])
            && (mode == Mode::Discrete && times[steps - 1] <= 1.0 || times[steps - 1] == 1.0);
        if !times.is_empty() && !ok {
            return Err("keyTimes must run from 0 to 1, one for every value".into());
        }
    }
    let mut splines = Vec::new();
    if mode == Mode::Spline {
        for s in list("keySplines") {
            match number_list(s).as_deref() {
                Ok(&[x1, y1, x2, y2]) if [x1, y1, x2, y2].iter().all(|v| (0.0..=1.0).contains(v)) => splines.push([x1, y1, x2, y2]),
                _ => return Err(format!("keySplines '{s}' must be four numbers from 0 to 1")),
            }
        }
        if splines.len() + 1 != steps {
            return Err("keySplines needs one curve between every two values".into());
        }
    }
    Ok(Pace { mode, times, splines })
}

fn read_motion(root: &XmlElement, el: &XmlElement, ids: &HashMap<&str, Place>, link: impl Fn(&XmlElement) -> Option<String>) -> Result<MotionPath, String> {
    let data = match el.elements().find(|c| c.local() == "mpath") {
        Some(m) => {
            let id = link(m).ok_or("<mpath> has no href")?;
            let path = ids.get(id.as_str()).and_then(|p| element_at(root, p)).ok_or_else(|| format!("nothing is called '#{id}'"))?;
            Some(path.attr("d").ok_or_else(|| format!("'#{id}' is not a path"))?)
        }
        None => el.attr("path"),
    };
    let mut pieces = match data {
        Some(d) => path_pieces(d),
        None => {
            let point = |t: &str| match number_list(t).as_deref() {
                Ok([x, y]) => Ok(Value::Numbers(vec![*x, *y])),
                _ => Err(format!("point '{t}' cannot be read")),
            };
            let points = match endpoints(el, point)? {
                Ends::Values(v) => v,
                Ends::To(v) | Ends::By(v) => vec![v.zero(), v],
            };
            let xy = |v: &Value| if let Value::Numbers(n) = v { (n[0], n[1]) } else { (0.0, 0.0) };
            match points.as_slice() {
                [one] => vec![vec![xy(one); 2]],
                many => many.windows(2).map(|w| vec![xy(&w[0]), xy(&w[1])]).collect(),
            }
        }
    };
    pieces.retain(|p| p.len() >= 2);
    if pieces.is_empty() {
        return Err("its path has no length".into());
    }
    let mut total = 0.0;
    let mut stops = vec![0.0];
    for p in &pieces {
        total += p.windows(2).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum::<f64>();
        stops.push(total);
    }
    if let Some(points) = el.attr("keyPoints") {
        stops = points
            .split(';')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|p| p.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)).map(|v| v * total))
            .collect::<Option<Vec<_>>>()
            .filter(|s| !s.is_empty())
            .ok_or("keyPoints must be numbers from 0 to 1")?;
    }
    let turn = match el.attr("rotate").map(str::trim) {
        None => Turn::Fixed(0.0),
        Some("auto") => Turn::Auto(0.0),
        Some("auto-reverse") => Turn::Auto(180.0),
        Some(d) => Turn::Fixed(d.parse().ok().filter(|v: &f64| v.is_finite()).ok_or_else(|| format!("rotate '{d}' is not an angle"))?),
    };
    Ok(MotionPath { pieces, total, stops: stops.into_iter().map(|s| Value::Numbers(vec![s])).collect(), turn })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::svg_doc::{import_tagged, TaggedPath};
    use crate::svg_xml::parse_xml;

    /// The drawing at `t`, read like the bake does.
    fn at(svg: &str, t: f64) -> Vec<TaggedPath> {
        let mut root = parse_xml(svg).unwrap();
        let line = Timeline::read(&root);
        assert_eq!(line.warnings, Vec::<String>::new(), "{svg}");
        line.apply(&mut root, t);
        import_tagged(&root, None).unwrap().paths
    }
    /// First point of the first path.
    fn start(svg: &str, t: f64) -> (f32, f32) {
        at(svg, t).first().map_or((f32::NAN, f32::NAN), |p| p.points[0])
    }
    fn near(a: (f32, f32), b: (f64, f64)) -> bool {
        (a.0 as f64 - b.0).abs() < 1e-3 && (a.1 as f64 - b.1).abs() < 1e-3
    }
    fn line_with(anim: &str) -> String {
        format!(r##"<svg><line x2="0" y2="10" stroke="#fff">{anim}</line></svg>"##)
    }
    /// x1 of a line at some times.
    fn x_at(anim: &str, times: &[f64]) -> Vec<f64> {
        let svg = line_with(anim);
        times.iter().map(|t| (start(&svg, *t).0 as f64 * 1e4).round() / 1e4).collect()
    }
    fn warnings(svg: &str) -> Vec<String> {
        Timeline::read(&parse_xml(svg).unwrap()).warnings
    }
    fn duration(svg: &str) -> f64 {
        Timeline::read(&parse_xml(svg).unwrap()).duration()
    }

    #[test]
    fn calc_modes_match_the_hand_computed_values() {
        let x = |rest: &str| format!(r#"<animate attributeName="x1" dur="4s" values="0;10;100" {rest}/>"#);
        let t = [0.0, 1.0, 2.0, 3.0, 3.9];
        assert_eq!(x_at(&x(""), &t), [0.0, 5.0, 10.0, 55.0, 95.5]);
        assert_eq!(x_at(&x(r#"keyTimes="0;0.25;1""#), &t), [0.0, 10.0, 40.0, 70.0, 97.0]);
        // Each value has a third of the time.
        assert_eq!(x_at(&x(r#"calcMode="discrete""#), &t), [0.0, 0.0, 10.0, 100.0, 100.0]);
        assert_eq!(x_at(&x(r#"calcMode="discrete" keyTimes="0;0.25;0.5""#), &t), [0.0, 10.0, 100.0, 100.0, 100.0]);
        // 100 units in 4 s at one speed.
        assert_eq!(x_at(&x(r#"calcMode="paced""#), &t), [0.0, 25.0, 50.0, 75.0, 97.5]);
        // (0.5 0 0.5 1) is symmetric: half way at half time. (0 0 1 1) is a straight line.
        assert_eq!(x_at(&x(r#"calcMode="spline" keySplines="0.5 0 0.5 1; 0 0 1 1""#), &t), [0.0, 5.0, 10.0, 55.0, 95.5]);
        // CSS `ease` is 0.8024 at half time.
        let eased = x_at(r#"<animate attributeName="x1" dur="2s" from="0" to="100" calcMode="spline" keyTimes="0;1" keySplines=".25 .1 .25 1"/>"#, &[1.0])[0];
        assert!((eased - 80.24).abs() < 0.02, "{eased}");
    }

    #[test]
    fn from_to_by_and_additive() {
        let line = |a: &str| format!(r##"<svg><line x1="20" y2="10" stroke="#fff"><animate attributeName="x1" dur="2s" {a}/></line></svg>"##);
        for (a, want) in [
            (r#"from="0" to="10""#, 5.0),
            (r#"from="10" by="20""#, 20.0),
            // From where it is: 20 to 60, and 20 plus half of 10.
            (r#"to="60""#, 40.0),
            (r#"by="10""#, 25.0),
            (r#"from="0" to="10" additive="sum""#, 25.0),
        ] {
            assert_eq!(start(&line(a), 1.0).0, want, "{a}");
        }
    }

    #[test]
    fn begin_dur_end_repeat_and_fill() {
        let x = |rest: &str| format!(r#"<animate attributeName="x1" from="10" to="20" dur="2s" {rest}/>"#);
        // Not started, half way, over.
        assert_eq!(x_at(&x(r#"begin="1s""#), &[0.5, 1.0, 2.0, 3.0]), [0.0, 10.0, 15.0, 0.0]);
        assert_eq!(x_at(&x(r#"fill="freeze""#), &[2.0, 9.0]), [20.0, 20.0]);
        assert_eq!(x_at(&x(r#"repeatCount="2""#), &[2.0, 3.0, 4.0]), [10.0, 15.0, 0.0]);
        // Two and a half rounds stop half way.
        assert_eq!(x_at(&x(r#"repeatCount="2.5" fill="freeze""#), &[4.5, 5.0, 8.0]), [12.5, 15.0, 15.0]);
        assert_eq!(x_at(&x(r#"repeatDur="3s" fill="freeze""#), &[2.5, 3.0]), [12.5, 15.0]);
        assert_eq!(x_at(&x(r#"repeatCount="indefinite""#), &[2001.0]), [15.0]);
        assert_eq!(x_at(&x(r#"end="1s" fill="freeze""#), &[0.5, 1.0, 5.0]), [12.5, 15.0, 15.0]);
        // Two starts, and one that began before the clip.
        assert_eq!(x_at(&x(r#"begin="0s; 3s""#), &[1.0, 2.5, 4.0]), [15.0, 0.0, 15.0]);
        assert_eq!(x_at(&x(r#"begin="-1s""#), &[0.0]), [15.0]);
        // Frame times that land on a beat start the next round.
        let tenth = r#"<animate attributeName="x1" from="10" to="20" dur="0.3s" repeatCount="indefinite"/>"#;
        assert_eq!(x_at(tenth, &[3.0 / 10.0, 6.0 / 10.0, 9.0 / 10.0]), [10.0; 3]);
    }

    #[test]
    fn clock_values() {
        for (t, want) in [("2s", 2.0), ("2", 2.0), ("250ms", 0.25), (".5min", 30.0), ("1h", 3600.0), ("01:30", 90.0), ("1:00:01.5", 3601.5), ("-1.5s", -1.5), ("+ 2s", 2.0)] {
            assert_eq!(clock(t), Some(want), "{t}");
        }
        for t in ["", "click", "a.end", "a.begin+2s", "indefinite", "2 fortnights", "1:75", "NaN", "inf", "1e999s"] {
            assert_eq!(clock(t), None, "{t}");
        }
    }

    #[test]
    fn animate_transform_types() {
        let t = |a: &str| {
            let svg = format!(r##"<svg><path transform="translate(100 0)" d="M10,0 H20" stroke="#fff"><animateTransform attributeName="transform" dur="2s" {a}/></path></svg>"##);
            start(&svg, 1.0)
        };
        // Half way, in place of the element's own shift.
        assert!(near(t(r#"type="translate" from="0" to="40 20""#), (30.0, 10.0)));
        assert!(near(t(r#"type="scale" from="1" to="3""#), (20.0, 0.0)));
        // 90 degrees about (20, 0): the centre moves along with the angle.
        assert!(near(t(r#"type="rotate" from="0 0 0" to="180 40 0""#), (20.0, -10.0)));
        assert!(near(t(r#"type="skewY" from="45" to="45""#), (10.0, 10.0)));
        // On top of it.
        assert!(near(t(r#"type="translate" from="0" to="40" additive="sum""#), (130.0, 0.0)));
        assert!(near(t(r#"type="translate" by="40""#), (130.0, 0.0)));
        // 90 degrees paced by the angle, not by the centre.
        assert!(near(t(r#"type="rotate" calcMode="paced" values="0;30;180""#), (0.0, 10.0)));
        // Two that add up: the document order is the order they apply in.
        let two = r##"<svg><path d="M10,0 H20" stroke="#fff"><animateTransform attributeName="transform" type="translate" to="40" dur="2s"/><animateTransform attributeName="transform" type="rotate" values="90;90" dur="2s" additive="sum"/></path></svg>"##;
        assert!(near(start(two, 1.0), (20.0, 10.0)));
    }

    #[test]
    fn animate_motion_follows_the_path() {
        let m = |own: &str, a: &str, inner: &str, t: f64| {
            let svg = format!(r##"<svg><path id="rail" d="M0,0 H30 V10" stroke="none"/><path {own} d="M5,0 H9" stroke="#fff"><animateMotion dur="4s" {a}>{inner}</animateMotion></path></svg>"##);
            start(&svg, t)
        };
        let rail = r##"<mpath href="#rail"/>"##;
        // 40 long, 10 a second at one speed.
        assert!(near(m("", "", rail, 1.0), (15.0, 0.0)));
        assert!(near(m("", r#"path="M0,0 H30 V10""#, "", 3.5), (35.0, 5.0)));
        // Turning with the path: now it points down.
        assert!(near(m("", r#"rotate="auto""#, rail, 3.5), (30.0, 10.0)));
        assert!(near(m("", r#"rotate="auto-reverse""#, rail, 3.5), (30.0, 0.0)));
        assert!(near(m("", r#"rotate="90""#, rail, 1.0), (10.0, 5.0)));
        // Linear gives each side the same time; key points pick the distance.
        assert!(near(m("", r#"calcMode="linear""#, rail, 1.0), (20.0, 0.0)));
        assert!(near(m("", r#"keyPoints="0;1;0" keyTimes="0;0.5;1" calcMode="linear""#, rail, 1.0), (25.0, 0.0)));
        assert!(near(m("", r#"values="0,0; 0,40""#, "", 1.0), (5.0, 10.0)));
        assert!(near(m("", r#"fill="freeze" rotate="auto""#, rail, 9.0), (30.0, 15.0)), "stops at the end, still turned");
        // The element's own transform comes first, then the ride.
        assert!(near(m(r#"transform="scale(2)""#, "", rail, 1.0), (20.0, 0.0)));
    }

    #[test]
    fn set_paint_and_visibility() {
        let svg = r##"<svg><g stroke="#ff0000" style="stroke-opacity:1"><line id="l" x2="9" style="stroke:#00ff00"/></g><set href="#l" attributeName="visibility" to="hidden" begin="1s" dur="1s"/>
            <animate xlink:href="#l" attributeName="stroke" to="#0000ff" begin="2s" dur="2s"/><animate href="#l" attributeName="opacity" values="1;0.5" dur="1s" begin="5s" fill="freeze"/></svg>"##;
        let color = |t: f64| at(svg, t).first().map(|p| p.color);
        assert_eq!(color(0.5), Some((0, 65535, 0)));
        assert_eq!(color(1.5), None, "hidden");
        let half = color(3.0).unwrap();
        assert!(half.0 == 0 && half.1.abs_diff(32768) < 300 && half.2.abs_diff(32768) < 300, "beats style=: {half:?}");
        assert_eq!(color(9.0), Some((0, 32768, 0)));
        // A colour cannot be half `none`: it switches half way.
        let none = r##"<svg><line x2="9" stroke="#fff"><animate attributeName="stroke" values="none;#fff" dur="2s"/></line></svg>"##;
        assert_eq!((at(none, 0.9).len(), at(none, 1.0).len()), (0, 1));
    }

    #[test]
    fn paths_points_and_dashes_change_shape() {
        let d = r##"<svg><path d="M0,0 L0,10" stroke="#fff"><animate attributeName="d" values="M0,0 10,0;m10 10L30-20" dur="2s"/></path></svg>"##;
        assert!(warnings(d)[0].contains("do not have the same commands"), "m is not M");
        let d = r##"<svg><path d="M0,0" stroke="#fff"><animate attributeName="d" values="M0,0 10,0;M10 10L30-20" dur="2s"/></path></svg>"##;
        assert_eq!(at(d, 1.0)[0].points, [(5.0, 5.0), (20.0, -10.0)]);
        let arc = r##"<svg><path d="M0,0" stroke="#fff"><animate attributeName="d" values="M0,0A5 5 0 01 10,0;M0,0A5 5 0 01 10,0" dur="2s"/></path></svg>"##;
        assert!(at(arc, 1.0)[0].points.len() > 4, "arc flags stay flags");
        let p = r##"<svg><polyline points="0,0 1,1" stroke="#fff"><animate attributeName="points" values="0,0 10,0;0,10 10,10" dur="2s"/></polyline></svg>"##;
        assert_eq!(at(p, 1.0)[0].points, [(0.0, 5.0), (10.0, 5.0)]);
        let dash = r##"<svg><line x2="100" stroke="#fff"><animate attributeName="stroke-dasharray" values="0 100;100 0" dur="2s"/></line></svg>"##;
        assert_eq!(at(dash, 1.0)[0].dashes, Some(vec![(0.0, 0.5)]));
    }

    #[test]
    fn the_later_start_wins() {
        let svg = line_with(r#"<animate attributeName="x1" values="7;7" begin="1s" dur="9s"/><animate attributeName="x1" values="3;3" dur="9s"/>"#);
        assert_eq!((start(&svg, 0.5).0, start(&svg, 1.5).0), (3.0, 7.0));
    }

    #[test]
    fn unsupported_parts_warn_and_the_rest_runs() {
        for (anim, want) in [
            (r#"<animate attributeName="x1" to="9" dur="1s" begin="click"/>"#, "begin=\"click\""),
            (r#"<animate attributeName="x1" to="9" dur="1s" begin="other.end+1s"/>"#, "other.end+1s"),
            (r#"<animate attributeName="x1" to="9" dur="1s" accumulate="sum"/>"#, "accumulate"),
            (r#"<animateColor attributeName="stroke" to="red" dur="1s"/>"#, "<animateColor> left out"),
            (r#"<animate attributeName="stroke-width" to="9" dur="1s"/>"#, "'stroke-width' is not supported"),
            (r#"<animate attributeName="x1" dur="1s"/>"#, "no values"),
            (r#"<animate attributeName="x1" to="wide" dur="1s"/>"#, "'wide' cannot be read"),
            (r#"<animate attributeName="x1" values="1;2;3" keyTimes="0;1" dur="1s"/>"#, "keyTimes"),
            (r#"<animate attributeName="x1" values="1;2;3" calcMode="spline" keySplines="0 0 1 1" dur="1s"/>"#, "one curve between"),
            (r##"<animate href="#gone" attributeName="x1" to="9" dur="1s"/>"##, "nothing is called '#gone'"),
            (r#"<animateMotion dur="1s"/>"#, "no values"),
            (r#"<animateTransform attributeName="transform" type="scale" by="1" dur="1s"/>"#, "only 'by'"),
            (r#"<animate attributeName="x1" to="9" dur="soon"/>"#, "dur 'soon' is not a time"),
        ] {
            let svg = line_with(&format!(r#"{anim}<animate attributeName="y1" to="-5" dur="1s" fill="freeze"/>"#));
            let mut root = parse_xml(&svg).unwrap();
            let line = Timeline::read(&root);
            assert!(line.warnings.len() == 1 && line.warnings[0].contains(want), "{anim}: {:?}", line.warnings);
            line.apply(&mut root, 1.0);
            assert_eq!(import_tagged(&root, None).unwrap().paths[0].points[0].1, -5.0, "{anim}");
        }
        // One good start in a list of two is enough.
        let svg = line_with(r#"<animate attributeName="x1" from="1" to="9" dur="1s" begin="click;0s"/>"#);
        assert_eq!((warnings(&svg).len(), duration(&svg)), (1, 1.0));
    }

    #[test]
    fn duration_covers_the_last_end_and_whole_cycles() {
        let x = |a: &str| format!(r#"<animate attributeName="x1" to="9" {a}/>"#);
        assert_eq!(duration(&line_with("")), 0.0);
        assert_eq!(duration(&line_with(&x(r#"begin="1s" dur="2s" repeatCount="3""#))), 7.0);
        assert_eq!(duration(&line_with(&x(r#"begin="1s;9s" dur="2s""#))), 11.0);
        assert_eq!(duration(&line_with(&x(r#"dur="1.5s" repeatCount="indefinite""#))), 1.5);
        let two = x(r#"dur="1.5s" repeatCount="indefinite""#) + &x(r#"dur="2s" repeatCount="indefinite""#);
        assert_eq!(duration(&line_with(&two)), 6.0, "both start over together");
        assert_eq!(duration(&line_with(&(two + &x(r#"dur="7s""#)))), 12.0, "past the longest single one");
        assert_eq!(duration(&line_with(r#"<set attributeName="x1" to="3" begin="4s"/>"#)), 4.0);
    }
}
