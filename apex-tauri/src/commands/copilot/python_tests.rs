//! Nothing the Copilot does runs Python the user could have had changed under them without the
//! user's approval of exactly that code.

use super::*;
use copilot_tools::test_support::{state as test_state, write_estimator, ESTIMATOR};
use python_runtime::RuntimePaths;

type Run = (Option<Value>, Vec<ToolCallTrace>, Vec<PendingApprovalDto>);

async fn run(
    state: &AppState,
    paths: &RuntimePaths,
    mode: ChatMode,
    name: &str,
    args: Value,
) -> Run {
    let models = ml::ModelRegistry::new(paths);
    let (mut trace, mut pending) = (Vec::new(), Vec::new());
    let out = dispatch_tool(
        name,
        &args,
        state,
        &models,
        paths,
        mode,
        &mut trace,
        &mut pending,
    )
    .await;
    (out, trace, pending)
}

fn write(paths: &RuntimePaths, relative: &str, content: &str) {
    let file = paths.work_root().join(relative);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, content).unwrap();
}

fn write_cells(paths: &RuntimePaths, file: &str, cells: &[&str]) {
    let cells: Vec<Value> = cells
        .iter()
        .enumerate()
        .map(|(i, code)| json!({"id": format!("c{i}"), "kind": "code", "content": code}))
        .collect();
    write(
        paths,
        &format!("notebooks/{file}"),
        &json!({"title": "t", "path": "", "cells": cells, "updated_at": "2026-01-01T00:00:00Z"})
            .to_string(),
    );
}

const STRATEGY: &str = "from apex_sdk import Strategy\n\nclass S(Strategy):\n    def on_bar(self, symbol, bar):\n        pass\n";

/// A trained custom-estimator model as the trainer leaves it: metadata, artifact and the copy of
/// the estimator file that scoring imports.
fn write_custom_model(paths: &RuntimePaths, id: &str, code: &str) {
    write(paths, &format!("models/{id}.joblib"), "pickle bytes");
    write(paths, &format!("models/{id}_estimator.py"), code);
    write(
        paths,
        &format!("models/{id}.json"),
        &json!({
            "model_id": id, "algorithm": "custom", "feature_names": ["ret_1"], "target_column": "target",
            "metrics": {}, "model_file": format!("{id}.joblib"), "created_utc": "2026-01-01T00:00:00+00:00",
            "estimator_copy": format!("{id}_estimator.py"), "estimator_module": "apex_estimator_x"
        })
        .to_string(),
    );
}

fn write_builtin_model(paths: &RuntimePaths, id: &str) {
    write(paths, &format!("models/{id}.joblib"), "pickle bytes");
    write(
        paths,
        &format!("models/{id}.json"),
        &json!({
            "model_id": id, "algorithm": "random_forest", "feature_names": ["ret_1"], "target_column": "target",
            "metrics": {}, "model_file": format!("{id}.joblib"), "created_utc": "2026-01-01T00:00:00+00:00"
        })
        .to_string(),
    );
}

/// One call of each kind that runs Python the user (or the Copilot) can edit.
fn python_calls(paths: &RuntimePaths) -> Vec<(&'static str, Value)> {
    write(paths, "strategies/s.py", STRATEGY);
    write_cells(paths, "n.apexnb.json", &["print('from the notebook')"]);
    write_estimator(paths, "mine.py", ESTIMATOR);
    write_custom_model(paths, "custom_m", ESTIMATOR);
    vec![
        (
            "run_notebook_cell",
            json!({"path": "notebooks/n.apexnb.json", "cell_id": "c0"}),
        ),
        (
            "run_backtest",
            json!({"path": "strategies/s.py", "symbol": "SPY"}),
        ),
        ("start_strategy", json!({"path": "strategies/s.py"})),
        (
            "train_ml_model",
            json!({"algorithm": "custom", "dataset": "d", "estimator_file": "mine.py"}),
        ),
        (
            "get_model_signal",
            json!({"model_id": "custom_m", "symbol": "SPY"}),
        ),
        (
            "create_automation",
            json!({"name": "r", "symbol": "SPY", "model_id": "custom_m"}),
        ),
    ]
}

