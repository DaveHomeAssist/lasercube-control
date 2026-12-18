//! The hardware lock (T75/T97/T143, made universal in T195).
//!
//! One switch that stops every path to real laser light, whoever or whatever
//! drives the engine (the console, the API, OSC, DMX, MIDI, timecode, a
//! walkthrough, `serve --supervised`, `--multi-dac`). It is a coordination
//! interlock between the people and agents who can reach the cube, not access
//! control and not a substitute for the keys and the E-stop.
//!
//! **One source of truth:** `PAUSE.json` in the lock folder (the repo root):
//!
//! ```json
//! {"paused": true, "set_at": "2026-12-18 09:00:00Z", "set_by": "DAVE", "reason": "maintenance"}
//! ```
//!
//! Managed only with `lasercube-control pause set|clear|status`. The file name
//! and the `paused` field are kept from T97 so older builds still read a lock
//! written by this one (an older build reads a `reason` it does not know as
//! unreadable, which it also treats as locked).
//!
//! **Fail-safe, with hardware output on (`--allow-usb`):** the cube is locked
//! when `PAUSE.json` says `paused: true`, when it cannot be read or parsed,
//! and when it does not exist at all. Deleting the file never unlocks; only
//! `pause clear` (which writes `paused: false`) does. A UTF-8 byte-order mark
//! (Windows Notepad) is tolerated.
//!
//! **Across machines:** when the lock folder is a git checkout, a lock on
//! `origin/main` also locks (the server re-fetches it in the background, the
//! walkthrough runner fetches it before a hardware run). Any lock wins.
//!
//! **Retired sources (T195):** the STATUS.md first line starting with `PAUSED`
//! and a file named `PAUSED` no longer lock. Three sources meant that clearing
//! one left another in force, free-text lines carried personal reasons into a
//! public repo, and matching prose was fragile.
//!
//! The simulator (no `--allow-usb`) is never locked.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The lock file name, in the lock folder.
pub const PAUSE_FILE: &str = "PAUSE.json";
/// Environment override for the lock folder (same as `--lock-dir`).
pub const ENV_LOCK_DIR: &str = "LASERCUBE_LOCK_DIR";
/// Longest `--why` text. One line; the file is public on GitHub.
pub const REASON_MAX: usize = 120;
/// How long a `git fetch origin main` may take before the last fetched copy is used.
pub const FETCH_LIMIT: Duration = Duration::from_secs(15);

/// The lock file. Unknown fields are rejected (read as locked).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PauseState {
    /// true = hardware locked.
    pub paused: bool,
    /// UTC `YYYY-MM-DD HH:MM:SSZ` of the last set or clear.
    #[serde(default)]
    pub set_at: String,
    /// Who set or cleared it (a name or machine, e.g. `DAVE`, `NICK-PC`).
    #[serde(default)]
    pub set_by: String,
    /// Optional short why, one line. Public: keep personal details out.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
}

/// One reason the hardware is locked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LockSource {
    /// Local `PAUSE.json` with `paused: true`.
    Set { set_at: String, set_by: String, reason: String },
    /// Local `PAUSE.json` exists but can't be read or parsed (fail-safe).
    Unreadable(String),
    /// No `PAUSE.json` in the lock folder (fail-safe).
    Missing(PathBuf),
    /// `origin/main:PAUSE.json` with `paused: true`.
    OriginSet { set_at: String, set_by: String, reason: String },
    /// `origin/main:PAUSE.json` exists but does not parse (fail-safe).
    OriginUnreadable(String),
    /// The server has not finished its first `origin/main` check yet.
    OriginPending,
}

impl LockSource {
    /// Short source name for logs and receipts, never the reason text.
    pub fn name(&self) -> &'static str {
        match self {
            LockSource::Set { .. } => "PAUSE.json",
            LockSource::Unreadable(_) => "PAUSE.json unreadable",
            LockSource::Missing(_) => "PAUSE.json missing",
            LockSource::OriginSet { .. } => "origin/main PAUSE.json",
            LockSource::OriginUnreadable(_) => "origin/main PAUSE.json unreadable",
            LockSource::OriginPending => "origin/main check pending",
        }
    }

    /// Who and when, from a set lock.
    pub fn who_when(&self) -> Option<(&str, &str)> {
        match self {
            LockSource::Set { set_at, set_by, .. } | LockSource::OriginSet { set_at, set_by, .. } => {
                Some((set_by.as_str(), set_at.as_str()))
            }
            _ => None,
        }
    }
}

