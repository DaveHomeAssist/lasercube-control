//! SVG document model for Show clips and Forge artwork (T197).
//!
//! Reads an SVG with the in-tree [`crate::svg_xml`] reader and turns it into
//! flattened, transformed, coloured polylines in the document's user space,
//! plus operator warnings. Normalization into laser units stays in
//! [`crate::svg_path`], so one mapping can be shared by every file of a
//! sequence (T196).
//!
//! Supported subset and the laser paint rules are documented in
//! `docs/plans/svg-import-overhaul.md` (sections 4 and 5). In short:
//! - shapes: `path` (full SVG 2 grammar incl. curves and arcs), `line`,
//!   `polyline`, `polygon`, `rect` (rounded too), `circle`, `ellipse`, `use`;
//!   containers `svg`, `g`, `a`, `switch` (first child);
//! - transforms on every element, nested `svg` / `symbol` viewBox mapping;
//! - presentation attributes, `style=""`, simple `<style>` rules, inheritance;
//! - colours: hex 3/4/6/8, `rgb()`, `rgba()`, `hsl()`, `hsla()`, the CSS
//!   named colours, `currentColor`, gradients by their first stop.
//!
//! Anything outside the subset is skipped with a warning instead of being
//! drawn wrong. Path data errors render up to the error (SVG 2, 9.5.4).

use crate::svg_path::Polyline;
use crate::svg_xml::{parse_xml, XmlElement};
use std::collections::HashMap;

/// Chord tolerance for curve flattening, as a share of the drawing's extent
/// (0.001 of a frame that spans +/-0.5 is 0.001 laser units, about 2 DAC steps).
pub const FLATTEN_TOLERANCE: f64 = 0.001;
/// Most segments one curve piece may be split into.
pub const MAX_CURVE_STEPS: usize = 1024;
/// Most flattened points per document.
pub const MAX_DOC_POINTS: usize = 200_000;
/// Deepest `use` chain.
pub const MAX_USE_DEPTH: usize = 8;
/// Most shapes after `use` expansion. Depth alone does not bound a branching
/// `<use>` tree (10 references across 7 levels is 10 million shapes).
pub const MAX_EXPANDED_SHAPES: usize = 20_000;
/// Most `<use>` expansions while walking one document.
pub const MAX_USE_EXPANSIONS: usize = 10_000;

/// Result of reading one SVG document.
#[derive(Clone, Debug, Default)]
pub struct SvgImport {
    /// Polylines in user space (SVG y-down), transformed, colours applied.
    pub polylines: Vec<Polyline>,
    /// Operator-facing warnings, deduplicated, in first-seen order.
    pub warnings: Vec<String>,
    /// Root `viewBox` (min-x, min-y, width, height), else `0 0 width height`
    /// from the root size, else `None`.
    pub viewbox: Option<(f64, f64, f64, f64)>,
}

/// One path of a [`TaggedImport`]: a flattened subpath plus where it came
/// from, so motion (T202) can aim at it and recognise it in every frame.
#[derive(Clone, Debug)]
pub struct TaggedPath {
    /// User space, transformed, at least two points.
    pub points: Vec<(f32, f32)>,
    /// Stroke colour with opacity applied, as in [`SvgImport`].
    pub color: (u16, u16, u16),
    /// The opacity inside `color`, for tracks that replace the colour.
    pub alpha: f32,
    /// Element numbers (document order) from the root down to the shape,
    /// through any `<use>`, then the subpath number. Ids are optional in SVG,
    /// so this is what names a path from frame to frame.
    pub key: Vec<u32>,
    /// Every element id on the way from the root down to the shape.
    pub ids: Vec<String>,
    /// Parts of the path a `stroke-dasharray` leaves drawn, as fractions of
    /// its length. `None` draws all of it.
    pub dashes: Option<Vec<(f32, f32)>>,
}

/// [`import_svg`] for the motion bake.
#[derive(Clone, Debug, Default)]
pub struct TaggedImport {
    pub paths: Vec<TaggedPath>,
    pub warnings: Vec<String>,
    pub viewbox: Option<(f64, f64, f64, f64)>,
}

/// Most drawn dashes per document; a finer pattern is drawn solid.
pub const MAX_DASHES: usize = 5_000;

// ---------------------------------------------------------------- geometry

#[derive(Clone, Copy, Debug, PartialEq)]
struct P(f64, f64);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Affine([f64; 6]); // a b c d e f : x' = a x + c y + e, y' = b x + d y + f

impl Affine {
    const ID: Affine = Affine([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    fn translate(x: f64, y: f64) -> Self {
        Affine([1.0, 0.0, 0.0, 1.0, x, y])
    }
    fn scale(x: f64, y: f64) -> Self {
        Affine([x, 0.0, 0.0, y, 0.0, 0.0])
    }
    fn rotate(deg: f64) -> Self {
        let (s, c) = deg.to_radians().sin_cos();
        Affine([c, s, -s, c, 0.0, 0.0])
    }
    /// `self` after `t`: points go through `t` first.
    fn then(&self, t: &Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [ta, tb, tc, td, te, tf] = t.0;
        Affine([
            a * ta + c * tb,
            b * ta + d * tb,
            a * tc + c * td,
            b * tc + d * td,
            a * te + c * tf + e,
            b * te + d * tf + f,
        ])
    }
    fn apply(&self, p: P) -> P {
        let [a, b, c, d, e, f] = self.0;
        P(a * p.0 + c * p.1 + e, b * p.0 + d * p.1 + f)
    }
    fn is_finite(&self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }
    /// `None` when the transform flattens everything onto a line or a point.
    fn inverse(&self) -> Option<Affine> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !(det.is_finite() && det.abs() > 1e-12) {
            return None;
        }
        let inv = Affine([d / det, -b / det, -c / det, a / det, (c * f - d * e) / det, (b * e - a * f) / det]);
        inv.is_finite().then_some(inv)
    }
}

#[derive(Clone, Copy, Debug)]
enum Seg {
    Line(P),
    Quad(P, P),
    Cubic(P, P, P),
}

#[derive(Clone, Debug)]
struct Subpath {
    start: P,
    segs: Vec<Seg>,
    closed: bool,
}

impl Subpath {
    fn transform(&mut self, m: &Affine) {
        self.start = m.apply(self.start);
        for s in &mut self.segs {
            *s = match *s {
                Seg::Line(p) => Seg::Line(m.apply(p)),
                Seg::Quad(a, p) => Seg::Quad(m.apply(a), m.apply(p)),
                Seg::Cubic(a, b, p) => Seg::Cubic(m.apply(a), m.apply(b), m.apply(p)),
            };
        }
    }
    fn control_points(&self) -> impl Iterator<Item = P> + '_ {
        std::iter::once(self.start).chain(self.segs.iter().flat_map(|s| match *s {
            Seg::Line(p) => vec![p],
            Seg::Quad(a, p) => vec![a, p],
            Seg::Cubic(a, b, p) => vec![a, b, p],
        }))
    }
}

fn dist(a: P, b: P) -> f64 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt()
}

/// Wang's formula: uniform steps that keep the chord error under `tol`.
fn wang_steps(m: f64, factor: f64, tol: f64) -> usize {
    if !(m.is_finite() && tol > 0.0) || m <= 0.0 {
        return 1;
    }
    ((factor * m / tol).sqrt().ceil() as usize).clamp(1, MAX_CURVE_STEPS)
}

fn flatten(sp: &Subpath, tol: f64) -> Vec<P> {
    let mut out = vec![sp.start];
    let mut cur = sp.start;
    for s in &sp.segs {
        match *s {
            Seg::Line(p) => out.push(p),
            Seg::Quad(c, p) => {
                let m = dist(P(cur.0 - 2.0 * c.0 + p.0, cur.1 - 2.0 * c.1 + p.1), P(0.0, 0.0));
                let n = wang_steps(m, 0.25, tol);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    out.push(P(
                        u * u * cur.0 + 2.0 * u * t * c.0 + t * t * p.0,
                        u * u * cur.1 + 2.0 * u * t * c.1 + t * t * p.1,
                    ));
                }
            }
            Seg::Cubic(c1, c2, p) => {
                let d1 = dist(P(cur.0 - 2.0 * c1.0 + c2.0, cur.1 - 2.0 * c1.1 + c2.1), P(0.0, 0.0));
                let d2 = dist(P(c1.0 - 2.0 * c2.0 + p.0, c1.1 - 2.0 * c2.1 + p.1), P(0.0, 0.0));
                let n = wang_steps(d1.max(d2), 0.75, tol);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    out.push(P(
                        a * cur.0 + b * c1.0 + c * c2.0 + d * p.0,
                        a * cur.1 + b * c1.1 + c * c2.1 + d * p.1,
                    ));
                }
            }
        }
        cur = match *s {
            Seg::Line(p) | Seg::Quad(_, p) | Seg::Cubic(_, _, p) => p,
        };
    }
    if sp.closed {
        // Old importer always repeated the start point on close; kept for
        // byte-identical output on line art (golden tests).
        out.push(sp.start);
    }
    out
}

/// Elliptical arc (SVG 2 implementation notes B.2.4 / B.2.5) as cubic pieces
/// of at most 90 degrees. Returns `None` when it is a straight line.
#[allow(clippy::too_many_arguments)]
fn arc_to_cubics(p1: P, rx: f64, ry: f64, phi_deg: f64, large: bool, sweep: bool, p2: P) -> Option<Vec<Seg>> {
    if p1 == p2 {
        return Some(Vec::new()); // B.2.5: identical endpoints draw nothing
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 {
        return None;
    }
    let (s, c) = phi_deg.to_radians().sin_cos();
    let dx = (p1.0 - p2.0) / 2.0;
    let dy = (p1.1 - p2.1) / 2.0;
    let x1 = c * dx + s * dy;
    let y1 = -s * dx + c * dy;
    let lambda = x1 * x1 / (rx * rx) + y1 * y1 / (ry * ry);
    if lambda > 1.0 {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut coef = if den > 0.0 { (num / den).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1 / ry;
    let cyp = -coef * ry * x1 / rx;
    let cx = c * cxp - s * cyp + (p1.0 + p2.0) / 2.0;
    let cy = s * cxp + c * cyp + (p1.1 + p2.1) / 2.0;
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| {
        let dot = ux * vx + uy * vy;
        let len = (ux * ux + uy * uy).sqrt() * (vx * vx + vy * vy).sqrt();
        let a = (dot / len).clamp(-1.0, 1.0).acos();
        if ux * vy - uy * vx < 0.0 {
            -a
        } else {
            a
        }
    };
    let ux = (x1 - cxp) / rx;
    let uy = (y1 - cyp) / ry;
    let vx = (-x1 - cxp) / rx;
    let vy = (-y1 - cyp) / ry;
    let theta1 = angle(1.0, 0.0, ux, uy);
    let mut dtheta = angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= std::f64::consts::TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += std::f64::consts::TAU;
    }
    let n = (dtheta.abs() / std::f64::consts::FRAC_PI_2).ceil().max(1.0) as usize;
    let delta = dtheta / n as f64;
    let k = 4.0 / 3.0 * (delta / 4.0).tan();
    let pt = |t: f64| {
        let (st, ct) = t.sin_cos();
        P(cx + rx * ct * c - ry * st * s, cy + rx * ct * s + ry * st * c)
    };
    let deriv = |t: f64| {
        let (st, ct) = t.sin_cos();
        P(-rx * st * c - ry * ct * s, -rx * st * s + ry * ct * c)
    };
    let mut out = Vec::with_capacity(n);
    let mut t = theta1;
    for i in 0..n {
        let t2 = t + delta;
        let a = pt(t);
        let da = deriv(t);
        let b = if i + 1 == n { p2 } else { pt(t2) };
        let db = deriv(t2);
        out.push(Seg::Cubic(
            P(a.0 + k * da.0, a.1 + k * da.1),
            P(b.0 - k * db.0, b.1 - k * db.1),
            b,
        ));
        t = t2;
    }
    Some(out)
}

// ---------------------------------------------------------------- numbers

/// Scanner for SVG number lists (path data, points, transforms, viewBox).
struct Scan<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Scan<'a> {
    fn new(s: &'a str) -> Self {
        Scan { b: s.as_bytes(), i: 0 }
    }
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r' | b'\x0c') {
            self.i += 1;
        }
    }
    fn comma_ws(&mut self) {
        self.ws();
        if self.i < self.b.len() && self.b[self.i] == b',' {
            self.i += 1;
            self.ws();
        }
    }
    fn done(&mut self) -> bool {
        self.ws();
        self.i >= self.b.len()
    }
    fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }
    fn starts_number(&self) -> bool {
        matches!(self.peek(), Some(b'0'..=b'9' | b'+' | b'-' | b'.'))
    }
    /// SVG 2 number: sign? (digits ('.' digits?)? | '.' digits) exponent?
    fn number(&mut self) -> Option<f64> {
        let start = self.i;
        if matches!(self.peek(), Some(b'+' | b'-')) {
            self.i += 1;
        }
        let mut digits = 0;
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.i += 1;
            digits += 1;
        }
        if self.peek() == Some(b'.') {
            self.i += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            self.i = start;
            return None;
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.i += 1;
            }
            let mut ed = 0;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.i += 1;
                ed += 1;
            }
            if ed == 0 {
                self.i = save; // "e" not followed by digits is not an exponent
            }
        }
        let v: f64 = std::str::from_utf8(&self.b[start..self.i]).ok()?.parse().ok()?;
        v.is_finite().then_some(v)
    }
    fn flag(&mut self) -> Option<bool> {
        match self.peek() {
            Some(b'0') => {
                self.i += 1;
                Some(false)
            }
            Some(b'1') => {
                self.i += 1;
                Some(true)
            }
            _ => None,
        }
    }
}

