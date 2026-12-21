//! Bug reporting, diagnostics and the 60-second flight recorder (v1).
//!
//! Three tiers, kept separate on purpose:
//! 1. A rolling in-memory window of the last 60 seconds.
//! 2. Frozen snapshots: operator drafts and automatic fault captures.
//! 3. Disk-backed report history that survives engine restarts.
//!
//! Nothing here arms, talks to USB, or infers physical safety from software
//! state. CPU and memory are sampled on a background thread, never on the
//! laser feeder. Frontend telemetry uses a bounded try-lock queue that drops
//! or coalesces under pressure.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, TryLockError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Rolling window length.
pub const WINDOW: Duration = Duration::from_secs(60);
/// Maximum saved reports.
pub const MAX_REPORTS: usize = 50;
/// Maximum bytes of saved report files.
pub const MAX_BYTES: u64 = 50 * 1024 * 1024;
/// Bounded automatic in-memory fault snapshots.
pub const MAX_FAULT_SNAPSHOTS: usize = 8;
/// Bounded frontend / engine event queue.
pub const QUEUE_CAP: usize = 256;
/// Maximum events kept in the rolling window.
pub const MAX_WINDOW_EVENTS: usize = 512;
/// Maximum samples kept in the rolling window (1 Hz for 60 s, with slack).
pub const MAX_WINDOW_SAMPLES: usize = 90;
/// Screenshot payload cap (decoded bytes).
pub const MAX_SCREENSHOT_BYTES: usize = 1_500_000;
/// How stale a physical observation is after this many milliseconds.
pub const PHYSICAL_STALE_MS: u64 = 30_000;
/// Frontend error burst that triggers an automatic fault snapshot.
pub const FRONTEND_BURST: u32 = 5;
/// Burst window.
pub const FRONTEND_BURST_WINDOW: Duration = Duration::from_secs(10);

pub const ENV_REPORT_DIR: &str = "LASERCUBE_REPORT_DIR";
pub const ENV_HOST_ALIAS: &str = "LASERCUBE_HOST_ALIAS";

/// One telemetry sample. Built off the feeder thread.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlightSample {
    pub unix_ms: u64,
    pub output_state: String,
    pub op_mode: String,
    pub pps: u32,
    pub point_count: usize,
    pub est_fps: f64,
    pub frame_build_us: u64,
    pub heartbeat_age_ms: u64,
    pub allow_usb: bool,
    pub usb_connected: bool,
    pub cpu_pct: Option<f32>,
    pub rss_bytes: Option<u64>,
}

/// One recorded event (engine or frontend).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlightEvent {
    pub unix_ms: u64,
    pub source: String,
    pub kind: String,
    pub message: String,
}

/// Physical verification. Never inferred from USB or software output state.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PhysicalCheck {
    pub source: String,
    pub observation: String,
    pub timestamp_unix_ms: Option<u64>,
    pub age_ms: Option<u64>,
    pub stale: bool,
}

impl Default for PhysicalCheck {
    fn default() -> Self {
        Self {
            source: "none".into(),
            observation: "not recorded".into(),
            timestamp_unix_ms: None,
            age_ms: None,
            stale: true,
        }
    }
}

impl PhysicalCheck {
    pub fn with_age(mut self, now_ms: u64) -> Self {
        self.age_ms = self.timestamp_unix_ms.map(|t| now_ms.saturating_sub(t));
        self.stale = match self.age_ms {
            Some(age) => age > PHYSICAL_STALE_MS,
            None => true,
        };
        self
    }
}

/// Frozen in-memory capture of the rolling window plus context.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrozenSnapshot {
    pub frozen_at_unix_ms: u64,
    pub reason: String,
    pub trigger: String,
    pub samples: Vec<FlightSample>,
    pub events: Vec<FlightEvent>,
    pub physical: PhysicalCheck,
    pub engine: Value,
    pub frontend_dropped: u64,
    pub frontend_coalesced: u64,
}

/// Saved report metadata for the history list.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReportMeta {
    pub id: String,
    pub created_unix_ms: u64,
    pub title: String,
    pub pinned: bool,
    pub sent: bool,
    pub bytes: u64,
    pub trigger: String,
}

/// Full saved report.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BugReport {
    pub format: String,
    pub version: u32,
    pub id: String,
    pub created_unix_ms: u64,
    pub host_alias: String,
    pub title: String,
    pub description: String,
    pub pinned: bool,
    pub sent: bool,
    pub include_show_payloads: bool,
    pub screenshot_attached: bool,
    pub screenshot_mime: Option<String>,
    pub screenshot_b64: Option<String>,
    pub physical: PhysicalCheck,
    pub snapshot: FrozenSnapshot,
    pub redacted: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexFile {
    reports: Vec<ReportMeta>,
}

#[derive(Clone, Debug, Default)]
struct QueueStats {
    dropped: u64,
    coalesced: u64,
}

