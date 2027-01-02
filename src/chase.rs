//! T152: the lock, jump and freewheel gate shared by LTC and MTC.
//!
//! A decoder turns audio or MIDI into [`Reading`]s: one label, and the moment
//! it was true. [`Chase`] decides which readings count and where the show is
//! between them. Nothing here fires a cue, and nothing here knows about the
//! laser: it only answers "what time is it".
//!
//! - Lock after `lock_frames` contiguous readings (default 5).
//! - While locked, a reading off the timeline is ignored until a second one
//!   continues it. Two make a jump, one is noise.
//! - The position comes from a line fitted through the last second of
//!   readings, so the read delay and the buffer jitter cancel out.
//! - When readings stop, the line runs on for `freewheel_ms`, then the
//!   position stops and the cue is held. `Lost` follows once, at
//!   [`TIMECODE_LOSS_MS`] or at the end of a longer freewheel.

use crate::timecode::{Timecode, TimecodeEvent, TimecodeFps, TimecodeLockState, TIMECODE_LOSS_MS};
use std::collections::VecDeque;

/// Contiguous readings on a new timeline that make a jump.
pub const JUMP_FRAMES: u32 = 2;
/// Readings older than this read as freewheel. It is also the shortest time
/// the position runs on, so `freewheel_ms: 0` still bridges audio blocks.
const STEADY_MS: f64 = 150.0;
/// Speeds outside this range hold the cue instead of firing.
const SPEED_RANGE: std::ops::RangeInclusive<f64> = 0.9..=1.1;
/// The line is fitted over this much of the past.
const FIT_MS: f64 = 1_000.0;

/// Operator settings for external timecode. The defaults are the ones in the
/// T151 and T172 notes.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ChaseOptions {
    pub lock_frames: u32,
    pub freewheel_ms: u64,
    /// Added to the position. Positive fires cues earlier, to make up for the
    /// time from the engine to the light.
    pub offset_frames: i32,
    /// An MTC locate picks the cue at once instead of only moving the display.
    pub chase_on_locate: bool,
    /// Fire the Blank pad when timecode has been gone this long.
    pub blank_after_ms: Option<u64>,
}

impl Default for ChaseOptions {
    fn default() -> Self {
        Self { lock_frames: 5, freewheel_ms: 500, offset_frames: 0, chase_on_locate: false, blank_after_ms: None }
    }
}

/// One decoded label and when it was true.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Reading {
    pub tc: Timecode,
    /// Frames past the start of `tc` at `at_ms` (1.0: the frame just ended).
    pub past: f64,
    pub at_ms: f64,
    /// The same moment on the source's own clock, if it has a steady one. LTC
    /// has (the sample count), and its speed is judged on it. MTC has not.
    pub media_s: Option<f64>,
    /// The source plays backwards.
    pub reverse: bool,
}

#[derive(Copy, Clone, Debug)]
struct Followed {
    tc: Timecode,
    /// Start of `tc` in frames since midnight, not wrapped at midnight.
    y: f64,
    past: f64,
    at_ms: f64,
    reverse: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Chase {
    opts: ChaseOptions,
    prev: Option<Reading>,
    /// Contiguous readings ending at `prev`, and where each one put us
    /// relative to the first.
    run: VecDeque<(f64, f64)>,
    run_len: u32,
    off_speed: u32,
    off_speed_told: bool,
    lock: Option<Followed>,
    points: VecDeque<(f64, f64)>,
    /// Frames per ms and the point the line goes through.
    line: Option<(f64, f64, f64)>,
    /// Furthest position reported since the last lock or jump: jitter never
    /// moves the show back over a cue it has passed.
    high: f64,
    last_good_ms: Option<f64>,
    lost: bool,
    now_ms: f64,
    label: Option<Timecode>,
    events: Vec<TimecodeEvent>,
}

/// `to - from` in frames, the short way round midnight.
fn frame_step(from: Timecode, to: Timecode) -> i64 {
    let day = to.fps.frames_per_day();
    let from = Timecode { fps: to.fps, ..from };
    let d = (to.frame_index() - from.frame_index()).rem_euclid(day);
    if d > day / 2 { d - day } else { d }
}

impl Chase {
    pub fn new(opts: ChaseOptions) -> Self {
        Self { opts, ..Self::default() }
    }

    pub fn options(&self) -> ChaseOptions {
        self.opts
    }

    pub fn set_options(&mut self, opts: ChaseOptions) {
        self.opts = opts;
    }

    /// Time of the last reading that was followed.
    pub fn last_good_ms(&self) -> Option<u64> {
        self.last_good_ms.map(|t| t as u64)
    }

    /// The label to show: the running position, or the last one known.
    pub fn label(&self) -> Option<Timecode> {
        self.label
    }

    pub fn fps(&self) -> Option<TimecodeFps> {
        self.lock.map(|l| l.tc.fps).or(self.label.map(|t| t.fps))
    }

