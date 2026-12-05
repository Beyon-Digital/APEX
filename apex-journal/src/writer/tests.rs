//! The writer with its fsync held or failed on demand.

use super::*;
use crate::{verify, ActorKind};
use serde_json::json;
use std::sync::{mpsc, Condvar};

#[derive(Default)]
struct GateState {
    /// Fsyncs allowed to finish.
    permits: u64,
    /// Fsyncs started.
    started: u64,
    /// Records in each write.
    writes: Vec<usize>,
    fail_write: bool,
    fail_sync: bool,
}

#[derive(Default)]
struct Gate {
    state: Mutex<GateState>,
    changed: Condvar,
}

impl Gate {
    fn set(&self, change: impl FnOnce(&mut GateState)) {
        change(&mut self.state.lock().unwrap());
        self.changed.notify_all();
    }

    fn allow(&self, syncs: u64) {
        self.set(|s| s.permits += syncs);
    }

    fn wait_for_sync(&self, number: u64) {
        let state = self.state.lock().unwrap();
        let (_state, timeout) = self
            .changed
            .wait_timeout_while(state, Duration::from_secs(10), |s| s.started < number)
            .unwrap();
        assert!(
            !timeout.timed_out(),
            "the writer never reached fsync {number}"
        );
    }

    fn writes(&self) -> Vec<usize> {
        self.state.lock().unwrap().writes.clone()
    }
}

struct Gated {
    file: File,
    gate: Arc<Gate>,
}

impl LogSink for Gated {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        let fail = {
            let mut state = self.gate.state.lock().unwrap();
            state
                .writes
                .push(bytes.iter().filter(|b| **b == b'\n').count());
            state.fail_write
        };
        if fail {
            // A full disk: some of it lands.
            self.file.write_all(&bytes[..bytes.len() / 2])?;
            return Err(std::io::Error::other("no space left"));
        }
        self.file.write_all(bytes)
    }

    fn sync(&mut self) -> std::io::Result<()> {
        let mut state = self.gate.state.lock().unwrap();
        state.started += 1;
        self.gate.changed.notify_all();
        while state.permits == 0 {
            state = self.gate.changed.wait(state).unwrap();
        }
        state.permits -= 1;
        if state.fail_sync {
            return Err(std::io::Error::other("input/output error"));
        }
        self.file.sync_data()
    }
}

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "apex-journal-writer-{name}-{}-{}",
            std::process::id(),
            now_us()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn quiet() -> Options {
    Options {
        checkpoint_every: 0,
        checkpoint_idle: None,
        ..Options::default()
    }
}

fn gated(dir: &Dir, key: &DeviceKey, options: Options) -> (Journal, Arc<Gate>) {
    let gate = Arc::new(Gate::default());
    let held = gate.clone();
    let journal = Journal::open_with(&dir.0, key, options, move |file| {
        Box::new(Gated { file, gate: held })
    })
    .unwrap();
    (journal, gate)
}

fn event(n: u64) -> NewEvent {
    NewEvent::new(
        Actor::new(ActorKind::User, "tester"),
        "order.note",
        json!({ "n": n }),
    )
}

/// Wait on another thread, so the test can see whether the commit has been acknowledged.
fn watch(pending: Pending) -> mpsc::Receiver<Result<Commit, JournalError>> {
    let (send, receive) = mpsc::channel();
    std::thread::spawn(move || send.send(pending.wait()));
    receive
}

#[test]
fn a_commit_is_acknowledged_only_after_its_fsync() {
    let dir = Dir::new("ack");
    let (journal, gate) = gated(&dir, &DeviceKey::generate().unwrap(), quiet());
    let outcome = watch(journal.append(event(1)).unwrap());
    gate.wait_for_sync(1);
    assert!(
        outcome.recv_timeout(Duration::from_millis(100)).is_err(),
        "acknowledged while the fsync was still running"
    );
    assert_eq!(journal.head().seq, 1);
    let mut seen = 0;
    journal.replay(1, |_| seen += 1).unwrap();
    assert_eq!(seen, 1, "replay shows only what is durable");
    gate.allow(1);
    let commit = outcome
        .recv_timeout(Duration::from_secs(10))
        .unwrap()
        .unwrap();
    assert_eq!(commit.seq, 2);
    assert_eq!(journal.head(), commit);
}

#[test]
fn events_that_arrive_during_an_fsync_share_the_next_one() {
    for (max_batch, expected) in [(1024, vec![1, 100]), (40, vec![1, 40, 40, 20])] {
        let dir = Dir::new("group");
        let options = Options {
            max_batch,
            ..quiet()
        };
        let (journal, gate) = gated(&dir, &DeviceKey::generate().unwrap(), options);
        let first = journal.append(event(0)).unwrap();
        gate.wait_for_sync(1);
        let rest: Vec<_> = (1..=100)
            .map(|n| journal.append(event(n)).unwrap())
            .collect();
        gate.allow(expected.len() as u64);
        assert_eq!(first.wait().unwrap().seq, 2);
        for (index, pending) in rest.into_iter().enumerate() {
            assert_eq!(pending.wait().unwrap().seq, index as u64 + 3);
        }
        assert_eq!(gate.writes(), expected);
        let stats = journal.stats();
        assert_eq!((stats.records, stats.batches), (101, expected.len() as u64));
        let mut batches = Vec::new();
        journal.replay(3, |r| batches.push(r.batch)).unwrap();
        assert_eq!(batches[0], 3);
        assert_eq!(batches[39], 3);
        assert_eq!(batches[40], if max_batch == 40 { 43 } else { 3 });
    }
}

