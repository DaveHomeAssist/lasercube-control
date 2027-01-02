//! Media library on disk (T198, spec `media-picker-and-svg-motion-spec-v2.md` 4).
//!
//! ```text
//! <media dir>/
//!   index.json              { "format": "lasercube-media", "version": 1, "items": [...] }
//!   <id>/source/<file>      original bytes; the truth
//!   <id>/recipe.json        motion items only (T204): what the drawing does
//!   <id>/frames.bin         baked frames; a cache, rebuilt from source when stale
//! ```
//!
//! An item is one `.ild` or `.svg` file, a numbered sequence, a converted
//! video clip, or an SVG with a motion recipe. Its id comes from the source bytes, so importing the same files
//! twice gives the same item. A text clip (T256) keeps the id it was made with
//! when its words change, so pads and show files stay pointed at it. Everything here runs on an HTTP worker, never on
//! the frame-build path: pads play the decoded [`Clip`] the engine holds.

use crate::clip::{load_files, sanitize_fps, sequence_name, sort_sequence, Clip, ClipOptions, Framing, Playback, SourceFile};
use crate::motion::{self, MotionRecipe};
use crate::sha256::sha256_hex;
use crate::text_clip::{self, is_text_clip_name};
use crate::video_clip::{clip_from_bytes, is_video_clip_name};
use laser_dac::LaserPoint;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

pub const INDEX_FORMAT: &str = "lasercube-media";
pub const INDEX_VERSION: u32 = 1;
pub const MAX_ITEMS: usize = 512;
/// Room for a few hundred video clips (a busy 10 s clip is about 3 MB).
pub const MAX_SOURCE_BYTES: u64 = 1024 * 1024 * 1024;
pub const MAX_NAME: usize = 40;
const ID_LEN: usize = 12;
/// Decoded items kept for repeated reads (picker preview and thumbnails).
const RECENT: usize = 4;

const FRAMES_MAGIC: &[u8; 4] = b"LCFB";
const FRAMES_VERSION: u32 = 1;
/// Bump whenever the `.ild`, `.svg` or video readers, or the SVG renderer,
/// give different frames for the same file: every cached item is then baked
/// again from its source on next use.
pub const PARSER_VERSION: u32 = 2;

/// What a cue pad and a show file hold. The name lets a show say which item
/// is missing on a machine that does not have it.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MediaRef {
    pub id: String,
    pub name: String,
}

