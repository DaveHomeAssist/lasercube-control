//! Local HTTP operator API, UDP OSC receiver, safety watchdog, and 60 Hz frame feeder (v1).

use crate::burn::{BeamSpectrum, BurnConfig, BurnController, BurnSnapshot, BurnStatus};
use crate::clip::{load_clip, sanitize_fps, Clip, ClipFile, ClipSnapshot};
use crate::cues::{default_cue_pads, CuePad};
use crate::events::{EventLog, EventSource, SessionEvent};
use crate::osc::{decode_osc_packet, OscCommand};
use crate::osc_feedback::{feedback_messages, resolve_targets, FeedbackSnapshot};
use crate::patterns::{generate_pattern, PatternKind};
use crate::remote::{is_tailnet, RemoteArgs, RemoteConfig};
use crate::safety::{
    is_lit, OutputState, SafetyConfig, SafetyFilter, SafetyTelemetrySnapshot, SharedSafety,
};
use crate::svg_path::{
    build_framing_preview, compute_bounds, parse_svg_polylines, planned_speed,
    resample_constant_velocity,
    Polyline,
};
use crate::live::{LiveTelemetry, SharedLive};
use crate::usb_output::{UsbOutputManager, UsbStatusSnapshot};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const INDEX_HTML: &str = include_str!("ui/index.html");
const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(1500);
const FEEDER_TICK: Duration = Duration::from_millis(16);
const WATCHDOG_POLL: Duration = Duration::from_millis(10);
/// The UI only needs a picture of the stream, not every point of a long burn job.
const MAX_PREVIEW_POINTS: usize = 8_000;
const DEFAULT_BURN_SVG: &str =
    r##"<svg><rect x="10" y="10" width="80" height="80" stroke="#0000ff"/><path d="M 20 50 L 80 50 M 50 20 L 50 80" stroke="#0000ff"/></svg>"##;

#[derive(Copy, Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperatorMode {
    #[default]
    Show,
    Burn,
}

pub struct AppState {
    pub safety: SharedSafety,
    pub allow_usb: bool,
    pub osc_port: u16,
    pub usb: Mutex<UsbOutputManager>,
    /// Live monitor telemetry, readable without the `usb` lock.
    pub live: SharedLive,
    pub inner: Mutex<EngineInner>,
    /// Session event log. Lock it on its own, never while holding another lock.
    pub events: Mutex<EventLog>,
    /// Where the current config-change log entry started, so a slider drag logs
    /// one line from its first value to its last.
    config_trail: Mutex<Option<ConfigTrail>>,
    /// `--osc-feedback` targets, shown in the UI.
    pub osc_feedback: Mutex<Vec<String>>,
    /// Monotonic clock origin for `heartbeat_ms`.
    epoch: Instant,
    /// Last UI heartbeat, in ms since `epoch`. Atomic so the safety watchdog
    /// never waits on the `inner` or `usb` locks (a slow frame build or a
    /// stalled USB call must not delay an auto-blackout).
    heartbeat_ms: AtomicU64,
    /// Last heartbeat from the remote listener, in ms since `epoch`.
    remote_heartbeat_ms: AtomicU64,
    /// Set while the remote listener last armed or switched on the output. The
    /// watchdog then also needs remote heartbeats, so the laser goes dark when
    /// the remote client stops even if a local UI tab keeps heartbeating.
    /// Cleared by any blackout and by a local ARM / LASER ON.
    remote_owned: AtomicBool,
}

struct ConfigTrail {
    event_id: u64,
    source: EventSource,
    safety: SafetyConfig,
    pps: u32,
    pattern: PatternKind,
}

/// What the planned burn path depends on; any change re-plans it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BurnJobKey {
    svg_generation: u64,
    speed_bits: u32,
    pps: u32,
    blue_only: bool,
}

pub struct EngineInner {
    pub op_mode: OperatorMode,
    pub cues: Vec<CuePad>,
    pub active_cue: usize,
    pub pattern: PatternKind,
    pub pps: u32,
    pub burn: BurnController,
    pub burn_polylines: Vec<Polyline>,
    /// Bumped whenever `burn_polylines` is replaced.
    pub svg_generation: u64,
    /// Cached constant-velocity burn path (can be hundreds of thousands of
    /// points), built outside the lock and shared by reference.
    pub burn_job: Option<(BurnJobKey, Arc<Vec<LaserPoint>>)>,
    pub start_time: Instant,
    /// When the feeder last advanced the burn timers.
    pub burn_tick_at: Instant,
    pub last_event: Option<String>,
    pub osc_listening: bool,
    /// Loaded `.ild` / `.svg` clip for the Show Mode player.
    pub clip: Option<Arc<Clip>>,
    /// Clip playback clock (restarted on Play / cue).
    pub clip_started_at: Instant,
}

impl AppState {
    pub fn new(allow_usb: bool, osc_port: u16) -> Arc<Self> {
        let now = Instant::now();
        let safety = SharedSafety::default();
        let usb = UsbOutputManager::new(allow_usb, safety.clone());
        let live = usb.live();
        let burn_polylines = parse_svg_polylines(DEFAULT_BURN_SVG, 0.35).unwrap_or_default();
        Arc::new(Self {
            safety,
            allow_usb,
            osc_port,
            usb: Mutex::new(usb),
            live,
            inner: Mutex::new(EngineInner {
                op_mode: OperatorMode::Show,
                cues: default_cue_pads(),
                active_cue: 1,
                pattern: PatternKind::TestGrid,
                pps: 25_000,
                burn: BurnController::default(),
                burn_polylines,
                svg_generation: 0,
                burn_job: None,
                start_time: now,
                burn_tick_at: now,
                last_event: None,
                osc_listening: false,
                clip: None,
                clip_started_at: now,
            }),
            events: Mutex::new(EventLog::new()),
            config_trail: Mutex::new(None),
            osc_feedback: Mutex::new(Vec::new()),
            epoch: now,
            heartbeat_ms: AtomicU64::new(0),
            remote_heartbeat_ms: AtomicU64::new(0),
            remote_owned: AtomicBool::new(false),
        })
    }

    /// Record one entry in the session event log.
    pub fn log_event(&self, source: EventSource, kind: &'static str, message: impl Into<String>) {
        self.events.lock().unwrap().push(source, kind, message);
    }

    /// The settings a config change log line compares against.
    fn config_before(&self) -> (SafetyConfig, u32, PatternKind) {
        let safety = self.safety.config();
        let inner = self.inner.lock().unwrap();
        (safety, inner.pps, inner.pattern)
    }

    /// Log a safety, scan-rate or pattern change as one line per edit gesture.
    ///
    /// `before` is the state just before this change. While the same source keeps
    /// editing, the line is rewritten to show the change from where the gesture
    /// started to where it is now.
    fn log_config_change(
        &self,
        source: EventSource,
        before: (SafetyConfig, u32, PatternKind),
    ) {
        let after = self.config_before();
        let mut trail = self.config_trail.lock().unwrap();
        let folding = {
            let events = self.events.lock().unwrap();
            trail
                .as_ref()
                .filter(|t| t.source == source && events.foldable_keyed(source, "config") == Some(t.event_id))
                .is_some()
        };
        if !folding {
            if describe_config_change(&before.0, before.1, before.2, &after.0, after.1, after.2).is_empty() {
                return;
            }
            *trail = Some(ConfigTrail {
                event_id: 0,
                source,
                safety: before.0,
                pps: before.1,
                pattern: before.2,
            });
        }
        let t = trail.as_mut().expect("trail set above");
        let changes = describe_config_change(&t.safety, t.pps, t.pattern, &after.0, after.1, after.2);
        let message = if changes.is_empty() {
            "Settings returned to their previous values".to_string()
        } else {
            changes.join(" · ")
        };
        t.event_id = self
            .events
            .lock()
            .unwrap()
            .push_keyed(source, "config", "config", message);
    }


    fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    /// Record a UI heartbeat (lock-free).
    pub fn touch_heartbeat(&self) {
        self.heartbeat_ms.store(self.now_ms(), Ordering::SeqCst);
    }

    /// Time since the last UI heartbeat (lock-free).
    pub fn heartbeat_age(&self) -> Duration {
        let last = self.heartbeat_ms.load(Ordering::SeqCst);
        Duration::from_millis(self.now_ms().saturating_sub(last))
    }

    /// Record a heartbeat from the remote listener (lock-free).
    pub fn touch_remote_heartbeat(&self) {
        self.remote_heartbeat_ms.store(self.now_ms(), Ordering::SeqCst);
    }

    /// Time since the last remote heartbeat (lock-free).
    pub fn remote_heartbeat_age(&self) -> Duration {
        let last = self.remote_heartbeat_ms.load(Ordering::SeqCst);
        Duration::from_millis(self.now_ms().saturating_sub(last))
    }

    /// Note who is pressing ARM / LASER ON. A remote press makes the watchdog
    /// also require remote heartbeats; a local press hands control back.
    pub fn claim_output(&self, remote: bool) {
        if remote {
            self.touch_remote_heartbeat();
        }
        self.remote_owned.store(remote, Ordering::SeqCst);
    }

    /// Heartbeat watchdog. Uses only atomics, so it runs on time even while
    /// another thread holds `inner` or `usb`. Returns true if it disarmed.
    pub fn check_heartbeat_watchdog(&self) -> bool {
        if self.safety.is_armed() && self.heartbeat_age() > WATCHDOG_TIMEOUT {
            // Atomic disarm first: the SafetyFilter blanks from this instant,
            // whatever happens to the locks below.
            self.safety.disarm();
            log::warn!("UI heartbeat watchdog expired (>1500ms) — auto-blackout");
            self.blackout_by(EventSource::Watchdog, Some("Watchdog timeout (>1500ms without UI heartbeat)"));
            return true;
        }
        if self.safety.is_armed()
            && self.remote_owned.load(Ordering::SeqCst)
            && self.remote_heartbeat_age() > WATCHDOG_TIMEOUT
        {
            self.safety.disarm();
            log::warn!("Remote heartbeat watchdog expired (>1500ms) — auto-blackout");
            self.blackout_by(
                EventSource::Watchdog,
                Some("Watchdog timeout (>1500ms without remote heartbeat)"),
            );
            return true;
        }
        false
    }

    #[cfg(test)]
    pub fn blackout(&self, reason: Option<&str>) {
        self.blackout_by(EventSource::Engine, reason);
    }