struct Inner {
    samples: VecDeque<FlightSample>,
    events: VecDeque<FlightEvent>,
    faults: VecDeque<FrozenSnapshot>,
    physical: PhysicalCheck,
    last_sys: SystemSample,
    frontend_errors: VecDeque<Instant>,
    queue_stats: QueueStats,
    pending: VecDeque<FlightEvent>,
}

#[derive(Clone, Debug, Default)]
struct SystemSample {
    cpu_pct: Option<f32>,
    rss_bytes: Option<u64>,
}

/// Shared flight recorder and report store.
pub struct FlightRecorder {
    inner: Mutex<Inner>,
    dir: Mutex<PathBuf>,
    alias: Mutex<String>,
    persist: Mutex<bool>,
    seq: AtomicU64,
}

impl Default for FlightRecorder {
    fn default() -> Self {
        Self::new(default_report_dir(), None, false)
    }
}

impl FlightRecorder {
    pub fn new(dir: PathBuf, alias: Option<String>, persist: bool) -> Self {
        let alias = resolve_alias(&dir, alias.as_deref());
        let rec = Self {
            inner: Mutex::new(Inner {
                samples: VecDeque::new(),
                events: VecDeque::new(),
                faults: VecDeque::new(),
                physical: PhysicalCheck::default(),
                last_sys: SystemSample::default(),
                frontend_errors: VecDeque::new(),
                queue_stats: QueueStats::default(),
                pending: VecDeque::new(),
            }),
            dir: Mutex::new(dir),
            alias: Mutex::new(alias),
            persist: Mutex::new(persist),
            seq: AtomicU64::new(1),
        };
        if persist {
            rec.load_history();
        }
        rec
    }

    pub fn configure(&self, dir: PathBuf, alias: Option<String>, persist: bool) {
        if persist {
            let _ = fs::create_dir_all(&dir);
        }
        let resolved = resolve_alias(&dir, alias.as_deref());
        *self.dir.lock().unwrap() = dir;
        *self.alias.lock().unwrap() = resolved;
        *self.persist.lock().unwrap() = persist;
        if persist {
            self.load_history();
        }
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.lock().unwrap().clone()
    }

    pub fn alias(&self) -> String {
        self.alias.lock().unwrap().clone()
    }

    /// Record a sample. Drops the oldest when the window is full. Never blocks
    /// the caller on disk.
    pub fn push_sample(&self, sample: FlightSample) {
        let mut g = self.inner.lock().unwrap();
        let cutoff = sample.unix_ms.saturating_sub(WINDOW.as_millis() as u64);
        g.samples.push_back(sample);
        while g.samples.front().is_some_and(|s| s.unix_ms < cutoff) || g.samples.len() > MAX_WINDOW_SAMPLES {
            g.samples.pop_front();
        }
    }

    /// Queue a frontend or engine event. Uses try_lock: if the recorder is
    /// busy the event is dropped and counted. Never waits.
    pub fn try_push_event(&self, event: FlightEvent) -> bool {
        match self.inner.try_lock() {
            Ok(mut g) => {
                Self::ingest_event(&mut g, event);
                true
            }
            Err(TryLockError::WouldBlock) => {
                // Best-effort drop counter: if even this lock is busy, skip.
                if let Ok(mut g) = self.inner.try_lock() {
                    g.queue_stats.dropped += 1;
                }
                false
            }
            Err(TryLockError::Poisoned(p)) => {
                let mut g = p.into_inner();
                Self::ingest_event(&mut g, event);
                true
            }
        }
    }

    fn ingest_event(g: &mut Inner, event: FlightEvent) {
        if g.pending.len() >= QUEUE_CAP {
            g.queue_stats.dropped += 1;
            g.pending.pop_front();
        }
        if let Some(last) = g.pending.back() {
            if last.source == event.source && last.kind == event.kind && last.message == event.message {
                g.queue_stats.coalesced += 1;
                return;
            }
        }
        g.pending.push_back(event.clone());
        let cutoff = event.unix_ms.saturating_sub(WINDOW.as_millis() as u64);
        g.events.push_back(event);
        while g.events.front().is_some_and(|e| e.unix_ms < cutoff) || g.events.len() > MAX_WINDOW_EVENTS {
            g.events.pop_front();
        }
        while g.pending.len() > QUEUE_CAP {
            g.pending.pop_front();
            g.queue_stats.dropped += 1;
        }
    }

    pub fn note_frontend_error(&self) -> bool {
        let now = Instant::now();
        let mut g = self.inner.lock().unwrap();
        g.frontend_errors.push_back(now);
        while g
            .frontend_errors
            .front()
            .is_some_and(|t| now.duration_since(*t) > FRONTEND_BURST_WINDOW)
        {
            g.frontend_errors.pop_front();
        }
        g.frontend_errors.len() as u32 >= FRONTEND_BURST
    }

    pub fn set_physical(&self, source: String, observation: String, timestamp_unix_ms: Option<u64>) {
        let now = now_ms();
        let ts = timestamp_unix_ms.unwrap_or(now);
        let mut g = self.inner.lock().unwrap();
        g.physical = PhysicalCheck {
            source: redact_text(&source),
            observation: redact_text(&observation),
            timestamp_unix_ms: Some(ts),
            age_ms: Some(now.saturating_sub(ts)),
            stale: now.saturating_sub(ts) > PHYSICAL_STALE_MS,
        };
    }

