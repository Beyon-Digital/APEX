//! The instrument master: reference data by key, with dense ids and the names venues and today's
//! app use for each instrument.

use crate::key::{parse_date, InstrumentKey, KeyError, OptionRight, Venue};
use crate::legacy::{key_from_symbol, symbol_for_key};
use crate::zerodha::{KiteExchange, TradingSymbol};
use apex_model::{Px, Qty};
use std::collections::{HashMap, HashSet};

/// A currency or settlement asset code, such as `INR` or `USDT`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Currency(String);

impl Currency {
    pub fn new(text: &str) -> Result<Self, KeyError> {
        let valid =
            (2..=12).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric());
        valid
            .then(|| Self(text.to_ascii_uppercase()))
            .ok_or(KeyError::Code)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// What is known about one instrument. A field no source stated is absent: nothing is defaulted.
/// Expiry, strike and right are part of the key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instrument {
    pub key: InstrumentKey,
    pub name: Option<String>,
    /// Smallest price step.
    pub tick_size: Option<Px>,
    /// Smallest quantity step.
    pub lot_size: Option<Qty>,
    /// Units of the underlying that one unit of quantity stands for.
    pub multiplier: Option<Qty>,
    /// Currency prices are quoted in.
    pub currency: Option<Currency>,
}

impl Instrument {
    pub fn new(key: InstrumentKey) -> Self {
        Self {
            key,
            name: None,
            tick_size: None,
            lot_size: None,
            multiplier: None,
            currency: None,
        }
    }
}

/// A dense number for an instrument, for arrays and the 64-byte event. It lasts as long as its
/// master; anything stored must keep the key instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct InstrumentId(pub u32);

