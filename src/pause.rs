//! The project-wide PAUSED flag (shared with the walkthrough runner, T68).
//!
//! Source of truth (T97): `PAUSE.json` at the repo root / engine working
//! directory, `{"paused": true, "set_at": "...Z", "set_by": "DAVE"}`. It has
//! no reason field on purpose (`deny_unknown_fields`), so a personal reason
//! can't travel into logs, receipts or `docs/verification`. Set and clear it
//! with `lasercube-control pause set|clear --by NAME`.
//!
//! Legacy sources still pause, so nothing breaks: the first non-empty line of
//! `STATUS.md` starting with `PAUSED`, or a file named `PAUSED`. Any source
//! that says paused pauses (fail-safe), and an unreadable `PAUSE.json` counts
//! as paused. STATUS.md stays the human-readable view.
//!
//! The console reads it through `/api/live` (`paused`, set only when USB
//! output is enabled, so the simulator stays usable).

use serde::{Deserialize, Serialize};
use std::path::Path;

pub const PAUSE_FILE: &str = "PAUSE.json";

/// Machine-readable pause state. No reason field by design.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseState {
    pub paused: bool,
    /// UTC `YYYY-MM-DD HH:MM:SSZ` of the last set or clear.
    #[serde(default)]
    pub set_at: String,
    /// Who set or cleared it (a name or lane, e.g. `DAVE`).
    #[serde(default)]
    pub set_by: String,
}

/// One source that says the cube is paused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PauseSource {
    /// `PAUSE.json` with `paused: true`.
    State { set_at: String, set_by: String },
    /// `PAUSE.json` exists but can't be read or parsed: paused, fail-safe.
    StateUnreadable(String),
    /// Legacy: first line of STATUS.md (free text, kept for the human view).
    StatusLine(String),
    /// Legacy: a `PAUSED` file (its text, possibly empty).
    PausedFile(String),
}

impl PauseSource {
    /// Short source name, never the free text.
    pub fn name(&self) -> &'static str {
        match self {
            PauseSource::State { .. } | PauseSource::StateUnreadable(_) => "PAUSE.json",
            PauseSource::StatusLine(_) => "STATUS.md",
            PauseSource::PausedFile(_) => "PAUSED file",
        }
    }
}