fn or_unknown(s: &str, what: &str) -> String {
    if s.trim().is_empty() {
        what.to_string()
    } else {
        s.trim().to_string()
    }
}

fn why_suffix(reason: &str) -> String {
    let r: String = reason.lines().next().unwrap_or("").trim().chars().take(REASON_MAX).collect();
    if r.is_empty() {
        String::new()
    } else {
        format!(": {r}")
    }
}

/// One operator-facing line, always starting `Hardware locked`.
pub fn describe(src: &LockSource) -> String {
    match src {
        LockSource::Set { set_at, set_by, reason } => format!(
            "Hardware locked by {} at {}{}",
            or_unknown(set_by, "unknown"),
            or_unknown(set_at, "unknown time"),
            why_suffix(reason)
        ),
        LockSource::OriginSet { set_at, set_by, reason } => format!(
            "Hardware locked on origin/main by {} at {}{}",
            or_unknown(set_by, "unknown"),
            or_unknown(set_at, "unknown time"),
            why_suffix(reason)
        ),
        LockSource::Unreadable(e) => format!("Hardware locked: PAUSE.json can't be read, so it counts as locked ({e})"),
        LockSource::Missing(p) => format!(
            "Hardware locked: no lock file at {}, so it counts as locked (unlock with `lasercube-control pause clear --by NAME`)",
            p.display()
        ),
        LockSource::OriginUnreadable(e) => {
            format!("Hardware locked: origin/main PAUSE.json can't be read, so it counts as locked ({e})")
        }
        LockSource::OriginPending => "Hardware locked: checking origin/main for a lock (a few seconds after start)".into(),
    }
}

fn parse(text: &str) -> Result<PauseState, String> {
    serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
}

/// Read `PAUSE.json` in `dir`: `Ok(None)` when absent. One retry on a
/// transient error (a Windows sharing violation while a writer renames).
pub fn read_state(dir: &Path) -> Result<Option<PauseState>, String> {
    let path = dir.join(PAUSE_FILE);
    let mut last = String::new();
    for attempt in 0..2 {
        match std::fs::read_to_string(&path) {
            Ok(text) => return parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => {
                last = format!("{}: {e}", path.display());
                if attempt == 0 {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
        }
    }
    Err(last)
}

/// Write `PAUSE.json` in `dir` atomically (temp file, then rename over), so a
/// reader never sees half a file. Retries the rename briefly on Windows,
/// where a reader holding the file open can make it fail.
pub fn write_state(dir: &Path, st: &PauseState) -> Result<(), String> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let path = dir.join(PAUSE_FILE);
    let mut body = serde_json::to_string_pretty(st).map_err(|e| e.to_string())?;
    body.push('\n');
    let tmp = dir.join(format!(".{PAUSE_FILE}.tmp-{}-{}", std::process::id(), SEQ.fetch_add(1, Ordering::Relaxed)));
    std::fs::write(&tmp, body).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut last = None;
    for _ in 0..50 {
        match std::fs::rename(&tmp, &path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(20));
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    Err(format!("{}: {}", path.display(), last.map(|e| e.to_string()).unwrap_or_default()))
}

/// The local lock in `dir`: empty when unlocked. A missing file locks.
pub fn local_sources(dir: &Path) -> Vec<LockSource> {
    match read_state(dir) {
        Ok(Some(st)) if st.paused => vec![LockSource::Set { set_at: st.set_at, set_by: st.set_by, reason: st.reason }],
        Ok(Some(_)) => Vec::new(),
        Ok(None) => vec![LockSource::Missing(dir.join(PAUSE_FILE))],
        Err(e) => vec![LockSource::Unreadable(e)],
    }
}

/// The nearest folder at or above `start` that holds `PAUSE.json`.
pub fn find_lock_file_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    start.ancestors().find(|d| d.join(PAUSE_FILE).is_file()).map(Path::to_path_buf)
}

fn find_git_root(start: &Path) -> Option<PathBuf> {
    let start = start.canonicalize().unwrap_or_else(|_| start.to_path_buf());
    start.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// The lock folder for something started in `start` (a walkthrough step file's
/// folder, say): the nearest `PAUSE.json` above it, else the nearest git
/// checkout (where a missing file then locks).
pub fn find_root(start: &Path) -> Option<PathBuf> {
    find_lock_file_root(start).or_else(|| find_git_root(start))
}

/// The lock folder the engine and the CLI use, in this order: `explicit`
/// (`--lock-dir`), `$LASERCUBE_LOCK_DIR`, the nearest `PAUSE.json` above the
/// working directory, the nearest `PAUSE.json` above the program itself
/// (`target/release/` sits inside the checkout), the nearest git checkout
/// above the working directory, then the working directory. The server
/// resolves it once at start and logs it, so a later `cd` changes nothing.
pub fn resolve_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(d) = explicit {
        return d.to_path_buf();
    }
    if let Some(d) = std::env::var_os(ENV_LOCK_DIR).filter(|v| !v.is_empty()) {
        return PathBuf::from(d);
    }
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf));
    find_lock_file_root(&cwd)
        .or_else(|| exe_dir.as_deref().and_then(find_lock_file_root))
        .or_else(|| find_git_root(&cwd))
        .unwrap_or(cwd)
}

