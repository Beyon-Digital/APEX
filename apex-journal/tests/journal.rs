mod common;

use apex_journal::{
    Actor, ActorKind, Checkpoint, CodeRef, DeviceKey, Hash, Journal, JournalError, ModelRef,
    NewEvent, Options,
};
use apex_model::{ClientOrderId, OrderEvent, OrderLifecycle, OrderState, Qty};
use common::*;
use serde_json::json;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn checkpoints(dir: &std::path::Path) -> Vec<Checkpoint> {
    lines(&checkpoint_path(dir))
        .iter()
        // A writer may be in the middle of the last one.
        .filter(|line| line.ends_with(b"\n"))
        .map(|line| {
            std::str::from_utf8(line)
                .unwrap()
                .trim_end()
                .parse()
                .unwrap()
        })
        .collect()
}

#[test]
fn a_new_journal_starts_with_a_genesis_record_and_a_signed_checkpoint() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    let all = records(&journal);
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].seq, 1);
    assert_eq!(all[0].kind, "journal.genesis");
    assert_eq!(all[0].prev, Hash::ZERO);
    assert_eq!(all[0].actor.kind, ActorKind::System);
    assert_eq!(all[0].payload["public_key"], key.public_key().to_string());
    assert_eq!(all[0].payload["journal_id"], journal.journal_id());
    assert_eq!(journal.head().seq, 1);
    assert_eq!(journal.head().hash, all[0].hash);

    let checkpoints = checkpoints(dir.path());
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0].seq, 1);
    assert_eq!(checkpoints[0].head, all[0].hash);
    assert_eq!(checkpoints[0].public_key, key.public_key());
    assert!(checkpoints[0].verify_signature());
    let mut forged = checkpoints[0].clone();
    forged.seq = 2;
    assert!(!forged.verify_signature());
}

#[test]
fn appended_events_are_numbered_chained_and_replayed_in_order() {
    let dir = TempDir::new();
    let journal = open(dir.path(), &key());
    let actor = Actor::new(ActorKind::Automation, "rule-7")
        .with_session("run-1")
        .with_code(CodeRef {
            version: 3,
            hash: "ab".repeat(32),
        })
        .with_model(ModelRef {
            id: "m-1".into(),
            version: Some(2),
        });
    let payload = json!({"text": "line\nbreak \u{0} ✓", "price": "101.5"});
    let first = journal
        .append(NewEvent::new(
            actor.clone(),
            "order.submitted",
            payload.clone(),
        ))
        .unwrap()
        .wait()
        .unwrap();
    assert_eq!(first.seq, 2);
    append(&journal, 4);

    let all = records(&journal);
    assert_eq!(all.len(), 6);
    for (index, record) in all.iter().enumerate() {
        assert_eq!(record.seq, index as u64 + 1);
        assert_eq!(record.batch, record.seq, "each was waited for on its own");
        if index > 0 {
            assert_eq!(record.prev, all[index - 1].hash);
            assert!(record.ts_us > 1_700_000_000_000_000);
        }
    }
    assert_eq!(all[1].hash, first.hash);
    assert_eq!(all[1].actor, actor);
    assert_eq!(all[1].kind, "order.submitted");
    assert_eq!(all[1].payload, payload);

    let mut tail = Vec::new();
    journal.replay(5, |record| tail.push(record.seq)).unwrap();
    assert_eq!(tail, [5, 6]);
    // One record per line, whatever the payload holds.
    assert_eq!(lines(&journal_path(dir.path())).len(), 6);
}

#[test]
fn acknowledged_commits_survive_reopen() {
    let dir = TempDir::new();
    let key = key();
    let mut acked = BTreeMap::new();
    for round in 0..5u64 {
        let journal = open(dir.path(), &key);
        for n in 0..20 {
            let commit = journal
                .append(event(round * 100 + n))
                .unwrap()
                .wait()
                .unwrap();
            acked.insert(commit.seq, (commit.hash, round * 100 + n));
        }
        let all = records(&journal);
        assert_eq!(all.len(), acked.len() + 1);
        for record in &all[1..] {
            assert_eq!(
                acked[&record.seq],
                (record.hash, record.payload["n"].as_u64().unwrap())
            );
        }
        journal.close().unwrap();
    }
}

#[test]
fn acknowledged_commits_are_on_disk_before_the_journal_is_closed() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    let mut last = journal.head();
    for n in 0..30 {
        last = journal.append(event(n)).unwrap().wait().unwrap();
        let image = crash_image(dir.path());
        let reopened = open(image.path(), &key);
        assert_eq!(reopened.head(), last);
    }
    assert_eq!(last.seq, 31);
}

