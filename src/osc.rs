//! Pure-Rust UDP OSC 1.0 receiver for Stream Deck XL (Companion), Millumin, and QLab.
//!
//! Supported addresses:
//! - `/lasercube/cue/<n>`   -> fire cue pad `n` (1-indexed)
//! - `/lasercube/blackout`  -> instant blackout: laser off, stays ARMED (LASER ON relights)
//! - `/lasercube/disarm`    -> blackout and DISARM (ARM, then LASER ON, to relight)
//! - `/lasercube/dimmer`    -> float `0.0..=1.0` master dimmer
//! - `/lasercube/mode`      -> string `"show"` | `"burn"` (always auto-disarms on switch)
//! - `/lasercube/timeline/<go|back|play|pause|stop>` -> show timeline transport
//!   (never arms; refused while external timecode drives the cue stack)
//!
//! It also encodes outgoing messages for status feedback (see `osc_feedback.rs`).

#[derive(Clone, Debug, PartialEq)]
pub enum OscCommand {
    Cue(usize),
    /// Operator blackout: laser off, output stays ARMED (T235).
    Blackout,
    /// Full stop: blackout and DISARM (T235).
    Disarm,
    Dimmer(f32),
    Mode(String),
    /// Tap tempo (T107): timing only, never changes output.
    Tap,
    /// Show timeline transport. Shares the cue bucket: GO is a cue press.
    Timeline(TimelineOsc),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimelineOsc {
    Go,
    Back,
    Play,
    Pause,
    Stop,
}

/// Decode a single OSC 1.0 UDP message packet into a typed `OscCommand`.
pub fn decode_osc_packet(buf: &[u8]) -> Option<OscCommand> {
    let (addr, mut pos) = read_osc_string(buf, 0)?;
    let (tags, next_pos) = read_osc_string(buf, pos).unwrap_or((String::new(), pos));
    pos = next_pos;

    if addr == "/lasercube/blackout" {
        return Some(OscCommand::Blackout);
    }

    if addr == "/lasercube/disarm" {
        return Some(OscCommand::Disarm);
    }

    if let Some(rest) = addr.strip_prefix("/lasercube/cue/") {
        if let Ok(n) = rest.parse::<usize>() {
            return Some(OscCommand::Cue(n));
        }
    }

    if addr == "/lasercube/dimmer" {
        if tags.starts_with(",f") && pos + 4 <= buf.len() {
            let v = f32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
            return Some(OscCommand::Dimmer(v.clamp(0.0, 1.0)));
        }
        if tags.starts_with(",i") && pos + 4 <= buf.len() {
            let v = i32::from_be_bytes([buf[pos], buf[pos + 1], buf[pos + 2], buf[pos + 3]]);
            return Some(OscCommand::Dimmer((v as f32 / 100.0).clamp(0.0, 1.0)));
        }
    }

    if let Some(verb) = addr.strip_prefix("/lasercube/timeline/") {
        let t = match verb {
            "go" => TimelineOsc::Go,
            "back" => TimelineOsc::Back,
            "play" => TimelineOsc::Play,
            "pause" => TimelineOsc::Pause,
            "stop" => TimelineOsc::Stop,
            _ => return None,
        };
        return Some(OscCommand::Timeline(t));
    }

    if addr == "/lasercube/tap" {
        return Some(OscCommand::Tap);
    }

    if addr == "/lasercube/mode" && tags.starts_with(",s") {
        let (mode, _) = read_osc_string(buf, pos)?;
        return Some(OscCommand::Mode(mode.to_ascii_lowercase()));
    }

    None
}

/// Address and values of any OSC message, for the message list. `None` when the
/// packet is not a readable OSC message.
pub fn describe_osc_packet(buf: &[u8]) -> Option<(String, String)> {
    let (addr, pos) = read_osc_string(buf, 0)?;
    if !addr.starts_with('/') && addr != "#bundle" {
        return None;
    }
    let clip = |s: &str| s.chars().filter(|c| !c.is_control()).take(80).collect::<String>();
    if addr == "#bundle" {
        return Some((addr, String::new()));
    }
    let Some((tags, mut pos)) = read_osc_string(buf, pos) else {
        return Some((clip(&addr), String::new()));
    };
    let mut values = Vec::new();
    for t in tags.trim_start_matches(',').chars().take(8) {
        match t {
            'i' | 'f' => {
                let Some(b) = buf.get(pos..pos + 4) else { break };
                let b = [b[0], b[1], b[2], b[3]];
                values.push(if t == 'i' { i32::from_be_bytes(b).to_string() } else { format!("{:.3}", f32::from_be_bytes(b)) });
                pos += 4;
            }
            's' => {
                let Some((v, next)) = read_osc_string(buf, pos) else { break };
                values.push(clip(&v));
                pos = next;
            }
            'T' => values.push("true".into()),
            'F' => values.push("false".into()),
            _ => {
                values.push("?".into());
                break;
            }
        }
    }
    Some((clip(&addr), values.join(" ")))
}

/// Per-kind token buckets for incoming OSC (T44). A controller stuck in a loop,
/// or a fader spamming at line rate, can't flood the engine. `/lasercube/blackout`
/// and `/lasercube/disarm` are never limited.
#[derive(Debug)]
pub struct OscLimiter {
    buckets: [Bucket; 4],
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Bucket {
    tokens: f64,
    burst: f64,
    per_sec: f64,
    last_ms: Option<u64>,
}

impl Bucket {
    pub(crate) const fn new(per_sec: f64, burst: f64) -> Self {
        Self { tokens: burst, burst, per_sec, last_ms: None }
    }

