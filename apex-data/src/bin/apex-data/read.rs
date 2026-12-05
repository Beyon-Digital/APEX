//! `apex-data catalog`, `replay` and `export`.

use crate::args::Args;
use crate::{duration, instant, json_line, open_store, Failure, REFUSED};
use apex_data::{
    event_kind_name, side_name, Adjustment, CatalogOptions, Content, CorporateActions, ExportQuery,
    Grade, SourceEntry, StoredBar, Time, Window,
};
use apex_md::MdEvent;
use apex_refdata::{InstrumentId, InstrumentKey};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;

fn word(value: impl serde::Serialize) -> String {
    serde_json::to_value(value)
        .ok()
        .and_then(|value| value.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn time(time: Option<Time>) -> String {
    time.map_or_else(|| "-".to_string(), |time| time.to_rfc3339())
}

fn print_source(out: &mut dyn Write, source: &SourceEntry) -> std::io::Result<()> {
    let holds = match (source.origin, source.content) {
        (Some(origin), Some(content)) => format!("{origin} {content}"),
        _ => "nothing".into(),
    };
    writeln!(
        out,
        "{}  {holds}  segments {}  bytes {}  removed by retention {}  grade {}",
        source.name,
        source.segments,
        source.bytes,
        source.removed_by_retention,
        word(source.grade)
    )?;
    for problem in &source.problems {
        writeln!(out, "  problem: {problem}")?;
    }
    for one in &source.instruments {
        let size = one.size.map_or_else(String::new, |size| format!(" {size}"));
        writeln!(
            out,
            "  {}{size}  records {}  {} to {}",
            one.instrument,
            one.records,
            time(one.first),
            time(one.last)
        )?;
        let quality = serde_json::to_value(one.quality).unwrap_or_default();
        let counts: Vec<String> = quality
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, count)| count.as_u64().is_some_and(|count| count > 0))
            .map(|(name, count)| format!("{} {count}", name.replace('_', " ")))
            .collect();
        if !counts.is_empty() {
            writeln!(out, "    {}", counts.join(", "))?;
        }
        if one.gap_count > 0 {
            writeln!(out, "    gaps {}", one.gap_count)?;
            for gap in &one.gaps {
                writeln!(
                    out,
                    "      {} {} to {}",
                    word(gap.kind).replace('_', " "),
                    gap.from.to_rfc3339(),
                    gap.to.to_rfc3339()
                )?;
            }
        }
    }
    Ok(())
}

pub fn catalog(mut args: Args, out: &mut dyn Write) -> Result<u8, Failure> {
    let root = args.word("store")?;
    let json = args.flag("--json")?;
    let mut options = CatalogOptions::default();
    if let Some(gap) = args.optional("--min-gap")? {
        let gap = duration(&gap)?;
        options.silence = gap;
        options.bar_gap = gap;
    }
    args.finish()?;
    let catalog = open_store(&root)?.catalog(&options)?;
    if json {
        json_line(out, &catalog)?;
    } else {
        writeln!(
            out,
            "no trading calendar is applied: nights and holidays show as gaps"
        )?;
        for source in &catalog.sources {
            print_source(out, source)?;
        }
    }
    let damaged = catalog.sources.iter().any(|s| s.grade == Grade::Damaged);
    Ok(if damaged { REFUSED } else { 0 })
}

fn keys(values: Vec<String>) -> Result<Vec<InstrumentKey>, String> {
    values
        .iter()
        .map(|key| {
            key.parse()
                .map_err(|e| format!("--instrument '{key}': {e}"))
        })
        .collect()
}

fn window(args: &mut Args) -> Result<Window, String> {
    Ok(Window {
        from: args.optional("--from")?.map(|t| instant(&t)).transpose()?,
        to: args.optional("--to")?.map(|t| instant(&t)).transpose()?,
    })
}

fn event_line(key: &InstrumentKey, event: &MdEvent) -> String {
    let optional = |value: Option<String>| value.unwrap_or_else(|| "-".into());
    format!(
        "{key} {} {} price={} qty={} exchange_ts={} recv_ts={} seq={}{}",
        event_kind_name(event.kind()),
        side_name(event.side()),
        optional(event.price().map(|p| p.to_string())),
        optional(event.qty().map(|q| q.to_string())),
        optional(event.exchange_ts_ns().map(|ns| ns.to_string())),
        event.recv_ts_ns(),
        event.seq(),
        if event.is_end_of_batch() { "" } else { " more" }
    )
}

