//! The Copilot exits a position with the reduce-only close, and cannot send an ordinary live order
//! that might be meant as one.

use super::*;
use crate::test_kite::{app, App};

async fn call(app: &App, name: &str, args: Value) -> Result<Value, String> {
    let models = ml::ModelRegistry::new(&app.paths);
    exec_tool(name, &args, &app.state, &models, &app.paths).await
}

async fn live(name: &str) -> App {
    let app = app(name).await;
    app.state.live_guard.set_armed(true);
    app
}

fn order(side: &str, quantity: u32) -> Value {
    json!({"symbol": "INFY.NS", "side": side, "quantity": quantity, "broker_id": "zerodha"})
}

fn close(product: &str, side: &str, quantity: u32) -> Value {
    json!({"symbol": "INFY.NS", "side": side, "quantity": quantity, "broker_id": "zerodha",
           "product": product, "exchange": "NSE"})
}

#[tokio::test]
async fn a_live_order_against_an_open_row_is_refused() {
    let app = live("copilot-against").await;
    let rows: [&[(&str, i64)]; 3] = [
        &[("MIS", 10)],
        &[("CNC", 10), ("MIS", -10)],
        &[("CNC", 3), ("MIS", 5)],
    ];
    for held in rows {
        app.books().rows.clear();
        for (product, quantity) in held {
            app.books().holds(product, *quantity);
        }
        let error = call(&app, "place_order", order("sell", 3))
            .await
            .unwrap_err();
        assert!(
            error.contains("close_position") && error.contains(held[0].0),
            "{held:?}: {error}"
        );
    }
    app.books().rows.clear();
    app.books().holds("MIS", -10);
    let mut resting = order("buy", 3);
    resting["order_type"] = "limit".into();
    resting["price"] = 90.0.into();
    for args in [order("buy", 3), resting] {
        let error = call(&app, "place_order", args).await.unwrap_err();
        assert!(error.contains("close_position"), "{error}");
    }
    assert_eq!(app.posted(), 0);
    assert_eq!(app.state.live_guard.orders_today(), 0);
    assert!(app.trail.0.lock().unwrap().iter().any(|e| {
        e.event == "risk_rejected" && e.data["stage"] == "reduce_only" && e.actor == "copilot"
    }));
}

#[tokio::test]
async fn a_live_order_that_cannot_be_an_exit_goes_as_before() {
    let app = live("copilot-with").await;
    app.books().holds("CNC", 5);
    call(&app, "place_order", order("buy", 3)).await.unwrap();
    assert_eq!(app.posted(), 1);

    // Without the broker's positions nothing can be ruled out.
    app.books().positions_down = true;
    let error = call(&app, "place_order", order("buy", 3))
        .await
        .unwrap_err();
    assert!(error.contains("positions"), "{error}");
    assert_eq!(app.posted(), 1);

    // Disarmed is still the first thing said.
    app.state.live_guard.set_armed(false);
    let error = call(&app, "place_order", order("buy", 3))
        .await
        .unwrap_err();
    assert!(error.contains("not armed"), "{error}");
}

#[tokio::test]
async fn close_position_closes_the_row_it_names() {
    let app = live("copilot-close").await;
    app.books().holds("MIS", 10);
    app.books().holds("CNC", 4);

    let reply = call(&app, "close_position", close("MIS", "long", 10))
        .await
        .unwrap();
    assert!(reply["order_id"].is_string(), "{reply}");
    assert!(app.books().sent(
        0,
        &[
            "transaction_type=SELL",
            "product=MIS",
            "exchange=NSE",
            "order_type=MARKET",
            "quantity=10"
        ]
    ));
    assert_eq!(app.rows(), (4, 0));
    assert_eq!(app.state.live_guard.orders_today(), 1);
    assert!(app.trail.0.lock().unwrap().iter().any(|e| {
        e.event == "submitted" && e.actor == "copilot" && e.data["request"]["tag"] == "copilot"
    }));
}

