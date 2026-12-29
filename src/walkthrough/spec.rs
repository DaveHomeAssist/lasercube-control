//! Walkthrough step files: format, template expansion and safety validation.
//!
//! A walkthrough is a JSON file of steps. Loading it expands parameters and
//! `for_each` blocks, keeps only the steps that apply to the chosen run mode,
//! and then validates the result against rules the file cannot loosen:
//! keys may only go ON in a LIVE run, the first LASER ON is at most 10%, no
//! brightness above the hard ceiling, and the run ends with `finish_pass`.

use serde::Deserialize;
use serde_json::{Map, Value};
use std::collections::BTreeMap;

/// First LASER ON of any walkthrough may not exceed this brightness cap.
pub const HARD_FIRST_CAP_MAX: f64 = 0.10;
/// No walkthrough may set a brightness cap above this...
pub const HARD_CAP_MAX: f64 = 0.50;
/// ...unless the file raises `limits.cap_max` to at most this and the run passes
/// `--allow-full-power` (Dave approved all levels for live tests on 2026-12-17).
pub const FULL_POWER_CAP_MAX: f64 = 1.0;
/// Known SFX cue keys (the WAV map lives in `tools/walkthrough/ask.ps1`).
pub const CUES: &[&str] = &[
    "none",
    "riser_wobble",
    "halftime_groove",
    "bass_cannon",
    "airhorn_sub",
    "arming_riser",
    "pass_chord",
    "pass_chime",
    "vinyl_brake",
    "reactor_down",
    "first_light_drop",
];

/// How this run is being made. Every field is known before the first step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunMode {
    /// LIVE: keys may go ON and real laser light is possible.
    pub live: bool,
    /// Server runs with `--allow-usb` (real cube). Otherwise simulator only.
    pub hardware: bool,
    /// Every prompt answered automatically (dry runs only).
    pub auto: bool,
    /// `--allow-full-power`: a file may set `limits.cap_max` above 50% (up to 100%).
    pub full_power: bool,
}

