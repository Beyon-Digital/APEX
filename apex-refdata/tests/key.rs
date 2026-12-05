use apex_model::Px;
use apex_refdata::{InstrumentKey, InstrumentKind, KeyError, OptionRight, Product, Venue};
use chrono::NaiveDate;

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

#[test]
fn each_kind_has_a_canonical_text_form() {
    let nse = Venue::new("XNSE").unwrap();
    let binance = Venue::new("BINANCE").unwrap();
    let expiry = date(2026, 12, 31);
    let strike: Px = "24000".parse().unwrap();
    let cases = [
        (
            InstrumentKey::equity(nse.clone(), "RELIANCE").unwrap(),
            "EQ:XNSE:RELIANCE",
            InstrumentKind::Equity,
        ),
        (
            InstrumentKey::future(nse.clone(), "NIFTY", expiry).unwrap(),
            "FUT:XNSE:NIFTY:2026-12-31",
            InstrumentKind::Future,
        ),
        (
            InstrumentKey::option(nse, "NIFTY", expiry, strike, OptionRight::Call).unwrap(),
            "OPT:XNSE:NIFTY:2026-12-31:24000:CE",
            InstrumentKind::Option,
        ),
        (
            InstrumentKey::perpetual(binance.clone(), "BTC", "USDT").unwrap(),
            "PERP:BINANCE:BTC/USDT",
            InstrumentKind::Perpetual,
        ),
        (
            InstrumentKey::spot(binance, "BTC", "USDT").unwrap(),
            "SPOT:BINANCE:BTC/USDT",
            InstrumentKind::Spot,
        ),
    ];
    for (key, text, kind) in cases {
        assert_eq!(key.to_string(), text);
        assert_eq!(text.parse::<InstrumentKey>().unwrap(), key);
        assert_eq!(key.kind(), kind);
    }
}

#[test]
fn expiry_strike_and_right_exist_only_where_the_kind_has_them() {
    let option: InstrumentKey = "OPT:XNSE:NIFTY:2026-12-31:24000:PE".parse().unwrap();
    assert_eq!(option.expiry(), Some(date(2026, 12, 31)));
    assert_eq!(option.strike(), Some(Px::from_int(24000)));
    assert_eq!(option.right(), Some(OptionRight::Put));
    assert_eq!(option.venue().as_str(), "XNSE");
    assert!(matches!(option.product(), Product::Option { .. }));

    let future: InstrumentKey = "FUT:XNSE:NIFTY:2026-12-31".parse().unwrap();
    assert_eq!(future.expiry(), Some(date(2026, 12, 31)));
    assert_eq!((future.strike(), future.right()), (None, None));

    let equity: InstrumentKey = "EQ:XBOM:TCS".parse().unwrap();
    assert_eq!(equity.expiry(), None);
}

#[test]
fn parts_are_normalised() {
    let key: InstrumentKey = "opt:xnse:usdinr:2026-12-29:83.50:ce".parse().unwrap();
    assert_eq!(key.to_string(), "OPT:XNSE:USDINR:2026-12-29:83.5:CE");
    // Names with the characters Indian and US symbols use.
    for text in ["EQ:XNSE:M&M", "EQ:XNSE:BAJAJ-AUTO", "EQ:XNAS:BRK.B"] {
        assert_eq!(text.parse::<InstrumentKey>().unwrap().to_string(), text);
    }
}

#[test]
fn malformed_keys_are_refused() {
    for text in [
        "",
        "RELIANCE",
        "EQ:XNSE",
        "EQ::RELIANCE",
        "EQ:XNSE:",
        "EQ:XNSE: RELIANCE",
        "EQ:XNSE:RELIANCE:extra",
        "EQ:X:RELIANCE",
        "XX:XNSE:RELIANCE",
        "FUT:XNSE:NIFTY",
        "FUT:XNSE:NIFTY:2026-13-01",
        "FUT:XNSE:NIFTY:2026-1-5",
        "OPT:XNSE:NIFTY:2026-12-31:24000",
        "OPT:XNSE:NIFTY:2026-12-31:0:CE",
        "OPT:XNSE:NIFTY:2026-12-31:-5:CE",
        "OPT:XNSE:NIFTY:2026-12-31:24000:XX",
        "SPOT:BINANCE:BTCUSDT",
        "SPOT:BINANCE:BTC/",
        "SPOT:BINANCE:BTC/USDT/X",
    ] {
        assert!(text.parse::<InstrumentKey>().is_err(), "{text:?}");
    }
    assert_eq!(
        InstrumentKey::option(
            Venue::new("XNSE").unwrap(),
            "NIFTY",
            date(2026, 12, 31),
            Px::ZERO,
            OptionRight::Call
        ),
        Err(KeyError::Strike)
    );
}

#[test]
fn a_key_serialises_as_its_text() {
    let key: InstrumentKey = "FUT:XNSE:NIFTY:2026-12-31".parse().unwrap();
    let json = serde_json::to_string(&key).unwrap();
    assert_eq!(json, "\"FUT:XNSE:NIFTY:2026-12-31\"");
    assert_eq!(serde_json::from_str::<InstrumentKey>(&json).unwrap(), key);
    assert!(serde_json::from_str::<InstrumentKey>("\"nope\"").is_err());
}