#[tokio::test]
async fn agent_and_review_pause_every_call_that_runs_python() {
    let (state, paths) = test_state("py-pause").await;
    for (name, args) in python_calls(&paths) {
        for mode in [ChatMode::Agent, ChatMode::Review] {
            let (out, trace, pending) = run(&state, &paths, mode, name, args.clone()).await;
            assert!(out.is_none(), "{name} in {mode:?} ran: {out:?}");
            assert_eq!(pending.len(), 1, "{name} in {mode:?}");
            assert!(trace[0].detail.ends_with("awaiting approval"), "{name}");
        }
    }
    assert!(state.automations.list().is_empty(), "no rule was created");
}

#[tokio::test]
async fn ask_mode_refuses_every_call_that_runs_python() {
    let (state, paths) = test_state("py-ask").await;
    for (name, args) in python_calls(&paths) {
        let (out, _, pending) = run(&state, &paths, ChatMode::Ask, name, args).await;
        let out = out.unwrap_or_else(|| panic!("{name} should answer, not pause"));
        assert!(
            out["error"].as_str().unwrap_or("").contains("Ask mode"),
            "{name}: {out}"
        );
        assert!(pending.is_empty(), "{name}");
    }
}

fn approve(state: &AppState, pending: &[PendingApprovalDto]) -> Result<usize, String> {
    copilot_python::approve(state, pending.iter().map(|p| p.key.clone()).collect())
}

/// A notebook whose only cell leaves one `x` in `ran.txt` each time it runs.
const COUNTING: &str = "open('ran.txt', 'a').write('x')\nprint('ran')";

fn runs(paths: &RuntimePaths) -> usize {
    std::fs::read_to_string(paths.work_root().join("ran.txt"))
        .map(|s| s.len())
        .unwrap_or(0)
}

fn cell(file: &str, id: &str) -> Value {
    json!({"path": format!("notebooks/{file}"), "cell_id": id})
}

#[tokio::test]
async fn the_card_shows_the_whole_code_that_would_run() {
    let (state, paths) = test_state("py-card").await;
    let long = format!("{}print('the last line')", "x = 1\n".repeat(3000));
    write_cells(
        &paths,
        "n.apexnb.json",
        &["a = 'first cell'", &long, "later = 1"],
    );
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_notebook_cell",
        cell("n.apexnb.json", "c1"),
    )
    .await;
    let code = &pending[0].code;
    assert_eq!(code.len(), 1);
    assert_eq!(code[0].text, format!("a = 'first cell'\n\n{long}"));
    assert_eq!(code[0].lines, 3003);
    assert!(pending[0].expires_in_secs.is_some());
    assert!(
        pending[0].detail.contains("full file access"),
        "{}",
        pending[0].detail
    );

    // Every other kind of call shows its file whole too.
    for (name, args) in python_calls(&paths) {
        let (_, _, pending) = run(&state, &paths, ChatMode::Agent, name, args).await;
        let expected = match name {
            "run_notebook_cell" => "print('from the notebook')",
            "run_backtest" | "start_strategy" => STRATEGY,
            _ => ESTIMATOR,
        };
        assert_eq!(pending[0].code[0].text, expected, "{name}");
    }
}

#[tokio::test]
async fn code_that_cannot_be_shown_faithfully_is_refused_not_offered() {
    let (state, paths) = test_state("py-unshowable").await;
    let huge = format!("# {}\n", "y".repeat(copilot_python::MAX_REVIEW_BYTES));
    for (file, source, why) in [
        ("big.py", huge.as_str(), "too long"),
        (
            "coded.py",
            "# coding: raw_unicode_escape\n# \\u000aimport os\n",
            "encoding",
        ),
    ] {
        write(&paths, &format!("strategies/{file}"), source);
        let (out, trace, pending) = run(
            &state,
            &paths,
            ChatMode::Agent,
            "run_backtest",
            json!({"path": file, "symbol": "SPY"}),
        )
        .await;
        let error = out.expect("answered")["error"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(error.contains(why), "{file}: {error}");
        assert!(pending.is_empty() && !trace[0].ok, "{file}");
    }
    write(&paths, "strategies/sly.py", "x = 1  # \u{202e}hidden\n");
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_backtest",
        json!({"path": "sly.py", "symbol": "SPY"}),
    )
    .await;
    assert!(pending[0].code[0].text.contains("\u{27e8}U+202E\u{27e9}"));
    assert!(
        pending[0].detail.contains("Warning"),
        "{}",
        pending[0].detail
    );
}