#[test]
fn concurrent_appenders_share_one_total_order() {
    const THREADS: u64 = 16;
    const EACH: u64 = 100;
    let dir = TempDir::new();
    let journal = Arc::new(open(dir.path(), &key()));
    let workers: Vec<_> = (0..THREADS)
        .map(|thread| {
            let journal = journal.clone();
            std::thread::spawn(move || {
                (0..EACH)
                    .map(|i| {
                        let n = thread * 1000 + i;
                        (journal.append(event(n)).unwrap().wait().unwrap(), n)
                    })
                    .collect::<Vec<_>>()
            })
        })
        .collect();
    let mut acked = BTreeMap::new();
    for worker in workers {
        let results = worker.join().unwrap();
        // One caller's events keep their order.
        assert!(results.windows(2).all(|w| w[0].0.seq < w[1].0.seq));
        for (commit, n) in results {
            assert!(acked.insert(commit.seq, (commit.hash, n)).is_none());
        }
    }
    let expected: Vec<u64> = (2..=THREADS * EACH + 1).collect();
    assert_eq!(acked.keys().copied().collect::<Vec<_>>(), expected);
    let all = records(&journal);
    for record in &all[1..] {
        assert_eq!(
            acked[&record.seq],
            (record.hash, record.payload["n"].as_u64().unwrap())
        );
    }
    let stats = journal.stats();
    assert_eq!(stats.records, THREADS * EACH);
    assert!(
        stats.batches < stats.records,
        "events waiting together must share an fsync: {stats:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn async_callers_can_await_durability() {
    let dir = TempDir::new();
    let journal = Arc::new(open(dir.path(), &key()));
    let tasks: Vec<_> = (0..50)
        .map(|n| {
            let journal = journal.clone();
            tokio::spawn(async move { journal.append(event(n)).unwrap().await.unwrap().seq })
        })
        .collect();
    let mut seqs = Vec::new();
    for task in tasks {
        seqs.push(task.await.unwrap());
    }
    seqs.sort_unstable();
    assert_eq!(seqs, (2..=51).collect::<Vec<_>>());
}

#[test]
fn appends_queued_without_waiting_are_all_written_on_close() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    let pending: Vec<_> = (0..500)
        .map(|n| journal.append(event(n)).unwrap())
        .collect();
    journal.close().unwrap();
    for (index, pending) in pending.into_iter().enumerate() {
        assert_eq!(pending.wait().unwrap().seq, index as u64 + 2);
    }
    assert_eq!(open(dir.path(), &key).head().seq, 501);
}

#[test]
fn only_one_writer_may_hold_a_journal() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    assert!(matches!(
        Journal::open(dir.path(), &key, quiet()),
        Err(JournalError::Locked(_))
    ));
    drop(journal);
    open(dir.path(), &key);
}

#[test]
fn an_event_that_does_not_belong_is_refused_before_it_is_queued() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    let actor = || Actor::new(ActorKind::User, "tester");
    let mut deep = json!(1);
    for _ in 0..200 {
        deep = json!([deep]);
    }
    let bad = [
        NewEvent::new(actor(), "", json!({})),
        NewEvent::new(actor(), "Order", json!({})),
        NewEvent::new(actor(), "order note", json!({})),
        NewEvent::new(actor(), "k".repeat(65), json!({})),
        // The journal's own records cannot be imitated.
        NewEvent::new(actor(), "journal.genesis", json!({})),
        NewEvent::new(Actor::new(ActorKind::User, ""), "order.note", json!({})),
        NewEvent::new(
            Actor::new(ActorKind::User, "x".repeat(300)),
            "order.note",
            json!({}),
        ),
        NewEvent::new(actor(), "order.note", json!("x".repeat(1 << 20))),
        // Writable but not readable back: it would poison every later verification.
        NewEvent::new(actor(), "order.note", deep),
    ];
    for event in bad {
        let kind = event.kind.clone();
        assert!(
            matches!(journal.append(event), Err(JournalError::InvalidEvent(_))),
            "{kind:?}"
        );
    }
    append(&journal, 1);
    assert_eq!(journal.head().seq, 2);
    journal.close().unwrap();
    open(dir.path(), &key);
}

