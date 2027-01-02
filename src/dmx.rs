//! v1.5 DMX receiver: Art-Net 4 and sACN (ANSI E1.31-2018), off by default.
//!
//! Implements LASERBOT's 16-channel laser profile (T96):
//! - Maps cue select onto `AppState::trigger_cue_by(EventSource::Dmx, ...)`
//! - Maps blackout / long loss / ch 1 hold onto `AppState::blackout_by(EventSource::Dmx, ...)`
//! - Maps intensity + enable + strobe onto `SharedSafety::set_dmx_gain` (a down-only
//!   multiplier in `[0.0, 1.0]` applied under the operator master dimmer)
//! - Channel 16 maps show-timeline GO / BACK (T237). Never arms; GO shares the cue rate limit
//! - Never arms, never turns LASER ON, never writes `SafetyConfig`
//! - Fails dark at 2.5 s signal loss (or on sACN `Stream_Terminated`), escalates
//!   to BLACKOUT + DISARM at 10 s continuous loss
//! - NO strobe cap until Dave decides (T105)

use crate::events::EventSource;
use crate::server::AppState;
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const ARTNET_PORT: u16 = 6454;
pub const SACN_PORT: u16 = 5568;
pub const DMX_FOOTPRINT: usize = 16;
pub const LOSS_DARK_MS: u64 = 2_500;
pub const LOSS_DISARM_MS: u64 = 10_000;
pub const CH1_DISARM_HOLD_MS: u64 = 1_000;
pub const CUE_MIN_INTERVAL_MS: u64 = 100;

const ARTNET_HEADER: &[u8; 8] = b"Art-Net\0";
const ARTNET_OP_POLL: u16 = 0x2000;
const ARTNET_OP_POLL_REPLY: u16 = 0x2100;
const ARTNET_OP_DMX: u16 = 0x5000;

const SACN_ACN_ID: &[u8; 12] = b"ASC-E1.17\0\0\0";
const SACN_OPT_PREVIEW: u8 = 0x80;
const SACN_OPT_TERMINATED: u8 = 0x40;

#[derive(Copy, Clone, Debug, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum DmxProtocol {
    Artnet,
    Sacn,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmxConfig {
    pub protocol: DmxProtocol,
    /// Art-Net 15-bit Port-Address (0..=32767) or sACN universe (1..=63999).
    pub universe: u16,
    /// 1-based DMX start address (1..=497 for 16-channel footprint).
    pub start_address: u16,
    /// Local interface IPv4 to bind (default `0.0.0.0`).
    pub bind_ip: Ipv4Addr,
}

impl DmxConfig {
    pub fn validated(mut self) -> Result<Self, String> {
        if self.start_address == 0 || (self.start_address as usize + DMX_FOOTPRINT - 1) > 512 {
            return Err(format!(
                "Start address {} is out of range. Laser Live uses 16 channels, so use 1 to 497",
                self.start_address
            ));
        }
        match self.protocol {
            DmxProtocol::Artnet => {
                if self.universe > 32_767 {
                    return Err(format!("Universe {} is out of range. Art-Net uses 0 to 32767", self.universe));
                }
            }
            DmxProtocol::Sacn => {
                if self.universe == 0 || self.universe > 63_999 {
                    return Err(format!("Universe {} is out of range. sACN uses 1 to 63999", self.universe));
                }
            }
        }
        self.start_address = self.start_address.clamp(1, 497);
        Ok(self)
    }

