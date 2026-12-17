//! OSC status feedback for Companion (Stream Deck XL), QLab and Millumin.
//!
//! When the engine is started with one or more `--osc-feedback HOST:PORT`
//! targets, it sends the current output state over UDP so button faces can show
//! what the laser is doing. Changed values go out within 50 ms, and the full set is
//! repeated every second so a client that starts late catches up.
//!
//! Every feedback address lives under `/lasercube/status/`, which never matches
//! a command address, so feedback looped back into a receiver can never fire a
//! cue, change the dimmer, switch mode or black out. Feedback is read-only: it
//! changes nothing in the engine.
//!
//! | Address | Type | Value |
//! | --- | --- | --- |
//! | `/lasercube/status/state` | s | `disarmed`, `armed` or `laser_on` |
//! | `/lasercube/status/disarmed` | i | 1 while disarmed, else 0 |
//! | `/lasercube/status/armed` | i | 1 while armed (output still blanked), else 0 |
//! | `/lasercube/status/laser_on` | i | 1 while emitting, else 0 |
//! | `/lasercube/status/mode` | s | `show` or `burn` |
//! | `/lasercube/status/cue` | i | active cue pad number |
//! | `/lasercube/status/cue/<n>/active` | i | 1 for the active pad, else 0 |
//! | `/lasercube/status/cue/<n>/label` | s | pad label |
//! | `/lasercube/status/dimmer` | f | master dimmer, 0.0 to 1.0 |
//! | `/lasercube/status/dimmer_pct` | i | master dimmer, 0 to 100 |
//! | `/lasercube/status/watchdog` | i | 1 while the UI heartbeat is fresh, else 0 |
//! | `/lasercube/status/usb` | s | `sim`, `connected` or `disconnected` |
//! | `/lasercube/status/burn` | s | burn job status, such as `idle` or `running` |
//! | `/lasercube/status/event` | s | newest session log message |

use crate::osc::{encode_osc_message, OscArg};
use crate::safety::OutputState;
use std::net::{SocketAddr, ToSocketAddrs};

/// Everything the feedback stream reports, captured at one instant.
#[derive(Clone, Debug, PartialEq)]
pub struct FeedbackSnapshot {
    pub state: OutputState,
    pub mode: &'static str,
    pub active_cue: usize,
    pub cues: Vec<(usize, String)>,
    pub dimmer: f32,
    pub watchdog_ok: bool,
    pub usb: &'static str,
    pub burn: String,
    pub event: String,
}

fn state_name(s: OutputState) -> &'static str {
    match s {
        OutputState::Disarmed => "disarmed",
        OutputState::Armed => "armed",
        OutputState::LaserOn => "laser_on",
    }
}

fn flag(b: bool) -> OscArg {
    OscArg::Int(i32::from(b))
}

/// Encoded messages for every value that differs from `prev` (all of them when `prev` is `None`).
pub fn feedback_messages(snap: &FeedbackSnapshot, prev: Option<&FeedbackSnapshot>) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let mut msg = |addr: &str, args: Vec<OscArg>| out.push(encode_osc_message(addr, &args));

    if prev.is_none_or(|p| p.state != snap.state) {
        msg("/lasercube/status/state", vec![OscArg::Str(state_name(snap.state).into())]);
        msg("/lasercube/status/disarmed", vec![flag(snap.state == OutputState::Disarmed)]);
        msg("/lasercube/status/armed", vec![flag(snap.state == OutputState::Armed)]);
        msg("/lasercube/status/laser_on", vec![flag(snap.state == OutputState::LaserOn)]);
    }
    if prev.is_none_or(|p| p.mode != snap.mode) {
        msg("/lasercube/status/mode", vec![OscArg::Str(snap.mode.into())]);
    }
    if prev.is_none_or(|p| p.active_cue != snap.active_cue || p.cues != snap.cues) {
        msg("/lasercube/status/cue", vec![OscArg::Int(snap.active_cue as i32)]);
        for (id, _) in &snap.cues {
            msg(
                &format!("/lasercube/status/cue/{id}/active"),
                vec![flag(*id == snap.active_cue)],
            );
        }
    }
    if prev.is_none_or(|p| p.cues != snap.cues) {
        for (id, label) in &snap.cues {
            msg(&format!("/lasercube/status/cue/{id}/label"), vec![OscArg::Str(label.clone())]);
        }
    }
    if prev.is_none_or(|p| p.dimmer != snap.dimmer) {
        msg("/lasercube/status/dimmer", vec![OscArg::Float(snap.dimmer)]);
        msg(
            "/lasercube/status/dimmer_pct",
            vec![OscArg::Int((snap.dimmer * 100.0).round() as i32)],
        );
    }
    if prev.is_none_or(|p| p.watchdog_ok != snap.watchdog_ok) {
        msg("/lasercube/status/watchdog", vec![flag(snap.watchdog_ok)]);
    }
    if prev.is_none_or(|p| p.usb != snap.usb) {
        msg("/lasercube/status/usb", vec![OscArg::Str(snap.usb.into())]);
    }
    if prev.is_none_or(|p| p.burn != snap.burn) {
        msg("/lasercube/status/burn", vec![OscArg::Str(snap.burn.clone())]);
    }
    if prev.is_none_or(|p| p.event != snap.event) {
        msg("/lasercube/status/event", vec![OscArg::Str(snap.event.clone())]);
    }
    out
}

