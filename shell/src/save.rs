//! Export from the page: the operator picks a place in the system's save window
//! and the shell writes the file there. The web view of the Mac app has no save
//! window of its own. The page hands over finished bytes; the shell never asks
//! the engine for them, and only ever writes to the place the operator picked.

use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Set in the main page so it knows this shell can save (older ones cannot).
pub const PAGE_FLAG: &str = "window.LCShellSaves = true;";
/// Largest message taken: a 24 MiB clip in base64, and room for the rest.
const MAX_MESSAGE: usize = 34 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub struct SaveAsk {
    pub id: u64,
    /// Suggested file name, always ending in `.kind`.
    pub name: String,
    pub kind: &'static str,
    pub bytes: Vec<u8>,
}

/// `save:{"id":1,"name":"Eye","kind":"ild","data":"<base64>"}`. Anything else
/// is ignored.
pub fn save_ask(msg: &str) -> Option<SaveAsk> {
    let body = msg.strip_prefix("save:").filter(|b| b.len() <= MAX_MESSAGE)?;
    let v: Value = serde_json::from_str(body).ok()?;
    let kind = ["ild", "llvclip"].into_iter().find(|k| v["kind"] == *k)?;
    Some(SaveAsk {
        id: v["id"].as_u64()?,
        name: format!("{}.{kind}", file_stem(v["name"].as_str()?)),
        kind,
        bytes: base64(v["data"].as_str()?)?,
    })
}

/// A plain file name on Windows and on the Mac: no folders, no reserved signs.
fn file_stem(name: &str) -> String {
    let clean: String = name
        .trim_matches([' ', '.'])
        .chars()
        .take(80)
        .map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c })
        .collect();
    if clean.is_empty() {
        "clip".into()
    } else if is_device(&clean) {
        format!("_{clean}")
    } else {
        clean
    }
}

/// Windows keeps these names for devices, whatever ending follows.
fn is_device(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let port = base.strip_prefix("COM").or_else(|| base.strip_prefix("LPT"));
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL") || port.is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
}

/// The unfinished file, beside the final one. Short, so that any name the
/// folder takes can be written. One save runs at a time.
fn part_name() -> String {
    format!(".lc-export-{}.part", std::process::id())
}

/// Standard base64 with padding. `None` for anything malformed or empty.
fn base64(text: &str) -> Option<Vec<u8>> {
    let raw = text.as_bytes();
    if raw.is_empty() || !raw.len().is_multiple_of(4) {
        return None;
    }
    let pad = raw.iter().rev().take_while(|&&c| c == b'=').count();
    if pad > 2 {
        return None;
    }
    let mut out = Vec::with_capacity(raw.len() / 4 * 3);
    let (mut bits, mut have) = (0u32, 0);
    for &c in &raw[..raw.len() - pad] {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = (bits << 6) | u32::from(v);
        have += 6;
        if have >= 8 {
            have -= 8;
            out.push((bits >> have) as u8);
        }
    }
    Some(out)
}

/// Script that tells the page how it went.
pub fn reply(id: u64, result: &Result<Option<PathBuf>, String>) -> String {
    let v = match result {
        Ok(Some(path)) => json!({ "id": id, "path": path.to_string_lossy() }),
        Ok(None) => json!({ "id": id, "cancelled": true }),
        Err(e) => json!({ "id": id, "error": e }),
    };
    format!("window.LCStudio && LCStudio.saved({v})")
}

/// Write the file where the operator said. The old file, if any, stays whole
/// until the new one is complete. Returns the path written.
pub fn write_to(picked: &Path, ask: &SaveAsk) -> Result<PathBuf, String> {
    let file = picked.file_name().ok_or("choose a file name")?.to_os_string();
    let mut path = picked.to_path_buf();
    if !picked.extension().is_some_and(|e| e.eq_ignore_ascii_case(ask.kind)) {
        let mut full = file;
        full.push(format!(".{}", ask.kind));
        path.set_file_name(full);
        // The save window asked about the name without the ending.
        if path.exists() {
            return Err(format!("{} is already there. Export again and pick that file to replace it", path.display()));
        }
    }
    // A link stays a link: the file it points at is the one replaced.
    let target = if path.is_symlink() { path.canonicalize().unwrap_or_else(|_| path.clone()) } else { path.clone() };
    let part = target.with_file_name(part_name());
    // Never write through something that is already there.
    let _ = std::fs::remove_file(&part);
    let written = std::fs::File::create_new(&part)
        .and_then(|mut f| f.write_all(&ask.bytes).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&part, &target));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&part);
        return Err(format!("could not write {}: {e}", path.display()));
    }
    Ok(path)
}