impl RunMode {
    fn has(&self, tag: &str) -> Result<bool, String> {
        Ok(match tag {
            "live" => self.live,
            "dry" => !self.live,
            "hardware" => self.hardware,
            "sim" => !self.hardware,
            "auto" => self.auto,
            "manual" => !self.auto,
            other => return Err(format!("unknown mode tag '{other}' (use live, dry, hardware, sim, auto, manual)")),
        })
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Keys {
    Off,
    On,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Estop {
    Pressed,
    Released,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Cable {
    Plugged,
    Unplugged,
}

/// What the operator's hands have done to the unit: keys, E-stop, USB cable.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Physical {
    pub keys: Keys,
    pub estop: Estop,
    #[serde(default = "plugged")]
    pub usb: Cable,
}

fn plugged() -> Cable {
    Cable::Plugged
}

impl Physical {
    pub const SAFE: Physical = Physical { keys: Keys::Off, estop: Estop::Pressed, usb: Cable::Plugged };

    pub fn apply(self, change: &PhysicalChange) -> Physical {
        Physical {
            keys: change.keys.unwrap_or(self.keys),
            estop: change.estop.unwrap_or(self.estop),
            usb: change.usb.unwrap_or(self.usb),
        }
    }

    /// Keys ON with the E-stop released: the only state where light can leave the unit.
    pub fn can_emit(&self) -> bool {
        self.keys == Keys::On && self.estop == Estop::Released
    }
}

/// A change the operator is asked to make in one step.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct PhysicalChange {
    pub keys: Option<Keys>,
    pub estop: Option<Estop>,
    pub usb: Option<Cable>,
}

/// Conditions checked against `GET /api/state`. Every given field must match.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Cond {
    /// `disarmed`, `armed` or `laser_on`.
    pub output_state: Option<String>,
    /// Checked only when the server runs with `--allow-usb`; the simulator has no USB.
    pub usb_connected: Option<bool>,
    pub brightness_cap: Option<f64>,
}

fn default_cue() -> String {
    "pass_chime".into()
}
fn one() -> usize {
    1
}
fn yes() -> bool {
    true
}
fn empty_obj() -> Value {
    Value::Object(Map::new())
}
fn watchdog_wait() -> u64 {
    4000
}
fn cam_wait() -> u64 {
    8000
}
fn blackout_within() -> u64 {
    200
}
fn source_state() -> String {
    "state".into()
}
fn api_wait() -> u64 {
    2000
}
fn osc_settle() -> u64 {
    300
}

/// One concrete operation, after templates and `for_each` are expanded.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Op {
    /// A Yes/No pop-up. No, or no answer in time, blacks out and ends the run.
    Ask {
        text: String,
        /// Why the run stops if the answer is No (goes in the log and the final pop-up).
        stop: String,
        #[serde(default = "default_cue")]
        cue: String,
        /// Text shown instead in a DRY RUN (for steps that ask about light).
        dry_text: Option<String>,
        /// What the operator changes in this step (applied once they answer Yes).
        set_physical: Option<PhysicalChange>,
    },
    /// An OK-only pop-up.
    Tell {
        text: String,
        #[serde(default = "default_cue")]
        cue: String,
        dry_text: Option<String>,
    },
    /// Start `lasercube-control serve` (with `--allow-usb` only in hardware mode).
    StartServer {},
    StopServer {},
    /// Check the cube state, polling for up to `wait_ms` before failing.
    Expect {
        what: String,
        state: Cond,
        #[serde(default)]
        wait_ms: u64,
    },
    /// Check the server log holds `pattern` at least `min_count` times.
    ExpectLog {
        what: String,
        pattern: String,
        #[serde(default = "one")]
        min_count: usize,
    },
    /// Change safety config fields (read back and verified).
    SetSafety { changes: Map<String, Value> },
    SaveSafety { name: String },
    RestoreSafety { from: String, keys: Vec<String> },
    /// Log a value from `/api/state`, e.g. `telemetry.zone_clipped_points`.
    Record { path: String },
    /// Test Grid cue, set the cap, ARM -> LASER ON, and verify it took.
    LaserOn {
        cap: f64,
        #[serde(default = "one")]
        cue_id: usize,
        /// Use the brightness `find_light` settled on instead of `cap` (`cap` is the
        /// fallback if no find_light ran). Never above the file's cap limit.
        #[serde(default)]
        use_found: bool,
    },
    /// ARM -> LASER ON without expecting success (used to prove a refusal).
    TryLaserOn {},
    /// With the laser already ON: ask "do you see ANY light?" at each brightness in
    /// `ladder` (ascending). YES settles the brightness and moves on. "I DON'T SEE
    /// ANYTHING" raises the software cap to the next rung and asks again. NO, a
    /// timeout, or no light at the last rung blacks out and stops. `{cap%}` in the
    /// texts is the current rung.
    FindLight {
        ladder: Vec<f64>,
        text: String,
        stop: String,
        #[serde(default = "default_cue")]
        cue: String,
        dry_text: Option<String>,
    },
    Blackout {
        why: String,
        #[serde(default = "yes")]
        sfx: bool,
    },
    Post {
        path: String,
        #[serde(default = "empty_obj")]
        body: Value,
    },
    /// Wait while keeping the UI heartbeat alive.
    Wait { ms: u64 },
    /// Stop heartbeats and measure how long the watchdog takes to disarm. With
    /// `spec_ms`, the trip time is taken from the engine's own "Watchdog timeout"
    /// event, measured from the last heartbeat this runner sent, and the run fails
    /// if it is over `spec_ms`.
    WatchdogTest {
        #[serde(default = "default_cue")]
        cue: String,
        #[serde(default = "watchdog_wait")]
        max_wait_ms: u64,
        #[serde(default)]
        spec_ms: Option<u64>,
    },
    /// Black out through `via` (`api` or `osc`) and time how long `/api/live` takes
    /// to show output off and no lit samples. Fails the run if over `within_ms`.
    BlackoutCheck {
        via: String,
        #[serde(default = "blackout_within")]
        within_ms: u64,
    },
    /// Poll `/api/<source>` (`state` or `live`) until every `equals` path has that
    /// value and every `contains` path holds that text, within `within_ms`.
    ExpectApi {
        what: String,
        #[serde(default = "source_state")]
        source: String,
        #[serde(default)]
        equals: Map<String, Value>,
        #[serde(default)]
        contains: Map<String, Value>,
        #[serde(default = "api_wait")]
        within_ms: u64,
    },
    Sfx { cue: String },
    /// Save one webcam frame to the evidence folder (frames/NN-name). Never blocks or fails the run.
    Capture { name: String },
    Log { msg: String },
    /// Name the current stage (shown in every header until the next stage).
    Stage { name: String },
    /// Open a live view for the operator: the webcam stream page if the stream runs,
    /// else the Windows Camera app (closed again before the next `camera_check`).
    CameraPreview {},
    /// Run `camera-check.ps1`: find the webcam, save one frame into the evidence
    /// folder, and fail the run unless it reports PASS.
    CameraCheck {
        what: String,
        /// Substring of the camera name (default: first camera found).
        #[serde(default)]
        device: Option<String>,
        /// Manual exposure for this frame, in ms (keeps laser dots from blowing out).
        #[serde(default)]
        exposure_ms: Option<f64>,
        /// Fail unless the frame is at least this wide, in pixels.
        #[serde(default)]
        min_width: u32,
    },
    /// "Good time?" gate for a batch of hands-on steps (one pop-up for the lot, no
    /// answer timeout). The runner blacks out first if the software is not DISARMED.
    /// On Windows pop-ups it uses `tools/nick-pc/nick-gate.ps1` (Yes now / Snooze, then
    /// Done / Not now); elsewhere one Yes/No prompt lists the steps.
    Gate {
        steps: Vec<String>,
        stop: String,
        #[serde(default = "default_cue")]
        cue: String,
        /// Steps shown instead in a DRY RUN.
        dry_steps: Option<Vec<String>>,
        set_physical: Option<PhysicalChange>,
    },
    /// Pass check from the webcam: the `cam` verdict in `/api/live` (server started
    /// with `--camwatch-log`) must be fresh and LIGHT (`light: true`) or DARK within
    /// `wait_ms`. With no camera feed it is skipped in a DRY RUN and fails a LIVE run
    /// unless `--no-cam` was given.
    ExpectCam {
        what: String,
        light: bool,
        #[serde(default = "cam_wait")]
        wait_ms: u64,
    },
    /// Re-latch probe after a trigger: LASER ON at `cap` (cue `cue_id`) and read the camera.
    /// LIGHT: the trigger did not re-latch the cube. DARK: it did; the runner blacks out,
    /// runs a gate with `rearm_steps` (GREEN button), turns LASER ON again and needs LIGHT.
    /// Every result goes in `relatch.txt` in the evidence folder.
    RelatchCheck {
        trigger: String,
        cap: f64,
        #[serde(default = "one")]
        cue_id: usize,
        rearm_steps: Vec<String>,
        #[serde(default = "cam_wait")]
        wait_ms: u64,
    },
    /// Camera check at a stage change while light is expected. LIGHT: carry on. DARK:
    /// the cube latched off unexpectedly, so the runner logs it in `relatch.txt`, blacks
    /// out, shows the `rearm_steps` gate (GREEN button) at once, turns LASER ON at `cap`
    /// (cue `cue_id`) and needs LIGHT.
    EnsureLight {
        what: String,
        cap: f64,
        #[serde(default = "one")]
        cue_id: usize,
        rearm_steps: Vec<String>,
        #[serde(default = "cam_wait")]
        wait_ms: u64,
    },
    /// Send one OSC message to this run's server (UDP on its --osc-port).
    /// Args: numbers with a fraction are floats, whole numbers ints, strings strings.
    /// `settle_ms` (default 300) waits after sending; 0 sends the next step at once
    /// (a burst).
    Osc {
        address: String,
        #[serde(default)]
        args: Vec<Value>,
        #[serde(default = "osc_settle")]
        settle_ms: u64,
    },
    /// Import every clip file in the run's `--clips` folder into this run's own library,
    /// in name order. Only while DISARMED: reading a large clip can hold up heartbeats.
    ImportClips {},
    /// Fire each clip `import_clips` read on pad `pad` for `hold_ms`, with a camera
    /// reading and a frame for each. The brightness and the output state do not change.
    PlayClips { pad: usize, hold_ms: u64 },
    /// Put the library item called `name` (for example one an earlier
    /// `/api/motion` bake saved) on pad `pad`. It plays at the next fire.
    PutOnPad { name: String, pad: usize },
    /// End of a passed run: blackout, disconnect, stop server, final pop-up.
    FinishPass { text: String },
}