    pub fn physical(&self) -> PhysicalCheck {
        self.inner.lock().unwrap().physical.clone().with_age(now_ms())
    }

    pub fn set_system_sample(&self, cpu_pct: Option<f32>, rss_bytes: Option<u64>) {
        let mut g = self.inner.lock().unwrap();
        g.last_sys = SystemSample { cpu_pct, rss_bytes };
    }

    pub fn last_system(&self) -> (Option<f32>, Option<u64>) {
        let g = self.inner.lock().unwrap();
        (g.last_sys.cpu_pct, g.last_sys.rss_bytes)
    }

    pub fn queue_stats(&self) -> (u64, u64) {
        let g = self.inner.lock().unwrap();
        (g.queue_stats.dropped, g.queue_stats.coalesced)
    }

    pub fn freeze(&self, reason: &str, trigger: &str, engine: Value) -> FrozenSnapshot {
        let now = now_ms();
        let g = self.inner.lock().unwrap();
        FrozenSnapshot {
            frozen_at_unix_ms: now,
            reason: redact_text(reason),
            trigger: trigger.to_string(),
            samples: g.samples.iter().cloned().collect(),
            events: g.events.iter().cloned().collect(),
            physical: g.physical.clone().with_age(now),
            engine: redact_value(engine, false),
            frontend_dropped: g.queue_stats.dropped,
            frontend_coalesced: g.queue_stats.coalesced,
        }
    }

    /// Keep a bounded automatic fault snapshot so a report can still be filed
    /// after the rolling 60-second window expires.
    pub fn capture_fault(&self, trigger: &str, reason: &str, engine: Value) -> FrozenSnapshot {
        let snap = self.freeze(reason, trigger, engine);
        let mut g = self.inner.lock().unwrap();
        g.faults.push_back(snap.clone());
        while g.faults.len() > MAX_FAULT_SNAPSHOTS {
            g.faults.pop_front();
        }
        snap
    }

    pub fn latest_fault(&self) -> Option<FrozenSnapshot> {
        self.inner.lock().unwrap().faults.back().cloned()
    }

    pub fn fault_count(&self) -> usize {
        self.inner.lock().unwrap().faults.len()
    }

