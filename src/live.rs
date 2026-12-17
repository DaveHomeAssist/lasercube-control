//! Live monitor: structured, read-only telemetry about what the LaserCube is
//! actually doing, plus one plain-English verdict for the operator.
//!
//! The USB backend updates a shared [`LiveTelemetry`] snapshot while it
//! streams (every write records counters; about every 400 ms it reads the
//! cube's status back). Nothing here ever sends a command that changes output:
//! a failed read-back only records the error.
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
    "Sending light, cube consuming — if you see nothing: keys ON, E-stop OUT, interlock re-armed (GREEN button twice)?";
pub const V_CAM_LIGHT: &str = "Sending light, cam sees LIGHT";
pub const V_CAM_DARK: &str =
    "Sending light, cam sees nothing (check keys, E-stop, GREEN arm button)";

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
    /// Unix ms of the last update (write or read-back).
    pub updated_at_ms: Option<u64>,
    /// Unix ms of the last USB data write, and its age when served.
    pub last_write_at_ms: Option<u64>,
    pub data_age_ms: Option<u64>,
    /// Latest camera verdict from `--camwatch-log` (absent unless configured).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cam: Option<CamTelemetry>,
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

/// Verdict enriched with the camera feed when `--camwatch-log` is configured.
/// When output is ON and lit bytes are flowing, merges the fresh camera verdict.
pub fn combined_verdict(t: &LiveTelemetry, data_age_ms: Option<u64>) -> (String, bool) {
    let (base, fault) = verdict(t, data_age_ms);
    if matches!(base, V_CONSUMING | V_WAITING) {
        if let Some(cam) = &t.cam {
            if !cam.stale {
                if cam.verdict.starts_with("LIGHT") {
                    return (V_CAM_LIGHT.to_string(), false);
                }
                if cam.verdict == "DARK" {
                    return (V_CAM_DARK.to_string(), false);
                }
                return (format!("Sending light, cam: {}", cam.verdict), false);
            }
        }
    }
    (base.to_string(), fault)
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

    /// Fresh session: clear counters and read-backs, keep the last error.
    pub fn reset_for_connect(&self) {
        self.update(|t| {
            *t = LiveTelemetry {
                usb_allowed: t.usb_allowed,
                last_usb_error: t.last_usb_error.take(),
                last_usb_error_at_ms: t.last_usb_error_at_ms,
                ..LiveTelemetry::default()
            };
        });
    }

    pub fn set_connected(&self, connected: bool) {
        self.update(|t| t.usb_connected = connected);
    }

    /// A `CMD_GET_OUTPUT` (0x81) read-back from the safety path.
    pub fn set_cube_output(&self, enabled: bool) {
        self.update(|t| t.cube_output_enabled = Some(enabled));
    }

    pub fn record_error(&self, msg: &str) {
        self.update(|t| {
            t.last_usb_error = Some(msg.to_string());
            t.last_usb_error_at_ms = Some(now_ms());
        });
    }

    /// Snapshot with the verdict and ages filled in for `now`.
    pub fn snapshot_at(&self, now: u64) -> LiveTelemetry {
        let mut t = self.0.lock().map(|g| g.clone()).unwrap_or_default();
        t.data_age_ms = t.last_write_at_ms.map(|w| now.saturating_sub(w));
        t.last_usb_error_age_ms = t.last_usb_error_at_ms.map(|e| now.saturating_sub(e));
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
        let (mut r, mut g, mut b) = (0u8, 0u8, 0u8);
        for s in samples {
            let (sr, sg, sb) = (s.red(), s.green(), s.blue());
            if sr > 0 || sg > 0 || sb > 0 {
                lit += 1;
            }
            r = r.max(sr);
            g = g.max(sg);
            b = b.max(sb);
        }
        let n = samples.len() as u64;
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
                self.live.update(|t| {
                    t.cube_output_enabled = Some(st.output_enabled);
                    t.dac_rate = Some(st.dac_rate);
                    t.ring_free = Some(st.ring_free);
                    t.ring_capacity = Some(st.ring_capacity);
                    if draining.is_some() {
                        t.ring_draining = draining;
                    }
                    t.dac_min = Some(st.min_dac_value);
                    t.dac_max = Some(st.max_dac_value);
                    t.firmware = Some(st.firmware);
                });
            }
            Err(e) => self
                .live
                .record_error(&format!("cube status read-back failed: {e}")),
        }
    }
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
        assert!(line.contains("E-stop") && line.contains("interlock") && line.contains("GREEN"));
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
        let (v, f) = combined_verdict(&base, Some(50));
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
        let (v, f) = combined_verdict(&with_light, Some(50));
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
        let (v, f) = combined_verdict(&with_dark, Some(50));
        assert_eq!(v, V_CAM_DARK);
        assert!(!f);

        // Stale cam falls back to USB-only consuming verdict.
        let mut with_stale = with_dark.clone();
        with_stale.cam.as_mut().unwrap().stale = true;
        with_stale.cam.as_mut().unwrap().age_s = 8.0;
        let (v, f) = combined_verdict(&with_stale, Some(50));
        assert_eq!(v, V_CONSUMING);
        assert!(!f);
    }
}