    pub fn port(&self) -> u16 {
        match self.protocol {
            DmxProtocol::Artnet => ARTNET_PORT,
            DmxProtocol::Sacn => SACN_PORT,
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DmxColourMode {
    CueDefault,
    White,
    Red,
    Green,
    Blue,
    Cyan,
    Magenta,
    Yellow,
    Rgb,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DmxAudioMode {
    Off,
    AudioGain,
    BeatStepCues,
    Reserved,
}

/// Decoded show-layer state from the 16-channel DMX profile (T96).
/// Never writes `SafetyConfig`.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct DmxShowLayer {
    pub enable_gate: bool,
    pub intensity: f32,
    pub cue_select: Option<usize>,
    pub strobe_hz: Option<f32>,
    pub colour_mode: DmxColourMode,
    pub tint_rgb: (u8, u8, u8),
    pub size: f32,
    pub pos_x: f32,
    pub pos_y: f32,
    pub rotation_raw: u8,
    pub speed_mult: f32,
    pub audio_mode: DmxAudioMode,
    /// Ch 16 timeline transport (T237). `None` = idle / no change.
    pub timeline: Option<DmxTimelineCmd>,
}

/// Channel 16 bands: GO / BACK for the show timeline. Never arms.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DmxTimelineCmd {
    Go,
    Back,
}

impl DmxShowLayer {
    /// Decode 16 raw DMX bytes (channels 1..=16) per LASERBOT T96.
    pub fn decode(ch: &[u8; DMX_FOOTPRINT]) -> Self {
        let enable_gate = (32..=223).contains(&ch[0]);
        let intensity = ch[1] as f32 / 255.0;
        let cue_select = match ch[2] {
            10..=119 => Some((ch[2] / 10) as usize),
            _ => None,
        };
        // Ch 4: 0-9 open, 10-249 strobe slow to fast (1..25 Hz, NO cap until T105), 250-255 open.
        let strobe_hz = match ch[3] {
            10..=249 => {
                let frac = (ch[3] - 10) as f32 / 239.0;
                Some(1.0 + frac * 24.0)
            }
            _ => None,
        };
        let colour_mode = match ch[4] {
            0..=9 => DmxColourMode::CueDefault,
            10..=19 => DmxColourMode::White,
            20..=29 => DmxColourMode::Red,
            30..=39 => DmxColourMode::Green,
            40..=49 => DmxColourMode::Blue,
            50..=59 => DmxColourMode::Cyan,
            60..=69 => DmxColourMode::Magenta,
            70..=79 => DmxColourMode::Yellow,
            _ => DmxColourMode::Rgb,
        };
        let speed_mult = match ch[12] {
            0 => 0.0,
            1..=128 => ch[12] as f32 / 128.0,
            v => 1.0 + ((v - 128) as f32 / 127.0) * 3.0,
        };
        let audio_mode = match ch[13] {
            0..=9 => DmxAudioMode::Off,
            10..=49 => DmxAudioMode::AudioGain,
            50..=89 => DmxAudioMode::BeatStepCues,
            _ => DmxAudioMode::Reserved,
        };
        // Ch 16: 0-9 idle, 10-19 GO, 20-29 BACK, 30-255 idle. Edge-triggered
        // in the processor so a held fader does not retrigger.
        let timeline = match ch[15] {
            10..=19 => Some(DmxTimelineCmd::Go),
            20..=29 => Some(DmxTimelineCmd::Back),
            _ => None,
        };
        Self {
            enable_gate,
            intensity,
            cue_select,
            strobe_hz,
            colour_mode,
            tint_rgb: (ch[5], ch[6], ch[7]),
            size: ch[8] as f32 / 255.0,
            pos_x: ((ch[9] as f32 - 128.0) / 127.0).clamp(-1.0, 1.0),
            pos_y: ((ch[10] as f32 - 128.0) / 127.0).clamp(-1.0, 1.0),
            rotation_raw: ch[11],
            speed_mult,
            audio_mode,
            timeline,
        }
    }

    /// Compute the effective DMX gain in `[0.0, 1.0]` at timestamp `now_ms`.
    pub fn effective_gain(&self, now_ms: u64) -> f32 {
        if !self.enable_gate {
            return 0.0;
        }
        let strobe_gate = match self.strobe_hz {
            None => 1.0,
            Some(hz) if hz.is_finite() && hz > 0.0 => {
                let period_ms = (1000.0 / hz).max(2.0);
                let phase = (now_ms as f32 % period_ms) / period_ms;
                if phase < 0.5 { 1.0 } else { 0.0 }
            }
            Some(_) => 0.0,
        };
        let g = self.intensity * strobe_gate;
        if g.is_finite() { g.clamp(0.0, 1.0) } else { 0.0 }
    }
}

/// Parsed Art-Net 4 packet (subset needed for DMX receive + discovery).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtNetPacket {
    Poll,
    Dmx {
        sequence: u8,
        universe: u16,
        slots: Vec<u8>,
    },
}

/// Parse an Art-Net 4 UDP payload (`OpDmx` 0x5000 or `OpPoll` 0x2000).
pub fn parse_artnet_packet(buf: &[u8]) -> Option<ArtNetPacket> {
    if buf.len() < 12 || &buf[0..8] != ARTNET_HEADER {
        return None;
    }
    let opcode = u16::from_le_bytes([buf[8], buf[9]]);
    match opcode {
        ARTNET_OP_POLL => Some(ArtNetPacket::Poll),
        ARTNET_OP_DMX => {
            if buf.len() < 18 {
                return None;
            }
            let prot_ver = u16::from_be_bytes([buf[10], buf[11]]);
            if prot_ver < 14 {
                return None;
            }
            let sequence = buf[12];
            let sub_uni = buf[14];
            let net = buf[15] & 0x7F;
            let universe = ((net as u16) << 8) | (sub_uni as u16);
            let length = u16::from_be_bytes([buf[16], buf[17]]) as usize;
            if !(2..=512).contains(&length) || buf.len() < 18 + length {
                return None;
            }
            Some(ArtNetPacket::Dmx {
                sequence,
                universe,
                slots: buf[18..18 + length].to_vec(),
            })
        }
        _ => None,
    }
}

/// Build a 239-byte Art-Net 4 `OpPollReply` (0x2100) for unicast response.
pub fn build_artnet_poll_reply(local_ip: Ipv4Addr, universe: u16) -> [u8; 239] {
    let mut out = [0u8; 239];
    out[0..8].copy_from_slice(ARTNET_HEADER);
    out[8..10].copy_from_slice(&ARTNET_OP_POLL_REPLY.to_le_bytes());
    out[10..14].copy_from_slice(&local_ip.octets());
    out[14..16].copy_from_slice(&ARTNET_PORT.to_le_bytes());
    // NetSwitch (7 bits) and SubSwitch (4 bits)
    out[18] = ((universe >> 8) & 0x7F) as u8;
    out[19] = ((universe >> 4) & 0x0F) as u8;
    // Short name (18 bytes) and Long name (64 bytes)
    let short = b"LaserCube Control";
    out[26..26 + short.len()].copy_from_slice(short);
    let long = b"LaserCube Control 16ch DMX Receiver";
    out[44..44 + long.len()].copy_from_slice(long);
    // NumPortsLo = 1, PortTypes[0] = 0x80 (DMX512 output from network), SwOut[0] = low nibble
    out[173] = 1;
    out[174] = 0x80;
    out[190] = (universe & 0x0F) as u8;
    out
}

/// Parsed ANSI E1.31-2018 sACN data packet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SacnPacket {
    pub cid: [u8; 16],
    /// Name the sending desk gives itself (may be empty).
    pub source_name: String,
    pub priority: u8,
    pub sequence: u8,
    pub universe: u16,
    pub preview: bool,
    pub terminated: bool,
    pub start_code: u8,
    pub slots: Vec<u8>,
}

/// Parse an ANSI E1.31-2018 sACN UDP payload.
pub fn parse_sacn_packet(buf: &[u8]) -> Option<SacnPacket> {
    if buf.len() < 126 {
        return None;
    }
    // Root layer checks: preamble 0x0010, post-amble 0x0000, ACN ID, vector 0x00000004.
    if u16::from_be_bytes([buf[0], buf[1]]) != 0x0010 {
        return None;
    }
    if u16::from_be_bytes([buf[2], buf[3]]) != 0x0000 {
        return None;
    }
    if &buf[4..16] != SACN_ACN_ID {
        return None;
    }
    if u32::from_be_bytes([buf[18], buf[19], buf[20], buf[21]]) != 0x0000_0004 {
        return None;
    }
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&buf[22..38]);

    // Framing layer vector 0x00000002.
    if u32::from_be_bytes([buf[40], buf[41], buf[42], buf[43]]) != 0x0000_0002 {
        return None;
    }
    let name = &buf[44..108];
    let name = &name[..name.iter().position(|&b| b == 0).unwrap_or(name.len())];
    let source_name = String::from_utf8_lossy(name).trim().to_string();
    let priority = buf[108].min(200);
    let sequence = buf[111];
    let options = buf[112];
    let universe = u16::from_be_bytes([buf[113], buf[114]]);

    // DMP layer vector 0x02, address/data type 0xA1.
    if buf[117] != 0x02 || buf[118] != 0xA1 {
        return None;
    }
    let prop_count = u16::from_be_bytes([buf[123], buf[124]]) as usize;
    if !(1..=513).contains(&prop_count) || buf.len() < 125 + prop_count {
        return None;
    }
    let start_code = buf[125];
    let slot_len = prop_count - 1;
    Some(SacnPacket {
        cid,
        source_name,
        priority,
        sequence,
        universe,
        preview: (options & SACN_OPT_PREVIEW) != 0,
        terminated: (options & SACN_OPT_TERMINATED) != 0,
        start_code,
        slots: buf[126..126 + slot_len].to_vec(),
    })
}

