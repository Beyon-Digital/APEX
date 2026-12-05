//! A live automation orders without asking once on, so only its owner's confirmation switches it
//! on, whichever way the request comes in.

use super::switch::{preview_enable, set_enabled_as_user};
use super::*;
use crate::test_kite::{app, App};
use apex_core::application::automation::AutomationKind;
use apex_core::ports::audit::{OrderAuditEvent, OrderAuditSink};

fn request(broker: &str) -> CreateAutomationDto {
    CreateAutomationDto {
        name: "rule".into(),
        kind: "model_signal".into(),
        symbol: "INFY.NS".into(),
        model_id: "m".into(),
        interval_secs: 60,
        quantity: 10.0,
        threshold: 0.5,
        broker_id: broker.into(),
        allow_short: false,
    }
}

fn create(app: &App, broker: &str) -> String {
    create_automation_as(request(broker), &app.state, "user")
        .unwrap()
        .id
}

fn on(app: &App, id: &str) -> bool {
    app.state.automations.get(id).unwrap().enabled
}

fn confirmation(app: &App, id: &str) -> String {
    preview_enable(&app.state, id)
        .unwrap()
        .confirmation_id
        .expect("a live rule gets a confirmation")
}

fn switch(app: &App, id: &str, enabled: bool, confirmation: Option<&str>) -> Result<bool, String> {
    set_enabled_as_user(&app.state, id, enabled, confirmation)
}

fn confirmed_events(app: &App) -> Vec<OrderAuditEvent> {
    app.trail
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| e.event == "automation_live_enabled")
        .cloned()
        .collect()
}

#[tokio::test]
async fn a_live_rule_is_created_off_and_a_paper_rule_on() {
    let app = app("switch-create").await;
    let live = create_automation_as(request("zerodha"), &app.state, "user").unwrap();
    assert!(!live.enabled && !on(&app, &live.id));
    let paper = create_automation_as(request("paper"), &app.state, "user").unwrap();
    assert!(paper.enabled);
}

#[tokio::test]
async fn a_live_rule_is_not_switched_on_without_a_confirmation_of_its_own() {
    let app = app("switch-unconfirmed").await;
    let id = create(&app, "zerodha");
    for confirmation in [None, Some("bogus")] {
        let refused = switch(&app, &id, true, confirmation).unwrap_err();
        assert!(refused.contains("not confirmed"), "{refused}");
    }
    // A confirmation of an order is not one of a rule.
    let order = rule_order_request(
        &app.state.automations.get(&id).unwrap(),
        crate::commands::signal_policy::Intent::Buy,
        10.0,
    );
    let (other, _) = app.state.live_guard.issue_confirmation("zerodha", &order);
    assert!(switch(&app, &id, true, Some(&other)).is_err());
    assert!(!on(&app, &id));
    assert!(confirmed_events(&app).is_empty());
}

#[tokio::test]
async fn a_confirmed_live_rule_is_switched_on_once_and_the_audit_trail_says_so() {
    let app = app("switch-confirmed").await;
    let id = create(&app, "zerodha");
    let preview = preview_enable(&app.state, &id).unwrap();
    assert!(preview.live && preview.expires_in_secs > 0);
    assert_eq!(preview.rule.id, id);
    let confirmation = preview.confirmation_id.unwrap();
    assert_eq!(switch(&app, &id, true, Some(&confirmation)), Ok(true));
    assert!(on(&app, &id));
    let events = confirmed_events(&app);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].actor, "user");
    assert_eq!(events[0].data["rule_id"], id.as_str());
    assert_eq!(events[0].data["broker_id"], "zerodha");
    let definition = app.state.automations.get(&id).unwrap().definition();
    assert_eq!(events[0].data["definition"], definition.as_str());
    // Single use.
    assert_eq!(switch(&app, &id, false, None), Ok(true));
    assert!(switch(&app, &id, true, Some(&confirmation)).is_err());
    assert!(!on(&app, &id));
}

#[tokio::test]
async fn a_confirmation_is_void_once_the_rule_it_showed_has_changed() {
    let app = app("switch-changed").await;
    let id = create(&app, "zerodha");
    let shown = confirmation(&app, &id);
    app.state.automations.set_allow_short(&id, true);
    let refused = switch(&app, &id, true, Some(&shown)).unwrap_err();
    assert!(refused.contains("changed"), "{refused}");
    assert!(!on(&app, &id));
    // And it was spent by the attempt.
    app.state.automations.set_allow_short(&id, false);
    assert!(switch(&app, &id, true, Some(&shown)).is_err());
    assert!(!on(&app, &id));
    // Another rule's confirmation, however alike the two are.
    let twin = create(&app, "zerodha");
    let theirs = confirmation(&app, &twin);
    assert!(switch(&app, &id, true, Some(&theirs)).is_err());
    assert!(!on(&app, &id) && !on(&app, &twin));
}