    /// Blackout and record who asked for it.
    ///
    /// An explicit operator or OSC blackout is always logged. An internal one
    /// (before a USB connect, say) is logged only when it carries a reason or
    /// actually turned output off.
    pub fn blackout_by(&self, source: EventSource, reason: Option<&str>) {
        let prior = self.safety.output_state();
        self.blackout_quiet(reason);
        let explicit = matches!(source, EventSource::Ui | EventSource::Osc | EventSource::Remote);
        if explicit || reason.is_some() || prior != OutputState::Disarmed {
            let mut msg = match reason {
                Some(r) => format!("Blackout: {r}"),
                None => "Blackout".to_string(),
            };
            if prior != OutputState::Disarmed {
                msg.push_str(&format!(" · was {}", state_label(prior)));
            }
            self.log_event(source, "blackout", msg);
        }
    }

    /// Blackout without writing to the session log (the caller logs it).
    fn blackout_quiet(&self, reason: Option<&str>) {
        self.safety.disarm();
        self.remote_owned.store(false, Ordering::SeqCst);
        self.safety.set_burn_motion(None);
        if let Ok(mut usb) = self.usb.lock() {
            usb.disarm();
        }
        let mut inner = self.inner.lock().unwrap();
        if matches!(
            inner.burn.status,
            BurnStatus::Running | BurnStatus::FramingPreview | BurnStatus::Cooldown
        ) {
            inner.burn.abort();
        }
        if let Some(r) = reason {
            inner.last_event = Some(r.to_string());
        }
    }

    pub fn set_operator_mode_by(&self, source: EventSource, mode: OperatorMode) {
        // Switching operator modes ALWAYS disarms first.
        let prior = self.safety.output_state();
        self.blackout_quiet(Some(&format!("Switched to {:?} mode (auto-disarmed)", mode)));
        {
            let mut inner = self.inner.lock().unwrap();
            inner.op_mode = mode;
            // Any mode switch ends the burn job and clears the safety gate and
            // the framing, so re-entering Burn always starts from a fresh gate.
            inner.burn.reset_gate();
        }
        let mut msg = format!("Mode: {:?} (auto-disarmed)", mode);
        if prior != OutputState::Disarmed {
            msg.push_str(&format!(" · was {}", state_label(prior)));
        }
        self.log_event(source, "mode", msg);
    }

    /// Step 2 of the two-step arm: ARMED -> LASER_ON.
    ///
    /// No-op unless the output is ARMED. If the USB layer refuses to arm (no
    /// device, device dropped, read-back fault), the whole system blacks out.
    #[cfg(test)]
    pub fn laser_on(&self) {
        self.laser_on_by(EventSource::Engine);
    }

    pub fn laser_on_by(&self, source: EventSource) {
        if self.safety.output_state() != OutputState::Armed {
            self.log_event(
                source,
                "state",
                format!("LASER ON refused: output is {}, not ARMED", state_label(self.safety.output_state())),
            );
            return;
        }
        self.touch_heartbeat();
        self.inner.lock().unwrap().last_event = None;
        // Bind the result in its own statement so the USB mutex guard is
        // dropped before `blackout()`, which takes the same (non re-entrant)
        // lock. Matching directly on `self.usb.lock().unwrap().arm()` keeps the
        // guard alive through the match arms and deadlocks the arm handler,
        // the feeder/watchdog thread and every later blackout.
        let armed = self.usb.lock().unwrap().arm();
        match armed {
            Ok(()) => {
                // Only go live if nothing disarmed us while the USB arm ran
                // (watchdog, blackout, disconnect). Otherwise make sure the
                // hardware is put back to SET_OUTPUT(0).
                if self
                    .safety
                    .transition(OutputState::Armed, OutputState::LaserOn)
                {
                    self.log_event(source, "state", "LASER ON");
                } else {
                    self.blackout_by(source, Some("LASER ON aborted: disarmed while arming"));
                }
            }
            Err(e) => self.blackout_by(source, Some(&e)),
        }
    }

    /// Load, play, re-time or clear the Show Mode clip.
    fn clip_request(&self, source: EventSource, req: ClipRequest) {
        let clip_cue = self
            .inner
            .lock()
            .unwrap()
            .cues
            .iter()
            .find(|c| c.pattern == PatternKind::Clip)
            .map(|c| c.id);
        let msg = match req.action.as_str() {
            "load" => match load_clip(req.files, req.fps) {
                Ok(clip) => {
                    let snap = clip.snapshot();
                    let mut inner = self.inner.lock().unwrap();
                    inner.clip = Some(Arc::new(clip));
                    inner.clip_started_at = Instant::now();
                    format!(
                        "Clip loaded: {} · {} frame{} · {} pts max · {:.0} fps",
                        snap.name,
                        snap.frames,
                        if snap.frames == 1 { "" } else { "s" },
                        snap.max_points,
                        snap.fps
                    )
                }
                Err(e) => {
                    self.inner.lock().unwrap().last_event = Some(format!("Clip rejected: {e}"));
                    format!("Clip rejected: {e}")
                }
            },
            "play" => {
                if self.inner.lock().unwrap().clip.is_none() {
                    "Play ignored: no clip loaded".to_string()
                } else if let Some(id) = clip_cue {
                    // Same path as the cue pad and OSC /lasercube/cue/<id>.
                    self.trigger_cue_by(source, id);
                    return;
                } else {
                    "Play ignored: no Clip Player pad".to_string()
                }
            }
            "fps" => {
                let mut inner = self.inner.lock().unwrap();
                let fps = sanitize_fps(req.fps.unwrap_or(0.0));
                let Some(clip) = inner.clip.clone() else {
                    return;
                };
                inner.clip = Some(Arc::new(Clip {
                    name: clip.name.clone(),
                    frames: clip.frames.clone(),
                    fps,
                    files: clip.files,
                }));
                format!("Clip rate {fps:.0} fps")
            }
            "clear" => {
                let mut inner = self.inner.lock().unwrap();
                inner.clip = None;
                "Clip cleared".to_string()
            }
            other => format!("Clip action '{other}' ignored"),
        };
        self.log_event(source, "clip", msg);
    }

    pub fn trigger_cue_by(&self, source: EventSource, cue_id: usize) {
        let label = {
            let mut inner = self.inner.lock().unwrap();
            match inner.cues.iter().find(|c| c.id == cue_id).map(|c| (c.pattern, c.label.clone())) {
                Some((pat, label)) => {
                    inner.active_cue = cue_id;
                    inner.pattern = pat;
                    if pat == PatternKind::Clip {
                        inner.clip_started_at = Instant::now();
                    }
                    Some(label)
                }
                None => None,
            }
        };
        match label {
            Some(l) => self.log_event(source, "cue", format!("Cue {cue_id}: {l}")),
            None => self.log_event(source, "cue", format!("Cue {cue_id} ignored: no such pad")),
        }
    }

    /// Capture what OSC feedback reports.
    fn feedback_snapshot(&self) -> FeedbackSnapshot {
        let usb = if !self.allow_usb {
            "sim"
        } else if self.usb.lock().unwrap().status().connected {
            "connected"
        } else {
            "disconnected"
        };
        let dimmer = self.safety.config().brightness_cap;
        let event = self
            .events
            .lock()
            .unwrap()
            .latest_message()
            .unwrap_or_default()
            .to_string();
        let inner = self.inner.lock().unwrap();
        FeedbackSnapshot {
            state: self.safety.output_state(),
            mode: match inner.op_mode {
                OperatorMode::Show => "show",
                OperatorMode::Burn => "burn",
            },
            active_cue: inner.active_cue,
            cues: inner.cues.iter().map(|c| (c.id, c.label.clone())).collect(),
            dimmer,
            watchdog_ok: self.heartbeat_age() <= WATCHDOG_TIMEOUT,
            usb,
            burn: format!("{:?}", inner.burn.status).to_lowercase(),
            event,
        }
    }

    /// The planned burn path for the current SVG, speed, PPS and spectrum.
    /// Planning runs outside the `inner` lock; the result is cached.
    fn burn_job(&self) -> Arc<Vec<LaserPoint>> {
        let (key, polylines, speed) = {
            let inner = self.inner.lock().unwrap();
            let key = BurnJobKey {
                svg_generation: inner.svg_generation,
                speed_bits: inner.burn.config.speed_units_per_sec.to_bits(),
                pps: inner.pps,
                blue_only: inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm,
            };
            if let Some((k, job)) = &inner.burn_job {
                if *k == key {
                    return job.clone();
                }
            }
            (key, inner.burn_polylines.clone(), inner.burn.config.speed_units_per_sec)
        };
        let job = Arc::new(resample_constant_velocity(
            &polylines,
            key.pps,
            speed,
            key.blue_only,
        ));
        self.inner.lock().unwrap().burn_job = Some((key, job.clone()));
        job
    }

    fn current_raw_frame(&self) -> (Vec<LaserPoint>, u32) {
        enum Src {
            Pattern(PatternKind, f32),
            Clip(Arc<Clip>, f32),
            Framing(Vec<Polyline>, f32),
            BurnJob,
            Blank,
        }
        // Copy what the frame needs under the lock, then build it unlocked.
        let (src, pps) = {
            let inner = self.inner.lock().unwrap();
            let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
            let src = match inner.op_mode {
                OperatorMode::Show => match (inner.pattern, &inner.clip) {
                    (PatternKind::Clip, Some(clip)) => {
                        Src::Clip(clip.clone(), inner.clip_started_at.elapsed().as_secs_f32())
                    }
                    (kind, _) => Src::Pattern(kind, phase),
                },
                OperatorMode::Burn => match inner.burn.status {
                    BurnStatus::FramingPreview => Src::Framing(
                        inner.burn_polylines.clone(),
                        inner.burn.config.framing_power_cap,
                    ),
                    BurnStatus::Running => Src::BurnJob,
                    _ => Src::Blank,
                },
            };
            // The dwell guard becomes the Burn stall guard only while this
            // frame is a running burn job; everything else keeps the Show limit.
            let motion = matches!(src, Src::BurnJob)
                .then(|| planned_speed(inner.burn.config.speed_units_per_sec, inner.pps));
            self.safety.set_burn_motion(motion);
            (src, inner.pps)
        };
        let pts = match src {
            Src::Pattern(kind, phase) => generate_pattern(kind, phase),
            Src::Clip(clip, elapsed) => clip.frame_at(elapsed),
            Src::Framing(polylines, cap) => compute_bounds(&polylines)
                .map(|b| build_framing_preview(b, cap))
                .unwrap_or_else(|| vec![LaserPoint::blanked(0.0, 0.0)]),
            Src::BurnJob => self.burn_job().as_ref().clone(),
            Src::Blank => vec![LaserPoint::blanked(0.0, 0.0)],
        };
        (pts, pps)
    }

