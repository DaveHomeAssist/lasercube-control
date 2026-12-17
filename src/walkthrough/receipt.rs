//! Run safety receipt (T92): `receipt.json` + `receipt.md` in a walkthrough's
//! evidence folder, written at the end of every run (dry runs too). Built from
//! `timeline.txt` and `result.json`, like `report.md`, so it can be rebuilt.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;

pub const FORMAT: &str = "lasercube-safety-receipt";
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Check {
    /// Prompt number (`ASK #n` / `GATE #n`).
    pub n: usize,
    pub kind: String,
    pub stage: String,
    pub question: String,
    /// `Yes`, `No`, `OK`, a timeout note, or empty when the run ended first.
    pub answer: String,
    pub asked_utc: String,
    pub answered_utc: String,
    pub answered_after_s: f64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Stamped {
    pub utc: String,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Receipt {
    pub format: String,
    pub version: u32,
    pub walkthrough: String,
    pub title: String,
    pub operator: String,
    pub live: bool,
    pub hardware: bool,
    pub result: String,
    pub reason: String,
    pub start_utc: String,
    pub end_utc: String,
    pub checks: Vec<Check>,
    /// `/api/live` readings the runner logged (camera verdicts, relatch probes).
    pub live_verdicts: Vec<Stamped>,
    pub blackouts: Vec<Stamped>,
    /// PAUSED when the receipt was written (local STATUS.md / PAUSED file).
    /// State only: the free-text reason is never copied, since it can hold
    /// personal details that must not land in `docs/verification`.
    pub paused: bool,
    /// Which sources said PAUSED (file names only, e.g. `local STATUS.md`).
    pub paused_sources: Vec<String>,
    /// From `PAUSE.json` (T97) when it says paused: when and by whom.
    #[serde(default)]
    pub paused_set_at: Option<String>,
    #[serde(default)]
    pub paused_set_by: Option<String>,
}

fn split(line: &str) -> Option<(&str, f64, &str)> {
    let clock = line.get(..20)?;
    if !clock.ends_with('Z') {
        return None;
    }
    let rest = line[20..].trim_start();
    let (secs, msg) = rest.split_once("s  ")?;
    Some((clock, secs.trim().parse().ok()?, msg))
}

/// Pause state for a receipt: source names and, from `PAUSE.json`, who and
/// when. Never the free-text reason.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PauseInfo {
    pub sources: Vec<String>,
    pub set_at: Option<String>,
    pub set_by: Option<String>,
}

/// Builds the receipt from an evidence folder. The pause state is passed in
/// so the caller decides where to look.
pub fn build(dir: &Path, pause: PauseInfo) -> Result<Receipt, String> {
    let tl = std::fs::read_to_string(dir.join("timeline.txt")).map_err(|e| format!("{}: {e}", dir.join("timeline.txt").display()))?;
    let result: Value = std::fs::read_to_string(dir.join("result.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let mut r = Receipt {
        format: FORMAT.into(),
        version: VERSION,
        walkthrough: result["walkthrough"].as_str().unwrap_or("").into(),
        live: result["live"].as_bool().unwrap_or(false),
        hardware: result["hardware"].as_bool().unwrap_or(false),
        result: result["result"].as_str().unwrap_or("no result").into(),
        reason: result["reason"].as_str().unwrap_or("").into(),
        end_utc: result["finished_utc"].as_str().unwrap_or("").into(),
        paused: !pause.sources.is_empty(),
        paused_sources: pause.sources,
        paused_set_at: pause.set_at,
        paused_set_by: pause.set_by,
        ..Default::default()
    };
    let mut stage = String::new();
    let mut open: Option<(Check, f64)> = None;
    for line in tl.lines() {
        let Some((clock, secs, msg)) = split(line) else { continue };
        if r.start_utc.is_empty() {
            r.start_utc = clock.to_string();
        }
        if r.end_utc.is_empty() || result.is_null() {
            r.end_utc = clock.to_string();
        }
        if let Some(h) = msg.strip_prefix("=== ") {
            let head = h.split(" | ").next().unwrap_or(h);
            match head.rsplit_once(" for ") {
                Some((t, op)) => {
                    r.title = t.to_string();
                    r.operator = op.to_string();
                }
                None => r.title = head.to_string(),
            }
        } else if let Some(n) = msg.strip_prefix("--- stage: ").and_then(|m| m.strip_suffix(" ---")) {
            stage = n.to_string();
        } else if msg.starts_with("ASK #") || msg.starts_with("GATE #") {
            if let Some((c, _)) = open.take() {
                r.checks.push(c);
            }
            let kind = if msg.starts_with("ASK") { "ask" } else { "gate" };
            let n = msg[kind.len() + 2..].split(|c: char| !c.is_ascii_digit()).next().and_then(|d| d.parse().ok()).unwrap_or(0);
            let question = msg.split_once(": ").map(|(_, q)| q).unwrap_or(msg).to_string();
            open = Some((
                Check { n, kind: kind.into(), stage: stage.clone(), question, asked_utc: clock.into(), ..Default::default() },
                secs,
            ));
        } else if let Some(a) = msg.strip_prefix("  -> ") {
            if let Some((mut c, at)) = open.take() {
                c.answer = a.trim().to_string();
                c.answered_utc = clock.into();
                c.answered_after_s = ((secs - at) * 10.0).round() / 10.0;
                r.checks.push(c);
            }
        } else if msg.starts_with("BLACKOUT (") {
            r.blackouts.push(Stamped { utc: clock.into(), text: msg.to_string() });
        } else if msg.starts_with("ok: cam")
            || msg.starts_with("camera check")
            || msg.starts_with("record live:")
            || msg.starts_with("RELATCH ")
            || msg.starts_with("UNEXPECTED")
        {
            r.live_verdicts.push(Stamped { utc: clock.into(), text: msg.to_string() });
        }
    }
    if let Some((c, _)) = open.take() {
        r.checks.push(c);
    }
    Ok(r)
}

pub fn markdown(r: &Receipt) -> String {
    let cell = |s: &str| s.replace('|', "/").replace('\n', " ");
    let mut o = String::new();
    o.push_str(&format!("# Safety receipt: {}\n\n", cell(&r.title)));
    o.push_str("| Field | Value |\n|---|---|\n");
    let verdict = match r.result.as_str() {
        "passed" => "🟢 PASSED",
        "stopped" => "🔴 STOPPED",
        _ => "⚪ NO RESULT",
    };
    o.push_str(&format!("| Result | {verdict} |\n| Reason | {} |\n", cell(&r.reason)));
    o.push_str(&format!("| Walkthrough | `{}` |\n| Operator | {} |\n", r.walkthrough, cell(&r.operator)));
    o.push_str(&format!(
        "| Mode | {} · {} |\n",
        if r.live { "LIVE" } else { "DRY RUN (keys OFF, no light)" },
        if r.hardware { "hardware" } else { "simulator" }
    ));
    o.push_str(&format!("| Start (UTC) | {} |\n| End (UTC) | {} |\n", r.start_utc, r.end_utc));
    o.push_str(&format!(
        "| PAUSED | {} |\n\n",
        if r.paused {
            let who = match (&r.paused_set_by, &r.paused_set_at) {
                (Some(b), Some(a)) => format!("; set by {} at {}", cell(b), cell(a)),
                _ => String::new(),
            };
            format!("🔴 yes ({}{who})", cell(&r.paused_sources.join(", ")))
        } else {
            "🟢 no".to_string()
        }
    ));
    o.push_str("## Checks\n\n| # | Stage | Question | Answer | Asked (UTC) | Took | Status |\n|---|---|---|---|---|---|---|\n");
    for c in &r.checks {
        let q: String = c.question.chars().take(90).collect();
        let status = match c.answer.as_str() {
            "Yes" | "OK" => "🟢",
            "" => "⚪",
            a if a.starts_with("No") => "🔴",
            _ => "🟠",
        };
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {:.1} s | {status} |\n",
            c.n,
            cell(&c.stage),
            cell(&q),
            cell(&c.answer),
            c.asked_utc.get(11..19).unwrap_or(&c.asked_utc),
            c.answered_after_s
        ));
    }
    o.push_str("\n## Blackouts\n\n");
    if r.blackouts.is_empty() {
        o.push_str("None.\n");
    } else {
        o.push_str("| Time (UTC) | Blackout |\n|---|---|\n");
        for b in &r.blackouts {
            o.push_str(&format!("| {} | {} |\n", b.utc, cell(&b.text)));
        }
    }
    o.push_str("\n## Live verdicts\n\n");
    if r.live_verdicts.is_empty() {
        o.push_str("None logged (no camera feed in this run).\n");
    } else {
        o.push_str("| Time (UTC) | Reading |\n|---|---|\n");
        for v in &r.live_verdicts {
            o.push_str(&format!("| {} | {} |\n", v.utc, cell(&v.text)));
        }
    }
    o
}

