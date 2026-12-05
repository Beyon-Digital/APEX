//! Backtests of an authored strategy on the simulator (`apex-sim`).
//!
//! The simulator delivers one bar at a time, once it has closed; only then is the strategy asked
//! what it wants to hold. The answer becomes market orders, which fill no earlier than the open of
//! the next bar. This module turns the app's bars and settings into a run, and the run back into
//! the figures the app shows, with a statement of what was assumed.
//!
//! Design: `docs/superpowers/specs/2026-12-06-phase8-wiring-design.md`.

use apex_core::application::backtest_engine::{BacktestTrade, EquityPoint};
use apex_core::domain::models::{OrderSide, Symbol, Timeframe, OHLCV};
use apex_model::{Notional, Px, Qty, SCALE};
use apex_refdata::{InstrumentKey, Venue};
use apex_sim::{
    simulate, Bar, BarInterval, Basis, Context, Event, FeeBook, FeeCharge, FeeSchedule, Fill,
    FillModel, InstrumentSpec, NextBar, OrderKind, Side, SimConfig, SimResult, Slippage, Strategy,
    SubmitError, TradingCalendar,
};
use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeDelta, Utc, Weekday};
use serde::Serialize;

/// The id of the one fee schedule of a run: the commission the caller entered.
const COMMISSION: &str = "backtest-commission";
/// India's offset from UTC, in seconds.
const INDIA_OFFSET: i64 = 5 * 3600 + 30 * 60;
/// Fewer returns than this make annualised figures worth a warning.
const FEW_RETURNS: usize = 30;

/// What a strategy asks to hold after a bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Long,
    Short,
    Flat,
}

impl Direction {
    /// The word of the Python `Signal.direction`.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "long" => Some(Self::Long),
            "short" => Some(Self::Short),
            "flat" => Some(Self::Flat),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct SimSettings {
    pub symbol: String,
    pub timeframe: Timeframe,
    pub currency: &'static str,
    pub initial_capital: f64,
    pub commission_bps: f64,
    pub slippage_bps: f64,
    pub quantity: f64,
    pub allow_short: bool,
    pub strategy_name: String,
}

/// The kind of market a symbol is read as, which decides how many days a year it trades.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Market {
    India,
    Crypto,
    Other,
}

impl Market {
    /// By the way the symbol is written, as the data sources write it.
    pub fn of(symbol: &str) -> Self {
        let symbol = symbol.trim().to_ascii_uppercase();
        if symbol.ends_with(".NS") || symbol.ends_with(".BO") {
            return Self::India;
        }
        let asset = |text: &str| text.len() >= 2 && text.bytes().all(|b| b.is_ascii_alphanumeric());
        let paired = |separator: char, quotes: &[&str]| {
            symbol
                .split_once(separator)
                .is_some_and(|(base, quote)| asset(base) && quotes.contains(&quote))
        };
        let joined = ["USDT", "USDC"]
            .iter()
            .any(|quote| symbol.strip_suffix(quote).is_some_and(asset));
        if paired(
            '-',
            &["USD", "USDT", "USDC", "INR", "EUR", "GBP", "BTC", "ETH"],
        ) || paired('/', &["USDT", "USDC", "BTC", "ETH"])
            || joined
        {
            return Self::Crypto;
        }
        Self::Other
    }

    fn calendar(self) -> Result<TradingCalendar, String> {
        let weekdays = [
            Weekday::Mon,
            Weekday::Tue,
            Weekday::Wed,
            Weekday::Thu,
            Weekday::Fri,
        ];
        let at = |h, m| NaiveTime::from_hms_opt(h, m, 0).unwrap_or_default();
        let calendar = match self {
            Self::India => TradingCalendar::new(
                INDIA_OFFSET as i32,
                &[(at(9, 15), at(15, 30))],
                &weekdays,
                250,
            ),
            Self::Crypto => Ok(TradingCalendar::always_open()),
            // Whole UTC days: no fixed hours are claimed for a market that is not known.
            Self::Other => TradingCalendar::new(0, &[(at(0, 0), at(0, 0))], &weekdays, 252),
        };
        calendar.map_err(|e| e.to_string())
    }

