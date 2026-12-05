//! The `apex-data` command.

mod common;

use common::*;
use std::path::Path;
use std::process::Command;

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

fn apex_data(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_apex-data"))
        .args(args)
        .output()
        .unwrap();
    Run {
        code: output.status.code(),
        out: String::from_utf8_lossy(&output.stdout).into_owned(),
        err: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn ok(args: &[&str]) -> String {
    let run = apex_data(args);
    assert_eq!(run.code, Some(0), "{args:?}\n{}{}", run.out, run.err);
    run.out
}

fn text(path: &Path) -> &str {
    path.to_str().unwrap()
}

/// The options that import `bars.csv`, as a user would type them.
fn bar_options<'a>(file: &'a str, store: &'a str) -> Vec<&'a str> {
    let options = "--source nse --kind bars --instrument EQ:XNSE:INFY --time-column time \
                   --time-format %Y-%m-%dT%H:%M --tz Asia/Kolkata --interval 1m \
                   --bar-stamp open --open o --high h --low l --close c --volume v";
    let mut args = vec!["import", "csv", file, "--store", store];
    args.extend(options.split_whitespace());
    args
}

const BARS: &str = "time,o,h,l,c,v\n\
                    2020-12-07T09:15,100,101,99,100,10\n\
                    2020-12-07T09:16,100,101,99,100,10\n";

fn setup() -> (TempDir, String, String) {
    let dir = TempDir::new();
    let file = dir.join("bars.csv");
    std::fs::write(&file, BARS).unwrap();
    let file = text(&file).to_string();
    let store = text(&dir.join("store")).to_string();
    (dir, file, store)
}

#[test]
fn import_then_catalog_replay_export_and_retain() {
    let (dir, file, store) = setup();
    let mut dry = bar_options(&file, &store);
    dry.push("--dry-run");
    let out = ok(&dry);
    assert!(
        out.contains("dry run") && out.contains("accepted 2"),
        "{out}"
    );
    assert!(!Path::new(&store).exists(), "a dry run makes nothing");

    let out = ok(&bar_options(&file, &store));
    assert!(out.contains("segment 1"), "{out}");

    let out = ok(&["catalog", &store]);
    for wanted in [
        "nse",
        "imported bars",
        "EQ:XNSE:INFY",
        "1m",
        "2020-12-07T03:45:00",
    ] {
        assert!(out.contains(wanted), "{wanted}: {out}");
    }
    let json: serde_json::Value =
        serde_json::from_str(&ok(&["catalog", &store, "--json"])).unwrap();
    assert_eq!(json["sources"][0]["instruments"][0]["records"], 2);

    let first = ok(&["replay", &store, "--source", "nse", "--print"]);
    assert!(
        first.contains("records 2") && first.contains("digest "),
        "{first}"
    );
    assert_eq!(first, ok(&["replay", &store, "--source", "nse", "--print"]));
    let later = ok(&[
        "replay",
        &store,
        "--source",
        "nse",
        "--from",
        "2020-12-07T09:16:00+05:30",
    ]);
    assert!(later.contains("records 1"), "{later}");

    let out_file = dir.join("bars.parquet");
    let out = ok(&[
        "export",
        &store,
        "--source",
        "nse",
        "--out",
        text(&out_file),
    ]);
    assert!(out.contains("2 rows"), "{out}");
    ok(&[
        "import",
        "parquet",
        text(&out_file),
        "--store",
        &store,
        "--source",
        "copy",
    ]);

    let retain = ["retain", &store, "--source", "nse", "--keep", "1s"];
    let out = ok(&retain);
    assert!(
        out.contains("dry run") && out.contains("segment 1"),
        "{out}"
    );
    assert!(ok(&["replay", &store, "--source", "nse"]).contains("records 2"));
    let mut apply = retain.to_vec();
    apply.push("--apply");
    let out = ok(&apply);
    assert!(
        out.contains("removed segment 1") && !out.contains("dry run"),
        "{out}"
    );
    assert!(ok(&["catalog", &store]).contains("removed by retention 1"));
    assert!(ok(&["replay", &store, "--source", "copy"]).contains("records 2"));
}

#[test]
fn a_refused_import_exits_with_one_and_makes_nothing() {
    let (dir, _, store) = setup();
    let bad = dir.join("bad.csv");
    std::fs::write(&bad, "time,o,h,l,c,v\n2020-12-07T09:15,100,1,99,100,10\n").unwrap();
    let run = apex_data(&bar_options(text(&bad), &store));
    assert_eq!(run.code, Some(1), "{}{}", run.out, run.err);
    assert!(
        run.out.contains("line 2") && run.out.contains("refused"),
        "{}",
        run.out
    );
    assert!(!Path::new(&store).exists());
}

#[test]
fn nothing_is_assumed_from_the_command_line() {
    let (_dir, file, store) = setup();
    let without = |name: &str, takes_value: bool| {
        let mut args = bar_options(&file, &store);
        let at = args.iter().position(|a| *a == name).unwrap();
        args.drain(at..at + 1 + usize::from(takes_value));
        args
    };
    for name in [
        "--tz",
        "--interval",
        "--bar-stamp",
        "--volume",
        "--store",
        "--kind",
    ] {
        let run = apex_data(&without(name, true));
        assert_eq!(run.code, Some(2), "{name}: {}{}", run.out, run.err);
        assert!(!run.err.is_empty());
    }
    for extra in [
        &["--sort", "--sort"][..],
        &["--price", "o"],
        &["--no-volume"],
        &["--guess"],
        &["--tz", "UTC"],
    ] {
        let mut args = bar_options(&file, &store);
        args.extend_from_slice(extra);
        assert_eq!(apex_data(&args).code, Some(2), "{extra:?}");
    }
    assert!(!Path::new(&store).exists());
    assert_eq!(apex_data(&[]).code, Some(2));
    assert_eq!(apex_data(&["catalog", &store]).code, Some(2));
    ok(&bar_options(&file, &store));
    // A rule has to be given; there is no default to fall back on.
    assert_eq!(
        apex_data(&["retain", &store, "--source", "nse"]).code,
        Some(2)
    );
    assert_eq!(apex_data(&["retain", &store, "--keep", "1d"]).code, Some(2));
}

#[test]
fn a_bad_source_name_makes_no_store() {
    let (_dir, file, store) = setup();
    let mut args = bar_options(&file, &store);
    let at = args.iter().position(|a| *a == "nse").unwrap();
    args[at] = "../elsewhere";
    let run = apex_data(&args);
    assert_eq!(run.code, Some(2), "{}{}", run.out, run.err);
    assert!(!Path::new(&store).exists());
}

#[test]
fn damage_is_an_exit_status_of_one() {
    let (dir, file, store) = setup();
    ok(&bar_options(&file, &store));
    let segment = dir.join("store/streams/nse/00000001.seg");
    let mut bytes = std::fs::read(&segment).unwrap();
    let middle = frames(&bytes)[1].0;
    bytes[middle + 16] ^= 1;
    std::fs::write(&segment, bytes).unwrap();
    let run = apex_data(&["catalog", &store]);
    assert_eq!(run.code, Some(1), "{}", run.err);
    assert!(run.out.contains("damaged"), "{}", run.out);
    let run = apex_data(&["replay", &store, "--source", "nse"]);
    assert_eq!(run.code, Some(1), "{}", run.err);
}
