//! Switching a rule on and off. A live rule orders without asking once on, so switching one on
//! takes a confirmation of exactly the definition its owner was shown, and is put in the audit
//! trail first. Switching off is never refused.
//!
//! Design: `docs/superpowers/specs/2026-12-05-live-automation-confirm-design.md`.

use apex_core::application::automation::{with_actor, AutomationRule};
use apex_core::ports::audit::OrderAuditEvent;
use serde::Serialize;

use super::{automation_label, check_broker_allowed, AutomationDto};
use crate::ledger::Ledger;
use crate::state::AppState;

/// What switching a rule on would switch on.
#[derive(Debug, Serialize)]
pub struct AutomationPreviewDto {
    pub rule: AutomationDto,
    pub live: bool,
    /// Send it with `set_automation_enabled`. None for a paper rule, which needs none.
    pub confirmation_id: Option<String>,
    pub expires_in_secs: u64,
}

/// Why a live rule may not be switched on at all, whoever confirms it.
fn check_may_go_live(state: &AppState, rule: &AutomationRule) -> Result<(), String> {
    if let Some(reason) = crate::broker_runtime::live_block_reason(&rule.broker_id) {
        return Err(reason.to_string());
    }
    check_broker_allowed(state, &rule.broker_id)
}

/// The rule as it is now and, for a live one, the confirmation that switches exactly it on.
pub(crate) fn preview_enable(state: &AppState, id: &str) -> Result<AutomationPreviewDto, String> {
    let rule = state
        .automations
        .get(id)
        .ok_or_else(|| format!("Unknown automation {id}"))?;
    let (confirmation_id, expires_in_secs) = if rule.is_live() {
        check_may_go_live(state, &rule)?;
        let (confirmation, ttl) = state
            .live_guard
            .issue_automation_confirmation(&rule.definition());
        (Some(confirmation), ttl)
    } else {
        (None, 0)
    };
    Ok(AutomationPreviewDto {
        live: rule.is_live(),
        rule: AutomationDto::from(&rule),
        confirmation_id,
        expires_in_secs,
    })
}

/// Switch a confirmed live rule on. The audit trail takes it before the rule is on: nothing may
/// trade live unrecorded.
fn switch_live_on(
    state: &AppState,
    rule: &AutomationRule,
    confirmation: Option<&str>,
) -> Result<(), String> {
    check_may_go_live(state, rule)?;
    let definition = rule.definition();
    state
        .live_guard
        .consume_automation_confirmation(confirmation.unwrap_or_default(), &definition)?;
    state
        .otm
        .record_audit_event(OrderAuditEvent {
            order_id: String::new(),
            broker_id: String::new(),
            event: "automation_live_enabled".into(),
            actor: "user".into(),
            source: None,
            data: serde_json::json!({
                "rule_id": rule.id,
                "name": rule.name,
                "broker_id": rule.broker_id,
                "definition": definition,
                "definition_sha256": Ledger::sha256_hex(definition.as_bytes()),
            }),
        })
        .map_err(|e| {
            format!("The automation was not switched on: the audit log could not record it ({e}).")
        })?;
    with_actor("user", || {
        state.automations.switch_on(&rule.id, &definition)
    })
    .map_err(|e| e.to_string())
}

/// What the owner asked of a rule's switch, logged in the activity log. `Ok(false)` when there is
/// no such rule.
pub(crate) fn set_enabled_as_user(
    state: &AppState,
    id: &str,
    enabled: bool,
    confirmation: Option<&str>,
) -> Result<bool, String> {
    let label = automation_label(state, id);
    let going_live = state
        .automations
        .get(id)
        .filter(|rule| enabled && rule.is_live() && !rule.enabled);
    let confirmed = going_live.is_some();
    let result = match going_live {
        Some(rule) => switch_live_on(state, &rule, confirmation).map(|()| true),
        None => with_actor("user", || state.automations.set_enabled(id, enabled))
            .map_err(|e| e.to_string()),
    };
    let (summary, error) = match &result {
        // Nothing there, so nothing happened.
        Ok(false) => return result,
        Ok(true) => {
            let verb = if enabled { "Enabled" } else { "Disabled" };
            let how = if confirmed { " (live, confirmed)" } else { "" };
            (format!("{verb} automation {label}{how}"), None)
        }
        Err(error) => {
            let verb = if enabled { "enable" } else { "disable" };
            (
                format!("Could not {verb} automation {label}"),
                Some(error.clone()),
            )
        }
    };
    crate::activity::record(
        state,
        "user",
        "automation.toggle",
        "automation",
        id,
        &summary,
        error.is_none(),
        error,
    );
    result
}