    fn utc_offset(self) -> TimeDelta {
        TimeDelta::seconds(if self == Self::India { INDIA_OFFSET } else { 0 })
    }

    /// When a trading day ends, from local midnight.
    fn day_ends(self) -> TimeDelta {
        match self {
            Self::India => TimeDelta::minutes(15 * 60 + 30),
            Self::Crypto | Self::Other => TimeDelta::days(1),
        }
    }

    fn description(self) -> &'static str {
        match self {
            Self::India => "an NSE or BSE symbol",
            Self::Crypto => "a crypto symbol, which trades every day",
            Self::Other => "a symbol read as a weekday market",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Assumption {
    pub id: &'static str,
    pub label: &'static str,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct OpenPosition {
    /// The side that opened it: `Buy` is long.
    pub side: OrderSide,
    pub quantity: f64,
    pub entry_time: DateTime<Utc>,
    pub entry_price: f64,
    pub mark_price: f64,
    /// At the mark, less the commission paid to open it.
    pub unrealized_pnl: f64,
}

/// What a reader of the figures has to be told.
#[derive(Debug, Clone, Serialize)]
pub struct Simulation {
    pub engine: &'static str,
    pub assumptions: Vec<Assumption>,
    pub warnings: Vec<String>,
    pub open_position: Option<OpenPosition>,
    /// How many returns the Sharpe ratio and annualised return are made from.
    pub return_periods: usize,
    pub periods_per_year: f64,
    /// Equal for equal bars, settings and orders.
    pub journal_hash: String,
}

/// The figures of a run. A figure that is not defined is absent, never zero.
#[derive(Debug, Clone, Serialize)]
pub struct SimMetrics {
    pub total_return: f64,
    pub total_return_pct: f64,
    pub annualized_return_pct: Option<f64>,
    pub sharpe_ratio: Option<f64>,
    pub max_drawdown: f64,
    pub max_drawdown_pct: f64,
    pub total_trades: u64,
    pub winning_trades: u64,
    pub losing_trades: u64,
    pub win_rate: f64,
    /// Infinite (serialised as null) when trades won and none lost.
    pub profit_factor: f64,
    pub avg_trade_pnl: f64,
    pub avg_win: f64,
    pub avg_loss: f64,
    pub max_consecutive_wins: u32,
    pub max_consecutive_losses: u32,
    pub final_equity: f64,
}

#[derive(Debug, Clone)]
pub struct SimBacktest {
    pub bars: usize,
    pub metrics: SimMetrics,
    /// One row for each fill that opened or added to a position (no exit) and one for each that
    /// closed some of it.
    pub trades: Vec<BacktestTrade>,
    pub equity_curve: Vec<EquityPoint>,
    pub simulation: Simulation,
}

/// Run a backtest. `on_bar` is the strategy: it is called with each bar when the simulator
/// delivers it, in order, once, and says what it now wants to hold (`None`: no change).
pub fn run<F>(settings: &SimSettings, bars: &[OHLCV], on_bar: F) -> Result<SimBacktest, String>
where
    F: FnMut(&OHLCV) -> Result<Option<Direction>, String>,
{
    let market = Market::of(&settings.symbol);
    let prepared = prepare(bars, &settings.timeframe, market)?;
    let config = configure(settings, market)?;
    let quantity: Qty = fixed(settings.quantity, "trade size")?;
    if !quantity.is_positive() {
        return Err("The trade size is too small to simulate".into());
    }
    let mut runner = Runner {
        bars: &prepared.bars,
        on_bar,
        quantity,
        allow_short: settings.allow_short,
        error: None,
    };
    let result = simulate(&config, &prepared.events, &mut runner);
    if let Some(error) = runner.error {
        return Err(error);
    }
    let result = result.map_err(|e| format!("The simulation failed: {e}"))?;
    if !result.breaks.is_empty() || !result.anomalies.is_empty() {
        return Err(format!(
            "The simulator's books did not agree, so no result is shown: {:?} {:?}",
            result.breaks, result.anomalies
        ));
    }
    Ok(report(settings, market, &prepared, &result))
}

// ── Bars ─────────────────────────────────────────────────────────────

struct Prepared {
    /// In time order, one for each time: what the strategy is given.
    bars: Vec<OHLCV>,
    events: Vec<Event>,
    repeated: usize,
    widened: usize,
}

fn length(timeframe: &Timeframe) -> TimeDelta {
    match timeframe {
        Timeframe::S1 => TimeDelta::seconds(1),
        Timeframe::S5 => TimeDelta::seconds(5),
        Timeframe::S15 => TimeDelta::seconds(15),
        Timeframe::M1 => TimeDelta::minutes(1),
        Timeframe::M3 => TimeDelta::minutes(3),
        Timeframe::M5 => TimeDelta::minutes(5),
        Timeframe::M15 => TimeDelta::minutes(15),
        Timeframe::M30 => TimeDelta::minutes(30),
        Timeframe::H1 => TimeDelta::hours(1),
        Timeframe::H4 => TimeDelta::hours(4),
        Timeframe::D1 => TimeDelta::days(1),
        Timeframe::W1 => TimeDelta::weeks(1),
    }
}

fn label(timeframe: &Timeframe) -> &'static str {
    match timeframe {
        Timeframe::S1 => "1s",
        Timeframe::S5 => "5s",
        Timeframe::S15 => "15s",
        Timeframe::M1 => "1m",
        Timeframe::M3 => "3m",
        Timeframe::M5 => "5m",
        Timeframe::M15 => "15m",
        Timeframe::M30 => "30m",
        Timeframe::H1 => "1h",
        Timeframe::H4 => "4h",
        Timeframe::D1 => "1d",
        Timeframe::W1 => "1w",
    }
}

/// When a bar that opened at `open` is complete. A daily bar ends with its trading day and a weekly
/// one with its last trading day, so that each counts towards the period it describes.
fn closes_at(open: DateTime<Utc>, timeframe: &Timeframe, market: Market) -> DateTime<Utc> {
    let session_end = |date: NaiveDate| {
        date.and_time(NaiveTime::MIN).and_utc() + market.day_ends() - market.utc_offset()
    };
    let local = (open + market.utc_offset()).date_naive();
    let end = match timeframe {
        Timeframe::D1 => session_end(local),
        Timeframe::W1 => {
            let last = if market == Market::Crypto { 6 } else { 4 };
            let monday = local - TimeDelta::days(local.weekday().num_days_from_monday().into());
            session_end(monday + TimeDelta::days(last))
        }
        _ => return open + length(timeframe),
    };
    if end > open {
        end
    } else {
        open + length(timeframe)
    }
}

/// A float as the simulator's exact decimal.
fn fixed<T: std::str::FromStr>(value: f64, what: &str) -> Result<T, String> {
    format!("{value:.12}")
        .parse()
        .map_err(|_| format!("The {what} {value} is out of range for a simulation"))
}

fn prepare(bars: &[OHLCV], timeframe: &Timeframe, market: Market) -> Result<Prepared, String> {
    let mut sorted = bars.to_vec();
    // Stable: of two rows for one time, the later in the data stays last.
    sorted.sort_by_key(|bar| bar.time);
    let mut unique: Vec<OHLCV> = Vec::with_capacity(sorted.len());
    for bar in sorted {
        match unique.last_mut() {
            Some(last) if last.time == bar.time => *last = bar,
            _ => unique.push(bar),
        }
    }
    let repeated = bars.len() - unique.len();
    if unique.len() < 2 {
        return Err("Backtest requires at least two historical bars".into());
    }

    let mut widened = 0;
    let mut events = Vec::with_capacity(unique.len());
    for (i, bar) in unique.iter().enumerate() {
        let prices = [bar.open, bar.high, bar.low, bar.close];
        if prices
            .iter()
            .any(|price| !price.is_finite() || *price <= 0.0)
        {
            return Err(format!(
                "The bar at {} has a price that is not a positive number, so it cannot be simulated",
                bar.time.to_rfc3339()
            ));
        }
        let high = bar.high.max(bar.open).max(bar.close);
        let low = bar.low.min(bar.open).min(bar.close);
        widened += usize::from(high != bar.high || low != bar.low);
        // Never past the next bar's open: bars do not overlap.
        let mut close_time = closes_at(bar.time, timeframe, market);
        if let Some(next) = unique.get(i + 1) {
            close_time = close_time.min(next.time);
        }
        let price = |value: f64| fixed::<Px>(value, "price");
        events.push(Event::bar(
            0,
            Bar {
                open_time: bar.time,
                close_time,
                open: price(bar.open)?,
                high: price(high)?,
                low: price(low)?,
                close: price(bar.close)?,
                volume: Qty::from_int(i64::try_from(bar.volume).unwrap_or(i64::MAX)),
            },
        ));
    }
    Ok(Prepared {
        bars: unique,
        events,
        repeated,
        widened,
    })
}

// ── The run ──────────────────────────────────────────────────────────

/// The symbol as an instrument key allows it written. The run has one instrument, so this only
/// names it in the run's own record.
fn code(symbol: &str) -> String {
    let code: String = symbol
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "&-_.".contains(c) {
                c
            } else {
                '_'
            }
        })
        .take(48)
        .collect();
    if code.is_empty() {
        "INSTRUMENT".into()
    } else {
        code
    }
}

