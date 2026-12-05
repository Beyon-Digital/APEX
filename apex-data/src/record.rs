//! What the store holds besides market data events: bars.

use crate::Time;
use apex_model::{Px, Qty};
use apex_refdata::InstrumentKey;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// How long a bar is. A day is a trading session, not 24 hours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum BarSize {
    /// At least 1, at most a day.
    Seconds(u32),
    Day,
}

const DAY: u32 = 86_400;

impl fmt::Display for BarSize {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Day => f.write_str("1d"),
            Self::Seconds(s) if s % 3_600 == 0 => write!(f, "{}h", s / 3_600),
            Self::Seconds(s) if s % 60 == 0 => write!(f, "{}m", s / 60),
            Self::Seconds(s) => write!(f, "{s}s"),
        }
    }
}

impl FromStr for BarSize {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let refuse = || format!("'{text}' is not a bar size: 1d, or a number of s, m or h");
        if text == "1d" {
            return Ok(Self::Day);
        }
        let split = text.len().checked_sub(1).ok_or_else(refuse)?;
        let (number, unit) = text.split_at_checked(split).ok_or_else(refuse)?;
        let unit = match unit {
            "s" => 1,
            "m" => 60,
            "h" => 3_600,
            _ => return Err(refuse()),
        };
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(refuse());
        }
        number
            .parse::<u32>()
            .ok()
            .and_then(|n| n.checked_mul(unit))
            .filter(|seconds| (1..=DAY).contains(seconds))
            .map(Self::Seconds)
            .ok_or_else(refuse)
    }
}

impl TryFrom<String> for BarSize {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<BarSize> for String {
    fn from(size: BarSize) -> String {
        size.to_string()
    }
}

/// One bar as stored. Volume is absent where the source gave none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bar {
    pub open_time: Time,
    pub close_time: Time,
    pub open: Px,
    pub high: Px,
    pub low: Px,
    pub close: Px,
    pub volume: Option<Qty>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredBar {
    pub instrument: InstrumentKey,
    pub size: BarSize,
    pub bar: Bar,
}

/// Nanoseconds since 1970, if the time can be held so.
pub(crate) fn to_ns(time: Time) -> Option<u64> {
    time.timestamp_nanos_opt()
        .and_then(|ns| u64::try_from(ns).ok())
}

/// The time `ns` nanoseconds after 1970. A `u64` of them reaches past what `i64` holds, which is
/// the year 2262; such a time is held there.
pub(crate) fn from_ns(ns: u64) -> Time {
    Time::from_timestamp_nanos(i64::try_from(ns).unwrap_or(i64::MAX))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_sizes_read_back_as_written() {
        for text in ["1s", "90s", "1m", "15m", "90m", "1h", "24h", "1d"] {
            assert_eq!(text.parse::<BarSize>().unwrap().to_string(), text);
        }
        for text in ["", "m", "0m", "25h", "1w", "+1m", "1.5h", "é"] {
            assert!(text.parse::<BarSize>().is_err(), "{text:?}");
        }
    }
}
