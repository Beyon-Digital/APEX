//! What an interrupted write leaves behind, and what opening does about it.

mod common;

use apex_journal::{
    replay, verify, ActorKind, Journal, JournalError, ProblemKind, Record, Report, VerifyOptions,
};
use common::*;
use sha2::{Digest, Sha256};
use std::path::Path;

const KEPT: u64 = 5;

/// A journal as a crash leaves it: genesis and four records, only the genesis checkpoint.
fn crashed() -> (TempDir, apex_journal::DeviceKey, Vec<Record>) {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, KEPT - 1);
    let originals = records(&journal);
    (crash_image(dir.path()), key, originals)
}

fn report(dir: &Path) -> Report {
    verify(dir, &VerifyOptions::default()).unwrap()
}

fn quarantined(dir: &Path) -> Vec<Vec<u8>> {
    let Ok(entries) = std::fs::read_dir(dir.join("quarantine")) else {
        return Vec::new();
    };
    entries
        .map(|e| std::fs::read(e.unwrap().path()).unwrap())
        .collect()
}

/// Open a journal with a damaged end and check the whole contract: nothing intact is lost, the
/// damage is kept and recorded, and the journal carries on and verifies.
fn assert_recovers(dir: &Path, key: &apex_journal::DeviceKey, kept: &[Record], damage: &[u8]) {
    let offset: usize = lines(&journal_path(dir))
        .iter()
        .take(kept.len())
        .map(Vec::len)
        .sum();

    let before = std::fs::read(journal_path(dir)).unwrap();
    let found = report(dir);
    assert!(found.is_intact(), "{:?}", found.problems);
    assert_eq!(found.records, kept.len() as u64);
    let torn = found.torn_tail.expect("a torn tail");
    assert_eq!(
        (torn.offset, torn.bytes),
        (offset as u64, damage.len() as u64)
    );
    let mut replayed = Vec::new();
    replay(dir, &VerifyOptions::default(), 1, |r| replayed.push(r)).unwrap();
    assert_eq!(replayed, kept);
    assert_eq!(before, std::fs::read(journal_path(dir)).unwrap());

    let journal = open(dir, key);
    let recovery = &journal.recoveries()[0];
    assert_eq!(recovery.file, apex_journal::JOURNAL_FILE);
    assert_eq!(recovery.offset, offset as u64);
    assert_eq!(recovery.bytes, damage.len() as u64);
    assert_eq!(recovery.last_good_seq, kept.len() as u64);
    assert_eq!(std::fs::read(&recovery.quarantine).unwrap(), damage);

    let all = records(&journal);
    assert_eq!(&all[..kept.len()], kept);
    assert_eq!(all.len(), kept.len() + 1);
    let note = &all[kept.len()];
    assert_eq!(note.kind, "journal.recovered");
    assert_eq!(note.actor.kind, ActorKind::System);
    assert_eq!(note.payload["offset"], offset as u64);
    assert_eq!(note.payload["bytes"], damage.len() as u64);
    assert_eq!(note.payload["last_good_seq"], kept.len() as u64);
    assert_eq!(note.payload["sha256"], hex::encode(Sha256::digest(damage)));

    append(&journal, 2);
    journal.close().unwrap();
    let after = report(dir);
    assert!(after.is_intact() && after.torn_tail.is_none(), "{after:?}");
    assert_eq!(after.records, kept.len() as u64 + 3);
    assert!(open(dir, key).recoveries().is_empty());
}

#[test]
fn a_write_cut_off_at_any_byte_of_the_last_record_loses_only_that_record() {
    let (image, key, originals) = crashed();
    let all = lines(&journal_path(image.path()));
    let whole = all.concat();
    let last = all.last().unwrap().len();
    let start = whole.len() - last;
    for written in 1..last {
        let copy = crash_image(image.path());
        std::fs::write(journal_path(copy.path()), &whole[..start + written]).unwrap();
        assert_recovers(
            copy.path(),
            &key,
            &originals[..originals.len() - 1],
            &whole[start..start + written],
        );
    }
    // Cut exactly between records there is nothing to repair.
    let copy = crash_image(image.path());
    std::fs::write(journal_path(copy.path()), &whole[..start]).unwrap();
    let journal = open(copy.path(), &key);
    assert!(journal.recoveries().is_empty());
    assert_eq!(journal.head().seq, KEPT - 1);
}

#[test]
fn zeros_where_the_end_of_the_file_should_be_are_removed() {
    let (image, key, originals) = crashed();
    let mut bytes = std::fs::read(journal_path(image.path())).unwrap();
    bytes.extend_from_slice(&[0; 4096]);
    std::fs::write(journal_path(image.path()), bytes).unwrap();
    assert_recovers(image.path(), &key, &originals, &[0; 4096]);
}

#[test]
fn a_complete_looking_last_record_with_unwritten_pages_is_removed() {
    let (image, key, originals) = crashed();
    let mut all = lines(&journal_path(image.path()));
    let last = all.last_mut().unwrap();
    last[80..120].fill(0);
    let damage = last.clone();
    write_lines(&journal_path(image.path()), &all);
    assert_recovers(
        image.path(),
        &key,
        &originals[..originals.len() - 1],
        &damage,
    );
}

