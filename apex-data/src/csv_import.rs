//! Reading CSV. Everything about what a file means is stated by the caller: nothing is detected.

use crate::import::{check_bar, BarField, Read, Rows, UNNAMED};
use crate::record::{from_ns, to_ns};
use crate::{Bar, BarSize, DataError, Parsed, RowIssue, StoredBar, Time};
use apex_md::{EventKind, MdEvent, Side};
use apex_model::{Px, Qty};
use apex_refdata::InstrumentKey;
use chrono::{
    DateTime, FixedOffset, LocalResult, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone,
    Utc,
};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::Path;
use std::str::FromStr;

/// A time zone, stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Utc,
    Offset(FixedOffset),
    Named(chrono_tz::Tz),
}

impl FromStr for Zone {
    type Err = String;

    /// `UTC`, `+05:30`, or an IANA name such as `Asia/Kolkata`.
    fn from_str(text: &str) -> Result<Self, String> {
        let refuse = || format!("'{text}' is not a time zone: UTC, +05:30 or an IANA name");
        if text == "UTC" {
            return Ok(Self::Utc);
        }
        if text.starts_with(['+', '-']) {
            let shaped = text.len() == 6
                && text.bytes().enumerate().skip(1).all(|(at, b)| match at {
                    3 => b == b':',
                    _ => b.is_ascii_digit(),
                });
            if !shaped {
                return Err(refuse());
            }
            let hours: i32 = text[1..3].parse().map_err(|_| refuse())?;
            let minutes: i32 = text[4..6].parse().map_err(|_| refuse())?;
            let sign = if text.starts_with('-') { -1 } else { 1 };
            return (minutes < 60)
                .then(|| FixedOffset::east_opt(sign * (hours * 3_600 + minutes * 60)))
                .flatten()
                .map(Self::Offset)
                .ok_or_else(refuse);
        }
        text.parse().map(Self::Named).map_err(|_| refuse())
    }
}

impl fmt::Display for Zone {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Utc => f.write_str("UTC"),
            Self::Offset(offset) => offset.fmt(f),
            Self::Named(zone) => f.write_str(zone.name()),
        }
    }
}

/// How a time is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimeFormat {
    EpochSeconds,
    EpochMillis,
    EpochMicros,
    EpochNanos,
    Rfc3339,
    /// A `chrono` pattern, such as `%Y-%m-%d %H:%M:%S`.
    Pattern(String),
}

/// The letters of a pattern's `%` specifiers, without their padding and width marks.
fn specifiers(pattern: &str) -> Vec<char> {
    let mut found = Vec::new();
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '%' {
            let letter = chars.find(|c| !matches!(c, '-' | '_' | ':' | '#' | '.' | '0'..='9'));
            found.extend(letter);
        }
    }
    found
}

impl FromStr for TimeFormat {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        Ok(match text {
            "epoch-s" => Self::EpochSeconds,
            "epoch-ms" => Self::EpochMillis,
            "epoch-us" => Self::EpochMicros,
            "epoch-ns" => Self::EpochNanos,
            "rfc3339" => Self::Rfc3339,
            pattern => {
                let found = specifiers(pattern);
                if found.contains(&'Z') {
                    return Err("%Z names a zone without saying its offset; state the zone".into());
                }
                if found.contains(&'s') {
                    return Err("use epoch-s for seconds since 1970".into());
                }
                if found.is_empty() {
                    return Err(format!(
                        "'{pattern}' is not a time format: epoch-s, epoch-ms, epoch-us, \
                         epoch-ns, rfc3339 or a pattern with % specifiers"
                    ));
                }
                Self::Pattern(pattern.into())
            }
        })
    }
}

