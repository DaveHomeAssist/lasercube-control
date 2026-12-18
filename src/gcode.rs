//! Strict streaming laser G-code importer for Forge.
//!
//! A line tokenizer and a modal interpreter. No G-code crate. The caller
//! names the dialect (`Grbl11` or `MarlinInline`); the file is never sniffed.
//! Output is a point list that sits upstream of `SafetyFilter`: power is
//! `S / S_max`, and the master dimmer is applied later by the filter.
//!
//! `G0` is always blank. `G4` dwells are blank and noted as `G4 forced blank`.
//! `S` above `S_max` is a load error. Powered geometry outside the field or
//! the keep-in is a load error unless the operator asked to clip it.

use std::collections::BTreeSet;
use std::f64::consts::TAU;
use std::sync::Arc;

use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};

use crate::burn::{BURN_SPEED_MAX, BURN_SPEED_MIN, BURN_SPEED_WARN};
use crate::safety::ZoneRect;
use crate::svg_path::burn_pps;

/// Largest G-code text Forge will parse (bytes).
pub const MAX_SOURCE_BYTES: usize = 4_000_000;
/// Point cap for one compiled pass. Longer jobs are a load error.
pub const MAX_POINTS: usize = 750_000;
/// Radius mismatch allowed on `G2`/`G3`, in millimetres.
const ARC_TOL_MM: f64 = 0.05;
/// Dwell longer than this is a load error (a galvo cannot hold a pose for it).
const DWELL_MAX_SECS: f64 = 30.0;
const DIAG_CAP: usize = 40;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GcodeDialect {
    /// LightBurn / LaserGRBL. Modal `S` survives `G0` and returns on the next cut.
    Grbl11,
    /// Marlin inline laser. `G0` clears the stored power; the next cut needs its own `S`.
    MarlinInline,
}

