//! Parquet for research. Values are exact: prices and quantities are decimal(38,12), times are
//! nanoseconds UTC. Only files with APEX's two schemas are read back, and never adjusted ones.

use crate::import::{check_bar, file_name, Read, Rows, UNNAMED};
use crate::names::{event_kind, event_kind_name, side, side_name};
use crate::record::{from_ns, to_ns};
use crate::{
    Adjustment, Bar, BarSize, Content, DataError, Parsed, RowIssue, Store, StoredBar, Unfinished,
    Window,
};
use apex_md::MdEvent;
use apex_model::{Px, Qty};
use apex_refdata::{InstrumentId, InstrumentKey};
use bytes::Bytes;
use parquet::basic::Compression;
use parquet::column::reader::get_typed_column_reader;
use parquet::data_type::{
    BoolType, ByteArray, ByteArrayType, DataType, FixedLenByteArray, FixedLenByteArrayType,
    Int64Type,
};
use parquet::errors::ParquetError;
use parquet::file::metadata::KeyValue;
use parquet::file::properties::WriterProperties;
use parquet::file::reader::{FileReader, RowGroupReader, SerializedFileReader};
use parquet::file::writer::{SerializedFileWriter, SerializedRowGroupWriter};
use parquet::schema::parser::parse_message_type;
use parquet::schema::types::{ColumnDescriptor, SchemaDescriptor};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

const SCHEMA_KEY: &str = "apex.schema";
const SOURCE_KEY: &str = "apex.source";
const ADJUSTMENT_KEY: &str = "apex.adjustment";

const BARS: &str = "apex.bars.v1";
const BARS_SCHEMA: &str = "message apex_bars {
    required binary instrument (STRING);
    required binary interval (STRING);
    required int64 open_time (TIMESTAMP(NANOS,true));
    required int64 close_time (TIMESTAMP(NANOS,true));
    required fixed_len_byte_array(16) open (DECIMAL(38,12));
    required fixed_len_byte_array(16) high (DECIMAL(38,12));
    required fixed_len_byte_array(16) low (DECIMAL(38,12));
    required fixed_len_byte_array(16) close (DECIMAL(38,12));
    optional fixed_len_byte_array(16) volume (DECIMAL(38,12));
}";

const EVENTS: &str = "apex.events.v1";
const EVENTS_SCHEMA: &str = "message apex_events {
    required binary instrument (STRING);
    required binary kind (STRING);
    required binary side (STRING);
    optional fixed_len_byte_array(16) price (DECIMAL(38,12));
    optional fixed_len_byte_array(16) qty (DECIMAL(38,12));
    optional int64 exchange_ts (TIMESTAMP(NANOS,true));
    optional int64 recv_ts (TIMESTAMP(NANOS,true));
    required int64 seq (INTEGER(64,false));
    required boolean end_of_batch;
}";

/// Rows in one row group.
const GROUP: usize = 65_536;
/// The first magnitude decimal(38) cannot hold.
const TOO_LARGE: u128 = 10u128.pow(38);

#[derive(Debug, Clone, Default)]
pub struct ExportQuery {
    pub instrument: Option<InstrumentKey>,
    /// Of bars.
    pub size: Option<BarSize>,
    pub window: Window,
    /// Corporate actions to apply. The file is marked, and cannot be imported again.
    pub adjustment: Option<Adjustment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub rows: u64,
    pub schema: &'static str,
    pub unfinished: Option<Unfinished>,
}

fn parquet_error(error: ParquetError) -> DataError {
    DataError::Invalid(format!("parquet: {error}"))
}

fn decimal(raw: i128) -> Result<FixedLenByteArray, DataError> {
    if raw.unsigned_abs() >= TOO_LARGE {
        return Err(DataError::Invalid(
            "a price or quantity is too large for decimal(38,12)".into(),
        ));
    }
    Ok(FixedLenByteArray::from(ByteArray::from(
        raw.to_be_bytes().to_vec(),
    )))
}

