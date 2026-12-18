//! Live monitor: structured, read-only telemetry about what the LaserCube is
//! actually doing, plus one plain-English verdict for the operator.
//!
//! The USB backend updates a shared [`LiveTelemetry`] snapshot while it
//! streams (every write records counters; about every 400 ms it reads the
//! cube's status back). While connected and DISARMED, the T155 keep-alive
//! reads the same status every 2 s. Nothing here ever sends a command that
//! changes output: a failed read-back only records the error.
//!
//! What USB cannot tell us: the key switch, the interlock and the E-stop are
//! hardware-only on the LaserCube 1.2W Gen1 and are not reported over USB, so
//! the verdict never claims to know their state.

use crate::safety::ColorBalance;
use laser_dac::protocols::lasercube_usb::Sample as LaserCubeUsbSample;
use serde::Serialize;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// How often the backend reads the cube's status back while streaming.
pub const STATUS_READ_INTERVAL: Duration = Duration::from_millis(400);
/// Window for samples/s, peak R/G/B and the once-a-second console line.
pub const WINDOW: Duration = Duration::from_millis(1000);
/// No USB write for this long while connected means the stream has stalled.
pub const STALE_AFTER_MS: u64 = 1500;
/// Camera log entries older than this are marked stale.
pub const CAM_STALE_AFTER_SECS: f64 = 5.0;
/// Maximum tail bytes read from `camwatch.jsonl` (never reads the whole file).
const CAM_TAIL_BYTES: u64 = 4096;

pub const V_SIMULATOR: &str = "Simulator only (USB output not enabled)";
pub const V_NOT_CONNECTED: &str = "Cube not connected";
pub const V_NO_DATA: &str = "Connected, but no data is flowing to the cube";
pub const V_OUTPUT_OFF: &str = "Connected, output OFF at the cube";
pub const V_BLACK: &str = "Sending black (no light in the data)";
pub const V_WAITING: &str = "Sending light, waiting for the cube's read-back";
pub const V_STUCK: &str = "Sending light, cube not consuming (buffer stuck)";
pub const V_CONSUMING: &str =
    "Sending light, cube consuming. If you see nothing: keys ON, E-stop OUT, then press the green RESET button once (after the white light flashes twice)";
pub const V_CAM_LIGHT: &str = "Sending light, cam sees LIGHT";
pub const V_CAM_DARK: &str = "Sending light, cam sees nothing yet (checking for 3 s)";
/// Camera has seen no light for [`LATCH_AFTER_MS`] while lit data flows: the
/// US E-stop box is most likely latched (power loss or interlock cycle).
pub const V_LATCHED: &str =
    "No light on camera: press the green RESET button once (after the white light flashes twice)";
/// Lit data must flow this long with a dark camera before `latched` is set.
pub const LATCH_AFTER_MS: u64 = 3_000;
/// T171 (T169): Wicked recommends no more than 4 hours of continuous use.
/// Soft notice at 3.5 h, warning at 4.0 h (advisory only, never dims/limits).
pub const THERMAL_NOTICE_SECS: u64 = 12_600;
pub const THERMAL_WARN_SECS: u64 = 14_400;

/// Advisory level for host-side Gen 1 thermal proxies (T171).
#[derive(Copy, Clone, Debug, Default, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ThermalLevel {
    #[default]
    Normal,
    Notice,
    Warning,
}

/// Host-side thermal advisories for Gen 1 USB (T171, from T169).
/// Advisory only: never dims, blanks, or limits output.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ThermalAdvisory {
    /// Continuous emitting duration (seconds) while lit frames are flowing.
    pub continuous_emission_secs: u64,
    /// Cumulative brightness-weighted duty load (equivalent full-white seconds).
    /// Heuristic proxy only — not a temperature estimate.
    pub duty_load_secs: f64,
    /// Advisory level (`normal`, `notice` >= 3.5 h, `warning` >= 4 h or 0x81 1->0 flip).
    pub level: ThermalLevel,
    /// True if `0x81` (`cube_output_enabled`) flipped 1 -> 0 while streaming lit
    /// frames without an engine disarm (possible 40 C thermal cutoff; unverified).
    pub unexpected_output_drop: bool,
    /// Plain-English advisory text for `/api/live` and the UI (`None` when normal).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub advisory: Option<String>,
    /// Continuous emission duration recorded at the last mid-show USB drop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_drop_emission_secs: Option<u64>,
    /// Brightness-weighted duty load recorded at the last mid-show USB drop.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_drop_duty_load_secs: Option<f64>,
}

/// Pure helper computing the T171 advisory level and operator text.
pub fn compute_thermal_advisory(
    continuous_secs: u64,
    unexpected_output_drop: bool,
) -> (ThermalLevel, Option<String>) {
    if unexpected_output_drop {
        (
            ThermalLevel::Warning,
            Some(
                "Cube output (0x81) flipped 1->0 while streaming (possible 40 C thermal cutoff; check airflow/heat — advisory only)"
                    .to_string(),
            ),
        )
    } else if continuous_secs >= THERMAL_WARN_SECS {
        (
            ThermalLevel::Warning,
            Some(
                "Continuous emission reached 4 h (Wicked continuous-use guidance; schedule a dark cool-down — advisory only)"
                    .to_string(),
            ),
        )
    } else if continuous_secs >= THERMAL_NOTICE_SECS {
        (
            ThermalLevel::Notice,
            Some(
                "Continuous emission reached 3.5 h (approaching Wicked 4 h continuous-use guidance — advisory only)"
                    .to_string(),
            ),
        )
    } else {
        (ThermalLevel::Normal, None)
    }
}

/// Latest camera verdict read from the tail of `camwatch.jsonl`.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct CamTelemetry {
    pub verdict: String,
    pub detail: String,
    pub peak: u32,
    pub ts: String,
    pub age_s: f64,
    pub stale: bool,
}

/// What the cube reported on one status read-back (`refresh_device_info`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CubeStatus {
    pub output_enabled: bool,
    pub dac_rate: u32,
    pub ring_free: u32,
    pub ring_capacity: u32,
    pub min_dac_value: u32,
    pub max_dac_value: u32,
    pub firmware: String,
}