    pub fn state(&self) -> TimecodeLockState {
        match (&self.lock, self.last_good_ms) {
            (Some(l), _) if self.now_ms - l.at_ms <= STEADY_MS => TimecodeLockState::Locked,
            (Some(_), _) => TimecodeLockState::Freewheel,
            _ if self.lost => TimecodeLockState::Lost,
            (None, Some(_)) => TimecodeLockState::Hold,
            (None, None) => TimecodeLockState::Unlocked,
        }
    }

    fn run_on_ms(&self) -> f64 {
        (self.opts.freewheel_ms as f64).max(STEADY_MS)
    }

    fn unlock(&mut self) {
        self.lock = None;
        self.points.clear();
        self.line = None;
        self.restart_run();
    }

    fn restart_run(&mut self) {
        self.prev = None;
        self.run.clear();
        self.run_len = 0;
        self.off_speed = 0;
    }

    fn expire(&mut self, at_ms: f64) {
        if self.lock.is_some_and(|l| at_ms - l.at_ms > self.run_on_ms()) {
            self.unlock();
        }
    }

    /// A stopped transport named a position (MTC Full Frame). It moves the
    /// display and ends the chase. It never starts one.
    pub fn locate(&mut self, tc: Timecode) {
        self.unlock();
        self.label = Some(tc);
        self.events.push(TimecodeEvent::Locate(tc));
    }

    pub fn push(&mut self, r: Reading) {
        self.expire(r.at_ms);
        let period_ms = 1_000.0 / r.tc.fps.rate();
        let sign = if r.reverse { -1 } else { 1 };
        // Does this reading continue the one before it, on the label and in time?
        let mut contiguous = false;
        if let Some(p) = self.prev.replace(r) {
            let (dt_ms, steady_clock) = match (p.media_s, r.media_s) {
                (Some(a), Some(b)) => ((b - a) * 1_000.0, true),
                _ => (r.at_ms - p.at_ms, false),
            };
            contiguous = p.reverse == r.reverse
                && frame_step(p.tc, r.tc) == sign
                && dt_ms >= 0.0
                && dt_ms <= 3.0 * period_ms;
            if contiguous && steady_clock {
                let speed = period_ms / dt_ms.max(1e-6);
                if !SPEED_RANGE.contains(&speed) {
                    self.wrong_speed(speed);
                    return;
                }
            }
        }
        self.off_speed = 0;
        if contiguous {
            self.run_len += 1;
            let at = self.run.back().map_or(0.0, |&(_, y)| y - r.past) + f64::from(sign as i32);
            self.run.push_back((r.at_ms, at + r.past));
            if self.run.len() > 64 {
                self.run.pop_front();
            }
        } else {
            self.run.clear();
            self.run.push_back((r.at_ms, r.past));
            self.run_len = 1;
        }

        match self.lock {
            Some(l) if self.follows(&l, &r, period_ms) => self.follow(l, r),
            Some(_) if self.run_len >= JUMP_FRAMES => {
                self.start(r);
                self.events.push(TimecodeEvent::Jump(r.tc));
            }
            // One reading off the timeline: noise until a second one agrees.
            Some(_) => {}
            None if self.run_len >= self.opts.lock_frames.max(2) => {
                self.start(r);
                self.lost = false;
                self.off_speed_told = false;
                self.events.push(TimecodeEvent::Lock(r.tc));
            }
            None => {}
        }
    }

    fn wrong_speed(&mut self, speed: f64) {
        self.run.clear();
        self.run_len = 0;
        self.off_speed += 1;
        let steady = self.off_speed >= if self.lock.is_some() { 2 } else { self.opts.lock_frames };
        if !steady {
            return;
        }
        if self.lock.is_some() {
            self.unlock();
        }
        if !self.off_speed_told {
            self.off_speed_told = true;
            // This message stands in for the plain loss message.
            self.lost = true;
            self.events.push(TimecodeEvent::OffSpeed((speed * 100.0).round() as u32));
        }
    }

    fn follows(&self, l: &Followed, r: &Reading, period_ms: f64) -> bool {
        if l.reverse != r.reverse {
            return false;
        }
        let step = frame_step(l.tc, r.tc);
        let next = if r.reverse { -1 } else { 1 };
        if step == next && r.at_ms - l.at_ms <= 3.0 * period_ms {
            return true;
        }
        // After a gap the label has to be where the clock says it is.
        !r.reverse
            && self
                .line_at(r.at_ms)
                .is_some_and(|p| (l.y + step as f64 + r.past - p).abs() <= 1.0)
    }

    fn follow(&mut self, l: Followed, r: Reading) {
        let y = if l.tc.fps == r.tc.fps {
            l.y + frame_step(l.tc, r.tc) as f64
        } else {
            // The source turned out to run at another rate: new numbering.
            self.points.clear();
            self.high = f64::MIN;
            r.tc.frame_index() as f64
        };
        self.points.push_back((r.at_ms, y + r.past));
        self.settle(y, r);
    }