/// What to do with a local time that happens twice. One that never happens is always refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AmbiguousTime {
    #[default]
    Refuse,
    Earliest,
    Latest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimeSpec {
    /// Joined with a space if there are several.
    pub columns: Vec<String>,
    pub format: TimeFormat,
    /// Required for a pattern without an offset; forbidden otherwise.
    pub zone: Option<Zone>,
    pub ambiguous: AmbiguousTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstrumentFrom {
    /// The whole file is one instrument.
    Key(InstrumentKey),
    /// A column of instrument keys.
    Column(String),
}

/// Which end of an intraday bar its time names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stamp {
    Open,
    Close,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarTiming {
    Intraday {
        size: BarSize,
        stamp: Stamp,
    },
    /// The time names a date; these are the session's local hours.
    Daily {
        open: NaiveTime,
        close: NaiveTime,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BarColumns {
    pub open: String,
    pub high: String,
    pub low: String,
    pub close: String,
    /// `None` if the file has no volume.
    pub volume: Option<String>,
}

/// The aggressor of a trade, and the words the file uses for it. An empty cell is unknown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SideColumn {
    pub column: String,
    pub buy: String,
    pub sell: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Layout {
    Bars {
        timing: BarTiming,
        columns: BarColumns,
    },
    Trades {
        price: String,
        qty: String,
        side: Option<SideColumn>,
    },
    Quotes {
        bid: String,
        ask: String,
        bid_qty: Option<String>,
        ask_qty: Option<String>,
    },
}

/// Everything needed to read a CSV file with a header row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CsvSpec {
    pub instrument: InstrumentFrom,
    pub time: TimeSpec,
    pub layout: Layout,
    pub delimiter: u8,
    /// Sort rows that are out of time order instead of refusing the file.
    pub sort: bool,
}

impl CsvSpec {
    /// Comma separated, and refusing rows out of order.
    pub fn new(instrument: InstrumentFrom, time: TimeSpec, layout: Layout) -> Self {
        Self {
            instrument,
            time,
            layout,
            delimiter: b',',
            sort: false,
        }
    }

    /// Whether the parts of the description fit together.
    fn check(&self) -> Result<(), String> {
        if self.time.columns.is_empty() {
            return Err("name the time column".into());
        }
        let (has_offset, has_time) = match &self.time.format {
            TimeFormat::Pattern(pattern) => {
                let found = specifiers(pattern);
                let offset = found.iter().any(|c| matches!(c, 'z' | '+'));
                let time = found.iter().any(|c| "HkIlTRXrcpP+".contains(*c));
                (offset, time)
            }
            _ => (true, true),
        };
        match (has_offset, self.time.zone) {
            (false, None) => return Err("these times are local: state their time zone".into()),
            (true, Some(zone)) => {
                return Err(format!(
                    "these times already say where they are; the time zone {zone} must not be given"
                ))
            }
            _ => {}
        }
        let daily = matches!(
            self.layout,
            Layout::Bars {
                timing: BarTiming::Daily { .. },
                ..
            }
        );
        match self.layout {
            Layout::Bars {
                timing: BarTiming::Daily { open, close },
                ..
            } => {
                if has_time {
                    return Err("daily bars take a time format that names a date only".into());
                }
                if close <= open {
                    return Err("a session closes after it opens, on the same day".into());
                }
            }
            Layout::Bars {
                timing:
                    BarTiming::Intraday {
                        size: BarSize::Day, ..
                    },
                ..
            } => return Err("daily bars take a session, not a stamp".into()),
            _ => {}
        }
        if !daily && !has_time {
            return Err("the time format names no time of day".into());
        }
        Ok(())
    }

    /// Every column the description names, once for each use.
    fn named(&self) -> Vec<&str> {
        let mut named: Vec<&str> = self.time.columns.iter().map(String::as_str).collect();
        if let InstrumentFrom::Column(column) = &self.instrument {
            named.push(column);
        }
        match &self.layout {
            Layout::Bars { columns, .. } => {
                named.extend([
                    columns.open.as_str(),
                    &columns.high,
                    &columns.low,
                    &columns.close,
                ]);
                named.extend(columns.volume.as_deref());
            }
            Layout::Trades { price, qty, side } => {
                named.extend([price.as_str(), qty]);
                named.extend(side.as_ref().map(|side| side.column.as_str()));
            }
            Layout::Quotes {
                bid,
                ask,
                bid_qty,
                ask_qty,
            } => {
                named.extend([bid.as_str(), ask]);
                named.extend(bid_qty.as_deref());
                named.extend(ask_qty.as_deref());
            }
        }
        named
    }
}

/// A rejection of one row: the column at fault, if one is, and why.
type Fault = (Option<String>, String);

fn fault(column: &str, reason: impl Into<String>) -> Fault {
    (Some(column.into()), reason.into())
}

struct Columns<'a> {
    at: HashMap<&'a str, usize>,
}

struct Line<'a> {
    columns: &'a Columns<'a>,
    record: &'a csv::StringRecord,
}