fn configure(settings: &SimSettings, market: Market) -> Result<SimConfig, String> {
    let failed = |e: &dyn std::fmt::Display| format!("The simulation could not be set up: {e}");
    let venue = Venue::new("BACKTEST").map_err(|e| failed(&e))?;
    let key = InstrumentKey::equity(venue, &code(&settings.symbol)).map_err(|e| failed(&e))?;
    let mut spec = InstrumentSpec::equity(key, settings.currency, COMMISSION);
    spec.shortable = settings.allow_short;
    let slippage = if settings.slippage_bps > 0.0 {
        Slippage::Rate(fixed(settings.slippage_bps / 10_000.0, "slippage")?)
    } else {
        Slippage::None
    };
    spec.fill = FillModel::NextBar(NextBar {
        slippage,
        ..NextBar::default()
    });

    let mut charges = Vec::new();
    if settings.commission_bps > 0.0 {
        charges.push(FeeCharge {
            name: "commission".into(),
            side: None,
            liquidity: None,
            basis: Basis::Turnover {
                rate: fixed(settings.commission_bps / 10_000.0, "commission")?,
            },
            cap: None,
        });
    }
    let mut fees = FeeBook::new();
    fees.add(FeeSchedule {
        id: COMMISSION.into(),
        version: 1,
        effective_from: NaiveDate::MIN,
        source: "the commission entered for this backtest".into(),
        // It is exactly what the caller asked to be charged, and claims to be nobody's tariff.
        verified: true,
        currency: settings.currency.into(),
        charges,
    })
    .map_err(|e| failed(&e))?;

    let interval = match settings.timeframe {
        Timeframe::W1 => BarInterval::Weeks(1),
        // Intraday bars too: one return a day, so that hours, half days and daylight saving
        // cannot distort the year.
        _ => BarInterval::Days(1),
    };
    let mut config = SimConfig::new(
        vec![spec],
        settings.currency,
        fixed::<Notional>(settings.initial_capital, "initial capital")?,
        market.calendar()?,
        interval,
    );
    config.fees = fees;
    let mut name = format!("{} on {}", settings.strategy_name, settings.symbol);
    while name.len() > 256 {
        name.pop();
    }
    config.strategy_name = name;
    Ok(config)
}