    /// Advance the burn controller by the wall time since the last tick.
    pub fn tick_burn(&self) {
        let (running, pps) = {
            let inner = self.inner.lock().unwrap();
            (inner.burn.status == BurnStatus::Running, inner.pps)
        };
        // One pass = one full traverse of the planned path at the current PPS.
        let pass_secs = if running {
            self.burn_job().len() as f32 / pps.max(1) as f32
        } else {
            0.0
        };
        let laser_on = self.safety.is_laser_on();
        let event = {
            let mut inner = self.inner.lock().unwrap();
            let now = Instant::now();
            let dt = now.duration_since(inner.burn_tick_at).as_secs_f32();
            inner.burn_tick_at = now;
            let event = inner.burn.tick(dt, laser_on, pass_secs);
            if inner.burn.status != BurnStatus::Running || inner.op_mode != OperatorMode::Burn {
                self.safety.set_burn_motion(None);
            }
            if let Some(e) = &event {
                inner.last_event = Some(e.clone());
            }
            event
        };
        // The event log is locked on its own, never under `inner`.
        if let Some(e) = event {
            log::info!("Burn: {e}");
            self.log_event(EventSource::Engine, "burn", e);
        }
    }

    /// One pass of the background feeder: watchdogs first, then output.
    pub fn feeder_tick(&self) {
        // 1. Heartbeat watchdog: lock-free, always first.
        self.check_heartbeat_watchdog();

        // 2. USB disconnect -> blackout.
        let disconnect_reason = self.usb.lock().unwrap().take_disconnect_reason();
        if let Some(reason) = disconnect_reason {
            self.usb.lock().unwrap().disconnect();
            self.blackout_by(EventSource::Engine, Some(&reason));
        }

        // 3. Burn framing / pass / cooldown progression.
        self.tick_burn();

        // 4. Burn job watchdog.
        let burn_expired = self.inner.lock().unwrap().burn.check_watchdog_expired();
        if burn_expired {
            self.blackout_by(EventSource::Watchdog, Some("Burn job watchdog expired — auto-blackout"));
        }

        // 5. Output.
        if self.allow_usb {
            let (pts, _) = self.current_raw_frame();
            let usb = self.usb.lock().unwrap();
            if usb.status().connected {
                if self.safety.is_laser_on() {
                    usb.send_frame(pts);
                } else {
                    usb.send_frame(vec![]);
                }
            }
        }
    }
}

/// Background 60 Hz frame feeder + burn watchdog thread.
pub fn spawn_feeder(state: Arc<AppState>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || loop {
        std::thread::sleep(FEEDER_TICK);
        state.feeder_tick();
    })
}

/// Dedicated heartbeat watchdog thread. It shares no lock with the feeder
/// before it disarms, so a feeder stalled on `inner` or `usb` (slow frame
/// build, blocked USB write) cannot delay the 1.5 s auto-blackout.
pub fn spawn_watchdog(state: Arc<AppState>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || loop {
        std::thread::sleep(WATCHDOG_POLL);
        state.check_heartbeat_watchdog();
    })
}

#[derive(Serialize)]
struct PreviewPoint {
    x: f32,
    y: f32,
    r: u8,
    g: u8,
    b: u8,
    lit: bool,
}

#[derive(Serialize)]
struct StateResponse {
    mode: &'static str,
    op_mode: OperatorMode,
    allow_usb: bool,
    usb: UsbStatusSnapshot,
    live: LiveTelemetry,
    output_state: OutputState,
    armed: bool,
    watchdog_ok: bool,
    osc_port: u16,
    osc_listening: bool,
    osc_feedback: Vec<String>,
    events_rev: u64,
    last_event: Option<String>,
    cues: Vec<CuePad>,
    active_cue: usize,
    pattern: PatternKind,
    pps: u32,
    safety: SafetyConfig,
    telemetry: SafetyTelemetrySnapshot,
    burn: BurnSnapshot,
    clip: Option<ClipSnapshot>,
    clip_frame: usize,
    point_count: usize,
    est_fps: f32,
    preview: Vec<PreviewPoint>,
}

#[derive(Deserialize)]
struct ConfigUpdate {
    pattern: Option<PatternKind>,
    pps: Option<u32>,
    safety: Option<SafetyConfig>,
}

#[derive(Deserialize)]
struct ModeUpdate {
    op_mode: OperatorMode,
}

#[derive(Deserialize)]
struct CueTrigger {
    id: usize,
}

#[derive(Deserialize)]
struct ClipRequest {
    /// "load" (with `files`), "play", "fps" or "clear".
    action: String,
    #[serde(default)]
    files: Vec<ClipFile>,
    fps: Option<f32>,
}

#[derive(Deserialize)]
struct BurnUpdate {
    gate_confirmed: Option<bool>,
    action: Option<String>,
    config: Option<BurnConfig>,
    svg: Option<String>,
}

pub fn run_server(
    port: u16,
    osc_port: u16,
    allow_usb: bool,
    osc_feedback: &[String],
    allow_host: &[String],
    remote: Option<&RemoteArgs>,
) -> Result<(), Box<dyn std::error::Error>> {
    let extra_hosts: Arc<[String]> = validate_allow_hosts(allow_usb, allow_host)?.into();
    let feedback_targets = resolve_targets(osc_feedback, osc_port)?;
    // Remote control: validate, load the token and bind before any USB connect,
    // so a bad address, token file or busy port stops the start cleanly.
    let remote = remote.map(RemoteConfig::load).transpose()?.map(Arc::new);
    let remote_listener = match &remote {
        Some(r) => Some(bind_remote(r.listen)?),
        None => None,
    };
    let state = AppState::new(allow_usb, osc_port);
    *state.osc_feedback.lock().unwrap() = feedback_targets.iter().map(|a| a.to_string()).collect();
    state.log_event(
        EventSource::Engine,
        "engine",
        format!(
            "Engine started · {} · UI http://127.0.0.1:{port} · OSC udp {osc_port}{} · DISARMED",
            if allow_usb { "USB enabled" } else { "simulator only" },
            if feedback_targets.is_empty() {
                String::new()
            } else {
                format!(
                    " · feedback to {}",
                    feedback_targets.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(", ")
                )
            }
        ),
    );
    if !extra_hosts.is_empty() {
        state.log_event(
            EventSource::Engine,
            "security",
            format!("Simulator-only --allow-host: also accepting Host/Origin {}", extra_hosts.join(", ")),
        );
    }
    if let Some(r) = &remote {
        // The token file path only; the token itself is never logged.
        if r.token_created {
            log::warn!("Remote token file created at {}", r.token_file.display());
        }
        state.log_event(
            EventSource::Engine,
            "security",
            format!(
                "Remote control ON at http://{} · bearer token from {}{} · Tailscale clients only · disarm/blackout always accepted",
                r.listen,
                r.token_file.display(),
                if r.token_created { " (new)" } else { "" }
            ),
        );
    }

    if allow_usb {
        let mut usb = state.usb.lock().unwrap();
        match usb.connect(25_000) {
            Ok(()) => {
                drop(usb);
                state.log_event(EventSource::Engine, "usb", "USB connected at startup (output held off)");
            }
            Err(e) => {
                drop(usb);
                log::info!("USB not connected at startup ({e}); use Connect USB in the UI");
                state.log_event(EventSource::Engine, "usb", format!("USB not connected at startup: {e}"));
            }
        }
    }

    // Ctrl+C handler: blackout + clean USB disconnect.
    {
        let s = state.clone();
        let _ = ctrlc::set_handler(move || {
            log::warn!("Ctrl+C received — blackout & shutdown");
            s.blackout_by(EventSource::Engine, Some("Ctrl+C shutdown"));
            if let Ok(mut usb) = s.usb.lock() {
                usb.disconnect();
            }
            std::process::exit(0);
        });
    }

    // UDP OSC receiver thread.
    {
        let s = state.clone();
        std::thread::spawn(move || {
            let bind_addr = format!("127.0.0.1:{osc_port}");
            match UdpSocket::bind(&bind_addr) {
                Ok(sock) => {
                    s.inner.lock().unwrap().osc_listening = true;
                    log::info!("OSC receiver listening on udp://{bind_addr}");
                    let mut buf = [0u8; 1024];
                    while let Ok((len, _)) = sock.recv_from(&mut buf) {
                        if let Some(cmd) = decode_osc_packet(&buf[..len]) {
                            match cmd {
                                OscCommand::Blackout => s.blackout_by(EventSource::Osc, Some("OSC /lasercube/blackout")),
                                OscCommand::Cue(n) => s.trigger_cue_by(EventSource::Osc, n),
                                OscCommand::Dimmer(d) => {
                                    let before = s.config_before();
                                    s.safety.set_dimmer(d);
                                    s.log_config_change(EventSource::Osc, before);
                                }
                                OscCommand::Mode(m) => match m.as_str() {
                                    "burn" => s.set_operator_mode_by(EventSource::Osc, OperatorMode::Burn),
                                    _ => s.set_operator_mode_by(EventSource::Osc, OperatorMode::Show),
                                },
                            }
                        }
                    }
                }
                Err(e) => {
                    log::warn!("OSC bind failed on {bind_addr}: {e}");
                    s.log_event(EventSource::Engine, "engine", format!("OSC receiver failed to bind {bind_addr}: {e}"));
                }
            }
        });
    }

    // OSC status feedback (Companion, QLab, Millumin): read-only, opt-in.
    if !feedback_targets.is_empty() {
        spawn_osc_feedback(state.clone(), feedback_targets);
    }

    spawn_watchdog(state.clone());
    spawn_feeder(state.clone());

    let addr = format!("127.0.0.1:{port}");
    let listener = TcpListener::bind(&addr)?;
    println!("lasercube-control v1 operator UI running at http://{addr}");
    println!(
        "Mode: {} | OSC: udp://127.0.0.1:{osc_port} | State: DISARMED",
        if allow_usb { "USB-ENABLED" } else { "SIMULATOR-ONLY" }
    );
    if !extra_hosts.is_empty() {
        println!(
            "Extra allowed hosts (simulator only): {}; keep the firewall rule in place",
            extra_hosts.join(", ")
        );
    }
    if let (Some(r), Some(remote_listener)) = (remote, remote_listener) {
        println!(
            "Remote control ON: http://{} (bearer token from {}; Tailscale clients only)",
            r.listen,
            r.token_file.display()
        );
        let s = state.clone();
        std::thread::spawn(move || {
            for stream in remote_listener.incoming() {
                match stream {
                    Ok(stream) => {
                        let Ok(peer) = stream.peer_addr() else { continue };
                        let s = s.clone();
                        let r = r.clone();
                        std::thread::spawn(move || {
                            let _ = handle_connection(stream, &s, port, &[], Some((&r, peer.ip())));
                        });
                    }
                    Err(e) => log::error!("Remote accept error: {e}"),
                }
            }
        });
    }

    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let s = state.clone();
                let hosts = extra_hosts.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &s, port, &hosts, None);
                });
            }
            Err(e) => log::error!("Accept error: {e}"),
        }
    }
    Ok(())
}