impl Line<'_> {
    fn text(&self, column: &str) -> &str {
        self.record.get(self.columns.at[column]).unwrap_or_default()
    }

    fn present(&self, column: &str) -> Result<&str, Fault> {
        match self.text(column) {
            "" => Err(fault(column, "the value is missing")),
            text => Ok(text),
        }
    }

    fn number<T: FromStr<Err = apex_model::ParseFixedError>>(
        &self,
        column: &str,
    ) -> Result<T, Fault> {
        let text = self.present(column)?;
        text.parse()
            .map_err(|e| fault(column, format!("'{text}': {e}")))
    }

    fn optional<T: FromStr<Err = apex_model::ParseFixedError>>(
        &self,
        column: &str,
    ) -> Result<Option<T>, Fault> {
        match self.text(column) {
            "" => Ok(None),
            _ => self.number(column).map(Some),
        }
    }

    fn price(&self, column: &str) -> Result<Px, Fault> {
        positive(column, self.number(column)?)
    }
}

fn positive(column: &str, price: Px) -> Result<Px, Fault> {
    if price.is_positive() {
        Ok(price)
    } else {
        Err(fault(column, "a price must be positive"))
    }
}

fn epoch(text: &str, unit_ns: i128) -> Result<Time, String> {
    let digits = text.strip_prefix('-').unwrap_or(text);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(format!("'{text}' is not a whole number"));
    }
    text.parse::<i128>()
        .ok()
        .and_then(|n| n.checked_mul(unit_ns))
        .and_then(|ns| u64::try_from(ns).ok())
        .filter(|ns| i64::try_from(*ns).is_ok())
        .map(from_ns)
        .ok_or_else(|| "the time is before 1970 or after 2262".into())
}

fn in_zone<Z: TimeZone>(
    zone: Z,
    local: NaiveDateTime,
    policy: AmbiguousTime,
) -> Result<Time, String> {
    let utc = |time: DateTime<Z>| time.with_timezone(&Utc);
    match zone.from_local_datetime(&local) {
        LocalResult::Single(time) => Ok(utc(time)),
        LocalResult::Ambiguous(one, other) => {
            let (one, other) = (utc(one), utc(other));
            match policy {
                AmbiguousTime::Refuse => Err(format!(
                    "{local} happens twice there; choose the earliest or the latest"
                )),
                AmbiguousTime::Earliest => Ok(one.min(other)),
                AmbiguousTime::Latest => Ok(one.max(other)),
            }
        }
        LocalResult::None => Err(format!(
            "{local} does not exist there: the clocks jump over it"
        )),
    }
}

impl TimeSpec {
    fn resolve(&self, local: NaiveDateTime) -> Result<Time, String> {
        match self.zone {
            Some(Zone::Utc) => Ok(local.and_utc()),
            Some(Zone::Offset(offset)) => in_zone(offset, local, self.ambiguous),
            Some(Zone::Named(zone)) => in_zone(zone, local, self.ambiguous),
            None => Err("these times are local and no zone was given".into()),
        }
    }

    fn instant(&self, text: &str) -> Result<Time, String> {
        let unreadable = |e: chrono::ParseError| format!("'{text}' does not fit the format: {e}");
        let time = match &self.format {
            TimeFormat::EpochSeconds => epoch(text, 1_000_000_000)?,
            TimeFormat::EpochMillis => epoch(text, 1_000_000)?,
            TimeFormat::EpochMicros => epoch(text, 1_000)?,
            TimeFormat::EpochNanos => epoch(text, 1)?,
            TimeFormat::Rfc3339 => DateTime::parse_from_rfc3339(text)
                .map_err(unreadable)?
                .with_timezone(&Utc),
            TimeFormat::Pattern(pattern) if self.zone.is_none() => {
                DateTime::parse_from_str(text, pattern)
                    .map_err(unreadable)?
                    .with_timezone(&Utc)
            }
            TimeFormat::Pattern(pattern) => {
                self.resolve(NaiveDateTime::parse_from_str(text, pattern).map_err(unreadable)?)?
            }
        };
        // Zero stands for "no time" in an event, so the first instant of 1970 cannot be held.
        match to_ns(time) {
            Some(ns) if ns > 0 => Ok(time),
            _ => Err("the time is before 1970 or after 2262".into()),
        }
    }

