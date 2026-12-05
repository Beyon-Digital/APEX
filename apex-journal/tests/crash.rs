//! A writer process killed without warning: whatever it was told was durable must be there.
//!
//! This kills a process, not the power: it exercises ordering and recovery, while the operating
//! system still holds unsynced pages. Torn pages are simulated in `recovery.rs`.

mod common;

use apex_journal::{verify, DeviceKey, Journal, Options, VerifyOptions};
use common::*;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;

const BASE: &str = "APEX_JOURNAL_CRASH_BASE";

fn setup(base: &Path) -> (DeviceKey, std::path::PathBuf) {
    (
        DeviceKey::load_or_create(&base.join("device.key")).unwrap(),
        base.join("journal"),
    )
}

/// The process that gets killed. Started by the test below, and does nothing otherwise.
#[test]
#[ignore = "the writer process of killed_writers_lose_nothing_they_acknowledged"]
fn writer_to_be_killed() {
    let Some(base) = std::env::var_os(BASE) else {
        return;
    };
    let (key, dir) = setup(Path::new(&base));
    let options = Options {
        checkpoint_every: 16,
        ..Options::default()
    };
    let journal = Arc::new(Journal::open(&dir, &key, options).unwrap());
    let threads: Vec<_> = (0..6u64)
        .map(|thread| {
            let journal = journal.clone();
            std::thread::spawn(move || {
                // Bounded, in case nobody comes to kill it.
                for n in 0..5_000 {
                    let commit = journal
                        .append(event(thread * 100_000 + n))
                        .unwrap()
                        .wait()
                        .unwrap();
                    println!("ACK {} {} .", commit.seq, commit.hash);
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
}

#[test]
fn killed_writers_lose_nothing_they_acknowledged() {
    let base = TempDir::new();
    let (key, dir) = setup(base.path());
    let mut acked = BTreeMap::new();
    for round in 0..10 {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "writer_to_be_killed", "--ignored", "--nocapture"])
            .env(BASE, base.path())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let kill_after = 20 + round * 23;
        let mut seen = 0;
        let mut line = String::new();
        let mut killed = false;
        while out.read_line(&mut line).unwrap() > 0 {
            // The test harness may have started the line; the final " ." shows it is whole.
            if let Some(ack) = line.find("ACK ").map(|at| &line[at + 4..]) {
                if let Some(ack) = ack.strip_suffix(" .\n") {
                    let (seq, hash) = ack.split_once(' ').unwrap();
                    acked.insert(seq.parse::<u64>().unwrap(), hash.to_string());
                    seen += 1;
                }
            }
            if seen >= kill_after && !killed {
                child.kill().unwrap();
                killed = true;
            }
            line.clear();
        }
        child.wait().unwrap();
        assert!(
            killed,
            "round {round}: the writer stopped after {seen} commits"
        );

        let journal = Journal::open(&dir, &key, quiet()).unwrap();
        let on_disk: BTreeMap<u64, String> = records(&journal)
            .into_iter()
            .map(|r| (r.seq, r.hash.to_string()))
            .collect();
        for (seq, hash) in &acked {
            assert_eq!(on_disk.get(seq), Some(hash), "round {round}, record {seq}");
        }
        journal.close().unwrap();
        let report = verify(
            &dir,
            &VerifyOptions {
                expected_signer: Some(key.public_key()),
                ..VerifyOptions::default()
            },
        )
        .unwrap();
        assert!(report.is_intact(), "round {round}: {:?}", report.problems);
        assert!(report.torn_tail.is_none());
        assert_eq!(report.covered_seq, report.records);
    }
    assert!(acked.len() >= 1000, "{}", acked.len());
}