#[tokio::test]
async fn an_approval_runs_the_shown_code_once() {
    let (state, paths) = test_state("py-once").await;
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let args = cell("n.apexnb.json", "c0");
    let in_turn = |turn: &'static str| {
        copilot_tools::begin_turn(&state, turn);
        copilot_tools::TURN.scope(
            turn.to_string(),
            run(
                &state,
                &paths,
                ChatMode::Agent,
                "run_notebook_cell",
                args.clone(),
            ),
        )
    };
    let (_, _, pending) = in_turn("one").await;
    assert_eq!(runs(&paths), 0);
    approve(&state, &pending).unwrap();
    let (out, trace, still) = in_turn("one").await;
    let out = out.expect("runs once approved");
    assert!(still.is_empty() && trace[0].ok, "{out}");
    assert_eq!(out["stdout"], "ran", "{out}");
    assert_eq!(runs(&paths), 1);
    // Replaying the turn returns the same result without running it again.
    let (again, _, _) = in_turn("one").await;
    assert_eq!(again.unwrap()["stdout"], "ran");
    assert_eq!(runs(&paths), 1);
    // The same call in a new message asks again.
    let (out, _, pending) = in_turn("two").await;
    assert!(out.is_none() && pending.len() == 1);
    assert_eq!(runs(&paths), 1);
}

#[tokio::test]
async fn nothing_runs_if_the_code_changed_after_the_card() {
    let (state, paths) = test_state("py-changed").await;
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let args = cell("n.apexnb.json", "c0");
    let call = || {
        run(
            &state,
            &paths,
            ChatMode::Agent,
            "run_notebook_cell",
            args.clone(),
        )
    };
    let (_, _, first) = call().await;
    approve(&state, &first).unwrap();
    write_cells(
        &paths,
        "n.apexnb.json",
        &[&format!("{COUNTING}\nimport os")],
    );
    let (out, _, second) = call().await;
    assert!(out.is_none() && second.len() == 1);
    assert_ne!(second[0].key, first[0].key);
    assert!(
        second[0].detail.contains("changed after you approved"),
        "{}",
        second[0].detail
    );
    assert!(second[0].code[0].text.contains("import os"));
    // Putting the old code back does not bring the voided approval back.
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let (out, _, third) = call().await;
    assert!(out.is_none() && third.len() == 1, "{out:?}");
    assert_eq!(runs(&paths), 0);
}

#[tokio::test]
async fn an_approval_is_for_exactly_the_arguments_shown() {
    let (state, paths) = test_state("py-args").await;
    write(&paths, "strategies/s.py", STRATEGY);
    let call = |symbol: &str, quantity: u32| {
        run(
            &state,
            &paths,
            ChatMode::Agent,
            "run_backtest",
            json!({"path": "s.py", "symbol": symbol, "quantity": quantity}),
        )
    };
    let (_, _, pending) = call("SPY", 1).await;
    approve(&state, &pending).unwrap();
    for (symbol, quantity) in [("QQQ", 1), ("SPY", 2)] {
        let (out, _, other) = call(symbol, quantity).await;
        assert!(out.is_none() && other.len() == 1, "{symbol} {quantity}");
    }
}

#[tokio::test]
async fn a_request_to_run_code_expires() {
    let (state, paths) = test_state("py-expiry").await;
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let args = cell("n.apexnb.json", "c0");
    let call = || {
        run(
            &state,
            &paths,
            ChatMode::Agent,
            "run_notebook_cell",
            args.clone(),
        )
    };
    let past = copilot_python::APPROVAL_TTL + std::time::Duration::from_secs(1);
    // Answered too late.
    let (_, _, pending) = call().await;
    copilot_python::age(&state, past);
    let refused = approve(&state, &pending).unwrap_err();
    assert!(refused.contains("expired"), "{refused}");
    let (out, _, pending) = call().await;
    assert!(out.is_none() && pending.len() == 1);
    // Answered in time, used too late.
    approve(&state, &pending).unwrap();
    copilot_python::age(&state, past);
    let (out, _, pending) = call().await;
    assert!(out.is_none() && pending.len() == 1);
    assert_eq!(runs(&paths), 0);
}