    fn text(&self, line: &Line<'_>) -> Result<String, Fault> {
        let parts = self
            .columns
            .iter()
            .map(|column| line.present(column))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(parts.join(" "))
    }

    fn read(&self, line: &Line<'_>) -> Result<Time, Fault> {
        let text = self.text(line)?;
        self.instant(&text)
            .map_err(|reason| fault(&self.columns[0], reason))
    }

    /// The open and close of the session on the date a line names.
    fn session(
        &self,
        line: &Line<'_>,
        open: NaiveTime,
        close: NaiveTime,
    ) -> Result<(Time, Time), Fault> {
        let text = self.text(line)?;
        let refuse = |reason: String| fault(&self.columns[0], reason);
        let TimeFormat::Pattern(pattern) = &self.format else {
            return Err(refuse("daily bars need a date".into()));
        };
        let date = NaiveDate::parse_from_str(&text, pattern)
            .map_err(|e| refuse(format!("'{text}' does not fit the format: {e}")))?;
        let at = |time| self.resolve(date.and_time(time)).map_err(refuse);
        Ok((at(open)?, at(close)?))
    }
}

/// One accepted row.
enum Row {
    Bar(StoredBar),
    Trade(InstrumentKey, MdEvent),
    Quote(InstrumentKey, [MdEvent; 2]),
}

impl Row {
    fn at(&self) -> (&InstrumentKey, Time) {
        let event = |event: &MdEvent| from_ns(event.exchange_ts_ns().unwrap_or(0));
        match self {
            Self::Bar(bar) => (&bar.instrument, bar.bar.open_time),
            Self::Trade(key, trade) => (key, event(trade)),
            Self::Quote(key, quote) => (key, event(&quote[0])),
        }
    }
}

fn instrument(spec: &CsvSpec, line: &Line<'_>) -> Result<InstrumentKey, Fault> {
    match &spec.instrument {
        InstrumentFrom::Key(key) => Ok(key.clone()),
        InstrumentFrom::Column(column) => {
            let text = line.present(column)?;
            text.parse()
                .map_err(|e| fault(column, format!("'{text}': {e}")))
        }
    }
}

fn bar_row(
    spec: &CsvSpec,
    line: &Line<'_>,
    key: InstrumentKey,
    timing: BarTiming,
    columns: &BarColumns,
) -> Result<Row, Fault> {
    let (size, open_time, close_time) = match timing {
        BarTiming::Intraday { size, stamp } => {
            let seconds = match size {
                BarSize::Seconds(seconds) => seconds,
                BarSize::Day => return Err((None, "daily bars take a session".into())),
            };
            let length = TimeDelta::seconds(seconds.into());
            let time = spec.time.read(line)?;
            match stamp {
                Stamp::Open => (size, time, time + length),
                Stamp::Close => (size, time - length, time),
            }
        }
        BarTiming::Daily { open, close } => {
            let (open, close) = spec.time.session(line, open, close)?;
            (BarSize::Day, open, close)
        }
    };
    let bar = Bar {
        open_time,
        close_time,
        open: line.number(&columns.open)?,
        high: line.number(&columns.high)?,
        low: line.number(&columns.low)?,
        close: line.number(&columns.close)?,
        volume: match &columns.volume {
            Some(column) => Some(line.number(column)?),
            None => None,
        },
    };
    check_bar(&bar).map_err(|(field, reason)| {
        let column = match field {
            BarField::Time => spec.time.columns.first(),
            BarField::Open => Some(&columns.open),
            BarField::High => Some(&columns.high),
            BarField::Low => Some(&columns.low),
            BarField::Close => Some(&columns.close),
            BarField::Volume => columns.volume.as_ref(),
        };
        (column.cloned(), reason.to_string())
    })?;
    Ok(Row::Bar(StoredBar {
        instrument: key,
        size,
        bar,
    }))
}

fn quantity(column: &str, qty: Option<Qty>) -> Result<Option<Qty>, Fault> {
    match qty {
        Some(qty) if qty.is_negative() => Err(fault(column, "a quantity cannot be negative")),
        qty => Ok(qty),
    }
}

