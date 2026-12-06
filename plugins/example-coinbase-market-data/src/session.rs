//! What the plugin remembers between calls, and what it asks the exchange.
//!
//! The exchange's endpoints used, all keyless `GET`s: `/products/<id>/ticker` for the quote,
//! `/products/<id>/stats` for the open of the last 24 hours, `/products/<id>/candles` for bars.

use chrono::{DateTime, SecondsFormat};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const DEFAULT_BASE_URL: &str = "https://api.exchange.coinbase.com";
/// Timeframes and their length in seconds, which is what the exchange calls granularity.
pub const TIMEFRAMES: [(&str, i64); 5] = [
    ("1m", 60),
    ("5m", 300),
    ("15m", 900),
    ("1h", 3600),
    ("1d", 86_400),
];
/// The most candles the exchange answers at once.
const MOST_CANDLES: i64 = 300;
/// How long the day's open is believed before it is asked for again.
const STATS_MS: u64 = 60_000;
const MAX_PLACES: usize = 12;

/// How the session reaches the exchange and the clock. In the plugin these are host imports.
pub trait Exchange {
    /// The status and body of `GET url`.
    fn get(&mut self, url: &str) -> Result<(u16, Vec<u8>), Failure>;
    fn now_ms(&mut self) -> u64;
}

/// value = mantissa / 10^scale.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Decimal {
    pub mantissa: i64,
    pub scale: u8,
}

impl Decimal {
    pub const fn new(mantissa: i64, scale: u8) -> Self {
        Self { mantissa, scale }
    }

    /// A plain decimal number with at most 12 places.
    pub fn parse(text: &str) -> Option<Self> {
        let (negative, unsigned) = match text.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let (whole, fraction) = match unsigned.split_once('.') {
            Some((_, "")) => return None,
            Some(parts) => parts,
            None => (unsigned, ""),
        };
        let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
        if whole.is_empty() || fraction.len() > MAX_PLACES || !digits(whole) || !digits(fraction) {
            return None;
        }
        let magnitude = whole
            .bytes()
            .chain(fraction.bytes())
            .try_fold(0i64, |total, digit| {
                total.checked_mul(10)?.checked_add(i64::from(digit - b'0'))
            })?;
        let mantissa = if negative { -magnitude } else { magnitude };
        Some(Self::new(mantissa, fraction.len() as u8))
    }

    /// A JSON number, to as many places as it can carry.
    pub fn from_number(value: f64) -> Option<Self> {
        if !value.is_finite() {
            return None;
        }
        [10, 8, 4, 0].into_iter().find_map(|places| {
            let text = format!("{value:.places$}");
            let text = match text.contains('.') {
                true => text.trim_end_matches('0').trim_end_matches('.'),
                false => &text,
            };
            Self::parse(text)
        })
    }