/// The strategy as the simulator sees it.
struct Runner<'a, F> {
    bars: &'a [OHLCV],
    on_bar: F,
    quantity: Qty,
    allow_short: bool,
    /// The first thing that went wrong. Nothing more is asked or sent after it.
    error: Option<String>,
}

impl<F> Runner<'_, F> {
    /// Send market orders that take the position to what `direction` asks for.
    fn aim(&self, ctx: &mut Context<'_>, direction: Direction) -> Result<(), String> {
        let out_of_range = || "A position is out of range".to_string();
        let target =
            match direction {
                Direction::Long => self.quantity,
                Direction::Flat => Qty::ZERO,
                Direction::Short if self.allow_short => {
                    self.quantity.checked_neg().ok_or_else(out_of_range)?
                }
                Direction::Short => return Err(
                    "The strategy asked for a short position, and short selling is not allowed \
                     for this backtest"
                        .into(),
                ),
            };
        // What is held, counting what is on its way.
        let mut held = ctx.position(0);
        for order in ctx.working(0) {
            held = match order.side {
                Side::Buy => held.checked_add(order.remaining),
                Side::Sell => held.checked_sub(order.remaining),
            }
            .ok_or_else(out_of_range)?;
        }
        if held == target {
            return Ok(());
        }
        // Closing goes first and on its own: reducing a position is never refused, whatever
        // becomes of the order that opens the other side.
        if !held.is_zero() && (target.is_zero() || held.is_positive() != target.is_positive()) {
            send(ctx, held.checked_neg().ok_or_else(out_of_range)?)?;
            held = Qty::ZERO;
        }
        let change = target.checked_sub(held).ok_or_else(out_of_range)?;
        if !change.is_zero() {
            send(ctx, change)?;
        }
        Ok(())
    }
}

