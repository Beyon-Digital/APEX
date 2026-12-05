mod frames;

use apex_plugin_example_md::protocol::{Decimal, Failure, Kind, Side};
use apex_plugin_example_md::session::{Exchange, Session, DEFAULT_BASE_URL};
use frames::*;

const INFY: u32 = 408065;

/// Answers by the first rule whose text the URL contains.
#[derive(Default)]
struct Fake {
    rules: Vec<(&'static str, u16, String)>,
    asked: Vec<String>,
}

impl Fake {
    fn exchange() -> Self {
        let mut fake = Self::default();
        fake.answer(
            "/v1/instruments",
            200,
            r#"{"instruments":[{"symbol":"INFY","token":408065},{"symbol":"M&M","token":519937}]}"#,
        );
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
}

const QUOTE: &str = r#"{"quotes":[{"symbol":"INFY","bid":"1501.20","ask":"1501.25","last":"1501.20","volume":"12345","ts_ms":1796000000000}]}"#;

fn subscribed() -> (Session, Fake) {
    let mut session = Session::default();
    let mut fake = Fake::exchange();
    session.subscribe(&mut fake, &[(7, "INFY".into())]).unwrap();
    (session, fake)
}

#[test]
fn decimals() {
    assert_eq!(Decimal::parse("1501.20"), Some(Decimal::new(150120, 2)));
    assert_eq!(
        Decimal::parse("-0.000000000001"),
        Some(Decimal::new(-1, 12))
    );
    assert_eq!(Decimal::parse("42"), Some(Decimal::new(42, 0)));
    for bad in [
        "",
        ".",
        "1.",
        ".5",
        "1e5",
        "NaN",
        "1.0000000000001",
        "99999999999999999999",
        "+1",
    ] {
        assert_eq!(Decimal::parse(bad), None, "{bad}");
    }
}

#[test]
fn subscribing_asks_for_the_instrument_list_once_and_is_all_or_nothing() {
    let (mut session, mut fake) = subscribed();
    session.subscribe(&mut fake, &[(8, "M&M".into())]).unwrap();
    assert_eq!(fake.asked, [format!("{DEFAULT_BASE_URL}/v1/instruments")]);
    let refused = session.subscribe(&mut fake, &[(9, "INFY".into()), (10, "NOPE".into())]);
    assert!(matches!(refused, Err(Failure::UnknownSymbol(_))));
    assert!(session.snapshot(&mut fake, &[9]).is_err());
}

#[test]
fn a_snapshot_is_one_batch_per_instrument() {
    let (mut session, mut fake) = subscribed();
    fake.answer("/v1/quote?symbols=INFY", 200, QUOTE);
    let events = session.snapshot(&mut fake, &[7]).unwrap();
    let kinds: Vec<Kind> = events.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        [
            Kind::BestBid,
            Kind::BestAsk,
            Kind::LastPrice,
            Kind::DayVolume
        ]
    );
    assert!(events.iter().all(|e| e.instrument == 7));
    assert_eq!(events[0].price, Some(Decimal::new(150120, 2)));
    assert_eq!(events[0].side, Side::Bid);
    assert_eq!(events[3].quantity, Some(Decimal::new(12345, 0)));
    assert_eq!(events[0].exchange_ts_ns, Some(1_796_000_000_000_000_000));
    assert_eq!(
        events.iter().map(|e| e.more_follows).collect::<Vec<_>>(),
        [true, true, true, false]
    );
}

#[test]
fn polling_reports_changes_only() {
    let (mut session, mut fake) = subscribed();
    fake.answer("/v1/quote", 200, QUOTE);
    let first = session.poll(&mut fake).unwrap();
    assert_eq!(first.len(), 4);
    assert_eq!(session.poll(&mut fake).unwrap(), []);
    fake.answer("/v1/quote", 200, &QUOTE.replace("1501.25", "1501.30"));
    let changed = session.poll(&mut fake).unwrap();
    assert_eq!(changed.len(), 4);
    assert!(changed[0].sequence > first[0].sequence);
    session.unsubscribe(&[7]);
    let asked = fake.asked.len();
    assert_eq!(session.poll(&mut fake).unwrap(), []);
    assert_eq!(fake.asked.len(), asked, "nothing to ask about");
}

#[test]
fn a_quote_for_something_not_asked_for_is_ignored() {
    let (mut session, mut fake) = subscribed();
    fake.answer("/v1/quote", 200, &QUOTE.replace("\"INFY\"", "\"OTHER\""));
    assert_eq!(session.poll(&mut fake).unwrap(), []);
}

#[test]
fn exchange_errors_become_failures() {
    let (mut session, mut fake) = subscribed();
    for (status, body) in [(500, ""), (401, ""), (200, "<html>"), (200, QUOTE)] {
        let body = body.replace("1501.20", "abc");
        fake.answer("/v1/quote", status, &body);
        assert!(session.poll(&mut fake).is_err(), "{status} {body}");
    }
}

#[test]
fn decodes_the_three_packet_modes_for_subscribed_tokens() {
    let (mut session, _) = subscribed();
    let events = session
        .decode(&frame(&[ltp(INFY, 150120), ltp(999, 1)]))
        .unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, Kind::LastPrice);
    assert_eq!(events[0].price, Some(Decimal::new(150120, 2)));
    assert!(!events[0].more_follows);