/// Write `receipt.json` and `receipt.md` into `dir`.
pub fn write(dir: &Path, pause: PauseInfo) -> Result<Receipt, String> {
    let r = build(dir, pause)?;
    let json = serde_json::to_vec_pretty(&r).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("receipt.json"), json).map_err(|e| e.to_string())?;
    std::fs::write(dir.join("receipt.md"), markdown(&r)).map_err(|e| e.to_string())?;
    Ok(r)
}

/// Local pause state above `start` (no network): source names, plus who and
/// when from `PAUSE.json`. Never the reason text.
pub fn local_pause_info(start: &Path) -> PauseInfo {
    let Some(root) = super::pause::find_root(start) else { return PauseInfo::default() };
    let mut info = PauseInfo::default();
    for src in crate::pause::sources_in(&root) {
        if let crate::pause::PauseSource::State { set_at, set_by } = &src {
            info.set_at = Some(set_at.clone());
            info.set_by = Some(set_by.clone());
        }
        info.sources.push(format!("local {}", src.name()));
    }
    info
}

#[cfg(test)]
mod tests {
    use super::*;

    const TL: &str = "\
2026-12-17 16:10:59Z      0.0s  === LaserCube first light (venue) (venue-first-light) for Operator | DRY RUN | SIMULATOR
2026-12-17 16:10:59Z      0.0s  --- stage: GET READY ---
2026-12-17 16:10:59Z      0.0s  ASK #1 [riser_wobble] keys=OFF estop=PRESSED IN light_expected=NO: Are BOTH keys OFF?
2026-12-17 16:10:59Z      0.0s    (no answer timeout: the software is DISARMED, no light possible)
2026-12-17 16:11:00Z      1.4s    -> Yes
2026-12-17 16:11:01Z      2.0s  --- stage: STOP TESTS ---
2026-12-17 16:11:01Z      2.0s  ASK #2 [bass_cannon] keys=OFF light_expected=NO: Did the light go OUT?
2026-12-17 16:11:02Z      3.0s    -> No
2026-12-17 16:11:02Z      3.0s  BLACKOUT (Stopped: E-stop did not cut the light) -> OK; state=\"disarmed\"
2026-12-17 16:11:02Z      3.1s  ok: cam DARK 0.3 s after blackout
";