/// A market order that changes the position by `change`.
fn send(ctx: &mut Context<'_>, change: Qty) -> Result<(), String> {
    let side = if change.is_positive() {
        Side::Buy
    } else {
        Side::Sell
    };
    let size = change.checked_abs().ok_or("A position is out of range")?;
    match ctx.submit(0, side, size, OrderKind::Market) {
        // A refusal is part of the run, and is reported with it.
        Ok(_) | Err(SubmitError::Refused(_)) | Err(SubmitError::Venue(_)) => Ok(()),
        Err(error) => Err(format!("An order could not be simulated: {error}")),
    }
}

impl<F> Strategy for Runner<'_, F>
where
    F: FnMut(&OHLCV) -> Result<Option<Direction>, String>,
{
    fn on_data(&mut self, ctx: &mut Context<'_>, _event: &Event) {
        if self.error.is_some() {
            return;
        }
        // The bar just delivered is the last of those delivered so far.
        let Some(bar) = ctx
            .bars(0)
            .len()
            .checked_sub(1)
            .and_then(|i| self.bars.get(i))
        else {
            return;
        };
        let done = (self.on_bar)(bar).and_then(|wanted| match wanted {
            Some(direction) => self.aim(ctx, direction),
            None => Ok(()),
        });
        self.error = done.err();
    }
}

// ── The report ───────────────────────────────────────────────────────

fn float(raw: i128) -> f64 {
    raw as f64 / SCALE as f64
}

/// The position and its trades, followed fill by fill.
#[derive(Default)]
struct TradeBook {
    held: Qty,
    average: f64,
    /// Commission paid to open what is still held.
    entry_fee: f64,
    entered: DateTime<Utc>,
    trades: Vec<BacktestTrade>,
}