/// Read `PAUSE.json` in `dir`: `Ok(None)` when absent.
pub fn read_state(dir: &Path) -> Result<Option<PauseState>, String> {
    let path = dir.join(PAUSE_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => serde_json::from_str(&text).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// Write `PAUSE.json` in `dir`.
pub fn write_state(dir: &Path, st: &PauseState) -> Result<(), String> {
    let path = dir.join(PAUSE_FILE);
    let mut body = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    body.push('\n');
    std::fs::write(&path, body).map_err(|e| format!("{}: {e}", path.display()))
}

/// Every source in `dir` that says paused, structured state first.
pub fn sources_in(dir: &Path) -> Vec<PauseSource> {
    let mut out = Vec::new();
    match read_state(dir) {
        Ok(Some(st)) if st.paused => out.push(PauseSource::State { set_at: st.set_at, set_by: st.set_by }),
        Ok(_) => {}
        Err(e) => out.push(PauseSource::StateUnreadable(e)),
    }
    if let Ok(status) = std::fs::read_to_string(dir.join("STATUS.md")) {
        if let Some(first) = status.lines().map(str::trim).find(|l| !l.is_empty()) {
            if first.starts_with("PAUSED") {
                out.push(PauseSource::StatusLine(first.to_string()));
            }
        }
    }
    let flag = dir.join("PAUSED");
    if flag.is_file() {
        out.push(PauseSource::PausedFile(std::fs::read_to_string(&flag).unwrap_or_default().trim().to_string()));
    }
    out
}

/// One line for a pause source. Structured state shows who and when; legacy
/// sources keep their text for the human view.
pub fn describe(src: &PauseSource) -> String {
    match src {
        PauseSource::State { set_at, set_by } => {
            let by = if set_by.is_empty() { "unknown".to_string() } else { set_by.clone() };
            let at = if set_at.is_empty() { "unknown time".to_string() } else { set_at.clone() };
            format!("PAUSED (PAUSE.json, set by {by} at {at})")
        }
        PauseSource::StateUnreadable(e) => format!("PAUSED (PAUSE.json unreadable, treated as paused: {e})"),
        PauseSource::StatusLine(l) => l.clone(),
        PauseSource::PausedFile(t) if t.is_empty() => "PAUSED (a PAUSED file is present)".to_string(),
        PauseSource::PausedFile(t) => format!("PAUSED: {t}"),
    }
}

/// The pause reason in `dir`, or `None` when the cube is not paused.
pub fn pause_reason_in(dir: &Path) -> Option<String> {
    sources_in(dir).first().map(describe)
}

/// The pause reason in the engine's working directory.
pub fn pause_reason() -> Option<String> {
    std::env::current_dir().ok().and_then(|d| pause_reason_in(&d))
}

/// UTC wall clock `YYYY-MM-DD HH:MM:SSZ` (same format as walkthrough timelines).
pub fn utc_now() -> String {
    crate::walkthrough::runner::clock()
}

/// `lasercube-control pause set|clear|status` in `dir`. Returns the text to print.
pub fn cli(dir: &Path, action: &str, by: Option<&str>) -> Result<String, String> {
    match action {
        "set" | "clear" => {
            let by = by.map(str::trim).filter(|b| !b.is_empty()).ok_or("--by NAME is required")?;
            let st = PauseState { paused: action == "set", set_at: utc_now(), set_by: by.to_string() };
            write_state(dir, &st)?;
            let mut msg = format!(
                "{} written: paused={} set_by={} set_at={}",
                dir.join(PAUSE_FILE).display(),
                st.paused,
                st.set_by,
                st.set_at
            );
            if action == "clear" {
                let left: Vec<&str> = sources_in(dir).iter().map(PauseSource::name).collect();
                if !left.is_empty() {
                    msg.push_str(&format!("\nSTILL PAUSED by legacy source(s): {} (clear them too)", left.join(", ")));
                }
            }
            Ok(msg)
        }
        "status" => {
            let src = sources_in(dir);
            if src.is_empty() {
                Ok("not paused".into())
            } else {
                Ok(src.iter().map(describe).collect::<Vec<_>>().join("\n"))
            }
        }
        other => Err(format!("unknown pause action {other:?} (use set, clear or status)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("lc-pause-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn status_first_line_paused_is_reported_verbatim() {
        let d = dir("status");
        std::fs::write(d.join("STATUS.md"), "\nPAUSED: Nick asked to shut the cube down.\n\n# STATUS.md\n").unwrap();
        assert_eq!(pause_reason_in(&d).as_deref(), Some("PAUSED: Nick asked to shut the cube down."));
    }

    #[test]
    fn paused_later_in_status_does_not_count() {
        let d = dir("later");
        std::fs::write(d.join("STATUS.md"), "# STATUS.md\nPAUSED: old note\n").unwrap();
        assert_eq!(pause_reason_in(&d), None);
    }

    #[test]
    fn paused_file_counts_with_or_without_text() {
        let d = dir("file");
        std::fs::write(d.join("PAUSED"), "").unwrap();
        assert!(pause_reason_in(&d).unwrap().starts_with("PAUSED"));
        std::fs::write(d.join("PAUSED"), "fan noise\n").unwrap();
        assert_eq!(pause_reason_in(&d).as_deref(), Some("PAUSED: fan noise"));
    }

    #[test]
    fn nothing_present_is_not_paused() {
        assert_eq!(pause_reason_in(&dir("none")), None);
    }

    #[test]
    fn pause_json_pauses_and_reports_who_and_when_not_why() {
        let d = dir("json");
        write_state(&d, &PauseState { paused: true, set_at: "2026-12-17 16:20:00Z".into(), set_by: "DAVE".into() }).unwrap();
        assert_eq!(pause_reason_in(&d).as_deref(), Some("PAUSED (PAUSE.json, set by DAVE at 2026-12-17 16:20:00Z)"));
        write_state(&d, &PauseState { paused: false, set_at: "2026-12-17 16:30:00Z".into(), set_by: "DAVE".into() }).unwrap();
        assert_eq!(pause_reason_in(&d), None);
        let back = read_state(&d).unwrap().unwrap();
        assert!(!back.paused && back.set_by == "DAVE");
    }

    #[test]
    fn pause_json_with_a_reason_field_or_garbage_fails_safe_to_paused() {
        let d = dir("reason");
        std::fs::write(d.join(PAUSE_FILE), r#"{"paused": false, "set_at": "x", "set_by": "y", "reason": "private"}"#).unwrap();
        let r = pause_reason_in(&d).unwrap();
        assert!(r.starts_with("PAUSED (PAUSE.json unreadable"), "{r}");
        std::fs::write(d.join(PAUSE_FILE), "not json").unwrap();
        assert!(pause_reason_in(&d).is_some());
    }

    #[test]
    fn any_source_pauses_and_clearing_json_leaves_legacy_in_force() {
        let d = dir("any");
        std::fs::write(d.join("STATUS.md"), "PAUSED: legacy\n").unwrap();
        write_state(&d, &PauseState { paused: false, set_at: String::new(), set_by: "DAVE".into() }).unwrap();
        assert_eq!(pause_reason_in(&d).as_deref(), Some("PAUSED: legacy"), "legacy line still pauses");
        let out = cli(&d, "clear", Some("DAVE")).unwrap();
        assert!(out.contains("STILL PAUSED by legacy source(s): STATUS.md"), "{out}");
        std::fs::write(d.join("STATUS.md"), "# STATUS.md\n").unwrap();
        assert_eq!(cli(&d, "status", None).unwrap(), "not paused");
        let out = cli(&d, "set", Some("NICK-PC")).unwrap();
        assert!(out.contains("paused=true set_by=NICK-PC"), "{out}");
        assert!(cli(&d, "status", None).unwrap().contains("set by NICK-PC"));
        assert!(cli(&d, "set", None).is_err(), "--by is required");
    }
}
