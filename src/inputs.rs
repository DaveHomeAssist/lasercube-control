//! OSC, DMX and MIDI inputs: start, stop and set up while the engine runs
//! (menu system spec, section 8: E1 to E6).
//!
//! - One owner for the three inputs. Settings are checked as a whole; refused
//!   settings change nothing, and the running input stays up.
//! - Settings are saved in the per-user data folder and load at the next start.
//!   Command line flags win for that session and are not saved.
//! - Nothing here can arm or turn the laser on. Inputs reach the engine only
//!   through the action lists in `osc.rs`, `dmx.rs` and `midi.rs`.

use crate::dmx::{DmxConfig, DmxProtocol, DmxReceiver};
use crate::events::EventSource;
use crate::midi::{MidiLearnState, MidiListener, MidiTarget};
use crate::osc::{decode_osc_packet, describe_osc_packet, OscCommand, OscLimiter};
use crate::remote::WatchSettings;
use crate::server::{AppState, OperatorMode};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const DEFAULT_OSC_PORT: u16 = 9000;
const OSC_LOG: usize = 20;
const MAX_FEEDBACK: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OscSettings {
    pub enabled: bool,
    pub port: u16,
    /// Where status goes, as HOST:PORT.
    pub feedback: Vec<String>,
}

impl Default for OscSettings {
    fn default() -> Self {
        Self { enabled: true, port: DEFAULT_OSC_PORT, feedback: Vec::new() }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DmxSettings {
    pub enabled: bool,
    pub protocol: DmxProtocol,
    pub universe: u16,
    pub start_address: u16,
    /// Local address to listen on; 0.0.0.0 is every network.
    pub network: Ipv4Addr,
}

impl Default for DmxSettings {
    fn default() -> Self {
        Self { enabled: false, protocol: DmxProtocol::Artnet, universe: 0, start_address: 1, network: Ipv4Addr::UNSPECIFIED }
    }
}

impl DmxSettings {
    fn config(&self) -> Result<DmxConfig, String> {
        DmxConfig { protocol: self.protocol, universe: self.universe, start_address: self.start_address, bind_ip: self.network }.validated()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct MidiSettings {
    pub enabled: bool,
    pub device: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct InputSettings {
    pub osc: OscSettings,
    pub dmx: DmxSettings,
    pub midi: MidiSettings,
    pub watch: WatchSettings,
}

/// Flags given on the command line. They win for this session and are not saved.
#[derive(Clone, Debug, Default)]
pub struct InputFlags {
    pub osc_port: Option<u16>,
    pub osc_feedback: Vec<String>,
    pub dmx: Option<DmxConfig>,
    pub midi_port: Option<String>,
    /// How `--timecode` follows its source (T152). Unused without it.
    pub timecode: crate::timecode::TimecodeFlags,
}

/// `POST /api/inputs`: one input, and only the settings to change.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "input", rename_all = "snake_case", deny_unknown_fields)]
pub enum InputUpdate {
    Osc { enabled: Option<bool>, port: Option<u32>, feedback: Option<Vec<String>> },
    Dmx { enabled: Option<bool>, protocol: Option<DmxProtocol>, universe: Option<u32>, start_address: Option<u32>, network: Option<Ipv4Addr>, approved: Option<Approved> },
    Midi { enabled: Option<bool>, device: Option<String>, approved: Option<Approved> },
    Watch { enabled: Option<bool>, port: Option<u32>, network: Option<Ipv4Addr> },
}

/// What the operator agreed to before a change that can raise or darken a lit
/// laser (T288). Empty: nobody was asked, because the sender saw no such change.
/// Left out of a request, nothing is compared.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Approved {
    /// Output may go dark until the desk sends.
    pub dark: bool,
    pub raise: Option<Raise>,
}

/// Output levels before and after a change, without the audio level: that one
/// moves with every beat and scales both.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Raise {
    pub from: f32,
    pub to: f32,
}

/// The question to ask before sending the change again.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(tag = "change", rename_all = "snake_case")]
pub enum AskFirst {
    Dark,
    Raise { from: f32, to: f32, audio: f32 },
}

impl AskFirst {
    pub fn message(&self) -> &'static str {
        match self {
            Self::Dark => "The laser is on and this change makes it dark. Nothing was changed",
            Self::Raise { .. } => "The laser is on and this change raises it more than was approved. Nothing was changed",
        }
    }
}

/// Level differences up to this are rounding. The console uses the same.
const LEVEL_TOLERANCE: f32 = 0.0005;

/// The DMX and MIDI levels, and dimmer and audio. Same rules as `gains()` in
/// `ui/setup.js`: a strobing desk counts at its level between flashes.
struct Levels {
    dim: f32,
    dmx: f32,
    midi: f32,
    audio: f32,
}

impl Levels {
    fn now(state: &AppState) -> Self {
        let inp = state.inputs.lock().unwrap();
        let dmx = match inp.dmx.channels {
            _ if !inp.dmx_enabled => 1.0,
            Some(ch) if inp.dmx.strobe_hz.is_some() && !inp.dmx.lost && (32..=223).contains(&ch[0]) => f32::from(ch[1]) / 255.0,
            _ => state.safety.dmx_gain(),
        };
        let audio = if inp.audio_enabled { state.safety.audio_gain() } else { 1.0 };
        Self { dim: state.safety.brightness_cap(), dmx, midi: state.safety.midi_gain(), audio }
    }

    /// The question for a change that takes the output to `to`, unless it is no
    /// raise or the operator agreed to one at least this big.
    fn raise(&self, to: f32, approved: &Approved) -> Option<AskFirst> {
        let from = self.dim * self.dmx * self.midi;
        let covered = |r: Raise| to <= r.to + LEVEL_TOLERANCE && to - from <= r.to - r.from + LEVEL_TOLERANCE;
        let raises = (to - from) * self.audio > LEVEL_TOLERANCE;
        (raises && !approved.raise.is_some_and(covered)).then_some(AskFirst::Raise { from, to, audio: self.audio })
    }
}

/// `POST /api/midi/learn`.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum LearnRequest {
    Start { target: MidiTarget },
    Confirm,
    Cancel,
}

/// `POST /api/midi/unmap`.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnmapRequest {
    pub target: MidiTarget,
    pub approved: Option<Approved>,
}

/// One line of the OSC message list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OscMessage {
    pub id: u64,
    pub at_ms: u64,
    pub sender: String,
    pub address: String,
    pub value: String,
    pub result: String,
    /// The engine acted on it.
    pub ok: bool,
}

#[derive(Clone, Debug, Default)]
pub struct OscTracker {
    pub messages: VecDeque<OscMessage>,
    pub last_at_ms: Option<u64>,
    next_id: u64,
}