impl Op {
    fn default_est_sec(&self) -> f64 {
        match self {
            Op::Ask { .. } => 20.0,
            Op::Gate { steps, .. } => 30.0 + 15.0 * steps.len() as f64,
            Op::ExpectCam { .. } => 3.0,
            Op::RelatchCheck { .. } => 6.0,
            Op::EnsureLight { .. } => 3.0,
            Op::FindLight { .. } => 20.0,
            Op::Tell { .. } => 10.0,
            Op::StartServer {} => 4.0,
            Op::LaserOn { .. } | Op::TryLaserOn {} => 2.0,
            Op::Expect { wait_ms, .. } => *wait_ms as f64 / 1000.0,
            Op::Wait { ms } => *ms as f64 / 1000.0,
            Op::WatchdogTest { .. } => 3.0,
            Op::BlackoutCheck { .. } => 1.0,
            Op::ExpectApi { within_ms, .. } => *within_ms as f64 / 2000.0,
            Op::CameraPreview {} => 3.0,
            // Nobody knows how many clips the folder holds: count four.
            Op::PlayClips { hold_ms, .. } => *hold_ms as f64 / 250.0,
            Op::CameraCheck { .. } => 6.0,
            Op::FinishPass { .. } => 15.0,
            _ => 0.0,
        }
    }

    pub fn is_prompt(&self) -> bool {
        matches!(self, Op::Ask { .. } | Op::Tell { .. } | Op::FindLight { .. } | Op::Gate { .. } | Op::RelatchCheck { .. } | Op::EnsureLight { .. })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub op: Op,
    pub est_sec: f64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    #[serde(default = "first_cap")]
    pub first_cap_max: f64,
    #[serde(default = "cap_max")]
    pub cap_max: f64,
}

fn first_cap() -> f64 {
    HARD_FIRST_CAP_MAX
}
fn cap_max() -> f64 {
    HARD_CAP_MAX
}

impl Default for Limits {
    fn default() -> Self {
        Limits { first_cap_max: HARD_FIRST_CAP_MAX, cap_max: HARD_CAP_MAX }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    name: String,
    title: String,
    #[serde(default)]
    description: String,
    #[serde(default)]
    operator: Option<String>,
    /// Only walkthroughs that set this may be run with `--live`.
    #[serde(default)]
    allows_live: bool,
    /// `false` for walkthroughs that never touch the laser (e.g. the webcam check):
    /// `start_server` is refused and the closing pop-up says no laser was used.
    #[serde(default = "yes")]
    uses_laser: bool,
    #[serde(default)]
    limits: Limits,
    #[serde(default)]
    params: BTreeMap<String, Value>,
    steps: Vec<Value>,
}

/// A walkthrough ready to run in one mode.
#[derive(Clone, Debug)]
pub struct Walkthrough {
    pub name: String,
    pub title: String,
    pub description: String,
    pub operator: String,
    pub allows_live: bool,
    pub uses_laser: bool,
    pub params: BTreeMap<String, Value>,
    pub steps: Vec<Step>,
}

impl Walkthrough {
    pub fn prompt_count(&self) -> usize {
        // A find_light step can ask once per rung: count the worst case.
        self.steps
            .iter()
            .map(|s| match &s.op {
                Op::FindLight { ladder, .. } => ladder.len(),
                // Only shown if the camera sees the cube go dark: not counted up front.
                Op::RelatchCheck { .. } | Op::EnsureLight { .. } => 0,
                op if op.is_prompt() => 1,
                _ => 0,
            })
            .sum()
    }

