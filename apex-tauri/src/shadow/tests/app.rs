//! The shadow wired into a real `AppState`, trading on the paper simulator.

use super::book::positions;
use super::*;
use crate::commands::copilot_tools::test_support;
use crate::commands::python_runtime::RuntimePaths;
use crate::state::{AppState, LiveAuth};
use apex_core::domain::models::*;

fn quote(state: &AppState) {
    state.paper.update_quote(&Quote {
        symbol: Symbol("AAPL".into()),
        bid: 99.9,
        ask: 100.1,
        last: 100.0,
        open: 100.0,
        high: 100.0,
        low: 100.0,
        volume: 1,
        change_pct: 0.0,
        vwap: 100.0,
        updated_at: chrono::Utc::now(),
    });
}

fn market(quantity: f64) -> NewOrderRequest {
    NewOrderRequest {
        symbol: Symbol("AAPL".into()),
        side: OrderSide::Buy,
        order_type: OrderType::Market,
        quantity,
        price: None,
        stop_price: None,
        tag: None,
        broker_params: None,
    }
}

async fn buy(state: &AppState, quantity: f64) -> Result<OrderId, String> {
    quote(state);
    state
        .guarded_submit_with(
            market(quantity),
            "paper",
            LiveAuth::Manual(None),
            Some(crate::order_audit::manual_source()),
        )
        .await
}

fn closed_records(paths: &RuntimePaths) -> Vec<Record> {
    let mut out = Vec::new();
    apex_journal::replay(
        &paths.data_dir().join(JOURNAL_DIR),
        &VerifyOptions::default(),
        1,
        |record| out.push(record),
    )
    .expect("the journal verifies");
    out
}

#[tokio::test]
async fn a_paper_order_through_the_app_reaches_the_journal_and_agrees_with_its_positions() {
    let (state, paths) = test_support::state("shadow-order").await;
    buy(&state, 2.0).await.unwrap();
    buy(&state, 1.5).await.unwrap();
    state.shadow.flush();

    assert_eq!(positions(&state.shadow, "paper")["AAPL"], "3.5");
    state.shadow.compare_watched();
    state.shadow.compare_watched();
    let status = state.shadow.status();
    assert_eq!(status.state, JournalState::Open, "{status:?}");
    assert!(status.shadow.running);
    assert!(status.shadow.last_compared_at.is_some());
    assert!(status.breaks.is_empty(), "{:?}", status.breaks);
    assert_eq!(
        (
            status.failed_events,
            status.dropped_events,
            status.shadow.anomalies
        ),
        (0, 0, 0),
        "{status:?}"
    );

    // The command answers with the same thing.
    let answered = crate::commands::journal::journal_status(&state)
        .await
        .unwrap();
    assert_eq!(answered.journal_id, status.journal_id);
    assert!(answered.open);

    stop(&state.shadow);
    let records = closed_records(&paths);
    let kinds: Vec<&str> = records.iter().map(|r| r.kind.as_str()).collect();
    for kind in [
        "app.risk_state",
        "app.submitted",
        "app.risk_accepted",
        "app.broker_ack",
        "app.fill",
        "oms.fill",
    ] {
        assert!(kinds.contains(&kind), "no {kind} in {kinds:?}");
    }
}

#[tokio::test]
async fn halts_resets_disarming_and_the_kill_switch_are_recorded() {
    let (state, paths) = test_support::state("shadow-risk").await;
    state.risk.update_pnl(-1.0e12);
    assert!(state.risk.is_halted());
    crate::commands::risk::reset_halt_as(&state, "user");
    assert!(!state.risk.is_halted());
    // Armed without the event: arming needs the process-wide audit ledger, which other tests
    // share. Disarming goes ahead whatever the ledger does.
    state.live_guard.set_armed(true);
    state.kill_switch_as("user").await;
    stop(&state.shadow);

    let records = closed_records(&paths);
    assert_eq!(of_kind(&records, "app.risk_halt").len(), 1);
    let reset = &of_kind(&records, "app.risk_reset")[0].payload["data"];
    assert_eq!(reset["was_halted"], true);
    assert!(reset["reason"].as_str().unwrap().contains("daily loss"));
    assert!(reset["session_pnl"].as_f64().unwrap() < 0.0);
    assert_eq!(of_kind(&records, "app.live_disarmed").len(), 1);
    let kill: Vec<String> = of_kind(&records, "app.kill_switch")
        .iter()
        .map(|r| r.payload["data"]["phase"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(kill, ["start", "done"]);
    // The shadow never halts itself.
    assert!(of_kind(&records, "oms.kill").is_empty());
}

#[tokio::test]
async fn the_app_starts_and_trades_when_the_journal_cannot_be_opened() {
    let root = std::env::temp_dir().join(format!("apex-shadow-broken-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let paths = RuntimePaths::for_test(&root);
    std::fs::write(paths.data_dir().join(JOURNAL_DIR), b"not a folder").unwrap();

    let state = AppState::init(paths.clone()).await.expect("APEX starts");
    let id = buy(&state, 2.0).await.expect("and trades");

    assert!(!id.0.is_empty());
    assert_eq!(state.otm.position("paper", "AAPL").unwrap().quantity, 2.0);
    state.shadow.flush();
    let status = state.shadow.status();
    assert_eq!(status.state, JournalState::Failed, "{status:?}");
    assert!(status.error.is_some());
    assert!(status.dropped_events > 0);
    assert_eq!(activity(paths.data_dir(), "journal.unavailable").len(), 1);
    stop(&state.shadow);
    // The folder stays: it may hold the audit ledger this process installed.
}

#[tokio::test]
async fn a_restart_of_the_app_keeps_the_journal_and_starts_the_paper_book_empty() {
    let (state, paths) = test_support::state("shadow-restart").await;
    buy(&state, 2.0).await.unwrap();
    state.shadow.flush();
    assert_eq!(positions(&state.shadow, "paper")["AAPL"], "2");
    let journal = state.shadow.status().journal_id;
    stop(&state.shadow);
    drop(state);

    let restarted = AppState::init(paths.clone()).await.expect("restart");
    restarted.shadow.flush();

    assert_eq!(restarted.shadow.status().journal_id, journal);
    assert!(positions(&restarted.shadow, "paper").is_empty());
    restarted.shadow.compare_watched();
    restarted.shadow.compare_watched();
    assert!(restarted.shadow.status().breaks.is_empty());
    stop(&restarted.shadow);
}