impl OscTracker {
    fn push(&mut self, sender: SocketAddr, address: String, value: String, ok: bool, result: String) {
        let at_ms = crate::live::now_ms();
        self.last_at_ms = Some(at_ms);
        self.next_id += 1;
        self.messages.push_front(OscMessage { id: self.next_id, at_ms, sender: sender.ip().to_string(), address, value, result, ok });
        self.messages.truncate(OSC_LOG);
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Network {
    pub name: String,
    pub address: Ipv4Addr,
}

/// `GET /api/inputs`.
#[derive(Clone, Debug, Serialize)]
pub struct InputsPage {
    pub settings: InputSettings,
    pub networks: Vec<Network>,
    pub midi_devices: Vec<String>,
    pub midi_devices_error: Option<String>,
    /// Inputs set by a command line flag for this session.
    pub from_flags: Vec<&'static str>,
    pub save_error: Option<String>,
}

/// Why an update was refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    /// The port or device is the problem, not the request.
    pub conflict: bool,
    pub message: String,
}

impl From<String> for Refused {
    fn from(message: String) -> Self {
        Self { conflict: false, message }
    }
}

/// The running inputs and their settings. Lock it before `inputs`, `midi`,
/// `safety` or `inner`, never while holding one of them: stopping an input
/// waits for its thread, and that thread uses those.
#[derive(Default)]
pub struct InputsControl {
    live: InputSettings,
    /// As on disk: an input set by a flag keeps its saved settings here.
    saved: InputSettings,
    file: Option<PathBuf>,
    flags: Vec<&'static str>,
    save_error: Option<String>,
    osc: Option<Worker>,
    feedback: Option<Worker>,
    dmx: Option<DmxReceiver>,
    midi: Option<MidiListener>,
    watch: Option<Worker>,
}

/// A thread that ends when dropped.
struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Worker {
    fn spawn(run: impl FnOnce(&AtomicBool) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        Self { stop, thread: Some(std::thread::spawn(move || run(&s))) }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// `inputs.json` in the per-user data folder, or `$LASERCUBE_INPUTS_FILE`.
pub fn default_file() -> PathBuf {
    match std::env::var_os("LASERCUBE_INPUTS_FILE") {
        Some(p) if !p.is_empty() => PathBuf::from(p),
        _ => crate::flight::user_data_dir().join("inputs.json"),
    }
}

fn load(file: &PathBuf) -> Result<InputSettings, String> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("Input settings in {} can't be read ({e}); using the defaults", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(InputSettings::default()),
        Err(e) => Err(format!("Input settings in {} can't be read ({e}); using the defaults", file.display())),
    }
}

fn save(file: &PathBuf, s: &InputSettings) -> Result<(), String> {
    let write = || -> std::io::Result<()> {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        std::fs::rename(&tmp, file)
    };
    write().map_err(|e| format!("Working now, but not saved for the next start: {e}"))
}

/// IPv4 networks of this computer, for the DMX network choice.
pub fn networks() -> Vec<Network> {
    let mut out: Vec<Network> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(address) => Some(Network { name: i.name, address }),
            _ => None,
        })
        .collect();
    out.sort_by_key(|n| (n.address.is_loopback(), n.address));
    out.dedup_by_key(|n| n.address);
    out
}

fn bind_osc(port: u16) -> Result<UdpSocket, Refused> {
    // This computer only: OSC has no password (spec N2 is Dave's call).
    let sock = UdpSocket::bind(("127.0.0.1", port)).map_err(|e| {
        let used = e.kind() == std::io::ErrorKind::AddrInUse;
        Refused {
            conflict: true,
            message: if used {
                format!("OSC receiver failed to bind 127.0.0.1:{port}: port {port} is in use by another program on this computer")
            } else {
                format!("OSC receiver failed to bind 127.0.0.1:{port}: {e}")
            },
        }
    })?;
    sock.set_read_timeout(Some(Duration::from_millis(100))).map_err(|e| Refused { conflict: true, message: e.to_string() })?;
    Ok(sock)
}

impl InputsControl {
    /// Read the saved settings and put the command line flags over them.
    /// `file` is `None` in tests that must not touch the disk.
    pub fn configure(&mut self, file: Option<PathBuf>, flags: InputFlags) -> Option<String> {
        let mut warning = None;
        self.saved = match file.as_ref().map(load) {
            Some(Ok(s)) => s,
            Some(Err(e)) => {
                warning = Some(e);
                InputSettings::default()
            }
            None => InputSettings::default(),
        };
        self.file = file;
        self.live = self.saved.clone();
        if let Some(port) = flags.osc_port {
            self.live.osc.enabled = true;
            self.live.osc.port = port;
            self.flags.push("osc");
        }
        if !flags.osc_feedback.is_empty() {
            self.live.osc.enabled = true;
            self.live.osc.feedback = flags.osc_feedback;
            if !self.flags.contains(&"osc") {
                self.flags.push("osc");
            }
        }
        if let Some(c) = flags.dmx {
            self.live.dmx = DmxSettings { enabled: true, protocol: c.protocol, universe: c.universe, start_address: c.start_address, network: c.bind_ip };
            self.flags.push("dmx");
        }
        if let Some(device) = flags.midi_port {
            self.live.midi = MidiSettings { enabled: true, device };
            self.flags.push("midi");
        }
        warning
    }

    pub fn settings(&self) -> &InputSettings {
        &self.live
    }

    /// Start whatever is switched on. A failed input is reported and left off
    /// the air; the engine still starts.
    pub fn start(&mut self, state: &Arc<AppState>) {
        let s = self.live.clone();
        if s.osc.enabled {
            let _ = self.apply_osc(state, s.osc);
        }
        if s.dmx.enabled {
            let _ = self.apply_dmx(state, s.dmx);
        }
        if s.midi.enabled {
            let _ = self.apply_midi(state, s.midi);
        }
        if let Some(w) = state.remote.load(self.file.as_ref().map(|f| f.with_file_name("remote.json"))) {
            log::warn!("{w}");
            state.log_event(EventSource::Remote, "remote", w);
        }
        if s.watch.enabled {
            if let Err(e) = self.apply_watch(state, s.watch) {
                state.log_event(EventSource::Remote, "remote", e.message.clone());
                state.remote.set_listening(None, Some(e.message));
            }
        }
    }

    /// T288: the light can change after the console looked, or after the
    /// operator answered. `Some` when `up` would now darken or raise a lit laser
    /// beyond what was approved: then ask, and do not call `update`. Call both
    /// under one lock. Never `Some` for a request without `approved`.
    pub fn ask_first(&self, state: &AppState, up: &InputUpdate) -> Option<AskFirst> {
        let lit = state.safety.is_laser_on();
        match up {
            InputUpdate::Dmx { enabled, protocol, universe, start_address, network, approved: Some(ok) } if lit => {
                let was = &self.live.dmx;
                if !enabled.unwrap_or(was.enabled) {
                    let l = Levels::now(state);
                    return l.raise(l.dim * l.midi, ok);
                }
                // A start or any new setting waits in the dark for the desk.
                let restarts = self.dmx.is_none()
                    || protocol.is_some_and(|v| v != was.protocol)
                    || universe.is_some_and(|v| v != u32::from(was.universe))
                    || start_address.is_some_and(|v| v != u32::from(was.start_address))
                    || network.is_some_and(|v| v != was.network);
                (restarts && !ok.dark).then_some(AskFirst::Dark)
            }
            InputUpdate::Midi { enabled, device, approved: Some(ok) } if lit => {
                let was = &self.live.midi;
                let resets = !enabled.unwrap_or(was.enabled) || device.as_ref().is_some_and(|d| d.trim() != was.device);
                let l = Levels::now(state);
                resets.then(|| l.raise(l.dim * l.dmx, ok)).flatten()
            }
            _ => None,
        }
    }