/// Safe actions emitted by the DMX processor. Notice there is NO `Arm` or
/// `LaserOn` or `SetConfig` variant: DMX can never arm or write `SafetyConfig`.
#[derive(Clone, Debug, PartialEq)]
pub enum DmxAction {
    SetGain(f32),
    SelectCue(usize),
    BlackoutDisarm(String),
    /// Show timeline GO. Shares the cue rate limit. Never arms.
    TimelineGo,
    /// Show timeline BACK. Never arms.
    TimelineBack,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SourceLock {
    ArtNet(IpAddr),
    Sacn { cid: [u8; 16], priority: u8 },
}

fn recent(at: Option<u64>, now_ms: u64) -> bool {
    at.is_some_and(|t| now_ms.saturating_sub(t) < LOSS_DARK_MS)
}

/// Deterministic state machine for DMX receive, source locking, ch 1 disarm
/// hold, cue rate-limiting, and 2.5 s / 10 s signal loss handling.
pub struct DmxProcessor {
    cfg: DmxConfig,
    lock: Option<SourceLock>,
    pub sources_exceeded: bool,
    last_packet_ms: Option<u64>,
    lost_since_ms: Option<u64>,
    loss_dark_fired: bool,
    loss_disarm_fired: bool,
    ch1_disarm_since_ms: Option<u64>,
    ch1_disarm_fired: bool,
    last_cue: Option<usize>,
    last_cue_ms: Option<u64>,
    /// The channel 16 band acted on last. `None` until the desk has shown a
    /// band since the signal began: a GO left up must not fire on connect.
    last_timeline: Option<Option<DmxTimelineCmd>>,
    pub latest_show: Option<DmxShowLayer>,
    /// The 16 channels of the last accepted packet.
    pub channels: Option<[u8; DMX_FOOTPRINT]>,
    /// sACN source name of the last accepted packet.
    pub source_name: String,
    /// When a second desk was last turned away.
    second_sender_ms: Option<u64>,
    /// Another universe seen on this port, and when: the usual reason for "waiting".
    other_universe: Option<(u16, u64)>,
    /// When a packet for this universe last ended before our 16 channels did.
    short_packet_ms: Option<u64>,
}

impl DmxProcessor {
    pub fn new(cfg: DmxConfig) -> Self {
        Self {
            cfg,
            lock: None,
            sources_exceeded: false,
            last_packet_ms: None,
            lost_since_ms: None,
            loss_dark_fired: false,
            loss_disarm_fired: false,
            ch1_disarm_since_ms: None,
            ch1_disarm_fired: false,
            last_cue: None,
            last_cue_ms: None,
            last_timeline: None,
            latest_show: None,
            channels: None,
            source_name: String::new(),
            second_sender_ms: None,
            other_universe: None,
            short_packet_ms: None,
        }
    }

    /// When the last packet that counted arrived (same clock as `handle_*`).
    pub fn last_packet_ms(&self) -> Option<u64> {
        self.last_packet_ms
    }

    /// The desk was here and has stopped.
    pub fn is_lost(&self) -> bool {
        self.lost_since_ms.is_some()
    }

    /// Two desks are sending to this universe right now.
    pub fn two_senders(&self, now_ms: u64) -> bool {
        recent(self.second_sender_ms, now_ms)
    }

    pub fn other_universe(&self, now_ms: u64) -> Option<u16> {
        self.other_universe.filter(|(_, at)| recent(Some(*at), now_ms)).map(|(u, _)| u)
    }

    pub fn short_packet(&self, now_ms: u64) -> bool {
        recent(self.short_packet_ms, now_ms)
    }

    /// Process one raw Art-Net packet from `sender_ip` at `now_ms`.
    pub fn handle_artnet(&mut self, buf: &[u8], sender_ip: IpAddr, now_ms: u64) -> (Vec<DmxAction>, bool) {
        if self.cfg.protocol != DmxProtocol::Artnet {
            return (Vec::new(), false);
        }
        match parse_artnet_packet(buf) {
            Some(ArtNetPacket::Poll) => (Vec::new(), true),
            Some(ArtNetPacket::Dmx { universe, slots, .. }) => {
                if universe != self.cfg.universe {
                    self.other_universe = Some((universe, now_ms));
                    return (Vec::new(), false);
                }
                if !self.accept_artnet_source(sender_ip, now_ms) {
                    return (Vec::new(), false);
                }
                (self.ingest_slots(&slots, now_ms), false)
            }
            None => (Vec::new(), false),
        }
    }

    /// Process one raw sACN packet at `now_ms`.
    pub fn handle_sacn(&mut self, buf: &[u8], now_ms: u64) -> Vec<DmxAction> {
        if self.cfg.protocol != DmxProtocol::Sacn {
            return Vec::new();
        }
        let Some(pkt) = parse_sacn_packet(buf) else {
            return Vec::new();
        };
        if pkt.universe != self.cfg.universe && !pkt.preview {
            self.other_universe = Some((pkt.universe, now_ms));
        }
        if pkt.universe != self.cfg.universe || pkt.preview || pkt.start_code != 0x00 {
            return Vec::new();
        }
        if pkt.terminated {
            if let Some(SourceLock::Sacn { cid, .. }) = self.lock {
                if cid == pkt.cid {
                    return self.trigger_immediate_dark(now_ms);
                }
            }
            return Vec::new();
        }
        if !self.accept_sacn_source(pkt.cid, pkt.priority, now_ms) {
            return Vec::new();
        }
        self.source_name = pkt.source_name;
        self.ingest_slots(&pkt.slots, now_ms)
    }

