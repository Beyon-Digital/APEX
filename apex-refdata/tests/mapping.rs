//! Today's string symbols and Zerodha-style trading symbols.

use apex_model::Px;
use apex_refdata::{
    key_from_symbol, symbol_for_key, ContractExpiry, InstrumentKey, KiteExchange, MapError,
    OptionRight, TradingSymbol, Venue,
};
use chrono::NaiveDate;

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

fn key(text: &str) -> InstrumentKey {
    text.parse().unwrap()
}

#[test]
fn exchange_qualified_equities_map_both_ways() {
    for (symbol, expected) in [
        ("RELIANCE.NS", "EQ:XNSE:RELIANCE"),
        ("reliance.ns", "EQ:XNSE:RELIANCE"),
        ("TCS.BO", "EQ:XBOM:TCS"),
        ("NSE:INFY", "EQ:XNSE:INFY"),
        ("BSE:INFY", "EQ:XBOM:INFY"),
        ("M&M.NS", "EQ:XNSE:M&M"),
    ] {
        assert_eq!(key_from_symbol(symbol, None), Ok(key(expected)), "{symbol}");
    }
    assert_eq!(
        symbol_for_key(&key("EQ:XNSE:RELIANCE")).as_deref(),
        Some("RELIANCE.NS")
    );
    assert_eq!(
        symbol_for_key(&key("EQ:XBOM:TCS")).as_deref(),
        Some("TCS.BO")
    );
    assert_eq!(
        symbol_for_key(&key("EQ:XNAS:AAPL")).as_deref(),
        Some("AAPL")
    );
    // A venue today's symbols have no way to write.
    assert_eq!(symbol_for_key(&key("EQ:XLON:VOD")), None);
}

#[test]
fn a_pair_needs_the_venue_that_quotes_it() {
    let binance = Venue::new("BINANCE").unwrap();
    assert_eq!(
        key_from_symbol("BTC/USDT", Some(&binance)),
        Ok(key("SPOT:BINANCE:BTC/USDT"))
    );
    assert_eq!(
        key_from_symbol("BTC-USD", Some(&binance)),
        Ok(key("SPOT:BINANCE:BTC/USD"))
    );
    assert_eq!(
        key_from_symbol("BTC/USDT", None),
        Err(MapError::VenueNotStated)
    );
    assert_eq!(
        symbol_for_key(&key("SPOT:BINANCE:BTC/USDT")).as_deref(),
        Some("BTC/USDT")
    );
    // Today's symbols cannot say "perpetual".
    assert_eq!(symbol_for_key(&key("PERP:BINANCE:BTC/USDT")), None);
}

#[test]
fn a_symbol_that_does_not_say_enough_is_not_guessed() {
    for symbol in ["AAPL", "BRK-B", "BTCUSDT", "RELIANCE"] {
        assert_eq!(
            key_from_symbol(symbol, None),
            Err(MapError::VenueNotStated),
            "{symbol}"
        );
    }
    assert_eq!(key_from_symbol("  ", None), Err(MapError::Empty));
    assert_eq!(
        key_from_symbol("NFO:NIFTY26DEC24000CE", None),
        Err(MapError::ExpiryDayNotStated)
    );
    assert_eq!(
        key_from_symbol("NFO:NIFTY26DECFUT", None),
        Err(MapError::ExpiryDayNotStated)
    );
    assert_eq!(
        key_from_symbol("NFO:GIBBERISH", None),
        Err(MapError::Unrecognised)
    );
    assert_eq!(
        key_from_symbol("LSE:VOD", None),
        Err(MapError::Unrecognised)
    );
}

#[test]
fn a_weekly_trading_symbol_states_its_whole_date() {
    assert_eq!(
        key_from_symbol("NFO:NIFTY2610624000CE", None),
        Ok(key("OPT:XNSE:NIFTY:2026-01-06:24000:CE"))
    );
    assert_eq!(
        key_from_symbol("BFO:SENSEX26O0881000PE", None),
        Ok(key("OPT:XBOM:SENSEX:2026-10-08:81000:PE"))
    );
}

#[test]
fn trading_symbols_parse_into_their_parts_and_print_back() {
    let monthly = ContractExpiry::Monthly {
        year: 2026,
        month: 12,
    };
    let future = |underlying: &str, expiry| TradingSymbol::future(underlying, expiry).unwrap();
    let option = |underlying: &str, expiry, strike: &str, right| {
        TradingSymbol::option(underlying, expiry, strike.parse::<Px>().unwrap(), right).unwrap()
    };
    let cases = [
        ("NIFTY26DECFUT", future("NIFTY", monthly)),
        ("NIFTYNXT5026DECFUT", future("NIFTYNXT50", monthly)),
        (
            "USDINR26D04FUT",
            future("USDINR", ContractExpiry::Dated(date(2026, 12, 4))),
        ),
        (
            "NIFTY26DEC24000CE",
            option("NIFTY", monthly, "24000", OptionRight::Call),
        ),
        (
            "M&M26DEC3000PE",
            option("M&M", monthly, "3000", OptionRight::Put),
        ),
        (
            "USDINR26DEC83.5CE",
            option("USDINR", monthly, "83.5", OptionRight::Call),
        ),
        (
            "NIFTY26N0524000CE",
            option(
                "NIFTY",
                ContractExpiry::Dated(date(2026, 11, 5)),
                "24000",
                OptionRight::Call,
            ),
        ),
        (
            "NIFTY2690324500PE",
            option(
                "NIFTY",
                ContractExpiry::Dated(date(2026, 9, 3)),
                "24500",
                OptionRight::Put,
            ),
        ),
    ];
    for (text, parts) in cases {
        assert_eq!(TradingSymbol::parse(text), Some(parts.clone()), "{text}");
        assert_eq!(parts.to_string(), text);
    }
    for text in [
        "RELIANCE",
        "BAJFINANCE",
        "FUT",
        "26DECFUT",
        "NIFTY26DECCE",
        "NIFTY2613224000CE", // 32 January
        "NIFTY24000CE",
        "",
    ] {
        assert_eq!(TradingSymbol::parse(text), None, "{text:?}");
    }
}

#[test]
fn kite_exchange_codes_name_a_venue() {
    for (code, venue) in [
        ("NSE", "XNSE"),
        ("NFO", "XNSE"),
        ("CDS", "XNSE"),
        ("BSE", "XBOM"),
        ("BFO", "XBOM"),
        ("BCD", "XBOM"),
        ("MCX", "XMCX"),
    ] {
        let exchange = KiteExchange::from_code(code).unwrap();
        assert_eq!(exchange.code(), code);
        assert_eq!(exchange.venue().as_str(), venue);
    }
    assert_eq!(KiteExchange::from_code("LSE"), None);
}
