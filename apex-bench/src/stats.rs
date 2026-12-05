//! Percentiles.

use std::fmt;

/// The plan's target for tick-to-wire, excluding the durable commit and the venue round trip.
pub const TARGET_P50_NS: u64 = 20_000;
pub const TARGET_P99_NS: u64 = 100_000;

/// Nearest-rank percentiles of a set of durations in nanoseconds.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub count: usize,
    pub p50: u64,
    pub p99: u64,
    pub p999: u64,
    pub max: u64,
}

impl Summary {
    /// Sorts `samples`; `None` if there are none.
    pub fn of(samples: &mut [u64]) -> Option<Self> {
        samples.sort_unstable();
        let count = samples.len();
        let max = *samples.last()?;
        // The smallest sample with at least `permille` thousandths of them at or below it.
        let at = |permille: usize| samples[(count * permille).div_ceil(1_000).saturating_sub(1)];
        Some(Self {
            count,
            p50: at(500),
            p99: at(990),
            p999: at(999),
            max,
        })
    }

    /// Whether p50 and p99 are within the plan's target.
    pub fn meets_target(&self) -> bool {
        self.p50 <= TARGET_P50_NS && self.p99 <= TARGET_P99_NS
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let us = |ns: u64| ns as f64 / 1_000.0;
        write!(
            f,
            "n={} p50={:.3}us p99={:.3}us p99.9={:.3}us max={:.3}us",
            self.count,
            us(self.p50),
            us(self.p99),
            us(self.p999),
            us(self.max)
        )
    }
}