    pub fn status(&self) -> Value {
        let g = self.inner.lock().unwrap();
        json!({
            "window_secs": WINDOW.as_secs(),
            "samples": g.samples.len(),
            "events": g.events.len(),
            "fault_snapshots": g.faults.len(),
            "queue_dropped": g.queue_stats.dropped,
            "queue_coalesced": g.queue_stats.coalesced,
            "cpu_pct": g.last_sys.cpu_pct,
            "rss_bytes": g.last_sys.rss_bytes,
            "host_alias": self.alias(),
            "physical": g.physical.clone().with_age(now_ms()),
            "offline": true,
            "uploads": false,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_report(
        &self,
        title: &str,
        description: &str,
        include_show_payloads: bool,
        screenshot_b64: Option<String>,
        screenshot_mime: Option<String>,
        screenshot_approved: bool,
        use_fault: bool,
        engine: Value,
    ) -> Result<BugReport, String> {
        if screenshot_b64.is_some() && !screenshot_approved {
            return Err("screenshot must be previewed and approved before it is attached".into());
        }
        if let Some(b64) = screenshot_b64.as_deref() {
            if b64.len() > MAX_SCREENSHOT_BYTES * 2 {
                return Err("screenshot is too large".into());
            }
        }
        let snapshot = if use_fault {
            self.latest_fault()
                .unwrap_or_else(|| self.freeze("operator report", "operator", engine.clone()))
        } else {
            self.freeze("operator report", "operator", engine)
        };
        let mut snapshot = snapshot;
        snapshot.engine = redact_value(snapshot.engine, include_show_payloads);
        let created = now_ms();
        let id = self.next_id(created);
        let report = BugReport {
            format: "lasercube-bug-report".into(),
            version: 1,
            id: id.clone(),
            created_unix_ms: created,
            host_alias: self.alias(),
            title: redact_text(title),
            description: redact_text(description),
            pinned: false,
            sent: false,
            include_show_payloads,
            screenshot_attached: screenshot_b64.is_some(),
            screenshot_mime,
            screenshot_b64,
            physical: snapshot.physical.clone(),
            snapshot,
            redacted: true,
        };
        if *self.persist.lock().unwrap() {
            self.write_report(&report)?;
            self.enforce_retention()?;
        } else {
            self.write_report_memory_index(&report)?;
        }
        Ok(report)
    }

    fn write_report_memory_index(&self, report: &BugReport) -> Result<(), String> {
        // Tests and non-persist mode still keep files when a dir is set.
        let dir = self.dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        self.write_report(report)
    }

    pub fn list_reports(&self) -> Vec<ReportMeta> {
        self.read_index().reports
    }

    pub fn get_report(&self, id: &str) -> Result<BugReport, String> {
        if !valid_id(id) {
            return Err("invalid report id".into());
        }
        let path = self.dir().join(format!("{id}.json"));
        let raw = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        serde_json::from_str(&raw).map_err(|e| format!("corrupt report {id}: {e}"))
    }

    pub fn set_pinned(&self, id: &str, pinned: bool) -> Result<ReportMeta, String> {
        let mut report = self.get_report(id)?;
        report.pinned = pinned;
        self.write_report(&report)?;
        self.meta_of(&report)
    }

    pub fn set_sent(&self, id: &str, sent: bool) -> Result<ReportMeta, String> {
        let mut report = self.get_report(id)?;
        report.sent = sent;
        self.write_report(&report)?;
        self.meta_of(&report)
    }

    pub fn support_text(&self, id: &str) -> Result<String, String> {
        let r = self.get_report(id)?;
        Ok(format_support(&r))
    }

    fn meta_of(&self, report: &BugReport) -> Result<ReportMeta, String> {
        let bytes = serde_json::to_vec(report).map(|v| v.len() as u64).unwrap_or(0);
        Ok(ReportMeta {
            id: report.id.clone(),
            created_unix_ms: report.created_unix_ms,
            title: report.title.clone(),
            pinned: report.pinned,
            sent: report.sent,
            bytes,
            trigger: report.snapshot.trigger.clone(),
        })
    }

    fn next_id(&self, created_unix_ms: u64) -> String {
        let alias = sanitize_alias(&self.alias());
        let stamp = utc_stamp(created_unix_ms);
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let mut id = format!("{alias}-{stamp}-{seq:04}");
        let dir = self.dir();
        let mut n = 0u32;
        while dir.join(format!("{id}.json")).exists() {
            n += 1;
            id = format!("{alias}-{stamp}-{seq:04}-{n}");
        }
        id
    }

    fn write_report(&self, report: &BugReport) -> Result<(), String> {
        let dir = self.dir();
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let path = dir.join(format!("{}.json", report.id));
        let mut body = serde_json::to_string_pretty(report).map_err(|e| e.to_string())?;
        body.push('\n');
        atomic_write(&path, body.as_bytes())?;
        let mut index = self.read_index();
        if let Some(existing) = index.reports.iter_mut().find(|r| r.id == report.id) {
            *existing = self.meta_of(report)?;
        } else {
            index.reports.push(self.meta_of(report)?);
        }
        index.reports.sort_by_key(|r| r.created_unix_ms);
        self.write_index(&index)
    }

    fn write_index(&self, index: &IndexFile) -> Result<(), String> {
        let path = self.dir().join("index.json");
        let mut body = serde_json::to_string_pretty(index).map_err(|e| e.to_string())?;
        body.push('\n');
        atomic_write(&path, body.as_bytes())
    }

    fn read_index(&self) -> IndexFile {
        let path = self.dir().join("index.json");
        match fs::read_to_string(&path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_else(|_| self.rebuild_index()),
            Err(_) => self.rebuild_index(),
        }
    }

    fn rebuild_index(&self) -> IndexFile {
        let dir = self.dir();
        let mut reports = Vec::new();
        let Ok(entries) = fs::read_dir(&dir) else {
            return IndexFile { reports };
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            if path.file_name().and_then(|s| s.to_str()) == Some("index.json") {
                continue;
            }
            match fs::read_to_string(&path).ok().and_then(|raw| serde_json::from_str::<BugReport>(&raw).ok()) {
                Some(report) => {
                    if let Ok(meta) = self.meta_of(&report) {
                        reports.push(meta);
                    }
                }
                None => {
                    let corrupt = dir.join("corrupt");
                    let _ = fs::create_dir_all(&corrupt);
                    if let Some(name) = path.file_name() {
                        let _ = fs::rename(&path, corrupt.join(name));
                    }
                }
            }
        }
        reports.sort_by_key(|r| r.created_unix_ms);
        let index = IndexFile { reports };
        let _ = self.write_index(&index);
        index
    }

    fn load_history(&self) {
        let dir = self.dir();
        let _ = fs::create_dir_all(&dir);
        self.quarantine_corrupt();
        let _ = self.read_index();
    }

    fn quarantine_corrupt(&self) {
        let dir = self.dir();
        let Ok(entries) = fs::read_dir(&dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if name == "index.json" || name == "host-alias.json" {
                continue;
            }
            let corrupt = fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<BugReport>(&raw).ok())
                .is_none();
            if corrupt {
                let dest_dir = dir.join("corrupt");
                let _ = fs::create_dir_all(&dest_dir);
                let _ = fs::rename(&path, dest_dir.join(name));
            }
        }
    }

    fn enforce_retention(&self) -> Result<(), String> {
        loop {
            let mut index = self.read_index();
            let total_bytes: u64 = index.reports.iter().map(|r| r.bytes).sum();
            if index.reports.len() <= MAX_REPORTS && total_bytes <= MAX_BYTES {
                return Ok(());
            }
            let Some(victim) = index
                .reports
                .iter()
                .filter(|r| !r.pinned)
                .min_by(|a, b| a.created_unix_ms.cmp(&b.created_unix_ms).then(a.id.cmp(&b.id)))
                .cloned()
            else {
                return Err("report history is full of pinned reports".into());
            };
            let path = self.dir().join(format!("{}.json", victim.id));
            let _ = fs::remove_file(path);
            index.reports.retain(|r| r.id != victim.id);
            self.write_index(&index)?;
        }
    }
}

pub fn format_support(r: &BugReport) -> String {
    let mut out = String::new();
    out.push_str("Laser Live bug report\n");
    out.push_str(&format!("ID: {}\n", r.id));
    out.push_str(&format!("Host alias: {}\n", r.host_alias));
    out.push_str(&format!("Created (unix ms): {}\n", r.created_unix_ms));
    out.push_str(&format!("Title: {}\n", r.title));
    out.push_str(&format!("Pinned: {}\n", if r.pinned { "yes" } else { "no" }));
    out.push_str(&format!("Marked sent: {}\n", if r.sent { "yes" } else { "no" }));
    out.push_str(&format!("Trigger: {}\n", r.snapshot.trigger));
    let ts = r
        .physical
        .timestamp_unix_ms
        .map(|v| v.to_string())
        .unwrap_or_else(|| "none".into());
    let age = r
        .physical
        .age_ms
        .map(|v| format!("{v} ms"))
        .unwrap_or_else(|| "unknown".into());
    out.push_str(&format!(
        "Physical: source={} observation={} timestamp={} age={} stale={}\n",
        r.physical.source, r.physical.observation, ts, age, r.physical.stale
    ));
    out.push_str("Physical safety is not inferred from software or USB state.\n");
    out.push_str(&format!("Description:\n{}\n", r.description));
    out.push_str(&format!(
        "Window samples: {}  events: {}  screenshot: {}\n",
        r.snapshot.samples.len(),
        r.snapshot.events.len(),
        if r.screenshot_attached { "attached (reviewed)" } else { "none" }
    ));
    if let Some(last) = r.snapshot.samples.last() {
        out.push_str(&format!(
            "Last sample: state={} pps={} pts={} frame_build_us={} cpu_pct={} rss_bytes={}\n",
            last.output_state,
            last.pps,
            last.point_count,
            last.frame_build_us,
            last.cpu_pct.map(|v| format!("{v:.1}")).unwrap_or_else(|| "unknown".into()),
            last.rss_bytes.map(|v| v.to_string()).unwrap_or_else(|| "unknown".into())
        ));
    }
    out.push_str("Recent events:\n");
    for ev in r.snapshot.events.iter().rev().take(12) {
        out.push_str(&format!("- [{}] {} {}: {}\n", ev.unix_ms, ev.source, ev.kind, ev.message));
    }
    out.push_str("This report stayed on this machine. Nothing was uploaded.\n");
    redact_text(&out)
}

pub fn default_report_dir() -> PathBuf {
    if let Some(p) = std::env::var_os(ENV_REPORT_DIR) {
        return PathBuf::from(p);
    }
    #[cfg(test)]
    {
        std::env::temp_dir().join(format!("lasercube-reports-test-{}", std::process::id()))
    }
    #[cfg(not(test))]
    {
        user_data_dir().join("reports")
    }
}

pub fn user_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        home_dir().join("Library/Application Support/lasercube-control")
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(p) = std::env::var_os("APPDATA") {
            return PathBuf::from(p).join("lasercube-control");
        }
        home_dir().join("AppData/Roaming/lasercube-control")
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Some(p) = std::env::var_os("XDG_DATA_HOME") {
            return PathBuf::from(p).join("lasercube-control");
        }
        home_dir().join(".local/share/lasercube-control")
    }
}

fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_alias(dir: &Path, configured: Option<&str>) -> String {
    if let Some(a) = configured {
        let s = sanitize_alias(a);
        if !s.is_empty() {
            return s;
        }
    }
    if let Ok(a) = std::env::var(ENV_HOST_ALIAS) {
        let s = sanitize_alias(&a);
        if !s.is_empty() {
            return s;
        }
    }
    let path = dir.join("host-alias.json");
    if let Ok(raw) = fs::read_to_string(&path) {
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            if let Some(a) = v.get("alias").and_then(|x| x.as_str()) {
                let s = sanitize_alias(a);
                if !s.is_empty() {
                    return s;
                }
            }
        }
    }
    let alias = generate_alias();
    let _ = fs::create_dir_all(dir);
    let body = format!("{{\n  \"alias\": \"{alias}\"\n}}\n");
    let _ = atomic_write(&path, body.as_bytes());
    alias
}

fn generate_alias() -> String {
    let n = now_ms() ^ ((std::process::id() as u64) << 16);
    format!("host-{:08x}", (n as u32) ^ 0xA5A5_5A5A)
}

pub fn sanitize_alias(raw: &str) -> String {
    let s: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' { c.to_ascii_lowercase() } else { '-' })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        String::new()
    } else {
        s.chars().take(32).collect()
    }
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn utc_stamp(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    // Compact UTC stamp without pulling in chrono.
    let days = secs / 86400;
    let tod = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    let hh = tod / 3600;
    let mm = (tod % 3600) / 60;
    let ss = tod % 60;
    format!("{y:04}{m:02}{d:02}T{hh:02}{mm:02}{ss:02}Z")
}

