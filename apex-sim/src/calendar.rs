//! The trading calendar and the return interval: what a day is, how many periods make a year and
//! where one period ends and the next begins.

use crate::Time;
use chrono::{Datelike, FixedOffset, NaiveDate, NaiveTime, TimeDelta, Timelike, Weekday};
use serde::Serialize;
use std::collections::BTreeSet;

const DAY_SECONDS: u32 = 86_400;
const NANOS: i64 = 1_000_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum CalendarError {
    #[error("a UTC offset is less than a day")]
    Offset,
    #[error("sessions must be given, each ending after it opens, in order and not overlapping")]
    Sessions,
    #[error("at least one weekday must trade")]
    Weekdays,
    #[error("a year has 1 to 366 trading days")]
    DaysPerYear,
    #[error("an interval is positive, and an intraday one is at most a day")]
    Interval,
}

/// The spacing of the return series.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum BarInterval {
    /// Counted from the open of each session.
    Intraday(TimeDelta),
    /// Trading days.
    Days(u32),
    Weeks(u32),
    Months(u32),
}

/// One period of a return series. Only comparing two says anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Period(i64, i64);

/// When a market trades. The offset from UTC is fixed: daylight saving is not handled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TradingCalendar {
    utc_offset_seconds: i32,
    /// Seconds from local midnight, ascending.
    sessions: Vec<(u32, u32)>,
    /// Monday first.
    weekdays: [bool; 7],
    holidays: BTreeSet<NaiveDate>,
    days_per_year: u32,
}

impl TradingCalendar {
    /// A session that closes at 00:00 runs to the end of the day.
    pub fn new(
        utc_offset_seconds: i32,
        sessions: &[(NaiveTime, NaiveTime)],
        weekdays: &[Weekday],
        days_per_year: u32,
    ) -> Result<Self, CalendarError> {
        if FixedOffset::east_opt(utc_offset_seconds).is_none() {
            return Err(CalendarError::Offset);
        }
        let sessions: Vec<(u32, u32)> = sessions
            .iter()
            .map(|(open, close)| {
                let close = match close.num_seconds_from_midnight() {
                    0 => DAY_SECONDS,
                    seconds => seconds,
                };
                (open.num_seconds_from_midnight(), close)
            })
            .collect();
        let ordered = sessions.iter().all(|(open, close)| open < close)
            && sessions.windows(2).all(|pair| pair[0].1 <= pair[1].0);
        if sessions.is_empty() || !ordered {
            return Err(CalendarError::Sessions);
        }
        let mut trades = [false; 7];
        for day in weekdays {
            trades[day.num_days_from_monday() as usize] = true;
        }
        if !trades.contains(&true) {
            return Err(CalendarError::Weekdays);
        }
        if !(1..=366).contains(&days_per_year) {
            return Err(CalendarError::DaysPerYear);
        }
        Ok(Self {
            utc_offset_seconds,
            sessions,
            weekdays: trades,
            holidays: BTreeSet::new(),
            days_per_year,
        })
    }

    /// Every minute of every day, UTC: crypto venues.
    pub fn always_open() -> Self {
        Self {
            utc_offset_seconds: 0,
            sessions: vec![(0, DAY_SECONDS)],
            weekdays: [true; 7],
            holidays: BTreeSet::new(),
            days_per_year: 365,
        }
    }

    pub fn with_holidays(mut self, holidays: impl IntoIterator<Item = NaiveDate>) -> Self {
        self.holidays.extend(holidays);
        self
    }

    pub fn days_per_year(&self) -> u32 {
        self.days_per_year
    }

    /// The local date and the nanoseconds since local midnight.
    fn local(&self, t: Time) -> (NaiveDate, i64) {
        let offset = TimeDelta::seconds(self.utc_offset_seconds.into());
        let local = t.naive_utc() + offset;
        let seconds = i64::from(local.time().num_seconds_from_midnight());
        (
            local.date(),
            seconds * NANOS + i64::from(local.time().nanosecond()),
        )
    }

    /// The local date at `t`.
    pub fn date_of(&self, t: Time) -> NaiveDate {
        self.local(t).0
    }

    /// The local date of what ended at `t`: a day that closes at midnight is still that day.
    pub fn date_ending(&self, t: Time) -> NaiveDate {
        self.date_of(t - TimeDelta::nanoseconds(1))
    }