impl TradeBook {
    fn apply(&mut self, symbol: &str, fill: &Fill) {
        let side = match fill.side {
            Side::Buy => OrderSide::Buy,
            Side::Sell => OrderSide::Sell,
        };
        let (price, fee) = (float(fill.price.raw()), float(fill.fee.raw()));
        let sign: i128 = if fill.side == Side::Buy { 1 } else { -1 };
        let mut size = fill.quantity.raw();
        let mut fee_left = fee;
        let held = self.held.raw();
        if held != 0 && held.signum() != sign {
            let closing = size.min(held.abs());
            let exit_fee = fee * (closing as f64 / size as f64);
            let entry_part = self.entry_fee * (closing as f64 / held.abs() as f64);
            let pnl = (price - self.average) * float(closing) * held.signum() as f64
                - exit_fee
                - entry_part;
            self.trades.push(BacktestTrade {
                symbol: Symbol(symbol.to_string()),
                side: side.clone(),
                entry_time: self.entered,
                entry_price: self.average,
                exit_time: Some(fill.time),
                exit_price: Some(price),
                quantity: float(closing),
                pnl,
                commission: exit_fee,
            });
            self.entry_fee -= entry_part;
            self.held = Qty::from_raw(held + sign * closing);
            size -= closing;
            fee_left -= exit_fee;
        }
        if size == 0 {
            return;
        }
        let held = self.held.raw();
        if held == 0 {
            self.entered = fill.time;
            self.entry_fee = 0.0;
            self.average = price;
        } else {
            self.average =
                (self.average * float(held.abs()) + price * float(size)) / float(held.abs() + size);
        }
        self.entry_fee += fee_left;
        self.held = Qty::from_raw(held + sign * size);
        self.trades.push(BacktestTrade {
            symbol: Symbol(symbol.to_string()),
            side,
            entry_time: fill.time,
            entry_price: price,
            exit_time: None,
            exit_price: None,
            quantity: float(size),
            pnl: 0.0,
            commission: fee_left,
        });
    }

    fn open(&self, mark: f64) -> Option<OpenPosition> {
        let held = self.held.raw();
        (held != 0).then(|| OpenPosition {
            side: if held > 0 {
                OrderSide::Buy
            } else {
                OrderSide::Sell
            },
            quantity: float(held.abs()),
            entry_time: self.entered,
            entry_price: self.average,
            mark_price: mark,
            unrealized_pnl: (mark - self.average) * float(held) - self.entry_fee,
        })
    }
}

fn metrics(settings: &SimSettings, result: &SimResult, trades: &[BacktestTrade]) -> SimMetrics {
    let initial = settings.initial_capital;
    let final_equity = float(result.final_equity.raw());
    let closed: Vec<&BacktestTrade> = trades.iter().filter(|t| t.exit_time.is_some()).collect();
    let (mut wins, mut losses) = (0u64, 0u64);
    let (mut won, mut lost) = (0.0, 0.0);
    let (mut run_won, mut run_lost, mut most_won, mut most_lost) = (0u32, 0u32, 0u32, 0u32);
    for trade in &closed {
        if trade.pnl > 0.0 {
            wins += 1;
            won += trade.pnl;
            (run_won, run_lost) = (run_won + 1, 0);
            most_won = most_won.max(run_won);
        } else {
            losses += 1;
            lost += trade.pnl.abs();
            (run_won, run_lost) = (0, run_lost + 1);
            most_lost = most_lost.max(run_lost);
        }
    }
    let total = closed.len() as u64;
    let per = |sum: f64, count: u64| if count > 0 { sum / count as f64 } else { 0.0 };
    SimMetrics {
        total_return: final_equity - initial,
        total_return_pct: (final_equity - initial) / initial * 100.0,
        annualized_return_pct: result.metrics.annualised_return.map(|r| r * 100.0),
        sharpe_ratio: result.metrics.sharpe,
        max_drawdown: float(result.max_drawdown.raw()),
        max_drawdown_pct: result.metrics.max_drawdown * 100.0,
        total_trades: total,
        winning_trades: wins,
        losing_trades: losses,
        win_rate: per(wins as f64 * 100.0, total),
        profit_factor: if lost > 0.0 {
            won / lost
        } else if won > 0.0 {
            f64::INFINITY
        } else {
            0.0
        },
        avg_trade_pnl: per(closed.iter().map(|t| t.pnl).sum(), total),
        avg_win: per(won, wins),
        avg_loss: per(lost, losses),
        max_consecutive_wins: most_won,
        max_consecutive_losses: most_lost,
        final_equity,
    }
}