/// Every number in a list; `Err` names the byte offset of the first bad one.
pub(crate) fn number_list(s: &str) -> Result<Vec<f64>, usize> {
    let mut sc = Scan::new(s);
    let mut out = Vec::new();
    sc.ws();
    while !sc.done() {
        match sc.number() {
            Some(v) => out.push(v),
            None => return Err(sc.i),
        }
        sc.comma_ws();
    }
    Ok(out)
}

/// A length in user units: unitless, px, mm, cm, in, pt, pc (CSS, 96 dpi).
pub(crate) fn length(s: &str) -> Result<f64, String> {
    let t = s.trim();
    let mut sc = Scan::new(t);
    let v = sc.number().ok_or_else(|| format!("'{t}' is not a length"))?;
    let unit = &t[sc.i..];
    let k = match unit.trim() {
        "" | "px" => 1.0,
        "in" => 96.0,
        "cm" => 96.0 / 2.54,
        "mm" => 96.0 / 25.4,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        u => return Err(format!("length unit '{u}' in '{t}' is not supported")),
    };
    Ok(v * k)
}

// ---------------------------------------------------------------- path data

/// Parse path data. Renders up to the first error (SVG 2, 9.5.4); the error
/// comes back with the subpaths built so far.
fn parse_path(d: &str) -> (Vec<Subpath>, Option<String>) {
    let mut sc = Scan::new(d);
    let mut subs: Vec<Subpath> = Vec::new();
    let mut cur = P(0.0, 0.0);
    let mut start = P(0.0, 0.0);
    let mut cmd: Option<u8> = None;
    let mut last_ctrl: Option<(u8, P)> = None; // for S / T reflection
    let mut open: Option<Subpath> = None;

    fn push_open(open: &mut Option<Subpath>, subs: &mut Vec<Subpath>) {
        if let Some(sp) = open.take() {
            if !sp.segs.is_empty() {
                subs.push(sp);
            }
        }
    }

    sc.ws();
    loop {
        if sc.done() {
            break;
        }
        let at = sc.i;
        let c = match sc.peek() {
            Some(ch) if ch.is_ascii_alphabetic() => {
                sc.i += 1;
                ch
            }
            Some(_) if sc.starts_number() => match cmd {
                Some(b'M') => b'L',
                Some(b'm') => b'l',
                Some(b'Z' | b'z') | None => {
                    push_open(&mut open, &mut subs);
                    return (subs, Some(format!("path data error at offset {at}: number without a command")));
                }
                Some(p) => p,
            },
            Some(ch) => {
                push_open(&mut open, &mut subs);
                return (subs, Some(format!("path data error at offset {at}: unexpected '{}'", ch as char)));
            }
            None => break,
        };
        if cmd.is_none() && !matches!(c, b'M' | b'm') {
            return (subs, Some("path data error at offset 0: path must start with M or m".to_string()));
        }
        let rel = c.is_ascii_lowercase();
        let base = if rel { cur } else { P(0.0, 0.0) };
        // Read the command's arguments; on failure stop before this command.
        macro_rules! num {
            () => {{
                sc.ws();
                match sc.number() {
                    Some(v) => {
                        sc.comma_ws();
                        v
                    }
                    None => {
                        push_open(&mut open, &mut subs);
                        return (
                            subs,
                            Some(format!(
                                "path data error at offset {}: expected a number for '{}'",
                                sc.i, c as char
                            )),
                        );
                    }
                }
            }};
        }
        macro_rules! flag {
            () => {{
                sc.ws();
                match sc.flag() {
                    Some(v) => {
                        sc.comma_ws();
                        v
                    }
                    None => {
                        push_open(&mut open, &mut subs);
                        return (subs, Some(format!("path data error at offset {}: arc flag must be 0 or 1", sc.i)));
                    }
                }
            }};
        }
        let seg_open = |open: &mut Option<Subpath>, at: P| {
            if open.is_none() {
                *open = Some(Subpath { start: at, segs: Vec::new(), closed: false });
            }
        };
        match c.to_ascii_uppercase() {
            b'M' => {
                let x = num!();
                let y = num!();
                push_open(&mut open, &mut subs);
                cur = P(base.0 + x, base.1 + y);
                start = cur;
                open = Some(Subpath { start: cur, segs: Vec::new(), closed: false });
                last_ctrl = None;
            }
            b'Z' => {
                if let Some(mut sp) = open.take() {
                    if !sp.segs.is_empty() {
                        sp.closed = true;
                        subs.push(sp);
                    }
                }
                cur = start;
                last_ctrl = None;
            }
            b'L' | b'H' | b'V' => {
                let p = match c.to_ascii_uppercase() {
                    b'L' => {
                        let x = num!();
                        let y = num!();
                        P(base.0 + x, base.1 + y)
                    }
                    b'H' => {
                        let x = num!();
                        P(if rel { cur.0 + x } else { x }, cur.1)
                    }
                    _ => {
                        let y = num!();
                        P(cur.0, if rel { cur.1 + y } else { y })
                    }
                };
                seg_open(&mut open, start);
                open.as_mut().unwrap().segs.push(Seg::Line(p));
                cur = p;
                last_ctrl = None;
            }
            b'C' | b'S' => {
                let c1 = if c.eq_ignore_ascii_case(&b'C') {
                    let x = num!();
                    let y = num!();
                    P(base.0 + x, base.1 + y)
                } else {
                    match last_ctrl {
                        Some((b'C', q)) => P(2.0 * cur.0 - q.0, 2.0 * cur.1 - q.1),
                        _ => cur,
                    }
                };
                let x2 = num!();
                let y2 = num!();
                let x = num!();
                let y = num!();
                let c2 = P(base.0 + x2, base.1 + y2);
                let p = P(base.0 + x, base.1 + y);
                seg_open(&mut open, start);
                open.as_mut().unwrap().segs.push(Seg::Cubic(c1, c2, p));
                cur = p;
                last_ctrl = Some((b'C', c2));
            }
            b'Q' | b'T' => {
                let q = if c.eq_ignore_ascii_case(&b'Q') {
                    let x = num!();
                    let y = num!();
                    P(base.0 + x, base.1 + y)
                } else {
                    match last_ctrl {
                        Some((b'Q', q)) => P(2.0 * cur.0 - q.0, 2.0 * cur.1 - q.1),
                        _ => cur,
                    }
                };
                let x = num!();
                let y = num!();
                let p = P(base.0 + x, base.1 + y);
                seg_open(&mut open, start);
                open.as_mut().unwrap().segs.push(Seg::Quad(q, p));
                cur = p;
                last_ctrl = Some((b'Q', q));
            }
            b'A' => {
                let rx = num!();
                let ry = num!();
                let rot = num!();
                let large = flag!();
                let sweep = flag!();
                let x = num!();
                let y = num!();
                let p = P(base.0 + x, base.1 + y);
                seg_open(&mut open, start);
                let sp = open.as_mut().unwrap();
                match arc_to_cubics(cur, rx, ry, rot, large, sweep, p) {
                    Some(segs) => sp.segs.extend(segs),
                    None => sp.segs.push(Seg::Line(p)),
                }
                cur = p;
                last_ctrl = None;
            }
            _ => {
                push_open(&mut open, &mut subs);
                return (subs, Some(format!("path data error at offset {at}: unknown command '{}'", c as char)));
            }
        }
        cmd = Some(c);
    }
    push_open(&mut open, &mut subs);
    (subs, None)
}

/// Path data flattened segment by segment, for `<animateMotion>`.
pub(crate) fn path_pieces(d: &str) -> Vec<Vec<(f64, f64)>> {
    let (subs, _) = parse_path(d);
    let mut out = Vec::new();
    for sp in &subs {
        let (mut lo, mut hi) = (sp.start, sp.start);
        for p in sp.control_points() {
            lo = P(lo.0.min(p.0), lo.1.min(p.1));
            hi = P(hi.0.max(p.0), hi.1.max(p.1));
        }
        let tol = (dist(lo, hi) * FLATTEN_TOLERANCE / 2.0).max(1e-9);
        let mut at = sp.start;
        let back = sp.closed.then_some(Seg::Line(sp.start));
        for seg in sp.segs.iter().copied().chain(back) {
            let piece = flatten(&Subpath { start: at, segs: vec![seg], closed: false }, tol);
            at = piece[piece.len() - 1];
            out.push(piece.into_iter().map(|p| (p.0, p.1)).collect());
        }
    }
    out
}

/// Path data as commands and numbers, so two paths can be mixed.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PathTokens(Vec<(u8, Vec<f64>)>);

/// `None` when the data has an error anywhere.
pub(crate) fn path_tokens(d: &str) -> Option<PathTokens> {
    let mut sc = Scan::new(d);
    let mut out: Vec<(u8, Vec<f64>)> = Vec::new();
    while !sc.done() {
        let c = match sc.peek()? {
            c if c.is_ascii_alphabetic() => {
                sc.i += 1;
                c
            }
            // More numbers repeat the command; after a move they are lines.
            _ => match out.last()?.0 {
                b'M' => b'L',
                b'm' => b'l',
                b'Z' | b'z' => return None,
                c => c,
            },
        };
        let count = match c.to_ascii_uppercase() {
            b'Z' => 0,
            b'H' | b'V' => 1,
            b'M' | b'L' | b'T' => 2,
            b'S' | b'Q' => 4,
            b'C' => 6,
            b'A' => 7,
            _ => return None,
        };
        let mut n = Vec::with_capacity(count);
        for i in 0..count {
            sc.ws();
            let flag = count == 7 && (i == 3 || i == 4);
            n.push(if flag { sc.flag()? as u8 as f64 } else { sc.number()? });
            sc.comma_ws();
        }
        out.push((c, n));
    }
    (out.first()?.0.eq_ignore_ascii_case(&b'M')).then_some(PathTokens(out))
}