/// The live snapshot served by `GET /api/live` and inside `GET /api/state`.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct LiveTelemetry {
    /// One plain-English line saying what the cube is doing.
    pub verdict: String,
    /// True only for a real fault (stalled stream, stuck buffer). The UI shows red only then.
    pub fault: bool,
    /// `--allow-usb` was given (false = simulator only).
    pub usb_allowed: bool,
    /// A verified USB session to the cube is open.
    pub usb_connected: bool,
    /// Last `CMD_GET_OUTPUT` (0x81) read-back. None until the first read.
    pub cube_output_enabled: Option<bool>,
    /// DAC rate the cube reports (points/s).
    pub dac_rate: Option<u32>,
    /// Free samples in the cube's ring buffer, and its total size.
    pub ring_free: Option<u32>,
    pub ring_capacity: Option<u32>,
    /// True if the cube is consuming samples (free space changed between two
    /// read-backs, or the buffer reads empty while we keep writing).
    /// None until two read-backs exist.
    pub ring_draining: Option<bool>,
    pub dac_min: Option<u32>,
    pub dac_max: Option<u32>,
    pub firmware: Option<String>,
    /// USB writes (chunks) and samples sent since connect.
    pub frames_sent: u64,
    pub samples_sent: u64,
    /// Samples sent per second over the last ~1 s.
    pub samples_per_sec: f64,
    /// Samples in the last USB write, how many were lit, and the fraction.
    pub last_frame_samples: u64,
    pub last_frame_lit: u64,
    pub lit_fraction: f64,
    /// Highest R/G/B byte sent over the last ~1 s (0..=255). All zero = black.
    pub peak_r: u8,
    pub peak_g: u8,
    pub peak_b: u8,
    /// Active per-channel LaserOS-style color balance (min, max, gamma).
    pub color_balance: ColorBalance,
    pub last_usb_error: Option<String>,
    pub last_usb_error_at_ms: Option<u64>,
    /// Age of `last_usb_error`, computed when served.
    pub last_usb_error_age_ms: Option<u64>,
    /// USB faults that ended an open session (unplug, write timeout, read-back
    /// fault) since the server started; kept across reconnects (T159).
    pub usb_drops: u64,
    /// At the last such fault: ms since the previous successful USB transfer.
    /// Long (minutes) = the link sat idle, e.g. DISARMED: selective suspend is
    /// likely; about the write timeout = the cube stopped accepting data
    /// mid-stream (T153). None until the first drop.
    pub idle_ms_before_fault: Option<u64>,
    /// T155: successful keep-alive status reads this session. While connected
    /// and DISARMED, with nothing else using the link, the backend reads the
    /// cube's status every `usb_output::USB_KEEPALIVE_INTERVAL` so Windows
    /// does not suspend it.
    pub keepalive_reads: u64,
    /// T155: ms since the last successful keep-alive read, computed when
    /// served. None until the first one this session.
    pub keepalive_last_ms_ago: Option<u64>,
    /// Unix ms of the last successful keep-alive read (served only as the age above).
    #[serde(skip)]
    pub keepalive_last_at_ms: Option<u64>,
    /// Unix ms of the last update (write or read-back).
    pub updated_at_ms: Option<u64>,
    /// Unix ms of the last USB data write, and its age when served.
    pub last_write_at_ms: Option<u64>,
    pub data_age_ms: Option<u64>,
    /// Latest camera verdict from `--camwatch-log` (absent unless configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cam: Option<CamTelemetry>,
    /// True when lit data has flowed for [`LATCH_AFTER_MS`] and a fresh camera
    /// reading taken since then is DARK: likely the US E-stop latch. Advisory
    /// only; never set without a camera.
    pub latched: bool,
    /// Set after a hard BLACKOUT sent `SET_OUTPUT(0)` to a connected cube,
    /// until a camera frame taken after it shows light. A US cube may need
    /// the green RESET again after `SET_OUTPUT(0)`. Advisory only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relatch_risk: Option<String>,
    /// The project PAUSED flag ([`crate::pause`]): the console shows it and
    /// keeps ARM disabled. Read-only; Dave sets and clears it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<String>,
    /// T171: advisory host-side thermal proxies (never dims, blanks, or limits output).
    pub thermal: ThermalAdvisory,
}

/// Relatch note shown in `/api/live` after a hard blackout (T59). Reworded
/// after T6 Run 2 proved SET_OUTPUT(0) -> (1) re-lights without GREEN (T194).
pub const RELATCH_NOTE: &str = "Hard BLACKOUT sent SET_OUTPUT(0). This does not re-latch the US E-stop box (T6 Run 2, 2026-12-17): ARM then LASER ON lights it again, no green RESET needed. If the target stays dark after LASER ON, check keys ON, E-stop OUT and the green RESET (once, after the white light flashes twice). BLACKOUT stays the safety stop.";

/// Optional camera evidence about emission. Read-only: a sensor never sends
/// anything to the cube or the session. With no camera ([`NoCamera`]) the
/// verdict stays USB-only and the UI asks for a manual E-stop check at ARM.
pub trait EmissionSensor: Send + Sync {
    /// Newest camera reading, or None when no camera is configured.
    fn read(&self, now_ms: u64) -> Option<CamTelemetry>;
}

/// No camera configured.
#[derive(Debug, Default)]
pub struct NoCamera;

impl EmissionSensor for NoCamera {
    fn read(&self, _now_ms: u64) -> Option<CamTelemetry> {
        None
    }
}

/// camwatch's `camwatch.jsonl`, tail-read on every snapshot.
#[derive(Debug)]
pub struct CamwatchLog {
    pub path: std::path::PathBuf,
}

impl EmissionSensor for CamwatchLog {
    fn read(&self, now_ms: u64) -> Option<CamTelemetry> {
        Some(read_camwatch_tail(&self.path, now_ms))
    }
}

/// Tracks how long lit data has been flowing, for the latch check.
#[derive(Debug, Default)]
pub struct LitClock(Mutex<Option<u64>>);

impl LitClock {
    /// Ms that lit data has been flowing at `now`, or None (and reset) when it is not.
    pub fn observe(&self, flowing: bool, now: u64) -> Option<u64> {
        let mut since = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if flowing {
            Some(now.saturating_sub(*since.get_or_insert(now)))
        } else {
            *since = None;
            None
        }
    }
}

/// True when the USB-only verdict says lit data is reaching the cube.
pub fn lit_data_flowing(t: &LiveTelemetry, data_age_ms: Option<u64>) -> bool {
    matches!(verdict(t, data_age_ms).0, V_CONSUMING | V_WAITING)
}