fn equity_curve(initial: f64, result: &SimResult) -> Vec<EquityPoint> {
    let mut peak = initial;
    result
        .equity
        .iter()
        .map(|point| {
            let equity = float(point.equity.raw());
            peak = peak.max(equity);
            EquityPoint {
                time: point.time,
                equity,
                drawdown: float(point.drawdown.raw()) / peak,
            }
        })
        .collect()
}

/// The middle gap between neighbouring bars.
fn usual_gap(bars: &[OHLCV]) -> TimeDelta {
    let mut gaps: Vec<TimeDelta> = bars.windows(2).map(|w| w[1].time - w[0].time).collect();
    gaps.sort();
    gaps.get(gaps.len() / 2).copied().unwrap_or_default()
}

fn warnings(
    settings: &SimSettings,
    prepared: &Prepared,
    result: &SimResult,
    open: Option<&OpenPosition>,
) -> Vec<String> {
    let mut out = Vec::new();
    if prepared.repeated > 0 {
        out.push(format!(
            "{} bar(s) had the same time as another; the later row of each was used.",
            prepared.repeated
        ));
    }
    if prepared.widened > 0 {
        out.push(format!(
            "{} bar(s) had an open or close outside their high or low, which was widened to take \
             it in. Market orders fill at the open and are not affected.",
            prepared.widened
        ));
    }
    let timeframe = label(&settings.timeframe);
    if length(&settings.timeframe) < TimeDelta::days(1)
        && prepared.bars.len() > 2
        && usual_gap(&prepared.bars) >= TimeDelta::hours(20)
    {
        out.push(format!(
            "The bars loaded are about a day or more apart, not {timeframe} bars: the source may \
             have no {timeframe} history. Read this as a backtest of the bars it was given."
        ));
    }
    let returns = result.returns.len();
    if returns < FEW_RETURNS {
        let period = if settings.timeframe == Timeframe::W1 {
            "weekly"
        } else {
            "daily"
        };
        out.push(format!(
            "There are only {returns} {period} returns: the Sharpe ratio and annualised return of \
             so short a run mean little."
        ));
    }
    if result.orders.values().any(|state| !state.is_terminal()) {
        out.push("A signal on the last bar had no next bar to fill on, so it did nothing.".into());
    }
    if let Some(first) = result.refusals.first() {
        out.push(format!(
            "{} order(s) were refused and nothing was traded for them. The first, on {}: {}.",
            result.refusals.len(),
            first.time.date_naive(),
            first.reason
        ));
    }
    if result.liquidations > 0 {
        out.push(format!(
            "The simulated venue closed the short position {} time(s) because equity fell below \
             the margin needed to hold it.",
            result.liquidations
        ));
    }
    let mut cash = settings.initial_capital;
    let mut lowest = cash;
    for fill in &result.fills {
        let value = float(fill.price.raw()) * float(fill.quantity.raw());
        cash += match fill.side {
            Side::Buy => -value,
            Side::Sell => value,
        } - float(fill.fee.raw());
        lowest = lowest.min(cash);
    }
    if lowest < -1e-6 {
        out.push(format!(
            "Cash went below zero (lowest {lowest:.2}): an order is checked against the signal \
             bar's close and filled at the next open with costs, which this account could not \
             cover in full."
        ));
    }
    if let Some(open) = open {
        let side = if open.side == OrderSide::Buy {
            "long"
        } else {
            "short"
        };
        out.push(format!(
            "The run ends holding a {side} position of {}: it is valued at the last close and not \
             closed, so no exit cost is charged and it counts as no trade.",
            open.quantity
        ));
    }
    for warning in &result.warnings {
        let mut letters = warning.chars();
        let sentence: String = letters
            .next()
            .map(|first| first.to_uppercase().chain(letters).collect())
            .unwrap_or_default();
        out.push(format!("{sentence}."));
    }
    out
}