/// Resolve `--osc-feedback` targets, refusing any that point back at this
/// engine's own OSC receiver.
pub fn resolve_targets(specs: &[String], own_osc_port: u16) -> Result<Vec<SocketAddr>, String> {
    let mut targets = Vec::new();
    for spec in specs {
        let addr = spec
            .to_socket_addrs()
            .map_err(|e| format!("--osc-feedback {spec}: {e} (expected HOST:PORT)"))?
            .next()
            .ok_or_else(|| format!("--osc-feedback {spec}: no address found"))?;
        let local = addr.ip().is_loopback() || addr.ip().is_unspecified();
        if local && addr.port() == own_osc_port {
            return Err(format!(
                "--osc-feedback {spec} points at this engine's own OSC receiver (port {own_osc_port}); use the port your OSC client listens on"
            ));
        }
        if !targets.contains(&addr) {
            targets.push(addr);
        }
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::decode_osc_packet;

    fn snap() -> FeedbackSnapshot {
        FeedbackSnapshot {
            state: OutputState::Disarmed,
            mode: "show",
            active_cue: 1,
            cues: vec![(1, "Test Grid".into()), (2, "RGB Circle".into())],
            dimmer: 0.10,
            watchdog_ok: true,
            usb: "sim",
            burn: "idle".into(),
            event: String::new(),
        }
    }

    fn addresses(msgs: &[Vec<u8>]) -> Vec<String> {
        msgs.iter()
            .map(|m| {
                let end = m.iter().position(|&b| b == 0).unwrap();
                String::from_utf8(m[..end].to_vec()).unwrap()
            })
            .collect()
    }

    #[test]
    fn first_send_is_the_full_set() {
        let all = addresses(&feedback_messages(&snap(), None));
        for want in [
            "/lasercube/status/state",
            "/lasercube/status/laser_on",
            "/lasercube/status/mode",
            "/lasercube/status/cue",
            "/lasercube/status/cue/2/active",
            "/lasercube/status/cue/2/label",
            "/lasercube/status/dimmer",
            "/lasercube/status/dimmer_pct",
            "/lasercube/status/watchdog",
            "/lasercube/status/usb",
            "/lasercube/status/burn",
            "/lasercube/status/event",
        ] {
            assert!(all.iter().any(|a| a == want), "missing {want}");
        }
    }

    #[test]
    fn only_changes_are_sent_after_that() {
        let a = snap();
        assert!(feedback_messages(&a, Some(&a)).is_empty());

        let mut b = a.clone();
        b.state = OutputState::LaserOn;
        let sent = addresses(&feedback_messages(&b, Some(&a)));
        assert_eq!(
            sent,
            [
                "/lasercube/status/state",
                "/lasercube/status/disarmed",
                "/lasercube/status/armed",
                "/lasercube/status/laser_on"
            ]
        );

        let mut c = a.clone();
        c.active_cue = 2;
        let sent = addresses(&feedback_messages(&c, Some(&a)));
        assert!(sent.contains(&"/lasercube/status/cue/1/active".to_string()));
        assert!(sent.contains(&"/lasercube/status/cue/2/active".to_string()));
        assert!(!sent.iter().any(|s| s.ends_with("/label")));
    }

    #[test]
    fn feedback_never_decodes_as_a_command() {
        let mut s = snap();
        s.mode = "burn";
        for m in feedback_messages(&s, None) {
            assert_eq!(decode_osc_packet(&m), None);
        }
    }

    #[test]
    fn refuses_a_target_that_loops_into_our_own_receiver() {
        assert!(resolve_targets(&["127.0.0.1:9000".into()], 9000).is_err());
        assert!(resolve_targets(&["localhost:9000".into()], 9000).is_err());
        let ok = resolve_targets(&["127.0.0.1:12321".into(), "127.0.0.1:12321".into()], 9000).unwrap();
        assert_eq!(ok.len(), 1, "duplicates collapse");
        assert!(resolve_targets(&["not-an-address".into()], 9000).is_err());
    }
}