fn bar_line(row: &StoredBar) -> String {
    let bar = &row.bar;
    format!(
        "{} {} open_time={} close_time={} open={} high={} low={} close={} volume={}",
        row.instrument,
        row.size,
        bar.open_time.to_rfc3339(),
        bar.close_time.to_rfc3339(),
        bar.open,
        bar.high,
        bar.low,
        bar.close,
        bar.volume
            .map_or_else(|| "-".to_string(), |v| v.to_string())
    )
}

/// The digest of what was replayed, and the lines if they are to be printed.
struct Replayed<'a> {
    out: &'a mut dyn Write,
    print: bool,
    digest: Sha256,
    records: u64,
    failed: Option<std::io::Error>,
}

impl Replayed<'_> {
    fn take(&mut self, line: String) {
        self.records += 1;
        self.digest.update(line.as_bytes());
        self.digest.update(b"\n");
        if self.print && self.failed.is_none() {
            self.failed = writeln!(self.out, "{line}").err();
        }
    }
}

pub fn replay(mut args: Args, out: &mut dyn Write) -> Result<u8, Failure> {
    let root = args.word("store")?;
    let source = args.required("--source")?;
    let wanted = keys(args.all("--instrument"))?;
    let window = window(&mut args)?;
    let print = args.flag("--print")?;
    args.finish()?;
    let store = open_store(&root)?;
    let wants = |key: &InstrumentKey| wanted.is_empty() || wanted.contains(key);
    let content = store.content(&source)?;
    let mut replayed = Replayed {
        out,
        print,
        digest: Sha256::new(),
        records: 0,
        failed: None,
    };
    let mut seen: HashMap<InstrumentKey, InstrumentId> = HashMap::new();
    let mut unfinished = None;
    if content == Content::Bars {
        for row in store.read_bars(&source, None, None, &window)? {
            if wants(&row.instrument) {
                seen.insert(row.instrument.clone(), InstrumentId(0));
                replayed.take(bar_line(&row));
            }
        }
    } else {
        let report = store.replay_events(
            &source,
            &window,
            |key| {
                let next = InstrumentId(seen.len() as u32);
                wants(key).then(|| *seen.entry(key.clone()).or_insert(next))
            },
            |key, event| replayed.take(event_line(key, event)),
        )?;
        unfinished = report.unfinished;
    }
    if let Some(error) = replayed.failed {
        return Err(error.into());
    }
    let Replayed {
        out,
        digest,
        records,
        ..
    } = replayed;
    writeln!(out, "records {records}")?;
    writeln!(out, "digest {}", hex::encode(digest.finalize()))?;
    for key in wanted.iter().filter(|key| !seen.contains_key(key)) {
        writeln!(out, "nothing is held for {key} here")?;
    }
    if let Some(open) = unfinished {
        writeln!(
            out,
            "segment {} is not sealed; {} bytes at its end are not a whole record",
            open.segment, open.bytes
        )?;
    }
    Ok(0)
}

pub fn export(mut args: Args, out: &mut dyn Write) -> Result<u8, Failure> {
    let root = args.word("store")?;
    let source = args.required("--source")?;
    let path = PathBuf::from(args.required("--out")?);
    let instrument = keys(args.optional("--instrument")?.into_iter().collect())?.pop();
    let size = args
        .optional("--interval")?
        .map(|s| s.parse())
        .transpose()?;
    let window = window(&mut args)?;
    let actions = args.optional("--actions")?;
    let known_at = args
        .optional("--as-known-at")?
        .map(|t| instant(&t))
        .transpose()?;
    args.finish()?;
    let adjustment = match actions {
        Some(file) => {
            let actions = CorporateActions::read(&PathBuf::from(file))?;
            Some(Adjustment::new(actions, known_at))
        }
        None if known_at.is_some() => {
            return Err("--as-known-at needs --actions".to_string().into())
        }
        None => None,
    };
    let query = ExportQuery {
        instrument,
        size,
        window,
        adjustment,
    };
    let report = open_store(&root)?.export_parquet(&source, &query, &path)?;
    writeln!(
        out,
        "wrote {} rows of {} to {}",
        report.rows,
        report.schema,
        path.display()
    )?;
    if query.adjustment.is_some() {
        writeln!(out, "the data is adjusted, and the file says so")?;
    }
    if let Some(open) = report.unfinished {
        writeln!(out, "segment {} is not sealed", open.segment)?;
    }
    Ok(0)
}
