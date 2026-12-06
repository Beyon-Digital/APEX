//! The plugin's logic against a stand-in for the exchange. Nothing here uses the network.

use apex_plugin_example_coinbase::session::{
    Decimal, Exchange, Failure, Kind, Session, DEFAULT_BASE_URL,
};

/// Answers by the first rule whose text the URL contains.
#[derive(Default)]
struct Fake {
    rules: Vec<(&'static str, u16, String)>,
    asked: Vec<String>,
    now_ms: u64,
}

impl Fake {
    fn exchange() -> Self {
        let mut fake = Self {
            now_ms: 1_796_000_000_000,
            ..Self::default()
        };
        fake.answer("/products/BTC-USD/ticker", 200, TICKER);
        fake.answer("/products/BTC-USD/stats", 200, STATS);
        fake
    }

    fn answer(&mut self, contains: &'static str, status: u16, body: &str) {
        self.rules.insert(0, (contains, status, body.to_owned()));
    }
}

impl Exchange for Fake {
    fn get(&mut self, url: &str) -> Result<(u16, Vec<u8>), Failure> {
        self.asked.push(url.to_owned());
        self.rules
            .iter()
            .find(|(contains, ..)| url.contains(contains))
            .map(|(_, status, body)| (*status, body.clone().into_bytes()))
            .ok_or_else(|| Failure::Upstream(format!("no answer for {url}")))
    }