impl PathTokens {
    pub(crate) fn same_commands(&self, other: &Self) -> bool {
        self.0.len() == other.0.len() && self.0.iter().zip(&other.0).all(|(a, b)| a.0 == b.0)
    }

    /// `f(self, other)` for every number of two paths with the same commands.
    pub(crate) fn combine(&self, other: &Self, f: impl Fn(f64, f64) -> f64) -> Self {
        PathTokens(self.0.iter().zip(&other.0).map(|(a, b)| (a.0, a.1.iter().zip(&b.1).map(|(a, b)| f(*a, *b)).collect())).collect())
    }

    pub(crate) fn text(&self) -> String {
        let mut out = String::new();
        for (c, n) in &self.0 {
            out.push(*c as char);
            for (i, v) in n.iter().enumerate() {
                // An arc flag is on or off, also half way between two paths.
                let flag = n.len() == 7 && (i == 3 || i == 4);
                out.push_str(&if flag { ((*v >= 0.5) as u8).to_string() } else { v.to_string() });
                out.push(' ');
            }
        }
        out
    }
}

// ---------------------------------------------------------------- colour

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Paint {
    None,
    Color(u8, u8, u8, f64),
    CurrentColor,
}

const NAMED: &[(&str, u32)] = &[
    ("aliceblue", 0xf0f8ff), ("antiquewhite", 0xfaebd7), ("aqua", 0x00ffff), ("aquamarine", 0x7fffd4),
    ("azure", 0xf0ffff), ("beige", 0xf5f5dc), ("bisque", 0xffe4c4), ("black", 0x000000),
    ("blanchedalmond", 0xffebcd), ("blue", 0x0000ff), ("blueviolet", 0x8a2be2), ("brown", 0xa52a2a),
    ("burlywood", 0xdeb887), ("cadetblue", 0x5f9ea0), ("chartreuse", 0x7fff00), ("chocolate", 0xd2691e),
    ("coral", 0xff7f50), ("cornflowerblue", 0x6495ed), ("cornsilk", 0xfff8dc), ("crimson", 0xdc143c),
    ("cyan", 0x00ffff), ("darkblue", 0x00008b), ("darkcyan", 0x008b8b), ("darkgoldenrod", 0xb8860b),
    ("darkgray", 0xa9a9a9), ("darkgreen", 0x006400), ("darkgrey", 0xa9a9a9), ("darkkhaki", 0xbdb76b),
    ("darkmagenta", 0x8b008b), ("darkolivegreen", 0x556b2f), ("darkorange", 0xff8c00), ("darkorchid", 0x9932cc),
    ("darkred", 0x8b0000), ("darksalmon", 0xe9967a), ("darkseagreen", 0x8fbc8f), ("darkslateblue", 0x483d8b),
    ("darkslategray", 0x2f4f4f), ("darkslategrey", 0x2f4f4f), ("darkturquoise", 0x00ced1), ("darkviolet", 0x9400d3),
    ("deeppink", 0xff1493), ("deepskyblue", 0x00bfff), ("dimgray", 0x696969), ("dimgrey", 0x696969),
    ("dodgerblue", 0x1e90ff), ("firebrick", 0xb22222), ("floralwhite", 0xfffaf0), ("forestgreen", 0x228b22),
    ("fuchsia", 0xff00ff), ("gainsboro", 0xdcdcdc), ("ghostwhite", 0xf8f8ff), ("gold", 0xffd700),
    ("goldenrod", 0xdaa520), ("gray", 0x808080), ("green", 0x008000), ("greenyellow", 0xadff2f),
    ("grey", 0x808080), ("honeydew", 0xf0fff0), ("hotpink", 0xff69b4), ("indianred", 0xcd5c5c),
    ("indigo", 0x4b0082), ("ivory", 0xfffff0), ("khaki", 0xf0e68c), ("lavender", 0xe6e6fa),
    ("lavenderblush", 0xfff0f5), ("lawngreen", 0x7cfc00), ("lemonchiffon", 0xfffacd), ("lightblue", 0xadd8e6),
    ("lightcoral", 0xf08080), ("lightcyan", 0xe0ffff), ("lightgoldenrodyellow", 0xfafad2), ("lightgray", 0xd3d3d3),
    ("lightgreen", 0x90ee90), ("lightgrey", 0xd3d3d3), ("lightpink", 0xffb6c1), ("lightsalmon", 0xffa07a),
    ("lightseagreen", 0x20b2aa), ("lightskyblue", 0x87cefa), ("lightslategray", 0x778899), ("lightslategrey", 0x778899),
    ("lightsteelblue", 0xb0c4de), ("lightyellow", 0xffffe0), ("lime", 0x00ff00), ("limegreen", 0x32cd32),
    ("linen", 0xfaf0e6), ("magenta", 0xff00ff), ("maroon", 0x800000), ("mediumaquamarine", 0x66cdaa),
    ("mediumblue", 0x0000cd), ("mediumorchid", 0xba55d3), ("mediumpurple", 0x9370db), ("mediumseagreen", 0x3cb371),
    ("mediumslateblue", 0x7b68ee), ("mediumspringgreen", 0x00fa9a), ("mediumturquoise", 0x48d1cc), ("mediumvioletred", 0xc71585),
    ("midnightblue", 0x191970), ("mintcream", 0xf5fffa), ("mistyrose", 0xffe4e1), ("moccasin", 0xffe4b5),
    ("navajowhite", 0xffdead), ("navy", 0x000080), ("oldlace", 0xfdf5e6), ("olive", 0x808000),
    ("olivedrab", 0x6b8e23), ("orange", 0xffa500), ("orangered", 0xff4500), ("orchid", 0xda70d6),
    ("palegoldenrod", 0xeee8aa), ("palegreen", 0x98fb98), ("paleturquoise", 0xafeeee), ("palevioletred", 0xdb7093),
    ("papayawhip", 0xffefd5), ("peachpuff", 0xffdab9), ("peru", 0xcd853f), ("pink", 0xffc0cb),
    ("plum", 0xdda0dd), ("powderblue", 0xb0e0e6), ("purple", 0x800080), ("rebeccapurple", 0x663399),
    ("red", 0xff0000), ("rosybrown", 0xbc8f8f), ("royalblue", 0x4169e1), ("saddlebrown", 0x8b4513),
    ("salmon", 0xfa8072), ("sandybrown", 0xf4a460), ("seagreen", 0x2e8b57), ("seashell", 0xfff5ee),
    ("sienna", 0xa0522d), ("silver", 0xc0c0c0), ("skyblue", 0x87ceeb), ("slateblue", 0x6a5acd),
    ("slategray", 0x708090), ("slategrey", 0x708090), ("snow", 0xfffafa), ("springgreen", 0x00ff7f),
    ("steelblue", 0x4682b4), ("tan", 0xd2b48c), ("teal", 0x008080), ("thistle", 0xd8bfd8),
    ("tomato", 0xff6347), ("turquoise", 0x40e0d0), ("violet", 0xee82ee), ("wheat", 0xf5deb3),
    ("white", 0xffffff), ("whitesmoke", 0xf5f5f5), ("yellow", 0xffff00), ("yellowgreen", 0x9acd32),
];

fn hsl_to_rgb(h: f64, s: f64, l: f64) -> (u8, u8, u8) {
    let h = h.rem_euclid(360.0) / 360.0;
    let (s, l) = (s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let f = |mut t: f64| {
        t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round().clamp(0.0, 255.0) as u8
    };
    (f(h + 1.0 / 3.0), f(h), f(h - 1.0 / 3.0))
}

/// A CSS colour (no `url()`). `Err` = unreadable.
pub(crate) fn parse_color(v: &str) -> Result<Paint, ()> {
    let t = v.trim();
    let lower = t.to_ascii_lowercase();
    if lower == "none" {
        return Ok(Paint::None);
    }
    if lower == "currentcolor" {
        return Ok(Paint::CurrentColor);
    }
    if lower == "transparent" {
        return Ok(Paint::Color(0, 0, 0, 0.0));
    }
    if let Some(hex) = lower.strip_prefix('#') {
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(());
        }
        let n = |s: &str| u8::from_str_radix(s, 16).map_err(|_| ());
        let d = |c: char| n(&format!("{c}{c}"));
        let ch: Vec<char> = hex.chars().collect();
        return match ch.len() {
            3 => Ok(Paint::Color(d(ch[0])?, d(ch[1])?, d(ch[2])?, 1.0)),
            4 => Ok(Paint::Color(d(ch[0])?, d(ch[1])?, d(ch[2])?, d(ch[3])? as f64 / 255.0)),
            6 => Ok(Paint::Color(n(&hex[0..2])?, n(&hex[2..4])?, n(&hex[4..6])?, 1.0)),
            8 => Ok(Paint::Color(n(&hex[0..2])?, n(&hex[2..4])?, n(&hex[4..6])?, n(&hex[6..8])? as f64 / 255.0)),
            _ => Err(()),
        };
    }
    if let Some(&(_, rgb)) = NAMED.iter().find(|(name, _)| *name == lower) {
        return Ok(Paint::Color((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 1.0));
    }
    let func = |name: &str| -> Option<Vec<String>> {
        let inner = lower.strip_prefix(name)?.trim_start().strip_prefix('(')?.strip_suffix(')')?;
        Some(
            inner
                .split(|c: char| c == ',' || c == '/' || c.is_whitespace())
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect(),
        )
    };
    let comp = |s: &str, full: f64| -> Result<f64, ()> {
        if let Some(p) = s.strip_suffix('%') {
            p.parse::<f64>().map(|v| v / 100.0 * full).map_err(|_| ())
        } else {
            s.parse::<f64>().map_err(|_| ())
        }
    };
    let alpha = |a: Option<&String>| -> Result<f64, ()> {
        match a {
            None => Ok(1.0),
            Some(s) => comp(s, 1.0).map(|v| v.clamp(0.0, 1.0)),
        }
    };
    if let Some(args) = func("rgba").or_else(|| func("rgb")) {
        if args.len() != 3 && args.len() != 4 {
            return Err(());
        }
        let c = |i: usize| comp(&args[i], 255.0).map(|v| v.round().clamp(0.0, 255.0) as u8);
        return Ok(Paint::Color(c(0)?, c(1)?, c(2)?, alpha(args.get(3))?));
    }
    if let Some(args) = func("hsla").or_else(|| func("hsl")) {
        if args.len() != 3 && args.len() != 4 {
            return Err(());
        }
        let h = args[0].trim_end_matches("deg").parse::<f64>().map_err(|_| ())?;
        let s = comp(&args[1], 1.0)?;
        let l = comp(&args[2], 1.0)?;
        let (r, g, b) = hsl_to_rgb(h, s, l);
        return Ok(Paint::Color(r, g, b, alpha(args.get(3))?));
    }
    Err(())
}

// ---------------------------------------------------------------- style

#[derive(Clone, Copy, Debug)]
struct Style {
    stroke: Paint,
    stroke_set: bool,
    fill: Paint,
    fill_set: bool,
    stroke_opacity: f64,
    fill_opacity: f64,
    color: (u8, u8, u8),
    hidden: bool,
    /// Index into [`Ctx::dash_arrays`].
    dash_array: Option<usize>,
    dash_offset: f64,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            stroke: Paint::None,
            stroke_set: false,
            fill: Paint::Color(0, 0, 0, 1.0),
            fill_set: false,
            stroke_opacity: 1.0,
            fill_opacity: 1.0,
            color: (0, 0, 0),
            hidden: false,
            dash_array: None,
            dash_offset: 0.0,
        }
    }
}

