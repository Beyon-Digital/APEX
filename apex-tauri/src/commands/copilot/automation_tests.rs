//! The Copilot cannot switch a live automation on, by creating, enabling or restoring one.

use super::*;
use crate::test_kite::{app, App};

type Run = (Option<Value>, Vec<ToolCallTrace>, Vec<PendingApprovalDto>);

async fn run(app: &App, mode: ChatMode, name: &str, args: Value) -> Run {
    let models = ml::ModelRegistry::new(&app.paths);
    let (mut trace, mut pending) = (Vec::new(), Vec::new());
    let out = dispatch_tool(
        name,
        &args,
        &app.state,
        &models,
        &app.paths,
        mode,
        &mut trace,
        &mut pending,
    )
    .await;
    (out, trace, pending)
}

async fn call(app: &App, name: &str, args: Value) -> Result<Value, String> {
    let models = ml::ModelRegistry::new(&app.paths);
    exec_tool(name, &args, &app.state, &models, &app.paths).await
}

fn new_rule(broker: &str) -> Value {
    json!({"name": "r", "symbol": "INFY.NS", "model_id": "m", "quantity": 1.0, "broker_id": broker})
}

async fn create(app: &App, broker: &str) -> String {
    let out = call(app, "create_automation", new_rule(broker))
        .await
        .unwrap();
    out["created"].as_str().unwrap().to_string()
}

fn on(app: &App, id: &str) -> bool {
    app.state.automations.get(id).unwrap().enabled
}

#[tokio::test]
async fn a_live_rule_the_copilot_creates_is_off_and_it_is_told_so() {
    let app = app("copilot-auto-create").await;
    let out = call(&app, "create_automation", new_rule("zerodha"))
        .await
        .unwrap();
    assert_eq!(out["enabled"], false);
    assert!(
        out["note"].as_str().unwrap().contains("switched off"),
        "{out}"
    );
    assert!(!on(&app, out["created"].as_str().unwrap()));
    let paper = call(&app, "create_automation", new_rule("paper"))
        .await
        .unwrap();
    assert_eq!(paper["enabled"], true);
    assert!(paper.get("note").is_none());
    let card = copilot_tools::describe_call("create_automation", &new_rule("zerodha"));
    assert!(card.contains("switched off"), "{card}");
}

#[tokio::test]
async fn the_copilot_cannot_switch_a_live_rule_on_whatever_has_been_approved() {
    let app = app("copilot-auto-enable").await;
    let id = create(&app, "zerodha").await;
    let args = json!({"id": id, "enabled": true});
    for mode in [ChatMode::Agent, ChatMode::Review] {
        let (out, trace, pending) = run(&app, mode, "set_automation_enabled", args.clone()).await;
        // Nothing to approve: an approval could not make it run.
        assert!(pending.is_empty(), "{mode:?}");
        let error = out.unwrap()["error"].as_str().unwrap().to_string();
        assert!(error.contains("confirm"), "{error}");
        assert!(!trace[0].ok);
    }
    // An approval given for the same call changes nothing.
    app.state
        .copilot_approvals
        .lock()
        .unwrap()
        .insert(tool_approval_key("set_automation_enabled", &args));
    let (out, _, _) = run(&app, ChatMode::Review, "set_automation_enabled", args).await;
    assert!(out.unwrap()["error"].is_string());
    assert!(!on(&app, &id));

    // Switching off, and a paper rule, are as before.
    let off = json!({"id": id, "enabled": false});
    call(&app, "set_automation_enabled", off).await.unwrap();
    let paper = create(&app, "paper").await;
    for enabled in [false, true] {
        let args = json!({"id": paper, "enabled": enabled});
        let (_, _, pending) = run(
            &app,
            ChatMode::Review,
            "set_automation_enabled",
            args.clone(),
        )
        .await;
        assert_eq!(pending.len(), 1, "Review still asks");
        call(&app, "set_automation_enabled", args).await.unwrap();
        assert_eq!(on(&app, &paper), enabled);
    }
}

#[tokio::test]
async fn a_live_rule_the_copilot_restores_comes_back_off() {
    let app = app("copilot-auto-restore").await;
    let id = create(&app, "zerodha").await;
    let rule = app.state.automations.get(&id).unwrap();
    // As the owner's confirmation switches it on.
    app.state
        .automations
        .switch_on(&id, &rule.definition())
        .unwrap();
    call(&app, "delete_automation", json!({"id": id}))
        .await
        .unwrap();
    let ledger = crate::ledger::global().expect("the app opened the ledger");
    let was_on = ledger
        .history(crate::ledger::Kind::Automation, &id)
        .into_iter()
        .find(|v| {
            ledger
                .content(crate::ledger::Kind::Automation, &id, v.version)
                .is_ok_and(|bytes| String::from_utf8_lossy(&bytes).contains("\"enabled\":true"))
        })
        .expect("a version with the rule on")
        .version;
    let args = json!({"kind": "automation", "id": id, "version": was_on});
    let card = copilot_tools::describe_call("ledger_restore", &args);
    assert!(card.contains("never switched on"), "{card}");
    let out = call(&app, "ledger_restore", args).await.unwrap();
    assert!(
        out["note"].as_str().unwrap().contains("switched off"),
        "{out}"
    );
    assert!(!on(&app, &id));
}
