//! Zerodha (Kite) exchange codes and derivative trading symbols.
//!
//! A monthly contract is `UNDERLYING YY MMM [STRIKE] FUT|CE|PE` (`NIFTY26DEC24000CE`). A weekly one
//! is `UNDERLYING YY M DD [STRIKE] ...`, where `M` is `1`-`9`, `O`, `N` or `D`. A monthly symbol
//! does not state the expiry day, so on its own it cannot name a contract: the instrument list can.

use crate::key::{Code, KeyError, OptionRight, Strike, Venue};
use apex_model::Px;
use chrono::{Datelike, NaiveDate};
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KiteExchange {
    Nse,
    Bse,
    Nfo,
    Bfo,
    Mcx,
    Cds,
    Bcd,
}

const EXCHANGES: [(KiteExchange, &str, &str); 7] = [
    (KiteExchange::Nse, "NSE", "XNSE"),
    (KiteExchange::Bse, "BSE", "XBOM"),
    (KiteExchange::Nfo, "NFO", "XNSE"),
    (KiteExchange::Bfo, "BFO", "XBOM"),
    (KiteExchange::Mcx, "MCX", "XMCX"),
    (KiteExchange::Cds, "CDS", "XNSE"),
    (KiteExchange::Bcd, "BCD", "XBOM"),
];

impl KiteExchange {
    pub fn from_code(code: &str) -> Option<Self> {
        EXCHANGES
            .iter()
            .find(|(_, known, _)| known.eq_ignore_ascii_case(code))
            .map(|(exchange, _, _)| *exchange)
    }

    fn row(self) -> &'static (KiteExchange, &'static str, &'static str) {
        // The table is in declaration order.
        &EXCHANGES[self as usize]
    }

    pub fn code(self) -> &'static str {
        self.row().1
    }

    /// The venue the exchange segment belongs to.
    pub fn venue(self) -> Venue {
        Venue::new(self.row().2).expect("the table holds valid venues")
    }

    /// The two cash segments; the others hold derivatives.
    pub fn is_cash(self) -> bool {
        matches!(self, Self::Nse | Self::Bse)
    }

    /// Today's APEX symbol: `RELIANCE.NS`, `TCS.BO`, or `NFO:NIFTY26DECFUT`.
    pub(crate) fn apex_symbol(self, tradingsymbol: &str) -> String {
        match self {
            Self::Nse => format!("{tradingsymbol}.NS"),
            Self::Bse => format!("{tradingsymbol}.BO"),
            other => format!("{}:{tradingsymbol}", other.code()),
        }
    }
}

/// How much of a contract's expiry its trading symbol states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContractExpiry {
    /// The month only.
    Monthly { year: i32, month: u32 },
    /// The whole date, as weekly symbols write it.
    Dated(NaiveDate),
}

const MONTHS: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];
const WEEKLY_MONTHS: &[u8; 12] = b"123456789OND";
const CENTURY: i32 = 2000;

/// The parts of a derivative trading symbol.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TradingSymbol {
    pub underlying: Code,
    pub expiry: ContractExpiry,
    /// Absent for a future.
    pub option: Option<(Strike, OptionRight)>,
}

impl TradingSymbol {
    /// Years are written with two digits, so only 2000 to 2099 can be said.
    fn build(
        underlying: &str,
        expiry: ContractExpiry,
        option: Option<(Strike, OptionRight)>,
    ) -> Result<Self, KeyError> {
        let (year, month) = match expiry {
            ContractExpiry::Monthly { year, month } => (year, month),
            ContractExpiry::Dated(date) => (date.year(), date.month()),
        };
        if !(CENTURY..CENTURY + 100).contains(&year) || !(1..=12).contains(&month) {
            return Err(KeyError::Expiry);
        }
        Ok(Self {
            underlying: Code::new(underlying)?,
            expiry,
            option,
        })
    }

    pub fn future(underlying: &str, expiry: ContractExpiry) -> Result<Self, KeyError> {
        Self::build(underlying, expiry, None)
    }

    pub fn option(
        underlying: &str,
        expiry: ContractExpiry,
        strike: Px,
        right: OptionRight,
    ) -> Result<Self, KeyError> {
        Self::build(underlying, expiry, Some((Strike::new(strike)?, right)))
    }

