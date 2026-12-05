//! Venue-independent instrument keys: what an instrument is, whoever quotes it.
//!
//! The text form (`OPT:XNSE:NIFTY:2026-12-31:24000:CE`) is also the serialised form. Every part is
//! validated and upper-cased on the way in, so two spellings of one instrument give equal keys.

use apex_model::Px;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("a key is KIND:VENUE:... with KIND one of EQ, FUT, OPT, PERP, SPOT")]
    Format,
    #[error("a venue is 2 to 16 ASCII letters and digits")]
    Venue,
    #[error("a symbol is 1 to 48 ASCII letters, digits, spaces or & - _ . and has no outer space")]
    Code,
    #[error("a pair is BASE/QUOTE, each of ASCII letters and digits")]
    Pair,
    #[error("an expiry is a calendar date written YYYY-MM-DD")]
    Expiry,
    #[error("a strike is a positive decimal number")]
    Strike,
    #[error("an option right is CE or PE")]
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum InstrumentKind {
    Equity,
    Future,
    Option,
    Perpetual,
    Spot,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OptionRight {
    Call,
    Put,
}

impl OptionRight {
    /// `CE` or `PE`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Call => "CE",
            Self::Put => "PE",
        }
    }

    pub fn from_code(code: &str) -> Result<Self, KeyError> {
        if code.eq_ignore_ascii_case("CE") {
            Ok(Self::Call)
        } else if code.eq_ignore_ascii_case("PE") {
            Ok(Self::Put)
        } else {
            Err(KeyError::Right)
        }
    }
}

macro_rules! text_part {
    ($name:ident) => {
        impl $name {
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.pad(&self.0)
            }
        }
    };
}

/// Where an instrument trades: a market identifier code (`XNSE`) or a short name (`BINANCE`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Venue(String);
text_part!(Venue);

impl Venue {
    pub fn new(text: &str) -> Result<Self, KeyError> {
        let valid =
            (2..=16).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
        valid
            .then(|| Self(text.to_ascii_uppercase()))
            .ok_or(KeyError::Venue)
    }
}

/// A symbol or underlying name, upper-cased.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Code(String);
text_part!(Code);

const CODE_MAX: usize = 48;

impl Code {
    pub fn new(text: &str) -> Result<Self, KeyError> {
        let valid = (1..=CODE_MAX).contains(&text.len())
            && text
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b" &-_.".contains(&b))
            && !text.starts_with(' ')
            && !text.ends_with(' ');
        valid
            .then(|| Self(text.to_ascii_uppercase()))
            .ok_or(KeyError::Code)
    }
}

/// A base and quote asset, as `BTC/USDT`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Pair {
    base: Code,
    quote: Code,
}

impl Pair {
    pub fn new(base: &str, quote: &str) -> Result<Self, KeyError> {
        let asset = |text: &str| {
            if text.bytes().all(|b| b.is_ascii_alphanumeric()) {
                Code::new(text).map_err(|_| KeyError::Pair)
            } else {
                Err(KeyError::Pair)
            }
        };
        Ok(Self {
            base: asset(base)?,
            quote: asset(quote)?,
        })
    }

    pub fn base(&self) -> &str {
        self.base.as_str()
    }

    pub fn quote(&self) -> &str {
        self.quote.as_str()
    }
}

impl fmt::Display for Pair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.base, self.quote)
    }
}

/// An option strike: always positive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Strike(Px);

impl Strike {
    pub fn new(price: Px) -> Result<Self, KeyError> {
        price
            .is_positive()
            .then_some(Self(price))
            .ok_or(KeyError::Strike)
    }

    pub fn price(self) -> Px {
        self.0
    }
}

/// What is traded, apart from where.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Product {
    Equity(Code),
    Future {
        underlying: Code,
        expiry: NaiveDate,
    },
    Option {
        underlying: Code,
        expiry: NaiveDate,
        strike: Strike,
        right: OptionRight,
    },
    Perpetual(Pair),
    Spot(Pair),
}

/// A venue-independent name for one instrument.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct InstrumentKey {
    venue: Venue,
    product: Product,
}

impl InstrumentKey {
    pub fn new(venue: Venue, product: Product) -> Self {
        Self { venue, product }
    }

    pub fn equity(venue: Venue, symbol: &str) -> Result<Self, KeyError> {
        Ok(Self::new(venue, Product::Equity(Code::new(symbol)?)))
    }

    pub fn future(venue: Venue, underlying: &str, expiry: NaiveDate) -> Result<Self, KeyError> {
        let underlying = Code::new(underlying)?;
        Ok(Self::new(venue, Product::Future { underlying, expiry }))
    }