struct CssRule {
    tag: Option<String>,
    class: Option<String>,
    id: Option<String>,
    specificity: (u32, u32, u32),
    order: usize,
    decls: Vec<(String, String)>,
}

fn parse_decls(s: &str) -> Vec<(String, String)> {
    s.split(';')
        .filter_map(|d| {
            let (k, v) = d.split_once(':')?;
            let v = v.trim();
            let v = v.strip_suffix("!important").unwrap_or(v).trim();
            Some((k.trim().to_ascii_lowercase(), v.to_string()))
        })
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .collect()
}

fn strip_css_comments(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find("/*") {
        out.push_str(&rest[..i]);
        match rest[i + 2..].find("*/") {
            Some(j) => rest = &rest[i + 2 + j + 2..],
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

fn parse_css(sheet: &str, rules: &mut Vec<CssRule>, warn: &mut Warnings) {
    let s = strip_css_comments(sheet);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let Some(open) = s[i..].find('{').map(|k| i + k) else { break };
        let prelude = s[i..open].trim();
        // Find the matching close brace (nested blocks for @media etc.).
        let mut depth = 0;
        let mut close = None;
        for (k, &c) in b.iter().enumerate().skip(open) {
            if c == b'{' {
                depth += 1;
            } else if c == b'}' {
                depth -= 1;
                if depth == 0 {
                    close = Some(k);
                    break;
                }
            }
        }
        let Some(close) = close else {
            warn.add("unterminated <style> rule ignored".into());
            break;
        };
        if prelude.starts_with('@') {
            warn.add(format!("CSS at-rule '{}' ignored", prelude.split_whitespace().next().unwrap_or("@")));
        } else {
            let decls = parse_decls(&s[open + 1..close]);
            for sel in prelude.split(',').map(str::trim).filter(|x| !x.is_empty()) {
                match parse_selector(sel) {
                    Some((tag, class, id)) => {
                        let specificity = (id.is_some() as u32, class.is_some() as u32, tag.is_some() as u32);
                        let order = rules.len();
                        rules.push(CssRule { tag, class, id, specificity, order, decls: decls.clone() });
                    }
                    None => warn.add(format!("CSS selector '{sel}' is not supported; rule ignored")),
                }
            }
        }
        i = close + 1;
    }
}

type Selector = (Option<String>, Option<String>, Option<String>);

/// `*`, `tag`, `.class`, `#id`, `tag.class`, `tag#id`.
fn parse_selector(sel: &str) -> Option<Selector> {
    if sel == "*" {
        return Some((None, None, None));
    }
    let ident_ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    let (tag, rest) = match sel.find(['.', '#']) {
        Some(k) => (&sel[..k], &sel[k..]),
        None => (sel, ""),
    };
    let tag = if tag.is_empty() {
        None
    } else if ident_ok(tag) {
        Some(tag.to_string())
    } else {
        return None;
    };
    let (mut class, mut id) = (None, None);
    if let Some(c) = rest.strip_prefix('.') {
        if !ident_ok(c) {
            return None;
        }
        class = Some(c.to_string());
    } else if let Some(i) = rest.strip_prefix('#') {
        if !ident_ok(i) {
            return None;
        }
        id = Some(i.to_string());
    } else if !rest.is_empty() {
        return None;
    }
    Some((tag, class, id))
}

// ---------------------------------------------------------------- warnings

#[derive(Default)]
struct Warnings(Vec<(String, usize)>);

impl Warnings {
    fn add(&mut self, w: String) {
        match self.0.iter_mut().find(|(k, _)| *k == w) {
            Some((_, n)) => *n += 1,
            None => self.0.push((w, 1)),
        }
    }
    fn finish(self) -> Vec<String> {
        self.0
            .into_iter()
            .map(|(w, n)| if n == 1 { w } else { format!("{w} ({n} times)") })
            .collect()
    }
}

// ---------------------------------------------------------------- walker

const NOT_RENDERED: &[&str] = &[
    "defs", "symbol", "clipPath", "mask", "marker", "pattern", "linearGradient", "radialGradient",
    "title", "desc", "metadata", "style", "filter", "font", "font-face", "cursor", "view",
];
const UNSUPPORTED: &[&str] = &["text", "image", "foreignObject", "video", "audio", "canvas", "iframe", "script", "textPath"];
const STYLE_PROPS: &[&str] = &[
    "stroke", "fill", "stroke-opacity", "fill-opacity", "opacity", "color", "display", "visibility",
    "stroke-dasharray", "stroke-dashoffset",
];

struct Shape {
    subpaths: Vec<Subpath>,
    rgb: (u16, u16, u16),
    alpha: f64,
    key: Vec<u32>,
    ids: Vec<String>,
    dash: Option<Dash>,
}

/// A dash pattern in the shape's own units.
struct Dash {
    array: usize,
    offset: f64,
    /// `pathLength` as written.
    path_length: Option<f64>,
    /// User space back to the shape's own space, where dashes are measured.
    to_local: Affine,
}

struct Ctx<'a> {
    ids: HashMap<&'a str, &'a XmlElement>,
    rules: Vec<CssRule>,
    warn: Warnings,
    shapes: Vec<Shape>,
    use_stack: Vec<String>,
    use_expansions: usize,
    limit_err: Option<String>,
    /// Elements entered so far on the way to the current one.
    trail: Vec<&'a XmlElement>,
    /// Element numbers in document order, only filled for a tagged import.
    numbers: HashMap<*const XmlElement, u32>,
    dash_arrays: Vec<Vec<f64>>,
}

fn number_elements(el: &XmlElement, numbers: &mut HashMap<*const XmlElement, u32>) {
    numbers.insert(el, numbers.len() as u32);
    for c in el.elements() {
        number_elements(c, numbers);
    }
}

fn collect_ids<'a>(el: &'a XmlElement, ids: &mut HashMap<&'a str, &'a XmlElement>) {
    if let Some(id) = el.attr("id") {
        ids.entry(id).or_insert(el);
    }
    for c in el.elements() {
        collect_ids(c, ids);
    }
}

fn collect_styles(el: &XmlElement, rules: &mut Vec<CssRule>, warn: &mut Warnings) {
    if el.local() == "style" {
        parse_css(&el.text(), rules, warn);
    }
    for c in el.elements() {
        collect_styles(c, rules, warn);
    }
}

fn href(el: &XmlElement) -> Option<&str> {
    el.attr("href").or_else(|| el.attr("xlink:href"))
}

fn parse_transform(s: &str) -> Result<Affine, String> {
    let mut m = Affine::ID;
    let mut rest = s.trim();
    while !rest.is_empty() {
        let open = rest.find('(').ok_or_else(|| format!("transform '{s}' is not valid"))?;
        let close = rest.find(')').ok_or_else(|| format!("transform '{s}' is not valid"))?;
        if close < open {
            return Err(format!("transform '{s}' is not valid"));
        }
        let name = rest[..open].trim();
        let args = number_list(&rest[open + 1..close]).map_err(|_| format!("transform '{s}' has a bad number"))?;
        let t = match (name, args.as_slice()) {
            ("matrix", [a, b, c, d, e, f]) => Affine([*a, *b, *c, *d, *e, *f]),
            ("translate", [x]) => Affine::translate(*x, 0.0),
            ("translate", [x, y]) => Affine::translate(*x, *y),
            ("scale", [k]) => Affine::scale(*k, *k),
            ("scale", [x, y]) => Affine::scale(*x, *y),
            ("rotate", [a]) => Affine::rotate(*a),
            ("rotate", [a, cx, cy]) => Affine::translate(*cx, *cy)
                .then(&Affine::rotate(*a))
                .then(&Affine::translate(-cx, -cy)),
            ("skewX", [a]) => Affine([1.0, 0.0, a.to_radians().tan(), 1.0, 0.0, 0.0]),
            ("skewY", [a]) => Affine([1.0, a.to_radians().tan(), 0.0, 1.0, 0.0, 0.0]),
            _ => return Err(format!("transform '{name}' with {} arguments is not valid", args.len())),
        };
        m = m.then(&t);
        rest = rest[close + 1..].trim_start().trim_start_matches(',').trim_start();
    }
    if !m.is_finite() {
        return Err(format!("transform '{s}' is not finite"));
    }
    Ok(m)
}

fn parse_viewbox(s: &str) -> Result<(f64, f64, f64, f64), String> {
    match number_list(s).as_deref() {
        Ok([x, y, w, h]) => Ok((*x, *y, *w, *h)),
        _ => Err(format!("viewBox '{s}' must be four numbers")),
    }
}

/// viewBox to viewport mapping (SVG 2 coords, preserveAspectRatio).
fn viewbox_transform(vb: (f64, f64, f64, f64), vw: f64, vh: f64, par: Option<&str>) -> Affine {
    let (mx, my, w, h) = vb;
    let mut words = par.unwrap_or("xMidYMid meet").split_whitespace();
    let mut align = words.next().unwrap_or("xMidYMid");
    if align == "defer" {
        align = words.next().unwrap_or("xMidYMid");
    }
    let slice = words.next() == Some("slice");
    let (sx, sy) = (vw / w, vh / h);
    if align == "none" {
        return Affine::scale(sx, sy).then(&Affine::translate(-mx, -my));
    }
    let s = if slice { sx.max(sy) } else { sx.min(sy) };
    let ax = if align.starts_with("xMin") { 0.0 } else if align.starts_with("xMax") { 1.0 } else { 0.5 };
    let ay = if align.ends_with("YMin") { 0.0 } else if align.ends_with("YMax") { 1.0 } else { 0.5 };
    Affine::translate((vw - w * s) * ax, (vh - h * s) * ay)
        .then(&Affine::scale(s, s))
        .then(&Affine::translate(-mx, -my))
}

impl<'a> Ctx<'a> {
    fn matches(rule: &CssRule, el: &XmlElement) -> bool {
        if let Some(t) = &rule.tag {
            if el.local() != t {
                return false;
            }
        }
        if let Some(c) = &rule.class {
            if !el.attr("class").is_some_and(|cl| cl.split_whitespace().any(|x| x == c)) {
                return false;
            }
        }
        if let Some(i) = &rule.id {
            if el.attr("id") != Some(i.as_str()) {
                return false;
            }
        }
        true
    }

