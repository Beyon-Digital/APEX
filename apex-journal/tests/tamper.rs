//! What verification and opening must catch.

mod common;

use apex_journal::{
    replay, verify, Checkpoint, DeviceKey, Journal, JournalError, ProblemKind, Report,
    VerifyOptions,
};
use common::*;
use sha2::{Digest, Sha256};
use std::path::Path;

/// A closed journal: genesis plus six records, each its own batch, and a closing checkpoint at 7.
fn sealed() -> (TempDir, DeviceKey) {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 6);
    journal.close().unwrap();
    (dir, key)
}

fn report(dir: &Path) -> Report {
    verify(dir, &VerifyOptions::default()).unwrap()
}

fn kinds(report: &Report) -> Vec<ProblemKind> {
    report.problems.iter().map(|p| p.kind).collect()
}

/// Verification reports `kind` first, opening refuses with it, and neither touches the files.
fn assert_refused(dir: &Path, key: &DeviceKey, kind: ProblemKind) -> Report {
    let read = |path| std::fs::read(path).ok();
    let before = (read(journal_path(dir)), read(checkpoint_path(dir)));
    let report = report(dir);
    assert!(!report.is_intact());
    assert_eq!(report.problems[0].kind, kind, "{:?}", report.problems);
    match Journal::open(dir, key, quiet()) {
        Err(JournalError::Verification(problem)) => assert_eq!(problem.kind, kind, "{problem}"),
        other => panic!("open must refuse: {:?}", other.map(|j| j.head())),
    }
    let mut delivered = 0;
    assert!(matches!(
        replay(dir, &VerifyOptions::default(), 1, |_| delivered += 1),
        Err(JournalError::Verification(_))
    ));
    assert_eq!(
        delivered, 0,
        "nothing is replayed from a journal that fails"
    );
    assert_eq!(
        before,
        (read(journal_path(dir)), read(checkpoint_path(dir))),
        "a refused journal is left as evidence"
    );
    report
}

fn edit_line(dir: &Path, index: usize, from: &str, to: &str) {
    let mut all = lines(&journal_path(dir));
    let text = String::from_utf8(all[index].clone()).unwrap();
    assert!(text.contains(from), "{text}");
    all[index] = text.replacen(from, to, 1).into_bytes();
    write_lines(&journal_path(dir), &all);
}

/// Recompute every hash and link, as someone editing the files with knowledge of the format would.
fn rechain(dir: &Path) {
    let mut prev = "0".repeat(64);
    let rewritten: Vec<Vec<u8>> = lines(&journal_path(dir))
        .into_iter()
        .map(|line| {
            let text = String::from_utf8(line).unwrap();
            let mut body = text[65..].trim_end_matches('\n').to_string();
            let at = body.find("\"prev\":\"").unwrap() + 8;
            body.replace_range(at..at + 64, &prev);
            let mut hasher = Sha256::new();
            hasher.update(b"apex-journal-record-v2\n");
            hasher.update(body.as_bytes());
            prev = hex::encode(hasher.finalize());
            format!("{prev} {body}\n").into_bytes()
        })
        .collect();
    write_lines(&journal_path(dir), &rewritten);
}

fn last_checkpoint(dir: &Path) -> Checkpoint {
    let all = lines(&checkpoint_path(dir));
    std::str::from_utf8(all.last().unwrap())
        .unwrap()
        .trim_end()
        .parse()
        .unwrap()
}

fn anchored(anchor: &Checkpoint) -> VerifyOptions {
    VerifyOptions {
        anchors: vec![anchor.clone()],
        ..VerifyOptions::default()
    }
}

#[test]
fn an_untouched_journal_verifies() {
    let (dir, key) = sealed();
    let report = report(dir.path());
    assert!(report.is_intact(), "{:?}", report.problems);
    assert_eq!(report.records, 7);
    assert_eq!(report.checkpoints, 2);
    assert_eq!(report.covered_seq, 7);
    assert_eq!(report.signer, Some(key.public_key()));
    assert!(!report.signer_pinned);
    assert_eq!(report.torn_tail, None);
    assert_eq!(report.head, Some(last_checkpoint(dir.path()).head));
    let pinned = verify(
        dir.path(),
        &VerifyOptions {
            expected_signer: Some(key.public_key()),
            anchors: vec![last_checkpoint(dir.path())],
        },
    )
    .unwrap();
    assert!(pinned.is_intact() && pinned.signer_pinned);
    assert_eq!(pinned.anchors, 1);
    let mut seqs = Vec::new();
    replay(dir.path(), &VerifyOptions::default(), 3, |r| {
        seqs.push(r.seq)
    })
    .unwrap();
    assert_eq!(seqs, [3, 4, 5, 6, 7]);
}

