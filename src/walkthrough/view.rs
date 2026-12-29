//! The fixed status header on every prompt, as data and as plain text.
//!
//! Every prompt opens with: LIVE or DRY RUN in plain words, exactly what the
//! keys / E-stop / USB cable must be right now (and what this step changes
//! them to), and the cube state read from `/api/state` at that moment with
//! whether light is expected. A richer window can render the same struct.

use super::spec::{Cable, Estop, Keys, Physical, PhysicalChange};
use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct PromptView {
    pub title: String,
    /// `LIVE` or `DRY RUN`.
    pub mode: &'static str,
    pub banner: String,
    pub stage: String,
    pub popup_no: usize,
    pub popup_total: usize,
    pub minutes_left: u32,
    /// Estimated seconds left when this prompt was built; the window counts
    /// it down live as REMAIN (T91).
    pub secs_left: u32,
    pub keys: &'static str,
    pub estop: &'static str,
    pub usb_cable: &'static str,
    /// What this step asks the operator to change, if anything.
    pub change: Option<String>,
    /// `CONNECTED`, `NOT CONNECTED`, `SIMULATOR (NO USB)` or `NO RESPONSE`.
    pub cube_usb: String,
    /// `DISARMED`, `ARMED`, `LASER ON` or `UNKNOWN`.
    pub software: String,
    pub brightness_pct: Option<u32>,
    pub light_expected: bool,
    /// Window border colour key: `safe` (steel), `armed` (amber), `live` (red; LIVE run with LASER ON only).
    pub rim: &'static str,
    pub text: String,
    pub ok_only: bool,
    pub cue: String,
    /// Header + text + answer hint, ready for a MessageBox or a terminal.
    pub body: String,
    /// Label of a third answer, offered only by `find_light` prompts.
    pub third: Option<String>,
}

/// The third answer `find_light` prompts offer.
pub const UNSEEN_LABEL: &str = "I DON'T SEE ANYTHING";

impl PromptView {
    /// Offer the "I don't see anything" answer and say so in the plain-text body.
    pub fn with_unseen(mut self) -> Self {
        self.body = self.body.replace(
            "YES = done / yes.     NO = STOP (instant blackout).",
            "YES = I see laser light.\nI DON'T SEE ANYTHING = nothing yet (the next try is brighter).\nNO = STOP (instant blackout).",
        );
        self.third = Some(UNSEEN_LABEL.to_string());
        self
    }
}

pub fn keys_label(k: Keys) -> &'static str {
    match k {
        Keys::Off => "OFF",
        Keys::On => "ON",
    }
}

pub fn estop_label(e: Estop) -> &'static str {
    match e {
        Estop::Pressed => "PRESSED IN",
        Estop::Released => "RELEASED, HAND ON IT",
    }
}

pub fn cable_label(c: Cable) -> &'static str {
    match c {
        Cable::Plugged => "PLUGGED IN",
        Cable::Unplugged => "UNPLUGGED",
    }
}

fn change_text(now: Physical, change: &PhysicalChange) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(k) = change.keys.filter(|k| *k != now.keys) {
        parts.push(format!("KEYS {}", keys_label(k)));
    }
    if let Some(e) = change.estop.filter(|e| *e != now.estop) {
        parts.push(format!("E-STOP {}", estop_label(e)));
    }
    if let Some(c) = change.usb.filter(|c| *c != now.usb) {
        parts.push(format!("USB CABLE {}", cable_label(c)));
    }
    (!parts.is_empty()).then(|| parts.join(" / "))
}

pub struct ViewInput<'a> {
    pub title: &'a str,
    pub live: bool,
    pub hardware: bool,
    pub stage: &'a str,
    pub popup_no: usize,
    pub popup_total: usize,
    pub secs_left: f64,
    /// The operator's physical state while this prompt is on screen.
    pub physical: Physical,
    pub change: Option<&'a PhysicalChange>,
    /// `/api/state` read just before the prompt, or `None` when the server is not up / did not answer.
    pub state: Option<&'a Value>,
    pub server_up: bool,
    pub text: &'a str,
    pub ok_only: bool,
    pub cue: &'a str,
}

