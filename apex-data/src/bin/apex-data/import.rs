//! `apex-data import`.

use crate::args::Args;
use crate::{json_line, Failure, REFUSED};
use apex_data::{
    check_source_name, read_csv, read_parquet, AmbiguousTime, BarColumns, BarSize, BarTiming,
    CsvSpec, DataError, ImportOptions, ImportReport, InstrumentFrom, Layout, Parsed, SideColumn,
    Stamp, Store, TimeSpec,
};
use chrono::NaiveTime;
use std::io::Write;
use std::path::PathBuf;

fn session(text: &str) -> Result<(NaiveTime, NaiveTime), String> {
    let time = |text: &str| NaiveTime::parse_from_str(text, "%H:%M").ok();
    text.split_once('-')
        .and_then(|(open, close)| Some((time(open)?, time(close)?)))
        .ok_or_else(|| format!("--session is written 09:15-15:30, not '{text}'"))
}

fn bars(args: &mut Args) -> Result<Layout, String> {
    let size: BarSize = args.required("--interval")?.parse()?;
    let timing = if size == BarSize::Day {
        let (open, close) = session(&args.required("--session")?)?;
        BarTiming::Daily { open, close }
    } else {
        let stamp = match args.required("--bar-stamp")?.as_str() {
            "open" => Stamp::Open,
            "close" => Stamp::Close,
            other => return Err(format!("--bar-stamp is open or close, not '{other}'")),
        };
        BarTiming::Intraday { size, stamp }
    };
    let volume = args.optional("--volume")?;
    let none = args.flag("--no-volume")?;
    if volume.is_some() == none {
        return Err("give --volume <column>, or --no-volume".into());
    }
    Ok(Layout::Bars {
        timing,
        columns: BarColumns {
            open: args.required("--open")?,
            high: args.required("--high")?,
            low: args.required("--low")?,
            close: args.required("--close")?,
            volume,
        },
    })
}

fn trades(args: &mut Args) -> Result<Layout, String> {
    let price = args.required("--price")?;
    let qty = args.required("--qty")?;
    let side = match args.optional("--side-column")? {
        None => None,
        Some(column) => Some(SideColumn {
            column,
            buy: args.required("--side-buy")?,
            sell: args.required("--side-sell")?,
        }),
    };
    Ok(Layout::Trades { price, qty, side })
}

fn quotes(args: &mut Args) -> Result<Layout, String> {
    Ok(Layout::Quotes {
        bid: args.required("--bid")?,
        ask: args.required("--ask")?,
        bid_qty: args.optional("--bid-qty")?,
        ask_qty: args.optional("--ask-qty")?,
    })
}

fn csv_spec(args: &mut Args) -> Result<CsvSpec, String> {
    let layout = match args.required("--kind")?.as_str() {
        "bars" => bars(args)?,
        "trades" => trades(args)?,
        "quotes" => quotes(args)?,
        other => return Err(format!("--kind is bars, trades or quotes, not '{other}'")),
    };
    let instrument = match (
        args.optional("--instrument")?,
        args.optional("--instrument-column")?,
    ) {
        (Some(key), None) => InstrumentFrom::Key(
            key.parse()
                .map_err(|e| format!("--instrument '{key}': {e}"))?,
        ),
        (None, Some(column)) => InstrumentFrom::Column(column),
        _ => return Err("give --instrument <key>, or --instrument-column <name>".into()),
    };
    let columns = args.required("--time-column")?;
    let time = TimeSpec {
        columns: columns.split(',').map(str::to_string).collect(),
        format: args.required("--time-format")?.parse()?,
        zone: args.optional("--tz")?.map(|z| z.parse()).transpose()?,
        ambiguous: match args.optional("--dst")?.as_deref() {
            None | Some("refuse") => AmbiguousTime::Refuse,
            Some("earliest") => AmbiguousTime::Earliest,
            Some("latest") => AmbiguousTime::Latest,
            Some(other) => {
                return Err(format!(
                    "--dst is refuse, earliest or latest, not '{other}'"
                ))
            }
        },
    };
    let mut spec = CsvSpec::new(instrument, time, layout);
    spec.sort = args.flag("--sort")?;
    if let Some(delimiter) = args.optional("--delimiter")? {
        spec.delimiter = match delimiter.as_bytes() {
            b"tab" => b'\t',
            [byte] => *byte,
            _ => return Err("--delimiter is one character, or tab".into()),
        };
    }
    Ok(spec)
}