/// What `origin/main` says about the lock.
#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub enum OriginLock {
    /// The lock folder is not a git checkout (or the check is off): nothing to add.
    #[default]
    NotChecked,
    /// The first check has not finished: locks (fail-safe, for a few seconds).
    Pending,
    /// origin/main says unlocked.
    Clear,
    /// origin/main says locked (or its file does not parse).
    Locked(LockSource),
    /// origin/main could not be read (offline, no such ref or file): does not
    /// lock, so an offline rig keeps working on its local file. Shown in status.
    Unknown(String),
}

impl OriginLock {
    pub fn source(&self) -> Option<LockSource> {
        match self {
            OriginLock::Pending => Some(LockSource::OriginPending),
            OriginLock::Locked(s) => Some(s.clone()),
            _ => None,
        }
    }
}

/// Is `root` a git checkout whose origin can be checked?
pub fn is_git_checkout(root: &Path) -> bool {
    root.join(".git").exists()
}

/// Check `origin/main:PAUSE.json` in `root`. With `fetch`, runs `git fetch
/// origin main` first (at most `FETCH_LIMIT`); if that fails the last fetched
/// copy is used. Returns the verdict and a note when the fetch failed.
pub fn check_origin(root: &Path, fetch: bool) -> (OriginLock, Option<String>) {
    if !is_git_checkout(root) {
        return (OriginLock::NotChecked, None);
    }
    let note = if fetch { git_fetch(root).err().map(|e| format!("git fetch origin main failed ({e}); using the last fetched origin/main")) } else { None };
    let verdict = match git_show(root, &format!("origin/main:{PAUSE_FILE}")) {
        Some(text) => match parse(&text) {
            Ok(st) if st.paused => OriginLock::Locked(LockSource::OriginSet { set_at: st.set_at, set_by: st.set_by, reason: st.reason }),
            Ok(_) => OriginLock::Clear,
            Err(e) => OriginLock::Locked(LockSource::OriginUnreadable(e)),
        },
        None => OriginLock::Unknown(format!("origin/main:{PAUSE_FILE} could not be read")),
    };
    (verdict, note)
}

fn git_fetch(root: &Path) -> Result<(), String> {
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
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["show", what])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// UTC wall clock `YYYY-MM-DD HH:MM:SSZ` (same format as walkthrough timelines).
pub fn utc_now() -> String {
    crate::walkthrough::runner::clock()
}