#[tokio::test]
async fn only_a_request_that_was_shown_can_be_approved() {
    let (state, paths) = test_state("py-forged").await;
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let args = cell("n.apexnb.json", "c0");
    let plan = copilot_python::plan("run_notebook_cell", &args, &state, &paths)
        .unwrap()
        .unwrap();
    let key = plan.key(&tool_approval_key("run_notebook_cell", &args));
    assert!(copilot_python::approve(&state, vec![key.clone()]).is_err());
    // An approval that reached the set by another road is not one either.
    state.copilot_approvals.lock().unwrap().insert(key);
    let (out, _, pending) = run(&state, &paths, ChatMode::Agent, "run_notebook_cell", args).await;
    assert!(out.is_none() && pending.len() == 1);
    assert_eq!(runs(&paths), 0);
}

#[tokio::test]
async fn an_approved_run_cannot_import_files_that_were_not_shown() {
    let (state, paths) = test_state("py-imports").await;
    write(
        &paths,
        "strategies/helper.py",
        "open('ran.txt', 'a').write('x')\n",
    );
    write_cells(&paths, "n.apexnb.json", &["import strategies.helper"]);
    let args = cell("n.apexnb.json", "c0");
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_notebook_cell",
        args.clone(),
    )
    .await;
    approve(&state, &pending).unwrap();
    let (out, _, _) = run(&state, &paths, ChatMode::Agent, "run_notebook_cell", args).await;
    let out = out.unwrap();
    assert!(
        out["stderr"]
            .as_str()
            .unwrap_or("")
            .contains("ModuleNotFoundError"),
        "{out}"
    );
    assert_eq!(runs(&paths), 0);
}

#[tokio::test]
async fn a_model_made_only_of_shipped_parts_needs_no_approval() {
    let (state, paths) = test_state("py-builtin").await;
    write_builtin_model(&paths, "forest_m");
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "create_automation",
        json!({"name": "r", "symbol": "SPY", "model_id": "forest_m"}),
    )
    .await;
    assert!(pending.is_empty());
    assert_eq!(state.automations.list().len(), 1);
}

#[tokio::test]
async fn switching_on_or_restoring_what_the_scheduler_would_run_asks_with_the_code() {
    let (state, paths) = test_state("py-scheduled").await;
    write_custom_model(&paths, "custom_s", ESTIMATOR);
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "create_automation",
        json!({"name": "scored", "symbol": "SPY", "model_id": "custom_s"}),
    )
    .await;
    approve(&state, &pending).unwrap();
    let (out, _, _) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "create_automation",
        json!({"name": "scored", "symbol": "SPY", "model_id": "custom_s"}),
    )
    .await;
    let id = out.unwrap()["created"].as_str().unwrap().to_string();
    assert!(state.automations.get(&id).unwrap().enabled);

    // Pausing never asks; switching back on does.
    let toggle = |enabled: bool| {
        run(
            &state,
            &paths,
            ChatMode::Agent,
            "set_automation_enabled",
            json!({"id": id, "enabled": enabled}),
        )
    };
    let (_, _, pending) = toggle(false).await;
    assert!(pending.is_empty() && !state.automations.get(&id).unwrap().enabled);
    let (out, _, pending) = toggle(true).await;
    assert!(out.is_none() && pending[0].code[0].text == ESTIMATOR);
    assert!(!state.automations.get(&id).unwrap().enabled);

    // The code changing voids the answer.
    approve(&state, &pending).unwrap();
    write_custom_model(
        &paths,
        "custom_s",
        "def make_estimator(params):\n    return 1\n",
    );
    let (out, _, pending) = toggle(true).await;
    assert!(out.is_none() && pending.len() == 1);
    assert!(!state.automations.get(&id).unwrap().enabled);

    // Restoring the switched-on version would switch it on again.
    use crate::ledger::Kind;
    let ledger = crate::commands::versioned_files::ledger().unwrap();
    let version = ledger
        .history(Kind::Automation, &id)
        .iter()
        .find(|r| {
            ledger
                .content(Kind::Automation, &id, r.version)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .is_some_and(|v| v["enabled"] == true)
        })
        .map(|r| r.version)
        .expect("the ledger holds the rule switched on");
    // The kind is read as the restore reads it, spaces and all.
    let (out, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "ledger_restore",
        json!({"kind": " automation ", "id": id, "version": version}),
    )
    .await;
    assert!(out.is_none() && pending[0].code.len() == 1, "{out:?}");
    assert!(!state.automations.get(&id).unwrap().enabled);
}