    fn folder(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lc-receipt-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("timeline.txt"), TL).unwrap();
        std::fs::write(
            d.join("result.json"),
            r#"{"walkthrough":"venue-first-light","result":"stopped","reason":"Stopped: E-stop did not cut the light","live":false,"hardware":false,"finished_utc":"2026-12-17 16:11:03Z"}"#,
        )
        .unwrap();
        d
    }

    #[test]
    fn receipt_holds_every_check_blackout_and_verdict_and_round_trips() {
        let d = folder("rt");
        let r = write(&d, PauseInfo { sources: vec!["local STATUS.md".into()], ..Default::default() }).unwrap();
        assert!(r.paused);
        assert_eq!(r.paused_sources, vec!["local STATUS.md".to_string()]);
        assert_eq!(r.title, "LaserCube first light (venue) (venue-first-light)");
        assert_eq!(r.operator, "Operator");
        assert_eq!(r.result, "stopped");
        assert_eq!(r.start_utc, "2026-12-17 16:10:59Z");
        assert_eq!(r.end_utc, "2026-12-17 16:11:03Z");
        assert_eq!(r.checks.len(), 2);
        assert_eq!((r.checks[0].n, r.checks[0].answer.as_str(), r.checks[0].stage.as_str()), (1, "Yes", "GET READY"));
        assert_eq!(r.checks[0].question, "Are BOTH keys OFF?");
        assert_eq!(r.checks[0].answered_after_s, 1.4);
        assert_eq!((r.checks[1].answer.as_str(), r.checks[1].stage.as_str()), ("No", "STOP TESTS"));
        assert_eq!(r.blackouts.len(), 1);
        assert_eq!(r.live_verdicts.len(), 1);
        // JSON round-trips through serde exactly.
        let back: Receipt = serde_json::from_slice(&std::fs::read(d.join("receipt.json")).unwrap()).unwrap();
        assert_eq!(back, r);
        assert_eq!(back.format, FORMAT);
        let md = std::fs::read_to_string(d.join("receipt.md")).unwrap();
        assert!(md.contains("🔴 STOPPED") && md.contains("| PAUSED | 🔴 yes (local STATUS.md) |") && md.contains("| 2 | STOP TESTS | Did the light go OUT? | No |"), "{md}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn receipt_records_pause_state_but_never_the_reason_text() {
        let root = std::env::temp_dir().join(format!("lc-receipt-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("STATUS.md"), "PAUSED: private reason SECRET-XYZ\n\n# STATUS.md\n").unwrap();
        let info = local_pause_info(&root);
        assert!(!info.sources.is_empty(), "PAUSED found");
        assert!(info.sources.iter().all(|s| !s.contains("SECRET-XYZ")), "{info:?}");
        let d = folder("nopriv");
        write(&d, info).unwrap();
        let json = std::fs::read_to_string(d.join("receipt.json")).unwrap();
        let md = std::fs::read_to_string(d.join("receipt.md")).unwrap();
        assert!(json.contains("\"paused\": true"), "{json}");
        assert!(!json.contains("SECRET-XYZ") && !md.contains("SECRET-XYZ"), "reason text leaked");
        // Clear: no sources, paused false.
        std::fs::write(root.join("STATUS.md"), "# STATUS.md\n").unwrap();
        assert!(local_pause_info(&root).sources.is_empty());
        // Structured PAUSE.json: who and when land in the receipt.
        crate::pause::write_state(&root, &crate::pause::PauseState { paused: true, set_at: "2026-12-17 16:20:00Z".into(), set_by: "DAVE".into() }).unwrap();
        let info = local_pause_info(&root);
        assert_eq!(info.set_by.as_deref(), Some("DAVE"));
        let r = write(&d, info).unwrap();
        assert!(r.paused && r.paused_set_at.as_deref() == Some("2026-12-17 16:20:00Z"));
        let md = std::fs::read_to_string(d.join("receipt.md")).unwrap();
        assert!(md.contains("| PAUSED | 🔴 yes (local PAUSE.json; set by DAVE at 2026-12-17 16:20:00Z) |"), "{md}");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&d);
    }
}