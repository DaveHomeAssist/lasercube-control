//! Watch remote: a small, paired HTTP listener for a phone app, which speaks
//! for the watch (docs/specs/watch-remote-v1.md).
//!
//! - It can stop the laser and run the show. It has no command that arms or
//!   turns the laser on, and it never touches the console heartbeat, so it can
//!   never keep an unattended laser lit (S1, S2).
//! - Off by default, on one chosen network address, and it serves nothing but
//!   the four `/remote/v1/` requests. The console stays on 127.0.0.1 (S6).
//! - Every request and answer is signed with a key only that phone and this
//!   engine hold. Unsigned requests do nothing, Blackout included (S5).
//! - Blackout and Disarm are never rate limited or refused for being old,
//!   repeated or from before a restart (S3).

use crate::events::EventSource;
use crate::osc::{Bucket, TimelineOsc, OSC_CUE_BURST, OSC_CUE_PER_SEC, OSC_DIMMER_PER_SEC};
use crate::safety::OutputState;
use crate::server::{AppState, OperatorMode};
use crate::sha256::{sha256, sha256_hex};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const DEFAULT_PORT: u16 = 8790;
pub const PROTOCOL: u32 = 1;
pub const MAX_DEVICES: usize = 8;
/// A cue, GO or level tapped longer ago than this is dropped (S4).
pub const STALE_MS: u64 = 2_000;
/// The phone's estimate of the engine clock may run this far ahead.
const AHEAD_MS: u64 = 1_000;
/// How long the QR code works.
pub const PAIRING_TIME: Duration = Duration::from_secs(120);
const MAX_CONNECTIONS: usize = 8;
const MAX_HEAD: usize = 4 * 1024;
const MAX_BODY: usize = 4 * 1024;
/// For the whole request, so a slow sender can't hold a place.
const READ_TIME: Duration = Duration::from_secs(2);
const RECENT_MS: u64 = 3_000;

// ---------- Signing ----------

type Key = [u8; 32];

/// HMAC-SHA256 (RFC 2104).
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut block = [0u8; 64];
    if key.len() > 64 {
        block[..32].copy_from_slice(&sha256(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let pad = |with: u8, rest: &[u8]| {
        let mut m: Vec<u8> = block.iter().map(|b| b ^ with).collect();
        m.extend_from_slice(rest);
        sha256(&m)
    };
    pad(0x5c, &pad(0x36, data))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Key> {
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// The signature of a request: the path is part of it.
pub fn sign_request(key: &[u8], path: &str, body: &[u8]) -> String {
    let mut m = format!("laserlive-remote-1\nrequest\n{path}\n").into_bytes();
    m.extend_from_slice(body);
    hex(&hmac_sha256(key, &m))
}

/// The signature of an answer. It covers the request's signature, so an old
/// "laser is off" can't be played back as the answer to a new Blackout.
pub fn sign_answer(key: &[u8], request_sig: &str, body: &[u8]) -> String {
    let mut m = format!("laserlive-remote-1\nanswer\n{request_sig}\n").into_bytes();
    m.extend_from_slice(body);
    hex(&hmac_sha256(key, &m))
}

/// Both sides make the device key from the one-time secret in the QR code.
/// Neither the secret nor the key crosses the network.
pub fn device_key(secret: &[u8], device: &str, nonce: &str, salt: &str) -> Key {
    hmac_sha256(secret, format!("laserlive-remote-1\ndevice key\n{device}\n{nonce}\n{salt}").as_bytes())
}

/// Compares every byte whatever the first difference is.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |d, (x, y)| d | (x ^ y)) == 0
}

fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut b = [0u8; N];
    getrandom::fill(&mut b).map_err(|e| format!("This computer gave no random numbers, so nothing was paired: {e}"))?;
    Ok(b)
}

// ---------- Settings and paired phones ----------

/// Saved in `inputs.json` with the other inputs. Keys are never here.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WatchSettings {
    pub enabled: bool,
    pub port: u16,
    /// The one address to listen on. None until the operator picks it.
    pub network: Option<Ipv4Addr>,
    /// The network adapter it was on, to follow it when its address changes.
    pub adapter: String,
}

impl Default for WatchSettings {
    fn default() -> Self {
        Self { enabled: false, port: DEFAULT_PORT, network: None, adapter: String::new() }
    }
}

/// One paired phone as saved in `remote.json`, readable by this user only.
#[derive(Clone, Serialize, Deserialize)]
struct Saved {
    id: String,
    name: String,
    key: String,
    paired_at_ms: u64,
}

struct Device {
    saved: Saved,
    key: Key,
    last_seq: u64,
    cues: Bucket,
    levels: Bucket,
    seen_ms: Option<u64>,
}

impl Device {
    fn new(saved: Saved) -> Option<Self> {
        let key = unhex(&saved.key)?;
        Some(Self {
            saved,
            key,
            last_seq: 0,
            cues: Bucket::new(OSC_CUE_PER_SEC, OSC_CUE_BURST),
            levels: Bucket::new(OSC_DIMMER_PER_SEC, 30.0),
            seen_ms: None,
        })
    }
}

struct Pairing {
    secret: Key,
    until: Instant,
}

#[derive(Default)]
struct Inner {
    /// Names this engine run.
    run: String,
    file: Option<PathBuf>,
    devices: Vec<Device>,
    pairing: Option<Pairing>,
    /// Where the listener is now.
    at: Option<(Ipv4Addr, u16)>,
    error: Option<String>,
    last_refused_log: Option<Instant>,
}

/// The paired phones and the state of the listener. Never held while a
/// command runs.
#[derive(Default)]
pub struct Remote(Mutex<Inner>);

/// `state.inputs.watch`.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct WatchSnapshot {
    pub enabled: bool,
    /// `off`, `listening`, `receiving` or `error`.
    pub status: &'static str,
    pub error: Option<String>,
    pub address: Option<String>,
    pub phones: Vec<PhoneSnapshot>,
    /// Time left on the QR code, while one is on screen.
    pub pairing_ms: Option<u64>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct PhoneSnapshot {
    pub id: String,
    pub name: String,
    pub paired_at_ms: u64,
    pub seen_age_ms: Option<u64>,
}

/// `POST /api/remote`, from the console only.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum RemoteRequest {
    /// Start pairing; the answer carries the text of the QR code.
    Pair,
    Cancel,
    Remove { id: String },
}

fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(40).collect();
    match s.trim() {
        "" => "Phone".into(),
        t => t.into(),
    }
}

fn computer_name() -> String {
    #[cfg(unix)]
    {
        let mut b = [0u8; 256];
        // SAFETY: `b` outlives the call and its length is passed.
        if unsafe { libc::gethostname(b.as_mut_ptr().cast(), b.len() - 1) } == 0 {
            let end = b.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf8_lossy(&b[..end]);
            let name = name.trim_end_matches(".local");
            if !name.is_empty() {
                return name.into();
            }
        }
    }
    std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Laser Live".into())
}

fn percent(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Write for this user only, then swap in.
fn write_private(file: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension("json.tmp");
    // A leftover file would keep its own permissions.
    let _ = std::fs::remove_file(&tmp);
    let mut open = std::fs::OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    // On Windows the per-user data folder already keeps other users out.
    let mut f = open.open(&tmp)?;
    f.write_all(data)?;
    drop(f);
    std::fs::rename(&tmp, file)
}

impl Inner {
    fn save(&self) -> Result<(), String> {
        let Some(file) = &self.file else { return Ok(()) };
        let list: Vec<&Saved> = self.devices.iter().map(|d| &d.saved).collect();
        serde_json::to_vec_pretty(&list)
            .map_err(std::io::Error::from)
            .and_then(|b| write_private(file, &b))
            .map_err(|e| format!("The list of paired phones could not be saved: {e}"))
    }

    fn pairing(&mut self) -> Option<&Pairing> {
        if self.pairing.as_ref().is_some_and(|p| Instant::now() >= p.until) {
            self.pairing = None;
        }
        self.pairing.as_ref()
    }
}

impl Remote {
    /// Read the paired phones. Returns a warning when they can't be read.
    pub fn load(&self, file: Option<PathBuf>) -> Option<String> {
        let mut inner = self.0.lock().unwrap();
        if inner.run.is_empty() {
            match random::<8>() {
                Ok(r) => inner.run = hex(&r),
                Err(e) => return Some(e),
            }
        }
        let mut warning = None;
        if let Some(f) = &file {
            match std::fs::read(f).map(|b| serde_json::from_slice::<Vec<Saved>>(&b)) {
                Ok(Ok(list)) => inner.devices = list.into_iter().filter_map(Device::new).take(MAX_DEVICES).collect(),
                Ok(Err(_)) => warning = Some("The list of paired phones can't be read. Pair them again".into()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => warning = Some(format!("The list of paired phones can't be read ({e}). Pair them again")),
            }
        }
        inner.file = file;
        warning
    }

    pub fn snapshot(&self) -> WatchSnapshot {
        let now = crate::live::now_ms();
        let mut inner = self.0.lock().unwrap();
        let pairing_ms = inner.pairing().map(|p| p.until.saturating_duration_since(Instant::now()).as_millis() as u64);
        let phones: Vec<PhoneSnapshot> = inner
            .devices
            .iter()
            .map(|d| PhoneSnapshot {
                id: d.saved.id.clone(),
                name: d.saved.name.clone(),
                paired_at_ms: d.saved.paired_at_ms,
                seen_age_ms: d.seen_ms.map(|t| now.saturating_sub(t)),
            })
            .collect();
        WatchSnapshot {
            enabled: inner.at.is_some() || inner.error.is_some(),
            status: match () {
                _ if inner.error.is_some() => "error",
                _ if inner.at.is_none() => "off",
                _ if phones.iter().any(|p| p.seen_age_ms.is_some_and(|a| a < RECENT_MS)) => "receiving",
                _ => "listening",
            },
            error: inner.error.clone(),
            address: inner.at.map(|(a, p)| format!("{a}:{p}")),
            phones,
            pairing_ms,
        }
    }

    pub(crate) fn set_listening(&self, at: Option<(Ipv4Addr, u16)>, error: Option<String>) {
        let mut inner = self.0.lock().unwrap();
        if inner.at != at {
            inner.pairing = None; // its QR code names the old address
        }
        inner.at = at;
        inner.error = error;
    }

    /// `POST /api/remote`.
    pub fn manage(&self, state: &AppState, req: RemoteRequest) -> Result<Value, String> {
        match req {
            RemoteRequest::Pair => {
                let mut inner = self.0.lock().unwrap();
                let Some((address, port)) = inner.at else { return Err("Turn the watch remote on first".into()) };
                if inner.devices.len() >= MAX_DEVICES {
                    return Err(format!("{MAX_DEVICES} phones are paired already. Remove one first"));
                }
                let secret = random::<32>()?;
                inner.pairing = Some(Pairing { secret, until: Instant::now() + PAIRING_TIME });
                Ok(json!({ "qr": format!("laserlive://pair?h={address}&p={port}&s={}&n={}", hex(&secret), percent(&computer_name())) }))
            }
            RemoteRequest::Cancel => {
                self.0.lock().unwrap().pairing = None;
                Ok(json!({}))
            }
            RemoteRequest::Remove { id } => {
                let (name, saved) = {
                    let mut inner = self.0.lock().unwrap();
                    let at = inner.devices.iter().position(|d| d.saved.id == id).ok_or("That phone is not paired")?;
                    let gone = inner.devices.remove(at);
                    (gone.saved.name, inner.save())
                };
                state.log_event(EventSource::Remote, "remote", format!("Watch remote removed: {name}"));
                // It is cut off now, but would come back with the old file.
                saved.map(|()| json!({})).map_err(|e| format!("{name} is cut off until the next start. {e}"))
            }
        }
    }

    fn log_refused(&self, state: &AppState, from: &str, why: &str) {
        let mut inner = self.0.lock().unwrap();
        // One line in 10 s at most, so a stranger can't flood the log.
        if inner.last_refused_log.is_none_or(|t| t.elapsed() >= Duration::from_secs(10)) {
            inner.last_refused_log = Some(Instant::now());
            drop(inner);
            state.log_event(EventSource::Remote, "security", format!("Watch remote refused {from}: {why}"));
        }
    }
}

// ---------- Requests ----------

#[derive(Deserialize)]
struct Envelope {
    #[serde(default)]
    device: String,
    #[serde(default)]
    run: String,
    #[serde(default)]
    seq: u64,
    #[serde(default)]
    at: u64,
    /// Fresh for every request, so no two requests have the same signature.
    #[serde(default)]
    nonce: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    cmd: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Blackout {},
    Disarm {},
    Cue { id: usize },
    Go {},
    Level { value: f32 },
}

/// Why a command did not run: a word for the app and a sentence for the person.
type Refusal = (&'static str, String);

#[derive(Clone, Debug, Serialize)]
pub struct Pad {
    pub id: usize,
    pub label: String,
    pub color: String,
}

#[derive(Clone, Debug, Serialize)]
struct Timeline {
    state: crate::timeline::TransportState,
    position_ms: u64,
    length_ms: u64,
    next: Option<String>,
    blocked: Option<String>,
}

/// What the watch shows. Built without making a laser frame.
#[derive(Clone, Debug, Serialize)]
struct Status {
    /// Engine clock, in ms since it started.
    now: u64,
    run: String,
    output: OutputState,
    /// Not lit, as far as software can tell: with a cube, its own output flag
    /// reads 0 too. This is not a measurement of light.
    dark: bool,
    simulator: bool,
    cube_connected: bool,
    cube_output: Option<bool>,
    locked: bool,
    mode: OperatorMode,
    blind: bool,
    dimmer: f32,
    /// After DMX, MIDI and audio.
    effective: f32,
    cue: Option<usize>,
    /// None when the show has no timeline.
    timeline: Option<Timeline>,
    fault: Option<String>,
    notice: Option<String>,
    pads_rev: String,
}

fn pads(state: &AppState) -> (Vec<Pad>, String) {
    let list: Vec<Pad> = {
        let inner = state.inner.lock().unwrap();
        inner.cues.iter().map(|c| Pad { id: c.id, label: c.label.clone(), color: c.color.clone() }).collect()
    };
    let rev = sha256_hex(&serde_json::to_vec(&list).unwrap_or_default())[..8].to_string();
    (list, rev)
}

/// With the cube unplugged nothing can read its flag, so only a flag last seen
/// on counts against it.
fn is_dark(output: OutputState, simulator: bool, connected: bool, flag: Option<bool>) -> bool {
    output != OutputState::LaserOn && (simulator || if connected { flag == Some(false) } else { flag != Some(true) })
}

fn status(state: &AppState) -> Status {
    let live = state.live_snapshot();
    let (list, pads_rev) = pads(state);
    let t = state.timeline_snapshot(true);
    let next = t.next_index.and_then(|i| t.entries.get(i)).map(|e| {
        if !e.label.is_empty() {
            return e.label.clone();
        }
        list.iter().find(|p| p.id == e.cue_id).map_or_else(|| format!("Cue {}", e.cue_id), |p| p.label.clone())
    });
    let timeline = (t.entry_count > 0).then_some(Timeline { state: t.state, position_ms: t.position_ms, length_ms: t.length_ms, next, blocked: t.blocked });
    let (mode, blind, cue, notice) = {
        let inner = state.inner.lock().unwrap();
        (inner.op_mode, inner.blind.is_some(), list.iter().any(|p| p.id == inner.active_cue).then_some(inner.active_cue), inner.last_event.clone())
    };
    let s = &state.safety;
    let dimmer = s.brightness_cap();
    let output = s.output_state();
    let simulator = !state.allow_usb;
    let short = |t: String| t.chars().take(120).collect::<String>();
    Status {
        now: state.mono_ms() as u64,
        run: state.remote.0.lock().unwrap().run.clone(),
        output,
        dark: is_dark(output, simulator, live.usb_connected, live.cube_output_enabled),
        simulator,
        cube_connected: live.usb_connected,
        cube_output: live.cube_output_enabled,
        locked: state.paused_reason().is_some(),
        mode,
        blind,
        dimmer,
        effective: dimmer * s.dmx_gain() * s.midi_gain() * s.audio_gain(),
        cue,
        timeline,
        fault: live.fault.then(|| short(live.verdict)),
        notice: notice.map(short),
        pads_rev,
    }
}

/// Act on one command. No branch here can arm, turn the laser on or refresh
/// the console heartbeat.
fn run(state: &AppState, name: &str, cmd: Command) -> Result<String, Refusal> {
    let who = format!("Watch remote ({name})");
    match cmd {
        Command::Blackout {} => {
            state.operator_blackout_by(EventSource::Remote, Some(&who));
            return Ok("Blackout".into());
        }
        Command::Disarm {} => {
            state.disarm_by(EventSource::Remote, Some(&who));
            return Ok("Disarmed".into());
        }
        _ => {}
    }
    if state.inner.lock().unwrap().op_mode != OperatorMode::Show {
        return Err(("forge", "Not in Forge. Switch to Live at the console".into()));
    }
    match cmd {
        Command::Cue { id } => {
            let label = state.inner.lock().unwrap().cues.iter().find(|c| c.id == id).map(|c| c.label.clone());
            let label = label.ok_or_else(|| ("no_cue", format!("There is no cue {id}")))?;
            state.log_event(EventSource::Remote, "remote", format!("{who}: cue {id}"));
            state.trigger_cue_by(EventSource::Remote, id);
            Ok(label)
        }
        Command::Go {} => {
            state.log_event(EventSource::Remote, "remote", format!("{who}: GO"));
            state.timeline_command(EventSource::Remote, TimelineOsc::Go).map(|()| "GO".into()).map_err(|e| ("timeline", e))
        }
        Command::Level { value } => {
            if !(0.0..=1.0).contains(&value) {
                return Err(("bad", "Level runs from 0 to 1".into()));
            }
            state.safety.set_dimmer(value);
            let pct = format!("{:.0}%", value * 100.0);
            // One line for a turn of the crown.
            state.events.lock().unwrap().push_keyed(EventSource::Remote, "config", &format!("remote level {name}"), format!("{who}: dimmer {pct}"));
            Ok(pct)
        }
        Command::Blackout {} | Command::Disarm {} => unreachable!("handled above"),
    }
}

/// Check order, age and rate, then run. Stops skip all three.
fn command(state: &AppState, env: &Envelope) -> Result<String, Refusal> {
    let cmd = serde_json::from_value::<Command>(env.cmd.clone());
    let now = state.mono_ms() as u64;
    let name = {
        let mut inner = state.remote.0.lock().unwrap();
        let same_run = env.run == inner.run;
        let Some(d) = inner.devices.iter_mut().find(|d| d.saved.id == env.device) else {
            return Err(("unpaired", "This phone is not paired any more".into()));
        };
        let name = d.saved.name.clone();
        let stop = matches!(cmd, Ok(Command::Blackout {} | Command::Disarm {}));
        let mut check = || -> Result<(), Refusal> {
            if !same_run {
                return if stop { Ok(()) } else { Err(("old_run", "Laser Live was restarted. Try again".into())) };
            }
            let repeat = env.seq <= d.last_seq;
            // A stop moves the count on too, so a cue held up behind it can't
            // fire after it.
            d.last_seq = d.last_seq.max(env.seq);
            if stop {
                return Ok(());
            }
            if repeat {
                return Err(("repeat", "Already handled".into()));
            }
            if env.at.saturating_add(STALE_MS) < now {
                return Err(("stale", "Arrived too late, so it was not run".into()));
            }
            if env.at > now + AHEAD_MS {
                return Err(("clock", "The watch clock is off. Try again".into()));
            }
            let ok = match &cmd {
                Ok(Command::Level { .. }) => d.levels.take(now),
                _ => d.cues.take(now),
            };
            if ok { Ok(()) } else { Err(("busy", "Too many at once".into())) }
        };
        check().map(|()| name.clone()).map_err(|e| (name, e))
    };
    let refused = |name: &str, (code, why): Refusal| {
        state.log_event(EventSource::Remote, "remote", format!("Watch remote ({name}) refused: {why}"));
        (code, why)
    };
    let name = name.map_err(|(n, e)| refused(&n, e))?;
    let cmd = cmd.map_err(|_| refused(&name, ("unknown", "The watch cannot do that".into())))?;
    run(state, &name, cmd).map_err(|e| refused(&name, e))
}

struct Answer {
    code: &'static str,
    body: Vec<u8>,
    sig: Option<String>,
}

impl Answer {
    fn refuse(code: &'static str, why: &str) -> Self {
        Self { code, body: json!({ "error": why }).to_string().into_bytes(), sig: None }
    }
    fn signed(key: &[u8], request_sig: &str, body: Value) -> Self {
        let body = body.to_string().into_bytes();
        Self { code: "200 OK", sig: Some(sign_answer(key, request_sig, &body)), body }
    }
}

const UNPAIRED: &str = "Not paired with this computer";

fn pair(state: &AppState, env: &Envelope, path: &str, body: &[u8], sig: &str) -> Result<Answer, String> {
    let name = clean_name(&env.name);
    let (secret, device, salt) = {
        let mut inner = state.remote.0.lock().unwrap();
        let Some(secret) = inner.pairing().map(|p| p.secret) else { return Err("no QR code is on screen".into()) };
        if !same(&sign_request(&secret, path, body), sig) {
            return Err("wrong pairing code".into());
        }
        let (device, salt) = (hex(&random::<8>()?), hex(&random::<16>()?));
        let key = device_key(&secret, &device, &env.nonce, &salt);
        let saved = Saved { id: device.clone(), name: name.clone(), key: hex(&key), paired_at_ms: crate::live::now_ms() };
        inner.devices.push(Device::new(saved).ok_or("bad key")?);
        if let Err(e) = inner.save() {
            inner.devices.pop();
            return Err(e);
        }
        inner.pairing = None; // it works once
        (secret, device, salt)
    };
    state.log_event(EventSource::Remote, "remote", format!("Watch remote paired: {name}"));
    Ok(Answer::signed(&secret, sig, json!({ "v": PROTOCOL, "device": device, "salt": salt, "computer": computer_name() })))
}

fn answer(state: &AppState, from: &str, path: &str, sig: &str, body: &[u8]) -> Answer {
    let refuse = |why: &str| {
        state.remote.log_refused(state, from, why);
        Answer::refuse("401 Unauthorized", UNPAIRED)
    };
    let Ok(env) = serde_json::from_slice::<Envelope>(body) else { return refuse("not a remote request") };
    if !(8..=64).contains(&env.nonce.len()) {
        return refuse("not a remote request");
    }
    if path == "/remote/v1/pair" {
        return pair(state, &env, path, body, sig).unwrap_or_else(|why| refuse(&why));
    }
    let (key, run_id, seq) = {
        let mut inner = state.remote.0.lock().unwrap();
        let run_id = inner.run.clone();
        let known = inner.devices.iter_mut().find(|d| d.saved.id == env.device && same(&sign_request(&d.key, path, body), sig));
        match known {
            Some(d) => {
                d.seen_ms = Some(crate::live::now_ms());
                (d.key, run_id, d.last_seq)
            }
            None => {
                drop(inner);
                return refuse("it is not paired");
            }
        }
    };
    let reply = match path {
        "/remote/v1/hello" => json!({ "v": PROTOCOL, "run": run_id, "seq": seq, "computer": computer_name(), "pads": pads(state).0, "status": status(state) }),
        "/remote/v1/status" => json!({ "v": PROTOCOL, "status": status(state) }),
        "/remote/v1/command" => {
            let done = command(state, &env);
            let (ok, code, text) = match done {
                Ok(t) => (true, "ok", t),
                Err((code, t)) => (false, code, t),
            };
            json!({ "v": PROTOCOL, "ok": ok, "code": code, "text": text, "status": status(state) })
        }
        _ => json!({ "v": PROTOCOL, "ok": false, "code": "unknown", "text": "This version of Laser Live does not know that request" }),
    };
    Answer::signed(&key, sig, reply)
}

// ---------- Listener ----------

/// The first `\r\n\r\n`-ended head, then `Content-Length` bytes, within
/// `READ_TIME` in all.
fn read_request(mut stream: &TcpStream) -> Result<(String, String, Vec<u8>), &'static str> {
    let until = Instant::now() + READ_TIME;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let mut head: Option<(usize, usize, String, String)> = None;
    loop {
        if head.is_none() {
            if let Some(at) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let text = std::str::from_utf8(&buf[..at]).map_err(|_| "400 Bad Request")?;
                let mut lines = text.split("\r\n");
                let mut first = lines.next().unwrap_or("").split(' ');
                if first.next() != Some("POST") {
                    return Err("404 Not Found");
                }
                let path = first.next().unwrap_or("").to_string();
                let (mut len, mut sig) = (0, String::new());
                for (k, v) in lines.filter_map(|l| l.split_once(':')) {
                    if k.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse().map_err(|_| "400 Bad Request")?;
                    } else if k.eq_ignore_ascii_case("x-laser-signature") {
                        sig = v.trim().to_ascii_lowercase();
                    }
                }
                if len > MAX_BODY {
                    return Err("413 Content Too Large");
                }
                head = Some((at + 4, len, path, sig));
            } else if buf.len() > MAX_HEAD {
                return Err("431 Request Header Fields Too Large");
            }
        }
        if let Some((start, len, path, sig)) = &head {
            if buf.len() >= start + len {
                return Ok((path.clone(), sig.clone(), buf[*start..start + len].to_vec()));
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            return Err("408 Request Timeout");
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err("400 Bad Request"),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err("408 Request Timeout"),
        }
    }
}

fn serve(state: &AppState, stream: &TcpStream) {
    let from = stream.peer_addr().map_or_else(|_| "a device".into(), |a| a.ip().to_string());
    let a = match read_request(stream) {
        Ok((path, sig, body)) if path.starts_with("/remote/v1/") => answer(state, &from, &path, &sig, &body),
        Ok(_) => Answer::refuse("404 Not Found", "Not found"),
        Err(code) => Answer::refuse(code, "Not a remote request"),
    };
    let sig = a.sig.map(|s| format!("X-Laser-Signature: {s}\r\n")).unwrap_or_default();
    let mut out = format!("HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{sig}Cache-Control: no-store\r\nConnection: close\r\n\r\n", a.code, a.body.len()).into_bytes();
    out.extend_from_slice(&a.body);
    let _ = stream.set_write_timeout(Some(READ_TIME));
    let mut w = stream;
    let _ = w.write_all(&out);
    let _ = stream.shutdown(Shutdown::Write);
}

pub fn bind(address: Ipv4Addr, port: u16) -> Result<TcpListener, String> {
    let l = TcpListener::bind((address, port)).map_err(|e| match e.kind() {
        std::io::ErrorKind::AddrInUse => format!("Port {port} is in use by another program on this computer"),
        std::io::ErrorKind::AddrNotAvailable => format!("This computer is not on {address} any more. Choose the network again"),
        _ => format!("The watch remote could not start on {address}:{port}: {e}"),
    })?;
    l.set_nonblocking(true).map_err(|e| e.to_string())?;
    Ok(l)
}

/// Accept until told to stop. When every place is taken the oldest connection
/// is dropped, so idle strangers can't keep a Blackout out.
pub fn listen(state: &Arc<AppState>, listener: &TcpListener, stop: &AtomicBool) {
    let mut open: Vec<Arc<TcpStream>> = Vec::new();
    while !stop.load(Ordering::SeqCst) {
        let stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) => {
                if !matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted) {
                    log::debug!("Watch remote accept: {e}");
                }
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
        };
        // Some systems hand on the listener's non-blocking mode.
        if stream.set_nonblocking(false).is_err() {
            continue;
        }
        let _ = stream.set_nodelay(true);
        // The serving thread holds the other reference while it works.
        open.retain(|s| Arc::strong_count(s) > 1);
        if open.len() >= MAX_CONNECTIONS {
            let _ = open.remove(0).shutdown(Shutdown::Both);
        }
        let stream = Arc::new(stream);
        open.push(stream.clone());
        let st = state.clone();
        std::thread::spawn(move || serve(&st, &stream));
    }
    for s in open {
        let _ = s.shutdown(Shutdown::Both);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::WATCHDOG_TIMEOUT;

    const SAMPLES: &str = include_str!("../remotes/protocol/samples.json");

    struct Rig {
        state: Arc<AppState>,
        port: u16,
        stop: Arc<AtomicBool>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    impl Rig {
        fn new() -> Self {
            Self::with(AppState::new(false, 0))
        }
        fn with(state: Arc<AppState>) -> Self {
            assert_eq!(state.remote.load(None), None);
            Self::with_loaded(state)
        }
        fn with_loaded(state: Arc<AppState>) -> Self {
            let l = bind(Ipv4Addr::LOCALHOST, 0).unwrap();
            let port = l.local_addr().unwrap().port();
            state.remote.set_listening(Some((Ipv4Addr::LOCALHOST, port)), None);
            let stop = Arc::new(AtomicBool::new(false));
            let (st, s) = (state.clone(), stop.clone());
            let thread = Some(std::thread::spawn(move || listen(&st, &l, &s)));
            Self { state, port, stop, thread }
        }
        fn pair(&self, name: &str) -> Phone {
            let qr = self.state.remote.manage(&self.state, RemoteRequest::Pair).unwrap()["qr"].as_str().unwrap().to_string();
            Phone::pair(self.port, &qr, name).unwrap()
        }
        fn lit(&self) {
            self.state.touch_heartbeat();
            self.state.safety.set_output_state(OutputState::Armed);
            self.state.laser_on();
            assert_eq!(self.output(), OutputState::LaserOn);
        }
        fn output(&self) -> OutputState {
            self.state.safety.output_state()
        }
        fn log(&self) -> String {
            self.state.events.lock().unwrap().since(0).iter().map(|e| format!("{:?} {} {}\n", e.source, e.kind, e.message)).collect()
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::SeqCst);
            let _ = self.thread.take().unwrap().join();
        }
    }

    fn raw(port: u16, path: &str, sig: &str, body: &[u8]) -> (u16, Option<String>, Vec<u8>) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(6))).unwrap();
        write!(s, "POST {path} HTTP/1.1\r\nHost: x\r\nX-Laser-Signature: {sig}\r\nContent-Length: {}\r\n\r\n", body.len()).unwrap();
        s.write_all(body).unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).unwrap();
        let at = out.windows(4).position(|w| w == b"\r\n\r\n").expect("an answer");
        let head = String::from_utf8(out[..at].to_vec()).unwrap();
        let sig = head.lines().find_map(|l| l.strip_prefix("X-Laser-Signature: ")).map(str::to_string);
        (head[9..12].parse().unwrap(), sig, out[at + 4..].to_vec())
    }

    #[derive(Clone)]
    struct Phone {
        port: u16,
        device: String,
        key: Key,
        run: String,
        seq: u64,
    }

    impl Phone {
        fn pair(port: u16, qr: &str, name: &str) -> Result<Self, u16> {
            let secret = unhex(qr.split("&s=").nth(1).unwrap().split('&').next().unwrap()).unwrap();
            let nonce = hex(&random::<8>().unwrap());
            let body = json!({ "v": 1, "name": name, "nonce": nonce }).to_string();
            let sig = sign_request(&secret, "/remote/v1/pair", body.as_bytes());
            let (code, answer_sig, got) = raw(port, "/remote/v1/pair", &sig, body.as_bytes());
            if code != 200 {
                return Err(code);
            }
            assert_eq!(answer_sig.unwrap(), sign_answer(&secret, &sig, &got));
            let v: Value = serde_json::from_slice(&got).unwrap();
            let device = v["device"].as_str().unwrap().to_string();
            let key = device_key(&secret, &device, &nonce, v["salt"].as_str().unwrap());
            let mut p = Self { port, device, key, run: String::new(), seq: 0 };
            let hello = p.ask("hello", json!({})).unwrap();
            p.run = hello["run"].as_str().unwrap().into();
            p.seq = hello["seq"].as_u64().unwrap();
            Ok(p)
        }
        fn ask(&self, what: &str, more: Value) -> Result<Value, u16> {
            let mut b = json!({ "v": 1, "device": self.device, "nonce": hex(&random::<8>().unwrap()) });
            b.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            let (body, path) = (b.to_string(), format!("/remote/v1/{what}"));
            let sig = sign_request(&self.key, &path, body.as_bytes());
            let (code, answer_sig, got) = raw(self.port, &path, &sig, body.as_bytes());
            if code != 200 {
                assert_eq!(answer_sig, None);
                return Err(code);
            }
            assert_eq!(answer_sig.unwrap(), sign_answer(&self.key, &sig, &got));
            Ok(serde_json::from_slice(&got).unwrap())
        }
        fn send(&mut self, state: &AppState, cmd: Value) -> Value {
            self.seq += 1;
            self.send_as(cmd, self.seq, state.mono_ms() as u64)
        }
        fn send_as(&self, cmd: Value, seq: u64, at: u64) -> Value {
            self.ask("command", json!({ "run": self.run, "seq": seq, "at": at, "cmd": cmd })).unwrap()
        }
    }

    fn t(kind: &str) -> Value {
        json!({ "type": kind })
    }

    /// RFC 4231 cases 1, 2 and 6 (a key longer than a block).
    #[test]
    fn hmac_matches_the_standard() {
        assert_eq!(hex(&hmac_sha256(&[0x0b; 20], b"Hi There")), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        assert_eq!(hex(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")), "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
        assert_eq!(hex(&hmac_sha256(&[0xaa; 131], b"Test Using Larger Than Block-Size Key - Hash Key First")), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    /// The samples every app must also pass (remotes/protocol).
    #[test]
    fn shared_samples_hold() {
        let v: Value = serde_json::from_str(SAMPLES).unwrap();
        let s = |k: &str| v[k].as_str().unwrap();
        let secret = unhex(s("secret")).unwrap();
        assert_eq!(hex(&device_key(&secret, s("device"), s("nonce"), s("salt"))), s("device_key"));
        let key = unhex(s("device_key")).unwrap();
        for r in v["messages"].as_array().unwrap() {
            let g = |k: &str| r[k].as_str().unwrap();
            assert_eq!(sign_request(&key, g("path"), g("request").as_bytes()), g("request_signature"));
            assert_eq!(sign_answer(&key, g("request_signature"), g("answer").as_bytes()), g("answer_signature"));
        }
    }

    /// S1: every command, known and unknown, in all three states.
    #[test]
    fn no_command_can_arm_or_light_the_laser() {
        let rig = Rig::new();
        let mut p = rig.pair("Dave");
        let cmds = [
            t("cue"), json!({"type":"cue","id":2}), json!({"type":"cue","id":999}), t("go"), json!({"type":"level","value":1.0}), json!({"type":"level","value":7}),
            t("arm"), t("laser_on"), t("on"), t("relight"), t("mode"), json!({"type":"blackout","arm":true}), json!({"type":"mode","mode":"show"}), Value::Null, json!([1]), json!("laser_on"),
            t("blackout"), t("disarm"),
        ];
        for start in [OutputState::Disarmed, OutputState::Armed, OutputState::LaserOn] {
            for c in &cmds {
                match start {
                    OutputState::LaserOn => rig.lit(),
                    s => rig.state.safety.set_output_state(s),
                }
                p.send(&rig.state, c.clone());
                assert!(rig.output() as u8 <= start as u8, "{c} took {start:?} to {:?}", rig.output());
            }
        }
        for path in ["arm", "arm_step", "laser_on", "config", "../../api/arm_step"] {
            rig.state.safety.set_output_state(OutputState::Armed);
            let _ = p.ask(path, json!({"cmd": t("laser_on")}));
            assert_eq!(rig.output(), OutputState::Armed);
        }
        for path in ["/", "/api/state", "/api/arm_step", "/api/blackout", "/remote/v2/command"] {
            assert_eq!(raw(rig.port, path, "", b"{}").0, 404, "{path}");
        }
    }

    /// S2: a busy remote does not keep the console's heartbeat alive.
    #[test]
    fn the_remote_never_feeds_the_watchdog() {
        let rig = Rig::new();
        let mut p = rig.pair("Dave");
        rig.lit();
        let start = Instant::now();
        while start.elapsed() < WATCHDOG_TIMEOUT + Duration::from_millis(100) {
            p.ask("status", json!({})).unwrap();
            p.ask("hello", json!({})).unwrap();
            for c in [json!({"type":"cue","id":2}), json!({"type":"level","value":0.2}), t("go"), t("laser_on")] {
                p.send(&rig.state, c);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(rig.state.heartbeat_age() >= WATCHDOG_TIMEOUT, "only the console refreshes it");
        assert!(rig.state.check_heartbeat_watchdog(), "the watchdog trips");
        assert_eq!(rig.output(), OutputState::Disarmed);
    }

    /// S3 and S4: stops always run; a late, repeated or old cue never does.
    #[test]
    fn stops_always_run_and_late_cues_never_do() {
        let rig = Rig::new();
        let mut p = rig.pair("Dave");
        let cue = json!({"type":"cue","id":2});
        std::thread::sleep(Duration::from_millis(STALE_MS + 50));
        let now = || rig.state.mono_ms() as u64;
        assert_eq!(p.send_as(cue.clone(), 1, now() - STALE_MS - 20)["code"], "stale");
        assert_eq!(p.send_as(json!({"type":"level","value":0.9}), 2, 0)["code"], "stale");
        assert_eq!(p.send_as(cue.clone(), 3, now() + 60_000)["code"], "clock");
        assert_eq!(rig.state.safety.brightness_cap(), 0.1);
        assert_eq!(p.send_as(cue.clone(), 4, now())["ok"], true);
        assert_eq!(p.send_as(cue.clone(), 4, now())["code"], "repeat");
        assert_eq!(p.send_as(cue.clone(), 3, now())["code"], "repeat");
        // Old, repeated, from the last run, and after a flood of cues.
        let flooded = (5..60).filter(|n| p.send_as(cue.clone(), *n, now())["code"] == "busy").count();
        assert!(flooded > 10, "{flooded}");
        for stop in ["blackout", "disarm"] {
            for _ in 0..30 {
                rig.lit();
                let r = p.send_as(t(stop), 1, 0);
                assert_eq!((&r["ok"], &r["status"]["dark"]), (&json!(true), &json!(true)));
                assert_ne!(rig.output(), OutputState::LaserOn);
            }
        }
        let run = std::mem::replace(&mut p.run, "before".into());
        assert_eq!(p.send_as(cue.clone(), 90, now())["code"], "old_run");
        rig.lit();
        assert_eq!(p.send_as(t("blackout"), 91, now())["ok"], true);
        assert_eq!(rig.output(), OutputState::Armed);
        // A cue tapped before a stop and held up on the way can't run after it.
        p.run = run;
        p.send_as(t("blackout"), 101, now());
        assert_eq!(p.send_as(cue, 100, now())["code"], "repeat");
    }

    /// S5: no key, a wrong key, another's name, a changed body, a removed phone.
    #[test]
    fn a_stranger_can_do_nothing() {
        let rig = Rig::new();
        let p = rig.pair("Dave");
        rig.lit();
        let stop = json!({"run": p.run, "seq": 9, "at": rig.state.mono_ms() as u64, "cmd": t("blackout")});
        let wrong = Phone { key: [7; 32], ..p.clone() };
        let nobody = Phone { device: "ffff".into(), ..p.clone() };
        for who in [&wrong, &nobody] {
            for what in ["hello", "status", "command", "pair"] {
                assert_eq!(who.ask(what, stop.clone()), Err(401), "{what}");
            }
        }
        let body = json!({"v":1,"device":p.device,"nonce":"12345678","run":p.run,"seq":9,"at":0,"cmd":t("blackout")}).to_string();
        let sig = sign_request(&p.key, "/remote/v1/command", body.as_bytes());
        for (path, sig, body) in [
            ("/remote/v1/command", "", body.clone()),
            ("/remote/v1/status", sig.as_str(), body.clone()),
            ("/remote/v1/command", sig.as_str(), body.replace("blackout", "disarm")),
            ("/remote/v1/command", sig.as_str(), "not json".into()),
        ] {
            assert_eq!(raw(rig.port, path, sig, body.as_bytes()).0, 401);
        }
        assert_eq!(rig.output(), OutputState::LaserOn, "no stranger's Blackout ran");
        assert_eq!(rig.log().matches("refused 127.0.0.1").count(), 1, "one line, not a flood");
        rig.state.remote.manage(&rig.state, RemoteRequest::Remove { id: p.device.clone() }).unwrap();
        assert_eq!(p.ask("command", stop), Err(401));
        assert_eq!(rig.output(), OutputState::LaserOn);
    }

    /// The QR code works once, for a while, and leaks nothing.
    #[test]
    fn pairing_works_once() {
        let rig = Rig::new();
        let st = &rig.state;
        let qr = || st.remote.manage(st, RemoteRequest::Pair).unwrap()["qr"].as_str().unwrap().to_string();
        let first = qr();
        let p = Phone::pair(rig.port, &first, "  Dave's\n phone ").unwrap();
        assert_eq!(Phone::pair(rig.port, &first, "Again").err(), Some(401));
        let old = qr();
        let newer = qr();
        assert_eq!(Phone::pair(rig.port, &old, "Old").err(), Some(401), "a new code ends the old one");
        st.remote.manage(st, RemoteRequest::Cancel).unwrap();
        assert_eq!(Phone::pair(rig.port, &newer, "Cancelled").err(), Some(401));
        let late = qr();
        st.remote.0.lock().unwrap().pairing.as_mut().unwrap().until = Instant::now();
        assert_eq!(Phone::pair(rig.port, &late, "Late").err(), Some(401));
        for n in 1..MAX_DEVICES {
            rig.pair(&format!("Phone {n}"));
        }
        assert!(st.remote.manage(st, RemoteRequest::Pair).unwrap_err().contains("Remove one"));
        let seen = format!("{}{}{}", serde_json::to_string(&st.inputs_snapshot()).unwrap(), p.ask("hello", json!({})).unwrap(), rig.log());
        assert!(seen.contains("Dave's phone"), "{seen}");
        assert!(!seen.contains(&hex(&p.key)) && !seen.contains(first.split("&s=").nth(1).unwrap()), "no key anywhere");
        st.remote.set_listening(None, None);
        assert!(st.remote.manage(st, RemoteRequest::Pair).is_err());
    }

    /// Keys survive a restart, in a file only this user can read.
    #[test]
    fn paired_phones_are_kept() {
        let dir = std::env::temp_dir().join(format!("lc-remote-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("remote.json");
        let rig = Rig::new();
        assert_eq!(rig.state.remote.load(Some(file.clone())), None);
        let p = rig.pair("Dave");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&file).unwrap().permissions()) & 0o777, 0o600);
        let next = AppState::new(false, 0);
        next.remote.load(Some(file.clone()));
        let next = Rig::with_loaded(next);
        let q = Phone { port: next.port, ..p.clone() };
        let hello = q.ask("hello", json!({})).unwrap();
        assert_ne!(hello["run"], json!(p.run), "a new run");
        next.state.remote.manage(&next.state, RemoteRequest::Remove { id: p.device.clone() }).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap().trim(), "[]");
        std::fs::write(&file, "{").unwrap();
        assert!(AppState::new(false, 0).remote.load(Some(file)).unwrap().contains("Pair them again"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// The show commands do what they say, only in Live, and S8 names the watch.
    #[test]
    fn commands_run_the_show_and_are_logged() {
        let rig = Rig::new();
        let mut p = rig.pair("Dave");
        let st = rig.state.clone();
        let hello = p.ask("hello", json!({})).unwrap();
        assert_eq!(hello["pads"].as_array().unwrap().len(), st.inner.lock().unwrap().cues.len());
        let r = p.send(&st, json!({"type":"cue","id":3}));
        assert_eq!((&r["ok"], &r["status"]["cue"]), (&json!(true), &json!(3)));
        assert_eq!(p.send(&st, json!({"type":"cue","id":999}))["code"], "no_cue");
        let r = p.send(&st, json!({"type":"level","value":0.5}));
        assert_eq!((&r["text"], &r["status"]["dimmer"]), (&json!("50%"), &json!(0.5)));
        for _ in 0..5 {
            p.send(&st, json!({"type":"level","value":0.4}));
        }
        assert_eq!(p.send(&st, json!({"type":"level","value":1.5}))["code"], "bad");
        assert_eq!(p.send(&st, t("go"))["code"], "timeline", "the default show has no timeline");
        assert_eq!(p.send(&st, t("arm"))["code"], "unknown");
        st.safety.set_midi_gain(0.5);
        assert!((p.ask("status", json!({})).unwrap()["status"]["effective"].as_f64().unwrap() - 0.2).abs() < 1e-6);
        rig.lit();
        let r = p.send(&st, t("blackout"));
        assert_eq!(r["status"]["output"], "armed");
        p.send(&st, t("disarm"));
        let log = rig.log();
        for want in ["(Dave): cue 3", "(Dave) refused: There is no cue 999", "(Dave) refused: The watch cannot do that", "Blackout: Watch remote (Dave)", "Disarm: Watch remote (Dave)"] {
            assert!(log.contains(want), "{want} is missing from\n{log}");
        }
        assert_eq!(log.matches("dimmer 40%").count(), 1, "one line for a turn of the crown");
        st.set_operator_mode_by(EventSource::Ui, OperatorMode::Burn);
        for c in [json!({"type":"cue","id":2}), t("go"), json!({"type":"level","value":0.9})] {
            assert_eq!(p.send(&st, c)["code"], "forge");
        }
        assert_eq!(p.send(&st, t("blackout"))["ok"], true);
    }

    /// "Dark" needs the cube's own flag when there is a cube.
    #[test]
    fn dark_waits_for_the_cube_flag() {
        use OutputState::*;
        for (output, sim, connected, flag, want) in [
            (LaserOn, true, false, None, false),
            (Armed, true, false, None, true),
            (Armed, false, true, Some(true), false),
            (Armed, false, true, None, false),
            (Disarmed, false, true, Some(false), true),
            (Disarmed, false, false, Some(true), false),
            (Disarmed, false, false, None, true),
        ] {
            assert_eq!(is_dark(output, sim, connected, flag), want, "{output:?} {sim} {connected} {flag:?}");
        }
    }

    /// Limits: big requests are refused, and strangers holding every place
    /// can't keep a Blackout out.
    #[test]
    fn idle_strangers_cannot_block_a_stop() {
        let rig = Rig::new();
        let mut p = rig.pair("Dave");
        assert_eq!(raw(rig.port, "/remote/v1/status", "", &vec![b' '; MAX_BODY + 1]).0, 413);
        rig.lit();
        let _idle: Vec<TcpStream> = (0..MAX_CONNECTIONS * 3).map(|_| TcpStream::connect(("127.0.0.1", rig.port)).unwrap()).collect();
        let start = Instant::now();
        assert_eq!(p.send(&rig.state, t("blackout"))["status"]["dark"], true);
        assert!(start.elapsed() < Duration::from_millis(500), "{:?}", start.elapsed());
    }
}