#[test]
fn an_unfinished_fragment_after_intact_records_is_removed() {
    let (image, key, originals) = crashed();
    let mut bytes = std::fs::read(journal_path(image.path())).unwrap();
    bytes.extend_from_slice(b"0123456789abcdef");
    std::fs::write(journal_path(image.path()), bytes).unwrap();
    assert_recovers(image.path(), &key, &originals, b"0123456789abcdef");
}

#[test]
fn damage_followed_by_a_later_commit_is_not_a_torn_write() {
    let (image, key, _) = crashed();
    let mut all = lines(&journal_path(image.path()));
    // Records 4 and 5 were committed after record 3 was on disk.
    all[2][80..120].fill(0);
    write_lines(&journal_path(image.path()), &all);
    let found = report(image.path());
    assert_eq!(found.problems[0].kind, ProblemKind::Corrupt);
    assert_eq!(found.problems[0].seq, Some(3));
    assert_eq!(found.torn_tail, None);
    assert!(matches!(
        Journal::open(image.path(), &key, quiet()),
        Err(JournalError::Verification(_))
    ));
    assert_eq!(lines(&journal_path(image.path())), all);
    assert!(quarantined(image.path()).is_empty());
}

#[test]
fn a_finished_line_of_nonsense_at_the_end_is_not_a_torn_write() {
    let (image, key, _) = crashed();
    let mut bytes = std::fs::read(journal_path(image.path())).unwrap();
    bytes.extend_from_slice(b"nonsense\n");
    std::fs::write(journal_path(image.path()), bytes).unwrap();
    assert_eq!(report(image.path()).problems[0].kind, ProblemKind::Corrupt);
    assert!(Journal::open(image.path(), &key, quiet()).is_err());
}

#[test]
fn recovery_can_happen_again_and_keeps_every_removed_piece() {
    let (image, key, _) = crashed();
    for piece in [b"first".as_slice(), b"second"] {
        let mut bytes = std::fs::read(journal_path(image.path())).unwrap();
        bytes.extend_from_slice(piece);
        std::fs::write(journal_path(image.path()), bytes).unwrap();
        drop(open(image.path(), &key));
    }
    let mut kept = quarantined(image.path());
    kept.sort();
    assert_eq!(kept, [b"first".to_vec(), b"second".to_vec()]);
    assert!(report(image.path()).is_intact());
}

#[test]
fn a_torn_checkpoint_line_is_removed_and_signing_resumes() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 3);
    journal.close().unwrap();
    let whole = std::fs::read(checkpoint_path(dir.path())).unwrap();
    let last = lines(&checkpoint_path(dir.path())).pop().unwrap();
    for lost in [1, last.len() / 2, last.len() - 1] {
        std::fs::write(checkpoint_path(dir.path()), &whole[..whole.len() - lost]).unwrap();
        let found = report(dir.path());
        assert!(found.is_intact(), "{:?}", found.problems);
        assert!(found.torn_checkpoint.is_some());
        assert_eq!(found.covered_seq, 1);
        let journal = open(dir.path(), &key);
        assert_eq!(journal.recoveries()[0].file, apex_journal::CHECKPOINT_FILE);
        assert_eq!(journal.recoveries()[0].bytes, (last.len() - lost) as u64);
        journal.close().unwrap();
        let after = report(dir.path());
        assert!(after.is_intact() && after.torn_checkpoint.is_none());
        assert_eq!(after.covered_seq, after.records);
        std::fs::remove_dir_all(dir.path().join("quarantine")).unwrap();
        // Back to the original pair of files for the next cut.
        let mut records = lines(&journal_path(dir.path()));
        records.truncate(4);
        write_lines(&journal_path(dir.path()), &records);
        std::fs::write(checkpoint_path(dir.path()), &whole).unwrap();
    }
}

#[test]
fn a_damaged_checkpoint_before_the_last_line_is_not_a_torn_write() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 3);
    journal.close().unwrap();
    let mut all = lines(&checkpoint_path(dir.path()));
    all[0][10..20].fill(0);
    write_lines(&checkpoint_path(dir.path()), &all);
    assert_eq!(
        report(dir.path()).problems[0].kind,
        ProblemKind::CheckpointInvalid
    );
    assert!(Journal::open(dir.path(), &key, quiet()).is_err());
}

#[test]
fn a_crash_while_the_journal_was_being_created_starts_it_cleanly() {
    let (image, key, _) = crashed();
    let genesis = lines(&journal_path(image.path())).remove(0);
    let checkpoint = lines(&checkpoint_path(image.path())).remove(0);
    let cases: [(&[u8], Option<&[u8]>); 5] = [
        (b"", None),
        (&genesis[..40], None),
        (b"", Some(b"")),
        (&genesis, None),
        (&genesis, Some(&checkpoint[..30])),
    ];
    for (journal_bytes, checkpoint_bytes) in cases {
        let dir = TempDir::new();
        std::fs::write(journal_path(dir.path()), journal_bytes).unwrap();
        if let Some(bytes) = checkpoint_bytes {
            std::fs::write(checkpoint_path(dir.path()), bytes).unwrap();
        }
        let journal = open(dir.path(), &key);
        let all = records(&journal);
        assert_eq!(all[0].kind, "journal.genesis");
        append(&journal, 1);
        journal.close().unwrap();
        let after = report(dir.path());
        assert!(
            after.is_intact() && after.torn_tail.is_none() && after.torn_checkpoint.is_none(),
            "{after:?}"
        );
        assert_eq!(after.covered_seq, after.records);
    }
}