/// Pure verdict. `data_age_ms` is how long ago the last USB write happened
/// (None = never). Returns the line and whether it is a real fault.
pub fn verdict(t: &LiveTelemetry, data_age_ms: Option<u64>) -> (&'static str, bool) {
    if !t.usb_allowed {
        return (V_SIMULATOR, false);
    }
    if !t.usb_connected {
        return (V_NOT_CONNECTED, false);
    }
    // Output off at the cube comes first: while disarmed the session sends
    // nothing, which is normal, not a stalled stream.
    if t.cube_output_enabled == Some(false) {
        return (V_OUTPUT_OFF, false);
    }
    if data_age_ms.is_none_or(|age| age > STALE_AFTER_MS) {
        return (V_NO_DATA, true);
    }
    if t.peak_r == 0 && t.peak_g == 0 && t.peak_b == 0 {
        return (V_BLACK, false);
    }
    match t.ring_draining {
        None => (V_WAITING, false),
        Some(false) => (V_STUCK, true),
        Some(true) => (V_CONSUMING, false),
    }
}

/// Verdict enriched with the camera feed when a camera is configured.
/// When output is ON and lit bytes are flowing, merges the fresh camera verdict.
/// `lit_for_ms` is how long lit data has been flowing (None = not flowing).
/// Returns the line, whether it is a real fault, and whether the cube looks latched.
pub fn combined_verdict(
    t: &LiveTelemetry,
    data_age_ms: Option<u64>,
    lit_for_ms: Option<u64>,
) -> (String, bool, bool) {
    let (base, fault) = verdict(t, data_age_ms);
    if matches!(base, V_CONSUMING | V_WAITING) {
        if let Some(cam) = &t.cam {
            if !cam.stale {
                if cam.verdict.starts_with("LIGHT") {
                    return (V_CAM_LIGHT.to_string(), false, false);
                }
                if cam.verdict == "DARK" {
                    // Only a DARK frame taken after the light started counts,
                    // and only once the light has flowed for LATCH_AFTER_MS.
                    let cam_age_ms = (cam.age_s * 1000.0) as u64;
                    let latched = lit_for_ms
                        .is_some_and(|lit| lit >= LATCH_AFTER_MS && cam_age_ms < lit);
                    if latched {
                        return (V_LATCHED.to_string(), false, true);
                    }
                    return (V_CAM_DARK.to_string(), false, false);
                }
                return (format!("Sending light, cam: {}", cam.verdict), false, false);
            }
        }
    }
    (base.to_string(), fault, false)
}