    /// Declarations in cascade order: attributes, sheet rules, style attribute.
    fn declarations(&self, el: &XmlElement) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = el
            .attrs
            .iter()
            .filter(|(k, _)| STYLE_PROPS.contains(&k.as_str()))
            .map(|(k, v)| (k.clone(), v.trim().to_string()))
            .collect();
        let mut matched: Vec<&CssRule> = self.rules.iter().filter(|r| Self::matches(r, el)).collect();
        matched.sort_by_key(|r| (r.specificity, r.order));
        for r in matched {
            out.extend(r.decls.iter().cloned());
        }
        if let Some(st) = el.attr("style") {
            out.extend(parse_decls(st));
        }
        out
    }

    fn paint(&mut self, v: &str) -> Option<Paint> {
        let t = v.trim();
        if let Some(rest) = t.strip_prefix("url(") {
            let (inner, fallback) = match rest.find(')') {
                Some(k) => (&rest[..k], rest[k + 1..].trim()),
                None => {
                    self.warn.add(format!("unreadable paint '{t}' ignored"));
                    return None;
                }
            };
            let id = inner.trim().trim_matches(['"', '\'']).trim_start_matches('#');
            if let Some(p) = self.gradient_first_stop(id) {
                self.warn.add("gradient paint drawn as its first stop colour".into());
                return Some(p);
            }
            if !fallback.is_empty() {
                return self.paint(fallback);
            }
            self.warn.add(format!("paint '{t}' is not supported; shape treated as unpainted"));
            return Some(Paint::None);
        }
        match parse_color(t) {
            Ok(p) => Some(p),
            Err(()) => {
                self.warn.add(format!("unreadable colour '{t}' ignored"));
                None
            }
        }
    }

    fn gradient_first_stop(&self, id: &str) -> Option<Paint> {
        let mut g = *self.ids.get(id)?;
        for _ in 0..4 {
            if !matches!(g.local(), "linearGradient" | "radialGradient") {
                return None;
            }
            if let Some(stop) = g.elements().find(|e| e.local() == "stop") {
                let decls: Vec<(String, String)> = stop
                    .attrs
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .chain(stop.attr("style").map(parse_decls).unwrap_or_default())
                    .collect();
                let col = decls.iter().rev().find(|(k, _)| k == "stop-color").map(|(_, v)| v.as_str()).unwrap_or("black");
                let op = decls
                    .iter()
                    .rev()
                    .find(|(k, _)| k == "stop-opacity")
                    .and_then(|(_, v)| v.parse::<f64>().ok())
                    .unwrap_or(1.0)
                    .clamp(0.0, 1.0);
                return match parse_color(col) {
                    Ok(Paint::Color(r, gg, b, a)) => Some(Paint::Color(r, gg, b, a * op)),
                    _ => None,
                };
            }
            g = *self.ids.get(href(g)?.trim_start_matches('#'))?;
        }
        None
    }

    /// Computed style for `el` given the parent's; also the element's own
    /// `opacity` and whether `display:none` removes it.
    fn style(&mut self, el: &XmlElement, parent: &Style) -> (Style, f64, bool) {
        let mut st = *parent;
        let mut opacity = 1.0;
        let mut display_none = false;
        let opacity_val = |v: &str| -> Option<f64> {
            let v = v.trim();
            let x = match v.strip_suffix('%') {
                Some(p) => p.parse::<f64>().ok()? / 100.0,
                None => v.parse::<f64>().ok()?,
            };
            x.is_finite().then_some(x.clamp(0.0, 1.0))
        };
        for (k, v) in self.declarations(el) {
            if v == "inherit" {
                continue; // inherited values are already in `st`
            }
            match k.as_str() {
                "stroke" => {
                    if let Some(p) = self.paint(&v) {
                        st.stroke = p;
                        st.stroke_set = true;
                    }
                }
                "fill" => {
                    if let Some(p) = self.paint(&v) {
                        st.fill = p;
                        st.fill_set = true;
                    }
                }
                "color" => match parse_color(&v) {
                    Ok(Paint::Color(r, g, b, _)) => st.color = (r, g, b),
                    Ok(Paint::CurrentColor) => {}
                    _ => self.warn.add(format!("unreadable colour '{v}' ignored")),
                },
                "stroke-opacity" | "fill-opacity" | "opacity" => match opacity_val(&v) {
                    Some(x) if k == "opacity" => opacity = x,
                    Some(x) if k == "stroke-opacity" => st.stroke_opacity = x,
                    Some(x) => st.fill_opacity = x,
                    None => self.warn.add(format!("unreadable {k} '{v}' ignored")),
                },
                "display" => display_none = v == "none",
                "visibility" => st.hidden = matches!(v.as_str(), "hidden" | "collapse"),
                "stroke-dasharray" => st.dash_array = self.dash_array(&v),
                "stroke-dashoffset" => st.dash_offset = length(&v).unwrap_or(0.0),
                _ => {}
            }
        }
        (st, opacity, display_none)
    }

    /// Store a dash pattern. `none`, an unreadable one, a negative length and
    /// an all-zero pattern draw the line solid (SVG 2, 13.5.6).
    fn dash_array(&mut self, v: &str) -> Option<usize> {
        let mut a: Vec<f64> = v
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(length)
            .collect::<Result<_, _>>()
            .ok()?;
        let sum: f64 = a.iter().sum();
        if a.iter().any(|d| *d < 0.0) || !sum.is_finite() || sum <= 0.0 {
            return None;
        }
        if a.len() % 2 == 1 {
            a.extend_from_within(..);
        }
        self.dash_arrays.push(a);
        Some(self.dash_arrays.len() - 1)
    }

    fn over_budget(&self) -> bool {
        self.limit_err.is_some()
    }

    fn note_limit(&mut self, msg: String) {
        if self.limit_err.is_none() {
            self.limit_err = Some(msg);
        }
    }

    /// `clip-path` and `mask` are not implemented. Drawing the unclipped
    /// geometry would silently change Show and Forge output.
    fn clipped_or_masked(&mut self, el: &XmlElement) -> bool {
        let mut hit = None;
        for key in ["clip-path", "mask"] {
            if let Some(v) = el.attr(key) {
                let v = v.trim();
                if !v.is_empty() && v != "none" {
                    hit = Some(key);
                    break;
                }
            }
        }
        if hit.is_none() {
            for (k, v) in self.declarations(el) {
                if (k == "clip-path" || k == "mask") && !v.is_empty() && v != "none" {
                    hit = Some(if k == "clip-path" { "clip-path" } else { "mask" });
                    break;
                }
            }
        }
        if let Some(key) = hit {
            self.warn.add(format!("{key} is not supported; <{}> skipped", el.local()));
            true
        } else {
            false
        }
    }

    fn walk(&mut self, el: &'a XmlElement, ctm: Affine, parent: &Style, parent_opacity: f64, root: bool) {
        self.trail.push(el);
        self.walk_element(el, ctm, parent, parent_opacity, root);
        self.trail.pop();
    }

    fn walk_element(&mut self, el: &'a XmlElement, ctm: Affine, parent: &Style, parent_opacity: f64, root: bool) {
        if self.over_budget() {
            return;
        }
        let name = el.local();
        if NOT_RENDERED.contains(&name) {
            return;
        }
        if UNSUPPORTED.contains(&name) {
            let what = if name == "text" { "text (convert text to paths before import)".to_string() } else { name.to_string() };
            self.warn.add(format!("<{name}> is not supported: {what} skipped"));
            return;
        }
        if self.clipped_or_masked(el) {
            return;
        }
        let (st, own_opacity, display_none) = self.style(el, parent);
        if display_none {
            return;
        }
        let opacity = parent_opacity * own_opacity;
        if opacity <= 0.0 {
            return;
        }
        let mut m = ctm;
        if let Some(t) = el.attr("transform") {
            match parse_transform(t) {
                Ok(t) => m = m.then(&t),
                Err(e) => {
                    self.warn.add(format!("{e}; <{name}> skipped"));
                    return;
                }
            }
        }
        let num_attr = |k: &str, def: f64| -> Result<f64, String> {
            match el.attr(k) {
                None => Ok(def),
                Some(v) => length(v),
            }
        };
        macro_rules! attr_or_skip {
            ($k:expr, $d:expr) => {
                match num_attr($k, $d) {
                    Ok(v) => v,
                    Err(e) => {
                        self.warn.add(format!("<{name}> {}: {e}; skipped", $k));
                        return;
                    }
                }
            };
        }
        match name {
            "svg" | "g" | "a" | "switch" => {
                if name == "svg" && !root {
                    let x = attr_or_skip!("x", 0.0);
                    let y = attr_or_skip!("y", 0.0);
                    m = m.then(&Affine::translate(x, y));
                    if let Some(vb) = el.attr("viewBox") {
                        match parse_viewbox(vb) {
                            Ok(vb) if vb.2 > 0.0 && vb.3 > 0.0 => {
                                let w = attr_or_skip!("width", vb.2);
                                let h = attr_or_skip!("height", vb.3);
                                if w <= 0.0 || h <= 0.0 {
                                    return;
                                }
                                m = m.then(&viewbox_transform(vb, w, h, el.attr("preserveAspectRatio")));
                            }
                            Ok(vb) if vb.2 == 0.0 || vb.3 == 0.0 => return,
                            Ok(_) | Err(_) => {
                                self.warn.add(format!("nested <svg> viewBox '{vb}' is not valid; skipped"));
                                return;
                            }
                        }
                    }
                }
                if name == "switch" {
                    self.warn.add("<switch> draws only its first child".into());
                    if let Some(c) = el.elements().find(|c| !NOT_RENDERED.contains(&c.local())) {
                        self.walk(c, m, &st, opacity, false);
                    }
                    return;
                }
                for c in el.elements() {
                    self.walk(c, m, &st, opacity, false);
                }
            }
            "use" => {
                let Some(id) = href(el).map(|h| h.trim().trim_start_matches('#').to_string()) else {
                    self.warn.add("<use> without href skipped".into());
                    return;
                };
                if self.use_stack.len() >= MAX_USE_DEPTH || self.use_stack.contains(&id) {
                    self.warn.add(format!("<use> of '#{id}' is circular or nested too deep; skipped"));
                    return;
                }
                self.use_expansions += 1;
                if self.use_expansions > MAX_USE_EXPANSIONS {
                    self.note_limit(format!("SVG expands more than {MAX_USE_EXPANSIONS} <use> references"));
                    return;
                }
                let Some(&target) = self.ids.get(id.as_str()) else {
                    self.warn.add(format!("<use> points to missing '#{id}'; skipped"));
                    return;
                };
                let x = attr_or_skip!("x", 0.0);
                let y = attr_or_skip!("y", 0.0);
                m = m.then(&Affine::translate(x, y));
                self.use_stack.push(id);
                if target.local() == "symbol" {
                    let mut sm = m;
                    if let Some(vb) = target.attr("viewBox") {
                        match parse_viewbox(vb) {
                            Ok(vb) if vb.2 > 0.0 && vb.3 > 0.0 => {
                                let w = el.attr("width").or(target.attr("width")).map(length).unwrap_or(Ok(vb.2));
                                let h = el.attr("height").or(target.attr("height")).map(length).unwrap_or(Ok(vb.3));
                                match (w, h) {
                                    (Ok(w), Ok(h)) if w > 0.0 && h > 0.0 => {
                                        sm = sm.then(&viewbox_transform(vb, w, h, target.attr("preserveAspectRatio")));
                                    }
                                    _ => {
                                        self.warn.add("<symbol> size is not valid; skipped".into());
                                        self.use_stack.pop();
                                        return;
                                    }
                                }
                            }
                            _ => {
                                self.warn.add(format!("<symbol> viewBox '{vb}' is not valid; skipped"));
                                self.use_stack.pop();
                                return;
                            }
                        }
                    }
                    let (sst, sop, snone) = self.style(target, &st);
                    if !snone {
                        self.trail.push(target);
                        for c in target.elements() {
                            self.walk(c, sm, &sst, opacity * sop, false);
                        }
                        self.trail.pop();
                    }
                } else {
                    self.walk(target, m, &st, opacity, false);
                }
                self.use_stack.pop();
            }
            "path" | "line" | "polyline" | "polygon" | "rect" | "circle" | "ellipse" => {
                let subs = match self.shape_geometry(el, name) {
                    Some(s) => s,
                    None => return,
                };
                if st.hidden || subs.is_empty() {
                    return;
                }
                let Some((rgb, alpha)) = self.resolve_paint(&st, opacity) else { return };
                let mut subs = subs;
                for sp in &mut subs {
                    sp.transform(&m);
                }
                if self.shapes.len() >= MAX_EXPANDED_SHAPES {
                    self.note_limit(format!("SVG expands more than {MAX_EXPANDED_SHAPES} shapes"));
                    return;
                }
                // A plain import has no use for the rest.
                let tagged = !self.numbers.is_empty();
                let dash = st.dash_array.filter(|_| tagged).and_then(|array| {
                    Some(Dash {
                        array,
                        offset: st.dash_offset,
                        path_length: el.attr("pathLength").and_then(|v| length(v).ok()).filter(|v| *v > 0.0),
                        to_local: m.inverse()?,
                    })
                });
                let key = if tagged { self.trail.iter().map(|e| self.numbers[&std::ptr::from_ref(*e)]).collect() } else { Vec::new() };
                let ids = if tagged { self.trail.iter().filter_map(|e| e.attr("id")).map(str::to_string).collect() } else { Vec::new() };
                self.shapes.push(Shape { subpaths: subs, rgb, alpha, key, ids, dash });
            }
            _ => {} // unknown or editor-specific elements (sodipodi:*, inkscape:*) are ignored
        }
    }

    /// Laser paint rules (plan section 5): the colour with opacity applied,
    /// and that opacity. `None` = not drawn.
    fn resolve_paint(&mut self, st: &Style, opacity: f64) -> Option<((u16, u16, u16), f64)> {
        let resolve = |p: Paint| match p {
            Paint::CurrentColor => Paint::Color(st.color.0, st.color.1, st.color.2, 1.0),
            other => other,
        };
        let (r, g, b, a) = match (resolve(st.stroke), resolve(st.fill)) {
            (Paint::Color(r, g, b, a), _) => (r, g, b, a * st.stroke_opacity),
            (_, Paint::Color(r, g, b, a)) if st.fill_set => {
                self.warn.add("filled shapes drawn as outlines (hatch and raster fill are not in v1)".into());
                (r, g, b, a * st.fill_opacity)
            }
            _ if !st.stroke_set && !st.fill_set => {
                self.warn.add("shapes with no stroke colour drawn white".into());
                (255, 255, 255, 1.0)
            }
            _ => {
                if st.stroke_set && !st.fill_set {
                    self.warn.add("shapes with stroke 'none' and only the default black fill not drawn".into());
                }
                return None;
            }
        };
        let a = (a * opacity).clamp(0.0, 1.0);
        if a <= 0.0 {
            return None;
        }
        let ch = |c: u8| {
            let full = (c as u16) * 257;
            if a >= 1.0 {
                full
            } else {
                (full as f64 * a).round() as u16
            }
        };
        let rgb = (ch(r), ch(g), ch(b));
        if rgb == (0, 0, 0) {
            self.warn.add("black shapes will not be visible on a laser".into());
        }
        Some((rgb, a))
    }

    fn shape_geometry(&mut self, el: &XmlElement, name: &str) -> Option<Vec<Subpath>> {
        let len = |k: &str, def: f64| -> Result<f64, String> { el.attr(k).map(length).unwrap_or(Ok(def)) };
        macro_rules! get {
            ($k:expr, $d:expr) => {
                match len($k, $d) {
                    Ok(v) => v,
                    Err(e) => {
                        self.warn.add(format!("<{name}> {}: {e}; skipped", $k));
                        return None;
                    }
                }
            };
        }
        let poly = |pts: &[P], closed: bool| -> Vec<Subpath> {
            if pts.len() < 2 {
                return Vec::new();
            }
            vec![Subpath {
                start: pts[0],
                segs: pts[1..].iter().map(|&p| Seg::Line(p)).collect(),
                closed,
            }]
        };
        Some(match name {
            "path" => {
                let d = el.attr("d").unwrap_or("");
                let (subs, err) = parse_path(d);
                if let Some(e) = err {
                    self.warn.add(format!("{e}; drawn up to the error"));
                }
                subs
            }
            "line" => {
                let p1 = P(get!("x1", 0.0), get!("y1", 0.0));
                let p2 = P(get!("x2", 0.0), get!("y2", 0.0));
                poly(&[p1, p2], false)
            }
            "polyline" | "polygon" => {
                let s = el.attr("points").unwrap_or("");
                let nums = match number_list(s) {
                    Ok(n) => n,
                    Err(at) => {
                        self.warn.add(format!("<{name}> points has a bad number at offset {at}; drawn up to the error"));
                        let mut sc = Scan::new(s);
                        let mut v = Vec::new();
                        sc.ws();
                        while let Some(x) = sc.number() {
                            v.push(x);
                            sc.comma_ws();
                        }
                        v
                    }
                };
                if nums.len() % 2 == 1 {
                    self.warn.add(format!("<{name}> points has an odd number of values; last one dropped"));
                }
                let pts: Vec<P> = nums.as_chunks::<2>().0.iter().map(|&[x, y]| P(x, y)).collect();
                poly(&pts, name == "polygon")
            }
            "rect" => {
                let (x, y) = (get!("x", 0.0), get!("y", 0.0));
                let (w, h) = (get!("width", 0.0), get!("height", 0.0));
                if w < 0.0 || h < 0.0 {
                    self.warn.add("<rect> with negative size skipped".into());
                    return None;
                }
                if w == 0.0 || h == 0.0 {
                    return Some(Vec::new());
                }
                let rx_a = el.attr("rx").map(length).transpose();
                let ry_a = el.attr("ry").map(length).transpose();
                let (rx, ry) = match (rx_a, ry_a) {
                    (Ok(rx), Ok(ry)) => {
                        let rx = rx.filter(|v| *v >= 0.0);
                        let ry = ry.filter(|v| *v >= 0.0);
                        let (rx, ry) = match (rx, ry) {
                            (Some(a), Some(b)) => (a, b),
                            (Some(a), None) => (a, a),
                            (None, Some(b)) => (b, b),
                            (None, None) => (0.0, 0.0),
                        };
                        (rx.min(w / 2.0), ry.min(h / 2.0))
                    }
                    _ => {
                        self.warn.add("<rect> rx/ry is not valid; square corners used".into());
                        (0.0, 0.0)
                    }
                };
                if rx <= 0.0 || ry <= 0.0 {
                    // Same point order as the old importer (golden tests).
                    vec![Subpath {
                        start: P(x, y),
                        segs: vec![
                            Seg::Line(P(x + w, y)),
                            Seg::Line(P(x + w, y + h)),
                            Seg::Line(P(x, y + h)),
                        ],
                        closed: true,
                    }]
                } else {
                    let mut segs = Vec::new();
                    let arc = |from: P, to: P| arc_to_cubics(from, rx, ry, 0.0, false, true, to).unwrap_or_default();
                    segs.push(Seg::Line(P(x + w - rx, y)));
                    segs.extend(arc(P(x + w - rx, y), P(x + w, y + ry)));
                    segs.push(Seg::Line(P(x + w, y + h - ry)));
                    segs.extend(arc(P(x + w, y + h - ry), P(x + w - rx, y + h)));
                    segs.push(Seg::Line(P(x + rx, y + h)));
                    segs.extend(arc(P(x + rx, y + h), P(x, y + h - ry)));
                    segs.push(Seg::Line(P(x, y + ry)));
                    segs.extend(arc(P(x, y + ry), P(x + rx, y)));
                    vec![Subpath { start: P(x + rx, y), segs, closed: true }]
                }
            }
            "circle" | "ellipse" => {
                let (cx, cy) = (get!("cx", 0.0), get!("cy", 0.0));
                let (rx, ry) = if name == "circle" {
                    let r = get!("r", 0.0);
                    (r, r)
                } else {
                    (get!("rx", 0.0), get!("ry", 0.0))
                };
                if rx < 0.0 || ry < 0.0 {
                    self.warn.add(format!("<{name}> with a negative radius skipped"));
                    return None;
                }
                if rx == 0.0 || ry == 0.0 {
                    return Some(Vec::new());
                }
                let pts = [P(cx + rx, cy), P(cx, cy + ry), P(cx - rx, cy), P(cx, cy - ry), P(cx + rx, cy)];
                let mut segs = Vec::new();
                for w in pts.windows(2) {
                    segs.extend(arc_to_cubics(w[0], rx, ry, 0.0, false, true, w[1]).unwrap_or_default());
                }
                vec![Subpath { start: pts[0], segs, closed: true }]
            }
            _ => Vec::new(),
        })
    }
}

