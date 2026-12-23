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
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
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
/// Bounded operator drafts held after Report Bug opens.
pub const MAX_DRAFTS: usize = 8;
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
pub const ENV_APP_VERSION: &str = "LASERCUBE_APP_VERSION";
pub const ENV_GIT_SHA: &str = "LASERCUBE_GIT_SHA";
pub const ENV_NO_FLIGHT: &str = "LASERCUBE_NO_FLIGHT";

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

/// Continuous slider aggregation: start, end, min, max and duration.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct SliderAgg {
    pub control: String,
    pub start: f64,
    pub end: f64,
    pub min: f64,
    pub max: f64,
    pub duration_ms: u64,
}

/// One recorded event (engine or frontend).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlightEvent {
    pub unix_ms: u64,
    pub source: String,
    pub kind: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slider: Option<SliderAgg>,
}

/// Physical verification. Never inferred from USB or software output state.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PhysicalCheck {
    pub source: String,
    pub observation: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub timestamp_unix_ms: Option<u64>,
    pub age_ms: Option<u64>,
    pub stale: bool,
}

impl Default for PhysicalCheck {
    fn default() -> Self {
        Self {
            source: "none".into(),
            observation: "not_recorded".into(),
            note: None,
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

    pub fn display_observation(&self) -> String {
        match self.observation.as_str() {
            "not_recorded" => "Unverified".into(),
            "no_beam" => "No beam seen".into(),
            "beam_seen" => "Beam seen".into(),
            "other" => self
                .note
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "Other".into()),
            other => other.to_string(),
        }
    }
}

/// Frozen in-memory capture of the rolling window plus context.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FrozenSnapshot {
    #[serde(default)]
    pub id: String,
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

/// Selectable automatic fault snapshot for Recent Incidents.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FaultIncident {
    pub id: String,
    pub frozen_at_unix_ms: u64,
    pub category: String,
    pub reason: String,
    pub occurrence_count: u32,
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
    #[serde(default)]
    pub impact: String,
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
    #[serde(default)]
    pub expected: String,
    #[serde(default)]
    pub frequency: String,
    #[serde(default)]
    pub impact: String,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub build_sha: String,
    #[serde(default)]
    pub platform: String,
    pub pinned: bool,
    pub sent: bool,
    pub screenshot_attached: bool,
    pub screenshot_mime: Option<String>,
    pub screenshot_b64: Option<String>,
    pub physical: PhysicalCheck,
    pub snapshot: FrozenSnapshot,
    pub redacted: bool,
}

