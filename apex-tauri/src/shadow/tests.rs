//! The shadow against a real journal in temporary folders. No broker is contacted.

mod app;
mod book;
mod breaks;
mod journal;

use super::*;
use apex_core::ports::audit::{OrderAuditEvent, OrderAuditSource};
use apex_journal::{Record, VerifyOptions, JOURNAL_FILE};
use serde_json::{json, Value};
use std::path::Path;

/// A data folder removed when dropped.
pub struct Temp(pub PathBuf);

impl Temp {
    pub fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("apex-shadow-{name}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn journal(&self) -> PathBuf {
        self.0.join(JOURNAL_DIR)
    }

    pub fn key(&self) -> PathBuf {
        self.0.join(KEY_DIR).join(KEY_FILE)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Comparisons happen only when a test asks.
pub fn options(dir: &Temp) -> ShadowOptions {
    let mut options = ShadowOptions::new(dir.0.clone());
    options.compare_every = Duration::from_secs(3600);
    options
}

pub fn start(dir: &Temp) -> Arc<Shadow> {
    let shadow = Shadow::start(options(dir));
    shadow.flush();
    shadow
}

pub fn stop(shadow: &Shadow) {
    assert!(
        shadow.shutdown(Duration::from_secs(20)),
        "the shadow did not close"
    );
}

/// Every record of a closed journal, after checking that it verifies.
pub fn records(dir: &Temp) -> Vec<Record> {
    let mut out = Vec::new();
    apex_journal::replay(&dir.journal(), &VerifyOptions::default(), 1, |record| {
        out.push(record)
    })
    .expect("the journal verifies");
    out
}

pub fn of_kind(records: &[Record], kind: &str) -> Vec<Record> {
    records.iter().filter(|r| r.kind == kind).cloned().collect()
}

pub fn event(broker: &str, order: &str, name: &str, data: Value) -> OrderAuditEvent {
    OrderAuditEvent {
        order_id: order.into(),
        broker_id: broker.into(),
        event: name.into(),
        actor: "user".into(),
        source: Some(OrderAuditSource::new("manual", "")),
        data,
    }
}

pub fn activity(dir: &Path, action: &str) -> Vec<crate::activity::ActivityDto> {
    crate::activity::read(dir, 1000, None, Some("journal"))
        .into_iter()
        .filter(|entry| entry.action == action)
        .collect()
}

pub fn intent(request: &str) -> Value {
    json!({"request_id": request, "live": false, "confirmed": null, "request": {
        "symbol": "AAPL", "side": "buy", "order_type": "market", "quantity": 2.0,
        "price": null, "stop_price": null, "tag": null, "broker_params": null}})
}

pub fn journal_lines(dir: &Temp) -> String {
    std::fs::read_to_string(dir.journal().join(JOURNAL_FILE)).unwrap()
}