    /// Periodic tick (e.g. every 50 ms) to update strobe gate, ch 1 disarm hold,
    /// and 2.5 s / 10 s signal-loss escalation.
    pub fn tick(&mut self, now_ms: u64) -> Vec<DmxAction> {
        let mut actions = Vec::new();

        // Check signal loss if we have ever received a packet or are already in loss.
        if let Some(last_ms) = self.last_packet_ms {
            let silent_ms = now_ms.saturating_sub(last_ms);
            if silent_ms >= LOSS_DARK_MS {
                if self.lost_since_ms.is_none() {
                    self.lost_since_ms = Some(last_ms.saturating_add(LOSS_DARK_MS));
                }
                if !self.loss_dark_fired {
                    self.loss_dark_fired = true;
                    self.lock = None;
                    self.sources_exceeded = false;
                    self.ch1_disarm_since_ms = None;
                    actions.push(DmxAction::SetGain(0.0));
                }
            }
            if let Some(lost_at) = self.lost_since_ms {
                let total_silent = now_ms.saturating_sub(last_ms);
                let _ = lost_at;
                if total_silent >= LOSS_DISARM_MS && !self.loss_disarm_fired {
                    self.loss_disarm_fired = true;
                    actions.push(DmxAction::SetGain(0.0));
                    actions.push(DmxAction::BlackoutDisarm(
                        "DMX signal lost for 10 s: blackout and disarm".to_string(),
                    ));
                }
                return actions;
            }
        }

        // Check ch 1 224..=255 held >= 1 s.
        if let Some(since) = self.ch1_disarm_since_ms {
            if !self.ch1_disarm_fired && now_ms.saturating_sub(since) >= CH1_DISARM_HOLD_MS {
                self.ch1_disarm_fired = true;
                actions.push(DmxAction::SetGain(0.0));
                actions.push(DmxAction::BlackoutDisarm(
                    "DMX ch 1 blackout/disarm (224-255 held 1 s)".to_string(),
                ));
                return actions;
            }
        }

        // Update strobe gate if active.
        if let Some(show) = self.latest_show {
            if show.strobe_hz.is_some() {
                actions.push(DmxAction::SetGain(show.effective_gain(now_ms)));
            }
        }
        actions
    }

    fn trigger_immediate_dark(&mut self, now_ms: u64) -> Vec<DmxAction> {
        self.lock = None;
        self.sources_exceeded = false;
        self.ch1_disarm_since_ms = None;
        self.lost_since_ms = Some(now_ms);
        self.loss_dark_fired = true;
        // Anchor last_packet_ms so 10 s from termination still escalates to disarm.
        self.last_packet_ms = Some(now_ms);
        vec![DmxAction::SetGain(0.0)]
    }

    fn accept_artnet_source(&mut self, sender_ip: IpAddr, now_ms: u64) -> bool {
        let expired = self
            .last_packet_ms
            .is_none_or(|t| now_ms.saturating_sub(t) >= LOSS_DARK_MS);
        match self.lock {
            None => {
                self.lock = Some(SourceLock::ArtNet(sender_ip));
                self.sources_exceeded = false;
                true
            }
            Some(SourceLock::ArtNet(locked)) if locked == sender_ip => true,
            Some(_) if expired => {
                self.lock = Some(SourceLock::ArtNet(sender_ip));
                self.sources_exceeded = false;
                true
            }
            Some(_) => {
                self.sources_exceeded = true;
                self.second_sender_ms = Some(now_ms);
                false
            }
        }
    }

    fn accept_sacn_source(&mut self, cid: [u8; 16], priority: u8, now_ms: u64) -> bool {
        let expired = self
            .last_packet_ms
            .is_none_or(|t| now_ms.saturating_sub(t) >= LOSS_DARK_MS);
        match self.lock {
            None => {
                self.lock = Some(SourceLock::Sacn { cid, priority });
                self.sources_exceeded = false;
                true
            }
            Some(SourceLock::Sacn { cid: locked, .. }) if locked == cid => {
                self.lock = Some(SourceLock::Sacn { cid, priority });
                true
            }
            Some(SourceLock::Sacn { priority: cur_p, .. }) if priority > cur_p || expired => {
                self.lock = Some(SourceLock::Sacn { cid, priority });
                self.sources_exceeded = false;
                true
            }
            Some(SourceLock::Sacn { priority: cur_p, .. }) if priority == cur_p => {
                self.sources_exceeded = true;
                self.second_sender_ms = Some(now_ms);
                false
            }
            Some(_) if expired => {
                self.lock = Some(SourceLock::Sacn { cid, priority });
                self.sources_exceeded = false;
                true
            }
            Some(_) => false,
        }
    }

    fn ingest_slots(&mut self, slots: &[u8], now_ms: u64) -> Vec<DmxAction> {
        let start = (self.cfg.start_address as usize).saturating_sub(1);
        if slots.len() < start + DMX_FOOTPRINT {
            self.short_packet_ms = Some(now_ms);
            return Vec::new();
        }
        let mut ch = [0u8; DMX_FOOTPRINT];
        ch.copy_from_slice(&slots[start..start + DMX_FOOTPRINT]);

        self.last_packet_ms = Some(now_ms);
        self.lost_since_ms = None;
        if self.loss_dark_fired {
            self.last_timeline = None;
        }
        self.loss_dark_fired = false;
        self.loss_disarm_fired = false;

        let show = DmxShowLayer::decode(&ch);
        self.latest_show = Some(show);
        self.channels = Some(ch);

        let mut actions = Vec::new();

        // Ch 1: 224..=255 held >= 1 s disarms + blacks out.
        if ch[0] >= 224 {
            let since = *self.ch1_disarm_since_ms.get_or_insert(now_ms);
            if !self.ch1_disarm_fired && now_ms.saturating_sub(since) >= CH1_DISARM_HOLD_MS {
                self.ch1_disarm_fired = true;
                actions.push(DmxAction::SetGain(0.0));
                actions.push(DmxAction::BlackoutDisarm(
                    "DMX ch 1 blackout/disarm (224-255 held 1 s)".to_string(),
                ));
                return actions;
            }
        } else {
            self.ch1_disarm_since_ms = None;
            self.ch1_disarm_fired = false;
        }

        actions.push(DmxAction::SetGain(show.effective_gain(now_ms)));

        if let Some(cue_id) = show.cue_select {
            let changed = self.last_cue != Some(cue_id);
            let allowed = self
                .last_cue_ms
                .is_none_or(|t| now_ms.saturating_sub(t) >= CUE_MIN_INTERVAL_MS);
            if changed && allowed {
                self.last_cue = Some(cue_id);
                self.last_cue_ms = Some(now_ms);
                actions.push(DmxAction::SelectCue(cue_id));
            }
        }

        // Ch 16 GO / BACK: fire when the channel enters a band. GO shares the
        // cue 100 ms floor and, while held, fires as soon as that allows it.
        // BACK is a rehearsal jump and is not a cue.
        if self.last_timeline.is_some_and(|last| last != show.timeline) {
            match show.timeline {
                Some(DmxTimelineCmd::Go) => {
                    let allowed = self
                        .last_cue_ms
                        .is_none_or(|t| now_ms.saturating_sub(t) >= CUE_MIN_INTERVAL_MS);
                    if allowed {
                        self.last_cue_ms = Some(now_ms);
                        self.last_timeline = Some(show.timeline);
                        actions.push(DmxAction::TimelineGo);
                    }
                }
                Some(DmxTimelineCmd::Back) => {
                    self.last_timeline = Some(show.timeline);
                    actions.push(DmxAction::TimelineBack);
                }
                None => self.last_timeline = Some(None),
            }
        } else {
            self.last_timeline = Some(show.timeline);
        }

        actions
    }
}

/// Apply DMX actions to `AppState`. Never arms, never turns LASER ON, never writes `SafetyConfig`.
pub fn apply_dmx_actions(state: &AppState, actions: &[DmxAction]) {
    for action in actions {
        match action {
            DmxAction::SetGain(g) => state.safety.set_dmx_gain(*g),
            DmxAction::SelectCue(id) => state.trigger_cue_by(EventSource::Dmx, *id),
            DmxAction::BlackoutDisarm(reason) => {
                state.safety.set_dmx_gain(0.0);
                state.inputs.lock().unwrap().dmx_last_loss = Some(reason.clone());
                state.blackout_by(EventSource::Dmx, Some(reason));
            }
            DmxAction::TimelineGo => {
                let _ = state.timeline_command(EventSource::Dmx, crate::osc::TimelineOsc::Go);
            }
            DmxAction::TimelineBack => {
                let _ = state.timeline_command(EventSource::Dmx, crate::osc::TimelineOsc::Back);
            }
        }
    }
}

/// What the receiver sees, for the DMX page and lamp.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DmxSignal {
    pub channels: Option<[u8; DMX_FOOTPRINT]>,
    pub sender: Option<String>,
    pub last_packet_at_ms: Option<u64>,
    pub lost: bool,
    pub two_senders: bool,
    pub other_universe: Option<u16>,
    pub short_packet: bool,
    pub strobe_hz: Option<f32>,
}