fn row(spec: &CsvSpec, line: &Line<'_>) -> Result<Row, Fault> {
    let key = instrument(spec, line)?;
    let at = |time: Time| to_ns(time).unwrap_or(0);
    match &spec.layout {
        Layout::Bars { timing, columns } => bar_row(spec, line, key, *timing, columns),
        Layout::Trades { price, qty, side } => {
            let time = spec.time.read(line)?;
            let aggressor = match side {
                None => Side::Unknown,
                Some(side) => match line.text(&side.column) {
                    "" => Side::Unknown,
                    text if text == side.buy => Side::Bid,
                    text if text == side.sell => Side::Ask,
                    text => {
                        let reason =
                            format!("'{text}' is neither '{}' nor '{}'", side.buy, side.sell);
                        return Err(fault(&side.column, reason));
                    }
                },
            };
            let price = line.price(price)?;
            let size: Qty = line.number(qty)?;
            if !size.is_positive() {
                return Err(fault(qty, "a trade has a positive quantity"));
            }
            let trade =
                MdEvent::trade(UNNAMED, 0, aggressor, price, size).with_exchange_ts(at(time));
            Ok(Row::Trade(key, trade))
        }
        Layout::Quotes {
            bid,
            ask,
            bid_qty,
            ask_qty,
        } => {
            let time = spec.time.read(line)?;
            let side = |kind, column: &str, size: &Option<String>| -> Result<MdEvent, Fault> {
                let mut event = MdEvent::new(kind, UNNAMED, 0).with_exchange_ts(at(time));
                let price = line.optional::<Px>(column)?;
                let size = match size {
                    Some(size) => quantity(size, line.optional(size)?)?,
                    None => None,
                };
                match price {
                    Some(price) => {
                        event = event.with_price(positive(column, price)?);
                        if let Some(size) = size {
                            event = event.with_qty(size);
                        }
                    }
                    None if size.is_some() => {
                        return Err(fault(column, "there is a quantity without a price"))
                    }
                    None => {}
                }
                Ok(event)
            };
            let bid_event = side(EventKind::BestBid, bid, bid_qty)?;
            let ask_event = side(EventKind::BestAsk, ask, ask_qty)?;
            if bid_event.price().is_none() && ask_event.price().is_none() {
                return Err((None, "there is neither a bid nor an ask".into()));
            }
            Ok(Row::Quote(key, [bid_event.more_follows(), ask_event]))
        }
    }
}

/// Counts of what is worth saying about the accepted rows.
#[derive(Default)]
struct Notes {
    no_bid: u64,
    no_ask: u64,
    crossed: u64,
    identical: u64,
    trades: HashSet<(InstrumentKey, u64, u8, i128, i128)>,
}

impl Notes {
    fn see(&mut self, row: &Row) {
        match row {
            Row::Bar(_) => {}
            Row::Trade(key, trade) => {
                let same = (
                    key.clone(),
                    trade.exchange_ts_ns().unwrap_or(0),
                    trade.side() as u8,
                    trade.price().map_or(0, Px::raw),
                    trade.qty().map_or(0, Qty::raw),
                );
                self.identical += u64::from(!self.trades.insert(same));
            }
            Row::Quote(_, [bid, ask]) => match (bid.price(), ask.price()) {
                (None, _) => self.no_bid += 1,
                (_, None) => self.no_ask += 1,
                (Some(bid), Some(ask)) => self.crossed += u64::from(bid >= ask),
            },
        }
    }

    fn warnings(&self) -> Vec<String> {
        [
            (self.no_bid, "rows have no bid; that side is left unknown"),
            (self.no_ask, "rows have no ask; that side is left unknown"),
            (self.crossed, "quotes are locked or crossed"),
            (
                self.identical,
                "trades are identical to an earlier row; all are kept",
            ),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, what)| format!("{count} {what}"))
        .collect()
    }
}