impl InstrumentId {
    pub fn index(self) -> usize {
        self.0 as usize
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum MasterError {
    #[error("that symbol already names another instrument")]
    SymbolTaken,
    #[error("no such instrument")]
    UnknownInstrument,
    #[error("the file has no {0} column")]
    MissingColumn(&'static str),
}

/// Why a row of an instrument list was left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// An index is quoted but is none of the instrument kinds.
    Index,
    UnknownType,
    UnknownExchange,
    MissingSymbol,
    MissingExpiry,
    MissingStrike,
    /// A field is present but unreadable.
    Invalid,
    /// An earlier row of the same file already gave this key.
    DuplicateKey,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedRow {
    /// Line in the file; the header is line 1.
    pub line: usize,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub added: usize,
    pub updated: usize,
    pub skipped: Vec<SkippedRow>,
}

#[derive(Debug)]
struct Entry {
    instrument: Instrument,
    /// Today's APEX symbol, when one was registered.
    symbol: Option<String>,
    kite: Option<(KiteExchange, String)>,
}

#[derive(Debug, Default)]
pub struct InstrumentMaster {
    entries: Vec<Entry>,
    by_key: HashMap<InstrumentKey, InstrumentId>,
    by_symbol: HashMap<String, InstrumentId>,
    by_kite: HashMap<(KiteExchange, String), InstrumentId>,
}

fn normalise(symbol: &str) -> String {
    symbol.trim().to_ascii_uppercase()
}

impl InstrumentMaster {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Add an instrument, or replace what is known about the one with the same key.
    pub fn upsert(&mut self, instrument: Instrument) -> InstrumentId {
        if let Some(&id) = self.by_key.get(&instrument.key) {
            self.entries[id.index()].instrument = instrument;
            return id;
        }
        let id = InstrumentId(
            u32::try_from(self.entries.len()).expect("fewer than 2^32 instruments fit in memory"),
        );
        self.by_key.insert(instrument.key.clone(), id);
        self.entries.push(Entry {
            instrument,
            symbol: None,
            kite: None,
        });
        id
    }

    pub fn get(&self, id: InstrumentId) -> Option<&Instrument> {
        self.entries.get(id.index()).map(|entry| &entry.instrument)
    }

    pub fn id_of(&self, key: &InstrumentKey) -> Option<InstrumentId> {
        self.by_key.get(key).copied()
    }

    /// Register a symbol that names this instrument. The first one registered is the one
    /// [`legacy_symbol`](Self::legacy_symbol) gives back.
    pub fn add_symbol(&mut self, id: InstrumentId, symbol: &str) -> Result<(), MasterError> {
        let symbol = normalise(symbol);
        let entry = self
            .entries
            .get_mut(id.index())
            .ok_or(MasterError::UnknownInstrument)?;
        match self.by_symbol.get(&symbol) {
            Some(&other) if other != id => Err(MasterError::SymbolTaken),
            _ => {
                entry.symbol.get_or_insert_with(|| symbol.clone());
                self.by_symbol.insert(symbol, id);
                Ok(())
            }
        }
    }

    /// A registered symbol, or one whose text states the instrument.
    pub fn resolve_symbol(&self, symbol: &str, pair_venue: Option<&Venue>) -> Option<InstrumentId> {
        self.by_symbol
            .get(&normalise(symbol))
            .copied()
            .or_else(|| self.id_of(&key_from_symbol(symbol, pair_venue).ok()?))
    }

    /// Today's APEX symbol for an instrument, if it has one.
    pub fn legacy_symbol(&self, id: InstrumentId) -> Option<String> {
        let entry = self.entries.get(id.index())?;
        entry
            .symbol
            .clone()
            .or_else(|| symbol_for_key(&entry.instrument.key))
    }

    pub fn resolve_kite(
        &self,
        exchange: KiteExchange,
        tradingsymbol: &str,
    ) -> Option<InstrumentId> {
        self.by_kite
            .get(&(exchange, normalise(tradingsymbol)))
            .copied()
    }

    /// Zerodha's exchange and trading symbol, if its list gave them.
    pub fn kite_symbol(&self, id: InstrumentId) -> Option<(KiteExchange, &str)> {
        let (exchange, symbol) = self.entries.get(id.index())?.kite.as_ref()?;
        Some((*exchange, symbol.as_str()))
    }

    /// Record Zerodha's names for an instrument. The list is authoritative: a trading symbol it
    /// moves to another contract moves here too.
    fn set_kite_names(&mut self, id: InstrumentId, exchange: KiteExchange, tradingsymbol: &str) {
        let kite = (exchange, normalise(tradingsymbol));
        let symbol = exchange.apex_symbol(&kite.1);
        if let Some(previous) = self.by_kite.insert(kite.clone(), id) {
            if previous != id {
                self.entries[previous.index()].kite = None;
            }
        }
        if let Some(previous) = self.by_symbol.insert(symbol.clone(), id) {
            let entry = &mut self.entries[previous.index()];
            if previous != id && entry.symbol.as_ref() == Some(&symbol) {
                entry.symbol = None;
            }
        }
        let entry = &mut self.entries[id.index()];
        entry.kite = Some(kite);
        entry.symbol = Some(symbol);
    }

    /// Load Zerodha's instrument list (CSV with a header). Underlying, expiry, strike, tick and
    /// lot come from its columns. It states no currency or multiplier, so none are set. Rows that
    /// cannot become an instrument are reported, not guessed at.
    pub fn load_kite_csv(&mut self, csv: &str) -> Result<LoadReport, MasterError> {
        let mut lines = csv.lines();
        let header = split_csv_line(lines.next().unwrap_or_default());
        let columns = Columns::find(&header)?;
        let mut report = LoadReport::default();
        let mut seen = HashSet::new();
        for (index, line) in lines.enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let fields = split_csv_line(line);
            let outcome = columns.read(&fields).and_then(|row| {
                if self
                    .id_of(&row.instrument.key)
                    .is_some_and(|id| seen.contains(&id))
                {
                    return Err(SkipReason::DuplicateKey);
                }
                Ok(row)
            });
            match outcome {
                Ok(row) => {
                    let known = self.id_of(&row.instrument.key).is_some();
                    let id = self.upsert(row.instrument);
                    self.set_kite_names(id, row.exchange, row.tradingsymbol);
                    seen.insert(id);
                    if known {
                        report.updated += 1;
                    } else {
                        report.added += 1;
                    }
                }
                Err(reason) => report.skipped.push(SkippedRow {
                    line: index + 2,
                    reason,
                }),
            }
        }
        Ok(report)
    }
}

struct Row<'a> {
    exchange: KiteExchange,
    tradingsymbol: &'a str,
    instrument: Instrument,
}

struct Columns {
    tradingsymbol: usize,
    exchange: usize,
    instrument_type: usize,
    segment: Option<usize>,
    name: Option<usize>,
    expiry: Option<usize>,
    strike: Option<usize>,
    tick_size: Option<usize>,
    lot_size: Option<usize>,
}

impl Columns {
    fn find(header: &[String]) -> Result<Self, MasterError> {
        let find = |name: &str| header.iter().position(|column| column.trim() == name);
        let need = |name: &'static str| find(name).ok_or(MasterError::MissingColumn(name));
        Ok(Self {
            tradingsymbol: need("tradingsymbol")?,
            exchange: need("exchange")?,
            instrument_type: need("instrument_type")?,
            segment: find("segment"),
            name: find("name"),
            expiry: find("expiry"),
            strike: find("strike"),
            tick_size: find("tick_size"),
            lot_size: find("lot_size"),
        })
    }