/// A temp folder holding an unlocked `PAUSE.json`, for tests that drive a
/// USB-enabled engine (with hardware output on, a folder with no lock file is
/// locked). Never the repo's own file.
#[doc(hidden)]
pub fn unlocked_test_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("lc-unlocked-{tag}-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&d);
    if !matches!(read_state(&d), Ok(Some(PauseState { paused: false, .. }))) {
        let _ = write_state(&d, &PauseState { paused: false, set_at: String::new(), set_by: "TEST".into(), reason: String::new() });
    }
    d
}

fn check_reason(why: &str) -> Result<String, String> {
    let why = why.trim();
    if why.contains('\n') || why.contains('\r') {
        return Err("--why must be one line".into());
    }
    if why.chars().count() > REASON_MAX {
        return Err(format!("--why is limited to {REASON_MAX} characters"));
    }
    Ok(why.to_string())
}

/// `lasercube-control pause set|clear|status` on the lock folder `dir`.
/// `origin` adds the `origin/main` verdict to `status` (fetching first).
/// Returns the text to print.
pub fn cli(dir: &Path, action: &str, by: Option<&str>, why: Option<&str>, origin: bool) -> Result<String, String> {
    let file = dir.join(PAUSE_FILE);
    match action {
        "set" | "clear" => {
            let by = by.map(str::trim).filter(|b| !b.is_empty()).ok_or("--by NAME is required")?;
            if action == "clear" && why.is_some() {
                return Err("--why goes with set only".into());
            }
            let reason = match why {
                Some(w) => check_reason(w)?,
                None => String::new(),
            };
            let st = PauseState { paused: action == "set", set_at: utc_now(), set_by: by.to_string(), reason };
            write_state(dir, &st)?;
            let mut msg = if st.paused {
                format!("{}\nwritten to {}", describe(&LockSource::Set { set_at: st.set_at.clone(), set_by: st.set_by.clone(), reason: st.reason.clone() }), file.display())
            } else {
                format!("Hardware unlocked by {} at {}\nwritten to {}", st.set_by, st.set_at, file.display())
            };
            if is_git_checkout(dir) {
                msg.push_str("\nThis changes this machine only. Commit and push PAUSE.json to main so other machines see it.");
            }
            if !st.reason.is_empty() {
                msg.push_str("\nNote: PAUSE.json is public on GitHub; keep the reason generic.");
            }
            Ok(msg)
        }
        "status" => {
            let mut lines = vec![format!("lock file: {}", file.display())];
            let local = local_sources(dir);
            if local.is_empty() {
                lines.push("local: unlocked".into());
            }
            for s in &local {
                lines.push(format!("local: {}", describe(s)));
            }
            let mut locked = !local.is_empty();
            if origin {
                let (o, note) = check_origin(dir, true);
                if let Some(n) = note {
                    lines.push(format!("note: {n}"));
                }
                match o {
                    OriginLock::NotChecked => lines.push("origin/main: not a git checkout, not checked".into()),
                    OriginLock::Pending => {}
                    OriginLock::Clear => lines.push("origin/main: unlocked".into()),
                    OriginLock::Locked(s) => {
                        locked = true;
                        lines.push(format!("origin/main: {}", describe(&s)));
                    }
                    OriginLock::Unknown(e) => lines.push(format!("origin/main: unknown ({e}); does not lock")),
                }
            }
            lines.insert(0, if locked { "HARDWARE LOCKED".into() } else { "hardware unlocked".into() });
            Ok(lines.join("\n"))
        }
        other => Err(format!("unknown pause action {other:?} (use set, clear or status)")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-lock-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn reason_in(d: &Path) -> Option<String> {
        local_sources(d).first().map(describe)
    }

    #[test]
    fn set_reports_who_when_why_and_clear_unlocks() {
        let d = dir("set");
        let out = cli(&d, "set", Some("DAVE"), Some("maintenance"), false).unwrap();
        assert!(out.starts_with("Hardware locked by DAVE at "), "{out}");
        assert!(out.contains(": maintenance"), "{out}");
        let r = reason_in(&d).unwrap();
        assert!(r.starts_with("Hardware locked by DAVE at 20") && r.ends_with(": maintenance"), "{r}");
        cli(&d, "clear", Some("DAVE"), None, false).unwrap();
        assert_eq!(reason_in(&d), None);
        let back = read_state(&d).unwrap().unwrap();
        assert!(!back.paused && back.set_by == "DAVE" && back.reason.is_empty());
        // A clear writes no reason field, so older builds (deny_unknown_fields) still read it.
        assert!(!std::fs::read_to_string(d.join(PAUSE_FILE)).unwrap().contains("reason"));
        assert!(cli(&d, "status", None, None, false).unwrap().starts_with("hardware unlocked"));
    }

    #[test]
    fn missing_file_counts_as_locked() {
        let d = dir("missing");
        let r = reason_in(&d).unwrap();
        assert!(r.starts_with("Hardware locked: no lock file at "), "{r}");
        assert!(cli(&d, "status", None, None, false).unwrap().starts_with("HARDWARE LOCKED"));
        // Deleting a set lock does not unlock either.
        cli(&d, "set", Some("DAVE"), None, false).unwrap();
        std::fs::remove_file(d.join(PAUSE_FILE)).unwrap();
        assert!(matches!(local_sources(&d)[0], LockSource::Missing(_)));
    }

    #[test]
    fn unreadable_garbage_unknown_fields_and_empty_count_as_locked() {
        let d = dir("bad");
        for body in ["not json", "", "{}", r#"{"paused": false, "extra": 1}"#, r#"{"paused": "no"}"#] {
            std::fs::write(d.join(PAUSE_FILE), body).unwrap();
            let s = local_sources(&d);
            assert!(matches!(s.as_slice(), [LockSource::Unreadable(_)]), "{body:?} -> {s:?}");
            assert!(describe(&s[0]).starts_with("Hardware locked: PAUSE.json can't be read"));
        }
        // A folder named PAUSE.json can't be read as a file: locked.
        let d2 = dir("isdir");
        std::fs::create_dir_all(d2.join(PAUSE_FILE)).unwrap();
        assert!(matches!(local_sources(&d2).as_slice(), [LockSource::Unreadable(_)]));
    }

    #[test]
    fn windows_bom_and_crlf_are_read_normally() {
        let d = dir("bom");
        std::fs::write(d.join(PAUSE_FILE), "\u{feff}{\r\n  \"paused\": false,\r\n  \"set_at\": \"x\",\r\n  \"set_by\": \"NICK-PC\"\r\n}\r\n").unwrap();
        assert!(local_sources(&d).is_empty());
        std::fs::write(d.join(PAUSE_FILE), "\u{feff}{\"paused\": true, \"set_by\": \"NICK-PC\"}\r\n").unwrap();
        assert!(reason_in(&d).unwrap().starts_with("Hardware locked by NICK-PC at unknown time"));
    }

    #[test]
    fn older_t97_files_still_parse() {
        let d = dir("t97");
        std::fs::write(d.join(PAUSE_FILE), r#"{"paused": true, "set_at": "2026-12-17 19:22:01Z", "set_by": "MICKEY"}"#).unwrap();
        assert_eq!(reason_in(&d).as_deref(), Some("Hardware locked by MICKEY at 2026-12-17 19:22:01Z"));
    }

    #[test]
    fn retired_legacy_sources_no_longer_lock() {
        let d = dir("legacy");
        cli(&d, "clear", Some("DAVE"), None, false).unwrap();
        std::fs::write(d.join("STATUS.md"), "PAUSED: old style line\n").unwrap();
        std::fs::write(d.join("PAUSED"), "old style file\n").unwrap();
        assert_eq!(reason_in(&d), None);
    }

    #[test]
    fn cli_checks_its_arguments() {
        let d = dir("args");
        assert!(cli(&d, "set", None, None, false).is_err(), "--by is required");
        assert!(cli(&d, "set", Some("  "), None, false).is_err());
        assert!(cli(&d, "set", Some("DAVE"), Some("two\nlines"), false).is_err());
        assert!(cli(&d, "set", Some("DAVE"), Some(&"x".repeat(REASON_MAX + 1)), false).is_err());
        assert!(cli(&d, "clear", Some("DAVE"), Some("why"), false).is_err());
        assert!(cli(&d, "flip", Some("DAVE"), None, false).is_err());
        assert!(!d.join(PAUSE_FILE).exists(), "a refused command writes nothing");
    }

    #[test]
    fn writes_are_atomic_and_leave_no_temp_files() {
        let d = dir("atomic");
        let reader = {
            let d = d.clone();
            std::thread::spawn(move || {
                let mut bad = 0;
                for _ in 0..2000 {
                    if let Err(_e) = read_state(&d) {
                        bad += 1;
                    }
                }
                bad
            })
        };
        for i in 0..200 {
            write_state(&d, &PauseState { paused: i % 2 == 0, set_at: "t".into(), set_by: "W".into(), reason: "r".repeat(i % 50) }).unwrap();
        }
        assert_eq!(reader.join().unwrap(), 0, "a reader saw half a file");
        let left: Vec<_> = std::fs::read_dir(&d).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from(PAUSE_FILE)], "{left:?}");
    }

    #[test]
    fn resolve_prefers_explicit_then_nearest_lock_file() {
        let d = dir("resolve");
        let sub = d.join("a/b");
        std::fs::create_dir_all(&sub).unwrap();
        assert_eq!(resolve_dir(Some(&sub)), sub);
        assert_eq!(find_root(&sub), None, "no lock file and no git checkout above");
        cli(&d, "clear", Some("T"), None, false).unwrap();
        assert_eq!(find_lock_file_root(&sub).unwrap(), d.canonicalize().unwrap());
        assert_eq!(find_root(&sub).unwrap(), d.canonicalize().unwrap());
    }

    fn git(dir: &Path, args: &[&str]) {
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
    }

    #[test]
    fn origin_main_lock_is_seen_after_a_fetch() {
        let d = dir("origin");
        let up = d.join("up");
        std::fs::create_dir_all(&up).unwrap();
        git(&up, &["init", "-q"]);
        write_state(&up, &PauseState { paused: false, set_at: "t".into(), set_by: "DAVE".into(), reason: String::new() }).unwrap();
        git(&up, &["add", "."]);
        git(&up, &["commit", "-qm", "clear"]);
        git(&d, &["clone", "-q", "up", "work"]);
        let work = d.join("work");
        assert_eq!(check_origin(&work, true).0, OriginLock::Clear);
        // Locked on main from another machine; this checkout has not pulled.
        cli(&up, "set", Some("MICKEY"), Some("session over"), false).unwrap();
        git(&up, &["commit", "-qam", "lock"]);
        assert!(local_sources(&work).is_empty(), "local copy is still clear");
        assert_eq!(check_origin(&work, false).0, OriginLock::Clear, "not fetched yet");
        let (o, note) = check_origin(&work, true);
        assert!(note.is_none(), "{note:?}");
        let src = o.source().expect("origin lock");
        assert!(describe(&src).starts_with("Hardware locked on origin/main by MICKEY at "), "{}", describe(&src));
        assert!(cli(&work, "status", None, None, true).unwrap().starts_with("HARDWARE LOCKED"));
        // Garbage on main locks too.
        std::fs::write(up.join(PAUSE_FILE), "oops").unwrap();
        git(&up, &["commit", "-qam", "garbage"]);
        assert!(matches!(check_origin(&work, true).0, OriginLock::Locked(LockSource::OriginUnreadable(_))));
        // No origin reachable: unknown, does not lock.
        git(&work, &["remote", "set-url", "origin", "/nonexistent/repo"]);
        let (o, note) = check_origin(&work, true);
        assert!(note.is_some());
        assert!(matches!(o, OriginLock::Locked(_)), "the last fetched copy still counts: {o:?}");
        assert_eq!(check_origin(&d, true).0, OriginLock::NotChecked);
        let _ = std::fs::remove_dir_all(&d);
    }
}
