//! APEX instrument master: venue-independent instrument keys, the reference fields a source
//! states about them, and the mapping to and from today's string symbols and Zerodha trading
//! symbols. Nothing is defaulted or guessed: what a source does not say stays absent.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase5-market-data-design.md`.

#![forbid(unsafe_code)]

mod key;
mod legacy;
mod master;
mod zerodha;

pub use key::{
    Code, InstrumentKey, InstrumentKind, KeyError, OptionRight, Pair, Product, Strike, Venue,
};
pub use legacy::{key_from_symbol, symbol_for_key, MapError};
pub use master::{
    Currency, Instrument, InstrumentId, InstrumentMaster, LoadReport, MasterError, SkipReason,
    SkippedRow,
};
pub use zerodha::{ContractExpiry, KiteExchange, TradingSymbol};