#[tokio::test]
async fn close_position_keeps_every_guard() {
    let mut app = live("copilot-guards").await;
    app.books().holds("MIS", 10);
    app.books().holds("CNC", 4);

    let error = call(&app, "close_position", close("CNC", "long", 5))
        .await
        .unwrap_err();
    assert!(error.contains('4') && error.contains('5'), "{error}");
    let error = call(&app, "close_position", close("CNC", "short", 1))
        .await
        .unwrap_err();
    assert!(error.contains("now long"), "{error}");

    let mut unnamed = close("MIS", "long", 1);
    unnamed.as_object_mut().unwrap().remove("product");
    let error = call(&app, "close_position", unnamed).await.unwrap_err();
    assert!(error.contains("MIS") && error.contains("CNC"), "{error}");

    app.state.live_guard.set_armed(false);
    let error = call(&app, "close_position", close("MIS", "long", 1))
        .await
        .unwrap_err();
    assert!(error.contains("not armed"), "{error}");

    app.state.live_guard.set_armed(true);
    app.state.automations_cfg.allow_live_trading = false;
    let error = call(&app, "close_position", close("MIS", "long", 1))
        .await
        .unwrap_err();
    assert!(error.contains("allow_live_trading"), "{error}");

    app.state.automations_cfg.allow_live_trading = true;
    app.books().lose_reply = true;
    let error = call(&app, "close_position", close("MIS", "long", 10))
        .await
        .unwrap_err();
    assert!(error.contains("outcome unknown"), "{error}");
    assert_eq!(app.state.live_guard.orders_today(), 1, "it may be live");
    app.books().lose_reply = false;
    app.books().book_unreadable = 0;
    let error = call(&app, "close_position", close("MIS", "long", 10))
        .await
        .unwrap_err();
    assert!(error.contains("unknown outcome"), "{error}");
    assert_eq!(app.posted(), 1);
}

#[tokio::test]
async fn a_paper_position_is_closed_and_never_turned_round() {
    let app = app("copilot-paper").await;
    call(
        &app,
        "place_order",
        json!({"symbol": "AAPL", "side": "buy", "quantity": 4}),
    )
    .await
    .unwrap();
    let wanted = |quantity: u32| json!({"symbol": "AAPL", "side": "long", "quantity": quantity});
    let error = call(&app, "close_position", wanted(5)).await.unwrap_err();
    assert!(error.contains('4'), "{error}");
    call(&app, "close_position", wanted(4)).await.unwrap();
    assert_eq!(app.state.otm.signed_quantity("paper", "AAPL"), 0.0);
    assert_eq!(app.posted(), 0, "nothing reached Zerodha");
}

#[tokio::test]
async fn closing_is_approved_like_any_order() {
    let app = live("copilot-approval").await;
    app.books().holds("MIS", 10);
    let models = ml::ModelRegistry::new(&app.paths);
    for (mode, args) in [
        (ChatMode::Agent, close("MIS", "long", 10)),
        (ChatMode::Review, close("MIS", "long", 10)),
        (ChatMode::Ask, close("MIS", "long", 10)),
    ] {
        let (mut trace, mut pending) = (Vec::new(), Vec::new());
        let out = dispatch_tool(
            "close_position",
            &args,
            &app.state,
            &models,
            &app.paths,
            mode,
            &mut trace,
            &mut pending,
        )
        .await;
        if mode == ChatMode::Ask {
            assert!(out.unwrap()["error"]
                .as_str()
                .unwrap()
                .contains("read-only"));
        } else {
            assert!(out.is_none(), "{mode:?}");
            let card = &pending[0].detail;
            for part in ["[LIVE zerodha]", "10", "INFY.NS", "long", "MIS", "NSE"] {
                assert!(card.contains(part), "{part}: {card}");
            }
        }
    }
    assert_eq!(app.posted(), 0);
    let offered = tool_schemas();
    assert!(offered
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t.pointer("/function/name") == Some(&json!("close_position"))));
}