/// Howard Hinnant civil-from-days, Unix epoch.
fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

pub fn atomic_write(path: &Path, body: &[u8]) -> Result<(), String> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(
        ".{}.tmp-{}-{}",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("file"),
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut last = None;
    for _ in 0..50 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(format!("{}: {}", path.display(), last.map(|e| e.to_string()).unwrap_or_default()))
}

/// Redact usernames, home paths, tokens and env-looking secrets.
pub fn redact_text(input: &str) -> String {
    let mut s = input.to_string();
    for key in ["USER", "USERNAME", "LOGNAME", "HOME", "USERPROFILE", "APPDATA"] {
        if let Ok(val) = std::env::var(key) {
            if val.len() >= 2 {
                s = s.replace(&val, "[redacted]");
            }
        }
    }
    s = redact_paths(&s);
    s = redact_tokens(&s);
    s
}

fn redact_paths(s: &str) -> String {
    let mut out = s.to_string();
    for prefix in ["/Users/", "/home/", "C:\\Users\\", "C:/Users/"] {
        while let Some(i) = out.find(prefix) {
            let rest = &out[i + prefix.len()..];
            let end = rest
                .find(|c: char| c == '/' || c == '\\' || c.is_whitespace() || c == '"' || c == '\'')
                .unwrap_or(rest.len());
            let user_end = i + prefix.len() + end;
            out.replace_range(i..user_end, "[path]");
        }
    }
    out
}

fn redact_tokens(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for word in s.split_inclusive(|c: char| c.is_whitespace() || c == '"' || c == '\'') {
        let trimmed = word.trim_matches(|c: char| c.is_whitespace() || c == '"' || c == '\'');
        let looks_secret = trimmed.len() >= 20
            && (trimmed.starts_with("ghp_")
                || trimmed.starts_with("github_pat_")
                || trimmed.starts_with("sk-")
                || trimmed.contains("TOKEN")
                || trimmed.to_ascii_uppercase().contains("SECRET"));
        if looks_secret {
            out.push_str(&word.replace(trimmed, "[token]"));
        } else {
            out.push_str(word);
        }
    }
    out
}

pub fn redact_value(value: Value, include_show_payloads: bool) -> Value {
    match value {
        Value::String(s) => Value::String(redact_text(&s)),
        Value::Array(items) => Value::Array(items.into_iter().map(|v| redact_value(v, include_show_payloads)).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let key = k.to_ascii_lowercase();
                if !include_show_payloads
                    && (key.contains("payload")
                        || key == "points"
                        || key == "frames"
                        || key == "clip"
                        || key == "svg"
                        || key == "ild"
                        || key == "media"
                        || key == "show_file")
                {
                    out.insert(k, json!("[omitted unless explicitly included]"));
                    continue;
                }
                if key.contains("token") || key.contains("secret") || key.contains("password") || key == "env" {
                    out.insert(k, json!("[redacted]"));
                    continue;
                }
                out.insert(k, redact_value(v, include_show_payloads));
            }
            Value::Object(out)
        }
        other => other,
    }
}

/// Sample process CPU percent and RSS. Called only from the background thread.
pub fn sample_process(prev: &mut Option<(Instant, u64)>) -> (Option<f32>, Option<u64>) {
    let rss = rss_bytes();
    let cpu_ticks = cpu_ticks();
    let now = Instant::now();
    let cpu_pct = match (*prev, cpu_ticks) {
        (Some((t0, ticks0)), Some(ticks1)) => {
            let dt = now.duration_since(t0).as_secs_f32();
            if dt > 0.05 {
                let dticks = ticks1.saturating_sub(ticks0) as f32;
                Some(((dticks / ticks_per_second()) / dt) * 100.0)
            } else {
                None
            }
        }
        _ => None,
    };
    if let Some(ticks) = cpu_ticks {
        *prev = Some((now, ticks));
    }
    (cpu_pct, rss)
}

fn ticks_per_second() -> f32 {
    #[cfg(target_os = "linux")]
    {
        100.0
    }
    #[cfg(not(target_os = "linux"))]
    {
        1_000_000.0
    }
}