#[test]
fn an_edited_record_is_found_where_it_is() {
    let (dir, key) = sealed();
    edit_line(dir.path(), 3, "\"n\":2", "\"n\":9");
    let report = assert_refused(dir.path(), &key, ProblemKind::Corrupt);
    assert_eq!(report.problems[0].seq, Some(4));
    assert_eq!(report.records, 3);
}

#[test]
fn an_edit_to_the_last_record_is_not_mistaken_for_a_torn_write() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 3);
    // No checkpoint covers the last record: only its own hash can give the edit away.
    let image = crash_image(dir.path());
    edit_line(image.path(), 3, "\"n\":2", "\"n\":9");
    assert_refused(image.path(), &key, ProblemKind::Corrupt);
}

#[test]
fn an_edit_with_its_own_hash_recomputed_breaks_the_next_link() {
    let (dir, key) = sealed();
    edit_line(dir.path(), 3, "\"n\":2", "\"n\":9");
    let edited = lines(&journal_path(dir.path()));
    rechain(dir.path());
    let mut mixed = lines(&journal_path(dir.path()));
    // Keep only the edited line's new hash; the later lines are the originals.
    mixed.truncate(4);
    mixed.extend_from_slice(&edited[4..]);
    write_lines(&journal_path(dir.path()), &mixed);
    let report = assert_refused(dir.path(), &key, ProblemKind::Corrupt);
    assert_eq!(report.problems[0].seq, Some(5));
}

#[test]
fn a_chain_rewritten_throughout_no_longer_matches_its_checkpoints() {
    let (dir, key) = sealed();
    edit_line(dir.path(), 3, "\"n\":2", "\"n\":9");
    rechain(dir.path());
    let report = assert_refused(dir.path(), &key, ProblemKind::CheckpointMismatch);
    assert_eq!(report.problems[0].seq, Some(7));
}

#[test]
fn deleted_reordered_repeated_and_inserted_lines_are_found() {
    type Change = fn(&mut Vec<Vec<u8>>);
    let changes: [(&str, Change); 6] = [
        ("delete", |l| {
            l.remove(3);
        }),
        ("delete first", |l| {
            l.remove(0);
        }),
        ("swap", |l| l.swap(2, 3)),
        ("swap last two", |l| l.swap(5, 6)),
        ("repeat", |l| {
            let copy = l[3].clone();
            l.insert(3, copy);
        }),
        ("insert", |l| l.insert(3, b"not a record\n".to_vec())),
    ];
    for (name, change) in changes {
        let (dir, key) = sealed();
        let mut all = lines(&journal_path(dir.path()));
        change(&mut all);
        write_lines(&journal_path(dir.path()), &all);
        let found = report(dir.path());
        assert!(!found.is_intact(), "{name}");
        assert_refused(dir.path(), &key, ProblemKind::Corrupt);
    }
}

#[test]
fn a_tail_cut_off_below_a_checkpoint_is_truncation_not_a_torn_write() {
    for cut in [1usize, 40] {
        // 1: only the newline of the last record goes. 40: part of the record goes.
        let (dir, key) = sealed();
        let bytes = std::fs::read(journal_path(dir.path())).unwrap();
        std::fs::write(journal_path(dir.path()), &bytes[..bytes.len() - cut]).unwrap();
        let report = assert_refused(dir.path(), &key, ProblemKind::Truncated);
        assert_eq!(report.problems[0].seq, Some(7));
        assert_eq!(report.records, 6);
    }
    // Whole records removed.
    let (dir, key) = sealed();
    let mut all = lines(&journal_path(dir.path()));
    all.truncate(4);
    write_lines(&journal_path(dir.path()), &all);
    assert_refused(dir.path(), &key, ProblemKind::Truncated);
}

#[test]
fn a_removed_or_emptied_journal_is_truncation_and_is_not_started_over() {
    for remove in [true, false] {
        let (dir, key) = sealed();
        if remove {
            std::fs::remove_file(journal_path(dir.path())).unwrap();
        } else {
            std::fs::write(journal_path(dir.path()), b"").unwrap();
        }
        assert_refused(dir.path(), &key, ProblemKind::Truncated);
    }
}

#[test]
fn missing_checkpoints_are_not_forgiven() {
    for remove in [true, false] {
        let (dir, key) = sealed();
        if remove {
            std::fs::remove_file(checkpoint_path(dir.path())).unwrap();
        } else {
            std::fs::write(checkpoint_path(dir.path()), b"").unwrap();
        }
        assert_refused(dir.path(), &key, ProblemKind::CheckpointMissing);
    }
}