/// Read one SVG document into user-space polylines plus warnings.
pub fn import_svg(src: &str) -> Result<SvgImport, String> {
    let root = parse_xml(src)?;
    let (mut ctx, viewbox) = read_shapes(&root, HashMap::new())?;
    let tol = tolerance(&ctx.shapes)?;
    let mut polylines = Vec::new();
    for (sh, _, points) in flatten_shapes(&ctx.shapes, tol)? {
        polylines.push(Polyline { points, color: sh.rgb });
    }
    Ok(SvgImport { polylines, warnings: std::mem::take(&mut ctx.warn).finish(), viewbox })
}

/// Read an already parsed document for the motion bake: every path with its
/// key, ids and dash pattern. `tol` is the chord error in user units; `None`
/// takes the still-image rule ([`FLATTEN_TOLERANCE`] of the drawing).
pub fn import_tagged(root: &XmlElement, tol: Option<f64>) -> Result<TaggedImport, String> {
    let mut numbers = HashMap::new();
    number_elements(root, &mut numbers);
    let (mut ctx, viewbox) = read_shapes(root, numbers)?;
    let tol = match tol {
        Some(t) => t.max(1e-9),
        None => tolerance(&ctx.shapes)?,
    };
    let mut paths = Vec::new();
    let mut dash_count = 0usize;
    let mut too_fine = false;
    for (sh, sub, points) in flatten_shapes(&ctx.shapes, tol)? {
        let dashes = sh.dash.as_ref().and_then(|d| {
            let whole = d.path_length.map(|pl| {
                let own: f64 = sh.subpaths.iter().map(|sp| local_lengths(&flatten(sp, tol), &d.to_local).last().copied().unwrap_or(0.0)).sum();
                own / pl
            });
            let room = MAX_DASHES - dash_count;
            let r = dash_windows(&flatten(&sh.subpaths[sub as usize], tol), d, &ctx.dash_arrays[d.array], whole.unwrap_or(1.0), room);
            too_fine |= r.is_none();
            r
        });
        dash_count += dashes.as_ref().map_or(0, Vec::len);
        let mut key = sh.key.clone();
        key.push(sub);
        paths.push(TaggedPath { points, color: sh.rgb, alpha: sh.alpha as f32, key, ids: sh.ids.clone(), dashes });
    }
    if too_fine {
        ctx.warn.add(format!("dash pattern with more than {MAX_DASHES} dashes drawn solid"));
    }
    Ok(TaggedImport { paths, warnings: std::mem::take(&mut ctx.warn).finish(), viewbox })
}

type Viewbox = (f64, f64, f64, f64);

/// Walk the document: every drawn shape in user space, styles resolved.
fn read_shapes(root: &XmlElement, numbers: HashMap<*const XmlElement, u32>) -> Result<(Ctx<'_>, Option<Viewbox>), String> {
    if root.local() != "svg" {
        return Err(format!("root element is <{}>, not <svg>", root.local()));
    }
    let mut ids = HashMap::new();
    collect_ids(root, &mut ids);
    let mut warn = Warnings::default();
    let mut rules = Vec::new();
    collect_styles(root, &mut rules, &mut warn);

    let viewbox = match root.attr("viewBox").map(parse_viewbox) {
        Some(Ok(vb)) if vb.2 > 0.0 && vb.3 > 0.0 => Some(vb),
        Some(Ok(_)) | Some(Err(_)) => {
            warn.add(format!("root viewBox '{}' is not valid; ignored", root.attr("viewBox").unwrap_or("")));
            None
        }
        None => match (root.attr("width").map(length), root.attr("height").map(length)) {
            (Some(Ok(w)), Some(Ok(h))) if w > 0.0 && h > 0.0 => Some((0.0, 0.0, w, h)),
            _ => None,
        },
    };

    let mut ctx = Ctx {
        ids,
        rules,
        warn,
        shapes: Vec::new(),
        use_stack: Vec::new(),
        use_expansions: 0,
        limit_err: None,
        trail: Vec::new(),
        numbers,
        dash_arrays: Vec::new(),
    };
    ctx.walk(root, Affine::ID, &Style::default(), 1.0, true);
    match ctx.limit_err.take() {
        Some(e) => Err(e),
        None => Ok((ctx, viewbox)),
    }
}