impl MediaRef {
    /// Check a reference read from a file.
    pub fn validated(self) -> Result<MediaRef, String> {
        if !valid_id(&self.id) {
            return Err(format!("media id '{}' is not {ID_LEN} hex digits", self.id));
        }
        let name = clean_name(&self.name).unwrap_or_else(|_| self.id.clone());
        Ok(MediaRef { id: self.id, name })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct MediaItem {
    pub id: String,
    pub name: String,
    /// `Ild`, `IldSeq`, `Svg`, `SvgSeq`, `Video`, `Text` or
    /// `Motion`. A string, so an index
    /// written by a newer build with more kinds still loads here.
    pub kind: String,
    /// Source file names in play order.
    pub files: Vec<String>,
    pub fps: f32,
    pub playback: Playback,
    #[serde(default)]
    pub framing: Framing,
    pub frames: usize,
    pub max_points: usize,
    pub warnings: Vec<String>,
    pub created_utc: String,
    pub bytes: u64,
    /// Goes up each time a text clip is changed: same item, new frames.
    #[serde(default)]
    pub rev: u32,
}

impl MediaItem {
    pub fn media_ref(&self) -> MediaRef {
        MediaRef { id: self.id.clone(), name: self.name.clone() }
    }
}

/// `None` keeps the default: file name, 25 fps (or the converter's rate), and
/// Loop (or the mode the converter wrote).
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    pub name: Option<String>,
    pub fps: Option<f32>,
    pub playback: Option<Playback>,
    pub framing: Framing,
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

type Frames = Arc<Vec<Vec<LaserPoint>>>;

pub struct MediaLibrary {
    dir: PathBuf,
    max_items: usize,
    max_bytes: u64,
    recent: RefCell<Vec<(String, Frames)>>,
    notices: RefCell<Vec<String>>,
}

impl MediaLibrary {
    pub fn open(dir: PathBuf) -> Self {
        Self {
            dir,
            max_items: MAX_ITEMS,
            max_bytes: MAX_SOURCE_BYTES,
            recent: RefCell::default(),
            notices: RefCell::default(),
        }
    }

    #[cfg(test)]
    fn with_limits(mut self, max_items: usize, max_bytes: u64) -> Self {
        self.max_items = max_items;
        self.max_bytes = max_bytes;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Things the operator should hear about once (a moved-aside index).
    pub fn take_notices(&self) -> Vec<String> {
        self.notices.take()
    }

    pub fn list(&self) -> Result<MediaList, String> {
        let items = self.read_index()?;
        let used_bytes = items.iter().map(|i| i.bytes).sum();
        Ok(MediaList {
            items,
            dir: self.dir.display().to_string(),
            used_bytes,
            limit_bytes: self.max_bytes,
        })
    }

    /// Store files as one item. The same files (and framing) give the item
    /// that is already there, with its name and settings untouched.
    pub fn import(&self, files: Vec<SourceFile>, opts: &ImportOptions) -> Result<(MediaItem, Clip), String> {
        let baked = bake(files, opts.framing)?;
        let mut items = self.read_index()?;
        if let Some(item) = items.iter().find(|i| i.id == baked.id).cloned() {
            if item.rev > 0 {
                // Changed since: the first version must not come back.
                return self.load(&item.id);
            }
            // Repairs an item whose files were lost.
            self.write_source(&baked)?;
            let clip = item_clip(&item, baked.clip.frames.clone());
            return Ok((item, clip));
        }
        self.check_room(&items, baked.bytes())?;
        let item = baked.item(opts)?;
        self.write_source(&baked)?;
        self.write_frames(&item.id, &baked.clip.frames);
        items.push(item.clone());
        self.write_index(&items)?;
        let clip = item_clip(&item, baked.clip.frames);
        Ok((item, clip))
    }

    fn check_room(&self, items: &[MediaItem], bytes: u64) -> Result<(), String> {
        if items.len() >= self.max_items {
            let s = if self.max_items == 1 { "" } else { "s" };
            return Err(format!("media library is full (limit {} item{s}); delete some first", self.max_items));
        }
        let used: u64 = items.iter().map(|i| i.bytes).sum();
        if used.saturating_add(bytes) > self.max_bytes {
            let limit = if self.max_bytes >= 1024 * 1024 {
                format!("{} MiB", self.max_bytes / (1024 * 1024))
            } else {
                format!("{} bytes", self.max_bytes)
            };
            return Err(format!("media library has no room for this (limit {limit} of source files); delete some first"));
        }
        Ok(())
    }

    /// Store a baked motion. The same drawing and recipe give the item that is
    /// already there; another recipe gives another item, so pads keep the one
    /// they have until they are pointed at the new one.
    pub fn add_motion(&self, file: SourceFile, recipe: &MotionRecipe, baked: motion::Baked, name: &str) -> Result<(MediaItem, Clip), String> {
        let recipe = serde_json::to_vec_pretty(recipe).map_err(|e| format!("motion recipe: {e}"))?;
        let mut keyed = file.bytes.clone();
        keyed.push(0);
        keyed.extend_from_slice(&recipe);
        let id = sha256_hex(&keyed)[..ID_LEN].to_string();
        let mut items = self.read_index()?;
        let bytes = (file.bytes.len() + recipe.len()) as u64;
        let there = items.iter().find(|i| i.id == id).cloned();
        if there.is_none() {
            self.check_room(&items, bytes)?;
        }
        let frames = Arc::new(baked.frames);
        let item = there.clone().unwrap_or(MediaItem {
            id: id.clone(),
            name: clean_name(name)?,
            kind: "Motion".into(),
            files: vec![file.name.clone()],
            fps: baked.fps,
            playback: baked.playback,
            framing: Framing::Content,
            frames: frames.len(),
            max_points: frames.iter().map(Vec::len).max().unwrap_or(0),
            warnings: baked.warnings,
            created_utc: utc_stamp(),
            bytes,
            rev: 0,
        });
        // Also for an item that is there: repairs one whose files were lost.
        let dir = self.dir.join(&id);
        atomic_write(&dir.join("source").join(stored_name(0, 1, &item.files[0])), &file.bytes)?;
        atomic_write(&dir.join("recipe.json"), &recipe)?;
        self.write_frames(&id, &frames);
        if there.is_none() {
            items.push(item.clone());
            self.write_index(&items)?;
        }
        let clip = item_clip(&item, frames);
        Ok((item, clip))
    }

    /// The drawing of an item and the recipe it was baked with (a new one for
    /// a plain SVG), to open in the motion editor.
    pub fn motion_source(&self, id: &str) -> Result<(MediaItem, SourceFile, MotionRecipe), String> {
        let item = self.find(id)?;
        let recipe = match item.kind.as_str() {
            "Svg" => MotionRecipe::default(),
            "Motion" => {
                let raw = fs::read(self.dir.join(id).join("recipe.json")).map_err(|_| format!("Missing: the recipe of {}", item.name))?;
                MotionRecipe::from_json(&raw)?
            }
            _ => return Err(format!("{} is not an SVG or a motion clip", item.name)),
        };
        let file = self.read_source(&item)?.remove(0);
        Ok((item, file, recipe))
    }

    /// An item and its frames, from the cache or baked again from source.
    pub fn load(&self, id: &str) -> Result<(MediaItem, Clip), String> {
        let mut item = self.find(id)?;
        let hit = self.recent.borrow().iter().find(|(i, _)| i == id).map(|(_, f)| f.clone());
        if let Some(frames) = hit {
            let clip = item_clip(&item, frames);
            return Ok((item, clip));
        }
        let cached = fs::read(self.frames_path(id)).ok().and_then(|b| decode_frames(&b));
        let frames = match cached {
            Some(frames) => Arc::new(frames),
            None => {
                let clip = if item.kind == "Motion" {
                    let (_, file, recipe) = self.motion_source(id)?;
                    let baked = motion::bake(svg_text(&file)?, &recipe, crate::safety::DEFAULT_MAX_PPS)?;
                    // The warnings stay the ones from the day it was made: they
                    // include a dry run with that day's safety settings.
                    item_clip(&item, Arc::new(baked.frames))
                } else {
                    decode(self.read_source(&item)?, item.framing)?
                };
                self.write_frames(id, &clip.frames);
                let (frames, max_points) = counts(&clip);
                if (item.frames, item.max_points) != (frames, max_points) || item.warnings != clip.warnings {
                    item = self.update(id, |i| {
                        (i.frames, i.max_points) = (frames, max_points);
                        i.warnings = clip.warnings.clone();
                    })?;
                }
                clip.frames
            }
        };
        {
            let mut recent = self.recent.borrow_mut();
            recent.truncate(RECENT - 1);
            recent.insert(0, (id.to_string(), frames.clone()));
        }
        let clip = item_clip(&item, frames);
        Ok((item, clip))
    }

    /// The recipe of a text clip.
    pub fn text_recipe(&self, id: &str) -> Result<text_clip::Recipe, String> {
        let item = self.find(id)?;
        if item.kind != "Text" {
            return Err(format!("{} is not a text clip", item.name));
        }
        text_clip::recipe_from_bytes(&self.read_source(&item)?[0].bytes)
    }

    /// Give a text clip new words or a new look. Its id, rate and playback
    /// mode stay.
    pub fn change_text(&self, id: &str, recipe: &text_clip::Recipe, name: &str) -> Result<(MediaItem, Clip), String> {
        let name = clean_name(name)?;
        let old = self.find(id)?;
        self.text_recipe(id)?;
        let clip = text_clip::bake(recipe)?;
        let bytes = text_clip::to_bytes(recipe, id)?;
        // No cache first: a crash in between must not leave the old frames
        // standing for the new words.
        if let Err(e) = fs::remove_file(self.frames_path(id)) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(format!("replace {}: {e}", old.name));
            }
        }
        self.recent.borrow_mut().retain(|(i, _)| i != id);
        atomic_write(&self.dir.join(id).join("source").join(stored_name(0, 1, &old.files[0])), &bytes)?;
        self.write_frames(id, &clip.frames);
        let item = self.update(id, |i| {
            i.name = name;
            (i.frames, i.max_points) = counts(&clip);
            i.warnings = clip.warnings.clone();
            i.bytes = bytes.len() as u64;
            i.rev += 1;
        })?;
        let clip = item_clip(&item, clip.frames);
        Ok((item, clip))
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<MediaItem, String> {
        let name = clean_name(name)?;
        self.update(id, |i| i.name = name)
    }

    pub fn set_settings(&self, id: &str, fps: Option<f32>, playback: Option<Playback>) -> Result<MediaItem, String> {
        self.update(id, |i| {
            i.fps = fps.map_or(i.fps, sanitize_fps);
            i.playback = playback.unwrap_or(i.playback);
        })
    }

    pub fn delete(&self, id: &str) -> Result<MediaItem, String> {
        let mut items = self.read_index()?;
        let pos = items.iter().position(|i| i.id == id).ok_or_else(|| not_here(id))?;
        let item = items.remove(pos);
        // Index first: a crash in between leaves unused files, not an entry
        // with nothing behind it.
        self.write_index(&items)?;
        self.recent.borrow_mut().retain(|(i, _)| i != id);
        let item_dir = self.dir.join(&item.id);
        if item_dir.exists() {
            fs::remove_dir_all(&item_dir).map_err(|e| format!("delete {}: {e}", item.name))?;
        }
        Ok(item)
    }

    fn find(&self, id: &str) -> Result<MediaItem, String> {
        self.read_index()?.into_iter().find(|i| i.id == id).ok_or_else(|| not_here(id))
    }

    fn update(&self, id: &str, edit: impl FnOnce(&mut MediaItem)) -> Result<MediaItem, String> {
        let mut items = self.read_index()?;
        let item = items.iter_mut().find(|i| i.id == id).ok_or_else(|| not_here(id))?;
        edit(item);
        let item = item.clone();
        self.write_index(&items)?;
        Ok(item)
    }

    fn frames_path(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("frames.bin")
    }

    /// Best effort: without a cache the item is baked again next time.
    fn write_frames(&self, id: &str, frames: &[Vec<LaserPoint>]) {
        if let Err(e) = atomic_write(&self.frames_path(id), &encode_frames(frames)) {
            log::warn!("media cache for {id} not written: {e}");
        }
    }

    fn write_source(&self, baked: &Baked) -> Result<(), String> {
        let dir = self.dir.join(&baked.id).join("source");
        let n = baked.files.len();
        for (i, f) in baked.files.iter().enumerate() {
            let path = dir.join(stored_name(i, n, &f.name));
            if fs::metadata(&path).is_ok_and(|m| m.len() == f.bytes.len() as u64) {
                continue;
            }
            atomic_write(&path, &f.bytes)?;
        }
        Ok(())
    }

    fn read_source(&self, item: &MediaItem) -> Result<Vec<SourceFile>, String> {
        let dir = self.dir.join(&item.id).join("source");
        let n = item.files.len();
        item.files
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let bytes = fs::read(dir.join(stored_name(i, n, name))).map_err(|_| format!("Missing: {}", item.name))?;
                Ok(SourceFile { name: name.clone(), bytes })
            })
            .collect()
    }

