//! Show timeline: an internal transport clock (Play / Pause / Stop / Seek /
//! Loop) and QLab-style GO / BACK for the existing timecode cue stack.
//!
//! The timeline does not own a cue list. It plays the one list the engine
//! already has: `TimecodeEngine::cues()`, saved in `.lcc` show files as
//! `timecode_cues` (T121/T122). External MTC/OSC timecode and this internal
//! clock are two clocks for the same list, and only one may drive it at a
//! time: while `--timecode` is on, the server refuses Play/GO/BACK/Seek here.
//!
//! An entry may carry `wait_for_go`: the playhead stops at the entry's start
//! (state `Holding`) and the entry only fires when the operator presses GO.
//!
//! Pure and deterministic: every call takes `now_ms` and the cue list, so the
//! tests drive it with a fake clock. The only output is `TimelineAction`, which
//! the server routes through `trigger_cue_with_fade` (crossfade, effect layers,
//! then the SafetyFilter). The timeline never arms, never turns LASER ON, never
//! touches `SafetyConfig`, and Stop does not change the output: BLACKOUT is the
//! only way to make the beam go dark.

use crate::timecode::TimecodeCueEntry;
use serde::{Deserialize, Serialize};

/// Tail after the last entry when no explicit length is set.
pub const DEFAULT_TAIL_MS: u64 = 10_000;
/// Shortest explicit timeline length.
pub const MIN_LENGTH_MS: u64 = 1_000;
/// Longest timeline (and latest entry start) accepted: 24 h.
pub const MAX_LENGTH_MS: u64 = 24 * 3_600 * 1_000;
/// Longest entry label kept.
pub const MAX_ENTRY_LABEL: usize = 40;

/// Loop and length as saved in a `.lcc` show file (`"timeline"`). Left out
/// of the file when both are default, so shows without them stay readable
/// by builds from before this block existed.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TimelineSettings {
    #[serde(default, rename = "loop", skip_serializing_if = "std::ops::Not::not")]
    pub loop_enabled: bool,
    /// `None` = automatic (last start + `DEFAULT_TAIL_MS`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_ms: Option<u64>,
}