/// Tolerance from the drawing's extent (control points bound the curves).
fn tolerance(shapes: &[Shape]) -> Result<f64, String> {
    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for sh in shapes {
        for sp in &sh.subpaths {
            for p in sp.control_points() {
                x0 = x0.min(p.0);
                y0 = y0.min(p.1);
                x1 = x1.max(p.0);
                y1 = y1.max(p.1);
            }
        }
    }
    let extent = (x1 - x0).max(y1 - y0);
    if !shapes.is_empty() && !extent.is_finite() {
        return Err("SVG coordinates are not finite".to_string());
    }
    Ok((extent * FLATTEN_TOLERANCE).max(1e-9))
}

/// A shape, its subpath number, and that subpath's points.
type FlatPath<'s> = (&'s Shape, u32, Vec<(f32, f32)>);

fn flatten_shapes(shapes: &[Shape], tol: f64) -> Result<Vec<FlatPath<'_>>, String> {
    let mut out = Vec::new();
    let mut total = 0usize;
    for sh in shapes {
        for (i, sp) in sh.subpaths.iter().enumerate() {
            let pts = flatten(sp, tol);
            total += pts.len();
            if total > MAX_DOC_POINTS {
                return Err(format!("SVG has more than {MAX_DOC_POINTS} points after flattening"));
            }
            let pts: Vec<(f32, f32)> = pts.iter().map(|p| (p.0 as f32, p.1 as f32)).collect();
            if pts.iter().any(|p| !(p.0.is_finite() && p.1.is_finite())) {
                return Err("SVG coordinates do not fit the laser's number range".to_string());
            }
            if pts.len() >= 2 {
                out.push((sh, i as u32, pts));
            }
        }
    }
    Ok(out)
}

/// Running length at every point, measured after `m`.
fn local_lengths(pts: &[P], m: &Affine) -> Vec<f64> {
    let mut sum = 0.0;
    let mut out = vec![0.0];
    for w in pts.windows(2) {
        sum += dist(m.apply(w[0]), m.apply(w[1]));
        out.push(sum);
    }
    out
}

/// The parts of a path its dash pattern draws, as fractions of its length in
/// user space. Dashes are measured in the shape's own space, times `unit`
/// (`pathLength`). `None` = more than `room` dashes.
fn dash_windows(pts: &[P], dash: &Dash, array: &[f64], unit: f64, room: usize) -> Option<Vec<(f32, f32)>> {
    let own = local_lengths(pts, &dash.to_local);
    let drawn = local_lengths(pts, &Affine::ID);
    let (total, drawn_total) = (own[own.len() - 1], drawn[drawn.len() - 1]);
    if !(total > 0.0 && drawn_total > 0.0 && unit > 0.0) {
        return Some(vec![(0.0, 1.0)]);
    }
    let period = array.iter().sum::<f64>() * unit;
    if total / period * (array.len() / 2) as f64 > room as f64 {
        return None;
    }
    // Position along the path to a fraction of the drawn length.
    let fraction = |s: f64| {
        let i = own.partition_point(|l| *l < s).clamp(1, own.len() - 1);
        let span = own[i] - own[i - 1];
        let t = if span > 0.0 { ((s - own[i - 1]) / span).clamp(0.0, 1.0) } else { 0.0 };
        ((drawn[i - 1] + (drawn[i] - drawn[i - 1]) * t) / drawn_total) as f32
    };
    let mut out: Vec<(f32, f32)> = Vec::new();
    // Start of the pattern repeat the path begins in.
    let mut at = -(dash.offset * unit).rem_euclid(period);
    'path: loop {
        for pair in array.as_chunks::<2>().0 {
            let end = at + pair[0] * unit;
            let (a, b) = (at.max(0.0), end.min(total));
            // Rounding must not leave a speck of light at either end.
            if b - a > total * 1e-6 {
                match out.last_mut() {
                    Some(last) if fraction(a) <= last.1 => last.1 = fraction(b),
                    _ => out.push((fraction(a), fraction(b))),
                }
            }
            at = end + pair[1] * unit;
            if at >= total {
                break 'path;
            }
        }
    }
    Some(out)
}