    fn read_index(&self) -> Result<Vec<MediaItem>, String> {
        let path = self.dir.join("index.json");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let raw = fs::read(&path).map_err(|e| format!("read index: {e}"))?;
        match serde_json::from_slice::<IndexFile>(&raw) {
            Ok(idx) if idx.format == INDEX_FORMAT && idx.version == INDEX_VERSION => {
                Ok(idx.items.into_iter().filter(|i| valid_id(&i.id)).collect())
            }
            _ => {
                let name = format!("index.bad-{}.json", utc_stamp());
                fs::rename(&path, self.dir.join(&name)).map_err(|e| format!("media index is unreadable and could not be moved: {e}"))?;
                self.notices
                    .borrow_mut()
                    .push(format!("Media index was unreadable: moved to {name}, library starts empty"));
                Ok(Vec::new())
            }
        }
    }

    fn write_index(&self, items: &[MediaItem]) -> Result<(), String> {
        let idx = IndexFile {
            format: INDEX_FORMAT.into(),
            version: INDEX_VERSION,
            items: items.to_vec(),
        };
        let data = serde_json::to_vec_pretty(&idx).map_err(|e| format!("index json: {e}"))?;
        atomic_write(&self.dir.join("index.json"), &data)
    }
}

/// An item that is not stored: for files the library had no room for.
pub fn bake_unsaved(files: Vec<SourceFile>, opts: &ImportOptions) -> Result<(MediaItem, Clip), String> {
    let baked = bake(files, opts.framing)?;
    let item = baked.item(opts)?;
    let clip = item_clip(&item, baked.clip.frames);
    Ok((item, clip))
}