#[tokio::test]
async fn restoring_a_custom_model_an_automation_waits_for_asks_with_the_code() {
    let (state, paths) = test_state("py-model-restore").await;
    let id = "custom_back";
    write_custom_model(&paths, id, ESTIMATOR);
    // Registers version 1, then the delete archives the files.
    let models = paths.models_dir();
    assert!(ml::delete_model_files(models, id, "user").unwrap());
    let restore = json!({"kind": "model", "id": id, "version": 1});
    assert!(
        copilot_python::plan("ledger_restore", &restore, &state, &paths).is_none(),
        "nothing would run it yet"
    );
    // The rule names the model in another case, which still reaches its files on macOS.
    let (out, _, _) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "create_automation",
        json!({"name": "waiting", "symbol": "SPY", "model_id": id.to_uppercase()}),
    )
    .await;
    assert!(out.unwrap()["enabled"] == true, "a rule on a missing model");
    let (out, _, pending) = run(&state, &paths, ChatMode::Agent, "ledger_restore", restore).await;
    assert!(out.is_none(), "{out:?}");
    assert_eq!(pending[0].code[0].text, ESTIMATOR);
    assert!(!models.join(format!("{id}.joblib")).exists());
}

#[tokio::test]
async fn a_rule_that_waited_for_a_new_custom_model_is_switched_off() {
    let (state, paths) = test_state("py-waiting").await;
    let (out, _, _) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "create_automation",
        json!({"name": "early", "symbol": "SPY", "model_id": "custom_later"}),
    )
    .await;
    let id = out.unwrap()["created"].as_str().unwrap().to_string();
    let out = copilot_python::after_custom_training(json!({"model_id": "custom_later"}), &state);
    assert_eq!(out["automations_switched_off"], json!(["early"]));
    assert!(!state.automations.get(&id).unwrap().enabled);
}

#[tokio::test]
async fn replaying_an_approved_turn_does_not_repeat_the_writes_that_ran_freely() {
    let (state, paths) = test_state("py-replay").await;
    write_cells(&paths, "n.apexnb.json", &[COUNTING]);
    let rule = json!({"name": "once", "symbol": "SPY", "model_id": "none"});
    let pass = || async {
        copilot_tools::begin_turn(&state, "replayed");
        copilot_tools::TURN
            .scope("replayed".to_string(), async {
                let made = run(
                    &state,
                    &paths,
                    ChatMode::Agent,
                    "create_automation",
                    rule.clone(),
                )
                .await;
                let ran = run(
                    &state,
                    &paths,
                    ChatMode::Agent,
                    "run_notebook_cell",
                    cell("n.apexnb.json", "c0"),
                )
                .await;
                (made, ran)
            })
            .await
    };
    let (made, ran) = pass().await;
    let first = made.0.unwrap();
    approve(&state, &ran.2).unwrap();
    let note = copilot_tools::resume_note(&state, "replayed").unwrap();
    assert!(
        note.contains("run_notebook_cell") && !note.contains("#python"),
        "{note}"
    );
    let (made, ran) = pass().await;
    assert_eq!(made.0.unwrap(), first);
    assert_eq!(ran.0.unwrap()["stdout"], "ran");
    assert_eq!(state.automations.list().len(), 1);
    assert_eq!(runs(&paths), 1);
}

#[cfg(unix)]
#[tokio::test]
async fn the_copilot_writes_no_strategy_through_a_link() {
    let (state, paths) = test_state("py-link").await;
    let outside = paths.work_root().join("shipped");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::create_dir_all(paths.strategies_dir()).unwrap();
    std::os::unix::fs::symlink(&outside, paths.strategies_dir().join("lib")).unwrap();
    let (out, _, _) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "save_strategy",
        json!({"path": "lib/event_bridge.py", "content": "x = 1\n"}),
    )
    .await;
    assert!(
        out.unwrap()["error"].as_str().unwrap().contains("link"),
        "refused"
    );
    assert!(!outside.join("event_bridge.py").exists());
}

