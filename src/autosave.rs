//! Show autosave: a copy of the running show on disk, offered back at the next
//! start.
//!
//! Pads, zones, masks, dimmer and timeline used to live in memory until the
//! operator saved a `.lcc` file, so a crash lost them. A thread writes the
//! current show here when it changes. At start the last session's copy is set
//! aside and offered; it is never loaded without the operator's say, and
//! restoring goes through `load_show`, which blacks out and disarms.
//!
//! Files (in `<media dir>/autosave/`, next to the clips the pads refer to):
//! `current.lcc` is this session, `previous.lcc` the one on offer and
//! `older.lcc` the one before, or an offer the operator turned down.

use crate::showfile::ShowFile;
use serde::Serialize;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub const PERIOD: Duration = Duration::from_secs(2);
const CURRENT: &str = "current.lcc";
const PREVIOUS: &str = "previous.lcc";
const OLDER: &str = "older.lcc";

/// What the console shows before the operator decides.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Offer {
    /// When it was last written, ms since the epoch.
    pub saved_ms: u64,
    pub cues: usize,
    pub keep_out_masks: usize,
    pub timeline_entries: usize,
    pub dimmer: f32,
}

pub struct Autosave {
    dir: PathBuf,
    /// The show as last written (or as the engine started), without its stamp.
    last: ShowFile,
    offer: Option<(Offer, ShowFile)>,
    error: Option<String>,
}

/// The show without the parts that change by themselves or do not count as work.
fn settings_only(show: &ShowFile) -> ShowFile {
    ShowFile { name: String::new(), saved_utc: String::new(), active_cue: 0, ..show.clone() }
}

fn same(a: &ShowFile, b: &ShowFile) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

fn read(path: &Path) -> Result<(Offer, ShowFile), String> {
    let show = ShowFile::parse(&fs::read(path).map_err(|e| e.to_string())?)?;
    let saved_ms = fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_millis() as u64);
    let offer = Offer {
        saved_ms,
        cues: show.cues.len(),
        keep_out_masks: show.safety.keep_out_masks.len(),
        timeline_entries: show.timecode_cues.len(),
        dimmer: show.safety.brightness_cap,
    };
    Ok((offer, show))
}

impl Autosave {
    /// Set the last session's copy aside and offer it if it holds any change
    /// from `fresh`, the show this engine started with. The second value is a
    /// notice for the session log.
    pub fn open(dir: PathBuf, fresh: ShowFile) -> (Self, Option<String>) {
        let mut notice = None;
        let rotate = || -> io::Result<()> {
            if dir.join(CURRENT).exists() {
                if dir.join(PREVIOUS).exists() {
                    fs::rename(dir.join(PREVIOUS), dir.join(OLDER))?;
                }
                fs::rename(dir.join(CURRENT), dir.join(PREVIOUS))?;
            }
            Ok(())
        };
        if let Err(e) = rotate() {
            notice = Some(format!("Autosave: the last session's copy could not be set aside: {e}"));
        }
        let path = dir.join(PREVIOUS);
        let offer = if path.exists() {
            match read(&path) {
                Ok(o) if same(&settings_only(&o.1), &settings_only(&fresh)) => None,
                Ok(o) => Some(o),
                Err(e) => {
                    notice = Some(format!("Autosave from the last session cannot be read: {e}"));
                    None
                }
            }
        } else {
            None
        };
        (Self { dir, last: fresh, offer, error: None }, notice)
    }

    pub fn offer(&self) -> Option<Offer> {
        self.offer.as_ref().map(|o| o.0.clone())
    }

    /// The show on offer.
    pub fn offered_show(&self) -> Option<ShowFile> {
        self.offer.as_ref().map(|o| o.1.clone())
    }

    /// The operator restored the offer: it is the running show from here on.
    pub fn restored(&mut self) {
        self.offer = None;
    }

