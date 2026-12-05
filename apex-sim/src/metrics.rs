//! Returns, annualisation and drawdown. Statistics are in floating point; the money they are
//! made from is not.

use crate::{num, BarInterval, Time, TradingCalendar};
use apex_model::Notional;

/// The account after one instant with market data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EquityPoint {
    pub time: Time,
    pub equity: Notional,
    /// Below the highest equity so far, the initial capital included.
    pub drawdown: Notional,
}

/// What a series of period returns says. A figure that is not defined is absent, never zero.
#[derive(Debug, Clone, PartialEq)]
pub struct Metrics {
    pub periods: usize,
    pub periods_per_year: f64,
    pub total_return: f64,
    /// Compounded to a year. A short run makes a large and meaningless figure.
    pub annualised_return: Option<f64>,
    pub annualised_volatility: Option<f64>,
    /// With a risk-free rate of zero.
    pub sharpe: Option<f64>,
    /// With a risk-free rate and target of zero.
    pub sortino: Option<f64>,
    /// The largest fall from a high, as a fraction of it.
    pub max_drawdown: f64,
}

/// The return of each period: its last observation against the period before.
pub(crate) fn period_returns(
    initial: Notional,
    equity: &[EquityPoint],
    calendar: &TradingCalendar,
    interval: BarInterval,
) -> Vec<f64> {
    let mut closes: Vec<(crate::Period, f64)> = Vec::new();
    for point in equity {
        let period = calendar.period_of(point.time, interval);
        let value = num::to_f64(point.equity);
        match closes.last_mut() {
            Some((last, close)) if *last == period => *close = value,
            _ => closes.push((period, value)),
        }
    }
    let mut previous = num::to_f64(initial);
    let mut returns = Vec::with_capacity(closes.len());
    for (_, close) in closes {
        // With nothing left there is nothing to earn a return on.
        if previous <= 0.0 {
            break;
        }
        returns.push(close / previous - 1.0);
        previous = close;
    }
    returns
}

pub(crate) fn from_returns(returns: &[f64], periods_per_year: f64) -> Metrics {
    let n = returns.len();
    let (mut growth, mut peak, mut drawdown) = (1.0f64, 1.0f64, 0.0f64);
    for r in returns {
        growth *= 1.0 + r;
        peak = peak.max(growth);
        drawdown = drawdown.max((peak - growth) / peak);
    }
    let mean = returns.iter().sum::<f64>() / n.max(1) as f64;
    let deviation = (n >= 2).then(|| {
        let squares: f64 = returns.iter().map(|r| (r - mean).powi(2)).sum();
        (squares / (n - 1) as f64).sqrt()
    });
    // A deviation this small is rounding in an unchanging series.
    let moving = deviation.filter(|d| *d > 1e-12);
    let downside = (n >= 2)
        .then(|| {
            let squares: f64 = returns.iter().map(|r| r.min(0.0).powi(2)).sum();
            (squares / n as f64).sqrt()
        })
        .filter(|d| *d > 1e-12);
    let year = periods_per_year.sqrt();
    let annualised_return = (n > 0)
        .then(|| growth.max(0.0).powf(periods_per_year / n as f64) - 1.0)
        .filter(|r| r.is_finite());
    Metrics {
        periods: n,
        periods_per_year,
        total_return: growth - 1.0,
        annualised_return,
        annualised_volatility: deviation.map(|d| d * year),
        sharpe: moving.map(|d| mean / d * year),
        sortino: downside.map(|d| mean / d * year),
        max_drawdown: drawdown,
    }
}

/// The metrics of one run: returns by period, drawdown over every observation.
pub(crate) fn of_run(
    initial: Notional,
    equity: &[EquityPoint],
    calendar: &TradingCalendar,
    interval: BarInterval,
) -> (Vec<f64>, Metrics) {
    let returns = period_returns(initial, equity, calendar, interval);
    let mut metrics = from_returns(&returns, calendar.periods_per_year(interval));
    let mut peak = num::to_f64(initial);
    metrics.max_drawdown = equity.iter().fold(0.0f64, |worst, point| {
        peak = peak.max(num::to_f64(point.equity));
        worst.max(num::to_f64(point.drawdown) / peak)
    });
    (returns, metrics)
}