fn timestamp(ns: u64) -> Result<i64, DataError> {
    i64::try_from(ns)
        .map_err(|_| DataError::Invalid("a time after 2262 cannot be held in Parquet".into()))
}

fn text(value: impl Into<String>) -> ByteArray {
    ByteArray::from(value.into().into_bytes())
}

/// The columns of a bar file, one vector each.
#[derive(Default)]
struct BarColumns {
    instrument: Vec<Option<ByteArray>>,
    interval: Vec<Option<ByteArray>>,
    open_time: Vec<Option<i64>>,
    close_time: Vec<Option<i64>>,
    prices: [Vec<Option<FixedLenByteArray>>; 4],
    volume: Vec<Option<FixedLenByteArray>>,
}

impl BarColumns {
    fn push(&mut self, row: &StoredBar) -> Result<(), DataError> {
        let bar = &row.bar;
        let time = |time| {
            to_ns(time)
                .ok_or_else(|| DataError::Invalid("a bar's time cannot be exported".into()))
                .and_then(timestamp)
        };
        self.instrument.push(Some(text(row.instrument.to_string())));
        self.interval.push(Some(text(row.size.to_string())));
        self.open_time.push(Some(time(bar.open_time)?));
        self.close_time.push(Some(time(bar.close_time)?));
        for (column, price) in self
            .prices
            .iter_mut()
            .zip([bar.open, bar.high, bar.low, bar.close])
        {
            column.push(Some(decimal(price.raw())?));
        }
        self.volume
            .push(bar.volume.map(|v| decimal(v.raw())).transpose()?);
        Ok(())
    }
}

#[derive(Default)]
struct EventColumns {
    instrument: Vec<Option<ByteArray>>,
    kind: Vec<Option<ByteArray>>,
    side: Vec<Option<ByteArray>>,
    price: Vec<Option<FixedLenByteArray>>,
    qty: Vec<Option<FixedLenByteArray>>,
    exchange_ts: Vec<Option<i64>>,
    recv_ts: Vec<Option<i64>>,
    seq: Vec<Option<i64>>,
    end_of_batch: Vec<Option<bool>>,
}

impl EventColumns {
    fn push(&mut self, key: &InstrumentKey, event: &MdEvent) -> Result<(), DataError> {
        self.instrument.push(Some(text(key.to_string())));
        self.kind.push(Some(text(event_kind_name(event.kind()))));
        self.side.push(Some(text(side_name(event.side()))));
        self.price
            .push(event.price().map(|p| decimal(p.raw())).transpose()?);
        self.qty
            .push(event.qty().map(|q| decimal(q.raw())).transpose()?);
        self.exchange_ts
            .push(event.exchange_ts_ns().map(timestamp).transpose()?);
        let received = Some(event.recv_ts_ns()).filter(|ns| *ns != 0);
        self.recv_ts.push(received.map(timestamp).transpose()?);
        // Unsigned in the file: the bits are carried over.
        self.seq.push(Some(event.seq() as i64));
        self.end_of_batch.push(Some(event.is_end_of_batch()));
        Ok(())
    }
}

fn write_column<T: DataType>(
    group: &mut SerializedRowGroupWriter<'_, &mut Vec<u8>>,
    rows: &[Option<T::T>],
) -> Result<(), DataError> {
    let mut column = group
        .next_column()
        .map_err(parquet_error)?
        .ok_or_else(|| DataError::Invalid("parquet: more data than columns".into()))?;
    let values: Vec<T::T> = rows.iter().flatten().cloned().collect();
    let levels: Vec<i16> = rows.iter().map(|row| i16::from(row.is_some())).collect();
    let writer = column.typed::<T>();
    let optional = writer.get_descriptor().max_def_level() > 0;
    writer
        .write_batch(&values, optional.then_some(&levels[..]), None)
        .map_err(parquet_error)?;
    column.close().map_err(parquet_error)
}