    fn as_f64(self) -> f64 {
        self.mantissa as f64 / 10f64.powi(i32::from(self.scale))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    BestBid,
    BestAsk,
    LastPrice,
    DayVolume,
    DayOpen,
    ChangePct,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Event {
    pub instrument: u32,
    pub kind: Kind,
    pub price: Option<Decimal>,
    pub quantity: Option<Decimal>,
    pub exchange_ts_ns: Option<u64>,
    pub sequence: u64,
    pub more_follows: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub time_ms: i64,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Option<Decimal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    Config(String),
    UnknownSymbol(String),
    Unsupported(String),
    Upstream(String),
    InvalidData(String),
}

#[derive(Debug)]
struct Subscription {
    product: String,
    sequence: u64,
    /// The open of the last 24 hours, and when it was asked for.
    open: Option<(u64, Option<Decimal>)>,
}

#[derive(Debug)]
pub struct Session {
    base_url: String,
    subscriptions: BTreeMap<u32, Subscription>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            subscriptions: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
struct Ticker {
    price: String,
    bid: Option<String>,
    ask: Option<String>,
    volume: Option<String>,
    time: Option<String>,
}

#[derive(Deserialize)]
struct Stats {
    open: String,
}

/// time in seconds, low, high, open, close, volume.
type Candle = (i64, f64, f64, f64, f64, f64);

fn decimal(text: &str) -> Result<Decimal, Failure> {
    Decimal::parse(text).ok_or_else(|| Failure::InvalidData("not a decimal number".into()))
}

fn number(value: f64) -> Result<Decimal, Failure> {
    Decimal::from_number(value).ok_or_else(|| Failure::InvalidData("a number out of range".into()))
}

/// A product id such as `BTC-USD`. Nothing else is ever put into a path.
fn is_product(symbol: &str) -> bool {
    let currency = |part: &str| {
        (2..=10).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
    };
    symbol
        .split_once('-')
        .is_some_and(|(base, quote)| currency(base) && currency(quote))
}

fn fetch<T: DeserializeOwned>(exchange: &mut impl Exchange, url: &str) -> Result<T, Failure> {
    match exchange.get(url)? {
        (200, body) => serde_json::from_slice(&body)
            .map_err(|e| Failure::InvalidData(format!("unreadable answer: {e}"))),
        (404, _) => Err(Failure::UnknownSymbol(
            "the exchange does not know it".into(),
        )),
        (429, _) => Err(Failure::Upstream("the exchange asks to slow down".into())),
        (status, _) => Err(Failure::Upstream(format!("the exchange answered {status}"))),
    }
}

/// An instant for a query string, with its colons encoded.
fn instant(seconds: i64) -> Result<String, Failure> {
    DateTime::from_timestamp(seconds, 0)
        .map(|at| {
            at.to_rfc3339_opts(SecondsFormat::Secs, true)
                .replace(':', "%3A")
        })
        .ok_or_else(|| Failure::InvalidData("a time out of range".into()))
}

fn nanoseconds(text: &str) -> Option<u64> {
    let at = DateTime::parse_from_rfc3339(text).ok()?;
    u64::try_from(at.timestamp_nanos_opt()?).ok()
}

impl Session {
    pub fn configure(&mut self, settings: &[(String, String)]) -> Result<(), Failure> {
        for (key, value) in settings {
            match key.as_str() {
                "base_url" => self.base_url = value.trim_end_matches('/').to_owned(),
                other => return Err(Failure::Config(format!("unknown setting {other}"))),
            }
        }
        Ok(())
    }

    /// Subscribes all of them, or none if the exchange does not know one.
    pub fn subscribe(
        &mut self,
        exchange: &mut impl Exchange,
        subscriptions: &[(u32, String)],
    ) -> Result<(), Failure> {
        let mut added = Vec::new();
        for (instrument, symbol) in subscriptions {
            if !is_product(symbol) {
                return Err(Failure::UnknownSymbol(
                    "a product looks like BTC-USD".into(),
                ));
            }
            let _: Ticker = fetch(
                exchange,
                &format!("{}/products/{symbol}/ticker", self.base_url),
            )?;
            added.push((
                *instrument,
                Subscription {
                    product: symbol.clone(),
                    sequence: 0,
                    open: None,
                },
            ));
        }
        self.subscriptions.extend(added);
        Ok(())
    }

    pub fn unsubscribe(&mut self, instruments: &[u32]) {
        for instrument in instruments {
            self.subscriptions.remove(instrument);
        }
    }

    /// The current quote of each instrument.
    pub fn snapshot(
        &mut self,
        exchange: &mut impl Exchange,
        instruments: &[u32],
    ) -> Result<Vec<Event>, Failure> {
        let mut out = Vec::new();
        for instrument in instruments {
            let subscription = self
                .subscriptions
                .get_mut(instrument)
                .ok_or_else(|| Failure::UnknownSymbol(format!("{instrument} is not subscribed")))?;
            let base = format!("{}/products/{}", self.base_url, subscription.product);
            let ticker: Ticker = fetch(exchange, &format!("{base}/ticker"))?;
            let last = decimal(&ticker.price)?;
            let optional = |text: &Option<String>| text.as_deref().map(decimal).transpose();
            let (bid, ask, volume) = (
                optional(&ticker.bid)?,
                optional(&ticker.ask)?,
                optional(&ticker.volume)?,
            );
            let now = exchange.now_ms();
            let stale = subscription
                .open
                .is_none_or(|(asked, _)| now.saturating_sub(asked) >= STATS_MS);
            if stale {
                // The quote stands without it.
                let open = fetch::<Stats>(exchange, &format!("{base}/stats"))
                    .and_then(|stats| decimal(&stats.open))
                    .ok();
                subscription.open = Some((now, open));
            }
            let open = subscription.open.and_then(|(_, open)| open);
            let change = open
                .map(Decimal::as_f64)
                .filter(|open| *open > 0.0)
                .and_then(|open| {
                    let percent = (last.as_f64() - open) / open * 100.0;
                    Decimal::parse(&format!("{percent:.4}"))
                });

            subscription.sequence += 1;
            let sequence = subscription.sequence;
            let exchange_ts_ns = ticker.time.as_deref().and_then(nanoseconds);
            let event = |kind, price, quantity| Event {
                instrument: *instrument,
                kind,
                price,
                quantity,
                exchange_ts_ns,
                sequence,
                more_follows: true,
            };
            out.push(event(Kind::BestBid, bid, None));
            out.push(event(Kind::BestAsk, ask, None));
            out.push(event(Kind::LastPrice, Some(last), None));
            if volume.is_some() {
                out.push(event(Kind::DayVolume, None, volume));
            }
            if open.is_some() {
                out.push(event(Kind::DayOpen, open, None));
            }
            if change.is_some() {
                out.push(event(Kind::ChangePct, change, None));
            }
            if let Some(end) = out.last_mut() {
                end.more_follows = false;
            }
        }
        Ok(out)
    }

    /// The newest bars of the range, oldest first.
    pub fn history(
        &mut self,
        exchange: &mut impl Exchange,
        symbol: &str,
        timeframe: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<Bar>, Failure> {
        let seconds = TIMEFRAMES
            .iter()
            .find(|(name, _)| *name == timeframe)
            .map(|(_, seconds)| *seconds)
            .ok_or_else(|| Failure::Unsupported(format!("timeframe {timeframe}")))?;
        if !is_product(symbol) {
            return Err(Failure::UnknownSymbol(
                "a product looks like BTC-USD".into(),
            ));
        }
        let end = to_ms.div_euclid(1000);
        let start = from_ms
            .div_euclid(1000)
            .max(end - MOST_CANDLES * seconds)
            .max(0);
        let url = format!(
            "{}/products/{symbol}/candles?granularity={seconds}&start={}&end={}",
            self.base_url,
            instant(start)?,
            instant(end)?
        );
        let mut candles: Vec<Candle> = fetch(exchange, &url)?;
        candles.sort_by_key(|candle| candle.0);
        candles.dedup_by_key(|candle| candle.0);
        candles
            .into_iter()
            .map(|(time, low, high, open, close, volume)| {
                Ok(Bar {
                    time_ms: time.saturating_mul(1000),
                    open: number(open)?,
                    high: number(high)?,
                    low: number(low)?,
                    close: number(close)?,
                    volume: Some(number(volume)?),
                })
            })
            .collect()
    }
}