/// Source files in play order with their id and frames.
struct Baked {
    id: String,
    files: Vec<SourceFile>,
    clip: Clip,
}

impl Baked {
    fn bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes.len() as u64).sum()
    }

    fn item(&self, opts: &ImportOptions) -> Result<MediaItem, String> {
        let video = is_video_clip_name(&self.files[0].name);
        let default_name = if video || is_text_clip_name(&self.files[0].name) { self.clip.name.clone() } else { sequence_name(&self.files) };
        let (frames, max_points) = counts(&self.clip);
        Ok(MediaItem {
            id: self.id.clone(),
            name: clean_name(opts.name.as_deref().unwrap_or(&default_name))?,
            kind: kind_of(&self.files).into(),
            files: self.files.iter().map(|f| f.name.clone()).collect(),
            // A video clip plays at the rate it was converted for.
            fps: if video { self.clip.fps } else { opts.fps.map_or(self.clip.fps, sanitize_fps) },
            playback: opts.playback.unwrap_or(self.clip.playback),
            framing: self.clip.framing,
            frames,
            max_points,
            warnings: self.clip.warnings.clone(),
            created_utc: utc_stamp(),
            bytes: self.bytes(),
            rev: 0,
        })
    }
}

fn bake(mut files: Vec<SourceFile>, framing: Framing) -> Result<Baked, String> {
    if files.is_empty() {
        return Err("No files selected".into());
    }
    sort_sequence(&mut files);
    let clip = decode(files.clone(), framing)?;
    Ok(Baked { id: media_id(&files, clip.framing), files, clip })
}

fn decode(files: Vec<SourceFile>, framing: Framing) -> Result<Clip, String> {
    if files.len() == 1 && is_video_clip_name(&files[0].name) {
        // Straight from the reader, which keeps the converter's playback mode.
        return clip_from_bytes(&files[0].name, &files[0].bytes);
    }
    if files.iter().any(|f| is_text_clip_name(&f.name)) {
        let [one] = &files[..] else { return Err("Import one text clip at a time".into()) };
        return text_clip::clip_from_bytes(&one.bytes).map_err(|e| format!("{}: {e}", one.name));
    }
    // Framing only means something for .svg.
    let framing = if files.iter().any(|f| is_svg(&f.name)) { framing } else { Framing::Content };
    load_files(files, ClipOptions { framing, ..ClipOptions::default() })
}

/// First 12 hex digits of SHA-256 over the source: the bytes of a single file,
/// or each name, length and bytes of a sequence. Page framing bakes different
/// frames, so it is part of the id too.
fn media_id(files: &[SourceFile], framing: Framing) -> String {
    let mut data = Vec::new();
    if let ([one], Framing::Content) = (files, framing) {
        return sha256_hex(&one.bytes)[..ID_LEN].to_string();
    }
    for f in files {
        data.extend_from_slice(f.name.as_bytes());
        data.push(0);
        data.extend_from_slice(&(f.bytes.len() as u64).to_le_bytes());
        data.extend_from_slice(&f.bytes);
    }
    if framing == Framing::Viewbox {
        data.extend_from_slice(b"viewbox");
    }
    sha256_hex(&data)[..ID_LEN].to_string()
}

/// The text of an SVG source file.
pub fn svg_text(file: &SourceFile) -> Result<&str, String> {
    if !is_svg(&file.name) {
        return Err(format!("{}: motion needs one .svg file", file.name));
    }
    std::str::from_utf8(&file.bytes).map_err(|_| format!("{}: not UTF-8 text", file.name))
}

fn is_svg(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".svg")
}

fn kind_of(files: &[SourceFile]) -> &'static str {
    let first = &files[0].name;
    match (files.len(), files.iter().any(|f| is_svg(&f.name))) {
        (1, _) if is_video_clip_name(first) => "Video",
        (1, _) if is_text_clip_name(first) => "Text",
        (1, true) => "Svg",
        (1, false) => "Ild",
        (_, true) => "SvgSeq",
        (_, false) => "IldSeq",
    }
}

