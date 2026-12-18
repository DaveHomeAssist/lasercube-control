//! USB auto-reconnect after a fault. **ON by default** (Dave, T47, 2026-12-18).
//!
//! A USB unplug, write timeout or read-back fault still blacks out first,
//! exactly as before. Then the feeder retries the normal connect path with
//! exponential backoff. That path always disarms, sends `SET_OUTPUT(0)` and
//! checks the `0x81` read-back, and never sends `SET_OUTPUT(1)`. Reconnecting
//! therefore never arms and never re-latches output: light needs ARM and
//! LASER ON again (and, on a US cube, possibly the green RESET).
//!
//! Flap limit (LASERBOT T153): after [`FLAP_MAX_RECONNECTS`] automatic
//! reconnects inside [`FLAP_WINDOW_MS`], the next fault does not schedule a
//! retry. The link stays down until the operator clicks Connect, so a cable
//! that keeps dropping is seen instead of hidden. An operator Connect or
//! Disconnect clears the count.

/// T47 switch: the value `AppState::usb_auto_reconnect` starts at.
/// `true` = reconnect by itself after a fault, always DISARMED.
pub const USB_AUTO_RECONNECT: bool = true;

/// Automatic reconnects allowed inside [`FLAP_WINDOW_MS`] before a manual
/// Connect is required.
pub const FLAP_MAX_RECONNECTS: usize = 3;
pub const FLAP_WINDOW_MS: u64 = 10 * 60 * 1_000;

/// First retry delay; doubles after each failure up to [`RECONNECT_MAX_MS`].
pub const RECONNECT_BASE_MS: u64 = 1_000;
pub const RECONNECT_MAX_MS: u64 = 30_000;

/// Backoff schedule for reconnect attempts after a USB fault.
#[derive(Debug, Clone)]
pub struct ReconnectPolicy {
    base_ms: u64,
    max_ms: u64,
    /// When the next attempt is due; `None` = nothing pending.
    next_at_ms: Option<u64>,
    failures: u32,
    /// Times of recent successful automatic reconnects (flap limit).
    recent_ok_ms: Vec<u64>,
    /// The flap limit stopped retrying; a manual Connect clears it.
    flap_tripped: bool,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self::new(RECONNECT_BASE_MS, RECONNECT_MAX_MS)
    }
}

impl ReconnectPolicy {
    pub fn new(base_ms: u64, max_ms: u64) -> Self {
        Self {
            base_ms: base_ms.max(1),
            max_ms: max_ms.max(base_ms.max(1)),
            next_at_ms: None,
            failures: 0,
            recent_ok_ms: Vec::new(),
            flap_tripped: false,
        }
    }

    /// A fault dropped the session: schedule the first attempt, unless the
    /// flap limit is reached. Returns `false` when no retry was scheduled.
    pub fn on_fault(&mut self, now_ms: u64) -> bool {
        self.failures = 0;
        self.recent_ok_ms.retain(|&t| now_ms.saturating_sub(t) < FLAP_WINDOW_MS);
        if self.flap_tripped || self.recent_ok_ms.len() >= FLAP_MAX_RECONNECTS {
            self.flap_tripped = true;
            self.next_at_ms = None;
            return false;
        }
        self.next_at_ms = Some(now_ms + self.base_ms);
        true
    }

    /// The operator connected or disconnected by hand: stop retrying and
    /// clear the flap limit.
    pub fn cancel(&mut self) {
        self.next_at_ms = None;
        self.failures = 0;
        self.recent_ok_ms.clear();
        self.flap_tripped = false;
    }

    /// The session came back without this policy's help: stop the pending
    /// retry. Unlike `cancel`, the flap history and limit stay as they are,
    /// and unlike a successful `on_result`, it is not counted as a reconnect.
    pub fn settle(&mut self) {
        self.next_at_ms = None;
        self.failures = 0;
    }

    /// The flap limit stopped automatic retries until a manual Connect.
    pub fn flap_tripped(&self) -> bool {
        self.flap_tripped
    }

    pub fn pending(&self) -> bool {
        self.next_at_ms.is_some()
    }

    pub fn due(&self, now_ms: u64) -> bool {
        self.next_at_ms.is_some_and(|t| now_ms >= t)
    }

    /// Delay before the next attempt after `failures` failed ones.
    pub fn delay_ms(&self) -> u64 {
        let shift = self.failures.min(20);
        (self.base_ms.saturating_mul(1u64 << shift)).min(self.max_ms)
    }

    /// Record an attempt. Success stops retrying; failure backs off.
    pub fn on_result(&mut self, ok: bool, now_ms: u64) {
        if ok {
            self.next_at_ms = None;
            self.failures = 0;
            self.recent_ok_ms.push(now_ms);
        } else {
            self.failures = self.failures.saturating_add(1);
            self.next_at_ms = Some(now_ms + self.delay_ms());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_on() {
        // T47: Dave chose auto-reconnect (2026-12-18).
        const { assert!(USB_AUTO_RECONNECT) };
    }

    #[test]
    fn flap_limit_stops_retrying_until_manual_connect() {
        let mut p = ReconnectPolicy::new(10, 100);
        let mut t = 0;
        for _ in 0..FLAP_MAX_RECONNECTS {
            assert!(p.on_fault(t));
            t += 10;
            assert!(p.due(t));
            p.on_result(true, t);
            assert!(!p.pending());
            t += 1_000;
        }
        // One more drop inside the window: no retry, flagged.
        assert!(!p.on_fault(t));
        assert!(!p.pending() && p.flap_tripped());
        // Still tripped later on, until the operator acts.
        assert!(!p.on_fault(t + FLAP_WINDOW_MS * 2));
        p.cancel();
        assert!(!p.flap_tripped());
        assert!(p.on_fault(t + FLAP_WINDOW_MS * 2));
    }

    #[test]
    fn flap_window_forgets_old_reconnects() {
        let mut p = ReconnectPolicy::new(10, 100);
        let mut t = 0;
        for _ in 0..FLAP_MAX_RECONNECTS {
            p.on_fault(t);
            p.on_result(true, t + 10);
            t += 60_000;
        }
        // The first reconnect is now outside the window: retry allowed.
        assert!(p.on_fault(FLAP_WINDOW_MS + 11));
        assert!(!p.flap_tripped());
    }

    #[test]
    fn failed_attempts_do_not_count_toward_the_flap_limit() {
        let mut p = ReconnectPolicy::new(10, 100);
        p.on_fault(0);
        for i in 0..20 {
            p.on_result(false, i * 100);
        }
        assert!(p.pending() && !p.flap_tripped());
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut p = ReconnectPolicy::default();
        assert!(!p.pending() && !p.due(u64::MAX));
        p.on_fault(0);
        assert!(!p.due(999) && p.due(1_000));
        let mut t = 1_000;
        let mut delays = Vec::new();
        for _ in 0..8 {
            p.on_result(false, t);
            let d = p.delay_ms();
            delays.push(d);
            assert!(!p.due(t + d - 1) && p.due(t + d));
            t += d;
        }
        assert_eq!(delays, vec![2_000, 4_000, 8_000, 16_000, 30_000, 30_000, 30_000, 30_000]);
        p.on_result(true, t);
        assert!(!p.pending());
        // A new fault starts over at the base delay.
        p.on_fault(t);
        assert!(p.due(t + 1_000) && !p.due(t + 999));
        p.cancel();
        assert!(!p.pending());
    }
}
