//! Session event log: a timestamped record of every operator, OSC, USB and
//! safety action since the engine started.
//!
//! The log is in memory for the life of the engine and is never trimmed. Each
//! entry is also written to the engine's console log (`log::info!`), so a record
//! survives even if the UI was never opened. The UI reads it incrementally with
//! `GET /api/events?since=<rev>` and can export it as a text file.
//!
//! Repeats are folded instead of appended: the same message from the same source
//! within [`REPEAT_WINDOW`] bumps a counter, and a keyed entry (for example a
//! dimmer drag) is rewritten in place while it keeps changing. A folded entry keeps
//! its `id` and gets a new `rev`, so readers polling by `rev` see the update.

use serde::Serialize;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Identical messages from one source inside this window are counted, not appended.
pub const REPEAT_WINDOW: Duration = Duration::from_millis(2000);
/// A keyed entry keeps folding while updates arrive at least this often.
pub const KEYED_WINDOW: Duration = Duration::from_millis(1500);

#[derive(Copy, Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EventSource {
    /// The operator web UI.
    Ui,
    /// An OSC client (Companion, QLab, Millumin).
    Osc,
    /// A DMX lighting console (Art-Net or sACN).
    Dmx,
    /// A MIDI controller (midir).
    Midi,
    /// Audio-reactive input (cpal).
    Audio,
    /// Timecode cue stack (MTC or OSC timecode).
    Timecode,
    /// The watch remote (a paired phone).
    Remote,
    /// The internal show timeline transport (Play / GO / BACK, holds).
    Timeline,
    /// The engine itself (startup, USB, shutdown).
    Engine,
    /// A safety watchdog (UI heartbeat or burn job).
    Watchdog,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionEvent {
    /// Stable id of this entry.
    pub id: u64,
    /// Bumped every time the entry is created or folded; poll with `since=<rev>`.
    pub rev: u64,
    /// Wall clock time of the latest update, in Unix milliseconds.
    pub unix_ms: u64,
    /// Seconds since the engine started.
    pub t_secs: f64,
    pub source: EventSource,
    /// Short category: `state`, `blackout`, `mode`, `cue`, `config`, `burn`, `usb`, `security`, `engine`.
    pub kind: &'static str,
    pub message: String,
    /// How many times this exact message repeated inside the fold window.
    pub count: u32,
    #[serde(skip)]
    key: Option<String>,
    #[serde(skip)]
    at: Instant,
}

pub struct EventLog {
    start: Instant,
    /// Wall clock at engine start: tells one engine run from the next.
    run: u64,
    next_id: u64,
    rev: u64,
    events: Vec<SessionEvent>,
}

impl Default for EventLog {
    fn default() -> Self {
        Self::new()
    }
}

impl EventLog {
    pub fn new() -> Self {
        Self {
            start: Instant::now(),
            run: unix_ms(),
            next_id: 1,
            rev: 0,
            events: Vec::new(),
        }
    }

    /// Append an event, or count it against an identical recent one.
    pub fn push(&mut self, source: EventSource, kind: &'static str, message: impl Into<String>) {
        let message = message.into();
        let now = Instant::now();
        if let Some(last) = self.events.last_mut() {
            if last.key.is_none()
                && last.source == source
                && last.kind == kind
                && last.message == message
                && now.duration_since(last.at) <= REPEAT_WINDOW
            {
                last.count += 1;
                self.rev += 1;
                last.rev = self.rev;
                last.at = now;
                last.unix_ms = unix_ms();
                last.t_secs = now.duration_since(self.start).as_secs_f64();
                return;
            }
        }
        self.append(source, kind, message, None, now);
    }

    /// Append an event that later updates with the same `key` may rewrite.
    ///
    /// Returns the id of the entry that now holds `message`. While updates with the
    /// same key and source keep arriving within [`KEYED_WINDOW`] of each other, and
    /// nothing else was logged in between, the entry is rewritten in place. That
    /// keeps one slider drag to one log line.
    pub fn push_keyed(
        &mut self,
        source: EventSource,
        kind: &'static str,
        key: &str,
        message: impl Into<String>,
    ) -> u64 {
        let message = message.into();
        let now = Instant::now();
        if let Some(id) = self.foldable_keyed(source, key) {
            let start = self.start;
            self.rev += 1;
            let rev = self.rev;
            let last = self.events.last_mut().expect("foldable entry exists");
            last.message = message;
            last.rev = rev;
            last.at = now;
            last.unix_ms = unix_ms();
            last.t_secs = now.duration_since(start).as_secs_f64();
            log::info!("[event] {:?} {}: {} (updated)", last.source, last.kind, last.message);
            return id;
        }
        self.append(source, kind, message, Some(key.to_string()), now)
    }