fn print(out: &mut dyn Write, source: &str, report: &ImportReport) -> std::io::Result<()> {
    writeln!(out, "file {}  sha256 {}", report.file, report.sha256)?;
    writeln!(
        out,
        "rows {}  accepted {}  rejected {}",
        report.rows, report.accepted, report.rejected
    )?;
    for one in &report.instruments {
        let time = |time: Option<apex_data::Time>| {
            time.map_or_else(|| "-".to_string(), |t| t.to_rfc3339())
        };
        writeln!(
            out,
            "  {}  records {}  {} to {}",
            one.instrument,
            one.records,
            time(one.first),
            time(one.last)
        )?;
    }
    if !report.unused_columns.is_empty() {
        writeln!(
            out,
            "columns not used: {}",
            report.unused_columns.join(", ")
        )?;
    }
    for warning in &report.warnings {
        writeln!(out, "warning: {warning}")?;
    }
    for issue in &report.issues {
        let column = issue
            .column
            .as_ref()
            .map_or_else(String::new, |c| format!(", column {c}"));
        writeln!(out, "line {}{column}: {}", issue.line, issue.reason)?;
    }
    let unlisted = report.rejected.saturating_sub(report.issues.len() as u64);
    if unlisted > 0 {
        writeln!(out, "and {unlisted} more rejected rows")?;
    }
    for refusal in &report.refusals {
        writeln!(out, "refused: {refusal}")?;
    }
    match (report.segment, report.dry_run) {
        (Some(segment), _) => writeln!(out, "written as segment {segment} of {source}"),
        (None, true) => writeln!(out, "dry run: nothing was written"),
        (None, false) => writeln!(out, "nothing was written"),
    }
}

pub fn run(mut args: Args, out: &mut dyn Write) -> Result<u8, Failure> {
    let format = args.word("format: csv or parquet")?;
    let file = PathBuf::from(args.word("file")?);
    let root = PathBuf::from(args.required("--store")?);
    let source = args.required("--source")?;
    let options = ImportOptions {
        skip_rejected: args.flag("--skip-rejected")?,
        dry_run: args.flag("--dry-run")?,
    };
    let json = args.flag("--json")?;
    type Reader = Box<dyn FnOnce() -> Result<Parsed, DataError>>;
    let read: Reader = match format.as_str() {
        "csv" => {
            let spec = csv_spec(&mut args)?;
            let file = file.clone();
            Box::new(move || read_csv(&file, &spec))
        }
        "parquet" => {
            let file = file.clone();
            Box::new(move || read_parquet(&file))
        }
        other => return Err(format!("'{other}' is not a format: csv or parquet").into()),
    };
    args.finish()?;
    check_source_name(&source)?;
    let parsed = read()?;
    // A store is only made for a file that is going into it.
    let report = match Store::open(&root) {
        Ok(store) => store.import(&source, parsed, &options)?,
        Err(DataError::NotAStore(_)) => {
            let preview = parsed.preview(&options);
            if options.dry_run || !preview.refusals.is_empty() {
                preview
            } else {
                Store::create(&root)?.import(&source, parsed, &options)?
            }
        }
        Err(error) => return Err(error.into()),
    };
    if json {
        json_line(out, &report)?;
    } else {
        print(out, &source, &report)?;
    }
    Ok(if report.refusals.is_empty() {
        0
    } else {
        REFUSED
    })
}
