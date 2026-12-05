//! The simulator's journal depends on what happened and on nothing else.

use apex_journal::{Actor, ActorKind, Hash, NewEvent};
use apex_oms::EventLog;
use apex_sim::SimLog;
use chrono::{TimeZone, Utc};
use serde_json::{json, Value};

fn event(kind: &str, payload: Value) -> NewEvent {
    NewEvent::new(Actor::new(ActorKind::Strategy, "t"), kind, payload)
}

fn run(payloads: &[Value]) -> SimLog {
    let log = SimLog::new();
    for (i, payload) in payloads.iter().enumerate() {
        log.set_time(Utc.timestamp_opt(1_000 + i as i64, 0).unwrap());
        drop(log.append(event("sim.test", payload.clone())).unwrap());
    }
    log
}

#[test]
fn the_same_events_at_the_same_times_give_the_same_hash() {
    let payloads = [json!({"b": 2, "a": {"y": 1, "x": 2}}), json!([1, 2])];
    let first = run(&payloads);
    assert_eq!(first.head(), run(&payloads).head());
    // The order keys were written in does not matter.
    let reordered = serde_json::from_str(r#"{"a":{"x":2,"y":1},"b":2}"#).unwrap();
    assert_eq!(first.head(), run(&[reordered, json!([1, 2])]).head());
}

#[test]
fn any_difference_changes_the_hash() {
    let base = run(&[json!({"a": 1}), json!({"a": 2})]).head();
    assert_ne!(base, run(&[json!({"a": 1}), json!({"a": 3})]).head());
    assert_ne!(base, run(&[json!({"a": 2}), json!({"a": 1})]).head());
    assert_ne!(base, run(&[json!({"a": 1})]).head());

    let later = SimLog::new();
    for (i, payload) in [json!({"a": 1}), json!({"a": 2})].into_iter().enumerate() {
        later.set_time(Utc.timestamp_opt(2_000 + i as i64, 0).unwrap());
        drop(later.append(event("sim.test", payload)).unwrap());
    }
    assert_ne!(base, later.head(), "simulated time is part of the record");
}

#[test]
fn records_replay_in_order_and_chain() {
    let log = run(&[json!(1), json!(2), json!(3)]);
    let mut records = Vec::new();
    log.replay(&mut |record| records.push(record)).unwrap();
    assert_eq!(records, log.records());
    assert_eq!(records.len(), 3);
    assert_eq!(records[0].prev, Hash::ZERO);
    for (i, pair) in records.windows(2).enumerate() {
        assert_eq!(pair[1].prev, pair[0].hash);
        assert_eq!(pair[1].seq, i as u64 + 2);
    }
    assert_eq!(records[2].hash, log.head());
    assert_eq!(records[2].ts_us, 1_002_000_000);
}