    let events = session
        .decode(&frame(&[quote(INFY, 150120, 5000, 149000)]))
        .unwrap();
    assert_eq!(
        events.iter().map(|e| e.kind).collect::<Vec<_>>(),
        [Kind::LastPrice, Kind::DayVolume, Kind::DayOpen]
    );

    let events = session
        .decode(&frame(&[full(INFY, 150120, 5000, 149000, 1_796_000_000)]))
        .unwrap();
    // A book snapshot of ten levels, then top of book, last, volume and open.
    assert_eq!(events.len(), 17);
    assert_eq!(events[0].kind, Kind::SnapshotBegin);
    assert_eq!(events[11].kind, Kind::SnapshotEnd);
    assert_eq!(events[11].quantity, Some(Decimal::new(10, 0)));
    assert_eq!(events[12].kind, Kind::BestBid);
    assert_eq!(events[12].price, Some(Decimal::new(150115, 2)));
    assert_eq!(events[13].price, Some(Decimal::new(150125, 2)));
    assert_eq!(events[0].exchange_ts_ns, Some(1_796_000_000_000_000_000));
    assert_eq!(events.iter().filter(|e| !e.more_follows).count(), 1);
}

#[test]
fn heartbeats_and_broken_frames() {
    let (mut session, _) = subscribed();
    assert_eq!(session.decode(&[]).unwrap(), []);
    assert_eq!(session.decode(&[0]).unwrap(), []);
    let good = frame(&[ltp(INFY, 1)]);
    for cut in 2..good.len() {
        assert!(
            matches!(session.decode(&good[..cut]), Err(Failure::InvalidData(_))),
            "{cut}"
        );
    }
    assert!(session.decode(&[0xff, 0xff, 0xff, 0xff]).is_err());
}

#[test]
fn history() {
    let (mut session, mut fake) = subscribed();
    fake.answer(
        "/v1/history?symbol=M%26M&timeframe=1d&from=5&to=9",
        200,
        r#"{"bars":[{"t":6,"o":"1","h":"3","l":"0.5","c":"2","v":"10"},{"t":7,"o":"2","h":"2","l":"2","c":"2"}]}"#,
    );
    let bars = session.history(&mut fake, "M&M", "1d", 5, 9).unwrap();
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].low, Decimal::new(5, 1));
    assert_eq!(bars[1].volume, None);
    assert!(matches!(
        session.history(&mut fake, "M&M", "7m", 5, 9),
        Err(Failure::Unsupported(_))
    ));
    fake.answer("/v1/history", 404, "");
    assert!(matches!(
        session.history(&mut fake, "NOPE", "1d", 5, 9),
        Err(Failure::UnknownSymbol(_))
    ));
}

#[test]
fn the_base_url_is_a_setting_and_unknown_settings_are_refused() {
    let mut session = Session::default();
    let mut fake = Fake::exchange();
    session
        .configure(&[("base_url".into(), "http://127.0.0.1:9/".into())])
        .unwrap();
    session.subscribe(&mut fake, &[(1, "INFY".into())]).unwrap();
    assert_eq!(fake.asked, ["http://127.0.0.1:9/v1/instruments"]);
    assert!(matches!(
        session.configure(&[("bse_url".into(), "x".into())]),
        Err(Failure::Config(_))
    ));
}