    /// Read a derivative trading symbol; `None` if it is not one.
    ///
    /// One case is ambiguous: a weekly symbol with a numeric month on an underlying that ends in
    /// a digit. Loading the instrument list does not depend on this.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.to_ascii_uppercase();
        if !text.is_ascii() {
            return None;
        }
        if let Some(body) = text.strip_suffix("FUT") {
            let (underlying, expiry) = monthly(body).or_else(|| weekly_future(body))?;
            return Self::future(underlying, expiry).ok();
        }
        let (body, right) = text
            .strip_suffix("CE")
            .map(|body| (body, OptionRight::Call))
            .or_else(|| text.strip_suffix("PE").map(|body| (body, OptionRight::Put)))?;
        let head = body.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.');
        let run = &body[head.len()..];
        let (underlying, expiry, strike) = if let Some((underlying, expiry)) = monthly(head) {
            (underlying, expiry, run)
        } else if let Some((underlying, year, month)) = year_and_letter_month(head) {
            let expiry = dated(year, month, run.get(..2)?)?;
            (underlying, expiry, run.get(2..)?)
        } else {
            let month = month_code(*run.as_bytes().get(2)?)?;
            let expiry = dated(two_digits(run.get(..2)?)?, month, run.get(3..5)?)?;
            (head, expiry, run.get(5..)?)
        };
        Self::option(underlying, expiry, strike.parse().ok()?, right).ok()
    }
}

fn two_digits(text: &str) -> Option<i32> {
    (text.len() == 2 && text.bytes().all(|b| b.is_ascii_digit()))
        .then(|| text.parse().ok())
        .flatten()
}

fn month_code(code: u8) -> Option<u32> {
    WEEKLY_MONTHS
        .iter()
        .position(|m| *m == code)
        .map(|index| index as u32 + 1)
}

/// Splits `text` before its last `count` bytes. The input is ASCII.
fn split_tail(text: &str, count: usize) -> Option<(&str, &str)> {
    text.len().checked_sub(count).map(|at| text.split_at(at))
}

/// `UNDERLYING YY MMM`.
fn monthly(text: &str) -> Option<(&str, ContractExpiry)> {
    let (rest, name) = split_tail(text, 3)?;
    let month = MONTHS.iter().position(|m| *m == name)? as u32 + 1;
    let (underlying, year) = split_tail(rest, 2)?;
    let year = CENTURY + two_digits(year)?;
    Some((underlying, ContractExpiry::Monthly { year, month }))
}

/// `UNDERLYING YY O|N|D`, returning the two-digit year and the month.
fn year_and_letter_month(text: &str) -> Option<(&str, i32, u32)> {
    let (rest, letter) = split_tail(text, 1)?;
    let letter = letter.bytes().next().filter(u8::is_ascii_alphabetic)?;
    let month = month_code(letter)?;
    let (underlying, year) = split_tail(rest, 2)?;
    Some((underlying, two_digits(year)?, month))
}

fn dated(year: i32, month: u32, day: &str) -> Option<ContractExpiry> {
    let day = u32::try_from(two_digits(day)?).ok()?;
    NaiveDate::from_ymd_opt(CENTURY + year, month, day).map(ContractExpiry::Dated)
}

/// `UNDERLYING YY M DD` before `FUT`.
fn weekly_future(body: &str) -> Option<(&str, ContractExpiry)> {
    let (head, day) = split_tail(body, 2)?;
    if let Some((underlying, year, month)) = year_and_letter_month(head) {
        return Some((underlying, dated(year, month, day)?));
    }
    let (rest, month) = split_tail(head, 1)?;
    let month = month_code(month.bytes().next().filter(u8::is_ascii_digit)?)?;
    let (underlying, year) = split_tail(rest, 2)?;
    Some((underlying, dated(two_digits(year)?, month, day)?))
}

impl fmt::Display for TradingSymbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.underlying)?;
        match self.expiry {
            ContractExpiry::Monthly { year, month } => {
                // `build` keeps the month in 1..=12.
                write!(f, "{:02}{}", year - CENTURY, MONTHS[month as usize - 1])?
            }
            ContractExpiry::Dated(date) => write!(
                f,
                "{:02}{}{:02}",
                date.year() - CENTURY,
                char::from(WEEKLY_MONTHS[date.month0() as usize]),
                date.day()
            )?,
        }
        match self.option {
            Some((strike, right)) => write!(f, "{}{}", strike.price(), right.code()),
            None => f.write_str("FUT"),
        }
    }
}
