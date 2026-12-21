//! Video clip library on disk (T198 layout, video items only until T198).
//!
//! ILD and SVG files stay on the existing Clip Player upload path. Converted
//! clips (`.llvclip` / `.preview`) are stored here so a later T198/T217 pass
//! can adopt the same folder, index format and ids.

use crate::clip::Clip;
use crate::sha256::sha256_hex;
use crate::video_clip::{clip_from_bytes, is_video_clip_name};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const INDEX_FORMAT: &str = "lasercube-media";
pub const INDEX_VERSION: u32 = 1;
pub const MAX_ITEMS: usize = 512;
pub const MAX_SOURCE_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub files: Vec<String>,
    pub fps: f32,
    pub playback: String,
    pub frames: usize,
    pub max_points: usize,
    pub warnings: Vec<String>,
    pub created_utc: String,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct IndexFile {
    format: String,
    version: u32,
    items: Vec<MediaItem>,
}

#[derive(Clone, Debug, Serialize)]
pub struct MediaList {
    pub items: Vec<MediaItem>,
    pub dir: String,
    pub used_bytes: u64,
    pub limit_bytes: u64,
}

pub struct MediaLibrary {
    dir: PathBuf,
}

impl MediaLibrary {
    pub fn open(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn list(&self) -> Result<MediaList, String> {
        let items = self.read_index()?;
        let used_bytes = items.iter().map(|i| i.bytes).sum();
        Ok(MediaList {
            items,
            dir: self.dir.display().to_string(),
            used_bytes,
            limit_bytes: MAX_SOURCE_BYTES,
        })
    }

    /// Store converter bytes and return the library item. Same bytes reuse the id.
    pub fn import_video(&self, file_name: &str, bytes: &[u8]) -> Result<MediaItem, String> {
        if !is_video_clip_name(file_name) {
            return Err("only .llvclip and .preview files are stored in the video library".into());
        }
        let clip = clip_from_bytes(file_name, bytes)?;
        fs::create_dir_all(&self.dir).map_err(|e| format!("media dir: {e}"))?;
        let id = sha256_hex(bytes)[..12].to_string();
        let mut items = self.read_index()?;
        if let Some(existing) = items.iter().find(|i| i.id == id) {
            return Ok(existing.clone());
        }
        if items.len() >= MAX_ITEMS {
            return Err(format!("media library is full ({MAX_ITEMS} items)"));
        }
        let used: u64 = items.iter().map(|i| i.bytes).sum();
        let add = bytes.len() as u64;
        if used.saturating_add(add) > MAX_SOURCE_BYTES {
            return Err(format!(
                "media library would exceed {MAX_SOURCE_BYTES} source bytes"
            ));
        }
        let item_dir = self.dir.join(&id).join("source");
        fs::create_dir_all(&item_dir).map_err(|e| format!("media item dir: {e}"))?;
        let stored_name = safe_file_name(file_name);
        atomic_write(&item_dir.join(&stored_name), bytes)?;
        let item = MediaItem {
            id: id.clone(),
            name: clip.name.clone(),
            kind: "Video".into(),
            files: vec![stored_name],
            fps: clip.fps,
            playback: "loop".into(),
            frames: clip.frames.len(),
            max_points: clip.frames.iter().map(Vec::len).max().unwrap_or(0),
            warnings: clip.warnings.clone(),
            created_utc: utc_stamp(),
            bytes: add,
        };
        items.push(item.clone());
        self.write_index(&items)?;
        Ok(item)
    }

    pub fn load_clip(&self, id: &str) -> Result<(MediaItem, Clip), String> {
        let items = self.read_index()?;
        let item = items
            .into_iter()
            .find(|i| i.id == id)
            .ok_or_else(|| format!("media {id} is not in the library"))?;
        let file = item
            .files
            .first()
            .ok_or_else(|| format!("{}: missing source file name", item.name))?;
        let path = self.dir.join(&item.id).join("source").join(file);
        let bytes = fs::read(&path).map_err(|_| format!("Missing: {}", item.name))?;
        let clip = clip_from_bytes(file, &bytes)?;
        Ok((item, clip))
    }

    pub fn delete(&self, id: &str) -> Result<MediaItem, String> {
        let mut items = self.read_index()?;
        let pos = items
            .iter()
            .position(|i| i.id == id)
            .ok_or_else(|| format!("media {id} is not in the library"))?;
        let item = items.remove(pos);
        let item_dir = self.dir.join(&item.id);
        if item_dir.exists() {
            fs::remove_dir_all(&item_dir).map_err(|e| format!("delete {}: {e}", item.name))?;
        }
        self.write_index(&items)?;
        Ok(item)
    }

    fn read_index(&self) -> Result<Vec<MediaItem>, String> {
        let path = self.dir.join("index.json");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read(&path).map_err(|e| format!("read index: {e}"))?;
        match serde_json::from_slice::<IndexFile>(&raw) {
            Ok(idx) if idx.format == INDEX_FORMAT && idx.version == INDEX_VERSION => Ok(idx.items),
            _ => {
                let bad = self
                    .dir
                    .join(format!("index.bad-{}.json", utc_stamp_compact()));
                let _ = fs::rename(&path, &bad);
                Ok(Vec::new())
            }
        }
    }

    fn write_index(&self, items: &[MediaItem]) -> Result<(), String> {
        fs::create_dir_all(&self.dir).map_err(|e| format!("media dir: {e}"))?;
        let idx = IndexFile {
            format: INDEX_FORMAT.into(),
            version: INDEX_VERSION,
            items: items.to_vec(),
        };
        let data = serde_json::to_vec_pretty(&idx).map_err(|e| format!("index json: {e}"))?;
        atomic_write(&self.dir.join("index.json"), &data)
    }
}

/// Resolve the media folder: explicit path, else `LASERCUBE_MEDIA_DIR`, else
/// the per-user app data directory.
pub fn resolve_dir(explicit: Option<&Path>) -> PathBuf {
    if let Some(p) = explicit {
        return p.to_path_buf();
    }
    if let Ok(p) = std::env::var("LASERCUBE_MEDIA_DIR") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    default_dir()
}

pub fn default_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(app) = std::env::var("APPDATA") {
            return PathBuf::from(app).join("lasercube-control").join("media");
        }
    }
    let home = std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".lasercube-control").join("media")
}

