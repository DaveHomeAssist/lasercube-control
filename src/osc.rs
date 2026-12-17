//! Pure-Rust UDP OSC 1.0 receiver for Stream Deck XL (Companion), Millumin, and QLab.
//!
//! Supported addresses:
//! - `/lasercube/cue/<n>`   -> fire cue pad `n` (1-indexed)
//! - `/lasercube/blackout`  -> instant blackout & disarm
//! - `/lasercube/dimmer`    -> float `0.0..=1.0` master dimmer
//! - `/lasercube/mode`      -> string `"show"` | `"burn"` (always auto-disarms on switch)
//!
//! It also encodes outgoing messages for status feedback (see `osc_feedback.rs`).

#[derive(Clone, Debug, PartialEq)]
pub enum OscCommand {
    Cue(usize),
    Blackout,
    Dimmer(f32),
    Mode(String),
}

/// Decode a single OSC 1.0 UDP message packet into a typed `OscCommand`.
pub fn decode_osc_packet(buf: &[u8]) -> Option<OscCommand> {
    let (addr, mut pos) = read_osc_string(buf, 0)?;
    let (tags, next_pos) = read_osc_string(buf, pos).unwrap_or((String::new(), pos));
    pos = next_pos;

    if addr == "/lasercube/blackout" {
        return Some(OscCommand::Blackout);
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

    if addr == "/lasercube/mode" && tags.starts_with(",s") {
        let (mode, _) = read_osc_string(buf, pos)?;
        return Some(OscCommand::Mode(mode.to_ascii_lowercase()));
    }

    None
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
                OscCommand::Cue(n) => assert_eq!(addr, format!("/lasercube/cue/{n}")),
                OscCommand::Dimmer(d) => {
                    let want = ex.as_f64().map(|v| if ex.is_f64() { v } else { v / 100.0 }).unwrap() as f32;
                    assert!((d - want).abs() < 1e-6, "{addr} {ex} -> {d}");
                }
                OscCommand::Mode(m) => assert_eq!(m, ex.as_str().unwrap()),
            }
        }
        for a in spec["feedback"]["addresses"].as_array().unwrap() {
            let addr = a.as_str().unwrap().replace("<n>", "3");
            for args in [vec![], vec![OscArg::Int(1)], vec![OscArg::Float(1.0)], vec![OscArg::Str("show".into())]] {
                assert!(decode_osc_packet(&encode_osc_message(&addr, &args)).is_none(), "{addr} decoded as a command");
            }
        }
    }
}