    pub fn is_trading_day(&self, date: NaiveDate) -> bool {
        self.weekdays[date.weekday().num_days_from_monday() as usize]
            && !self.holidays.contains(&date)
    }

    /// Whether `interval` can be used.
    pub fn check(&self, interval: BarInterval) -> Result<(), CalendarError> {
        let good = match interval {
            BarInterval::Intraday(length) => {
                length > TimeDelta::zero() && length <= TimeDelta::days(1)
            }
            BarInterval::Days(n) | BarInterval::Weeks(n) | BarInterval::Months(n) => n > 0,
        };
        good.then_some(()).ok_or(CalendarError::Interval)
    }

    /// How many periods of `interval` a year holds. Meaningful for an interval that passes
    /// [`check`](Self::check).
    pub fn periods_per_year(&self, interval: BarInterval) -> f64 {
        let days = f64::from(self.days_per_year);
        match interval {
            BarInterval::Intraday(length) => {
                let length = nanos(length);
                let per_day: i64 = self
                    .sessions
                    .iter()
                    .map(|session| bars_in(*session, length))
                    .sum();
                per_day as f64 * days
            }
            BarInterval::Days(n) => days / f64::from(n),
            BarInterval::Weeks(n) => 365.25 / 7.0 / f64::from(n),
            BarInterval::Months(n) => 12.0 / f64::from(n),
        }
    }

    /// The period that what ended at `t` belongs to.
    pub fn period_of(&self, t: Time, interval: BarInterval) -> Period {
        let (date, at) = self.local(t - TimeDelta::nanoseconds(1));
        match interval {
            BarInterval::Intraday(length) => {
                let length = nanos(length);
                // The last session that has opened; before the first, the first.
                let session = self
                    .sessions
                    .iter()
                    .rposition(|(open, _)| i64::from(*open) * NANOS <= at)
                    .unwrap_or(0);
                let (open, _) = self.sessions[session];
                let bar = ((at - i64::from(open) * NANOS).max(0) / length)
                    .min(bars_in(self.sessions[session], length) - 1);
                // At most 86 400e9 bars a day, so sessions never collide.
                Period(day_number(date), session as i64 * (DAY_NANOS + 1) + bar)
            }
            // A day with data is a day, whether or not the calendar expected it.
            BarInterval::Days(0 | 1) => Period(day_number(date), 0),
            BarInterval::Days(n) => Period(self.trading_ordinal(date).div_euclid(n.into()), 0),
            BarInterval::Weeks(n) => {
                Period(day_number(date).div_euclid(7) / i64::from(n.max(1)), 0)
            }
            BarInterval::Months(n) => {
                let month = i64::from(date.year()) * 12 + i64::from(date.month0());
                Period(month.div_euclid(i64::from(n.max(1))), 0)
            }
        }
    }

    /// The number of trading days before `date`, counted from a fixed Monday.
    fn trading_ordinal(&self, date: NaiveDate) -> i64 {
        let number = day_number(date);
        let per_week = self.weekdays.iter().filter(|trades| **trades).count() as i64;
        let part = number.rem_euclid(7) as usize;
        let in_week = self.weekdays[..part]
            .iter()
            .filter(|trades| **trades)
            .count() as i64;
        let holidays = self
            .holidays
            .range(..date)
            .filter(|day| self.weekdays[day.weekday().num_days_from_monday() as usize])
            .count() as i64;
        number.div_euclid(7) * per_week + in_week - holidays
    }
}

const DAY_NANOS: i64 = DAY_SECONDS as i64 * NANOS;

/// Days since Monday 29 December 1969.
fn day_number(date: NaiveDate) -> i64 {
    // `from_ce` counts from 1 January of year 1, a Monday.
    i64::from(date.num_days_from_ce()) - 1 - 102_737 * 7
}

fn nanos(length: TimeDelta) -> i64 {
    length.num_nanoseconds().unwrap_or(DAY_NANOS).max(1)
}

/// Bars of `length` nanoseconds in a session, the last one possibly short.
fn bars_in((open, close): (u32, u32), length: i64) -> i64 {
    let session = i64::from(close - open) * NANOS;
    (session + length - 1) / length
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn day_numbers_start_on_a_monday() {
        let monday = NaiveDate::from_ymd_opt(1969, 12, 29).unwrap();
        assert_eq!(monday.weekday(), Weekday::Mon);
        assert_eq!(day_number(monday), 0);
        let later = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        assert_eq!(day_number(later).rem_euclid(7), 0);
    }
}