/// `#rrggbb` or any other CSS colour a stroke may have, without opacity.
pub fn parse_rgb(v: &str) -> Option<(u16, u16, u16)> {
    match parse_color(v) {
        Ok(Paint::Color(r, g, b, _)) => Some((r as u16 * 257, g as u16 * 257, b as u16 * 257)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pts(src: &str) -> Vec<Vec<(f32, f32)>> {
        import_svg(src).unwrap().polylines.into_iter().map(|p| p.points).collect()
    }
    /// Distance from `p` to the polyline (segments, not just vertices).
    fn dist_to(line: &[(f32, f32)], p: (f64, f64)) -> f64 {
        line.windows(2)
            .map(|w| {
                let (ax, ay, bx, by) = (w[0].0 as f64, w[0].1 as f64, w[1].0 as f64, w[1].1 as f64);
                let (dx, dy) = (bx - ax, by - ay);
                let l2 = dx * dx + dy * dy;
                let t = if l2 > 0.0 { (((p.0 - ax) * dx + (p.1 - ay) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
                ((ax + t * dx - p.0).powi(2) + (ay + t * dy - p.1).powi(2)).sqrt()
            })
            .fold(f64::INFINITY, f64::min)
    }
    fn near(a: (f32, f32), b: (f64, f64)) -> bool {
        (a.0 as f64 - b.0).abs() < 1e-3 && (a.1 as f64 - b.1).abs() < 1e-3
    }

    #[test]
    fn numbers_follow_the_svg_grammar() {
        assert_eq!(number_list("1e2,-3.5e-1 .5.5 10-5 +4 1E+1").unwrap(), [100.0, -0.35, 0.5, 0.5, 10.0, -5.0, 4.0, 10.0]);
        assert_eq!(number_list("1.,2").unwrap(), [1.0, 2.0], "trailing dot accepted (unambiguous)");
        assert!(number_list("1 x").is_err());
        assert!(number_list("--1").is_err());
        assert!(number_list("1e999").is_err(), "overflow is refused, not infinity");
    }

    #[test]
    fn g3_probes_exponent_and_compact_minus() {
        let a = pts(r##"<svg><path d="M0,0 L1e2,0 L100,100"/></svg>"##);
        assert_eq!(a[0], [(0.0, 0.0), (100.0, 0.0), (100.0, 100.0)]);
        let b = pts(r##"<svg><path d="M0,0 L100-50 L100,100"/></svg>"##);
        assert_eq!(b[0], [(0.0, 0.0), (100.0, -50.0), (100.0, 100.0)]);
    }

    #[test]
    fn g2_curves_are_drawn_through_their_endpoints() {
        let c = pts(r##"<svg><path d="M0,0 C0,100 100,100 100,0 L100,50"/></svg>"##);
        let line = &c[0];
        assert!(line.len() > 8, "curve flattened into many points: {}", line.len());
        assert!(line.contains(&(100.0, 0.0)), "curve end reached");
        assert_eq!(*line.last().unwrap(), (100.0, 50.0));
        // Midpoint of this cubic is (50, 75); the chord error stays under the
        // 0.1 tolerance (0.001 of the 100-unit extent).
        assert!(dist_to(line, (50.0, 75.0)) < 0.1, "passes the curve midpoint");
        let q = pts(r##"<svg><path d="M0,0 Q50,100 100,0"/></svg>"##);
        assert!(dist_to(&q[0], (50.0, 50.0)) < 0.1, "quad midpoint (50,50)");
        // Arc: half circle of radius 50 from (0,0) to (100,0) sweeping through y=+50.
        let a = pts(r##"<svg><path d="M0,0 A50,50 0 0 1 100,0"/></svg>"##);
        for &(x, y) in &a[0] {
            let r = ((x - 50.0).powi(2) + y.powi(2)).sqrt();
            assert!((r - 50.0).abs() < 0.1, "on the circle: r={r}");
        }
        assert!(a[0].iter().any(|&p| near(p, (50.0, 50.0))) || a[0].iter().any(|&p| near(p, (50.0, -50.0))));
    }

    #[test]
    fn smooth_curves_reflect_the_previous_control_point() {
        let s = pts(r##"<svg><path d="M0,0 C0,10 10,10 10,0 S20,-10 20,0"/></svg>"##);
        let t = pts(r##"<svg><path d="M0,0 C0,10 10,10 10,0 C10,-10 20,-10 20,0"/></svg>"##);
        assert_eq!(s, t);
        let s = pts(r##"<svg><path d="M0,0 Q5,10 10,0 T20,0"/></svg>"##);
        let t = pts(r##"<svg><path d="M0,0 Q5,10 10,0 Q15,-10 20,0"/></svg>"##);
        assert_eq!(s, t);
    }

    #[test]
    fn arc_flags_may_be_written_without_separators() {
        let a = pts(r##"<svg><path d="M0 0a50 50 0 01100 0"/></svg>"##);
        let b = pts(r##"<svg><path d="M0 0 a50 50 0 0 1 100 0"/></svg>"##);
        assert_eq!(a, b);
    }

    #[test]
    fn arc_edge_cases_follow_the_implementation_notes() {
        // rx = 0: straight line.
        assert_eq!(pts(r##"<svg><path d="M0 0 A0 5 0 0 1 10 0"/></svg>"##)[0], [(0.0, 0.0), (10.0, 0.0)]);
        // Radii too small are scaled up: endpoints still reached.
        let a = pts(r##"<svg><path d="M0 0 A1 1 0 0 1 10 0"/></svg>"##);
        assert!(near(*a[0].last().unwrap(), (10.0, 0.0)));
    }

    #[test]
    fn path_errors_render_up_to_the_error_and_warn() {
        let r = import_svg(r##"<svg><path d="M0 0 L10 0 L10 # L20 20"/></svg>"##).unwrap();
        assert_eq!(r.polylines[0].points, [(0.0, 0.0), (10.0, 0.0)]);
        assert!(r.warnings[0].contains("drawn up to the error"), "{:?}", r.warnings);
        let r = import_svg(r##"<svg><path d="L10 10"/><line x2="1" y2="1"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 1);
        assert!(r.warnings.iter().any(|w| w.contains("must start with M")), "{:?}", r.warnings);
    }

    #[test]
    fn close_then_lineto_starts_a_new_subpath_at_the_start() {
        let p = pts(r##"<svg><path d="M0 0 L10 0 L10 10 Z L0 10"/></svg>"##);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 0.0)]);
        assert_eq!(p[1], [(0.0, 0.0), (0.0, 10.0)]);
    }

    #[test]
    fn g4_shapes_transforms_and_nesting() {
        let c = pts(r##"<svg><circle cx="50" cy="50" r="40"/></svg>"##);
        assert!(c[0].len() > 16);
        for &(x, y) in &c[0] {
            assert!((((x - 50.0).powi(2) + (y - 50.0).powi(2)).sqrt() - 40.0).abs() < 0.1);
        }
        let e = pts(r##"<svg><ellipse cx="0" cy="0" rx="20" ry="10"/></svg>"##);
        assert!(e[0].iter().any(|&p| near(p, (20.0, 0.0))) && e[0].iter().any(|&p| near(p, (0.0, 10.0))));
        let g = pts(r##"<svg><line x1="0" y1="0" x2="10" y2="0"/><g transform="translate(100,0)"><rect x="0" y="0" width="10" height="10"/></g></svg>"##);
        assert_eq!(g[1][0], (100.0, 0.0), "group translate applied");
        let r = pts(r##"<svg><g transform="rotate(90)"><line x1="10" y1="0" x2="20" y2="0"/></g></svg>"##);
        assert!(near(r[0][0], (0.0, 10.0)) && near(r[0][1], (0.0, 20.0)), "{:?}", r[0]);
        let r = pts(r##"<svg><line transform="rotate(180 5 0)" x1="0" y1="0" x2="1" y2="0"/></svg>"##);
        assert!(near(r[0][0], (10.0, 0.0)), "{:?}", r[0]);
        let n = pts(r##"<svg><g transform="translate(10 0) scale(2)"><g transform="translate(1,1)"><line x2="1"/></g></g></svg>"##);
        assert_eq!(n[0], [(12.0, 2.0), (14.0, 2.0)], "nested transforms post-multiply");
        let sk = pts(r##"<svg><line transform="skewX(45)" x1="0" y1="10" x2="0" y2="20"/></svg>"##);
        assert!(near(sk[0][0], (10.0, 10.0)));
        let mx = pts(r##"<svg><line transform="matrix(1 0 0 1 5 6)" x2="1"/></svg>"##);
        assert_eq!(mx[0][0], (5.0, 6.0));
    }

    #[test]
    fn rounded_rect_and_rx_is_not_x() {
        // N1: the old importer read x from inside rx.
        let r = pts(r##"<svg><rect rx="2" x="10" y="0" width="20" height="10"/></svg>"##);
        let xs: Vec<f32> = r[0].iter().map(|p| p.0).collect();
        let min = xs.iter().cloned().fold(f32::INFINITY, f32::min);
        assert!((min - 10.0).abs() < 1e-3, "x min {min}");
        assert!(r[0].len() > 10, "rounded corners flattened");
    }

    #[test]
    fn nested_svg_and_use_symbol() {
        let n = pts(r##"<svg><svg x="100" y="0" width="20" height="20" viewBox="0 0 10 10"><line x1="0" y1="0" x2="10" y2="0"/></svg></svg>"##);
        assert_eq!(n[0], [(100.0, 0.0), (120.0, 0.0)]);
        let u = pts(r##"<svg><defs><path id="p" d="M0 0 L1 0"/></defs><use href="#p" x="5"/><use xlink:href="#p" y="5"/></svg>"##);
        assert_eq!(u, vec![vec![(5.0, 0.0), (6.0, 0.0)], vec![(0.0, 5.0), (1.0, 5.0)]], "defs not drawn, use drawn");
        let s = pts(r##"<svg><symbol id="s" viewBox="0 0 1 1"><line x2="1"/></symbol><use href="#s" width="10" height="10"/></svg>"##);
        assert_eq!(s, vec![vec![(0.0, 0.0), (10.0, 0.0)]]);
        let cyc = import_svg(r##"<svg><g id="a"><use href="#a"/><line x2="1"/></g></svg>"##).unwrap();
        assert!(cyc.warnings.iter().any(|w| w.contains("circular")), "{:?}", cyc.warnings);
    }

    fn colors(src: &str) -> (Vec<(u16, u16, u16)>, Vec<String>) {
        let r = import_svg(src).unwrap();
        (r.polylines.iter().map(|p| p.color).collect(), r.warnings)
    }

    #[test]
    fn g4_styles_colours_and_inheritance() {
        let (c, _) = colors(
            r##"<svg><line x2="1" style="stroke:#ff0000"/><line x2="1" stroke="red"/><g stroke="#00ff00"><line x2="1"/></g><line x2="1" stroke="#0f0"/><line x2="1" stroke="rgb(0, 0, 255)"/><line x2="1" stroke="hsl(120, 100%, 50%)"/><line x2="1" stroke="RED"/></svg>"##,
        );
        let red = (65535, 0, 0);
        let green = (0, 65535, 0);
        assert_eq!(c, [red, red, green, green, (0, 0, 65535), green, red]);
    }

    #[test]
    fn style_sheet_rules_and_cascade_order() {
        let (c, w) = colors(
            r##"<svg><style>/* c */ .st0{stroke:#ff0000} #x{stroke:#0000ff} line{stroke:#00ff00} g line{stroke:#fff}</style>
            <line class="st0" x2="1"/><line id="x" class="st0" x2="1"/><line x2="1"/><line class="st0" stroke="#ffffff" x2="1"/><line class="st0" style="stroke:#0000ff" x2="1"/></svg>"##,
        );
        assert_eq!(c, [(65535, 0, 0), (0, 0, 65535), (0, 65535, 0), (65535, 0, 0), (0, 0, 65535)]);
        assert!(w.iter().any(|x| x.contains("selector 'g line'")), "{w:?}");
    }

    #[test]
    fn c1_unreadable_colour_warns_instead_of_silently_white() {
        let (c, w) = colors(r##"<svg><g stroke="#00ff00"><line x2="1" stroke="bogus"/></g></svg>"##);
        assert_eq!(c, [(0, 65535, 0)], "invalid value ignored, inherited colour kept");
        assert!(w.iter().any(|x| x.contains("unreadable colour 'bogus'")), "{w:?}");
        let (c, w) = colors(r##"<svg><line x2="1" stroke="#12"/></svg>"##);
        assert_eq!(c, [(65535, 65535, 65535)]);
        assert!(w.iter().any(|x| x.contains("unreadable colour")) && w.iter().any(|x| x.contains("drawn white")), "{w:?}");
    }

    #[test]
    fn paint_rules_fill_none_opacity_black_gradient() {
        let (c, w) = colors(r##"<svg><rect width="1" height="1" fill="#0000ff"/></svg>"##);
        assert_eq!(c, [(0, 0, 65535)]);
        assert!(w[0].contains("filled shapes drawn as outlines"));
        let (c, _) = colors(r##"<svg><rect width="1" height="1" fill="none" stroke="none"/><line x2="1" display="none"/><line x2="1" visibility="hidden"/><line x2="1" opacity="0"/></svg>"##);
        assert!(c.is_empty());
        let (c, _) = colors(r##"<svg><g opacity="0.5"><line x2="1" stroke="#ff0000" stroke-opacity="0.5"/></g></svg>"##);
        assert_eq!(c, [(16384, 0, 0)], "opacity only scales down");
        let (c, w) = colors(r##"<svg><line x2="1" stroke="#000"/></svg>"##);
        assert_eq!(c, [(0, 0, 0)]);
        assert!(w[0].contains("black shapes will not be visible"));
        let (c, w) = colors(r##"<svg><defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="1" stop-color="#00f"/></linearGradient></defs><line x2="1" stroke="url(#g)"/><line x2="1" stroke="url(#missing) lime"/></svg>"##);
        assert_eq!(c, [(65535, 0, 0), (0, 65535, 0)]);
        assert!(w.iter().any(|x| x.contains("first stop")));
        let (c, _) = colors(r##"<svg color="#ff0000"><line x2="1" stroke="currentColor"/></svg>"##);
        assert_eq!(c, [(65535, 0, 0)]);
        let (c, _) = colors(r##"<svg><line x2="1" stroke="#ff000080"/></svg>"##);
        assert_eq!(c, [(32896, 0, 0)]);
    }

    #[test]
    fn unsupported_elements_and_units_warn() {
        let r = import_svg(r##"<svg><text>hi</text><image href="x.png"/><line x2="1"/><rect width="50%" height="1"/><line x2="1cm"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 2);
        assert!(r.polylines[1].points[1].0 > 37.7 && r.polylines[1].points[1].0 < 37.8, "1cm = 37.795 px");
        let w = r.warnings.join(" | ");
        assert!(w.contains("<text> is not supported") && w.contains("<image> is not supported") && w.contains("unit '%'"), "{w}");
        let r = import_svg(r##"<svg><line x2="1" transform="wobble(3)"/><line x2="2"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 1);
        assert!(r.warnings[0].contains("skipped"));
    }

    #[test]
    fn clip_path_and_mask_skip_with_a_warning() {
        let r = import_svg(r##"<svg><circle cx="0" cy="0" r="10" stroke="#ff0000" clip-path="url(#c)"/><line x2="1" stroke="#00ff00"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 1, "clipped circle is not drawn unclipped");
        assert!(r.warnings.iter().any(|w| w.contains("clip-path is not supported")), "{:?}", r.warnings);
        let r = import_svg(r##"<svg><g mask="url(#m)"><line x2="1" stroke="#00ff00"/></g><line x2="2" stroke="#0000ff"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 1);
        assert!(r.warnings.iter().any(|w| w.contains("mask is not supported")), "{:?}", r.warnings);
        let r = import_svg(r##"<svg><line x2="1" style="clip-path:url(#c)" stroke="#ff0000"/><line x2="2" stroke="#00ff00"/></svg>"##).unwrap();
        assert_eq!(r.polylines.len(), 1);
        assert!(r.warnings.iter().any(|w| w.contains("clip-path is not supported")), "{:?}", r.warnings);
    }

    #[test]
    fn root_viewbox_and_size() {
        assert_eq!(import_svg(r##"<svg viewBox="0 0 100 50"><line x2="1"/></svg>"##).unwrap().viewbox, Some((0.0, 0.0, 100.0, 50.0)));
        assert_eq!(import_svg(r##"<svg width="2in" height="10"><line x2="1"/></svg>"##).unwrap().viewbox, Some((0.0, 0.0, 192.0, 10.0)));
        assert_eq!(import_svg(r##"<svg><line x2="1"/></svg>"##).unwrap().viewbox, None);
        assert!(import_svg("<html/>").unwrap_err().contains("not <svg>"));
    }

    #[test]
    fn limits_and_hostile_input() {
        let big = format!("<svg><path d=\"M0 0{}\"/></svg>", " L1 1".repeat(MAX_DOC_POINTS));
        assert!(import_svg(&big).unwrap_err().contains("more than"));
        let huge = r##"<svg><line x1="-1e300" x2="1e300"/></svg>"##;
        assert!(import_svg(huge).is_err());
        // Branching <use> stays inside MAX_USE_DEPTH but must still be refused
        // before the expanded shapes exhaust memory.
        let mut bomb = String::from("<svg><g id=\"g0\"><line x2=\"1\"/></g>");
        for i in 1..=7 {
            bomb.push_str(&format!("<g id=\"g{i}\">"));
            for _ in 0..10 {
                bomb.push_str(&format!("<use href=\"#g{}\"/>", i - 1));
            }
            bomb.push_str("</g>");
        }
        bomb.push_str("<use href=\"#g7\"/></svg>");
        let err = import_svg(&bomb).unwrap_err();
        assert!(err.contains("expands more than"), "{err}");
        // Never panics on mutated path data.
        let base = "M0 0C1 2 3 4 5 6S7 8 9 10Q1 1 2 2T3 3A5 5 30 1 0 10 10H5V5Z m1 1 l2 2 z";
        for i in 0..base.len() {
            for b in ["", "e", "-", ".", "1", "A", "z", ",", "  "] {
                let d = format!("{}{}{}", &base[..i], b, &base[i + 1..]);
                let _ = import_svg(&format!("<svg><path d=\"{d}\"/></svg>"));
            }
        }
    }
}