fn item_clip(item: &MediaItem, frames: Frames) -> Clip {
    Clip {
        name: item.name.clone(),
        frames,
        fps: sanitize_fps(item.fps),
        files: item.files.len(),
        warnings: item.warnings.clone(),
        playback: item.playback,
        framing: item.framing,
        ilda: crate::clip::has_ilda(item.files.iter()),
    }
}

fn counts(clip: &Clip) -> (usize, usize) {
    (clip.frames.len(), clip.frames.iter().map(Vec::len).max().unwrap_or(0))
}

fn not_here(id: &str) -> String {
    format!("media {id} is not in the library")
}

fn valid_id(id: &str) -> bool {
    id.len() == ID_LEN && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Trim, drop control characters and cut at [`MAX_NAME`] characters.
fn clean_name(name: &str) -> Result<String, String> {
    let kept: String = name.chars().filter(|c| !c.is_control()).collect();
    let cut: String = kept.trim().chars().take(MAX_NAME).collect();
    let cut = cut.trim_end();
    if cut.is_empty() {
        return Err("media name is empty".into());
    }
    Ok(cut.to_string())
}

/// File name on disk. Files of a sequence carry their position, so two names
/// that look alike once made safe stay two files.
fn stored_name(index: usize, count: usize, name: &str) -> String {
    let safe = safe_file_name(name);
    if count == 1 {
        safe
    } else {
        format!("{index:04}-{safe}")
    }
}

/// `frames.bin`: magic, cache version, parser version, frame count, then per
/// frame a point count and `x y r g b intensity` per point, little-endian.
fn encode_frames(frames: &[Vec<LaserPoint>]) -> Vec<u8> {
    let points: usize = frames.iter().map(Vec::len).sum();
    let mut out = Vec::with_capacity(16 + frames.len() * 4 + points * 16);
    out.extend_from_slice(FRAMES_MAGIC);
    for n in [FRAMES_VERSION, PARSER_VERSION, frames.len() as u32] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    // The parser version sits at byte 8.
    for frame in frames {
        out.extend_from_slice(&(frame.len() as u32).to_le_bytes());
        for p in frame {
            out.extend_from_slice(&p.x.to_le_bytes());
            out.extend_from_slice(&p.y.to_le_bytes());
            for c in [p.r, p.g, p.b, p.intensity] {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
    }
    out
}

/// `None` for anything that is not a whole, current cache file.
fn decode_frames(data: &[u8]) -> Option<Vec<Vec<LaserPoint>>> {
    fn u32_at(rest: &mut &[u8]) -> Option<u32> {
        let (head, tail) = rest.split_first_chunk::<4>()?;
        *rest = tail;
        Some(u32::from_le_bytes(*head))
    }
    let mut rest = data.strip_prefix(FRAMES_MAGIC)?;
    if u32_at(&mut rest)? != FRAMES_VERSION || u32_at(&mut rest)? != PARSER_VERSION {
        return None;
    }
    let count = u32_at(&mut rest)? as usize;
    let mut frames = Vec::new();
    for _ in 0..count {
        let n = u32_at(&mut rest)? as usize;
        let (body, tail) = rest.split_at_checked(n.checked_mul(16)?)?;
        rest = tail;
        let mut frame = Vec::with_capacity(n);
        for b in body.as_chunks::<16>().0 {
            let f = |i: usize| f32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
            let c = |i: usize| u16::from_le_bytes([b[i], b[i + 1]]);
            let (x, y) = (f(0), f(4));
            if !x.is_finite() || !y.is_finite() {
                return None;
            }
            frame.push(LaserPoint::new(x, y, c(8), c(10), c(12), c(14)));
        }
        frames.push(frame);
    }
    (rest.is_empty() && !frames.is_empty()).then_some(frames)
}

/// At most `max` points of a frame for a small preview. The ends of every lit
/// and blanked run are kept first, so separate strokes are not joined up.
pub fn down_sample(frame: &[LaserPoint], max: usize) -> Vec<LaserPoint> {
    if frame.len() <= max {
        return frame.to_vec();
    }
    let lit = |i: usize| crate::safety::is_lit(&frame[i]);
    let last = frame.len() - 1;
    let edge = |i: usize| i == 0 || i == last || lit(i) != lit(i - 1) || lit(i) != lit(i + 1);
    let edges = (0..frame.len()).filter(|&i| edge(i)).count();
    let every = |n: usize, spare: usize| if spare == 0 { usize::MAX } else { n.div_ceil(spare) };
    if edges > max {
        return frame.iter().step_by(every(frame.len(), max)).copied().collect();
    }
    let step = every(frame.len() - edges, max - edges);
    let mut inner = 0usize;
    let mut out = Vec::with_capacity(max);
    for (i, p) in frame.iter().enumerate() {
        if edge(i) {
            out.push(*p);
        } else {
            inner += 1;
            if inner.is_multiple_of(step) {
                out.push(*p);
            }
        }
    }
    out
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

pub(crate) fn atomic_write(path: &Path, data: &[u8]) -> Result<(), String> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::video_clip::fixture_llvclip;

    fn temp_lib() -> (tempfile_dir::TempDir, MediaLibrary) {
        let dir = tempfile_dir::TempDir::new();
        let lib = MediaLibrary::open(dir.path().to_path_buf());
        (dir, lib)
    }

    fn file(name: &str, bytes: &[u8]) -> SourceFile {
        SourceFile { name: name.into(), bytes: bytes.to_vec() }
    }

    /// The stroke's blue channel carries `n`, so tests can see the play order.
    fn svg(name: &str, n: u32) -> SourceFile {
        file(name, format!(r##"<svg viewBox="0 0 400 400"><line x1="{n}" y1="0" x2="{}" y2="50" stroke="#ff00{n:02x}"/></svg>"##, n + 40).as_bytes())
    }

    fn import(lib: &MediaLibrary, files: Vec<SourceFile>) -> MediaItem {
        lib.import(files, &ImportOptions::default()).unwrap().0
    }

    type PointBits = (u32, u32, u16, u16, u16, u16);
    fn bits(frames: &[Vec<LaserPoint>]) -> Vec<Vec<PointBits>> {
        frames
            .iter()
            .map(|f| f.iter().map(|p| (p.x.to_bits(), p.y.to_bits(), p.r, p.g, p.b, p.intensity)).collect())
            .collect()
    }

    fn frames_bin(lib: &MediaLibrary, id: &str) -> PathBuf {
        lib.dir().join(id).join("frames.bin")
    }

    #[test]
    fn video_import_is_idempotent_and_survives_reopen() {
        let (dir, lib) = temp_lib();
        let bytes = fixture_llvclip();
        let a = import(&lib, vec![file("logo.llvclip", &bytes)]);
        let b = import(&lib, vec![file("logo.llvclip", &bytes)]);
        assert_eq!(a.id, b.id);
        assert_eq!((a.kind.as_str(), a.name.as_str(), a.fps), ("Video", "logo", 10.0));
        let again = MediaLibrary::open(dir.path().to_path_buf());
        assert_eq!(again.list().unwrap().items.len(), 1);
        let (_item, clip) = again.load(&a.id).unwrap();
        assert_eq!(clip.frames.len(), 2);
        assert_eq!(clip.name, "logo");
    }

    #[test]
    fn a_motion_item_is_kept_with_its_recipe_and_baked_again_from_it() {
        let (dir, lib) = temp_lib();
        let recipe = |to: f64| MotionRecipe::from_json(format!(r#"{{"format":"lasercube-motion","version":1,"playback":"hold","tracks":[{{"kind":"draw_on","from_s":0,"to_s":{to}}}]}}"#).as_bytes()).unwrap();
        let add = |r: &MotionRecipe, name: &str| {
            let f = svg("logo.svg", 20);
            let baked = motion::bake(svg_text(&f).unwrap(), r, 25_000).unwrap();
            lib.add_motion(f, r, baked, name).unwrap()
        };
        let (item, clip) = add(&recipe(1.0), "Draw");
        assert_eq!((item.kind.as_str(), item.name.as_str(), item.frames, item.playback), ("Motion", "Draw", 26, Playback::Hold));
        assert_eq!(add(&recipe(1.0), "Again").0, item, "same drawing and recipe, same item");
        let other = add(&recipe(2.0), "Slow").0;
        assert_ne!(other.id, item.id);
        assert_eq!(lib.list().unwrap().items.len(), 2);

        fs::remove_file(frames_bin(&lib, &item.id)).unwrap();
        let again = MediaLibrary::open(dir.path().to_path_buf());
        assert_eq!(bits(&again.load(&item.id).unwrap().1.frames), bits(&clip.frames));
        assert_eq!(again.motion_source(&item.id).unwrap().2, recipe(1.0));

        // A still opens with an empty recipe; other kinds do not open.
        let still = import(&lib, vec![svg("still.svg", 9)]);
        assert_eq!(lib.motion_source(&still.id).unwrap().2, MotionRecipe::default());
        let video = import(&lib, vec![file("logo.llvclip", &fixture_llvclip())]);
        assert!(lib.motion_source(&video.id).unwrap_err().contains("not an SVG"));
        fs::remove_file(dir.path().join(&item.id).join("recipe.json")).unwrap();
        assert!(lib.motion_source(&item.id).unwrap_err().starts_with("Missing"));
        lib.delete(&other.id).unwrap();
        assert!(!dir.path().join(&other.id).exists());
    }

    #[test]
    fn a_video_item_keeps_the_playback_mode_the_converter_wrote() {
        let (_dir, lib) = temp_lib();
        let text = String::from_utf8(fixture_llvclip()).unwrap().replace(r#""playback":"loop""#, r#""playback":"once_hold""#);
        let item = import(&lib, vec![file("logo.llvclip", text.as_bytes())]);
        assert_eq!(item.playback, Playback::Hold);
    }

    #[test]
    fn svg_sequence_plays_in_number_order_after_a_reopen() {
        let (dir, lib) = temp_lib();
        // Names that collide once made safe for the disk still stay apart.
        let item = import(&lib, vec![svg("w x_10.svg", 10), svg("w x_2.svg", 2), svg("w x_1.svg", 1)]);
        assert_eq!(item.kind, "SvgSeq");
        assert_eq!(item.files, ["w x_1.svg", "w x_2.svg", "w x_10.svg"]);
        assert_eq!((item.name.as_str(), item.frames), ("w x_#.svg", 3));
        fs::remove_file(frames_bin(&lib, &item.id)).unwrap();
        let (_, clip) = MediaLibrary::open(dir.path().to_path_buf()).load(&item.id).unwrap();
        let order: Vec<u16> = clip.frames.iter().map(|f| f.iter().find(|p| crate::safety::is_lit(p)).unwrap().b / 257).collect();
        assert_eq!(order, [1, 2, 10]);
        assert_eq!(clip.files, 3);
    }

    #[test]
    fn upload_order_does_not_change_the_id_but_framing_does() {
        let (_dir, lib) = temp_lib();
        let a = import(&lib, vec![svg("s_1.svg", 1), svg("s_2.svg", 2)]);
        let b = import(&lib, vec![svg("s_2.svg", 2), svg("s_1.svg", 1)]);
        assert_eq!(a.id, b.id);
        let opts = ImportOptions { framing: Framing::Viewbox, ..Default::default() };
        let (c, clip) = lib.import(vec![svg("s_1.svg", 1), svg("s_2.svg", 2)], &opts).unwrap();
        assert_ne!(a.id, c.id, "another framing bakes other frames");
        assert_eq!(clip.framing, Framing::Viewbox);
        assert_eq!(lib.list().unwrap().items.len(), 2);
    }

    #[test]
    fn baked_frames_match_the_source_and_a_stale_or_broken_cache_is_rebuilt() {
        let (dir, lib) = temp_lib();
        let item = import(&lib, vec![svg("a.svg", 7)]);
        let direct = crate::clip::load_files(vec![svg("a.svg", 7)], Default::default()).unwrap();
        let bin = frames_bin(&lib, &item.id);
        let good = fs::read(&bin).unwrap();
        let load = || MediaLibrary::open(dir.path().to_path_buf()).load(&item.id).unwrap().1;
        assert_eq!(bits(&load().frames), bits(&direct.frames));

        let mut stale = good.clone();
        stale[8] ^= 0xff; // parser version
        for broken in [stale, good[..good.len() - 3].to_vec(), b"junk".to_vec(), Vec::new()] {
            fs::write(&bin, &broken).unwrap();
            assert_eq!(bits(&load().frames), bits(&direct.frames));
            assert_eq!(fs::read(&bin).unwrap(), good, "cache rewritten");
        }
        // The cache is what plays: with the source gone it still loads.
        fs::remove_dir_all(lib.dir().join(&item.id).join("source")).unwrap();
        assert_eq!(bits(&load().frames), bits(&direct.frames));
        fs::remove_file(&bin).unwrap();
        let e = MediaLibrary::open(dir.path().to_path_buf()).load(&item.id).unwrap_err();
        assert_eq!(e, "Missing: a.svg");
        // Importing the same file again repairs the item.
        import(&lib, vec![svg("a.svg", 7)]);
        assert!(!bin.exists(), "so this load reads the repaired source");
        assert_eq!(bits(&load().frames), bits(&direct.frames));
    }

    #[test]
    fn settings_and_name_persist_and_are_cleaned() {
        let (dir, lib) = temp_lib();
        let id = import(&lib, vec![svg("a.svg", 7)]).id;
        lib.rename(&id, "  Logo\u{7} spin ").unwrap();
        lib.set_settings(&id, Some(500.0), Some(Playback::PingPong)).unwrap();
        let (item, clip) = MediaLibrary::open(dir.path().to_path_buf()).load(&id).unwrap();
        assert_eq!((item.name.as_str(), item.fps, item.playback), ("Logo spin", 60.0, Playback::PingPong));
        assert_eq!((clip.name.as_str(), clip.fps, clip.playback), ("Logo spin", 60.0, Playback::PingPong));
        assert!(lib.rename(&id, " ").is_err());
        assert!(lib.rename("000000000000", "x").is_err());
    }

    #[test]
    fn limits_are_refused_with_the_limit_named() {
        let dir = tempfile_dir::TempDir::new();
        let lib = MediaLibrary::open(dir.path().to_path_buf()).with_limits(1, 600);
        import(&lib, vec![svg("a.svg", 1)]);
        let e = lib.import(vec![svg("b.svg", 2)], &ImportOptions::default()).unwrap_err();
        assert!(e.contains("limit 1 item"), "{e}");
        // The same item again is not a new one.
        import(&lib, vec![svg("a.svg", 1)]);

        let dir = tempfile_dir::TempDir::new();
        let lib = MediaLibrary::open(dir.path().to_path_buf()).with_limits(9, 20);
        let e = lib.import(vec![svg("b.svg", 2)], &ImportOptions::default()).unwrap_err();
        assert!(e.contains("limit 20 bytes"), "{e}");
        assert!(lib.list().unwrap().items.is_empty());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0, "a refused import writes nothing");
    }

    #[test]
    fn a_bad_file_is_refused_and_writes_nothing() {
        let (dir, lib) = temp_lib();
        assert!(lib.import(vec![file("bad.ild", b"nope")], &ImportOptions::default()).unwrap_err().starts_with("bad.ild:"));
        assert!(lib.import(vec![], &ImportOptions::default()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn corrupt_index_is_moved_aside_and_said() {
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
        let notices = lib.take_notices();
        assert!(notices.len() == 1 && notices[0].contains("index.bad-"), "{notices:?}");
        assert!(lib.take_notices().is_empty());
    }

    /// Ids name folders that Delete removes, so an edited index cannot point
    /// one outside the library.
    #[test]
    fn an_index_entry_with_a_bad_id_is_dropped() {
        let (dir, lib) = temp_lib();
        let id = import(&lib, vec![svg("a.svg", 7)]).id;
        let index = dir.path().join("index.json");
        let text = fs::read_to_string(&index).unwrap().replace(&id, "../../oops..");
        fs::write(&index, text).unwrap();
        assert!(lib.list().unwrap().items.is_empty());
        assert!(lib.delete("../../oops..").is_err());
    }

    /// Written by the video-only library (T244), before framing existed.
    #[test]
    fn an_index_from_the_video_only_library_still_loads() {
        let (dir, lib) = temp_lib();
        let id = sha256_hex(&fixture_llvclip())[..12].to_string();
        fs::create_dir_all(dir.path().join(&id).join("source")).unwrap();
        fs::write(dir.path().join(&id).join("source/logo.llvclip"), fixture_llvclip()).unwrap();
        let index = serde_json::json!({ "format": INDEX_FORMAT, "version": 1, "items": [{
            "id": id, "name": "logo", "kind": "Video", "files": ["logo.llvclip"], "fps": 10.0, "playback": "loop",
            "frames": 2, "max_points": 2, "warnings": [], "created_utc": "1", "bytes": 9 }] });
        fs::write(dir.path().join("index.json"), index.to_string()).unwrap();
        assert_eq!(lib.load(&id).unwrap().1.frames.len(), 2);
    }

    #[test]
    fn a_changed_text_clip_keeps_its_id_and_settings() {
        let (dir, lib) = temp_lib();
        let recipe = |text: &str| text_clip::Recipe {
            text: text.into(),
            font: text_clip::Font::Plain,
            color: "#ff0000".into(),
            size: 0.8,
            motion: text_clip::Motion::Still,
            secs: 2.0,
        };
        let first = file(text_clip::TEXT_FILE, &text_clip::to_bytes(&recipe("ONE"), "a").unwrap());
        let item = import(&lib, vec![first.clone()]);
        assert_eq!((item.kind.as_str(), item.name.as_str(), item.rev), ("Text", "ONE", 0));
        // Same words, made twice: two items.
        let twin = import(&lib, vec![file(text_clip::TEXT_FILE, &text_clip::to_bytes(&recipe("ONE"), "b").unwrap())]);
        assert_ne!(twin.id, item.id);
        lib.set_settings(&item.id, Some(12.0), Some(Playback::Hold)).unwrap();
        let old = bits(&lib.load(&item.id).unwrap().1.frames);
        let (now, clip) = lib.change_text(&item.id, &recipe("TWO"), "Two").unwrap();
        assert_eq!((&now.id, now.name.as_str(), now.rev, now.fps, now.playback), (&item.id, "Two", 1, 12.0, Playback::Hold));
        assert_ne!(bits(&clip.frames), old);
        // After a restart, from the cache and from the source.
        for wipe in [false, true] {
            if wipe {
                fs::remove_file(frames_bin(&lib, &item.id)).unwrap();
            }
            let again = MediaLibrary::open(dir.path().to_path_buf());
            assert_eq!(bits(&again.load(&item.id).unwrap().1.frames), bits(&clip.frames));
            assert_eq!(again.text_recipe(&item.id).unwrap().text, "TWO");
        }
        // The first file again does not undo the change.
        assert_eq!(import(&lib, vec![first]).name, "Two");
        assert_eq!(lib.text_recipe(&item.id).unwrap().text, "TWO");
        assert!(lib.change_text(&item.id, &recipe(""), "Two").is_err(), "refused, and nothing is lost");
        assert_eq!(bits(&lib.load(&item.id).unwrap().1.frames), bits(&clip.frames));
        let art = import(&lib, vec![svg("a.svg", 1)]);
        assert!(lib.text_recipe(&art.id).is_err() && lib.change_text(&art.id, &recipe("A"), "A").is_err());
    }

    #[test]
    fn delete_removes_the_item() {
        let (_dir, lib) = temp_lib();
        let item = import(&lib, vec![file("logo.llvclip", &fixture_llvclip())]);
        lib.delete(&item.id).unwrap();
        assert!(lib.list().unwrap().items.is_empty());
        assert!(lib.load(&item.id).is_err());
        assert!(!lib.dir().join(&item.id).exists());
    }

    #[test]
    fn down_sampling_keeps_every_stroke_apart() {
        let mut frame = Vec::new();
        for s in 0..20 {
            let x = s as f32 / 20.0;
            frame.extend((0..6).map(|_| LaserPoint::blanked(x, 0.0)));
            frame.extend((0..100).map(|i| LaserPoint::new(x, i as f32 / 100.0, 9, 9, 9, 65535)));
        }
        let small = down_sample(&frame, 200);
        assert!(small.len() <= 200, "{}", small.len());
        let strokes = |f: &[LaserPoint]| f.windows(2).filter(|w| w[0].intensity == 0 && w[1].intensity > 0).count();
        assert_eq!(strokes(&small), 20);
        assert_eq!(down_sample(&frame[..50], 200).len(), 50);
        assert!(down_sample(&frame, 10).len() <= 10);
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