/// The loss, hold and strobe checks run at least this often, however busy the port is.
const TICK_EVERY: Duration = Duration::from_millis(50);

/// How long a start waits for a port that is still closing.
const PORT_WAIT: Duration = Duration::from_millis(400);

/// A running DMX receiver. Dropping it stops the thread and leaves the gain alone.
pub struct DmxReceiver {
    cfg: DmxConfig,
    bind_addr: SocketAddr,
    sock: UdpSocket,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Why a receiver could not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DmxStartError {
    pub port_in_use: bool,
    pub message: String,
}

fn multicast_group(cfg: &DmxConfig) -> Option<Ipv4Addr> {
    (cfg.protocol == DmxProtocol::Sacn).then(|| Ipv4Addr::new(239, 255, (cfg.universe >> 8) as u8, cfg.universe as u8))
}

fn bind(addr: SocketAddr) -> Result<UdpSocket, DmxStartError> {
    let err = |e: std::io::Error| DmxStartError {
        port_in_use: e.kind() == std::io::ErrorKind::AddrInUse,
        message: match e.kind() {
            std::io::ErrorKind::AddrInUse => format!("Port {} is in use by another program on this computer", addr.port()),
            std::io::ErrorKind::AddrNotAvailable => format!("This computer has no network at {}", addr.ip()),
            _ => format!("DMX port {addr} did not open: {e}"),
        },
    };
    let sock = UdpSocket::bind(addr).map_err(err)?;
    sock.set_read_timeout(Some(TICK_EVERY)).map_err(err)?;
    Ok(sock)
}

/// `bind`, for a port we may have closed a moment ago: Windows can still hold it
/// then. A port that stays taken is refused after `PORT_WAIT`.
fn bind_when_free(addr: SocketAddr) -> Result<UdpSocket, DmxStartError> {
    let from = Instant::now();
    loop {
        match bind(addr) {
            Err(e) if e.port_in_use && from.elapsed() < PORT_WAIT => std::thread::sleep(Duration::from_millis(20)),
            done => return done,
        }
    }
}

impl DmxReceiver {
    pub fn config(&self) -> &DmxConfig {
        &self.cfg
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.sock.local_addr().unwrap_or(self.bind_addr)
    }

    /// Start on the protocol's own port.
    pub fn start(state: &Arc<AppState>, cfg: DmxConfig) -> Result<Self, DmxStartError> {
        let port = cfg.port();
        Self::start_on(state, cfg, port)
    }

    /// Start on a chosen port (0 lets the system pick, for tests).
    pub fn start_on(state: &Arc<AppState>, cfg: DmxConfig, port: u16) -> Result<Self, DmxStartError> {
        let addr = SocketAddr::from((cfg.bind_ip, port));
        Ok(Self::run(state, cfg, addr, bind_when_free(addr)?))
    }

    /// Change to `cfg`. The new settings open first; if they can't, this
    /// receiver keeps running as it was.
    pub fn reconfigure(mut self, state: &Arc<AppState>, cfg: DmxConfig) -> (Self, Result<(), DmxStartError>) {
        if cfg == self.cfg {
            return (self, Ok(()));
        }
        let own_port = self.bind_addr.port();
        let port = if cfg.protocol == self.cfg.protocol { own_port } else { cfg.port() };
        let addr = SocketAddr::from((cfg.bind_ip, port));
        if addr == self.bind_addr {
            // Same socket, new universe or address.
            if let Ok(sock) = self.sock.try_clone() {
                self.halt();
                if let Some(g) = multicast_group(&self.cfg) {
                    let _ = sock.leave_multicast_v4(&g, &self.cfg.bind_ip);
                }
                return (Self::run(state, cfg, addr, sock), Ok(()));
            }
        }
        match bind(addr) {
            Ok(sock) => {
                self.halt();
                (Self::run(state, cfg, addr, sock), Ok(()))
            }
            // Our own socket may be the one holding the port: let go, try once
            // more, and take the old settings back if that fails too.
            Err(first) if first.port_in_use && port == own_port => {
                let (old_cfg, old_addr) = (self.cfg.clone(), self.bind_addr);
                self.halt();
                drop(self);
                match bind_when_free(addr) {
                    Ok(sock) => (Self::run(state, cfg, addr, sock), Ok(())),
                    Err(e) => match bind_when_free(old_addr) {
                        Ok(sock) => (Self::run(state, old_cfg, old_addr, sock), Err(e)),
                        Err(gone) => {
                            // Nothing to listen on: fail dark, and say so.
                            state.safety.set_dmx_gain(0.0);
                            log::error!("DMX receiver could not reopen {old_addr}: {}", gone.message);
                            (Self::dead(old_cfg, old_addr), Err(gone))
                        }
                    },
                }
            }
            Err(e) => (self, Err(e)),
        }
    }

