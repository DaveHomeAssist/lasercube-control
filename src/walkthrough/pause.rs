//! Hardware lock guard for walkthroughs (T68, T195): a `--hardware` or
//! `--live` walkthrough refuses to start while the hardware is locked.
//!
//! The rule is the shared one in `crate::pause`: the local `PAUSE.json` in the
//! lock folder (missing or unreadable counts as locked) and, in a git
//! checkout, `origin/main:PAUSE.json` fetched with a time limit, so a lock
//! pushed from another machine stops a run even when this checkout has not
//! pulled yet. The server the runner starts is given the same lock folder
//! (`--lock-dir`) and enforces it on its own while the run goes on.
//! Simulator dry runs are never blocked.

use std::path::{Path, PathBuf};

pub use crate::pause::FETCH_LIMIT;

/// The lock folder for a run started from `start` (see `crate::pause::find_root`).
pub fn find_root(start: &Path) -> Option<PathBuf> {
    crate::pause::find_root(start)
}

/// Result of a guard check.
#[derive(Debug, Default)]
pub struct Check {
    /// The lock folder that was checked.
    pub root: PathBuf,
    /// Why the run must not start (source, line), empty when clear.
    pub paused: Vec<(String, String)>,
    /// Sources that were looked at, for the log.
    pub checked: Vec<String>,
    /// Sources that could not be read (not fatal).
    pub notes: Vec<String>,
}

impl Check {
    pub fn is_paused(&self) -> bool {
        !self.paused.is_empty()
    }

    /// The refusal text shown to the operator.
    pub fn message(&self) -> String {
        let mut s = String::from("REFUSED: hardware locked, so no hardware walkthrough may start.\n");
        for (src, line) in &self.paused {
            s.push_str(&format!("  {src}: {line}\n"));
        }
        s.push_str(&format!(
            "Nothing was started and the cube was not touched. To unlock: `lasercube-control pause clear --by NAME` in {} (and push PAUSE.json to main if main is locked too).",
            self.root.display()
        ));
        s
    }
}

/// Check the lock in `root`. `use_origin` fetches origin/main (with a time
/// limit) when `root` is a git checkout.
pub fn check(root: &Path, use_origin: bool) -> Check {
    let mut c = Check { root: root.to_path_buf(), ..Default::default() };
    c.checked.push(format!("{}", root.join(crate::pause::PAUSE_FILE).display()));
    for src in crate::pause::local_sources(root) {
        c.paused.push((format!("local {}", src.name()), crate::pause::describe(&src)));
    }
    if use_origin && crate::pause::is_git_checkout(root) {
        c.checked.push(format!("origin/main:{}", crate::pause::PAUSE_FILE));
        let (o, note) = crate::pause::check_origin(root, true);
        if let Some(n) = note {
            c.notes.push(n);
        }
        match o {
            crate::pause::OriginLock::Unknown(e) => c.notes.push(e),
            other => {
                if let Some(src) = other.source() {
                    c.paused.push((src.name().to_string(), crate::pause::describe(&src)));
                }
            }
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn local_lock_blocks_and_clears() {
        let d = std::env::temp_dir().join(format!("lcc-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tools/walkthrough")).unwrap();
        crate::pause::cli(&d, "clear", Some("DAVE"), None, false).unwrap();
        assert_eq!(find_root(&d.join("tools/walkthrough")).unwrap(), d.canonicalize().unwrap());
        let c = check(&d, false);
        assert!(!c.is_paused(), "{:?}", c.paused);
        crate::pause::cli(&d, "set", Some("DAVE"), Some("bench work"), false).unwrap();
        let c = check(&d, false);
        assert!(c.message().contains("local PAUSE.json: Hardware locked by DAVE at "), "{}", c.message());
        assert!(c.message().contains(": bench work"), "{}", c.message());
        // Legacy sources are retired: they neither lock nor unlock.
        crate::pause::cli(&d, "clear", Some("DAVE"), None, false).unwrap();
        std::fs::write(d.join("STATUS.md"), "PAUSED: legacy line\n").unwrap();
        std::fs::write(d.join("PAUSED"), "legacy\n").unwrap();
        assert!(!check(&d, false).is_paused());
        // A missing lock file locks.
        std::fs::remove_file(d.join(crate::pause::PAUSE_FILE)).unwrap();
        let c = check(&d, false);
        assert!(c.message().contains("local PAUSE.json missing: Hardware locked: no lock file"), "{}", c.message());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn origin_main_lock_blocks_even_when_local_is_clear() {
        let d = std::env::temp_dir().join(format!("lcc-lock-git-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let ok = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "init.defaultBranch=main"])
                .args(args)
                .output()
                .unwrap()
                .status
                .success();
            assert!(ok, "git {args:?}");
        };
        let up = d.join("up");
        std::fs::create_dir_all(&up).unwrap();
        git(&up, &["init", "-q"]);
        crate::pause::cli(&up, "clear", Some("DAVE"), None, false).unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "clear"]);
        git(&d, &["clone", "-q", "up", "work"]);
        let work = d.join("work");
        assert!(!check(&work, true).is_paused());
        crate::pause::cli(&up, "set", Some("DAVE"), None, false).unwrap();
        git(&up, &["commit", "-qam", "lock"]);
        let c = check(&work, true);
        assert!(c.message().contains("origin/main PAUSE.json: Hardware locked on origin/main by DAVE at "), "{}", c.message());
        assert!(!check(&work, false).is_paused());
        let _ = std::fs::remove_dir_all(&d);
    }
}