/// Wait on this thread for a future: the save window's answer. One future at a
/// time needs no async runtime.
#[cfg_attr(not(any(windows, target_os = "macos")), allow(dead_code))]
pub fn wait_for<T>(mut future: std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send>>) -> T {
    use std::task::{Context, Poll, Wake, Waker};
    struct Unpark(std::thread::Thread);
    impl Wake for Unpark {
        fn wake(self: std::sync::Arc<Self>) {
            self.0.unpark();
        }
    }
    let waker = Waker::from(std::sync::Arc::new(Unpark(std::thread::current())));
    loop {
        match future.as_mut().poll(&mut Context::from_waker(&waker)) {
            Poll::Ready(v) => return v,
            Poll::Pending => std::thread::park(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(bytes: &[u8]) -> SaveAsk {
        SaveAsk { id: 7, name: "Eye.ild".into(), kind: "ild", bytes: bytes.to_vec() }
    }
    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lc-save-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }
    fn names(d: &Path) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        v.sort();
        v
    }

    #[test]
    fn takes_a_whole_save_message_and_nothing_else() {
        let good = r#"save:{"id":7,"name":"Eye","kind":"ild","data":"SUxEQQD/"}"#;
        assert_eq!(save_ask(good), Some(ask(b"ILDA\0\xff")));
        let one = |data: &str| save_ask(&format!(r#"save:{{"id":1,"name":"a","kind":"llvclip","data":"{data}"}}"#)).map(|a| a.bytes);
        assert_eq!(one("QQ=="), Some(b"A".to_vec()));
        assert_eq!(one("QUI="), Some(b"AB".to_vec()));
        for bad in ["", "Q", "QQ=", "QQ=A", "QQ==QQ==", "Q Q=", "Q*=="] {
            assert_eq!(one(bad), None, "{bad:?}");
        }
        for bad in ["pop:cues", "save:", "save:{}", r#"save:{"id":1,"name":"a","kind":"exe","data":"QQ=="}"#, r#"{"id":1}"#] {
            assert_eq!(save_ask(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_suggested_name_is_only_ever_a_name() {
        let name = |n: &str| {
            let m = json!({ "id": 1, "name": n, "kind": "ild", "data": "QQ==" });
            save_ask(&format!("save:{m}")).unwrap().name
        };
        assert_eq!(name("My eye"), "My eye.ild");
        assert_eq!(name("../../etc/pa:ss\\w\u{7}"), "_.._etc_pa_ss_w_.ild");
        assert_eq!(name(" .. "), "clip.ild");
        assert_eq!(name(&"é".repeat(300)).chars().count(), 84);
    }

    #[test]
    fn writes_the_file_and_replaces_only_what_was_picked() {
        let d = dir("write");
        let to = d.join("Eye.ild");
        assert_eq!(write_to(&to, &ask(b"one")), Ok(to.clone()));
        // The save window has asked about replacing by now.
        assert_eq!(write_to(&to, &ask(b"two")), Ok(to.clone()));
        assert_eq!(std::fs::read(&to).unwrap(), b"two");
        assert_eq!(names(&d), ["Eye.ild"], "no leftovers");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_missing_ending_is_added_without_replacing_another_file() {
        let d = dir("ending");
        assert_eq!(write_to(&d.join("v1.2"), &ask(b"new")), Ok(d.join("v1.2.ild")));
        std::fs::write(d.join("Eye.ild"), b"keep").unwrap();
        // The save window asked about "Eye", not about "Eye.ild".
        assert!(write_to(&d.join("Eye"), &ask(b"new")).unwrap_err().contains("already"));
        assert_eq!(std::fs::read(d.join("Eye.ild")).unwrap(), b"keep");
        assert_eq!(write_to(&d.join("LOUD.ILD"), &ask(b"new")), Ok(d.join("LOUD.ILD")));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_failed_write_says_so_and_leaves_no_file() {
        let d = dir("fail");
        assert!(write_to(&d.join("gone").join("Eye.ild"), &ask(b"new")).is_err());
        // A folder has the name: the write fails and the folder stays.
        std::fs::create_dir(d.join("Eye.ild")).unwrap();
        std::fs::write(d.join("Eye.ild").join("in"), b"x").unwrap();
        assert!(write_to(&d.join("Eye.ild"), &ask(b"new")).is_err());
        assert_eq!(names(&d), ["Eye.ild"], "no leftovers");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_suggested_name_is_never_a_windows_device() {
        let name = |n: &str| {
            let m = json!({ "id": 1, "name": n, "kind": "ild", "data": "QQ==" });
            save_ask(&format!("save:{m}")).unwrap().name
        };
        for (n, want) in [("CON", "_CON.ild"), ("nul", "_nul.ild"), ("Com1.take 2", "_Com1.take 2.ild"), ("LPT9 ", "_LPT9.ild"), ("aux .x", "_aux .x.ild")] {
            assert_eq!(name(n), want);
        }
        for n in ["Console", "COM10", "Auxiliary", "com"] {
            assert_eq!(name(n), format!("{n}.ild"));
        }
    }

    #[test]
    fn the_longest_name_a_folder_takes_can_be_written() {
        let d = dir("long");
        let to = d.join(format!("{}.ild", "e".repeat(251)));
        assert_eq!(write_to(&to, &ask(b"new")), Ok(to.clone()));
        assert_eq!(std::fs::read(&to).unwrap(), b"new");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Another program may have put a link where the unfinished file goes.
    #[cfg(unix)]
    #[test]
    fn the_unfinished_file_never_writes_through_a_link() {
        let d = dir("planted");
        std::fs::write(d.join("other"), b"keep").unwrap();
        let pid = std::process::id();
        for part in [format!(".Eye.ild.{pid}.part"), part_name()] {
            std::os::unix::fs::symlink(d.join("other"), d.join(part)).unwrap();
        }
        assert_eq!(write_to(&d.join("Eye.ild"), &ask(b"new")), Ok(d.join("Eye.ild")));
        assert_eq!(std::fs::read(d.join("other")).unwrap(), b"keep");
        assert!(!d.join("Eye.ild").is_symlink());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn replacing_a_link_writes_the_file_it_points_at() {
        let d = dir("link");
        std::fs::create_dir(d.join("show")).unwrap();
        std::fs::write(d.join("show").join("real.ild"), b"old").unwrap();
        std::os::unix::fs::symlink(d.join("show").join("real.ild"), d.join("Eye.ild")).unwrap();
        assert_eq!(write_to(&d.join("Eye.ild"), &ask(b"new")), Ok(d.join("Eye.ild")));
        assert!(d.join("Eye.ild").is_symlink(), "the link stays");
        assert_eq!(std::fs::read(d.join("show").join("real.ild")).unwrap(), b"new");
        assert_eq!(names(&d.join("show")), ["real.ild"], "no leftovers");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn waiting_ends_when_another_thread_answers() {
        use std::sync::{Arc, Mutex};
        use std::task::{Poll, Waker};
        let slot = Arc::new(Mutex::new((None::<u8>, None::<Waker>)));
        let s = slot.clone();
        let answer = std::future::poll_fn(move |cx| {
            let mut g = s.lock().unwrap();
            g.1 = Some(cx.waker().clone());
            g.0.map_or(Poll::Pending, Poll::Ready)
        });
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            let mut g = slot.lock().unwrap();
            g.0 = Some(9);
            g.1.take().unwrap().wake();
        });
        assert_eq!(wait_for(Box::pin(answer)), 9);
    }

    #[test]
    fn the_page_hears_saved_cancelled_or_failed() {
        assert_eq!(reply(7, &Ok(Some("/a/\"b\".ild".into()))), r#"window.LCStudio && LCStudio.saved({"id":7,"path":"/a/\"b\".ild"})"#);
        assert_eq!(reply(7, &Ok(None)), r#"window.LCStudio && LCStudio.saved({"cancelled":true,"id":7})"#);
        assert_eq!(reply(7, &Err("disk full".into())), r#"window.LCStudio && LCStudio.saved({"error":"disk full","id":7})"#);
    }
}
