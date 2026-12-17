//! `report.md` for a walkthrough's evidence folder, built from `timeline.txt`,
//! `result.json` and `relatch.txt`. Written at the end of every run (dry runs too)
//! and rebuilt any time with `walkthrough report <evidence dir>`.

use serde_json::Value;
use std::path::Path;

#[derive(Default)]
struct Stage {
    name: String,
    start: String,
    popups: usize,
    cam_ok: usize,
    cam_skipped: usize,
    unexpected: Vec<String>,
    relatch: Vec<String>,
    laser_on: usize,
    blackouts: usize,
}

/// One timeline line: (UTC clock, seconds since start, message). Answer lines keep their indent.
fn split(line: &str) -> Option<(&str, f64, &str)> {
    let clock = line.get(..20)?;
    if !clock.ends_with('Z') {
        return None;
    }
    let rest = line[20..].trim_start();
    let (secs, msg) = rest.split_once("s  ")?;
    Some((clock, secs.trim().parse().ok()?, msg))
}

pub fn build(dir: &Path) -> Result<String, String> {
    let tl = std::fs::read_to_string(dir.join("timeline.txt")).map_err(|e| format!("{}: {e}", dir.join("timeline.txt").display()))?;
    let result: Value = std::fs::read_to_string(dir.join("result.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null);
    let relatch = std::fs::read_to_string(dir.join("relatch.txt")).unwrap_or_default();

    let mut title = String::from("Walkthrough");
    let mut first = String::new();
    let mut last_secs = 0.0;
    let mut end = String::new();
    let mut stages: Vec<Stage> = vec![Stage { name: "(before the first stage)".into(), ..Default::default() }];
    for line in tl.lines() {
        let Some((clock, secs, msg)) = split(line) else { continue };
        if first.is_empty() {
            first = clock.to_string();
        }
        last_secs = secs;
        let st = stages.last_mut().expect("never empty");
        if let Some(h) = msg.strip_prefix("=== ") {
            title = h.split(" | ").next().unwrap_or(h).to_string();
        } else if let Some(n) = msg.strip_prefix("--- stage: ").and_then(|m| m.strip_suffix(" ---")) {
            stages.push(Stage { name: n.to_string(), start: clock[11..19].to_string(), ..Default::default() });
        } else if msg.starts_with("ASK #") || msg.starts_with("GATE #") {
            st.popups += 1;
        } else if msg.starts_with("ok: cam ") {
            st.cam_ok += 1;
        } else if msg.starts_with("camera check skipped") {
            st.cam_skipped += 1;
        } else if msg.starts_with("UNEXPECTED") {
            st.unexpected.push(msg.to_string());
        } else if let Some(r) = msg.strip_prefix("RELATCH ") {
            st.relatch.push(r.to_string());
            if r.starts_with("UNEXPECTED") {
                st.unexpected.push(format!("cube went dark on its own: {r}"));
            }
        } else if msg.starts_with("ok: LASER ON at") {
            st.laser_on += 1;
        } else if msg.starts_with("BLACKOUT (") {
            st.blackouts += 1;
        } else if let Some(e) = msg.strip_prefix("END: ") {
            end = e.to_string();
        }
    }
    if stages[0].popups + stages[0].cam_ok + stages[0].laser_on == 0 && stages.len() > 1 {
        stages.remove(0);
    }

    let passed = result["result"] == "passed";
    let live = result["live"].as_bool().unwrap_or(false);
    let hardware = result["hardware"].as_bool().unwrap_or(false);
    let mut o = String::new();
    o.push_str(&format!("# Walkthrough report: {title}\n\n"));
    o.push_str("| Field | Value |\n|---|---|\n");
    let verdict = match result["result"].as_str() {
        Some("passed") => "🟢 PASSED",
        Some(_) => "🔴 STOPPED",
        None => "⚪ NO RESULT (run did not finish: crash or still running)",
    };
    o.push_str(&format!("| Result | {verdict} |\n"));
    o.push_str(&format!("| Reason | {} |\n", if end.is_empty() { result["reason"].as_str().unwrap_or("-").to_string() } else { end.clone() }));
    o.push_str(&format!(
        "| Mode | {} · {} |\n",
        if live { "LIVE" } else { "DRY RUN (keys OFF, no light)" },
        if hardware { "hardware (--allow-usb)" } else { "simulator" }
    ));
    o.push_str(&format!("| Started (UTC) | {} |\n| Duration | {:.0} s |\n", if first.is_empty() { "-" } else { &first }, last_secs));
    o.push_str(&format!("| Pop-ups shown | {} |\n", stages.iter().map(|s| s.popups).sum::<usize>()));
    let cam_ok: usize = stages.iter().map(|s| s.cam_ok).sum();
    let cam_skip: usize = stages.iter().map(|s| s.cam_skipped).sum();
    o.push_str(&format!("| Camera checks | {cam_ok} passed · {cam_skip} skipped (no camera feed) |\n"));
    o.push_str(&format!("| Evidence folder | `{}` |\n\n", dir.display()));

    o.push_str("## Stages\n\n| Stage | Start (UTC) | Pop-ups | LASER ON | Blackouts | Cam passed | Cam skipped | Problems | Status |\n|---|---|---|---|---|---|---|---|---|\n");
    let reached = stages.len();
    for (k, s) in stages.iter().enumerate() {
        let status = if !s.unexpected.is_empty() {
            "🟠 needed attention"
        } else if !passed && k + 1 == reached {
            "🔴 stopped here"
        } else {
            "🟢"
        };
        o.push_str(&format!(
            "| {} | {} | {} | {} | {} | {} | {} | {} | {status} |\n",
            s.name,
            if s.start.is_empty() { "-" } else { &s.start },
            s.popups,
            s.laser_on,
            s.blackouts,
            s.cam_ok,
            s.cam_skipped,
            s.unexpected.len()
        ));
    }

    let probes: Vec<&String> = stages.iter().flat_map(|s| s.relatch.iter()).collect();
    if !probes.is_empty() || !relatch.trim().is_empty() {
        o.push_str("\n## Re-latch probes\n\n| Probe | Result |\n|---|---|\n");
        for p in &probes {
            let (what, res) = p.split_once(": ").unwrap_or((p.as_str(), ""));
            o.push_str(&format!("| {} | {} |\n", what.replace('|', "/"), res.replace('|', "/")));
        }
    }
    let problems: Vec<(&str, &String)> = stages.iter().flat_map(|s| s.unexpected.iter().map(move |u| (s.name.as_str(), u))).collect();
    if !problems.is_empty() {
        o.push_str("\n## Problems\n\n");
        for (stage, p) in problems {
            o.push_str(&format!("- **{stage}:** {p}\n"));
        }
    }
    if !live {
        o.push_str("\nDry run: the keys stayed OFF, so no light was possible. Camera checks without a camera feed are listed as skipped, not passed.\n");
    }
    o.push_str("\nBuilt from `timeline.txt`, `result.json` and `relatch.txt` in this folder.\n");
    Ok(o)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_counts_stages_cam_checks_and_problems() {
        let dir = std::env::temp_dir().join(format!("lc-report-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(
            dir.join("timeline.txt"),
            "2026-12-17 15:00:00Z      0.0s  === Mini (mini) for Nick | LIVE | HARDWARE ===\n\
             2026-12-17 15:00:01Z      1.0s  --- stage: FIRST LIGHT ---\n\
             2026-12-17 15:00:02Z      2.0s  ok: LASER ON at 10% (cue 1); state=\"laser_on\"\n\
             2026-12-17 15:00:04Z      4.0s  ok: cam LIGHT: first light [LIGHT (age 0.4 s)]\n\
             2026-12-17 15:00:05Z      5.0s  --- stage: SWEEP ---\n\
             2026-12-17 15:00:06Z      6.0s  RELATCH UNEXPECTED DARK at start of the sweep: cube latched off on its own [DARK]\n\
             2026-12-17 15:00:06Z      6.1s  BLACKOUT (dark at start of the sweep) -> OK\n\
             2026-12-17 15:00:06Z      6.2s  GATE #1 via nick-gate.ps1 [riser_wobble]: press GREEN\n\
             2026-12-17 15:00:20Z     20.0s    -> Done\n\
             2026-12-17 15:00:21Z     21.0s  camera check skipped (no camera feed): x\n\
             2026-12-17 15:00:22Z     22.0s  RELATCH software blackout + re-arm: did NOT re-latch (light after re-arm) [LIGHT]\n\
             2026-12-17 15:00:30Z     30.0s  END: Stopped: operator pressed BLACKOUT\n",
        )
        .unwrap();
        std::fs::write(dir.join("result.json"), r#"{"result":"stopped","live":true,"hardware":true}"#).unwrap();
        let r = build(&dir).unwrap();
        assert!(r.contains("# Walkthrough report: Mini (mini) for Nick"), "{r}");
        assert!(r.contains("🔴 STOPPED"), "{r}");
        assert!(r.contains("| FIRST LIGHT | 15:00:01 | 0 | 1 | 0 | 1 | 0 | 0 | 🟢 |"), "{r}");
        assert!(r.contains("| SWEEP | 15:00:05 | 1 | 0 | 1 | 0 | 1 | 1 | 🟠 needed attention |"), "{r}");
        assert!(r.contains("| software blackout + re-arm | did NOT re-latch"), "{r}");
        assert!(r.contains("- **SWEEP:** cube went dark on its own"), "{r}");
        assert!(r.contains("1 passed · 1 skipped"), "{r}");
        assert!(!r.contains("Dry run"), "{r}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_result_reads_as_not_finished() {
        let dir = std::env::temp_dir().join(format!("lc-report-nr-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("timeline.txt"), "2026-12-17 15:00:00Z      0.0s  === X ===\n").unwrap();
        assert!(build(&dir).unwrap().contains("NO RESULT"));
        assert!(build(&dir.join("nope")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
