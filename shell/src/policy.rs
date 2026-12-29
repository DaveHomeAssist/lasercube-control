//! Pure decisions the shell makes from engine state. No I/O, so every rule
//! here is unit-tested on any OS.

/// The engine's output state as reported by `GET /api/state`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Output {
    Disarmed,
    Armed,
    LaserOn,
    /// Unparseable or unknown: treated as live (the safe direction).
    Unknown,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EngineState {
    pub output: Output,
    pub allow_usb: bool,
}

pub fn parse_state(body: &str) -> Option<EngineState> {
    let v: serde_json::Value = serde_json::from_str(body).ok()?;
    let output = match v.get("output_state")?.as_str()? {
        "disarmed" => Output::Disarmed,
        "armed" => Output::Armed,
        "laser_on" => Output::LaserOn,
        _ => Output::Unknown,
    };
    let allow_usb = v.get("allow_usb")?.as_bool()?;
    Some(EngineState { output, allow_usb })
}

/// Ready to show the console: a fresh simulator start, DISARMED, no USB.
pub fn is_ready(state: &EngineState) -> bool {
    ready_for_mode(state, false)
}

pub fn ready_for_mode(state: &EngineState, usb: bool) -> bool {
    state.output == Output::Disarmed && state.allow_usb == usb
}

/// What a close / hide / minimize does (plan 1.6 and 2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HideAction {
    /// DISARMED: hide, engine keeps running, tray stays.
    HideNow,
    /// Anything else (including an unknown state or a failed poll): hard
    /// blackout, confirm DISARMED, only then hide.
    BlackoutThenHide,
}

pub fn hide_action(last: Option<&EngineState>) -> HideAction {
    match last {
        Some(s) if s.output == Output::Disarmed => HideAction::HideNow,
        _ => HideAction::BlackoutThenHide,
    }
}

/// Tray status line and icon colour for a poll result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrayLook {
    Disarmed,
    Armed,
    LaserOn,
    /// No answer from the engine: a visible fault, never a stale "disarmed".
    NoAnswer,
}

pub fn tray_look(poll: Option<&EngineState>) -> TrayLook {
    match poll.map(|s| s.output) {
        Some(Output::Disarmed) => TrayLook::Disarmed,
        Some(Output::Armed) => TrayLook::Armed,
        Some(Output::LaserOn) => TrayLook::LaserOn,
        Some(Output::Unknown) | None => TrayLook::NoAnswer,
    }
}

pub fn tray_text(look: TrayLook, allow_usb: bool) -> String {
    let mode = if allow_usb { "USB" } else { "simulator" };
    match look {
        TrayLook::Disarmed => format!("Laser Live: DISARMED ({mode})"),
        TrayLook::Armed => format!("Laser Live: ARMED ({mode})"),
        TrayLook::LaserOn => format!("Laser Live: LASER ON ({mode})"),
        TrayLook::NoAnswer => "Laser Live: engine not answering".to_string(),
    }
}

/// RGBA for a 32x32 round tray icon.
pub fn tray_rgba(look: TrayLook) -> Vec<u8> {
    let (r, g, b) = match look {
        TrayLook::Disarmed => (0x6b, 0x72, 0x80),
        TrayLook::Armed => (0xf5, 0xc2, 0x18),
        TrayLook::LaserOn => (0xe0, 0x1e, 0x37),
        TrayLook::NoAnswer => (0xb0, 0x3a, 0xd0),
    };
    let n = 32i32;
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            let dx = x * 2 + 1 - n;
            let dy = y * 2 + 1 - n;
            let inside = dx * dx + dy * dy <= (n - 2) * (n - 2);
            out.extend_from_slice(&[r, g, b, if inside { 255 } else { 0 }]);
        }
    }
    out
}

