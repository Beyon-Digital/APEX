//! The glue between the plugin and the host's contract.

use crate::protocol::{Bar, Decimal, Event, Failure, Kind, Side};
use crate::session::{Exchange, Session};
use std::cell::RefCell;

wit_bindgen::generate!({
    path: "../../apex-plugin-api/wit",
    world: "market-data-plugin",
});

use apex::plugin::{clock, credentials, http, log};
use exports::apex::plugin::market_data as contract;

/// The credential handle named in `plugin.toml`.
const CREDENTIAL: &str = "demo";

thread_local! {
    static SESSION: RefCell<Session> = RefCell::default();
}

struct Host;

impl Exchange for Host {
    fn get(&mut self, url: &str) -> Result<(u16, Vec<u8>), Failure> {
        let mut url = url.to_owned();
        let mut auth = Vec::new();
        let private = url.contains("/v1/quote") || url.contains("/v1/history");
        if private && credentials::available().iter().any(|c| c == CREDENTIAL) {
            // The key goes in a header and the query is signed, both by the host: the plugin
            // names the fields and never sees them.
            let joiner = if url.contains('?') { '&' } else { '?' };
            url = format!("{url}{joiner}timestamp={}", clock::now_ms());
            auth = vec![
                http::Auth::Inject(http::Inject {
                    credential: CREDENTIAL.into(),
                    value: vec![http::Part::Secret("api_key".into())],
                    into: http::Placement::Header("x-api-key".into()),
                }),
                http::Auth::Sign(http::Sign {
                    credential: CREDENTIAL.into(),
                    algorithm: http::Digest::HmacSha256,
                    key: Some("api_secret".into()),
                    key_encoding: http::KeyEncoding::Raw,
                    message: vec![http::MessagePart::Query],
                    output: http::Encoding::Hex,
                    into: http::Placement::Query("signature".into()),
                }),
            ];
        }
        let request = http::Request {
            method: http::Method::Get,
            url,
            headers: Vec::new(),
            auth,
        };
        match http::send(&request) {
            Ok(response) => Ok((response.status, response.body)),
            Err(error) => Err(Failure::Upstream(error.to_string())),
        }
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
    contract::Event {
        instrument: event.instrument,
        kind: match event.kind {
            Kind::BestBid => contract::EventKind::BestBid,
            Kind::BestAsk => contract::EventKind::BestAsk,
            Kind::LastPrice => contract::EventKind::LastPrice,
            Kind::DayVolume => contract::EventKind::DayVolume,
            Kind::DayOpen => contract::EventKind::DayOpen,
            Kind::SnapshotBegin => contract::EventKind::SnapshotBegin,
            Kind::SnapshotLevel => contract::EventKind::SnapshotLevel,
            Kind::SnapshotEnd => contract::EventKind::SnapshotEnd,
        },
        side: match event.side {
            Side::Unknown => contract::Side::Unknown,
            Side::Bid => contract::Side::Bid,
            Side::Ask => contract::Side::Ask,
        },
        price: event.price.map(decimal),
        quantity: event.quantity.map(decimal),
        exchange_ts_ns: event.exchange_ts_ns,
        sequence: event.sequence,
        more_follows: event.more_follows,
    }
}

fn events(list: Vec<Event>) -> Vec<contract::Event> {
    list.into_iter().map(event).collect()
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
        with(|session| session.subscribe(&mut Host, &wanted))?;
        log::write(
            log::Level::Info,
            &format!("subscribed {} instruments", wanted.len()),
        );
        Ok(())
    }

    fn unsubscribe(instruments: Vec<u32>) -> Result<(), contract::Failure> {
        with(|session| {
            session.unsubscribe(&instruments);
            Ok(())
        })
    }

    fn snapshot(instruments: Vec<u32>) -> Result<Vec<contract::Event>, contract::Failure> {
        with(|session| session.snapshot(&mut Host, &instruments)).map(events)
    }

    fn poll() -> Result<Vec<contract::Event>, contract::Failure> {
        with(|session| session.poll(&mut Host)).map(events)
    }

    fn decode(frame: Vec<u8>) -> Result<Vec<contract::Event>, contract::Failure> {
        with(|session| session.decode(&frame)).map(events)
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