/// A whole file in memory.
fn encode(
    schema: &str,
    metadata: Vec<(&str, String)>,
    rows: usize,
    mut group: impl FnMut(
        &mut SerializedRowGroupWriter<'_, &mut Vec<u8>>,
        std::ops::Range<usize>,
    ) -> Result<(), DataError>,
) -> Result<Vec<u8>, DataError> {
    let schema = Arc::new(parse_message_type(schema).map_err(parquet_error)?);
    let metadata = metadata
        .into_iter()
        .map(|(key, value)| KeyValue::new(key.to_string(), value))
        .collect();
    let properties = WriterProperties::builder()
        .set_compression(Compression::SNAPPY)
        .set_key_value_metadata(Some(metadata))
        .build();
    let mut bytes = Vec::new();
    let mut writer = SerializedFileWriter::new(&mut bytes, schema, Arc::new(properties))
        .map_err(parquet_error)?;
    for start in (0..rows).step_by(GROUP) {
        let mut next = writer.next_row_group().map_err(parquet_error)?;
        group(&mut next, start..rows.min(start + GROUP))?;
        next.close().map_err(parquet_error)?;
    }
    writer.close().map_err(parquet_error)?;
    Ok(bytes)
}

/// Write a new file; one that is there already is left alone.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), DataError> {
    let mut file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    if written.is_err() {
        // Ours, just made, and not whole.
        let _ = std::fs::remove_file(path);
    }
    Ok(written?)
}

impl Store {
    /// Write what `source` holds, as `query` asks, to a new Parquet file.
    pub fn export_parquet(
        &self,
        source: &str,
        query: &ExportQuery,
        path: &Path,
    ) -> Result<ExportReport, DataError> {
        let (holds, _) = self.verify(source)?;
        let mut metadata = vec![(SOURCE_KEY, source.to_string())];
        if let Some(adjustment) = &query.adjustment {
            metadata.push((ADJUSTMENT_KEY, adjustment.describe()));
        }
        let (bytes, report) = if holds.1 == Content::Bars {
            let instrument = query.instrument.as_ref();
            let mut rows = self.read_bars(source, instrument, query.size, &query.window)?;
            if let Some(adjustment) = &query.adjustment {
                adjustment.bars(&mut rows)?;
            }
            let mut columns = BarColumns::default();
            for row in &rows {
                columns.push(row)?;
            }
            metadata.push((SCHEMA_KEY, BARS.into()));
            let bytes = encode(BARS_SCHEMA, metadata, rows.len(), |group, range| {
                write_column::<ByteArrayType>(group, &columns.instrument[range.clone()])?;
                write_column::<ByteArrayType>(group, &columns.interval[range.clone()])?;
                write_column::<Int64Type>(group, &columns.open_time[range.clone()])?;
                write_column::<Int64Type>(group, &columns.close_time[range.clone()])?;
                for price in &columns.prices {
                    write_column::<FixedLenByteArrayType>(group, &price[range.clone()])?;
                }
                write_column::<FixedLenByteArrayType>(group, &columns.volume[range])
            })?;
            let report = ExportReport {
                rows: rows.len() as u64,
                schema: BARS,
                unfinished: None,
            };
            (bytes, report)
        } else {
            if query.size.is_some() {
                return Err(DataError::Invalid(format!(
                    "'{source}' holds events, which have no bar size"
                )));
            }
            let mut columns = EventColumns::default();
            let mut failed = None;
            let wanted = |key: &InstrumentKey| {
                query
                    .instrument
                    .as_ref()
                    .is_none_or(|wanted| wanted == key)
                    .then_some(InstrumentId(0))
            };
            let replayed = self.replay_events(source, &query.window, wanted, |key, event| {
                if failed.is_some() {
                    return;
                }
                let adjusted = match &query.adjustment {
                    Some(adjustment) => adjustment.event(key, event),
                    None => Ok(*event),
                };
                failed = adjusted.and_then(|event| columns.push(key, &event)).err();
            })?;
            if let Some(error) = failed {
                return Err(error);
            }
            metadata.push((SCHEMA_KEY, EVENTS.into()));
            let rows = columns.seq.len();
            let bytes = encode(EVENTS_SCHEMA, metadata, rows, |group, range| {
                write_column::<ByteArrayType>(group, &columns.instrument[range.clone()])?;
                write_column::<ByteArrayType>(group, &columns.kind[range.clone()])?;
                write_column::<ByteArrayType>(group, &columns.side[range.clone()])?;
                write_column::<FixedLenByteArrayType>(group, &columns.price[range.clone()])?;
                write_column::<FixedLenByteArrayType>(group, &columns.qty[range.clone()])?;
                write_column::<Int64Type>(group, &columns.exchange_ts[range.clone()])?;
                write_column::<Int64Type>(group, &columns.recv_ts[range.clone()])?;
                write_column::<Int64Type>(group, &columns.seq[range.clone()])?;
                write_column::<BoolType>(group, &columns.end_of_batch[range])
            })?;
            let report = ExportReport {
                rows: rows as u64,
                schema: EVENTS,
                unfinished: replayed.unfinished,
            };
            (bytes, report)
        };
        write_new(path, &bytes)?;
        Ok(report)
    }
}

