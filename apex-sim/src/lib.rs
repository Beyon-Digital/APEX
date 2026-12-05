//! APEX simulation and backtesting: an event-driven simulator in which a strategy sees only what
//! has happened, over the same order manager, risk gate and position book as live trading, against
//! a simulated venue. It reaches no broker and no market.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase8-simulation-design.md`.

#![forbid(unsafe_code)]

mod calendar;
mod data;
mod engine;
mod fees;
mod fill;
mod instrument;
mod latency;
mod log;
mod metrics;
mod num;
mod research;
mod strategy;
mod venue;

pub use apex_oms::{OrderKind, Refusal, RiskLimits, Side};
pub use calendar::{BarInterval, CalendarError, Period, TradingCalendar};
pub use data::{Bar, Data, Event, Quote};
pub use engine::{simulate, SimConfig, SimError, SimResult};
pub use fees::{Basis, FeeBook, FeeCharge, FeeError, FeeSchedule, Liquidity, OrderFills};
pub use fill::{FillModel, NextBar, Slippage, TickFill};
pub use instrument::{InstrumentSpec, Margin, MarginCharge};
pub use latency::LatencyModel;
pub use log::SimLog;
pub use metrics::{EquityPoint, Metrics};
pub use research::{
    best, grid, sweep, walk_forward, Fold, Params, Trial, WalkForward, WalkForwardReport,
};
pub use strategy::{Context, OrderUpdate, Strategy, SubmitError, WorkingOrder};
pub use venue::{Fill, Rejection};

/// Simulated time is always UTC.
pub type Time = chrono::DateTime<chrono::Utc>;
