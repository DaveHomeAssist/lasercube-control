//! The newest walkthrough `report.md` (T73), for the console's Last session panel.
//!
//! The runner writes each run into `verification/<date>-<name>-<mode>-<hms>Z/`
//! under its working directory and ends with a `report.md`. This only reads.

use serde::Serialize;
use std::path::Path;
use std::time::UNIX_EPOCH;

#[derive(Serialize, Debug, PartialEq)]
pub struct LastSession {
    /// Evidence folder name, e.g. `2026-12-17-live-session-v1-dry-sim-151200Z`.
    pub folder: String,
    /// When report.md was last written, ms since the epoch.
    pub modified_ms: u64,
    /// The report itself (markdown).
    pub report: String,
}

/// The newest `*/report.md` directly under `root`, or `None`.
pub fn newest_in(root: &Path) -> Option<LastSession> {
    let mut best: Option<(u64, std::path::PathBuf)> = None;
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let report = entry.path().join("report.md");
        let Ok(meta) = std::fs::metadata(&report) else { continue };
        let ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if best.as_ref().is_none_or(|(b, _)| ms > *b) {
            best = Some((ms, entry.path()));
        }
    }
    let (ms, dir) = best?;
    Some(LastSession {
        folder: dir.file_name()?.to_string_lossy().into_owned(),
        modified_ms: ms,
        report: std::fs::read_to_string(dir.join("report.md")).ok()?,
    })
}

/// The newest report under `./verification`.
pub fn newest() -> Option<LastSession> {
    newest_in(&std::env::current_dir().ok()?.join("verification"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn picks_the_most_recently_written_report_and_skips_folders_without_one() {
        let root = std::env::temp_dir().join(format!("lc-last-session-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for (name, age_s) in [("old-run", 600u64), ("new-run", 5), ("no-report", 0)] {
            let d = root.join(name);
            std::fs::create_dir_all(&d).unwrap();
            if name != "no-report" {
                let f = d.join("report.md");
                std::fs::write(&f, format!("# Walkthrough report: {name}\n")).unwrap();
                let t = SystemTime::now() - Duration::from_secs(age_s);
                std::fs::File::options().write(true).open(&f).unwrap().set_modified(t).unwrap();
            }
        }
        let got = newest_in(&root).expect("a report");
        assert_eq!(got.folder, "new-run");
        assert!(got.report.contains("new-run"));
        assert_eq!(newest_in(&root.join("missing")), None);
    }
}
