//! Time for stamping events. The core itself never reads a clock.

use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// A source of nanoseconds since the Unix epoch.
pub trait Clock: Send + 'static {
    fn now_ns(&self) -> u64;
}

/// Wall time read once, then advanced by the monotonic clock: it never steps back, and stays
/// comparable with venue times apart from later corrections to the system clock.
#[derive(Debug, Clone, Copy)]
pub struct MonotonicClock {
    anchor_unix_ns: u64,
    anchor: Instant,
}

impl MonotonicClock {
    pub fn new() -> Self {
        let since_epoch = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default();
        Self {
            anchor_unix_ns: u64::try_from(since_epoch.as_nanos()).unwrap_or(u64::MAX),
            anchor: Instant::now(),
        }
    }
}

impl Default for MonotonicClock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for MonotonicClock {
    fn now_ns(&self) -> u64 {
        let elapsed = u64::try_from(self.anchor.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.anchor_unix_ns.saturating_add(elapsed)
    }
}
