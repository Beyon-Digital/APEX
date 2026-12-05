//! Check an APEX audit journal. Reads only.

use apex_journal::{verify, Checkpoint, PublicKey, Report, TornTail, VerifyOptions};
use std::io::Write;
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "\
usage: apex-audit verify <journal-dir> [--public-key <hex>] [--checkpoint <file>]... [--json]

  --public-key  the device key the journal must be signed with
  --checkpoint  a file of checkpoints kept elsewhere; the journal must still hold what they signed
  --json        print the report as JSON

exit status: 0 intact, 1 verification failed, 2 usage or I/O error,
             3 intact up to a torn end (the next open removes and records it)";

const FAILED: u8 = 1;
const UNUSABLE: u8 = 2;
const TORN: u8 = 3;

struct Command {
    dir: PathBuf,
    options: VerifyOptions,
    json: bool,
}

fn parse(mut args: impl Iterator<Item = String>) -> Result<Command, String> {
    if args.next().as_deref() != Some("verify") {
        return Err("the only command is 'verify'".into());
    }
    let mut dir = None;
    let mut options = VerifyOptions::default();
    let mut json = false;
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or(format!("{arg} needs a value"));
        match arg.as_str() {
            "--json" => json = true,
            "--public-key" => options.expected_signer = Some(value()?.parse::<PublicKey>()?),
            "--checkpoint" => options.anchors.extend(anchors(&value()?)?),
            other if other.starts_with('-') => return Err(format!("unknown option {other}")),
            _ if dir.is_none() => dir = Some(PathBuf::from(arg)),
            _ => return Err("only one journal directory at a time".into()),
        }
    }
    Ok(Command {
        dir: dir.ok_or("which journal directory?")?,
        options,
        json,
    })
}

fn anchors(path: &str) -> Result<Vec<Checkpoint>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
    let found = text
        .lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.trim()
                .parse::<Checkpoint>()
                .map_err(|e| format!("{path}: {e}"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    if found.is_empty() {
        return Err(format!("{path} holds no checkpoint"));
    }
    Ok(found)
}

fn print(out: &mut impl Write, command: &Command, report: &Report) -> std::io::Result<()> {
    let text = |value: Option<String>| value.unwrap_or_else(|| "-".into());
    writeln!(out, "journal      {}", command.dir.display())?;
    writeln!(out, "journal id   {}", text(report.journal_id.clone()))?;
    writeln!(out, "records      {}", report.records)?;
    writeln!(
        out,
        "head         {}",
        text(report.head.map(|h| h.to_string()))
    )?;
    let trust = if report.signer_pinned {
        "checked against --public-key"
    } else {
        "not pinned: anyone able to write this folder could have used a key of their own"
    };
    writeln!(
        out,
        "signer       {} ({trust})",
        text(report.signer.map(|k| k.to_string()))
    )?;
    writeln!(
        out,
        "checkpoints  {} in the folder, {} kept elsewhere; covered up to record {} ({} after it)",
        report.checkpoints,
        report.anchors,
        report.covered_seq,
        report.records.saturating_sub(report.covered_seq)
    )?;
    for warning in &report.warnings {
        writeln!(out, "warning      {warning}")?;
    }
    let mut torn = |file: &str, tail: &Option<TornTail>| {
        match tail {
        Some(tail) => writeln!(
            out,
            "torn end     {file}: {} bytes from offset {} ({}); the next open removes and records them",
            tail.bytes, tail.offset, tail.detail
        ),
        None => Ok(()),
    }
    };
    torn(apex_journal::JOURNAL_FILE, &report.torn_tail)?;
    torn(apex_journal::CHECKPOINT_FILE, &report.torn_checkpoint)?;
    for problem in &report.problems {
        writeln!(out, "PROBLEM      {problem}")?;
    }
    let result = match status(report) {
        0 => "OK",
        TORN => "INTACT UP TO A TORN END",
        _ => "FAILED",
    };
    writeln!(out, "result       {result}")
}

fn status(report: &Report) -> u8 {
    if !report.is_intact() {
        FAILED
    } else if report.torn_tail.is_some() || report.torn_checkpoint.is_some() {
        TORN
    } else {
        0
    }
}

fn run() -> Result<u8, String> {
    let command = parse(std::env::args().skip(1)).map_err(|e| format!("{e}\n\n{USAGE}"))?;
    let report = verify(&command.dir, &command.options).map_err(|e| e.to_string())?;
    let mut out = std::io::stdout().lock();
    let written = if command.json {
        serde_json::to_writer_pretty(&mut out, &report)
            .map_err(std::io::Error::from)
            .and_then(|()| writeln!(out))
    } else {
        print(&mut out, &command, &report)
    };
    // A reader that stopped early (`| head`) does not change the verdict.
    match written {
        Err(e) if e.kind() != std::io::ErrorKind::BrokenPipe => Err(e.to_string()),
        _ => Ok(status(&report)),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(status) => ExitCode::from(status),
        Err(message) => {
            let _ = writeln!(std::io::stderr(), "apex-audit: {message}");
            ExitCode::from(UNUSABLE)
        }
    }
}
