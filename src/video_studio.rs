//! Video studio: turn a movie into a clip inside Laser Live.
//!
//! The console page decodes the movie with the web view's own video player,
//! scales each sampled frame to a 320 x 180 canvas and uploads it once. This
//! module holds those frames, traces them on a thread of its own, and hands
//! the finished clip to the media library. So Laser Live needs no FFmpeg, no
//! Python and no second app, and changing a look never decodes the movie again.
//!
//! Nothing here can reach the output: a traced clip is a library item like any
//! other, and it plays only when the operator fires a pad that holds it,
//! through effects and the safety filter.

use crate::clip::SourceFile;
use crate::video_clip::{sanitize_name, CLIP_FORMAT, MAX_VIDEO_FRAMES, MAX_VIDEO_SECS, RATES, STUDIO_VERSION};
use crate::video_trace::{auto_threshold, background, frame_bytes, trim_bars, Content, Recipe, Scene, Trace, Traced};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Analysis width. The canvas is 16:9.
pub const WIDTH: usize = 320;
/// Most frames one upload may carry (fits the 8 MiB request body).
pub const MAX_BATCH: usize = 40;
/// Frames the page asks for in one result request.
const MAX_RESULTS: usize = 100;
/// A job nobody has touched for this long gives its memory back.
const IDLE: Duration = Duration::from_secs(20 * 60);

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenRequest {
    pub name: String,
    pub fps: u32,
    pub start_us: u64,
    pub end_us: u64,
    /// Where the scaled movie sits on the 320 x 180 canvas.
    pub content: Content,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LooksRequest {
    pub job: u64,
    pub at: usize,
    pub recipes: Vec<Recipe>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BakeRequest {
    pub job: u64,
    pub recipe: Recipe,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveRequest {
    pub job: u64,
    /// The bake the operator is looking at.
    pub bake: u64,
    pub name: String,
    pub playback: String,
}

/// What `Studio::export` writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// ILDA, for other laser software.
    Ild,
    /// Laser Live's own clip file, the same one the library keeps.
    Llvclip,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExportRequest {
    pub job: u64,
    pub bake: u64,
    pub name: String,
    pub playback: String,
    pub format: ExportFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BakeState {
    Running,
    Ready,
    Cancelled,
}

struct Bake {
    id: u64,
    recipe: Recipe,
    frames: Vec<Traced>,
    state: BakeState,
}

/// What every frame of a complete job shares.
struct Clipwide {
    content: Content,
    background: Vec<u8>,
}

struct Job {
    id: u64,
    open: OpenRequest,
    frames: Vec<Option<Arc<[u8]>>>,
    have: usize,
    wide: Option<Arc<Clipwide>>,
    bake: Option<Bake>,
    touched: Instant,
}

#[derive(Default)]
struct Inner {
    job: Option<Job>,
}

/// One movie at a time. Opening another replaces it and stops its work.
#[derive(Clone, Default)]
pub struct Studio {
    inner: Arc<(Mutex<Inner>, Condvar)>,
}

static NEXT: AtomicU64 = AtomicU64::new(1);
fn next_id() -> u64 {
    NEXT.fetch_add(1, Ordering::Relaxed)
}
const GONE: &str = "this movie is no longer open; open it again";

pub fn frame_count(start_us: u64, end_us: u64, fps: u32) -> usize {
    ((end_us - start_us) * u64::from(fps)).div_ceil(1_000_000) as usize
}

impl OpenRequest {
    fn check(&self) -> Result<usize, String> {
        if !RATES.contains(&self.fps) {
            return Err("rate must be 10, 15, 20, 25 or 30 fps".into());
        }
        if self.end_us <= self.start_us || self.end_us - self.start_us > MAX_VIDEO_SECS * 1_000_000 {
            return Err(format!("choose a part of the movie up to {MAX_VIDEO_SECS} s long"));
        }
        if !self.content.valid(WIDTH) {
            return Err("the picture does not fit the analysis canvas".into());
        }
        let n = frame_count(self.start_us, self.end_us, self.fps);
        if n > MAX_VIDEO_FRAMES {
            return Err(format!("{n} frames is over the limit of {MAX_VIDEO_FRAMES}"));
        }
        Ok(n)
    }
}

impl Studio {
    fn with_job<T>(&self, id: u64, f: impl FnOnce(&mut Job) -> Result<T, String>) -> Result<T, String> {
        let mut inner = self.inner.0.lock().unwrap();
        let job = inner.job.as_mut().filter(|j| j.id == id).ok_or(GONE)?;
        job.touched = Instant::now();
        f(job)
    }

    pub fn open(&self, req: OpenRequest) -> Result<Value, String> {
        let total = req.check()?;
        let id = next_id();
        self.inner.0.lock().unwrap().job = Some(Job {
            id,
            open: req,
            frames: vec![None; total],
            have: 0,
            wide: None,
            bake: None,
            touched: Instant::now(),
        });
        self.inner.1.notify_all();
        Ok(json!({ "job": id, "total": total, "width": WIDTH, "height": WIDTH * 9 / 16, "batch": MAX_BATCH }))
    }

    pub fn close(&self, id: u64) {
        let mut inner = self.inner.0.lock().unwrap();
        if inner.job.as_ref().is_some_and(|j| j.id == id) {
            inner.job = None;
        }
        drop(inner);
        self.inner.1.notify_all();
    }

    /// Drop a job left open by a page that went away.
    pub fn expire(&self) {
        let mut inner = self.inner.0.lock().unwrap();
        if inner.job.as_ref().is_some_and(|j| j.touched.elapsed() > IDLE) {
            inner.job = None;
        }
    }

    /// Store RGB frames from `at` on. Frames may come in any order; a frame
    /// sent twice keeps the newer picture.
    pub fn put_frames(&self, id: u64, at: usize, rgb: &[u8]) -> Result<Value, String> {
        let size = frame_bytes(WIDTH);
        if rgb.is_empty() || !rgb.len().is_multiple_of(size) || rgb.len() / size > MAX_BATCH {
            return Err(format!("send 1 to {MAX_BATCH} whole RGB frames of {size} bytes"));
        }
        let new: Vec<Arc<[u8]>> = rgb.chunks_exact(size).map(Arc::from).collect();
        self.with_job(id, |job| {
            if at.checked_add(new.len()).is_none_or(|end| end > job.frames.len()) {
                return Err(format!("frame {} is past the end of the clip", at.saturating_add(new.len())));
            }
            for (slot, frame) in job.frames[at..].iter_mut().zip(new) {
                job.have += usize::from(slot.is_none());
                *slot = Some(frame);
            }
            // Different pictures: the still background has to be found again.
            job.wide = None;
            Ok(json!({ "have": job.have, "total": job.frames.len() }))
        })
    }

    fn samples(job: &Job, n: usize) -> Vec<Arc<[u8]>> {
        let have: Vec<_> = job.frames.iter().flatten().collect();
        let last = have.len().saturating_sub(1);
        let n = n.min(have.len());
        (0..n).map(|i| have[i * last / n.saturating_sub(1).max(1)].clone()).collect()
    }

    /// Bars and still background, worked out once per set of frames. The slow
    /// part runs outside the lock.
    fn clipwide(&self, id: u64) -> Result<Arc<Clipwide>, String> {
        let (samples, content, have) = self.with_job(id, |job| {
            if job.have == 0 {
                return Err("no frames yet".into());
            }
            if let Some(w) = &job.wide {
                return Ok((vec![], w.content, job.have));
            }
            Ok((Self::samples(job, 15), job.open.content, job.have))
        })?;
        if samples.is_empty() {
            return self.with_job(id, |job| job.wide.clone().ok_or_else(|| GONE.into()));
        }
        let refs: Vec<&[u8]> = samples.iter().map(|f| &f[..]).collect();
        let wide = Arc::new(Clipwide { content: trim_bars(&refs, WIDTH, content), background: background(&refs) });
        self.with_job(id, |job| {
            if job.have == have && job.have == job.frames.len() {
                job.wide = Some(wide.clone());
            }
            Ok(wide.clone())
        })
    }

    /// Automatic level for each recipe, from frames across the clip.
    pub fn auto(&self, id: u64, recipes: Vec<Recipe>) -> Result<Value, String> {
        check_recipes(&recipes)?;
        let wide = self.clipwide(id)?;
        let samples = self.with_job(id, |job| Ok(Self::samples(job, 6)))?;
        let refs: Vec<&[u8]> = samples.iter().map(|f| &f[..]).collect();
        let levels: Vec<u16> = recipes.iter().map(|r| auto_threshold(r, &refs, wide.scene())).collect();
        Ok(json!({ "thresholds": levels, "content": wide.content }))
    }

    /// One frame in several looks, for the look cards and slider drags.
    pub fn looks(&self, req: LooksRequest) -> Result<Value, String> {
        check_recipes(&req.recipes)?;
        let wide = self.clipwide(req.job)?;
        // The frame before warms up the noise smoothing, as in a bake.
        let (before, frame) = self.with_job(req.job, |job| {
            let frame = job.frames.get(req.at).and_then(|f| f.clone()).ok_or("that frame is not decoded yet")?;
            Ok((req.at.checked_sub(1).and_then(|i| job.frames[i].clone()), frame))
        })?;
        let frames: Vec<Traced> = req
            .recipes
            .iter()
            .map(|r| {
                let mut t = Trace::default();
                if let Some(b) = &before {
                    t.frame(r, b, Some(wide.scene()));
                }
                t.frame(r, &frame, Some(wide.scene()))
            })
            .collect();
        Ok(json!({ "at": req.at, "frames": frames }))
    }

    /// Trace the whole clip on a thread. A newer bake replaces an older one.
    pub fn bake(&self, req: BakeRequest) -> Result<Value, String> {
        check_recipes(std::slice::from_ref(&req.recipe))?;
        let wide = self.clipwide(req.job)?;
        let bake = next_id();
        let recipe = req.recipe.clone();
        let source = self.with_job(req.job, |job| {
            let all: Option<Vec<_>> = job.frames.iter().cloned().collect();
            let all = all.ok_or("the movie is still being read")?;
            job.bake = Some(Bake { id: bake, recipe: req.recipe, frames: Vec::with_capacity(all.len()), state: BakeState::Running });
            Ok(all)
        })?;
        self.inner.1.notify_all();
        let total = source.len();
        let studio = self.clone();
        std::thread::Builder::new()
            .name("video-bake".into())
            .spawn(move || {
                let mut trace = Trace::default();
                for rgb in &source {
                    let frame = trace.frame(&recipe, rgb, Some(wide.scene()));
                    let mut inner = studio.inner.0.lock().unwrap();
                    let Some(b) = inner.job.as_mut().and_then(|j| j.bake.as_mut()).filter(|b| b.id == bake) else { return };
                    if b.state != BakeState::Running {
                        return;
                    }
                    b.frames.push(frame);
                    if b.frames.len() == source.len() {
                        b.state = BakeState::Ready;
                    }
                    drop(inner);
                    studio.inner.1.notify_all();
                }
            })
            .map_err(|e| format!("could not start tracing: {e}"))?;
        Ok(json!({ "bake": bake, "total": total }))
    }

    /// Stop a running bake. A finished one is left alone.
    pub fn cancel(&self, id: u64) -> Result<Value, String> {
        self.with_job(id, |job| {
            if let Some(b) = job.bake.as_mut().filter(|b| b.state == BakeState::Running) {
                b.state = BakeState::Cancelled;
            }
            Ok(json!({}))
        })
    }

    /// Traced frames from `from` on. Waits briefly for new ones, so the page
    /// can ask again as soon as it has drawn the last answer.
    pub fn results(&self, id: u64, bake: u64, from: usize) -> Result<Value, String> {
        let deadline = Instant::now() + Duration::from_millis(400);
        let mut inner = self.inner.0.lock().unwrap();
        loop {
            let job = inner.job.as_mut().filter(|j| j.id == id).ok_or(GONE)?;
            job.touched = Instant::now();
            let total = job.frames.len();
            let b = job.bake.as_ref().filter(|b| b.id == bake).ok_or("a newer look replaced this one")?;
            let left = deadline.saturating_duration_since(Instant::now());
            let enough = b.frames.len() >= (from + 10).min(total);
            if enough || b.state != BakeState::Running || left.is_zero() {
                let end = b.frames.len().min(from.saturating_add(MAX_RESULTS));
                let frames = b.frames.get(from..end).unwrap_or(&[]);
                return Ok(json!({ "state": b.state, "done": b.frames.len(), "total": total, "from": from, "frames": frames }));
            }
            inner = self.inner.1.wait_timeout(inner, left).unwrap().0;
        }
    }

    /// The finished bake as a `.llvclip` file for the media library.
    pub fn clip_file(&self, req: &SaveRequest) -> Result<SourceFile, String> {
        let name = sanitize_name(&req.name)?;
        if !["loop", "once", "once_hold", "ping_pong"].contains(&req.playback.as_str()) {
            return Err("unknown playback mode".into());
        }
        let bytes = self.with_job(req.job, |job| {
            let b = job.bake.as_ref().filter(|b| b.id == req.bake).ok_or("a newer look replaced this one")?;
            if b.state != BakeState::Ready {
                return Err("the clip is not finished yet".into());
            }
            if b.frames.iter().all(|f| f.kept == 0) {
                return Err("nothing to draw: every frame is blank with this look".into());
            }
            serde_json::to_vec(&json!({
                "format": CLIP_FORMAT,
                "version": STUDIO_VERSION,
                "converter": "laser_live",
                "name": name,
                "fps": job.open.fps,
                "playback": req.playback,
                "movie": job.open.name.chars().filter(|c| !c.is_control()).take(120).collect::<String>(),
                "start": job.open.start_us,
                "end": job.open.end_us,
                "recipe": b.recipe,
                "frames": b.frames,
            }))
            .map_err(|e| format!("clip file: {e}"))
        })?;
        let stem: String = name.chars().map(|c| if c.is_alphanumeric() || " -_()".contains(c) { c } else { '_' }).collect();
        Ok(SourceFile { name: format!("{stem}.llvclip"), bytes })
    }

    /// The finished bake as a file for the operator to keep. The library and
    /// the pads are not touched.
    pub fn export(&self, req: ExportRequest) -> Result<Vec<u8>, String> {
        let file = self.clip_file(&SaveRequest { job: req.job, bake: req.bake, name: req.name, playback: req.playback })?;
        match req.format {
            ExportFormat::Llvclip => Ok(file.bytes),
            // Read back the way a pad would, so both files hold the same points.
            ExportFormat::Ild => {
                let clip = crate::video_clip::clip_from_bytes(&file.name, &file.bytes)?;
                crate::ilda::write_ilda(&clip.name, &clip.frames)
            }
        }
    }
}

/// Trace one still image into a one-frame clip file (T258). It has a studio of
/// its own, so a movie that is open keeps its place.
pub fn still_image(name: &str, content: Content, rgb: &[u8]) -> Result<SourceFile, String> {
    let studio = Studio::default();
    let open = OpenRequest { name: name.into(), fps: 10, start_us: 0, end_us: 100_000, content };
    let job = studio.open(open)?["job"].as_u64().unwrap_or_default();
    studio.put_frames(job, 0, rgb)?;
    let mut recipe: Recipe = serde_json::from_value(json!({
        "width": WIDTH, "look": "Colour Outline", "threshold": 200, "blur": 1.0, "detail": 1.25,
        "clean": 14, "stability": 0.25, "colour": "vivid",
    }))
    .map_err(|e| format!("image look: {e}"))?;
    let auto = studio.auto(job, vec![recipe.clone()])?;
    if let Some(level) = auto["thresholds"][0].as_u64() {
        recipe.threshold = level as u16;
    }
    let bake = studio.bake(BakeRequest { job, recipe })?["bake"].as_u64().unwrap_or_default();
    while studio.results(job, bake, 0)?["state"] == "running" {}
    studio
        .clip_file(&SaveRequest { job, bake, name: name.into(), playback: "loop".into() })
        .map_err(|e| if e.starts_with("nothing to draw") { "no lines found in this image".into() } else { e })
}

impl Clipwide {
    fn scene(&self) -> Scene<'_> {
        Scene { content: self.content, background: Some(&self.background) }
    }
}

fn check_recipes(recipes: &[Recipe]) -> Result<(), String> {
    if recipes.is_empty() || recipes.len() > 8 {
        return Err("send 1 to 8 looks".into());
    }
    if recipes.iter().any(|r| r.width != WIDTH || !r.valid()) {
        return Err("a look setting is out of range".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(studio: &Studio, frames: u64) -> u64 {
        let content = Content { x: 0, y: 0, w: 320, h: 180 };
        let req = OpenRequest { name: "a.mp4".into(), fps: 10, start_us: 0, end_us: frames * 100_000, content };
        studio.open(req).unwrap()["job"].as_u64().unwrap()
    }
    fn picture(x0: usize) -> Vec<u8> {
        let mut f = vec![0u8; frame_bytes(WIDTH)];
        for y in 50..110 {
            for x in x0..x0 + 60 {
                f[3 * (y * WIDTH + x)] = 255;
            }
        }
        f
    }
    fn recipe() -> Recipe {
        serde_json::from_value(json!({ "width": 320, "look": "Stable Colour", "threshold": 40, "blur": 1.0, "detail": 1.25, "stability": 0.25 })).unwrap()
    }
    fn wait(studio: &Studio, job: u64, bake: u64) -> Value {
        loop {
            let r = studio.results(job, bake, 0).unwrap();
            if r["state"] != "running" {
                return r;
            }
        }
    }

    #[test]
    fn a_still_image_becomes_a_one_frame_clip() {
        let content = Content { x: 0, y: 0, w: 320, h: 180 };
        let file = still_image("Logo", content, &picture(90)).unwrap();
        assert_eq!(file.name, "Logo.llvclip");
        let clip: Value = serde_json::from_slice(&file.bytes).unwrap();
        assert_eq!(clip["frames"].as_array().unwrap().len(), 1);
        assert!(clip["frames"][0]["kept"].as_u64().unwrap() > 0);
        assert_eq!(still_image("Black", content, &vec![0; frame_bytes(WIDTH)]).unwrap_err(), "no lines found in this image");
        assert!(still_image("Short", content, &[0; 9]).is_err());
        assert!(still_image("Off", Content { x: 300, y: 0, w: 320, h: 180 }, &picture(90)).is_err());
    }

    #[test]
    fn frames_arrive_in_any_order_and_a_bake_waits_for_all_of_them() {
        let s = Studio::default();
        let job = open(&s, 4);
        s.put_frames(job, 2, &[picture(40), picture(50)].concat()).unwrap();
        assert!(s.bake(BakeRequest { job, recipe: recipe() }).unwrap_err().contains("still being read"));
        assert!(s.looks(LooksRequest { job, at: 0, recipes: vec![recipe()] }).is_err());
        assert!(s.looks(LooksRequest { job, at: 2, recipes: vec![recipe()] }).is_ok(), "a look works on what is there");
        assert_eq!(s.put_frames(job, 0, &[picture(20), picture(30)].concat()).unwrap()["have"], 4);
        assert_eq!(s.put_frames(job, 0, &picture(20)).unwrap()["have"], 4, "a resent frame counts once");
        assert!(s.put_frames(job, 4, &picture(20)).is_err());
        assert!(s.put_frames(job, usize::MAX, &picture(20)).is_err());
        assert!(s.put_frames(job, 0, &[0; 100]).is_err());
        let bake = s.bake(BakeRequest { job, recipe: recipe() }).unwrap()["bake"].as_u64().unwrap();
        let r = wait(&s, job, bake);
        assert_eq!((r["state"].as_str(), r["done"].as_u64()), (Some("ready"), Some(4)));
    }

    #[test]
    fn a_newer_bake_or_movie_replaces_the_old_one() {
        let s = Studio::default();
        let job = open(&s, 1);
        s.put_frames(job, 0, &picture(40)).unwrap();
        let first = s.bake(BakeRequest { job, recipe: recipe() }).unwrap()["bake"].as_u64().unwrap();
        let second = s.bake(BakeRequest { job, recipe: recipe() }).unwrap()["bake"].as_u64().unwrap();
        assert!(s.results(job, first, 0).is_err());
        wait(&s, job, second);
        let save = |job, bake| SaveRequest { job, bake, name: "x".into(), playback: "loop".into() };
        assert!(s.clip_file(&save(job, first)).is_err());
        assert!(s.clip_file(&save(job, second)).is_ok());
        let next = open(&s, 1);
        assert!(s.clip_file(&save(job, second)).unwrap_err().contains("open it again"));
        s.close(job);
        assert!(s.put_frames(next, 0, &picture(40)).is_ok(), "closing an old movie leaves the new one");
    }

    #[test]
    fn the_saved_file_reads_back_frame_for_frame() {
        let s = Studio::default();
        let job = open(&s, 3);
        s.put_frames(job, 0, &[picture(20), picture(40), picture(60)].concat()).unwrap();
        let bake = s.bake(BakeRequest { job, recipe: recipe() }).unwrap()["bake"].as_u64().unwrap();
        let r = wait(&s, job, bake);
        let file = s.clip_file(&SaveRequest { job, bake, name: " a/b: c ".into(), playback: "once_hold".into() }).unwrap();
        assert_eq!(file.name, "a_b_ c.llvclip");
        let clip = crate::video_clip::clip_from_bytes(&file.name, &file.bytes).unwrap();
        assert_eq!((clip.name.as_str(), clip.fps, clip.frames.len()), ("a/b: c", 10.0, 3));
        assert_eq!(clip.playback, crate::clip::Playback::Hold);
        for (a, b) in clip.frames.iter().zip(r["frames"].as_array().unwrap()) {
            assert_eq!(a.len(), b["points"].as_array().unwrap().len());
            assert!((a[7].x * 10_000.0 - b["points"][7][0].as_f64().unwrap() as f32).abs() < 0.5);
        }
    }

    #[test]
    fn an_exported_ild_holds_every_frame_of_the_bake() {
        let s = Studio::default();
        let job = open(&s, 4);
        // The third frame is black, so it traces to nothing.
        s.put_frames(job, 0, &[picture(20), picture(40), vec![0; frame_bytes(WIDTH)], picture(60)].concat()).unwrap();
        let mut look = recipe();
        look.stability = 0.0;
        let bake = s.bake(BakeRequest { job, recipe: look }).unwrap()["bake"].as_u64().unwrap();
        let r = wait(&s, job, bake);
        let ask = |bake, format| ExportRequest { job, bake, name: "Eye".into(), playback: "loop".into(), format };
        let ild = s.export(ask(bake, ExportFormat::Ild)).unwrap();
        let file = crate::ilda::parse_ilda(&ild, &Default::default()).unwrap();
        let want = r["frames"].as_array().unwrap();
        assert_eq!((file.frames.len(), want.len()), (4, 4));
        for (k, (a, b)) in file.frames.iter().zip(want).enumerate() {
            let pts = b["points"].as_array().unwrap();
            if pts.is_empty() {
                assert_eq!((k, a.points.len(), a.points[0].intensity), (2, 1, 0), "an empty frame is one dark point");
                continue;
            }
            assert_eq!(a.points.len(), pts.len(), "frame {k}");
            for (p, q) in a.points.iter().zip(pts) {
                let q: Vec<i64> = q.as_array().unwrap().iter().map(|v| v.as_i64().unwrap()).collect();
                let lit = q[5] != 0 && q[2..5] != [0, 0, 0];
                assert_eq!([(p.x * 10_000.0).round() as i64, (p.y * 10_000.0).round() as i64], q[..2]);
                assert_eq!(p.intensity > 0, lit);
                if lit {
                    assert_eq!([p.r, p.g, p.b].map(|v| i64::from(v / 257)), q[2..5]);
                }
            }
        }
        // The other type is the very file Add to Clips stores.
        let same = s.clip_file(&SaveRequest { job, bake, name: "Eye".into(), playback: "loop".into() }).unwrap();
        assert_eq!(s.export(ask(bake, ExportFormat::Llvclip)).unwrap(), same.bytes);
        assert!(s.export(ask(bake + 99, ExportFormat::Ild)).is_err(), "an old look is refused");
    }

    #[test]
    fn blank_clips_and_bad_requests_are_refused() {
        let s = Studio::default();
        let job = open(&s, 1);
        s.put_frames(job, 0, &vec![0; frame_bytes(WIDTH)]).unwrap();
        let bake = s.bake(BakeRequest { job, recipe: recipe() }).unwrap()["bake"].as_u64().unwrap();
        wait(&s, job, bake);
        let e = s.clip_file(&SaveRequest { job, bake, name: "x".into(), playback: "loop".into() }).err().unwrap();
        assert!(e.contains("blank"), "{e}");
        let mut r = recipe();
        r.width = 640;
        assert!(s.bake(BakeRequest { job, recipe: r }).is_err());
        let content = Content { x: 0, y: 0, w: 320, h: 180 };
        let req = |fps, start_us, end_us, content| OpenRequest { name: "a".into(), fps, start_us, end_us, content };
        assert!(s.open(req(24, 0, 1_000_000, content)).is_err());
        assert!(s.open(req(25, 5, 5, content)).is_err());
        assert!(s.open(req(25, 0, 30_000_001, content)).is_err());
        assert!(s.open(req(25, 0, 1_000_000, Content { x: 10, ..content })).is_err());
        assert_eq!(s.open(req(30, 0, 30_000_000, content)).unwrap()["total"], 900);
    }
}