fn cpu_ticks() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let raw = fs::read_to_string("/proc/self/stat").ok()?;
        let rest = raw.rsplit_once(')')?.1;
        let cols: Vec<&str> = rest.split_whitespace().collect();
        // After the comm field, utime is index 11, stime is index 12 (0-based from state).
        let utime: u64 = cols.get(11)?.parse().ok()?;
        let stime: u64 = cols.get(12)?.parse().ok()?;
        Some(utime + stime)
    }
    #[cfg(unix)]
    #[cfg(not(target_os = "linux"))]
    {
        unix_cpu_ticks()
    }
    #[cfg(windows)]
    {
        windows_cpu_ticks()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

fn rss_bytes() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let raw = fs::read_to_string("/proc/self/status").ok()?;
        for line in raw.lines() {
            if let Some(rest) = line.strip_prefix("VmRSS:") {
                let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
                return Some(kb * 1024);
            }
        }
        None
    }
    #[cfg(unix)]
    #[cfg(not(target_os = "linux"))]
    {
        unix_rss_bytes()
    }
    #[cfg(windows)]
    {
        windows_rss_bytes()
    }
    #[cfg(not(any(unix, windows)))]
    {
        None
    }
}

#[cfg(unix)]
#[cfg(not(target_os = "linux"))]
fn unix_cpu_ticks() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let usage = unsafe { usage.assume_init() };
    let user = usage.ru_utime.tv_sec as u64 * 1_000_000 + usage.ru_utime.tv_usec as u64;
    let sys = usage.ru_stime.tv_sec as u64 * 1_000_000 + usage.ru_stime.tv_usec as u64;
    Some(user + sys)
}

#[cfg(unix)]
#[cfg(not(target_os = "linux"))]
fn unix_rss_bytes() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    let rc = unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) };
    if rc != 0 {
        return None;
    }
    let usage = unsafe { usage.assume_init() };
    // ru_maxrss is bytes on macOS and kilobytes on Linux (Linux uses /proc).
    #[cfg(target_os = "macos")]
    {
        Some(usage.ru_maxrss as u64)
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(usage.ru_maxrss as u64 * 1024)
    }
}

#[cfg(windows)]
fn windows_cpu_ticks() -> Option<u64> {
    None
}

