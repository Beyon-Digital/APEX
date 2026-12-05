//! Today's string symbols (`RELIANCE.NS`, `NFO:NIFTY26DECFUT`, `BTC/USDT`, `AAPL`).
//!
//! Many of them do not say enough to name an instrument. Those give an error saying what is
//! missing; the instrument master can still resolve them from what was registered with it.

use crate::key::{InstrumentKey, KeyError, Product, Venue};
use crate::zerodha::{ContractExpiry, KiteExchange, TradingSymbol};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MapError {
    #[error("empty symbol")]
    Empty,
    #[error("the symbol does not say where it trades")]
    VenueNotStated,
    #[error("a monthly contract symbol does not state the expiry day")]
    ExpiryDayNotStated,
    #[error("not a symbol form this knows")]
    Unrecognised,
    #[error(transparent)]
    Key(#[from] KeyError),
}

/// Venues whose equities today's symbols write as a bare ticker.
const PLAIN_TICKER_VENUES: [&str; 5] = ["XNAS", "XNYS", "XASE", "ARCX", "BATS"];

fn venue(code: &str) -> Venue {
    Venue::new(code).expect("a valid venue literal")
}

fn from_kite(exchange: KiteExchange, tradingsymbol: &str) -> Result<InstrumentKey, MapError> {
    if exchange.is_cash() {
        return Ok(InstrumentKey::equity(exchange.venue(), tradingsymbol)?);
    }
    let parts = TradingSymbol::parse(tradingsymbol).ok_or(MapError::Unrecognised)?;
    let ContractExpiry::Dated(expiry) = parts.expiry else {
        return Err(MapError::ExpiryDayNotStated);
    };
    let underlying = parts.underlying;
    let product = match parts.option {
        Some((strike, right)) => Product::Option {
            underlying,
            expiry,
            strike,
            right,
        },
        None => Product::Future { underlying, expiry },
    };
    Ok(InstrumentKey::new(exchange.venue(), product))
}

/// The key a symbol states by itself. `pair_venue` is the venue that quoted a `BASE/QUOTE` or
/// `BASE-QUOTE` pair, when the caller knows it came from one.
pub fn key_from_symbol(
    symbol: &str,
    pair_venue: Option<&Venue>,
) -> Result<InstrumentKey, MapError> {
    let symbol = symbol.trim().to_ascii_uppercase();
    if symbol.is_empty() {
        return Err(MapError::Empty);
    }
    if let Some((exchange, tradingsymbol)) = symbol.split_once(':') {
        let exchange = KiteExchange::from_code(exchange).ok_or(MapError::Unrecognised)?;
        return from_kite(exchange, tradingsymbol);
    }
    for (suffix, code) in [(".NS", "XNSE"), (".BO", "XBOM")] {
        if let Some(base) = symbol.strip_suffix(suffix) {
            return Ok(InstrumentKey::equity(venue(code), base)?);
        }
    }
    // A hyphen alone does not make a pair: `BRK-B` is a share class.
    let pair = symbol
        .split_once('/')
        .or_else(|| pair_venue.and_then(|_| symbol.split_once('-')));
    match (pair, pair_venue) {
        (Some((base, quote)), Some(at)) => Ok(InstrumentKey::spot(at.clone(), base, quote)?),
        _ => Err(MapError::VenueNotStated),
    }
}

/// How today's symbols write this instrument, if they can. A derivative's trading symbol depends
/// on the exchange calendar, so it comes from the instrument master only.
pub fn symbol_for_key(key: &InstrumentKey) -> Option<String> {
    let venue = key.venue().as_str();
    match key.product() {
        Product::Equity(symbol) => match venue {
            "XNSE" => Some(format!("{symbol}.NS")),
            "XBOM" => Some(format!("{symbol}.BO")),
            _ => PLAIN_TICKER_VENUES
                .contains(&venue)
                .then(|| symbol.to_string()),
        },
        Product::Spot(pair) => Some(pair.to_string()),
        Product::Future { .. } | Product::Option { .. } | Product::Perpetual(_) => None,
    }
}
