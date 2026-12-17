//! USB auto-reconnect after a fault (T47 prep). **OFF by default.**
//!
//! Today's rule (header of `usb_output.rs`) is that after a USB unplug, write
//! timeout or read-back fault the operator reconnects by hand. Dave decides
//! T47; turning this on is the one-line change to [`USB_AUTO_RECONNECT`].
//!
//! When on, a fault still blacks out first, exactly as before. Then the feeder
//! retries the normal connect path with exponential backoff. That path always
//! disarms, sends `SET_OUTPUT(0)` and checks the `0x81` read-back, and never
//! sends `SET_OUTPUT(1)`. Reconnecting therefore never arms: light needs ARM
//! and LASER ON again (and, on a US cube, possibly the green RESET).

/// T47 switch. `false` = today's behaviour (manual reconnect only).
pub const USB_AUTO_RECONNECT: bool = false;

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
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self::new(RECONNECT_BASE_MS, RECONNECT_MAX_MS)
    }
}

impl ReconnectPolicy {
    pub fn new(base_ms: u64, max_ms: u64) -> Self {
        Self { base_ms: base_ms.max(1), max_ms: max_ms.max(base_ms.max(1)), next_at_ms: None, failures: 0 }
    }

    /// A fault dropped the session: schedule the first attempt.
    pub fn on_fault(&mut self, now_ms: u64) {
        self.failures = 0;
        self.next_at_ms = Some(now_ms + self.base_ms);
    }

    /// The operator connected or disconnected by hand: stop retrying.
    pub fn cancel(&mut self) {
        self.next_at_ms = None;
        self.failures = 0;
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
            self.cancel();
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
    fn default_is_off() {
        // T47 is Dave's call; flipping this is the whole change.
        const { assert!(!USB_AUTO_RECONNECT) };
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