#[cfg(windows)]
fn windows_rss_bytes() -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("lc-flight-{name}-{}-{}", std::process::id(), now_ms()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn sample(ms: u64) -> FlightSample {
        FlightSample {
            unix_ms: ms,
            output_state: "disarmed".into(),
            op_mode: "show".into(),
            pps: 25000,
            point_count: 100,
            est_fps: 30.0,
            frame_build_us: 40,
            heartbeat_age_ms: 10,
            allow_usb: false,
            usb_connected: false,
            cpu_pct: Some(1.0),
            rss_bytes: Some(1024),
        }
    }

    #[test]
    fn rolling_window_drops_samples_older_than_60s() {
        let rec = FlightRecorder::new(temp_dir("window"), Some("booth".into()), false);
        rec.push_sample(sample(1_000));
        rec.push_sample(sample(70_000));
        let snap = rec.freeze("t", "operator", json!({}));
        assert_eq!(snap.samples.len(), 1);
        assert_eq!(snap.samples[0].unix_ms, 70_000);
    }

    #[test]
    fn physical_fields_are_explicit_and_never_inferred() {
        let rec = FlightRecorder::new(temp_dir("phys"), Some("booth".into()), false);
        let p = rec.physical();
        assert_eq!(p.source, "none");
        assert_eq!(p.observation, "not recorded");
        assert!(p.stale);
        rec.set_physical("operator".into(), "beam seen on the wall".into(), Some(now_ms()));
        let p = rec.physical();
        assert_eq!(p.source, "operator");
        assert_eq!(p.observation, "beam seen on the wall");
        assert!(p.timestamp_unix_ms.is_some());
        assert!(p.age_ms.is_some());
    }

    #[test]
    fn host_alias_is_privacy_safe_and_ids_do_not_collide() {
        let dir = temp_dir("alias");
        let rec = FlightRecorder::new(dir.clone(), Some("Nick PC!".into()), true);
        assert_eq!(rec.alias(), "nick-pc");
        let a = rec
            .save_report("one", "d", false, None, None, false, false, json!({}))
            .unwrap();
        let b = rec
            .save_report("two", "d", false, None, None, false, false, json!({}))
            .unwrap();
        assert_ne!(a.id, b.id);
        assert!(a.id.starts_with("nick-pc-"));
        assert!(!a.id.contains("Nick"));
        let host = hostname_like();
        assert!(!a.id.contains(&host));
    }

    fn hostname_like() -> String {
        std::env::var("HOSTNAME").unwrap_or_else(|_| "no-such-host".into())
    }

    #[test]
    fn reports_survive_reload_and_corrupt_files_are_moved_aside() {
        let dir = temp_dir("persist");
        let rec = FlightRecorder::new(dir.clone(), Some("booth".into()), true);
        let saved = rec
            .save_report("persist", "keep me", false, None, None, false, false, json!({"path":"/home/dave/show"}))
            .unwrap();
        fs::write(dir.join("broken.json"), "{not json").unwrap();
        let rec2 = FlightRecorder::new(dir.clone(), Some("booth".into()), true);
        let list = rec2.list_reports();
        assert!(list.iter().any(|r| r.id == saved.id));
        let loaded = rec2.get_report(&saved.id).unwrap();
        assert_eq!(loaded.title, "persist");
        assert!(dir.join("corrupt/broken.json").exists());
        assert!(!dir.join("broken.json").exists());
        let raw = serde_json::to_string(&loaded).unwrap();
        assert!(!raw.contains("/home/dave"));
    }

    #[test]
    fn retention_evicts_oldest_unpinned_and_keeps_pinned() {
        let dir = temp_dir("retain");
        let rec = FlightRecorder::new(dir, Some("booth".into()), true);
        let mut ids = Vec::new();
        for i in 0..MAX_REPORTS {
            let r = rec
                .save_report(&format!("r{i}"), "d", false, None, None, false, false, json!({}))
                .unwrap();
            ids.push(r.id);
        }
        rec.set_pinned(&ids[0], true).unwrap();
        let extra = rec
            .save_report("overflow", "d", false, None, None, false, false, json!({}))
            .unwrap();
        let list = rec.list_reports();
        assert!(list.len() <= MAX_REPORTS);
        assert!(list.iter().any(|r| r.id == ids[0] && r.pinned));
        assert!(list.iter().any(|r| r.id == extra.id));
        assert!(!list.iter().any(|r| r.id == ids[1]));
    }

    #[test]
    fn fault_snapshot_survives_after_window_would_expire() {
        let rec = FlightRecorder::new(temp_dir("fault"), Some("booth".into()), false);
        rec.push_sample(sample(now_ms()));
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "engine".into(),
            kind: "watchdog".into(),
            message: "heartbeat expired".into(),
        });
        rec.capture_fault("watchdog", "heartbeat expired", json!({"ok": true}));
        // Age the rolling window out.
        rec.push_sample(sample(now_ms() + 120_000));
        let fault = rec.latest_fault().unwrap();
        assert_eq!(fault.trigger, "watchdog");
        assert!(!fault.events.is_empty());
        let saved = rec
            .save_report("after", "still here", false, None, None, false, true, json!({}))
            .unwrap();
        assert_eq!(saved.snapshot.trigger, "watchdog");
    }

    #[test]
    fn queue_drops_and_coalesces_under_pressure() {
        let rec = FlightRecorder::new(temp_dir("queue"), Some("booth".into()), false);
        for i in 0..(QUEUE_CAP + 20) {
            rec.try_push_event(FlightEvent {
                unix_ms: now_ms(),
                source: "ui".into(),
                kind: "action".into(),
                message: format!("click {i}"),
            });
        }
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "error".into(),
            message: "same".into(),
        });
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "error".into(),
            message: "same".into(),
        });
        let (dropped, coalesced) = rec.queue_stats();
        assert!(dropped > 0 || rec.status()["events"].as_u64().unwrap() <= MAX_WINDOW_EVENTS as u64);
        assert!(coalesced >= 1);
    }

    #[test]
    fn retention_evicts_oldest_unpinned_when_over_50mb() {
        let dir = temp_dir("bytes");
        let rec = FlightRecorder::new(dir.clone(), Some("booth".into()), true);
        let first = rec
            .save_report("keep", "d", false, None, None, false, false, json!({}))
            .unwrap();
        rec.set_pinned(&first.id, true).unwrap();
        let blob = "x".repeat(1_100_000);
        for i in 0..50 {
            rec.save_report(&format!("big{i}"), &blob, false, None, None, false, false, json!({}))
                .unwrap();
        }
        let list = rec.list_reports();
        let bytes: u64 = list.iter().map(|r| r.bytes).sum();
        assert!(list.iter().any(|r| r.id == first.id && r.pinned));
        assert!(list.len() <= MAX_REPORTS);
        assert!(bytes <= MAX_BYTES, "history stayed at {bytes} bytes");
    }

    #[test]
    fn screenshot_requires_approval() {
        let rec = FlightRecorder::new(temp_dir("shot"), Some("booth".into()), true);
        let err = rec
            .save_report("s", "d", false, Some("aaaa".into()), Some("image/png".into()), false, false, json!({}))
            .unwrap_err();
        assert!(err.contains("approved"));
    }

    #[test]
    fn redaction_strips_home_and_tokens() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/someone".into());
        let text = redact_text(&format!("file {home}/secret ghp_abcdefghijklmnopqrstuvwxyz1234"));
        assert!(!text.contains(&home) || home.len() < 2);
        assert!(!text.contains("ghp_"));
    }

    #[test]
    fn support_text_is_pasteable_and_offline() {
        let rec = FlightRecorder::new(temp_dir("support"), Some("booth".into()), true);
        let r = rec
            .save_report("Need help", "preview froze", false, None, None, false, false, json!({}))
            .unwrap();
        let text = rec.support_text(&r.id).unwrap();
        assert!(text.contains("Laser Live bug report"));
        assert!(text.contains(&r.id));
        assert!(text.contains("Nothing was uploaded"));
        assert!(text.contains("not inferred"));
    }

    #[test]
    fn atomic_write_leaves_no_temp_file() {
        let dir = temp_dir("atomic");
        let path = dir.join("x.json");
        atomic_write(&path, b"{}\n").unwrap();
        assert!(path.exists());
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
