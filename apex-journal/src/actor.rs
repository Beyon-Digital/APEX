//! Who did something, precisely enough to find the exact code or model version.

use serde::{Deserialize, Serialize};

const MAX_FIELD_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActorKind {
    User,
    Strategy,
    Automation,
    Copilot,
    /// APEX itself.
    System,
    /// Something outside APEX, such as an order placed at the broker directly.
    External,
    /// The caller did not say. Visible as such.
    Unattributed,
}

/// The version of the strategy or automation that acted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeRef {
    pub version: u32,
    /// Content hash of that version.
    pub hash: String,
}

/// The model that produced the signal, when one did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelRef {
    pub id: String,
    pub version: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Actor {
    pub kind: ActorKind,
    /// OS user, strategy path, automation rule id, copilot turn id or component name.
    pub id: String,
    /// The app run or strategy session the action belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<CodeRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<ModelRef>,
}

impl Actor {
    pub fn new(kind: ActorKind, id: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
            session: None,
            code: None,
            model: None,
        }
    }

    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    pub fn with_code(mut self, code: CodeRef) -> Self {
        self.code = Some(code);
        self
    }

    pub fn with_model(mut self, model: ModelRef) -> Self {
        self.model = Some(model);
        self
    }

    pub(crate) fn validate(&self) -> Result<(), String> {
        if self.id.is_empty() {
            return Err("the actor has no id".into());
        }
        let fields = [
            Some(&self.id),
            self.session.as_ref(),
            self.code.as_ref().map(|c| &c.hash),
            self.model.as_ref().map(|m| &m.id),
        ];
        if fields
            .into_iter()
            .flatten()
            .any(|f| f.len() > MAX_FIELD_BYTES)
        {
            return Err(format!("an actor field is over {MAX_FIELD_BYTES} bytes"));
        }
        Ok(())
    }
}