    pub fn option(
        venue: Venue,
        underlying: &str,
        expiry: NaiveDate,
        strike: Px,
        right: OptionRight,
    ) -> Result<Self, KeyError> {
        let product = Product::Option {
            underlying: Code::new(underlying)?,
            expiry,
            strike: Strike::new(strike)?,
            right,
        };
        Ok(Self::new(venue, product))
    }

    pub fn perpetual(venue: Venue, base: &str, quote: &str) -> Result<Self, KeyError> {
        Ok(Self::new(
            venue,
            Product::Perpetual(Pair::new(base, quote)?),
        ))
    }

    pub fn spot(venue: Venue, base: &str, quote: &str) -> Result<Self, KeyError> {
        Ok(Self::new(venue, Product::Spot(Pair::new(base, quote)?)))
    }

    pub fn kind(&self) -> InstrumentKind {
        match self.product {
            Product::Equity(_) => InstrumentKind::Equity,
            Product::Future { .. } => InstrumentKind::Future,
            Product::Option { .. } => InstrumentKind::Option,
            Product::Perpetual(_) => InstrumentKind::Perpetual,
            Product::Spot(_) => InstrumentKind::Spot,
        }
    }

    pub fn venue(&self) -> &Venue {
        &self.venue
    }

    pub fn product(&self) -> &Product {
        &self.product
    }

    /// Set for futures and options.
    pub fn expiry(&self) -> Option<NaiveDate> {
        match self.product {
            Product::Future { expiry, .. } | Product::Option { expiry, .. } => Some(expiry),
            _ => None,
        }
    }

    /// Set for options.
    pub fn strike(&self) -> Option<Px> {
        match self.product {
            Product::Option { strike, .. } => Some(strike.price()),
            _ => None,
        }
    }

    /// Set for options.
    pub fn right(&self) -> Option<OptionRight> {
        match self.product {
            Product::Option { right, .. } => Some(right),
            _ => None,
        }
    }
}

impl fmt::Display for InstrumentKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let venue = &self.venue;
        match &self.product {
            Product::Equity(symbol) => write!(f, "EQ:{venue}:{symbol}"),
            Product::Future { underlying, expiry } => {
                write!(f, "FUT:{venue}:{underlying}:{}", expiry.format("%Y-%m-%d"))
            }
            Product::Option {
                underlying,
                expiry,
                strike,
                right,
            } => write!(
                f,
                "OPT:{venue}:{underlying}:{}:{}:{}",
                expiry.format("%Y-%m-%d"),
                strike.price(),
                right.code()
            ),
            Product::Perpetual(pair) => write!(f, "PERP:{venue}:{pair}"),
            Product::Spot(pair) => write!(f, "SPOT:{venue}:{pair}"),
        }
    }
}

/// `YYYY-MM-DD`, with both leading zeros.
pub(crate) fn parse_date(text: &str) -> Option<NaiveDate> {
    (text.len() == 10)
        .then(|| NaiveDate::parse_from_str(text, "%Y-%m-%d").ok())
        .flatten()
}

fn parse_pair(text: &str) -> Result<Pair, KeyError> {
    let (base, quote) = text.split_once('/').ok_or(KeyError::Pair)?;
    Pair::new(base, quote)
}

impl FromStr for InstrumentKey {
    type Err = KeyError;

    fn from_str(text: &str) -> Result<Self, KeyError> {
        let parts: Vec<&str> = text.split(':').collect();
        let [kind, venue, rest @ ..] = parts.as_slice() else {
            return Err(KeyError::Format);
        };
        let venue = Venue::new(venue)?;
        let expiry = |text: &str| parse_date(text).ok_or(KeyError::Expiry);
        match (kind.to_ascii_uppercase().as_str(), rest) {
            ("EQ", [symbol]) => Self::equity(venue, symbol),
            ("FUT", [underlying, date]) => Self::future(venue, underlying, expiry(date)?),
            ("OPT", [underlying, date, strike, right]) => Self::option(
                venue,
                underlying,
                expiry(date)?,
                strike.parse().map_err(|_| KeyError::Strike)?,
                OptionRight::from_code(right)?,
            ),
            ("PERP", [pair]) => Ok(Self::new(venue, Product::Perpetual(parse_pair(pair)?))),
            ("SPOT", [pair]) => Ok(Self::new(venue, Product::Spot(parse_pair(pair)?))),
            _ => Err(KeyError::Format),
        }
    }
}

impl TryFrom<String> for InstrumentKey {
    type Error = KeyError;

    fn try_from(text: String) -> Result<Self, KeyError> {
        text.parse()
    }
}

impl From<InstrumentKey> for String {
    fn from(key: InstrumentKey) -> String {
        key.to_string()
    }
}