fn assumptions(settings: &SimSettings, market: Market, result: &SimResult) -> Vec<Assumption> {
    let one = |id, label, text: String| Assumption { id, label, text };
    let mut fees = if settings.commission_bps > 0.0 {
        format!(
            "A flat commission of {} basis points of each fill's value, on both sides, as entered.",
            settings.commission_bps
        )
    } else {
        "No commission.".to_string()
    };
    fees.push_str(" Taxes, exchange, regulatory and depository charges are not modelled.");
    if market == Market::India {
        fees.push_str(" Include Indian statutory charges in the commission if they matter.");
    }
    let slippage = if settings.slippage_bps > 0.0 {
        format!(
            "{} basis points against every fill: buys fill above the next open, sells below it.",
            settings.slippage_bps
        )
    } else {
        "None: fills are at the next open exactly.".to_string()
    };
    let short = if settings.allow_short {
        "Allowed: a short signal holds minus the trade size. A short sets aside its full value and \
         the venue closes it if equity falls below half of it. Borrowing cost and availability are \
         not modelled, and whether the market allows the short is not checked."
    } else {
        "Not allowed: the strategy trades long or flat."
    };
    let (returns, per_year) = (result.returns.len(), result.metrics.periods_per_year);
    let (period, year) = if settings.timeframe == Timeframe::W1 {
        ("weekly", format!("{per_year:.2} weeks a year"))
    } else {
        ("daily", format!("{per_year} trading days a year"))
    };
    vec![
        one(
            "simulation",
            "Simulation",
            "Run on the apex-sim engine over historical bars: no order was sent anywhere. It is not \
             a record or a forecast of trading."
                .into(),
        ),
        one(
            "fill",
            "Fills",
            "Market orders. A signal given when a bar closes fills at the open of the next bar, \
             never at the close it was decided on. An order fills whole whatever the bar's volume: \
             market impact, latency and partial fills are not modelled."
                .into(),
        ),
        one("fees", "Fees", fees),
        one("slippage", "Slippage", slippage),
        one(
            "size",
            "Position size",
            format!(
                "One fixed size of {}: long holds it, flat holds nothing, and a repeated signal \
                 adds nothing. An order the account cannot cover at the signal bar's close is \
                 refused.",
                settings.quantity
            ),
        ),
        one("short_selling", "Short selling", short.into()),
        one(
            "annualisation",
            "Annualisation",
            format!(
                "Sharpe ratio from {returns} {period} returns, annualised over {year} ({}), with a \
                 risk-free rate of zero. Annualised return compounds the total return to a year.",
                market.description()
            ),
        ),
    ]
}

fn report(
    settings: &SimSettings,
    market: Market,
    prepared: &Prepared,
    result: &SimResult,
) -> SimBacktest {
    let mut book = TradeBook::default();
    for fill in &result.fills {
        book.apply(&settings.symbol, fill);
    }
    let mark = prepared.bars.last().map_or(0.0, |bar| bar.close);
    let open_position = book.open(mark);
    SimBacktest {
        bars: prepared.bars.len(),
        metrics: metrics(settings, result, &book.trades),
        equity_curve: equity_curve(settings.initial_capital, result),
        simulation: Simulation {
            engine: "apex-sim",
            assumptions: assumptions(settings, market, result),
            warnings: warnings(settings, prepared, result, open_position.as_ref()),
            open_position,
            return_periods: result.returns.len(),
            periods_per_year: result.metrics.periods_per_year,
            journal_hash: result.journal_hash.to_string(),
        },
        trades: book.trades,
    }
}

#[cfg(test)]
mod tests;
