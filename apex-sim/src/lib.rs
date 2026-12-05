//! APEX simulation and backtesting.

#![forbid(unsafe_code)]

mod calendar;
mod fees;
mod num;

pub use calendar::{BarInterval, CalendarError, Period, TradingCalendar};
pub use fees::{Basis, FeeBook, FeeCharge, FeeError, FeeSchedule, Liquidity, OrderFills};

/// Simulated time is always UTC.
pub type Time = chrono::DateTime<chrono::Utc>;