    pub(crate) fn take(&mut self, now_ms: u64) -> bool {
        if let Some(last) = self.last_ms {
            let dt = now_ms.saturating_sub(last) as f64 / 1000.0;
            self.tokens = (self.tokens + dt * self.per_sec).min(self.burst);
        }
        self.last_ms = Some(now_ms);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            true
        } else {
            false
        }
    }
}

/// Cue presses: a fast operator stays well under this.
pub const OSC_CUE_PER_SEC: f64 = 20.0;
/// Cue burst (T101): a full sweep of every pad at once (11 today, room for
/// more) must pass; only a runaway loop is held back.
pub const OSC_CUE_BURST: f64 = 16.0;
/// Dimmer: faders (Companion rotary, QLab fades) send fast; 60 updates/s is smooth.
pub const OSC_DIMMER_PER_SEC: f64 = 60.0;
/// Mode switches disarm the engine; more than a couple a second is a loop.
pub const OSC_MODE_PER_SEC: f64 = 2.0;
/// Tap tempo: 240 BPM is 4 taps/s; its own bucket so taps never eat cue presses.
pub const OSC_TAP_PER_SEC: f64 = 5.0;

impl Default for OscLimiter {
    fn default() -> Self {
        Self {
            buckets: [
                Bucket::new(OSC_CUE_PER_SEC, OSC_CUE_BURST),
                Bucket::new(OSC_DIMMER_PER_SEC, 30.0),
                Bucket::new(OSC_MODE_PER_SEC, 2.0),
                Bucket::new(OSC_TAP_PER_SEC, 4.0),
            ],
        }
    }
}

impl OscLimiter {
    /// True when `cmd` may run now. Blackout and Disarm always pass.
    pub fn allow(&mut self, cmd: &OscCommand, now_ms: u64) -> bool {
        let i = match cmd {
            OscCommand::Blackout | OscCommand::Disarm => return true,
            OscCommand::Cue(_) | OscCommand::Timeline(_) => 0,
            OscCommand::Dimmer(_) => 1,
            OscCommand::Mode(_) => 2,
            OscCommand::Tap => 3,
        };
        self.buckets[i].take(now_ms)
    }
}

/// One argument of an outgoing OSC message.
#[derive(Clone, Debug, PartialEq)]
pub enum OscArg {
    Int(i32),
    Float(f32),
    Str(String),
}

/// Encode a single OSC 1.0 message (`address`, type tags, big-endian arguments).
pub fn encode_osc_message(address: &str, args: &[OscArg]) -> Vec<u8> {
    let mut out = Vec::with_capacity(64);
    write_osc_string(&mut out, address);
    let mut tags = String::from(",");
    for a in args {
        tags.push(match a {
            OscArg::Int(_) => 'i',
            OscArg::Float(_) => 'f',
            OscArg::Str(_) => 's',
        });
    }
    write_osc_string(&mut out, &tags);
    for a in args {
        match a {
            OscArg::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
            OscArg::Float(v) => out.extend_from_slice(&v.to_be_bytes()),
            OscArg::Str(v) => write_osc_string(&mut out, v),
        }
    }
    out
}

fn write_osc_string(out: &mut Vec<u8>, s: &str) {
    // OSC strings cannot hold NUL; drop any so the message stays well formed.
    out.extend(s.bytes().filter(|&b| b != 0));
    out.push(0);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}

fn read_osc_string(buf: &[u8], start: usize) -> Option<(String, usize)> {
    if start >= buf.len() {
        return None;
    }
    let nul = buf[start..].iter().position(|&b| b == 0)?;
    let s = std::str::from_utf8(&buf[start..start + nul]).ok()?.to_string();
    let aligned = ((start + nul + 1) + 3) & !3;
    Some((s, aligned.min(buf.len())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn osc_str(s: &str) -> Vec<u8> {
        let mut v = s.as_bytes().to_vec();
        v.push(0);
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
        v
    }

    #[test]
    fn decodes_cue_blackout_dimmer_and_mode() {
        let mut p1 = osc_str("/lasercube/cue/3");
        p1.extend(osc_str(","));
        assert_eq!(decode_osc_packet(&p1), Some(OscCommand::Cue(3)));

        let mut p2 = osc_str("/lasercube/blackout");
        p2.extend(osc_str(","));
        assert_eq!(decode_osc_packet(&p2), Some(OscCommand::Blackout));

        let mut pd = osc_str("/lasercube/disarm");
        pd.extend(osc_str(","));
        assert_eq!(decode_osc_packet(&pd), Some(OscCommand::Disarm));

        let mut p3 = osc_str("/lasercube/dimmer");
        p3.extend(osc_str(",f"));
        p3.extend_from_slice(&0.35f32.to_be_bytes());
        assert_eq!(decode_osc_packet(&p3), Some(OscCommand::Dimmer(0.35)));

        let mut p4 = osc_str("/lasercube/mode");
        p4.extend(osc_str(",s"));
        p4.extend(osc_str("burn"));
        assert_eq!(decode_osc_packet(&p4), Some(OscCommand::Mode("burn".into())));
    }

    #[test]
    fn encoded_messages_decode_back() {
        let dim = encode_osc_message("/lasercube/dimmer", &[OscArg::Float(0.35)]);
        assert_eq!(dim.len() % 4, 0);
        assert_eq!(decode_osc_packet(&dim), Some(OscCommand::Dimmer(0.35)));

        let mode = encode_osc_message("/lasercube/mode", &[OscArg::Str("Burn".into())]);
        assert_eq!(decode_osc_packet(&mode), Some(OscCommand::Mode("burn".into())));

        let cue = encode_osc_message("/lasercube/cue/7", &[]);
        assert_eq!(decode_osc_packet(&cue), Some(OscCommand::Cue(7)));
    }

    #[test]
    fn encodes_int_and_string_layout() {
        let m = encode_osc_message("/a", &[OscArg::Int(1), OscArg::Str("hi".into())]);
        // "/a\0\0" + ",is\0" + int 1 + "hi\0\0"
        assert_eq!(
            m,
            vec![b'/', b'a', 0, 0, b',', b'i', b's', 0, 0, 0, 0, 1, b'h', b'i', 0, 0]
        );
    }

    #[test]
    fn status_feedback_addresses_are_never_commands() {
        for addr in [
            "/lasercube/status/state",
            "/lasercube/status/mode",
            "/lasercube/status/dimmer",
            "/lasercube/status/cue/3/active",
            "/lasercube/status/blackout",
        ] {
            let m = encode_osc_message(addr, &[OscArg::Str("burn".into())]);
            assert_eq!(decode_osc_packet(&m), None, "{addr}");
            let m = encode_osc_message(addr, &[OscArg::Float(1.0)]);
            assert_eq!(decode_osc_packet(&m), None, "{addr}");
        }
    }

    #[test]
    fn osc_templates_match_the_decoder() {
        // tools/osc-templates/addresses.json drives the Companion / QLab / Millumin
        // templates and osc_fire_check.py: every command in it must decode to the
        // command it claims, and no status address may ever decode as a command.
        let spec: serde_json::Value =
            serde_json::from_str(include_str!("../tools/osc-templates/addresses.json")).unwrap();
        for c in spec["commands"].as_array().unwrap() {
            let addr = c["address"].as_str().unwrap();
            let ex = &c["example"];
            let pkt = if let Some(f) = ex.as_f64().filter(|_| ex.is_f64()) {
                encode_osc_message(addr, &[OscArg::Float(f as f32)])
            } else if let Some(i) = ex.as_i64() {
                encode_osc_message(addr, &[OscArg::Int(i as i32)])
            } else if let Some(t) = ex.as_str() {
                encode_osc_message(addr, &[OscArg::Str(t.into())])
            } else {
                encode_osc_message(addr, &[])
            };
            let got = decode_osc_packet(&pkt).unwrap_or_else(|| panic!("{addr} {ex} does not decode"));
            match got {
                OscCommand::Blackout => assert_eq!(addr, "/lasercube/blackout"),
                OscCommand::Disarm => assert_eq!(addr, "/lasercube/disarm"),
                OscCommand::Cue(n) => assert_eq!(addr, format!("/lasercube/cue/{n}")),
                OscCommand::Dimmer(d) => {
                    let want = ex.as_f64().map(|v| if ex.is_f64() { v } else { v / 100.0 }).unwrap() as f32;
                    assert!((d - want).abs() < 1e-6, "{addr} {ex} -> {d}");
                }
                OscCommand::Mode(m) => assert_eq!(m, ex.as_str().unwrap()),
                OscCommand::Tap => assert_eq!(addr, "/lasercube/tap"),
                OscCommand::Timeline(_) => assert!(addr.starts_with("/lasercube/timeline/"), "{addr}"),
            }
        }
        for a in spec["feedback"]["addresses"].as_array().unwrap() {
            let addr = a.as_str().unwrap().replace("<n>", "3");
            for args in [vec![], vec![OscArg::Int(1)], vec![OscArg::Float(1.0)], vec![OscArg::Str("show".into())]] {
                assert!(decode_osc_packet(&encode_osc_message(&addr, &args)).is_none(), "{addr} decoded as a command");
            }
        }
    }
    #[test]
    fn decodes_timeline_transport_and_rejects_unknown_verbs() {
        for (verb, want) in [
            ("go", TimelineOsc::Go),
            ("back", TimelineOsc::Back),
            ("play", TimelineOsc::Play),
            ("pause", TimelineOsc::Pause),
            ("stop", TimelineOsc::Stop),
        ] {
            let pkt = encode_osc_message(&format!("/lasercube/timeline/{verb}"), &[]);
            assert_eq!(decode_osc_packet(&pkt), Some(OscCommand::Timeline(want)));
        }
        assert!(decode_osc_packet(&encode_osc_message("/lasercube/timeline/arm", &[])).is_none());
        assert!(decode_osc_packet(&encode_osc_message("/lasercube/timeline/", &[])).is_none());
    }

    #[test]
    fn limiter_caps_a_flood_and_refills() {
        let mut lim = OscLimiter::default();
        // 1000 cue presses in the same millisecond: only the burst passes.
        let passed = (0..1000).filter(|_| lim.allow(&OscCommand::Cue(1), 0)).count();
        assert_eq!(passed, OSC_CUE_BURST as usize);
        // One second later the bucket is full again (burst, not rate x time).
        let passed = (0..1000).filter(|_| lim.allow(&OscCommand::Cue(2), 1000)).count();
        assert_eq!(passed, OSC_CUE_BURST as usize);
        // A steady 20/s stream keeps passing.
        let steady = (0..100).filter(|i| lim.allow(&OscCommand::Cue(3), 2000 + i * 50)).count();
        assert_eq!(steady, 100);
    }

    #[test]
    fn every_cue_pad_fires_in_one_burst() {
        // T101: a page that fires every pad back to back, then a blackout.
        let mut lim = OscLimiter::default();
        let pads = crate::cues::default_cue_pads().len();
        assert!(pads <= OSC_CUE_BURST as usize);
        assert!((1..=pads).all(|n| lim.allow(&OscCommand::Cue(n), 0)));
        assert!(lim.allow(&OscCommand::Blackout, 0));
    }

    #[test]
    fn limiter_never_drops_blackout_and_kinds_are_independent() {
        let mut lim = OscLimiter::default();
        for _ in 0..100 {
            lim.allow(&OscCommand::Mode("burn".into()), 0);
            lim.allow(&OscCommand::Dimmer(0.5), 0);
            lim.allow(&OscCommand::Cue(1), 0);
        }
        assert!(!lim.allow(&OscCommand::Mode("show".into()), 0));
        assert!(!lim.allow(&OscCommand::Dimmer(0.1), 0));
        assert!((0..10_000).all(|_| lim.allow(&OscCommand::Blackout, 0)));
        assert!((0..10_000).all(|_| lim.allow(&OscCommand::Disarm, 0)));
        // Dimmer refills at 60/s: 100 ms later about 6 more pass.
        let passed = (0..100).filter(|_| lim.allow(&OscCommand::Dimmer(0.2), 100)).count();
        assert_eq!(passed, 6);
    }
}
