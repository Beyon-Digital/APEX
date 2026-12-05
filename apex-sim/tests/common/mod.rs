//! Instruments, bars and strategies for the tests. All data is made up here.
#![allow(dead_code)]

use apex_model::{ClientOrderId, Notional, Px, Qty};
use apex_refdata::{InstrumentKey, Venue};
use apex_sim::{
    simulate, BarInterval, Context, Data, Event, FeeBook, FeeSchedule, InstrumentSpec, OrderKind,
    OrderUpdate, Side, SimConfig, SimResult, Strategy, SubmitError, Time, TradingCalendar,
};
use chrono::{NaiveDate, TimeDelta, TimeZone, Utc};

pub fn px(text: &str) -> Px {
    text.parse().unwrap()
}

pub fn qty(text: &str) -> Qty {
    text.parse().unwrap()
}

pub fn money(text: &str) -> Notional {
    text.parse().unwrap()
}

pub fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// Monday 7 December 2026, 10:00 UTC, plus `seconds`.
pub fn t(seconds: i64) -> Time {
    Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap() + TimeDelta::seconds(seconds)
}

pub fn stock(symbol: &str) -> InstrumentSpec {
    let key = InstrumentKey::equity(Venue::new("XNSE").unwrap(), symbol).unwrap();
    InstrumentSpec::equity(key, "INR", "free")
}

pub fn future(
    underlying: &str,
    multiplier: &str,
    initial: &str,
    maintenance: &str,
) -> InstrumentSpec {
    let venue = Venue::new("XNSE").unwrap();
    let key = InstrumentKey::future(venue, underlying, date(2026, 12, 31)).unwrap();
    InstrumentSpec::future(
        key,
        "INR",
        "free",
        qty(multiplier),
        px(initial),
        px(maintenance),
    )
}

pub fn perpetual(multiplier: &str) -> InstrumentSpec {
    let key = InstrumentKey::perpetual(Venue::new("SIMEX").unwrap(), "BTC", "INR").unwrap();
    InstrumentSpec::perpetual(key, "INR", "free", qty(multiplier), px("0.1"), px("0.05"))
}

pub fn fees() -> FeeBook {
    let mut book = FeeBook::india_unverified();
    book.add(FeeSchedule::free("free", "INR", date(2000, 1, 1)))
        .unwrap();
    book
}

/// Cash of `initial`, no limits, no latency, daily returns on a calendar that is always open.
pub fn config(instruments: Vec<InstrumentSpec>, initial: &str) -> SimConfig {
    let mut config = SimConfig::new(
        instruments,
        "INR",
        money(initial),
        TradingCalendar::always_open(),
        BarInterval::Days(1),
    );
    config.fees = fees();
    config
}

/// Bar `i` of one minute, starting `i` minutes after `t(0)`: open, high, low, close.
pub fn bar(instrument: usize, i: i64, ohlc: [&str; 4]) -> Event {
    bar_at(instrument, t(60 * i), t(60 * (i + 1)), ohlc, "1000")
}

pub fn bar_at(instrument: usize, open: Time, close: Time, ohlc: [&str; 4], volume: &str) -> Event {
    let [o, h, l, c] = ohlc.map(px);
    Event::bar(
        instrument,
        apex_sim::Bar {
            open_time: open,
            close_time: close,
            open: o,
            high: h,
            low: l,
            close: c,
            volume: qty(volume),
        },
    )
}

/// A bar that does not move.
pub fn flat(instrument: usize, i: i64, price: &str) -> Event {
    bar(instrument, i, [price; 4])
}

type Act = Box<dyn FnMut(&mut Context<'_>)>;
type Hear = Box<dyn FnMut(&mut Context<'_>, &OrderUpdate)>;

/// A strategy that does what it is told at the n-th delivery of data (from 0), and remembers what
/// it was told.
#[derive(Default)]
pub struct Script {
    pub seen: usize,
    steps: Vec<(usize, Act)>,
    pub updates: Vec<(Time, OrderUpdate)>,
    on_update: Option<Hear>,
}

impl Script {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn at(mut self, n: usize, act: impl FnMut(&mut Context<'_>) + 'static) -> Self {
        self.steps.push((n, Box::new(act)));
        self
    }

    pub fn on_update(mut self, act: impl FnMut(&mut Context<'_>, &OrderUpdate) + 'static) -> Self {
        self.on_update = Some(Box::new(act));
        self
    }

    /// Send one order at the n-th delivery.
    pub fn order(
        self,
        n: usize,
        instrument: usize,
        side: Side,
        quantity: &str,
        kind: OrderKind,
    ) -> Self {
        let quantity = qty(quantity);
        self.at(n, move |ctx| {
            ctx.submit(instrument, side, quantity, kind).unwrap();
        })
    }

    pub fn buy(self, n: usize, quantity: &str) -> Self {
        self.order(n, 0, Side::Buy, quantity, OrderKind::Market)
    }

    pub fn sell(self, n: usize, quantity: &str) -> Self {
        self.order(n, 0, Side::Sell, quantity, OrderKind::Market)
    }
}

impl Strategy for Script {
    fn on_data(&mut self, ctx: &mut Context<'_>, _event: &Event) {
        let n = self.seen;
        self.seen += 1;
        for (at, act) in &mut self.steps {
            if *at == n {
                act(ctx);
            }
        }
    }

    fn on_order(&mut self, ctx: &mut Context<'_>, update: &OrderUpdate) {
        self.updates.push((ctx.now(), update.clone()));
        if let Some(act) = self.on_update.as_mut() {
            act(ctx, update);
        }
    }
}

/// Run and insist that the order manager's book agrees with the venue's.
pub fn run(config: &SimConfig, data: &[Event], strategy: &mut dyn Strategy) -> SimResult {
    let result = simulate(config, data, strategy).unwrap();
    assert_eq!(
        result.breaks,
        [],
        "the order manager and the venue disagree"
    );
    assert_eq!(result.anomalies, []);
    result
}

/// What each fill traded: seconds after `t(0)`, quantity (negative for a sale) and price.
pub fn trades(result: &SimResult) -> Vec<(i64, Qty, Px)> {
    result
        .fills
        .iter()
        .map(|fill| {
            let quantity = match fill.side {
                Side::Buy => fill.quantity,
                Side::Sell => fill.quantity.checked_neg().unwrap(),
            };
            ((fill.time - t(0)).num_seconds(), quantity, fill.price)
        })
        .collect()
}

pub fn trade(seconds: i64, quantity: &str, price: &str) -> (i64, Qty, Px) {
    (seconds, qty(quantity), px(price))
}

pub type Submitted = Result<ClientOrderId, SubmitError>;

pub fn is_bar(data: &Data) -> bool {
    matches!(data, Data::Bar(_))
}