/// How the supervisor's exit code reads to the operator. `None` = nothing to say.
pub fn exit_message(code: Option<i32>) -> Option<(&'static str, String)> {
    match code {
        Some(0) => None,
        Some(70) => Some((
            "Laser Live: engine stopped on a fault",
            "The engine stopped unexpectedly or had to be killed. The supervisor \
             verified the cube is off (or this was a simulator session). Nothing \
             restarts automatically. Check the log, then start Laser Live again; \
             it comes up DISARMED."
                .to_string(),
        )),
        Some(99) => Some((
            "PRESS E-STOP NOW",
            "PRESS E-STOP NOW: THE LASERCUBE MAY STILL BE LIT.\n\n\
             The engine stopped and the supervisor could not verify that the \
             cube's output is off. Press the red E-stop and turn the keys OFF, \
             then investigate. Nothing restarts automatically. (exit code 99)"
                .to_string(),
        )),
        Some(c) => Some((
            "Laser Live: engine exited",
            format!(
                "The engine exited with code {c}. Nothing restarts automatically. Check the log."
            ),
        )),
        None => Some((
            "Laser Live: engine still stopping",
            "The supervisor did not report an exit in time. It keeps running its \
             shutdown (blackout) on its own. If the cube may be lit, press the E-stop."
                .to_string(),
        )),
    }
}