/// Convert a civil date (year, month 1..12, day 1..31) to days since 1970-01-01.
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = y - if m <= 2 { 1 } else { 0 };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parse an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|+HH:MM|-HH:MM)`) to Unix ms.
pub fn parse_iso8601_ms(ts: &str) -> Option<u64> {
    let s = ts.trim();
    if s.len() < 19 {
        return None;
    }
    let b = s.as_bytes();
    if b[4] != b'-' || b[7] != b'-' || (b[10] != b'T' && b[10] != b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: i64 = s[5..7].parse().ok()?;
    let d: i64 = s[8..10].parse().ok()?;
    let hh: i64 = s[11..13].parse().ok()?;
    let mm: i64 = s[14..16].parse().ok()?;
    let ss: i64 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=60).contains(&ss) {
        return None;
    }
    let mut rest = &s[19..];
    let mut frac_ms: i64 = 0;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits: String = after_dot.chars().take_while(|c| c.is_ascii_digit()).collect();
        rest = &after_dot[digits.len()..];
        if !digits.is_empty() {
            let mut padded = digits;
            while padded.len() < 3 {
                padded.push('0');
            }
            frac_ms = padded[..3].parse().unwrap_or(0);
        }
    }
    let tz_offset_secs: i64 = if rest.is_empty() || rest == "Z" || rest == "z" {
        0
    } else if (rest.starts_with('+') || rest.starts_with('-')) && rest.len() >= 6 && rest.as_bytes()[3] == b':' {
        let sign = if rest.starts_with('-') { -1 } else { 1 };
        let th: i64 = rest[1..3].parse().ok()?;
        let tm: i64 = rest[4..6].parse().ok()?;
        sign * (th * 3600 + tm * 60)
    } else {
        return None;
    };
    let days = days_from_civil(y, m, d);
    let secs = days * 86_400 + hh * 3600 + mm * 60 + ss - tz_offset_secs;
    if secs < 0 {
        return None;
    }
    Some((secs as u64) * 1000 + frac_ms as u64)
}

/// Read only the tail (at most 4 KiB) of a `camwatch.jsonl` file and parse the
/// newest verdict line. Non-blocking, read-only, never reads the whole file.
pub fn read_camwatch_tail(path: &Path, now_ms_val: u64) -> CamTelemetry {
    let mut file = match File::open(path) {
        Ok(f) => f,
        Err(_) => {
            return CamTelemetry {
                verdict: "NO SIGNAL".into(),
                detail: "camwatch log not found".into(),
                peak: 0,
                ts: String::new(),
                age_s: 0.0,
                stale: true,
            };
        }
    };
    let meta = file.metadata().ok();
    let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime_ms = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64);

    let start = len.saturating_sub(CAM_TAIL_BYTES);
    if file.seek(SeekFrom::Start(start)).is_err() {
        return CamTelemetry {
            verdict: "NO SIGNAL".into(),
            detail: "camwatch log unreadable".into(),
            peak: 0,
            ts: String::new(),
            age_s: 0.0,
            stale: true,
        };
    }
    let mut buf = Vec::with_capacity((len - start).min(CAM_TAIL_BYTES) as usize);
    if file.read_to_end(&mut buf).is_err() {
        return CamTelemetry {
            verdict: "NO SIGNAL".into(),
            detail: "camwatch log read error".into(),
            peak: 0,
            ts: String::new(),
            age_s: 0.0,
            stale: true,
        };
    }
    let text = String::from_utf8_lossy(&buf);
    for line in text.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() || !trimmed.starts_with('{') {
            continue;
        }
        let Ok(v) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        let Some(verdict_str) = v.get("verdict").and_then(|x| x.as_str()) else {
            // Skip non-verdict event lines such as {"event": "baseline", ...}
            continue;
        };
        let detail = v
            .get("detail")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let peak = v.get("peak").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let ts = v
            .get("ts")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let record_ms = parse_iso8601_ms(&ts).or(mtime_ms);
        let (age_s, stale) = match record_ms {
            Some(rms) => {
                let raw_age = now_ms_val.saturating_sub(rms) as f64 / 1000.0;
                let rounded = (raw_age * 10.0).round() / 10.0;
                (rounded, raw_age > CAM_STALE_AFTER_SECS)
            }
            None => (0.0, true),
        };
        return CamTelemetry {
            verdict: verdict_str.to_string(),
            detail,
            peak,
            ts,
            age_s,
            stale,
        };
    }
    CamTelemetry {
        verdict: "NO SIGNAL".into(),
        detail: "no verdict in camwatch log".into(),
        peak: 0,
        ts: String::new(),
        age_s: 0.0,
        stale: true,
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Shared handle to the live snapshot. Locks are held only for field copies.
#[derive(Clone, Debug, Default)]
pub struct SharedLive(Arc<Mutex<LiveTelemetry>>);

impl SharedLive {
    pub fn new(usb_allowed: bool) -> Self {
        Self(Arc::new(Mutex::new(LiveTelemetry {
            usb_allowed,
            ..LiveTelemetry::default()
        })))
    }

    fn update(&self, f: impl FnOnce(&mut LiveTelemetry)) {
        if let Ok(mut t) = self.0.lock() {
            f(&mut t);
            t.updated_at_ms = Some(now_ms());
        }
    }

    /// Fresh session: clear counters and read-backs, keep the last error and
    /// the since-start drop record.
    pub fn reset_for_connect(&self) {
        self.update(|t| {
            let last_drop_emission_secs = t.thermal.last_drop_emission_secs;
            let last_drop_duty_load_secs = t.thermal.last_drop_duty_load_secs;
            *t = LiveTelemetry {
                usb_allowed: t.usb_allowed,
                last_usb_error: t.last_usb_error.take(),
                last_usb_error_at_ms: t.last_usb_error_at_ms,
                usb_drops: t.usb_drops,
                idle_ms_before_fault: t.idle_ms_before_fault,
                thermal: ThermalAdvisory {
                    last_drop_emission_secs,
                    last_drop_duty_load_secs,
                    ..ThermalAdvisory::default()
                },
                ..LiveTelemetry::default()
            };
        });
    }

    /// A USB fault ended an open session `idle_ms` after the previous
    /// successful transfer. Returns the new `usb_drops`.
    pub fn record_drop(&self, idle_ms: Option<u64>) -> u64 {
        let mut drops = 0;
        self.update(|t| {
            t.usb_drops += 1;
            t.idle_ms_before_fault = idle_ms;
            t.thermal.last_drop_emission_secs = Some(t.thermal.continuous_emission_secs);
            t.thermal.last_drop_duty_load_secs =
                Some((t.thermal.duty_load_secs * 10.0).round() / 10.0);
            drops = t.usb_drops;
        });
        drops
    }

    pub fn set_connected(&self, connected: bool) {
        self.update(|t| t.usb_connected = connected);
    }

    /// A `CMD_GET_OUTPUT` (0x81) read-back from the safety path.
    pub fn set_cube_output(&self, enabled: bool) {
        self.update(|t| t.cube_output_enabled = Some(enabled));
    }

    /// T65: the engine blanked or disarmed output. From this instant the
    /// safety filter sends only blanked samples, so stop showing the last lit
    /// frame. `cube_output_enabled` is left to the `0x81` read-back.
    pub fn output_blanked(&self) {
        self.update(|t| {
            t.last_frame_lit = 0;
            t.lit_fraction = 0.0;
            (t.peak_r, t.peak_g, t.peak_b) = (0, 0, 0);
            t.thermal.continuous_emission_secs = 0;
            t.thermal.unexpected_output_drop = false;
            let (level, advisory) = compute_thermal_advisory(0, false);
            t.thermal.level = level;
            t.thermal.advisory = advisory;
        });
    }

    pub fn record_error(&self, msg: &str) {
        self.update(|t| {
            t.last_usb_error = Some(msg.to_string());
            t.last_usb_error_at_ms = Some(now_ms());
        });
    }

    /// T155: the outcome of one keep-alive status read. A success fills the
    /// cube fields as a streaming read-back does (not `ring_draining`, which
    /// needs the stream) and counts the read; a failure is recorded like
    /// every status read-back failure, in `last_usb_error` only. Never
    /// touches output, the session or the drop count.
    pub fn record_keepalive(&self, result: Result<CubeStatus, String>) {
        match result {
            Ok(st) => self.update(|t| {
                apply_cube_status(t, st);
                t.keepalive_reads += 1;
                t.keepalive_last_at_ms = Some(now_ms());
            }),
            Err(e) => self.record_error(&format!("{STATUS_READ_FAILED} (keep-alive): {e}")),
        }
    }

    /// Snapshot with the verdict and ages filled in for `now`.
    pub fn snapshot_at(&self, now: u64) -> LiveTelemetry {
        let mut t = self.0.lock().map(|g| g.clone()).unwrap_or_default();
        t.data_age_ms = t.last_write_at_ms.map(|w| now.saturating_sub(w));
        t.last_usb_error_age_ms = t.last_usb_error_at_ms.map(|e| now.saturating_sub(e));
        t.keepalive_last_ms_ago = t.keepalive_last_at_ms.map(|k| now.saturating_sub(k));
        let (line, fault) = verdict(&t, t.data_age_ms);
        t.verdict = line.to_string();
        t.fault = fault;
        t
    }

    pub fn snapshot(&self) -> LiveTelemetry {
        self.snapshot_at(now_ms())
    }
}

/// Per-session recorder owned by the USB backend (lives on the streaming
/// thread, so it needs no lock of its own).
#[derive(Debug)]
pub struct LiveRecorder {
    live: SharedLive,
    frames: u64,
    samples: u64,
    window_start: Option<Instant>,
    window_samples: u64,
    window_peak: (u8, u8, u8),
    prev_window_peak: (u8, u8, u8),
    last_status_read: Option<Instant>,
    prev_ring_free: Option<u32>,
    samples_since_read: u64,
    /// T171: start of the current continuous lit-emission run (None when dark).
    emission_start: Option<Instant>,
    /// T171: timestamp of previous write for brightness-weighted duty integration.
    last_write_instant: Option<Instant>,
    /// T171: cumulative brightness-weighted duty load (equivalent full-white secs).
    duty_load_secs: f64,
    /// T171: previous 0x81 output flag observed while streaming.
    prev_cube_output_enabled: Option<bool>,
    /// T171: set if 0x81 flips 1 -> 0 unexpectedly while streaming lit output.
    unexpected_output_drop: bool,
}

impl LiveRecorder {
    pub fn new(live: SharedLive) -> Self {
        Self {
            live,
            frames: 0,
            samples: 0,
            window_start: None,
            window_samples: 0,
            window_peak: (0, 0, 0),
            prev_window_peak: (0, 0, 0),
            last_status_read: None,
            prev_ring_free: None,
            samples_since_read: 0,
            emission_start: None,
            last_write_instant: None,
            duty_load_secs: 0.0,
            prev_cube_output_enabled: None,
            unexpected_output_drop: false,
        }
    }

    pub fn live(&self) -> &SharedLive {
        &self.live
    }

    /// Start of a new USB session.
    pub fn connected(&mut self) {
        *self = Self::new(self.live.clone());
        self.live.reset_for_connect();
        self.live.set_connected(true);
    }

    /// Record one successful USB data write.
    pub fn record_write(&mut self, samples: &[LaserCubeUsbSample], now: Instant) {
        let mut lit = 0u64;
        let mut rgb_sum = 0u64;
        let (mut r, mut g, mut b) = (0u8, 0u8, 0u8);
        for s in samples {
            let (sr, sg, sb) = (s.red(), s.green(), s.blue());
            if sr > 0 || sg > 0 || sb > 0 {
                lit += 1;
                rgb_sum += u64::from(sr) + u64::from(sg) + u64::from(sb);
            }
            r = r.max(sr);
            g = g.max(sg);
            b = b.max(sb);
        }
        let n = samples.len() as u64;
        // T171: update continuous-emission timer and brightness-weighted duty load.
        let continuous_secs = if lit > 0 {
            let start = *self.emission_start.get_or_insert(now);
            if let Some(prev) = self.last_write_instant {
                let dt = now.saturating_duration_since(prev).as_secs_f64().min(5.0);
                let avg_rgb = if n == 0 {
                    0.0
                } else {
                    rgb_sum as f64 / (n as f64 * 3.0 * 255.0)
                };
                self.duty_load_secs += dt * avg_rgb;
            }
            now.saturating_duration_since(start).as_secs()
        } else {
            self.emission_start = None;
            0
        };
        self.last_write_instant = Some(now);
        let duty_load_rounded = (self.duty_load_secs * 10.0).round() / 10.0;
        let (thermal_level, thermal_advisory) =
            compute_thermal_advisory(continuous_secs, self.unexpected_output_drop);
        let unexpected_drop = self.unexpected_output_drop;

        self.frames += 1;
        self.samples += n;
        self.window_samples += n;
        self.samples_since_read += n;
        self.window_peak = (
            self.window_peak.0.max(r),
            self.window_peak.1.max(g),
            self.window_peak.2.max(b),
        );
        let start = *self.window_start.get_or_insert(now);
        let elapsed = now.saturating_duration_since(start);
        let rolled = elapsed >= WINDOW;
        let mut rate = None;
        if rolled {
            rate = Some(self.window_samples as f64 / elapsed.as_secs_f64());
            self.prev_window_peak = self.window_peak;
            self.window_peak = (0, 0, 0);
            self.window_samples = 0;
            self.window_start = Some(now);
        }
        let peak = (
            self.window_peak.0.max(self.prev_window_peak.0),
            self.window_peak.1.max(self.prev_window_peak.1),
            self.window_peak.2.max(self.prev_window_peak.2),
        );
        let (frames, total) = (self.frames, self.samples);
        let wall = now_ms();
        self.live.update(|t| {
            t.frames_sent = frames;
            t.samples_sent = total;
            t.last_frame_samples = n;
            t.last_frame_lit = lit;
            t.lit_fraction = if n == 0 { 0.0 } else { lit as f64 / n as f64 };
            (t.peak_r, t.peak_g, t.peak_b) = peak;
            if let Some(rate) = rate {
                t.samples_per_sec = rate;
            }
            t.last_write_at_ms = Some(wall);
            t.thermal.continuous_emission_secs = continuous_secs;
            t.thermal.duty_load_secs = duty_load_rounded;
            t.thermal.level = thermal_level;
            t.thermal.unexpected_output_drop = unexpected_drop;
            t.thermal.advisory = thermal_advisory;
        });
        if rolled {
            let line = console_line(&self.live.snapshot());
            println!("{line}");
            log::info!("{line}");
        }
    }

    /// True when a status read-back is due.
    pub fn status_due(&self, now: Instant) -> bool {
        self.last_status_read
            .is_none_or(|t| now.saturating_duration_since(t) >= STATUS_READ_INTERVAL)
    }

    /// Record the outcome of a read-only status read-back.
    pub fn record_status(&mut self, result: Result<CubeStatus, String>, now: Instant) {
        self.last_status_read = Some(now);
        match result {
            Ok(st) => {
                let draining = self.prev_ring_free.map(|prev| {
                    prev != st.ring_free
                        || (st.ring_free >= st.ring_capacity && self.samples_since_read > 0)
                });
                self.prev_ring_free = Some(st.ring_free);
                self.samples_since_read = 0;
                let flipped_off = self.prev_cube_output_enabled == Some(true)
                    && !st.output_enabled
                    && self.emission_start.is_some();
                self.prev_cube_output_enabled = Some(st.output_enabled);
                let mut raised_drop = false;
                self.live.update(|t| {
                    // Only flag an unexpected 0x81 1->0 flip when the engine has
                    // NOT blanked/disarmed output (`last_frame_lit > 0`).
                    if flipped_off && t.last_frame_lit > 0 {
                        t.thermal.unexpected_output_drop = true;
                        let (level, advisory) =
                            compute_thermal_advisory(t.thermal.continuous_emission_secs, true);
                        t.thermal.level = level;
                        t.thermal.advisory = advisory;
                        raised_drop = true;
                    }
                    apply_cube_status(t, st);
                    if draining.is_some() {
                        t.ring_draining = draining;
                    }
                });
                if raised_drop {
                    self.unexpected_output_drop = true;
                }
            }
            Err(e) => self.live.record_error(&format!("{STATUS_READ_FAILED}: {e}")),
        }
    }
}

/// Prefix of every failed status read-back in `last_usb_error`.
const STATUS_READ_FAILED: &str = "cube status read-back failed";

/// What one status read-back reported, into the snapshot.
fn apply_cube_status(t: &mut LiveTelemetry, st: CubeStatus) {
    t.cube_output_enabled = Some(st.output_enabled);
    t.dac_rate = Some(st.dac_rate);
    t.ring_free = Some(st.ring_free);
    t.ring_capacity = Some(st.ring_capacity);
    t.dac_min = Some(st.min_dac_value);
    t.dac_max = Some(st.max_dac_value);
    t.firmware = Some(st.firmware);
}

fn opt<T: std::fmt::Display>(v: Option<T>) -> String {
    v.map(|v| v.to_string()).unwrap_or_else(|| "?".to_string())
}

/// One compact console line, e.g.
/// `LIVE usb=on out=ON rate=25000 ring=512/768 drain=yes sps=25000 lit=42% rgb=(76,76,76) | <verdict>`
pub fn console_line(t: &LiveTelemetry) -> String {
    let out = match t.cube_output_enabled {
        Some(true) => "ON",
        Some(false) => "OFF",
        None => "?",
    };
    let drain = match t.ring_draining {
        Some(true) => "yes",
        Some(false) => "NO",
        None => "?",
    };
    let err = t
        .last_usb_error
        .as_deref()
        .map(|e| format!(" | last_err: {e}"))
        .unwrap_or_default();
    format!(
        "LIVE usb={} out={out} rate={} ring={}/{} drain={drain} sps={:.0} lit={:.0}% rgb=({},{},{}) | {}{err}",
        if t.usb_connected { "on" } else { "off" },
        opt(t.dac_rate),
        opt(t.ring_free),
        opt(t.ring_capacity),
        t.samples_per_sec,
        t.lit_fraction * 100.0,
        t.peak_r,
        t.peak_g,
        t.peak_b,
        t.verdict
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn connected_lit() -> LiveTelemetry {
        LiveTelemetry {
            usb_allowed: true,
            usb_connected: true,
            cube_output_enabled: Some(true),
            peak_r: 40,
            ring_draining: Some(true),
            ..LiveTelemetry::default()
        }
    }

    #[test]
    fn verdict_simulator() {
        let t = LiveTelemetry::default();
        assert_eq!(verdict(&t, None), (V_SIMULATOR, false));
    }

    #[test]
    fn verdict_not_connected() {
        let t = LiveTelemetry { usb_connected: false, ..connected_lit() };
        assert_eq!(verdict(&t, Some(10)), (V_NOT_CONNECTED, false));
    }

    #[test]
    fn verdict_no_data_is_a_fault() {
        let t = connected_lit();
        assert_eq!(verdict(&t, None), (V_NO_DATA, true));
        assert_eq!(verdict(&t, Some(STALE_AFTER_MS + 1)), (V_NO_DATA, true));
    }

    #[test]
    fn verdict_output_off() {
        let t = LiveTelemetry { cube_output_enabled: Some(false), ..connected_lit() };
        assert_eq!(verdict(&t, Some(10)), (V_OUTPUT_OFF, false));
        // Disarmed sends no data at all; that is not a stalled stream.
        assert_eq!(verdict(&t, None), (V_OUTPUT_OFF, false));
    }

    #[test]
    fn verdict_black() {
        let t = LiveTelemetry { peak_r: 0, ..connected_lit() };
        assert_eq!(verdict(&t, Some(10)), (V_BLACK, false));
    }

    #[test]
    fn verdict_waiting_for_readback() {
        let t = LiveTelemetry { ring_draining: None, cube_output_enabled: None, ..connected_lit() };
        assert_eq!(verdict(&t, Some(10)), (V_WAITING, false));
    }

    #[test]
    fn verdict_buffer_stuck_is_a_fault() {
        let t = LiveTelemetry { ring_draining: Some(false), ..connected_lit() };
        assert_eq!(verdict(&t, Some(10)), (V_STUCK, true));
    }

    #[test]
    fn verdict_consuming_points_at_hardware() {
        let (line, fault) = verdict(&connected_lit(), Some(10));
        assert_eq!(line, V_CONSUMING);
        assert!(!fault);
        assert!(line.contains("E-stop") && line.contains("green RESET button once"));
    }

    fn status(free: u32) -> CubeStatus {
        CubeStatus {
            output_enabled: true,
            dac_rate: 25_000,
            ring_free: free,
            ring_capacity: 768,
            min_dac_value: 0,
            max_dac_value: 4095,
            firmware: "3.7".into(),
        }
    }

    #[test]
    fn recorder_tracks_peaks_lit_fraction_and_draining() {
        let live = SharedLive::new(true);
        let mut rec = LiveRecorder::new(live.clone());
        rec.connected();
        let t0 = Instant::now();
        let frame = [
            LaserCubeUsbSample::new(0, 0, 200, 0, 0),
            LaserCubeUsbSample::new(0, 0, 0, 0, 0),
            LaserCubeUsbSample::new(0, 0, 0, 10, 99),
            LaserCubeUsbSample::blank(),
        ];
        rec.record_write(&frame, t0);
        let s = live.snapshot();
        assert!(s.usb_connected);
        assert_eq!((s.frames_sent, s.samples_sent), (1, 4));
        assert_eq!((s.peak_r, s.peak_g, s.peak_b), (200, 10, 99));
        assert!((s.lit_fraction - 0.5).abs() < 1e-9);
        assert_eq!(s.ring_draining, None);

        assert!(rec.status_due(t0));
        rec.record_status(Ok(status(500)), t0);
        assert!(!rec.status_due(t0 + Duration::from_millis(10)));
        rec.record_write(&frame, t0 + Duration::from_millis(100));
        rec.record_status(Ok(status(400)), t0 + Duration::from_millis(500));
        assert_eq!(live.snapshot().ring_draining, Some(true));
        rec.record_write(&frame, t0 + Duration::from_millis(600));
        rec.record_status(Ok(status(400)), t0 + Duration::from_millis(1000));
        let s = live.snapshot();
        assert_eq!(s.ring_draining, Some(false));
        assert_eq!(s.verdict, V_STUCK);
        assert!(s.fault);

        // A failed read-back only records the error.
        rec.record_status(Err("pipe".into()), t0 + Duration::from_millis(1500));
        let s = live.snapshot();
        assert!(s.last_usb_error.as_deref().unwrap().contains("pipe"));
        assert_eq!(s.ring_free, Some(400));
    }

    #[test]
    fn usb_drops_count_since_start_and_survive_reconnect() {
        let live = SharedLive::new(true);
        let s = live.snapshot();
        assert_eq!((s.usb_drops, s.idle_ms_before_fault), (0, None));
        assert_eq!(live.record_drop(Some(600_000)), 1);
        live.reset_for_connect();
        assert_eq!(live.record_drop(Some(512)), 2);
        live.reset_for_connect();
        let s = live.snapshot();
        assert_eq!((s.usb_drops, s.idle_ms_before_fault), (2, Some(512)));
        // Additive JSON fields on /api/live.
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["usb_drops"], 2);
        assert_eq!(json["idle_ms_before_fault"], 512);
    }

    #[test]
    fn recorder_window_rolls_rate() {
        let live = SharedLive::new(true);
        let mut rec = LiveRecorder::new(live.clone());
        rec.connected();
        let t0 = Instant::now();
        let frame = vec![LaserCubeUsbSample::blank(); 100];
        for i in 0..=10 {
            rec.record_write(&frame, t0 + Duration::from_millis(i * 100));
        }
        let s = live.snapshot();
        assert!((s.samples_per_sec - 1100.0).abs() < 1.0, "{}", s.samples_per_sec);
        assert_eq!(s.verdict, V_BLACK);
        assert!(console_line(&s).starts_with("LIVE usb=on"));
    }

    #[test]
    fn camwatch_tail_parses_latest_verdict_and_skips_baseline_events() {
        let dir = std::env::temp_dir().join(format!("lc-camwatch-test-{}", now_ms()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("camwatch.jsonl");
        let ts = "2026-12-17T14:10:00Z";
        let ts_ms = parse_iso8601_ms(ts).unwrap();
        let content = format!(
            "{{\"ts\":\"2026-12-17T14:09:50Z\",\"verdict\":\"DARK\",\"detail\":\"\",\"peak\":0}}\n\
             {{\"ts\":\"{ts}\",\"verdict\":\"LIGHT\",\"detail\":\"beam\",\"peak\":142}}\n\
             {{\"ts\":\"2026-12-17T14:10:01Z\",\"event\":\"baseline\",\"mask_px\":1200}}\n"
        );
        std::fs::write(&path, content).unwrap();

        let fresh = read_camwatch_tail(&path, ts_ms + 2_000);
        assert_eq!(fresh.verdict, "LIGHT");
        assert_eq!(fresh.detail, "beam");
        assert_eq!(fresh.peak, 142);
        assert_eq!(fresh.ts, ts);
        assert!((fresh.age_s - 2.0).abs() < 1e-6);
        assert!(!fresh.stale);

        let stale = read_camwatch_tail(&path, ts_ms + 6_500);
        assert!(stale.stale);
        assert!((stale.age_s - 6.5).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn combined_verdict_merges_fresh_cam_and_ignores_stale_or_absent() {
        let base = LiveTelemetry {
            usb_allowed: true,
            usb_connected: true,
            cube_output_enabled: Some(true),
            peak_g: 128,
            ring_draining: Some(true),
            ..LiveTelemetry::default()
        };

        // Absent cam keeps existing verdict.
        let (v, f, _) = combined_verdict(&base, Some(50), Some(10_000));
        assert_eq!(v, V_CONSUMING);
        assert!(!f);

        // Fresh LIGHT verdict.
        let mut with_light = base.clone();
        with_light.cam = Some(CamTelemetry {
            verdict: "LIGHT".into(),
            detail: "beam".into(),
            peak: 150,
            ts: "2026-12-17T14:10:00Z".into(),
            age_s: 1.0,
            stale: false,
        });
        let (v, f, _) = combined_verdict(&with_light, Some(50), Some(10_000));
        assert_eq!(v, V_CAM_LIGHT);
        assert!(!f);

        // Fresh DARK verdict warns to check physical arming controls.
        let mut with_dark = base.clone();
        with_dark.cam = Some(CamTelemetry {
            verdict: "DARK".into(),
            detail: String::new(),
            peak: 0,
            ts: "2026-12-17T14:10:00Z".into(),
            age_s: 1.5,
            stale: false,
        });
        let (v, f, latched) = combined_verdict(&with_dark, Some(50), Some(1_000));
        assert_eq!(v, V_CAM_DARK, "under 3 s of light: still checking");
        assert!(!f && !latched);

        // Stale cam falls back to USB-only consuming verdict.
        let mut with_stale = with_dark.clone();
        with_stale.cam.as_mut().unwrap().stale = true;
        with_stale.cam.as_mut().unwrap().age_s = 8.0;
        let (v, f, _) = combined_verdict(&with_stale, Some(50), Some(10_000));
        assert_eq!(v, V_CONSUMING);
        assert!(!f);
    }

    fn dark_cam(age_s: f64) -> CamTelemetry {
        CamTelemetry {
            verdict: "DARK".into(),
            detail: String::new(),
            peak: 0,
            ts: String::new(),
            age_s,
            stale: false,
        }
    }

    #[test]
    fn latched_after_three_seconds_of_dark_camera_with_lit_data() {
        let t = LiveTelemetry { cam: Some(dark_cam(0.5)), ..connected_lit() };
        let (v, f, latched) = combined_verdict(&t, Some(10), Some(LATCH_AFTER_MS));
        assert_eq!(v, V_LATCHED);
        assert!(latched && !f, "latch is advisory, never a fault");
        assert!(v.contains("green RESET button once") && v.contains("white light flashes twice"));

        // Under 3 s of light: still checking.
        let (v, _, latched) = combined_verdict(&t, Some(10), Some(LATCH_AFTER_MS - 1));
        assert_eq!(v, V_CAM_DARK);
        assert!(!latched);
    }

    #[test]
    fn latch_ignores_camera_frames_older_than_the_light() {
        // The newest DARK frame is 4 s old but the light started 3.5 s ago:
        // it says nothing about the current light.
        let t = LiveTelemetry { cam: Some(dark_cam(4.0)), ..connected_lit() };
        let (v, _, latched) = combined_verdict(&t, Some(10), Some(3_500));
        assert_eq!(v, V_CAM_DARK);
        assert!(!latched);
    }

    #[test]
    fn latch_needs_a_fresh_camera_and_lit_data() {
        // No camera: USB-only verdict, never latched.
        let (v, _, latched) = combined_verdict(&connected_lit(), Some(10), Some(60_000));
        assert_eq!(v, V_CONSUMING);
        assert!(!latched);
        // Stale camera: same.
        let mut stale = dark_cam(9.0);
        stale.stale = true;
        let t = LiveTelemetry { cam: Some(stale), ..connected_lit() };
        assert!(!combined_verdict(&t, Some(10), Some(60_000)).2);
        // Black data: not latched even with a dark camera.
        let t = LiveTelemetry { cam: Some(dark_cam(0.5)), peak_r: 0, ..connected_lit() };
        let (v, _, latched) = combined_verdict(&t, Some(10), Some(60_000));
        assert_eq!(v, V_BLACK);
        assert!(!latched);
        // Camera sees light: not latched.
        let mut light = dark_cam(0.5);
        light.verdict = "LIGHT(beam)".into();
        let t = LiveTelemetry { cam: Some(light), ..connected_lit() };
        assert!(!combined_verdict(&t, Some(10), Some(60_000)).2);
    }

    #[test]
    fn lit_clock_counts_while_flowing_and_resets() {
        let c = LitClock::default();
        assert_eq!(c.observe(true, 1_000), Some(0));
        assert_eq!(c.observe(true, 4_500), Some(3_500));
        assert_eq!(c.observe(false, 5_000), None);
        assert_eq!(c.observe(true, 6_000), Some(0));
        assert!(lit_data_flowing(&connected_lit(), Some(10)));
        assert!(!lit_data_flowing(&LiveTelemetry { peak_r: 0, ..connected_lit() }, Some(10)));
    }

    #[test]
    fn sensors_no_camera_and_camwatch_log() {
        assert_eq!(NoCamera.read(0), None);
        let missing = CamwatchLog { path: std::env::temp_dir().join("lc-no-such-camwatch.jsonl") };
        let r = missing.read(0).unwrap();
        assert!(r.stale);
    }

    #[test]
    fn t171_thermal_timer_notices_at_3_5h_and_warns_at_4h_with_simulated_clock() {
        let live = SharedLive::new(true);
        let mut rec = LiveRecorder::new(live.clone());
        rec.connected();

        let lit_sample = LaserCubeUsbSample::new(2048, 2048, 255, 255, 255);
        let dark_sample = LaserCubeUsbSample::new(2048, 2048, 0, 0, 0);
        let lit_frame = vec![lit_sample; 64];
        let dark_frame = vec![dark_sample; 64];
        let t0 = Instant::now();

        rec.record_write(&lit_frame, t0);
        assert_eq!(live.snapshot().thermal.level, ThermalLevel::Normal);
        assert_eq!(live.snapshot().thermal.advisory, None);

        // Just before 3.5 h -> still Normal
        rec.record_write(&lit_frame, t0 + Duration::from_secs(THERMAL_NOTICE_SECS - 1));
        assert_eq!(live.snapshot().thermal.level, ThermalLevel::Normal);

        // At 3.5 h -> Notice
        rec.record_write(&lit_frame, t0 + Duration::from_secs(THERMAL_NOTICE_SECS));
        let s = live.snapshot();
        assert_eq!(s.thermal.level, ThermalLevel::Notice);
        assert!(s.thermal.advisory.as_deref().unwrap().contains("3.5 h"));

        // At 4.0 h -> Warning
        rec.record_write(&lit_frame, t0 + Duration::from_secs(THERMAL_WARN_SECS));
        let s = live.snapshot();
        assert_eq!(s.thermal.level, ThermalLevel::Warning);
        assert!(s.thermal.advisory.as_deref().unwrap().contains("4 h"));

        // Output bytes are never modified (record_write is read-only)
        assert_eq!(lit_frame[0].red(), 255);
        assert_eq!(lit_frame[0].green(), 255);
        assert_eq!(lit_frame[0].blue(), 255);

        // Mid-show USB drop records continuous emission duration and duty load,
        // and both survive reconnect for post-show triage.
        live.record_drop(Some(500));
        let dropped = live.snapshot();
        assert_eq!(dropped.thermal.last_drop_emission_secs, Some(THERMAL_WARN_SECS));
        assert!(dropped.thermal.last_drop_duty_load_secs.unwrap() > 0.0);
        live.reset_for_connect();
        assert_eq!(
            live.snapshot().thermal.last_drop_emission_secs,
            Some(THERMAL_WARN_SECS)
        );

        // Dark frame resets continuous emission timer back to Normal
        rec.record_write(&dark_frame, t0 + Duration::from_secs(THERMAL_WARN_SECS + 10));
        assert_eq!(live.snapshot().thermal.continuous_emission_secs, 0);
        assert_eq!(live.snapshot().thermal.level, ThermalLevel::Normal);
    }

    #[test]
    fn t171_mid_stream_0x81_flip_raises_advisory_flag_but_intentional_blank_does_not() {
        let live = SharedLive::new(true);
        let mut rec = LiveRecorder::new(live.clone());
        rec.connected();

        let lit_frame = vec![LaserCubeUsbSample::new(2048, 2048, 0, 255, 0); 64];
        let t0 = Instant::now();
        rec.record_write(&lit_frame, t0);

        let st_on = CubeStatus {
            output_enabled: true,
            dac_rate: 25_000,
            ring_free: 500,
            ring_capacity: 768,
            min_dac_value: 0,
            max_dac_value: 4095,
            firmware: "3.7".into(),
        };
        let st_off = CubeStatus { output_enabled: false, ..st_on.clone() };

        rec.record_status(Ok(st_on.clone()), t0 + Duration::from_millis(400));
        assert!(!live.snapshot().thermal.unexpected_output_drop);

        // Unexpected mid-stream 0x81 1->0 flip while lit frames are flowing
        rec.record_status(Ok(st_off.clone()), t0 + Duration::from_millis(800));
        let s = live.snapshot();
        assert!(s.thermal.unexpected_output_drop);
        assert_eq!(s.thermal.level, ThermalLevel::Warning);
        assert!(s.thermal.advisory.as_deref().unwrap().contains("0x81"));

        // Intentional engine blank/disarm clears the flag and does not re-trigger it
        live.output_blanked();
        assert!(!live.snapshot().thermal.unexpected_output_drop);
        rec.record_status(Ok(st_on), t0 + Duration::from_millis(1200));
        rec.record_status(Ok(st_off), t0 + Duration::from_millis(1600));
        assert!(!live.snapshot().thermal.unexpected_output_drop);
    }
}