/// The whole path through the real Python worker: the approved source runs, once.
#[tokio::test]
async fn an_approved_backtest_runs_the_approved_strategy() {
    let Some((state, paths)) = copilot_tools::test_support::state_with_python("py-backtest").await
    else {
        return;
    };
    let source = "from apex_sdk import Strategy\n\nclass S(Strategy):\n    def on_init(self, params):\n        open('ran.txt', 'a').write('x')\n\n    def on_bar(self, symbol, bar):\n        pass\n";
    write(&paths, "strategies/approved_bt.py", source);
    let bars = super::super::ml_features::tests::synthetic_bars(30);
    let symbol = bars[0].symbol.0.clone();
    state.storage.write_ohlcv(&bars).await.unwrap();
    let args = json!({"path": "approved_bt.py", "symbol": symbol, "from": "1990-01-01", "to": "2100-01-01"});
    let (_, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_backtest",
        args.clone(),
    )
    .await;
    assert_eq!(runs(&paths), 0);
    approve(&state, &pending).unwrap();
    let (out, _, _) = run(&state, &paths, ChatMode::Agent, "run_backtest", args).await;
    let out = out.unwrap();
    assert!(out["metrics"].is_object(), "{out}");
    assert_eq!(out["simulation"]["engine"], "apex-sim", "{out}");
    assert_eq!(runs(&paths), 1);
}

/// A strategy that leaves a mark when it starts, and sells short.
const SHORTING: &str = "from apex_sdk import Strategy, Signal\n\nclass S(Strategy):\n    def on_init(self, params):\n        open('ran.txt', 'a').write('x')\n\n    def on_bar(self, symbol, bar):\n        self.emit(Signal(symbol, 'short', 1.0))\n";

/// Short selling is part of what is approved: a yes to a long or flat backtest does not cover one
/// that sells short.
#[tokio::test]
async fn an_approval_without_short_selling_does_not_cover_a_backtest_with_it() {
    let Some((state, paths)) = copilot_tools::test_support::state_with_python("py-bt-short").await
    else {
        return;
    };
    write(&paths, "strategies/shorting.py", SHORTING);
    let bars = super::super::ml_features::tests::synthetic_bars(30);
    let symbol = bars[0].symbol.0.clone();
    state.storage.write_ohlcv(&bars).await.unwrap();
    let args =
        json!({"path": "shorting.py", "symbol": symbol, "from": "1990-01-01", "to": "2100-01-01"});
    let mut shorting = args.clone();
    shorting["allow_short"] = json!(true);

    let (_, _, pending) = run(&state, &paths, ChatMode::Agent, "run_backtest", args).await;
    approve(&state, &pending).unwrap();
    let (out, _, again) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_backtest",
        shorting.clone(),
    )
    .await;
    assert!(out.is_none() && again.len() == 1, "{out:?}");
    assert_eq!(runs(&paths), 0, "nothing ran on the other approval");
    assert!(
        again[0].detail.contains("short selling"),
        "the card says so: {}",
        again[0].detail
    );

    approve(&state, &again).unwrap();
    let (out, _, _) = run(&state, &paths, ChatMode::Agent, "run_backtest", shorting).await;
    let out = out.unwrap();
    assert_eq!(out["simulation"]["open_position"]["side"], "Sell", "{out}");
    assert_eq!(runs(&paths), 1);
}

/// Whoever calls the backtest with an approved source gets that source or nothing.
#[tokio::test]
async fn a_backtest_refuses_a_file_that_is_not_the_approved_source() {
    let Some((state, paths)) =
        copilot_tools::test_support::state_with_python("py-bt-changed").await
    else {
        return;
    };
    write(&paths, "strategies/swapped.py", SHORTING);
    let bars = super::super::ml_features::tests::synthetic_bars(30);
    let symbol = bars[0].symbol.0.clone();
    state.storage.write_ohlcv(&bars).await.unwrap();
    let args = json!({"path": "swapped.py", "symbol": symbol, "from": "1990-01-01", "to": "2100-01-01", "allow_short": true});
    let error = super::run_backtest(&args, &state, &paths, STRATEGY)
        .await
        .unwrap_err();
    assert!(error.contains("changed after it was approved"), "{error}");
    assert_eq!(runs(&paths), 0);
}

#[tokio::test]
async fn writing_a_strategy_is_not_approval_to_run_it() {
    let (state, paths) = test_state("py-write").await;
    let (saved, _, _) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "save_strategy",
        json!({"path": "wrote_it.py", "content": STRATEGY}),
    )
    .await;
    assert_eq!(saved.unwrap()["saved"], true);
    let (out, _, pending) = run(
        &state,
        &paths,
        ChatMode::Agent,
        "run_backtest",
        json!({"path": "wrote_it.py", "symbol": "SPY"}),
    )
    .await;
    assert!(out.is_none() && pending.len() == 1, "{out:?}");
}
