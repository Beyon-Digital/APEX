//! What the plugin remembers between calls, and what it asks the exchange.

use crate::protocol::{self, Bar, Decimal, Event, Failure, Kind, Side};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use std::collections::BTreeMap;

pub const DEFAULT_BASE_URL: &str = "https://demo-exchange.example";
pub const TIMEFRAMES: [&str; 2] = ["1m", "1d"];

/// How the session reaches the exchange. In the plugin this is the host's `http` import.
pub trait Exchange {
    /// The status and body of `GET url`.
    fn get(&mut self, url: &str) -> Result<(u16, Vec<u8>), Failure>;
}

#[derive(Debug)]
struct Subscription {
    symbol: String,
    token: u32,
    sequence: u64,
    last: Option<Quote>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Quote {
    bid: Option<Decimal>,
    ask: Option<Decimal>,
    last: Option<Decimal>,
    volume: Option<Decimal>,
    exchange_ts_ns: Option<u64>,
}

#[derive(Debug)]
pub struct Session {
    base_url: String,
    /// Symbol to token, once the exchange has been asked.
    listed: Option<BTreeMap<String, u32>>,
    subscriptions: BTreeMap<u32, Subscription>,
}

impl Default for Session {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_BASE_URL.into(),
            listed: None,
            subscriptions: BTreeMap::new(),
        }
    }
}

#[derive(Deserialize)]
struct Instruments {
    instruments: Vec<Listing>,
}

#[derive(Deserialize)]
struct Listing {
    symbol: String,
    token: u32,
}

#[derive(Deserialize)]
struct Quotes {
    quotes: Vec<WireQuote>,
}

#[derive(Deserialize)]
struct WireQuote {
    symbol: String,
    bid: Option<String>,
    ask: Option<String>,
    last: Option<String>,
    volume: Option<String>,
    ts_ms: Option<u64>,
}

#[derive(Deserialize)]
struct History {
    bars: Vec<WireBar>,
}

#[derive(Deserialize)]
struct WireBar {
    t: i64,
    o: String,
    h: String,
    l: String,
    c: String,
    v: Option<String>,
}

fn decimal(text: &str) -> Result<Decimal, Failure> {
    Decimal::parse(text).ok_or_else(|| Failure::InvalidData("not a decimal number".into()))
}

fn optional(text: &Option<String>) -> Result<Option<Decimal>, Failure> {
    text.as_deref().map(decimal).transpose()
}

fn fetch<T: DeserializeOwned>(exchange: &mut impl Exchange, url: &str) -> Result<T, Failure> {
    match exchange.get(url)? {
        (200, body) => serde_json::from_slice(&body)
            .map_err(|e| Failure::InvalidData(format!("unreadable answer: {e}"))),
        (401 | 403, _) => Err(Failure::Upstream("the exchange refused the key".into())),
        (404, _) => Err(Failure::UnknownSymbol(
            "the exchange does not know it".into(),
        )),
        (status, _) => Err(Failure::Upstream(format!("the exchange answered {status}"))),
    }
}

/// A value for a query string.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

impl Session {
    pub fn configure(&mut self, settings: &[(String, String)]) -> Result<(), Failure> {
        for (key, value) in settings {
            match key.as_str() {
                "base_url" => {
                    self.base_url = value.trim_end_matches('/').to_owned();
                    self.listed = None;
                }
                other => return Err(Failure::Config(format!("unknown setting {other}"))),
            }
        }
        Ok(())
    }

    /// Subscribes all of them, or none if one is unknown.
    pub fn subscribe(
        &mut self,
        exchange: &mut impl Exchange,
        subscriptions: &[(u32, String)],
    ) -> Result<(), Failure> {
        if self.listed.is_none() {
            let answer: Instruments =
                fetch(exchange, &format!("{}/v1/instruments", self.base_url))?;
            self.listed = Some(
                answer
                    .instruments
                    .into_iter()
                    .map(|l| (l.symbol, l.token))
                    .collect(),
            );
        }
        let listed = self.listed.as_ref();
        let added = subscriptions
            .iter()
            .map(|(instrument, symbol)| {
                let token = listed
                    .and_then(|l| l.get(symbol))
                    .ok_or_else(|| Failure::UnknownSymbol(symbol.clone()))?;
                Ok((
                    *instrument,
                    Subscription {
                        symbol: symbol.clone(),
                        token: *token,
                        sequence: 0,
                        last: None,
                    },
                ))
            })
            .collect::<Result<Vec<_>, Failure>>()?;
        self.subscriptions.extend(added);
        Ok(())
    }

    pub fn unsubscribe(&mut self, instruments: &[u32]) {
        for instrument in instruments {
            self.subscriptions.remove(instrument);
        }
    }