/// What the page may ask of the shell over IPC: move a panel, nothing else.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAsk {
    Pop(&'static str),
    Dock(&'static str),
}

/// A panel that can have its own window: id, window title, and first size.
/// The same list as PANELS in src/ui/panels.js. The output bar is not a panel.
pub type Panel = (&'static str, &'static str, (f64, f64));
pub const PANELS: [Panel; 12] = [
    ("preview", "Preview", (720.0, 760.0)),
    ("timeline", "Timeline", (1200.0, 460.0)),
    ("cues", "Cues", (460.0, 620.0)),
    ("clips", "Clips", (460.0, 760.0)),
    ("effects", "Effects", (460.0, 760.0)),
    ("master", "Master", (460.0, 260.0)),
    ("level", "Level", (420.0, 220.0)),
    ("geometry", "Geometry", (420.0, 460.0)),
    ("zones", "Zones", (460.0, 420.0)),
    ("color", "Color", (420.0, 420.0)),
    ("inputs", "Inputs", (620.0, 260.0)),
    ("log", "Session log", (460.0, 520.0)),
];

/// Exact messages only; anything else is ignored.
pub fn panel_ask(msg: &str) -> Option<PanelAsk> {
    let (verb, id) = msg.split_once(':')?;
    let id = PANELS.iter().find(|p| p.0 == id)?.0;
    match verb {
        "pop" => Some(PanelAsk::Pop(id)),
        "dock" => Some(PanelAsk::Dock(id)),
        _ => None,
    }
}

/// Only the console's own origin may load in any of our webviews. That
/// includes the `/report` recovery page, which an operator opens when the
/// console itself fails to load.
pub fn allowed_url(origin: &str, url: &str) -> bool {
    url == origin
        || url.starts_with(&format!("{origin}/"))
        || url.starts_with("about:")
        || url.starts_with("data:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_stays_on_the_console_origin() {
        let o = "http://127.0.0.1:8765";
        assert!(allowed_url(o, o));
        assert!(allowed_url(o, "http://127.0.0.1:8765/"));
        assert!(allowed_url(o, "http://127.0.0.1:8765/report"));
        assert!(allowed_url(o, "about:blank"));
        assert!(!allowed_url(o, "http://127.0.0.1:87650/report"));
        assert!(!allowed_url(o, "https://example.com/report"));
        assert!(!allowed_url(o, "http://127.0.0.1:8766/"));
    }

    fn st(output: Output) -> EngineState {
        EngineState {
            output,
            allow_usb: false,
        }
    }

    #[test]
    fn parses_engine_state() {
        let s = parse_state(r#"{"output_state":"laser_on","allow_usb":true,"x":1}"#).unwrap();
        assert_eq!(
            s,
            EngineState {
                output: Output::LaserOn,
                allow_usb: true
            }
        );
        assert_eq!(
            parse_state(r#"{"output_state":"weird","allow_usb":false}"#)
                .unwrap()
                .output,
            Output::Unknown
        );
        assert!(parse_state("not json").is_none());
        assert!(parse_state(r#"{"output_state":"disarmed"}"#).is_none());
    }

    #[test]
    fn mode_changes_require_exact_disarmed_state() {
        for usb in [true, false] {
            for output in [Output::Disarmed, Output::LaserOn, Output::Armed, Output::Unknown] {
                let state = EngineState { output, allow_usb: usb };
                assert_eq!(ready_for_mode(&state, usb), output == Output::Disarmed);
                assert!(!ready_for_mode(&state, !usb));
            }
        }
    }

    #[test]
    fn only_a_disarmed_simulator_is_ready() {
        assert!(is_ready(&st(Output::Disarmed)));
        assert!(!is_ready(&st(Output::Armed)));
        assert!(!is_ready(&EngineState {
            output: Output::Disarmed,
            allow_usb: true
        }));
    }

    #[test]
    fn hide_blacks_out_unless_known_disarmed() {
        assert_eq!(
            hide_action(Some(&st(Output::Disarmed))),
            HideAction::HideNow
        );
        assert_eq!(
            hide_action(Some(&st(Output::Armed))),
            HideAction::BlackoutThenHide
        );
        assert_eq!(
            hide_action(Some(&st(Output::LaserOn))),
            HideAction::BlackoutThenHide
        );
        assert_eq!(
            hide_action(Some(&st(Output::Unknown))),
            HideAction::BlackoutThenHide
        );
        assert_eq!(hide_action(None), HideAction::BlackoutThenHide);
    }

    #[test]
    fn a_failed_poll_is_a_visible_fault_not_disarmed() {
        assert_eq!(tray_look(None), TrayLook::NoAnswer);
        assert_eq!(tray_look(Some(&st(Output::Unknown))), TrayLook::NoAnswer);
        assert_eq!(tray_look(Some(&st(Output::LaserOn))), TrayLook::LaserOn);
        assert!(tray_text(TrayLook::NoAnswer, false).contains("not answering"));
    }

    #[test]
    fn icons_are_32x32_rgba_and_differ_by_state() {
        let a = tray_rgba(TrayLook::Disarmed);
        assert_eq!(a.len(), 32 * 32 * 4);
        assert_ne!(a, tray_rgba(TrayLook::LaserOn));
    }

    #[test]
    fn exit_99_is_the_estop_banner() {
        assert!(exit_message(Some(0)).is_none());
        let (title, body) = exit_message(Some(99)).unwrap();
        assert!(title.contains("E-STOP") && body.contains("PRESS E-STOP"));
        assert!(exit_message(Some(70))
            .unwrap()
            .1
            .contains("Nothing restarts"));
        assert!(exit_message(None).is_some());
    }

    #[test]
    fn the_page_can_only_ask_to_move_a_known_panel() {
        let page = include_str!("../../src/ui/panels.js");
        for (id, name, (w, h)) in PANELS {
            assert_eq!(panel_ask(&format!("pop:{id}")), Some(PanelAsk::Pop(id)));
            assert_eq!(panel_ask(&format!("dock:{id}")), Some(PanelAsk::Dock(id)));
            // The page lists the same panels, with the same names and sizes.
            let line = page.lines().find(|l| l.trim_start().starts_with(&format!("{id}: ['{name}'")));
            assert!(line.is_some_and(|l| l.contains(&format!("[{w}, {h}]"))), "{id}");
        }
        for bad in ["", "pop:", "pop:dock", "arm", "pop:cues;arm", "POP:cues", "arm:cues", "pop:cues:", "pop:side"] {
            assert_eq!(panel_ask(bad), None, "{bad}");
        }
    }
}