    fn read<'a>(&self, fields: &'a [String]) -> Result<Row<'a>, SkipReason> {
        let at = |index: usize| fields.get(index).map(|f| f.trim()).unwrap_or_default();
        let optional = |index: Option<usize>| index.map(at).filter(|text| !text.is_empty());
        if optional(self.segment) == Some("INDICES") {
            return Err(SkipReason::Index);
        }
        let exchange =
            KiteExchange::from_code(at(self.exchange)).ok_or(SkipReason::UnknownExchange)?;
        let tradingsymbol = at(self.tradingsymbol);
        if tradingsymbol.is_empty() {
            return Err(SkipReason::MissingSymbol);
        }
        let name = optional(self.name);
        // A derivative's underlying is its `name`; failing that, what its symbol states.
        let underlying = || {
            name.map(str::to_string)
                .or_else(|| {
                    TradingSymbol::parse(tradingsymbol).map(|parts| parts.underlying.to_string())
                })
                .ok_or(SkipReason::MissingSymbol)
        };
        let expiry = || {
            let text = optional(self.expiry).ok_or(SkipReason::MissingExpiry)?;
            parse_date(text).ok_or(SkipReason::Invalid)
        };
        let venue = exchange.venue();
        let key = match at(self.instrument_type) {
            "EQ" => InstrumentKey::equity(venue, tradingsymbol),
            "FUT" => InstrumentKey::future(venue, &underlying()?, expiry()?),
            kind @ ("CE" | "PE") => {
                let strike = positive::<Px>(optional(self.strike), Px::is_positive)
                    .ok_or(SkipReason::MissingStrike)?;
                let right = OptionRight::from_code(kind).map_err(|_| SkipReason::Invalid)?;
                InstrumentKey::option(venue, &underlying()?, expiry()?, strike, right)
            }
            _ => return Err(SkipReason::UnknownType),
        }
        .map_err(|_| SkipReason::Invalid)?;
        Ok(Row {
            exchange,
            tradingsymbol,
            instrument: Instrument {
                name: name.map(str::to_string),
                // Kite writes 0 where it has nothing to say.
                tick_size: positive(optional(self.tick_size), Px::is_positive),
                lot_size: positive(optional(self.lot_size), Qty::is_positive),
                ..Instrument::new(key)
            },
        })
    }
}

fn positive<T: std::str::FromStr + Copy>(text: Option<&str>, test: fn(T) -> bool) -> Option<T> {
    text.and_then(|text| text.parse().ok())
        .filter(|value| test(*value))
}

/// Fields of one CSV line; quotes group and a doubled quote is a quote.
fn split_csv_line(line: &str) -> Vec<String> {
    let mut fields = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                current.push('"');
                chars.next();
            }
            '"' => quoted = !quoted,
            ',' if !quoted => fields.push(std::mem::take(&mut current)),
            _ => current.push(c),
        }
    }
    fields.push(current);
    fields
}
