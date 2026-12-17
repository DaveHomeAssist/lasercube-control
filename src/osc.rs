//! Pure-Rust UDP OSC 1.0 receiver for Stream Deck XL (Companion), Millumin, and QLab.
//!
//! Supported addresses:
//! - `/lasercube/cue/<n>`   -> fire cue pad `n` (1-indexed)
//! - `/lasercube/blackout`  -> instant blackout & disarm
//! - `/lasercube/dimmer`    -> float `0.0..=1.0` master dimmer
//! - `/lasercube/mode`      -> string `"show"` | `"burn"` (always auto-disarms on switch)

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
}
