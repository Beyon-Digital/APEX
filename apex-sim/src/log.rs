//! The order manager's event log for a simulation: in memory, stamped with simulated time and
//! hash-chained, so that two runs can be compared by one hash. It is not an `apex-journal` file:
//! nothing is written to disk or signed.

use crate::Time;
use apex_journal::{Hash, JournalError, NewEvent, Record};
use apex_oms::{CommitFuture, EventLog};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::{Mutex, MutexGuard, PoisonError};

const DOMAIN: &[u8] = b"apex-sim-record-v1\n";

#[derive(Default)]
struct Inner {
    records: Vec<Record>,
    now_us: i64,
}

#[derive(Default)]
pub struct SimLog(Mutex<Inner>);

impl SimLog {
    pub fn new() -> Self {
        Self::default()
    }

    /// The time the following records are stamped with.
    pub fn set_time(&self, now: Time) {
        self.inner().now_us = now.timestamp_micros();
    }

    /// The hash of the last record, which covers every record before it.
    pub fn head(&self) -> Hash {
        self.inner()
            .records
            .last()
            .map_or(Hash::ZERO, |record| record.hash)
    }

    pub fn records(&self) -> Vec<Record> {
        self.inner().records.clone()
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// JSON with object keys in order, whatever order they were built in.
pub(crate) fn canonical(value: &Value, out: &mut String) {
    match value {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort_unstable();
            out.push('{');
            for (i, key) in keys.into_iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&Value::String(key.clone()).to_string());
                out.push(':');
                canonical(&map[key], out);
            }
            out.push('}');
        }
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                canonical(item, out);
            }
            out.push(']');
        }
        scalar => out.push_str(&scalar.to_string()),
    }
}

impl EventLog for SimLog {
    fn append(&self, event: NewEvent) -> Result<CommitFuture, JournalError> {
        let refuse = |e: serde_json::Error| JournalError::InvalidEvent(e.to_string());
        let mut body = String::new();
        canonical(
            &serde_json::to_value(&event.actor).map_err(refuse)?,
            &mut body,
        );
        body.push('\n');
        body.push_str(&event.kind);
        body.push('\n');
        canonical(&event.payload, &mut body);

        let mut inner = self.inner();
        let seq = inner.records.len() as u64 + 1;
        let prev = inner.records.last().map_or(Hash::ZERO, |r| r.hash);
        let ts_us = inner.now_us;
        let mut hasher = Sha256::new();
        hasher.update(DOMAIN);
        hasher.update(prev.0);
        hasher.update(seq.to_be_bytes());
        hasher.update(ts_us.to_be_bytes());
        hasher.update(body.as_bytes());
        let hash = Hash(hasher.finalize().into());
        inner.records.push(Record {
            seq,
            batch: seq,
            ts_us,
            actor: event.actor,
            kind: event.kind,
            payload: event.payload,
            prev,
            hash,
        });
        // Nothing waits: the log is only memory.
        let commit = apex_journal::Commit { seq, hash };
        Ok(Box::pin(std::future::ready(Ok(commit))))
    }

    fn replay(&self, visit: &mut dyn FnMut(Record)) -> Result<(), JournalError> {
        for record in self.records() {
            visit(record);
        }
        Ok(())
    }
}
