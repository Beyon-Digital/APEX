//! The glue between the plugin and the host's contract.

use crate::session::{Bar, Decimal, Event, Exchange, Failure, Kind, Session};
use std::cell::RefCell;

wit_bindgen::generate!({
    path: "../../apex-plugin-api/wit",
    world: "market-data-plugin",
});

use apex::plugin::{clock, http};
use exports::apex::plugin::market_data as contract;

thread_local! {
    static SESSION: RefCell<Session> = RefCell::default();
}

struct Host;

impl Exchange for Host {
    fn get(&mut self, url: &str) -> Result<(u16, Vec<u8>), Failure> {
        let request = http::Request {
            method: http::Method::Get,
            url: url.to_owned(),
            headers: Vec::new(),
            // Public data: no credential is declared or used.
            auth: Vec::new(),
        };
        match http::send(&request) {
            Ok(response) => Ok((response.status, response.body)),
            Err(error) => Err(Failure::Upstream(error.to_string())),
        }
    }

    fn now_ms(&mut self) -> u64 {
        clock::now_ms()
    }
}

fn with<T>(run: impl FnOnce(&mut Session) -> Result<T, Failure>) -> Result<T, contract::Failure> {
    SESSION
        .with(|session| run(&mut session.borrow_mut()))
        .map_err(failure)
}

fn failure(failure: Failure) -> contract::Failure {
    match failure {
        Failure::Config(m) => contract::Failure::Config(m),
        Failure::UnknownSymbol(m) => contract::Failure::UnknownSymbol(m),
        Failure::Unsupported(m) => contract::Failure::Unsupported(m),
        Failure::Upstream(m) => contract::Failure::Upstream(m),
        Failure::InvalidData(m) => contract::Failure::InvalidData(m),
    }
}

fn decimal(value: Decimal) -> contract::Decimal {
    contract::Decimal {
        mantissa: value.mantissa,
        scale: value.scale,
    }
}

fn event(event: Event) -> contract::Event {
    let (kind, side) = match event.kind {
        Kind::BestBid => (contract::EventKind::BestBid, contract::Side::Bid),
        Kind::BestAsk => (contract::EventKind::BestAsk, contract::Side::Ask),
        Kind::LastPrice => (contract::EventKind::LastPrice, contract::Side::Unknown),
        Kind::DayVolume => (contract::EventKind::DayVolume, contract::Side::Unknown),
        Kind::DayOpen => (contract::EventKind::DayOpen, contract::Side::Unknown),
        Kind::ChangePct => (contract::EventKind::ChangePct, contract::Side::Unknown),
    };
    contract::Event {
        instrument: event.instrument,
        kind,
        side,
        price: event.price.map(decimal),
        quantity: event.quantity.map(decimal),
        exchange_ts_ns: event.exchange_ts_ns,
        sequence: event.sequence,
        more_follows: event.more_follows,
    }
}

fn bar(bar: Bar) -> contract::Bar {
    contract::Bar {
        time_ms: bar.time_ms,
        open: decimal(bar.open),
        high: decimal(bar.high),
        low: decimal(bar.low),
        close: decimal(bar.close),
        volume: bar.volume.map(decimal),
    }
}

struct Plugin;

impl contract::Guest for Plugin {
    fn configure(settings: Vec<contract::Setting>) -> Result<(), contract::Failure> {
        let settings: Vec<(String, String)> =
            settings.into_iter().map(|s| (s.key, s.value)).collect();
        with(|session| session.configure(&settings))
    }

    fn subscribe(subscriptions: Vec<contract::Subscription>) -> Result<(), contract::Failure> {
        let wanted: Vec<(u32, String)> = subscriptions
            .into_iter()
            .map(|s| (s.instrument, s.symbol))
            .collect();
        with(|session| session.subscribe(&mut Host, &wanted))
    }

    fn unsubscribe(instruments: Vec<u32>) -> Result<(), contract::Failure> {
        with(|session| {
            session.unsubscribe(&instruments);
            Ok(())
        })
    }

    fn snapshot(instruments: Vec<u32>) -> Result<Vec<contract::Event>, contract::Failure> {
        with(|session| session.snapshot(&mut Host, &instruments))
            .map(|events| events.into_iter().map(event).collect())
    }

    /// Not offered: the manifest says `poll = false`.
    fn poll() -> Result<Vec<contract::Event>, contract::Failure> {
        Err(contract::Failure::Unsupported("ask for a snapshot".into()))
    }

    fn decode(_frame: Vec<u8>) -> Result<Vec<contract::Event>, contract::Failure> {
        Err(contract::Failure::Unsupported("no stream".into()))
    }

    fn history(
        symbol: String,
        timeframe: String,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<contract::Bar>, contract::Failure> {
        with(|session| session.history(&mut Host, &symbol, &timeframe, from_ms, to_ms))
            .map(|bars| bars.into_iter().map(bar).collect())
    }
}

export!(Plugin);