impl GcodeDialect {
    pub fn default_s_max(self) -> f32 {
        match self {
            GcodeDialect::Grbl11 => 1000.0,
            GcodeDialect::MarlinInline => 255.0,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            GcodeDialect::Grbl11 => "GRBL 1.1",
            GcodeDialect::MarlinInline => "Marlin inline",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct KeepIn {
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
}

impl KeepIn {
    pub fn full_field() -> Self {
        Self {
            x_min: -1.0,
            x_max: 1.0,
            y_min: -1.0,
            y_max: 1.0,
        }
    }
}

/// What the operator supplies. The dialect is required.
#[derive(Clone, Debug)]
pub struct CompileInput<'a> {
    pub source: &'a str,
    pub dialect: GcodeDialect,
    pub s_max: f32,
    pub field_width_mm: f32,
    pub field_height_mm: f32,
    pub clip_to_bounds: bool,
    pub keep_in: KeepIn,
    pub keep_out: &'a [ZoneRect],
    /// Show scan rate. The compiled job streams at `burn_pps` of its slowest feed.
    pub show_pps: u32,
    pub blue_only: bool,
    pub dimmer: f32,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct GcodeDiag {
    pub line: u32,
    pub message: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct GcodeOffset {
    pub line: u32,
    pub command: String,
    pub x_mm: f64,
    pub y_mm: f64,
}

/// Axis-aligned bounds of the compiled path in normalized field units.
#[derive(Clone, Copy, Debug, Serialize)]
pub struct NormBounds {
    pub x_min: f32,
    pub x_max: f32,
    pub y_min: f32,
    pub y_max: f32,
}

#[derive(Clone, Debug, Serialize)]
pub struct GcodePreflight {
    pub ok: bool,
    pub runnable: bool,
    pub dialect: GcodeDialect,
    pub s_max: f32,
    pub field_width_mm: f32,
    pub field_height_mm: f32,
    pub clip_to_bounds: bool,
    pub errors: Vec<GcodeDiag>,
    pub warnings: Vec<GcodeDiag>,
    pub notes: Vec<GcodeDiag>,
    pub offsets: Vec<GcodeOffset>,
    pub rapid_count: u32,
    pub linear_count: u32,
    pub arc_count: u32,
    pub dwell_count: u32,
    pub coalesced: u32,
    pub duration_secs: f32,
    pub velocity_min: f32,
    pub velocity_max: f32,
    pub below_min: u32,
    pub below_warn: u32,
    pub above_max: u32,
    pub burn_speed_min: f32,
    pub burn_speed_warn: f32,
    pub power_ceiling: f32,
    /// `power_ceiling * dimmer`. The dimmer is not baked into the points.
    pub effective_power: f32,
    pub clipped_mm: f32,
    pub keep_out_hits: u32,
    pub point_count: u32,
    pub lit_count: u32,
    pub ignored: Vec<String>,
}

impl GcodePreflight {
    /// Rebuild the dimmer line from the live master dimmer. Points are unchanged.
    pub fn with_dimmer(&self, dimmer: f32) -> Self {
        let mut out = self.clone();
        let d = if dimmer.is_finite() {
            dimmer.clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.effective_power = out.power_ceiling * d;
        out
    }

    pub fn summary(&self) -> String {
        let mut lines = Vec::new();
        lines.push(format!(
            "{} | S max {:.0} | field {:.1} x {:.1} mm{}",
            self.dialect.label(),
            self.s_max,
            self.field_width_mm,
            self.field_height_mm,
            if self.clip_to_bounds {
                " | clip on"
            } else {
                ""
            }
        ));
        lines.push(if !self.ok {
            "Not runnable: fix the errors below before framing.".to_string()
        } else if self.runnable {
            "Ready to frame. Loading does not arm or fire.".to_string()
        } else {
            "Parsed, but there is no powered path to burn.".to_string()
        });
        lines.push(format!(
            "segments: rapid {} | linear {} | arc {} | dwell {} | coalesced {}",
            self.rapid_count, self.linear_count, self.arc_count, self.dwell_count, self.coalesced
        ));
        lines.push(format!(
            "duration {:.2} s | points {} | power ceiling {:.0}% | effective at dimmer {:.1}%",
            self.duration_secs,
            self.point_count,
            self.power_ceiling * 100.0,
            self.effective_power * 100.0
        ));
        if self.linear_count + self.arc_count > 0 && self.velocity_max > 0.0 {
            lines.push(format!(
                "powered speed {:.3} to {:.3} units/s | floor {:.2} | slow below {:.2} | {} under floor, {} in the slow band, {} over ceiling",
                self.velocity_min,
                self.velocity_max,
                self.burn_speed_min,
                self.burn_speed_warn,
                self.below_min,
                self.below_warn,
                self.above_max
            ));
        }
        if self.clipped_mm > 0.0 {
            lines.push(format!("clipped {:.2} mm of powered path", self.clipped_mm));
        }
        if self.keep_out_hits > 0 {
            lines.push(format!(
                "keep-out will blank {} powered move{}",
                self.keep_out_hits,
                if self.keep_out_hits == 1 { "" } else { "s" }
            ));
        }
        if !self.offsets.is_empty() {
            lines.push("work offsets (applied before the bounds check):".into());
            for o in &self.offsets {
                lines.push(format!(
                    "  line {}: {} X {:.3} Y {:.3} mm",
                    o.line, o.command, o.x_mm, o.y_mm
                ));
            }
        }
        if !self.ignored.is_empty() {
            lines.push(format!("ignored: {}", self.ignored.join(" ")));
        }
        for d in self
            .errors
            .iter()
            .chain(self.warnings.iter())
            .chain(self.notes.iter())
        {
            let kind = if self.errors.iter().any(|e| e == d) {
                "error"
            } else if self.warnings.iter().any(|w| w == d) {
                "warning"
            } else {
                "note"
            };
            lines.push(format!("{kind} line {}: {}", d.line, d.message));
        }
        lines.join("\n")
    }
}

#[derive(Clone, Debug)]
pub struct GcodeResult {
    pub preflight: GcodePreflight,
    pub points: Arc<Vec<LaserPoint>>,
    pub bounds: Option<NormBounds>,
    /// Slowest powered execution speed (units/s), already clamped to the burn floor.
    pub planned_speed: f32,
    /// DAC rate the points were sampled at. Playback must use this same rate.
    pub sample_pps: u32,
}

/// Parse, check, and (when the file is clean) emit one burn pass.
pub fn compile(input: &CompileInput<'_>) -> GcodeResult {
    let mut pre = empty_preflight(input);
    if input.source.len() > MAX_SOURCE_BYTES {
        push_diag(
            &mut pre.errors,
            0,
            format!(
                "file is {} bytes; the limit is {MAX_SOURCE_BYTES}",
                input.source.len()
            ),
        );
        return finish(pre, Vec::new(), None, BURN_SPEED_MIN, 1);
    }
    if !(input.s_max.is_finite() && input.s_max > 0.0) {
        push_diag(&mut pre.errors, 0, "S max must be a positive number".into());
        return finish(pre, Vec::new(), None, BURN_SPEED_MIN, 1);
    }
    if !(input.field_width_mm.is_finite()
        && input.field_height_mm.is_finite()
        && input.field_width_mm > 0.0
        && input.field_height_mm > 0.0)
    {
        push_diag(
            &mut pre.errors,
            0,
            "field width and height must be positive millimetres".into(),
        );
        return finish(pre, Vec::new(), None, BURN_SPEED_MIN, 1);
    }

    let mut interp = Interpreter::new(input);
    for (idx, raw) in input.source.split('\n').enumerate() {
        let line_no = (idx + 1) as u32;
        if interp.errors_full() {
            push_diag(
                &mut interp.errors,
                line_no,
                "too many errors; stopped reading".into(),
            );
            break;
        }
        interp.line(line_no, raw.trim_end_matches('\r'));
    }
    interp.finish_notes();

    let (segs, coalesced) = coalesce(
        &interp.segs,
        input.field_width_mm as f64,
        input.field_height_mm as f64,
    );
    pre.coalesced = coalesced;
    pre.errors = interp.errors;
    pre.warnings = interp.warnings;
    pre.notes = interp.notes;
    pre.offsets = interp.offsets;
    pre.ignored = interp.ignored.into_iter().collect();

    let mut retimed = Vec::with_capacity(segs.len());
    for seg in segs {
        let mut seg = seg;
        retime(&mut seg, input);
        match seg.kind {
            SegKind::Rapid => pre.rapid_count += 1,
            SegKind::Line => pre.linear_count += 1,
            SegKind::Arc { .. } => pre.arc_count += 1,
            SegKind::Dwell => pre.dwell_count += 1,
        }
        if seg.power > 0.0 && !matches!(seg.kind, SegKind::Rapid | SegKind::Dwell) {
            let v = seg.speed_units;
            if pre.velocity_max == 0.0 {
                pre.velocity_min = v;
                pre.velocity_max = v;
            } else {
                pre.velocity_min = pre.velocity_min.min(v);
                pre.velocity_max = pre.velocity_max.max(v);
            }
            pre.power_ceiling = pre.power_ceiling.max(seg.power);
            if seg.raised_to_floor {
                pre.below_min += 1;
            }
            if v < BURN_SPEED_WARN {
                pre.below_warn += 1;
            }
            if seg.lowered_to_ceiling {
                pre.above_max += 1;
            }
        }
        pre.duration_secs += seg.secs as f32;
        retimed.push(seg);
    }

    check_bounds(&retimed, input, &mut pre);
    check_keep_out(&retimed, input, &mut pre);
    if pre.below_min > 0 {
        push_diag(
            &mut pre.warnings,
            0,
            format!(
                "{0} powered move{1} slower than the {2:.2} units/s floor will run at the floor, so the pass puts down less energy than F asks. Add passes to put that energy back",
                pre.below_min,
                if pre.below_min == 1 { "" } else { "s" },
                BURN_SPEED_MIN
            ),
        );
    }
    if pre.above_max > 0 {
        push_diag(
            &mut pre.warnings,
            0,
            format!(
                "{} powered move{} faster than {:.2} units/s will run at that ceiling",
                pre.above_max,
                if pre.above_max == 1 { "" } else { "s" },
                BURN_SPEED_MAX
            ),
        );
    }
    if pre.velocity_max > pre.velocity_min * 1.5 + 1e-4 && pre.velocity_min > 0.0 {
        push_diag(
            &mut pre.warnings,
            0,
            format!(
                "stall guard follows the slowest powered feed ({:.3} units/s). A stopped beam on a faster move is allowed that slower time",
                pre.velocity_min
            ),
        );
    }

    let planned = if pre.velocity_min > 0.0 {
        pre.velocity_min
    } else {
        BURN_SPEED_MIN
    };
    let sample_pps = burn_pps(planned, input.show_pps.max(1));
    pre.ok = pre.errors.is_empty();
    pre.effective_power = pre.power_ceiling * {
        let d = input.dimmer;
        if d.is_finite() {
            d.clamp(0.0, 1.0)
        } else {
            0.0
        }
    };

    if !pre.ok {
        pre.runnable = false;
        return finish(pre, Vec::new(), None, planned, sample_pps);
    }

    let est = (pre.duration_secs as f64 * sample_pps as f64).ceil() as usize + 8;
    if est > MAX_POINTS {
        push_diag(
            &mut pre.errors,
            0,
            format!("this pass needs about {est} points; the limit is {MAX_POINTS}. Raise F or shorten the path"),
        );
        pre.ok = false;
        pre.runnable = false;
        return finish(pre, Vec::new(), None, planned, sample_pps);
    }

    let (points, bounds, clipped_mm, lit) = emit(&retimed, input, sample_pps);
    pre.clipped_mm = clipped_mm as f32;
    pre.point_count = points.len() as u32;
    pre.lit_count = lit;
    if clipped_mm > 0.0 {
        push_diag(
            &mut pre.warnings,
            0,
            format!("clipped {clipped_mm:.2} mm of powered path to the field and keep-in"),
        );
    }
    let powered = pre.linear_count + pre.arc_count;
    pre.runnable = !points.is_empty() && (lit > 0 || powered == 0);
    if powered > 0 && lit == 0 {
        push_diag(
            &mut pre.warnings,
            0,
            "no powered point landed inside the keep-in".into(),
        );
    }
    finish(pre, points, bounds, planned, sample_pps)
}

fn empty_preflight(input: &CompileInput<'_>) -> GcodePreflight {
    GcodePreflight {
        ok: false,
        runnable: false,
        dialect: input.dialect,
        s_max: input.s_max,
        field_width_mm: input.field_width_mm,
        field_height_mm: input.field_height_mm,
        clip_to_bounds: input.clip_to_bounds,
        errors: Vec::new(),
        warnings: Vec::new(),
        notes: Vec::new(),
        offsets: Vec::new(),
        rapid_count: 0,
        linear_count: 0,
        arc_count: 0,
        dwell_count: 0,
        coalesced: 0,
        duration_secs: 0.0,
        velocity_min: 0.0,
        velocity_max: 0.0,
        below_min: 0,
        below_warn: 0,
        above_max: 0,
        burn_speed_min: BURN_SPEED_MIN,
        burn_speed_warn: BURN_SPEED_WARN,
        power_ceiling: 0.0,
        effective_power: 0.0,
        clipped_mm: 0.0,
        keep_out_hits: 0,
        point_count: 0,
        lit_count: 0,
        ignored: Vec::new(),
    }
}

fn finish(
    pre: GcodePreflight,
    points: Vec<LaserPoint>,
    bounds: Option<NormBounds>,
    planned: f32,
    sample_pps: u32,
) -> GcodeResult {
    GcodeResult {
        preflight: pre,
        points: Arc::new(points),
        bounds,
        planned_speed: planned,
        sample_pps,
    }
}

fn push_diag(into: &mut Vec<GcodeDiag>, line: u32, message: String) {
    if into.len() < DIAG_CAP {
        into.push(GcodeDiag { line, message });
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Motion {
    Rapid,
    Linear,
    Cw,
    Ccw,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Laser {
    Off,
    Constant,
    Dynamic,
}

#[derive(Clone, Copy, Debug)]
enum SegKind {
    Rapid,
    Line,
    Arc {
        cx: f64,
        cy: f64,
        r: f64,
        a0: f64,
        sweep: f64,
    },
    Dwell,
}

struct Seg {
    kind: SegKind,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    feed_mm_s: f64,
    dwell_s: f64,
    power: f32,
    line: u32,
    secs: f64,
    speed_units: f32,
    raised_to_floor: bool,
    lowered_to_ceiling: bool,
}

struct Word {
    letter: char,
    value: f64,
}

/// Axis and parameter words on one line.
struct LineWords {
    x: Option<f64>,
    y: Option<f64>,
    z: Option<f64>,
    i: Option<f64>,
    j: Option<f64>,
    r: Option<f64>,
    p: Option<f64>,
    l: Option<f64>,
}

struct Interpreter<'a> {
    input: &'a CompileInput<'a>,
    segs: Vec<Seg>,
    errors: Vec<GcodeDiag>,
    warnings: Vec<GcodeDiag>,
    notes: Vec<GcodeDiag>,
    offsets: Vec<GcodeOffset>,
    ignored: BTreeSet<String>,
    motion: Motion,
    inch: bool,
    relative: bool,
    laser: Laser,
    /// Modal spindle value. `None` until the file sets `S`.
    s: Option<f64>,
    feed_mm_min: Option<f64>,
    x: f64,
    y: f64,
    z: f64,
    wcs_x: f64,
    wcs_y: f64,
    g92_x: f64,
    g92_y: f64,
    saw_z: bool,
    saw_comment: bool,
    saw_percent: bool,
    saw_checksum: bool,
    saw_n: bool,
}

impl<'a> Interpreter<'a> {
    fn new(input: &'a CompileInput<'a>) -> Self {
        Self {
            input,
            segs: Vec::new(),
            errors: Vec::new(),
            warnings: Vec::new(),
            notes: Vec::new(),
            offsets: Vec::new(),
            ignored: BTreeSet::new(),
            motion: Motion::Rapid,
            inch: false,
            relative: false,
            laser: Laser::Off,
            s: None,
            feed_mm_min: None,
            x: 0.0,
            y: 0.0,
            z: 0.0,
            wcs_x: 0.0,
            wcs_y: 0.0,
            g92_x: 0.0,
            g92_y: 0.0,
            saw_z: false,
            saw_comment: false,
            saw_percent: false,
            saw_checksum: false,
            saw_n: false,
        }
    }

    fn errors_full(&self) -> bool {
        self.errors.len() >= DIAG_CAP
    }

    fn err(&mut self, line: u32, msg: impl Into<String>) {
        push_diag(&mut self.errors, line, msg.into());
    }

    fn warn(&mut self, line: u32, msg: impl Into<String>) {
        push_diag(&mut self.warnings, line, msg.into());
    }

    fn line(&mut self, line_no: u32, raw: &str) {
        let text = raw.trim();
        if text.is_empty() {
            return;
        }
        if text.starts_with('%') {
            self.saw_percent = true;
            return;
        }
        if text.starts_with('$') {
            self.err(line_no, "system command ($) is rejected".to_string());
            return;
        }
        let words = match tokenize(text, &mut self.saw_comment, &mut self.saw_checksum) {
            Ok(w) => w,
            Err(msg) => {
                self.err(line_no, msg);
                return;
            }
        };
        if words.is_empty() {
            return;
        }
        if let Err(msg) = self.apply(line_no, &words) {
            self.err(line_no, msg);
        }
    }

    fn apply(&mut self, line_no: u32, words: &[Word]) -> Result<(), String> {
        let mut motion_g: Option<f64> = None;
        let mut other_g: Vec<f64> = Vec::new();
        let mut m_code: Option<f64> = None;
        let mut ax = LineWords {
            x: None,
            y: None,
            z: None,
            i: None,
            j: None,
            r: None,
            p: None,
            l: None,
        };
        let mut fw = None;
        let mut sw = None;
        let mut has_i_word = false;
        let mut has_i_flag = false;

        for w in words {
            match w.letter {
                'N' => self.saw_n = true,
                'G' => {
                    if is_motion_g(w.value) {
                        if motion_g.is_some() {
                            return Err("two motion commands on one line".into());
                        }
                        motion_g = Some(w.value);
                    } else {
                        other_g.push(w.value);
                    }
                }
                'M' => {
                    if m_code.is_some() {
                        return Err("two M commands on one line".into());
                    }
                    m_code = Some(w.value);
                }
                'X' => ax.x = Some(w.value),
                'Y' => ax.y = Some(w.value),
                'Z' => ax.z = Some(w.value),
                'I' => {
                    if w.value.is_finite() {
                        ax.i = Some(w.value);
                        has_i_word = true;
                    } else {
                        has_i_flag = true;
                    }
                }
                'J' => ax.j = Some(w.value),
                'R' => ax.r = Some(w.value),
                'F' => fw = Some(w.value),
                'S' => sw = Some(w.value),
                'P' => ax.p = Some(w.value),
                'L' => ax.l = Some(w.value),
                other => return Err(format!("unknown word {other}")),
            }
        }

        if has_i_flag && m_code != Some(3.0) && m_code != Some(4.0) {
            return Err("I needs a number".into());
        }
        if m_code == Some(4.0) && (has_i_flag || has_i_word) {
            return Err(
                "M4 I is rejected (it means different things on different firmware)".into(),
            );
        }
        if m_code == Some(3.0) && has_i_flag {
            self.notes_once(line_no, "M3 I accepted as constant power");
        }

        for g in &other_g {
            self.apply_mode_g(line_no, *g, &ax)?;
        }

        if let Some(f) = fw {
            if !f.is_finite() || f < 0.0 {
                return Err("F must be a positive feed".into());
            }
            let mm = self.to_mm(f);
            self.feed_mm_min = Some(mm);
        }
        let s_is_dwell = motion_g == Some(4.0) && self.input.dialect == GcodeDialect::MarlinInline;
        if let Some(s) = sw {
            if !s_is_dwell {
                if !s.is_finite() || s < 0.0 {
                    return Err("S must be zero or positive".into());
                }
                let max = self.input.s_max as f64;
                if s > max + 1e-6 {
                    return Err(format!("S {s} is above S max {max}; refusing to clamp it"));
                }
                self.s = Some(s);
            }
        }
        if let Some(m) = m_code {
            self.apply_m(line_no, m)?;
        }
        let g10 = other_g.iter().any(|g| (*g - 10.0).abs() < 1e-6);
        if ax.p.is_some() && motion_g != Some(4.0) && !g10 {
            return Err("P is not valid on this line".into());
        }
        if ax.l.is_some() && !g10 {
            return Err("L is not valid on this line".into());
        }

        if motion_g == Some(4.0) {
            self.dwell(line_no, ax.p, sw)?;
            return Ok(());
        }
        if let Some(g) = motion_g {
            self.set_motion(g)?;
        }

        let consumes_axes = other_g.iter().any(|g| {
            let k = (g * 10.0).round() / 10.0;
            matches!(k, 10.0 | 54.0 | 92.0 | 92.1)
        });
        if motion_g.is_none() && consumes_axes {
            return Ok(());
        }
        let axes = ax.x.is_some() || ax.y.is_some() || ax.z.is_some();
        let arc_words = ax.i.is_some() || ax.j.is_some() || ax.r.is_some();
        if motion_g.is_none() && !axes && !arc_words {
            return Ok(());
        }
        self.motion_to(line_no, &ax)
    }

    fn apply_mode_g(&mut self, line_no: u32, g: f64, w: &LineWords) -> Result<(), String> {
        let key = (g * 10.0).round() / 10.0;
        match key {
            17.0 => self.ignore("G17"),
            20.0 => self.inch = true,
            21.0 => self.inch = false,
            40.0 => self.ignore("G40"),
            49.0 => self.ignore("G49"),
            54.0 => {
                let nonzero = [w.x, w.y, w.z]
                    .into_iter()
                    .flatten()
                    .any(|v| v.abs() > 1e-9);
                if nonzero {
                    return Err("G54 is accepted only with a zero offset".into());
                }
                self.ignore("G54");
            }
            64.0 => self.ignore("G64"),
            80.0 => self.ignore("G80"),
            90.0 => self.relative = false,
            91.0 => self.relative = true,
            90.1 => {
                self.warn(
                    line_no,
                    "G90.1 absolute arc centers are not applied; I and J stay incremental",
                );
            }
            91.1 => self.ignore("G91.1"),
            94.0 => self.ignore("G94"),
            18.0 | 19.0 => {
                return Err(format!(
                    "G{g} is not the XY plane; arcs in that plane are rejected"
                ))
            }
            28.0 | 30.0 => return Err(format!("G{g} homing is rejected")),
            53.0 => return Err("G53 machine coordinates are rejected".into()),
            93.0 => return Err("G93 inverse time is rejected".into()),
            g if (38.0..39.0).contains(&g) => return Err(format!("G{g} probe is rejected")),
            g if (81.0..90.0).contains(&g) => return Err(format!("G{g} canned cycle is rejected")),
            10.0 => self.g10_l2(line_no, w)?,
            92.0 => self.g92(line_no, w)?,
            92.1 => {
                self.g92_x = 0.0;
                self.g92_y = 0.0;
                self.offsets.push(GcodeOffset {
                    line: line_no,
                    command: "G92.1".into(),
                    x_mm: 0.0,
                    y_mm: 0.0,
                });
                self.notes_once(line_no, "G92.1 cleared the temporary offset");
            }
            _ => return Err(format!("unknown or rejected G{g}")),
        }
        Ok(())
    }

    fn ignore(&mut self, name: &str) {
        self.ignored.insert(name.to_string());
    }

    fn notes_once(&mut self, line: u32, msg: &str) {
        if !self.notes.iter().any(|d| d.message == msg) {
            push_diag(&mut self.notes, line, msg.into());
        }
    }

    fn g10_l2(&mut self, line_no: u32, w: &LineWords) -> Result<(), String> {
        match w.l {
            Some(l) if (l - 2.0).abs() < 1e-6 => {}
            _ => return Err("G10 is accepted only as G10 L2 (work offset)".into()),
        }
        if let Some(p) = w.p {
            if (p - 1.0).abs() > 1e-6 {
                self.warn(
                    line_no,
                    format!("G10 L2 P{p} applied to the single work offset"),
                );
            }
        }
        if let Some(x) = w.x {
            self.wcs_x = self.to_mm(x);
        }
        if let Some(y) = w.y {
            self.wcs_y = self.to_mm(y);
        }
        if w.z.is_some() {
            self.note_z(line_no, w.z, false)?;
        }
        self.offsets.push(GcodeOffset {
            line: line_no,
            command: "G10 L2".into(),
            x_mm: self.wcs_x,
            y_mm: self.wcs_y,
        });
        Ok(())
    }

    fn g92(&mut self, line_no: u32, w: &LineWords) -> Result<(), String> {
        if w.x.is_none() && w.y.is_none() && w.z.is_none() {
            self.warn(line_no, "G92 with no axes ignored");
            return Ok(());
        }
        if let Some(x) = w.x {
            let target = self.to_mm(x);
            self.g92_x = self.x - self.wcs_x - target;
        }
        if let Some(y) = w.y {
            let target = self.to_mm(y);
            self.g92_y = self.y - self.wcs_y - target;
        }
        if w.z.is_some() {
            self.note_z(line_no, w.z, false)?;
        }
        self.offsets.push(GcodeOffset {
            line: line_no,
            command: "G92".into(),
            x_mm: self.g92_x,
            y_mm: self.g92_y,
        });
        Ok(())
    }

    fn apply_m(&mut self, line_no: u32, m: f64) -> Result<(), String> {
        let key = m.round();
        if (m - key).abs() > 1e-6 {
            return Err(format!("unknown M{m}"));
        }
        match key as i32 {
            0 | 1 => return Err(format!("M{key:.0} program stop is rejected")),
            2 => self.ignore("M2"),
            3 => {
                self.laser = Laser::Constant;
                if self.s.is_none() {
                    self.s = Some(0.0);
                    self.warn(line_no, "M3 without S; power 0");
                }
            }
            4 => {
                self.laser = Laser::Dynamic;
                if self.s.is_none() {
                    self.s = Some(0.0);
                    self.warn(line_no, "M4 without S; power 0");
                }
            }
            5 => self.laser = Laser::Off,
            8 => self.ignore("M8"),
            9 => self.ignore("M9"),
            30 => self.ignore("M30"),
            _ => return Err(format!("unknown M{key:.0}")),
        }
        Ok(())
    }

    fn set_motion(&mut self, g: f64) -> Result<(), String> {
        self.motion = match (g * 10.0).round() as i32 {
            0 => Motion::Rapid,
            10 => Motion::Linear,
            20 => Motion::Cw,
            30 => Motion::Ccw,
            _ => return Err(format!("unknown motion G{g}")),
        };
        Ok(())
    }

    fn dwell(&mut self, line_no: u32, pw: Option<f64>, sw: Option<f64>) -> Result<(), String> {
        let secs = match self.input.dialect {
            GcodeDialect::Grbl11 => pw.ok_or("G4 needs P (seconds)")?,
            GcodeDialect::MarlinInline => {
                if let Some(s) = sw {
                    s
                } else {
                    pw.ok_or("G4 needs P (milliseconds) or S (seconds)")? / 1000.0
                }
            }
        };
        if !secs.is_finite() || secs < 0.0 {
            return Err("G4 dwell time must be zero or positive".into());
        }
        if secs > DWELL_MAX_SECS {
            return Err(format!(
                "G4 dwell {secs:.2} s is longer than {DWELL_MAX_SECS:.0} s"
            ));
        }
        self.warn(line_no, "G4 forced blank");
        if secs > 1e-6 {
            self.segs.push(Seg {
                kind: SegKind::Dwell,
                x0: self.x,
                y0: self.y,
                x1: self.x,
                y1: self.y,
                feed_mm_s: 0.0,
                dwell_s: secs,
                power: 0.0,
                line: line_no,
                secs: 0.0,
                speed_units: 0.0,
                raised_to_floor: false,
                lowered_to_ceiling: false,
            });
        }
        Ok(())
    }

    fn motion_to(&mut self, line_no: u32, w: &LineWords) -> Result<(), String> {
        let (nx, ny) = self.dest(w.x, w.y);
        let powered_intent = self.motion != Motion::Rapid && self.cut_power() > 0.0;
        self.note_z(line_no, w.z, powered_intent)?;

        if self.motion != Motion::Rapid
            && self.laser == Laser::Off
            && (w.x.is_some() || w.y.is_some())
        {
            self.notes_once(line_no, "move while the laser is off (M5); path is blank");
        }

        match self.motion {
            Motion::Rapid => {
                self.push_linear(line_no, nx, ny, SegKind::Rapid, 0.0);
                if self.input.dialect == GcodeDialect::MarlinInline {
                    self.s = Some(0.0);
                }
            }
            Motion::Linear => self.push_linear(line_no, nx, ny, SegKind::Line, self.cut_power()),
            Motion::Cw | Motion::Ccw => {
                let ccw = self.motion == Motion::Ccw;
                let (cx, cy, r, a0, sweep) = self.arc(nx, ny, w, ccw)?;
                let power = self.cut_power();
                if (nx - self.x).hypot(ny - self.y) < 1e-9 && sweep.abs() < 1e-9 {
                    return Ok(());
                }
                self.segs.push(Seg {
                    kind: SegKind::Arc {
                        cx,
                        cy,
                        r,
                        a0,
                        sweep,
                    },
                    x0: self.x,
                    y0: self.y,
                    x1: nx,
                    y1: ny,
                    feed_mm_s: self.feed_or_err()?,
                    dwell_s: 0.0,
                    power,
                    line: line_no,
                    secs: 0.0,
                    speed_units: 0.0,
                    raised_to_floor: false,
                    lowered_to_ceiling: false,
                });
                self.x = nx;
                self.y = ny;
            }
        }
        Ok(())
    }

    fn dest(&self, xw: Option<f64>, yw: Option<f64>) -> (f64, f64) {
        let mut x = self.x;
        let mut y = self.y;
        if let Some(v) = xw {
            let mm = self.to_mm(v);
            x = if self.relative {
                self.x + mm
            } else {
                mm + self.wcs_x + self.g92_x
            };
        }
        if let Some(v) = yw {
            let mm = self.to_mm(v);
            y = if self.relative {
                self.y + mm
            } else {
                mm + self.wcs_y + self.g92_y
            };
        }
        (x, y)
    }

    fn push_linear(&mut self, line_no: u32, nx: f64, ny: f64, kind: SegKind, power: f32) {
        if (nx - self.x).hypot(ny - self.y) < 1e-9 {
            if power > 0.0 {
                self.warn(line_no, "zero-length powered move blanked");
            }
            return;
        }
        let feed = if matches!(kind, SegKind::Rapid) {
            0.0
        } else {
            match self.feed_mm_min {
                Some(f) if f > 0.0 => f / 60.0,
                _ => {
                    self.err(line_no, "powered or feed move with no F".to_string());
                    return;
                }
            }
        };
        // A blank G1 still needs F so the time base is defined. Rapids do not.
        if !matches!(kind, SegKind::Rapid) && feed <= 0.0 {
            return;
        }
        self.segs.push(Seg {
            kind,
            x0: self.x,
            y0: self.y,
            x1: nx,
            y1: ny,
            feed_mm_s: feed,
            dwell_s: 0.0,
            power,
            line: line_no,
            secs: 0.0,
            speed_units: 0.0,
            raised_to_floor: false,
            lowered_to_ceiling: false,
        });
        self.x = nx;
        self.y = ny;
    }

    fn feed_or_err(&self) -> Result<f64, String> {
        match self.feed_mm_min {
            Some(f) if f > 0.0 => Ok(f / 60.0),
            _ => Err("arc with no F".into()),
        }
    }

    fn cut_power(&self) -> f32 {
        if self.laser == Laser::Off {
            return 0.0;
        }
        match self.s {
            Some(s) if s > 0.0 => (s / self.input.s_max as f64).clamp(0.0, 1.0) as f32,
            _ => 0.0,
        }
    }

    fn arc(
        &self,
        nx: f64,
        ny: f64,
        w: &LineWords,
        ccw: bool,
    ) -> Result<(f64, f64, f64, f64, f64), String> {
        if w.r.is_some() && (w.i.is_some() || w.j.is_some()) {
            return Err("arc has both R and I/J".into());
        }
        if let Some(r_word) = w.r {
            return arc_from_r(self.x, self.y, nx, ny, self.to_mm(r_word), ccw);
        }
        let (i, j) = match (w.i, w.j) {
            (None, None) => return Err("arc needs I/J or R".into()),
            (i, j) => (self.to_mm(i.unwrap_or(0.0)), self.to_mm(j.unwrap_or(0.0))),
        };
        let cx = self.x + i;
        let cy = self.y + j;
        let r0 = (self.x - cx).hypot(self.y - cy);
        let r1 = (nx - cx).hypot(ny - cy);
        if r0 < 1e-9 {
            return Err("arc center is on the start point".into());
        }
        let tol = ARC_TOL_MM.max(0.005 * r0);
        if (r0 - r1).abs() > tol {
            return Err(format!(
                "arc endpoint is off the radius by {:.3} mm (limit {:.3} mm)",
                (r0 - r1).abs(),
                tol
            ));
        }
        let r = (r0 + r1) * 0.5;
        let a0 = (self.y - cy).atan2(self.x - cx);
        let a1 = (ny - cy).atan2(nx - cx);
        let full = (nx - self.x).hypot(ny - self.y) < 1e-6;
        let sweep = signed_sweep(a0, a1, ccw, full);
        Ok((cx, cy, r, a0, sweep))
    }

    fn note_z(&mut self, line_no: u32, zw: Option<f64>, powered: bool) -> Result<(), String> {
        let Some(z) = zw else { return Ok(()) };
        let nz = self.to_mm(z);
        let same = self.saw_z && (nz - self.z).abs() <= 1e-6
            || !self.saw_z && nz.abs() <= 1e-6 && self.z.abs() <= 1e-6;
        // A first Z0 is "constant" (still at zero). A first non-zero Z is a change.
        let changed = if !self.saw_z {
            nz.abs() > 1e-6
        } else {
            (nz - self.z).abs() > 1e-6
        };
        if !changed || (same && self.saw_z) {
            if !self
                .warnings
                .iter()
                .any(|d| d.message == "Z is constant and ignored")
            {
                self.warn(line_no, "Z is constant and ignored");
            }
            self.saw_z = true;
            return Ok(());
        }
        if powered {
            return Err("Z changes during a powered move".into());
        }
        self.warn(line_no, "Z change ignored on a blank move");
        self.z = nz;
        self.saw_z = true;
        Ok(())
    }

    fn to_mm(&self, v: f64) -> f64 {
        if self.inch {
            v * 25.4
        } else {
            v
        }
    }

    fn finish_notes(&mut self) {
        if self.saw_comment {
            self.notes_once(0, "comments ignored");
        }
        if self.saw_percent {
            self.notes_once(0, "percent delimiters ignored");
        }
        if self.saw_checksum {
            self.notes_once(0, "block checksums ignored");
        }
        if self.saw_n {
            self.notes_once(0, "N line numbers ignored");
        }
    }
}

fn is_motion_g(g: f64) -> bool {
    let k = (g * 10.0).round() as i32;
    matches!(k, 0 | 10 | 20 | 30 | 40)
}

fn signed_sweep(a0: f64, a1: f64, ccw: bool, full: bool) -> f64 {
    if full {
        return if ccw { TAU } else { -TAU };
    }
    if ccw {
        (a1 - a0).rem_euclid(TAU).max(1e-9)
    } else {
        -((a0 - a1).rem_euclid(TAU).max(1e-9))
    }
}

fn arc_from_r(
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    r_word: f64,
    ccw: bool,
) -> Result<(f64, f64, f64, f64, f64), String> {
    if r_word.abs() < 1e-9 {
        return Err("arc radius is zero".into());
    }
    let dx = x1 - x0;
    let dy = y1 - y0;
    let q = dx.hypot(dy);
    if q < 1e-9 {
        return Err("R arc needs two different endpoints".into());
    }
    let r = r_word.abs();
    let half = q * 0.5;
    if r < half - ARC_TOL_MM {
        return Err(format!(
            "arc radius {r:.3} mm is too small for a {q:.3} mm chord"
        ));
    }
    let h = (r * r - half * half).max(0.0).sqrt();
    let minor = r_word > 0.0;
    let on_left = if ccw { minor } else { !minor };
    let (px, py) = if on_left {
        (-dy / q, dx / q)
    } else {
        (dy / q, -dx / q)
    };
    let cx = x0 + dx * 0.5 + px * h;
    let cy = y0 + dy * 0.5 + py * h;
    let a0 = (y0 - cy).atan2(x0 - cx);
    let a1 = (y1 - cy).atan2(x1 - cx);
    let sweep = signed_sweep(a0, a1, ccw, false);
    Ok((cx, cy, r, a0, sweep))
}

fn tokenize(
    text: &str,
    saw_comment: &mut bool,
    saw_checksum: &mut bool,
) -> Result<Vec<Word>, String> {
    let b = text.as_bytes();
    let mut i = 0;
    let mut words = Vec::new();
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b';' {
            *saw_comment = true;
            break;
        }
        if c == b'(' {
            *saw_comment = true;
            i += 1;
            while i < b.len() && b[i] != b')' {
                i += 1;
            }
            if i >= b.len() {
                return Err("comment is missing a closing parenthesis".into());
            }
            i += 1;
            continue;
        }
        if c == b'*' {
            *saw_checksum = true;
            break;
        }
        if c == b'%' {
            break;
        }
        if !c.is_ascii_alphabetic() {
            return Err(format!("unexpected character '{}'", c as char));
        }
        let letter = (c as char).to_ascii_uppercase();
        i += 1;
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        let num_start = i;
        let mut dot = false;
        while i < b.len() {
            if b[i].is_ascii_digit() {
                i += 1;
            } else if b[i] == b'.' && !dot {
                dot = true;
                i += 1;
            } else {
                break;
            }
        }
        if i == num_start {
            // Marlin `M3 I` / `M4 I` is a flag with no number.
            if letter == 'I' {
                words.push(Word {
                    letter,
                    value: f64::NAN,
                });
                continue;
            }
            return Err(format!("word {letter} is missing a number"));
        }
        let raw = &text[start..i];
        let value: f64 = raw.parse().map_err(|_| format!("bad number '{raw}'"))?;
        if !value.is_finite() {
            return Err(format!("word {letter} is not a finite number"));
        }
        words.push(Word { letter, value });
    }
    Ok(words)
}

fn coalesce(segs: &[Seg], field_w: f64, field_h: f64) -> (Vec<Seg>, u32) {
    let lsb = (field_w / 4096.0).hypot(field_h / 4096.0);
    let micro = 2.0 * lsb;
    let mut out: Vec<Seg> = Vec::new();
    let mut merged = 0u32;
    for seg in segs {
        if let Some(prev) = out.last_mut() {
            if can_merge(prev, seg, micro, lsb) {
                prev.x1 = seg.x1;
                prev.y1 = seg.y1;
                merged += 1;
                continue;
            }
        }
        out.push(clone_seg(seg));
    }
    (out, merged)
}

fn clone_seg(seg: &Seg) -> Seg {
    Seg {
        kind: seg.kind,
        x0: seg.x0,
        y0: seg.y0,
        x1: seg.x1,
        y1: seg.y1,
        feed_mm_s: seg.feed_mm_s,
        dwell_s: seg.dwell_s,
        power: seg.power,
        line: seg.line,
        secs: 0.0,
        speed_units: 0.0,
        raised_to_floor: false,
        lowered_to_ceiling: false,
    }
}

fn can_merge(a: &Seg, b: &Seg, micro: f64, lsb: f64) -> bool {
    let linear = |k: SegKind| matches!(k, SegKind::Line | SegKind::Rapid);
    if !linear(a.kind)
        || !linear(b.kind)
        || std::mem::discriminant(&a.kind) != std::mem::discriminant(&b.kind)
    {
        return false;
    }
    if (a.power - b.power).abs() > 1e-4 {
        return false;
    }
    if (a.feed_mm_s - b.feed_mm_s).abs() > 1e-3 * a.feed_mm_s.max(1.0) {
        return false;
    }
    if (a.x1 - b.x0).hypot(a.y1 - b.y0) > 1e-6 {
        return false;
    }
    let blen = (b.x1 - b.x0).hypot(b.y1 - b.y0);
    if blen > micro {
        return false;
    }
    let dx = b.x1 - a.x0;
    let dy = b.y1 - a.y0;
    let len = dx.hypot(dy);
    if len < 1e-9 {
        return true;
    }
    let dev = ((a.x1 - a.x0) * dy - (a.y1 - a.y0) * dx).abs() / len;
    if dev > lsb {
        return false;
    }
    let adx = a.x1 - a.x0;
    let ady = a.y1 - a.y0;
    let bdx = b.x1 - b.x0;
    let bdy = b.y1 - b.y0;
    adx * bdx + ady * bdy >= -1e-12
}

fn retime(seg: &mut Seg, input: &CompileInput<'_>) {
    let w = input.field_width_mm as f64;
    let h = input.field_height_mm as f64;
    match seg.kind {
        SegKind::Dwell => {
            seg.secs = seg.dwell_s;
            seg.speed_units = 0.0;
            seg.power = 0.0;
        }
        SegKind::Rapid => {
            let nlen = norm_len(seg.x0, seg.y0, seg.x1, seg.y1, w, h);
            let speed = BURN_SPEED_MAX as f64;
            seg.secs = if nlen < 1e-12 { 0.0 } else { nlen / speed };
            seg.speed_units = BURN_SPEED_MAX;
            seg.power = 0.0;
        }
        SegKind::Line | SegKind::Arc { .. } => {
            let mm = match seg.kind {
                SegKind::Arc { r, sweep, .. } => r * sweep.abs(),
                _ => (seg.x1 - seg.x0).hypot(seg.y1 - seg.y0),
            };
            let nlen = norm_len_of(seg, w, h);
            let raw = if mm < 1e-12 {
                0.0
            } else {
                seg.feed_mm_s / mm * nlen
            };
            // raw is units/s because nlen/mm * mm/s.
            let mut v = raw;
            if !v.is_finite() || v < BURN_SPEED_MIN as f64 {
                v = BURN_SPEED_MIN as f64;
                seg.raised_to_floor = true;
            } else if v > BURN_SPEED_MAX as f64 {
                v = BURN_SPEED_MAX as f64;
                seg.lowered_to_ceiling = true;
            }
            seg.speed_units = v as f32;
            seg.secs = if nlen < 1e-12 { 0.0 } else { nlen / v };
            // Blank cuts (S 0) still take time, but they are not "powered" for the floor count.
            if seg.power <= 0.0 {
                seg.raised_to_floor = false;
                seg.lowered_to_ceiling = false;
            }
        }
    }
}

fn norm_len(x0: f64, y0: f64, x1: f64, y1: f64, w: f64, h: f64) -> f64 {
    let dx = (x1 - x0) * 2.0 / w;
    let dy = (y1 - y0) * 2.0 / h;
    dx.hypot(dy)
}

fn norm_len_of(seg: &Seg, w: f64, h: f64) -> f64 {
    match seg.kind {
        SegKind::Arc {
            r,
            sweep,
            cx,
            cy,
            a0,
            ..
        } => {
            // Sample the arc's normalized length with a few chords. Enough for timing.
            let n = 16.max((sweep.abs() / 0.2).ceil() as i32) as usize;
            let mut len = 0.0;
            let mut prev = (seg.x0, seg.y0);
            for k in 1..=n {
                let u = k as f64 / n as f64;
                let a = a0 + sweep * u;
                let p = if k == n {
                    (seg.x1, seg.y1)
                } else {
                    (cx + r * a.cos(), cy + r * a.sin())
                };
                len += norm_len(prev.0, prev.1, p.0, p.1, w, h);
                prev = p;
            }
            len
        }
        _ => norm_len(seg.x0, seg.y0, seg.x1, seg.y1, w, h),
    }
}

fn to_norm(x_mm: f64, y_mm: f64, input: &CompileInput<'_>) -> (f32, f32) {
    let nx = (x_mm / input.field_width_mm as f64) * 2.0 - 1.0;
    let ny = (y_mm / input.field_height_mm as f64) * 2.0 - 1.0;
    (nx as f32, ny as f32)
}

fn in_work(x: f32, y: f32, keep: KeepIn) -> bool {
    const E: f32 = 1.5e-4;
    (-1.0 - E..=1.0 + E).contains(&x)
        && (-1.0 - E..=1.0 + E).contains(&y)
        && (keep.x_min - E..=keep.x_max + E).contains(&x)
        && (keep.y_min - E..=keep.y_max + E).contains(&y)
}

fn check_bounds(segs: &[Seg], input: &CompileInput<'_>, pre: &mut GcodePreflight) {
    if input.clip_to_bounds {
        return;
    }
    for seg in segs {
        if seg.power <= 0.0 || matches!(seg.kind, SegKind::Rapid | SegKind::Dwell) {
            continue;
        }
        if seg_outside(seg, input) {
            let (xa, xb, ya, yb) = keep_mm(input);
            push_diag(
                &mut pre.errors,
                seg.line,
                format!(
                    "powered move outside the field or keep-in (allowed about X {xa:.1}..{xb:.1} mm, Y {ya:.1}..{yb:.1} mm)"
                ),
            );
        }
    }
}

fn keep_mm(input: &CompileInput<'_>) -> (f64, f64, f64, f64) {
    let x0 = (input.keep_in.x_min as f64 + 1.0) * 0.5 * input.field_width_mm as f64;
    let x1 = (input.keep_in.x_max as f64 + 1.0) * 0.5 * input.field_width_mm as f64;
    let y0 = (input.keep_in.y_min as f64 + 1.0) * 0.5 * input.field_height_mm as f64;
    let y1 = (input.keep_in.y_max as f64 + 1.0) * 0.5 * input.field_height_mm as f64;
    (x0.min(x1), x0.max(x1), y0.min(y1), y0.max(y1))
}

fn seg_outside(seg: &Seg, input: &CompileInput<'_>) -> bool {
    for (x, y) in seg_extremes(seg) {
        let (nx, ny) = to_norm(x, y, input);
        if !in_work(nx, ny, input.keep_in) {
            return true;
        }
    }
    false
}

fn seg_extremes(seg: &Seg) -> Vec<(f64, f64)> {
    let mut pts = vec![(seg.x0, seg.y0), (seg.x1, seg.y1)];
    if let SegKind::Arc {
        cx,
        cy,
        r,
        a0,
        sweep,
    } = seg.kind
    {
        if sweep.abs() >= TAU - 1e-3 {
            for k in 0..4 {
                let a = k as f64 * std::f64::consts::FRAC_PI_2;
                pts.push((cx + r * a.cos(), cy + r * a.sin()));
            }
        } else {
            for k in 0..4 {
                let a = k as f64 * std::f64::consts::FRAC_PI_2;
                if angle_on_sweep(a0, sweep, a) {
                    pts.push((cx + r * a.cos(), cy + r * a.sin()));
                }
            }
        }
    }
    pts
}

fn angle_on_sweep(a0: f64, sweep: f64, ang: f64) -> bool {
    if sweep.abs() >= TAU - 1e-6 {
        return true;
    }
    if sweep >= 0.0 {
        (ang - a0).rem_euclid(TAU) <= sweep + 1e-8
    } else {
        -((a0 - ang).rem_euclid(TAU)) >= sweep - 1e-8
    }
}

fn check_keep_out(segs: &[Seg], input: &CompileInput<'_>, pre: &mut GcodePreflight) {
    if input.keep_out.is_empty() {
        return;
    }
    for seg in segs {
        if seg.power <= 0.0 {
            continue;
        }
        let extremes = seg_extremes(seg);
        let hit = extremes.iter().any(|(x, y)| {
            let (nx, ny) = to_norm(*x, *y, input);
            input.keep_out.iter().any(|m| m.contains(nx, ny))
        }) || extremes.windows(2).any(|w| {
            let (a, b) = (
                to_norm(w[0].0, w[0].1, input),
                to_norm(w[1].0, w[1].1, input),
            );
            input
                .keep_out
                .iter()
                .any(|m| m.segment_crosses_interior(a.0, a.1, b.0, b.1))
        });
        if hit {
            pre.keep_out_hits += 1;
            push_diag(
                &mut pre.warnings,
                seg.line,
                "keep-out mask will blank this powered move".into(),
            );
        }
    }
}

fn emit(
    segs: &[Seg],
    input: &CompileInput<'_>,
    pps: u32,
) -> (Vec<LaserPoint>, Option<NormBounds>, f64, u32) {
    let dt = 1.0 / pps.max(1) as f64;
    let mut points = Vec::new();
    let mut next_t = 0.0;
    let mut global = 0.0;
    let mut bounds: Option<NormBounds> = None;
    let mut clipped_mm = 0.0;
    let mut lit = 0u32;
    let mut prev_mm: Option<(f64, f64)> = None;

    for seg in segs {
        let end = global + seg.secs;
        if seg.secs <= 1e-12 {
            global = end;
            continue;
        }
        while next_t < end - 1e-12 {
            let u = ((next_t - global) / seg.secs).clamp(0.0, 1.0);
            let (mx, my) = point_at(seg, u);
            let (px, py, power, clipped) = place(seg, mx, my, input);
            if clipped {
                if let Some((px0, py0)) = prev_mm {
                    clipped_mm += (mx - px0).hypot(my - py0);
                }
            }
            prev_mm = Some((mx, my));
            push_point(
                &mut points,
                &mut bounds,
                px,
                py,
                power,
                input.blue_only,
                &mut lit,
            );
            next_t += dt;
        }
        global = end;
    }
    if let Some(seg) = segs.last() {
        let (mx, my) = point_at(seg, 1.0);
        let (px, py, power, _) = place(seg, mx, my, input);
        let need = points
            .last()
            .map(|p| (p.x - px).hypot(p.y - py) > 1e-5)
            .unwrap_or(true);
        if need {
            push_point(
                &mut points,
                &mut bounds,
                px,
                py,
                power,
                input.blue_only,
                &mut lit,
            );
        }
    }
    if points.is_empty() {
        points.push(LaserPoint::blanked(0.0, 0.0));
    }
    (points, bounds, clipped_mm, lit)
}

fn point_at(seg: &Seg, u: f64) -> (f64, f64) {
    if u >= 1.0 - 1e-12 {
        return (seg.x1, seg.y1);
    }
    match seg.kind {
        SegKind::Arc {
            cx,
            cy,
            r,
            a0,
            sweep,
        } => {
            let a = a0 + sweep * u;
            (cx + r * a.cos(), cy + r * a.sin())
        }
        SegKind::Dwell => (seg.x0, seg.y0),
        _ => {
            let x = seg.x0 + (seg.x1 - seg.x0) * u;
            let y = seg.y0 + (seg.y1 - seg.y0) * u;
            (x, y)
        }
    }
}

/// Returns normalized position, the power to paint (0 when blank or clipped),
/// and whether this sample was clipped off a powered move.
fn place(seg: &Seg, mx: f64, my: f64, input: &CompileInput<'_>) -> (f32, f32, f32, bool) {
    let (nx, ny) = to_norm(mx, my, input);
    let blank_move = seg.power <= 0.0 || matches!(seg.kind, SegKind::Rapid | SegKind::Dwell);
    if blank_move {
        return (nx.clamp(-1.0, 1.0), ny.clamp(-1.0, 1.0), 0.0, false);
    }
    if in_work(nx, ny, input.keep_in) {
        return (nx, ny, seg.power, false);
    }
    if input.clip_to_bounds {
        let x = nx
            .clamp(-1.0, 1.0)
            .clamp(input.keep_in.x_min, input.keep_in.x_max);
        let y = ny
            .clamp(-1.0, 1.0)
            .clamp(input.keep_in.y_min, input.keep_in.y_max);
        return (x, y, 0.0, true);
    }
    (nx.clamp(-1.0, 1.0), ny.clamp(-1.0, 1.0), 0.0, true)
}

fn push_point(
    points: &mut Vec<LaserPoint>,
    bounds: &mut Option<NormBounds>,
    x: f32,
    y: f32,
    power: f32,
    blue_only: bool,
    lit_count: &mut u32,
) {
    let inten = (power.clamp(0.0, 1.0) * 65535.0).round() as u16;
    let p = if inten == 0 {
        LaserPoint::blanked(x, y)
    } else {
        *lit_count += 1;
        if blue_only {
            LaserPoint::new(x, y, 0, 0, 65535, inten)
        } else {
            LaserPoint::new(x, y, 65535, 65535, 65535, inten)
        }
    };
    points.push(p);
    grow_bounds(bounds, x, y);
}

fn grow_bounds(bounds: &mut Option<NormBounds>, x: f32, y: f32) {
    match bounds {
        Some(b) => {
            b.x_min = b.x_min.min(x);
            b.x_max = b.x_max.max(x);
            b.y_min = b.y_min.min(y);
            b.y_max = b.y_max.max(y);
        }
        None => {
            *bounds = Some(NormBounds {
                x_min: x,
                x_max: x,
                y_min: y,
                y_max: y,
            });
        }
    }
}

/// Recolor an already compiled pass for the burn spectrum. Intensity is unchanged,
/// so the dimmer ceiling still applies in `SafetyFilter`.
pub fn recolor(points: &[LaserPoint], blue_only: bool) -> Vec<LaserPoint> {
    points
        .iter()
        .map(|p| {
            if p.intensity == 0 || (p.r == 0 && p.g == 0 && p.b == 0) {
                LaserPoint::blanked(p.x, p.y)
            } else if blue_only {
                LaserPoint::new(p.x, p.y, 0, 0, 65535, p.intensity)
            } else {
                LaserPoint::new(p.x, p.y, 65535, 65535, 65535, p.intensity)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{OutputState, SafetyConfig, SafetyFilter, SharedSafety};

    fn run(src: &str) -> GcodeResult {
        run_with(src, GcodeDialect::Grbl11, 1000.0, false)
    }

    fn run_with(src: &str, dialect: GcodeDialect, s_max: f32, clip: bool) -> GcodeResult {
        compile(&CompileInput {
            source: src,
            dialect,
            s_max,
            field_width_mm: 100.0,
            field_height_mm: 100.0,
            clip_to_bounds: clip,
            keep_in: KeepIn::full_field(),
            keep_out: &[],
            show_pps: 25_000,
            blue_only: true,
            dimmer: 0.10,
        })
    }

    fn msgs(diags: &[GcodeDiag]) -> String {
        diags
            .iter()
            .map(|d| format!("L{} {}", d.line, d.message))
            .collect::<Vec<_>>()
            .join(" | ")
    }

    fn has(diags: &[GcodeDiag], needle: &str) -> bool {
        diags.iter().any(|d| d.message.contains(needle))
    }

    #[test]
    fn grbl_keeps_modal_s_across_g0_and_marlin_clears_it() {
        let src = "G21\nG90\nM3 S500\nG0 X30 Y50\nG1 X50 Y50 F600\n";
        let grbl = run(src);
        assert!(grbl.preflight.ok, "{}", msgs(&grbl.preflight.errors));
        assert!(
            grbl.preflight.lit_count > 0,
            "GRBL G1 should re-power at the modal S"
        );
        let lit = grbl.points.iter().find(|p| p.intensity > 0).unwrap();
        assert!(
            (lit.intensity as i32 - 32768).abs() < 2,
            "S 500 / 1000 => half scale, got {}",
            lit.intensity
        );
        assert!(
            grbl.points.iter().any(|p| p.intensity == 0),
            "G0 travel is blank"
        );

        let marlin = run_with(src, GcodeDialect::MarlinInline, 1000.0, false);
        assert!(marlin.preflight.ok, "{}", msgs(&marlin.preflight.errors));
        assert_eq!(
            marlin.preflight.lit_count, 0,
            "Marlin G0 clears S, so the next G1 stays dark"
        );
    }

    #[test]
    fn s_above_s_max_is_a_load_error_and_is_not_clamped() {
        let over = run("M3 S1001\nG1 X40 Y50 F600\n");
        assert!(!over.preflight.ok);
        assert!(
            has(&over.preflight.errors, "above S max"),
            "{}",
            msgs(&over.preflight.errors)
        );
        assert_eq!(over.preflight.lit_count, 0);
        assert!(over.points.is_empty());

        let at_max = run("M3 S1000\nG1 X40 Y50 F600\n");
        assert!(at_max.preflight.ok, "{}", msgs(&at_max.preflight.errors));
        assert!(at_max.preflight.power_ceiling > 0.99);
    }

    #[test]
    fn m3_without_s_is_power_zero_and_m4_i_is_rejected() {
        let bare = run("M3\nG1 X40 Y50 F600\n");
        assert!(bare.preflight.ok, "{}", msgs(&bare.preflight.errors));
        assert!(
            has(&bare.preflight.warnings, "M3 without S"),
            "{}",
            msgs(&bare.preflight.warnings)
        );
        assert_eq!(bare.preflight.lit_count, 0);

        let m4i = run("M4 I S100\nG1 X40 Y50 F600\n");
        assert!(!m4i.preflight.ok);
        assert!(
            has(&m4i.preflight.errors, "M4 I"),
            "{}",
            msgs(&m4i.preflight.errors)
        );
    }

    #[test]
    fn lasergrbl_shorthand_and_compact_words() {
        let src = "G21\nG90\nM4\nF200\nG1Y50\nX60\nS0\nG1X70S255\n";
        let job = run_with(src, GcodeDialect::Grbl11, 255.0, false);
        assert!(job.preflight.ok, "{}", msgs(&job.preflight.errors));
        assert!(
            job.preflight.lit_count > 0,
            "S255 on the compact G1 must cut"
        );
        assert!(
            has(&job.preflight.warnings, "M4 without S"),
            "{}",
            msgs(&job.preflight.warnings)
        );
        let end = nx(70.0);
        assert!(
            job.points
                .iter()
                .any(|p| p.intensity > 60000 && (p.x - end).abs() < 0.02),
            "the S255 move should reach X70"
        );
    }

    #[test]
    fn arcs_accept_ij_and_r_and_reject_a_short_radius() {
        let ij = run("G21\nG90\nM3 S200\nG0 X60 Y50\nG3 X50 Y60 I-10 J0 F600\n");
        assert!(ij.preflight.ok, "{}", msgs(&ij.preflight.errors));
        assert_eq!(ij.preflight.arc_count, 1);
        let end = ij.points.iter().rfind(|p| p.intensity > 0).unwrap();
        assert!((end.x - nx(50.0)).abs() < 0.01, "end x {}", end.x);
        assert!((end.y - ny(60.0)).abs() < 0.01, "end y {}", end.y);

        let r = run("G21\nG90\nM3 S200\nG0 X60 Y50\nG3 X50 Y60 R10 F600\n");
        assert!(r.preflight.ok, "{}", msgs(&r.preflight.errors));
        let end = r.points.iter().rfind(|p| p.intensity > 0).unwrap();
        assert!((end.x - nx(50.0)).abs() < 0.02 && (end.y - ny(60.0)).abs() < 0.02);

        let bad = run("G21\nG90\nM3 S200\nG0 X60 Y50\nG3 X50 Y60 R1 F600\n");
        assert!(!bad.preflight.ok);
        assert!(
            has(&bad.preflight.errors, "radius"),
            "{}",
            msgs(&bad.preflight.errors)
        );
    }

    #[test]
    fn inches_relative_moves_and_g92_offsets() {
        let inch = run("G20\nG90\nM3 S100\nG1 X1 Y0 F60\n");
        assert!(inch.preflight.ok, "{}", msgs(&inch.preflight.errors));
        let end = inch.points.last().unwrap();
        assert!(
            (end.x - nx(25.4)).abs() < 0.01,
            "1 inch is 25.4 mm, x {}",
            end.x
        );

        let rel = run("G21\nG90\nG0 X40 Y50\nG91\nM3 S100\nG1 X10 Y0 F600\nG1 X10 Y0\n");
        assert!(rel.preflight.ok, "{}", msgs(&rel.preflight.errors));
        let end = rel.points.iter().rfind(|p| p.intensity > 0).unwrap();
        assert!(
            (end.x - nx(60.0)).abs() < 0.01,
            "two relative +10 mm steps, x {}",
            end.x
        );

        let shifted = run("G21\nG90\nG0 X40 Y50\nG92 X0 Y0\nM3 S100\nG1 X10 F600\n");
        assert!(shifted.preflight.ok, "{}", msgs(&shifted.preflight.errors));
        assert!(shifted.preflight.offsets.iter().any(|o| o.command == "G92"));
        let end = shifted.points.iter().rfind(|p| p.intensity > 0).unwrap();
        assert!(
            (end.x - nx(50.0)).abs() < 0.01,
            "G92 makes work X10 land at machine 50, x {}",
            end.x
        );
    }

    #[test]
    fn g4_is_a_forced_blank_and_z_rules() {
        let dwell = run("G21\nG90\nM3 S200\nG1 X40 Y50 F600\nG4 P0.05\nG1 X55 Y50\n");
        assert!(dwell.preflight.ok, "{}", msgs(&dwell.preflight.errors));
        assert!(
            has(&dwell.preflight.warnings, "G4 forced blank"),
            "{}",
            msgs(&dwell.preflight.warnings)
        );
        assert!(dwell.preflight.dwell_count >= 1);
        assert!(dwell.points.iter().any(|p| p.intensity == 0));
        assert!(dwell.preflight.duration_secs > 0.05);

        let z_lit = run("M3 S100\nG1 X40 Y50 Z5 F600\n");
        assert!(!z_lit.preflight.ok);
        assert!(
            has(&z_lit.preflight.errors, "Z changes during a powered move"),
            "{}",
            msgs(&z_lit.preflight.errors)
        );

        let z_const = run("G21\nG90\nM3 S100\nG1 X40 Y50 Z0 F600\n");
        assert!(z_const.preflight.ok, "{}", msgs(&z_const.preflight.errors));
        assert!(
            has(&z_const.preflight.warnings, "Z is constant"),
            "{}",
            msgs(&z_const.preflight.warnings)
        );
        assert!(z_const.preflight.lit_count > 0);
    }

    #[test]
    fn powered_moves_outside_the_field_error_unless_clipped() {
        let src = "G21\nG90\nM3 S200\nG1 X150 Y50 F600\n";
        let rejected = run(src);
        assert!(!rejected.preflight.ok);
        assert!(
            has(&rejected.preflight.errors, "outside"),
            "{}",
            msgs(&rejected.preflight.errors)
        );
        assert!(rejected.points.is_empty());

        let clipped = run_with(src, GcodeDialect::Grbl11, 1000.0, true);
        assert!(clipped.preflight.ok, "{}", msgs(&clipped.preflight.errors));
        assert!(
            clipped.preflight.clipped_mm > 1.0,
            "clipped {}",
            clipped.preflight.clipped_mm
        );
        assert!(
            clipped.preflight.lit_count > 0,
            "the in-field part stays lit"
        );
        assert!(clipped
            .points
            .iter()
            .all(|p| p.x <= 1.0 + 1e-3 && p.x >= -1.0 - 1e-3));
    }

    #[test]
    fn fractional_time_grid_does_not_restart_on_each_segment() {
        // Two legs of 0.1553 mm at 10 mm/s (F600). 0.01553 s is not an integer
        // sample count at the burn rate, so per-segment rounding would shift leg 2.
        let src = "G21\nG90\nM3 S500\nF600\nG1 X0.1553 Y0\nG1 X0.1553 Y0.1553\n";
        let job = run(src);
        assert!(job.preflight.ok, "{}", msgs(&job.preflight.errors));
        let pps = job.sample_pps as f64;
        let leg = 0.01553_f64;
        let speed = 10.0_f64;
        for (i, p) in job.points.iter().enumerate() {
            if i + 1 == job.points.len() {
                break;
            }
            let t = i as f64 / pps;
            let (mx, my) = if t < leg {
                (speed * t, 0.0)
            } else {
                (0.1553, speed * (t - leg))
            };
            let expect_x = nx(mx);
            let expect_y = ny(my);
            assert!(
                (p.x - expect_x).abs() < 0.002 && (p.y - expect_y).abs() < 0.002,
                "point {i} at t {t:.5} is ({}, {}), expected ({expect_x}, {expect_y})",
                p.x,
                p.y
            );
        }
    }

    #[test]
    fn micro_collinear_segments_coalesce() {
        let mut src = String::from("G21\nG90\nG0 X40 Y50\nM3 S100\nF600\n");
        for i in 1..=80 {
            let x = 40.0 + i as f64 * 0.01;
            src.push_str(&format!("G1 X{x:.2} Y50\n"));
        }
        let job = run(&src);
        assert!(job.preflight.ok, "{}", msgs(&job.preflight.errors));
        assert_eq!(
            job.preflight.linear_count, 1,
            "80 sub-LSB steps should be one line"
        );
        assert!(
            job.preflight.coalesced >= 70,
            "coalesced {}",
            job.preflight.coalesced
        );
    }

    #[test]
    fn dimmer_ceiling_is_applied_by_the_safety_filter() {
        let job = run("G21\nG90\nM3 S1000\nG1 X60 Y50 F600\n");
        assert!(job.preflight.ok, "{}", msgs(&job.preflight.errors));
        assert!(job.points.iter().any(|p| p.intensity == 65535));
        assert!((job.preflight.effective_power - 0.10).abs() < 1e-3);

        let cfg = SafetyConfig {
            dwell_guard_enabled: false,
            x_min: -1.0,
            x_max: 1.0,
            y_min: -1.0,
            y_max: 1.0,
            ..SafetyConfig::default()
        };
        let shared = SharedSafety::new(cfg);
        shared.set_output_state(OutputState::LaserOn);
        let mut pts = job.points.as_ref().clone();
        SafetyFilter::new(shared).apply(&mut pts, job.sample_pps);
        let ceiling = (65535.0_f32 * 0.10).round() as i32;
        let mut saw_lit = false;
        for p in &pts {
            if p.intensity > 0 {
                saw_lit = true;
                assert!(
                    (p.intensity as i32) <= ceiling + 1,
                    "dimmer let a point through at {}",
                    p.intensity
                );
            }
        }
        assert!(
            saw_lit,
            "the filter should keep the cut lit under the dimmer"
        );
    }

    #[test]
    fn realistic_exports_compile() {
        let lightburn = run(include_str!("../tests/fixtures/gcode/lightburn_vector.nc"));
        assert!(
            lightburn.preflight.ok,
            "{}",
            msgs(&lightburn.preflight.errors)
        );
        assert!(lightburn.preflight.arc_count >= 1);
        assert!(lightburn.preflight.lit_count > 0);
        assert!(lightburn.preflight.ignored.iter().any(|s| s == "G54"));

        let grbl = run(include_str!(
            "../tests/fixtures/gcode/lasergrbl_shorthand.gcode"
        ));
        assert!(grbl.preflight.ok, "{}", msgs(&grbl.preflight.errors));
        assert!(grbl.preflight.lit_count > 0, "shorthand cuts must light");

        let fusion = run(include_str!("../tests/fixtures/gcode/fusion360_m4_g0.nc"));
        assert!(fusion.preflight.ok, "{}", msgs(&fusion.preflight.errors));
        assert!(fusion.preflight.lit_count > 0);
        // Travel from the origin toward the first cut is a blank G0, even under M4.
        assert!(
            fusion.points.iter().take(20).all(|p| p.intensity == 0),
            "the opening G0 must not burn"
        );
        assert!(
            fusion
                .points
                .iter()
                .any(|p| p.intensity > 0 && (p.x - nx(40.0)).abs() < 0.05),
            "the G1 after that G0 re-powers at the modal S"
        );
    }

    fn nx(mm: f64) -> f32 {
        (mm / 100.0 * 2.0 - 1.0) as f32
    }
    fn ny(mm: f64) -> f32 {
        nx(mm)
    }
}