/// The names, types and optionality of a schema's columns.
fn shape(columns: &[Arc<ColumnDescriptor>]) -> Vec<String> {
    columns
        .iter()
        .map(|column| {
            format!(
                "{} {:?} {:?} {} {}",
                column.path().string(),
                column.physical_type(),
                column.logical_type_ref(),
                column.type_length(),
                column.max_def_level()
            )
        })
        .collect()
}

fn read_column<T: DataType>(
    group: &dyn RowGroupReader,
    index: usize,
    rows: usize,
    into: &mut Vec<Option<T::T>>,
) -> Result<(), DataError> {
    let reader = group.get_column_reader(index).map_err(parquet_error)?;
    let mut reader = get_typed_column_reader::<T>(reader);
    let optional = group
        .metadata()
        .column(index)
        .column_descr()
        .max_def_level()
        > 0;
    let mut values = Vec::new();
    let mut levels = Vec::new();
    let mut done = 0;
    while done < rows {
        let (records, _, _) = reader
            .read_records(rows - done, Some(&mut levels), None, &mut values)
            .map_err(parquet_error)?;
        if records == 0 {
            break;
        }
        done += records;
    }
    let short = || DataError::Invalid("parquet: a column is shorter than the row group".into());
    if done != rows {
        return Err(short());
    }
    let mut values = values.into_iter();
    for row in 0..rows {
        let present = !optional || levels.get(row) == Some(&1);
        into.push(match present {
            true => Some(values.next().ok_or_else(short)?),
            false => None,
        });
    }
    Ok(())
}

/// A required value of a column that has been checked to be required.
fn required<T>(value: &Option<T>) -> Result<&T, (&'static str, String)> {
    value
        .as_ref()
        .ok_or(("row", "a required value is missing".into()))
}