    /// Stop listening and hand the level back: with DMX off, output must not
    /// stay at whatever the desk last said (B3).
    pub fn stop(mut self, state: &AppState) {
        // The level goes back at once. Laser on can land while the thread ends,
        // and the light must not jump after that (T288). The thread may still
        // write one last level, so it is set again below.
        self.stop.store(true, Ordering::SeqCst);
        state.safety.set_dmx_gain(1.0);
        self.halt();
        state.safety.set_dmx_gain(1.0);
        let mut inp = state.inputs.lock().unwrap();
        inp.dmx_enabled = false;
        inp.dmx_source = None;
        inp.dmx_last_loss = None;
        inp.dmx = DmxSignal::default();
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// A stand-in after both the new and the old port were refused.
    fn dead(cfg: DmxConfig, bind_addr: SocketAddr) -> Self {
        let sock = UdpSocket::bind("127.0.0.1:0").expect("a loopback socket");
        Self { cfg, bind_addr, sock, stop: Arc::new(AtomicBool::new(true)), thread: None }
    }

    pub fn is_running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn run(state: &Arc<AppState>, cfg: DmxConfig, bind_addr: SocketAddr, sock: UdpSocket) -> Self {
        if let Some(group) = multicast_group(&cfg) {
            if let Err(e) = sock.join_multicast_v4(&group, &cfg.bind_ip) {
                log::warn!("sACN multicast join {group} on {} failed ({e}); unicast still active", cfg.bind_ip);
            }
        }
        // Fail dark until valid DMX arrives.
        state.safety.set_dmx_gain(0.0);
        let (protocol, universe, start_address) = (cfg.protocol, cfg.universe, cfg.start_address);
        {
            let mut inp = state.inputs.lock().unwrap();
            inp.dmx_enabled = true;
            inp.dmx_source = Some(format!("{protocol:?} u{universe} a{start_address}"));
            inp.dmx_last_loss = None;
            inp.dmx = DmxSignal::default();
        }
        state.log_event(
            EventSource::Dmx,
            "dmx",
            format!("DMX receiver listening ({protocol:?}, universe {universe}, addr {start_address}, udp {bind_addr})"),
        );
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (state, stop, cfg) = (state.clone(), stop.clone(), cfg.clone());
            sock.try_clone().map_err(|e| log::error!("DMX socket: {e}")).ok().map(|s| std::thread::spawn(move || receive(&state, cfg, &s, &stop)))
        };
        Self { cfg, bind_addr, sock, stop, thread }
    }
}

impl Drop for DmxReceiver {
    fn drop(&mut self) {
        self.halt();
    }
}

fn receive(state: &AppState, cfg: DmxConfig, sock: &UdpSocket, stop: &AtomicBool) {
    let (protocol, local_ip, universe) = (cfg.protocol, cfg.bind_ip, cfg.universe);
    let mut proc = DmxProcessor::new(cfg);
    let started = Instant::now();
    let mut buf = [0u8; 1024];
    let mut last_tick = Instant::now();
    let mut sender: Option<String> = None;
    while !stop.load(Ordering::SeqCst) {
        let got = sock.recv_from(&mut buf);
        if stop.load(Ordering::SeqCst) {
            return;
        }
        let now_ms = started.elapsed().as_millis() as u64;
        match got {
            Ok((len, src)) => {
                let before = proc.last_packet_ms();
                let actions = match protocol {
                    DmxProtocol::Artnet => {
                        let (acts, send_reply) = proc.handle_artnet(&buf[..len], src.ip(), now_ms);
                        if send_reply {
                            let _ = sock.send_to(&build_artnet_poll_reply(local_ip, universe), src);
                        }
                        acts
                    }
                    DmxProtocol::Sacn => proc.handle_sacn(&buf[..len], now_ms),
                };
                if !actions.is_empty() && (proc.last_packet_ms() != before || before == Some(now_ms)) {
                    let ip = src.ip().to_string();
                    sender = Some(if proc.source_name.is_empty() { ip } else { format!("{} ({ip})", proc.source_name) });
                }
                apply_dmx_actions(state, &actions);
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            // Windows reports a refused reply here; don't spin on it.
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
        // On a busy port recv never times out, so the clock decides, not the
        // error branch: other universes must not hide the loss of ours (B1).
        if last_tick.elapsed() >= TICK_EVERY {
            last_tick = Instant::now();
            apply_dmx_actions(state, &proc.tick(now_ms));
        }
        let wall = crate::live::now_ms();
        state.inputs.lock().unwrap().dmx = DmxSignal {
            channels: proc.channels,
            sender: sender.clone(),
            last_packet_at_ms: proc.last_packet_ms().map(|t| wall.saturating_sub(now_ms.saturating_sub(t))),
            lost: proc.is_lost(),
            two_senders: proc.two_senders(now_ms),
            other_universe: proc.other_universe(now_ms),
            short_packet: proc.short_packet(now_ms),
            strobe_hz: proc.latest_show.and_then(|l| l.strobe_hz),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::safety::{OutputState, SafetyFilter};
    use laser_dac::LaserPoint;

    fn make_artnet_dmx(universe: u16, slots: &[u8]) -> Vec<u8> {
        let mut p = Vec::with_capacity(18 + slots.len());
        p.extend_from_slice(ARTNET_HEADER);
        p.extend_from_slice(&ARTNET_OP_DMX.to_le_bytes());
        p.extend_from_slice(&14u16.to_be_bytes());
        p.push(1); // sequence
        p.push(0); // physical
        p.push((universe & 0xFF) as u8);
        p.push(((universe >> 8) & 0x7F) as u8);
        p.extend_from_slice(&(slots.len() as u16).to_be_bytes());
        p.extend_from_slice(slots);
        p
    }

    fn make_artnet_poll() -> Vec<u8> {
        let mut p = Vec::with_capacity(14);
        p.extend_from_slice(ARTNET_HEADER);
        p.extend_from_slice(&ARTNET_OP_POLL.to_le_bytes());
        p.extend_from_slice(&14u16.to_be_bytes());
        p.push(0);
        p.push(0);
        p
    }

    fn make_sacn_packet(
        cid: [u8; 16],
        universe: u16,
        priority: u8,
        options: u8,
        start_code: u8,
        slots: &[u8],
    ) -> Vec<u8> {
        let mut p = vec![0u8; 126 + slots.len()];
        p[0..2].copy_from_slice(&0x0010u16.to_be_bytes());
        p[2..4].copy_from_slice(&0x0000u16.to_be_bytes());
        p[4..16].copy_from_slice(SACN_ACN_ID);
        p[18..22].copy_from_slice(&0x0000_0004u32.to_be_bytes());
        p[22..38].copy_from_slice(&cid);
        p[40..44].copy_from_slice(&0x0000_0002u32.to_be_bytes());
        p[108] = priority;
        p[111] = 1; // sequence
        p[112] = options;
        p[113..115].copy_from_slice(&universe.to_be_bytes());
        p[117] = 0x02;
        p[118] = 0xA1;
        let prop_count = (1 + slots.len()) as u16;
        p[123..125].copy_from_slice(&prop_count.to_be_bytes());
        p[125] = start_code;
        p[126..].copy_from_slice(slots);
        p
    }

    #[test]
    fn artnet_packet_parse_and_poll_reply() {
        let cfg = DmxConfig {
            protocol: DmxProtocol::Artnet,
            universe: 3,
            start_address: 17,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(cfg);
        let ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 5));

        // ArtPoll triggers unicast reply flag and no state change.
        let (acts, reply) = proc.handle_artnet(&make_artnet_poll(), ip, 100);
        assert!(acts.is_empty());
        assert!(reply);
        let poll_reply = build_artnet_poll_reply(Ipv4Addr::new(10, 0, 0, 2), 3);
        assert_eq!(&poll_reply[0..8], ARTNET_HEADER);
        assert_eq!(u16::from_le_bytes([poll_reply[8], poll_reply[9]]), ARTNET_OP_POLL_REPLY);
        assert_eq!(poll_reply[190], 3);

        // Wrong universe is ignored.
        let mut slots = vec![0u8; 64];
        slots[16] = 128; // ch 1 enabled
        slots[17] = 255; // ch 2 full intensity
        slots[18] = 45;  // ch 3 cue 4
        let (wrong_acts, _) = proc.handle_artnet(&make_artnet_dmx(4, &slots), ip, 200);
        assert!(wrong_acts.is_empty());

        // Right universe extracts 16 channels at start address 17 (0-based 16).
        let (ok_acts, reply2) = proc.handle_artnet(&make_artnet_dmx(3, &slots), ip, 200);
        assert!(!reply2);
        assert_eq!(ok_acts, vec![DmxAction::SetGain(1.0), DmxAction::SelectCue(4)]);

        // Second Art-Net sender IP is ignored while first is active.
        let other_ip = IpAddr::V4(Ipv4Addr::new(10, 0, 0, 99));
        slots[18] = 25; // cue 2
        let (ignored, _) = proc.handle_artnet(&make_artnet_dmx(3, &slots), other_ip, 500);
        assert!(ignored.is_empty());
        assert!(proc.sources_exceeded);
    }

    #[test]
    fn sacn_packet_parse_preview_terminated_priority() {
        let cfg = DmxConfig {
            protocol: DmxProtocol::Sacn,
            universe: 1,
            start_address: 1,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(cfg);
        let cid_a = [0xAA; 16];
        let cid_b = [0xBB; 16];
        let mut slots = [0u8; 16];
        slots[0] = 100; // enabled
        slots[1] = 128; // ~50% gain
        slots[2] = 35;  // cue 3

        // Preview_Data (bit 7) must be ignored.
        let prev = make_sacn_packet(cid_a, 1, 100, SACN_OPT_PREVIEW, 0x00, &slots);
        assert!(proc.handle_sacn(&prev, 100).is_empty());

        // Non-zero start code (0xDD per-address priority) must be ignored.
        let dd = make_sacn_packet(cid_a, 1, 100, 0x00, 0xDD, &slots);
        assert!(proc.handle_sacn(&dd, 100).is_empty());

        // Valid dimmer packet locks CID A at priority 100.
        let good = make_sacn_packet(cid_a, 1, 100, 0x00, 0x00, &slots);
        let acts = proc.handle_sacn(&good, 100);
        assert_eq!(acts.len(), 2);
        assert_eq!(acts[1], DmxAction::SelectCue(3));

        // Equal-priority CID B is ignored and flags sources_exceeded.
        slots[2] = 55; // cue 5
        let equal_b = make_sacn_packet(cid_b, 1, 100, 0x00, 0x00, &slots);
        assert!(proc.handle_sacn(&equal_b, 200).is_empty());
        assert!(proc.sources_exceeded);

        // Higher-priority CID B takes over immediately.
        let higher_b = make_sacn_packet(cid_b, 1, 150, 0x00, 0x00, &slots);
        let acts_b = proc.handle_sacn(&higher_b, 300);
        assert!(!proc.sources_exceeded);
        assert_eq!(acts_b[1], DmxAction::SelectCue(5));

        // Stream_Terminated from locked CID B fails dark immediately.
        let term = make_sacn_packet(cid_b, 1, 150, SACN_OPT_TERMINATED, 0x00, &slots);
        assert_eq!(proc.handle_sacn(&term, 400), vec![DmxAction::SetGain(0.0)]);
    }

    #[test]
    fn channel_map_cues_strobe_and_ch1_hold_disarm() {
        let cfg = DmxConfig {
            protocol: DmxProtocol::Artnet,
            universe: 0,
            start_address: 1,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(cfg);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        // Ch 1 = 10 (0-31 dark), Ch 2 = 255 -> gain must stay 0.0.
        let mut slots = [0u8; 16];
        slots[0] = 10;
        slots[1] = 255;
        let (acts, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 100);
        assert_eq!(acts, vec![DmxAction::SetGain(0.0)]);

        // Ch 1 = 100 (enabled), Ch 4 = 249 (fast 25 Hz strobe, no cap).
        slots[0] = 100;
        slots[3] = 249;
        let (acts_on, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 200);
        assert_eq!(acts_on, vec![DmxAction::SetGain(1.0)]);
        // Half a 25 Hz period (40 ms period -> 20 ms off) drops gain to 0.0.
        let strobe_off = proc.tick(225);
        assert_eq!(strobe_off, vec![DmxAction::SetGain(0.0)]);

        // Ch 1 = 240 (224-255): held < 1 s stays dark without disarming; at >= 1 s disarms.
        slots[0] = 240;
        slots[3] = 0;
        let (a0, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_000);
        assert_eq!(a0, vec![DmxAction::SetGain(0.0)]);
        let (a1, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_900);
        assert_eq!(a1, vec![DmxAction::SetGain(0.0)]);
        let (a2, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 2_000);
        assert!(matches!(a2.last(), Some(DmxAction::BlackoutDisarm(_))));
    }

    #[test]
    fn signal_loss_fails_dark_at_2500ms_and_disarms_at_10000ms() {
        let cfg = DmxConfig {
            protocol: DmxProtocol::Sacn,
            universe: 1,
            start_address: 1,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(cfg);
        let mut slots = [0u8; 16];
        slots[0] = 128;
        slots[1] = 255;
        let pkt = make_sacn_packet([1; 16], 1, 100, 0, 0, &slots);
        let _ = proc.handle_sacn(&pkt, 1_000);

        // Before 2.5 s: still live (no loss action).
        assert!(proc.tick(3_499).is_empty());

        // At 2.5 s (3_500 ms): fails dark (gain 0.0), does NOT disarm yet.
        let at_dark = proc.tick(3_500);
        assert_eq!(at_dark, vec![DmxAction::SetGain(0.0)]);

        // At 9.9 s: still no disarm.
        assert!(proc.tick(10_999).is_empty());

        // At 10.0 s (11_000 ms): escalates to BLACKOUT + DISARM.
        let at_disarm = proc.tick(11_000);
        assert!(matches!(at_disarm.last(), Some(DmxAction::BlackoutDisarm(_))));
    }

    #[test]
    fn dmx_never_arms_never_writes_safety_config_and_stays_under_master_dimmer() {
        let state = AppState::new(false, 0);
        let cfg_before = state.safety.config();
        assert_eq!(state.safety.output_state(), OutputState::Disarmed);

        let dmx_cfg = DmxConfig {
            protocol: DmxProtocol::Artnet,
            universe: 0,
            start_address: 1,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(dmx_cfg);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);

        // Feed extreme DMX frames while DISARMED: must never arm or alter SafetyConfig.
        for (i, ch1) in [0u8, 32, 128, 223, 255].into_iter().enumerate() {
            let mut slots = [0xFFu8; 16];
            slots[0] = ch1;
            slots[2] = 15; // cue 1
            slots[3] = 0;  // shutter open
            let (acts, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_000 + i as u64 * 200);
            apply_dmx_actions(&state, &acts);
            assert_eq!(state.safety.output_state(), OutputState::Disarmed);
            assert_eq!(state.safety.config(), cfg_before);
        }

        // Now operator arms to LASER ON at 20% master dimmer.
        // DMX intensity 255 (1.0) must never exceed master dimmer 20%; DMX 128 (~50%) halves it.
        state.safety.set_dimmer(0.20);
        state.safety.set_output_state(OutputState::LaserOn);
        let mut slots = [0u8; 16];
        slots[0] = 100; // enabled
        slots[1] = 255; // full DMX gain
        let (acts_full, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 5_000);
        apply_dmx_actions(&state, &acts_full);

        let mut filter = SafetyFilter::new(state.safety.clone());
        let mut pts = vec![LaserPoint::new(0.0, 0.0, 65535, 65535, 65535, 65535)];
        filter.apply(&mut pts, 25_000);
        let max_allowed = (65535.0_f32 * 0.20).round() as u16;
        assert!(pts[0].intensity <= max_allowed);
        assert_eq!(pts[0].intensity, max_allowed);

        // Half DMX gain (128/255) scales under the 20% master dimmer.
        slots[1] = 128;
        let (acts_half, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 5_100);
        apply_dmx_actions(&state, &acts_half);
        let mut pts_half = vec![LaserPoint::new(0.1, 0.0, 65535, 65535, 65535, 65535)];
        filter.apply(&mut pts_half, 25_000);
        assert!(pts_half[0].intensity < max_allowed);
        assert!(pts_half[0].intensity > 0);
    }

    #[test]
    fn channel_16_go_and_back_are_edge_triggered_and_go_shares_the_cue_floor() {
        let cfg = DmxConfig {
            protocol: DmxProtocol::Artnet,
            universe: 0,
            start_address: 1,
            bind_ip: Ipv4Addr::UNSPECIFIED,
        }
        .validated()
        .unwrap();
        let mut proc = DmxProcessor::new(cfg);
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        let mut slots = [0u8; 16];
        slots[0] = 100;
        slots[1] = 255;

        // Already up when the desk connects: not a press.
        slots[15] = 15;
        let (first, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 800);
        assert!(!first.contains(&DmxAction::TimelineGo), "{first:?}");
        slots[15] = 0;
        let _ = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 900);
        slots[15] = 15; // GO band
        let (go, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_000);
        assert!(go.contains(&DmxAction::TimelineGo), "{go:?}");
        // Held in the GO band: no retrigger.
        let (held, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_050);
        assert!(!held.iter().any(|a| matches!(a, DmxAction::TimelineGo | DmxAction::TimelineBack)));

        slots[15] = 0;
        let _ = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_080);
        slots[15] = 25; // BACK band
        let (back, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 1_100);
        assert!(back.contains(&DmxAction::TimelineBack), "{back:?}");

        // GO inside the cue floor after a cue select waits for the floor.
        slots[15] = 0;
        slots[2] = 15; // cue 1
        let _ = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 2_000);
        slots[2] = 0;
        slots[15] = 15;
        let (late_go, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 2_050);
        assert!(!late_go.contains(&DmxAction::TimelineGo), "{late_go:?}");
        let (ok_go, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 2_120);
        assert!(ok_go.contains(&DmxAction::TimelineGo), "{ok_go:?}");
        let (once, _) = proc.handle_artnet(&make_artnet_dmx(0, &slots), ip, 2_300);
        assert!(!once.contains(&DmxAction::TimelineGo), "{once:?}");

        // The signal comes back with GO up: not a press either.
        let _ = proc.tick(5_000);
        slots[15] = 0;
        let mut up = slots;
        up[15] = 15;
        let (back_on, _) = proc.handle_artnet(&make_artnet_dmx(0, &up), ip, 5_100);
        assert!(!back_on.contains(&DmxAction::TimelineGo), "{back_on:?}");

        let mut ch = [0u8; 16];
        ch[15] = 15;
        assert_eq!(DmxShowLayer::decode(&ch).timeline, Some(DmxTimelineCmd::Go));
        ch[15] = 25;
        assert_eq!(DmxShowLayer::decode(&ch).timeline, Some(DmxTimelineCmd::Back));
        ch[15] = 255;
        assert_eq!(DmxShowLayer::decode(&ch).timeline, None);
        ch[15] = 0;
        assert_eq!(DmxShowLayer::decode(&ch).timeline, None);
    }

    /// Windows can hold a port for a moment after its socket closed, so DMX off
    /// and straight back on must not be refused.
    #[test]
    fn start_waits_for_a_port_that_is_just_closing() {
        let state = AppState::new(false, 0);
        let cfg = DmxConfig { protocol: DmxProtocol::Artnet, universe: 0, start_address: 1, bind_ip: Ipv4Addr::LOCALHOST };
        let held = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = held.local_addr().unwrap().port();
        let e = DmxReceiver::start_on(&state, cfg.clone(), port).err().expect("a port another program keeps is refused");
        assert!(e.port_in_use, "{e:?}");
        let closing = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(60));
            drop(held);
        });
        let rx = DmxReceiver::start_on(&state, cfg, port).unwrap();
        assert!(rx.is_running());
        rx.stop(&state);
        closing.join().unwrap();
    }
}