/// Validate `--allow-host` entries and return them normalised (lowercase `host:port`).
///
/// Extra hosts exist only so the *simulator* can be viewed through a port-forward
/// (e.g. `100.123.118.113:8765` on Nick's PC). Combining them with `--allow-usb` is a
/// hard startup error, never a silent ignore: live mode stays 127.0.0.1/localhost only.
pub fn validate_allow_hosts(allow_usb: bool, hosts: &[String]) -> Result<Vec<String>, String> {
    if hosts.is_empty() {
        return Ok(Vec::new());
    }
    if allow_usb {
        return Err(format!(
            "--allow-host ({}) is simulator-only and cannot be combined with --allow-usb. \
             Live USB mode accepts only 127.0.0.1/localhost; drive it locally or over RustDesk.",
            hosts.join(", ")
        ));
    }
    hosts
        .iter()
        .map(|raw| {
            let h = raw.trim().to_ascii_lowercase();
            let bad = || {
                format!("--allow-host {raw:?} must be HOST:PORT (e.g. 100.123.118.113:8765), no scheme or path")
            };
            if h.is_empty() || h.contains("://") || h.contains('/') || h.chars().any(char::is_whitespace) {
                return Err(bad());
            }
            let (name, port) = h.rsplit_once(':').ok_or_else(bad)?;
            if name.is_empty() || name.ends_with(':') || !port.parse::<u16>().is_ok_and(|p| p != 0) {
                return Err(bad());
            }
            Ok(h)
        })
        .collect()
}

/// Bind the `--remote-listen` socket, with a hint for the usual Windows causes.
fn bind_remote(addr: SocketAddr) -> Result<TcpListener, String> {
    TcpListener::bind(addr).map_err(|e| {
        format!(
            "--remote-listen {addr}: cannot listen ({e}). Is Tailscale up with this address (`tailscale ip -4`)? \
             Is the port taken, e.g. by a Windows port forward (`netsh interface portproxy show all`)?"
        )
    })
}

/// The request headers the API guard needs.
///
/// Holds the `Authorization` value, so it deliberately has no `Debug` impl and
/// is never logged whole.
#[derive(Default)]
struct RequestHeaders {
    host: Option<String>,
    origin: Option<String>,
    content_type: Option<String>,
    authorization: Option<String>,
}