    /// Lock or jump: the contiguous readings so far are the new timeline.
    fn start(&mut self, r: Reading) {
        let y = r.tc.frame_index() as f64;
        let shift = y + r.past - self.run.back().map_or(0.0, |p| p.1);
        self.points = self.run.iter().map(|&(t, v)| (t, v + shift)).collect();
        self.high = f64::MIN;
        self.settle(y, r);
    }

    fn settle(&mut self, y: f64, r: Reading) {
        while self.points.front().is_some_and(|p| r.at_ms - p.0 > FIT_MS) {
            self.points.pop_front();
        }
        self.lock = Some(Followed { tc: r.tc, y, past: r.past, at_ms: r.at_ms, reverse: r.reverse });
        self.last_good_ms = Some(r.at_ms);
        self.label = Some(r.tc);
        let here = y + r.past;
        // Until there is a slope, run on from this reading at the normal rate.
        let plain = (r.tc.fps.rate() / 1_000.0, r.at_ms, here);
        self.line = Some(match fit(&self.points) {
            Some((slope, t, v)) if slope > 0.0 && (v + slope * (r.at_ms - t) - here).abs() <= 1.5 => (slope, t, v),
            Some(_) => {
                // The speed just changed: the older readings no longer count.
                self.points.clear();
                self.points.push_back((r.at_ms, here));
                plain
            }
            None => plain,
        });
    }

    /// Unclamped position in frames, while the chase is on.
    fn line_at(&self, at_ms: f64) -> Option<f64> {
        let l = self.lock?;
        if at_ms - l.at_ms > self.run_on_ms() {
            return None;
        }
        if l.reverse {
            return Some(l.y + l.past);
        }
        self.line.map(|(slope, t, v)| v + slope * (at_ms - t))
    }

    fn frames_at(&self, at_ms: f64) -> Option<f64> {
        let y = self.line_at(at_ms)?;
        Some(if self.lock?.reverse { y } else { y.max(self.high) })
    }

    /// Show position in ms on the label timeline, offset included.
    pub fn position_ms(&self, at_ms: f64) -> Option<u64> {
        let fps = self.lock?.tc.fps;
        Some(self.with_offset(self.frames_at(at_ms)?, fps))
    }

    /// `frames` with the operator offset, in ms on the label timeline. The
    /// offset stops at midnight: a negative one at 00:00:00:00 must not land
    /// on the last cue of the list.
    pub fn with_offset(&self, frames: f64, fps: TimecodeFps) -> u64 {
        let day = fps.frames_per_day() as f64;
        let at = (frames.rem_euclid(day) + f64::from(self.opts.offset_frames)).clamp(0.0, day - 1.0);
        let whole = at.floor();
        let tc = Timecode::from_frame_index(whole as i64, fps);
        let second = (tc.to_ms() / 1_000) * 1_000;
        let into = (f64::from(tc.frames) + at - whole) * 1_000.0 / fps.rate();
        second + (into.round() as u64).min(999)
    }

    /// Everything that happened up to `now_ms`, oldest first.
    pub fn poll(&mut self, now_ms: f64) -> Vec<TimecodeEvent> {
        self.expire(now_ms);
        self.now_ms = now_ms;
        if let (Some(y), Some(l)) = (self.frames_at(now_ms), self.lock) {
            self.high = y;
            self.label = Some(Timecode::from_frame_index(y.floor() as i64, l.tc.fps));
        }
        let limit = (TIMECODE_LOSS_MS as f64).max(self.opts.freewheel_ms as f64);
        if !self.lost && self.last_good_ms.is_some_and(|t| now_ms - t >= limit) {
            self.lost = true;
            self.unlock();
            self.events.push(TimecodeEvent::Lost);
        }
        std::mem::take(&mut self.events)
    }
}

/// Least squares through `points`: slope, and the mean point it goes through.
/// `None` until there are enough readings for a slope worth having.
fn fit(points: &VecDeque<(f64, f64)>) -> Option<(f64, f64, f64)> {
    let (first, last) = (points.front()?, points.back()?);
    if points.len() < 8 || last.0 - first.0 < 250.0 {
        return None;
    }
    let n = points.len() as f64;
    let (st, sv) = points.iter().fold((0.0, 0.0), |(a, b), p| (a + (p.0 - first.0), b + (p.1 - first.1)));
    let (mt, mv) = (first.0 + st / n, first.1 + sv / n);
    let (tt, tv) = points.iter().fold((0.0, 0.0), |(a, b), p| (a + (p.0 - mt).powi(2), b + (p.0 - mt) * (p.1 - mv)));
    (tt > 0.0).then_some((tv / tt, mt, mv))
}