pub fn build(i: &ViewInput) -> PromptView {
    let output = i.state.and_then(|s| s.get("output_state")).and_then(Value::as_str);
    let connected = i.state.and_then(|s| s.pointer("/usb/connected")).and_then(Value::as_bool);
    let cap = i.state.and_then(|s| s.pointer("/safety/brightness_cap")).and_then(Value::as_f64);
    let software = match (i.server_up, output) {
        (false, _) => "NOT RUNNING".to_string(),
        (true, Some("disarmed")) => "DISARMED".into(),
        (true, Some("armed")) => "ARMED (output blanked)".into(),
        (true, Some("laser_on")) => "LASER ON".into(),
        (true, _) => "UNKNOWN (no response)".into(),
    };
    let cube_usb = match (i.server_up, i.hardware, connected) {
        (false, true, _) => "NOT OPENED YET".to_string(),
        (false, false, _) | (true, false, _) => "SIMULATOR (NO USB)".into(),
        (true, true, Some(true)) => "CONNECTED".into(),
        (true, true, Some(false)) => "NOT CONNECTED".into(),
        (true, true, None) => "NO RESPONSE".into(),
    };
    // With the unit ready to fire and no server of ours running, another program may
    // light it (the remote bench tests do), so the header must not promise the dark.
    let light_expected = i.live
        && i.hardware
        && i.physical.can_emit()
        && i.physical.usb == Cable::Plugged
        && (!i.server_up || connected == Some(true) && output == Some("laser_on"));

    let (mode, banner) = if i.live {
        ("LIVE", "LIVE TEST - REAL LASER LIGHT POSSIBLE".to_string())
    } else {
        ("DRY RUN", "DRY RUN - KEYS STAY OFF - NO LASER LIGHT".to_string())
    };
    let rim = match output {
        Some("laser_on") if i.live => "live",
        Some("laser_on") | Some("armed") if i.server_up => "armed",
        _ => "safe",
    };
    let change = i.change.and_then(|c| change_text(i.physical, c));
    let minutes_left = (i.secs_left / 60.0).ceil().max(0.0) as u32;
    let brightness_pct = cap.map(|c| (c * 100.0).round() as u32);

    let rule = "-".repeat(46);
    let mut body = String::new();
    body.push_str(&format!("*** {banner} ***\n"));
    body.push_str(&format!(
        "KEYS: {}   |   E-STOP: {}   |   USB CABLE: {}\n",
        keys_label(i.physical.keys),
        estop_label(i.physical.estop),
        cable_label(i.physical.usb)
    ));
    if let Some(c) = &change {
        body.push_str(&format!("THIS STEP CHANGES IT TO: {c}\n"));
    }
    let bright = match (brightness_pct, output) {
        (Some(p), Some("laser_on")) => format!(" at {p}%"),
        _ => String::new(),
    };
    body.push_str(&format!(
        "CUBE: USB {cube_usb}   |   SOFTWARE: {software}{bright}\n"
    ));
    body.push_str(&format!(
        "LIGHT EXPECTED RIGHT NOW: {}\n",
        if light_expected { "YES - hand on the E-stop" } else { "NO" }
    ));
    body.push_str(&format!(
        "{}Pop-up {} of {}   |   about {} min left\n",
        if i.stage.is_empty() { String::new() } else { format!("{}   |   ", i.stage) },
        i.popup_no,
        i.popup_total,
        minutes_left
    ));
    body.push_str(&rule);
    body.push_str("\n\n");
    body.push_str(i.text);
    if !i.ok_only {
        body.push_str("\n\nYES = done / yes.     NO = STOP (instant blackout).");
    }

    PromptView {
        title: format!("{} [{}] - pop-up {} of {}", i.title, mode, i.popup_no, i.popup_total),
        mode,
        banner,
        stage: i.stage.to_string(),
        popup_no: i.popup_no,
        popup_total: i.popup_total,
        minutes_left,
        secs_left: i.secs_left.max(0.0).round() as u32,
        keys: keys_label(i.physical.keys),
        estop: estop_label(i.physical.estop),
        usb_cable: cable_label(i.physical.usb),
        change,
        cube_usb,
        software,
        brightness_pct,
        light_expected,
        rim,
        text: i.text.to_string(),
        ok_only: i.ok_only,
        cue: i.cue.to_string(),
        body,
        third: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn input<'a>(live: bool, physical: Physical, state: Option<&'a Value>) -> ViewInput<'a> {
        ViewInput {
            title: "First light",
            live,
            hardware: true,
            stage: "KILL SWITCHES",
            popup_no: 3,
            popup_total: 30,
            secs_left: 125.0,
            physical,
            change: None,
            state,
            server_up: true,
            text: "Do the thing",
            ok_only: false,
            cue: "pass_chime",
        }
    }

    const ON: Physical = Physical { keys: Keys::On, estop: Estop::Released, usb: Cable::Plugged };

    #[test]
    fn live_laser_on_with_keys_on_expects_light() {
        let s = json!({"output_state":"laser_on","usb":{"connected":true},"safety":{"brightness_cap":0.1}});
        let v = build(&input(true, ON, Some(&s)));
        assert!(v.light_expected);
        assert_eq!(v.rim, "live");
        assert!(v.body.starts_with("*** LIVE TEST - REAL LASER LIGHT POSSIBLE ***"));
        assert!(v.body.contains("KEYS: ON   |   E-STOP: RELEASED, HAND ON IT"));
        assert!(v.body.contains("SOFTWARE: LASER ON at 10%"));
        assert!(v.body.contains("LIGHT EXPECTED RIGHT NOW: YES"));
        assert!(v.body.contains("Pop-up 3 of 30   |   about 3 min left"));
    }

    #[test]
    fn dry_run_never_expects_light() {
        let s = json!({"output_state":"laser_on","usb":{"connected":true},"safety":{"brightness_cap":0.1}});
        let v = build(&input(false, Physical::SAFE, Some(&s)));
        assert!(!v.light_expected);
        assert_eq!(v.rim, "armed"); // red is reserved for a LIVE beam
        assert!(v.body.starts_with("*** DRY RUN - KEYS STAY OFF - NO LASER LIGHT ***"));
        assert!(v.body.contains("KEYS: OFF   |   E-STOP: PRESSED IN"));
        assert!(v.body.contains("LIGHT EXPECTED RIGHT NOW: NO"));
    }

    #[test]
    fn light_is_expected_when_the_unit_is_ready_and_our_server_is_stopped() {
        let stopped = ViewInput { server_up: false, ..input(true, ON, None) };
        assert!(build(&stopped).body.contains("LIGHT EXPECTED RIGHT NOW: YES"));
        assert!(!build(&ViewInput { server_up: false, ..input(true, Physical::SAFE, None) }).light_expected);
        assert!(!build(&ViewInput { server_up: false, ..input(false, Physical::SAFE, None) }).light_expected);
    }

    #[test]
    fn light_not_expected_when_disarmed_unplugged_or_estop_pressed() {
        let on = json!({"output_state":"laser_on","usb":{"connected":true},"safety":{"brightness_cap":0.1}});
        let off = json!({"output_state":"disarmed","usb":{"connected":true},"safety":{"brightness_cap":0.1}});
        assert!(!build(&input(true, ON, Some(&off))).light_expected);
        let pressed = Physical { estop: Estop::Pressed, ..ON };
        assert!(!build(&input(true, pressed, Some(&on))).light_expected);
        let unplugged = Physical { usb: Cable::Unplugged, ..ON };
        assert!(!build(&input(true, unplugged, Some(&on))).light_expected);
        assert_eq!(build(&input(true, ON, None)).software, "UNKNOWN (no response)");
    }

    #[test]
    fn step_changes_are_spelled_out() {
        let s = json!({"output_state":"disarmed","usb":{"connected":true},"safety":{"brightness_cap":0.1}});
        let ch = PhysicalChange { keys: Some(Keys::On), estop: Some(Estop::Released), usb: None };
        let mut i = input(true, Physical::SAFE, Some(&s));
        i.change = Some(&ch);
        let v = build(&i);
        assert!(v.body.contains("THIS STEP CHANGES IT TO: KEYS ON / E-STOP RELEASED, HAND ON IT"));
    }
}