/// Decide whether a request may reach the operator API.
///
/// Any web page open in the same browser can send requests to 127.0.0.1. Without
/// this guard, a page on another site could unlock, arm and heartbeat the laser
/// with plain `text/plain` POSTs (CSRF), and a DNS-rebinding page could do the same
/// under its own hostname. So every request must name this server in `Host`, and
/// every POST must also carry this server's `Origin` and a JSON `Content-Type`
/// (a cross-site page cannot send `application/json` without a CORS preflight,
/// which this server never approves).
///
/// `extra_hosts` (from `--allow-host`, simulator only) are accepted alongside the
/// local hosts. They are always empty when `--allow-usb` is set.
///
/// The panic stop (`POST /api/disarm`) is always accepted: stopping output is the
/// safe direction, and it must never fail on a header detail.
fn check_request(
    method: &str,
    path: &str,
    headers: &RequestHeaders,
    port: u16,
    extra_hosts: &[String],
) -> Result<(), (&'static str, &'static str)> {
    if method == "POST" && (path == "/api/disarm" || path == "/api/blackout") {
        return Ok(());
    }

    let mut allowed_hosts = vec![format!("127.0.0.1:{port}"), format!("localhost:{port}")];
    allowed_hosts.extend(extra_hosts.iter().cloned());
    let host_ok = headers
        .host
        .as_deref()
        .is_some_and(|h| allowed_hosts.iter().any(|l| l.eq_ignore_ascii_case(h)));
    if !host_ok {
        return Err((
            "403 Forbidden",
            "Forbidden: the Host header must be 127.0.0.1 or localhost on this port",
        ));
    }

    if method == "POST" {
        let origin_ok = headers.origin.as_deref().is_some_and(|o| {
            allowed_hosts
                .iter()
                .any(|l| o.eq_ignore_ascii_case(&format!("http://{l}")))
        });
        if !origin_ok {
            return Err((
                "403 Forbidden",
                "Forbidden: POST requests must come from this operator UI (Origin)",
            ));
        }

        let is_json = headers.content_type.as_deref().is_some_and(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
        if !is_json {
            return Err((
                "415 Unsupported Media Type",
                "POST requests must use Content-Type: application/json",
            ));
        }
    }

    Ok(())
}

/// Decide whether a request on the remote (Tailscale) listener may reach the API.
///
/// - The client must be in 100.64.0.0/10, or nothing is accepted from it.
/// - The panic stops (`POST /api/disarm`, `POST /api/blackout`) are always
///   accepted from such a client, token or not.
/// - Everything else needs `Authorization: Bearer <token>` (401 otherwise).
///   The token replaces the `Host` / `Origin` proof the local listener uses.
/// - A request that carries an `Origin` other than this listener's own is
///   refused, so a web page can never drive the laser through this listener.
/// - POSTs must be `application/json`, as on the local listener.
fn check_remote_request(
    method: &str,
    path: &str,
    headers: &RequestHeaders,
    remote: &RemoteConfig,
    peer: IpAddr,
) -> Result<(), (&'static str, &'static str)> {
    if !is_tailnet(peer) {
        return Err((
            "403 Forbidden",
            "Forbidden: remote control accepts Tailscale clients (100.64.0.0/10) only",
        ));
    }
    if method == "POST" && (path == "/api/disarm" || path == "/api/blackout") {
        return Ok(());
    }
    if !remote.authorized(headers.authorization.as_deref()) {
        return Err((
            "401 Unauthorized",
            "Unauthorized: remote requests need Authorization: Bearer <token>",
        ));
    }
    if headers
        .origin
        .as_deref()
        .is_some_and(|o| !o.eq_ignore_ascii_case(&remote.origin()))
    {
        return Err((
            "403 Forbidden",
            "Forbidden: the Origin does not match this remote listener",
        ));
    }
    if method == "POST" {
        let is_json = headers.content_type.as_deref().is_some_and(|ct| {
            ct.split(';')
                .next()
                .unwrap_or("")
                .trim()
                .eq_ignore_ascii_case("application/json")
        });
        if !is_json {
            return Err((
                "415 Unsupported Media Type",
                "POST requests must use Content-Type: application/json",
            ));
        }
    }
    Ok(())
}

/// Serve one HTTP request. `remote` is set for connections on the
/// `--remote-listen` socket (with the client's address); `None` is the
/// unchanged local 127.0.0.1 listener.
fn handle_connection(
    mut stream: TcpStream,
    state: &AppState,
    port: u16,
    extra_hosts: &[String],
    remote: Option<(&RemoteConfig, IpAddr)>,
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut reader = BufReader::new(stream.try_clone()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line)? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = request_line.split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let (method, path) = (parts[0], parts[1]);

    let mut content_length = 0usize;
    let mut headers = RequestHeaders::default();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            let v = v.trim();
            if k.eq_ignore_ascii_case("content-length") {
                content_length = v.parse().unwrap_or(0);
            } else if k.eq_ignore_ascii_case("host") {
                headers.host = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("origin") {
                headers.origin = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("content-type") {
                headers.content_type = Some(v.to_string());
            } else if k.eq_ignore_ascii_case("authorization") {
                headers.authorization = Some(v.to_string());
            }
        }
    }

    // 8 MiB: room for base64 .ild clips. The local listener binds 127.0.0.1
    // only; the remote listener is tailnet-only.
    let mut body = vec![0u8; content_length.min(8 * 1024 * 1024)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }

    let verdict = match remote {
        None => check_request(method, path, &headers, port, extra_hosts),
        Some((cfg, peer)) => check_remote_request(method, path, &headers, cfg, peer),
    };
    if let Err((status, reason)) = verdict {
        match remote {
            None => {
                log::warn!(
                    "Rejected {method} {path} (Host {:?}, Origin {:?}): {reason}",
                    headers.host,
                    headers.origin
                );
                state.log_event(
                    EventSource::Engine,
                    "security",
                    format!(
                        "Rejected {method} {path} from Origin {} (Host {})",
                        headers.origin.as_deref().unwrap_or("none"),
                        headers.host.as_deref().unwrap_or("none")
                    ),
                );
            }
            // Never log the Authorization header.
            Some((_, peer)) => {
                log::warn!(
                    "Rejected remote {method} {path} from {peer} (Origin {:?}): {reason}",
                    headers.origin
                );
                state.log_event(
                    EventSource::Engine,
                    "security",
                    format!("Rejected remote {method} {path} from {peer}: {reason}"),
                );
            }
        }
        return send_response(&mut stream, status, "text/plain; charset=utf-8", reason.as_bytes());
    }

    // Who the session log credits, and whether this client must keep the
    // remote heartbeat alive.
    let is_remote = remote.is_some();
    let src = if is_remote { EventSource::Remote } else { EventSource::Ui };

    match (method, path) {
        ("GET", "/") => send_response(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML.as_bytes()),
        ("GET", "/api/state") => send_json(&mut stream, &build_state_response(state)),
        ("GET", "/api/live") => send_json(&mut stream, &state.live.snapshot()),
        ("GET", p) if p == "/api/events" || p.starts_with("/api/events?") => {
            let since = query_param(p, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let log = state.events.lock().unwrap();
            let body = EventsResponse {
                rev: log.rev(),
                total: log.len(),
                events: log.since(since),
            };
            drop(log);
            send_json(&mut stream, &body)
        }
        ("POST", "/api/config") => {
            if let Ok(update) = serde_json::from_slice::<ConfigUpdate>(&body) {
                let before = state.config_before();
                if let Some(cfg) = update.safety {
                    state.safety.set_config(cfg);
                }
                let mut inner = state.inner.lock().unwrap();
                if let Some(p) = update.pattern {
                    inner.pattern = p;
                }
                if let Some(pps) = update.pps {
                    inner.pps = state.usb.lock().unwrap().set_pps(pps);
                }
                drop(inner);
                state.log_config_change(src, before);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/mode") => {
            if let Ok(req) = serde_json::from_slice::<ModeUpdate>(&body) {
                state.set_operator_mode_by(src, req.op_mode);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/cue") => {
            if let Ok(req) = serde_json::from_slice::<CueTrigger>(&body) {
                state.trigger_cue_by(src, req.id);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/clip") => {
            if let Ok(req) = serde_json::from_slice::<ClipRequest>(&body) {
                state.clip_request(src, req);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/arm_step") => {
            // Step 1: DISARMED -> ARMED (still blanked)
            let prior = state.safety.output_state();
            state.claim_output(is_remote);
            state.touch_heartbeat();
            state.safety.set_output_state(OutputState::Armed);
            let msg = match prior {
                OutputState::Disarmed => "ARMED (output still blanked)".to_string(),
                other => format!("ARM pressed while {}: now ARMED (output blanked)", state_label(other)),
            };
            state.log_event(src, "state", msg);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/laser_on") => {
            // Step 2: ARMED -> LASER_ON
            state.claim_output(is_remote);
            state.laser_on_by(src);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/blackout") | ("POST", "/api/disarm") => {
            state.blackout_by(src, None);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/burn") => {
            if let Ok(req) = serde_json::from_slice::<BurnUpdate>(&body) {
                let mut notes: Vec<String> = Vec::new();
                let mut inner = state.inner.lock().unwrap();
                if let Some(g) = req.gate_confirmed {
                    if inner.burn.gate_confirmed != g {
                        notes.push(if g {
                            "Burn safety gate confirmed".into()
                        } else {
                            "Burn safety gate cleared".into()
                        });
                    }
                    inner.burn.gate_confirmed = g;
                    if !g {
                        inner.burn.reset_idle();
                    }
                }
                if let Some(cfg) = req.config {
                    let cfg = cfg.sanitized();
                    let old = &inner.burn.config;
                    if old.spectrum != cfg.spectrum {
                        notes.push(format!("Burn spectrum: {:?}", cfg.spectrum));
                    }
                    if old.speed_units_per_sec != cfg.speed_units_per_sec {
                        notes.push(format!("Burn speed {:.2} units/s", cfg.speed_units_per_sec));
                    }
                    if old.passes != cfg.passes {
                        notes.push(format!("Burn passes {}", cfg.passes));
                    }
                    inner.burn.config = cfg;
                }
                if let Some(svg) = req.svg {
                    match parse_svg_polylines(&svg, 0.35) {
                        Ok(pls) => {
                            notes.push(format!("SVG loaded: {} paths", pls.len()));
                            inner.burn_polylines = pls;
                            inner.svg_generation += 1;
                            // New artwork: earlier framing no longer applies,
                            // and a job in progress must not switch paths.
                            inner.burn.invalidate_framing();
                            if inner.burn.is_job_active() {
                                inner.burn.reset_idle();
                                notes.push("SVG changed: burn job stopped".into());
                                inner.last_event =
                                    Some("SVG changed: burn job stopped".to_string());
                            }
                        }
                        Err(e) => {
                            notes.push(format!("SVG rejected: {e}"));
                            inner.last_event = Some(e);
                        }
                    }
                }
                if let Some(act) = req.action {
                    match act.as_str() {
                        "framing" => match inner.burn.start_framing() {
                            Ok(()) => notes.push("Burn framing preview started".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "start" => match inner.burn.start_burn() {
                            Ok(()) => notes.push("Burn job started (pass 1)".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "stop" => {
                            inner.burn.reset_idle();
                            notes.push("Burn job stopped".into());
                        }
                        _ => {}
                    }
                }
                drop(inner);
                for n in notes {
                    // Speed drags fold into one line, like other settings.
                    if n.starts_with("Burn speed") {
                        state.events.lock().unwrap().push_keyed(src, "burn", "burn-speed", n);
                    } else {
                        state.log_event(src, "burn", n);
                    }
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/connect") => {
            state.blackout_by(EventSource::Engine, None);
            let pps = state.inner.lock().unwrap().pps;
            let result = state.usb.lock().unwrap().connect(pps);
            match result {
                Ok(()) => state.log_event(src, "usb", "USB connected (output held off)"),
                Err(e) => {
                    state.log_event(src, "usb", format!("USB connect failed: {e}"));
                    state.inner.lock().unwrap().last_event = Some(e);
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/disconnect") => {
            state.blackout_by(EventSource::Engine, None);
            state.usb.lock().unwrap().disconnect();
            state.log_event(src, "usb", "USB disconnected");
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/heartbeat") => {
            if is_remote {
                state.touch_remote_heartbeat();
            }
            state.touch_heartbeat();
            let json = format!("{{\"armed\":{}}}", state.safety.is_laser_on());
            send_response(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        _ => send_response(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

#[derive(Serialize)]
struct EventsResponse {
    rev: u64,
    total: usize,
    events: Vec<SessionEvent>,
}

/// The value of `key` in a path's query string, if present.
fn query_param<'a>(path: &'a str, key: &str) -> Option<&'a str> {
    let (_, query) = path.split_once('?')?;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
        (k == key).then_some(v)
    })
}

fn state_label(s: OutputState) -> &'static str {
    match s {
        OutputState::Disarmed => "DISARMED",
        OutputState::Armed => "ARMED",
        OutputState::LaserOn => "LASER ON",
    }
}

fn pct(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

/// Human-readable list of what changed between two settings snapshots.
fn describe_config_change(
    a: &SafetyConfig,
    a_pps: u32,
    a_pat: PatternKind,
    b: &SafetyConfig,
    b_pps: u32,
    b_pat: PatternKind,
) -> Vec<String> {
    let mut out = Vec::new();
    let onoff = |v: bool| if v { "on" } else { "off" };
    if a.brightness_cap != b.brightness_cap {
        out.push(format!("Dimmer {} → {}", pct(a.brightness_cap), pct(b.brightness_cap)));
    }
    if a_pps != b_pps {
        out.push(format!("Scan rate {a_pps} → {b_pps} pps"));
    }
    if a.max_pps != b.max_pps {
        out.push(format!("Max scan rate {} → {} pps", a.max_pps, b.max_pps));
    }
    if a_pat != b_pat {
        out.push(format!("Pattern {a_pat:?} → {b_pat:?}"));
    }
    let nums = [
        ("Keep-in X min", a.x_min, b.x_min),
        ("Keep-in X max", a.x_max, b.x_max),
        ("Horizon Y min", a.y_min, b.y_min),
        ("Keep-in Y max", a.y_max, b.y_max),
        ("Scale X", a.scale_x, b.scale_x),
        ("Scale Y", a.scale_y, b.scale_y),
        ("Offset X", a.offset_x, b.offset_x),
        ("Offset Y", a.offset_y, b.offset_y),
        ("Dwell radius", a.dwell_radius, b.dwell_radius),
        ("Dwell max ms", a.dwell_max_ms, b.dwell_max_ms),
    ];
    for (name, x, y) in nums {
        if x != y {
            out.push(format!("{name} {x:.2} → {y:.2}"));
        }
    }
    if a.flip_x != b.flip_x {
        out.push(format!("Flip X {}", onoff(b.flip_x)));
    }
    if a.flip_y != b.flip_y {
        out.push(format!("Flip Y {}", onoff(b.flip_y)));
    }
    if a.dwell_guard_enabled != b.dwell_guard_enabled {
        out.push(format!("Dwell guard {}", onoff(b.dwell_guard_enabled)));
    }
    if a.keep_out_masks != b.keep_out_masks {
        let names = |m: &[crate::safety::ZoneRect]| {
            if m.is_empty() {
                "none".to_string()
            } else {
                m.iter().map(|z| z.label.as_str()).collect::<Vec<_>>().join(", ")
            }
        };
        out.push(format!(
            "Keep-out masks {} → {}",
            names(&a.keep_out_masks),
            names(&b.keep_out_masks)
        ));
    }
    out
}

/// Send read-only status feedback to every `--osc-feedback` target.
fn spawn_osc_feedback(state: Arc<AppState>, targets: Vec<SocketAddr>) {
    std::thread::spawn(move || {
        let sock = match UdpSocket::bind("0.0.0.0:0") {
            Ok(s) => s,
            Err(e) => {
                log::warn!("OSC feedback socket failed: {e}");
                state.log_event(EventSource::Engine, "engine", format!("OSC feedback disabled: {e}"));
                return;
            }
        };
        let _ = sock.set_nonblocking(true);
        log::info!(
            "OSC feedback to {}",
            targets.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", ")
        );
        let mut prev: Option<FeedbackSnapshot> = None;
        let mut last_full = Instant::now();
        loop {
            let snap = state.feedback_snapshot();
            let full = last_full.elapsed() >= Duration::from_secs(1);
            let msgs = feedback_messages(&snap, if full { None } else { prev.as_ref() });
            if full {
                last_full = Instant::now();
            }
            for m in &msgs {
                for t in &targets {
                    // UDP is fire-and-forget: a closed port or full buffer must never stall anything.
                    let _ = sock.send_to(m, t);
                }
            }
            prev = Some(snap);
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

fn build_state_response(state: &AppState) -> StateResponse {
    let (mut raw, pps) = state.current_raw_frame();
    let mut filter = SafetyFilter::new(state.safety.clone());
    filter.apply(&mut raw, pps);

    let point_count = raw.len().max(1);
    let est_fps = pps as f32 / point_count as f32;

    let stride = raw.len().div_ceil(MAX_PREVIEW_POINTS).max(1);
    let preview = raw
        .iter()
        .step_by(stride)
        .map(|p| {
            let lit = is_lit(p);
            let dim = |c: u16| -> u8 {
                (((c as u32 * p.intensity as u32) / 65535) * 255 / 65535) as u8
            };
            PreviewPoint {
                x: p.x,
                y: p.y,
                r: if lit { dim(p.r) } else { 0 },
                g: if lit { dim(p.g) } else { 0 },
                b: if lit { dim(p.b) } else { 0 },
                lit,
            }
        })
        .collect();

    let usb = state.usb.lock().unwrap().status();
    let osc_feedback = state.osc_feedback.lock().unwrap().clone();
    let events_rev = state.events.lock().unwrap().rev();
    let inner = state.inner.lock().unwrap();
    let out_state = state.safety.output_state();

    StateResponse {
        mode: if state.allow_usb && usb.connected {
            "usb-live"
        } else if state.allow_usb {
            "usb-idle"
        } else {
            "simulator"
        },
        op_mode: inner.op_mode,
        allow_usb: state.allow_usb,
        usb,
        live: state.live.snapshot(),
        output_state: out_state,
        armed: out_state == OutputState::LaserOn,
        watchdog_ok: state.heartbeat_age() <= WATCHDOG_TIMEOUT,
        osc_port: state.osc_port,
        osc_listening: inner.osc_listening,
        osc_feedback,
        events_rev,
        last_event: inner.last_event.clone(),
        cues: inner.cues.clone(),
        active_cue: inner.active_cue,
        pattern: inner.pattern,
        pps,
        safety: state.safety.config(),
        telemetry: state.safety.telemetry(),
        burn: inner.burn.snapshot(),
        clip: inner.clip.as_ref().map(|c| c.snapshot()),
        clip_frame: inner
            .clip
            .as_ref()
            .map(|c| c.frame_index(inner.clip_started_at.elapsed().as_secs_f32()))
            .unwrap_or(0),
        point_count,
        est_fps,
        preview,
    }
}

fn send_json<T: Serialize>(stream: &mut TcpStream, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_vec(value).unwrap_or_default();
    send_response(stream, "200 OK", "application/json", &json)
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let auth = if status.starts_with("401") {
        "WWW-Authenticate: Bearer realm=\"lasercube-control\"\r\n"
    } else {
        ""
    };
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{auth}Cache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: u16 = 8765;

    fn lit_fraction_of_burn_job(state: &AppState, speed: f32) -> f32 {
        {
            let mut inner = state.inner.lock().unwrap();
            inner.op_mode = OperatorMode::Burn;
            inner.burn.gate_confirmed = true;
            inner.burn.config.speed_units_per_sec = speed;
            inner.burn.status = BurnStatus::Running;
            inner.burn.current_pass = 1;
        }
        let (mut raw, pps) = state.current_raw_frame();
        let planned = raw.iter().filter(|p| is_lit(p)).count();
        let mut filter = SafetyFilter::new(state.safety.clone());
        filter.apply(&mut raw, pps);
        raw.iter().filter(|p| is_lit(p)).count() as f32 / planned as f32
    }

    /// Gate 3 gap: the dwell guard blanked 34-83 % of a burn at normal
    /// speeds. With the Burn stall guard every planned lit point stays lit,
    /// and the Show guard is untouched once the job stops.
    #[test]
    fn running_burn_job_is_not_blanked_by_the_dwell_guard() {
        for speed in [0.15_f32, 0.5, 1.0, 2.0] {
            let state = AppState::new(false, 0);
            go_live(&state);
            let lit = lit_fraction_of_burn_job(&state, speed);
            assert!(lit >= 0.999, "speed {speed}: only {:.1}% lit", lit * 100.0);
            assert!(state.safety.burn_motion().is_some());
        }

        // Same slow path outside a running job (Show limit) is still blanked.
        let state = AppState::new(false, 0);
        go_live(&state);
        lit_fraction_of_burn_job(&state, 0.15);
        state.blackout_by(EventSource::Ui, None);
        assert_eq!(state.safety.burn_motion(), None, "blackout clears burn motion");
        let job = state.burn_job();
        state.safety.set_output_state(OutputState::LaserOn);
        let mut pts = job.as_ref().clone();
        SafetyFilter::new(state.safety.clone()).apply(&mut pts, 25_000);
        let lit = pts.iter().filter(|p| is_lit(p)).count() as f32
            / job.iter().filter(|p| is_lit(p)).count() as f32;
        assert!(lit < 0.5, "Show guard must still blank a crawling beam, lit {lit}");
    }

    fn go_live(state: &AppState) {
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::Armed);
        state.laser_on();
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    /// Gate 3 gap: with a slow burn running, `/api/state` held `inner` while it
    /// built a 385k-point frame and the watchdog disarmed at 2.06 s. Hold
    /// `inner` (and then `usb`) for 3 s and require the disarm inside 1.5 s
    /// plus one poll.
    #[test]
    fn heartbeat_watchdog_holds_1500ms_while_locks_are_held() {
        for hog_usb in [false, true] {
            let state = AppState::new(false, 0);
            go_live(&state);
            let hb = Instant::now();
            spawn_watchdog(state.clone());
            spawn_feeder(state.clone());

            let hog = state.clone();
            std::thread::spawn(move || {
                if hog_usb {
                    let _g = hog.usb.lock().unwrap();
                    std::thread::sleep(Duration::from_secs(3));
                } else {
                    let _g = hog.inner.lock().unwrap();
                    std::thread::sleep(Duration::from_secs(3));
                }
            });

            while state.safety.is_armed() && hb.elapsed() < Duration::from_secs(3) {
                std::thread::sleep(Duration::from_millis(2));
            }
            let t = hb.elapsed();
            assert!(!state.safety.is_armed(), "hog_usb={hog_usb}: never disarmed");
            assert!(
                t >= WATCHDOG_TIMEOUT && t < WATCHDOG_TIMEOUT + Duration::from_millis(100),
                "hog_usb={hog_usb}: disarmed after {t:?}"
            );
        }
    }

    #[test]
    fn heartbeats_keep_laser_on_under_lock_contention() {
        let state = AppState::new(false, 0);
        go_live(&state);
        spawn_watchdog(state.clone());
        let hog = state.clone();
        std::thread::spawn(move || {
            let _g = hog.inner.lock().unwrap();
            std::thread::sleep(Duration::from_millis(2500));
        });
        for _ in 0..10 {
            std::thread::sleep(Duration::from_millis(250));
            state.touch_heartbeat();
        }
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    fn headers(host: Option<&str>, origin: Option<&str>, content_type: Option<&str>) -> RequestHeaders {
        RequestHeaders {
            host: host.map(str::to_string),
            origin: origin.map(str::to_string),
            content_type: content_type.map(str::to_string),
            ..Default::default()
        }
    }

    fn ui_post() -> RequestHeaders {
        headers(
            Some("127.0.0.1:8765"),
            Some("http://127.0.0.1:8765"),
            Some("application/json"),
        )
    }

    #[test]
    fn operator_ui_posts_are_allowed() {
        for path in ["/api/config", "/api/unlock", "/api/arm", "/api/heartbeat", "/api/usb/connect"] {
            assert!(check_request("POST", path, &ui_post(), PORT, &[]).is_ok(), "{path}");
        }
        let localhost = headers(
            Some("localhost:8765"),
            Some("http://localhost:8765"),
            Some("application/json; charset=utf-8"),
        );
        assert!(check_request("POST", "/api/arm", &localhost, PORT, &[]).is_ok());
    }

    #[test]
    fn cross_site_posts_are_rejected() {
        let other_site = headers(
            Some("127.0.0.1:8765"),
            Some("https://example.com"),
            Some("text/plain"),
        );
        for path in ["/api/config", "/api/unlock", "/api/arm", "/api/heartbeat"] {
            let err = check_request("POST", path, &other_site, PORT, &[]).unwrap_err();
            assert_eq!(err.0, "403 Forbidden", "{path}");
        }
        let null_origin = headers(Some("127.0.0.1:8765"), Some("null"), Some("application/json"));
        assert!(check_request("POST", "/api/arm", &null_origin, PORT, &[]).is_err());
    }

    #[test]
    fn posts_without_origin_are_rejected() {
        let no_origin = headers(Some("127.0.0.1:8765"), None, Some("application/json"));
        assert_eq!(
            check_request("POST", "/api/unlock", &no_origin, PORT, &[]).unwrap_err().0,
            "403 Forbidden"
        );
    }

    #[test]
    fn non_json_posts_are_rejected() {
        let form = headers(
            Some("127.0.0.1:8765"),
            Some("http://127.0.0.1:8765"),
            Some("text/plain;charset=UTF-8"),
        );
        assert_eq!(
            check_request("POST", "/api/arm", &form, PORT, &[]).unwrap_err().0,
            "415 Unsupported Media Type"
        );
        let missing = headers(Some("127.0.0.1:8765"), Some("http://127.0.0.1:8765"), None);
        assert!(check_request("POST", "/api/arm", &missing, PORT, &[]).is_err());
    }

    #[test]
    fn dns_rebinding_hosts_are_rejected() {
        let rebound = headers(Some("evil.example:8765"), None, None);
        assert!(check_request("GET", "/api/state", &rebound, PORT, &[]).is_err());
        assert!(check_request("GET", "/api/live", &rebound, PORT, &[]).is_err());
        assert!(check_request("GET", "/", &rebound, PORT, &[]).is_err());
        let wrong_port = headers(Some("127.0.0.1:9999"), None, None);
        assert!(check_request("GET", "/api/state", &wrong_port, PORT, &[]).is_err());
        assert!(check_request("GET", "/api/state", &RequestHeaders::default(), PORT, &[]).is_err());
    }

    #[test]
    fn same_host_gets_are_allowed_without_origin() {
        let get = headers(Some("127.0.0.1:8765"), None, None);
        assert!(check_request("GET", "/", &get, PORT, &[]).is_ok());
        assert!(check_request("GET", "/api/state", &get, PORT, &[]).is_ok());
        assert!(check_request("GET", "/api/live", &get, PORT, &[]).is_ok());
    }

    fn messages(state: &AppState) -> Vec<(EventSource, &'static str, String)> {
        state
            .events
            .lock()
            .unwrap()
            .since(0)
            .into_iter()
            .map(|e| (e.source, e.kind, e.message))
            .collect()
    }

    #[test]
    fn operator_actions_are_logged_with_their_source() {
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Osc, 3);
        state.safety.set_output_state(OutputState::Armed);
        state.laser_on_by(EventSource::Ui);
        state.blackout_by(EventSource::Ui, None);
        state.set_operator_mode_by(EventSource::Osc, OperatorMode::Burn);

        let log = messages(&state);
        assert_eq!(log[0], (EventSource::Osc, "cue", "Cue 3: Horizon Fan".into()));
        assert_eq!(log[1], (EventSource::Ui, "state", "LASER ON".into()));
        assert_eq!(log[2], (EventSource::Ui, "blackout", "Blackout · was LASER ON".into()));
        assert_eq!(log[3].0, EventSource::Osc);
        assert_eq!(log[3].1, "mode");
        assert_eq!(log.len(), 4, "a mode switch logs one line, not a blackout too: {log:?}");
    }

    #[test]
    fn internal_blackouts_only_log_when_they_matter() {
        let state = AppState::new(false, 0);
        state.blackout_by(EventSource::Engine, None);
        assert!(messages(&state).is_empty(), "already dark, no reason: nothing to record");
        state.safety.set_output_state(OutputState::LaserOn);
        state.blackout_by(EventSource::Watchdog, Some("Watchdog timeout"));
        let log = messages(&state);
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].0, EventSource::Watchdog);
        assert_eq!(log[0].2, "Blackout: Watchdog timeout · was LASER ON");
    }

    #[test]
    fn a_dimmer_drag_logs_one_line_from_start_to_end() {
        let state = AppState::new(false, 0);
        for v in [0.15, 0.25, 0.36] {
            let before = state.config_before();
            state.safety.set_dimmer(v);
            state.log_config_change(EventSource::Ui, before);
        }
        let log = messages(&state);
        assert_eq!(log, vec![(EventSource::Ui, "config", "Dimmer 10% → 36%".into())]);

        // A change from another source starts its own line.
        let before = state.config_before();
        state.safety.set_dimmer(0.5);
        state.log_config_change(EventSource::Osc, before);
        let log = messages(&state);
        assert_eq!(log.len(), 2);
        assert_eq!(log[1], (EventSource::Osc, "config", "Dimmer 36% → 50%".into()));

        // A no-op write logs nothing.
        let before = state.config_before();
        state.safety.set_dimmer(0.5);
        state.log_config_change(EventSource::Ui, before);
        assert_eq!(messages(&state).len(), 2);
    }

    #[test]
    fn events_query_param_parses() {
        assert_eq!(query_param("/api/events?since=42", "since"), Some("42"));
        assert_eq!(query_param("/api/events?a=1&since=7", "since"), Some("7"));
        assert_eq!(query_param("/api/events", "since"), None);
    }

    fn forward_hosts() -> Vec<String> {
        validate_allow_hosts(false, &["100.123.118.113:8765".to_string()]).unwrap()
    }

    #[test]
    fn allow_host_with_allow_usb_is_a_hard_startup_error() {
        let err = validate_allow_hosts(true, &["100.123.118.113:8765".to_string()]).unwrap_err();
        assert!(err.contains("--allow-usb"), "{err}");
        assert!(err.contains("simulator-only"), "{err}");
        // Without --allow-host, USB mode is unaffected.
        assert_eq!(validate_allow_hosts(true, &[]).unwrap(), Vec::<String>::new());
    }

    #[test]
    fn run_server_refuses_allow_host_with_allow_usb_before_binding() {
        // Fails during argument validation: no USB connect, no socket bind.
        let err = run_server(0, 0, true, &[], &["100.123.118.113:8765".to_string()], None).unwrap_err();
        assert!(err.to_string().contains("cannot be combined with --allow-usb"), "{err}");
    }

    #[test]
    fn allow_host_entries_are_validated_and_normalised() {
        let ok = validate_allow_hosts(
            false,
            &["100.123.118.113:8765".into(), " Nick-PC.tailnet.ts.net:8765 ".into(), "[fd7a::1]:8765".into()],
        )
        .unwrap();
        assert_eq!(ok, ["100.123.118.113:8765", "nick-pc.tailnet.ts.net:8765", "[fd7a::1]:8765"]);
        for bad in ["100.123.118.113", "http://100.123.118.113:8765", "host:8765/x", ":8765", "host:0", "host:99999", "a b:8765", ""] {
            assert!(validate_allow_hosts(false, &[bad.to_string()]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn allowed_forward_host_can_view_and_drive_the_simulator() {
        let hosts = forward_hosts();
        let get = headers(Some("100.123.118.113:8765"), None, None);
        assert!(check_request("GET", "/", &get, PORT, &hosts).is_ok());
        assert!(check_request("GET", "/api/state", &get, PORT, &hosts).is_ok());
        let post = headers(
            Some("100.123.118.113:8765"),
            Some("http://100.123.118.113:8765"),
            Some("application/json"),
        );
        assert!(check_request("POST", "/api/arm", &post, PORT, &hosts).is_ok());
        // Localhost keeps working alongside the extra host.
        assert!(check_request("POST", "/api/arm", &ui_post(), PORT, &hosts).is_ok());
    }

    #[test]
    fn forward_host_is_rejected_without_allow_host() {
        let get = headers(Some("100.123.118.113:8765"), None, None);
        assert_eq!(check_request("GET", "/", &get, PORT, &[]).unwrap_err().0, "403 Forbidden");
    }

    #[test]
    fn allow_host_does_not_open_other_hosts_or_cross_site_posts() {
        let hosts = forward_hosts();
        let other = headers(Some("100.64.0.9:8765"), None, None);
        assert!(check_request("GET", "/api/state", &other, PORT, &hosts).is_err());
        let wrong_port = headers(Some("100.123.118.113:9999"), None, None);
        assert!(check_request("GET", "/api/state", &wrong_port, PORT, &hosts).is_err());
        let cross_site = headers(
            Some("100.123.118.113:8765"),
            Some("https://example.com"),
            Some("application/json"),
        );
        assert!(check_request("POST", "/api/arm", &cross_site, PORT, &hosts).is_err());
        let https_origin = headers(
            Some("100.123.118.113:8765"),
            Some("https://100.123.118.113:8765"),
            Some("application/json"),
        );
        assert!(check_request("POST", "/api/arm", &https_origin, PORT, &hosts).is_err());
    }

    #[test]
    fn panic_stop_is_always_accepted() {
        let anything = headers(Some("evil.example"), Some("https://example.com"), Some("text/plain"));
        assert!(check_request("POST", "/api/disarm", &anything, PORT, &[]).is_ok());
        assert!(check_request("POST", "/api/disarm", &RequestHeaders::default(), PORT, &[]).is_ok());
    }

    // ---------- Remote control (--remote-listen) ----------

    const TOKEN: &str = "5f0c2a9e7b3d41e8a6c09f12d4b7e3a85f0c2a9e7b3d41e8a6c09f12d4b7e3a8";
    const REMOTE_ADDR: &str = "100.123.118.113:8765";
    const MICKEY: &str = "100.100.121.19";

    fn remote_cfg() -> RemoteConfig {
        RemoteConfig::for_test(REMOTE_ADDR, TOKEN)
    }

    fn mickey() -> IpAddr {
        MICKEY.parse().unwrap()
    }

    fn remote_headers(token: Option<&str>, origin: Option<&str>, content_type: Option<&str>) -> RequestHeaders {
        RequestHeaders {
            host: Some(REMOTE_ADDR.to_string()),
            origin: origin.map(str::to_string),
            content_type: content_type.map(str::to_string),
            authorization: token.map(|t| format!("Bearer {t}")),
        }
    }

    /// Every route a remote client might call, other than the panic stops.
    const GUARDED: [(&str, &str); 9] = [
        ("GET", "/"),
        ("GET", "/api/state"),
        ("GET", "/api/live"),
        ("GET", "/api/events?since=0"),
        ("POST", "/api/arm_step"),
        ("POST", "/api/laser_on"),
        ("POST", "/api/heartbeat"),
        ("POST", "/api/config"),
        ("POST", "/api/usb/connect"),
    ];

    #[test]
    fn remote_requests_need_the_bearer_token() {
        let cfg = remote_cfg();
        for (method, path) in GUARDED {
            let h = remote_headers(None, None, Some("application/json"));
            let err = check_remote_request(method, path, &h, &cfg, mickey()).unwrap_err();
            assert_eq!(err.0, "401 Unauthorized", "{method} {path}");
        }
        // Localhost Host/Origin do not stand in for the token on the remote listener.
        let spoofed = RequestHeaders {
            host: Some("127.0.0.1:8765".into()),
            origin: Some("http://127.0.0.1:8765".into()),
            content_type: Some("application/json".into()),
            authorization: None,
        };
        assert_eq!(
            check_remote_request("POST", "/api/arm_step", &spoofed, &cfg, mickey()).unwrap_err().0,
            "401 Unauthorized"
        );
    }

    #[test]
    fn remote_wrong_token_is_rejected() {
        let cfg = remote_cfg();
        let wrong = TOKEN.replace('5', "6");
        for bad in [wrong.as_str(), &TOKEN[..63], "", "Bearer"] {
            for (method, path) in GUARDED {
                let h = remote_headers(Some(bad), None, Some("application/json"));
                let err = check_remote_request(method, path, &h, &cfg, mickey()).unwrap_err();
                assert_eq!(err.0, "401 Unauthorized", "{bad:?} {method} {path}");
            }
        }
        let basic = RequestHeaders {
            authorization: Some(format!("Basic {TOKEN}")),
            ..remote_headers(None, None, None)
        };
        assert!(check_remote_request("GET", "/api/state", &basic, &cfg, mickey()).is_err());
    }

    #[test]
    fn remote_right_token_is_accepted() {
        let cfg = remote_cfg();
        for (method, path) in GUARDED {
            let h = remote_headers(Some(TOKEN), None, Some("application/json"));
            assert!(check_remote_request(method, path, &h, &cfg, mickey()).is_ok(), "{method} {path}");
            // Its own Origin is fine too.
            let h = remote_headers(Some(TOKEN), Some("http://100.123.118.113:8765"), Some("application/json"));
            assert!(check_remote_request(method, path, &h, &cfg, mickey()).is_ok(), "{method} {path}");
        }
        // The token replaces the Host check: a MagicDNS name works.
        let magic = RequestHeaders {
            host: Some("desktop-oauru90:8765".into()),
            ..remote_headers(Some(TOKEN), None, None)
        };
        assert!(check_remote_request("GET", "/api/state", &magic, &cfg, mickey()).is_ok());
    }

    #[test]
    fn remote_non_tailnet_source_is_rejected() {
        let cfg = remote_cfg();
        for peer in ["192.168.1.20", "10.0.0.5", "127.0.0.1", "100.128.0.1", "8.8.8.8", "::1"] {
            let peer: IpAddr = peer.parse().unwrap();
            for (method, path) in GUARDED.into_iter().chain([("POST", "/api/disarm"), ("POST", "/api/blackout")]) {
                let h = remote_headers(Some(TOKEN), None, Some("application/json"));
                let err = check_remote_request(method, path, &h, &cfg, peer).unwrap_err();
                assert_eq!(err.0, "403 Forbidden", "{peer} {method} {path}");
            }
        }
    }

    #[test]
    fn remote_disarm_and_blackout_are_always_accepted() {
        let cfg = remote_cfg();
        let wrong = TOKEN.replace('5', "6");
        let cases = [
            remote_headers(None, None, None),
            remote_headers(Some(&wrong), None, None),
            remote_headers(None, Some("https://evil.example"), Some("text/plain")),
            remote_headers(Some(TOKEN), Some("null"), Some("text/plain")),
            RequestHeaders::default(),
        ];
        for path in ["/api/disarm", "/api/blackout"] {
            for h in &cases {
                assert!(check_remote_request("POST", path, h, &cfg, mickey()).is_ok(), "{path}");
            }
        }
    }

    #[test]
    fn remote_origin_mismatch_is_still_rejected() {
        let cfg = remote_cfg();
        for origin in [
            "https://example.com",
            "null",
            "http://127.0.0.1:8765",
            "http://localhost:8765",
            "https://100.123.118.113:8765",
            "http://100.123.118.113:9999",
            "http://desktop-oauru90:8765",
        ] {
            for (method, path) in GUARDED {
                let h = remote_headers(Some(TOKEN), Some(origin), Some("application/json"));
                let err = check_remote_request(method, path, &h, &cfg, mickey()).unwrap_err();
                assert_eq!(err.0, "403 Forbidden", "{origin} {method} {path}");
            }
        }
    }

    #[test]
    fn remote_posts_must_be_json() {
        let cfg = remote_cfg();
        for ct in [None, Some("text/plain"), Some("application/x-www-form-urlencoded")] {
            let h = remote_headers(Some(TOKEN), None, ct);
            assert_eq!(
                check_remote_request("POST", "/api/arm_step", &h, &cfg, mickey()).unwrap_err().0,
                "415 Unsupported Media Type",
                "{ct:?}"
            );
        }
    }

    #[test]
    fn localhost_path_is_unchanged_and_ignores_bearer_tokens() {
        // A token never opens the local listener: Host/Origin rules still decide.
        let with_token = |host: &str, origin: Option<&str>| RequestHeaders {
            host: Some(host.into()),
            origin: origin.map(str::to_string),
            content_type: Some("application/json".into()),
            authorization: Some(format!("Bearer {TOKEN}")),
        };
        assert!(check_request("GET", "/api/state", &with_token(REMOTE_ADDR, None), PORT, &[]).is_err());
        assert!(check_request("POST", "/api/arm_step", &with_token("127.0.0.1:8765", None), PORT, &[]).is_err());
        assert!(check_request(
            "POST",
            "/api/arm_step",
            &with_token("127.0.0.1:8765", Some("https://example.com")),
            PORT,
            &[]
        )
        .is_err());
        // And the operator UI keeps working without any token.
        assert!(check_request("POST", "/api/arm_step", &ui_post(), PORT, &[]).is_ok());
        assert!(check_request("GET", "/api/state", &headers(Some("localhost:8765"), None, None), PORT, &[]).is_ok());
    }

    #[test]
    fn run_server_refuses_a_non_tailnet_remote_listen_before_binding() {
        for listen in ["0.0.0.0:8765", "192.168.1.20:8765", "127.0.0.1:8765"] {
            let args = RemoteArgs {
                listen: listen.into(),
                token_file: std::env::temp_dir().join("lc-never-created-token"),
            };
            let err = run_server(0, 0, true, &[], &[], Some(&args)).unwrap_err();
            assert!(err.to_string().contains("Tailscale"), "{listen}: {err}");
        }
        assert!(!std::env::temp_dir().join("lc-never-created-token").exists());
    }

    /// One HTTP request through `handle_connection` on a real socket, as if it
    /// arrived on the remote listener from `peer` (`None` = local listener).
    fn roundtrip(state: &Arc<AppState>, peer: Option<&str>, request: String) -> (u16, String, String) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let s = state.clone();
        let peer: Option<IpAddr> = peer.map(|p| p.parse().unwrap());
        let server = std::thread::spawn(move || {
            let cfg = remote_cfg();
            let (stream, _) = listener.accept().unwrap();
            handle_connection(stream, &s, PORT, &[], peer.map(|p| (&cfg, p))).unwrap();
        });
        let mut client = TcpStream::connect(addr).unwrap();
        client.write_all(request.as_bytes()).unwrap();
        let mut raw = String::new();
        client.read_to_string(&mut raw).unwrap();
        server.join().unwrap();
        let (head, body) = raw.split_once("\r\n\r\n").unwrap();
        let code = head.split_whitespace().nth(1).unwrap().parse().unwrap();
        (code, head.to_string(), body.to_string())
    }

    /// What `tools/remote/lc.sh` sends: no Origin, bearer token, JSON body.
    fn lc_request(method: &str, path: &str, token: Option<&str>) -> String {
        let mut r = format!("{method} {path} HTTP/1.1\r\nHost: {REMOTE_ADDR}\r\nConnection: close\r\n");
        if let Some(t) = token {
            r.push_str(&format!("Authorization: Bearer {t}\r\n"));
        }
        if method == "POST" {
            r.push_str("Content-Type: application/json\r\nContent-Length: 2\r\n\r\n{}");
        } else {
            r.push_str("\r\n");
        }
        r
    }

    fn local_request(path: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:8765\r\nOrigin: http://127.0.0.1:8765\r\n\
             Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        )
    }

    #[test]
    fn remote_listener_end_to_end() {
        let state = AppState::new(false, 0);

        let (code, head, _) = roundtrip(&state, Some(MICKEY), lc_request("GET", "/api/state", None));
        assert_eq!(code, 401);
        assert!(head.contains("WWW-Authenticate: Bearer"), "{head}");

        let (code, _, body) = roundtrip(&state, Some(MICKEY), lc_request("GET", "/api/state", Some(TOKEN)));
        assert_eq!(code, 200);
        assert!(body.contains("\"output_state\":\"disarmed\""));

        let (code, _, _) = roundtrip(&state, Some(MICKEY), lc_request("GET", "/api/live", Some(TOKEN)));
        assert_eq!(code, 200);

        // Arm needs the token; a refused arm leaves the output disarmed.
        let (code, _, _) = roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/arm_step", None));
        assert_eq!(code, 401);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let (code, _, _) = roundtrip(&state, Some("192.168.1.20"), lc_request("POST", "/api/arm_step", Some(TOKEN)));
        assert_eq!(code, 403);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        let (code, _, _) = roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/arm_step", Some(TOKEN)));
        assert_eq!(code, 200);
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        let (code, _, body) = roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/heartbeat", Some(TOKEN)));
        assert_eq!((code, body.as_str()), (200, "{\"armed\":false}"));

        // The panic stop needs no token.
        let (code, _, _) = roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/disarm", None));
        assert_eq!(code, 200);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        let log = messages(&state);
        assert!(log.contains(&(EventSource::Remote, "state", "ARMED (output still blanked)".into())), "{log:?}");
        assert!(log.contains(&(EventSource::Remote, "blackout", "Blackout · was ARMED".into())), "{log:?}");
        assert!(log.iter().any(|(src, kind, msg)| *src == EventSource::Engine
            && *kind == "security"
            && msg.contains("Rejected remote POST /api/arm_step from 192.168.1.20")));
        assert!(log.iter().all(|(_, _, msg)| !msg.contains(TOKEN)), "the token must never be logged");
    }

    #[test]
    fn remote_watchdog_blacks_out_when_the_remote_client_stops_even_if_a_local_tab_heartbeats() {
        let state = AppState::new(false, 0);
        spawn_watchdog(state.clone());
        assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/arm_step", Some(TOKEN))).0, 200);
        assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/laser_on", Some(TOKEN))).0, 200);
        let t0 = Instant::now();
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);

        // A local UI tab keeps heartbeating; the remote client has gone quiet.
        while state.safety.is_armed() && t0.elapsed() < Duration::from_secs(3) {
            state.touch_heartbeat();
            std::thread::sleep(Duration::from_millis(20));
        }
        let t = t0.elapsed();
        assert!(!state.safety.is_armed(), "never disarmed");
        assert!(t < WATCHDOG_TIMEOUT + Duration::from_millis(150), "disarmed after {t:?}");
        assert!(messages(&state).iter().any(|(src, _, msg)| *src == EventSource::Watchdog
            && msg.contains("without remote heartbeat")));
    }

    #[test]
    fn remote_heartbeats_keep_the_laser_on_and_stopping_them_blacks_out() {
        let state = AppState::new(false, 0);
        spawn_watchdog(state.clone());
        assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/arm_step", Some(TOKEN))).0, 200);
        assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/laser_on", Some(TOKEN))).0, 200);
        // No local UI at all: remote heartbeats alone keep it on for 2.5 s...
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(2500) {
            let (code, _, body) = roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/heartbeat", Some(TOKEN)));
            assert_eq!((code, body.as_str()), (200, "{\"armed\":true}"));
            std::thread::sleep(Duration::from_millis(250));
        }
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        // ...and a heartbeat with the wrong token does not count.
        let t1 = Instant::now();
        while state.safety.is_armed() && t1.elapsed() < Duration::from_secs(3) {
            let wrong = TOKEN.replace('5', "6");
            assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/heartbeat", Some(&wrong))).0, 401);
            std::thread::sleep(Duration::from_millis(100));
        }
        let t = t1.elapsed();
        assert!(!state.safety.is_armed(), "never disarmed");
        assert!(t < WATCHDOG_TIMEOUT + Duration::from_millis(200), "disarmed after {t:?}");
    }

    #[test]
    fn a_local_arm_hands_the_heartbeat_back_to_the_local_operator() {
        let state = AppState::new(false, 0);
        spawn_watchdog(state.clone());
        assert_eq!(roundtrip(&state, Some(MICKEY), lc_request("POST", "/api/arm_step", Some(TOKEN))).0, 200);
        // The local operator presses ARM and LASER ON on Nick's PC.
        assert_eq!(roundtrip(&state, None, local_request("/api/arm_step")).0, 200);
        assert_eq!(roundtrip(&state, None, local_request("/api/laser_on")).0, 200);
        let t0 = Instant::now();
        while t0.elapsed() < Duration::from_millis(2200) {
            assert_eq!(roundtrip(&state, None, local_request("/api/heartbeat")).0, 200);
            std::thread::sleep(Duration::from_millis(200));
        }
        assert_eq!(state.safety.output_state(), OutputState::LaserOn, "local control needs no remote heartbeat");
        let log = messages(&state);
        assert!(log.contains(&(EventSource::Ui, "state", "LASER ON".into())), "{log:?}");
    }

    #[test]
    fn blackout_clears_remote_ownership() {
        let state = AppState::new(false, 0);
        state.claim_output(true);
        state.blackout_by(EventSource::Ui, None);
        assert!(!state.remote_owned.load(Ordering::SeqCst));
    }
}