/// Read a CSV file as `spec` describes it. A description that does not fit the file is an error;
/// rows that cannot be taken are listed in the report.
pub fn read_csv(path: &Path, spec: &CsvSpec) -> Result<Parsed, DataError> {
    spec.check().map_err(DataError::Invalid)?;
    let bytes = std::fs::read(path)?;
    let text = bytes.strip_prefix("\u{feff}".as_bytes()).unwrap_or(&bytes);
    let mut reader = csv::ReaderBuilder::new()
        .delimiter(spec.delimiter)
        .trim(csv::Trim::All)
        .from_reader(text);
    let header = reader
        .headers()
        .map_err(|e| DataError::Invalid(format!("the header row: {e}")))?
        .clone();

    let named = spec.named();
    let mut columns = Columns { at: HashMap::new() };
    let mut used = HashSet::new();
    for &name in &named {
        let mut found = header.iter().enumerate().filter(|(_, h)| *h == name);
        let Some((at, _)) = found.next() else {
            return Err(DataError::Invalid(format!(
                "the file has no column '{name}'"
            )));
        };
        if found.next().is_some() {
            return Err(DataError::Invalid(format!(
                "the file has the column '{name}' twice"
            )));
        }
        if !used.insert(at) {
            return Err(DataError::Invalid(format!(
                "the column '{name}' is given two meanings"
            )));
        }
        columns.at.insert(name, at);
    }
    let unused_columns = header
        .iter()
        .enumerate()
        .filter(|(at, _)| !used.contains(at))
        .map(|(_, name)| name.to_string())
        .collect();

    let mut accepted: Vec<(u64, Row)> = Vec::new();
    let mut issues = Vec::new();
    let mut notes = Notes::default();
    let mut record = csv::StringRecord::new();
    loop {
        match reader.read_record(&mut record) {
            Ok(false) => break,
            Ok(true) => {
                let number = record.position().map_or(0, csv::Position::line);
                let line = Line {
                    columns: &columns,
                    record: &record,
                };
                match row(spec, &line) {
                    Ok(row) => {
                        notes.see(&row);
                        accepted.push((number, row));
                    }
                    Err((column, reason)) => issues.push(RowIssue {
                        line: number,
                        column,
                        reason,
                    }),
                }
            }
            Err(error) => match error.kind() {
                csv::ErrorKind::UnequalLengths { .. } | csv::ErrorKind::Utf8 { .. } => {
                    issues.push(RowIssue {
                        line: error.position().map_or(0, csv::Position::line),
                        column: None,
                        reason: error.to_string(),
                    })
                }
                _ => return Err(DataError::Invalid(error.to_string())),
            },
        }
    }

    let mut latest: HashMap<InstrumentKey, Time> = HashMap::new();
    let mut late = (0u64, 0u64);
    for (number, row) in &accepted {
        let (key, time) = row.at();
        match latest.get_mut(key) {
            Some(last) if time < *last => {
                late.0 += 1;
                if late.1 == 0 {
                    late.1 = *number;
                }
            }
            Some(last) => *last = time,
            None => {
                latest.insert(key.clone(), time);
            }
        }
    }
    let mut warnings = notes.warnings();
    let mut refusals = Vec::new();
    if late.0 > 0 {
        if spec.sort {
            warnings.push(format!(
                "{} rows were out of time order and were sorted",
                late.0
            ));
        } else {
            refusals.push(format!(
                "{} rows are earlier than a row before them for the same instrument, the first \
                 at line {}; choose to sort them",
                late.0, late.1
            ));
        }
    }
    // Ticks are stored in time order, across instruments too. Bars keep the file's order unless
    // sorting was chosen.
    if spec.sort || !matches!(spec.layout, Layout::Bars { .. }) {
        accepted.sort_by_key(|(_, row)| row.at().1);
    }

    let count = accepted.len() as u64;
    let rows = match spec.layout {
        Layout::Bars { .. } => Rows::Bars(
            accepted
                .into_iter()
                .filter_map(|(number, row)| match row {
                    Row::Bar(bar) => Some((number, bar)),
                    _ => None,
                })
                .collect(),
        ),
        _ => Rows::Events(
            accepted
                .into_iter()
                .flat_map(|(_, row)| match row {
                    Row::Trade(key, trade) => vec![(key, trade)],
                    Row::Quote(key, [bid, ask]) => vec![(key.clone(), bid), (key, ask)],
                    Row::Bar(_) => Vec::new(),
                })
                .collect(),
        ),
    };
    let settings = format!("{spec:?}");
    let read = Read {
        rows,
        accepted: count,
        issues,
        warnings,
        unused_columns,
        refusals,
    };
    Ok(Parsed::new(path, &bytes, settings, read))
}