    pub fn est_total_sec(&self) -> f64 {
        self.steps.iter().map(|s| s.est_sec).sum()
    }
}

/// Parse a `--set name=value[,value...]` override. Numbers stay numbers.
pub fn parse_override(s: &str) -> Result<(String, Value), String> {
    let (k, v) = s.split_once('=').ok_or_else(|| format!("--set expects name=value, got '{s}'"))?;
    let parse_one = |x: &str| -> Value {
        let x = x.trim();
        if let Ok(n) = x.parse::<i64>() {
            return Value::Number(n.into()); // whole numbers stay integers (e.g. wait ms)
        }
        x.parse::<f64>()
            .ok()
            .and_then(serde_json::Number::from_f64)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(x.to_string()))
    };
    let val = if v.contains(',') {
        Value::Array(v.split(',').map(parse_one).collect())
    } else {
        parse_one(v)
    };
    Ok((k.trim().to_string(), val))
}

/// Load, expand and validate a walkthrough for one run mode.
pub fn load(text: &str, overrides: &[(String, Value)], mode: RunMode) -> Result<Walkthrough, String> {
    let raw: RawFile = serde_json::from_str(text).map_err(|e| format!("walkthrough file: {e}"))?;
    let mut params = raw.params.clone();
    for (k, v) in overrides {
        if !params.contains_key(k) {
            return Err(format!("--set {k}: the walkthrough has no parameter '{k}'"));
        }
        params.insert(k.clone(), v.clone());
    }
    if raw.limits.cap_max > HARD_CAP_MAX + 1e-9 && raw.limits.cap_max <= FULL_POWER_CAP_MAX + 1e-9 && !mode.full_power {
        return Err(format!(
            "this walkthrough goes up to {:.0}% brightness; run it with --allow-full-power (without it the cap limit is {:.0}%)",
            raw.limits.cap_max * 100.0,
            HARD_CAP_MAX * 100.0
        ));
    }
    let cap_ceiling = if mode.full_power { FULL_POWER_CAP_MAX } else { HARD_CAP_MAX };
    if raw.limits.first_cap_max > HARD_FIRST_CAP_MAX + 1e-9 || raw.limits.cap_max > cap_ceiling + 1e-9 {
        return Err(format!(
            "limits may not exceed the runner's hard limits (first LASER ON <= {:.0}%, cap <= {:.0}%)",
            HARD_FIRST_CAP_MAX * 100.0,
            HARD_CAP_MAX * 100.0
        ));
    }
    if !raw.uses_laser && raw.allows_live {
        return Err("a walkthrough with \"uses_laser\": false cannot allow --live".into());
    }
    if mode.live && !raw.allows_live {
        return Err(format!("'{}' is a keys-OFF walkthrough and cannot be run with --live", raw.name));
    }
    if mode.live && !mode.hardware {
        return Err("--live needs --hardware (a LIVE run without the real cube makes no sense)".into());
    }
    if mode.live && mode.auto {
        return Err("--auto-confirm is for dry runs only, never with --live".into());
    }

    let mut flat = Vec::new();
    expand(&raw.steps, &params, &BTreeMap::new(), mode, &mut flat)?;

    let wt = Walkthrough {
        name: raw.name,
        title: raw.title,
        description: raw.description,
        operator: raw.operator.unwrap_or_else(|| "the operator".into()),
        allows_live: raw.allows_live,
        uses_laser: raw.uses_laser,
        params,
        steps: flat,
    };
    validate(&wt, &raw.limits, mode)?;
    Ok(wt)
}

fn expand(
    steps: &[Value],
    params: &BTreeMap<String, Value>,
    locals: &BTreeMap<String, Value>,
    mode: RunMode,
    out: &mut Vec<Step>,
) -> Result<(), String> {
    for (i, raw) in steps.iter().enumerate() {
        let mut obj = raw
            .as_object()
            .cloned()
            .ok_or_else(|| format!("step {}: must be an object", i + 1))?;
        let when = take_tags(&mut obj, "when")?;
        let unless = take_tags(&mut obj, "unless")?;
        let est = obj.remove("est_sec");
        let label = obj.get("do").and_then(Value::as_str).unwrap_or("?").to_string();
        if !when.is_empty() && !all_tags(&when, mode)? {
            continue;
        }
        if !unless.is_empty() && all_tags(&unless, mode)? {
            continue;
        }

        if label == "for_each" {
            let var = obj.get("var").and_then(Value::as_str).ok_or("for_each needs \"var\"")?.to_string();
            let src = obj.get("in").and_then(Value::as_str).ok_or("for_each needs \"in\" (a list parameter)")?;
            let skip = obj.get("skip").and_then(Value::as_u64).unwrap_or(0) as usize;
            let list = params
                .get(src)
                .and_then(Value::as_array)
                .ok_or_else(|| format!("for_each: parameter '{src}' is not a list"))?;
            let body = obj.get("steps").and_then(Value::as_array).ok_or("for_each needs \"steps\"")?;
            for item in list.iter().skip(skip) {
                let mut inner = locals.clone();
                inner.insert(var.clone(), item.clone());
                expand(body, params, &inner, mode, out)?;
            }
            continue;
        }

        // find_light fills in `{cap%}` itself at each rung: keep it out of template expansion.
        const CAP_MARK: &str = "\u{1}cap%\u{1}";
        if label == "find_light" {
            for k in ["text", "dry_text"] {
                if let Some(Value::String(s)) = obj.get_mut(k) {
                    *s = s.replace("{cap%}", CAP_MARK);
                }
            }
        }
        let mut resolved = subst_value(&Value::Object(obj), params, locals)
            .map_err(|e| format!("step {} ({label}): {e}", i + 1))?;
        if label == "find_light" {
            for k in ["text", "dry_text"] {
                if let Some(Value::String(s)) = resolved.get_mut(k) {
                    *s = s.replace(CAP_MARK, "{cap%}");
                }
            }
        }
        let op: Op = serde_json::from_value(resolved).map_err(|e| format!("step {} ({label}): {e}", i + 1))?;
        let est_sec = match est {
            Some(v) => v.as_f64().ok_or_else(|| format!("step {} ({label}): est_sec must be a number", i + 1))?,
            None => op.default_est_sec(),
        };
        out.push(Step { op, est_sec });
    }
    Ok(())
}

fn take_tags(obj: &mut Map<String, Value>, key: &str) -> Result<Vec<String>, String> {
    match obj.remove(key) {
        None => Ok(Vec::new()),
        Some(Value::String(s)) => Ok(vec![s]),
        Some(Value::Array(a)) => a
            .into_iter()
            .map(|v| v.as_str().map(str::to_string).ok_or_else(|| format!("{key}: tags must be strings")))
            .collect(),
        Some(_) => Err(format!("{key}: expected a tag or list of tags")),
    }
}

fn all_tags(tags: &[String], mode: RunMode) -> Result<bool, String> {
    for t in tags {
        if !mode.has(t)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn lookup(expr: &str, params: &BTreeMap<String, Value>, locals: &BTreeMap<String, Value>) -> Result<Value, String> {
    let get = |name: &str| -> Result<Value, String> {
        locals
            .get(name)
            .or_else(|| params.get(name))
            .cloned()
            .ok_or_else(|| format!("unknown template value '{name}'"))
    };
    if let Some(inner) = expr.strip_prefix("max(").and_then(|r| r.strip_suffix(')')) {
        let list = get(inner)?;
        let max = list
            .as_array()
            .ok_or_else(|| format!("max({inner}): not a list"))?
            .iter()
            .filter_map(Value::as_f64)
            .fold(f64::NEG_INFINITY, f64::max);
        return serde_json::Number::from_f64(max).map(Value::Number).ok_or_else(|| format!("max({inner}): empty"));
    }
    if let Some((name, idx)) = expr.split_once('[') {
        let idx: usize = idx
            .strip_suffix(']')
            .and_then(|i| i.parse().ok())
            .ok_or_else(|| format!("bad index in '{expr}'"))?;
        return get(name)?
            .as_array()
            .and_then(|a| a.get(idx))
            .cloned()
            .ok_or_else(|| format!("'{expr}' is out of range"));
    }
    get(expr)
}

fn render(v: &Value, percent: bool) -> Result<String, String> {
    if percent {
        let f = v.as_f64().ok_or("a % template needs a number")?;
        return Ok(format!("{}", (f * 100.0).round() as i64));
    }
    Ok(match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    })
}

fn subst_str(s: &str, params: &BTreeMap<String, Value>, locals: &BTreeMap<String, Value>) -> Result<Value, String> {
    // A string that is exactly one `{expr}` keeps the value's own type (numbers stay numbers).
    if s.starts_with('{') && s.ends_with('}') && s.matches('{').count() == 1 && !s.ends_with("%}") {
        return lookup(&s[1..s.len() - 1], params, locals);
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let end = rest[start..].find('}').ok_or_else(|| format!("unclosed '{{' in \"{s}\""))? + start;
        let expr = &rest[start + 1..end];
        let (expr, pct) = match expr.strip_suffix('%') {
            Some(e) => (e, true),
            None => (expr, false),
        };
        out.push_str(&render(&lookup(expr, params, locals)?, pct)?);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(Value::String(out))
}

fn subst_value(v: &Value, params: &BTreeMap<String, Value>, locals: &BTreeMap<String, Value>) -> Result<Value, String> {
    Ok(match v {
        Value::String(s) => subst_str(s, params, locals)?,
        Value::Array(a) => Value::Array(a.iter().map(|x| subst_value(x, params, locals)).collect::<Result<_, _>>()?),
        Value::Object(o) => {
            let mut m = Map::new();
            for (k, x) in o {
                m.insert(k.clone(), subst_value(x, params, locals)?);
            }
            Value::Object(m)
        }
        other => other.clone(),
    })
}

fn validate(wt: &Walkthrough, limits: &Limits, mode: RunMode) -> Result<(), String> {
    let fail = |i: usize, m: String| Err(format!("step {} after expansion: {m}", i + 1));
    let mut server_up = false;
    let mut first_on = true;
    let mut found_max: f64 = 0.0;
    let mut physical = Physical::SAFE;
    for (i, step) in wt.steps.iter().enumerate() {
        match &step.op {
            Op::Ask { text, cue, set_physical, .. } | Op::Gate { stop: text, cue, set_physical, .. } => {
                if text.trim().is_empty() {
                    return fail(i, "empty prompt text".into());
                }
                check_cue(cue).or_else(|e| fail(i, e))?;
                if let Op::Gate { steps, dry_steps, .. } = &step.op {
                    let shown = if mode.live { steps } else { dry_steps.as_ref().unwrap_or(steps) };
                    if shown.is_empty() || shown.iter().any(|s| s.trim().is_empty()) {
                        return fail(i, "a gate needs at least one non-empty step".into());
                    }
                }
                if let Some(ch) = set_physical {
                    physical = physical.apply(ch);
                    if physical.keys == Keys::On && !mode.live {
                        return fail(i, "this step turns the keys ON but the run is not LIVE; mark it \"when\": \"live\"".into());
                    }
                    if physical.keys == Keys::On && !wt.allows_live {
                        return fail(i, "this walkthrough is keys-OFF only (allows_live is false) but a step turns keys ON".into());
                    }
                }
            }
            Op::Tell { text, cue, .. } => {
                if text.trim().is_empty() {
                    return fail(i, "empty prompt text".into());
                }
                check_cue(cue).or_else(|e| fail(i, e))?;
            }
            Op::Sfx { cue } | Op::WatchdogTest { cue, .. } => check_cue(cue).or_else(|e| fail(i, e))?,
            Op::StartServer {} => {
                if !wt.uses_laser {
                    return fail(i, "start_server in a walkthrough marked \"uses_laser\": false".into());
                }
                server_up = true;
            }
            Op::CameraCheck { exposure_ms: Some(ms), .. } if !(*ms > 0.0 && *ms <= 1000.0) => {
                return fail(i, format!("exposure_ms {ms} is outside 0..1000"));
            }
            Op::StopServer {} => server_up = false,
            Op::RelatchCheck { cap, rearm_steps, .. } | Op::EnsureLight { cap, rearm_steps, .. } => {
                if !server_up || first_on {
                    return fail(i, "relatch_check / ensure_light need an earlier laser_on (never the first LASER ON)".into());
                }
                if *cap > limits.cap_max + 1e-9 || *cap < 0.0 {
                    return fail(i, format!("brightness {:.0}% is outside 0..{:.0}%", cap * 100.0, limits.cap_max * 100.0));
                }
                if rearm_steps.is_empty() {
                    return fail(i, "relatch_check / ensure_light need rearm_steps (the GREEN button step)".into());
                }
            }
            Op::BlackoutCheck { via, .. } => {
                if via != "api" && via != "osc" {
                    return fail(i, format!("blackout_check via '{via}' must be api or osc"));
                }
            }
            Op::ExpectApi { source, equals, contains, .. } => {
                if source != "state" && source != "live" {
                    return fail(i, format!("expect_api source '{source}' must be state or live"));
                }
                if equals.is_empty() && contains.is_empty() {
                    return fail(i, "expect_api needs equals or contains".into());
                }
                if let Some((k, _)) = contains.iter().find(|(_, v)| !v.is_string()) {
                    return fail(i, format!("expect_api contains '{k}' must be text"));
                }
            }
            Op::Osc { address, args, .. } => {
                if !address.starts_with("/lasercube/") {
                    return fail(i, format!("osc address '{address}' is not a /lasercube/ address"));
                }
                if address == "/lasercube/dimmer" {
                    let v = args.first().and_then(Value::as_f64).ok_or("osc /lasercube/dimmer needs a number")?;
                    let v = if v > 1.0 { v / 100.0 } else { v };
                    if v > limits.cap_max + 1e-9 || v < 0.0 {
                        return fail(i, format!("osc dimmer {:.0}% is outside 0..{:.0}%", v * 100.0, limits.cap_max * 100.0));
                    }
                }
            }
            Op::FindLight { ladder, text, cue, .. } => {
                if text.trim().is_empty() {
                    return fail(i, "empty prompt text".into());
                }
                check_cue(cue).or_else(|e| fail(i, e))?;
                if !server_up || first_on {
                    return fail(i, "find_light needs the laser already ON (a laser_on step before it)".into());
                }
                if ladder.is_empty() {
                    return fail(i, "find_light needs at least one brightness in \"ladder\"".into());
                }
                for (k, c) in ladder.iter().enumerate() {
                    if *c > limits.cap_max + 1e-9 || *c < 0.0 {
                        return fail(i, format!("brightness {:.0}% is outside 0..{:.0}%", c * 100.0, limits.cap_max * 100.0));
                    }
                    if k > 0 && *c <= ladder[k - 1] {
                        return fail(i, "find_light ladder must go up step by step".into());
                    }
                }
                found_max = found_max.max(*ladder.last().unwrap());
            }
            Op::LaserOn { cap, use_found, .. } => {
                if !server_up {
                    return fail(i, "laser_on before start_server".into());
                }
                if *use_found && first_on {
                    return fail(i, "laser_on with use_found cannot be the first LASER ON".into());
                }
                if *use_found && found_max > limits.cap_max + 1e-9 {
                    return fail(i, "use_found brightness could exceed the cap limit".into());
                }
                if first_on && *cap > limits.first_cap_max + 1e-9 {
                    return fail(i, format!("first LASER ON at {:.0}% is above {:.0}%", cap * 100.0, limits.first_cap_max * 100.0));
                }
                if *cap > limits.cap_max + 1e-9 || *cap < 0.0 {
                    return fail(i, format!("brightness {:.0}% is outside 0..{:.0}%", cap * 100.0, limits.cap_max * 100.0));
                }
                first_on = false;
            }
            Op::PlayClips { .. } if first_on || !wt.steps[..i].iter().any(|s| matches!(s.op, Op::ImportClips {})) => {
                return fail(i, "play_clips needs an earlier import_clips and an earlier laser_on".into());
            }
            Op::SetSafety { changes } => {
                if let Some(c) = changes.get("brightness_cap") {
                    let c = c.as_f64().ok_or("brightness_cap must be a number")?;
                    if c > limits.cap_max + 1e-9 || c < 0.0 {
                        return fail(i, format!("brightness {:.0}% is outside 0..{:.0}%", c * 100.0, limits.cap_max * 100.0));
                    }
                }
            }
            Op::Post { path, .. } => {
                if !path.starts_with("/api/") {
                    return fail(i, format!("post path '{path}' is not an /api/ route"));
                }
                if path == "/api/laser_on" || path == "/api/arm_step" {
                    return fail(i, "use laser_on / try_laser_on, not a raw post, to arm".into());
                }
            }
            _ => {}
        }
        let needs_server = matches!(
            step.op,
            Op::Expect { .. } | Op::SetSafety { .. } | Op::SaveSafety { .. } | Op::RestoreSafety { .. }
                | Op::Record { .. } | Op::TryLaserOn {} | Op::Post { .. } | Op::WatchdogTest { .. }
                | Op::ExpectCam { .. } | Op::Osc { .. } | Op::BlackoutCheck { .. } | Op::ExpectApi { .. }
                | Op::ImportClips {} | Op::PlayClips { .. } | Op::PutOnPad { .. }
        );
        if needs_server && !server_up {
            return fail(i, "needs the server, but start_server has not run".into());
        }
    }
    match wt.steps.last() {
        Some(Step { op: Op::FinishPass { .. }, .. }) => Ok(()),
        _ => Err("the last step must be finish_pass".into()),
    }
}

fn check_cue(cue: &str) -> Result<(), String> {
    if CUES.contains(&cue) {
        Ok(())
    } else {
        Err(format!("unknown sfx cue '{cue}' (known: {})", CUES.join(", ")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DRY_SIM_AUTO: RunMode = RunMode { live: false, hardware: false, auto: true, full_power: false };
    const LIVE: RunMode = RunMode { live: true, hardware: true, auto: false, full_power: false };

    fn wrap(steps: &str, extra: &str) -> String {
        format!(r#"{{"name":"t","title":"T",{extra}"params":{{"ramp":[0.1,0.2]}},"steps":[{steps}]}}"#)
    }

    #[test]
    fn shipped_walkthroughs_load_in_every_mode() {
        for (file, live_ok) in [
            (include_str!("../../tools/walkthrough/checklist-b-first-light.json"), true),
            (include_str!("../../tools/walkthrough/checklist-a-step5-unplug.json"), false),
            (include_str!("../../tools/walkthrough/webcam-check.json"), false),
            (include_str!("../../tools/walkthrough/live-session-v1.json"), true),
            (include_str!("../../tools/walkthrough/live-session-v2.json"), true),
            (include_str!("../../tools/walkthrough/bench-session.json"), true),
        ] {
            for live in [false, true] {
                for hardware in [false, true] {
                    for auto in [false, true] {
                        let mode = RunMode { live, hardware, auto, full_power: true };
                        let r = load(file, &[], mode);
                        let should = !live || (live_ok && hardware && !auto);
                        assert_eq!(r.is_ok(), should, "{mode:?}: {:?}", r.err());
                    }
                }
            }
        }
    }

    #[test]
    fn full_power_needs_the_flag_and_never_goes_past_100() {
        let f = include_str!("../../tools/walkthrough/live-session-v1.json");
        let e = load(f, &[], DRY_SIM_AUTO).unwrap_err();
        assert!(e.contains("--allow-full-power"), "{e}");
        assert!(load(f, &[], RunMode { full_power: true, ..LIVE }).is_ok());
        // Without a raised limit, the flag changes nothing: 60% is still refused.
        let g = wrap(r#"{"do":"start_server"},{"do":"laser_on","cap":0.1},{"do":"set_safety","changes":{"brightness_cap":0.6}},{"do":"finish_pass","text":"x"}"#, "");
        assert!(load(&g, &[], RunMode { full_power: true, ..DRY_SIM_AUTO }).is_err());
        let h = wrap(r#"{"do":"start_server"},{"do":"laser_on","cap":0.1},{"do":"finish_pass","text":"x"}"#, r#""limits":{"cap_max":1.5},"#);
        assert!(load(&h, &[], RunMode { full_power: true, ..DRY_SIM_AUTO }).is_err());
        // The first LASER ON stays at 10% or less even at full power.
        let k = wrap(r#"{"do":"start_server"},{"do":"laser_on","cap":0.3},{"do":"finish_pass","text":"x"}"#, r#""limits":{"cap_max":1.0},"#);
        assert!(load(&k, &[], RunMode { full_power: true, ..DRY_SIM_AUTO }).is_err());
    }

    #[test]
    fn blackout_check_and_expect_api_rules() {
        let ok = wrap(r#"{"do":"start_server"},{"do":"laser_on","cap":0.1},{"do":"blackout_check","via":"osc"},
            {"do":"expect_api","what":"w","equals":{"active_cue":11},"contains":{"last_event":"Start refused"}},
            {"do":"watchdog_test","spec_ms":1500},{"do":"osc","address":"/lasercube/cue/3","settle_ms":0},{"do":"finish_pass","text":"x"}"#, "");
        assert!(load(&ok, &[], DRY_SIM_AUTO).is_ok());
        // v2 runs at no more than 50% without --allow-full-power.
        let v2 = include_str!("../../tools/walkthrough/live-session-v2.json");
        assert!(load(v2, &[], DRY_SIM_AUTO).is_ok());
        assert!(load(v2, &[], LIVE).is_ok());
        let bad = [
            r#"{"do":"start_server"},{"do":"blackout_check","via":"usb"},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"blackout_check","via":"api"},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"expect_api","what":"w"},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"expect_api","what":"w","source":"usb","equals":{"a":1}},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"expect_api","what":"w","contains":{"a":1}},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"expect_api","what":"w","equals":{"a":1}},{"do":"finish_pass","text":"x"}"#,
        ];
        for b in bad {
            assert!(load(&wrap(b, ""), &[], DRY_SIM_AUTO).is_err(), "{b}");
        }
    }

    #[test]
    fn gate_relatch_and_osc_rules() {
        let ok = wrap(r#"{"do":"gate","stop":"s","steps":["a","b"]},{"do":"start_server"},{"do":"laser_on","cap":0.1},
            {"do":"expect_cam","what":"w","light":true},{"do":"osc","address":"/lasercube/dimmer","args":[0.2]},
            {"do":"relatch_check","trigger":"t","cap":0.1,"rearm_steps":["green"]},{"do":"finish_pass","text":"x"}"#, "");
        let wt = load(&ok, &[], DRY_SIM_AUTO).unwrap();
        assert_eq!(wt.prompt_count(), 1); // the gate; a re-arm gate only shows if it goes dark
        let bad = [
            r#"{"do":"gate","stop":"s","steps":[]},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"gate","stop":"s","steps":["keys"],"set_physical":{"keys":"on"}},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"relatch_check","trigger":"t","cap":0.1,"rearm_steps":["g"]},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"laser_on","cap":0.1},{"do":"osc","address":"/lasercube/dimmer","args":[0.9]},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"osc","address":"/other","args":[]},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"expect_cam","what":"w","light":true},{"do":"finish_pass","text":"x"}"#,
        ];
        for b in bad {
            assert!(load(&wrap(b, ""), &[], DRY_SIM_AUTO).is_err(), "{b}");
        }
    }

    #[test]
    fn clips_are_read_before_they_play_and_never_as_the_first_light() {
        let ok = r#"{"do":"start_server"},{"do":"import_clips"},{"do":"laser_on","cap":0.1},{"do":"play_clips","pad":12,"hold_ms":100},{"do":"finish_pass","text":"x"}"#;
        assert!(load(&wrap(ok, ""), &[], DRY_SIM_AUTO).is_ok());
        for bad in [
            r#"{"do":"start_server"},{"do":"import_clips"},{"do":"play_clips","pad":12,"hold_ms":100},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"start_server"},{"do":"laser_on","cap":0.1},{"do":"play_clips","pad":12,"hold_ms":100},{"do":"finish_pass","text":"x"}"#,
            r#"{"do":"put_on_pad","name":"a","pad":12},{"do":"finish_pass","text":"x"}"#,
        ] {
            assert!(load(&wrap(bad, ""), &[], DRY_SIM_AUTO).is_err(), "{bad}");
        }
    }

    #[test]
    fn templates_expand_and_keep_numbers() {
        let f = wrap(
            r#"{"do":"start_server"},{"do":"laser_on","cap":"{ramp[0]}"},
               {"do":"for_each","var":"cap","in":"ramp","skip":1,"steps":[
                 {"do":"set_safety","changes":{"brightness_cap":"{cap}"}},
                 {"do":"log","msg":"now {cap%}% of max {max(ramp)%}%"}]},
               {"do":"finish_pass","text":"done"}"#,
            "",
        );
        let wt = load(&f, &[], DRY_SIM_AUTO).unwrap();
        assert_eq!(wt.steps[1].op, Op::LaserOn { cap: 0.1, cue_id: 1, use_found: false });
        assert_eq!(wt.steps[3].op, Op::Log { msg: "now 20% of max 20%".into() });
        match &wt.steps[2].op {
            Op::SetSafety { changes } => assert_eq!(changes["brightness_cap"].as_f64(), Some(0.2)),
            o => panic!("{o:?}"),
        }
    }

    #[test]
    fn first_light_above_ten_percent_is_rejected_even_by_override() {
        let f = wrap(r#"{"do":"start_server"},{"do":"laser_on","cap":"{ramp[0]}"},{"do":"finish_pass","text":"x"}"#, "");
        let o = parse_override("ramp=0.15,0.2").unwrap();
        assert!(load(&f, &[o], DRY_SIM_AUTO).unwrap_err().contains("first LASER ON"));
    }

    #[test]
    fn brightness_above_hard_ceiling_is_rejected() {
        let f = wrap(
            r#"{"do":"start_server"},{"do":"set_safety","changes":{"brightness_cap":0.6}},{"do":"finish_pass","text":"x"}"#,
            "",
        );
        assert!(load(&f, &[], DRY_SIM_AUTO).is_err());
        let loose = wrap(r#"{"do":"finish_pass","text":"x"}"#, r#""limits":{"cap_max":0.9},"#);
        assert!(load(&loose, &[], DRY_SIM_AUTO).unwrap_err().contains("--allow-full-power"));
        let past_full = wrap(r#"{"do":"finish_pass","text":"x"}"#, r#""limits":{"cap_max":1.2},"#);
        assert!(load(&past_full, &[], DRY_SIM_AUTO).unwrap_err().contains("hard limits"));
    }

    #[test]
    fn keys_on_outside_live_is_rejected() {
        let keys_on = r#"{"do":"ask","text":"keys on","stop":"x","set_physical":{"keys":"on","estop":"released"}},{"do":"finish_pass","text":"x"}"#;
        // Not gated to live: rejected in a dry run.
        let f = wrap(keys_on, r#""allows_live":true,"#);
        assert!(load(&f, &[], DRY_SIM_AUTO).unwrap_err().contains("not LIVE"));
        // Gated to live: a dry run drops it, a live run keeps it.
        let gated = keys_on.replace(r#""do":"ask","#, r#""do":"ask","when":"live","#);
        let f = wrap(&gated, r#""allows_live":true,"#);
        assert_eq!(load(&f, &[], DRY_SIM_AUTO).unwrap().prompt_count(), 0);
        assert_eq!(load(&f, &[], LIVE).unwrap().prompt_count(), 1);
        // A keys-OFF walkthrough refuses --live outright.
        let f = wrap(&gated, "");
        assert!(load(&f, &[], LIVE).unwrap_err().contains("keys-OFF"));
    }

    #[test]
    fn unsafe_mode_combinations_are_rejected() {
        let f = wrap(r#"{"do":"finish_pass","text":"x"}"#, r#""allows_live":true,"#);
        assert!(load(&f, &[], RunMode { live: true, hardware: true, auto: true, full_power: false }).is_err());
        assert!(load(&f, &[], RunMode { live: true, hardware: false, auto: false, full_power: false }).is_err());
    }

    #[test]
    fn structure_errors_are_caught() {
        // Must end with finish_pass.
        assert!(load(&wrap(r#"{"do":"log","msg":"x"}"#, ""), &[], DRY_SIM_AUTO).is_err());
        // API steps need the server first.
        assert!(load(&wrap(r#"{"do":"laser_on","cap":0.1},{"do":"finish_pass","text":"x"}"#, ""), &[], DRY_SIM_AUTO).is_err());
        // Raw arming posts are refused.
        let f = wrap(r#"{"do":"start_server"},{"do":"post","path":"/api/laser_on"},{"do":"finish_pass","text":"x"}"#, "");
        assert!(load(&f, &[], DRY_SIM_AUTO).is_err());
        // Unknown fields and cues are refused.
        assert!(load(&wrap(r#"{"do":"log","msg":"x","oops":1},{"do":"finish_pass","text":"x"}"#, ""), &[], DRY_SIM_AUTO).is_err());
        assert!(load(&wrap(r#"{"do":"sfx","cue":"nope"},{"do":"finish_pass","text":"x"}"#, ""), &[], DRY_SIM_AUTO).is_err());
        // Unknown --set names are refused.
        let f = wrap(r#"{"do":"finish_pass","text":"x"}"#, "");
        assert!(load(&f, &[parse_override("rmap=0.1").unwrap()], DRY_SIM_AUTO).is_err());
    }

    #[test]
    fn no_laser_walkthroughs_refuse_the_server_and_live() {
        let f = wrap(r#"{"do":"start_server"},{"do":"finish_pass","text":"x"}"#, r#""uses_laser":false,"#);
        assert!(load(&f, &[], DRY_SIM_AUTO).unwrap_err().contains("uses_laser"));
        let f = wrap(r#"{"do":"finish_pass","text":"x"}"#, r#""uses_laser":false,"allows_live":true,"#);
        assert!(load(&f, &[], DRY_SIM_AUTO).is_err());
        let f = wrap(
            r#"{"do":"camera_preview"},{"do":"camera_check","what":"wall","exposure_ms":5,"min_width":640},{"do":"finish_pass","text":"x"}"#,
            r#""uses_laser":false,"#,
        );
        let wt = load(&f, &[], DRY_SIM_AUTO).unwrap();
        assert!(!wt.uses_laser);
        assert_eq!(wt.steps[1].op, Op::CameraCheck { what: "wall".into(), device: None, exposure_ms: Some(5.0), min_width: 640 });
        let f = wrap(r#"{"do":"camera_check","what":"w","exposure_ms":0},{"do":"finish_pass","text":"x"}"#, "");
        assert!(load(&f, &[], DRY_SIM_AUTO).unwrap_err().contains("exposure_ms"));
    }

    #[test]
    fn when_and_unless_filter_by_mode() {
        let f = wrap(
            r#"{"do":"log","msg":"hw","when":["hardware","manual"]},{"do":"log","msg":"stand-in","unless":["hardware","manual"]},{"do":"finish_pass","text":"x"}"#,
            "",
        );
        let wt = load(&f, &[], DRY_SIM_AUTO).unwrap();
        assert_eq!(wt.steps[0].op, Op::Log { msg: "stand-in".into() });
        let wt = load(&f, &[], RunMode { live: false, hardware: true, auto: false, full_power: false }).unwrap();
        assert_eq!(wt.steps[0].op, Op::Log { msg: "hw".into() });
    }
}