fn safe_file_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let cleaned: String = base
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "clip.llvclip".into()
    } else {
        cleaned
    }
}

fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("write dir: {e}"))?;
    let tmp = dir.join(format!(
        ".{}.partial",
        path.file_name().and_then(|s| s.to_str()).unwrap_or("media")
    ));
    {
        let mut f = fs::File::create(&tmp).map_err(|e| format!("temp write: {e}"))?;
        f.write_all(data).map_err(|e| format!("temp write: {e}"))?;
        f.sync_all().map_err(|e| format!("temp sync: {e}"))?;
    }
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("commit {}: {e}", path.display())
    })
}

fn utc_stamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("{secs}")
}

fn utc_stamp_compact() -> String {
    utc_stamp()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_clip::fixture_llvclip;

    fn temp_lib() -> (tempfile_dir::TempDir, MediaLibrary) {
        let dir = tempfile_dir::TempDir::new();
        let lib = MediaLibrary::open(dir.path().to_path_buf());
        (dir, lib)
    }

    #[test]
    fn import_is_idempotent_and_survives_reopen() {
        let (dir, lib) = temp_lib();
        let bytes = fixture_llvclip();
        let a = lib.import_video("logo.llvclip", &bytes).unwrap();
        let b = lib.import_video("logo.llvclip", &bytes).unwrap();
        assert_eq!(a.id, b.id);
        let again = MediaLibrary::open(dir.path().to_path_buf());
        let list = again.list().unwrap();
        assert_eq!(list.items.len(), 1);
        let (_item, clip) = again.load_clip(&a.id).unwrap();
        assert_eq!(clip.frames.len(), 2);
        assert_eq!(clip.name, "logo");
    }

    #[test]
    fn corrupt_index_is_moved_aside() {
        let (_dir, lib) = temp_lib();
        fs::create_dir_all(lib.dir()).unwrap();
        fs::write(lib.dir().join("index.json"), b"{nope").unwrap();
        let list = lib.list().unwrap();
        assert!(list.items.is_empty());
        let moved = fs::read_dir(lib.dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().starts_with("index.bad-"));
        assert!(moved);
    }

    #[test]
    fn delete_removes_the_item() {
        let (_dir, lib) = temp_lib();
        let item = lib
            .import_video("logo.llvclip", &fixture_llvclip())
            .unwrap();
        lib.delete(&item.id).unwrap();
        assert!(lib.list().unwrap().items.is_empty());
        assert!(lib.load_clip(&item.id).is_err());
    }
}

/// Tiny temp dir helper so media tests do not need an extra crate.
#[cfg(test)]
mod tempfile_dir {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    static N: AtomicU64 = AtomicU64::new(0);

    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            let n = N.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("lc-media-{}-{}", std::process::id(), n));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
