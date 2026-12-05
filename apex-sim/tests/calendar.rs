//! Annualisation comes from the stated interval and calendar, never from an assumption.

use apex_sim::{BarInterval, CalendarError, TradingCalendar};
use chrono::{NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc, Weekday};

const IST: i32 = 5 * 3600 + 30 * 60;
const WEEK: [Weekday; 5] = [
    Weekday::Mon,
    Weekday::Tue,
    Weekday::Wed,
    Weekday::Thu,
    Weekday::Fri,
];

fn at(h: u32, m: u32) -> NaiveTime {
    NaiveTime::from_hms_opt(h, m, 0).unwrap()
}

fn nse() -> TradingCalendar {
    TradingCalendar::new(IST, &[(at(9, 15), at(15, 30))], &WEEK, 252).unwrap()
}

fn utc(d: u32, h: u32, m: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap()
}

fn minutes(n: i64) -> BarInterval {
    BarInterval::Intraday(TimeDelta::minutes(n))
}

#[test]
fn periods_per_year_follow_the_bar_and_the_session() {
    let nse = nse();
    // 375 minutes a day.
    assert_eq!(nse.periods_per_year(minutes(5)), 75.0 * 252.0);
    // 6.25 hours make seven hourly bars, the last one short.
    assert_eq!(nse.periods_per_year(minutes(60)), 7.0 * 252.0);
    assert_eq!(nse.periods_per_year(BarInterval::Days(1)), 252.0);
    assert_eq!(nse.periods_per_year(BarInterval::Days(2)), 126.0);
    assert_eq!(nse.periods_per_year(BarInterval::Weeks(1)), 365.25 / 7.0);
    assert_eq!(nse.periods_per_year(BarInterval::Months(3)), 4.0);

    let always = TradingCalendar::always_open();
    assert_eq!(always.periods_per_year(minutes(60)), 24.0 * 365.0);
    assert_eq!(always.periods_per_year(BarInterval::Days(1)), 365.0);
}

#[test]
fn two_sessions_a_day_each_start_their_own_bars() {
    let split = TradingCalendar::new(
        0,
        &[(at(9, 0), at(11, 30)), (at(13, 0), at(15, 30))],
        &WEEK,
        250,
    )
    .unwrap();
    // 150 minutes each: three hourly bars, twice.
    assert_eq!(split.periods_per_year(minutes(60)), 6.0 * 250.0);
}

#[test]
fn the_trading_day_is_the_local_date() {
    let nse = nse();
    // 20:00 UTC on the 7th is 01:30 IST on the 8th.
    assert_eq!(
        nse.date_of(utc(7, 20, 0)),
        NaiveDate::from_ymd_opt(2026, 12, 8).unwrap()
    );
    assert!(nse.is_trading_day(NaiveDate::from_ymd_opt(2026, 12, 7).unwrap()));
    assert!(!nse.is_trading_day(NaiveDate::from_ymd_opt(2026, 12, 6).unwrap()));
    let holiday = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
    assert!(!nse.with_holidays([holiday]).is_trading_day(holiday));
}

#[test]
fn observations_fall_into_periods_of_the_interval() {
    let nse = nse();
    let five = minutes(5);
    // 09:15 IST is 03:45 UTC. A bar that closes at 09:20 belongs to the first period, and so
    // does anything up to then.
    let first = nse.period_of(utc(7, 3, 50), five);
    assert_eq!(nse.period_of(utc(7, 3, 46), five), first);
    assert_ne!(nse.period_of(utc(7, 3, 51), five), first);
    assert_ne!(nse.period_of(utc(8, 3, 50), five), first);

    // A 24-hour day that closes at midnight is still that day.
    let always = TradingCalendar::always_open();
    let day = BarInterval::Days(1);
    assert_eq!(
        always.period_of(utc(8, 0, 0), day),
        always.period_of(utc(7, 12, 0), day)
    );
    let week = BarInterval::Weeks(1);
    // 7 December 2026 is a Monday.
    assert_eq!(
        nse.period_of(utc(7, 10, 0), week),
        nse.period_of(utc(11, 10, 0), week)
    );
    assert_ne!(
        nse.period_of(utc(11, 10, 0), week),
        nse.period_of(utc(14, 10, 0), week)
    );
}

#[test]
fn a_special_session_is_a_day_of_its_own() {
    let nse = nse();
    let day = BarInterval::Days(1);
    // Friday the 11th, a Saturday session and Monday the 14th.
    let periods = [11, 12, 14].map(|d| nse.period_of(utc(d, 10, 0), day));
    assert!(periods[0] < periods[1] && periods[1] < periods[2]);
    // Two-day periods count trading days: Friday and Monday go together or apart as the count
    // falls, whatever the weekend between.
    let two = BarInterval::Days(2);
    let pair = [7, 8, 9].map(|d| nse.period_of(utc(d, 10, 0), two));
    assert!(pair[0] == pair[1] || pair[1] == pair[2]);
    assert_ne!(pair[0], pair[2]);
}

#[test]
fn a_calendar_that_cannot_be_right_is_refused() {
    let bad = |sessions: &[(NaiveTime, NaiveTime)], week: &[Weekday], days| {
        TradingCalendar::new(0, sessions, week, days).unwrap_err()
    };
    assert_eq!(bad(&[], &WEEK, 252), CalendarError::Sessions);
    assert_eq!(
        bad(&[(at(10, 0), at(9, 0))], &WEEK, 252),
        CalendarError::Sessions
    );
    assert_eq!(
        bad(&[(at(9, 0), at(12, 0)), (at(11, 0), at(13, 0))], &WEEK, 252),
        CalendarError::Sessions
    );
    assert_eq!(
        bad(&[(at(9, 0), at(12, 0))], &[], 252),
        CalendarError::Weekdays
    );
    assert_eq!(
        bad(&[(at(9, 0), at(12, 0))], &WEEK, 0),
        CalendarError::DaysPerYear
    );
    assert_eq!(
        TradingCalendar::new(100_000, &[(at(9, 0), at(12, 0))], &WEEK, 252).unwrap_err(),
        CalendarError::Offset
    );
    assert_eq!(
        nse().check(minutes(0)).unwrap_err(),
        CalendarError::Interval
    );
    assert_eq!(
        nse().check(BarInterval::Days(0)).unwrap_err(),
        CalendarError::Interval
    );
}