#[test]
fn a_full_queue_refuses_rather_than_blocks() {
    let dir = Dir::new("full");
    let options = Options {
        queue_capacity: 2,
        ..quiet()
    };
    let (journal, gate) = gated(&dir, &DeviceKey::generate().unwrap(), options);
    let first = journal.append(event(0)).unwrap();
    gate.wait_for_sync(1);
    let queued = [
        journal.append(event(1)).unwrap(),
        journal.append(event(2)).unwrap(),
    ];
    assert!(matches!(
        journal.append(event(3)),
        Err(JournalError::QueueFull)
    ));
    gate.allow(2);
    first.wait().unwrap();
    for pending in queued {
        pending.wait().unwrap();
    }
}

#[test]
fn a_failed_fsync_stops_the_journal() {
    let dir = Dir::new("sync");
    let key = DeviceKey::generate().unwrap();
    let (journal, gate) = gated(&dir, &key, quiet());
    gate.set(|s| s.fail_sync = true);
    let first = journal.append(event(0)).unwrap();
    gate.wait_for_sync(1);
    let queued = journal.append(event(1)).unwrap();
    gate.allow(1);
    for pending in [first, queued] {
        assert!(matches!(pending.wait(), Err(JournalError::Poisoned(_))));
    }
    // The disk may well work again; the journal does not try.
    gate.set(|s| {
        s.fail_sync = false;
        s.permits = 10;
    });
    assert!(matches!(
        journal.append(event(2)),
        Err(JournalError::Poisoned(_))
    ));
    assert!(matches!(
        journal.checkpoint(),
        Err(JournalError::Poisoned(_))
    ));
    assert_eq!(journal.head().seq, 1);
    assert_eq!(gate.writes(), [1], "nothing is written after the failure");
    assert!(matches!(journal.close(), Err(JournalError::Poisoned(_))));
    let checkpoints = std::fs::read_to_string(dir.0.join(CHECKPOINT_FILE)).unwrap();
    assert_eq!(checkpoints.lines().count(), 1, "nothing unsynced is signed");
    // Reopening reads what is really there; here the unacknowledged record made it.
    let journal = Journal::open(&dir.0, &key, quiet()).unwrap();
    assert_eq!(journal.head().seq, 2);
}

#[test]
fn a_write_that_fails_part_way_is_repaired_on_the_next_open() {
    let dir = Dir::new("write");
    let key = DeviceKey::generate().unwrap();
    let (journal, gate) = gated(&dir, &key, quiet());
    gate.set(|s| s.fail_write = true);
    assert!(matches!(
        journal.append(event(0)).unwrap().wait(),
        Err(JournalError::Poisoned(_))
    ));
    drop(journal);
    let journal = Journal::open(&dir.0, &key, quiet()).unwrap();
    assert_eq!(journal.recoveries().len(), 1);
    assert_eq!(journal.recoveries()[0].last_good_seq, 1);
    assert_eq!(journal.head().seq, 2);
}

#[test]
fn a_hole_in_the_last_batch_is_cut_with_what_follows_it() {
    let dir = Dir::new("hole");
    let key = DeviceKey::generate().unwrap();
    let (journal, gate) = gated(&dir, &key, quiet());
    let first = journal.append(event(0)).unwrap();
    gate.wait_for_sync(1);
    let rest: Vec<_> = (1..=20)
        .map(|n| journal.append(event(n)).unwrap())
        .collect();
    gate.allow(2);
    first.wait().unwrap();
    for pending in rest {
        pending.wait().unwrap();
    }
    // Power fails during the second batch: a page in its middle never arrives, later ones do.
    let image = Dir::new("hole-image");
    for name in [JOURNAL_FILE, CHECKPOINT_FILE] {
        std::fs::copy(dir.0.join(name), image.0.join(name)).unwrap();
    }
    let path = image.0.join(JOURNAL_FILE);
    let mut bytes = std::fs::read(&path).unwrap();
    let starts: Vec<usize> = std::iter::once(0)
        .chain(
            bytes
                .iter()
                .enumerate()
                .filter(|(_, b)| **b == b'\n')
                .map(|(i, _)| i + 1),
        )
        .collect();
    // Record 10 is the line starting at starts[9]; wipe from inside it into record 12.
    bytes[starts[9] + 30..starts[11] + 30].fill(0);
    std::fs::write(&path, &bytes).unwrap();

    let found = verify(&image.0, &VerifyOptions::default()).unwrap();
    assert!(found.is_intact(), "{:?}", found.problems);
    assert_eq!(found.records, 9);
    let journal = Journal::open(&image.0, &key, quiet()).unwrap();
    assert_eq!(journal.recoveries()[0].last_good_seq, 9);
    assert_eq!(
        journal.recoveries()[0].bytes,
        (bytes.len() - starts[9]) as u64
    );
    assert_eq!(journal.head().seq, 10);
    journal.close().unwrap();
    assert!(verify(&image.0, &VerifyOptions::default())
        .unwrap()
        .is_intact());
}