    fn quotes(
        &self,
        exchange: &mut impl Exchange,
        instruments: &[u32],
    ) -> Result<Vec<(u32, Quote)>, Failure> {
        let wanted = instruments
            .iter()
            .map(|id| {
                self.subscriptions
                    .get(id)
                    .map(|s| (*id, s.symbol.as_str()))
                    .ok_or_else(|| Failure::UnknownSymbol(format!("{id} is not subscribed")))
            })
            .collect::<Result<Vec<_>, _>>()?;
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let symbols: Vec<String> = wanted.iter().map(|(_, symbol)| encode(symbol)).collect();
        let url = format!("{}/v1/quote?symbols={}", self.base_url, symbols.join(","));
        let answer: Quotes = fetch(exchange, &url)?;
        let mut found = Vec::new();
        for (id, symbol) in wanted {
            let Some(quote) = answer.quotes.iter().find(|q| q.symbol == symbol) else {
                continue;
            };
            found.push((
                id,
                Quote {
                    bid: optional(&quote.bid)?,
                    ask: optional(&quote.ask)?,
                    last: optional(&quote.last)?,
                    volume: optional(&quote.volume)?,
                    exchange_ts_ns: quote.ts_ms.and_then(|ms| ms.checked_mul(1_000_000)),
                },
            ));
        }
        Ok(found)
    }

    /// One batch for one instrument's quote.
    fn batch(&mut self, instrument: u32, quote: Quote, out: &mut Vec<Event>) {
        let Some(subscription) = self.subscriptions.get_mut(&instrument) else {
            return;
        };
        subscription.sequence += 1;
        subscription.last = Some(quote);
        let event = |kind, side, price, quantity| Event {
            instrument,
            kind,
            side,
            price,
            quantity,
            exchange_ts_ns: quote.exchange_ts_ns,
            sequence: subscription.sequence,
            more_follows: true,
        };
        // A side without a price says it is now unknown.
        out.push(event(Kind::BestBid, Side::Bid, quote.bid, None));
        out.push(event(Kind::BestAsk, Side::Ask, quote.ask, None));
        if quote.last.is_some() {
            out.push(event(Kind::LastPrice, Side::Unknown, quote.last, None));
        }
        if quote.volume.is_some() {
            out.push(event(Kind::DayVolume, Side::Unknown, None, quote.volume));
        }
        if let Some(last) = out.last_mut() {
            last.more_follows = false;
        }
    }

    pub fn snapshot(
        &mut self,
        exchange: &mut impl Exchange,
        instruments: &[u32],
    ) -> Result<Vec<Event>, Failure> {
        let mut out = Vec::new();
        for (instrument, quote) in self.quotes(exchange, instruments)? {
            self.batch(instrument, quote, &mut out);
        }
        Ok(out)
    }

    pub fn poll(&mut self, exchange: &mut impl Exchange) -> Result<Vec<Event>, Failure> {
        let all: Vec<u32> = self.subscriptions.keys().copied().collect();
        let mut out = Vec::new();
        for (instrument, quote) in self.quotes(exchange, &all)? {
            let seen = self.subscriptions.get(&instrument).and_then(|s| s.last);
            if seen != Some(quote) {
                self.batch(instrument, quote, &mut out);
            }
        }
        Ok(out)
    }

    /// The events of a frame for what is subscribed; other tokens are skipped.
    pub fn decode(&mut self, frame: &[u8]) -> Result<Vec<Event>, Failure> {
        let mut out = Vec::new();
        for packet in protocol::packets(frame)? {
            let Some(token) = protocol::token(packet) else {
                continue;
            };
            let found = self
                .subscriptions
                .iter_mut()
                .find(|(_, s)| s.token == token);
            if let Some((instrument, subscription)) = found {
                subscription.sequence += 1;
                protocol::events(packet, *instrument, subscription.sequence, &mut out);
            }
        }
        Ok(out)
    }

    pub fn history(
        &mut self,
        exchange: &mut impl Exchange,
        symbol: &str,
        timeframe: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<Bar>, Failure> {
        if !TIMEFRAMES.contains(&timeframe) {
            return Err(Failure::Unsupported(format!("timeframe {timeframe}")));
        }
        let url = format!(
            "{}/v1/history?symbol={}&timeframe={timeframe}&from={from_ms}&to={to_ms}",
            self.base_url,
            encode(symbol)
        );
        let answer: History = fetch(exchange, &url)?;
        answer
            .bars
            .iter()
            .map(|bar| {
                Ok(Bar {
                    time_ms: bar.t,
                    open: decimal(&bar.o)?,
                    high: decimal(&bar.h)?,
                    low: decimal(&bar.l)?,
                    close: decimal(&bar.c)?,
                    volume: optional(&bar.v)?,
                })
            })
            .collect()
    }
}
