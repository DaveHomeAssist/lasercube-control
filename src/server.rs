//! Local HTTP operator API, UDP OSC receiver, safety watchdog, and 60 Hz frame feeder (v1).

use crate::blind::{BlindSnapshot, BlindStage};
use crate::burn::{BeamSpectrum, BurnConfig, BurnController, BurnSnapshot, BurnStatus};
use crate::clip::{decode_files, Clip, ClipFile, ClipSnapshot, Framing, Playback, SourceFile};
use crate::cues::{default_cue_pads, CuePad};
use crate::effects::{apply_effects, apply_effects_noting, carry_phases, EffectUnit};
use crate::video_studio::{still_image, SaveRequest, Studio};
use crate::media::{ImportOptions, MediaItem, MediaLibrary, MediaRef};
use crate::motion::{self, MotionRecipe};
use crate::showfile::ShowFile;
use crate::events::{EventLog, EventSource, SessionEvent};
use crate::tempo::{TapTempo, TempoSnapshot};
use crate::modulation::{
    apply_scene_geometry, modulated_phase, ModulationSource, NoModulation, SceneModulation,
};
use crate::reconnect::{ReconnectPolicy, USB_AUTO_RECONNECT};
use crate::osc_feedback::{feedback_messages, FeedbackSnapshot};
use crate::patterns::{generate_pattern, PatternKind};
use crate::safety::{
    is_lit, OutputState, SafetyConfig, SafetyFilter, SafetyTelemetrySnapshot, SharedSafety,
};
use crate::gcode::{self, GcodeDialect, GcodePreflight, GcodeResult, KeepIn};
use crate::svg_path::{
    build_framing_preview, burn_paths, burn_pps, compute_bounds, parse_svg_polylines, parse_svg_polylines_with_warnings, planned_speed,
    resample_constant_velocity,
    Polyline,
};
use crate::midi::{MidiLearnState, MidiMapping, MidiTarget};
use crate::live::{CamwatchLog, EmissionSensor, LitClock, LiveTelemetry, NoCamera, SharedLive};
use crate::usb_output::{UsbOutputManager, UsbStatusSnapshot};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// Tests keep media libraries in unique temp folders so they never write `$HOME`.
fn test_or_default_media_dir() -> PathBuf {
    #[cfg(test)]
    {
        use std::sync::atomic::{AtomicU64, Ordering};
        static N: AtomicU64 = AtomicU64::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("lc-media-test-{}-{}", std::process::id(), n));
        let _ = std::fs::create_dir_all(&dir);
        dir
    }
    #[cfg(not(test))]
    {
        crate::media::resolve_dir(None)
    }
}

const INDEX_HTML: &str = include_str!("ui/index.html");
const REPORT_HTML: &str = include_str!("ui/report.html");
const AV_THEME_CSS: &str = include_str!("ui/vendor/av-theme.css");
const CONSOLE_CSS: &str = include_str!("ui/console.css");
const TIMELINE_CSS: &str = include_str!("ui/timeline.css");
const TIMELINE_JS: &str = include_str!("ui/timeline.js");
const MEDIA_CSS: &str = include_str!("ui/media.css");
const MEDIA_JS: &str = include_str!("ui/media.js");
const PANELS_JS: &str = include_str!("ui/panels.js");
const REPORT_JS: &str = include_str!("ui/report.js");
const REPORT_CSS: &str = include_str!("ui/report.css");
const STUDIO_CSS: &str = include_str!("ui/studio.css");
const STUDIO_JS: &str = include_str!("ui/studio.js");
const TEXT_CSS: &str = include_str!("ui/text.css");
const TEXT_JS: &str = include_str!("ui/text.js");
const MOTION_CSS: &str = include_str!("ui/motion.css");
const MOTION_JS: &str = include_str!("ui/motion.js");
const FINISH_CSS: &str = include_str!("ui/finish.css");
const FINISH_JS: &str = include_str!("ui/finish.js");
// Output filter tabs, position pad and Move tool (T260).
const CONTROLS_CSS: &str = include_str!("ui/controls.css");
const CONTROLS_JS: &str = include_str!("ui/controls.js");
// Effect rack (T282).
const EFFECTS_CSS: &str = include_str!("ui/effects.css");
const EFFECTS_JS: &str = include_str!("ui/effects.js");
const REMIND_JS: &str = include_str!("ui/remind.js");
// Pick lists drawn in the page, so an open list never swallows Blackout.
const ART_JS: &str = include_str!("ui/art.js");
const SETUP_CSS: &str = include_str!("ui/setup.css");
// Pop-up menus and the panel layout.
const MENU_JS: &str = include_str!("ui/menu.js");
const PANELS_CSS: &str = include_str!("ui/panels.css");
// Menu bar, status bar readouts and the silver theme.
const MENUBAR_JS: &str = include_str!("ui/menubar.js");
const MENUBAR_CSS: &str = include_str!("ui/menubar.css");
const QR_JS: &str = include_str!("ui/qr.js");
const SETUP_JS: &str = include_str!("ui/setup.js");
const PICK_CSS: &str = include_str!("ui/pick.css");
const PICK_JS: &str = include_str!("ui/pick.js");
/// DMX fixture files for the lighting desk (E7).
const FIXTURE_GDTF: &[u8] = include_bytes!("../tools/fixtures/LaserCube_Control_16ch.gdtf");
const FIXTURE_MA2: &[u8] = include_bytes!("../tools/fixtures/LaserCube_Control_16ch_MA2.xml");
// Engine link warning, unconfirmed stops, in-page questions.
const LINK_CSS: &str = include_str!("ui/link.css");
const LINK_JS: &str = include_str!("ui/link.js");
/// The OSC address list, for the Setup page.
const OSC_ADDRESSES: &[u8] = include_bytes!("../tools/osc-templates/addresses.json");
const FONT_DM_SANS: &[u8] = include_bytes!("ui/vendor/fonts/dm-sans.woff2");
const FONT_PLEX_REG: &[u8] = include_bytes!("ui/vendor/fonts/IBMPlexMono-Regular.woff2");
const FONT_PLEX_MED: &[u8] = include_bytes!("ui/vendor/fonts/IBMPlexMono-Medium.woff2");
const FONT_PLEX_SEMI: &[u8] = include_bytes!("ui/vendor/fonts/IBMPlexMono-SemiBold.woff2");

/// Theme, console CSS and fonts embedded so the operator UI works offline.
fn static_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    match path {
        "/av/css/av-theme.css" => Some(("text/css; charset=utf-8", AV_THEME_CSS.as_bytes())),
        "/av/css/console.css" => Some(("text/css; charset=utf-8", CONSOLE_CSS.as_bytes())),
        "/av/css/media.css" => Some(("text/css; charset=utf-8", MEDIA_CSS.as_bytes())),
        "/av/css/timeline.css" => Some(("text/css; charset=utf-8", TIMELINE_CSS.as_bytes())),
        "/av/js/menubar.js" => Some(("text/javascript; charset=utf-8", MENUBAR_JS.as_bytes())),
        "/av/css/menubar.css" => Some(("text/css; charset=utf-8", MENUBAR_CSS.as_bytes())),
        "/av/js/panels.js" => Some(("text/javascript; charset=utf-8", PANELS_JS.as_bytes())),
        "/av/js/media.js" => Some(("text/javascript; charset=utf-8", MEDIA_JS.as_bytes())),
        "/av/js/timeline.js" => Some(("text/javascript; charset=utf-8", TIMELINE_JS.as_bytes())),
        "/av/js/report.js" => Some(("text/javascript; charset=utf-8", REPORT_JS.as_bytes())),
        "/av/css/report.css" => Some(("text/css; charset=utf-8", REPORT_CSS.as_bytes())),
        "/av/css/studio.css" => Some(("text/css; charset=utf-8", STUDIO_CSS.as_bytes())),
        "/av/js/studio.js" => Some(("text/javascript; charset=utf-8", STUDIO_JS.as_bytes())),
        "/av/css/text.css" => Some(("text/css; charset=utf-8", TEXT_CSS.as_bytes())),
        "/av/js/text.js" => Some(("text/javascript; charset=utf-8", TEXT_JS.as_bytes())),
        "/av/css/motion.css" => Some(("text/css; charset=utf-8", MOTION_CSS.as_bytes())),
        "/av/js/motion.js" => Some(("text/javascript; charset=utf-8", MOTION_JS.as_bytes())),
        "/av/css/finish.css" => Some(("text/css; charset=utf-8", FINISH_CSS.as_bytes())),
        "/av/js/finish.js" => Some(("text/javascript; charset=utf-8", FINISH_JS.as_bytes())),
        "/av/css/controls.css" => Some(("text/css; charset=utf-8", CONTROLS_CSS.as_bytes())),
        "/av/js/art.js" => Some(("text/javascript; charset=utf-8", ART_JS.as_bytes())),
        "/av/css/setup.css" => Some(("text/css; charset=utf-8", SETUP_CSS.as_bytes())),
        "/av/js/menu.js" => Some(("text/javascript; charset=utf-8", MENU_JS.as_bytes())),
        "/av/css/panels.css" => Some(("text/css; charset=utf-8", PANELS_CSS.as_bytes())),
        "/av/js/qr.js" => Some(("text/javascript; charset=utf-8", QR_JS.as_bytes())),
        "/av/js/setup.js" => Some(("text/javascript; charset=utf-8", SETUP_JS.as_bytes())),
        "/av/css/pick.css" => Some(("text/css; charset=utf-8", PICK_CSS.as_bytes())),
        "/av/js/pick.js" => Some(("text/javascript; charset=utf-8", PICK_JS.as_bytes())),
        "/av/css/link.css" => Some(("text/css; charset=utf-8", LINK_CSS.as_bytes())),
        "/av/js/link.js" => Some(("text/javascript; charset=utf-8", LINK_JS.as_bytes())),
        "/av/js/controls.js" => Some(("text/javascript; charset=utf-8", CONTROLS_JS.as_bytes())),
        "/av/css/effects.css" => Some(("text/css; charset=utf-8", EFFECTS_CSS.as_bytes())),
        "/av/js/effects.js" => Some(("text/javascript; charset=utf-8", EFFECTS_JS.as_bytes())),
        "/av/js/remind.js" => Some(("text/javascript; charset=utf-8", REMIND_JS.as_bytes())),
        "/av/fonts/dm-sans.woff2" => Some(("font/woff2", FONT_DM_SANS)),
        "/av/fonts/IBMPlexMono-Regular.woff2" => Some(("font/woff2", FONT_PLEX_REG)),
        "/av/fonts/IBMPlexMono-Medium.woff2" => Some(("font/woff2", FONT_PLEX_MED)),
        "/av/fonts/IBMPlexMono-SemiBold.woff2" => Some(("font/woff2", FONT_PLEX_SEMI)),
        _ => None,
    }
}
/// Spec: the beam goes out within 1.5 s of the last heartbeat the UI sent.
pub const WATCHDOG_SPEC: Duration = Duration::from_millis(1500);
/// The UI's heartbeat period (`setInterval(..., 250)` in `ui/index.html`).
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(250);
/// T63: the engine can only see heartbeats it received, and the last one the UI
/// sent may be a whole interval before the UI went silent. Trip early enough
/// that even then, plus one watchdog poll and a little margin, the blackout
/// lands inside the spec: 1500 - 250 - 10 - 10 = 1230 ms after the last
/// heartbeat received (4 heartbeats can still be lost).
pub(crate) const WATCHDOG_TIMEOUT: Duration = Duration::from_millis(
    WATCHDOG_SPEC.as_millis() as u64
        - HEARTBEAT_INTERVAL.as_millis() as u64
        - WATCHDOG_POLL.as_millis() as u64
        - 10,
);
const FEEDER_TICK: Duration = Duration::from_millis(16);
/// T45: building one frame (pattern / clip / framing / cached burn job) plus the
/// safety filter must fit in a quarter of a feeder tick, leaving the rest for USB.
pub const FRAME_BUILD_BUDGET: Duration = Duration::from_millis(4);
/// T157: how long a Clear Fault waits for the DAC's worker, after the
/// `multi_dac` lock is released. A DAC stuck in a write answers later: the
/// clear is then reported as requested and `/api/state` shows when it lands.
pub const CLEAR_FAULT_WAIT: Duration = Duration::from_millis(250);
const WATCHDOG_POLL: Duration = Duration::from_millis(10);
/// T143/T195: while USB output is ARMED or LASER ON, the feeder re-reads the
/// hardware lock (`PAUSE.json`, one small file) this often, never per frame.
/// Bound: a local lock blacks out within PAUSE_POLL + FEEDER_TICK + the hard
/// blackout itself (spec `LOCK_BLACKOUT_SPEC`; measured in the T195 tests).
pub const PAUSE_POLL: Duration = Duration::from_millis(250);
/// T195: a local lock written while live must black out within this long.
pub const LOCK_BLACKOUT_SPEC: Duration = Duration::from_millis(500);
/// T195: how often the server re-fetches `origin/main:PAUSE.json` (background
/// thread, `--allow-usb` in a git checkout only). A lock pushed from another
/// machine reaches a running server within this plus one fetch (at most
/// `pause::FETCH_LIMIT`) plus `PAUSE_POLL`.
pub const ORIGIN_LOCK_POLL: Duration = Duration::from_secs(20);
/// The UI only needs a picture of the stream, not every point of a long burn job.
const MAX_PREVIEW_POINTS: usize = 8_000;
/// The Live view is drawn from the frame the feeder last sent. Older than this
/// (no feeder running yet, as in unit tests), the view builds one itself the
/// same way the feeder does.
const OUTPUT_VIEW_STALE: Duration = Duration::from_millis(100);
/// Start of the log line for files the Clip Player could not read.
const CLIP_REJECTED: &str = "Clip rejected: ";
/// Most frames one `/api/media/preview` answer carries.
const MEDIA_PREVIEW_FRAMES: usize = 50;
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
    /// The OSC port in use, or the last one asked for.
    pub osc_port: AtomicU16,
    /// OSC also carries timecode (`--timecode osc`).
    pub osc_timecode: AtomicBool,
    /// Newest OSC messages with what became of them.
    pub osc_log: Mutex<crate::inputs::OscTracker>,
    /// OSC, DMX and MIDI: what runs and how it is set up. See its lock order.
    pub input_control: Mutex<crate::inputs::InputsControl>,
    /// Paired phones and the watch listener's state.
    pub remote: crate::remote::Remote,
    pub usb: Arc<Mutex<UsbOutputManager>>,
    /// Live monitor telemetry, readable without the `usb` lock.
    pub live: SharedLive,
    /// Optional camera evidence for `/api/live` (`--cam-url`, `--camwatch-log`, or none).
    pub camera: Box<dyn EmissionSensor>,
    /// v1.5 seam (T46 / T113): `NoModulation` by default; drives timing, geometry,
    /// and Show cue advance on beat (never brightness up, never arms).
    pub modulation: Mutex<Box<dyn ModulationSource>>,
    /// v1.5 MIDI learn engine (T103; off unless `--midi-port` is passed).
    pub midi: Arc<Mutex<crate::midi::MidiEngine>>,
    /// v1.5 Audio-reactive telemetry (T110; off unless `--audio` is passed).
    pub audio: crate::audio::SharedAudio,
    /// v1.5 Unified external-input status tracker for `/api/state.inputs` (T112).
    pub inputs: Mutex<InputsTracker>,
    /// T115 throttle for audio beat cue-advance event logs (first, then 10 s summary).
    pub audio_cue_log: Mutex<AudioCueLogThrottle>,
    /// T120 v2.0 multi-DAC router (off by default unless `--multi-dac` is passed).
    pub multi_dac: Mutex<Option<crate::dac_router::DacRouter>>,
    /// T122 v2.0 timecode cue-stack engine (off by default unless `--timecode` is passed).
    pub timecode: Mutex<crate::timecode::TimecodeEngine>,
    /// Held while timecode actions are applied, so they land in order (T152).
    pub timecode_order: Mutex<()>,
    /// Show timeline: internal transport for the same cue list as `timecode`.
    /// Lock order: never hold it while locking `timecode` or `inner`.
    pub timeline: Mutex<crate::timeline::Timeline>,
    /// Media library on disk (T198). Lock order: `media` before `inner`, never
    /// the other way round, so file work never holds up a frame.
    pub media: Mutex<MediaLibrary>,
    /// The movie open in the Video studio. Has no path to the output.
    pub studio: Studio,
    /// How long lit data has been flowing, for the E-stop latch check.
    pub lit_clock: LitClock,
    pub inner: Mutex<EngineInner>,
    /// Session event log. Lock it on its own, never while holding another lock.
    pub events: Mutex<EventLog>,
    /// 60-second flight recorder, frozen snapshots and saved bug reports.
    pub flight: crate::flight::FlightRecorder,
    /// Where the current config-change log entry started, so a slider drag logs
    /// one line from its first value to its last.
    config_trail: Mutex<Option<ConfigTrail>>,
    /// `--osc-feedback` targets, shown in the UI.
    pub osc_feedback: Mutex<Vec<String>>,
    /// OSC commands dropped by the rate limiter (T44). Blackout is never dropped.
    pub osc_dropped: AtomicU64,
    /// Feeder frame build time in microseconds: last and worst since start (T45).
    pub frame_build_us_last: AtomicU64,
    pub frame_build_us_max: AtomicU64,
    /// Unix ms of the last hard blackout that sent SET_OUTPUT(0) to a connected
    /// cube (0 = none since start). Drives `relatch_risk` in `/api/live` (T59).
    pub last_hard_off_ms: AtomicU64,
    /// The path optimizer left the last frame as drawn: it would have
    /// flickered (T186). Display only.
    path_too_dense: AtomicBool,
    /// The hardware lock folder (holds `PAUSE.json`). `run_server` resolves it
    /// once at start (`pause::resolve_dir`); `None` resolves on every read.
    pub pause_dir: Mutex<Option<PathBuf>>,
    /// T195: the last `origin/main:PAUSE.json` verdict from the background watcher.
    pub origin_lock: Mutex<crate::pause::OriginLock>,
    /// T143: when the feeder last read the pause sources while live.
    pause_polled_at: Mutex<Option<Instant>>,
    /// T47: retry USB after a fault (always DISARMED). Starts at
    /// `reconnect::USB_AUTO_RECONNECT` (true since Dave's T47 call).
    pub usb_auto_reconnect: AtomicBool,
    pub reconnect: Mutex<ReconnectPolicy>,
    /// How a reconnect attempt opens the cube (tests swap in a mock).
    #[allow(clippy::type_complexity)]
    pub usb_connector: Mutex<Box<dyn Fn(&mut UsbOutputManager, u32) -> Result<(), String> + Send + Sync>>,
    /// Monotonic clock origin for `heartbeat_ms`.
    epoch: Instant,
    /// Show autosave; `None` until `open_autosave`, so tests write nothing.
    autosave: Mutex<Option<crate::autosave::Autosave>>,
    /// Last UI heartbeat, in ms since `epoch`. Atomic so the safety watchdog
    /// never waits on the `inner` or `usb` locks (a slow frame build or a
    /// stalled USB call must not delay an auto-blackout).
    heartbeat_ms: AtomicU64,
    /// T165: heartbeat link to the `serve --supervised` parent. Set only in a
    /// supervised child; the feeder offers a beat at the end of every tick.
    pub supervisor_beat: OnceLock<crate::supervisor::BeatSender>,
    /// T165: when the dedicated watchdog thread last ran (ms since `epoch`).
    /// The feeder stops beating if it is stale, so a dead watchdog thread
    /// also hands the cube to the supervisor.
    watchdog_pass_ms: AtomicU64,
    /// The frame the output path last sent (Live view source).
    pub last_output: Mutex<Option<RecordedOutput>>,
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
    hatch_spacing_bits: u32,
    hatch_angle_bits: u32,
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
    /// Loaded G-code burn source. When set, it replaces the SVG path.
    pub(crate) gcode: Option<GcodeProgram>,
    pub start_time: Instant,
    /// When the feeder last advanced the burn timers.
    pub burn_tick_at: Instant,
    pub last_event: Option<String>,
    pub osc_listening: bool,
    /// Why the OSC receiver is not listening (bind failure), shown in the UI.
    pub osc_error: Option<String>,
    /// T199: decoded media for the pads of this show, by item id. A pad whose
    /// item is not here plays blank.
    pub media_cache: HashMap<String, Arc<Clip>>,
    /// T199: the media on air. Set when a pad fires, never by assigning media
    /// to a pad, so a library click cannot change what is on output (L29).
    pub playing: Option<PlayingMedia>,
    /// The active cue's pattern when it last fired. While `pattern` still
    /// equals it, the look on air came from that pad.
    pub fired_pattern: Option<PatternKind>,
    /// T107 tap-tempo clock. Nothing reads it to change output yet.
    pub tempo: TapTempo,
    /// T125 active Show-mode cue crossfade (`None` when cut or finished).
    pub crossfade: Option<crate::crossfade::ActiveCrossfade>,
    /// T22: the single USB DAC was moved to a Burn rate and must be put back
    /// to the Show rate once the job stops.
    pub burn_rate_applied: bool,
    /// Blind mode: console edits staged off the live show (`None` = Blind off).
    /// Nothing in it ever reaches the output path (see `blind.rs`).
    pub blind: Option<BlindStage>,
    /// T175: what was on air before a `calibrate-shift` comb, put back as it
    /// was. Dropped as soon as any pad fires.
    held_look: Option<HeldLook>,
}

/// The look a calibration comb stands in for (T175).
struct HeldLook {
    active_cue: usize,
    pattern: PatternKind,
    fired_pattern: Option<PatternKind>,
    playing: Option<PlayingMedia>,
}

/// A media item on air (T199).
#[derive(Clone, Debug)]
pub struct PlayingMedia {
    pub media: MediaRef,
    pub clip: Arc<Clip>,
    pub started_at: Instant,
    /// The item was changed while it plays: the next fire looks different.
    pub changed: bool,
}

/// The frame the output path last sent, for the Live view.
#[derive(Clone)]
pub struct RecordedOutput {
    pub at: Instant,
    pub pps: u32,
    /// Points in the content frame (before the LASER ON gate), for telemetry.
    pub content_len: usize,
    /// Whether the output path was at LASER ON when it sent this frame. A frame
    /// sent under another output state never stands in for the Live view.
    pub laser_on: bool,
    /// What was handed to the DAC: empty when not LASER ON. Kept whole up to
    /// `MAX_PREVIEW_POINTS`, sampled evenly above that (long Burn jobs).
    pub points: Vec<LaserPoint>,
}

impl EngineInner {
    /// T22: the point rate output runs at now. A running Burn job (and its
    /// cooldowns) streams at `burn_pps`, so slow speeds are honoured without
    /// more points; everything else, framing included, runs at the Show rate.
    pub fn output_pps(&self) -> u32 {
        if self.op_mode == OperatorMode::Burn
            && matches!(self.burn.status, BurnStatus::Running | BurnStatus::Cooldown)
        {
            if let Some(g) = self.gcode.as_ref().filter(|g| g.result.preflight.runnable) {
                g.result.sample_pps
            } else {
                burn_pps(self.burn.config.speed_units_per_sec, self.pps)
            }
        } else {
            self.pps
        }
    }

    /// Paths the framing outline is drawn from. A runnable G-code job uses its
    /// own bounds; otherwise the SVG artwork.
    fn framing_paths(&self) -> Vec<Polyline> {
        if let Some(g) = self.gcode.as_ref().filter(|g| g.result.preflight.runnable) {
            if let Some(b) = g.result.bounds {
                return vec![Polyline {
                    points: vec![
                        (b.x_min, b.y_min),
                        (b.x_max, b.y_min),
                        (b.x_max, b.y_max),
                        (b.x_min, b.y_max),
                        (b.x_min, b.y_min),
                    ],
                    color: (0, 65535, 0),
                }];
            }
        }
        self.burn_polylines.clone()
    }

    fn burn_vector_speed(&self) -> f32 {
        if let Some(g) = self.gcode.as_ref().filter(|g| g.result.preflight.runnable) {
            g.result.planned_speed
        } else {
            let speed = self.burn.config.speed_units_per_sec;
            planned_speed(speed, burn_pps(speed, self.pps))
        }
    }

    /// T131: the effect layers the current frame is drawn with: the active
    /// cue's stack while the look on air came from that cue. A pattern set
    /// directly (`/api/config`) that differs from the active cue plays bare.
    pub fn active_effects(&self) -> Vec<EffectUnit> {
        self.cues
            .iter()
            .find(|c| c.id == self.active_cue)
            .filter(|c| c.pattern == self.pattern || self.fired_pattern == Some(self.pattern))
            .map(|c| c.effects.clone())
            .unwrap_or_default()
    }

    /// The media a pad plays when it fires (`None`: no item, or it is missing).
    fn pad_media(&self, pad: &CuePad) -> Option<PlayingMedia> {
        let media = pad.media.as_ref().filter(|_| pad.pattern.is_media())?;
        let clip = self.media_cache.get(&media.id)?.clone();
        Some(PlayingMedia { media: media.clone(), clip, started_at: Instant::now(), changed: false })
    }

    /// The media the current frame is drawn from.
    pub fn on_air_media(&self) -> Option<&PlayingMedia> {
        self.playing.as_ref().filter(|_| self.pattern.is_media())
    }

    /// Put a pad's look on air: pattern, and its media from the first frame.
    /// `false` when there is no such pad.
    fn fire_pad(&mut self, cue_id: usize) -> bool {
        let Some(pad) = self.cues.iter().find(|c| c.id == cue_id).cloned() else {
            return false;
        };
        self.playing = self.pad_media(&pad);
        self.active_cue = cue_id;
        self.pattern = pad.pattern;
        self.fired_pattern = Some(pad.pattern);
        self.held_look = None;
        true
    }

    /// T175: put a calibration comb on air, or take it off again. The comb is
    /// not a pad, so the show is not edited. `output` is the output state now:
    /// a comb never replaces a look that is lit, and the earlier look never
    /// comes back while the laser is on, so neither step can relight or
    /// brighten anything.
    fn calibration_cue(&mut self, id: usize, output: OutputState) -> Result<String, String> {
        use crate::calibrate_shift::{CUE_COMB, CUE_COMB_RGB, CUE_PUT_BACK};
        let lit = output == OutputState::LaserOn;
        if id == CUE_PUT_BACK {
            if lit {
                return Err("the laser is on: turn it off before the earlier cue comes back".into());
            }
            let Some(held) = self.held_look.take() else {
                return Ok("nothing to put back".into());
            };
            // A pattern set directly while the comb was up stays.
            if self.pattern.is_shift_comb() {
                self.pattern = held.pattern;
                self.playing = held.playing;
            }
            self.active_cue = held.active_cue;
            self.fired_pattern = held.fired_pattern;
            return Ok(format!("cue {} is back", held.active_cue));
        }
        let pattern = match id {
            CUE_COMB => PatternKind::ShiftComb,
            CUE_COMB_RGB => PatternKind::ShiftCombRgb,
            _ => return Err(format!("no calibration cue {id}")),
        };
        if self.op_mode != OperatorMode::Show {
            return Err("the console is not in Live mode".into());
        }
        if self.blind.is_some() {
            return Err("Blind is on: Apply or Discard it first".into());
        }
        let comb_up = self.held_look.is_some() && self.pattern.is_shift_comb();
        if lit && !comb_up {
            return Err("the laser is on: turn it off first".into());
        }
        if !comb_up {
            self.held_look = Some(HeldLook {
                active_cue: self.active_cue,
                pattern: self.pattern,
                fired_pattern: self.fired_pattern,
                playing: self.playing.take(),
            });
        }
        self.active_cue = id;
        self.pattern = pattern;
        self.fired_pattern = Some(pattern);
        self.crossfade = None;
        Ok(format!("{pattern:?} on air at framing level"))
    }

    /// What the next fire of the active pad plays, when that is not what is on
    /// air now (L29).
    fn pending_media(&self) -> Option<PendingMedia> {
        let pad = self.cues.iter().find(|c| c.id == self.active_cue)?;
        if self.fired_pattern != Some(self.pattern) {
            return None;
        }
        // A blank pad and a media pad with nothing to play look the same.
        let look = |p: PatternKind, id: Option<&str>| match (p, id) {
            (PatternKind::Blank, _) => (PatternKind::Blank, None),
            (p, Some(id)) if p.is_media() => (PatternKind::Media, Some(id.to_string())),
            (p, None) if p.is_media() => (PatternKind::Blank, None),
            (p, _) => (p, None),
        };
        let next = self.pad_media(pad).map(|m| m.media);
        let now = look(self.pattern, self.on_air_media().map(|m| m.media.id.as_str()));
        let changed = self.on_air_media().is_some_and(|m| m.changed);
        if !changed && now == look(pad.pattern, next.as_ref().map(|m| m.id.as_str())) {
            return None;
        }
        let next_name = match &next {
            Some(m) => m.name.clone(),
            None => pad.pattern.built_in_name().unwrap_or("blank").to_string(),
        };
        Some(PendingMedia {
            cue: pad.id,
            next: next_name,
            id: next.map(|m| m.id),
        })
    }

    /// The Clip Player pad and the item on it.
    fn clip_player(&self) -> Option<(usize, Option<&Arc<Clip>>)> {
        let pad = self.cues.iter().find(|c| c.pattern == PatternKind::Clip)?;
        let clip = pad.media.as_ref().and_then(|m| self.media_cache.get(&m.id));
        Some((pad.id, clip))
    }

    /// Drop decoded media no pad and no output uses any more.
    fn prune_media(&mut self) {
        let mut cache = std::mem::take(&mut self.media_cache);
        cache.retain(|id, _| {
            self.cues.iter().any(|c| c.media.as_ref().is_some_and(|m| m.id == *id))
                || self.playing.as_ref().is_some_and(|p| p.media.id == *id)
        });
        self.media_cache = cache;
    }

    /// Items pads point at that are not decoded, so they play blank.
    fn missing_media(&self) -> Vec<String> {
        let staged = self.blind.iter().flat_map(|b| b.cues.iter().map(|c| (c, &b.media)));
        let mut ids: Vec<String> = self
            .cues
            .iter()
            .map(|c| (c, &self.media_cache))
            .chain(staged)
            .filter_map(|(c, cache)| c.media.as_ref().filter(|m| !cache.contains_key(&m.id)))
            .map(|m| m.id.clone())
            .collect();
        ids.sort();
        ids.dedup();
        ids
    }
}

impl AppState {
    #[cfg(test)]
    pub fn new(allow_usb: bool, osc_port: u16) -> Arc<Self> {
        Self::with_camera(allow_usb, osc_port, Box::new(NoCamera))
    }

    pub fn with_camera(
        allow_usb: bool,
        osc_port: u16,
        camera: Box<dyn EmissionSensor>,
    ) -> Arc<Self> {
        let now = Instant::now();
        let safety = SharedSafety::default();
        let usb = UsbOutputManager::new(allow_usb, safety.clone());
        let live = usb.live();
        let burn_polylines = parse_svg_polylines(DEFAULT_BURN_SVG, 0.35).unwrap_or_default();
        Arc::new(Self {
            safety,
            allow_usb,
            osc_port: AtomicU16::new(osc_port),
            osc_timecode: AtomicBool::new(false),
            osc_log: Mutex::default(),
            input_control: Mutex::default(),
            remote: Default::default(),
            usb: Arc::new(Mutex::new(usb)),
            live,
            camera,
            modulation: Mutex::new(Box::new(NoModulation)),
            midi: Arc::new(Mutex::new(crate::midi::MidiEngine::default())),
            audio: crate::audio::SharedAudio::default(),
            inputs: Mutex::new(InputsTracker::default()),
            audio_cue_log: Mutex::new(AudioCueLogThrottle::default()),
            multi_dac: Mutex::new(None),
            timecode: Mutex::new(crate::timecode::TimecodeEngine::new(false, Vec::new())),
            timecode_order: Mutex::new(()),
            timeline: Mutex::new(crate::timeline::Timeline::default()),
            media: Mutex::new(MediaLibrary::open(test_or_default_media_dir())),
            studio: Studio::default(),
            lit_clock: LitClock::default(),
            inner: Mutex::new(EngineInner {
                op_mode: OperatorMode::Show,
                cues: default_cue_pads(),
                active_cue: 1,
                pattern: PatternKind::TestGrid,
                pps: 25_000,
                burn_rate_applied: false,
                burn: BurnController::default(),
                burn_polylines,
                svg_generation: 0,
                burn_job: None,
                gcode: None,
                start_time: now,
                burn_tick_at: now,
                last_event: None,
                osc_listening: false,
                osc_error: None,
                media_cache: HashMap::new(),
                playing: None,
                fired_pattern: Some(PatternKind::TestGrid),
                tempo: TapTempo::default(),
                crossfade: None,
                blind: None,
                held_look: None,
            }),
            last_output: Mutex::new(None),
            events: Mutex::new(EventLog::new()),
            flight: crate::flight::FlightRecorder::default(),
            config_trail: Mutex::new(None),
            osc_feedback: Mutex::new(Vec::new()),
            osc_dropped: AtomicU64::new(0),
            frame_build_us_last: AtomicU64::new(0),
            frame_build_us_max: AtomicU64::new(0),
            last_hard_off_ms: AtomicU64::new(0),
            path_too_dense: AtomicBool::new(false),
            // Unit tests must not read the repo's own PAUSE.json (locked while
            // the cube is): they point at an unlocked temp folder unless a test
            // sets its own.
            #[cfg(not(test))]
            pause_dir: Mutex::new(None),
            #[cfg(test)]
            pause_dir: Mutex::new(Some(crate::pause::unlocked_test_dir("unit"))),
            origin_lock: Mutex::new(crate::pause::OriginLock::NotChecked),
            pause_polled_at: Mutex::new(None),
            usb_auto_reconnect: AtomicBool::new(USB_AUTO_RECONNECT),
            reconnect: Mutex::new(ReconnectPolicy::default()),
            usb_connector: Mutex::new(Box::new(|usb: &mut UsbOutputManager, pps| usb.connect(pps))),
            epoch: now,
            autosave: Mutex::new(None),
            heartbeat_ms: AtomicU64::new(0),
            supervisor_beat: OnceLock::new(),
            watchdog_pass_ms: AtomicU64::new(0),
        })
    }

    /// T123: Enable `--multi-dac` routing by putting the USB LaserCube itself
    /// (plus two simulator DACs) behind `DacRouter`. When not called, the
    /// single-DAC path stays completely untouched.
    pub fn enable_multi_dac(&self) {
        let plane = crate::dac_router::BlackoutPlane::new();
        let mut router = crate::dac_router::DacRouter::new(plane.clone());
        if self.allow_usb {
            router.add_dac(Box::new(crate::dac_router::SharedLaserCubeUsbOutput::new(
                "usb-lasercube",
                self.usb.clone(),
                self.safety.clone(),
                plane.clone(),
            )));
            for helios_dac in crate::helios::discover_helios_outputs(plane.clone()) {
                router.add_dac_with_safety(Box::new(helios_dac), self.safety.clone());
            }
        }
        router.add_dac_with_safety(
            Box::new(crate::dac_router::SimulatorDac::new(
                "sim-1",
                plane.clone(),
                crate::dac_router::SimDacFaults::connected(),
            )),
            self.safety.clone(),
        );
        router.add_dac_with_safety(
            Box::new(crate::dac_router::SimulatorDac::new(
                "sim-2",
                plane,
                crate::dac_router::SimDacFaults::connected(),
            )),
            self.safety.clone(),
        );
        *self.multi_dac.lock().unwrap() = Some(router);
    }

    /// T156: runtime opt-out/opt-in for USB auto-reconnect (always DISARMED).
    /// Turning it off immediately cancels any pending reconnect timer.
    pub fn set_usb_auto_reconnect(&self, enabled: bool) {
        self.usb_auto_reconnect.store(enabled, Ordering::SeqCst);
        if !enabled {
            self.reconnect.lock().unwrap().cancel();
        }
        let msg = if enabled {
            "USB auto-reconnect enabled (always DISARMED)"
        } else {
            "USB auto-reconnect disabled for this session"
        };
        self.log_event(EventSource::Ui, "usb", msg);
    }

    /// Record one entry in the session event log.
    pub fn log_event(&self, source: EventSource, kind: &'static str, message: impl Into<String>) {
        let message = message.into();
        self.events.lock().unwrap().push(source, kind, message.clone());
        let _ = self.flight.try_push_event(crate::flight::FlightEvent {
            unix_ms: crate::flight::now_ms(),
            source: format!("{source:?}").to_ascii_lowercase(),
            kind: kind.to_string(),
            message: crate::flight::redact_text(&message),
            slider: None,
        });
        let lower = message.to_ascii_lowercase();
        let trigger = if kind == "watchdog" || lower.contains("watchdog") {
            Some("watchdog")
        } else if kind == "usb" && (lower.contains("drop") || lower.contains("error") || lower.contains("fail") || lower.contains("disconnect") || lower.contains("unplug")) {
            Some("usb")
        } else if lower.contains("fault") || kind == "safety" {
            Some("safety")
        } else {
            None
        };
        if let Some(trigger) = trigger {
            self.flight.capture_fault(
                trigger,
                &message,
                serde_json::json!({
                    "output_state": format!("{:?}", self.safety.output_state()),
                    "allow_usb": self.allow_usb,
                    "note": "Physical safety is never inferred from software or USB state.",
                }),
            );
        }
    }

    /// T157: operator Clear Fault on one `--multi-dac` output (a DAC whose
    /// hard cut failed in a blackout is faulted and refuses ARM, T133).
    ///
    /// Only while the output is DISARMED: refused (fault kept) while ARMED or
    /// LASER ON, or while the DAC itself reports armed. It clears the fault
    /// flag and reason: it never arms, never clears the blackout plane and
    /// never sends a frame, so the DAC stays DISARMED until a normal ARM ->
    /// LASER ON. A faulted Helios is reopened on this path (`STOP`, then
    /// `SET_SHUTTER(0)`, shutter stays closed). If that reopen fails the fault
    /// stays and the call is refused. Allowed while PAUSED (it lights nothing;
    /// ARM stays refused). Logged with its source and the DAC id.
    ///
    /// The DISARMED check runs under the `multi_dac` lock, which LASER ON
    /// takes for `arm_all`, so the clear is queued before any later ARM. The
    /// wait for the worker (`CLEAR_FAULT_WAIT`) runs after the lock is
    /// released, so a stalled DAC never holds up the feeder.
    pub fn clear_dac_fault_by(
        &self,
        source: EventSource,
        id: &str,
    ) -> Result<crate::dac_router::ClearFaultOutcome, crate::dac_router::ClearFaultError> {
        use crate::dac_router::{ClearFaultError, ClearFaultOutcome};
        let ticket = {
            let router = self.multi_dac.lock().unwrap();
            match router.as_ref() {
                None => Err(ClearFaultError::UnknownDac(
                    "multi-DAC routing is off (start with --multi-dac)".to_string(),
                )),
                Some(router) => match self.safety.output_state() {
                    OutputState::Disarmed => router.clear_fault(id),
                    other => Err(ClearFaultError::Refused(format!(
                        "output is {}; DISARM first (Clear Fault works only while DISARMED)",
                        state_label(other)
                    ))),
                },
            }
        };
        let result = ticket.and_then(|t| t.wait(CLEAR_FAULT_WAIT));
        let msg = match &result {
            Ok(ClearFaultOutcome::Cleared) => {
                format!("Fault cleared on DAC '{id}' · stays DISARMED until ARM → LASER ON")
            }
            Ok(ClearFaultOutcome::NotFaulted) => format!("Clear fault on DAC '{id}': not faulted, nothing to clear"),
            Ok(ClearFaultOutcome::Requested) => format!(
                "Clear fault requested on DAC '{id}' (DAC busy; its status shows when it lands) · stays DISARMED"
            ),
            Err(e) => format!("Clear fault refused on DAC '{id}': {e}"),
        };
        self.log_event(source, "dac", msg);
        result
    }

    /// The current show (cues, scan rate, full safety config) as a `.lcc` document.
    pub fn export_show(&self, name: &str, saved_utc: &str) -> ShowFile {
        let safety = self.safety.config();
        let timeline = self.timeline.lock().unwrap().settings();
        let inner = self.inner.lock().unwrap();
        ShowFile {
            format: crate::showfile::FORMAT.into(),
            version: crate::showfile::VERSION,
            name: name.trim().chars().take(80).collect(),
            saved_utc: saved_utc.into(),
            cues: inner.cues.iter().cloned().map(CuePad::for_file).collect(),
            // Not the calibration comb that may stand in for it (T175).
            active_cue: inner.held_look.as_ref().map_or(inner.active_cue, |h| h.active_cue),
            pps: inner.pps,
            safety,
            midi_mappings: self.midi.lock().unwrap().mappings.clone(),
            timecode_cues: self.timecode.lock().unwrap().cues().to_vec(),
            timeline,
        }
    }

    /// Load a validated show. Blacks out first: a loaded show is never live until
    /// the operator re-arms (ARM, then LASER ON). Returns the names of media
    /// items this machine does not have; their pads play blank (S7).
    pub fn load_show(&self, source: EventSource, show: ShowFile) -> Result<Vec<String>, String> {
        let show = show.validated()?;
        let mut media_cache = HashMap::new();
        let mut missing = Vec::new();
        {
            let library = self.media.lock().unwrap();
            let mut seen = std::collections::BTreeSet::new();
            for m in show.cues.iter().filter_map(|c| c.media.as_ref()).filter(|m| seen.insert(&m.id)) {
                match library.load(&m.id) {
                    Ok((_, clip)) => {
                        media_cache.insert(m.id.clone(), Arc::new(clip));
                    }
                    Err(_) => missing.push(m.name.clone()),
                }
            }
        }
        self.log_media_notices();
        self.blackout_by(source, Some("show file loading"));
        let before = self.config_before();
        self.safety.set_config(show.safety.clone());
        {
            let mut inner = self.inner.lock().unwrap();
            inner.cues = show.cues.clone();
            inner.media_cache = media_cache;
            inner.fire_pad(show.active_cue);
            if show.pps != inner.pps {
                inner.pps = self.usb.lock().unwrap().set_pps(show.pps);
            }
        }
        {
            let mut midi = self.midi.lock().unwrap();
            midi.load_mappings(show.midi_mappings.clone());
            if !midi.has_level_control() {
                // Nothing in this show could raise the MIDI level again.
                self.safety.set_midi_gain(1.0);
            }
            midi.set_current_gain(self.safety.midi_gain());
        }
        {
            self.timecode
                .lock()
                .unwrap()
                .set_cues(show.timecode_cues.clone());
            // A new show rewinds the timeline (it never fires on load).
            let cues = self.timecode.lock().unwrap().cues().to_vec();
            let now = self.now_ms();
            let mut tl = self.timeline.lock().unwrap();
            tl.stop();
            tl.apply_settings(&show.timeline, now);
            tl.on_entries_changed(&cues, now);
        }
        self.log_config_change(source, before);
        let name = if show.name.is_empty() { "untitled".to_string() } else { show.name.clone() };
        self.log_event(
            source,
            "show",
            format!("Show loaded: {name} ({} cues, cue {} active) · DISARMED", show.cues.len(), show.active_cue),
        );
        if !missing.is_empty() {
            self.log_event(
                source,
                "media",
                format!("Missing media, these cues play blank: {}", missing.join(", ")),
            );
        }
        Ok(missing)
    }

    /// Start the show autosave in `dir` and set the last session's copy aside
    /// to offer. Nothing is loaded here.
    pub fn open_autosave(&self, dir: PathBuf) {
        let (a, notice) = crate::autosave::Autosave::open(dir, self.export_show("", ""));
        if a.offer().is_some() {
            self.log_event(EventSource::Engine, "show", "The last session's show can be restored");
        }
        if let Some(n) = notice {
            self.log_event(EventSource::Engine, "show", n);
        }
        *self.autosave.lock().unwrap() = Some(a);
    }

    /// Write the running show to the autosave file if it changed.
    pub fn autosave_now(&self) {
        // Exported before the autosave lock, so that lock is never held around another.
        let show = self.export_show("", &crate::walkthrough::runner::clock());
        let note = self.autosave.lock().unwrap().as_mut().and_then(|a| a.save(show));
        if let Some(n) = note {
            self.log_event(EventSource::Engine, "show", n);
        }
    }

    /// Restore the last session's show (the same path as loading a show file:
    /// blackout, DISARMED), or turn it down. Returns the names of missing media.
    pub fn autosave_decide_by(&self, source: EventSource, action: AutosaveAction) -> Result<Vec<String>, String> {
        let show = self.autosave.lock().unwrap().as_ref().and_then(|a| a.offered_show());
        let show = show.ok_or("there is nothing to restore")?;
        match action {
            AutosaveAction::Restore => {
                if self.blind_on() {
                    return Err("shows load live: Apply or Discard Blind first".into());
                }
                let missing = self.load_show(source, ShowFile { name: "last session".into(), ..show })?;
                if let Some(a) = self.autosave.lock().unwrap().as_mut() {
                    a.restored();
                }
                Ok(missing)
            }
            AutosaveAction::Dismiss => {
                if let Some(a) = self.autosave.lock().unwrap().as_mut() {
                    a.dismiss()?;
                }
                self.log_event(source, "show", "Last session's show not restored (kept as older.lcc)");
                Ok(Vec::new())
            }
        }
    }

    /// The settings a config change log line compares against.
    pub(crate) fn config_before(&self) -> (SafetyConfig, u32, PatternKind) {
        let safety = self.safety.config();
        let inner = self.inner.lock().unwrap();
        (safety, inner.pps, inner.pattern)
    }

    /// Log a safety, scan-rate or pattern change as one line per edit gesture.
    ///
    /// `before` is the state just before this change. While the same source keeps
    /// editing, the line is rewritten to show the change from where the gesture
    /// started to where it is now.
    pub(crate) fn log_config_change(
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


    /// `POST /api/config`: safety config (dimmer, zones, flips, ...), pattern
    /// and scan rate.
    ///
    /// The safety config, the dimmer included, is shared state the output
    /// filter reads per chunk, so it applies live: the USB session is never
    /// paused, re-armed or re-buffered for it. The session itself is touched
    /// only when the scan rate really changes (the UI sends `pps` with every
    /// dimmer move).
    fn apply_config_update(&self, source: EventSource, update: ConfigUpdate) {
        let before = self.config_before();
        if let Some(cfg) = update.safety {
            self.safety.set_config(cfg);
        }
        {
            let mut inner = self.inner.lock().unwrap();
            if let Some(p) = update.pattern.filter(|&p| p != inner.pattern) {
                inner.pattern = p;
                let wanted = inner.active_cue;
                let pad = inner
                    .cues
                    .iter()
                    .find(|c| c.pattern == p && (p == PatternKind::Clip || c.id == wanted))
                    .cloned();
                inner.playing = pad.and_then(|c| inner.pad_media(&c));
            }
            if let Some(pps) = update.pps.filter(|&pps| pps != inner.pps) {
                inner.pps = self.usb.lock().unwrap().set_pps(pps);
            }
        }
        if let Some(beats) = update.cue_advance_every_beats {
            self.modulation
                .lock()
                .unwrap()
                .set_cue_advance_every_beats(beats);
        }
        self.log_config_change(source, before);
    }

    /// Milliseconds on this engine's own clock, for timing MIDI.
    pub fn mono_ms(&self) -> f64 {
        self.epoch.elapsed().as_secs_f64() * 1000.0
    }

    /// Milliseconds since the engine started. Clock corrections never move it.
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

    /// Heartbeat watchdog. Uses only atomics, so it runs on time even while
    /// another thread holds `inner` or `usb`. Returns true if it disarmed.
    pub fn check_heartbeat_watchdog(&self) -> bool {
        if self.safety.is_armed() && watchdog_expired(self.heartbeat_age()) {
            // Atomic disarm first: the SafetyFilter blanks from this instant,
            // whatever happens to the locks below.
            self.safety.disarm();
            log::warn!("UI heartbeat watchdog expired (>{}ms) — auto-blackout", WATCHDOG_TIMEOUT.as_millis());
            self.blackout_by(
                EventSource::Watchdog,
                Some(&format!(
                    "Watchdog timeout (>{} ms without UI heartbeat; spec 1.5 s)",
                    WATCHDOG_TIMEOUT.as_millis()
                )),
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
        let explicit = matches!(source, EventSource::Ui | EventSource::Osc);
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

    /// Operator BLACKOUT (T235, Dave 2026-12-20): the laser goes dark at once
    /// with the same hard cut as a fault blackout (`SET_OUTPUT(0)` with the
    /// `0x81` read-back, multi-DAC hard cut, Burn job stopped or G-code
    /// paused), but the output machine only drops LASER ON -> ARMED. It never
    /// disarms and never arms: DISARMED stays DISARMED, ARMED stays ARMED.
    /// Light comes back only through LASER ON, and the heartbeat watchdog still
    /// covers the ARMED state. Used by the console button, Space / Esc, OSC
    /// `/lasercube/blackout` and MIDI Blackout. Every fault path (watchdog,
    /// heartbeat loss, USB drop, `PAUSE.json` lock, supervisor loss, shutdown)
    /// keeps the full disarm in `blackout_by`. Returns true if it cut a lit
    /// output.
    pub fn operator_blackout_by(&self, source: EventSource, reason: Option<&str>) -> bool {
        let was_on = self.hard_cut_quiet(false, reason);
        let mut msg = match reason {
            Some(r) => format!("Blackout: {r}"),
            None => "Blackout".to_string(),
        };
        let now = self.safety.output_state();
        if was_on {
            msg.push_str(" · laser off, stays ARMED (LASER ON to relight) · was LASER ON");
        } else {
            msg.push_str(&format!(" · nothing lit, stays {}", state_label(now)));
        }
        self.log_event(source, "blackout", msg);
        was_on
    }

    /// Operator DISARM (T235): the full safety stop, the same as a fault
    /// blackout (`blackout_by`) but logged as a disarm. After it the console
    /// needs ARM, then LASER ON. Used by the console Disarm button,
    /// `POST /api/disarm` and OSC `/lasercube/disarm`.
    pub fn disarm_by(&self, source: EventSource, reason: Option<&str>) {
        let prior = self.safety.output_state();
        self.blackout_quiet(reason);
        let mut msg = match reason {
            Some(r) => format!("Disarm: {r}"),
            None => "Disarm".to_string(),
        };
        msg.push_str(" · DISARMED (ARM, then LASER ON, to relight)");
        if prior != OutputState::Disarmed {
            msg.push_str(&format!(" · was {}", state_label(prior)));
        }
        self.log_event(source, "disarm", msg);
    }

    /// Soft blank (T59): LASER ON -> ARMED with blanked samples, output left
    /// ENABLED (no `SET_OUTPUT(0)`), so it can't re-arm a US cube's E-stop latch (suspected, not confirmed)
    /// between stages, cues or dimmer moves. Light comes back only through LASER
    /// ON, and the heartbeat watchdog still applies while ARMED. This is NOT a
    /// safety stop: BLACKOUT (Space, Esc, OSC, watchdog) stays a hard
    /// `SET_OUTPUT(0)`. Returns true if it blanked a lit output.
    pub fn soft_blank_by(&self, source: EventSource, reason: Option<&str>) -> bool {
        let blanked = self.safety.transition(OutputState::LaserOn, OutputState::Armed);
        self.safety.set_burn_motion(None);
        let why = reason.map(|r| format!(": {r}")).unwrap_or_default();
        let msg = if blanked {
            format!("Blank{why} · output stays enabled, LASER ON to resume")
        } else {
            format!("Blank{why} · nothing lit (was {})", state_label(self.safety.output_state()))
        };
        self.log_event(source, "blank", msg);
        blanked
    }

    /// Blackout and disarm without writing to the session log (the caller logs it).
    fn blackout_quiet(&self, reason: Option<&str>) {
        self.hard_cut_quiet(true, reason);
    }

    /// The hard cut shared by every blackout. With `disarm` the output machine
    /// goes to DISARMED (fault paths, operator Disarm, mode switch); without it
    /// only LASER ON drops to ARMED (operator Blackout), so the filter blanks
    /// from this instant either way. Returns true if the output was LASER ON.
    fn hard_cut_quiet(&self, disarm: bool, reason: Option<&str>) -> bool {
        let was_on = if disarm {
            let prior = self.safety.output_state();
            self.safety.disarm();
            prior == OutputState::LaserOn
        } else {
            self.safety.transition(OutputState::LaserOn, OutputState::Armed)
        };
        self.safety.set_burn_motion(None);
        if let Ok(router_guard) = self.multi_dac.lock() {
            if let Some(router) = router_guard.as_ref() {
                router.blackout_all();
            }
        }
        let mut relit = false;
        if let Ok(mut usb) = self.usb.lock() {
            // A hard blackout always sends SET_OUTPUT(0) to a live cube. Note it:
            // a US cube may re-latch and need the green RESET again.
            if self.allow_usb && usb.status().connected {
                self.last_hard_off_ms.store(crate::live::now_ms(), Ordering::SeqCst);
            }
            if disarm {
                usb.disarm();
            } else {
                // A LASER ON that landed between the transition above and this
                // lock (it arms USB under the same lock) loses: the blackout is
                // the safe-direction request. Drop it back to ARMED before the
                // hard cut; the multi-DAC plane is cut again below.
                relit = self.safety.transition(OutputState::LaserOn, OutputState::Armed);
                usb.output_off();
            }
        }
        // Outside the USB lock, so the lock order stays the same as LASER ON's.
        if relit {
            if let Ok(router_guard) = self.multi_dac.lock() {
                if let Some(router) = router_guard.as_ref() {
                    router.blackout_all();
                }
            }
        }
        let mut inner = self.inner.lock().unwrap();
        let pause_gcode = inner.gcode.as_ref().is_some_and(|g| g.result.preflight.runnable)
            && matches!(inner.burn.status, BurnStatus::Running | BurnStatus::Cooldown);
        if pause_gcode {
            // The file stays loaded. Resume is an explicit re-frame, and the
            // output is already disarmed above.
            let _ = inner.burn.pause();
        } else if matches!(
            inner.burn.status,
            BurnStatus::Running | BurnStatus::FramingPreview | BurnStatus::Cooldown | BurnStatus::Paused
        ) {
            inner.burn.abort();
        }
        if let Some(r) = reason {
            inner.last_event = Some(r.to_string());
        }
        inner.crossfade = None;
        was_on
    }

    pub fn set_operator_mode_by(&self, source: EventSource, mode: OperatorMode) {
        // Switching operator modes ALWAYS disarms first.
        let prior = self.safety.output_state();
        // Operator-facing names: the console calls Show "Live" and Burn "Forge".
        let name = match mode {
            OperatorMode::Show => "Live",
            OperatorMode::Burn => "Forge",
        };
        // Blind is not a mode of its own: its staged edits ride along with a
        // Live/Forge switch and stay off the laser. Say so, so a staged edit
        // never looks lost after the switch (L35).
        let blind_note = match self.inner.lock().unwrap().blind.as_ref().map(|b| b.edits) {
            Some(0) => " · Blind still on".to_string(),
            Some(n) => format!(" · Blind still on, {n} staged edit{} kept", if n == 1 { "" } else { "s" }),
            None => String::new(),
        };
        self.blackout_quiet(Some(&format!("Switched to {name} (auto-disarmed){blind_note}")));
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
        msg.push_str(&blind_note);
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
        // Hardware-lock guard here too (audit 2026-12-17), not only in the HTTP
        // handler, so no caller can light a locked cube. Stays ARMED (blanked).
        if self.refuse_if_paused("LASER ON").is_err() {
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
                    if let Ok(router_guard) = self.multi_dac.lock() {
                        if let Some(router) = router_guard.as_ref() {
                            router.plane().clear();
                            router.arm_all();
                        }
                    }
                    self.log_event(source, "state", "LASER ON");
                } else {
                    self.blackout_by(source, Some("LASER ON aborted: disarmed while arming"));
                }
            }
            Err(e) => self.blackout_by(source, Some(&e)),
        }
    }

    /// The Clip Player: load files onto its pad, play, re-time or clear it.
    /// Loading goes through the media library (T198), so it is kept. While
    /// Blind is on everything but the import itself is staged.
    fn clip_request(&self, source: EventSource, req: ClipRequest) {
        let (pad, id) = {
            let inner = self.inner.lock().unwrap();
            let cues = inner.blind.as_ref().map_or(&inner.cues, |b| &b.cues);
            let pad = cues.iter().find(|c| c.pattern == PatternKind::Clip);
            (pad.map(|c| c.id), pad.and_then(|c| c.media.as_ref()).map(|m| m.id.clone()))
        };
        let done = match (req.action.as_str(), pad, id) {
            ("load", Some(pad), _) => self.load_clip_player(source, pad, req),
            ("load" | "play", None, _) => Err("no Clip Player pad".to_string()),
            ("play", _, None) => Err("no clip loaded".to_string()),
            ("play", Some(pad), _) => self.fire_or_stage(source, pad),
            ("fps" | "playback" | "clear", _, None) => Ok(()),
            ("fps", _, Some(id)) => self
                .change_media_settings(source, &id, Some(req.fps.unwrap_or(0.0)), None)
                .map(|_| ()),
            ("playback", _, Some(_)) if req.playback.is_none() => Err("no playback mode given".to_string()),
            ("playback", _, Some(id)) => self.change_media_settings(source, &id, None, req.playback).map(|_| ()),
            ("clear", Some(pad), _) => {
                let cleared = self.set_cue_media(source, pad, None);
                let mut inner = self.inner.lock().unwrap();
                if let Some(held) = inner.held_look.as_mut().filter(|h| h.pattern == PatternKind::Clip) {
                    held.playing = None;
                }
                if inner.blind.is_none() && inner.pattern == PatternKind::Clip {
                    // Unlike clearing a pad, Clear has always gone dark at once.
                    inner.playing = None;
                    inner.prune_media();
                }
                cleared
            }
            (other, ..) => Err(format!("unknown action '{other}'")),
        };
        if let Err(e) = done {
            let msg = if e.starts_with(CLIP_REJECTED) { e } else { format!("Clip request ignored: {e}") };
            self.log_event(source, "clip", msg);
        }
    }

    fn load_clip_player(&self, source: EventSource, pad: usize, req: ClipRequest) -> Result<(), String> {
        let opts = ImportOptions { name: None, fps: req.fps, playback: req.playback, framing: req.framing.unwrap_or_default() };
        let rejected = |e: String| {
            let msg = format!("{CLIP_REJECTED}{e}");
            self.inner.lock().unwrap().last_event = Some(msg.clone());
            msg
        };
        let files = decode_files(req.files).map_err(rejected)?;
        let (item, clip) = self.import_or_hold(source, files, &opts).map_err(rejected)?;
        let snap = clip.snapshot();
        let mut msg = format!(
            "Clip loaded: {} · {} frame{} · {} pts max · {:.0} fps · {}",
            snap.name,
            snap.frames,
            if snap.frames == 1 { "" } else { "s" },
            snap.max_points,
            snap.fps,
            playback_label(snap.playback)
        );
        // T182: load warnings (big frames, stray colours) go to the session log too.
        for w in &snap.warnings {
            msg.push_str(&format!(" · warning: {w}"));
        }
        self.log_event(source, "clip", msg);
        self.assign(source, pad, Some((item.media_ref(), Arc::new(clip))))?;
        // The same files again, with other settings asked for this time.
        let fps = req.fps.filter(|_| item.kind != "Video").map(crate::clip::sanitize_fps).filter(|&f| f != item.fps);
        let playback = req.playback.filter(|&p| p != item.playback);
        if fps.is_some() || playback.is_some() {
            self.change_media_settings(source, &item.id, fps, playback)?;
        }
        Ok(())
    }

    /// Import files, or when the library cannot take them (full, read-only
    /// disk) still hand back the clip, so a show is not stopped by the disk.
    fn import_or_hold(
        &self,
        source: EventSource,
        files: Vec<SourceFile>,
        opts: &ImportOptions,
    ) -> Result<(MediaItem, Clip), String> {
        let imported = self.media.lock().unwrap().import(files.clone(), opts);
        self.log_media_notices();
        imported.or_else(|e| {
            let held = crate::media::bake_unsaved(files, opts)?;
            self.log_event(source, "media", format!("{} loaded but not saved: {e}", held.0.name));
            Ok(held)
        })
    }

    /// Point the media library at `dir` (from `--media-dir` or the default).
    pub fn set_media_dir(&self, dir: PathBuf) {
        *self.media.lock().unwrap() = MediaLibrary::open(dir);
    }

    fn log_media_notices(&self) {
        let notices = self.media.lock().unwrap().take_notices();
        for n in notices {
            self.log_event(EventSource::Engine, "media", n);
        }
    }

    /// The library, with settings staged in Blind shown on their items.
    pub fn media_list(&self) -> Result<crate::media::MediaList, String> {
        let list = self.media.lock().unwrap().list();
        self.log_media_notices();
        let mut list = list?;
        let inner = self.inner.lock().unwrap();
        for item in &mut list.items {
            if let Some(&(fps, playback)) = inner.blind.as_ref().and_then(|b| b.media_settings.get(&item.id)) {
                (item.fps, item.playback) = (fps, playback);
            }
        }
        Ok(list)
    }

    /// Fire a pad, or stage it while Blind is on.
    fn fire_or_stage(&self, source: EventSource, cue_id: usize) -> Result<(), String> {
        if self.blind_on() {
            let label = self.blind_edit(|b| b.trigger_cue(cue_id))?;
            self.log_event(source, "blind", format!("Blind: Cue {cue_id}: {label} staged (not live)"));
        } else {
            self.trigger_cue_by(source, cue_id);
        }
        Ok(())
    }

    /// `POST /api/cue_media` (T199): point a pad at a library item, or clear
    /// it. Never changes output: the pad plays it from its next fire, and in
    /// Blind the assignment is staged. Never arms.
    pub fn set_cue_media(&self, source: EventSource, cue_id: usize, id: Option<&str>) -> Result<(), String> {
        // Held until the pad points at the item, so a delete cannot slip in.
        let library = self.media.lock().unwrap();
        let media = match id {
            Some(id) => {
                let (item, clip) = library.load(id)?;
                Some((item.media_ref(), Arc::new(clip)))
            }
            None => None,
        };
        let done = self.assign(source, cue_id, media);
        drop(library);
        self.log_media_notices();
        done
    }

    /// `POST /api/cue_media` with a `pattern` (T257): put a built-in pattern on
    /// a pad. The same rule as media: it plays from the pad's next fire.
    pub fn set_cue_pattern(&self, source: EventSource, cue_id: usize, pattern: PatternKind) -> Result<(), String> {
        let mut inner = self.inner.lock().unwrap();
        if let Some(stage) = inner.blind.as_mut() {
            let label = stage.set_cue_pattern(cue_id, pattern)?;
            drop(inner);
            self.log_event(source, "blind", format!("Blind: Cue {cue_id}: pattern {label} staged (not live)"));
            return Ok(());
        }
        let label = crate::cues::assign_pattern(&mut inner.cues, cue_id, pattern)?;
        inner.prune_media();
        let pending = inner.pending_media().is_some_and(|p| p.cue == cue_id);
        drop(inner);
        let when = if pending { " (plays on the next fire)" } else { "" };
        self.log_event(source, "cue", format!("Cue {cue_id}: pattern {label}{when}"));
        Ok(())
    }

    fn assign(&self, source: EventSource, cue_id: usize, media: Option<(MediaRef, Arc<Clip>)>) -> Result<(), String> {
        let what = media.as_ref().map_or_else(|| "cleared".to_string(), |(m, _)| m.name.clone());
        let mut inner = self.inner.lock().unwrap();
        if let Some(stage) = inner.blind.as_mut() {
            let label = stage.set_cue_media(cue_id, media)?;
            drop(inner);
            self.log_event(source, "blind", format!("Blind: Cue {cue_id}: {label} media {what} staged (not live)"));
            return Ok(());
        }
        let label = crate::cues::assign_media(&mut inner.cues, cue_id, media.as_ref().map(|(m, _)| m.clone()))?;
        if let Some((m, clip)) = media {
            inner.media_cache.insert(m.id, clip);
        }
        inner.prune_media();
        let pending = inner.pending_media().is_some_and(|p| p.cue == cue_id);
        drop(inner);
        let when = if pending { " (plays on the next fire)" } else { "" };
        self.log_event(source, "cue", format!("Cue {cue_id}: {label} media: {what}{when}"));
        Ok(())
    }

    /// Change an item's rate or playback mode. Like the clip rate always has,
    /// this acts on the item while it plays; in Blind it is staged. A new mode
    /// restarts playback: a loop that ran past one play-through would
    /// otherwise blank at once when switched to Once.
    pub fn change_media_settings(
        &self,
        source: EventSource,
        id: &str,
        fps: Option<f32>,
        playback: Option<Playback>,
    ) -> Result<(), String> {
        let mut what = Vec::new();
        if let Some(f) = fps {
            what.push(format!("{:.0} fps", crate::clip::sanitize_fps(f)));
        }
        if let Some(p) = playback {
            what.push(format!("playback {}", playback_label(p)));
        }
        let what = what.join(", ");
        let library = self.media.lock().unwrap();
        let mut inner = self.inner.lock().unwrap();
        if inner.blind.as_mut().is_some_and(|b| b.set_media_settings(id, fps, playback)) {
            drop(inner);
            drop(library);
            self.log_event(source, "blind", format!("Blind: clip {what} staged (not live)"));
            return Ok(());
        }
        drop(inner);
        let saved = library.set_settings(id, fps, playback);
        let mut inner = self.inner.lock().unwrap();
        let mut held = None;
        if let Some(clip) = inner.media_cache.get_mut(id) {
            *clip = Arc::new(clip.with_settings(fps, playback));
            held = Some((clip.name.clone(), clip.clone()));
        }
        if let (Some((_, clip)), Some(p)) = (&held, inner.playing.as_mut().filter(|p| p.media.id == id)) {
            p.clip = clip.clone();
            if playback.is_some() {
                p.started_at = Instant::now();
            }
        }
        drop(inner);
        drop(library);
        let name = match (saved, held) {
            (Ok(item), _) => item.name,
            // Playing from memory only (see `import_or_hold`).
            (Err(_), Some((name, _))) => name,
            (Err(e), None) => return Err(e),
        };
        self.log_event(source, "media", format!("{name}: {what}"));
        Ok(())
    }

    fn rename_media(&self, source: EventSource, id: &str, name: &str) -> Result<(), String> {
        let item = self.media.lock().unwrap().rename(id, name)?;
        let mut guard = self.inner.lock().unwrap();
        let inner = &mut *guard;
        let staged = inner.blind.iter_mut().flat_map(|b| b.cues.iter_mut());
        let refs = inner.cues.iter_mut().chain(staged).filter_map(|c| c.media.as_mut());
        for m in refs.chain(inner.playing.iter_mut().map(|p| &mut p.media)).filter(|m| m.id == id) {
            m.name = item.name.clone();
        }
        let caches = inner.blind.iter_mut().map(|b| &mut b.media).chain([&mut inner.media_cache]);
        for clip in caches.filter_map(|c| c.get_mut(id)) {
            *clip = Arc::new(Clip { name: item.name.clone(), ..(**clip).clone() });
        }
        drop(guard);
        self.log_event(source, "media", format!("Media renamed: {}", item.name));
        Ok(())
    }

    fn delete_media(&self, source: EventSource, id: &str) -> Result<(), String> {
        let library = self.media.lock().unwrap();
        {
            let inner = self.inner.lock().unwrap();
            let staged = inner.blind.iter().flat_map(|b| b.cues.iter());
            let mut pads: Vec<(usize, &str)> = inner
                .cues
                .iter()
                .chain(staged)
                .filter(|c| c.media.as_ref().is_some_and(|m| m.id == id))
                .map(|c| (c.id, c.label.as_str()))
                .collect();
            pads.sort();
            pads.dedup();
            if !pads.is_empty() {
                let pads: Vec<String> = pads.iter().map(|(id, label)| format!("cue {id} ({label})")).collect();
                return Err(format!("in use by {}: clear it there first", pads.join(", ")));
            }
            if inner.on_air_media().is_some_and(|p| p.media.id == id) {
                return Err("it is playing now: fire another cue first".into());
            }
        }
        let item = library.delete(id)?;
        drop(library);
        self.log_event(source, "media", format!("Media deleted: {}", item.name));
        Ok(())
    }

    /// `POST /api/media`. Returns the item the action was about, when it still
    /// exists. No action arms, or changes the dimmer, scan rate, safety config
    /// or hardware lock (S2).
    /// Add source files to the library: a file import, or a Video studio clip.
    fn import_media(&self, source: EventSource, files: Vec<SourceFile>, opts: &ImportOptions) -> Result<MediaItem, String> {
        let imported = self.media.lock().unwrap().import(files, opts);
        self.log_media_notices();
        let (item, clip) = imported?;
        self.added_to_library(source, "Media imported", &item, clip);
        Ok(item)
    }

    /// After an item came in: hand it to pads that wait for it, and say so.
    fn added_to_library(&self, source: EventSource, what: &str, item: &MediaItem, clip: Clip) {
        {
            // A pad of a loaded show may have been waiting for this item.
            let mut inner = self.inner.lock().unwrap();
            let clip = Arc::new(clip);
            if inner.cues.iter().any(|c| c.media.as_ref().is_some_and(|m| m.id == item.id)) {
                inner.media_cache.entry(item.id.clone()).or_insert_with(|| clip.clone());
            }
            if let Some(b) = inner.blind.as_mut() {
                if b.cues.iter().any(|c| c.media.as_ref().is_some_and(|m| m.id == item.id)) {
                    b.media.entry(item.id.clone()).or_insert(clip);
                }
            }
        }
        let mut msg = format!("{what}: {} · {} frames", item.name, item.frames);
        for w in &item.warnings {
            msg.push_str(&format!(" · warning: {w}"));
        }
        self.log_event(source, "media", msg);
    }

    /// `POST /api/motion` (T204). Reads the safety settings and the scan rate
    /// and changes neither; no action arms, fires a pad or reaches the output
    /// (S2). Bakes run without a lock held, so the show does not wait for them.
    pub(crate) fn motion_action(&self, source: EventSource, req: MotionRequest) -> Result<serde_json::Value, String> {
        let stored = match &req.id {
            Some(id) => Some(self.media.lock().unwrap().motion_source(id)?),
            None => None,
        };
        let (item, file, own_recipe) = match (stored, req.file) {
            (Some(_), Some(_)) => return Err("send a file or an id, not both".into()),
            (Some((item, file, recipe)), None) => (Some(item), file, recipe),
            (None, Some(f)) => (None, decode_files(vec![f])?.remove(0), MotionRecipe::default()),
            (None, None) => return Err("no SVG file".into()),
        };
        let svg = crate::media::svg_text(&file)?;
        let recipe = req.recipe.unwrap_or(own_recipe);
        let cfg = self.safety.config();
        let pps = self.inner.lock().unwrap().pps;
        match req.action.as_str() {
            "inspect" => {
                let mut out = serde_json::to_value(motion::inspect(svg)?).map_err(|e| e.to_string())?;
                out["file"] = file.name.as_str().into();
                out["recipe"] = serde_json::to_value(&recipe).map_err(|e| e.to_string())?;
                Ok(out)
            }
            "preview" => {
                let p = motion::preview(svg, &recipe, req.t.unwrap_or(0.0))?;
                let points = if req.filtered { motion::filtered(&p.points, p.fps, &cfg, pps) } else { p.points };
                Ok(serde_json::json!({
                    "source": !req.filtered,
                    "points": preview_points(&points),
                    "count": points.len(),
                    "frame": p.frame,
                    "frames": p.frames,
                    "duration_s": p.duration_s,
                    "fps": p.fps,
                    "hz": pps as f32 / points.len().max(1) as f32,
                }))
            }
            // Frames in a row for the editor's Play, small enough to stream.
            "play" => {
                let r = motion::run(svg, &recipe, req.from, req.count.clamp(1, MAX_MOTION_RUN))?;
                let counts: Vec<usize> = r.frames.iter().map(Vec::len).collect();
                let frames: Vec<_> = r
                    .frames
                    .iter()
                    .map(|f| if req.filtered { compact_points(&motion::filtered(f, r.fps, &cfg, pps)) } else { compact_points(f) })
                    .collect();
                Ok(serde_json::json!({
                    "source": !req.filtered,
                    "from": r.from,
                    "frames": frames,
                    "counts": counts,
                    "total": r.total,
                    "duration_s": r.duration_s,
                    "fps": r.fps,
                    "pps": pps,
                    "warnings": r.warnings,
                }))
            }
            // "rebake" is a bake of an item that is there. A changed recipe
            // makes a new item; pads keep the old one until reassigned.
            "bake" | "rebake" => {
                if req.action == "rebake" && item.is_none() {
                    return Err("missing media id".into());
                }
                let mut baked = motion::bake(svg, &recipe, pps)?;
                baked.warnings.extend(motion::dry_run(&baked.frames, baked.fps, &cfg, pps));
                let stem = file.name.rsplit_once('.').map_or(file.name.as_str(), |(s, _)| s).to_string();
                let typed = req.name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty());
                let name = typed.or(item.map(|i| i.name)).unwrap_or(stem);
                let added = self.media.lock().unwrap().add_motion(file, &recipe, baked, &name);
                self.log_media_notices();
                let (item, clip) = added?;
                self.added_to_library(source, "Motion baked", &item, clip);
                serde_json::to_value(item).map_err(|e| e.to_string())
            }
            other => Err(format!("unknown motion action '{other}'")),
        }
    }

    /// Save the Video studio's finished clip to the media library. Like any
    /// import it changes no pad and nothing on air.
    fn save_studio_clip(&self, source: EventSource, req: &SaveRequest) -> Result<MediaItem, String> {
        let file = self.studio.clip_file(req)?;
        self.import_media(source, vec![file], &ImportOptions::default())
    }

    /// `POST /api/text/save` (T256): a new text clip in the library, or new
    /// words for the one with `id`. Pads that hold it play the new version from
    /// their next fire; what is on air stays as it is.
    fn save_text(&self, source: EventSource, req: TextSave) -> Result<MediaItem, String> {
        let typed = req.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let name = typed.map_or_else(|| crate::text_clip::default_name(&req.recipe.text), str::to_string);
        let Some(id) = req.id else {
            let made = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos();
            let bytes = crate::text_clip::to_bytes(&req.recipe, &format!("{made:x}"))?;
            let file = SourceFile { name: crate::text_clip::TEXT_FILE.into(), bytes };
            return self.import_media(source, vec![file], &ImportOptions { name: Some(name), ..Default::default() });
        };
        let library = self.media.lock().unwrap();
        let (item, clip) = library.change_text(&id, &req.recipe, &name)?;
        let clip = Arc::new(clip);
        let mut guard = self.inner.lock().unwrap();
        let inner = &mut *guard;
        let staged = inner.blind.iter_mut().flat_map(|b| b.cues.iter_mut());
        let pads = inner.cues.iter_mut().chain(staged).filter_map(|c| c.media.as_mut());
        for m in pads.chain(inner.playing.iter_mut().map(|p| &mut p.media)).filter(|m| m.id == id) {
            m.name = item.name.clone();
        }
        let caches = inner.blind.iter_mut().map(|b| &mut b.media).chain([&mut inner.media_cache]);
        for held in caches.filter_map(|c| c.get_mut(&id)) {
            *held = clip.clone();
        }
        let on_air = inner.playing.as_mut().filter(|p| p.media.id == id).map(|p| p.changed = true).is_some();
        drop(guard);
        drop(library);
        let when = if on_air { " (plays on the next fire)" } else { "" };
        self.log_event(source, "media", format!("Text changed: {}{when}", item.name));
        Ok(item)
    }

    pub fn media_action(&self, source: EventSource, req: MediaRequest) -> Result<Option<MediaItem>, String> {
        let id = || req.id.clone().ok_or_else(|| "missing media id".to_string());
        let id = match req.action.as_str() {
            "import" => {
                let opts = ImportOptions {
                    name: req.name,
                    fps: req.fps,
                    playback: req.playback,
                    framing: req.framing.unwrap_or_default(),
                };
                return self.import_media(source, decode_files(req.files)?, &opts).map(Some);
            }
            "rename" => {
                let id = id()?;
                self.rename_media(source, &id, req.name.as_deref().unwrap_or(""))?;
                id
            }
            "set_fps" => {
                let id = id()?;
                let fps = req.fps.ok_or_else(|| "missing fps".to_string())?;
                self.change_media_settings(source, &id, Some(fps), None)?;
                id
            }
            "set_playback" => {
                let id = id()?;
                let playback = req.playback.ok_or_else(|| "missing playback mode".to_string())?;
                self.change_media_settings(source, &id, None, Some(playback))?;
                id
            }
            // "load" puts an item on the Clip Player pad; "assign" also fires it.
            "load" | "assign" => {
                let id = id()?;
                let pad = self.inner.lock().unwrap().clip_player().map(|(pad, _)| pad);
                let pad = pad.ok_or_else(|| "no Clip Player pad".to_string())?;
                self.set_cue_media(source, pad, Some(&id))?;
                if req.action == "assign" {
                    self.fire_or_stage(source, pad)?;
                }
                id
            }
            "delete" => {
                self.delete_media(source, &id()?)?;
                return Ok(None);
            }
            other => return Err(format!("unknown media action '{other}'")),
        };
        Ok(self.media_list()?.items.into_iter().find(|i| i.id == id))
    }

    /// `GET /api/media/preview`: source frames of an item, before effects and
    /// the output filter, thinned to `max` points each.
    fn media_preview(&self, id: &str, first: usize, count: usize, max: usize) -> Result<serde_json::Value, String> {
        let held = self.inner.lock().unwrap().media_cache.get(id).cloned();
        let clip = match held {
            Some(c) => c,
            None => Arc::new(self.media.lock().unwrap().load(id)?.1),
        };
        let frames: Vec<Vec<PreviewPoint>> = clip
            .frames
            .iter()
            .skip(first)
            .take(count.clamp(1, MEDIA_PREVIEW_FRAMES))
            .map(|f| preview_points(&crate::media::down_sample(f, max.clamp(2, 1_000))))
            .collect();
        Ok(serde_json::json!({
            "id": id,
            "source": true,
            "frame": first,
            "total": clip.frames.len(),
            "frames": frames,
        }))
    }

    /// T115: Advance cue from audio beat without flooding the event log.
    /// Logs the first advance immediately, then a once-per-10-s summary
    /// ("audio advanced N cues").
    pub fn advance_audio_cue_at(&self, cue_id: usize, now_ms: u64) {
        let label = {
            let mut inner = self.inner.lock().unwrap();
            let label = inner.cues.iter().find(|c| c.id == cue_id).map(|c| c.label.clone());
            inner.fire_pad(cue_id);
            label
        };
        let Some(label) = label else { return };
        let msg = {
            let mut thr = self.audio_cue_log.lock().unwrap();
            if !thr.first_logged {
                thr.first_logged = true;
                thr.last_summary_ms = now_ms;
                Some(format!("Cue {cue_id}: {label} (audio beat advance)"))
            } else {
                thr.pending_count += 1;
                if now_ms.saturating_sub(thr.last_summary_ms) >= AUDIO_CUE_SUMMARY_INTERVAL_MS {
                    let n = thr.pending_count;
                    thr.pending_count = 0;
                    thr.last_summary_ms = now_ms;
                    Some(format!("audio advanced {n} cues (now Cue {cue_id}: {label})"))
                } else {
                    None
                }
            }
        };
        if let Some(m) = msg {
            self.log_event(EventSource::Audio, "cue", m);
        }
    }

    /// T131: replace one cue pad's effect-layer stack (`[]` clears it). The
    /// stack is checked (at most `effects::MAX_EFFECT_LAYERS`) and every
    /// parameter clamped; on error nothing changes. Effects never arm and
    /// never raise brightness, so this applies live like a cue change. A speed
    /// change goes on from where the picture is, and a knob drag is one line in
    /// the session log (T282).
    pub fn set_cue_effects<L: Into<EffectUnit>>(
        &self,
        source: EventSource,
        cue_id: usize,
        effects: Vec<L>,
    ) -> Result<(), String> {
        let mut effects = crate::effects::sanitize_stack(effects)?;
        let summary = crate::effects::summary(&effects);
        let label = {
            let mut inner = self.inner.lock().unwrap();
            let fx_t = inner.start_time.elapsed().as_secs_f64();
            let cue = inner
                .cues
                .iter_mut()
                .find(|c| c.id == cue_id)
                .ok_or_else(|| format!("no cue pad {cue_id}"))?;
            carry_phases(&cue.effects, &mut effects, fx_t);
            cue.effects = effects;
            cue.label.clone()
        };
        self.log_effects(source, "cue", cue_id, format!("Cue {cue_id}: {label} effects: {summary}"));
        Ok(())
    }

    /// One line for a whole knob drag, as the sliders do.
    fn log_effects(&self, source: EventSource, kind: &'static str, cue_id: usize, message: String) {
        let key = format!("effects-{kind}-{cue_id}");
        self.events.lock().unwrap().push_keyed(source, kind, &key, message);
    }

    /// What the effects do to the look being edited: the staged one in Blind,
    /// else the one on air. Reads only. `None` in Forge.
    fn effects_status(&self) -> Option<EffectsStatus> {
        let (cue, pps, effects, content, as_drawn) = {
            let inner = self.inner.lock().unwrap();
            if inner.op_mode != OperatorMode::Show {
                return None;
            }
            let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
            if let Some(stage) = &inner.blind {
                let (pts, effects) = stage.staged_look(phase);
                let clip = stage
                    .cues
                    .iter()
                    .find(|c| c.id == stage.active_cue && c.pattern.is_media())
                    .and_then(|c| stage.media.get(&c.media.as_ref()?.id));
                (stage.active_cue, stage.pps, effects, Ok(pts), clip.is_some_and(|c| c.ilda))
            } else {
                let as_drawn = inner.on_air_media().map_or(inner.pattern.is_shift_comb(), |m| m.clip.ilda);
                let content = match inner.on_air_media() {
                    Some(m) => Err((m.clip.clone(), m.started_at.elapsed().as_secs_f32())),
                    None => Ok(generate_pattern(inner.pattern, phase)),
                };
                (inner.active_cue, inner.output_pps(), inner.active_effects(), content, as_drawn)
            }
        };
        let pts = content.unwrap_or_else(|(clip, secs)| clip.frame_at(secs));
        let mut skipped = Vec::new();
        let mut pts = apply_effects_noting(pts, &effects, 0.0, |i| skipped.push(i));
        if self.safety.path_optimizer() && !as_drawn {
            pts = crate::path_optimizer::optimize(pts, pps).points;
        }
        let points = pts.len().max(1);
        let est_fps = frame_rate_hz(pps, points);
        Some(EffectsStatus { cue, points, est_fps, flicker: est_fps < FLICKER_WARN_HZ, skipped })
    }

    pub fn trigger_cue_by(&self, source: EventSource, cue_id: usize) {
        self.trigger_cue_with_fade(source, cue_id, 0);
    }

    /// Trigger a Show cue pad with an optional crossfade duration in ms (`0` = instant cut).
    pub fn trigger_cue_with_fade(&self, source: EventSource, cue_id: usize, fade_ms: u32) {
        let label = {
            let mut inner = self.inner.lock().unwrap();
            let pad = inner.cues.iter().find(|c| c.id == cue_id).map(|c| (c.label.clone(), c.effects.clone()));
            if let Some((_, effects)) = &pad {
                let prev_pattern = inner.pattern;
                let prev_effects = inner.active_effects();
                let prev_media = inner.on_air_media().cloned();
                inner.fire_pad(cue_id);
                let id = |m: Option<&PlayingMedia>| m.map(|m| m.media.id.clone());
                let same_media = id(prev_media.as_ref()) == id(inner.on_air_media());
                // The same item again is a restart, not a fade into itself.
                let restart = same_media && prev_media.is_some();
                let changed = inner.pattern != prev_pattern || *effects != prev_effects || !same_media;
                inner.crossfade = if fade_ms > 0 && changed && !restart {
                    // The outgoing frame keeps its own effect layers (T131) and
                    // its own media (T199) while it fades.
                    crate::crossfade::ActiveCrossfade::new(prev_pattern, fade_ms)
                        .map(|cf| cf.with_effects(prev_effects).with_media(prev_media.map(|m| (m.clip, m.started_at))))
                } else {
                    None
                };
            }
            pad.map(|(label, _)| label)
        };
        match label {
            Some(l) if fade_ms > 0 => {
                self.log_event(source, "cue", format!("Cue {cue_id}: {l} (fade {fade_ms} ms)"))
            }
            Some(l) => self.log_event(source, "cue", format!("Cue {cue_id}: {l}")),
            None => self.log_event(source, "cue", format!("Cue {cue_id} ignored: no such pad")),
        }
    }

    /// `POST /api/cue` with one of the ids `calibrate-shift` uses (T175). Only
    /// that route reaches it: OSC, MIDI, DMX and timecode cannot. Never arms.
    fn calibration_cue_by(&self, source: EventSource, id: usize) -> Result<(), String> {
        let done = {
            let mut inner = self.inner.lock().unwrap();
            let output = self.safety.output_state();
            inner.calibration_cue(id, output)
        };
        let (msg, result) = match done {
            Ok(m) => (format!("Shift calibration: {m}"), Ok(())),
            Err(e) => (format!("Shift calibration refused: {e}"), Err(e)),
        };
        self.log_event(source, "cue", msg);
        result
    }

    /// The one clock allowed to drive the shared cue list (T239).
    pub fn active_timecode_source_kind(&self) -> crate::timecode::TimecodeSourceKind {
        let enabled = self.timecode.lock().unwrap().enabled;
        let source = self.inputs.lock().unwrap().timecode_source.clone().unwrap_or_default();
        if enabled && source.starts_with("ltc:") {
            return crate::timecode::TimecodeSourceKind::Ltc;
        }
        crate::timecode::select_clock_kind(enabled, source.starts_with("mtc:"))
    }

    /// Why the timeline transport may not move the show right now, if so.
    /// External timecode owns the cue list while `--timecode` is on, and the
    /// timeline only plays in Show mode. Internal and external clocks stay
    /// exclusive through the `TimecodeSource` seam.
    pub fn timeline_blocked(&self) -> Option<String> {
        if self.active_timecode_source_kind().is_external() {
            return Some("external timecode drives the cue stack (--timecode is on)".into());
        }
        if self.inner.lock().unwrap().op_mode != OperatorMode::Show {
            return Some("the timeline plays in Show mode only".into());
        }
        None
    }

    fn timeline_cues(&self) -> Vec<crate::timecode::TimecodeCueEntry> {
        self.timecode.lock().unwrap().cues().to_vec()
    }

    /// `/api/timeline` (full) or `/api/state.timeline` (without entries).
    pub fn timeline_snapshot(&self, with_entries: bool) -> crate::timeline::TimelineSnapshot {
        let blocked = self.timeline_blocked();
        let external = self.active_timecode_source_kind().is_external();
        let cues = self.timeline_cues();
        let mut snap = self.timeline.lock().unwrap().snapshot(&cues, self.now_ms(), blocked, external);
        if !with_entries {
            snap.entries.clear();
        }
        snap
    }

    /// Run one operator transport command. Pause and Stop always work; the
    /// rest are refused while `timeline_blocked()`. Never arms.
    pub fn timeline_command(
        &self,
        source: EventSource,
        cmd: crate::osc::TimelineOsc,
    ) -> Result<(), String> {
        use crate::osc::TimelineOsc as T;
        let now = self.now_ms();
        if matches!(cmd, T::Play | T::Go | T::Back) {
            if let Some(why) = self.timeline_blocked() {
                let msg = format!("Timeline {cmd:?} refused: {why}");
                self.log_event(source, "timeline", msg.clone());
                return Err(msg);
            }
        }
        let cues = self.timeline_cues();
        let result = {
            let mut tl = self.timeline.lock().unwrap();
            match cmd {
                T::Play => tl.play(&cues, now),
                T::Go => tl.go(&cues, now),
                T::Back => tl.back(&cues, now),
                T::Pause => {
                    tl.pause(now);
                    Ok(Vec::new())
                }
                T::Stop => {
                    tl.stop();
                    Ok(Vec::new())
                }
            }
        };
        // A4 (Dave, 2026-12-21): Stop fires the show's Blank pad as a cut.
        // Pause is the control that keeps the current look.
        let blank_pad = if matches!(cmd, T::Stop) && result.is_ok() {
            let inner = self.inner.lock().unwrap();
            inner.cues.iter().find(|c| c.pattern == PatternKind::Blank).map(|c| c.id)
        } else {
            None
        };
        match result {
            Ok(actions) => {
                self.log_event(source, "timeline", format!("Timeline {cmd:?}"));
                self.apply_timeline_actions(&cues, &actions);
                if matches!(cmd, T::Stop) {
                    match blank_pad {
                        Some(id) => self.trigger_cue_with_fade(EventSource::Timeline, id, 0),
                        None => self.log_event(
                            EventSource::Timeline,
                            "timeline",
                            "Timeline Stop: the show has no Blank pad, current look stays",
                        ),
                    }
                }
                Ok(())
            }
            Err(e) => {
                self.log_event(source, "timeline", format!("Timeline: {e}"));
                Err(e)
            }
        }
    }

    /// Move the playhead (cuts to the entry there). Refused while blocked.
    pub fn timeline_seek(&self, source: EventSource, pos_ms: u64) -> Result<(), String> {
        if let Some(why) = self.timeline_blocked() {
            return Err(format!("Timeline seek refused: {why}"));
        }
        let cues = self.timeline_cues();
        let actions = self.timeline.lock().unwrap().seek(&cues, pos_ms, self.now_ms());
        self.log_event(source, "timeline", format!("Timeline seek {}", fmt_tl_ms(pos_ms)));
        self.apply_timeline_actions(&cues, &actions);
        Ok(())
    }

    /// Loop and length (`length_ms: 0` = automatic). Settings only.
    pub fn timeline_settings(&self, loop_enabled: Option<bool>, length_ms: Option<u64>) {
        let mut tl = self.timeline.lock().unwrap();
        if let Some(l) = loop_enabled {
            tl.set_loop(l);
        }
        if let Some(len) = length_ms {
            tl.set_length((len > 0).then_some(len), self.now_ms());
        }
    }

    /// Replace the timeline entries (the shared timecode cue list). Refused
    /// while Blind is on, so an edit can't bypass Blind's staging.
    pub fn set_timeline_entries(
        &self,
        source: EventSource,
        entries: Vec<crate::timecode::TimecodeCueEntry>,
    ) -> Result<(), String> {
        if self.blind_on() {
            return Err("leave Blind before editing the timeline".into());
        }
        let pad_ids: Vec<usize> = self.inner.lock().unwrap().cues.iter().map(|c| c.id).collect();
        let entries = crate::timeline::validate_entries(entries, &pad_ids)?;
        let n = entries.len();
        self.timecode.lock().unwrap().set_cues(entries);
        let cues = self.timeline_cues();
        self.timeline.lock().unwrap().on_entries_changed(&cues, self.now_ms());
        self.log_event(source, "timeline", format!("Timeline entries set ({n})"));
        Ok(())
    }

    /// Feeder tick: auto-pause on blackout, external clock or mode switch,
    /// then advance the playhead and fire what it crosses.
    pub fn tick_timeline(&self) {
        let now = self.now_ms();
        let armed_or_on = self.safety.output_state() != OutputState::Disarmed;
        // Cheap path every tick: the output edge detector, and nothing else
        // unless the transport is running.
        let (running, dropped) = {
            let mut tl = self.timeline.lock().unwrap();
            let a = tl.observe_output(armed_or_on, now);
            (tl.is_running(), a)
        };
        if let Some(a) = dropped {
            self.apply_timeline_actions(&[], &[a]);
        }
        if !running {
            return;
        }
        let blocked = self.timeline_blocked();
        let cues = self.timeline_cues();
        let actions = {
            let mut tl = self.timeline.lock().unwrap();
            let mut out: Vec<crate::timeline::TimelineAction> = Vec::new();
            if let Some(why) = &blocked {
                out.extend(tl.auto_pause(now, why));
            }
            out.extend(tl.tick(&cues, now));
            out
        };
        if !actions.is_empty() {
            self.apply_timeline_actions(&cues, &actions);
        }
    }

    /// Route timeline actions: cues go through `trigger_cue_with_fade`
    /// (crossfade, effects, then SafetyFilter); the rest are logged.
    fn apply_timeline_actions(
        &self,
        cues: &[crate::timecode::TimecodeCueEntry],
        actions: &[crate::timeline::TimelineAction],
    ) {
        use crate::timeline::TimelineAction as A;
        for a in actions {
            match a {
                A::FireCue { index, cue_id, fade_ms, reason, skipped } => {
                    let e = &cues[*index];
                    let label = if e.label.is_empty() { String::new() } else { format!(" \"{}\"", e.label) };
                    let skip = if *skipped > 0 { format!(", skipped {skipped}") } else { String::new() };
                    self.log_event(
                        EventSource::Timeline,
                        "timeline",
                        format!("Timeline {reason:?} entry {}{label} at {}{skip}", index + 1, fmt_tl_ms(e.start_ms)),
                    );
                    self.trigger_cue_with_fade(EventSource::Timeline, *cue_id, *fade_ms);
                }
                A::Hold { index, cue_id } => self.log_event(
                    EventSource::Timeline,
                    "timeline",
                    format!("Timeline holding at entry {} (cue {cue_id}): press GO", index + 1),
                ),
                A::Ended => self.log_event(EventSource::Timeline, "timeline", "Timeline reached the end"),
                A::Looped => self.log_event(EventSource::Timeline, "timeline", "Timeline looped to 0"),
                A::AutoPaused(why) => {
                    self.log_event(EventSource::Timeline, "timeline", format!("Timeline paused: {why}"))
                }
            }
        }
    }

    /// Snapshot of `/api/state.inputs` for DMX, MIDI, and audio (T112).
    /// Locks `inner`: never call it while holding that lock.
    pub fn inputs_snapshot(&self) -> InputsSnapshot {
        let now = crate::live::now_ms();
        let tracker = self.inputs.lock().unwrap().clone();
        let recent = |at: Option<u64>| at.is_some_and(|t| now.saturating_sub(t) < INPUT_RECENT_MS);
        let midi = {
            let mut eng = self.midi.lock().unwrap();
            let mono = self.mono_ms() as u64;
            let learn = match eng.learn_state(mono).clone() {
                MidiLearnState::Idle => MidiLearnSnapshot { state: "idle", target: None, remaining_ms: None, captured: None, also_used_by: Vec::new() },
                MidiLearnState::Listening { target, started_ms } => MidiLearnSnapshot {
                    state: "listening",
                    target: Some(target),
                    remaining_ms: Some(crate::midi::LEARN_TIMEOUT_MS.saturating_sub(mono.saturating_sub(started_ms))),
                    captured: None,
                    also_used_by: Vec::new(),
                },
                MidiLearnState::Captured(m) => MidiLearnSnapshot {
                    state: "captured",
                    target: Some(m.target),
                    remaining_ms: None,
                    also_used_by: eng.mappings.iter().filter(|o| o.target != m.target && o.port_name == m.port_name && o.channel == m.channel && o.kind == m.kind && o.number == m.number).map(|o| o.target).collect(),
                    captured: Some(m),
                },
            };
            MidiInputSnapshot {
                enabled: tracker.midi_enabled,
                status: match () {
                    _ if tracker.midi_error.is_some() => "error",
                    _ if !tracker.midi_enabled => "off",
                    _ if tracker.midi_unplugged => "unplugged",
                    _ if !tracker.midi_connected => "waiting",
                    _ if recent(tracker.midi_last_signal_ms) => "receiving",
                    _ => "idle",
                },
                error: tracker.midi_error.clone(),
                connected: tracker.midi_connected,
                source: tracker.midi_source.clone(),
                signal_age_ms: tracker.midi_last_signal_ms.map(|t| now.saturating_sub(t)),
                gain: self.safety.midi_gain(),
                mapping_count: eng.mappings.len(),
                mappings: eng.mappings.clone(),
                last_message_age_ms: tracker.midi_last_message.as_ref().map(|m| now.saturating_sub(m.at_ms)),
                last_message: tracker.midi_last_message.clone(),
                pickup_at: eng.waiting_for_pickup().then(|| eng.current_gain()),
                learn,
                last_loss_event: tracker.midi_last_loss.clone(),
            }
        };
        let osc = {
            let (listening, error) = {
                let inner = self.inner.lock().unwrap();
                (inner.osc_listening, inner.osc_error.clone())
            };
            let log = self.osc_log.lock().unwrap();
            OscInputSnapshot {
                enabled: listening,
                status: match () {
                    _ if error.is_some() => "error",
                    _ if !listening => "off",
                    _ if recent(log.last_at_ms) => "receiving",
                    _ => "listening",
                },
                error,
                port: self.osc_port.load(Ordering::SeqCst),
                signal_age_ms: log.last_at_ms.map(|t| now.saturating_sub(t)),
                messages: log.messages.iter().cloned().collect(),
                dropped: self.osc_dropped.load(Ordering::Relaxed),
                sending_to: self.osc_feedback.lock().unwrap().clone(),
            }
        };
        let audio_snap = self.audio.snapshot();
        let (tc_enabled, tc_str, tc_active, tc_count, tc_lost, tc_clock) = {
            let tc = self.timecode.lock().unwrap();
            (
                tc.enabled || tracker.timecode_enabled,
                tc.last_timecode().map(|t| t.format_smpte()),
                tc.active_cue_id(),
                tc.cues().len(),
                tc.is_lost(),
                tc.enabled.then(|| tc.clock_status()),
            )
        };
        let age = |ts: Option<u64>| ts.map(|t| now.saturating_sub(t));
        InputsSnapshot {
            watch: self.remote.snapshot(),
            osc,
            dmx: DmxInputSnapshot {
                enabled: tracker.dmx_enabled,
                status: match () {
                    _ if tracker.dmx_error.is_some() => "error",
                    _ if !tracker.dmx_enabled => "off",
                    _ if tracker.dmx.lost => "lost",
                    _ if tracker.dmx.last_packet_at_ms.is_none() => "waiting",
                    _ if tracker.dmx.two_senders => "two_senders",
                    _ => "receiving",
                },
                error: tracker.dmx_error,
                source: tracker.dmx_source,
                signal_age_ms: age(tracker.dmx.last_packet_at_ms),
                gain: self.safety.dmx_gain(),
                channels: tracker.dmx.channels,
                sender: tracker.dmx.sender,
                strobe_hz: tracker.dmx.strobe_hz,
                other_universe: tracker.dmx.other_universe,
                short_packet: tracker.dmx.short_packet,
                last_loss_event: tracker.dmx_last_loss,
            },
            midi,
            audio: AudioInputSnapshot {
                enabled: tracker.audio_enabled,
                source: tracker.audio_source,
                signal_age_ms: age(tracker.audio_last_signal_ms),
                gain: self.safety.audio_gain(),
                bpm: audio_snap.bpm,
                onsets: audio_snap.onset_seq,
                last_loss_event: tracker.audio_last_loss,
            },
            timecode: TimecodeInputSnapshot {
                enabled: tc_enabled,
                source: tracker.timecode_source,
                signal_age_ms: age(tracker.timecode_last_signal_ms),
                timecode: tc_str,
                active_cue_id: tc_active,
                cue_count: tc_count,
                lost: tc_lost,
                last_loss_event: tracker.timecode_last_loss,
                lock_state: tc_clock.map(|c| c.lock_state),
                fps: tc_clock.and_then(|c| c.fps).map(|f| f.name()),
                offset_frames: tc_clock.map_or(0, |c| c.offset_frames),
                next_cue_id: tc_clock.and_then(|c| c.next_cue_id),
            },
        }
    }

    /// Snapshot of live USB telemetry enriched with active color balance and
    /// optional camera evidence (latch check included).
    pub fn live_snapshot(&self) -> LiveTelemetry {
        let now = crate::live::now_ms();
        let mut snap = self.live.snapshot_at(now);
        snap.color_balance = self.safety.config().color_balance;
        snap.cam = self.camera.read(now);
        let flowing = crate::live::lit_data_flowing(&snap, snap.data_age_ms);
        let lit_for = self.lit_clock.observe(flowing, now);
        let (line, fault, latched) = crate::live::combined_verdict(&snap, snap.data_age_ms, lit_for);
        snap.verdict = line;
        snap.fault = fault;
        snap.latched = latched;
        snap.relatch_risk = self.relatch_risk(&snap, now);
        // The hardware lock is about the real cube: the simulator stays usable (same rule as the runner, T68).
        snap.paused = self.paused_reason();
        snap
    }

    /// The lock folder in use: `pause_dir`, else resolved now.
    pub fn lock_dir(&self) -> PathBuf {
        let dir = self.pause_dir.lock().unwrap().clone();
        dir.unwrap_or_else(|| crate::pause::resolve_dir(None))
    }

    /// Every hardware lock in force when USB output is on (the simulator is
    /// never locked): the local `PAUSE.json` (missing or unreadable locks) and
    /// the last `origin/main` verdict.
    fn pause_sources(&self) -> Vec<crate::pause::LockSource> {
        if !self.allow_usb {
            return Vec::new();
        }
        let mut out = crate::pause::local_sources(&self.lock_dir());
        if let Some(o) = self.origin_lock.lock().unwrap().source() {
            out.push(o);
        }
        out
    }

    /// The hardware-lock line when USB output is on (the simulator is never locked).
    pub fn paused_reason(&self) -> Option<String> {
        self.pause_sources().first().map(crate::pause::describe)
    }

    /// T143/T195 (D1): a hardware lock that appears while the cube is ARMED or
    /// LASER ON blacks it out. Called from the feeder; with `--allow-usb` only
    /// (same rule as `paused_reason`), only while output is ARMED or LASER ON,
    /// and at most once per `PAUSE_POLL`, so a DISARMED engine and the frame
    /// path read no files.
    ///
    /// The blackout is the normal hard one (`blackout_by`: SET_OUTPUT(0), the
    /// T133 multi-DAC hard cut), logged as `Blackout: hardware locked (<source>)`.
    /// The USB session stays connected. Once dark it stays dark: ARM and LASER
    /// ON are refused while locked, so later polls find nothing live and do
    /// nothing. Never arms, never raises brightness. Returns true if it blacked out.
    pub fn check_pause_blackout(&self) -> bool {
        let live = |s: OutputState| matches!(s, OutputState::Armed | OutputState::LaserOn);
        if !self.allow_usb || !live(self.safety.output_state()) {
            return false;
        }
        {
            let mut polled = self.pause_polled_at.lock().unwrap();
            if polled.is_some_and(|at| at.elapsed() < PAUSE_POLL) {
                return false;
            }
            *polled = Some(Instant::now());
        }
        let sources = self.pause_sources();
        // Re-check after the file read: an operator blackout may have landed.
        if sources.is_empty() || !live(self.safety.output_state()) {
            return false;
        }
        // Source names only, never the reason text.
        let mut names: Vec<&str> = sources.iter().map(crate::pause::LockSource::name).collect();
        names.dedup();
        let reason = format!("hardware locked ({})", names.join(", "));
        log::warn!("{reason} while output is live: auto-blackout");
        self.blackout_by(EventSource::Engine, Some(&reason));
        true
    }

    /// Server-side lock guard: refuse anything that would arm or light a
    /// locked cube, whoever calls the API. Logged once per refusal.
    pub fn refuse_if_paused(&self, action: &str) -> Result<(), String> {
        match self.paused_reason() {
            Some(reason) => {
                let msg = format!("{action} refused: {reason}");
                self.log_event(EventSource::Ui, "state", msg.clone());
                Err(msg)
            }
            None => Ok(()),
        }
    }

    /// The relatch note, until a fresh camera frame taken after the last hard
    /// blackout shows light.
    fn relatch_risk(&self, snap: &LiveTelemetry, now: u64) -> Option<String> {
        let off_at = self.last_hard_off_ms.load(Ordering::SeqCst);
        if off_at == 0 {
            return None;
        }
        let lit_since = snap.cam.as_ref().is_some_and(|c| {
            !c.stale
                && c.verdict.starts_with("LIGHT")
                && now.saturating_sub((c.age_s * 1000.0) as u64) > off_at
        });
        if lit_since {
            // Cleared for good until the next hard blackout.
            let _ = self.last_hard_off_ms.compare_exchange(off_at, 0, Ordering::SeqCst, Ordering::SeqCst);
            return None;
        }
        Some(crate::live::RELATCH_NOTE.to_string())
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
    /// Recompile a loaded G-code file when the field, spectrum, or scan rate
    /// changed. A running job keeps the points it started with.
    fn refresh_gcode(&self) {
        let cfg = self.safety.config();
        let pending = {
            let inner = self.inner.lock().unwrap();
            if inner.burn.has_job() {
                return;
            }
            let Some(g) = &inner.gcode else { return };
            let blue = inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm;
            if !gcode_stale(g, inner.pps, blue, &cfg) {
                return;
            }
            Some((g.generation, upload_from(g)))
        };
        let Some((generation, up)) = pending else { return };
        let program = {
            let inner = self.inner.lock().unwrap();
            compile_program(&up, &self.safety, &inner, generation)
        };
        let mut inner = self.inner.lock().unwrap();
        if inner.burn.has_job() {
            return;
        }
        if inner.gcode.as_ref().is_some_and(|g| g.generation == generation) {
            inner.gcode = Some(program);
        }
    }

    fn burn_job(&self) -> Arc<Vec<LaserPoint>> {
        self.refresh_gcode();
        let (key, polylines, speed) = {
            let inner = self.inner.lock().unwrap();
            if let Some(g) = &inner.gcode {
                return g.result.points.clone();
            }
            let key = BurnJobKey {
                svg_generation: inner.svg_generation,
                speed_bits: inner.burn.config.speed_units_per_sec.to_bits(),
                pps: burn_pps(inner.burn.config.speed_units_per_sec, inner.pps),
                blue_only: inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm,
                hatch_spacing_bits: inner.burn.config.hatch_spacing.to_bits(),
                hatch_angle_bits: inner.burn.config.hatch_angle_deg.to_bits(),
            };
            if let Some((k, job)) = &inner.burn_job {
                if *k == key {
                    return job.clone();
                }
            }
            let cfg = &inner.burn.config;
            (
                key,
                burn_paths(&inner.burn_polylines, cfg.hatch_spacing, cfg.hatch_angle_deg),
                cfg.speed_units_per_sec,
            )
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

    pub fn current_raw_frame(&self) -> (Vec<LaserPoint>, u32) {
        /// Where a cue's points come from.
        enum Content {
            Pattern(PatternKind, f32),
            Media(Arc<Clip>, f32),
        }
        type CueFrame = (Content, Vec<EffectUnit>);
        enum Src {
            /// Incoming cue, scene modulation, effect clock (s), optional
            /// outgoing cue with its fade progress.
            Show(CueFrame, SceneModulation, f64, Option<(CueFrame, f32)>),
            Framing(Vec<Polyline>, f32),
            BurnJob,
            Blank,
        }
        // Copy what the frame needs under the lock, then build it unlocked.
        let (src, pps) = {
            let mut inner = self.inner.lock().unwrap();
            let now = Instant::now();
            let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
            // T131: effect layers run on the engine clock, so an outgoing and
            // incoming cue stay in step through a crossfade.
            let fx_t = inner.start_time.elapsed().as_secs_f64();
            let effects = inner.active_effects();
            let fade_pair = match &inner.crossfade {
                Some(cf) => match cf.alpha_at(now) {
                    Some(alpha) => Some((cf.from_pattern, cf.from_media.clone(), cf.from_effects.clone(), alpha)),
                    None => {
                        inner.crossfade = None;
                        None
                    }
                },
                None => None,
            };
            let src = match inner.op_mode {
                OperatorMode::Show => {
                    let now_ms = crate::live::now_ms();
                    let mod_src = self.modulation.lock().unwrap();
                    let shaped = modulated_phase(mod_src.as_ref(), phase, now_ms);
                    let content = |kind: PatternKind, media: Option<(Arc<Clip>, Instant)>| match media {
                        Some((clip, at)) => Content::Media(clip, now.saturating_duration_since(at).as_secs_f32()),
                        None => Content::Pattern(kind, shaped),
                    };
                    let on_air = inner.on_air_media().map(|m| (m.clip.clone(), m.started_at));
                    Src::Show(
                        (content(inner.pattern, on_air), effects),
                        mod_src.scene(now_ms),
                        fx_t,
                        fade_pair.map(|(kind, media, from_fx, alpha)| ((content(kind, media), from_fx), alpha)),
                    )
                }
                OperatorMode::Burn => match inner.burn.status {
                    BurnStatus::FramingPreview => {
                        Src::Framing(inner.framing_paths(), inner.burn.config.framing_power_cap)
                    }
                    BurnStatus::Running => Src::BurnJob,
                    // T100: a paused job is blank, except its low-power re-frame.
                    BurnStatus::Paused if inner.burn.reframing => {
                        Src::Framing(inner.framing_paths(), inner.burn.config.framing_power_cap)
                    }
                    _ => Src::Blank,
                },
            };
            // The dwell guard becomes the Burn stall guard only while this
            // frame is a running burn job; everything else keeps the Show limit.
            let motion = matches!(src, Src::BurnJob).then(|| inner.burn_vector_speed());
            self.safety.set_burn_motion(motion);
            (src, inner.output_pps())
        };
        // Per cue: generate, T131 effect layers, T113 scene geometry. Then the
        // T125 crossfade blend; the SafetyFilter runs on the result later.
        // Media plays as authored: scene geometry shapes the built-in patterns.
        let cue_frame = |(content, effects): CueFrame, sm: SceneModulation, fx_t: f64| match content {
            // A calibration comb (T175) stays still and at framing level.
            Content::Pattern(kind, phase) if kind.is_shift_comb() => {
                let mut pts = generate_pattern(kind, phase);
                crate::patterns::cap_to_framing_level(&mut pts, self.safety.brightness_cap());
                pts
            }
            Content::Pattern(kind, phase) => {
                let mut pts = apply_effects(generate_pattern(kind, phase), &effects, fx_t);
                apply_scene_geometry(&mut pts, sm);
                pts
            }
            Content::Media(clip, secs) => apply_effects(clip.frame_at(secs), &effects, fx_t),
        };
        // T186: a calibration comb and an ILDA clip play as drawn, also while
        // they fade. Forge never gets here.
        let may_optimize = |(content, _): &CueFrame| match content {
            Content::Pattern(kind, _) => !kind.is_shift_comb(),
            Content::Media(clip, _) => !clip.ilda,
        };
        let mut too_dense = false;
        let pts = match src {
            Src::Show(cue, sm, fx_t, fade) => {
                let optimize = self.safety.path_optimizer()
                    && may_optimize(&cue)
                    && fade.as_ref().is_none_or(|(from, _)| may_optimize(from));
                let incoming = cue_frame(cue, sm, fx_t);
                let pts = if let Some((from, alpha)) = fade {
                    let outgoing = cue_frame(from, sm, fx_t);
                    crate::crossfade::blend_frames(&outgoing, &incoming, alpha)
                } else {
                    incoming
                };
                if optimize {
                    let o = crate::path_optimizer::optimize(pts, pps);
                    too_dense = o.too_dense;
                    o.points
                } else {
                    pts
                }
            }
            Src::Framing(polylines, cap) => compute_bounds(&polylines)
                .map(|b| build_framing_preview(b, cap, self.safety.brightness_cap()))
                .unwrap_or_else(|| vec![LaserPoint::blanked(0.0, 0.0)]),
            Src::BurnJob => self.burn_job().as_ref().clone(),
            Src::Blank => vec![LaserPoint::blanked(0.0, 0.0)],
        };
        self.path_too_dense.store(too_dense, Ordering::Relaxed);
        (pts, pps)
    }

    /// Keep a copy of the frame the output path is sending, for the Live view.
    pub fn record_output(&self, sent: &[LaserPoint], pps: u32, content_len: usize, laser_on: bool) {
        let stride = sent.len().div_ceil(MAX_PREVIEW_POINTS).max(1);
        let points: Vec<LaserPoint> = sent.iter().step_by(stride).copied().collect();
        *self.last_output.lock().unwrap() = Some(RecordedOutput {
            at: Instant::now(),
            pps,
            content_len,
            laser_on,
            points,
        });
    }

    /// The frame the output path last sent, if it is recent.
    pub fn recent_output(&self) -> Option<RecordedOutput> {
        self.last_output
            .lock()
            .unwrap()
            .as_ref()
            .filter(|r| r.at.elapsed() <= OUTPUT_VIEW_STALE)
            .cloned()
    }

    /// True while Blind mode is on.
    pub fn blind_on(&self) -> bool {
        self.inner.lock().unwrap().blind.is_some()
    }

    /// Enter Blind: copy the live show content into a staging area. The live
    /// show and the output state are not touched.
    pub fn blind_enter_by(&self, source: EventSource) {
        let entered = {
            let mut inner = self.inner.lock().unwrap();
            if inner.blind.is_some() {
                false
            } else {
                let stage = BlindStage::new(
                    inner.cues.clone(),
                    inner.active_cue,
                    inner.pattern,
                    inner.pps,
                    inner.media_cache.clone(),
                    inner.burn.config.clone(),
                    inner.burn_polylines.clone(),
                );
                inner.blind = Some(stage);
                true
            }
        };
        if entered {
            self.log_event(
                source,
                "blind",
                format!(
                    "Blind on: edits are staged, live output unchanged ({})",
                    state_label(self.safety.output_state())
                ),
            );
        }
    }

    /// Run one staged edit. `Err` when Blind is off or the edit is refused.
    fn blind_edit<T>(&self, f: impl FnOnce(&mut BlindStage) -> Result<T, String>) -> Result<T, String> {
        let mut inner = self.inner.lock().unwrap();
        let stage = inner.blind.as_mut().ok_or_else(|| "Blind is off".to_string())?;
        f(stage)
    }

    /// Leave Blind and drop every staged edit. The output state is unchanged.
    pub fn blind_discard_by(&self, source: EventSource) {
        let dropped = self.inner.lock().unwrap().blind.take();
        if let Some(stage) = dropped {
            self.log_event(
                source,
                "blind",
                format!(
                    "Blind off: {} staged edit{} discarded · output stays {}",
                    stage.edits,
                    if stage.edits == 1 { "" } else { "s" },
                    state_label(self.safety.output_state())
                ),
            );
        }
    }

    /// Leave Blind and merge the staged edits onto the live show.
    ///
    /// Cue pads Blind edited are copied onto those live pads. The active cue,
    /// pattern and scan rate are written only when Blind changed them and the
    /// live value is still the snapshot from enter. If OSC, MIDI, DMX,
    /// timecode or audio moved the live cue, that cue stays and the log says
    /// so: Apply never puts the enter-time cue back over a live show that has
    /// moved on. Never arms: the output state is not touched, so a DISARMED
    /// or ARMED cube stays dark and LASER ON still needs the two-step arm.
    /// New Forge artwork stops a job in progress, as a live artwork change does.
    pub fn blind_apply_by(&self, source: EventSource) {
        let mut burn_notes: Vec<String> = Vec::new();
        let mut kept_notes: Vec<String> = Vec::new();
        let media_settings;
        let applied = {
            let mut inner = self.inner.lock().unwrap();
            let Some(stage) = inner.blind.take() else {
                return;
            };
            let look = stage.staged_look_for_live(inner.active_cue, inner.pattern);
            let look_blocked = stage.live_look_blocked_staged(inner.active_cue, inner.pattern);
            let pps_write = stage.staged_pps_for_live(inner.pps);
            let pps_blocked = stage.live_pps_blocked_staged(inner.pps);
            let kept_cue = inner.active_cue;
            let kept_pps = inner.pps;
            let fx_t = inner.start_time.elapsed().as_secs_f64();
            kept_notes.extend(stage.merge_edited_cues(&mut inner.cues, fx_t));
            if look_blocked {
                kept_notes.push(format!(
                    "Live cue {kept_cue} kept: it moved while Blind was on (staged cue {} not applied)",
                    stage.active_cue
                ));
            }
            if pps_blocked {
                kept_notes.push(format!(
                    "Live scan rate {kept_pps} pps kept: it changed while Blind was on (staged {} pps not applied)",
                    stage.pps
                ));
            }
            inner.media_cache.extend(stage.media.clone());
            // Only a look Blind edited, and that the live show has not since
            // replaced, may cut the live cue. An in-progress external fade stays.
            if let Some((active_cue, pattern)) = look {
                let pad = inner.cues.iter().find(|c| c.id == active_cue).cloned();
                let next = pad.as_ref().and_then(|c| inner.pad_media(c)).map(|m| m.media.id);
                let on_air = inner.on_air_media().map(|m| m.media.id.clone());
                let same_media = next.is_some() && next == on_air && inner.active_cue == active_cue;
                if !same_media || inner.pattern != pattern {
                    inner.fire_pad(active_cue);
                    if inner.pattern != pattern {
                        // Blind set a pattern directly, over the pad's own.
                        inner.pattern = pattern;
                        inner.playing = None;
                    }
                }
                inner.crossfade = None;
            }
            media_settings = stage.media_settings;
            inner.prune_media();
            if stage.burn_config_staged {
                inner.burn.config = stage.burn_config;
            }
            if stage.svg_staged {
                inner.burn_polylines = stage.burn_polylines;
                inner.svg_generation += 1;
                inner.burn.invalidate_framing();
                if inner.burn.has_job() {
                    inner.burn.reset_idle();
                    burn_notes.push("SVG changed: burn job stopped".to_string());
                }
            }
            if let Some(pps) = pps_write {
                inner.pps = self.usb.lock().unwrap().set_pps(pps);
            }
            stage.edits
        };
        for (id, (fps, playback)) in media_settings {
            if let Err(e) = self.change_media_settings(source, &id, Some(fps), Some(playback)) {
                kept_notes.push(format!("clip settings not saved: {e}"));
            }
        }
        let detail = if kept_notes.is_empty() {
            " now live".to_string()
        } else {
            format!(" · {}", kept_notes.join(" · "))
        };
        self.log_event(
            source,
            "blind",
            format!(
                "Blind applied: {applied} staged edit{}{detail} · output stays {}",
                if applied == 1 { "" } else { "s" },
                state_label(self.safety.output_state())
            ),
        );
        for n in burn_notes {
            self.inner.lock().unwrap().last_event = Some(n.clone());
            self.log_event(source, "burn", n);
        }
    }

    /// Blind: move the pattern and scan rate out of a config update into the
    /// staging area. The safety part of the update is left to act live.
    fn stage_config_by(&self, source: EventSource, update: &mut ConfigUpdate) {
        let (pattern, pps) = (update.pattern, update.pps);
        let changed = self
            .blind_edit(|b| {
                let mut changed = Vec::new();
                if let Some(p) = pattern.filter(|&p| p != b.pattern) {
                    b.set_pattern(p);
                    changed.push(format!("pattern {p:?}"));
                }
                if let Some(pps) = pps.filter(|&n| n != b.pps) {
                    b.set_pps(pps);
                    changed.push(format!("{pps} pps"));
                }
                Ok(changed)
            });
        let Ok(changed) = changed else { return };
        update.pattern = None;
        update.pps = None;
        if !changed.is_empty() {
            self.log_event(source, "blind", format!("Blind: {} staged (not live)", changed.join(", ")));
        }
    }

    /// Blind: move Forge artwork and settings out of a burn update into the
    /// staging area, and refuse the actions that would light a job.
    fn stage_burn_by(&self, source: EventSource, req: &mut BurnUpdate) {
        if !self.blind_on() {
            return;
        }
        let mut notes = Vec::new();
        if let Some(cfg) = req.config.take() {
            let _ = self.blind_edit(|b| {
                b.set_burn_config(cfg);
                Ok(())
            });
            notes.push("Blind: Forge settings staged (not live)".to_string());
        }
        if let Some(svg) = req.svg.take() {
            match self.blind_edit(|b| b.set_svg(&svg)) {
                Ok((n, warnings)) => {
                    notes.push(format!("Blind: SVG staged, {n} paths (not live)"));
                    // T197: Blind keeps the same import warnings Forge logs.
                    for w in warnings {
                        notes.push(format!("Blind: SVG warning: {w}"));
                    }
                }
                Err(e) => notes.push(format!("Blind: SVG rejected: {e}")),
            }
        }
        if req.gcode.is_some() {
            req.gcode = None;
            notes.push("Blind: G-code load refused. Apply or Discard Blind first".into());
        }
        if let Some(act) = req.action.as_deref() {
            if matches!(act, "framing" | "start" | "reframe" | "resume") {
                notes.push(format!("Blind: {act} refused. Apply or Discard Blind first"));
                req.action = None;
            }
        }
        for n in notes {
            self.log_event(source, "blind", n);
        }
    }

    /// The Blind preview: the staged look, never output.
    fn blind_preview_frame(&self) -> Option<Vec<LaserPoint>> {
        let inner = self.inner.lock().unwrap();
        let stage = inner.blind.as_ref()?;
        let phase = (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0;
        let fx_t = inner.start_time.elapsed().as_secs_f64();
        Some(stage.preview_frame(
            inner.op_mode == OperatorMode::Burn,
            phase,
            fx_t,
        ))
    }

    /// What the next LASER ON would draw, for the preview while nothing is lit:
    /// the cue on deck, or in Forge the loaded path. Display only. It runs
    /// through its own copy of the output filter at full dimmer, so geometry,
    /// zones and masks show as they will land, and it reads but never changes
    /// the output state, the feeder's frame or the telemetry. `None` while
    /// LASER ON, and in Blind, which has a preview of its own.
    fn next_preview_frame(&self) -> Option<Vec<LaserPoint>> {
        if self.safety.is_laser_on() {
            return None;
        }
        enum Look {
            Pattern(PatternKind, f32),
            Media(Arc<Clip>, f32),
            Gcode(Arc<Vec<LaserPoint>>),
            Paths(Vec<Polyline>, BurnConfig),
        }
        // Copy what the drawing needs under the lock and draw unlocked: this
        // runs on every state read and must not hold up the output path.
        let (look, effects, fx_t, pps) = {
            let inner = self.inner.lock().unwrap();
            if inner.blind.is_some() {
                return None;
            }
            let look = match inner.op_mode {
                OperatorMode::Show => match inner.on_air_media() {
                    Some(m) => Look::Media(m.clip.clone(), m.started_at.elapsed().as_secs_f32()),
                    None => Look::Pattern(inner.pattern, (inner.start_time.elapsed().as_secs_f32() * 0.25) % 1.0),
                },
                OperatorMode::Burn => match inner.gcode.as_ref().filter(|g| g.result.preflight.runnable) {
                    Some(g) => Look::Gcode(g.result.points.clone()),
                    None => Look::Paths(inner.burn_polylines.clone(), inner.burn.config.clone()),
                },
            };
            (look, inner.active_effects(), inner.start_time.elapsed().as_secs_f64(), inner.output_pps())
        };
        let mut pts = match look {
            Look::Media(clip, secs) => apply_effects(clip.frame_at(secs), &effects, fx_t),
            Look::Pattern(kind, phase) if kind.is_shift_comb() => generate_pattern(kind, phase),
            Look::Pattern(kind, phase) => {
                let now_ms = crate::live::now_ms();
                let (shaped, scene) = {
                    let mod_src = self.modulation.lock().unwrap();
                    (modulated_phase(mod_src.as_ref(), phase, now_ms), mod_src.scene(now_ms))
                };
                let mut pts = apply_effects(generate_pattern(kind, shaped), &effects, fx_t);
                apply_scene_geometry(&mut pts, scene);
                pts
            }
            // A long job is thinned to what a drawing needs.
            Look::Gcode(points) => crate::media::down_sample(&points, 2_000),
            Look::Paths(polylines, cfg) => crate::blind::forge_preview(&polylines, &cfg),
        };
        let copy = SharedSafety::new(SafetyConfig {
            brightness_cap: 1.0,
            // A drawing has no dwell time: the guard would cut corners out of it.
            dwell_guard_enabled: false,
            ..self.safety.config()
        });
        copy.set_output_state(OutputState::LaserOn); // this copy drives nothing
        SafetyFilter::new(copy).apply(&mut pts, pps);
        Some(pts)
    }

    /// Advance the burn controller by the wall time since the last tick.
    pub fn tick_burn(&self) {
        let (running, pps) = {
            let inner = self.inner.lock().unwrap();
            (inner.burn.status == BurnStatus::Running, inner.output_pps())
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

        // 1b. T143/T195: a hardware lock appearing while ARMED or LASER ON
        // blacks out (USB only; PAUSE.json read at most once per PAUSE_POLL).
        self.check_pause_blackout();

        // 2. USB disconnect -> blackout.
        let disconnect_reason = self.usb.lock().unwrap().take_disconnect_reason();
        if let Some(reason) = disconnect_reason {
            self.usb.lock().unwrap().disconnect();
            self.blackout_by(EventSource::Engine, Some(&reason));
            if self.usb_auto_reconnect.load(Ordering::SeqCst) && self.allow_usb {
                let msg = {
                    let mut policy = self.reconnect.lock().unwrap();
                    if policy.on_fault(crate::live::now_ms()) {
                        format!("USB auto-reconnect in {} ms (stays DISARMED)", policy.delay_ms())
                    } else {
                        format!(
                            "USB dropped {} times in {} min: auto-reconnect stopped, click Connect",
                            crate::reconnect::FLAP_MAX_RECONNECTS + 1,
                            crate::reconnect::FLAP_WINDOW_MS / 60_000
                        )
                    }
                };
                self.log_event(EventSource::Engine, "usb", msg);
            }
        }

        // 2b. T47 auto-reconnect (on by default): retry with backoff, never arm.
        self.try_auto_reconnect();

        // 3. Burn framing / pass / cooldown progression.
        self.tick_burn();

        // 4. Burn job watchdog.
        let burn_expired = self.inner.lock().unwrap().burn.check_watchdog_expired();
        if burn_expired {
            self.blackout_by(EventSource::Watchdog, Some("Burn job watchdog expired — auto-blackout"));
        }

        // 4b. T113 audio-to-scene beat cue advance (Show mode only; never arms).
        if self.modulation.lock().unwrap().take_cue_advance() {
            let next_id = {
                let inner = self.inner.lock().unwrap();
                if inner.op_mode == OperatorMode::Show {
                    let show_cues: Vec<usize> = inner
                        .cues
                        .iter()
                        .filter(|c| !matches!(c.pattern, PatternKind::Blank | PatternKind::Clip))
                        .map(|c| c.id)
                        .collect();
                    show_cues
                        .iter()
                        .position(|&id| id == inner.active_cue)
                        .map(|idx| show_cues[(idx + 1) % show_cues.len()])
                        .or_else(|| show_cues.first().copied())
                } else {
                    None
                }
            };
            if let Some(id) = next_id {
                self.advance_audio_cue_at(id, crate::live::now_ms());
            }
        }

        // 4c. T122 timecode loss check (holds current cue and logs once).
        crate::timecode::drive(self, false, |tc, now| tc.tick(now as u64));

        // 4d. Show timeline transport (never arms; pauses itself on blackout).
        self.tick_timeline();

        // 5. Output.
        let has_multi_dac = self.multi_dac.lock().unwrap().is_some();
        if has_multi_dac {
            // T123: When --multi-dac is on, the USB cube itself sits inside DacRouter,
            // so all DACs share one unified output path.
            let t0 = Instant::now();
            let (pts, pps) = self.current_raw_frame();
            self.record_frame_build(t0.elapsed());
            let content_len = pts.len();
            let on = self.safety.is_laser_on();
            let frame = if on { pts } else { Vec::new() };
            self.record_output(&frame, pps, content_len, on);
            if let Some(router) = self.multi_dac.lock().unwrap().as_ref() {
                router.set_pps_all(pps);
                router.send_frame_all(Arc::new(frame));
            }
        } else if self.allow_usb {
            // Single-DAC path: completely untouched when --multi-dac is off.
            let t0 = Instant::now();
            let (pts, pps) = self.current_raw_frame();
            self.record_frame_build(t0.elapsed());
            self.apply_output_pps(pps);
            let content_len = pts.len();
            let usb = self.usb.lock().unwrap();
            let on = self.safety.is_laser_on();
            if usb.status().connected {
                let frame = if on { pts } else { Vec::new() };
                self.record_output(&frame, pps, content_len, on);
                usb.send_frame(frame);
            } else {
                // Nothing reaches a disconnected cube: the view stays dark.
                self.record_output(&[], pps, content_len, on);
            }
        } else {
            // Simulator: no DAC, but the Live view still shows what a DAC
            // would be sent, built by the same steps as the USB path.
            let t0 = Instant::now();
            let (pts, pps) = self.current_raw_frame();
            self.record_frame_build(t0.elapsed());
            let content_len = pts.len();
            let on = self.safety.is_laser_on();
            let frame = if on { pts } else { Vec::new() };
            self.record_output(&frame, pps, content_len, on);
        }

        // 6. T165: heartbeat to the `serve --supervised` parent, last, so it
        // proves a whole pass ran (watchdog check through output).
        self.offer_supervisor_beat();
    }

    /// T22: while a Burn job runs, keep the single USB DAC at the Burn rate
    /// this frame was built for; when it stops, put the Show rate back. Show
    /// output never goes through here, so its rate handling is unchanged.
    fn apply_output_pps(&self, pps: u32) {
        let (show_pps, was_applied) = {
            let inner = self.inner.lock().unwrap();
            (inner.pps, inner.burn_rate_applied)
        };
        let want = if pps != show_pps {
            Some(pps)
        } else if was_applied {
            Some(show_pps)
        } else {
            None
        };
        let Some(want) = want else { return };
        let mut usb = self.usb.lock().unwrap();
        let Some(cur) = usb.requested_pps() else {
            drop(usb);
            // Not connected: a reconnect starts at the Show rate.
            self.inner.lock().unwrap().burn_rate_applied = false;
            return;
        };
        if cur != want {
            usb.set_pps(want);
        }
        drop(usb);
        self.inner.lock().unwrap().burn_rate_applied = want != show_pps;
    }

    /// T165: offer one heartbeat to the supervisor (rate-limited to one per
    /// 100 ms, never blocks). Nothing unless this is a supervised child. No
    /// beat while the dedicated watchdog thread is stale.
    fn offer_supervisor_beat(&self) {
        let Some(link) = self.supervisor_beat.get() else {
            return;
        };
        let now = self.now_ms();
        let watchdog_age = now.saturating_sub(self.watchdog_pass_ms.load(Ordering::Relaxed));
        if watchdog_age > crate::supervisor::WATCHDOG_THREAD_FRESH.as_millis() as u64 {
            return;
        }
        link.offer(now, crate::supervisor::BeatState::from_output(self.safety.output_state()));
    }

    /// T165: the dedicated watchdog thread ran a pass.
    fn note_watchdog_pass(&self) {
        self.watchdog_pass_ms.store(self.now_ms(), Ordering::Relaxed);
    }

    /// T165: the supervisor that started this server is gone (its pipe closed
    /// or a heartbeat write failed). Run the normal hard blackout and release
    /// USB; the caller then exits, so nothing keeps running unsupervised.
    pub fn supervisor_link_lost(&self, why: &str) {
        log::error!("Supervisor link lost ({why}): hard blackout, then exit. Restart with `serve --supervised`");
        self.blackout_by(
            EventSource::Watchdog,
            Some(&format!("Supervisor link lost ({why}); server exits")),
        );
        if let Ok(mut usb) = self.usb.lock() {
            usb.disconnect();
        }
    }
}

impl AppState {
    /// One reconnect attempt if one is due. The connector is the normal connect
    /// path: it disarms, sends SET_OUTPUT(0) and checks the 0x81 read-back, and
    /// never sends SET_OUTPUT(1). Output stays DISARMED whatever happens.
    fn try_auto_reconnect(&self) {
        if !self.usb_auto_reconnect.load(Ordering::SeqCst) || !self.allow_usb {
            return;
        }
        let now = crate::live::now_ms();
        if !self.reconnect.lock().unwrap().due(now) {
            return;
        }
        let pps = self.inner.lock().unwrap().pps;
        // `None`: the cube is already back (reconnected by another path, such
        // as a direct `connect` that did not cancel this timer). The fault's
        // blackout already happened and the cube only relights by an explicit
        // ARM -> LASER ON, so there is nothing to retry and nothing to disarm:
        // disarming here would black out a show the operator re-armed after
        // that reconnect. Checked under the USB lock, so no connect can land
        // between the check and the attempt.
        let result = {
            let connector = self.usb_connector.lock().unwrap();
            let mut usb = self.usb.lock().unwrap();
            if usb.status().connected {
                None
            } else {
                self.safety.disarm();
                let r = connector(&mut usb, pps);
                self.safety.disarm();
                Some(r)
            }
        };
        let Some(result) = result else {
            self.reconnect.lock().unwrap().settle();
            self.log_event(
                EventSource::Engine,
                "usb",
                "USB already reconnected: auto-reconnect not needed (output unchanged)",
            );
            return;
        };
        let mut policy = self.reconnect.lock().unwrap();
        policy.on_result(result.is_ok(), now);
        let msg = match &result {
            Ok(()) => "USB auto-reconnected · DISARMED (ARM and LASER ON to resume)".to_string(),
            Err(e) => format!("USB auto-reconnect failed: {e} · next try in {} ms", policy.delay_ms()),
        };
        drop(policy);
        self.log_event(EventSource::Engine, "usb", msg);
    }

    /// Record one frame build time for `/api/state` (T45).
    pub fn record_frame_build(&self, took: Duration) {
        let us = took.as_micros().min(u64::MAX as u128) as u64;
        self.frame_build_us_last.store(us, Ordering::Relaxed);
        self.frame_build_us_max.fetch_max(us, Ordering::Relaxed);
    }
}

/// T195: re-check `origin/main:PAUSE.json` in the background (fetch with a
/// time limit, then `git show`), so a lock pushed from another machine reaches
/// a running server. Starts `Pending` (locked) until the first check lands.
/// Logs each change of verdict once. Never touches the frame path.
pub fn spawn_origin_lock_watcher(state: Arc<AppState>, root: PathBuf) -> std::thread::JoinHandle<()> {
    *state.origin_lock.lock().unwrap() = crate::pause::OriginLock::Pending;
    std::thread::spawn(move || {
        let mut last_label = String::new();
        loop {
            let (verdict, note) = crate::pause::check_origin(&root, true);
            let label = match &verdict {
                crate::pause::OriginLock::Locked(src) => crate::pause::describe(src),
                crate::pause::OriginLock::Unknown(e) => format!("origin/main lock unknown ({e}); not locking"),
                crate::pause::OriginLock::Clear => "origin/main: unlocked".to_string(),
                other => format!("{other:?}"),
            };
            if let Some(n) = note {
                log::debug!("{n}");
            }
            *state.origin_lock.lock().unwrap() = verdict;
            if label != last_label {
                state.log_event(EventSource::Engine, "lock", label.clone());
                last_label = label;
            }
            std::thread::sleep(ORIGIN_LOCK_POLL);
        }
    })
}

/// Background 60 Hz frame feeder + burn watchdog thread.
pub fn spawn_feeder(state: Arc<AppState>) -> std::thread::JoinHandle<()> {
    spawn_feeder_with_hang(state, None)
}

/// The feeder, with the T165 test hook: with `hang_after`, the loop stops for
/// good after that long, as a deadlocked safety loop would (the process and
/// every other thread keep running). Simulator only; `run_server` refuses it
/// with `--allow-usb`.
fn spawn_feeder_with_hang(
    state: Arc<AppState>,
    hang_after: Option<Duration>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let started = Instant::now();
        loop {
            std::thread::sleep(FEEDER_TICK);
            if hang_after.is_some_and(|after| started.elapsed() >= after) {
                log::warn!("TEST HOOK: the safety loop (feeder) hangs now");
                loop {
                    std::thread::park();
                }
            }
            state.feeder_tick();
        }
    })
}

/// Process-wide: the first shutdown path (Ctrl+C or a lost supervisor) wins,
/// so two threads never race through blackout and `exit`.
static SHUTDOWN_STARTED: AtomicBool = AtomicBool::new(false);

/// T165: wire a supervised child to its parent. The feeder's beats go out on
/// stdout through a writer thread; a second thread blocks on stdin, which the
/// parent never writes. EOF there, or a failed write, means the parent is
/// gone: hard blackout, USB released, exit `EXIT_SUPERVISOR_LOST`.
pub fn start_supervisor_link(state: &Arc<AppState>) {
    let (beats, rx) = crate::supervisor::beat_channel();
    if state.supervisor_beat.set(beats).is_err() {
        return;
    }
    let lost = |state: Arc<AppState>, why: String| {
        if SHUTDOWN_STARTED.swap(true, Ordering::SeqCst) {
            // Another shutdown path is already blacking out and exiting.
            loop {
                std::thread::park();
            }
        }
        state.supervisor_link_lost(&why);
        std::process::exit(crate::supervisor::EXIT_SUPERVISOR_LOST);
    };
    let s = state.clone();
    std::thread::spawn(move || {
        let why = crate::supervisor::pump_beats(rx, &mut std::io::stdout());
        lost(s, why);
    });
    let s = state.clone();
    std::thread::spawn(move || {
        let why = crate::supervisor::watch_parent(&mut std::io::stdin());
        lost(s, why);
    });
    log::info!("Supervised: heartbeat to the supervisor every {} ms on stdout", crate::supervisor::HEARTBEAT_PERIOD.as_millis());
}

/// Dedicated heartbeat watchdog thread. It shares no lock with the feeder
/// before it disarms, so a feeder stalled on `inner` or `usb` (slow frame
/// build, blocked USB write) cannot delay the 1.5 s auto-blackout.
/// True once a heartbeat age (whole ms, as `heartbeat_age` reports it) is past
/// the watchdog timeout. Pure, so the timing budget can be tested exactly.
fn watchdog_expired(age: Duration) -> bool {
    age > WATCHDOG_TIMEOUT
}

pub fn spawn_watchdog(state: Arc<AppState>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || loop {
        std::thread::sleep(WATCHDOG_POLL);
        state.check_heartbeat_watchdog();
        state.note_watchdog_pass();
    })
}

pub const AUDIO_CUE_SUMMARY_INTERVAL_MS: u64 = 10_000;

#[derive(Clone, Debug, Default)]
pub struct AudioCueLogThrottle {
    pub first_logged: bool,
    pub pending_count: u64,
    pub last_summary_ms: u64,
}

#[derive(Clone, Debug, Default)]
pub struct InputsTracker {
    pub dmx_enabled: bool,
    pub dmx_source: Option<String>,
    pub dmx: crate::dmx::DmxSignal,
    pub dmx_error: Option<String>,
    pub dmx_last_loss: Option<String>,
    pub midi_enabled: bool,
    pub midi_connected: bool,
    /// The device was connected and went away.
    pub midi_unplugged: bool,
    pub midi_error: Option<String>,
    pub midi_source: Option<String>,
    pub midi_last_signal_ms: Option<u64>,
    pub midi_last_message: Option<crate::midi::MidiMessage>,
    pub midi_last_loss: Option<String>,
    pub audio_enabled: bool,
    pub audio_source: Option<String>,
    pub audio_last_signal_ms: Option<u64>,
    pub audio_last_loss: Option<String>,
    pub timecode_enabled: bool,
    pub timecode_source: Option<String>,
    pub timecode_last_signal_ms: Option<u64>,
    pub timecode_last_loss: Option<String>,
}

/// An input reads "receiving" for this long after a message.
const INPUT_RECENT_MS: u64 = 2_000;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct OscInputSnapshot {
    pub enabled: bool,
    /// `off`, `listening`, `receiving` or `error`.
    pub status: &'static str,
    pub error: Option<String>,
    pub port: u16,
    pub signal_age_ms: Option<u64>,
    /// Newest first.
    pub messages: Vec<crate::inputs::OscMessage>,
    pub dropped: u64,
    pub sending_to: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct DmxInputSnapshot {
    pub enabled: bool,
    /// `off`, `waiting`, `receiving`, `two_senders`, `lost` or `error`.
    pub status: &'static str,
    pub error: Option<String>,
    pub source: Option<String>,
    /// Time since the last packet, whatever its level.
    pub signal_age_ms: Option<u64>,
    pub gain: f32,
    /// The 16 channels as last received.
    pub channels: Option<[u8; crate::dmx::DMX_FOOTPRINT]>,
    pub sender: Option<String>,
    pub strobe_hz: Option<f32>,
    /// A universe other than ours that is arriving on this port.
    pub other_universe: Option<u16>,
    /// Packets for our universe end before our 16 channels do.
    pub short_packet: bool,
    pub last_loss_event: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MidiLearnSnapshot {
    /// `idle`, `listening` or `captured`.
    pub state: &'static str,
    pub target: Option<MidiTarget>,
    pub remaining_ms: Option<u64>,
    pub captured: Option<MidiMapping>,
    pub also_used_by: Vec<MidiTarget>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct MidiInputSnapshot {
    pub enabled: bool,
    /// `off`, `waiting`, `idle`, `receiving`, `unplugged` or `error`.
    pub status: &'static str,
    pub error: Option<String>,
    pub connected: bool,
    pub source: Option<String>,
    pub signal_age_ms: Option<u64>,
    pub gain: f32,
    pub mapping_count: usize,
    pub mappings: Vec<MidiMapping>,
    pub last_message: Option<crate::midi::MidiMessage>,
    pub last_message_age_ms: Option<u64>,
    /// The level a mapped fader must reach before it takes over.
    pub pickup_at: Option<f32>,
    pub learn: MidiLearnSnapshot,
    pub last_loss_event: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AudioInputSnapshot {
    pub enabled: bool,
    pub source: Option<String>,
    pub signal_age_ms: Option<u64>,
    pub gain: f32,
    pub bpm: Option<f32>,
    pub onsets: u64,
    pub last_loss_event: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TimecodeInputSnapshot {
    pub enabled: bool,
    pub source: Option<String>,
    pub signal_age_ms: Option<u64>,
    pub timecode: Option<String>,
    pub active_cue_id: Option<usize>,
    pub cue_count: usize,
    pub lost: bool,
    pub last_loss_event: Option<String>,
    /// `unlocked`, `locked`, `freewheel`, `hold` or `lost`. Null while off.
    pub lock_state: Option<crate::timecode::TimecodeLockState>,
    /// `24`, `25`, `29.97df` or `30`, once known.
    pub fps: Option<&'static str>,
    pub offset_frames: i32,
    pub next_cue_id: Option<usize>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct InputsSnapshot {
    pub watch: crate::remote::WatchSnapshot,
    pub osc: OscInputSnapshot,
    pub dmx: DmxInputSnapshot,
    pub midi: MidiInputSnapshot,
    pub audio: AudioInputSnapshot,
    pub timecode: TimecodeInputSnapshot,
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
struct FrameBuildTiming {
    last: u64,
    max: u64,
    budget: u64,
}

/// T22: what the Burn speed slider needs to be honest about the engine.
#[derive(Serialize)]
struct BurnSpeedInfo {
    /// Hard floor (units/s); slower requests run at this.
    min: f32,
    /// Below this the speed is allowed but flagged slow.
    warn_below: f32,
    max: f32,
    /// Point rate a job at the current speed streams at.
    job_pps: u32,
    /// Speed the planner will actually run (units/s).
    planned: f32,
    /// True inside the warning band.
    slow: bool,
}

#[derive(Serialize)]
struct StateResponse {
    mode: &'static str,
    op_mode: OperatorMode,
    allow_usb: bool,
    usb: UsbStatusSnapshot,
    live: LiveTelemetry,
    output_state: OutputState,
    /// How long it has been in that state, for the armed reminder (T280).
    output_state_ms: u64,
    armed: bool,
    watchdog_ok: bool,
    /// Time since the last UI heartbeat, so the console can say why the
    /// watchdog reads late instead of a bare "Fault".
    heartbeat_age_ms: u64,
    /// The heartbeat age at which an armed engine blacks out.
    watchdog_limit_ms: u64,
    osc_port: u16,
    osc_listening: bool,
    osc_error: Option<String>,
    osc_feedback: Vec<String>,
    osc_dropped: u64,
    frame_build_us: FrameBuildTiming,
    usb_auto_reconnect: bool,
    usb_reconnect_pending: bool,
    /// T47 flap limit: auto-reconnect stopped until a manual Connect.
    usb_reconnect_flap_tripped: bool,
    /// T64: the green byte the Burn framing outline sends at the current dimmer.
    framing_green_byte: u8,
    /// T22: Burn speed limits and the rate a job at the current speed runs at.
    burn_speed: BurnSpeedInfo,
    events_rev: u64,
    last_event: Option<String>,
    cues: Vec<CuePad>,
    active_cue: usize,
    pattern: PatternKind,
    pps: u32,
    safety: SafetyConfig,
    telemetry: SafetyTelemetrySnapshot,
    burn: BurnSnapshot,
    /// Loaded Forge G-code program, when one is the burn source.
    gcode: Option<GcodeStatus>,
    /// T107 tap-tempo clock (timing only).
    tempo: TempoSnapshot,
    /// T112 unified DMX / MIDI / audio input telemetry block.
    inputs: InputsSnapshot,
    /// T115 audio beat cue advance cadence (`0` = off).
    cue_advance_every_beats: u64,
    /// T120 v2.0 multi-DAC statuses (empty when `--multi-dac` is off).
    multi_dac: Vec<crate::dac_router::DacOutputStatus>,
    /// The item on the Clip Player pad.
    clip: Option<ClipSnapshot>,
    clip_frame: usize,
    /// T200: a Once clip has played its last frame and now sends blank.
    clip_done: bool,
    /// T199: media on air, what waits for the next fire, what is missing.
    media: MediaStatus,
    point_count: usize,
    est_fps: f32,
    /// `est_fps` below [`FLICKER_WARN_HZ`]: the frame visibly flickers (T82).
    flicker_warn: bool,
    /// T186: the path optimizer is on but would make this frame flicker, so it
    /// plays as drawn.
    path_too_dense: bool,
    /// Live view: what the output path sends to the DAC, post-filter. Blank
    /// when DISARMED, ARMED or blacked out.
    preview: Vec<PreviewPoint>,
    /// Blind mode: the staged edits (`None` when Blind is off).
    blind: Option<BlindSnapshot>,
    /// Blind preview: the staged look, never output (empty when Blind is off).
    blind_preview: Vec<PreviewPoint>,
    /// What the next LASER ON would draw, never output. Empty while LASER ON,
    /// in Blind, and when it would draw nothing.
    next_preview: Vec<PreviewPoint>,
    /// Show timeline transport (entries only in `GET /api/timeline`).
    timeline: crate::timeline::TimelineSnapshot,
    /// T282: what the effects do to the look being edited (`None` in Forge).
    effects: Option<EffectsStatus>,
}

/// The effect rack's readout (T282).
#[derive(Serialize)]
struct EffectsStatus {
    cue: usize,
    /// Points in a frame with the effects drawn, and its redraws a second.
    points: usize,
    est_fps: f32,
    flicker: bool,
    /// Places in the cue's stack of mirrors left out for want of points.
    skipped: Vec<usize>,
}

#[derive(Serialize)]
struct MediaStatus {
    playing: Option<PlayingStatus>,
    /// The Pending badge (L29): `Next fire: <next>` on pad `cue`.
    pending: Option<PendingMedia>,
    /// Ids pads point at that this machine does not have.
    missing: Vec<String>,
}

#[derive(Serialize)]
struct PlayingStatus {
    id: String,
    name: String,
    cue: usize,
    frame: usize,
    frames: usize,
    /// A Once item has played its last frame and now sends blank.
    done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PendingMedia {
    cue: usize,
    /// Item name, or `blank`.
    next: String,
    id: Option<String>,
}

/// `m:ss.t` for timeline log lines.
fn fmt_tl_ms(ms: u64) -> String {
    format!("{}:{:02}.{}", ms / 60_000, (ms / 1_000) % 60, (ms % 1_000) / 100)
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutosaveAction {
    Restore,
    Dismiss,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AutosaveRequest {
    action: AutosaveAction,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimelineRequest {
    /// `play` | `pause` | `stop` | `go` | `back` | `seek` | `settings`.
    action: String,
    #[serde(default)]
    position_ms: Option<u64>,
    #[serde(default, rename = "loop")]
    loop_enabled: Option<bool>,
    /// `0` = automatic length.
    #[serde(default)]
    length_ms: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TimelineEntriesUpdate {
    entries: Vec<crate::timecode::TimecodeCueEntry>,
}

#[derive(Serialize)]
struct ConfigResponse {
    safety: SafetyConfig,
    pattern: PatternKind,
    pps: u32,
}

#[derive(Deserialize)]
struct ConfigUpdate {
    pattern: Option<PatternKind>,
    pps: Option<u32>,
    safety: Option<SafetyConfig>,
    cue_advance_every_beats: Option<u64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum BlindAction {
    Enter,
    Apply,
    Discard,
}

/// `POST /api/blind`: `{"action": "enter" | "apply" | "discard"}`.
#[derive(Deserialize)]
struct BlindRequest {
    action: BlindAction,
}

#[derive(Deserialize)]
struct ModeUpdate {
    op_mode: OperatorMode,
}

#[derive(Deserialize)]
struct CueTrigger {
    id: usize,
    #[serde(default)]
    fade_ms: u32,
}

/// `POST /api/cue_effects` (T131): `{"id": 2, "effects": [{"kind": "rotate", "speed": 0.25}]}`.
#[derive(Deserialize)]
struct CueEffectsUpdate {
    id: usize,
    #[serde(default)]
    effects: Vec<EffectUnit>,
    /// Whether the page was in Blind when the edit was made. An edit that
    /// arrives after Blind went on or off is refused, so a staged edit can
    /// never land on the live show.
    #[serde(default)]
    blind: Option<bool>,
}

fn playback_label(p: Playback) -> &'static str {
    match p {
        Playback::Loop => "loop",
        Playback::Once => "once",
        Playback::Hold => "hold",
        Playback::PingPong => "ping-pong",
    }
}

#[derive(Deserialize)]
struct ClipRequest {
    /// "load" (with `files`), "play", "fps", "playback" or "clear".
    action: String,
    #[serde(default)]
    files: Vec<ClipFile>,
    fps: Option<f32>,
    /// T200: loop (default), once, hold or ping_pong; on "load" and "playback".
    playback: Option<Playback>,
    /// T196: content (default) or viewbox; on "load".
    framing: Option<Framing>,
}

/// `POST /api/motion`. The drawing is `file`, or the one of library item `id`.
#[derive(Deserialize, Default)]
pub(crate) struct MotionRequest {
    /// "inspect", "preview", "play", "bake" or "rebake".
    action: String,
    file: Option<ClipFile>,
    id: Option<String>,
    /// Left out: the item's own, or one that only plays the SVG's own motion.
    recipe: Option<MotionRecipe>,
    name: Option<String>,
    t: Option<f64>,
    /// First frame and number of frames for "play".
    #[serde(default)]
    from: usize,
    #[serde(default)]
    count: usize,
    /// Show the frame as the output filter would leave it.
    #[serde(default)]
    filtered: bool,
}

/// `POST /api/media`.
#[derive(Deserialize, Default)]
pub struct MediaRequest {
    /// "import" (with `files`), "rename", "set_fps", "set_playback", "delete",
    /// "load" (onto the Clip Player pad) or "assign" (load, then fire it).
    pub action: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub files: Vec<ClipFile>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub fps: Option<f32>,
    #[serde(default)]
    pub playback: Option<Playback>,
    #[serde(default)]
    pub framing: Option<Framing>,
}

/// `POST /api/text/save`. With `id`, that text clip is changed.
#[derive(Deserialize)]
struct TextSave {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    recipe: crate::text_clip::Recipe,
}

/// `POST /api/cue_media`: `{"cue": 4, "media": "<id>"}`, `null` clears.
/// `{"cue": 4, "pattern": "tunnel"}` puts a built-in pattern on the pad.
#[derive(Deserialize)]
struct CueMediaUpdate {
    cue: usize,
    media: Option<String>,
    pattern: Option<PatternKind>,
}

#[derive(Deserialize, Default)]
struct TempoUpdate {
    action: Option<String>,
    bpm: Option<f32>,
}

#[derive(Deserialize)]
struct BurnUpdate {
    gate_confirmed: Option<bool>,
    action: Option<String>,
    config: Option<BurnConfig>,
    svg: Option<String>,
    #[serde(default)]
    gcode: Option<GcodeUpload>,
}

#[derive(Deserialize)]
struct GcodeUpload {
    source: String,
    dialect: GcodeDialect,
    #[serde(default)]
    s_max: Option<f32>,
    field_width_mm: f32,
    field_height_mm: f32,
    #[serde(default)]
    clip_to_bounds: bool,
    #[serde(default)]
    name: String,
}

/// One loaded G-code program and the compile it was checked against.
pub(crate) struct GcodeProgram {
    name: String,
    source: String,
    dialect: GcodeDialect,
    s_max: f32,
    field_width_mm: f32,
    field_height_mm: f32,
    clip_to_bounds: bool,
    generation: u64,
    result: GcodeResult,
    show_pps: u32,
    blue_only: bool,
    keep_in: KeepIn,
    keep_out_fp: u64,
}

#[derive(Serialize)]
struct GcodeStatus {
    name: String,
    summary: String,
    preflight: GcodePreflight,
}

fn keep_out_fp(masks: &[crate::safety::ZoneRect]) -> u64 {
    let mut h = masks.len() as u64;
    for m in masks {
        for v in [m.x_min, m.x_max, m.y_min, m.y_max] {
            h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15).wrapping_add(v.to_bits() as u64);
        }
    }
    h
}

fn keep_in_of(cfg: &crate::safety::SafetyConfig) -> KeepIn {
    KeepIn { x_min: cfg.x_min, x_max: cfg.x_max, y_min: cfg.y_min, y_max: cfg.y_max }
}

fn gcode_stale(g: &GcodeProgram, pps: u32, blue_only: bool, cfg: &crate::safety::SafetyConfig) -> bool {
    g.show_pps != pps
        || g.blue_only != blue_only
        || g.keep_in.x_min.to_bits() != cfg.x_min.to_bits()
        || g.keep_in.x_max.to_bits() != cfg.x_max.to_bits()
        || g.keep_in.y_min.to_bits() != cfg.y_min.to_bits()
        || g.keep_in.y_max.to_bits() != cfg.y_max.to_bits()
        || g.keep_out_fp != keep_out_fp(&cfg.keep_out_masks)
}

fn compile_program(up: &GcodeUpload, safety: &SharedSafety, inner: &EngineInner, generation: u64) -> GcodeProgram {
    let cfg = safety.config();
    let s_max = up.s_max.filter(|v| v.is_finite() && *v > 0.0).unwrap_or_else(|| up.dialect.default_s_max());
    let blue_only = inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm;
    let result = gcode::compile(&gcode::CompileInput {
        source: &up.source,
        dialect: up.dialect,
        s_max,
        field_width_mm: up.field_width_mm,
        field_height_mm: up.field_height_mm,
        clip_to_bounds: up.clip_to_bounds,
        keep_in: keep_in_of(&cfg),
        keep_out: &cfg.keep_out_masks,
        show_pps: inner.pps,
        blue_only,
        dimmer: safety.brightness_cap(),
    });
    GcodeProgram {
        name: if up.name.is_empty() { "gcode".into() } else { up.name.clone() },
        source: up.source.clone(),
        dialect: up.dialect,
        s_max,
        field_width_mm: up.field_width_mm,
        field_height_mm: up.field_height_mm,
        clip_to_bounds: up.clip_to_bounds,
        generation,
        result,
        show_pps: inner.pps,
        blue_only,
        keep_in: keep_in_of(&cfg),
        keep_out_fp: keep_out_fp(&cfg.keep_out_masks),
    }
}

fn upload_from(g: &GcodeProgram) -> GcodeUpload {
    GcodeUpload {
        source: g.source.clone(),
        dialect: g.dialect,
        s_max: Some(g.s_max),
        field_width_mm: g.field_width_mm,
        field_height_mm: g.field_height_mm,
        clip_to_bounds: g.clip_to_bounds,
        name: g.name.clone(),
    }
}

#[allow(clippy::too_many_arguments)]
pub fn run_server(
    port: u16,
    allow_usb: bool,
    input_flags: crate::inputs::InputFlags,
    allow_host: &[String],
    camwatch_log: Option<PathBuf>,
    cam_url: Option<String>,
    audio_enabled: bool,
    audio_device: Option<String>,
    usb_auto_reconnect: bool,
    multi_dac: bool,
    timecode_mode: Option<crate::timecode::TimecodeMode>,
    timecode_port: Option<String>,
    child: crate::supervisor::ChildOptions,
    lock_dir: Option<PathBuf>,
    media_dir: Option<PathBuf>,
    report_dir: Option<PathBuf>,
    host_alias: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    if child.hang_safety_loop_after.is_some() && allow_usb {
        return Err("--test-hang-safety-loop-after-ms is a simulator-only test hook; refused with --allow-usb".into());
    }
    let extra_hosts: Arc<[String]> = validate_allow_hosts(allow_usb, allow_host)?.into();
    let camera: Box<dyn EmissionSensor> = if let Some(url) = cam_url {
        Box::new(crate::cam::MjpegCamera::spawn(url))
    } else if let Some(path) = camwatch_log {
        Box::new(CamwatchLog { path })
    } else {
        Box::new(NoCamera)
    };
    let state = AppState::with_camera(allow_usb, input_flags.osc_port.unwrap_or(crate::inputs::DEFAULT_OSC_PORT), camera);
    let media_root = crate::media::resolve_dir(media_dir.as_deref());
    state.open_autosave(media_root.join("autosave"));
    state.set_media_dir(media_root);
    let reports = report_dir.unwrap_or_else(crate::flight::default_report_dir);
    state.flight.configure(reports, host_alias, true);
    state.flight.set_enabled(crate::flight::flight_enabled_from_env());
    // T195: resolve the hardware lock folder once, so a later working-directory
    // change can't move it, and start the origin/main watcher (USB only).
    let lock_root = crate::pause::resolve_dir(lock_dir.as_deref());
    *state.pause_dir.lock().unwrap() = Some(lock_root.clone());
    if allow_usb && crate::pause::is_git_checkout(&lock_root) {
        spawn_origin_lock_watcher(state.clone(), lock_root.clone());
    }
    if !usb_auto_reconnect {
        state.set_usb_auto_reconnect(false);
    }
    // T165: link to the supervisor first, so a parent that dies during startup
    // (USB connect included) still gets the blackout.
    if child.supervised {
        start_supervisor_link(&state);
    }
    let mtc_port = input_flags.midi_port.clone();
    let tc_flags = input_flags.timecode;
    {
        // T146: OSC binds before anything reports its port, so with
        // `--osc-port 0` (a free port from the OS, as the tests use) the event
        // log, the banner and `/api/state` all show the real one.
        let mut inputs = state.input_control.lock().unwrap();
        if let Some(w) = inputs.configure(Some(crate::inputs::default_file()), input_flags.clone()) {
            log::warn!("{w}");
            state.log_event(EventSource::Engine, "engine", w);
        }
        state.osc_port.store(inputs.settings().osc.port, Ordering::SeqCst);
        crate::osc_feedback::resolve_targets(&input_flags.osc_feedback, inputs.settings().osc.port)?;
        inputs.start(&state);
    }
    let osc_port = state.osc_port.load(Ordering::SeqCst);
    let feedback_targets = state.osc_feedback.lock().unwrap().clone();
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
    if allow_usb {
        let file = lock_root.join(crate::pause::PAUSE_FILE);
        let msg = match state.paused_reason() {
            Some(r) => format!("{r} · lock file {} · ARM refused until `pause clear`", file.display()),
            None => format!("Hardware unlocked · lock file {}", file.display()),
        };
        state.log_event(EventSource::Engine, "lock", msg);
    }
    if !extra_hosts.is_empty() {
        state.log_event(
            EventSource::Engine,
            "security",
            format!("Simulator-only --allow-host: also accepting Host/Origin {}", extra_hosts.join(", ")),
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
            if SHUTDOWN_STARTED.swap(true, Ordering::SeqCst) {
                return;
            }
            log::warn!("Ctrl+C received — blackout & shutdown");
            s.blackout_by(EventSource::Engine, Some("Ctrl+C shutdown"));
            if let Ok(mut usb) = s.usb.lock() {
                usb.disconnect();
            }
            std::process::exit(0);
        });
    }

    if let Some(tc_mode) = timecode_mode {
        state.timecode.lock().unwrap().set_options(tc_flags.chase);
        match tc_mode {
            crate::timecode::TimecodeMode::Ltc => {
                crate::ltc::spawn_ltc_listener(state.clone(), audio_device.clone(), tc_flags);
            }
            crate::timecode::TimecodeMode::Mtc => {
                if let Some(port) = timecode_port.or(mtc_port) {
                    crate::timecode::spawn_mtc_listener(state.clone(), port);
                } else {
                    log::warn!("--timecode mtc requested without --timecode-port or --midi-port");
                }
            }
            crate::timecode::TimecodeMode::Osc => {
                state.timecode.lock().unwrap().enabled = true;
                state.osc_timecode.store(true, Ordering::SeqCst);
                let mut inp = state.inputs.lock().unwrap();
                inp.timecode_enabled = true;
                inp.timecode_source = Some(format!("osc:{osc_port}"));
                drop(inp);
                state.log_event(
                    EventSource::Timecode,
                    "timecode",
                    format!("OSC timecode enabled on /lasercube/timecode (udp {osc_port})"),
                );
            }
        }
    }

    if audio_enabled {
        if let Err(e) = crate::audio::spawn_audio_capture(state.clone(), audio_device) {
            log::warn!("Audio capture disabled: {e}");
            state.log_event(EventSource::Audio, "audio", format!("Audio capture failed to start: {e}"));
        }
    }

    if multi_dac {
        state.enable_multi_dac();
        state.log_event(
            EventSource::Engine,
            "engine",
            "Multi-DAC routing enabled (USB + sim-1 + sim-2 behind DacRouter)",
        );
    }

    spawn_watchdog(state.clone());
    spawn_feeder_with_hang(state.clone(), child.hang_safety_loop_after);
    if state.flight.enabled() {
        spawn_flight_sampler(state.clone());
    }
    let s = state.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(crate::autosave::PERIOD);
        s.autosave_now();
    });
    // A closed page leaves its movie frames behind; give the memory back.
    let studio = state.studio.clone();
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(60));
        studio.expire();
    });

    let listener = TcpListener::bind(format!("127.0.0.1:{port}"))?;
    // `--port 0` takes a free port from the OS; everything below (and
    // `serve_http`, which reads it back from the listener) uses the real one.
    let addr = listener.local_addr()?;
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

    serve_http(listener, state, extra_hosts);
    Ok(())
}

/// The HTTP accept loop: one thread per connection, every request through
/// `check_request` and the real routes. Runs until the listener fails.
/// `run_server` uses it; integration tests serve an `AppState` they built
/// (with simulator DAC fault hooks) on a port-0 listener (T157).
pub fn serve_http(listener: TcpListener, state: Arc<AppState>, extra_hosts: Arc<[String]>) {
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(0);
    for stream in listener.incoming() {
        match stream {
            Ok(stream) => {
                let s = state.clone();
                let hosts = extra_hosts.clone();
                std::thread::spawn(move || {
                    let _ = handle_connection(stream, &s, port, &hosts);
                });
            }
            Err(e) => log::error!("Accept error: {e}"),
        }
    }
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

/// The request headers the API guard needs.
#[derive(Default)]
struct RequestHeaders {
    host: Option<String>,
    origin: Option<String>,
    content_type: Option<String>,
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
            let ct = ct.split(';').next().unwrap_or("").trim();
            // Movie frames and still images are raw bytes. Like JSON, this type needs a CORS
            // preflight, so a page on another site cannot send it.
            ct.eq_ignore_ascii_case("application/json")
                || ((path.starts_with("/api/video/frames?") || path.starts_with("/api/video/still?")) && ct.eq_ignore_ascii_case("application/octet-stream"))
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

/// Request body caps: 8 MiB, or 40 MiB for base64 files going into the library.
const MAX_BODY: usize = 8 * 1024 * 1024;
const MAX_MEDIA_BODY: usize = 40 * 1024 * 1024;

/// The Video studio's requests. None of them can reach the output.
fn handle_video(stream: &mut TcpStream, state: &AppState, method: &str, path: &str, body: &[u8]) -> std::io::Result<()> {
    fn read<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
        serde_json::from_slice(body).map_err(|e| format!("invalid video request: {e}"))
    }
    #[derive(Deserialize)]
    struct JobOnly {
        job: u64,
    }
    #[derive(Deserialize)]
    struct Auto {
        job: u64,
        recipes: Vec<crate::video_trace::Recipe>,
    }
    let num = |key| query_param(path, key).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
    let studio = &state.studio;
    // A file, not JSON. The page asks where to put it.
    if (method, path) == ("POST", "/api/video/export") {
        return match read(body).and_then(|r| studio.export(r)) {
            Ok(file) => send_response(stream, "200 OK", "application/octet-stream", &file),
            Err(e) => send_error(stream, "400 Bad Request", &e),
        };
    }
    let result = match (method, path.split('?').next().unwrap_or(path)) {
        ("POST", "/api/video/open") => read(body).and_then(|r| studio.open(r)),
        ("POST", "/api/video/frames") => studio.put_frames(num("job"), num("at") as usize, body),
        ("POST", "/api/video/still") => still_image(
            &percent_decode(query_param(path, "name").unwrap_or("Image")),
            crate::video_trace::Content { x: num("x") as usize, y: num("y") as usize, w: num("w") as usize, h: num("h") as usize },
            body,
        )
        .and_then(|file| state.import_media(EventSource::Ui, vec![file], &ImportOptions::default()))
        .map(|item| serde_json::to_value(item).unwrap_or_default()),
        ("POST", "/api/video/auto") => read::<Auto>(body).and_then(|r| studio.auto(r.job, r.recipes)),
        ("POST", "/api/video/looks") => read(body).and_then(|r| studio.looks(r)),
        ("POST", "/api/video/bake") => read(body).and_then(|r| studio.bake(r)),
        ("GET", "/api/video/bake") => studio.results(num("job"), num("bake"), num("from") as usize),
        ("POST", "/api/video/cancel") => read::<JobOnly>(body).and_then(|r| studio.cancel(r.job)),
        ("POST", "/api/video/close") => read::<JobOnly>(body).map(|r| {
            studio.close(r.job);
            serde_json::json!({})
        }),
        ("POST", "/api/video/save") => read(body)
            .and_then(|r| state.save_studio_clip(EventSource::Ui, &r))
            .map(|item| serde_json::to_value(item).unwrap_or_default()),
        _ => return send_error(stream, "404 Not Found", "unknown video request"),
    };
    match result {
        Ok(v) => send_json(stream, &v),
        Err(e) => send_error(stream, "400 Bad Request", &e),
    }
}

/// Most points of a frame in the text editor's preview.
const TEXT_PREVIEW_POINTS: usize = 300;
/// Most frames in one "play" answer of `/api/motion`.
const MAX_MOTION_RUN: usize = 25;

/// A frame for an editor's preview. A point is `[x, y, rgb]` in thousandths of
/// the field, with `-1` for dark: editors ask for many frames, so they are kept
/// small.
fn compact_points(frame: &[LaserPoint]) -> Vec<[i32; 3]> {
    crate::media::down_sample(frame, TEXT_PREVIEW_POINTS)
        .iter()
        .map(|p| {
            let rgb = [p.r, p.g, p.b].iter().fold(0, |n, &c| (n << 8) | i32::from(c >> 8));
            [(p.x * 1000.0) as i32, (p.y * 1000.0) as i32, if is_lit(p) { rgb } else { -1 }]
        })
        .collect()
}

/// The baked frames of a recipe, unsaved.
fn text_preview(recipe: &crate::text_clip::Recipe) -> Result<serde_json::Value, String> {
    let clip = crate::text_clip::bake(recipe)?;
    let frames: Vec<Vec<[i32; 3]>> = clip.frames.iter().map(|f| compact_points(f)).collect();
    let max_points = clip.frames.iter().map(Vec::len).max().unwrap_or(0);
    Ok(serde_json::json!({ "fps": clip.fps, "max_points": max_points, "warnings": clip.warnings, "frames": frames }))
}

/// Text clips (T256). Nothing here touches a pad or the output.
fn handle_text(stream: &mut TcpStream, state: &AppState, method: &str, path: &str, body: &[u8]) -> std::io::Result<()> {
    fn read<T: serde::de::DeserializeOwned>(body: &[u8]) -> Result<T, String> {
        serde_json::from_slice(body).map_err(|e| format!("invalid text request: {e}"))
    }
    let result = match (method, path.split('?').next().unwrap_or(path)) {
        ("GET", "/api/text") => {
            let recipe = state.media.lock().unwrap().text_recipe(query_param(path, "id").unwrap_or(""));
            recipe.map(|r| serde_json::json!({ "recipe": r }))
        }
        ("POST", "/api/text/preview") => read(body).and_then(|r| text_preview(&r)),
        ("POST", "/api/text/save") => read(body)
            .and_then(|r| state.save_text(EventSource::Ui, r))
            .map(|item| serde_json::to_value(item).unwrap_or_default()),
        _ => return send_error(stream, "404 Not Found", "unknown text request"),
    };
    match result {
        Ok(v) => send_json(stream, &v),
        Err(e) => send_error(stream, "400 Bad Request", &e),
    }
}

/// `pub(crate)` so tests can drive the real HTTP routes over loopback.
pub(crate) fn handle_connection(
    mut stream: TcpStream,
    state: &Arc<AppState>,
    port: u16,
    extra_hosts: &[String],
) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    // Read through a borrow, never `try_clone` (T272): on Windows a cloned
    // socket is handed to every program started meanwhile (git, for one), and
    // the reply is cut off when that program exits.
    let mut reader = BufReader::new(&stream);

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
            }
        }
    }

    // The server only binds 127.0.0.1. Only a media import may be larger.
    let limit = if path == "/api/media" { MAX_MEDIA_BODY } else { MAX_BODY };
    let mut body = vec![0u8; content_length.min(limit)];
    if !body.is_empty() {
        reader.read_exact(&mut body)?;
    }

    if let Err((status, reason)) = check_request(method, path, &headers, port, extra_hosts) {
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
        return send_response(&mut stream, status, "text/plain; charset=utf-8", reason.as_bytes());
    }

    match (method, path) {
        ("GET", "/") => send_response(&mut stream, "200 OK", "text/html; charset=utf-8", INDEX_HTML.as_bytes()),
        ("GET", "/report") | ("GET", "/report/") => {
            send_response(&mut stream, "200 OK", "text/html; charset=utf-8", REPORT_HTML.as_bytes())
        }
        ("GET", "/api/flight") => send_json(&mut stream, &state.flight.status()),
        ("GET", "/api/reports") => send_json(&mut stream, &state.flight.list_reports()),
        ("GET", "/api/reports/storage") => send_json(&mut stream, &state.flight.storage_status()),
        ("GET", p) if p.starts_with("/api/reports/") => handle_report_get(&mut stream, state, p),
        ("POST", "/api/flight/event") => handle_flight_event(&mut stream, state, &body),
        ("POST", "/api/flight/physical") => handle_flight_physical(&mut stream, state, &body),
        ("POST", "/api/flight/draft") => handle_flight_draft(&mut stream, state, &body),
        ("POST", "/api/report") => handle_report_save(&mut stream, state, &body),
        ("POST", "/api/report/preview") => handle_report_preview(&mut stream, state, &body),
        ("POST", p) if p.starts_with("/api/reports/") => handle_report_post(&mut stream, state, p, &body),
        ("GET", p) if static_asset(p).is_some() => {
            let (content_type, body) = static_asset(p).unwrap();
            send_response(&mut stream, "200 OK", content_type, body)
        }
        ("GET", "/api/state") => send_json(&mut stream, &build_state_response(state)),
        ("GET", "/api/config") => {
            let (pattern, pps) = {
                let inner = state.inner.lock().unwrap();
                (inner.pattern, inner.pps)
            };
            let body = ConfigResponse {
                safety: state.safety.config(),
                pattern,
                pps,
            };
            send_json(&mut stream, &body)
        }
        ("GET", "/api/live") => send_json(&mut stream, &state.live_snapshot()),
        ("GET", p) if p == "/api/show" || p.starts_with("/api/show?") => {
            let name = query_param(p, "name").unwrap_or("");
            let stamp = crate::walkthrough::runner::clock();
            send_json(&mut stream, &state.export_show(&percent_decode(name), &stamp))
        }
        ("GET", "/api/color_presets") => send_json(&mut stream, &crate::color_presets::presets()),
        ("GET", "/api/last_session") => send_json(&mut stream, &crate::last_session::newest()),
        ("GET", p) if p == "/api/events" || p.starts_with("/api/events?") => {
            let since = query_param(p, "since").and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            let log = state.events.lock().unwrap();
            let body = EventsResponse {
                run: log.run(),
                rev: log.rev(),
                total: log.len(),
                events: log.since(since),
            };
            drop(log);
            send_json(&mut stream, &body)
        }
        // Inputs (menu system spec E2 to E7). None of these can arm.
        ("GET", "/api/inputs") => {
            let page = state.input_control.lock().unwrap().page();
            send_json(&mut stream, &page)
        }
        ("POST", "/api/inputs") => {
            let done = match serde_json::from_slice::<crate::inputs::InputUpdate>(&body) {
                Ok(up) => {
                    let mut c = state.input_control.lock().unwrap();
                    if let Some(ask) = c.ask_first(state, &up) {
                        drop(c);
                        return send_ask_first(&mut stream, &ask);
                    }
                    c.update(state, up).map(|()| c.page())
                }
                Err(e) => Err(format!("invalid input settings: {e}").into()),
            };
            match done {
                Ok(page) => send_json(&mut stream, &page),
                Err(e) => {
                    let status = if e.conflict { "409 Conflict" } else { "400 Bad Request" };
                    send_json_status(&mut stream, status, &serde_json::json!({ "error": e.message }))
                }
            }
        }
        // The watch remote's phones. The phones themselves can't reach this.
        ("POST", "/api/remote") => {
            let done = serde_json::from_slice(&body).map_err(|e| format!("invalid watch remote request: {e}")).and_then(|r| state.remote.manage(state, r));
            match done {
                Ok(v) => send_json(&mut stream, &v),
                Err(e) => send_json_status(&mut stream, "400 Bad Request", &serde_json::json!({ "error": e })),
            }
        }
        ("POST", "/api/midi/learn") | ("POST", "/api/midi/unmap") => {
            let mut ask = None;
            let done = if path == "/api/midi/learn" {
                serde_json::from_slice(&body).map_err(|e| format!("invalid MIDI learn request: {e}")).and_then(|r| crate::inputs::midi_learn(state, r))
            } else {
                serde_json::from_slice::<crate::inputs::UnmapRequest>(&body)
                    .map_err(|e| format!("invalid MIDI request: {e}"))
                    .and_then(|r| {
                        let _with_inputs = r.approved.is_some().then(|| state.input_control.lock().unwrap());
                        ask = crate::inputs::unmap_ask_first(state, &r);
                        if ask.is_some() { Ok(()) } else { crate::inputs::midi_unmap(state, r.target) }
                    })
            };
            if let Some(ask) = ask {
                return send_ask_first(&mut stream, &ask);
            }
            match done {
                Ok(()) => send_json(&mut stream, &state.inputs_snapshot()),
                Err(e) => send_json_status(&mut stream, "400 Bad Request", &serde_json::json!({ "error": e })),
            }
        }
        ("GET", "/api/osc/addresses") => send_response(&mut stream, "200 OK", "application/json", OSC_ADDRESSES),
        ("GET", "/api/fixtures/gdtf") => send_response(&mut stream, "200 OK", "application/octet-stream", FIXTURE_GDTF),
        ("GET", "/api/fixtures/ma2") => send_response(&mut stream, "200 OK", "application/xml", FIXTURE_MA2),
        ("POST", "/api/config") => {
            let mut update = match serde_json::from_slice::<ConfigUpdate>(&body) {
                Ok(u) => u,
                Err(e) => {
                    let e = format!("Settings not changed: {e}");
                    state.log_event(EventSource::Ui, "config", e.clone());
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    return send_response(&mut stream, "400 Bad Request", "application/json", &msg);
                }
            };
            // Blind: the look (pattern, scan rate) is staged; the safety
            // settings still act on the live output.
            state.stage_config_by(EventSource::Ui, &mut update);
            state.apply_config_update(EventSource::Ui, update);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/show") if state.blind_on() => {
            let e = "Show files load live: Apply or Discard Blind first";
            state.log_event(EventSource::Ui, "show", format!("Show not loaded: {e}"));
            let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
            send_response(&mut stream, "409 Conflict", "application/json", &msg)
        }
        ("POST", "/api/blind") => {
            match serde_json::from_slice::<BlindRequest>(&body).map(|r| r.action) {
                Ok(BlindAction::Enter) => state.blind_enter_by(EventSource::Ui),
                Ok(BlindAction::Apply) => state.blind_apply_by(EventSource::Ui),
                Ok(BlindAction::Discard) => state.blind_discard_by(EventSource::Ui),
                Err(e) => {
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": format!("blind: {e}") })).unwrap_or_default();
                    return send_response(&mut stream, "400 Bad Request", "application/json", &msg);
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/show") => match ShowFile::parse(&body).and_then(|s| state.load_show(EventSource::Ui, s)) {
            Ok(missing) => {
                let mut v = serde_json::to_value(build_state_response(state)).unwrap_or_default();
                v["show_missing_media"] = serde_json::json!(missing);
                send_json(&mut stream, &v)
            }
            Err(e) => {
                state.log_event(EventSource::Ui, "show", format!("Show not loaded: {e}"));
                let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                send_response(&mut stream, "400 Bad Request", "application/json", &msg)
            }
        },
        ("GET", "/api/autosave") => {
            let offer = state.autosave.lock().unwrap().as_ref().and_then(|a| a.offer());
            send_json(&mut stream, &serde_json::json!({ "offer": offer }))
        }
        ("POST", "/api/autosave") => {
            let done = serde_json::from_slice::<AutosaveRequest>(&body)
                .map_err(|e| format!("autosave: {e}"))
                .and_then(|r| state.autosave_decide_by(EventSource::Ui, r.action));
            match done {
                Ok(missing) => {
                    let mut v = serde_json::to_value(build_state_response(state)).unwrap_or_default();
                    v["show_missing_media"] = serde_json::json!(missing);
                    send_json(&mut stream, &v)
                }
                Err(e) => {
                    state.log_event(EventSource::Ui, "show", format!("Last session: {e}"));
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    send_response(&mut stream, "409 Conflict", "application/json", &msg)
                }
            }
        }
        ("POST", "/api/mode") => {
            if let Ok(req) = serde_json::from_slice::<ModeUpdate>(&body) {
                state.set_operator_mode_by(EventSource::Ui, req.op_mode);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("GET", "/api/timeline") => {
            // Empty lists skip `entries` on the compact /api/state block. The
            // full timeline endpoint always includes the array so the UI can map it.
            let snap = state.timeline_snapshot(true);
            let mut value = serde_json::to_value(&snap).unwrap_or_else(|_| serde_json::json!({}));
            if let Some(obj) = value.as_object_mut() {
                obj.entry("entries").or_insert_with(|| serde_json::json!([]));
            }
            send_json(&mut stream, &value)
        }
        (_, p) if p.starts_with("/api/video/") => handle_video(&mut stream, state, method, p, &body),
        (_, p) if p == "/api/text" || p.starts_with("/api/text?") || p.starts_with("/api/text/") => {
            handle_text(&mut stream, state, method, p, &body)
        }
        ("GET", "/api/media") => match state.media_list() {
            Ok(list) => send_json(&mut stream, &list),
            Err(e) => {
                let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                send_response(&mut stream, "500 Internal Server Error", "application/json", &msg)
            }
        },
        ("POST", "/api/timeline") => {
            let result = serde_json::from_slice::<TimelineRequest>(&body)
                .map_err(|e| format!("timeline: {e}"))
                .and_then(|req| {
                    use crate::osc::TimelineOsc as T;
                    match req.action.as_str() {
                        "play" => state.timeline_command(EventSource::Ui, T::Play),
                        "pause" => state.timeline_command(EventSource::Ui, T::Pause),
                        "stop" => state.timeline_command(EventSource::Ui, T::Stop),
                        "go" => state.timeline_command(EventSource::Ui, T::Go),
                        "back" => state.timeline_command(EventSource::Ui, T::Back),
                        "seek" => match req.position_ms {
                            Some(p) => state.timeline_seek(EventSource::Ui, p),
                            None => Err("seek needs position_ms".into()),
                        },
                        "settings" => {
                            state.timeline_settings(req.loop_enabled, req.length_ms);
                            Ok(())
                        }
                        other => Err(format!("unknown timeline action '{other}'")),
                    }
                });
            match result {
                Ok(()) => send_json(&mut stream, &state.timeline_snapshot(true)),
                Err(e) => {
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    send_response(&mut stream, "409 Conflict", "application/json", &msg)
                }
            }
        }
        ("POST", "/api/timeline/entries") => {
            let result = serde_json::from_slice::<TimelineEntriesUpdate>(&body)
                .map_err(|e| format!("timeline entries: {e}"))
                .and_then(|req| state.set_timeline_entries(EventSource::Ui, req.entries));
            match result {
                Ok(()) => {
                    let snap = state.timeline_snapshot(true);
                    let mut value = serde_json::to_value(&snap).unwrap_or_else(|_| serde_json::json!({}));
                    if let Some(obj) = value.as_object_mut() {
                        obj.entry("entries").or_insert_with(|| serde_json::json!([]));
                    }
                    send_json(&mut stream, &value)
                }
                Err(e) => {
                    state.log_event(EventSource::Ui, "timeline", format!("Timeline entries not set: {e}"));
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    send_response(&mut stream, "400 Bad Request", "application/json", &msg)
                }
            }
        }
        ("POST", "/api/cue") => {
            if let Ok(req) = serde_json::from_slice::<CueTrigger>(&body) {
                if crate::calibrate_shift::is_calibration_cue(req.id) {
                    if let Err(e) = state.calibration_cue_by(EventSource::Ui, req.id) {
                        return send_error(&mut stream, "409 Conflict", &e);
                    }
                } else if state.blind_on() {
                    let msg = match state.blind_edit(|b| b.trigger_cue(req.id)) {
                        Ok(label) => format!("Blind: Cue {}: {label} staged (not live)", req.id),
                        Err(e) => format!("Blind: Cue {} not staged: {e}", req.id),
                    };
                    state.log_event(EventSource::Ui, "blind", msg);
                } else {
                    state.trigger_cue_with_fade(EventSource::Ui, req.id, req.fade_ms);
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/cue_effects") => {
            let result = serde_json::from_slice::<CueEffectsUpdate>(&body)
                .map_err(|e| format!("cue effects: {e}"))
                .and_then(|req| {
                    let blind = state.blind_on();
                    if req.blind.is_some_and(|b| b != blind) {
                        return Err(format!("Blind went {}, so the edit was dropped", if blind { "on" } else { "off" }));
                    }
                    if blind {
                        let effects = crate::effects::sanitize_stack(req.effects)?;
                        let summary = crate::effects::summary(&effects);
                        let fx_t = state.inner.lock().unwrap().start_time.elapsed().as_secs_f64();
                        let label = state.blind_edit(|b| b.set_cue_effects(req.id, effects, fx_t))?;
                        state.log_effects(
                            EventSource::Ui,
                            "blind",
                            req.id,
                            format!("Blind: Cue {}: {label} effects {summary} staged (not live)", req.id),
                        );
                        Ok(())
                    } else {
                        state.set_cue_effects(EventSource::Ui, req.id, req.effects)
                    }
                });
            match result {
                Ok(()) => send_json(&mut stream, &build_state_response(state)),
                Err(e) => {
                    state.log_event(EventSource::Ui, "cue", format!("Cue effects not set: {e}"));
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    send_response(&mut stream, "400 Bad Request", "application/json", &msg)
                }
            }
        }
        ("GET", p) if p.starts_with("/api/media/preview?") => {
            let num = |key, default| query_param(p, key).and_then(|v| v.parse().ok()).unwrap_or(default);
            let result = match query_param(p, "pattern") {
                Some(kind) => pattern_preview(kind, num("frame", 0), num("count", 1), num("max", 200)),
                None => state.media_preview(query_param(p, "id").unwrap_or(""), num("frame", 0), num("count", 1), num("max", 200)),
            };
            match result {
                Ok(v) => send_json(&mut stream, &v),
                Err(e) => send_error(&mut stream, "404 Not Found", &e),
            }
        }
        ("POST", "/api/motion") => {
            let result = serde_json::from_slice::<MotionRequest>(&body)
                .map_err(|e| format!("invalid motion request: {e}"))
                .and_then(|req| state.motion_action(EventSource::Ui, req));
            match result {
                Ok(v) => send_json(&mut stream, &v),
                Err(e) => send_error(&mut stream, "400 Bad Request", &e),
            }
        }
        ("POST", "/api/media") => {
            let result = serde_json::from_slice::<MediaRequest>(&body)
                .map_err(|e| format!("invalid media request: {e}"))
                .and_then(|req| {
                    let show = matches!(req.action.as_str(), "load" | "assign" | "delete");
                    state.media_action(EventSource::Ui, req).map(|item| item.filter(|_| !show))
                });
            match result {
                // Library edits answer with the item, show edits with the state.
                Ok(Some(item)) => send_json(&mut stream, &item),
                Ok(None) => send_json(&mut stream, &build_state_response(state)),
                Err(e) => {
                    state.log_event(EventSource::Ui, "media", format!("Media refused: {e}"));
                    send_error(&mut stream, "400 Bad Request", &e)
                }
            }
        }
        ("POST", "/api/cue_media") => {
            let result = serde_json::from_slice::<CueMediaUpdate>(&body)
                .map_err(|e| format!("cue media: {e}"))
                .and_then(|req| match (req.pattern, &req.media) {
                    (Some(_), Some(_)) => Err("send media or a pattern, not both".into()),
                    (Some(p), None) => state.set_cue_pattern(EventSource::Ui, req.cue, p),
                    (None, _) => state.set_cue_media(EventSource::Ui, req.cue, req.media.as_deref()),
                });
            match result {
                Ok(()) => send_json(&mut stream, &build_state_response(state)),
                Err(e) => {
                    state.log_event(EventSource::Ui, "cue", format!("Cue media not set: {e}"));
                    send_error(&mut stream, "400 Bad Request", &e)
                }
            }
        }
        ("POST", "/api/clip") => {
            if let Ok(req) = serde_json::from_slice::<ClipRequest>(&body) {
                state.clip_request(EventSource::Ui, req);
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/arm_step") => {
            // Step 1: DISARMED -> ARMED (still blanked)
            let prior = state.safety.output_state();
            if prior == OutputState::Disarmed {
                if let Err(e) = state.refuse_if_paused("ARM") {
                    return send_locked(&mut stream, &e);
                }
            }
            state.touch_heartbeat();
            state.safety.set_output_state(OutputState::Armed);
            let msg = match prior {
                OutputState::Disarmed => "ARMED (output still blanked)".to_string(),
                other => format!("ARM pressed while {}: now ARMED (output blanked)", state_label(other)),
            };
            state.log_event(EventSource::Ui, "state", msg);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/laser_on") => {
            // Step 2: ARMED -> LASER_ON
            if let Err(e) = state.refuse_if_paused("LASER ON") {
                return send_locked(&mut stream, &e);
            }
            state.laser_on_by(EventSource::Ui);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/tempo") => {
            // T107: tap or set the tempo clock. Timing only; output is unchanged.
            let req: TempoUpdate = serde_json::from_slice(&body).unwrap_or_default();
            let now = crate::live::now_ms();
            let result = {
                let mut inner = state.inner.lock().unwrap();
                match (req.action.as_deref(), req.bpm) {
                    (Some("tap"), _) => Ok(inner.tempo.tap(now)),
                    (Some("clear"), _) => {
                        inner.tempo.clear();
                        Ok(None)
                    }
                    (_, Some(bpm)) => inner.tempo.set_bpm(bpm, now).map(Some),
                    _ => Err("expected action tap or clear, or bpm".to_string()),
                }
            };
            match result {
                Ok(_) => send_json(&mut stream, &build_state_response(state)),
                Err(e) => {
                    let msg = serde_json::to_vec(&serde_json::json!({ "error": e })).unwrap_or_default();
                    send_response(&mut stream, "400 Bad Request", "application/json", &msg)
                }
            }
        }
        ("POST", "/api/blank") => {
            // Soft blank: blanked samples, output stays enabled (see soft_blank_by).
            state.soft_blank_by(EventSource::Ui, None);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/blackout") => {
            // Operator BLACKOUT (T235): laser off, stays ARMED. Never arms.
            state.operator_blackout_by(EventSource::Ui, None);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/disarm") => {
            // Operator DISARM: full stop, ARM then LASER ON to relight.
            state.disarm_by(EventSource::Ui, None);
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/burn") => {
            if let Ok(mut req) = serde_json::from_slice::<BurnUpdate>(&body) {
                // Blind: artwork and settings are staged; a job cannot start
                // from Blind. Stop, pause and the gate still act live.
                state.stage_burn_by(EventSource::Ui, &mut req);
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
                        let slow = if cfg.speed_is_slow() {
                            " · SLOW: smoulder/flare risk, stay with the job"
                        } else {
                            ""
                        };
                        notes.push(format!(
                            "Burn speed {:.2} units/s ({} pps){slow}",
                            cfg.speed_units_per_sec,
                            burn_pps(cfg.speed_units_per_sec, inner.pps)
                        ));
                    }
                    if old.passes != cfg.passes {
                        notes.push(format!("Burn passes {}", cfg.passes));
                    }
                    inner.burn.config = cfg;
                }
                if let Some(svg) = req.svg {
                    match parse_svg_polylines_with_warnings(&svg, 0.35) {
                        Ok((pls, warnings)) => {
                            notes.push(format!("SVG loaded: {} paths", pls.len()));
                            // T197: anything skipped or approximated is said, not hidden.
                            for w in warnings {
                                notes.push(format!("SVG warning: {w}"));
                            }
                            inner.burn_polylines = pls;
                            inner.gcode = None;
                            inner.svg_generation += 1;
                            // New artwork: earlier framing no longer applies,
                            // and a job in progress must not switch paths.
                            inner.burn.invalidate_framing();
                            if inner.burn.has_job() {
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
                if let Some(up) = req.gcode {
                    let generation = inner.gcode.as_ref().map(|g| g.generation).unwrap_or(0).saturating_add(1);
                    let program = compile_program(&up, &state.safety, &inner, generation);
                    let ok = program.result.preflight.ok;
                    let detail = if ok {
                        format!(
                            "G-code loaded: {:.2} s, power ceiling {:.0}%",
                            program.result.preflight.duration_secs,
                            program.result.preflight.power_ceiling * 100.0
                        )
                    } else {
                        let why = program
                            .result
                            .preflight
                            .errors
                            .first()
                            .map(|e| format!("line {}: {}", e.line, e.message))
                            .unwrap_or_else(|| "rejected".into());
                        format!("G-code rejected: {why}")
                    };
                    notes.push(detail.clone());
                    inner.last_event = Some(detail);
                    inner.gcode = Some(program);
                    inner.burn.invalidate_framing();
                    if inner.burn.has_job() {
                        inner.burn.reset_idle();
                        notes.push("G-code changed: burn job stopped".into());
                    }
                } else {
                    let blue = inner.burn.config.spectrum == BeamSpectrum::BlueOnly445nm;
                    let cfg = state.safety.config();
                    let refreshed = inner.gcode.as_ref().filter(|g| gcode_stale(g, inner.pps, blue, &cfg)).map(|g| {
                        (g.generation, upload_from(g))
                    });
                    if let Some((generation, up)) = refreshed {
                        inner.gcode = Some(compile_program(&up, &state.safety, &inner, generation));
                    }
                }
                if let Some(act) = req.action {
                    match act.as_str() {
                        "clear_gcode" => {
                            inner.gcode = None;
                            inner.burn.invalidate_framing();
                            if inner.burn.has_job() {
                                inner.burn.reset_idle();
                            }
                            notes.push("G-code cleared: SVG path is the burn source".into());
                        }
                        "framing" if inner.gcode.as_ref().is_some_and(|g| !g.result.preflight.runnable) => {
                            let why = inner
                                .gcode
                                .as_ref()
                                .and_then(|g| g.result.preflight.errors.first())
                                .map(|e| format!("line {}: {}", e.line, e.message))
                                .unwrap_or_else(|| "G-code is not runnable".into());
                            let msg = format!("Framing refused: {why}");
                            notes.push(msg.clone());
                            inner.last_event = Some(msg);
                        }
                        "framing" if inner.burn.status == BurnStatus::Paused => match inner.burn.start_reframe() {
                            Ok(()) => notes.push("Burn re-frame started (low-power outline)".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "framing" => match inner.burn.start_framing() {
                            Ok(()) => notes.push("Burn framing preview started".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "start" if inner.burn.status == BurnStatus::Paused => match inner.burn.resume() {
                            Ok(()) => notes.push(format!("Burn job resumed (pass {})", inner.burn.current_pass)),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "start" if inner.gcode.as_ref().is_some_and(|g| !g.result.preflight.runnable) => {
                            let why = inner
                                .gcode
                                .as_ref()
                                .and_then(|g| g.result.preflight.errors.first())
                                .map(|e| format!("line {}: {}", e.line, e.message))
                                .unwrap_or_else(|| "G-code is not runnable".into());
                            let msg = format!("Start refused: {why}");
                            notes.push(msg.clone());
                            inner.last_event = Some(msg);
                        }
                        "start" if inner.gcode.as_ref().is_some_and(|g| g.result.preflight.runnable) => {
                            let pass_secs = inner
                                .gcode
                                .as_ref()
                                .map(|g| g.result.points.len() as f32 / g.result.sample_pps.max(1) as f32)
                                .unwrap_or(0.0);
                            match inner.burn.start_burn_planned(pass_secs) {
                                Ok(()) => notes.push("Burn job started (pass 1)".into()),
                                Err(e) => {
                                    notes.push(e.clone());
                                    inner.last_event = Some(e);
                                }
                            }
                        }
                        "start" => {
                            // T108: plan the pass here (`burn_job()` would re-lock
                            // `inner`) so an over-limit job is refused up front.
                            let cfg = &inner.burn.config;
                            let paths = burn_paths(&inner.burn_polylines, cfg.hatch_spacing, cfg.hatch_angle_deg);
                            let job_pps = burn_pps(cfg.speed_units_per_sec, inner.pps);
                            let pts = resample_constant_velocity(
                                &paths,
                                job_pps,
                                cfg.speed_units_per_sec,
                                cfg.spectrum == BeamSpectrum::BlueOnly445nm,
                            )
                            .len();
                            let pass_secs = pts as f32 / job_pps.max(1) as f32;
                            match inner.burn.start_burn_planned(pass_secs) {
                                Ok(()) => notes.push("Burn job started (pass 1)".into()),
                                Err(e) => {
                                    notes.push(e.clone());
                                    inner.last_event = Some(e);
                                }
                            }
                        }
                        "pause" => match inner.burn.pause() {
                            Ok(()) => notes.push("Burn job paused (output blank; re-frame before resuming)".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "reframe" => match inner.burn.start_reframe() {
                            Ok(()) => notes.push("Burn re-frame started (low-power outline)".into()),
                            Err(e) => {
                                notes.push(e.clone());
                                inner.last_event = Some(e);
                            }
                        },
                        "resume" => match inner.burn.resume() {
                            Ok(()) => notes.push(format!("Burn job resumed (pass {})", inner.burn.current_pass)),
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
                        state.events.lock().unwrap().push_keyed(EventSource::Ui, "burn", "burn-speed", n);
                    } else {
                        state.log_event(EventSource::Ui, "burn", n);
                    }
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/connect") => {
            state.reconnect.lock().unwrap().cancel();
            state.blackout_by(EventSource::Engine, None);
            let pps = state.inner.lock().unwrap().pps;
            let result = state.usb.lock().unwrap().connect(pps);
            match result {
                Ok(()) => state.log_event(EventSource::Ui, "usb", "USB connected (output held off)"),
                Err(e) => {
                    state.log_event(EventSource::Ui, "usb", format!("USB connect failed: {e}"));
                    state.inner.lock().unwrap().last_event = Some(e);
                }
            }
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/disconnect") => {
            state.reconnect.lock().unwrap().cancel();
            state.blackout_by(EventSource::Engine, None);
            state.usb.lock().unwrap().disconnect();
            state.log_event(EventSource::Ui, "usb", "USB disconnected");
            send_json(&mut stream, &build_state_response(state))
        }
        ("POST", "/api/usb/auto_reconnect") => {
            #[derive(Deserialize)]
            struct AutoReconnectReq {
                enabled: bool,
            }
            match serde_json::from_slice::<AutoReconnectReq>(&body) {
                Ok(req) => {
                    state.set_usb_auto_reconnect(req.enabled);
                    send_json(&mut stream, &build_state_response(state))
                }
                Err(e) => {
                    let msg = format!("Invalid JSON: {e}");
                    send_response(&mut stream, "400 Bad Request", "text/plain; charset=utf-8", msg.as_bytes())
                }
            }
        }
        ("POST", "/api/heartbeat") => {
            state.touch_heartbeat();
            let json = format!("{{\"armed\":{}}}", state.safety.is_laser_on());
            send_response(&mut stream, "200 OK", "application/json", json.as_bytes())
        }
        ("POST", p) if dac_action(p).is_some_and(|(_, action)| action == "clear_fault") => {
            // T157: `/api/dac/<id>/clear_fault`. Not PAUSE-gated: it never
            // arms (ARM and LASER ON stay 423 while PAUSED).
            use crate::dac_router::{ClearFaultError, ClearFaultOutcome};
            let id = dac_action(p).map(|(id, _)| percent_decode(id)).unwrap_or_default();
            match state.clear_dac_fault_by(EventSource::Ui, &id) {
                Ok(ClearFaultOutcome::Requested) => {
                    send_json_status(&mut stream, "202 Accepted", &build_state_response(state))
                }
                Ok(_) => send_json(&mut stream, &build_state_response(state)),
                Err(ClearFaultError::UnknownDac(e)) => send_json_status(
                    &mut stream,
                    "404 Not Found",
                    &serde_json::json!({ "error": e, "dac": id }),
                ),
                Err(ClearFaultError::Refused(e)) => send_json_status(
                    &mut stream,
                    "409 Conflict",
                    &serde_json::json!({ "error": e, "dac": id }),
                ),
            }
        }
        _ => send_response(&mut stream, "404 Not Found", "text/plain", b"Not Found"),
    }
}

#[derive(Serialize)]
struct EventsResponse {
    /// Identifies this engine run: a console that sees it change starts its log over.
    run: u64,
    rev: u64,
    total: usize,
    events: Vec<SessionEvent>,
}

/// The value of `key` in a path's query string, if present.
/// Decode `%XX` and `+` in a query value (show names).
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(v) => {
                        out.push(v);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// `/api/dac/<id>/<action>` split into the raw (still percent-encoded) id and
/// the action (T157). `None` for any other path, or an empty id or action.
fn dac_action(path: &str) -> Option<(&str, &str)> {
    let (id, action) = path.strip_prefix("/api/dac/")?.rsplit_once('/')?;
    (!id.is_empty() && !action.is_empty()).then_some((id, action))
}

fn send_error(stream: &mut TcpStream, status: &str, error: &str) -> std::io::Result<()> {
    let msg = serde_json::to_vec(&serde_json::json!({ "error": error })).unwrap_or_default();
    send_response(stream, status, "application/json", &msg)
}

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

fn bounds(x0: f32, x1: f32, y0: f32, y1: f32) -> String {
    format!("[X {x0:.2} to {x1:.2}, Y {y0:.2} to {y1:.2}]")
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
        ("Rotation", a.rotation_deg, b.rotation_deg),
        ("Offset X", a.offset_x, b.offset_x),
        ("Offset Y", a.offset_y, b.offset_y),
        ("Bow X", a.bow_x, b.bow_x),
        ("Bow Y", a.bow_y, b.bow_y),
        ("Wide angle", a.flat_field_half_angle_deg, b.flat_field_half_angle_deg),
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
    if a.color_balance != b.color_balance {
        out.push("Color balance updated".to_string());
    }
    if a.keystone != b.keystone {
        let k = |k: &Option<crate::safety::Keystone>| match k {
            None => "off".to_string(),
            Some(k) => [k.tl, k.tr, k.br, k.bl].iter().map(|c| format!("({:.2}, {:.2})", c[0], c[1])).collect::<Vec<_>>().join(" "),
        };
        out.push(format!("Keystone {} → {}", k(&a.keystone), k(&b.keystone)));
    }
    if a.path_timing != b.path_timing {
        let t = |t: &crate::safety::PathTiming| format!("{} (R {} G {} B {})", t.blanking_shift, t.r_shift, t.g_shift, t.b_shift);
        out.push(format!("Blanking offset {} → {} points", t(&a.path_timing), t(&b.path_timing)));
    }
    if a.path_optimizer != b.path_optimizer {
        out.push(format!("Path optimizer {}", onoff(b.path_optimizer)));
    }
    if a.attenuation_zones != b.attenuation_zones {
        let z = |z: &[crate::safety::AttenuationZone]| {
            if z.is_empty() {
                "none".to_string()
            } else {
                z.iter()
                    .map(|z| format!("{} {} at {}", z.label, pct(z.factor), bounds(z.x_min, z.x_max, z.y_min, z.y_max)))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        };
        out.push(format!("Dim zones {} → {}", z(&a.attenuation_zones), z(&b.attenuation_zones)));
    }
    if a.keep_out_masks != b.keep_out_masks {
        let names = |m: &[crate::safety::ZoneRect]| {
            if m.is_empty() {
                "none".to_string()
            } else {
                m.iter()
                    .map(|z| format!("{} {}", z.label, bounds(z.x_min, z.x_max, z.y_min, z.y_max)))
                    .collect::<Vec<_>>()
                    .join(", ")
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

/// Send read-only status feedback to every target until `stop`.
pub(crate) fn send_osc_feedback(state: &AppState, targets: &[SocketAddr], stop: &AtomicBool) {
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(e) => {
            log::warn!("OSC feedback socket failed: {e}");
            state.log_event(EventSource::Engine, "engine", format!("OSC feedback disabled: {e}"));
            return;
        }
    };
    let _ = sock.set_nonblocking(true);
    log::info!("OSC feedback to {}", targets.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", "));
    let mut prev: Option<FeedbackSnapshot> = None;
    let mut last_full = Instant::now();
    while !stop.load(Ordering::SeqCst) {
        let snap = state.feedback_snapshot();
        let full = last_full.elapsed() >= Duration::from_secs(1);
        let msgs = feedback_messages(&snap, if full { None } else { prev.as_ref() });
        if full {
            last_full = Instant::now();
        }
        for m in &msgs {
            for t in targets {
                // UDP is fire-and-forget: a closed port or full buffer must never stall anything.
                let _ = sock.send_to(m, t);
            }
        }
        prev = Some(snap);
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Green byte on the wire for the framing outline: `min(level, dimmer)` of full
/// output, rounded like `laser-dac`'s 16 -> 8 bit conversion (T64).
pub fn framing_green_byte(level: f32, dimmer: f32) -> u8 {
    let level = level.clamp(crate::burn::FRAMING_LEVEL_MIN, crate::burn::FRAMING_LEVEL_MAX);
    let v = (level.min(dimmer.clamp(0.0, 1.0)) * 65535.0).round() as u32;
    ((v * 255 + 32767) / 65535) as u8
}

/// Below this many frames per second a scanned frame visibly flickers (T82).
pub const FLICKER_WARN_HZ: f32 = 20.0;

/// Frames per second when `points` are drawn at `pps`.
pub fn frame_rate_hz(pps: u32, points: usize) -> f32 {
    pps as f32 / points.max(1) as f32
}

fn build_state_response(state: &AppState) -> StateResponse {
    // Live view: the frame the output path last sent to the DAC (empty when
    // not LASER ON), through the same SafetyFilter the DAC session applies.
    // With no recent feeder frame sent under the current output state (none
    // yet, or LASER ON landed after the last tick), build the frame the next
    // tick sends, by the same steps, and record it.
    let laser_on = state.safety.is_laser_on();
    let (mut raw, pps, content_len) = match state.recent_output().filter(|r| r.laser_on == laser_on) {
        Some(r) => (r.points, r.pps, r.content_len),
        None => {
            let t0 = Instant::now();
            let (pts, pps) = state.current_raw_frame();
            if !state.allow_usb {
                state.record_frame_build(t0.elapsed());
            }
            let content_len = pts.len();
            let sent = if laser_on { pts } else { Vec::new() };
            state.record_output(&sent, pps, content_len, laser_on);
            (sent, pps, content_len)
        }
    };
    let mut filter = SafetyFilter::new(state.safety.clone());
    filter.apply(&mut raw, pps);
    // A blackout since that frame was sent: the Live view goes dark at once.
    if !state.safety.is_laser_on() {
        raw.clear();
    }

    let point_count = content_len.max(1);
    let est_fps = frame_rate_hz(pps, point_count);
    // One short lock: a guard taken inside the struct literal below would live
    // to the end of it, and a second lock there would deadlock.
    let (reconnect_pending, reconnect_flap_tripped) = {
        let policy = state.reconnect.lock().unwrap();
        (policy.pending(), policy.flap_tripped())
    };
    // Planned Burn pass time for the job estimate (T99). Taken before `inner`
    // is locked below, because `burn_job()` locks it too.
    let gcode_pass = {
        let inner = state.inner.lock().unwrap();
        if inner.op_mode == OperatorMode::Burn {
            inner.gcode.as_ref().filter(|g| g.result.preflight.runnable).map(|g| {
                g.result.points.len() as f32 / g.result.sample_pps.max(1) as f32
            })
        } else {
            None
        }
    };
    // Locks `inner` too, so also before it.
    let inputs = state.inputs_snapshot();
    let burn_has_path = gcode_pass.is_none() && {
        let inner = state.inner.lock().unwrap();
        inner.op_mode == OperatorMode::Burn && !inner.burn_polylines.is_empty()
    };
    let burn_pass_secs = if let Some(secs) = gcode_pass {
        secs
    } else if burn_has_path {
        state.burn_job().len() as f32 / pps.max(1) as f32
    } else {
        0.0
    };

    let preview = preview_points(&raw);
    let blind_preview = state.blind_preview_frame().map(|f| preview_points(&f)).unwrap_or_default();

    let next_preview = state
        .next_preview_frame()
        .filter(|f| f.iter().any(is_lit))
        .map(|f| preview_points(&f))
        .unwrap_or_default();

    let usb = state.usb.lock().unwrap().status();
    let osc_feedback = state.osc_feedback.lock().unwrap().clone();
    let events_rev = state.events.lock().unwrap().rev();
    // Before `inner` is held: the snapshot locks `inner` itself.
    let timeline = state.timeline_snapshot(false);
    let effects = state.effects_status();
    let inner = state.inner.lock().unwrap();
    let out_state = state.safety.output_state();
    let clip_on_air = inner.pattern == PatternKind::Clip;
    let playing = inner.on_air_media().map(|m| {
        let secs = m.started_at.elapsed().as_secs_f32();
        PlayingStatus {
            id: m.media.id.clone(),
            name: m.media.name.clone(),
            cue: inner.active_cue,
            frame: m.clip.frame_index(secs),
            frames: m.clip.frames.len(),
            done: m.clip.finished(secs),
        }
    });

    StateResponse {
        timeline,
        effects,
        blind: inner.blind.as_ref().map(|b| b.snapshot()),
        blind_preview,
        next_preview,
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
        live: state.live_snapshot(),
        output_state: out_state,
        output_state_ms: state.safety.output_state_ms(),
        armed: out_state == OutputState::LaserOn,
        watchdog_ok: state.heartbeat_age() <= WATCHDOG_TIMEOUT,
        heartbeat_age_ms: state.heartbeat_age().as_millis() as u64,
        watchdog_limit_ms: WATCHDOG_TIMEOUT.as_millis() as u64,
        osc_port: state.osc_port.load(Ordering::SeqCst),
        osc_listening: inner.osc_listening,
        osc_error: inner.osc_error.clone(),
        osc_dropped: state.osc_dropped.load(Ordering::Relaxed),
        framing_green_byte: framing_green_byte(
            inner.burn.config.framing_power_cap,
            state.safety.brightness_cap(),
        ),
        burn_speed: {
            let speed = inner.burn.config.speed_units_per_sec;
            let job_pps = burn_pps(speed, inner.pps);
            BurnSpeedInfo {
                min: crate::burn::BURN_SPEED_MIN,
                warn_below: crate::burn::BURN_SPEED_WARN,
                max: crate::burn::BURN_SPEED_MAX,
                job_pps,
                planned: planned_speed(speed, job_pps),
                slow: inner.burn.config.speed_is_slow(),
            }
        },
        usb_auto_reconnect: state.usb_auto_reconnect.load(Ordering::SeqCst),
        usb_reconnect_pending: reconnect_pending,
        usb_reconnect_flap_tripped: reconnect_flap_tripped,
        frame_build_us: FrameBuildTiming {
            last: state.frame_build_us_last.load(Ordering::Relaxed),
            max: state.frame_build_us_max.load(Ordering::Relaxed),
            budget: FRAME_BUILD_BUDGET.as_micros() as u64,
        },
        osc_feedback,
        events_rev,
        last_event: inner.last_event.clone(),
        cues: inner.cues.clone(),
        active_cue: inner.active_cue,
        pattern: inner.pattern,
        pps,
        safety: state.safety.config(),
        telemetry: state.safety.telemetry(),
        burn: inner.burn.snapshot_with(burn_pass_secs),
        gcode: inner.gcode.as_ref().map(|g| {
            let preflight = g.result.preflight.with_dimmer(state.safety.brightness_cap());
            let summary = preflight.summary();
            GcodeStatus { name: g.name.clone(), summary, preflight }
        }),
        tempo: inner.tempo.snapshot(crate::live::now_ms()),
        inputs,
        cue_advance_every_beats: state.modulation.lock().unwrap().cue_advance_every_beats(),
        multi_dac: state
            .multi_dac
            .lock()
            .unwrap()
            .as_ref()
            .map(|r| r.statuses())
            .unwrap_or_default(),
        clip: inner.clip_player().and_then(|(_, c)| c).map(|c| c.snapshot()),
        clip_frame: playing.as_ref().filter(|_| clip_on_air).map_or(0, |p| p.frame),
        clip_done: playing.as_ref().is_some_and(|p| clip_on_air && p.done),
        media: MediaStatus {
            playing,
            pending: inner.pending_media(),
            missing: inner.missing_media(),
        },
        point_count,
        est_fps,
        flicker_warn: est_fps < FLICKER_WARN_HZ,
        path_too_dense: state.path_too_dense.load(Ordering::Relaxed),
        preview,
    }
}

/// Display points for a preview, at most `MAX_PREVIEW_POINTS`.
/// A built-in pattern repeats every 4 s (its phase runs at a quarter turn a
/// second), so this many frames at 25 fps show all of it.
const PATTERN_PREVIEW_FRAMES: usize = 100;

/// `GET /api/media/preview?pattern=`: a built-in pattern, before effects,
/// scene geometry and the output filter.
fn pattern_preview(kind: &str, first: usize, count: usize, max: usize) -> Result<serde_json::Value, String> {
    let pattern: PatternKind = serde_json::from_value(kind.into()).map_err(|_| "no such pattern")?;
    pattern.built_in_name().ok_or("no such pattern")?;
    let frames: Vec<Vec<PreviewPoint>> = (first.min(PATTERN_PREVIEW_FRAMES)..PATTERN_PREVIEW_FRAMES)
        .take(count.clamp(1, MEDIA_PREVIEW_FRAMES))
        .map(|f| generate_pattern(pattern, f as f32 / PATTERN_PREVIEW_FRAMES as f32))
        .map(|pts| preview_points(&crate::media::down_sample(&pts, max.clamp(2, 1_000))))
        .collect();
    Ok(serde_json::json!({
        "pattern": pattern,
        "source": true,
        "frame": first,
        "total": PATTERN_PREVIEW_FRAMES,
        "frames": frames,
    }))
}

fn preview_points(frame: &[LaserPoint]) -> Vec<PreviewPoint> {
    let stride = frame.len().div_ceil(MAX_PREVIEW_POINTS).max(1);
    frame
        .iter()
        .step_by(stride)
        .map(|p| {
            let lit = is_lit(p);
            let dim = |c: u16| -> u8 { (((c as u32 * p.intensity as u32) / 65535) * 255 / 65535) as u8 };
            PreviewPoint {
                x: p.x,
                y: p.y,
                r: if lit { dim(p.r) } else { 0 },
                g: if lit { dim(p.g) } else { 0 },
                b: if lit { dim(p.b) } else { 0 },
                lit,
            }
        })
        .collect()
}

fn flight_engine_context(state: &AppState) -> serde_json::Value {
    let live = state.live_snapshot();
    let events: Vec<serde_json::Value> = state
        .events
        .try_lock()
        .ok()
        .map(|log| {
            log.since(0)
                .into_iter()
                .rev()
                .take(40)
                .map(|e| {
                    serde_json::json!({
                        "unix_ms": e.unix_ms,
                        "source": format!("{:?}", e.source),
                        "kind": e.kind,
                        "message": e.message,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    crate::flight::redact_value(serde_json::json!({
        "allow_usb": state.allow_usb,
        "output_state": format!("{:?}", state.safety.output_state()),
        "frame_build_us": {
            "last": state.frame_build_us_last.load(Ordering::Relaxed),
            "max": state.frame_build_us_max.load(Ordering::Relaxed),
        },
        "live": live,
        "events": events,
        "physical": state.flight.physical(),
        "app_version": crate::flight::app_version(),
        "build_sha": crate::flight::build_sha(),
        "platform": crate::flight::platform_label(),
        "note": "Physical safety is never inferred from software or USB state.",
    }))
}

fn spawn_flight_sampler(state: Arc<AppState>) {
    std::thread::Builder::new()
        .name("flight-sampler".into())
        .spawn(move || {
            let mut prev = None;
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let (cpu, rss) = crate::flight::sample_process(&mut prev);
                state.flight.set_system_sample(cpu, rss);
                let output_state = match state.safety.output_state() {
                    OutputState::Disarmed => "disarmed",
                    OutputState::Armed => "armed",
                    OutputState::LaserOn => "laser_on",
                };
                let (op_mode, pps) = match state.inner.try_lock() {
                    Ok(inner) => {
                        let mode = match inner.op_mode {
                            OperatorMode::Show => "show",
                            OperatorMode::Burn => "burn",
                        };
                        (mode.to_string(), inner.pps)
                    }
                    Err(_) => ("unknown".into(), 0),
                };
                let usb_connected = state.usb.try_lock().map(|u| u.status().connected).unwrap_or(false);
                state.flight.push_sample(crate::flight::FlightSample {
                    unix_ms: crate::flight::now_ms(),
                    output_state: output_state.into(),
                    op_mode,
                    pps,
                    point_count: 0,
                    est_fps: 0.0,
                    frame_build_us: state.frame_build_us_last.load(Ordering::Relaxed),
                    heartbeat_age_ms: state.heartbeat_age().as_millis() as u64,
                    allow_usb: state.allow_usb,
                    usb_connected,
                    cpu_pct: cpu,
                    rss_bytes: rss,
                });
            }
        })
        .ok();
}

fn json_error(stream: &mut TcpStream, status: &str, msg: &str) -> std::io::Result<()> {
    send_json_status(stream, status, &serde_json::json!({ "error": msg }))
}

fn handle_flight_event(stream: &mut TcpStream, state: &AppState, body: &[u8]) -> std::io::Result<()> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return json_error(stream, "400 Bad Request", "invalid JSON");
    };
    let kind = v.get("kind").and_then(|x| x.as_str()).unwrap_or("ui");
    let message = v.get("message").and_then(|x| x.as_str()).unwrap_or("");
    let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("ui");
    let slider = if kind == "slider" {
        let control = v
            .get("control")
            .and_then(|x| x.as_str())
            .unwrap_or(message)
            .to_string();
        let value = v.get("value").and_then(|x| x.as_f64()).unwrap_or(0.0);
        Some(crate::flight::SliderAgg {
            control,
            start: value,
            end: value,
            min: value,
            max: value,
            duration_ms: 0,
        })
    } else {
        None
    };
    let accepted = state.flight.try_push_event(crate::flight::FlightEvent {
        unix_ms: crate::flight::now_ms(),
        source: crate::flight::redact_text(source),
        kind: crate::flight::redact_text(kind),
        message: crate::flight::redact_text(message),
        slider,
    });
    if (kind == "error" || kind == "crash") && state.flight.note_frontend_error() {
        state.flight.capture_fault("frontend", message, flight_engine_context(state));
    }
    send_json(stream, &serde_json::json!({ "accepted": accepted, "status": state.flight.status() }))
}

fn handle_flight_draft(stream: &mut TcpStream, state: &AppState, body: &[u8]) -> std::io::Result<()> {
    let v = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::json!({}));
    let reason = v.get("reason").and_then(|x| x.as_str()).unwrap_or("operator report");
    let trigger = v.get("trigger").and_then(|x| x.as_str()).unwrap_or("operator");
    if let Some(fault_id) = v.get("fault_snapshot_id").and_then(|x| x.as_str()) {
        let Some(snap) = state.flight.fault_by_id(fault_id) else {
            return json_error(stream, "404 Not Found", "unknown fault snapshot");
        };
        let (token, _) = state.flight.open_draft("selected incident", &snap.trigger, snap.engine.clone());
        state.flight.replace_draft(&token, snap.clone());
        return send_json(
            stream,
            &serde_json::json!({
                "token": token,
                "snapshot": snap,
                "frozen_at_unix_ms": snap.frozen_at_unix_ms,
            }),
        );
    }
    let (token, snap) = state.flight.open_draft(reason, trigger, flight_engine_context(state));
    send_json(
        stream,
        &serde_json::json!({
            "token": token,
            "snapshot": snap,
            "frozen_at_unix_ms": snap.frozen_at_unix_ms,
        }),
    )
}

fn handle_flight_physical(stream: &mut TcpStream, state: &AppState, body: &[u8]) -> std::io::Result<()> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return json_error(stream, "400 Bad Request", "invalid JSON");
    };
    let source = v.get("source").and_then(|x| x.as_str()).unwrap_or("operator").to_string();
    let observation = v.get("observation").and_then(|x| x.as_str()).unwrap_or("").to_string();
    let note = v.get("note").and_then(|x| x.as_str()).map(|s| s.to_string());
    let timestamp = v.get("timestamp_unix_ms").and_then(|x| x.as_u64());
    if observation.trim().is_empty() && note.as_deref().unwrap_or("").trim().is_empty() {
        return json_error(stream, "400 Bad Request", "observation is required");
    }
    state.flight.set_physical_full(source, observation, note, timestamp);
    send_json(stream, &state.flight.physical())
}

fn handle_report_save(stream: &mut TcpStream, state: &AppState, body: &[u8]) -> std::io::Result<()> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return json_error(stream, "400 Bad Request", "invalid JSON");
    };
    let req = save_request_from_json(&v);
    match state.flight.save_request(req, flight_engine_context(state)) {
        Ok(report) => send_json(stream, &report),
        Err(e) => {
            let status = if e.contains("pinned") || e.contains("full") {
                "507 Insufficient Storage"
            } else {
                "400 Bad Request"
            };
            json_error(stream, status, &e)
        }
    }
}

fn save_request_from_json(v: &serde_json::Value) -> crate::flight::SaveRequest {
    crate::flight::SaveRequest {
        title: v.get("title").and_then(|x| x.as_str()).unwrap_or("Bug report").to_string(),
        description: v.get("description").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        expected: v.get("expected").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        frequency: v.get("frequency").and_then(|x| x.as_str()).unwrap_or("").to_string(),
        impact: v.get("impact").and_then(|x| x.as_str()).unwrap_or("minor").to_string(),
        screenshot_approved: v.get("screenshot_approved").and_then(|x| x.as_bool()).unwrap_or(false),
        snapshot_token: v.get("snapshot_token").and_then(|x| x.as_str()).map(|s| s.to_string()),
        fault_snapshot_id: v
            .get("fault_snapshot_id")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string())
            .or_else(|| {
                if v.get("use_fault_snapshot").and_then(|x| x.as_bool()).unwrap_or(false) {
                    Some(String::new())
                } else {
                    None
                }
            }),
        screenshot_b64: v.get("screenshot_b64").and_then(|x| x.as_str()).map(|s| s.to_string()),
        screenshot_mime: v.get("screenshot_mime").and_then(|x| x.as_str()).map(|s| s.to_string()),
    }
}

fn handle_report_preview(stream: &mut TcpStream, state: &AppState, body: &[u8]) -> std::io::Result<()> {
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(body) else {
        return json_error(stream, "400 Bad Request", "invalid JSON");
    };
    let req = save_request_from_json(&v);
    match state.flight.preview_support(&req, flight_engine_context(state)) {
        Ok(text) => send_json(stream, &serde_json::json!({ "text": text })),
        Err(e) => json_error(stream, "400 Bad Request", &e),
    }
}

fn report_id_and_action(path: &str) -> Option<(String, Option<String>)> {
    let rest = path.strip_prefix("/api/reports/")?;
    if rest.is_empty() {
        return None;
    }
    if let Some((id, action)) = rest.split_once('/') {
        Some((id.to_string(), Some(action.to_string())))
    } else {
        Some((rest.to_string(), None))
    }
}

fn handle_report_get(stream: &mut TcpStream, state: &AppState, path: &str) -> std::io::Result<()> {
    let Some((id, action)) = report_id_and_action(path) else {
        return json_error(stream, "404 Not Found", "unknown report");
    };
    match action.as_deref() {
        None => match state.flight.get_report(&id) {
            Ok(report) => send_json(stream, &report),
            Err(e) => json_error(stream, "404 Not Found", &e),
        },
        Some("support") => match state.flight.support_text(&id) {
            Ok(text) => send_json(stream, &serde_json::json!({ "id": id, "text": text })),
            Err(e) => json_error(stream, "404 Not Found", &e),
        },
        Some(_) => json_error(stream, "404 Not Found", "unknown report action"),
    }
}

fn handle_report_post(stream: &mut TcpStream, state: &AppState, path: &str, body: &[u8]) -> std::io::Result<()> {
    let Some((id, action)) = report_id_and_action(path) else {
        return json_error(stream, "404 Not Found", "unknown report");
    };
    let v = serde_json::from_slice::<serde_json::Value>(body).unwrap_or(serde_json::json!({}));
    match action.as_deref() {
        Some("pin") => {
            let pinned = v.get("pinned").and_then(|x| x.as_bool()).unwrap_or(true);
            match state.flight.set_pinned(&id, pinned) {
                Ok(meta) => send_json(stream, &meta),
                Err(e) => json_error(stream, "400 Bad Request", &e),
            }
        }
        Some("sent") => {
            let sent = v.get("sent").and_then(|x| x.as_bool()).unwrap_or(true);
            match state.flight.set_sent(&id, sent) {
                Ok(meta) => send_json(stream, &meta),
                Err(e) => json_error(stream, "400 Bad Request", &e),
            }
        }
        Some("delete") => match state.flight.delete_report(&id) {
            Ok(()) => send_json(stream, &serde_json::json!({ "deleted": id })),
            Err(e) => json_error(stream, "400 Bad Request", &e),
        },
        _ => json_error(stream, "404 Not Found", "unknown report action"),
    }
}

fn send_json<T: Serialize>(stream: &mut TcpStream, value: &T) -> std::io::Result<()> {
    send_json_status(stream, "200 OK", value)
}

/// T288: nothing was changed. `light` holds the numbers for the question.
fn send_ask_first(stream: &mut TcpStream, ask: &crate::inputs::AskFirst) -> std::io::Result<()> {
    send_json_status(stream, "409 Conflict", &serde_json::json!({ "error": ask.message(), "light": ask }))
}

fn send_json_status<T: Serialize>(stream: &mut TcpStream, status: &str, value: &T) -> std::io::Result<()> {
    let json = serde_json::to_vec(value).unwrap_or_default();
    send_response(stream, status, "application/json", &json)
}

/// 423 Locked with a JSON reason: the cube is PAUSED.
fn send_locked(stream: &mut TcpStream, reason: &str) -> std::io::Result<()> {
    let body = serde_json::to_vec(&serde_json::json!({ "error": reason, "paused": true, "locked": true })).unwrap_or_default();
    send_response(stream, "423 Locked", "application/json", &body)
}

fn send_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(header.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::effects::EffectLayer;

    const PORT: u16 = 8765;

    /// Read one HTTP response. Windows can raise WSAECONNRESET after the server
    /// sends `Connection: close` and drops the socket, even when the body already
    /// arrived, so a reset after bytes is treated as EOF.
    fn read_http_response(stream: &mut TcpStream) -> String {
        use std::io::{ErrorKind, Read};
        stream.set_read_timeout(Some(Duration::from_secs(5))).ok();
        let mut raw = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            if http_response_complete(&raw) {
                break;
            }
            match stream.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e)
                    if matches!(
                        e.kind(),
                        ErrorKind::ConnectionReset | ErrorKind::ConnectionAborted | ErrorKind::UnexpectedEof
                    ) =>
                {
                    if raw.is_empty() {
                        panic!("HTTP read failed before any response bytes: {e}");
                    }
                    break;
                }
                Err(e) => panic!("HTTP read failed: {e}"),
            }
        }
        String::from_utf8_lossy(&raw).into_owned()
    }

    fn http_response_complete(raw: &[u8]) -> bool {
        let Ok(text) = std::str::from_utf8(raw) else {
            return false;
        };
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            return false;
        };
        let Some(len) = head.lines().find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        }) else {
            return false;
        };
        body.len() >= len
    }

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

    /// T34: a Show frame stalled on one coordinate is blanked by the default
    /// Show guard (10 ms), stays blanked across later frames while the stall
    /// lasts, and the beam lights again as soon as it moves.
    #[test]
    fn show_frame_stalled_on_one_coordinate_is_blanked_then_recovers() {
        let state = AppState::new(false, 0);
        go_live(&state);
        assert_eq!(state.safety.burn_motion(), None, "Show mode, no burn job");
        let pps = 25_000;
        let mut filter = SafetyFilter::new(state.safety.clone());
        let stalled = |n: usize| -> Vec<LaserPoint> { (0..n).map(|_| LaserPoint::new(0.2, 0.1, 65535, 65535, 65535, 65535)).collect() };
        let allowed = (pps as f32 * 0.010).ceil() as usize; // 10 ms of points

        let mut f1 = stalled(1_000);
        filter.apply(&mut f1, pps);
        let lit1 = f1.iter().filter(|p| is_lit(p)).count();
        assert!(lit1 <= allowed, "first stalled frame: {lit1} lit, limit {allowed}");
        assert!(lit1 > 0, "the first 10 ms may draw");

        let mut f2 = stalled(1_000);
        filter.apply(&mut f2, pps);
        assert_eq!(f2.iter().filter(|p| is_lit(p)).count(), 0, "a stall that carries into the next frame stays blanked");

        let mut moving: Vec<LaserPoint> = (0..1_000)
            .map(|i| { let a = i as f32 / 1_000.0 * std::f32::consts::TAU; LaserPoint::new(0.3 * a.cos(), 0.3 * a.sin(), 65535, 65535, 65535, 65535) })
            .collect();
        filter.apply(&mut moving, pps);
        assert!(moving.iter().filter(|p| is_lit(p)).count() >= 990, "a moving Show frame lights again");
        assert!(state.safety.telemetry().dwell_blanked_points as usize >= 2_000 - allowed);
    }

    fn go_live(state: &AppState) {
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::Armed);
        state.laser_on();
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    /// Gate 3 gap: with a slow burn running, `/api/state` held `inner` while it
    /// built a 385k-point frame and the watchdog disarmed at 2.06 s. Hold
    /// `inner` (and then `usb`) for 3 s and require the disarm at the
    /// watchdog timeout plus one poll.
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
        for path in ["/api/config", "/api/unlock", "/api/arm", "/api/heartbeat", "/api/usb/connect", "/api/media", "/api/motion", "/api/cue_media", "/api/clip"] {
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
        let err = run_server(0, true, Default::default(), &["100.123.118.113:8765".to_string()], None, None, false, None, true, false, None, None, Default::default(), None, None, None, None).unwrap_err();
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

    /// Filtered output of the active pattern, as the USB samples the cube would get.
    fn output_samples(state: &AppState) -> Vec<String> {
        use laser_dac::protocols::lasercube_usb::Sample;
        let prior = state.safety.output_state();
        state.safety.set_output_state(OutputState::LaserOn);
        let (pattern, pps) = {
            let inner = state.inner.lock().unwrap();
            (inner.pattern, inner.pps)
        };
        let mut pts = generate_pattern(pattern, 0.25);
        let mut filter = crate::safety::SafetyFilter::new(state.safety.clone());
        filter.apply(&mut pts, pps);
        state.safety.set_output_state(prior);
        pts.iter().map(|p| format!("{:?}", Sample::from(p))).collect()
    }

    #[test]
    fn every_safety_field_change_is_logged_with_its_values() {
        let a = SafetyConfig::default();
        let log = |b: &SafetyConfig| describe_config_change(&a, 25_000, PatternKind::Blank, b, 25_000, PatternKind::Blank).join(" · ");
        let mut b = a.clone();
        b.keystone = Some(crate::safety::Keystone { tl: [-0.9, 0.9], ..crate::safety::Keystone::identity() });
        assert!(log(&b).starts_with("Keystone off → (-0.90, 0.90)"), "{}", log(&b));
        let mut b = a.clone();
        (b.bow_x, b.flat_field_half_angle_deg) = (-0.1, 25.0);
        assert_eq!(log(&b), "Bow X 0.00 → -0.10 · Wide angle 0.00 → 25.00");
        let mut b = a.clone();
        b.path_timing.blanking_shift = 4;
        assert!(log(&b).contains("Blanking offset 0 (R 0 G 0 B 0) → 4"), "{}", log(&b));
        let mut b = a.clone();
        b.attenuation_zones = vec![crate::safety::AttenuationZone { label: "front".into(), x_min: -0.5, x_max: 0.5, y_min: -0.5, y_max: 0.0, factor: 0.2 }];
        assert_eq!(log(&b), "Dim zones none → front 20% at [X -0.50 to 0.50, Y -0.50 to 0.00]");
        let mut b = a.clone();
        b.keep_out_masks = vec![crate::safety::ZoneRect { label: "door".into(), x_min: 0.1, x_max: 0.3, y_min: -0.1, y_max: 0.2 }];
        assert_eq!(log(&b), "Keep-out masks none → door [X 0.10 to 0.30, Y -0.10 to 0.20]");
    }

    #[test]
    fn a_crashed_show_comes_back_only_on_restore_and_disarmed() {
        let dir = std::env::temp_dir().join(format!("lc-autosave-server-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let a = AppState::new(false, 0);
        a.open_autosave(dir.clone());
        let mut cfg = a.safety.config();
        cfg.keep_out_masks = vec![crate::safety::ZoneRect { label: "door".into(), x_min: 0.1, x_max: 0.3, y_min: -0.1, y_max: 0.2 }];
        a.safety.set_config(cfg);
        a.autosave_now();

        let b = AppState::new(false, 0);
        b.open_autosave(dir.clone());
        assert!(b.safety.config().keep_out_masks.is_empty(), "nothing loads by itself");
        b.safety.set_output_state(OutputState::LaserOn);
        b.autosave_decide_by(EventSource::Ui, AutosaveAction::Restore).unwrap();
        assert_eq!(b.safety.output_state(), OutputState::Disarmed);
        assert_eq!(b.safety.config().keep_out_masks.len(), 1);
        assert!(b.autosave_decide_by(EventSource::Ui, AutosaveAction::Restore).is_err(), "only once");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn show_file_round_trip_restores_the_same_output_bytes_and_stays_disarmed() {
        let a = AppState::new(false, 0);
        let mut cfg = a.safety.config();
        cfg.brightness_cap = 0.37;
        cfg.flip_x = true;
        cfg.scale_x = 0.8;
        cfg.offset_y = 0.1;
        cfg.y_min = -0.2;
        cfg.color_balance.g.max = 0.5;
        cfg.color_balance.b.gamma = 2.0;
        cfg.keep_out_masks = vec![crate::safety::ZoneRect { label: "door".into(), x_min: 0.1, x_max: 0.3, y_min: -0.1, y_max: 0.2 }];
        a.safety.set_config(cfg);
        {
            let mut inner = a.inner.lock().unwrap();
            inner.cues[2].label = "Opening fan".into();
            inner.pps = a.usb.lock().unwrap().set_pps(20_000);
        }
        a.trigger_cue_by(EventSource::Ui, 3);
        let file = serde_json::to_vec_pretty(&a.export_show("Round trip", "2026-12-17 14:50:00Z")).unwrap();

        let b = AppState::new(false, 0);
        b.safety.set_output_state(OutputState::LaserOn);
        b.load_show(EventSource::Ui, ShowFile::parse(&file).unwrap()).unwrap();
        assert_eq!(b.safety.output_state(), OutputState::Disarmed, "loading a show must disarm");

        let (ea, eb) = (a.export_show("x", "t"), b.export_show("x", "t"));
        assert_eq!(serde_json::to_value(&ea).unwrap(), serde_json::to_value(&eb).unwrap());
        assert_eq!(eb.cues[2].label, "Opening fan");
        assert_eq!(eb.active_cue, 3);
        let (oa, ob) = (output_samples(&a), output_samples(&b));
        assert!(!oa.is_empty());
        assert_eq!(oa, ob, "same output bytes after load");
        // And they differ from a fresh engine, so the comparison means something.
        assert_ne!(oa, output_samples(&AppState::new(false, 0)));
    }

    #[test]
    fn a_bad_show_file_changes_nothing() {
        let s = AppState::new(false, 0);
        let before = serde_json::to_value(s.export_show("x", "t")).unwrap();
        assert!(ShowFile::parse(br#"{"format":"lasercube-show","version":9}"#).is_err());
        let mut bad = s.export_show("x", "t");
        bad.cues[0].id = bad.cues[1].id;
        assert!(s.load_show(EventSource::Ui, bad).is_err());
        assert_eq!(serde_json::to_value(s.export_show("x", "t")).unwrap(), before);
    }

    #[test]
    fn show_names_decode_from_the_query() {
        assert_eq!(percent_decode("Club+night%20%231"), "Club night #1");
        assert_eq!(percent_decode("50%"), "50%");
    }

    #[test]
    fn video_clip_load_stays_disarmed_and_stores_the_item() {
        let state = AppState::new(false, 0);
        let bytes = crate::video_clip::fixture_llvclip();
        let data = {
            const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut s = String::new();
            for chunk in bytes.chunks(3) {
                let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
                for i in 0..4 {
                    if i <= chunk.len() {
                        s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                    } else {
                        s.push('=');
                    }
                }
            }
            s
        };
        let before = state.safety.output_state();
        let dimmer = state.safety.brightness_cap();
        state.clip_request(
            EventSource::Ui,
            ClipRequest {
                action: "load".into(),
                files: vec![ClipFile { name: "logo.llvclip".into(), data }],
                fps: Some(25.0),
                playback: None,
                framing: None,
            },
        );
        let clip = build_state_response(&state).clip.expect("video clip loaded");
        assert_eq!((clip.frames, clip.fps), (2, 10.0));
        assert_eq!(state.safety.output_state(), before);
        assert_eq!(state.safety.brightness_cap(), dimmer);
        let list = state.media_list().unwrap();
        assert_eq!(list.items.len(), 1);
        assert_eq!(list.items[0].kind, "Video");
        state.clip_request(
            EventSource::Ui,
            ClipRequest { action: "play".into(), files: vec![], fps: None, playback: None, framing: None },
        );
        assert_eq!(state.inner.lock().unwrap().pattern, PatternKind::Clip);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    #[test]
    fn state_reports_osc_bind_failure() {
        let state = AppState::new(false, 0);
        let v = serde_json::to_value(build_state_response(&state)).unwrap();
        assert_eq!(v["osc_error"], serde_json::Value::Null);
        assert_eq!(v["osc_listening"], false);
        state.inner.lock().unwrap().osc_error =
            Some("OSC receiver failed to bind 127.0.0.1:9000: Address already in use".into());
        let v = serde_json::to_value(build_state_response(&state)).unwrap();
        assert!(v["osc_error"].as_str().unwrap().contains("failed to bind"));
    }

    #[test]
    fn config_and_live_expose_color_balance() {
        use crate::safety::{ChannelBalance, ColorBalance};

        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten().take(3) {
                let _ = handle_connection(stream, &srv_state, port, &[]);
            }
        });

        let req = |method: &str, path: &str, body: Option<&str>| -> serde_json::Value {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = match body {
                Some(b) => format!(
                    "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                ),
                None => format!(
                    "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
                ),
            };
            s.write_all(raw.as_bytes()).unwrap();
            let out = read_http_response(&mut s);
            let json_part = out.split("\r\n\r\n").nth(1).unwrap();
            serde_json::from_str(json_part).unwrap()
        };

        // 1. GET /api/config returns default identity color_balance
        let cfg0 = req("GET", "/api/config", None);
        assert_eq!(cfg0["safety"]["color_balance"]["g"]["min"].as_f64(), Some(0.0));
        assert_eq!(cfg0["safety"]["color_balance"]["g"]["max"].as_f64(), Some(1.0));
        assert_eq!(cfg0["safety"]["color_balance"]["g"]["gamma"].as_f64(), Some(1.0));

        // 2. POST /api/config updates color_balance
        let mut safety = state.safety.config();
        safety.color_balance = ColorBalance {
            r: ChannelBalance::default(),
            g: ChannelBalance { min: 0.15, max: 0.9, gamma: 1.2 },
            b: ChannelBalance::default(),
        };
        let payload = serde_json::json!({ "safety": safety }).to_string();
        let after = req("POST", "/api/config", Some(&payload));
        assert!((after["safety"]["color_balance"]["g"]["min"].as_f64().unwrap() - 0.15).abs() < 1e-5);
        assert!((after["safety"]["color_balance"]["g"]["max"].as_f64().unwrap() - 0.90).abs() < 1e-5);

        // 3. GET /api/live includes the active color_balance and omits cam when unset
        let live = req("GET", "/api/live", None);
        assert!((live["color_balance"]["g"]["min"].as_f64().unwrap() - 0.15).abs() < 1e-5);
        assert!((live["color_balance"]["g"]["gamma"].as_f64().unwrap() - 1.20).abs() < 1e-5);
        assert!(live.get("cam").is_none(), "cam must be absent when --camwatch-log is unset");
    }

    /// T179: bad values over the API are held in range or refused, as for the
    /// other geometry settings, and leave the output state alone.
    #[test]
    fn bow_and_wide_angle_are_bounded_over_the_api() {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = handle_connection(stream, &srv_state, port, &[]);
            }
        });
        // Sends the running config with the three values written in as given.
        let post = |x: &str, y: &str, deg: &str| {
            let mut v = serde_json::to_value(state.safety.config()).unwrap();
            for k in ["bow_x", "bow_y", "flat_field_half_angle_deg"] {
                v[k] = serde_json::json!(k);
            }
            let b = serde_json::json!({ "safety": v }).to_string();
            let b = b.replace(":\"bow_x\"", &format!(":{x}")).replace(":\"bow_y\"", &format!(":{y}"));
            let b = b.replace(":\"flat_field_half_angle_deg\"", &format!(":{deg}"));
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!(
                "POST /api/config HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                b.len()
            );
            s.write_all(raw.as_bytes()).unwrap();
            let ok = read_http_response(&mut s).starts_with("HTTP/1.1 200");
            let c = state.safety.config();
            (ok, c.bow_x, c.bow_y, c.flat_field_half_angle_deg)
        };
        assert_eq!(post("-0.1", "0.2", "25"), (true, -0.1, 0.2, 25.0));
        assert_eq!(post("-7", "7", "90"), (true, -0.25, 0.25, 35.0));
        assert_eq!(post("0.1", "1e300", "-5"), (true, 0.1, 0.0, 0.0), "too big for the field reads as infinite");
        for bad in ["NaN", "1e999", "null", "\"x\""] {
            assert_eq!(post(bad, "0", "0"), (false, 0.1, 0.0, 0.0), "{bad} is refused, nothing changes");
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    #[test]
    fn every_built_in_cue_builds_within_the_frame_budget() {
        // T45: frame build + safety filter, best of 15 runs per cue so a busy CI
        // box doesn't fail it; a real regression is slow on every run.
        let state = AppState::new(false, 0);
        state.safety.set_output_state(OutputState::LaserOn);
        let ids: Vec<usize> = state.inner.lock().unwrap().cues.iter().map(|c| c.id).collect();
        let mut report = Vec::new();
        for id in ids {
            state.trigger_cue_by(EventSource::Ui, id);
            let mut best = Duration::MAX;
            let mut points = 0;
            for _ in 0..15 {
                let t0 = Instant::now();
                let (mut raw, pps) = state.current_raw_frame();
                let mut filter = SafetyFilter::new(state.safety.clone());
                filter.apply(&mut raw, pps);
                best = best.min(t0.elapsed());
                points = raw.len();
            }
            report.push(format!("cue {id}: {points} pts {} us", best.as_micros()));
            assert!(best <= FRAME_BUILD_BUDGET, "cue {id} took {best:?} (> {FRAME_BUILD_BUDGET:?})");
        }
        eprintln!("frame build budget: {}", report.join(", "));
    }
    #[test]
    fn watchdog_worst_case_trip_is_within_spec_of_the_last_heartbeat_sent() {
        // T63: Nick's session measured 1.51 s after heartbeats stopped, and the
        // last heartbeat may have been sent a full interval before that.
        // T51: the spec is checked exactly on the engine's own timing budget
        // (no wall clock), so a busy CI box cannot fail it.
        const { assert!(WATCHDOG_TIMEOUT.as_millis() + HEARTBEAT_INTERVAL.as_millis() + WATCHDOG_POLL.as_millis() < WATCHDOG_SPEC.as_millis()) };
        // Smallest heartbeat age (whole ms) that trips the watchdog.
        let trip_ms = (0..WATCHDOG_SPEC.as_millis() as u64).find(|&ms| watchdog_expired(Duration::from_millis(ms))).expect("watchdog never trips");
        assert!(!watchdog_expired(Duration::from_millis(trip_ms - 1)));
        // Worst case after the last heartbeat SENT: one heartbeat interval in
        // flight, the tripping age plus the 1 ms truncation of heartbeat_age,
        // and one full poll period before the watchdog thread looks.
        let worst = HEARTBEAT_INTERVAL + Duration::from_millis(trip_ms + 1) + WATCHDOG_POLL;
        assert!(worst <= WATCHDOG_SPEC, "worst-case trip {worst:?} after the last heartbeat sent");
        // ...and 4 heartbeats can still be lost without a false blackout.
        assert!(!watchdog_expired(HEARTBEAT_INTERVAL * 4));
        assert!(WATCHDOG_TIMEOUT > HEARTBEAT_INTERVAL * 4);
    }
    #[test]
    fn watchdog_thread_trips_on_the_wall_clock() {
        // The real thread and atomics, timed on the wall clock. The exact spec is
        // proven above; here a scheduling allowance absorbs CI jitter (macOS
        // runners overshoot sleeps by several ms; with every core busy the soak
        // saw 250 ms), so only a real regression (missed trip, or a trip far
        // past the timeout) fails.
        const SCHED_ALLOWANCE: Duration = Duration::from_millis(600);
        let state = AppState::new(false, 0);
        go_live(&state);
        let received = Instant::now();
        state.touch_heartbeat();
        spawn_watchdog(state.clone());
        while state.safety.is_armed() && received.elapsed() < Duration::from_secs(3) {
            std::thread::sleep(Duration::from_millis(1));
        }
        let took = received.elapsed();
        assert!(!state.safety.is_armed(), "never disarmed");
        assert!(took > WATCHDOG_TIMEOUT, "tripped early: {took:?}");
        assert!(took <= WATCHDOG_TIMEOUT + WATCHDOG_POLL + SCHED_ALLOWANCE, "tripped late: {took:?}");
    }
    #[test]
    fn flicker_warning_tracks_points_per_frame() {
        assert_eq!(frame_rate_hz(25_000, 500), 50.0);
        assert_eq!(frame_rate_hz(25_000, 1250), 20.0);
        assert!(frame_rate_hz(25_000, 1251) < FLICKER_WARN_HZ);
        assert!(frame_rate_hz(25_000, 1250) >= FLICKER_WARN_HZ);
        assert_eq!(frame_rate_hz(25_000, 0), 25_000.0);
        // The live state reports the flag with est_fps.
        let st = AppState::new(false, 0);
        let r = build_state_response(&st);
        assert_eq!(r.flicker_warn, r.est_fps < FLICKER_WARN_HZ);
        assert!(!r.flicker_warn, "built-in default cue must not flicker ({} Hz)", r.est_fps);
    }

    #[test]
    fn framing_outline_is_visible_on_the_wire_and_never_above_the_dimmer() {
        // T64: Nick's run sent green 6/255 (5% framing x 50% dimmer).
        use laser_dac::protocols::lasercube_usb::Sample;
        let peak_green = |dimmer: f32| -> u8 {
            let state = AppState::new(false, 0);
            state.safety.set_dimmer(dimmer);
            state.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
            {
                let mut inner = state.inner.lock().unwrap();
                inner.burn.gate_confirmed = true;
                inner.burn.start_framing().unwrap();
            }
            state.safety.set_output_state(OutputState::LaserOn);
            let (mut raw, pps) = state.current_raw_frame();
            SafetyFilter::new(state.safety.clone()).apply(&mut raw, pps);
            raw.iter().map(|p| Sample::from(p).to_bytes()[1]).max().unwrap()
        };
        assert!(peak_green(0.5) >= 26, "framing at 50% dimmer = {}", peak_green(0.5));
        assert_eq!(peak_green(0.5), 31);
        // At or below the framing level the dimmer wins: same byte as Show at that dimmer.
        assert_eq!(peak_green(0.10), 26);
        assert_eq!(peak_green(0.05), 13);
        assert_eq!(peak_green(0.0), 0);
        for d in [0.0, 0.05, 0.10, 0.12, 0.5, 1.0] {
            assert_eq!(framing_green_byte(0.12, d), peak_green(d), "dimmer {d}");
        }
    }
    #[test]
    fn locked_cube_refuses_arm_and_laser_on_but_simulator_does_not() {
        let dir = std::env::temp_dir().join(format!("lc-paused-guard-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::pause::cli(&dir, "set", Some("DAVE"), Some("maintenance"), false).unwrap();
        let usb = AppState::new(true, 0);
        *usb.pause_dir.lock().unwrap() = Some(dir.clone());
        let e = usb.refuse_if_paused("ARM").unwrap_err();
        assert!(e.starts_with("ARM refused: Hardware locked by DAVE at ") && e.ends_with(": maintenance"), "{e}");
        assert!(usb.refuse_if_paused("LASER ON").is_err());
        assert!(usb.live_snapshot().paused.unwrap().starts_with("Hardware locked by DAVE"));
        // Simulator: never locked, whatever the file says.
        let sim = AppState::new(false, 0);
        *sim.pause_dir.lock().unwrap() = Some(dir.clone());
        assert!(sim.refuse_if_paused("ARM").is_ok());
        assert_eq!(sim.live_snapshot().paused, None);
        // Cleared: allowed again.
        crate::pause::cli(&dir, "clear", Some("DAVE"), None, false).unwrap();
        assert!(usb.refuse_if_paused("ARM").is_ok());
        // Fail-safe: deleted or corrupt counts as locked; the simulator still runs.
        std::fs::remove_file(dir.join(crate::pause::PAUSE_FILE)).unwrap();
        assert!(usb.refuse_if_paused("ARM").unwrap_err().contains("no lock file"));
        std::fs::write(dir.join(crate::pause::PAUSE_FILE), "{garbage").unwrap();
        assert!(usb.refuse_if_paused("ARM").unwrap_err().contains("can't be read"));
        assert!(sim.refuse_if_paused("ARM").is_ok());
        // An origin/main lock (from the background watcher) refuses too, and a
        // pending first check counts as locked.
        crate::pause::cli(&dir, "clear", Some("DAVE"), None, false).unwrap();
        *usb.origin_lock.lock().unwrap() = crate::pause::OriginLock::Pending;
        assert!(usb.refuse_if_paused("ARM").unwrap_err().contains("checking origin/main"));
        *usb.origin_lock.lock().unwrap() = crate::pause::OriginLock::Unknown("offline".into());
        assert!(usb.refuse_if_paused("ARM").is_ok(), "an unreachable origin does not lock");
        *usb.origin_lock.lock().unwrap() = crate::pause::OriginLock::Locked(crate::pause::LockSource::OriginSet {
            set_at: "2026-12-18 09:00:00Z".into(),
            set_by: "MICKEY".into(),
            reason: String::new(),
        });
        assert!(usb.refuse_if_paused("LASER ON").unwrap_err().contains("Hardware locked on origin/main by MICKEY"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn t282_a_live_speed_edit_goes_on_from_where_the_picture_is() {
        let state = AppState::new(false, 0);
        // Ten hours in: a plain speed change would jump by hundreds of turns.
        let long_ago = Instant::now().checked_sub(Duration::from_secs(36_000));
        if let Some(t) = long_ago {
            state.inner.lock().unwrap().start_time = t;
        }
        state.trigger_cue_by(EventSource::Ui, 2);
        state.set_cue_effects(EventSource::Ui, 2, vec![EffectLayer::Rotate { speed: 0.25 }]).unwrap();
        let turn = |state: &AppState| {
            let inner = state.inner.lock().unwrap();
            let u = inner.active_effects()[0];
            (inner.start_time.elapsed().as_secs_f64() * u.layer.speed() as f64 + u.phase).rem_euclid(1.0)
        };
        let before = turn(&state);
        state.set_cue_effects(EventSource::Ui, 2, vec![EffectLayer::Rotate { speed: 0.26 }]).unwrap();
        let moved = (turn(&state) - before).rem_euclid(1.0);
        assert!(moved < 0.2 || moved > 0.999, "jumped {moved} of a turn");

        // In Blind the same edit is staged; Apply goes on from the live picture.
        state.blind_enter_by(EventSource::Ui);
        let t = state.inner.lock().unwrap().start_time.elapsed().as_secs_f64();
        state.blind_edit(|b| b.set_cue_effects(2, vec![EffectLayer::Rotate { speed: 0.9 }.into()], t)).unwrap();
        assert_eq!(state.inner.lock().unwrap().active_effects()[0].layer, EffectLayer::Rotate { speed: 0.26 });
        let before = turn(&state);
        state.blind_apply_by(EventSource::Ui);
        assert_eq!(state.inner.lock().unwrap().active_effects()[0].layer, EffectLayer::Rotate { speed: 0.9 });
        let moved = (turn(&state) - before).rem_euclid(1.0);
        assert!(moved < 0.2 || moved > 0.999, "Apply jumped {moved} of a turn");
    }

    #[test]
    fn t282_the_effect_route_changes_effects_and_nothing_else() {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        {
            let state = state.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let _ = handle_connection(stream, &state, port, &[]);
                }
            });
        }
        let post = |body: serde_json::Value| -> (String, serde_json::Value) {
            let body = body.to_string();
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!(
                "POST /api/cue_effects HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(raw.as_bytes()).unwrap();
            let text = read_http_response(&mut s);
            let (head, body) = text.split_once("\r\n\r\n").unwrap();
            (head.lines().next().unwrap().to_string(), serde_json::from_str(body).unwrap())
        };
        let rest = |state: &AppState| {
            let inner = state.inner.lock().unwrap();
            (
                state.safety.output_state(),
                serde_json::to_value(state.safety.config()).unwrap(),
                inner.active_cue,
                inner.pattern,
                inner.pps,
                inner.op_mode,
            )
        };
        let stack = serde_json::json!([
            { "kind": "rotate", "speed": 3, "key": 1 }, { "kind": "scale", "key": 2 }, { "kind": "wave", "key": 3 },
            { "kind": "mirror", "key": 4, "on": false }, { "kind": "colour_cycle", "key": 5 }
        ]);
        // Dark, armed and lit: the route never moves the output state.
        for step in 0..3 {
            match step {
                1 => state.safety.set_output_state(OutputState::Armed),
                2 => state.safety.set_output_state(OutputState::LaserOn),
                _ => {}
            }
            let before = rest(&state);
            for id in [before.2, 3] {
                let (status, st) = post(serde_json::json!({ "id": id, "effects": stack, "blind": false }));
                assert!(status.contains("200"), "{status} {st}");
                assert_eq!(rest(&state), before, "step {step}");
            }
        }
        // An edit made in Blind that arrives after Blind was left goes nowhere.
        let held = state.inner.lock().unwrap().cues.clone();
        let (status, err) = post(serde_json::json!({ "id": 3, "effects": [], "blind": true }));
        assert!(status.contains("400") && err["error"].as_str().unwrap().contains("Blind went off"), "{err}");
        assert_eq!(state.inner.lock().unwrap().cues[2].effects, held[2].effects);
        state.blind_enter_by(EventSource::Ui);
        let (status, _) = post(serde_json::json!({ "id": 3, "effects": [], "blind": false }));
        assert!(status.contains("400"));
        let (status, st) = post(serde_json::json!({ "id": 3, "effects": [], "blind": true }));
        assert!(status.contains("200"));
        assert_eq!(state.inner.lock().unwrap().cues[2].effects, held[2].effects, "live is untouched");
        assert_eq!(st["blind"]["edits"], 1);
    }

    #[test]
    fn t282_a_knob_drag_is_one_line_in_the_session_log() {
        let state = AppState::new(false, 0);
        let lines = |state: &AppState| state.events.lock().unwrap().since(0).iter().filter(|e| e.message.contains("effects")).count();
        for i in 0..50 {
            state.set_cue_effects(EventSource::Ui, 2, vec![EffectLayer::Rotate { speed: i as f32 / 50.0 }]).unwrap();
        }
        assert_eq!(lines(&state), 1);
        state.set_cue_effects(EventSource::Ui, 3, vec![EffectLayer::Rotate { speed: 1.0 }]).unwrap();
        assert_eq!(lines(&state), 2, "another cue has its own line");
    }

    #[test]
    fn t282_effects_save_and_load_and_old_shows_stay_byte_for_byte() {
        let state = AppState::new(false, 0);
        let bare = serde_json::to_string(&state.export_show("a", "b")).unwrap();
        for word in ["effects", "phase", "\"key\"", "\"on\""] {
            assert!(!bare.contains(word), "{word}");
        }
        let back: ShowFile = serde_json::from_str(&bare).unwrap();
        assert_eq!(serde_json::to_string(&back.validated().unwrap()).unwrap(), bare);

        let all: Vec<EffectUnit> = serde_json::from_str(
            r#"[{"kind":"rotate","speed":0.3,"key":4},{"kind":"scale"},{"kind":"wave","on":false,"key":9},
                {"kind":"mirror","axis":"xy"},{"kind":"colour_cycle","speed":-2.5}]"#,
        )
        .unwrap();
        state.set_cue_effects(EventSource::Ui, 2, all.clone()).unwrap();
        let saved = serde_json::to_string(&state.export_show("a", "b")).unwrap();
        assert!(!saved.contains("\"key\"") && !saved.contains("phase"));
        let show: ShowFile = serde_json::from_str(&saved).unwrap();
        state.load_show(EventSource::Ui, show).unwrap();
        let got = state.inner.lock().unwrap().cues.iter().find(|c| c.id == 2).unwrap().effects.clone();
        let plain = |v: &[EffectUnit]| v.iter().map(|u| (u.layer, u.on)).collect::<Vec<_>>();
        assert_eq!(plain(&got), plain(&all));
        assert_eq!(serde_json::to_string(&state.export_show("a", "b")).unwrap(), saved);
    }

    #[test]
    fn t282_the_state_says_which_mirror_was_left_out() {
        let state = AppState::new(false, 0);
        let fold = EffectLayer::Mirror { axis: crate::effects::MirrorAxis::X };
        state.trigger_cue_by(EventSource::Ui, 2);
        let own = state.effects_status().unwrap();
        assert_eq!((own.cue, own.skipped.len()), (2, 0));
        state.set_cue_effects(EventSource::Ui, 2, vec![fold; 5]).unwrap();
        let st = state.effects_status().unwrap();
        assert_eq!(st.skipped.last(), Some(&4));
        assert!(st.points > own.points && st.points <= crate::effects::MAX_EFFECT_POINTS);
        state.set_cue_effects(EventSource::Ui, 2, vec![fold]).unwrap();
        assert!(state.effects_status().unwrap().skipped.is_empty());
        state.inner.lock().unwrap().op_mode = OperatorMode::Burn;
        assert!(state.effects_status().is_none());
    }

    #[test]
    fn cue_effects_api_sets_validates_and_round_trips_through_the_show() {
        // T131: POST /api/cue_effects edits one pad's layer stack; /api/state and
        // GET /api/show carry it; a bad stack is refused whole and changes nothing.
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten().take(5) {
                let _ = handle_connection(stream, &srv_state, port, &[]);
            }
        });
        let req = |method: &str, path: &str, body: Option<&str>| -> (String, serde_json::Value) {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = match body {
                Some(b) => format!(
                    "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                    b.len()
                ),
                None => format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"),
            };
            s.write_all(raw.as_bytes()).unwrap();
            let out = read_http_response(&mut s);
            let (head, json) = out.split_once("\r\n\r\n").unwrap();
            (head.lines().next().unwrap_or("").to_string(), serde_json::from_str(json).unwrap())
        };
        let cue = |v: &serde_json::Value, id: u64| -> serde_json::Value {
            v["cues"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap().clone()
        };

        let body = r#"{"id":2,"effects":[{"kind":"rotate","speed":0.5},{"kind":"mirror","axis":"x"},{"kind":"scale","min":0.01,"max":9}]}"#;
        let (status, st) = req("POST", "/api/cue_effects", Some(body));
        assert!(status.contains("200"), "{status}");
        let fx = cue(&st, 2)["effects"].clone();
        assert_eq!(fx[0], serde_json::json!({ "kind": "rotate", "speed": 0.5 }));
        assert_eq!(fx[1], serde_json::json!({ "kind": "mirror", "axis": "x" }));
        assert_eq!(fx[2]["min"].as_f64(), Some(crate::effects::SCALE_MIN as f64), "clamped");
        assert!(cue(&st, 1).get("effects").is_none(), "a pad without layers has no effects key");

        let (_, show) = req("GET", "/api/show?name=fx", None);
        assert_eq!(cue(&show, 2)["effects"], fx);
        let back = ShowFile::parse(&serde_json::to_vec(&show).unwrap()).unwrap();
        assert_eq!(back.cues.iter().find(|c| c.id == 2).unwrap().effects.len(), 3);

        let too_many = serde_json::json!({ "id": 2, "effects": vec![serde_json::json!({ "kind": "rotate" }); 9] });
        let (status, err) = req("POST", "/api/cue_effects", Some(&too_many.to_string()));
        assert!(status.contains("400"), "{status}");
        assert!(err["error"].as_str().unwrap().contains("at most"), "{err}");
        let (status, _) = req("POST", "/api/cue_effects", Some(r#"{"id":999,"effects":[]}"#));
        assert!(status.contains("400"), "{status}");
        let (status, _) = req("POST", "/api/cue_effects", Some(r#"{"id":2,"effects":[{"kind":"strobe"}]}"#));
        assert!(status.contains("400"), "{status}");
        let inner = state.inner.lock().unwrap();
        assert_eq!(inner.cues.iter().find(|c| c.id == 2).unwrap().effects.len(), 3, "refused edits change nothing");
    }

    #[test]
    fn a_fade_between_two_looks_of_one_pattern_keeps_each_cues_layers() {
        // T131: same pattern, different layers: the fade still runs, and the
        // outgoing frame is drawn with the outgoing cue's layers.
        let state = AppState::new(false, 0);
        {
            let mut inner = state.inner.lock().unwrap();
            let mut look = inner.cues[0].clone();
            look.id = 12;
            look.label = "Grid mirrored".into();
            look.effects = vec![EffectLayer::Mirror { axis: crate::effects::MirrorAxis::Y }.into()];
            inner.cues.push(look);
        }
        state.trigger_cue_by(EventSource::Ui, 1);
        state.trigger_cue_with_fade(EventSource::Ui, 12, 5_000);
        let cf = state.inner.lock().unwrap().crossfade.clone().expect("fade between looks");
        assert_eq!(cf.from_pattern, PatternKind::TestGrid);
        assert!(cf.from_effects.is_empty());
        state.trigger_cue_with_fade(EventSource::Ui, 1, 5_000);
        let cf = state.inner.lock().unwrap().crossfade.clone().expect("fade back");
        assert_eq!(cf.from_effects.len(), 1, "outgoing look keeps its mirror");
        // Without layers on either side the old rule stands: same pattern = cut.
        state.trigger_cue_with_fade(EventSource::Ui, 1, 5_000);
        assert!(state.inner.lock().unwrap().crossfade.is_none());
    }

    /// T165: the supervisor heartbeat comes from the feeder pass, at most one
    /// per 100 ms, carries the output state, and stops while the dedicated
    /// watchdog thread is stale.
    #[test]
    fn supervisor_beats_come_from_the_feeder_and_need_a_live_watchdog_thread() {
        use crate::supervisor::{beat_channel, BeatState};
        let state = AppState::new(false, 0);
        state.feeder_tick(); // unsupervised: no link, nothing to send
        let (beats, rx) = beat_channel();
        assert!(state.supervisor_beat.set(beats).is_ok());

        state.note_watchdog_pass();
        state.feeder_tick();
        state.feeder_tick();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![BeatState::Disarmed], "one beat per period");

        go_live(&state);
        std::thread::sleep(Duration::from_millis(110));
        state.note_watchdog_pass();
        state.feeder_tick();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![BeatState::LaserOn]);

        // Watchdog thread silent past WATCHDOG_THREAD_FRESH: the feeder stops beating.
        std::thread::sleep(crate::supervisor::WATCHDOG_THREAD_FRESH + Duration::from_millis(100));
        state.touch_heartbeat();
        state.feeder_tick();
        assert!(rx.try_iter().next().is_none(), "no beat while the watchdog thread is stale");
        state.note_watchdog_pass();
        state.feeder_tick();
        assert_eq!(rx.try_iter().collect::<Vec<_>>(), vec![BeatState::LaserOn]);
    }

    /// T165: losing the supervisor runs the normal hard blackout and logs it.
    #[test]
    fn lost_supervisor_link_blacks_out_and_logs_the_blackout() {
        let state = AppState::new(false, 0);
        go_live(&state);
        state.supervisor_link_lost("supervisor pipe closed (stdin EOF)");
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let log = messages(&state);
        let last = log.last().expect("blackout logged");
        assert_eq!(last.0, EventSource::Watchdog);
        assert_eq!(last.1, "blackout");
        assert_eq!(
            last.2,
            "Blackout: Supervisor link lost (supervisor pipe closed (stdin EOF)); server exits · was LASER ON"
        );
    }

    #[test]
    fn hang_test_hook_is_refused_with_allow_usb() {
        let child = crate::supervisor::ChildOptions {
            supervised: false,
            hang_safety_loop_after: Some(Duration::from_millis(100)),
        };
        let err = run_server(0, true, Default::default(), &[], None, None, false, None, true, false, None, None, child, None, None, None, None)
            .unwrap_err();
        assert!(err.to_string().contains("simulator-only test hook"), "{err}");
    }

    /// G-code is another burn source. Loading it does not arm, and a blackout
    /// pauses the job instead of dropping the file.
    #[test]
    fn gcode_load_stays_disarmed_and_blackout_pauses() {
        let state = AppState::new(false, 0);
        let up = GcodeUpload {
            source: "G21\nG90\nG0 X40 Y50\nM3 S400\nG1 X60 Y50 F600\n".into(),
            dialect: crate::gcode::GcodeDialect::Grbl11,
            s_max: Some(1000.0),
            field_width_mm: 100.0,
            field_height_mm: 100.0,
            clip_to_bounds: false,
            name: "cut.nc".into(),
        };
        let program = {
            let inner = state.inner.lock().unwrap();
            compile_program(&up, &state.safety, &inner, 1)
        };
        assert!(program.result.preflight.runnable, "{}", program.result.preflight.summary());
        assert!(program.result.preflight.lit_count > 0);
        {
            let mut inner = state.inner.lock().unwrap();
            inner.gcode = Some(program);
            inner.op_mode = OperatorMode::Burn;
            inner.burn.gate_confirmed = true;
            inner.burn.status = BurnStatus::Running;
            inner.burn.current_pass = 1;
            inner.burn.started_at = Some(Instant::now());
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed, "loading must not arm");
        state.safety.set_output_state(OutputState::LaserOn);
        state.blackout_by(EventSource::Ui, None);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let inner = state.inner.lock().unwrap();
        assert_eq!(inner.burn.status, BurnStatus::Paused);
        assert!(inner.gcode.as_ref().is_some_and(|g| g.result.preflight.runnable));
        drop(inner);

        // An SVG job still aborts on blackout. The pause is only for G-code.
        let state = AppState::new(false, 0);
        {
            let mut inner = state.inner.lock().unwrap();
            inner.op_mode = OperatorMode::Burn;
            inner.burn.status = BurnStatus::Running;
            inner.burn.started_at = Some(Instant::now());
        }
        state.safety.set_output_state(OutputState::LaserOn);
        state.blackout_by(EventSource::Ui, None);
        assert_eq!(state.inner.lock().unwrap().burn.status, BurnStatus::Aborted);
    }

    #[test]
    fn gcode_upload_json_uses_the_dialect_names() {
        let body = r#"{"gcode":{"source":"G21\n","dialect":"marlin_inline","s_max":255,"field_width_mm":120,"field_height_mm":80,"clip_to_bounds":true,"name":"a.nc"}}"#;
        let req: BurnUpdate = serde_json::from_str(body).unwrap();
        let g = req.gcode.expect("gcode payload");
        assert_eq!(g.dialect, crate::gcode::GcodeDialect::MarlinInline);
        assert_eq!(g.s_max, Some(255.0));
        assert!(g.clip_to_bounds);
        assert!((g.field_width_mm - 120.0).abs() < 1e-3);
    }

    // ---------- Blind mode, Live view (Laser Live console) ----------

    fn lit_count(pts: &[LaserPoint]) -> usize {
        pts.iter().filter(|p| is_lit(p)).count()
    }

    /// A simulator engine at LASER ON with the live look set to Blank / Park,
    /// so any lit point in the output can only come from a staged edit.
    fn live_blank_laser_on() -> Arc<AppState> {
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 9); // Blank / Park
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::LaserOn);
        state
    }

    /// Dave 2026-12-21: a staged Horizon Fan edit looked lost after a
    /// Live/Forge switch. The switch disarms but keeps Blind and its edits,
    /// and the event line says so.
    #[test]
    fn mode_switch_keeps_blind_edits_and_says_so() {
        let state = AppState::new(false, 0);
        state.blind_enter_by(EventSource::Ui);
        state.blind_edit(|b| b.trigger_cue(3)).unwrap();
        state.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
        state.set_operator_mode_by(EventSource::Ui, OperatorMode::Show);
        let st = build_state_response(&state);
        let blind = st.blind.as_ref().expect("Blind stays on across a mode switch");
        assert_eq!(blind.edits, 1, "the staged edit is kept");
        assert_eq!(blind.active_cue, 3);
        assert_eq!(st.active_cue, 1, "nothing reached the live show");
        assert_eq!(st.output_state, OutputState::Disarmed);
        let last = st.last_event.clone().unwrap_or_default();
        assert!(last.contains("Blind still on, 1 staged edit kept"), "{last}");
        let log = messages(&state);
        assert!(log.iter().any(|(_, k, m)| *k == "mode" && m.contains("1 staged edit kept")), "{log:?}");
    }

    #[test]
    fn blind_edits_never_reach_the_output_frame() {
        let state = live_blank_laser_on();
        state.feeder_tick();
        assert_eq!(lit_count(&state.recent_output().unwrap().points), 0, "live look is Blank");

        state.blind_enter_by(EventSource::Ui);
        // Stage a lit cue, a lit pattern, effects, a scan rate and Forge artwork.
        state.blind_edit(|b| b.trigger_cue(1)).unwrap();
        let mut update = ConfigUpdate {
            pattern: Some(PatternKind::Circle),
            pps: Some(30_000),
            safety: None,
            cue_advance_every_beats: None,
        };
        state.stage_config_by(EventSource::Ui, &mut update);
        assert!(update.pattern.is_none() && update.pps.is_none(), "look edits leave the live update");
        state.apply_config_update(EventSource::Ui, update);
        state
            .blind_edit(|b| b.set_cue_effects(2, vec![EffectLayer::Rotate { speed: 0.5 }.into()], 0.0))
            .unwrap();
        let svg_gen = state.inner.lock().unwrap().svg_generation;
        let mut burn = BurnUpdate {
            gate_confirmed: None,
            action: Some("start".into()),
            config: None,
            svg: Some(r##"<svg><rect x="0" y="0" width="5" height="5" stroke="#0000ff"/></svg>"##.into()),
            gcode: None,
        };
        state.stage_burn_by(EventSource::Ui, &mut burn);
        assert!(burn.svg.is_none() && burn.action.is_none(), "artwork staged, start refused in Blind");

        // The live engine is untouched...
        {
            let inner = state.inner.lock().unwrap();
            assert_eq!(inner.pattern, PatternKind::Blank);
            assert_eq!(inner.active_cue, 9);
            assert_eq!(inner.pps, 25_000);
            assert_eq!(inner.svg_generation, svg_gen);
            assert!(inner.cues.iter().find(|c| c.id == 2).unwrap().effects.is_empty());
            assert_eq!(inner.blind.as_ref().unwrap().edits, 5);
        }
        // ...so every frame the output path sends stays dark, in every mode.
        for _ in 0..5 {
            state.feeder_tick();
            assert_eq!(lit_count(&state.recent_output().unwrap().points), 0, "a staged edit reached the DAC");
            assert_eq!(lit_count(&state.current_raw_frame().0), 0);
        }
        let st = build_state_response(&state);
        assert!(st.preview.iter().all(|p| !p.lit), "Live view shows the live (Blank) look");
        assert!(st.blind_preview.iter().any(|p| p.lit), "Blind preview shows the staged cue");
        assert_eq!(st.blind.as_ref().unwrap().active_cue, 1);

        // Forge: staged artwork draws in the Blind preview, never in the output.
        state.inner.lock().unwrap().op_mode = OperatorMode::Burn;
        state.feeder_tick();
        assert_eq!(lit_count(&state.recent_output().unwrap().points), 0);
        assert!(build_state_response(&state).blind_preview.iter().any(|p| p.lit));

        // Discard drops it all: the live look never changed.
        state.blind_discard_by(EventSource::Ui);
        assert!(!state.blind_on());
        assert_eq!(state.inner.lock().unwrap().pattern, PatternKind::Blank);
    }

    /// T175: a calibration comb stands in for the look on air and gives it
    /// back untouched, and neither step can light or brighten anything.
    #[test]
    fn calibration_comb_never_lights_and_gives_the_look_back_as_it_was() {
        use crate::calibrate_shift::{CUE_COMB, CUE_COMB_RGB, CUE_PUT_BACK};
        let cue = |s: &AppState, id| s.calibration_cue_by(EventSource::Ui, id);
        let state = AppState::new(false, 0);
        state.clip_request(
            EventSource::Ui,
            ClipRequest {
                action: "load".into(),
                files: vec![ClipFile { name: "a.svg".into(), data: crate::clip::encode_base64(br##"<svg viewBox="0 0 9 9"><path d="M1 1L8 8" stroke="#fff"/></svg>"##) }],
                fps: None,
                playback: Some(Playback::Once),
                framing: None,
            },
        );
        state.trigger_cue_by(EventSource::Ui, 10);
        let look = |s: &AppState| {
            let i = s.inner.lock().unwrap();
            (i.active_cue, i.pattern, i.fired_pattern, i.playing.as_ref().map(|p| (p.media.id.clone(), p.started_at)))
        };
        let before = look(&state);
        assert!(before.3.is_some(), "a clip is on air");

        for prior in [OutputState::Disarmed, OutputState::Armed] {
            state.safety.set_output_state(prior);
            for id in [CUE_COMB, CUE_COMB_RGB, CUE_COMB] {
                cue(&state, id).unwrap();
                assert_eq!(state.safety.output_state(), prior, "the comb moved {prior:?}");
            }
            // Framing level whatever the dimmer, and never above it.
            for (dimmer, want) in [(1.0f32, 0.12f32), (0.5, 0.12), (0.12, 0.12), (0.05, 0.05), (0.0, 0.0)] {
                state.safety.set_dimmer(dimmer);
                let (mut pts, pps) = state.current_raw_frame();
                let copy = SharedSafety::new(state.safety.config());
                copy.set_output_state(OutputState::LaserOn);
                SafetyFilter::new(copy).apply(&mut pts, pps);
                let top = pts.iter().map(|p| p.intensity).max().unwrap() as f32 / 65535.0;
                assert!((top - want).abs() < 0.001, "dimmer {dimmer}: {top}");
            }
            // Lit: the earlier look does not come back, the other comb may come.
            state.safety.set_output_state(OutputState::LaserOn);
            assert!(cue(&state, CUE_PUT_BACK).is_err());
            assert_eq!(state.inner.lock().unwrap().pattern, PatternKind::ShiftComb);
            cue(&state, CUE_COMB_RGB).unwrap();
            state.safety.set_output_state(prior);
            cue(&state, CUE_PUT_BACK).unwrap();
            assert_eq!(state.safety.output_state(), prior);
            // The same clip at the same place: a finished Once clip stays finished.
            assert_eq!(look(&state), before);
        }
        // A lit show is never swapped for the comb.
        state.safety.set_output_state(OutputState::LaserOn);
        assert!(cue(&state, CUE_COMB).is_err());
        assert_eq!(look(&state), before);
        state.safety.set_output_state(OutputState::Disarmed);
        // A show saved or autosaved meanwhile names the real cue, not the comb.
        cue(&state, CUE_COMB).unwrap();
        assert_eq!(state.export_show("x", "").active_cue, before.0);
        // Clear goes for the clip that is set aside too.
        let req = ClipRequest { action: "clear".into(), files: vec![], fps: None, playback: None, framing: None };
        state.clip_request(EventSource::Ui, req);
        cue(&state, CUE_PUT_BACK).unwrap();
        assert!(state.inner.lock().unwrap().playing.is_none(), "a cleared clip stays cleared");
        // A cue fired over the comb stays.
        cue(&state, CUE_COMB).unwrap();
        state.trigger_cue_by(EventSource::Ui, 4);
        cue(&state, CUE_PUT_BACK).unwrap();
        assert_eq!(state.inner.lock().unwrap().active_cue, 4);
        // Only the HTTP route knows these ids: as a cue from OSC or MIDI they are no pad.
        state.trigger_cue_by(EventSource::Osc, CUE_COMB);
        assert_eq!(state.inner.lock().unwrap().active_cue, 4);
        // Blind and Forge refuse.
        state.blind_enter_by(EventSource::Ui);
        assert!(cue(&state, CUE_COMB).is_err());
        state.blind_discard_by(EventSource::Ui);
        state.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
        assert!(cue(&state, CUE_COMB).is_err());
    }

    #[test]
    fn leaving_blind_never_arms_the_laser() {
        for prior in [OutputState::Disarmed, OutputState::Armed, OutputState::LaserOn] {
            for apply in [true, false] {
                let state = AppState::new(false, 0);
                state.touch_heartbeat();
                state.safety.set_output_state(prior);
                state.blind_enter_by(EventSource::Ui);
                assert_eq!(state.safety.output_state(), prior, "entering Blind changed the output");
                state.blind_edit(|b| b.trigger_cue(4)).unwrap();
                if apply {
                    state.blind_apply_by(EventSource::Ui);
                    assert_eq!(state.inner.lock().unwrap().pattern, PatternKind::Tunnel, "Apply makes it live");
                } else {
                    state.blind_discard_by(EventSource::Ui);
                }
                assert!(!state.blind_on());
                assert_eq!(state.safety.output_state(), prior, "leaving Blind (apply={apply}) moved {prior:?}");
                state.feeder_tick();
                if prior != OutputState::LaserOn {
                    assert_eq!(lit_count(&state.recent_output().unwrap().points), 0, "dark stays dark");
                }
            }
        }
        // A Live/Forge switch while in Blind still disarms, and keeps the stage.
        let state = live_blank_laser_on();
        state.blind_enter_by(EventSource::Ui);
        state.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(state.blind_on());
        state.blind_apply_by(EventSource::Ui);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
    }

    #[test]
    fn live_view_is_the_frame_the_output_path_sent() {
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 1); // Test Grid
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::LaserOn);
        state.feeder_tick();
        let sent = state.recent_output().expect("feeder recorded its frame");
        assert!(lit_count(&sent.points) > 0);
        assert!(sent.points.len() <= MAX_PREVIEW_POINTS, "a show frame is kept whole");

        // The view is that frame through the DAC's SafetyFilter, point for point.
        let mut expected = sent.points.clone();
        SafetyFilter::new(state.safety.clone()).apply(&mut expected, sent.pps);
        let view = build_state_response(&state).preview;
        assert_eq!(view.len(), expected.len());
        for (v, e) in view.iter().zip(&expected) {
            assert_eq!((v.x, v.y, v.lit), (e.x, e.y, is_lit(e)));
        }

        // Disarmed or blacked out: the output path sends nothing, the view is blank.
        state.blackout(None);
        assert!(build_state_response(&state).preview.is_empty(), "blank at once after blackout");
        state.feeder_tick();
        assert!(state.recent_output().unwrap().points.is_empty());
        state.safety.set_output_state(OutputState::Armed);
        state.feeder_tick();
        assert!(state.recent_output().unwrap().points.is_empty(), "ARMED sends blanked output");
        assert!(build_state_response(&state).preview.is_empty());
    }

    #[test]
    fn live_view_lights_as_soon_as_laser_on_lands() {
        // The UI acceptance race: the feeder recorded a dark (ARMED) frame, then
        // LASER ON landed and /api/state was read before the next feeder tick.
        // That dark frame belongs to another output state, so it must not stand
        // in for the Live view; the view is the frame the next tick will send.
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 1); // Test Grid
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::Armed);
        state.feeder_tick();
        assert!(state.recent_output().unwrap().points.is_empty(), "ARMED sent nothing");
        state.safety.set_output_state(OutputState::LaserOn);
        let view = build_state_response(&state).preview;
        assert!(view.iter().any(|p| p.lit), "lit as soon as the state reads LASER ON");
        state.feeder_tick();
        assert_eq!(
            build_state_response(&state).preview.len(),
            view.len(),
            "the next sent frame matches what the view showed"
        );
    }

    #[test]
    fn blind_api_enters_stages_and_applies_over_http() {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten().take(6) {
                let _ = handle_connection(stream, &srv_state, port, &[]);
            }
        });
        let req = |path: &str, body: &str| -> (String, serde_json::Value) {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let raw = format!(
                "POST {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(raw.as_bytes()).unwrap();
            let out = read_http_response(&mut s);
            let (head, json) = out.split_once("\r\n\r\n").unwrap();
            (head.lines().next().unwrap_or("").to_string(), serde_json::from_str(json).unwrap())
        };
        let (_, st) = req("/api/blind", r#"{"action":"enter"}"#);
        assert_eq!(st["blind"]["edits"], 0);
        let (_, st) = req("/api/cue", r#"{"id":3}"#);
        assert_eq!(st["active_cue"], 1, "live cue unchanged");
        assert_eq!(st["blind"]["active_cue"], 3, "staged cue");
        let (status, _) = req("/api/show", "{}");
        assert!(status.contains("409"), "{status}");
        let (status, _) = req("/api/blind", r#"{"action":"bogus"}"#);
        assert!(status.contains("400"), "{status}");
        let (_, st) = req("/api/blind", r#"{"action":"apply"}"#);
        assert!(st["blind"].is_null());
        assert_eq!(st["active_cue"], 3);
        assert_eq!(st["output_state"], "disarmed", "Apply never arms");
    }

    /// BLACKOUT while Blind is up disarms immediately, leaves the draft, and
    /// never arms. The Live view follows the output state: dark while DISARMED
    /// or ARMED, including when the feeder's last frame was a lit LASER ON frame.
    #[test]
    fn blackout_during_blind_disarms_at_once_and_keeps_the_draft() {
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 1);
        go_live(&state);
        state.feeder_tick();
        assert!(build_state_response(&state).preview.iter().any(|p| p.lit), "LASER ON Live view shows the sent frame");

        state.blind_enter_by(EventSource::Ui);
        state.blind_edit(|b| b.trigger_cue(4)).unwrap();
        let staged_edits = state.inner.lock().unwrap().blind.as_ref().unwrap().edits;

        state.blackout_by(EventSource::Ui, None);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(state.blind_on(), "BLACKOUT leaves the Blind draft up");
        {
            let inner = state.inner.lock().unwrap();
            let stage = inner.blind.as_ref().unwrap();
            assert_eq!(stage.edits, staged_edits);
            assert_eq!(stage.active_cue, 4);
            assert_eq!(inner.active_cue, 1, "BLACKOUT does not touch the live cue");
            assert_eq!(inner.pattern, PatternKind::TestGrid);
        }
        let view = build_state_response(&state);
        assert!(view.preview.is_empty(), "Live view goes dark as soon as BLACKOUT lands");
        assert!(view.blind_preview.iter().any(|p| p.lit), "Blind preview keeps the draft");
        assert_eq!(view.output_state, OutputState::Disarmed);

        // ARMED, before LASER ON: the Live view stays dark and the read does not arm.
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::Armed);
        state.feeder_tick();
        assert_eq!(state.safety.output_state(), OutputState::Armed);
        assert!(build_state_response(&state).preview.is_empty(), "ARMED Live view stays dark");
        let recorded = state.recent_output().unwrap();
        assert!(recorded.points.is_empty() && !recorded.laser_on);

        state.blackout_by(EventSource::Osc, None);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert_eq!(state.inner.lock().unwrap().blind.as_ref().unwrap().active_cue, 4);
        state.feeder_tick();
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(state.blind_on());
    }

    /// The next look shows while nothing is lit, follows the cue and the zone,
    /// and leaves the output, its state and the telemetry alone.
    #[test]
    fn next_preview_shows_the_next_cue_and_never_reaches_the_output() {
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 2);
        let before = state.safety.telemetry();
        let view = build_state_response(&state);
        assert!(view.preview.is_empty(), "nothing is being sent");
        assert!(view.next_preview.iter().any(|p| p.lit));
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        assert!(state.recent_output().unwrap().points.is_empty());
        assert_eq!(
            serde_json::to_value(state.safety.telemetry()).unwrap()["zone_clipped_points"],
            serde_json::to_value(before).unwrap()["zone_clipped_points"]
        );

        // Shown at any dimmer, and only where the keep-in zone lets it land.
        let mut cfg = state.safety.config();
        cfg.brightness_cap = 0.0;
        cfg.x_max = 0.1;
        state.safety.set_config(cfg);
        let view = build_state_response(&state);
        assert!(view.next_preview.iter().any(|p| p.lit));
        assert!(view.next_preview.iter().filter(|p| p.lit).all(|p| p.x <= 0.1));
        assert_eq!(state.safety.brightness_cap(), 0.0);

        state.trigger_cue_by(EventSource::Ui, 9);
        assert!(build_state_response(&state).next_preview.is_empty(), "Blank / Park draws nothing");

        state.trigger_cue_by(EventSource::Ui, 2);
        state.blind_enter_by(EventSource::Ui);
        assert!(build_state_response(&state).next_preview.is_empty(), "Blind has its own preview");
        state.blind_discard_by(EventSource::Ui);
        go_live(&state);
        assert!(build_state_response(&state).next_preview.is_empty(), "LASER ON shows what is sent");
    }

    /// Apply merges Blind's edits and does not put an older cue back over a
    /// live cue that OSC, DMX, MIDI, timecode or audio moved.
    #[test]
    fn blind_apply_does_not_revert_an_external_live_cue() {
        // Control: a staged look still becomes live when nothing else moved it.
        let state = AppState::new(false, 0);
        state.blind_enter_by(EventSource::Ui);
        state.blind_edit(|b| b.trigger_cue(4)).unwrap();
        state.blind_apply_by(EventSource::Ui);
        assert_eq!(state.inner.lock().unwrap().active_cue, 4);
        assert_eq!(state.inner.lock().unwrap().pattern, PatternKind::Tunnel);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        for source in [EventSource::Osc, EventSource::Dmx, EventSource::Midi, EventSource::Timecode] {
            let state = AppState::new(false, 0);
            state.trigger_cue_by(EventSource::Ui, 1);
            state.blind_enter_by(EventSource::Ui);
            state
                .blind_edit(|b| b.set_cue_effects(2, vec![EffectLayer::Rotate { speed: 0.5 }.into()], 0.0))
                .unwrap();
            state.trigger_cue_with_fade(source, 4, 2_000);
            assert!(state.inner.lock().unwrap().crossfade.is_some(), "{source:?} fade");
            state.blind_apply_by(EventSource::Ui);
            assert_eq!(state.safety.output_state(), OutputState::Disarmed, "{source:?} Apply armed");
            assert!(!state.blind_on());
            let inner = state.inner.lock().unwrap();
            assert_eq!(inner.active_cue, 4, "{source:?}");
            assert_eq!(inner.pattern, PatternKind::Tunnel, "{source:?}");
            assert!(inner.crossfade.is_some(), "{source:?}: Apply cut a live fade it did not edit");
            assert_eq!(inner.cues.iter().find(|c| c.id == 2).unwrap().effects.len(), 1, "{source:?}");
            assert!(
                inner.cues.iter().find(|c| c.id == 1).unwrap().effects.is_empty(),
                "{source:?}: an unedited pad was replaced by the Blind snapshot"
            );
        }

        // Audio advance writes the live cue on its own path. The staged rate
        // still applies, because the live rate did not move.
        let state = AppState::new(false, 0);
        state.blind_enter_by(EventSource::Ui);
        state.blind_edit(|b| {
            b.set_pps(12_000);
            Ok(())
        })
        .unwrap();
        state.advance_audio_cue_at(5, 1_000);
        state.blind_apply_by(EventSource::Ui);
        {
            let inner = state.inner.lock().unwrap();
            assert_eq!(inner.active_cue, 5);
            assert_eq!(inner.pattern, PatternKind::LiquidSheet);
            assert_eq!(inner.pps, 12_000);
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        // Both sides wrote the look and the rate: the live values win.
        let state = AppState::new(false, 0);
        state.trigger_cue_by(EventSource::Ui, 1);
        state.blind_enter_by(EventSource::Ui);
        state.blind_edit(|b| b.trigger_cue(3)).unwrap();
        state.blind_edit(|b| {
            b.set_pps(12_000);
            Ok(())
        })
        .unwrap();
        state.trigger_cue_by(EventSource::Osc, 6);
        state.inner.lock().unwrap().pps = 18_000;
        state.blind_apply_by(EventSource::Ui);
        {
            let inner = state.inner.lock().unwrap();
            assert_eq!(inner.active_cue, 6, "external cue kept");
            assert_eq!(inner.pattern, PatternKind::Polygon);
            assert_eq!(inner.pps, 18_000, "live rate that moved is kept");
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        let log = messages(&state);
        assert!(
            log.iter().any(|(_, kind, msg)| {
                *kind == "blind"
                    && msg.contains("Live cue 6 kept")
                    && msg.contains("staged cue 3 not applied")
                    && msg.contains("Live scan rate 18000 pps kept")
                    && msg.contains("staged 12000 pps not applied")
            }),
            "{log:?}"
        );
    }

    fn clip_b64(bytes: &[u8]) -> String {
        const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut s = String::new();
        for chunk in bytes.chunks(3) {
            let n = chunk.iter().enumerate().fold(0u32, |acc, (i, &b)| acc | (b as u32) << (16 - 8 * i));
            for i in 0..4 {
                if i <= chunk.len() {
                    s.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
                } else {
                    s.push('=');
                }
            }
        }
        s
    }

    fn svg_clip_file(name: &str, svg: &str) -> ClipFile {
        ClipFile { name: name.into(), data: clip_b64(svg.as_bytes()) }
    }

    /// Switching a looping clip that has already run past one play-through
    /// to Once must restart from frame 0, not blank immediately.
    #[test]
    fn switching_a_looping_clip_to_once_restarts_from_frame_zero() {
        let state = AppState::new(false, 0);
        let files: Vec<_> = (1..=3)
            .map(|i| {
                svg_clip_file(
                    &format!("seq_{i}.svg"),
                    &format!(r##"<svg><line x1="0" y1="0" x2="{i}" y2="10" stroke="#00ff00"/></svg>"##),
                )
            })
            .collect();
        state.clip_request(
            EventSource::Ui,
            ClipRequest {
                action: "load".into(),
                files,
                fps: Some(10.0),
                playback: Some(Playback::Loop),
                framing: None,
            },
        );
        state.trigger_cue_by(EventSource::Ui, 10);
        {
            let mut inner = state.inner.lock().unwrap();
            let playing = inner.playing.as_mut().unwrap();
            assert_eq!(playing.clip.frames.len(), 3);
            // 2 s at 10 fps is well past the 3-frame Once window.
            playing.started_at = Instant::now() - Duration::from_secs(2);
            assert!(
                playing.clip.with_settings(None, Some(Playback::Once)).finished(2.0),
                "without a clock reset, Once would already be finished"
            );
        }
        state.clip_request(
            EventSource::Ui,
            ClipRequest {
                action: "playback".into(),
                files: Vec::new(),
                fps: None,
                playback: Some(Playback::Once),
                framing: None,
            },
        );
        let view = build_state_response(&state);
        assert_eq!(view.clip.as_ref().map(|c| c.playback), Some(Playback::Once));
        assert!(!view.clip_done, "Once must play through from the start, not blank at once");
        assert_eq!(view.clip_frame, 0, "restarted Once begins at frame 0");
        assert!(state.current_raw_frame().0.iter().any(is_lit), "frame 0 is still lit");
    }

    // ---- T199: any pad plays media ----

    /// Import a one-line drawing whose stroke's blue channel is `n`.
    fn media(state: &AppState, name: &str, n: u8) -> String {
        let svg = format!(r##"<svg><line x1="0" y1="0" x2="{n}" y2="50" stroke="#ff00{n:02x}"/></svg>"##);
        let req = MediaRequest { action: "import".into(), files: vec![svg_clip_file(name, &svg)], ..Default::default() };
        state.media_action(EventSource::Ui, req).unwrap().unwrap().id
    }

    fn media_req(action: &str, id: &str) -> MediaRequest {
        MediaRequest { action: action.into(), id: Some(id.into()), ..Default::default() }
    }

    fn assign(state: &AppState, cue: usize, id: &str) {
        state.set_cue_media(EventSource::Ui, cue, Some(id)).unwrap();
    }

    /// Blue values of the lit points now being drawn (0 to 255, no repeats).
    fn blues(state: &AppState) -> Vec<u16> {
        let mut b: Vec<u16> = state.current_raw_frame().0.iter().filter(|p| is_lit(p)).map(|p| p.b / 257).collect();
        b.sort();
        b.dedup();
        b
    }

    fn badge(state: &AppState) -> Option<(usize, String)> {
        build_state_response(state).media.pending.map(|p| (p.cue, p.next))
    }

    #[test]
    fn assigning_media_changes_nothing_on_output_until_the_pad_fires() {
        let state = AppState::new(false, 0);
        // A still pattern with a layer: both must survive the assignment.
        state.set_cue_effects(EventSource::Ui, 1, vec![EffectLayer::Mirror { axis: crate::effects::MirrorAxis::X }]).unwrap();
        state.trigger_cue_by(EventSource::Ui, 1);
        go_live(&state);
        let id = media(&state, "a.svg", 40);
        let before = format!("{:?}", state.current_raw_frame());
        assign(&state, 1, &id);
        assert_eq!(format!("{:?}", state.current_raw_frame()), before, "S3");
        assert_eq!(badge(&state), Some((1, "a.svg".into())));
        state.trigger_cue_by(EventSource::Ui, 1);
        assert_eq!(blues(&state), [40]);
        assert_eq!(badge(&state), None);
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    #[test]
    fn a_built_in_pattern_goes_on_a_pad_and_plays_from_its_next_fire() {
        let state = AppState::new(false, 0);
        let id = media(&state, "a.svg", 40);
        assign(&state, 2, &id);
        state.trigger_cue_by(EventSource::Ui, 2);
        go_live(&state);
        state.set_cue_pattern(EventSource::Ui, 2, PatternKind::TestGrid).unwrap();
        assert_eq!(blues(&state), [40], "the clip stays on air");
        assert_eq!(badge(&state), Some((2, "Test Grid".into())));
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        state.trigger_cue_by(EventSource::Ui, 2);
        assert_eq!(badge(&state), None);
        {
            let inner = state.inner.lock().unwrap();
            let pad = inner.cues.iter().find(|c| c.id == 2).unwrap();
            assert_eq!((pad.label.as_str(), pad.pattern, pad.media.is_none()), ("Test Grid", PatternKind::TestGrid, true));
            assert_eq!(inner.pattern, PatternKind::TestGrid);
        }
        // Not on the Clip Player, and never a pattern with nothing to draw.
        for (pad, kind) in [(10, PatternKind::Tunnel), (3, PatternKind::Media), (3, PatternKind::Blank), (0, PatternKind::Tunnel)] {
            assert!(state.set_cue_pattern(EventSource::Ui, pad, kind).is_err(), "{pad} {kind:?}");
        }
        state.set_cue_pattern(EventSource::Ui, 12, PatternKind::Tunnel).unwrap();
        assert_eq!(state.inner.lock().unwrap().cues.iter().find(|c| c.id == 12).unwrap().label, "Tunnel");
    }

    #[test]
    fn a_pattern_staged_in_blind_reaches_the_pad_on_apply_only() {
        let state = AppState::new(false, 0);
        let id = media(&state, "a.svg", 40);
        let pad = |s: &AppState, id: usize| s.inner.lock().unwrap().cues.iter().find(|c| c.id == id).cloned().unwrap();
        state.blind_enter_by(EventSource::Ui);
        state.set_cue_pattern(EventSource::Ui, 4, PatternKind::RgbBars).unwrap();
        // The last choice for a pad wins, whichever kind it is.
        state.set_cue_pattern(EventSource::Ui, 5, PatternKind::RgbBars).unwrap();
        assign(&state, 5, &id);
        assign(&state, 6, &id);
        state.set_cue_pattern(EventSource::Ui, 6, PatternKind::Circle).unwrap();
        assert_eq!(pad(&state, 4).pattern, PatternKind::Tunnel, "live pads wait for Apply");
        state.blind_apply_by(EventSource::Ui);
        assert_eq!(pad(&state, 4).pattern, PatternKind::RgbBars);
        assert_eq!(pad(&state, 5).media.unwrap().id, id);
        assert_eq!((pad(&state, 6).pattern, pad(&state, 6).media.is_none()), (PatternKind::Circle, true));
    }

    #[test]
    fn pattern_previews_cover_one_repeat() {
        let p = pattern_preview("horizon_fan", 60, 50, 200).unwrap();
        assert_eq!((p["total"].as_u64(), p["frames"].as_array().unwrap().len()), (Some(100), 40));
        assert!(p["frames"][0].as_array().unwrap().iter().any(|q| q["lit"] == true));
        for bad in ["blank", "media", "clip", "nope", ""] {
            assert!(pattern_preview(bad, 0, 1, 200).is_err(), "{bad}");
        }
    }

    #[test]
    fn the_pending_badge_names_the_newest_assignment() {
        let state = AppState::new(false, 0);
        let (a, b, c) = (media(&state, "A.svg", 10), media(&state, "B.svg", 20), media(&state, "C.svg", 30));
        assign(&state, 4, &c);
        state.trigger_cue_by(EventSource::Ui, 4);
        assert_eq!(badge(&state), None);
        assign(&state, 4, &a);
        assert_eq!(badge(&state), Some((4, "A.svg".into())));
        assign(&state, 4, &b);
        assert_eq!(badge(&state), Some((4, "B.svg".into())));
        assert_eq!(blues(&state), [30], "still the item that was fired");
        assign(&state, 4, &c);
        assert_eq!(badge(&state), None, "back to what is playing");
        state.set_cue_media(EventSource::Ui, 4, None).unwrap();
        assert_eq!(badge(&state), Some((4, "blank".into())));
        assert_eq!(blues(&state), [30]);
        // A pad that is not playing never carries a badge.
        state.trigger_cue_by(EventSource::Ui, 2);
        assign(&state, 5, &a);
        assert_eq!(badge(&state), None);
        // After the clear, pad 4 is a blank pad.
        state.trigger_cue_by(EventSource::Ui, 4);
        assert!(blues(&state).is_empty());
        assert_eq!(badge(&state), None);
    }

    #[test]
    fn a_free_pad_number_gets_a_new_pad() {
        let state = AppState::new(false, 0);
        let a = media(&state, "A.svg", 10);
        assign(&state, 12, &a);
        state.trigger_cue_by(EventSource::Osc, 12);
        assert_eq!(blues(&state), [10]);
        assert_eq!(state.export_show("x", "t").cues.iter().find(|c| c.id == 12).unwrap().label, "A.svg");
        assert!(state.set_cue_media(EventSource::Ui, 13, None).is_err());
        assert!(state.set_cue_media(EventSource::Ui, 0, Some(&a)).is_err());
        assert!(state.set_cue_media(EventSource::Ui, 13, Some("000000000000")).is_err());
        assert_eq!(state.inner.lock().unwrap().cues.len(), default_cue_pads().len() + 1);
    }

    #[test]
    fn two_media_pads_crossfade_into_each_other() {
        let state = AppState::new(false, 0);
        let (a, b) = (media(&state, "A.svg", 10), media(&state, "B.svg", 200));
        assign(&state, 4, &a);
        assign(&state, 5, &b);
        state.trigger_cue_by(EventSource::Ui, 4);
        state.trigger_cue_with_fade(EventSource::Ui, 5, 10_000);
        assert_eq!(blues(&state), [10], "a fade starts on the outgoing item, not on black");
        state.inner.lock().unwrap().crossfade.as_mut().unwrap().started_at = Instant::now() - Duration::from_secs(5);
        let mid = blues(&state);
        assert!(!mid.is_empty() && mid.iter().all(|b| (10..=200).contains(b)), "{mid:?}");
        state.inner.lock().unwrap().crossfade.as_mut().unwrap().started_at = Instant::now() - Duration::from_secs(11);
        assert_eq!(blues(&state), [200]);
        // A cut switches at once, and firing the same item again restarts it.
        state.trigger_cue_by(EventSource::Ui, 4);
        assert_eq!(blues(&state), [10]);
        state.trigger_cue_with_fade(EventSource::Ui, 4, 500);
        assert!(state.inner.lock().unwrap().crossfade.is_none());
    }

    #[test]
    fn a_show_remembers_media_and_plays_missing_items_blank() {
        let a = AppState::new(false, 0);
        let (keep, gone) = (media(&a, "Keep.svg", 10), media(&a, "Gone.svg", 20));
        assign(&a, 4, &keep);
        assign(&a, 5, &gone);
        assign(&a, 10, &keep);
        a.trigger_cue_by(EventSource::Ui, 5);
        let file = serde_json::to_vec(&a.export_show("x", "t")).unwrap();
        assert!(!String::from_utf8_lossy(&file).contains("stroke"), "ids and names only");

        let b = AppState::new(false, 0);
        media(&b, "Keep.svg", 10);
        go_live(&b);
        let missing = b.load_show(EventSource::Ui, ShowFile::parse(&file).unwrap()).unwrap();
        assert_eq!(missing, ["Gone.svg"]);
        assert_eq!(b.safety.output_state(), OutputState::Disarmed, "S7");
        assert!(blues(&b).is_empty(), "the active pad's item is missing: blank");
        assert_eq!(build_state_response(&b).media.missing, std::slice::from_ref(&gone));
        assert_eq!(badge(&b), None);
        b.trigger_cue_by(EventSource::Ui, 4);
        assert_eq!(blues(&b), [10]);
        // Importing the lost file heals the pad for its next fire.
        b.trigger_cue_by(EventSource::Ui, 5);
        assert_eq!(media(&b, "Gone.svg", 20), gone);
        assert!(blues(&b).is_empty());
        assert_eq!(badge(&b), Some((5, "Gone.svg".into())));
        b.trigger_cue_by(EventSource::Ui, 5);
        assert_eq!(blues(&b), [20]);
        assert!(build_state_response(&b).media.missing.is_empty());
    }

    /// Frames of a bright square sliding right on black, as the page sends them.
    fn studio_frames(n: usize) -> Vec<u8> {
        let (w, h) = (320, 180);
        let mut out = vec![0u8; n * w * h * 3];
        for (i, f) in out.chunks_exact_mut(w * h * 3).enumerate() {
            for y in 60..120 {
                for x in 40 + 4 * i..100 + 4 * i {
                    f[3 * (y * w + x)..][..3].copy_from_slice(&[30, 220, 60]);
                }
            }
        }
        out
    }

    #[test]
    fn a_movie_becomes_a_clip_over_http_and_never_touches_the_output() {
        use std::io::{Read, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(AppState::new(false, 0));
        go_live(&state);
        let before = (state.safety.output_state(), state.safety.config(), state.inner.lock().unwrap().active_cue);
        let served = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let s = served.clone();
                std::thread::spawn(move || handle_connection(stream, &s, port, &[]));
            }
        });
        let send_raw = |method: &str, path: &str, kind: &str, origin: &str, body: &[u8]| -> (u16, Vec<u8>) {
            let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
            write!(c, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: {origin}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
            // A refused request may close before the whole body is read.
            let _ = c.write_all(body);
            let mut raw = vec![];
            let _ = c.read_to_end(&mut raw);
            let head = raw.windows(4).position(|w| w == b"\r\n\r\n").map_or(raw.len(), |i| i + 4);
            let status = String::from_utf8_lossy(&raw[..head]).split(' ').nth(1).and_then(|s| s.parse().ok()).unwrap_or(0);
            (status, raw.split_off(head))
        };
        let send = |method: &str, path: &str, kind: &str, origin: &str, body: &[u8]| -> (u16, serde_json::Value) {
            let (status, body) = send_raw(method, path, kind, origin, body);
            (status, serde_json::from_slice(&body).unwrap_or_default())
        };
        let own = format!("http://127.0.0.1:{port}");
        let post = |path: &str, v: serde_json::Value| send("POST", path, "application/json", &own, v.to_string().as_bytes());
        let (_, open) = post("/api/video/open", serde_json::json!({ "name": "clip.mp4", "fps": 10, "start_us": 0, "end_us": 1_000_000, "content": { "x": 0, "y": 0, "w": 320, "h": 180 } }));
        let (job, total) = (open["job"].as_u64().unwrap(), open["total"].as_u64().unwrap());
        assert_eq!(total, 10);
        let frames = studio_frames(10);
        let put = format!("/api/video/frames?job={job}&at=0");
        assert_eq!(send("POST", &put, "application/octet-stream", "http://evil.example", &frames[..172_800]).0, 403);
        assert_eq!(send("POST", &put, "text/plain", &own, &frames[..172_800]).0, 415);
        assert_eq!(send("POST", "/api/config", "application/octet-stream", &own, b"{}").0, 415, "only frames may be raw");
        let recipe = serde_json::json!({ "width": 320, "look": "Colour Outline", "threshold": 200, "blur": 1.0, "detail": 1.25, "stability": 0.25, "colour": "vivid", "clean": 14 });
        assert_eq!(post("/api/video/bake", serde_json::json!({ "job": job, "recipe": recipe })).0, 400, "no frames yet");
        assert_eq!(send("POST", &put, "application/octet-stream", &own, &frames).1["have"], 10);
        let (_, b) = post("/api/video/bake", serde_json::json!({ "job": job, "recipe": recipe }));
        let bake = b["bake"].as_u64().unwrap();
        let mut got = 0;
        while got < 10 {
            let (status, r) = send("GET", &format!("/api/video/bake?job={job}&bake={bake}&from={got}"), "", &own, b"");
            assert_eq!(status, 200, "{r}");
            for f in r["frames"].as_array().unwrap() {
                let pts = f["points"].as_array().unwrap();
                assert!(pts.len() > 20 && pts.len() <= 500);
                assert!(pts.iter().all(|p| p[0].as_i64().unwrap().abs() <= 5000 && p[1].as_i64().unwrap().abs() <= 2813));
                got += 1;
            }
        }
        let (status, item) = post("/api/video/save", serde_json::json!({ "job": job, "bake": bake, "name": "My clip", "playback": "ping_pong" }));
        assert_eq!(status, 200, "{item}");
        assert_eq!((item["name"].as_str(), item["kind"].as_str(), item["frames"].as_u64()), (Some("My clip"), Some("Video"), Some(10)));
        assert_eq!(item["playback"], "ping_pong");
        assert_eq!(state.media_list().unwrap().items.len(), 1);
        let (_, r) = send("GET", &format!("/api/video/bake?job={job}&bake={bake}&from=0"), "", &own, b"");
        let ask = |format: &str, bake: u64| serde_json::json!({ "job": job, "bake": bake, "name": "My clip", "playback": "loop", "format": format }).to_string();
        let (status, ild) = send_raw("POST", "/api/video/export", "application/json", &own, ask("ild", bake).as_bytes());
        assert_eq!(status, 200);
        let file = crate::ilda::parse_ilda(&ild, &Default::default()).unwrap();
        assert_eq!(file.frames.len(), 10);
        assert_eq!(file.frames[3].points.len(), r["frames"][3]["points"].as_array().unwrap().len());
        assert_eq!(send_raw("POST", "/api/video/export", "application/json", "http://evil.example", ask("ild", bake).as_bytes()).0, 403);
        assert_eq!(post("/api/video/export", serde_json::from_str(&ask("ild", bake + 9)).unwrap()).0, 400);
        assert_eq!(post("/api/video/export", serde_json::from_str(&ask("wmv", bake)).unwrap()).0, 400);
        assert_eq!(state.media_list().unwrap().items.len(), 1, "an export adds nothing to the library");
        post("/api/video/close", serde_json::json!({ "job": job }));
        assert_eq!(post("/api/video/cancel", serde_json::json!({ "job": job })).0, 400);
        let after = (state.safety.output_state(), state.safety.config(), state.inner.lock().unwrap().active_cue);
        assert_eq!(before, after);
    }

    /// T272: a program started while a request is being answered (the USB
    /// lock check runs git) must not get a copy of the connection. On Windows
    /// it did: the reply then ended with a reset when that program exited, and
    /// whatever the page had not read yet was lost.
    #[test]
    fn a_program_started_mid_request_cannot_cut_the_reply() {
        use std::io::{Read, Write};
        use std::process::{Command, Stdio};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let state = Arc::new(AppState::new(false, 0));
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            handle_connection(stream, &state, port, &[])
        });
        let mut c = TcpStream::connect(("127.0.0.1", port)).unwrap();
        // The server is now inside the request, waiting for the rest of it.
        c.write_all(format!("GET /api/config HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n").as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let mut other = if cfg!(windows) { Command::new("ping") } else { Command::new("sleep") };
        let args: &[&str] = if cfg!(windows) { &["-n", "2", "127.0.0.1"] } else { &["1"] };
        let mut other = other.args(args).stdout(Stdio::null()).spawn().unwrap();
        c.write_all(b"\r\n").unwrap();
        server.join().unwrap().unwrap();
        // A page that reads late still gets the whole reply, then a clean end.
        other.wait().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let mut raw = vec![];
        c.read_to_end(&mut raw).expect("the reply ends cleanly");
        assert!(http_response_complete(&raw), "{} bytes", raw.len());
    }

    #[test]
    fn media_actions_never_touch_output_state_or_safety() {
        let state = AppState::new(false, 0);
        let locked = |s: &AppState| (s.safety.output_state(), s.safety.config(), s.inner.lock().unwrap().pps);
        for on in [false, true] {
            if on {
                go_live(&state);
            }
            let before = locked(&state);
            let id = media(&state, "A.svg", 10);
            for mut req in ["rename", "set_fps", "set_playback", "load", "assign", "delete", "bogus"].map(|a| media_req(a, &id)) {
                (req.name, req.fps, req.playback) = (Some("B".into()), Some(12.0), Some(Playback::Hold));
                let _ = state.media_action(EventSource::Ui, req);
                assert_eq!(locked(&state), before);
            }
            assign(&state, 4, &id);
            state.set_cue_media(EventSource::Ui, 4, None).unwrap();
            assert_eq!(locked(&state), before);
        }
    }

    const MOTION_SVG: &str = r##"<svg viewBox="0 0 100 100"><path id="logo" d="M0,50 H100" stroke="#00ff66"/></svg>"##;

    fn motion_req(body: serde_json::Value) -> MotionRequest {
        let mut body = body;
        if body.get("id").is_none() {
            body["file"] = serde_json::json!({ "name": "logo.svg", "data": clip_b64(MOTION_SVG.as_bytes()) });
        }
        serde_json::from_value(body).unwrap()
    }

    fn draw_on(to_s: f64) -> serde_json::Value {
        serde_json::json!({ "format": "lasercube-motion", "version": 1, "duration_s": to_s, "tracks": [{ "kind": "draw_on", "from_s": 0, "to_s": to_s }] })
    }

    /// S2 for motion, and S3: a bake puts nothing on a pad.
    #[test]
    fn motion_actions_never_touch_output_state_safety_or_pads() {
        let state = AppState::new(false, 0);
        let look = |s: &AppState| {
            let inner = s.inner.lock().unwrap();
            (s.safety.output_state(), s.safety.config(), inner.pps, serde_json::to_value(&inner.cues).unwrap(), s.safety.telemetry().total_points)
        };
        for on in [false, true] {
            if on {
                go_live(&state);
            }
            let before = look(&state);
            let run = |body: serde_json::Value| state.motion_action(EventSource::Ui, motion_req(body));
            let item = run(serde_json::json!({ "action": "bake", "recipe": draw_on(1.0), "name": "Draw" })).unwrap();
            for body in [
                serde_json::json!({ "action": "inspect" }),
                serde_json::json!({ "action": "preview", "recipe": draw_on(1.0), "t": 0.5 }),
                serde_json::json!({ "action": "preview", "recipe": draw_on(1.0), "t": 0.5, "filtered": true }),
                serde_json::json!({ "action": "play", "recipe": draw_on(1.0), "from": 3, "count": 5 }),
                serde_json::json!({ "action": "play", "recipe": draw_on(1.0), "count": 5, "filtered": true }),
                serde_json::json!({ "action": "rebake", "id": item["id"], "recipe": draw_on(2.0) }),
            ] {
                run(body).unwrap();
                assert_eq!(look(&state), before);
            }
            assert!(run(serde_json::json!({ "action": "bogus" })).is_err());
            assert_eq!(look(&state), before);
        }
    }

    #[test]
    fn a_motion_bake_reports_the_dry_run_and_plays_on_a_pad() {
        let state = AppState::new(false, 0);
        let run = |body: serde_json::Value| state.motion_action(EventSource::Ui, motion_req(body)).unwrap();
        let item = run(serde_json::json!({ "action": "bake", "recipe": draw_on(10.0) }));
        assert_eq!((item["kind"].as_str(), item["name"].as_str(), item["frames"].as_u64()), (Some("Motion"), Some("logo"), Some(250)));
        let warnings = item["warnings"].to_string();
        assert!(warnings.contains("dwell guard"), "{warnings}");
        assert!(state.events.lock().unwrap().since(0).iter().any(|e| e.message.starts_with("Motion baked: logo")));

        let id = item["id"].as_str().unwrap().to_string();
        assign(&state, 4, &id);
        state.trigger_cue_by(EventSource::Ui, 4);
        assert_eq!(state.inner.lock().unwrap().playing.as_ref().unwrap().clip.frames.len(), 250);
        // A new recipe is a new item with the same name; the pad keeps its own.
        let again = run(serde_json::json!({ "action": "rebake", "id": id, "recipe": draw_on(2.0) }));
        assert!(again["id"] != item["id"] && again["name"] == item["name"]);
        assert_eq!(state.inner.lock().unwrap().cues.iter().find(|c| c.id == 4).unwrap().media.as_ref().unwrap().id, id);
        // Opened again, it brings its recipe along.
        let open = run(serde_json::json!({ "action": "inspect", "id": again["id"] }));
        assert_eq!((open["recipe"]["duration_s"].as_f64(), open["elements"][0]["id"].as_str(), open["file"].as_str()), (Some(2.0), Some("logo"), Some("logo.svg")));
    }

    #[test]
    fn a_motion_preview_shows_the_source_or_the_filtered_frame() {
        let state = AppState::new(false, 0);
        let mut cfg = state.safety.config();
        cfg.keep_out_masks = vec![crate::safety::ZoneRect { x_min: 0.0, x_max: 1.0, y_min: -1.0, y_max: 1.0, label: String::new() }];
        state.safety.set_config(cfg);
        let lit = |filtered: bool| {
            let p = state.motion_action(EventSource::Ui, motion_req(serde_json::json!({ "action": "preview", "t": 0, "filtered": filtered }))).unwrap();
            assert_eq!(p["source"].as_bool(), Some(!filtered));
            p["points"].as_array().unwrap().iter().filter(|p| p["lit"] == true).map(|p| (p["x"].as_f64().unwrap(), p["g"].as_u64().unwrap())).collect::<Vec<_>>()
        };
        let source = lit(false);
        assert!(source.iter().any(|p| p.0 > 0.4) && source.iter().all(|p| p.1 == 255));
        let out = lit(true);
        assert!(!out.is_empty() && out.iter().all(|p| p.0 <= 0.001 && p.1 <= 26), "{out:?}");
    }

    #[test]
    fn motion_play_sends_the_frames_the_bake_makes() {
        let state = AppState::new(false, 0);
        let run = |body: serde_json::Value| state.motion_action(EventSource::Ui, motion_req(body)).unwrap();
        let p = run(serde_json::json!({ "action": "play", "recipe": draw_on(1.0), "from": 20, "count": 500 }));
        assert_eq!((p["from"].as_u64(), p["total"].as_u64(), p["frames"].as_array().unwrap().len()), (Some(20), Some(25), 5), "stops at the end");
        let recipe: MotionRecipe = serde_json::from_value(draw_on(1.0)).unwrap();
        let baked = motion::bake(MOTION_SVG, &recipe, 25_000).unwrap();
        for (i, f) in p["frames"].as_array().unwrap().iter().enumerate() {
            assert_eq!(*f, serde_json::to_value(compact_points(&baked.frames[20 + i])).unwrap());
            assert_eq!(p["counts"][i].as_u64().unwrap() as usize, baked.frames[20 + i].len());
        }
        let many = run(serde_json::json!({ "action": "play", "recipe": draw_on(10.0), "count": 5000 }));
        assert_eq!(many["frames"].as_array().unwrap().len(), MAX_MOTION_RUN, "one answer stays small");
    }

    #[test]
    fn motion_refusals_say_why() {
        let state = AppState::new(false, 0);
        let refused = |body: serde_json::Value| state.motion_action(EventSource::Ui, motion_req(body)).unwrap_err();
        let huge = serde_json::json!({ "format": "lasercube-motion", "version": 1, "duration_s": 0.4, "points_per_frame": 8000,
            "tracks": [{ "kind": "transform", "keys": [{ "t": 0, "scale": 1 }, { "t": 0.4, "scale": 1.5 }] }] });
        assert!(refused(serde_json::json!({ "action": "bake", "recipe": huge })).contains("limit 8000"));
        assert!(refused(serde_json::json!({ "action": "rebake", "recipe": draw_on(1.0) })).contains("missing media id"));
        assert!(refused(serde_json::json!({ "action": "inspect", "id": "000000000000" })).contains("not in the library"));
        let png = serde_json::from_value(serde_json::json!({ "action": "inspect", "file": { "name": "a.png", "data": "" } })).unwrap();
        assert!(state.motion_action(EventSource::Ui, png).unwrap_err().contains(".svg"));
        assert!(state.media_list().unwrap().items.is_empty(), "nothing refused was stored");
    }

    #[test]
    fn an_item_in_use_or_on_air_cannot_be_deleted() {
        let state = AppState::new(false, 0);
        let id = media(&state, "A.svg", 10);
        let delete = |s: &AppState| s.media_action(EventSource::Ui, media_req("delete", &id)).map(|_| ());
        assign(&state, 4, &id);
        let e = delete(&state).unwrap_err();
        assert!(e.contains("cue 4 (Tunnel)"), "{e}");
        state.trigger_cue_by(EventSource::Ui, 4);
        state.set_cue_media(EventSource::Ui, 4, None).unwrap();
        assert!(delete(&state).unwrap_err().contains("playing now"));
        state.trigger_cue_by(EventSource::Ui, 1);
        delete(&state).unwrap();
        assert!(state.media_list().unwrap().items.is_empty());
    }

    #[test]
    fn media_reaches_the_cube_only_through_effects_and_the_safety_filter() {
        // S1: what the output view sends equals layers, then filter, by hand.
        let state = AppState::new(false, 0);
        let mut cfg = state.safety.config();
        cfg.brightness_cap = 0.3;
        cfg.keep_out_masks = vec![crate::safety::ZoneRect { label: "door".into(), x_min: -0.1, x_max: 0.1, y_min: -0.1, y_max: 0.1 }];
        state.safety.set_config(cfg);
        let id = media(&state, "A.svg", 90);
        assign(&state, 4, &id);
        let layers = vec![EffectLayer::Mirror { axis: crate::effects::MirrorAxis::X }];
        state.set_cue_effects(EventSource::Ui, 4, layers.clone()).unwrap();
        state.trigger_cue_by(EventSource::Ui, 4);
        go_live(&state);
        let sent: Vec<_> = build_state_response(&state).preview.iter().map(|p| (p.x, p.y, p.r, p.g, p.b, p.lit)).collect();
        let source = state.media.lock().unwrap().load(&id).unwrap().1.frame_at(0.0);
        let mut by_hand = apply_effects(source, &layers, 0.0);
        SafetyFilter::new(state.safety.clone()).apply(&mut by_hand, 25_000);
        let by_hand: Vec<_> = preview_points(&by_hand).iter().map(|p| (p.x, p.y, p.r, p.g, p.b, p.lit)).collect();
        assert_eq!(sent, by_hand);
        assert!(sent.iter().any(|p| p.5) && sent.iter().filter(|p| p.5).all(|p| p.2 <= 77), "lit, under the dimmer");
    }

    #[test]
    fn blind_stages_media_and_settings_until_apply() {
        let state = AppState::new(false, 0);
        let (a, b) = (media(&state, "A.svg", 10), media(&state, "B.svg", 20));
        assign(&state, 4, &a);
        state.trigger_cue_by(EventSource::Ui, 4);
        state.blind_enter_by(EventSource::Ui);
        assign(&state, 4, &b);
        assign(&state, 12, &a);
        let mut hold = media_req("set_playback", &a);
        hold.playback = Some(Playback::Hold);
        assert_eq!(state.media_action(EventSource::Ui, hold).unwrap().unwrap().playback, Playback::Hold, "shown as staged");
        let mode = || state.media.lock().unwrap().list().unwrap().items.iter().find(|i| i.id == a).unwrap().playback;
        {
            let inner = state.inner.lock().unwrap();
            assert_eq!(inner.cues.iter().find(|c| c.id == 4).unwrap().media.as_ref().unwrap().id, a);
            assert!(inner.cues.iter().all(|c| c.id != 12));
        }
        assert_eq!((blues(&state), badge(&state), mode()), (vec![10], None, Playback::Loop), "nothing live moved");
        assert!(build_state_response(&state).blind_preview.iter().any(|p| p.lit && p.b == 20), "Blind preview shows B");
        assert!(state.media_action(EventSource::Ui, media_req("delete", &b)).is_err(), "staged pads count as in use");

        state.blind_apply_by(EventSource::Ui);
        assert_eq!((blues(&state), badge(&state), mode()), (vec![20], None, Playback::Hold));
        state.trigger_cue_by(EventSource::Ui, 12);
        assert_eq!(blues(&state), [10]);
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        // Discard leaves the live pads as they were.
        state.blind_enter_by(EventSource::Ui);
        state.set_cue_media(EventSource::Ui, 12, None).unwrap();
        state.blind_discard_by(EventSource::Ui);
        assert_eq!((blues(&state), badge(&state)), (vec![10], None));
    }

    #[test]
    fn blind_media_waits_when_the_live_cue_moved_on() {
        let state = AppState::new(false, 0);
        let b = media(&state, "B.svg", 20);
        state.trigger_cue_by(EventSource::Ui, 4);
        state.blind_enter_by(EventSource::Ui);
        assign(&state, 4, &b);
        state.trigger_cue_by(EventSource::Osc, 9);
        state.blind_apply_by(EventSource::Ui);
        assert_eq!(state.inner.lock().unwrap().active_cue, 9, "the external cue stays");
        assert!(blues(&state).is_empty());
        state.trigger_cue_by(EventSource::Ui, 4);
        assert_eq!(blues(&state), [20], "the assignment landed on its pad");
    }

    #[test]
    fn clear_on_the_clip_player_goes_dark_at_once() {
        let state = AppState::new(false, 0);
        let clip = |action: &str, files| {
            state.clip_request(
                EventSource::Ui,
                ClipRequest { action: action.into(), files, fps: None, playback: None, framing: None },
            )
        };
        clip("load", vec![svg_clip_file("a.svg", r##"<svg><line x2="9" y2="9" stroke="#ff0014"/></svg>"##)]);
        clip("play", vec![]);
        assert_eq!(blues(&state), [20]);
        clip("load", vec![svg_clip_file("bad.svg", "<svg/>")]);
        assert!(build_state_response(&state).last_event.unwrap().starts_with("Clip rejected: bad.svg"));
        assert_eq!(blues(&state), [20], "a rejected file leaves the loaded clip");
        clip("clear", vec![]);
        assert!(blues(&state).is_empty());
        assert!(build_state_response(&state).clip.is_none());
    }

    #[test]
    fn a_library_that_cannot_be_written_still_lets_the_clip_play() {
        let state = AppState::new(false, 0);
        // A file where the folder should be: every write fails, as any user.
        let blocked = std::env::temp_dir().join(format!("lc-media-blocked-{}", std::process::id()));
        std::fs::write(&blocked, b"x").unwrap();
        state.set_media_dir(blocked.join("media"));
        state.clip_request(
            EventSource::Ui,
            ClipRequest {
                action: "load".into(),
                files: vec![svg_clip_file("a.svg", r##"<svg><line x2="9" y2="9" stroke="#ff0014"/></svg>"##)],
                fps: None,
                playback: None,
                framing: None,
            },
        );
        state.trigger_cue_by(EventSource::Ui, 10);
        assert_eq!(blues(&state), [20]);
        assert!(messages(&state).iter().any(|(_, _, m)| m.contains("loaded but not saved")), "{:?}", messages(&state));
        let _ = std::fs::remove_file(&blocked);
    }

    #[test]
    fn a_text_change_waits_for_the_next_fire_and_never_touches_output() {
        let state = AppState::new(false, 0);
        let save = |id: Option<String>, text: &str| {
            let recipe = serde_json::json!({ "text": text, "color": "#ff0000", "size": 0.8, "secs": 2.0 });
            state.save_text(EventSource::Ui, TextSave { id, name: None, recipe: serde_json::from_value(recipe).unwrap() }).unwrap()
        };
        let item = save(None, "ONE");
        let id = item.id.clone();
        assign(&state, 4, &id);
        state.trigger_cue_by(EventSource::Ui, 4);
        go_live(&state);
        let frame = || state.inner.lock().unwrap().on_air_media().unwrap().clip.frame_at(0.0);
        let (one, before) = (frame(), build_state_response(&state).output_state);
        assert_eq!(badge(&state), None);
        assert_eq!(save(Some(id.clone()), "TWO").id, id);
        assert!(frame() == one, "still on air as it was");
        assert_eq!(badge(&state), Some((4, "TWO".into())));
        let after = build_state_response(&state);
        assert_eq!(after.output_state, before);
        assert_eq!(after.cues.iter().find(|c| c.id == 4).unwrap().media.as_ref().unwrap().name, "TWO");
        state.trigger_cue_by(EventSource::Ui, 4);
        assert!(frame() != one, "the fire brings the new words");
        assert_eq!(badge(&state), None);
        // A pad that is not on air, changed in Blind: both looks get it.
        state.blind_enter_by(EventSource::Ui);
        assign(&state, 5, &id);
        save(Some(id.clone()), "SIX");
        let inner = state.inner.lock().unwrap();
        let staged = &inner.blind.as_ref().unwrap().media[&id];
        assert!(Arc::ptr_eq(staged, &inner.media_cache[&id]) && staged.name == "SIX");
    }

    #[test]
    fn media_api_over_http() {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let srv_state = state.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = handle_connection(stream, &srv_state, port, &[]);
            }
        });
        let req = |method: &str, path: &str, body: serde_json::Value| -> (String, serde_json::Value) {
            let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
            let body = body.to_string();
            let raw = format!(
                "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nOrigin: http://127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(raw.as_bytes()).unwrap();
            let out = read_http_response(&mut s);
            let (head, json) = out.split_once("\r\n\r\n").unwrap();
            (head.lines().next().unwrap_or("").to_string(), serde_json::from_str(json).unwrap())
        };
        let data = clip_b64(br##"<svg><line x2="9" y2="9" stroke="#ff0014"/></svg>"##);
        let import = serde_json::json!({ "action": "import", "files": [{ "name": "a.svg", "data": data }], "name": "Logo", "fps": 12 });
        let (status, item) = req("POST", "/api/media", import);
        assert!(status.contains("200"), "{status}");
        assert_eq!((item["name"].as_str(), item["fps"].as_f64(), item["kind"].as_str()), (Some("Logo"), Some(12.0), Some("Svg")));
        let id = item["id"].as_str().unwrap();
        let (_, list) = req("GET", "/api/media", serde_json::Value::Null);
        assert_eq!(list["items"].as_array().unwrap().len(), 1);
        assert!(list["used_bytes"].as_u64().unwrap() > 0 && list["limit_bytes"].as_u64() == Some(crate::media::MAX_SOURCE_BYTES));
        let (_, p) = req("GET", &format!("/api/media/preview?id={id}&frame=0&max=50"), serde_json::Value::Null);
        assert_eq!((p["source"].as_bool(), p["total"].as_u64()), (Some(true), Some(1)));
        let points = p["frames"][0].as_array().unwrap();
        assert!(points.len() <= 50 && points.iter().any(|p| p["lit"] == true && p["b"] == 20));
        let bake = serde_json::json!({ "action": "bake", "file": { "name": "m.svg", "data": data }, "recipe": draw_on(1.0) });
        let (status, motion) = req("POST", "/api/motion", bake);
        assert!(status.contains("200") && motion["kind"] == "Motion", "{status} {motion}");
        let (status, e) = req("POST", "/api/motion", serde_json::json!({ "action": "inspect" }));
        assert!(status.contains("400") && e["error"] == "no SVG file", "{status} {e}");
        let (status, _) = req("GET", "/api/media/preview?id=../../etc", serde_json::Value::Null);
        assert!(status.contains("404"), "{status}");
        let (_, st) = req("POST", "/api/cue_media", serde_json::json!({ "cue": 4, "media": id }));
        let pad = st["cues"].as_array().unwrap().iter().find(|c| c["id"] == 4).unwrap().clone();
        assert_eq!((pad["pattern"].as_str(), pad["media"]["name"].as_str()), (Some("media"), Some("Logo")));
        let (status, e) = req("POST", "/api/media", serde_json::json!({ "action": "delete", "id": id }));
        assert!(status.contains("400") && e["error"].as_str().unwrap().contains("cue 4"), "{status} {e}");
        let (_, show) = req("GET", "/api/show", serde_json::Value::Null);
        let (_, st) = req("POST", "/api/show", show);
        assert_eq!(st["show_missing_media"], serde_json::json!([]));
        assert_eq!(st["output_state"], "disarmed");
    }

    #[test]
    fn blind_svg_import_logs_the_same_warnings_as_forge() {
        let state = AppState::new(false, 0);
        state.blind_enter_by(EventSource::Ui);
        let mut req = BurnUpdate {
            gate_confirmed: None,
            action: None,
            config: None,
            svg: Some(r##"<svg><circle cx="5" cy="5" r="4" fill="#ff0000"/></svg>"##.into()),
            gcode: None,
        };
        state.stage_burn_by(EventSource::Ui, &mut req);
        assert!(req.svg.is_none(), "Blind takes the SVG off the live burn request");
        let log = messages(&state);
        assert!(
            log.iter().any(|(_, kind, msg)| *kind == "blind" && msg.contains("SVG staged")),
            "{log:?}"
        );
        assert!(
            log.iter().any(|(_, kind, msg)| {
                *kind == "blind" && msg.contains("SVG warning:") && msg.contains("filled shapes drawn as outlines")
            }),
            "{log:?}"
        );
    }
}