#[test]
fn an_altered_checkpoint_is_rejected() {
    for (line, from, to) in [
        (1, "\"seq\":7", "\"seq\":6"),
        (0, "\"seq\":1", "\"seq\":2"),
        (1, "\"v\":2", "\"v\":3"),
    ] {
        let (dir, key) = sealed();
        let mut all = lines(&checkpoint_path(dir.path()));
        let text = String::from_utf8(all[line].clone()).unwrap();
        all[line] = text.replacen(from, to, 1).into_bytes();
        write_lines(&checkpoint_path(dir.path()), &all);
        assert_refused(dir.path(), &key, ProblemKind::CheckpointInvalid);
    }
}

#[test]
fn a_checkpoint_from_another_key_or_journal_does_not_count() {
    let (dir, key) = sealed();
    let (other, _) = sealed();
    let mut all = lines(&checkpoint_path(dir.path()));
    all.push(format!("{}\n", last_checkpoint(other.path())).into_bytes());
    write_lines(&checkpoint_path(dir.path()), &all);
    assert_refused(dir.path(), &key, ProblemKind::CheckpointInvalid);
}

#[test]
fn cutting_both_files_back_is_only_caught_by_an_anchor_kept_elsewhere() {
    let (dir, key) = sealed();
    let anchor = last_checkpoint(dir.path());
    let mut records = lines(&journal_path(dir.path()));
    records.truncate(1);
    write_lines(&journal_path(dir.path()), &records);
    let mut checkpoints = lines(&checkpoint_path(dir.path()));
    checkpoints.truncate(1);
    write_lines(&checkpoint_path(dir.path()), &checkpoints);
    // The stated limit: on their own the files are consistent.
    assert!(report(dir.path()).is_intact());
    let found = verify(dir.path(), &anchored(&anchor)).unwrap();
    assert_eq!(kinds(&found), [ProblemKind::Truncated]);
    // Writing on from the cut does not hide it.
    let journal = open(dir.path(), &key);
    append(&journal, 10);
    journal.close().unwrap();
    let found = verify(dir.path(), &anchored(&anchor)).unwrap();
    assert_eq!(kinds(&found), [ProblemKind::CheckpointMismatch]);
}

#[test]
fn an_anchor_must_be_genuine_and_belong_to_this_journal() {
    let (dir, key) = sealed();
    let mut forged = last_checkpoint(dir.path());
    forged.seq = 5;
    let found = verify(dir.path(), &anchored(&forged)).unwrap();
    assert_eq!(kinds(&found), [ProblemKind::CheckpointInvalid]);

    let (other, _) = sealed();
    let found = verify(dir.path(), &anchored(&last_checkpoint(other.path()))).unwrap();
    assert_eq!(kinds(&found), [ProblemKind::ForeignAnchor]);
    drop(key);
}

#[test]
fn a_journal_remade_with_another_key_is_caught_by_the_pinned_key() {
    let (dir, key) = sealed();
    let anchor = last_checkpoint(dir.path());
    let (forged, forger) = sealed();
    for path in [journal_path, checkpoint_path] {
        std::fs::copy(path(forged.path()), path(dir.path())).unwrap();
    }
    let unpinned = report(dir.path());
    assert!(unpinned.is_intact() && !unpinned.signer_pinned);
    assert_eq!(unpinned.signer, Some(forger.public_key()));
    let pinned = verify(
        dir.path(),
        &VerifyOptions {
            expected_signer: Some(key.public_key()),
            ..VerifyOptions::default()
        },
    )
    .unwrap();
    assert_eq!(kinds(&pinned), [ProblemKind::WrongSigner]);
    let found = verify(dir.path(), &anchored(&anchor)).unwrap();
    assert_eq!(kinds(&found), [ProblemKind::ForeignAnchor]);
    // The device that owns the original refuses to write to it.
    assert!(matches!(
        Journal::open(dir.path(), &key, quiet()),
        Err(JournalError::Verification(p)) if p.kind == ProblemKind::WrongSigner
    ));
}

#[test]
fn verifying_a_directory_with_no_journal_is_an_error() {
    let dir = TempDir::new();
    assert!(matches!(
        verify(dir.path(), &VerifyOptions::default()),
        Err(JournalError::Io(_))
    ));
    assert!(matches!(
        verify(&dir.path().join("absent"), &VerifyOptions::default()),
        Err(JournalError::Io(_))
    ));
    assert!(std::fs::read_dir(dir.path()).unwrap().next().is_none());
}