    /// Check, apply and save one input's settings. On `Err` nothing changed.
    pub fn update(&mut self, state: &Arc<AppState>, up: InputUpdate) -> Result<(), Refused> {
        let input = match up {
            InputUpdate::Osc { enabled, port, feedback } => {
                let mut s = self.live.osc.clone();
                s.enabled = enabled.unwrap_or(s.enabled);
                if let Some(p) = port {
                    s.port = u16::try_from(p).ok().filter(|p| *p >= 1024).ok_or_else(|| format!("Port {p} is out of range. Use 1024 to 65535"))?;
                }
                s.feedback = feedback.unwrap_or(s.feedback);
                self.apply_osc(state, s)?;
                self.saved.osc = self.live.osc.clone();
                "osc"
            }
            InputUpdate::Dmx { enabled, protocol, universe, start_address, network, .. } => {
                let mut s = self.live.dmx.clone();
                s.enabled = enabled.unwrap_or(s.enabled);
                s.protocol = protocol.unwrap_or(s.protocol);
                if let Some(u) = universe {
                    s.universe = u16::try_from(u).map_err(|_| match s.protocol {
                        DmxProtocol::Artnet => format!("Universe {u} is out of range. Art-Net uses 0 to 32767"),
                        DmxProtocol::Sacn => format!("Universe {u} is out of range. sACN uses 1 to 63999"),
                    })?;
                }
                if let Some(a) = start_address {
                    s.start_address = u16::try_from(a).map_err(|_| format!("Start address {a} is out of range. Use 1 to 497"))?;
                }
                s.network = network.unwrap_or(s.network);
                self.apply_dmx(state, s)?;
                self.saved.dmx = self.live.dmx.clone();
                "dmx"
            }
            InputUpdate::Midi { enabled, device, .. } => {
                let mut s = self.live.midi.clone();
                s.enabled = enabled.unwrap_or(s.enabled);
                s.device = device.map(|d| d.trim().chars().take(120).collect()).unwrap_or(s.device);
                self.apply_midi(state, s)?;
                self.saved.midi = self.live.midi.clone();
                "midi"
            }
            InputUpdate::Watch { enabled, port, network } => {
                let mut s = self.live.watch.clone();
                s.enabled = enabled.unwrap_or(s.enabled);
                if let Some(p) = port {
                    s.port = u16::try_from(p).ok().filter(|p| *p >= 1024).ok_or_else(|| format!("Port {p} is out of range. Use 1024 to 65535"))?;
                }
                if network.is_some() && network != s.network {
                    s.network = network;
                    s.adapter.clear();
                }
                self.apply_watch(state, s)?;
                self.saved.watch = self.live.watch.clone();
                "watch"
            }
        };
        self.flags.retain(|f| *f != input);
        self.save_error = self.file.as_ref().and_then(|f| save(f, &self.saved).err());
        Ok(())
    }

    fn apply_osc(&mut self, state: &Arc<AppState>, mut s: OscSettings) -> Result<(), Refused> {
        if s.feedback.len() > MAX_FEEDBACK {
            return Err(format!("Status can go to at most {MAX_FEEDBACK} places").into());
        }
        let running = self.osc.is_some();
        let same_port = running && state.osc_port.load(Ordering::SeqCst) == s.port;
        if !s.enabled {
            // Check the targets anyway, so a bad one is refused when typed.
            crate::osc_feedback::resolve_targets(&s.feedback, s.port)?;
            self.osc = None;
            self.feedback = None;
            {
                let mut inner = state.inner.lock().unwrap();
                inner.osc_listening = false;
                inner.osc_error = None;
            }
            state.osc_feedback.lock().unwrap().clear();
            if running {
                state.log_event(EventSource::Engine, "engine", "OSC off");
            }
            self.live.osc = s;
            return Ok(());
        }
        // Everything that can fail comes before anything changes.
        let sock = if same_port {
            None
        } else {
            match bind_osc(s.port) {
                Ok(sock) => Some(sock),
                Err(e) => {
                    if !running {
                        state.inner.lock().unwrap().osc_error = Some(e.message.clone());
                        state.log_event(EventSource::Engine, "engine", e.message.clone());
                    }
                    return Err(e);
                }
            }
        };
        let port = match &sock {
            Some(k) => k.local_addr().map_or(s.port, |a| a.port()),
            None => s.port,
        };
        let targets = crate::osc_feedback::resolve_targets(&s.feedback, port)?;
        if let Some(sock) = sock {
            self.osc = None;
            state.osc_port.store(port, Ordering::SeqCst);
            {
                let mut inner = state.inner.lock().unwrap();
                inner.osc_listening = true;
                inner.osc_error = None;
            }
            log::info!("OSC receiver listening on udp://127.0.0.1:{port}");
            if running {
                state.log_event(EventSource::Engine, "engine", format!("OSC now on port {port}"));
            }
            let st = state.clone();
            self.osc = Some(Worker::spawn(move |stop| receive_osc(&st, &sock, stop)));
        }
        let names: Vec<String> = targets.iter().map(|a| a.to_string()).collect();
        let changed = *state.osc_feedback.lock().unwrap() != names;
        if changed {
            self.feedback = None;
            *state.osc_feedback.lock().unwrap() = names;
            if !targets.is_empty() {
                let st = state.clone();
                self.feedback = Some(Worker::spawn(move |stop| crate::server::send_osc_feedback(&st, &targets, stop)));
            }
        }
        s.port = port; // `--osc-port 0` takes a free port
        self.live.osc = s;
        Ok(())
    }

    fn apply_dmx(&mut self, state: &Arc<AppState>, s: DmxSettings) -> Result<(), Refused> {
        let cfg = s.config()?;
        if !s.enabled {
            if let Some(rx) = self.dmx.take() {
                rx.stop(state);
                state.log_event(EventSource::Dmx, "dmx", "DMX off");
            }
            state.inputs.lock().unwrap().dmx_error = None;
            self.live.dmx = s;
            return Ok(());
        }
        let result = match self.dmx.take() {
            Some(rx) => {
                let (rx, result) = rx.reconfigure(state, cfg);
                let alive = rx.is_running();
                self.dmx = Some(rx);
                if !alive {
                    state.inputs.lock().unwrap().dmx_error = result.as_ref().err().map(|e| e.message.clone());
                }
                result
            }
            None => match DmxReceiver::start(state, cfg) {
                Ok(rx) => {
                    self.dmx = Some(rx);
                    Ok(())
                }
                Err(e) => {
                    let mut inp = state.inputs.lock().unwrap();
                    inp.dmx_error = Some(e.message.clone());
                    drop(inp);
                    log::warn!("DMX receiver disabled: {}", e.message);
                    state.log_event(EventSource::Dmx, "dmx", format!("DMX receiver failed to start: {}", e.message));
                    Err(e)
                }
            },
        };
        match result {
            Ok(()) => {
                state.inputs.lock().unwrap().dmx_error = None;
                self.live.dmx = s;
                Ok(())
            }
            Err(e) => Err(Refused { conflict: true, message: e.message }),
        }
    }

    fn apply_midi(&mut self, state: &Arc<AppState>, s: MidiSettings) -> Result<(), Refused> {
        if s.enabled && s.device.is_empty() {
            return Err("Choose a MIDI device first".to_string().into());
        }
        if s.enabled && self.midi.is_some() && s == self.live.midi {
            return Ok(());
        }
        if !s.enabled || s.device != self.live.midi.device {
            // Now, not only once the listener has ended: Laser on can land while
            // it does, and the light must not jump after that (T288).
            state.safety.set_midi_gain(1.0);
        }
        let was_on = self.midi.take().is_some();
        {
            // The level a fader left behind must not outlive its input.
            let mut eng = state.midi.lock().unwrap();
            eng.cancel_learn();
            if !s.enabled || s.device != self.live.midi.device {
                eng.set_current_gain(1.0);
                state.safety.set_midi_gain(1.0);
            }
        }
        if s.enabled {
            self.midi = Some(MidiListener::start(state, s.device.clone()));
        } else {
            let mut inp = state.inputs.lock().unwrap();
            inp.midi_enabled = false;
            inp.midi_connected = false;
            inp.midi_unplugged = false;
            inp.midi_source = None;
            inp.midi_error = None;
            inp.midi_last_loss = None;
            inp.midi_last_signal_ms = None;
            inp.midi_last_message = None;
            drop(inp);
            if was_on {
                state.log_event(EventSource::Midi, "midi", "MIDI off");
            }
        }
        self.live.midi = s;
        Ok(())
    }