#[tokio::test]
async fn a_confirmation_expires_and_disarming_voids_it() {
    let app = app("switch-expired").await;
    let id = create(&app, "zerodha");
    let old = confirmation(&app, &id);
    app.state
        .live_guard
        .age_confirmations(std::time::Duration::from_secs(61));
    let refused = switch(&app, &id, true, Some(&old)).unwrap_err();
    assert!(refused.contains("expired"), "{refused}");
    app.state.live_guard.set_armed(true);
    let before = confirmation(&app, &id);
    app.state.live_guard.set_armed(false);
    assert!(switch(&app, &id, true, Some(&before)).is_err());
    assert!(!on(&app, &id));
}

struct Broken;

impl OrderAuditSink for Broken {
    fn record(&self, _: OrderAuditEvent) -> Result<(), String> {
        Err("disk full".into())
    }
}

#[tokio::test]
async fn a_live_rule_stays_off_when_the_audit_trail_cannot_record_it() {
    let app = app("switch-unrecorded").await;
    let id = create(&app, "zerodha");
    let shown = confirmation(&app, &id);
    app.state.otm.set_audit_sink(Arc::new(Broken));
    let refused = switch(&app, &id, true, Some(&shown)).unwrap_err();
    assert!(refused.contains("disk full"), "{refused}");
    assert!(!on(&app, &id));
}

#[tokio::test]
async fn switching_off_is_never_blocked_and_paper_needs_no_confirmation() {
    let mut app = app("switch-off").await;
    let live = create(&app, "zerodha");
    let shown = confirmation(&app, &live);
    switch(&app, &live, true, Some(&shown)).unwrap();
    let paper = create(&app, "paper");
    // Live automations switched off in the config, the audit trail broken.
    app.state.automations_cfg.allow_live_trading = false;
    app.state.otm.set_audit_sink(Arc::new(Broken));
    assert_eq!(switch(&app, &live, false, Some("stale")), Ok(true));
    assert_eq!(switch(&app, &paper, false, None), Ok(true));
    assert_eq!(switch(&app, &paper, true, None), Ok(true));
    assert!(!on(&app, &live) && on(&app, &paper));
    assert_eq!(switch(&app, "missing", true, None), Ok(false));
    let asked = preview_enable(&app.state, &paper).unwrap();
    assert!(!asked.live && asked.confirmation_id.is_none());
    // And no confirmation is handed out while the config forbids live automations.
    let refused = preview_enable(&app.state, &live).unwrap_err();
    assert!(refused.contains("allow_live_trading"), "{refused}");
}

#[tokio::test]
async fn a_confirmation_from_before_the_config_forbade_live_rules_is_refused() {
    let mut app = app("switch-forbidden").await;
    let id = create(&app, "zerodha");
    let shown = confirmation(&app, &id);
    app.state.automations_cfg.allow_live_trading = false;
    assert!(switch(&app, &id, true, Some(&shown)).is_err());
    assert!(!on(&app, &id));
}

#[tokio::test]
async fn a_run_picked_up_before_a_live_rule_was_switched_off_or_changed_sends_nothing() {
    let app = app("switch-superseded").await;
    let id = create(&app, "zerodha");
    let shown = confirmation(&app, &id);
    switch(&app, &id, true, Some(&shown)).unwrap();
    let picked_up = app.state.automations.get(&id).unwrap();
    assert!(!superseded(&app.state, &picked_up));
    app.state.automations.record_run(&id, "no-op".into());
    assert!(!superseded(&app.state, &picked_up));
    app.state.automations.set_allow_short(&id, true);
    assert!(superseded(&app.state, &picked_up));
    let shown = confirmation(&app, &id);
    switch(&app, &id, true, Some(&shown)).unwrap();
    assert!(superseded(&app.state, &picked_up), "on again, but changed");
    let picked_up = app.state.automations.get(&id).unwrap();
    switch(&app, &id, false, None).unwrap();
    assert!(superseded(&app.state, &picked_up));
    switch(&app, &id, true, Some(&confirmation(&app, &id))).unwrap();
    app.state.automations.remove_rule(&id);
    assert!(superseded(&app.state, &picked_up));
    // Paper runs go as before.
    let paper = create(&app, "paper");
    let picked_up = app.state.automations.get(&paper).unwrap();
    switch(&app, &paper, false, None).unwrap();
    assert!(!superseded(&app.state, &picked_up));
}

// ── what is loaded at startup ──

struct Disk(std::path::PathBuf);

impl Disk {
    fn new(name: &str) -> Self {
        Self(std::env::temp_dir().join(format!("apex-auto-start-{name}-{}", uuid::Uuid::new_v4())))
    }
    fn ledger(&self) -> Ledger {
        Ledger::open(&self.0.join("ledger")).unwrap()
    }
    fn start(&self) -> Arc<AutomationEngine> {
        new_engine_with(&self.0, Some(self.ledger()))
    }
    fn edit(&self, from: &str, to: &str) {
        let path = self.0.join("automations.json");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&path, text.replace(from, to)).unwrap();
    }
}

