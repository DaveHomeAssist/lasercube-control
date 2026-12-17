//! PAUSED guard (T68): a hardware walkthrough refuses to start while the
//! project is paused.
//!
//! The pause flag is the shared rule in `crate::pause` (the console uses it
//! too): the first non-empty line of STATUS.md starts with `PAUSED`, or a file
//! named `PAUSED` sits at the repo root. Both the local STATUS.md and the one
//! on `origin/main` are checked, so a pause pushed from another machine stops
//! a run even when this checkout has not pulled yet. Simulator dry runs are
//! never blocked.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// How long `git fetch origin main` may take before the guard falls back to
/// the last fetched copy of origin/main.
pub const FETCH_LIMIT: Duration = Duration::from_secs(15);

/// The PAUSED line of a STATUS.md text: its first non-empty line, when that
/// starts with `PAUSED` (the same rule as `crate::pause`, which the console uses).
pub fn paused_line(status: &str) -> Option<String> {
    status.lines().map(str::trim).find(|l| !l.is_empty()).filter(|l| l.starts_with("PAUSED")).map(str::to_string)
}

/// The folder that holds STATUS.md / .git, found by walking up from `start`.
pub fn find_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    start
        .ancestors()
        .find(|d| d.join("STATUS.md").is_file() || d.join(".git").exists() || d.join("PAUSED").is_file())
        .map(Path::to_path_buf)
}

/// Result of a guard check.
#[derive(Debug, Default)]
pub struct Check {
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
        let mut s = String::from("REFUSED: the project is PAUSED, so no hardware walkthrough may start.\n");
        for (src, line) in &self.paused {
            s.push_str(&format!("  {src}: {line}\n"));
        }
        s.push_str("Nothing was started and the cube was not touched. To run again, Dave clears the PAUSED line in STATUS.md (and pushes it to main) and deletes any local PAUSED file.");
        s
    }
}

/// Check every pause source under `root`. `use_origin` fetches origin/main
/// (with a time limit) when `root` is a git checkout.
pub fn check(root: &Path, use_origin: bool) -> Check {
    let mut c = Check::default();
    let flag = root.join("PAUSED");
    let local = root.join("STATUS.md");
    c.checked.push(format!("{}", local.display()));
    c.checked.push(format!("{}", flag.display()));
    if !local.is_file() {
        c.notes.push(format!("no local STATUS.md at {}", local.display()));
    }
    let status_line = std::fs::read_to_string(&local).ok().and_then(|t| paused_line(&t));
    if let Some(reason) = crate::pause::pause_reason_in(root) {
        let src = if status_line.as_deref() == Some(reason.as_str()) { "local STATUS.md" } else { "local PAUSED file" };
        c.paused.push((src.into(), reason));
    }
    if status_line.is_some() && flag.is_file() {
        let text = std::fs::read_to_string(&flag).unwrap_or_default();
        let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("(empty file)").to_string();
        c.paused.push(("local PAUSED file".into(), first));
    }
    if use_origin && root.join(".git").exists() {
        c.checked.push("origin/main:STATUS.md".into());
        if let Err(e) = fetch(root) {
            c.notes.push(format!("git fetch origin main failed ({e}); using the last fetched origin/main"));
        }
        match git_show(root, "origin/main:STATUS.md") {
            Some(text) => {
                if let Some(l) = paused_line(&text) {
                    c.paused.push(("origin/main STATUS.md".into(), l));
                }
            }
            None => c.notes.push("origin/main:STATUS.md could not be read".into()),
        }
    }
    c
}

fn fetch(root: &Path) -> Result<(), String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["fetch", "-q", "origin", "main"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .env("GIT_TERMINAL_PROMPT", "0")
        .spawn()
        .map_err(|e| e.to_string())?;
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => return Err(format!("exit {s}")),
            Ok(None) if t0.elapsed() > FETCH_LIMIT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("no answer in {} s", FETCH_LIMIT.as_secs()));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

fn git_show(root: &Path, what: &str) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(root).args(["show", what]).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_paused_lines() {
        assert!(paused_line("PAUSED: fan noise\n# STATUS.md").unwrap().contains("fan noise"));
        assert!(paused_line("\n  PAUSED until Friday").is_some());
        assert!(paused_line("# STATUS.md\nPAUSED: an old note further down").is_none());
        assert!(paused_line("# STATUS.md\nLive work resumed. The PAUSED line was cleared.").is_none());
        assert!(paused_line("paused: lowercase is prose").is_none());
        assert!(paused_line("").is_none());
    }

    #[test]
    fn local_sources_block_and_clear() {
        let d = std::env::temp_dir().join(format!("lcc-pause-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tools/walkthrough")).unwrap();
        std::fs::write(d.join("STATUS.md"), "# STATUS.md\nAll clear.\n").unwrap();
        assert_eq!(find_root(&d.join("tools/walkthrough")).unwrap(), d.canonicalize().unwrap());
        let c = check(&d, false);
        assert!(!c.is_paused(), "{:?}", c.paused);
        std::fs::write(d.join("PAUSED"), "cube off for the night\n").unwrap();
        let c = check(&d, false);
        assert!(c.is_paused());
        assert!(c.message().contains("local PAUSED file: PAUSED: cube off for the night"), "{}", c.message());
        std::fs::remove_file(d.join("PAUSED")).unwrap();
        std::fs::write(d.join("STATUS.md"), "PAUSED: Nick asked to shut the cube down\n").unwrap();
        let c = check(&d, false);
        assert!(c.message().contains("local STATUS.md: PAUSED: Nick asked"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn origin_main_pause_blocks_even_when_local_is_clear() {
        let d = std::env::temp_dir().join(format!("lcc-pause-git-{}", std::process::id()));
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
        std::fs::write(up.join("STATUS.md"), "# STATUS.md\nclear\n").unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "clear"]);
        git(&d, &["clone", "-q", "up", "work"]);
        let work = d.join("work");
        assert!(!check(&work, true).is_paused());
        // Someone pauses on main; this checkout has not pulled.
        std::fs::write(up.join("STATUS.md"), "PAUSED: remote pause (test)\n").unwrap();
        git(&up, &["commit", "-qam", "pause"]);
        let c = check(&work, true);
        assert!(c.is_paused(), "{c:?}");
        assert!(c.message().contains("origin/main STATUS.md: PAUSED: remote pause (test)"));
        assert!(!check(&work, false).is_paused());
        let _ = std::fs::remove_dir_all(&d);
    }
}
