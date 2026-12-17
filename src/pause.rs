//! The project-wide PAUSED flag (shared with the walkthrough runner, T68).
//!
//! The cube is paused when the first non-empty line of `STATUS.md` starts with
//! `PAUSED`, or when a file named `PAUSED` exists, both in the engine's working
//! directory. Dave sets and clears it; nothing here writes it. The console reads
//! it through `/api/live` (`paused`, set only when USB output is enabled, so the
//! simulator stays usable) to show a banner and keep ARM disabled.

use std::path::Path;

/// The pause reason in `dir`, or `None` when the cube is not paused.
pub fn pause_reason_in(dir: &Path) -> Option<String> {
    if let Ok(status) = std::fs::read_to_string(dir.join("STATUS.md")) {
        if let Some(first) = status.lines().map(str::trim).find(|l| !l.is_empty()) {
            if first.starts_with("PAUSED") {
                return Some(first.to_string());
            }
        }
    }
    let flag = dir.join("PAUSED");
    if flag.is_file() {
        let text = std::fs::read_to_string(&flag).unwrap_or_default();
        let text = text.trim();
        return Some(if text.is_empty() { "PAUSED (a PAUSED file is present)".to_string() } else { format!("PAUSED: {text}") });
    }
    None
}

/// The pause reason in the engine's working directory.
pub fn pause_reason() -> Option<String> {
    std::env::current_dir().ok().and_then(|d| pause_reason_in(&d))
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
}