impl Drop for Disk {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn add(engine: &AutomationEngine, broker: &str) -> AutomationRule {
    with_actor("user", || {
        engine.add_rule(
            "r".into(),
            AutomationKind::ModelSignal,
            "INFY.NS".into(),
            "m".into(),
            60,
            // A figure whose text form must survive being read back.
            0.1 + 0.2,
            0.7,
            broker.into(),
            false,
        )
    })
}

fn confirmed(engine: &AutomationEngine, broker: &str) -> String {
    let rule = add(engine, broker);
    with_actor("user", || engine.switch_on(&rule.id, &rule.definition())).unwrap();
    rule.id
}

#[test]
fn a_live_rule_confirmed_in_apex_is_still_on_after_a_restart() {
    let disk = Disk::new("confirmed");
    let id = confirmed(&disk.start(), "zerodha");
    for _ in 0..2 {
        assert!(disk.start().get(&id).unwrap().enabled);
    }
    assert_eq!(disk.ledger().history(Kind::Automation, &id).len(), 2);
}

#[test]
fn a_live_rule_changed_outside_apex_comes_up_switched_off_and_a_paper_rule_as_it_is() {
    let disk = Disk::new("edited");
    let engine = disk.start();
    let live = confirmed(&engine, "zerodha");
    let paper = add(&engine, "paper").id;
    drop(engine);
    disk.edit("\"threshold\": 0.7", "\"threshold\": 0.01");
    let engine = disk.start();
    let rule = engine.get(&live).unwrap();
    assert!(!rule.enabled);
    assert!(
        rule.last_result
            .as_deref()
            .unwrap_or("")
            .contains("startup"),
        "{:?}",
        rule.last_result
    );
    assert!(engine.get(&paper).unwrap().enabled);
    // What the file held is kept, then the switching off.
    let ledger = disk.ledger();
    let history = ledger.history(Kind::Automation, &live);
    let [.., found, off] = history.as_slice() else {
        panic!("{history:?}");
    };
    assert_eq!(
        (found.action.as_str(), found.actor.as_str()),
        ("external", "external")
    );
    assert_eq!(off.actor, "system");
    let text = |version| {
        String::from_utf8(ledger.content(Kind::Automation, &live, version).unwrap()).unwrap()
    };
    assert!(text(found.version).contains("\"enabled\":true"));
    assert!(text(off.version).contains("\"enabled\":false"));
    // The next start has nothing to add.
    drop(engine);
    assert!(!disk.start().get(&live).unwrap().enabled);
    assert_eq!(
        disk.ledger().history(Kind::Automation, &live).len(),
        history.len()
    );
}

#[test]
fn a_switch_off_that_never_reached_the_file_is_not_undone_by_a_restart() {
    let disk = Disk::new("stale");
    let engine = disk.start();
    let id = confirmed(&engine, "zerodha");
    let stale = std::fs::read_to_string(disk.0.join("automations.json")).unwrap();
    let _ = with_actor("user", || engine.set_enabled(&id, false));
    drop(engine);
    std::fs::write(disk.0.join("automations.json"), stale).unwrap();
    assert!(!disk.start().get(&id).unwrap().enabled);
}

#[test]
fn rules_on_before_the_ledger_stay_on_once_and_none_can_be_slipped_in_later() {
    let disk = Disk::new("upgrade");
    // As a build without the ledger or this check left it.
    let before = new_engine_with(&disk.0, None);
    let rule = add(&before, "zerodha");
    drop(before);
    disk.edit("\"enabled\": false", "\"enabled\": true");
    assert!(disk.start().get(&rule.id).unwrap().enabled);
    assert!(disk.start().get(&rule.id).unwrap().enabled);

    // A second rule written into the file afterwards has no history.
    let elsewhere = Disk::new("elsewhere");
    let other = add(&new_engine_with(&elsewhere.0, None), "zerodha");
    let mut slipped = other.clone();
    slipped.enabled = true;
    let engine = new_engine_with(&disk.0, None);
    engine.apply_restored(other);
    drop(engine);
    let path = disk.0.join("automations.json");
    let mut rules: Vec<AutomationRule> =
        serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    for stored in &mut rules {
        if stored.id == slipped.id {
            *stored = slipped.clone();
        }
    }
    std::fs::write(&path, serde_json::to_string_pretty(&rules).unwrap()).unwrap();
    let engine = disk.start();
    assert!(!engine.get(&slipped.id).unwrap().enabled);
    assert!(engine.get(&rule.id).unwrap().enabled);
}

#[test]
fn restoring_a_version_that_was_on_leaves_a_live_rule_off_in_the_ledger_too() {
    let disk = Disk::new("restore");
    let engine = disk.start();
    let ledger = disk.ledger();
    let id = confirmed(&engine, "zerodha");
    let _ = with_actor("user", || engine.set_enabled(&id, false));
    // Version 2 is the rule switched on.
    let restored = restore_automation_with(&engine, &ledger, &id, 2, "user").unwrap();
    assert!(!restored.enabled);
    let head = ledger.head(Kind::Automation, &id).unwrap();
    assert!(
        head.summary.contains("never switches a live"),
        "{}",
        head.summary
    );
    assert_eq!(
        ledger.content(Kind::Automation, &id, head.version).unwrap(),
        restored.audit_content().into_bytes()
    );
    drop(engine);
    assert!(!disk.start().get(&id).unwrap().enabled);
}