impl TimelineSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Clamp an explicit length to 1 s .. 24 h (0 means automatic).
    pub fn sanitized(self) -> Self {
        Self {
            loop_enabled: self.loop_enabled,
            length_ms: self.length_ms.filter(|&l| l > 0).map(|l| l.clamp(MIN_LENGTH_MS, MAX_LENGTH_MS)),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TransportState {
    /// At 0, nothing fired by the timeline yet.
    Stopped,
    Playing,
    Paused,
    /// Parked at a `wait_for_go` entry's start; GO (or Play) fires it.
    Holding,
}

/// Why the timeline fired a cue (shown in the session log).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FireReason {
    /// The playhead crossed the entry's start.
    Reached,
    Go,
    Back,
    Seek,
}

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineAction {
    FireCue {
        index: usize,
        cue_id: usize,
        fade_ms: u32,
        reason: FireReason,
        /// Entries the playhead crossed in one tick without firing (only the
        /// latest fires, like the timecode engine).
        skipped: usize,
    },
    /// The playhead stopped at a `wait_for_go` entry.
    Hold { index: usize, cue_id: usize },
    /// The playhead reached the end and the timeline is not looping.
    Ended,
    /// Looped back to 0.
    Looped,
    /// The transport paused itself (blackout, mode switch, cue edit).
    AutoPaused(String),
}

/// What `/api/state.timeline` and `/api/timeline` report.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct TimelineSnapshot {
    pub state: TransportState,
    pub position_ms: u64,
    pub length_ms: u64,
    /// True when the length is the automatic last start + `DEFAULT_TAIL_MS`.
    pub length_auto: bool,
    pub loop_enabled: bool,
    pub active_index: Option<usize>,
    pub active_cue_id: Option<usize>,
    pub next_index: Option<usize>,
    pub hold_index: Option<usize>,
    pub entry_count: usize,
    /// Bumped whenever the entry list is replaced (edit or show load), so a
    /// poller of `/api/state` knows to re-read `/api/timeline` for `entries`.
    pub entries_rev: u64,
    /// Left out of `/api/state.timeline` (polled every 50 ms); full in `/api/timeline`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<TimecodeCueEntry>,
    /// `internal` when this clock may drive the list; `external` while
    /// `--timecode` owns it (transport commands are refused). Both sit
    /// behind the `TimecodeSource` seam and never run together.
    pub clock: &'static str,
    /// Why Play/GO/BACK/Seek are refused right now, if they are.
    pub blocked: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Timeline {
    state: TransportState,
    /// Position at `anchor_ms` (or the frozen position when not playing).
    pos_ms: u64,
    /// Wall time when playback last (re)started from `pos_ms`.
    anchor_ms: Option<u64>,
    active_index: Option<usize>,
    hold_index: Option<usize>,
    /// The entry GO already released, so the playhead does not hold on it again.
    released: Option<usize>,
    loop_enabled: bool,
    length_ms: Option<u64>,
    /// Was the output ARMED or LASER ON at the last `observe_output`?
    was_armed: bool,
    entries_rev: u64,
}

impl Default for Timeline {
    fn default() -> Self {
        Self {
            state: TransportState::Stopped,
            pos_ms: 0,
            anchor_ms: None,
            active_index: None,
            hold_index: None,
            released: None,
            loop_enabled: false,
            length_ms: None,
            was_armed: false,
            entries_rev: 0,
        }
    }
}

/// Index of the entry live at `pos` (the last one whose start is `<= pos`).
pub fn index_at(cues: &[TimecodeCueEntry], pos: u64) -> Option<usize> {
    cues.iter().rposition(|c| c.start_ms <= pos)
}

/// Automatic length: last start + `DEFAULT_TAIL_MS` (or the last fade, if longer).
pub fn auto_length(cues: &[TimecodeCueEntry]) -> u64 {
    cues.last()
        .map(|c| c.start_ms + DEFAULT_TAIL_MS.max(c.crossfade_ms as u64))
        .unwrap_or(DEFAULT_TAIL_MS)
}

/// Check and normalise an operator-edited entry list: sorted by start, label
/// trimmed, fade clamped to the crossfade limit, pads must exist.
pub fn validate_entries(
    mut cues: Vec<TimecodeCueEntry>,
    pad_ids: &[usize],
) -> Result<Vec<TimecodeCueEntry>, String> {
    if cues.len() > crate::timecode::MAX_TIMECODE_CUES {
        return Err(format!(
            "timeline has {} entries (max {})",
            cues.len(),
            crate::timecode::MAX_TIMECODE_CUES
        ));
    }
    for (i, c) in cues.iter_mut().enumerate() {
        if !pad_ids.contains(&c.cue_id) {
            return Err(format!("entry {}: no cue pad {}", i + 1, c.cue_id));
        }
        if c.start_ms > MAX_LENGTH_MS {
            return Err(format!(
                "entry {}: start {} ms is past 24 h",
                i + 1,
                c.start_ms
            ));
        }
        c.crossfade_ms = c.crossfade_ms.min(crate::crossfade::MAX_CROSSFADE_MS);
        c.label = c.label.trim().chars().take(MAX_ENTRY_LABEL).collect();
    }
    // Stable sort: entries with the same start keep the order they were given.
    cues.sort_by_key(|c| c.start_ms);
    Ok(cues)
}

impl Timeline {
    pub fn state(&self) -> TransportState {
        self.state
    }

    pub fn is_running(&self) -> bool {
        matches!(
            self.state,
            TransportState::Playing | TransportState::Holding
        )
    }

    pub fn position(&self, now_ms: u64) -> u64 {
        match (self.state, self.anchor_ms) {
            (TransportState::Playing, Some(a)) => self.pos_ms + now_ms.saturating_sub(a),
            _ => self.pos_ms,
        }
    }

    pub fn length(&self, cues: &[TimecodeCueEntry]) -> u64 {
        self.length_ms.unwrap_or_else(|| auto_length(cues))
    }

    pub fn settings(&self) -> TimelineSettings {
        TimelineSettings { loop_enabled: self.loop_enabled, length_ms: self.length_ms }
    }

    /// Apply saved settings (show load). Does not move the playhead.
    pub fn apply_settings(&mut self, s: &TimelineSettings, now_ms: u64) {
        let s = s.clone().sanitized();
        self.loop_enabled = s.loop_enabled;
        self.set_length(s.length_ms, now_ms);
    }

    pub fn set_loop(&mut self, on: bool) {
        self.loop_enabled = on;
    }

    /// `None` = automatic. An explicit length is clamped to 1 s .. 24 h.
    pub fn set_length(&mut self, len: Option<u64>, now_ms: u64) {
        self.freeze(now_ms);
        self.length_ms = len.map(|l| l.clamp(MIN_LENGTH_MS, MAX_LENGTH_MS));
        if self.state == TransportState::Playing {
            self.anchor_ms = Some(now_ms);
        }
    }

    /// Fold elapsed play time into `pos_ms`.
    fn freeze(&mut self, now_ms: u64) {
        self.pos_ms = self.position(now_ms);
        if self.anchor_ms.is_some() {
            self.anchor_ms = Some(now_ms);
        }
    }

    fn fire(
        &mut self,
        cues: &[TimecodeCueEntry],
        index: usize,
        reason: FireReason,
        skipped: usize,
    ) -> TimelineAction {
        self.active_index = Some(index);
        let e = &cues[index];
        let fade_ms = match reason {
            // Seek and BACK are rehearsal jumps: cut, don't fade.
            FireReason::Seek | FireReason::Back => 0,
            FireReason::Reached | FireReason::Go => e.crossfade_ms,
        };
        TimelineAction::FireCue {
            index,
            cue_id: e.cue_id,
            fade_ms,
            reason,
            skipped,
        }
    }

    pub fn play(
        &mut self,
        cues: &[TimecodeCueEntry],
        now_ms: u64,
    ) -> Result<Vec<TimelineAction>, String> {
        if cues.is_empty() {
            return Err("the timeline has no entries".into());
        }
        match self.state {
            TransportState::Playing => Ok(Vec::new()),
            TransportState::Holding => self.go(cues, now_ms),
            TransportState::Stopped | TransportState::Paused => {
                if self.pos_ms >= self.length(cues) {
                    // Play at the end starts over, like any transport.
                    self.pos_ms = 0;
                    self.active_index = None;
                    self.released = None;
                }
                self.state = TransportState::Playing;
                self.anchor_ms = Some(now_ms);
                Ok(self.tick(cues, now_ms))
            }
        }
    }

    pub fn pause(&mut self, now_ms: u64) {
        if self.state == TransportState::Stopped {
            return;
        }
        self.freeze(now_ms);
        self.anchor_ms = None;
        self.hold_index = None;
        self.state = TransportState::Paused;
    }

    /// Back to 0 and forget the active entry. The server then fires the
    /// show's Blank pad (pad 9 by default; Dave A4, 2026-12-21). Pause is the
    /// control that keeps the current look.
    pub fn stop(&mut self) {
        let loop_enabled = self.loop_enabled;
        let length_ms = self.length_ms;
        let was_armed = self.was_armed;
        let entries_rev = self.entries_rev;
        *self = Self {
            loop_enabled,
            length_ms,
            was_armed,
            entries_rev,
            ..Self::default()
        };
    }

    /// Move the playhead. The entry live at the new position fires as a cut
    /// (if it isn't already the active one). Seeking never holds.
    pub fn seek(
        &mut self,
        cues: &[TimecodeCueEntry],
        pos_ms: u64,
        now_ms: u64,
    ) -> Vec<TimelineAction> {
        let pos = pos_ms.min(self.length(cues));
        self.pos_ms = pos;
        self.released = None;
        self.hold_index = None;
        match self.state {
            TransportState::Playing => self.anchor_ms = Some(now_ms),
            TransportState::Holding | TransportState::Stopped => {
                self.state = TransportState::Paused;
                self.anchor_ms = None;
            }
            TransportState::Paused => {}
        }
        match index_at(cues, pos) {
            Some(i) if self.active_index != Some(i) => {
                vec![self.fire(cues, i, FireReason::Seek, 0)]
            }
            Some(_) => Vec::new(),
            None => {
                self.active_index = None;
                Vec::new()
            }
        }
    }

    /// The entry GO would fire next.
    pub fn next_index(&self, cues: &[TimecodeCueEntry]) -> Option<usize> {
        if let Some(h) = self.hold_index {
            return Some(h);
        }
        let n = match self.active_index {
            Some(i) => i + 1,
            None => cues.iter().position(|c| c.start_ms >= self.pos_ms)?,
        };
        (n < cues.len()).then_some(n)
    }

    /// Fire the next entry with its own fade and play on from its start.
    pub fn go(
        &mut self,
        cues: &[TimecodeCueEntry],
        now_ms: u64,
    ) -> Result<Vec<TimelineAction>, String> {
        let Some(n) = self.next_index(cues) else {
            return Err("GO: no next entry".into());
        };
        self.pos_ms = cues[n].start_ms;
        self.anchor_ms = Some(now_ms);
        self.state = TransportState::Playing;
        self.hold_index = None;
        self.released = Some(n);
        Ok(vec![self.fire(cues, n, FireReason::Go, 0)])
    }

    /// Jump to the entry before the active one, as a cut, and pause there.
    pub fn back(
        &mut self,
        cues: &[TimecodeCueEntry],
        now_ms: u64,
    ) -> Result<Vec<TimelineAction>, String> {
        let Some(prev) = self.active_index.and_then(|i| i.checked_sub(1)) else {
            return Err("BACK: already at the first entry".into());
        };
        let _ = now_ms;
        self.pos_ms = cues[prev].start_ms;
        self.anchor_ms = None;
        self.state = TransportState::Paused;
        self.hold_index = None;
        self.released = None;
        Ok(vec![self.fire(cues, prev, FireReason::Back, 0)])
    }

    /// Advance the playhead; fire, hold, end or loop as it crosses entries.
    pub fn tick(&mut self, cues: &[TimecodeCueEntry], now_ms: u64) -> Vec<TimelineAction> {
        if self.state != TransportState::Playing || cues.is_empty() {
            return Vec::new();
        }
        let len = self.length(cues);
        let pos = self.position(now_ms);
        let reached = index_at(cues, pos.min(len));
        let mut out = Vec::new();

        // Entries newly crossed this tick, in order.
        let first_new = self.active_index.map(|i| i + 1).unwrap_or(0);
        if let Some(target) = reached.filter(|&t| t + 1 > first_new) {
            let hold =
                (first_new..=target).find(|&k| cues[k].wait_for_go && self.released != Some(k));
            match hold {
                Some(k) => {
                    if k > first_new {
                        out.push(self.fire(cues, k - 1, FireReason::Reached, k - 1 - first_new));
                    }
                    self.pos_ms = cues[k].start_ms;
                    self.anchor_ms = None;
                    self.state = TransportState::Holding;
                    self.hold_index = Some(k);
                    out.push(TimelineAction::Hold {
                        index: k,
                        cue_id: cues[k].cue_id,
                    });
                    return out;
                }
                None => out.push(self.fire(cues, target, FireReason::Reached, target - first_new)),
            }
        }

        if pos >= len {
            if self.loop_enabled {
                self.pos_ms = 0;
                self.anchor_ms = Some(now_ms);
                self.active_index = None;
                self.released = None;
                out.push(TimelineAction::Looped);
                // The entry at 0 (if any) fires on this same tick.
                out.extend(self.tick(cues, now_ms));
            } else {
                self.pos_ms = len;
                self.anchor_ms = None;
                self.state = TransportState::Paused;
                out.push(TimelineAction::Ended);
            }
        }
        out
    }

    /// Watch the output state (A5, Dave 2026-12-21). A drop to DISARMED
    /// (Disarm, watchdog, USB loss, lock, mode switch, show load) pauses a
    /// running timeline, and ARM + LASER ON does not resume it. An operator
    /// BLACKOUT (T235) only drops LASER ON -> ARMED, so the timeline keeps
    /// running dark and LASER ON relights in sync. Never changes the output.
    pub fn observe_output(&mut self, armed_or_on: bool, now_ms: u64) -> Option<TimelineAction> {
        let dropped = self.was_armed && !armed_or_on;
        self.was_armed = armed_or_on;
        if dropped && self.is_running() {
            self.pause(now_ms);
            return Some(TimelineAction::AutoPaused("output went DISARMED".into()));
        }
        None
    }

    /// Pause for a reason outside the timeline (external clock, mode switch).
    pub fn auto_pause(&mut self, now_ms: u64, why: &str) -> Option<TimelineAction> {
        if self.is_running() {
            self.pause(now_ms);
            return Some(TimelineAction::AutoPaused(why.to_string()));
        }
        None
    }

    /// The entry list changed: pause at the same position and re-point the
    /// active entry without firing anything.
    pub fn on_entries_changed(&mut self, cues: &[TimecodeCueEntry], now_ms: u64) {
        self.entries_rev += 1;
        if self.is_running() {
            self.pause(now_ms);
        }
        self.hold_index = None;
        self.released = None;
        self.pos_ms = self.pos_ms.min(self.length(cues));
        self.active_index = if self.state == TransportState::Stopped {
            None
        } else {
            index_at(cues, self.pos_ms)
        };
    }

    pub fn snapshot(
        &self,
        cues: &[TimecodeCueEntry],
        now_ms: u64,
        blocked: Option<String>,
        external: bool,
    ) -> TimelineSnapshot {
        let len = self.length(cues);
        TimelineSnapshot {
            state: self.state,
            position_ms: self.position(now_ms).min(len),
            length_ms: len,
            length_auto: self.length_ms.is_none(),
            loop_enabled: self.loop_enabled,
            active_index: self.active_index,
            active_cue_id: self
                .active_index
                .and_then(|i| cues.get(i))
                .map(|c| c.cue_id),
            next_index: self.next_index(cues),
            hold_index: self.hold_index,
            entry_count: cues.len(),
            entries_rev: self.entries_rev,
            entries: cues.to_vec(),
            clock: if external { "external" } else { "internal" },
            blocked,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(start_ms: u64, cue_id: usize, fade: u32) -> TimecodeCueEntry {
        TimecodeCueEntry {
            start_ms,
            cue_id,
            crossfade_ms: fade,
            ..Default::default()
        }
    }
    fn hold(start_ms: u64, cue_id: usize) -> TimecodeCueEntry {
        TimecodeCueEntry {
            start_ms,
            cue_id,
            wait_for_go: true,
            ..Default::default()
        }
    }
    fn fired(a: &[TimelineAction]) -> Vec<(usize, u32, FireReason)> {
        a.iter()
            .filter_map(|x| match x {
                TimelineAction::FireCue {
                    cue_id,
                    fade_ms,
                    reason,
                    ..
                } => Some((*cue_id, *fade_ms, *reason)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn plays_entries_on_time_with_their_fades() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 500), e(2_500, 3, 0)];
        let mut t = Timeline::default();
        let a = t.play(&cues, 10_000).unwrap();
        assert_eq!(fired(&a), vec![(1, 0, FireReason::Reached)]);
        assert!(t.tick(&cues, 10_999).is_empty());
        assert_eq!(
            fired(&t.tick(&cues, 11_000)),
            vec![(2, 500, FireReason::Reached)]
        );
        assert!(t.tick(&cues, 12_000).is_empty());
        assert_eq!(
            fired(&t.tick(&cues, 12_500)),
            vec![(3, 0, FireReason::Reached)]
        );
        assert_eq!(t.state(), TransportState::Playing);
    }

    #[test]
    fn a_late_tick_fires_only_the_latest_entry_and_counts_the_rest() {
        let cues = vec![e(0, 1, 0), e(100, 2, 0), e(200, 3, 0), e(300, 4, 0)];
        let mut t = Timeline::default();
        t.play(&cues, 0).unwrap();
        let a = t.tick(&cues, 350);
        assert_eq!(fired(&a), vec![(4, 0, FireReason::Reached)]);
        assert!(matches!(a[0], TimelineAction::FireCue { skipped: 2, .. }));
    }

    #[test]
    fn pause_freezes_and_play_resumes_from_the_same_spot() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 0)];
        let mut t = Timeline::default();
        t.play(&cues, 0).unwrap();
        t.pause(600);
        assert_eq!(t.position(5_000), 600);
        assert!(t.tick(&cues, 5_000).is_empty(), "paused never fires");
        t.play(&cues, 5_000).unwrap();
        assert!(t.tick(&cues, 5_399).is_empty());
        assert_eq!(
            fired(&t.tick(&cues, 5_400)),
            vec![(2, 0, FireReason::Reached)]
        );
    }

    #[test]
    fn wait_for_go_holds_before_firing_and_go_releases_it() {
        let cues = vec![e(0, 1, 0), hold(1_000, 2), e(2_000, 3, 0)];
        let mut t = Timeline::default();
        t.play(&cues, 0).unwrap();
        let a = t.tick(&cues, 1_500);
        assert_eq!(
            a,
            vec![TimelineAction::Hold {
                index: 1,
                cue_id: 2
            }]
        );
        assert_eq!(t.state(), TransportState::Holding);
        assert_eq!(t.position(9_000), 1_000, "parked at the held entry's start");
        assert!(t.tick(&cues, 9_000).is_empty());
        let g = t.go(&cues, 9_000).unwrap();
        assert_eq!(fired(&g), vec![(2, 0, FireReason::Go)]);
        assert!(
            t.tick(&cues, 9_500).is_empty(),
            "does not hold again on the released entry"
        );
        assert_eq!(
            fired(&t.tick(&cues, 10_000)),
            vec![(3, 0, FireReason::Reached)]
        );
    }

    #[test]
    fn a_late_tick_past_a_hold_fires_what_came_before_it_then_holds() {
        let cues = vec![e(0, 1, 0), e(100, 2, 0), hold(200, 3), e(300, 4, 0)];
        let mut t = Timeline::default();
        t.play(&cues, 0).unwrap();
        let a = t.tick(&cues, 400);
        assert_eq!(fired(&a), vec![(2, 0, FireReason::Reached)]);
        assert_eq!(
            a.last(),
            Some(&TimelineAction::Hold {
                index: 2,
                cue_id: 3
            })
        );
    }

    #[test]
    fn play_while_holding_is_go() {
        let cues = vec![hold(0, 5)];
        let mut t = Timeline::default();
        let a = t.play(&cues, 0).unwrap();
        assert_eq!(
            a,
            vec![TimelineAction::Hold {
                index: 0,
                cue_id: 5
            }]
        );
        assert_eq!(
            fired(&t.play(&cues, 10).unwrap()),
            vec![(5, 0, FireReason::Go)]
        );
    }

    #[test]
    fn go_and_back_step_through_entries() {
        let cues = vec![e(0, 1, 0), e(5_000, 2, 800), e(9_000, 3, 0)];
        let mut t = Timeline::default();
        assert_eq!(
            fired(&t.go(&cues, 0).unwrap()),
            vec![(1, 0, FireReason::Go)]
        );
        assert_eq!(
            fired(&t.go(&cues, 100).unwrap()),
            vec![(2, 800, FireReason::Go)]
        );
        assert_eq!(t.position(100), 5_000, "GO jumps the playhead to the entry");
        assert_eq!(t.state(), TransportState::Playing);
        let b = t.back(&cues, 200).unwrap();
        assert_eq!(
            fired(&b),
            vec![(1, 0, FireReason::Back)],
            "BACK cuts, no fade"
        );
        assert_eq!(t.state(), TransportState::Paused);
        assert!(
            t.back(&cues, 300).is_err(),
            "nothing before the first entry"
        );
        t.go(&cues, 400).unwrap();
        t.go(&cues, 500).unwrap();
        assert!(t.go(&cues, 600).is_err(), "nothing after the last entry");
    }

    #[test]
    fn seek_cuts_to_the_entry_at_the_new_position_and_never_holds() {
        let cues = vec![e(0, 1, 0), hold(1_000, 2), e(2_000, 3, 900)];
        let mut t = Timeline::default();
        let a = t.seek(&cues, 2_100, 0);
        assert_eq!(fired(&a), vec![(3, 0, FireReason::Seek)]);
        assert_eq!(t.state(), TransportState::Paused);
        assert!(t.seek(&cues, 2_200, 0).is_empty(), "same entry: no refire");
        assert_eq!(
            fired(&t.seek(&cues, 1_000, 0)),
            vec![(2, 0, FireReason::Seek)]
        );
        assert_eq!(
            t.state(),
            TransportState::Paused,
            "seek onto a hold is not a hold"
        );
    }

    #[test]
    fn ends_paused_or_loops_back_and_refires_the_first_entry() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 0)];
        let mut t = Timeline::default();
        t.set_length(Some(2_000), 0);
        t.play(&cues, 0).unwrap();
        t.tick(&cues, 1_000);
        let a = t.tick(&cues, 2_000);
        assert_eq!(a, vec![TimelineAction::Ended]);
        assert_eq!(t.state(), TransportState::Paused);
        assert_eq!(t.position(99_999), 2_000);

        let mut l = Timeline::default();
        l.set_length(Some(2_000), 0);
        l.set_loop(true);
        l.play(&cues, 0).unwrap();
        l.tick(&cues, 1_000);
        let a = l.tick(&cues, 2_000);
        assert_eq!(a[0], TimelineAction::Looped);
        assert_eq!(fired(&a), vec![(1, 0, FireReason::Reached)]);
        assert_eq!(l.state(), TransportState::Playing);
    }

    #[test]
    fn play_at_the_end_starts_over() {
        let cues = vec![e(0, 1, 0)];
        let mut t = Timeline::default();
        t.set_length(Some(1_000), 0);
        t.play(&cues, 0).unwrap();
        t.tick(&cues, 1_000);
        assert_eq!(t.state(), TransportState::Paused);
        let a = t.play(&cues, 5_000).unwrap();
        assert_eq!(fired(&a), vec![(1, 0, FireReason::Reached)]);
        assert_eq!(t.position(5_000), 0);
    }

    #[test]
    fn stop_rewinds_without_firing_and_keeps_loop_and_length() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 0)];
        let mut t = Timeline::default();
        t.set_loop(true);
        t.set_length(Some(4_000), 0);
        t.play(&cues, 0).unwrap();
        t.tick(&cues, 1_200);
        t.stop();
        assert_eq!(t.state(), TransportState::Stopped);
        let s = t.snapshot(&cues, 0, None, false);
        assert_eq!(
            (s.position_ms, s.active_index, s.loop_enabled, s.length_ms),
            (0, None, true, 4_000)
        );
    }

    #[test]
    fn a_drop_to_disarmed_pauses_a_running_timeline_once() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 0)];
        let mut t = Timeline::default();
        assert!(t.observe_output(true, 0).is_none());
        t.play(&cues, 0).unwrap();
        assert!(t.observe_output(true, 300).is_none());
        assert!(matches!(
            t.observe_output(false, 400),
            Some(TimelineAction::AutoPaused(_))
        ));
        assert_eq!(t.state(), TransportState::Paused);
        assert_eq!(t.position(10_000), 400);
        assert!(t.observe_output(false, 500).is_none());
        // Playing while disarmed (simulator rehearsal) is allowed and not paused.
        t.play(&cues, 600).unwrap();
        assert!(t.observe_output(false, 700).is_none());
        assert_eq!(t.state(), TransportState::Playing);
    }

    #[test]
    fn editing_entries_pauses_and_repoints_without_firing() {
        let cues = vec![e(0, 1, 0), e(1_000, 2, 0)];
        let mut t = Timeline::default();
        t.play(&cues, 0).unwrap();
        t.tick(&cues, 1_500);
        let edited = vec![e(0, 1, 0), e(1_000, 2, 0), e(1_200, 4, 0)];
        t.on_entries_changed(&edited, 1_500);
        assert_eq!(t.state(), TransportState::Paused);
        let s = t.snapshot(&edited, 1_500, None, false);
        assert_eq!(
            (s.active_index, s.active_cue_id, s.next_index),
            (Some(2), Some(4), None)
        );
    }

    #[test]
    fn validate_sorts_trims_clamps_and_refuses_unknown_pads() {
        let pads = [1, 2, 3];
        let mut long = e(0, 3, 99_000);
        long.label = format!("  {}  ", "x".repeat(60));
        let v = validate_entries(vec![e(5_000, 1, 0), long], &pads).unwrap();
        assert_eq!(v[0].cue_id, 3);
        assert_eq!(v[0].crossfade_ms, crate::crossfade::MAX_CROSSFADE_MS);
        assert_eq!(v[0].label.len(), MAX_ENTRY_LABEL);
        assert!(validate_entries(vec![e(0, 9, 0)], &pads)
            .unwrap_err()
            .contains("no cue pad 9"));
        assert!(validate_entries(vec![e(MAX_LENGTH_MS + 1, 1, 0)], &pads).is_err());
    }

    #[test]
    fn empty_timeline_refuses_play_and_go() {
        let mut t = Timeline::default();
        assert!(t.play(&[], 0).is_err());
        assert!(t.go(&[], 0).is_err());
        assert_eq!(t.snapshot(&[], 0, None, false).length_ms, DEFAULT_TAIL_MS);
    }
}