    fn apply_watch(&mut self, state: &Arc<AppState>, mut s: WatchSettings) -> Result<(), Refused> {
        let here = networks();
        if let Some(a) = s.network {
            if a.is_unspecified() || a.is_multicast() || a.is_broadcast() {
                return Err("Choose one network for the watch remote".to_string().into());
            }
            if let Some(n) = here.iter().find(|n| n.address == a) {
                s.adapter = n.name.clone();
            } else if let Some(n) = here.iter().find(|n| !s.adapter.is_empty() && n.name == s.adapter) {
                // Same adapter, new address (a router hands them out).
                s.network = Some(n.address);
            }
        }
        if !s.enabled {
            if self.watch.take().is_some() {
                state.log_event(EventSource::Remote, "remote", "Watch remote off");
            }
            state.remote.set_listening(None, None);
            self.live.watch = s;
            return Ok(());
        }
        let Some(address) = s.network else { return Err("Choose a network for the watch remote first".to_string().into()) };
        if self.watch.is_some() && self.live.watch == s {
            return Ok(());
        }
        let bound = crate::remote::bind(address, s.port).map_err(|message| Refused { conflict: true, message })?;
        let port = bound.local_addr().map_or(s.port, |a| a.port());
        self.watch = None;
        let st = state.clone();
        self.watch = Some(Worker::spawn(move |stop| crate::remote::listen(&st, &bound, stop)));
        state.remote.set_listening(Some((address, port)), None);
        state.log_event(EventSource::Remote, "remote", format!("Watch remote on at {address}:{port}"));
        self.live.watch = s;
        Ok(())
    }

