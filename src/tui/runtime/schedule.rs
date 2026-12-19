//! When the next automatic refresh is due, and the clock that decides.

use std::time::{Duration, Instant, SystemTime};

/// The loop's read of monotonic and wall-clock time, injected so tests can
/// drive refresh, splash, animation, and alert deadlines deterministically
/// instead of sleeping.
pub(super) trait RuntimeClock {
    fn now(&mut self) -> Instant;
    fn system_now(&mut self) -> SystemTime;
}

pub(super) struct SystemClock;

impl RuntimeClock for SystemClock {
    fn now(&mut self) -> Instant {
        Instant::now()
    }

    fn system_now(&mut self) -> SystemTime {
        SystemTime::now()
    }
}

/// When the next automatic refresh is due, and the interval it repeats on.
/// Held together because every event that changes one changes the other.
pub(super) struct RefreshSchedule {
    pub(super) interval: Duration,
    pub(super) next_at: Instant,
}

impl RefreshSchedule {
    /// Restarts the countdown from `now`. Called after every refresh so the
    /// interval is measured between refreshes rather than drifting off a
    /// fixed origin.
    pub(super) fn restart_from(&mut self, now: Instant) {
        self.next_at = now + self.interval;
    }
}
