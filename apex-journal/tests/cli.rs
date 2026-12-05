//! The `apex-audit` command.

mod common;

use apex_journal::DeviceKey;
use common::*;
use std::path::Path;
use std::process::Command;

struct Run {
    code: Option<i32>,
    out: String,
    err: String,
}

fn audit(args: &[&str]) -> Run {
    let output = Command::new(env!("CARGO_BIN_EXE_apex-audit"))
        .args(args)
        .output()
        .unwrap();
    Run {
        code: output.status.code(),
        out: String::from_utf8_lossy(&output.stdout).into_owned(),
        err: String::from_utf8_lossy(&output.stderr).into_owned(),
    }
}

fn verify(dir: &Path, extra: &[&str]) -> Run {
    let mut args = vec!["verify", dir.to_str().unwrap()];
    args.extend_from_slice(extra);
    audit(&args)
}

fn sealed() -> (TempDir, DeviceKey) {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 6);
    journal.close().unwrap();
    (dir, key)
}

fn head_line(dir: &Path) -> String {
    let line = lines(&journal_path(dir)).pop().unwrap();
    String::from_utf8(line[..64].to_vec()).unwrap()
}

#[test]
fn an_intact_journal_exits_zero_and_says_what_it_checked() {
    let (dir, key) = sealed();
    let run = verify(dir.path(), &[]);
    assert_eq!(run.code, Some(0), "{}{}", run.out, run.err);
    for expected in [
        "records      7",
        &head_line(dir.path()),
        &key.public_key().to_string(),
        "not pinned",
        "covered up to record 7",
        "result       OK",
    ] {
        assert!(run.out.contains(expected), "{expected}\n{}", run.out);
    }
    let pinned = verify(dir.path(), &["--public-key", &key.public_key().to_string()]);
    assert_eq!(pinned.code, Some(0), "{}", pinned.out);
    assert!(!pinned.out.contains("not pinned"));
}

#[test]
fn tampering_exits_one_and_names_the_record() {
    let (dir, _) = sealed();
    let mut all = lines(&journal_path(dir.path()));
    all.remove(3);
    write_lines(&journal_path(dir.path()), &all);
    let run = verify(dir.path(), &[]);
    assert_eq!(run.code, Some(1), "{}{}", run.out, run.err);
    assert!(run.out.contains("Corrupt at record 4"), "{}", run.out);
    assert!(run.out.contains("result       FAILED"));
}

#[test]
fn a_torn_end_has_its_own_exit_code_and_is_left_in_place() {
    let (dir, _) = sealed();
    let mut bytes = std::fs::read(journal_path(dir.path())).unwrap();
    bytes.extend_from_slice(b"half a rec");
    std::fs::write(journal_path(dir.path()), &bytes).unwrap();
    let run = verify(dir.path(), &[]);
    assert_eq!(run.code, Some(3), "{}{}", run.out, run.err);
    assert!(run.out.contains("torn"), "{}", run.out);
    assert_eq!(std::fs::read(journal_path(dir.path())).unwrap(), bytes);
}

#[test]
fn a_pinned_key_and_a_kept_checkpoint_are_enforced() {
    let (dir, _) = sealed();
    let run = verify(
        dir.path(),
        &["--public-key", &key().public_key().to_string()],
    );
    assert_eq!(run.code, Some(1));
    assert!(run.out.contains("WrongSigner"), "{}", run.out);

    let kept = TempDir::new();
    let anchors = kept.path().join("anchors.log");
    std::fs::copy(checkpoint_path(dir.path()), &anchors).unwrap();
    let anchors = anchors.to_str().unwrap();
    assert_eq!(verify(dir.path(), &["--checkpoint", anchors]).code, Some(0));
    for path in [journal_path(dir.path()), checkpoint_path(dir.path())] {
        let mut all = lines(&path);
        all.truncate(1);
        write_lines(&path, &all);
    }
    assert_eq!(verify(dir.path(), &[]).code, Some(0));
    let run = verify(dir.path(), &["--checkpoint", anchors]);
    assert_eq!(run.code, Some(1), "{}", run.out);
    assert!(run.out.contains("Truncated at record 7"), "{}", run.out);
}

#[test]
fn the_report_is_available_as_json() {
    let (dir, key) = sealed();
    let run = verify(dir.path(), &["--json"]);
    assert_eq!(run.code, Some(0));
    let report: serde_json::Value = serde_json::from_str(&run.out).unwrap();
    assert_eq!(report["records"], 7);
    assert_eq!(report["signer"], key.public_key().to_string());
    assert_eq!(report["problems"], serde_json::json!([]));
}

#[test]
fn mistakes_in_use_exit_two() {
    let (dir, _) = sealed();
    let path = dir.path().to_str().unwrap();
    let empty = TempDir::new();
    let nonsense = empty.path().join("nonsense");
    std::fs::write(&nonsense, "not a checkpoint\n").unwrap();
    let blank = empty.path().join("blank");
    std::fs::write(&blank, "").unwrap();
    let nowhere = empty.path().join("nowhere");
    for args in [
        vec![],
        vec!["frobnicate"],
        vec!["verify"],
        vec!["verify", path, path],
        vec!["verify", path, "--frobnicate"],
        vec!["verify", path, "--public-key"],
        vec!["verify", path, "--public-key", "abc"],
        vec!["verify", path, "--checkpoint", nonsense.to_str().unwrap()],
        // An anchor file with nothing in it must not pass as having been checked.
        vec!["verify", path, "--checkpoint", blank.to_str().unwrap()],
        vec!["verify", nowhere.to_str().unwrap()],
    ] {
        let run = audit(&args);
        assert_eq!(run.code, Some(2), "{args:?}: {}{}", run.out, run.err);
        assert!(!run.err.is_empty(), "{args:?}");
    }
    assert!(!nowhere.exists());
}