type Fault = (&'static str, String);

fn word<'a>(column: &'static str, value: &'a Option<ByteArray>) -> Result<&'a str, Fault> {
    required(value)?
        .as_utf8()
        .map_err(|_| (column, "it is not UTF-8".into()))
}

fn key(value: &Option<ByteArray>) -> Result<InstrumentKey, Fault> {
    let text = word("instrument", value)?;
    text.parse()
        .map_err(|e| ("instrument", format!("'{text}': {e}")))
}

fn raw(column: &'static str, value: &FixedLenByteArray) -> Result<i128, Fault> {
    value
        .data()
        .try_into()
        .map(i128::from_be_bytes)
        .map_err(|_| (column, "a decimal is not 16 bytes".into()))
}

fn instant(column: &'static str, value: i64) -> Result<u64, Fault> {
    u64::try_from(value)
        .ok()
        .filter(|ns| *ns > 0)
        .ok_or((column, "the time is not after 1970".into()))
}

fn bar_row(columns: &BarColumns, at: usize) -> Result<StoredBar, Fault> {
    let price =
        |index: usize, name| raw(name, required(&columns.prices[index][at])?).map(Px::from_raw);
    let interval = word("interval", &columns.interval[at])?;
    let size: BarSize = interval.parse().map_err(|e| ("interval", e))?;
    let open_ns = instant("open_time", *required(&columns.open_time[at])?)?;
    let close_ns = instant("close_time", *required(&columns.close_time[at])?)?;
    if let BarSize::Seconds(seconds) = size {
        if close_ns.checked_sub(open_ns) != Some(u64::from(seconds) * 1_000_000_000) {
            return Err(("close_time", format!("the bar does not last {size}")));
        }
    }
    let bar = Bar {
        open_time: from_ns(open_ns),
        close_time: from_ns(close_ns),
        open: price(0, "open")?,
        high: price(1, "high")?,
        low: price(2, "low")?,
        close: price(3, "close")?,
        volume: columns.volume[at]
            .as_ref()
            .map(|v| raw("volume", v).map(Qty::from_raw))
            .transpose()?,
    };
    check_bar(&bar).map_err(|(field, reason)| (field.name(), reason.to_string()))?;
    Ok(StoredBar {
        instrument: key(&columns.instrument[at])?,
        size,
        bar,
    })
}

fn event_row(columns: &EventColumns, at: usize) -> Result<(InstrumentKey, MdEvent), Fault> {
    let kind = word("kind", &columns.kind[at])?;
    let kind = event_kind(kind).ok_or_else(|| ("kind", format!("'{kind}' is not a kind")))?;
    let side_text = word("side", &columns.side[at])?;
    let side = side(side_text).ok_or_else(|| ("side", format!("'{side_text}' is not a side")))?;
    let seq = *required(&columns.seq[at])? as u64;
    let mut event = MdEvent::new(kind, UNNAMED, seq).with_side(side);
    if let Some(price) = &columns.price[at] {
        event = event.with_price(Px::from_raw(raw("price", price)?));
    }
    if let Some(qty) = &columns.qty[at] {
        event = event.with_qty(Qty::from_raw(raw("qty", qty)?));
    }
    if let Some(time) = columns.exchange_ts[at] {
        event = event.with_exchange_ts(instant("exchange_ts", time)?);
    }
    if let Some(time) = columns.recv_ts[at] {
        event = event.with_recv_ts(instant("recv_ts", time)?);
    }
    if !*required(&columns.end_of_batch[at])? {
        event = event.more_follows();
    }
    Ok((key(&columns.instrument[at])?, event))
}

/// Take each of `count` rows through `row`, listing those it refuses.
fn rows_of<T>(
    count: usize,
    issues: &mut Vec<RowIssue>,
    row: impl Fn(usize) -> Result<T, Fault>,
) -> Vec<(u64, T)> {
    let mut accepted = Vec::new();
    for at in 0..count {
        let line = at as u64 + 1;
        match row(at) {
            Ok(found) => accepted.push((line, found)),
            Err((column, reason)) => issues.push(RowIssue {
                line,
                column: Some(column.into()),
                reason,
            }),
        }
    }
    accepted
}

/// Read a Parquet file APEX wrote, ready to be imported. A file holding adjusted data is refused,
/// so that it can never be stored as if it were raw.
pub fn read_parquet(path: &Path) -> Result<Parsed, DataError> {
    let bytes = Bytes::from(std::fs::read(path)?);
    let name = file_name(path);
    let refuse = |reason: String| DataError::Invalid(format!("{name}: {reason}"));
    let reader = SerializedFileReader::new(bytes.clone())
        .map_err(|e| refuse(format!("not a readable Parquet file: {e}")))?;
    let metadata = reader.metadata().file_metadata();
    let value = |wanted: &str| {
        metadata
            .key_value_metadata()
            .and_then(|all| all.iter().find(|one| one.key == wanted))
            .and_then(|one| one.value.clone())
    };
    let schema = value(SCHEMA_KEY).ok_or_else(|| {
        refuse(format!(
            "it has no {SCHEMA_KEY}: only APEX's own files are read"
        ))
    })?;
    if let Some(applied) = value(ADJUSTMENT_KEY) {
        return Err(refuse(format!(
            "it holds adjusted data ({applied}); only data as recorded is imported"
        )));
    }
    let wanted = match schema.as_str() {
        BARS => BARS_SCHEMA,
        EVENTS => EVENTS_SCHEMA,
        other => return Err(refuse(format!("unknown {SCHEMA_KEY} '{other}'"))),
    };
    let wanted =
        SchemaDescriptor::new(Arc::new(parse_message_type(wanted).map_err(parquet_error)?));
    let found = shape(metadata.schema_descr().columns());
    let expected = shape(wanted.columns());
    if found != expected {
        return Err(refuse(format!(
            "its columns are not those of {schema}: found {found:?}"
        )));
    }

    let mut bars = BarColumns::default();
    let mut events = EventColumns::default();
    let mut count = 0;
    for index in 0..reader.num_row_groups() {
        let group = reader.get_row_group(index).map_err(parquet_error)?;
        let group = group.as_ref();
        let rows = usize::try_from(group.metadata().num_rows())
            .map_err(|_| refuse("an impossible number of rows".into()))?;
        count += rows;
        if schema == BARS {
            read_column::<ByteArrayType>(group, 0, rows, &mut bars.instrument)?;
            read_column::<ByteArrayType>(group, 1, rows, &mut bars.interval)?;
            read_column::<Int64Type>(group, 2, rows, &mut bars.open_time)?;
            read_column::<Int64Type>(group, 3, rows, &mut bars.close_time)?;
            for (offset, price) in bars.prices.iter_mut().enumerate() {
                read_column::<FixedLenByteArrayType>(group, 4 + offset, rows, price)?;
            }
            read_column::<FixedLenByteArrayType>(group, 8, rows, &mut bars.volume)?;
        } else {
            read_column::<ByteArrayType>(group, 0, rows, &mut events.instrument)?;
            read_column::<ByteArrayType>(group, 1, rows, &mut events.kind)?;
            read_column::<ByteArrayType>(group, 2, rows, &mut events.side)?;
            read_column::<FixedLenByteArrayType>(group, 3, rows, &mut events.price)?;
            read_column::<FixedLenByteArrayType>(group, 4, rows, &mut events.qty)?;
            read_column::<Int64Type>(group, 5, rows, &mut events.exchange_ts)?;
            read_column::<Int64Type>(group, 6, rows, &mut events.recv_ts)?;
            read_column::<Int64Type>(group, 7, rows, &mut events.seq)?;
            read_column::<BoolType>(group, 8, rows, &mut events.end_of_batch)?;
        }
    }

    let mut issues = Vec::new();
    let rows = if schema == BARS {
        Rows::Bars(rows_of(count, &mut issues, |at| bar_row(&bars, at)))
    } else {
        let found = rows_of(count, &mut issues, |at| event_row(&events, at));
        Rows::Events(found.into_iter().map(|(_, event)| event).collect())
    };
    let read = Read {
        accepted: (count - issues.len()) as u64,
        rows,
        issues,
        warnings: Vec::new(),
        unused_columns: Vec::new(),
        refusals: Vec::new(),
    };
    Ok(Parsed::new(path, &bytes, format!("parquet {schema}"), read))
}
