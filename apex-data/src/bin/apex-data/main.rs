//! The APEX data tool: import, export, catalog, replay and retention over one store.

mod args;
mod import;
mod read;
mod retain;

use apex_data::{DataError, Store, Time};
use args::Args;
use std::io::{BufWriter, ErrorKind, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "\
usage:
  apex-data import csv <file> --store <dir> --source <name> --kind bars|trades|quotes
      --instrument <key> | --instrument-column <name>
      --time-column <name>[,<name>] --time-format <format> [--tz <zone>] [--dst refuse|earliest|latest]
      bars:   --interval <1m|1h|...> --bar-stamp open|close   or   --interval 1d --session 09:15-15:30
              --open <col> --high <col> --low <col> --close <col>  --volume <col> | --no-volume
      trades: --price <col> --qty <col> [--side-column <col> --side-buy <word> --side-sell <word>]
      quotes: --bid <col> --ask <col> [--bid-qty <col>] [--ask-qty <col>]
      [--delimiter <char>|tab] [--sort] [--skip-rejected] [--dry-run] [--json]
  apex-data import parquet <file> --store <dir> --source <name> [--skip-rejected] [--dry-run] [--json]
  apex-data export <store> --source <name> --out <file> [--instrument <key>] [--interval <size>]
      [--from <time>] [--to <time>] [--actions <file> [--as-known-at <time>]]
  apex-data catalog <store> [--min-gap <duration>] [--json]
  apex-data replay <store> --source <name> [--instrument <key>]... [--from <time>] [--to <time>] [--print]
  apex-data retain <store> --source <name> [--keep <duration>] [--max-bytes <n>] [--apply] [--json]

  <format>    epoch-s, epoch-ms, epoch-us, epoch-ns, rfc3339 or a pattern such as %Y-%m-%d %H:%M:%S
  <zone>      UTC, +05:30 or an IANA name; required for times that carry no offset
  <time>      RFC 3339, such as 2026-12-07T09:15:00+05:30
  <duration>  a number of s, m, h or d

retain changes nothing without --apply.
exit status: 0 done, 1 refused or damaged data, 2 usage or I/O error";

const REFUSED: u8 = 1;
const UNUSABLE: u8 = 2;

enum Failure {
    Usage(String),
    Data(DataError),
    Output(std::io::Error),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Usage(message)
    }
}

impl From<DataError> for Failure {
    fn from(error: DataError) -> Self {
        Self::Data(error)
    }
}

impl From<std::io::Error> for Failure {
    fn from(error: std::io::Error) -> Self {
        Self::Output(error)
    }
}

fn open_store(root: &str) -> Result<Store, DataError> {
    Store::open(Path::new(root))
}

fn instant(text: &str) -> Result<Time, String> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|time| time.to_utc())
        .map_err(|e| format!("'{text}' is not an RFC 3339 time: {e}"))
}

fn duration(text: &str) -> Result<Duration, String> {
    let refuse = || format!("'{text}' is not a duration: a number of s, m, h or d");
    let split = text.len().checked_sub(1).ok_or_else(refuse)?;
    let (number, unit) = text.split_at_checked(split).ok_or_else(refuse)?;
    let unit: u64 = match unit {
        "s" => 1,
        "m" => 60,
        "h" => 3_600,
        "d" => 86_400,
        _ => return Err(refuse()),
    };
    if !number.bytes().all(|b| b.is_ascii_digit()) {
        return Err(refuse());
    }
    number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(unit))
        .map(Duration::from_secs)
        .ok_or_else(refuse)
}

fn json_line(out: &mut dyn Write, value: &impl serde::Serialize) -> std::io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)
}

fn run(out: &mut dyn Write) -> Result<u8, Failure> {
    let mut args = Args::parse(std::env::args().skip(1))?;
    match args.word("command")?.as_str() {
        "import" => import::run(args, out),
        "export" => read::export(args, out),
        "catalog" => read::catalog(args, out),
        "replay" => read::replay(args, out),
        "retain" => retain::run(args, out),
        other => Err(format!("unknown command '{other}'").into()),
    }
}

fn main() -> ExitCode {
    let mut out = BufWriter::new(std::io::stdout().lock());
    let outcome = run(&mut out).and_then(|status| {
        out.flush()?;
        Ok(status)
    });
    let status = match outcome {
        Ok(status) => status,
        // A reader that stopped early (`| head`) is not a failure.
        Err(Failure::Output(error)) if error.kind() == ErrorKind::BrokenPipe => 0,
        Err(failure) => {
            let (message, status) = match failure {
                Failure::Usage(message) => (format!("{message}\n\n{USAGE}"), UNUSABLE),
                Failure::Data(error @ DataError::Corrupt { .. }) => (error.to_string(), REFUSED),
                Failure::Data(error) => (error.to_string(), UNUSABLE),
                Failure::Output(error) => (error.to_string(), UNUSABLE),
            };
            let _ = writeln!(std::io::stderr(), "apex-data: {message}");
            status
        }
    };
    ExitCode::from(status)
}