    fn now_ms(&mut self) -> u64 {
        self.now_ms
    }
}

const TICKER: &str = r#"{"ask":"64000.13","bid":"64000.11","volume":"1234.56789012","trade_id":86326522,"price":"64000.12","size":"0.00698254","time":"2026-12-06T10:00:00.123456Z","rfq_volume":"1.5"}"#;
const STATS: &str =
    r#"{"open":"62000","high":"65000","low":"61000","last":"64000.12","volume":"1234.5"}"#;

fn subscribed() -> (Session, Fake) {
    let mut session = Session::default();
    let mut fake = Fake::exchange();
    session
        .subscribe(&mut fake, &[(7, "BTC-USD".into())])
        .unwrap();
    fake.asked.clear();
    (session, fake)
}

#[test]
fn decimals() {
    assert_eq!(Decimal::parse("64000.12"), Some(Decimal::new(6_400_012, 2)));
    assert_eq!(Decimal::parse("0.00698254"), Some(Decimal::new(698_254, 8)));
    for bad in ["", ".", "1.", "1e5", "NaN", "1.0000000000001"] {
        assert_eq!(Decimal::parse(bad), None, "{bad:?}");
    }
    // Candles carry JSON numbers.
    assert_eq!(
        Decimal::from_number(64000.12),
        Some(Decimal::new(6_400_012, 2))
    );
    assert_eq!(Decimal::from_number(2.5e-8), Some(Decimal::new(25, 9)));
    assert_eq!(
        Decimal::from_number(1e12),
        Some(Decimal::new(1_000_000_000_000, 0))
    );
    assert_eq!(Decimal::from_number(f64::NAN), None);
    assert_eq!(Decimal::from_number(1e30), None);
}

#[test]
fn subscribing_checks_the_product_exists() {
    let mut session = Session::default();
    let mut fake = Fake::exchange();
    fake.answer("/products/NOPE-USD/", 404, r#"{"message":"NotFound"}"#);
    for symbol in [
        "INFY",
        "btc-usd",
        "BTC-USD/x",
        "BTC-USD?a=1",
        "-USD",
        "NOPE-USD",
    ] {
        let refused = session.subscribe(&mut fake, &[(1, symbol.into())]);
        assert!(
            matches!(refused, Err(Failure::UnknownSymbol(_))),
            "{symbol}"
        );
    }
    // Only a well formed name was ever put in a URL.
    assert_eq!(
        fake.asked,
        [format!("{DEFAULT_BASE_URL}/products/NOPE-USD/ticker")]
    );
    session
        .subscribe(&mut fake, &[(1, "BTC-USD".into())])
        .unwrap();
}

#[test]
fn a_snapshot_says_bid_ask_last_volume_and_the_days_open_and_change() {
    let (mut session, mut fake) = subscribed();
    let events = session.snapshot(&mut fake, &[7]).unwrap();
    let of = |kind: Kind| events.iter().find(|e| e.kind == kind).unwrap();
    assert_eq!(of(Kind::BestBid).price, Some(Decimal::new(6_400_011, 2)));
    assert_eq!(of(Kind::BestAsk).price, Some(Decimal::new(6_400_013, 2)));
    assert_eq!(of(Kind::LastPrice).price, Some(Decimal::new(6_400_012, 2)));
    assert_eq!(
        of(Kind::DayVolume).quantity,
        Some(Decimal::new(123_456_789_012, 8))
    );
    assert_eq!(of(Kind::DayOpen).price, Some(Decimal::new(62_000, 0)));
    assert_eq!(of(Kind::ChangePct).price, Some(Decimal::new(32_260, 4)));
    assert_eq!(
        of(Kind::LastPrice).exchange_ts_ns,
        Some(1_796_551_200_123_456_000)
    );
    assert!(events.iter().rev().skip(1).all(|e| e.more_follows));
    assert!(!events.last().unwrap().more_follows);
}

#[test]
fn the_days_open_is_asked_for_once_a_minute() {
    let (mut session, mut fake) = subscribed();
    session.snapshot(&mut fake, &[7]).unwrap();
    fake.now_ms += 30_000;
    session.snapshot(&mut fake, &[7]).unwrap();
    let stats = |fake: &Fake| fake.asked.iter().filter(|u| u.ends_with("/stats")).count();
    assert_eq!(stats(&fake), 1);
    fake.now_ms += 31_000;
    session.snapshot(&mut fake, &[7]).unwrap();
    assert_eq!(stats(&fake), 2);
}

#[test]
fn without_the_days_open_the_quote_still_stands() {
    let (mut session, mut fake) = subscribed();
    fake.answer("/stats", 429, r#"{"message":"slow down"}"#);
    let events = session.snapshot(&mut fake, &[7]).unwrap();
    assert!(events.iter().any(|e| e.kind == Kind::LastPrice));
    assert!(!events.iter().any(|e| e.kind == Kind::DayOpen));
}

#[test]
fn a_refused_or_unreadable_ticker_is_a_failure() {
    let (mut session, mut fake) = subscribed();
    for (status, body) in [
        (429, "{}"),
        (500, ""),
        (200, "not json"),
        (200, r#"{"price":"x"}"#),
    ] {
        fake.answer("/ticker", status, body);
        assert!(
            session.snapshot(&mut fake, &[7]).is_err(),
            "{status} {body}"
        );
    }
    assert!(session.snapshot(&mut fake, &[8]).is_err(), "not subscribed");
}

#[test]
fn candles_become_bars_oldest_first() {
    let (mut session, mut fake) = subscribed();
    // Newest first, as the exchange sends them: [time, low, high, open, close, volume].
    fake.answer(
        "/candles",
        200,
        "[[1796000100,63990,64010,64000,64005,2.5],[1796000040,63900,64000,63950,64000,1.25]]",
    );
    let bars = session
        .history(
            &mut fake,
            "BTC-USD",
            "1m",
            1_796_000_000_000,
            1_796_000_200_000,
        )
        .unwrap();
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].time_ms, 1_796_000_040_000);
    assert_eq!(bars[0].open, Decimal::new(63_950, 0));
    assert_eq!(bars[1].close, Decimal::new(64_005, 0));
    assert_eq!(bars[1].volume, Some(Decimal::new(25, 1)));
    let asked = fake.asked.last().unwrap();
    assert!(
        asked.contains("/products/BTC-USD/candles?granularity=60&start="),
        "{asked}"
    );
}

#[test]
fn a_long_range_asks_for_the_newest_three_hundred_candles() {
    let (mut session, mut fake) = subscribed();
    fake.answer("/candles", 200, "[]");
    session
        .history(&mut fake, "BTC-USD", "1h", 0, 3_600_000 * 1000)
        .unwrap();
    // 700 hours after the epoch is 1970-01-30T04:00:00.
    let asked = fake.asked.last().unwrap();
    assert!(asked.contains("start=1970-01-30T04%3A00%3A00Z"), "{asked}");
    assert!(asked.contains("end=1970-02-11T16%3A00%3A00Z"), "{asked}");
    for bad in ["2h", "1s", ""] {
        assert!(matches!(
            session.history(&mut fake, "BTC-USD", bad, 0, 1),
            Err(Failure::Unsupported(_))
        ));
    }
}

#[test]
fn only_the_base_url_can_be_set() {
    let mut session = Session::default();
    session
        .configure(&[("base_url".into(), "http://127.0.0.1:1/".into())])
        .unwrap();
    let mut fake = Fake::exchange();
    session
        .subscribe(&mut fake, &[(1, "BTC-USD".into())])
        .unwrap();
    assert_eq!(fake.asked, ["http://127.0.0.1:1/products/BTC-USD/ticker"]);
    assert!(matches!(
        session.configure(&[("other".into(), "x".into())]),
        Err(Failure::Config(_))
    ));
}