/// Operator save payload. Snapshot token is required from the composer.
#[derive(Clone, Debug, Default)]
pub struct SaveRequest {
    pub title: String,
    pub description: String,
    pub expected: String,
    pub frequency: String,
    pub impact: String,
    pub screenshot_b64: Option<String>,
    pub screenshot_mime: Option<String>,
    pub screenshot_approved: bool,
    pub snapshot_token: Option<String>,
    pub fault_snapshot_id: Option<String>,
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

struct HeldSample {
    at: Duration,
    sample: FlightSample,
}

struct HeldEvent {
    at: Duration,
    event: FlightEvent,
}

struct HeldFault {
    incident: FaultIncident,
    snap: FrozenSnapshot,
}

struct Inner {
    samples: VecDeque<HeldSample>,
    events: VecDeque<HeldEvent>,
    faults: VecDeque<HeldFault>,
    drafts: HashMap<String, FrozenSnapshot>,
    physical: PhysicalCheck,
    last_sys: SystemSample,
    frontend_errors: VecDeque<Instant>,
    queue_stats: QueueStats,
    pending: VecDeque<FlightEvent>,
    slider_open: Option<(SliderAgg, Instant, u64)>,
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
    persist_io: Mutex<()>,
    enabled: AtomicBool,
    started: Instant,
    #[cfg(test)]
    mono_skew: Mutex<Duration>,
    draft_seq: AtomicU64,
    fault_seq: AtomicU64,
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
                drafts: HashMap::new(),
                physical: PhysicalCheck::default(),
                last_sys: SystemSample::default(),
                frontend_errors: VecDeque::new(),
                queue_stats: QueueStats::default(),
                pending: VecDeque::new(),
                slider_open: None,
            }),
            dir: Mutex::new(dir),
            alias: Mutex::new(alias),
            persist: Mutex::new(persist),
            persist_io: Mutex::new(()),
            enabled: AtomicBool::new(flight_enabled_from_env()),
            started: Instant::now(),
            #[cfg(test)]
            mono_skew: Mutex::new(Duration::ZERO),
            draft_seq: AtomicU64::new(1),
            fault_seq: AtomicU64::new(1),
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

    pub fn set_enabled(&self, enabled: bool) {
        self.enabled.store(enabled, Ordering::Relaxed);
    }

    pub fn enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.lock().unwrap().clone()
    }

    pub fn alias(&self) -> String {
        self.alias.lock().unwrap().clone()
    }

    fn mono_now(&self) -> Duration {
        let elapsed = self.started.elapsed();
        #[cfg(test)]
        {
            elapsed + *self.mono_skew.lock().unwrap()
        }
        #[cfg(not(test))]
        {
            elapsed
        }
    }

    #[cfg(test)]
    pub fn advance_mono(&self, extra: Duration) {
        *self.mono_skew.lock().unwrap() += extra;
    }

    fn prune_locked(&self, g: &mut Inner) {
        let now = self.mono_now();
        while g
            .samples
            .front()
            .is_some_and(|s| now.saturating_sub(s.at) > WINDOW)
            || g.samples.len() > MAX_WINDOW_SAMPLES
        {
            g.samples.pop_front();
        }
        while g
            .events
            .front()
            .is_some_and(|e| now.saturating_sub(e.at) > WINDOW)
            || g.events.len() > MAX_WINDOW_EVENTS
        {
            g.events.pop_front();
        }
    }

    /// Record a sample. Drops the oldest when the window is full. Never blocks
    /// the caller on disk.
    pub fn push_sample(&self, sample: FlightSample) {
        if !self.enabled() {
            return;
        }
        let mut g = self.inner.lock().unwrap();
        g.samples.push_back(HeldSample {
            at: self.mono_now(),
            sample,
        });
        self.prune_locked(&mut g);
    }

    /// Queue a frontend or engine event. Uses try_lock: if the recorder is
    /// busy the event is dropped and counted. Never waits.
    pub fn try_push_event(&self, event: FlightEvent) -> bool {
        if !self.enabled() {
            return false;
        }
        match self.inner.try_lock() {
            Ok(mut g) => {
                self.ingest_event(&mut g, event);
                true
            }
            Err(TryLockError::WouldBlock) => {
                if let Ok(mut g) = self.inner.try_lock() {
                    g.queue_stats.dropped += 1;
                }
                false
            }
            Err(TryLockError::Poisoned(p)) => {
                let mut g = p.into_inner();
                self.ingest_event(&mut g, event);
                true
            }
        }
    }

    fn ingest_event(&self, g: &mut Inner, mut event: FlightEvent) {
        event.message = redact_text(&event.message);
        event.source = redact_text(&event.source);
        event.kind = redact_text(&event.kind);
        if event.kind == "slider" {
            self.ingest_slider(g, event);
            return;
        }
        self.flush_slider(g);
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
        g.events.push_back(HeldEvent {
            at: self.mono_now(),
            event,
        });
        self.prune_locked(g);
        while g.pending.len() > QUEUE_CAP {
            g.pending.pop_front();
            g.queue_stats.dropped += 1;
        }
    }

    fn ingest_slider(&self, g: &mut Inner, event: FlightEvent) {
        let control = event
            .slider
            .as_ref()
            .map(|s| s.control.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| event.message.clone());
        let value = event.slider.as_ref().map(|s| s.end).unwrap_or(0.0);
        let now = Instant::now();
        self.prune_locked(g);
        let last_matches = g.events.back().is_some_and(|held| {
            held.event.kind == "slider"
                && held
                    .event
                    .slider
                    .as_ref()
                    .is_some_and(|s| s.control == control)
        });
        if last_matches {
            if let Some((agg, started, unix)) = g.slider_open.as_mut() {
                if agg.control == control {
                    agg.end = value;
                    agg.min = agg.min.min(value);
                    agg.max = agg.max.max(value);
                    agg.duration_ms = now.duration_since(*started).as_millis() as u64;
                    if let Some(last) = g.events.back_mut() {
                        last.at = self.mono_now();
                        last.event.slider = Some(agg.clone());
                        last.event.message = slider_message(agg);
                        last.event.unix_ms = event.unix_ms;
                    }
                    let _ = unix;
                    return;
                }
            }
        }
        self.flush_slider(g);
        let agg = SliderAgg {
            control: control.clone(),
            start: value,
            end: value,
            min: value,
            max: value,
            duration_ms: 0,
        };
        let mut stored = event;
        stored.kind = "slider".into();
        stored.message = slider_message(&agg);
        stored.slider = Some(agg.clone());
        g.slider_open = Some((agg, now, stored.unix_ms));
        g.events.push_back(HeldEvent {
            at: self.mono_now(),
            event: stored,
        });
        self.prune_locked(g);
        g.queue_stats.coalesced += 1;
    }

    fn flush_slider(&self, g: &mut Inner) {
        g.slider_open = None;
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
        self.set_physical_full(source, observation, None, timestamp_unix_ms);
    }

    pub fn set_physical_full(
        &self,
        source: String,
        observation: String,
        note: Option<String>,
        timestamp_unix_ms: Option<u64>,
    ) {
        let now = now_ms();
        let ts = timestamp_unix_ms.unwrap_or(now);
        let (kind, note) = normalize_observation(&observation, note);
        let mut g = self.inner.lock().unwrap();
        g.physical = PhysicalCheck {
            source: redact_text(&source),
            observation: kind,
            note: note.map(|n| redact_text(&n)),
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

    fn freeze_locked(&self, g: &Inner, reason: &str, trigger: &str, engine: Value, id: String) -> FrozenSnapshot {
        let now = now_ms();
        FrozenSnapshot {
            id,
            frozen_at_unix_ms: now,
            reason: redact_text(reason),
            trigger: trigger.to_string(),
            samples: g.samples.iter().map(|s| s.sample.clone()).collect(),
            events: g.events.iter().map(|e| e.event.clone()).collect(),
            physical: g.physical.clone().with_age(now),
            engine: redact_value(engine),
            frontend_dropped: g.queue_stats.dropped,
            frontend_coalesced: g.queue_stats.coalesced,
        }
    }

    pub fn freeze(&self, reason: &str, trigger: &str, engine: Value) -> FrozenSnapshot {
        let mut g = self.inner.lock().unwrap();
        self.flush_slider(&mut g);
        self.prune_locked(&mut g);
        let id = format!("snap-{}", self.draft_seq.fetch_add(1, Ordering::Relaxed));
        self.freeze_locked(&g, reason, trigger, engine, id)
    }

    /// Freeze the rolling window immediately when Report Bug opens.
    pub fn open_draft(&self, reason: &str, trigger: &str, engine: Value) -> (String, FrozenSnapshot) {
        let snap = self.freeze(reason, trigger, engine);
        let token = format!("draft-{}", self.draft_seq.fetch_add(1, Ordering::Relaxed));
        let mut g = self.inner.lock().unwrap();
        if g.drafts.len() >= MAX_DRAFTS {
            if let Some(oldest) = g.drafts.keys().min().cloned() {
                g.drafts.remove(&oldest);
            }
        }
        g.drafts.insert(token.clone(), snap.clone());
        (token, snap)
    }

    pub fn draft(&self, token: &str) -> Option<FrozenSnapshot> {
        self.inner.lock().unwrap().drafts.get(token).cloned()
    }

    pub fn drop_draft(&self, token: &str) {
        self.inner.lock().unwrap().drafts.remove(token);
    }

    pub fn replace_draft(&self, token: &str, snap: FrozenSnapshot) {
        self.inner.lock().unwrap().drafts.insert(token.to_string(), snap);
    }

    /// Keep a bounded automatic fault snapshot so a report can still be filed
    /// after the rolling 60-second window expires.
    pub fn capture_fault(&self, trigger: &str, reason: &str, engine: Value) -> FrozenSnapshot {
        if !self.enabled() {
            return self.freeze(reason, trigger, engine);
        }
        let mut snap = self.freeze(reason, trigger, engine);
        let id = format!("fault-{}", self.fault_seq.fetch_add(1, Ordering::Relaxed));
        snap.id = id.clone();
        let mut g = self.inner.lock().unwrap();
        if let Some(last) = g.faults.back_mut() {
            if last.incident.category == trigger {
                last.incident.occurrence_count = last.incident.occurrence_count.saturating_add(1);
                last.incident.frozen_at_unix_ms = snap.frozen_at_unix_ms;
                last.incident.reason = snap.reason.clone();
                last.incident.id = id;
                last.snap = snap.clone();
                return snap;
            }
        }
        g.faults.push_back(HeldFault {
            incident: FaultIncident {
                id,
                frozen_at_unix_ms: snap.frozen_at_unix_ms,
                category: trigger.to_string(),
                reason: snap.reason.clone(),
                occurrence_count: 1,
            },
            snap: snap.clone(),
        });
        while g.faults.len() > MAX_FAULT_SNAPSHOTS {
            g.faults.pop_front();
        }
        snap
    }

    pub fn latest_fault(&self) -> Option<FrozenSnapshot> {
        self.inner.lock().unwrap().faults.back().map(|f| f.snap.clone())
    }

    pub fn fault_by_id(&self, id: &str) -> Option<FrozenSnapshot> {
        self.inner
            .lock()
            .unwrap()
            .faults
            .iter()
            .find(|f| f.incident.id == id || f.snap.id == id)
            .map(|f| f.snap.clone())
    }

    pub fn incidents(&self) -> Vec<FaultIncident> {
        self.inner
            .lock()
            .unwrap()
            .faults
            .iter()
            .map(|f| f.incident.clone())
            .collect()
    }

    pub fn fault_count(&self) -> usize {
        self.inner.lock().unwrap().faults.len()
    }

    pub fn storage_status(&self) -> Value {
        let index = self.read_index();
        let bytes: u64 = index.reports.iter().map(|r| r.bytes).sum();
        json!({
            "count": index.reports.len(),
            "max_reports": MAX_REPORTS,
            "bytes": bytes,
            "max_bytes": MAX_BYTES,
        })
    }

    pub fn status(&self) -> Value {
        let mut g = self.inner.lock().unwrap();
        self.prune_locked(&mut g);
        json!({
            "window_secs": WINDOW.as_secs(),
            "samples": g.samples.len(),
            "events": g.events.len(),
            "fault_snapshots": g.faults.len(),
            "incidents": g.faults.iter().map(|f| f.incident.clone()).collect::<Vec<_>>(),
            "queue_dropped": g.queue_stats.dropped,
            "queue_coalesced": g.queue_stats.coalesced,
            "cpu_pct": g.last_sys.cpu_pct,
            "rss_bytes": g.last_sys.rss_bytes,
            "host_alias": self.alias(),
            "physical": g.physical.clone().with_age(now_ms()),
            "offline": true,
            "uploads": false,
            "enabled": self.enabled(),
            "app_version": app_version(),
            "build_sha": build_sha(),
            "platform": platform_label(),
            "storage": self.storage_status(),
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_report(
        &self,
        title: &str,
        description: &str,
        screenshot_b64: Option<String>,
        screenshot_mime: Option<String>,
        screenshot_approved: bool,
        use_fault: bool,
        engine: Value,
    ) -> Result<BugReport, String> {
        let fault_id = if use_fault {
            self.latest_fault().map(|s| s.id)
        } else {
            None
        };
        let token = if use_fault {
            None
        } else {
            Some(self.open_draft("operator report", "operator", engine.clone()).0)
        };
        self.save_request(
            SaveRequest {
                title: title.into(),
                description: description.into(),
                expected: String::new(),
                frequency: String::new(),
                impact: "minor".into(),
                screenshot_b64,
                screenshot_mime,
                screenshot_approved,
                snapshot_token: token,
                fault_snapshot_id: fault_id,
            },
            engine,
        )
    }

    pub fn save_request(&self, req: SaveRequest, _engine: Value) -> Result<BugReport, String> {
        if req.screenshot_b64.is_some() && !req.screenshot_approved {
            return Err("screenshot must be previewed and approved before it is attached".into());
        }
        if let Some(b64) = req.screenshot_b64.as_deref() {
            if b64.len() > MAX_SCREENSHOT_BYTES * 2 {
                return Err("screenshot is too large".into());
            }
        }
        let snapshot = if let Some(token) = req.snapshot_token.as_deref() {
            self.draft(token)
                .ok_or_else(|| "frozen snapshot token is missing or expired; reopen Report Bug".to_string())?
        } else if let Some(id) = req.fault_snapshot_id.as_deref() {
            if id.is_empty() {
                self.latest_fault()
                    .ok_or_else(|| "no fault snapshot is available".to_string())?
            } else {
                self.fault_by_id(id)
                    .ok_or_else(|| "unknown fault snapshot".to_string())?
            }
        } else {
            return Err("open Report Bug first so the 60-second snapshot is frozen".into());
        };
        let mut snapshot = snapshot;
        snapshot.engine = redact_value(snapshot.engine);
        snapshot.events = snapshot
            .events
            .into_iter()
            .map(|mut e| {
                e.message = redact_text(&e.message);
                e
            })
            .collect();
        // Keep the frozen telemetry window, but attach a physical observation
        // recorded while the composer was open.
        let current_physical = self.physical();
        if current_physical.timestamp_unix_ms > snapshot.physical.timestamp_unix_ms
            || (snapshot.physical.source == "none" && current_physical.source != "none")
        {
            snapshot.physical = current_physical;
        }
        let created = now_ms();
        let _persist = self.persist_io.lock().unwrap();
        let id = self.next_id(created);
        let report = BugReport {
            format: "lasercube-bug-report".into(),
            version: 1,
            id: id.clone(),
            created_unix_ms: created,
            host_alias: self.alias(),
            title: redact_text(&req.title),
            description: redact_text(&req.description),
            expected: redact_text(&req.expected),
            frequency: redact_text(&req.frequency),
            impact: normalize_impact(&req.impact),
            app_version: app_version(),
            build_sha: build_sha(),
            platform: platform_label(),
            pinned: false,
            sent: false,
            screenshot_attached: req.screenshot_b64.is_some(),
            screenshot_mime: req.screenshot_mime,
            screenshot_b64: req.screenshot_b64,
            physical: snapshot.physical.clone(),
            snapshot,
            redacted: true,
        };
        let incoming = serde_json::to_vec(&report).map(|v| v.len() as u64).unwrap_or(0);
        self.ensure_capacity(incoming)?;
        if *self.persist.lock().unwrap() {
            self.write_report(&report)?;
        } else {
            self.write_report_memory_index(&report)?;
        }
        if let Some(token) = req.snapshot_token.as_deref() {
            self.drop_draft(token);
        }
        Ok(report)
    }

    pub fn preview_support(&self, req: &SaveRequest, engine: Value) -> Result<String, String> {
        let snapshot = if let Some(token) = req.snapshot_token.as_deref() {
            self.draft(token)
                .ok_or_else(|| "frozen snapshot token is missing or expired; reopen Report Bug".to_string())?
        } else if let Some(id) = req.fault_snapshot_id.as_deref() {
            self.fault_by_id(id)
                .ok_or_else(|| "unknown fault snapshot".to_string())?
        } else {
            self.freeze("preview", "operator", engine)
        };
        let mut snapshot = snapshot;
        let current_physical = self.physical();
        if current_physical.timestamp_unix_ms > snapshot.physical.timestamp_unix_ms
            || (snapshot.physical.source == "none" && current_physical.source != "none")
        {
            snapshot.physical = current_physical;
        }
        let created = now_ms();
        let report = BugReport {
            format: "lasercube-bug-report".into(),
            version: 1,
            id: format!(
                "LL-BUG-{}-{}-PREVIEW",
                utc_day(created),
                sanitize_alias_upper(&self.alias())
            ),
            created_unix_ms: created,
            host_alias: self.alias(),
            title: redact_text(&req.title),
            description: redact_text(&req.description),
            expected: redact_text(&req.expected),
            frequency: redact_text(&req.frequency),
            impact: normalize_impact(&req.impact),
            app_version: app_version(),
            build_sha: build_sha(),
            platform: platform_label(),
            pinned: false,
            sent: false,
            screenshot_attached: req.screenshot_b64.is_some() && req.screenshot_approved,
            screenshot_mime: None,
            screenshot_b64: None,
            physical: snapshot.physical.clone(),
            snapshot,
            redacted: true,
        };
        Ok(format_support(&report))
    }

    fn write_report_memory_index(&self, report: &BugReport) -> Result<(), String> {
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

    pub fn delete_report(&self, id: &str) -> Result<(), String> {
        if !valid_id(id) {
            return Err("invalid report id".into());
        }
        let path = self.dir().join(format!("{id}.json"));
        if path.exists() {
            fs::remove_file(&path).map_err(|e| e.to_string())?;
        }
        let mut index = self.read_index();
        index.reports.retain(|r| r.id != id);
        self.write_index(&index)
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
            impact: report.impact.clone(),
        })
    }

    fn next_id(&self, created_unix_ms: u64) -> String {
        let alias = sanitize_alias_upper(&self.alias());
        let day = utc_day(created_unix_ms);
        let prefix = format!("LL-BUG-{day}-{alias}-");
        let mut seq = 1u32;
        let dir = self.dir();
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if let Some(rest) = name.strip_prefix(&prefix) {
                    let num = rest.trim_end_matches(".json");
                    if let Ok(n) = num.parse::<u32>() {
                        seq = seq.max(n + 1);
                    }
                }
            }
        }
        loop {
            let id = format!("{prefix}{seq:03}");
            if !dir.join(format!("{id}.json")).exists() {
                return id;
            }
            seq += 1;
        }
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
            if matches!(path.file_name().and_then(|s| s.to_str()), Some("index.json" | "host-alias.json")) {
                continue;
            }
            match fs::read_to_string(&path)
                .ok()
                .and_then(|raw| serde_json::from_str::<BugReport>(&raw).ok())
            {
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

    /// Evict oldest unpinned reports until `incoming` bytes and one slot fit.
    /// Never writes or evicts the incoming report. Fails if only pinned remain.
    fn ensure_capacity(&self, incoming: u64) -> Result<(), String> {
        loop {
            let mut index = self.read_index();
            let total_bytes: u64 = index.reports.iter().map(|r| r.bytes).sum();
            let count_ok = index.reports.len() < MAX_REPORTS;
            let bytes_ok = total_bytes.saturating_add(incoming) <= MAX_BYTES;
            if count_ok && bytes_ok {
                return Ok(());
            }
            let Some(victim) = index
                .reports
                .iter()
                .filter(|r| !r.pinned)
                .min_by(|a, b| a.created_unix_ms.cmp(&b.created_unix_ms).then(a.id.cmp(&b.id)))
                .cloned()
            else {
                return Err(
                    "report history is full of pinned reports; export this draft as JSON so it is not lost"
                        .into(),
                );
            };
            let path = self.dir().join(format!("{}.json", victim.id));
            let _ = fs::remove_file(path);
            index.reports.retain(|r| r.id != victim.id);
            self.write_index(&index)?;
        }
    }
}

fn slider_message(agg: &SliderAgg) -> String {
    format!(
        "{} start={} end={} min={} max={} duration_ms={}",
        agg.control, agg.start, agg.end, agg.min, agg.max, agg.duration_ms
    )
}

fn normalize_observation(raw: &str, note: Option<String>) -> (String, Option<String>) {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase().replace(' ', "_");
    match lower.as_str() {
        "not_recorded" | "unverified" | "" => ("not_recorded".into(), note),
        "no_beam" | "no_beam_seen" => ("no_beam".into(), note),
        "beam_seen" | "beam" => ("beam_seen".into(), note),
        "other" => ("other".into(), note),
        _ => {
            let extra = note.or_else(|| Some(trimmed.to_string()));
            ("other".into(), extra)
        }
    }
}

fn normalize_impact(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "show stopping" | "show_stopping" | "show-stopping" => "show_stopping".into(),
        "major" => "major".into(),
        "cosmetic" => "cosmetic".into(),
        _ => "minor".into(),
    }
}

fn impact_label(raw: &str) -> &'static str {
    match raw {
        "show_stopping" => "Show stopping",
        "major" => "Major",
        "cosmetic" => "Cosmetic",
        _ => "Minor",
    }
}

pub fn format_support(r: &BugReport) -> String {
    let last = r.snapshot.samples.last();
    let mode = last
        .map(|s| {
            if s.allow_usb {
                "Hardware USB"
            } else {
                "Simulator"
            }
        })
        .unwrap_or("Simulator");
    let output = last
        .map(|s| title_case_state(&s.output_state))
        .unwrap_or_else(|| "Disarmed".into());
    let pps = last.map(|s| format_thousands(s.pps as u64)).unwrap_or_else(|| "unknown".into());
    let cpu = last
        .and_then(|s| s.cpu_pct)
        .map(|v| format!("{v:.1}%"))
        .unwrap_or_else(|| "unknown".into());
    let mem = last
        .and_then(|s| s.rss_bytes)
        .map(format_mem)
        .unwrap_or_else(|| "unknown".into());
    let physical = if r.physical.observation == "not_recorded" || r.physical.stale && r.physical.source == "none"
    {
        "Unverified".into()
    } else {
        r.physical.display_observation()
    };
    let mut errors = 0u32;
    let mut actions = 0u32;
    let mut warnings = 0u32;
    for ev in &r.snapshot.events {
        let kind = ev.kind.to_ascii_lowercase();
        if kind.contains("error") || kind.contains("fault") || kind.contains("crash") {
            errors += 1;
        } else if kind.contains("warn") {
            warnings += 1;
        } else {
            actions += 1;
        }
    }
    let mut out = String::new();
    out.push_str("LASER LIVE | BUG REPORT\n");
    out.push_str(&format!("{}\n\n", r.id));
    out.push_str(&format!("Build       {}\n", r.app_version));
    out.push_str(&format!("Commit      {}\n", r.build_sha));
    out.push_str(&format!("Platform    {}\n", r.platform));
    out.push_str(&format!("Reported    {}\n", format_human_time(r.created_unix_ms)));
    out.push_str(&format!("Impact      {}\n\n", impact_label(&r.impact)));
    out.push_str("PROBLEM\n");
    out.push_str(&format!("{}\n\n", if r.description.is_empty() { &r.title } else { &r.description }));
    out.push_str("EXPECTED\n");
    out.push_str(&format!(
        "{}\n\n",
        if r.expected.is_empty() {
            "Not recorded."
        } else {
            &r.expected
        }
    ));
    out.push_str("SYSTEM STATE\n");
    out.push_str(&format!("Mode        {mode}\n"));
    out.push_str(&format!("Output      {output}\n"));
    out.push_str(&format!("Physical    {physical}\n"));
    out.push_str(&format!("Scan rate   {pps} PPS\n"));
    out.push_str(&format!("CPU         {cpu}\n"));
    out.push_str(&format!("Memory      {mem}\n\n"));
    out.push_str("RECENT ACTIVITY\n");
    let frozen = r.snapshot.frozen_at_unix_ms;
    let mut events: Vec<&FlightEvent> = r.snapshot.events.iter().collect();
    if events.len() > 12 {
        events = events[events.len() - 12..].to_vec();
    }
    for ev in events {
        let delta = frozen.saturating_sub(ev.unix_ms) as f64 / 1000.0;
        out.push_str(&format!("-{:04.1}s      {}\n", delta, ev.message));
    }
    out.push_str("-00.0s      Report captured\n\n");
    out.push_str("DIAGNOSTICS\n");
    out.push_str("60 seconds captured\n");
    out.push_str(&format!("{errors} errors · {actions} actions · {warnings} warning{}\n", if warnings == 1 { "" } else { "s" }));
    out.push_str(if r.screenshot_attached {
        "Screenshot attached (reviewed)\n\n"
    } else {
        "Screenshot excluded\n\n"
    });
    out.push_str("Full diagnostic report available locally.\n");
    redact_text(&out)
}

fn title_case_state(raw: &str) -> String {
    match raw {
        "laser_on" => "Laser on".into(),
        "armed" => "Armed".into(),
        _ => "Disarmed".into(),
    }
}

fn format_thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out.chars().rev().collect()
}