    /// The operator turned the offer down. The file is kept as `older.lcc`.
    pub fn dismiss(&mut self) -> Result<(), String> {
        if self.offer.is_some() {
            fs::rename(self.dir.join(PREVIOUS), self.dir.join(OLDER)).map_err(|e| e.to_string())?;
            self.offer = None;
        }
        Ok(())
    }

    /// Write `show` if it changed. Returns a message the first time a write
    /// fails, and one when writing works again.
    pub fn save(&mut self, show: ShowFile) -> Option<String> {
        let unstamped = ShowFile { saved_utc: String::new(), ..show.clone() };
        let before = ShowFile { saved_utc: String::new(), ..self.last.clone() };
        if same(&unstamped, &before) {
            return None;
        }
        let written = serde_json::to_vec_pretty(&show)
            .map_err(|e| e.to_string())
            .and_then(|b| crate::media::atomic_write(&self.dir.join(CURRENT), &b));
        match written {
            Ok(()) => {
                self.last = show;
                self.error.take().map(|_| "Autosave works again".to_string())
            }
            Err(e) => {
                let first = self.error.is_none();
                self.error = Some(e.clone());
                first.then(|| format!("Autosave failed, save the show yourself: {e}"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::AppState;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new() -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!("lc-autosave-{}-{n}", std::process::id()));
            fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn show(dimmer: f32) -> ShowFile {
        let s = AppState::with_camera(false, 0, Box::new(crate::live::NoCamera));
        s.safety.set_dimmer(dimmer);
        s.export_show("", "")
    }

    #[test]
    fn a_changed_show_is_offered_once_and_kept_when_turned_down() {
        let tmp = Tmp::new();
        let dir = tmp.0.join("autosave");
        let (mut a, _) = Autosave::open(dir.clone(), show(0.1));
        assert!(a.offer().is_none());
        a.save(show(0.1));
        assert!(!dir.exists(), "an untouched show writes nothing");
        a.save(show(0.35));

        // A crash: no goodbye, just a new start.
        let (mut b, _) = Autosave::open(dir.clone(), show(0.1));
        assert!((b.offer().unwrap().dimmer - 0.35).abs() < 1e-6);
        // Ignored through another start, it is still on offer.
        let (c, _) = Autosave::open(dir.clone(), show(0.1));
        assert!(c.offer().is_some());
        b.dismiss().unwrap();
        assert!(dir.join(OLDER).exists());
        assert!(Autosave::open(dir, show(0.1)).0.offer().is_none());
    }

    #[test]
    fn work_done_with_an_offer_open_does_not_overwrite_the_offer() {
        let tmp = Tmp::new();
        let dir = tmp.0.clone();
        Autosave::open(dir.clone(), show(0.1)).0.save(show(0.35));
        let (mut b, _) = Autosave::open(dir.clone(), show(0.1));
        b.save(show(0.2));
        assert!((read(&dir.join(PREVIOUS)).unwrap().0.dimmer - 0.35).abs() < 1e-6);
        let (c, _) = Autosave::open(dir.clone(), show(0.1));
        assert!((c.offer().unwrap().dimmer - 0.2).abs() < 1e-6);
        assert!((read(&dir.join(OLDER)).unwrap().0.dimmer - 0.35).abs() < 1e-6);
    }

    #[test]
    fn an_unreadable_copy_and_a_failed_write_are_reported_once() {
        let tmp = Tmp::new();
        fs::write(tmp.0.join(CURRENT), "{nope").unwrap();
        let (a, note) = Autosave::open(tmp.0.clone(), show(0.1));
        assert!(a.offer().is_none() && note.unwrap().contains("cannot be read"));

        let blocked = tmp.0.join("file");
        fs::write(&blocked, "x").unwrap();
        let (mut b, _) = Autosave::open(blocked.join("autosave"), show(0.1));
        assert!(b.save(show(0.2)).unwrap().contains("Autosave failed"));
        assert!(b.save(show(0.3)).is_none());
    }
}