    /// The id of the newest entry if a keyed update with `key` from `source` would fold into it.
    pub fn foldable_keyed(&self, source: EventSource, key: &str) -> Option<u64> {
        let last = self.events.last()?;
        (last.source == source
            && last.key.as_deref() == Some(key)
            && last.at.elapsed() <= KEYED_WINDOW)
            .then_some(last.id)
    }

    fn append(
        &mut self,
        source: EventSource,
        kind: &'static str,
        message: String,
        key: Option<String>,
        now: Instant,
    ) -> u64 {
        log::info!("[event] {:?} {}: {}", source, kind, message);
        let id = self.next_id;
        self.next_id += 1;
        self.rev += 1;
        self.events.push(SessionEvent {
            id,
            rev: self.rev,
            unix_ms: unix_ms(),
            t_secs: now.duration_since(self.start).as_secs_f64(),
            source,
            kind,
            message,
            count: 1,
            key,
            at: now,
        });
        id
    }

    /// Every entry created or updated after `rev`, oldest first.
    pub fn since(&self, rev: u64) -> Vec<SessionEvent> {
        self.events.iter().filter(|e| e.rev > rev).cloned().collect()
    }

    pub fn run(&self) -> u64 {
        self.run
    }

    /// The highest `rev` handed out so far (0 when empty).
    pub fn rev(&self) -> u64 {
        self.rev
    }

    pub fn len(&self) -> usize {
        self.events.len()
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    /// The newest entry's message, if any.
    pub fn latest_message(&self) -> Option<&str> {
        self.events.last().map(|e| e.message.as_str())
    }
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn appends_in_order_with_rising_ids_and_revs() {
        let mut log = EventLog::new();
        log.push(EventSource::Ui, "state", "ARMED");
        log.push(EventSource::Ui, "state", "LASER ON");
        let all = log.since(0);
        assert_eq!(all.len(), 2);
        assert_eq!((all[0].id, all[0].rev), (1, 1));
        assert_eq!((all[1].id, all[1].rev), (2, 2));
        assert_eq!(log.rev(), 2);
        assert_eq!(log.latest_message(), Some("LASER ON"));
    }

    #[test]
    fn identical_repeats_are_counted_not_appended() {
        let mut log = EventLog::new();
        log.push(EventSource::Ui, "blackout", "Blackout");
        log.push(EventSource::Ui, "blackout", "Blackout");
        log.push(EventSource::Osc, "blackout", "Blackout");
        let all = log.since(0);
        assert_eq!(all.len(), 2, "a different source starts a new entry");
        assert_eq!(all[0].count, 2);
        assert_eq!(all[0].rev, 2, "a fold bumps rev so pollers see it");
        assert_eq!(all[1].count, 1);
    }

    #[test]
    fn keyed_updates_fold_into_one_entry() {
        let mut log = EventLog::new();
        let a = log.push_keyed(EventSource::Ui, "config", "safety", "Dimmer 10% -> 20%");
        let b = log.push_keyed(EventSource::Ui, "config", "safety", "Dimmer 10% -> 35%");
        assert_eq!(a, b);
        let all = log.since(0);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].message, "Dimmer 10% -> 35%");

        log.push(EventSource::Ui, "cue", "Cue 2");
        let c = log.push_keyed(EventSource::Ui, "config", "safety", "Dimmer 35% -> 40%");
        assert_ne!(a, c, "anything logged in between ends the fold");
        assert_eq!(log.len(), 3);
    }

    #[test]
    fn since_returns_only_newer_revs() {
        let mut log = EventLog::new();
        log.push(EventSource::Engine, "engine", "start");
        let seen = log.rev();
        log.push(EventSource::Watchdog, "blackout", "Watchdog timeout");
        let fresh = log.since(seen);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].source, EventSource::Watchdog);
        assert!(log.since(log.rev()).is_empty());
    }
}
