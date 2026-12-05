//! What the app tells the shadow, and how it is written on the journal.

use apex_core::ports::audit::OrderAuditEvent;
use apex_journal::{Actor, ActorKind, CodeRef, ModelRef, NewEvent};
use serde_json::{json, Value};

/// Longest actor field the journal takes.
const MAX_ACTOR_BYTES: usize = 256;
/// Fields that carry a venue's or a library's own words, which may quote a request.
const FREE_TEXT: [&str; 4] = ["reason", "lookup_error", "rejection_reason", "failed"];

/// One thing the app did or heard.
pub(super) struct Observation {
    pub event: OrderAuditEvent,
    /// Whether the old ledger took the event. `None` for what is not offered to it.
    pub ledger_recorded: Option<bool>,
    pub observed_at_us: i64,
}

impl Observation {
    pub fn new(event: OrderAuditEvent, ledger_recorded: Option<bool>) -> Self {
        Self {
            event,
            ledger_recorded,
            observed_at_us: chrono::Utc::now().timestamp_micros(),
        }
    }

    /// Remove credentials from error texts, before anything is written.
    pub fn redact(&mut self) {
        redact(&mut self.event.data, false);
    }

    /// The `app.<event>` record.
    pub fn to_journal(&self, session: &str) -> Result<NewEvent, String> {
        let event = &self.event;
        let source = serde_json::to_value(&event.source).map_err(|e| e.to_string())?;
        Ok(NewEvent::new(
            self.actor(session),
            kind_of(&event.event),
            json!({
                "order_id": event.order_id,
                "broker_id": event.broker_id,
                "event": event.event,
                "actor": event.actor,
                "source": source,
                "data": event.data,
                "ledger_recorded": self.ledger_recorded,
                "observed_at_us": self.observed_at_us,
            }),
        ))
    }

    /// Who acted, naming the exact rule, strategy or model version where the event does.
    pub fn actor(&self, session: &str) -> Actor {
        let event = &self.event;
        let kind = match event.actor.as_str() {
            "user" => ActorKind::User,
            "strategy" => ActorKind::Strategy,
            "automation" => ActorKind::Automation,
            "copilot" => ActorKind::Copilot,
            "system" => ActorKind::System,
            "external" => ActorKind::External,
            _ => ActorKind::Unattributed,
        };
        let source = event.source.as_ref();
        let id = source
            .into_iter()
            .flat_map(|source| [source.id.as_str(), source.kind.as_str()])
            .chain([event.actor.as_str()])
            .find(|id| !id.is_empty())
            .unwrap_or("unknown");
        let mut actor = Actor::new(kind, clip(id)).with_session(session);
        let Some(source) = source else {
            return actor;
        };
        if let (Some(version), Some(hash)) = (source.version, &source.hash) {
            actor = actor.with_code(CodeRef {
                version,
                hash: clip(hash),
            });
        }
        if let Some(model) = &source.model_id {
            actor = actor.with_model(ModelRef {
                id: clip(model),
                version: source.model_version,
            });
        }
        actor
    }
}

fn kind_of(event: &str) -> String {
    let name: String = event
        .chars()
        .take(56)
        .map(|c| match c {
            'a'..='z' | '0'..='9' | '.' | '_' | '-' => c,
            _ => '_',
        })
        .collect();
    format!("app.{name}")
}

fn clip(text: &str) -> String {
    let mut end = text.len().min(MAX_ACTOR_BYTES);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// Remove credentials a venue's error text may quote. The journal is not encrypted.
fn redact(value: &mut Value, free_text: bool) {
    match value {
        Value::String(text) if free_text => {
            *text = crate::commands::settings::scrub_error(text, &[]);
        }
        Value::Array(items) => items.iter_mut().for_each(|item| redact(item, free_text)),
        Value::Object(map) => map
            .iter_mut()
            .for_each(|(key, item)| redact(item, free_text || FREE_TEXT.contains(&key.as_str()))),
        _ => {}
    }
}