fn format_mem(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.0} MB", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{} KB", (bytes / 1024).max(1))
    }
}

fn format_human_time(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let days = secs / 86400;
    let tod = secs % 86400;
    let (y, m, d) = civil_from_days(days as i64);
    let hh = tod / 3600;
    let mm = (tod % 3600) / 60;
    let month = match m {
        1 => "Jan",
        2 => "Feb",
        3 => "Mar",
        4 => "Apr",
        5 => "May",
        6 => "Jun",
        7 => "Jul",
        8 => "Aug",
        9 => "Sep",
        10 => "Oct",
        11 => "Nov",
        _ => "Dec",
    };
    let (h12, ampm) = if hh == 0 {
        (12, "AM")
    } else if hh < 12 {
        (hh, "AM")
    } else if hh == 12 {
        (12, "PM")
    } else {
        (hh - 12, "PM")
    };
    format!("{month} {d}, {y} · {h12}:{mm:02} {ampm} UTC")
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
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        String::new()
    } else {
        s.chars().take(32).collect()
    }
}

pub fn sanitize_alias_upper(raw: &str) -> String {
    let s = sanitize_alias(raw).to_ascii_uppercase();
    if s.is_empty() {
        "HOST".into()
    } else {
        s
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

fn utc_day(unix_ms: u64) -> String {
    let secs = unix_ms / 1000;
    let days = secs / 86400;
    let (y, m, d) = civil_from_days(days as i64);
    format!("{y:04}{m:02}{d:02}")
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
    Err(format!(
        "{}: {}",
        path.display(),
        last.map(|e| e.to_string()).unwrap_or_default()
    ))
}

pub fn app_version() -> String {
    std::env::var(ENV_APP_VERSION).unwrap_or_else(|_| "0.9.0-dev".into())
}

pub fn build_sha() -> String {
    if let Ok(v) = std::env::var(ENV_GIT_SHA) {
        if !v.is_empty() {
            return v.chars().take(12).collect();
        }
    }
    if let Ok(out) = std::process::Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
    {
        if out.status.success() {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if !s.is_empty() {
                return s;
            }
        }
    }
    "unknown".into()
}

pub fn platform_label() -> String {
    let os = match std::env::consts::OS {
        "macos" => "macOS",
        "windows" => "Windows",
        "linux" => "Linux",
        other => other,
    };
    format!("{os} {}", std::env::consts::ARCH)
}

pub fn flight_enabled_from_env() -> bool {
    std::env::var_os(ENV_NO_FLIGHT).is_none()
}

/// Redact usernames, home paths, tokens, network addresses and URL queries.
pub fn redact_text(input: &str) -> String {
    let mut s = input.to_string();
    for key in ["USER", "USERNAME", "LOGNAME", "HOME", "USERPROFILE", "APPDATA"] {
        if let Ok(val) = std::env::var(key) {
            if val.len() >= 2 {
                s = s.replace(&val, "[redacted]");
            }
        }
    }
    s = redact_urls(&s);
    s = redact_network(&s);
    s = redact_paths(&s);
    s = redact_tokens(&s);
    s
}

fn redact_urls(s: &str) -> String {
    let mut out = s.to_string();
    for scheme in ["https://", "http://", "udp://", "ws://", "wss://"] {
        while let Some(i) = find_ignore_ascii_case(&out, scheme) {
            let rest = &out[i..];
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']')
                .unwrap_or(rest.len());
            out.replace_range(i..i + end, "[url]");
        }
    }
    while let Some(i) = find_ignore_ascii_case(&out, "udp ") {
        let rest = &out[i + 4..];
        let end = rest
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
            .unwrap_or(rest.len());
        out.replace_range(i..i + 4 + end, "[url]");
    }
    out
}

fn find_ignore_ascii_case(hay: &str, needle: &str) -> Option<usize> {
    hay.to_ascii_lowercase().find(&needle.to_ascii_lowercase())
}

fn redact_network(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if let Some(len) = ipv4_len(&chars[i..]) {
            out.push_str("[addr]");
            i += len;
            if i < chars.len() && chars[i] == ':' {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_digit() {
                    j += 1;
                }
                if j > i + 1 {
                    i = j;
                }
            }
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

fn ipv4_len(chars: &[char]) -> Option<usize> {
    let mut i = 0;
    for part in 0..4 {
        let start = i;
        while i < chars.len() && chars[i].is_ascii_digit() {
            i += 1;
        }
        if i == start || i - start > 3 {
            return None;
        }
        if part < 3 {
            if i >= chars.len() || chars[i] != '.' {
                return None;
            }
            i += 1;
        }
    }
    Some(i)
}

fn redact_paths(s: &str) -> String {
    let mut out = s.to_string();
    for prefix in ["/Users/", "/home/", "C:\\Users\\", "C:/Users/"] {
        while let Some(i) = out.find(prefix) {
            let rest = &out[i + prefix.len()..];
            let end = rest
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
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

pub fn redact_value(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(redact_text(&s)),
        Value::Array(items) => Value::Array(items.into_iter().map(redact_value).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, v) in map {
                let key = k.to_ascii_lowercase();
                if key.contains("payload")
                    || key == "points"
                    || key == "frames"
                    || key == "clip"
                    || key == "svg"
                    || key == "ild"
                    || key == "media"
                    || key == "show_file"
                {
                    out.insert(k, json!("[omitted]"));
                    continue;
                }
                if key.contains("token") || key.contains("secret") || key.contains("password") || key == "env"
                {
                    out.insert(k, json!("[redacted]"));
                    continue;
                }
                out.insert(k, redact_value(v));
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
    #[cfg(windows)]
    {
        10_000_000.0
    }
    #[cfg(all(not(target_os = "linux"), not(windows)))]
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
    #[repr(C)]
    struct FileTime {
        lo: u32,
        hi: u32,
    }
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn GetProcessTimes(
            process: *mut core::ffi::c_void,
            create: *mut FileTime,
            exit: *mut FileTime,
            kernel: *mut FileTime,
            user: *mut FileTime,
        ) -> i32;
    }
    unsafe {
        let mut create = FileTime { lo: 0, hi: 0 };
        let mut exit = FileTime { lo: 0, hi: 0 };
        let mut kernel = FileTime { lo: 0, hi: 0 };
        let mut user = FileTime { lo: 0, hi: 0 };
        if GetProcessTimes(
            GetCurrentProcess(),
            &mut create,
            &mut exit,
            &mut kernel,
            &mut user,
        ) == 0
        {
            return None;
        }
        let k = ((kernel.hi as u64) << 32) | kernel.lo as u64;
        let u = ((user.hi as u64) << 32) | user.lo as u64;
        Some(k.saturating_add(u))
    }
}

#[cfg(windows)]
fn windows_rss_bytes() -> Option<u64> {
    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool: usize,
        quota_paged_pool: usize,
        quota_peak_non_paged_pool: usize,
        quota_non_paged_pool: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> *mut core::ffi::c_void;
        fn K32GetProcessMemoryInfo(
            process: *mut core::ffi::c_void,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }
    unsafe {
        let mut pmc = ProcessMemoryCounters {
            cb: std::mem::size_of::<ProcessMemoryCounters>() as u32,
            page_fault_count: 0,
            peak_working_set_size: 0,
            working_set_size: 0,
            quota_peak_paged_pool: 0,
            quota_paged_pool: 0,
            quota_peak_non_paged_pool: 0,
            quota_non_paged_pool: 0,
            pagefile_usage: 0,
            peak_pagefile_usage: 0,
        };
        if K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, pmc.cb) == 0 {
            return None;
        }
        Some(pmc.working_set_size as u64)
    }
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

    fn event(msg: &str) -> FlightEvent {
        FlightEvent {
            unix_ms: now_ms(),
            source: "engine".into(),
            kind: "action".into(),
            message: msg.into(),
            slider: None,
        }
    }

    #[test]
    fn rolling_window_drops_samples_older_than_60s_monotonic() {
        let rec = FlightRecorder::new(temp_dir("window"), Some("booth".into()), false);
        rec.push_sample(sample(1_000));
        rec.try_push_event(event("early"));
        rec.advance_mono(Duration::from_secs(61));
        rec.push_sample(sample(70_000));
        let snap = rec.freeze("t", "operator", json!({}));
        assert_eq!(snap.samples.len(), 1);
        assert_eq!(snap.samples[0].unix_ms, 70_000);
        assert!(snap.events.iter().all(|e| e.message != "early"));
    }

    #[test]
    fn stale_events_drop_even_with_no_new_events() {
        let rec = FlightRecorder::new(temp_dir("stale"), Some("booth".into()), false);
        rec.try_push_event(event("old"));
        rec.advance_mono(Duration::from_secs(61));
        let snap = rec.freeze("t", "operator", json!({}));
        assert!(snap.events.is_empty());
    }

    #[test]
    fn draft_frozen_on_open_survives_later_window_and_save() {
        let rec = FlightRecorder::new(temp_dir("draft"), Some("booth".into()), true);
        rec.try_push_event(event("before open"));
        let (token, frozen) = rec.open_draft("operator report", "operator", json!({}));
        rec.try_push_event(event("after open"));
        rec.advance_mono(Duration::from_secs(61));
        rec.try_push_event(event("much later"));
        let saved = rec
            .save_request(
                SaveRequest {
                    title: "held".into(),
                    description: "composer stayed open".into(),
                    snapshot_token: Some(token),
                    impact: "major".into(),
                    ..SaveRequest::default()
                },
                json!({}),
            )
            .unwrap();
        assert_eq!(saved.snapshot.frozen_at_unix_ms, frozen.frozen_at_unix_ms);
        assert!(saved.snapshot.events.iter().any(|e| e.message == "before open"));
        assert!(saved.snapshot.events.iter().all(|e| e.message != "after open"));
        assert!(saved.snapshot.events.iter().all(|e| e.message != "much later"));
    }

    #[test]
    fn physical_fields_are_explicit_and_never_inferred() {
        let rec = FlightRecorder::new(temp_dir("phys"), Some("booth".into()), false);
        let p = rec.physical();
        assert_eq!(p.source, "none");
        assert_eq!(p.observation, "not_recorded");
        assert!(p.stale);
        rec.set_physical_full(
            "operator".into(),
            "beam_seen".into(),
            Some("beam seen on the wall".into()),
            Some(now_ms()),
        );
        let p = rec.physical();
        assert_eq!(p.source, "operator");
        assert_eq!(p.observation, "beam_seen");
        assert_eq!(p.note.as_deref(), Some("beam seen on the wall"));
        assert!(p.timestamp_unix_ms.is_some());
        assert!(p.age_ms.is_some());
    }

    #[test]
    fn host_alias_is_privacy_safe_and_ids_do_not_collide() {
        let dir = temp_dir("alias");
        let rec = FlightRecorder::new(dir.clone(), Some("Nick PC!".into()), true);
        assert_eq!(rec.alias(), "nick-pc");
        let a = rec
            .save_report("one", "d", None, None, false, false, json!({}))
            .unwrap();
        let b = rec
            .save_report("two", "d", None, None, false, false, json!({}))
            .unwrap();
        assert_ne!(a.id, b.id);
        assert!(a.id.starts_with("LL-BUG-"));
        assert!(a.id.contains("-NICK-PC-"));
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
            .save_report(
                "persist",
                "keep me",
                None,
                None,
                false,
                false,
                json!({"path":"/home/dave/show", "url":"http://127.0.0.1:8765/api/state?x=1"}),
            )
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
        assert!(!raw.contains("127.0.0.1"));
        assert!(!raw.contains("8765"));
    }

    #[test]
    fn retention_evicts_oldest_unpinned_and_keeps_pinned() {
        let dir = temp_dir("retain");
        let rec = FlightRecorder::new(dir, Some("booth".into()), true);
        let mut ids = Vec::new();
        for i in 0..MAX_REPORTS {
            let r = rec
                .save_report(&format!("r{i}"), "d", None, None, false, false, json!({}))
                .unwrap();
            ids.push(r.id);
        }
        rec.set_pinned(&ids[0], true).unwrap();
        let extra = rec
            .save_report("overflow", "d", None, None, false, false, json!({}))
            .unwrap();
        let list = rec.list_reports();
        assert!(list.len() <= MAX_REPORTS);
        assert!(list.iter().any(|r| r.id == ids[0] && r.pinned));
        assert!(list.iter().any(|r| r.id == extra.id));
        assert!(!list.iter().any(|r| r.id == ids[1]));
    }

    #[test]
    fn all_pinned_history_rejects_save_without_evicting_incoming() {
        let dir = temp_dir("allpin");
        let rec = FlightRecorder::new(dir.clone(), Some("booth".into()), true);
        let mut ids = Vec::new();
        for i in 0..MAX_REPORTS {
            let r = rec
                .save_report(&format!("r{i}"), "d", None, None, false, false, json!({}))
                .unwrap();
            rec.set_pinned(&r.id, true).unwrap();
            ids.push(r.id);
        }
        let err = rec
            .save_report("lost", "draft stays", None, None, false, false, json!({}))
            .unwrap_err();
        assert!(err.contains("pinned"), "{err}");
        let list = rec.list_reports();
        assert_eq!(list.len(), MAX_REPORTS);
        assert!(list.iter().all(|r| r.pinned));
        for id in ids {
            assert!(dir.join(format!("{id}.json")).exists());
        }
        assert!(!list.iter().any(|r| r.title == "lost"));
    }

    #[test]
    fn all_pinned_50mb_rejects_save() {
        let dir = temp_dir("allpin-bytes");
        let rec = FlightRecorder::new(dir, Some("booth".into()), true);
        let blob = "x".repeat(1_100_000);
        let mut n = 0;
        while rec.list_reports().len() < MAX_REPORTS {
            match rec.save_report(&format!("big{n}"), &blob, None, None, false, false, json!({})) {
                Ok(r) => {
                    rec.set_pinned(&r.id, true).unwrap();
                    n += 1;
                }
                Err(_) => break,
            }
        }
        for r in rec.list_reports() {
            rec.set_pinned(&r.id, true).unwrap();
        }
        let before = rec.list_reports();
        let err = rec
            .save_report("overflow-bytes", &blob, None, None, false, false, json!({}))
            .unwrap_err();
        assert!(err.contains("pinned") || err.contains("full"), "{err}");
        assert_eq!(rec.list_reports().len(), before.len());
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
            slider: None,
        });
        rec.capture_fault("watchdog", "heartbeat expired", json!({"ok": true}));
        rec.advance_mono(Duration::from_secs(120));
        rec.push_sample(sample(now_ms() + 120_000));
        let fault = rec.latest_fault().unwrap();
        assert_eq!(fault.trigger, "watchdog");
        assert!(!fault.events.is_empty());
        let saved = rec
            .save_report("after", "still here", None, None, false, true, json!({}))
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
                slider: None,
            });
        }
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "error".into(),
            message: "same".into(),
            slider: None,
        });
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "error".into(),
            message: "same".into(),
            slider: None,
        });
        let (dropped, coalesced) = rec.queue_stats();
        assert!(dropped > 0 || rec.status()["events"].as_u64().unwrap() <= MAX_WINDOW_EVENTS as u64);
        assert!(coalesced >= 1);
    }

    #[test]
    fn slider_aggregation_restarts_after_the_event_expires() {
        let rec = FlightRecorder::new(temp_dir("slider-expire"), Some("booth".into()), false);
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "slider".into(),
            message: "dimmer".into(),
            slider: Some(SliderAgg {
                control: "dimmer".into(),
                start: 10.0,
                end: 10.0,
                min: 10.0,
                max: 10.0,
                duration_ms: 0,
            }),
        });
        rec.advance_mono(Duration::from_secs(61));
        rec.try_push_event(FlightEvent {
            unix_ms: now_ms(),
            source: "ui".into(),
            kind: "slider".into(),
            message: "dimmer".into(),
            slider: Some(SliderAgg {
                control: "dimmer".into(),
                start: 40.0,
                end: 40.0,
                min: 40.0,
                max: 40.0,
                duration_ms: 0,
            }),
        });
        let snap = rec.freeze("t", "operator", json!({}));
        let sliders: Vec<_> = snap.events.iter().filter(|e| e.kind == "slider").collect();
        assert_eq!(sliders.len(), 1);
        assert_eq!(sliders[0].slider.as_ref().unwrap().end, 40.0);
    }

    #[test]
    fn slider_changes_aggregate_start_end_min_max_duration() {
        let rec = FlightRecorder::new(temp_dir("slider"), Some("booth".into()), false);
        for v in [10.0, 25.0, 5.0, 40.0] {
            rec.try_push_event(FlightEvent {
                unix_ms: now_ms(),
                source: "ui".into(),
                kind: "slider".into(),
                message: "dimmer".into(),
                slider: Some(SliderAgg {
                    control: "dimmer".into(),
                    start: v,
                    end: v,
                    min: v,
                    max: v,
                    duration_ms: 0,
                }),
            });
        }
        rec.try_push_event(event("done"));
        let snap = rec.freeze("t", "operator", json!({}));
        let slider = snap.events.iter().find(|e| e.kind == "slider").unwrap();
        let agg = slider.slider.as_ref().unwrap();
        assert_eq!(agg.start, 10.0);
        assert_eq!(agg.end, 40.0);
        assert_eq!(agg.min, 5.0);
        assert_eq!(agg.max, 40.0);
    }

    #[test]
    fn retention_evicts_oldest_unpinned_when_over_50mb() {
        let dir = temp_dir("bytes");
        let rec = FlightRecorder::new(dir.clone(), Some("booth".into()), true);
        let first = rec
            .save_report("keep", "d", None, None, false, false, json!({}))
            .unwrap();
        rec.set_pinned(&first.id, true).unwrap();
        let blob = "x".repeat(1_100_000);
        for i in 0..50 {
            let _ = rec.save_report(&format!("big{i}"), &blob, None, None, false, false, json!({}));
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
            .save_report(
                "s",
                "d",
                Some("aaaa".into()),
                Some("image/png".into()),
                false,
                false,
                json!({}),
            )
            .unwrap_err();
        assert!(err.contains("approved"));
    }

    #[test]
    fn redaction_strips_home_tokens_urls_and_addresses() {
        let home = std::env::var("HOME").unwrap_or_else(|_| "/home/someone".into());
        let text = redact_text(&format!(
            "file {home}/secret ghp_abcdefghijklmnopqrstuvwxyz1234 http://127.0.0.1:8765/api?x=1 udp 127.0.0.1:9000"
        ));
        assert!(!text.contains(&home) || home.len() < 2);
        assert!(!text.contains("ghp_"));
        assert!(!text.contains("127.0.0.1"));
        assert!(!text.contains("http://"));
        assert!(!text.contains(":8765"));
    }

    #[test]
    fn support_text_is_pasteable_and_offline() {
        let rec = FlightRecorder::new(temp_dir("support"), Some("booth".into()), true);
        let r = rec
            .save_report("Need help", "preview froze", None, None, false, false, json!({}))
            .unwrap();
        let text = rec.support_text(&r.id).unwrap();
        assert!(text.contains("LASER LIVE | BUG REPORT"));
        assert!(text.contains(&r.id));
        assert!(text.contains("Full diagnostic report available locally."));
        assert!(text.contains("PROBLEM"));
        assert!(text.contains("EXPECTED"));
    }

    #[test]
    fn the_host_alias_survives_the_first_start() {
        let dir = temp_dir("alias");
        let first = FlightRecorder::new(dir.clone(), None, true).alias();
        assert!(dir.join("host-alias.json").exists(), "not filed as a corrupt report");
        assert_eq!(FlightRecorder::new(dir, None, true).alias(), first);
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

    #[test]
    fn save_without_frozen_token_is_refused() {
        let rec = FlightRecorder::new(temp_dir("need-draft"), Some("booth".into()), true);
        let err = rec
            .save_request(
                SaveRequest {
                    title: "x".into(),
                    description: "y".into(),
                    ..SaveRequest::default()
                },
                json!({}),
            )
            .unwrap_err();
        assert!(err.contains("frozen"));
    }
}