    pub fn page(&self) -> InputsPage {
        let (midi_devices, midi_devices_error) = match crate::midi::device_names() {
            Ok(d) => (d, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        InputsPage {
            settings: self.live.clone(),
            networks: networks(),
            midi_devices,
            midi_devices_error,
            from_flags: self.flags.clone(),
            save_error: self.save_error.clone(),
        }
    }

    /// Stop every input (used when the engine shuts down and by tests).
    pub fn stop_all(&mut self) {
        self.osc = None;
        self.feedback = None;
        self.dmx = None;
        self.midi = None;
        self.watch = None;
    }
}

/// `POST /api/midi/learn`.
pub fn midi_learn(state: &AppState, req: LearnRequest) -> Result<(), String> {
    let now = state.mono_ms() as u64;
    match req {
        LearnRequest::Start { target } => {
            if matches!(target, MidiTarget::Cue(id) if id == 0 || id > 999) {
                return Err("Cue numbers run from 1 to 999".into());
            }
            {
                let inp = state.inputs.lock().unwrap();
                if !inp.midi_enabled {
                    return Err("MIDI is off".into());
                }
                if !inp.midi_connected {
                    return Err("The MIDI device is not connected".into());
                }
            }
            let mut eng = state.midi.lock().unwrap();
            if !matches!(eng.learn_state(now), MidiLearnState::Idle) {
                return Err("Finish or cancel the control you are learning first".into());
            }
            eng.start_learn(target, now);
            Ok(())
        }
        LearnRequest::Confirm => {
            let m = state.midi.lock().unwrap().confirm_learn()?;
            state.log_event(EventSource::Ui, "midi", format!("MIDI control mapped: {}", describe_target(m.target)));
            Ok(())
        }
        LearnRequest::Cancel => {
            state.midi.lock().unwrap().cancel_learn();
            Ok(())
        }
    }
}

/// `InputsControl::ask_first` for removing the MIDI Level control.
pub fn unmap_ask_first(state: &AppState, req: &UnmapRequest) -> Option<AskFirst> {
    let ok = req.approved.as_ref()?;
    if req.target != MidiTarget::Gain || !state.safety.is_laser_on() {
        return None;
    }
    let l = Levels::now(state);
    l.raise(l.dim * l.dmx, ok)
}

/// `POST /api/midi/unmap`. Without a Level control nothing could raise the
/// MIDI level again, so removing it puts the level back to 100%.
pub fn midi_unmap(state: &AppState, target: MidiTarget) -> Result<(), String> {
    let removed = {
        let mut eng = state.midi.lock().unwrap();
        let removed = eng.unmap(target);
        if removed && target == MidiTarget::Gain {
            eng.set_current_gain(1.0);
            state.safety.set_midi_gain(1.0);
        }
        removed
    };
    if !removed {
        return Err(format!("{} has no MIDI control", describe_target(target)));
    }
    state.log_event(EventSource::Ui, "midi", format!("MIDI control removed: {}", describe_target(target)));
    Ok(())
}

pub fn describe_target(t: MidiTarget) -> String {
    match t {
        MidiTarget::Cue(id) => format!("Cue {id}"),
        MidiTarget::Blackout => "Blackout".into(),
        MidiTarget::Disarm => "Disarm".into(),
        MidiTarget::Gain => "Level".into(),
        MidiTarget::TapTempo => "Tap tempo".into(),
        MidiTarget::TimelineGo => "Timeline GO".into(),
        MidiTarget::TimelineBack => "Timeline BACK".into(),
    }
}

fn receive_osc(state: &AppState, sock: &UdpSocket, stop: &AtomicBool) {
    let mut buf = [0u8; 4096];
    let mut limiter = OscLimiter::default();
    let started = Instant::now();
    let mut last_drop_log: Option<Instant> = None;
    let mut unlogged_drops = 0u64;
    while !stop.load(Ordering::SeqCst) {
        let (len, from) = match sock.recv_from(&mut buf) {
            Ok(got) => got,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => continue,
            // An oversized packet or a refused reply (Windows) must not end OSC.
            Err(_) => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let packet = &buf[..len];
        // T122: OSC timecode on /lasercube/timecode when enabled (never arms).
        if state.osc_timecode.load(Ordering::SeqCst) {
            let now_wall = crate::live::now_ms();
            let (acts, got) = {
                let mut tc = state.timecode.lock().unwrap();
                let prev = tc.last_timecode();
                let acts = tc.handle_osc(packet, crate::timecode::TimecodeFps::Fps30, crate::timecode::clock_ms());
                let got = tc.last_timecode() != prev || !acts.is_empty();
                (acts, got)
            };
            if got {
                state.inputs.lock().unwrap().timecode_last_signal_ms = Some(now_wall);
                crate::timecode::apply_timecode_actions(state, &acts);
                continue;
            }
        }
        let Some((address, value)) = describe_osc_packet(packet) else {
            state.osc_log.lock().unwrap().push(from, "(not OSC)".into(), String::new(), false, "Ignored: not an OSC message".into());
            continue;
        };
        let (ok, result) = match decode_osc_packet(packet) {
            None if address == "#bundle" => (false, "Ignored: OSC bundles are not supported. Send single messages".into()),
            None if address.starts_with("/lasercube/status") => (false, "Ignored: this is Laser Live's own status".into()),
            None if address == "/lasercube/dimmer" || address == "/lasercube/mode" => (false, "Ignored: the value is missing or the wrong type".into()),
            None => (false, "Ignored: no such address".into()),
            Some(cmd) if !limiter.allow(&cmd, started.elapsed().as_millis() as u64) => {
                state.osc_dropped.fetch_add(1, Ordering::Relaxed);
                unlogged_drops += 1;
                // One event-log line per second at most, so a flood can't flood the log.
                if last_drop_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
                    state.log_event(
                        EventSource::Osc,
                        "osc",
                        format!("OSC rate limit: dropped {unlogged_drops} command(s) (blackout and disarm are never limited)"),
                    );
                    last_drop_log = Some(Instant::now());
                    unlogged_drops = 0;
                }
                (false, "Dropped: too many at once".into())
            }
            Some(cmd) => run_osc(state, cmd),
        };
        state.osc_log.lock().unwrap().push(from, address, value, ok, result);
    }
}

/// Act on one command. No command can arm or turn the laser on.
fn run_osc(state: &AppState, cmd: OscCommand) -> (bool, String) {
    match cmd {
        OscCommand::Blackout => {
            state.operator_blackout_by(EventSource::Osc, Some("OSC /lasercube/blackout"));
            (true, "Blackout".into())
        }
        OscCommand::Disarm => {
            state.disarm_by(EventSource::Osc, Some("OSC /lasercube/disarm"));
            (true, "Disarmed".into())
        }
        OscCommand::Cue(n) => {
            let label = state.inner.lock().unwrap().cues.iter().find(|c| c.id == n).map(|c| c.label.clone());
            state.trigger_cue_by(EventSource::Osc, n);
            match label {
                Some(l) => (true, format!("Cue {n}: {l}")),
                None => (false, format!("Ignored: there is no cue {n}")),
            }
        }
        OscCommand::Dimmer(d) => {
            let before = state.config_before();
            state.safety.set_dimmer(d);
            state.log_config_change(EventSource::Osc, before);
            (true, format!("Dimmer {:.0}%", d * 100.0))
        }
        OscCommand::Tap => {
            state.inner.lock().unwrap().tempo.tap(crate::live::now_ms());
            (true, "Tap".into())
        }
        OscCommand::Timeline(t) => match state.timeline_command(EventSource::Osc, t) {
            Ok(_) => (true, format!("Timeline {t:?}").to_lowercase().replacen('t', "T", 1)),
            Err(e) => (false, format!("Ignored: {e}")),
        },
        OscCommand::Mode(m) if m == "burn" => {
            state.set_operator_mode_by(EventSource::Osc, OperatorMode::Burn);
            (true, "Forge, disarmed".into())
        }
        OscCommand::Mode(_) => {
            state.set_operator_mode_by(EventSource::Osc, OperatorMode::Show);
            (true, "Live, disarmed".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::receive_midi;
    use crate::safety::OutputState;
    use serde_json::{json, Value};
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};

    const WAIT: Duration = Duration::from_secs(6);
    const PAD: &str = "Test pad";

    fn wait_until(what: &str, mut ok: impl FnMut() -> bool) {
        let t = Instant::now();
        while !ok() {
            assert!(t.elapsed() < WAIT, "timed out: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn osc(addr: &str, value: Option<f32>) -> Vec<u8> {
        let mut m = Vec::new();
        for text in [addr, if value.is_some() { ",f" } else { "," }] {
            m.extend(text.as_bytes());
            m.resize((m.len() / 4 + 1) * 4, 0);
        }
        m.extend(value.into_iter().flat_map(f32::to_be_bytes));
        m
    }

    fn free_port() -> u16 {
        UdpSocket::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-inputs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("inputs.json")
    }

    fn artnet(universe: u16, slots: &[u8]) -> Vec<u8> {
        let mut p = b"Art-Net\0".to_vec();
        p.extend([0x00, 0x50, 0, 14, 1, 0, universe as u8, (universe >> 8) as u8]);
        p.extend((slots.len() as u16).to_be_bytes());
        p.extend(slots);
        p
    }

    /// Our 16 channels: output enabled at `level`.
    fn desk(level: u8) -> [u8; 16] {
        let mut ch = [0u8; 16];
        ch[0] = 200;
        ch[1] = level;
        ch
    }

    fn dmx_cfg(universe: u16) -> DmxConfig {
        DmxConfig { protocol: DmxProtocol::Artnet, universe, start_address: 1, bind_ip: Ipv4Addr::LOCALHOST }
    }

    fn go_live(state: &AppState) {
        state.touch_heartbeat();
        state.safety.set_output_state(OutputState::Armed);
        state.laser_on();
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
    }

    /// B1: a rig full of other universes must not hide that ours stopped.
    #[test]
    fn dmx_goes_dark_when_our_universe_stops_on_a_busy_network() {
        let state = AppState::new(false, 0);
        let rx = DmxReceiver::start_on(&state, dmx_cfg(3), 0).unwrap();
        let to = rx.local_addr();
        assert_eq!(state.safety.dmx_gain(), 0.0, "dark until the desk speaks");
        assert_eq!(state.inputs_snapshot().dmx.status, "waiting");
        let desk_sock = UdpSocket::bind("127.0.0.1:0").unwrap();
        wait_until("our desk's level", || {
            desk_sock.send_to(&artnet(3, &desk(255)), to).unwrap();
            state.safety.dmx_gain() > 0.99
        });
        assert_eq!(state.inputs_snapshot().dmx.status, "receiving");
        // Now only universe 9 talks, every 2 ms.
        let start = Instant::now();
        while state.safety.dmx_gain() > 0.0 {
            assert!(start.elapsed() < Duration::from_millis(3_200), "still lit after our universe stopped");
            desk_sock.send_to(&artnet(9, &desk(255)), to).unwrap();
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(start.elapsed() > Duration::from_millis(2_000), "a short gap is not a loss");
        wait_until("the page says why", || {
            desk_sock.send_to(&artnet(9, &desk(255)), to).unwrap();
            let d = state.inputs_snapshot().dmx;
            d.status == "lost" && d.other_universe == Some(9)
        });
    }

    /// E6: a desk at zero is still a desk; a second one is named; a short packet is too.
    #[test]
    fn dmx_readouts_tell_zero_from_silence() {
        let state = AppState::new(false, 0);
        let rx = DmxReceiver::start_on(&state, dmx_cfg(0), 0).unwrap();
        let to = rx.local_addr();
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        a.send_to(&artnet(0, &desk(0)), to).unwrap();
        wait_until("a desk at zero counts", || state.inputs_snapshot().dmx.status == "receiving");
        let d = state.inputs_snapshot().dmx;
        assert_eq!(d.channels, Some(desk(0)));
        assert_eq!(d.gain, 0.0);
        assert_eq!(d.sender.as_deref(), Some("127.0.0.1"));
        assert!(d.signal_age_ms.unwrap() < 2_000);
        a.send_to(&artnet(0, &[200, 255]), to).unwrap();
        wait_until("short packet", || state.inputs_snapshot().dmx.short_packet);
    }

    /// B3 and E1: universe changes while running; off hands the level back.
    #[test]
    fn dmx_reconfigures_and_stops_live() {
        let state = AppState::new(false, 0);
        let rx = DmxReceiver::start_on(&state, dmx_cfg(1), 0).unwrap();
        let to = rx.local_addr();
        let a = UdpSocket::bind("127.0.0.1:0").unwrap();
        let (rx, done) = rx.reconfigure(&state, dmx_cfg(2));
        done.unwrap();
        a.send_to(&artnet(1, &desk(255)), to).unwrap();
        wait_until("the old universe is other traffic now", || state.inputs_snapshot().dmx.other_universe == Some(1));
        assert_eq!(state.safety.dmx_gain(), 0.0);
        wait_until("the new universe drives the level", || {
            a.send_to(&artnet(2, &desk(128)), to).unwrap();
            state.safety.dmx_gain() > 0.4
        });
        rx.stop(&state);
        assert_eq!(state.safety.dmx_gain(), 1.0);
        let d = state.inputs_snapshot().dmx;
        assert_eq!((d.status, d.enabled, d.channels), ("off", false, None));
    }

    fn update(c: &mut InputsControl, state: &Arc<AppState>, v: Value) -> Result<(), Refused> {
        c.update(state, serde_json::from_value(v).unwrap())
    }

    /// E1 and E3: a refused port changes nothing, and OSC keeps answering.
    #[test]
    fn osc_moves_port_live_and_keeps_the_old_one_when_refused() {
        let state = AppState::new(false, 0);
        let mut c = InputsControl::default();
        let first = free_port();
        c.configure(None, InputFlags { osc_port: Some(first), ..Default::default() });
        c.start(&state);
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let hears = |port: u16, level: f32| {
            let msg = osc("/lasercube/dimmer", Some(level));
            wait_until("OSC dimmer", || {
                tx.send_to(&msg, ("127.0.0.1", port)).unwrap();
                std::thread::sleep(Duration::from_millis(20));
                (state.safety.brightness_cap() - level).abs() < 1e-3
            });
        };
        hears(first, 0.4);
        let snap = state.inputs_snapshot().osc;
        assert_eq!(snap.status, "receiving");
        assert_eq!((snap.messages[0].address.as_str(), snap.messages[0].result.as_str(), snap.messages[0].ok), ("/lasercube/dimmer", "Dimmer 40%", true));

        let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
        let busy = taken.local_addr().unwrap().port();
        let e = update(&mut c, &state, json!({"input": "osc", "port": busy})).unwrap_err();
        assert!(e.conflict && e.message.contains("in use"), "{e:?}");
        let e = update(&mut c, &state, json!({"input": "osc", "port": 80})).unwrap_err();
        assert!(!e.conflict);
        let e = update(&mut c, &state, json!({"input": "osc", "feedback": [format!("127.0.0.1:{first}")]})).unwrap_err();
        assert!(e.message.contains("own OSC port"), "{e:?}");
        assert_eq!(c.settings().osc.port, first);
        hears(first, 0.6);

        let second = free_port();
        update(&mut c, &state, json!({"input": "osc", "port": second})).unwrap();
        hears(second, 0.8);
        assert_eq!(state.osc_port.load(Ordering::SeqCst), second);

        // Status goes out to a target added while running, and stops with it.
        let deck = UdpSocket::bind("127.0.0.1:0").unwrap();
        deck.set_read_timeout(Some(WAIT)).unwrap();
        let deck_at = deck.local_addr().unwrap().to_string();
        update(&mut c, &state, json!({"input": "osc", "feedback": [deck_at]})).unwrap();
        let mut buf = [0u8; 2048];
        let n = deck.recv(&mut buf).expect("status arrives");
        assert!(buf[..n].starts_with(b"/lasercube/status/"));

        update(&mut c, &state, json!({"input": "osc", "enabled": false})).unwrap();
        let snap = state.inputs_snapshot().osc;
        assert_eq!((snap.status, snap.sending_to.len()), ("off", 0));
        assert!(UdpSocket::bind(("127.0.0.1", second)).is_ok(), "the port is free again");
    }

    /// OSC's list says what became of each message.
    #[test]
    fn osc_list_explains_ignored_messages() {
        let state = AppState::new(false, 0);
        let mut c = InputsControl::default();
        c.configure(None, InputFlags { osc_port: Some(0), ..Default::default() });
        c.start(&state);
        let port = state.osc_port.load(Ordering::SeqCst);
        assert_ne!(port, 0);
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        let send = |addr: &str| {
            tx.send_to(&osc(addr, None), ("127.0.0.1", port)).unwrap();
        };
        send("/lasercube/nope");
        send("/lasercube/dimmer");
        send("/lasercube/cue/99");
        send("/lasercube/arm");
        tx.send_to(b"hello", ("127.0.0.1", port)).unwrap();
        wait_until("five messages", || state.inputs_snapshot().osc.messages.len() == 5);
        for m in state.inputs_snapshot().osc.messages {
            assert!(!m.ok && m.result.starts_with("Ignored"), "{m:?}");
        }
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);
        c.stop_all();
    }

    /// E2: saved settings come back; flags win for one session and are not saved.
    #[test]
    fn settings_are_saved_and_flags_are_not() {
        let file = scratch("save");
        let state = AppState::new(false, 0);
        let port = free_port();
        let mut c = InputsControl::default();
        assert_eq!(c.configure(Some(file.clone()), InputFlags { osc_port: Some(free_port()), ..Default::default() }), None);
        c.start(&state);
        assert_eq!(c.page().from_flags, ["osc"]);
        update(&mut c, &state, json!({"input": "dmx", "universe": 7, "start_address": 33})).unwrap();
        let on_disk: InputSettings = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(on_disk.osc, OscSettings::default(), "the flag's port is not saved");
        assert_eq!((on_disk.dmx.universe, on_disk.dmx.start_address), (7, 33));
        update(&mut c, &state, json!({"input": "osc", "port": port})).unwrap();
        assert!(c.page().from_flags.is_empty());
        c.stop_all();

        let mut again = InputsControl::default();
        again.configure(Some(file.clone()), InputFlags::default());
        assert_eq!((again.settings().osc.port, again.settings().dmx.universe), (port, 7));
        std::fs::write(&file, b"{ not json").unwrap();
        let mut broken = InputsControl::default();
        assert!(broken.configure(Some(file.clone()), InputFlags::default()).unwrap().contains("can't be read"));
        assert_eq!(broken.settings(), &InputSettings::default());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    fn pad_connected(state: &AppState) {
        let mut inp = state.inputs.lock().unwrap();
        inp.midi_enabled = true;
        inp.midi_connected = true;
    }

    fn learn(state: &AppState, target: MidiTarget, bytes: &[u8]) {
        midi_learn(state, LearnRequest::Start { target }).unwrap();
        receive_midi(state, PAD, bytes);
        assert_eq!(state.inputs_snapshot().midi.learn.state, "captured");
        midi_learn(state, LearnRequest::Confirm).unwrap();
    }

    /// B2: Blackout on a pad, then Laser on, relights.
    #[test]
    fn midi_blackout_does_not_leave_the_level_at_zero() {
        let state = AppState::new(false, 0);
        pad_connected(&state);
        learn(&state, MidiTarget::Blackout, &[0x90, 40, 127]);
        go_live(&state);
        receive_midi(&state, PAD, &[0x90, 40, 127]);
        assert_ne!(state.safety.output_state(), OutputState::LaserOn);
        go_live(&state);
        assert_eq!(state.safety.midi_gain(), 1.0);
    }

    #[test]
    fn midi_learn_confirm_cancel_and_unmap() {
        let state = AppState::new(false, 0);
        assert!(midi_learn(&state, LearnRequest::Start { target: MidiTarget::Cue(1) }).unwrap_err().contains("off"));
        pad_connected(&state);
        assert!(midi_learn(&state, LearnRequest::Confirm).is_err());
        midi_learn(&state, LearnRequest::Start { target: MidiTarget::Cue(1) }).unwrap();
        let l = state.inputs_snapshot().midi.learn;
        assert_eq!((l.state, l.target), ("listening", Some(MidiTarget::Cue(1))));
        assert!(l.remaining_ms.unwrap() <= crate::midi::LEARN_TIMEOUT_MS);
        assert!(midi_learn(&state, LearnRequest::Start { target: MidiTarget::Cue(2) }).is_err(), "one at a time");
        midi_learn(&state, LearnRequest::Cancel).unwrap();
        learn(&state, MidiTarget::Cue(1), &[0x90, 36, 100]);
        // The same pad for a second job is pointed out before it is confirmed.
        midi_learn(&state, LearnRequest::Start { target: MidiTarget::Cue(2) }).unwrap();
        receive_midi(&state, PAD, &[0x90, 36, 100]);
        assert_eq!(state.inputs_snapshot().midi.learn.also_used_by, [MidiTarget::Cue(1)]);
        midi_learn(&state, LearnRequest::Cancel).unwrap();
        assert_eq!(state.inputs_snapshot().midi.mappings.len(), 1);
        midi_unmap(&state, MidiTarget::Cue(1)).unwrap();
        assert!(midi_unmap(&state, MidiTarget::Cue(1)).is_err());
        // A fader that left the level low must not outlive its mapping.
        learn(&state, MidiTarget::Gain, &[0xB0, 7, 127]);
        receive_midi(&state, PAD, &[0xB0, 7, 127]);
        receive_midi(&state, PAD, &[0xB0, 7, 10]);
        assert!(state.safety.midi_gain() < 0.2);
        midi_unmap(&state, MidiTarget::Gain).unwrap();
        assert_eq!(state.safety.midi_gain(), 1.0);
        // An unmapped key still shows.
        receive_midi(&state, PAD, &[0x92, 60, 90]);
        let m = state.inputs_snapshot().midi.last_message.unwrap();
        assert_eq!((m.kind, m.channel, m.number, m.value), ("note_on", Some(3), Some(60), Some(90)));
    }

    /// T109: MIDI clock and a tap pad drive the show tempo.
    #[test]
    fn midi_clock_and_tap_pad_set_the_tempo() {
        let state = AppState::new(false, 0);
        pad_connected(&state);
        let bpm = |s: &AppState| s.inner.lock().unwrap().tempo.snapshot(crate::live::now_ms()).bpm.unwrap_or(0.0);
        let mut acts = Vec::new();
        for i in 0..240 {
            let at = i as f64 * 60_000.0 / 140.0 / 24.0;
            acts.extend(state.midi.lock().unwrap().handle_bytes(PAD, &[0xF8], at));
        }
        assert!(acts.len() <= 10, "once per beat, not per tick: {}", acts.len());
        crate::midi::apply_midi_actions(&state, &acts);
        assert!((bpm(&state) - 140.0).abs() < 1.0, "{}", bpm(&state));
        learn(&state, MidiTarget::TapTempo, &[0x90, 50, 127]);
        // A busy machine sleeps longer than asked, so go by the beats as they fell.
        let mut taps = Vec::new();
        for _ in 0..5 {
            taps.push(std::time::Instant::now());
            receive_midi(&state, PAD, &[0x90, 50, 127]);
            receive_midi(&state, PAD, &[0x80, 50, 0]);
            std::thread::sleep(Duration::from_millis(400));
        }
        let want = 60.0 * 4.0 / (taps[4] - taps[0]).as_secs_f32();
        assert!((bpm(&state) - want).abs() < 5.0, "{} of {want}", bpm(&state));
    }

    fn http(port: u16, method: &str, path: &str, body: &str, host: &str) -> (u16, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nOrigin: http://{host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = Vec::new();
        let _ = s.read_to_end(&mut out);
        let at = out.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
        let code = std::str::from_utf8(&out[9..12]).unwrap().parse().unwrap();
        (code, out[at + 4..].to_vec())
    }

    /// Every new route: works, refuses a foreign Host, and can't arm or light
    /// the laser from any state.
    #[test]
    fn input_routes_work_and_can_never_arm() {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let st = state.clone();
        std::thread::spawn(move || crate::server::serve_http(listener, st, Vec::new().into()));
        let busy = UdpSocket::bind("127.0.0.1:0").unwrap();
        let taken = busy.local_addr().unwrap().port();
        let deck = UdpSocket::bind("127.0.0.1:0").unwrap();
        let osc = json!({"input": "osc", "enabled": true, "port": free_port(), "feedback": [deck.local_addr().unwrap().to_string()]}).to_string();
        let osc_taken = json!({"input": "osc", "port": taken}).to_string();
        let calls: Vec<(&str, &str, &str, u16)> = vec![
            ("GET", "/api/inputs", "", 200),
            ("POST", "/api/inputs", &osc, 200),
            ("POST", "/api/inputs", &osc_taken, 409),
            ("POST", "/api/inputs", r#"{"input":"dmx","universe":4}"#, 200),
            ("POST", "/api/inputs", r#"{"input":"dmx","universe":40000}"#, 400),
            ("POST", "/api/inputs", r#"{"input":"dmx","start_address":498}"#, 400),
            ("POST", "/api/inputs", r#"{"input":"midi","enabled":true,"device":""}"#, 400),
            ("POST", "/api/inputs", r#"{"input":"midi","enabled":true,"device":"No such pad"}"#, 200),
            ("POST", "/api/midi/learn", r#"{"action":"start","target":{"kind":"cue","id":1}}"#, 400),
            ("POST", "/api/midi/learn", r#"{"action":"cancel"}"#, 200),
            ("POST", "/api/midi/learn", r#"{"action":"arm"}"#, 400),
            ("POST", "/api/midi/unmap", r#"{"target":{"kind":"blackout"}}"#, 400),
            ("POST", "/api/inputs", r#"{"input":"midi","enabled":false}"#, 200),
            ("POST", "/api/inputs", r#"{"input":"laser","enabled":true}"#, 400),
            ("GET", "/api/osc/addresses", "", 200),
            ("GET", "/api/fixtures/gdtf", "", 200),
            ("GET", "/api/fixtures/ma2", "", 200),
        ];
        for start in [OutputState::Disarmed, OutputState::Armed] {
            state.touch_heartbeat();
            state.safety.set_output_state(start);
            for (method, path, body, want) in &calls {
                let (code, got) = http(port, method, path, body, "127.0.0.1");
                assert_eq!(code, *want, "{method} {path} {body}: {}", String::from_utf8_lossy(&got));
                assert_eq!(http(port, method, path, body, "evil.example").0, 403, "{method} {path}");
                assert_eq!(state.safety.output_state(), start, "{method} {path} {body}");
            }
        }
        let page: Value = serde_json::from_slice(&http(port, "GET", "/api/inputs", "", "127.0.0.1").1).unwrap();
        assert_eq!(page["settings"]["dmx"]["universe"], 4);
        assert!(page["networks"].as_array().is_some_and(|n| !n.is_empty()));
        assert!(http(port, "GET", "/api/fixtures/gdtf", "", "127.0.0.1").1.starts_with(b"PK"));
        state.input_control.lock().unwrap().stop_all();
    }

    /// Tests that turn DMX on as the console does share the real Art-Net port,
    /// which Windows gives to one of them at a time.
    fn artnet_port() -> std::sync::MutexGuard<'static, ()> {
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        ONE.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// T288: one engine behind HTTP, and a POST that returns the status and the body.
    fn served() -> (Arc<AppState>, impl Fn(&str, Value) -> (u16, Value)) {
        let state = AppState::new(false, 0);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let st = state.clone();
        std::thread::spawn(move || crate::server::serve_http(listener, st, Vec::new().into()));
        (state, move |path: &str, body: Value| {
            let (code, got) = http(port, "POST", path, &body.to_string(), "127.0.0.1");
            (code, serde_json::from_slice(&got).unwrap())
        })
    }

    fn close(v: &Value, want: f32) -> bool {
        (v.as_f64().unwrap() as f32 - want).abs() < 1e-4
    }

    /// T288: the console looked while armed, the light came on, then the change landed.
    #[test]
    fn light_that_came_on_after_the_check_is_asked_about() {
        let _port = artnet_port();
        let (state, post) = served();
        let dmx = |enabled: bool, approved: Value| json!({"input": "dmx", "enabled": enabled, "network": "127.0.0.1", "approved": approved});
        let on = |s: &AppState| s.inputs_snapshot().dmx.enabled;
        go_live(&state);
        let (code, body) = post("/api/inputs", dmx(true, json!({})));
        assert_eq!((code, &body["light"]["change"]), (409, &json!("dark")), "{body}");
        assert!(!on(&state) && state.safety.dmx_gain() == 1.0, "nothing changed");
        // An approval for something else is no approval for this.
        assert_eq!(post("/api/inputs", dmx(true, json!({"raise": {"from": 0.0, "to": 1.0}}))).0, 409);
        assert_eq!(post("/api/inputs", dmx(true, json!({"dark": true}))).0, 200);
        assert!(on(&state) && state.safety.dmx_gain() == 0.0);
        // The same settings again restart nothing, so there is nothing to ask.
        assert_eq!(post("/api/inputs", dmx(true, json!({}))).0, 200);
        assert_eq!(post("/api/inputs", json!({"input": "dmx", "universe": 5, "approved": {}})).0, 409);

        // Off raises it. Waiting for a desk that never came counts as 0%.
        let (code, body) = post("/api/inputs", dmx(false, json!({})));
        assert_eq!((code, &body["light"]["change"]), (409, &json!("raise")), "{body}");
        assert!(close(&body["light"]["from"], 0.0) && close(&body["light"]["to"], 0.1), "{body}");
        assert!(on(&state) && state.safety.dmx_gain() == 0.0, "nothing changed");
        // Dark: no question, however the approval reads.
        state.operator_blackout_by(EventSource::Ui, None);
        assert_eq!(post("/api/inputs", dmx(false, json!({}))).0, 200);
        assert!(!on(&state) && state.safety.dmx_gain() == 1.0);
        // Without the new field nothing is compared, lit or not.
        go_live(&state);
        for enabled in [true, false] {
            let (code, body) = post("/api/inputs", json!({"input": "dmx", "enabled": enabled, "network": "127.0.0.1"}));
            assert_eq!(code, 200, "{body}");
            assert_eq!(on(&state), enabled);
        }
        assert_eq!(state.safety.output_state(), OutputState::LaserOn);
        state.input_control.lock().unwrap().stop_all();
    }

    /// T288: an answer covers the raise it was given for, and no bigger one.
    #[test]
    fn an_answer_from_before_a_level_change_is_asked_again() {
        let _port = artnet_port();
        let (state, post) = served();
        assert_eq!(post("/api/inputs", json!({"input": "dmx", "enabled": true, "network": "127.0.0.1"})).0, 200);
        go_live(&state);
        let off = |from: f32, to: f32| json!({"input": "dmx", "enabled": false, "approved": {"raise": {"from": from, "to": to}}});
        // Approved at dimmer 10%, desk 50%.
        state.safety.set_dmx_gain(0.5);
        state.safety.set_dimmer(0.4);
        let (code, body) = post("/api/inputs", off(0.05, 0.1));
        assert!(code == 409 && close(&body["light"]["from"], 0.2) && close(&body["light"]["to"], 0.4), "{body}");
        // Same end level, but the desk has faded since: a bigger jump.
        state.safety.set_dmx_gain(0.1);
        assert_eq!(post("/api/inputs", off(0.2, 0.4)).0, 409);
        state.safety.set_dmx_gain(0.5);
        assert_eq!(post("/api/inputs", off(0.2, 0.4 - 0.002)).0, 409, "over the tolerance");
        assert_eq!(state.safety.dmx_gain(), 0.5, "nothing changed");
        assert_eq!(post("/api/inputs", off(0.2, 0.4 - 0.0003)).0, 200, "rounding");
        assert_eq!(state.safety.dmx_gain(), 1.0);
        state.input_control.lock().unwrap().stop_all();
    }

    /// T288: flashes and beats are not level changes.
    #[test]
    fn strobe_phase_and_audio_do_not_bring_the_question_back() {
        let _port = artnet_port();
        let state = AppState::new(false, 0);
        let mut c = InputsControl::default();
        update(&mut c, &state, json!({"input": "dmx", "enabled": true, "network": "127.0.0.1"})).unwrap();
        go_live(&state);
        {
            let mut inp = state.inputs.lock().unwrap();
            inp.dmx.channels = Some(desk(204)); // 80%
            inp.dmx.strobe_hz = Some(5.0);
            inp.audio_enabled = true;
        }
        let asks = |c: &InputsControl, approved: Value| c.ask_first(&state, &serde_json::from_value(json!({"input": "dmx", "enabled": false, "approved": approved})).unwrap());
        for (flash, audio) in [(0.0, 1.0), (0.8, 0.3), (0.0, 0.6)] {
            state.safety.set_dmx_gain(flash);
            state.safety.set_audio_gain(audio);
            assert_eq!(asks(&c, json!({"raise": {"from": 0.08, "to": 0.1}})), None);
            let Some(AskFirst::Raise { from, to, audio: a }) = asks(&c, json!({})) else { panic!("no question") };
            assert!((from - 0.08).abs() < 1e-5 && (to - 0.1).abs() < 1e-5 && a == audio, "{from} {to} {a}");
        }
        // A desk that went away holds the output at 0, strobing before or not.
        state.inputs.lock().unwrap().dmx.lost = true;
        state.safety.set_dmx_gain(0.0);
        assert!(asks(&c, json!({"raise": {"from": 0.08, "to": 0.1}})).is_some());
        c.stop_all();
    }

    /// T288, MIDI: off, another device and removing Level all hand the level back.
    #[test]
    fn midi_changes_are_asked_about_too() {
        let (state, post) = served();
        pad_connected(&state);
        learn(&state, MidiTarget::Gain, &[0xB0, 7, 127]);
        state.safety.set_midi_gain(0.5);
        go_live(&state);
        let unmap = |approved: Value| json!({"target": {"kind": "gain"}, "approved": approved});
        for approved in [json!({}), json!({"dark": true}), json!({"raise": {"from": 0.08, "to": 0.1}})] {
            for (path, mut body) in [
                ("/api/inputs", json!({"input": "midi", "enabled": false})),
                ("/api/inputs", json!({"input": "midi", "device": "Other pad"})),
                ("/api/midi/unmap", unmap(json!(null))),
            ] {
                body["approved"] = approved.clone();
                let (code, got) = post(path, body);
                assert!(code == 409 && close(&got["light"]["from"], 0.05) && close(&got["light"]["to"], 0.1), "{path} {got}");
            }
        }
        assert_eq!((state.safety.midi_gain(), state.inputs_snapshot().midi.mapping_count), (0.5, 1), "nothing changed");
        assert_eq!(post("/api/midi/unmap", unmap(json!({"raise": {"from": 0.05, "to": 0.1}}))).0, 200);
        assert_eq!((state.safety.midi_gain(), state.inputs_snapshot().midi.mapping_count), (1.0, 0));
        // A level already at 100% is no raise.
        assert_eq!(post("/api/inputs", json!({"input": "midi", "enabled": false, "approved": {}})).0, 200);
    }

    /// T288: Blackout and Disarm never wait for an input change.
    #[test]
    fn stops_do_not_wait_for_an_input_change() {
        let (state, post) = served();
        for (path, want) in [("/api/blackout", OutputState::Armed), ("/api/disarm", OutputState::Disarmed)] {
            go_live(&state);
            let _changing = state.input_control.lock().unwrap();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::scope(|s| {
                s.spawn(|| tx.send(post(path, json!({})).0).unwrap());
                wait_until("the stop", || state.safety.output_state() == want);
            });
            assert_eq!(rx.recv().unwrap(), 200);
        }
    }
}