#[test]
fn checkpoints_follow_the_record_count_and_cover_what_is_durable() {
    let dir = TempDir::new();
    let key = key();
    let options = Options {
        checkpoint_every: 10,
        checkpoint_idle: None,
        ..Options::default()
    };
    let journal = Journal::open(dir.path(), &key, options).unwrap();
    append(&journal, 25);
    // Asking is also a way of waiting for the writer to finish what came before.
    let asked = journal.checkpoint().unwrap();
    assert_eq!(asked.seq, 26);
    assert_eq!(asked.head, journal.head().hash);
    assert!(asked.verify_signature());
    let seqs: Vec<u64> = checkpoints(dir.path()).iter().map(|c| c.seq).collect();
    assert_eq!(seqs, [1, 11, 21, 26]);
    append(&journal, 2);
    journal.close().unwrap();
    assert_eq!(checkpoints(dir.path()).last().unwrap().seq, 28);
}

#[test]
fn an_idle_journal_checkpoints_its_tail() {
    let dir = TempDir::new();
    let options = Options {
        checkpoint_every: 0,
        checkpoint_idle: Some(Duration::from_millis(50)),
        ..Options::default()
    };
    let journal = Journal::open(dir.path(), &key(), options).unwrap();
    append(&journal, 3);
    let deadline = Instant::now() + Duration::from_secs(10);
    while checkpoints(dir.path()).last().unwrap().seq != 4 {
        assert!(Instant::now() < deadline, "no idle checkpoint");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn opening_signs_a_tail_that_a_crash_left_unsigned() {
    let dir = TempDir::new();
    let key = key();
    let journal = open(dir.path(), &key);
    append(&journal, 5);
    let image = crash_image(dir.path());
    let reopened = open(image.path(), &key);
    // Already signed when open returns, not only once something else is written.
    let newest = checkpoints(image.path()).pop().unwrap();
    assert_eq!((newest.seq, newest.head), (6, reopened.head().hash));
    reopened.close().unwrap();
    open(image.path(), &key).close().unwrap();
    assert_eq!(
        checkpoints(image.path()).len(),
        2,
        "a covered journal is not signed again"
    );
}

#[test]
fn a_device_key_is_kept_between_runs_and_readable_only_by_its_owner() {
    let dir = TempDir::new();
    let path = dir.path().join("keys").join("device.key");
    let first = DeviceKey::load_or_create(&path).unwrap();
    let second = DeviceKey::load_or_create(&path).unwrap();
    assert_eq!(first.public_key(), second.public_key());
    assert_ne!(first.public_key(), key().public_key());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let shown = format!("{first:?}");
    assert!(
        shown.len() < 120,
        "a key must not print its secret: {shown}"
    );
    std::fs::write(dir.path().join("broken.key"), b"not a key").unwrap();
    assert!(matches!(
        DeviceKey::load_or_create(&dir.path().join("broken.key")),
        Err(JournalError::Key(_))
    ));
    assert_eq!(
        std::fs::read(dir.path().join("broken.key")).unwrap(),
        b"not a key",
        "a damaged key is reported, never replaced"
    );
}

#[test]
fn an_order_can_be_rebuilt_from_the_journal_alone() {
    let dir = TempDir::new();
    let key = key();
    let id = ClientOrderId::generate();
    let quantity: Qty = "0.00000003".parse().unwrap();
    let events: Vec<OrderEvent> = vec![
        OrderEvent::Submit,
        OrderEvent::OutcomeUnknown {
            reason: "timed out".into(),
        },
        serde_json::from_value(
            json!({"type": "fill", "trade_id": "t1", "quantity": "0.00000001", "price": "64000.25"}),
        )
        .unwrap(),
    ];
    {
        let journal = open(dir.path(), &key);
        for step in &events {
            let payload = json!({"client_order_id": id, "quantity": quantity, "event": step});
            journal
                .append(NewEvent::new(
                    Actor::new(ActorKind::Strategy, "strategies/sma.py"),
                    "order.event",
                    payload,
                ))
                .unwrap()
                .wait()
                .unwrap();
        }
    }
    let journal = open(dir.path(), &key);
    let mut order: Option<OrderLifecycle> = None;
    journal
        .replay(2, |record| {
            let id: ClientOrderId =
                serde_json::from_value(record.payload["client_order_id"].clone()).unwrap();
            let quantity: Qty = serde_json::from_value(record.payload["quantity"].clone()).unwrap();
            order
                .get_or_insert_with(|| OrderLifecycle::new(id, quantity).unwrap())
                .apply(&serde_json::from_value(record.payload["event"].clone()).unwrap())
                .unwrap();
        })
        .unwrap();
    let order = order.unwrap();
    assert_eq!(order.state(), OrderState::PartiallyFilled);
    assert_eq!(order.remaining(), "0.00000002".parse().unwrap());
}
