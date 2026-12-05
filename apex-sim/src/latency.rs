//! Delays between the venue, the strategy and the order manager, with seeded jitter.

use crate::Time;
use chrono::{DateTime, TimeDelta, Utc};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct LatencyModel {
    /// Venue to strategy: market data.
    pub data: TimeDelta,
    /// Strategy to venue: orders and cancels.
    pub order: TimeDelta,
    /// Venue to order manager: fills and other reports.
    pub report: TimeDelta,
    /// Each message takes up to this much longer, chosen evenly.
    pub jitter: TimeDelta,
}

impl LatencyModel {
    pub const ZERO: Self = Self {
        data: TimeDelta::zero(),
        order: TimeDelta::zero(),
        report: TimeDelta::zero(),
        jitter: TimeDelta::zero(),
    };

    pub(crate) fn is_valid(&self) -> bool {
        [self.data, self.order, self.report, self.jitter]
            .iter()
            .all(|d| *d >= TimeDelta::zero() && *d <= TimeDelta::days(1))
    }
}

/// SplitMix64. Written here so that a change in a dependency cannot change a result.
#[derive(Debug, Clone)]
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }

    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

/// One direction of travel. What is sent first arrives first.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Channel(Time);

impl Channel {
    pub fn new() -> Self {
        Self(DateTime::<Utc>::MIN_UTC)
    }

    /// When something sent `now` arrives.
    pub fn arrival(
        &mut self,
        now: Time,
        delay: TimeDelta,
        jitter: TimeDelta,
        rng: &mut Rng,
    ) -> Time {
        let spread = jitter.num_nanoseconds().unwrap_or(0).max(0) as u64;
        let extra = match spread {
            0 => 0,
            spread => rng.next() % (spread + 1),
        };
        let arrives = now + delay + TimeDelta::nanoseconds(extra as i64);
        self.0 = self.0.max(arrives);
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_matches_its_reference_output() {
        let mut rng = Rng::new(0);
        assert_eq!(rng.next(), 0xE220_A839_7B1D_CDAF);
        assert_eq!(rng.next(), 0x6E78_9E6A_A1B9_65F4);
    }

    #[test]
    fn a_channel_never_reorders() {
        let mut rng = Rng::new(5);
        let mut channel = Channel::new();
        let start = DateTime::<Utc>::UNIX_EPOCH;
        let mut last = start;
        for i in 0..100 {
            let now = start + TimeDelta::milliseconds(i);
            let jitter = TimeDelta::milliseconds(50);
            let arrives = channel.arrival(now, TimeDelta::zero(), jitter, &mut rng);
            assert!(arrives >= last && arrives >= now);
            last = arrives;
        }
    }
}
