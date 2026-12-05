//! Submitting: durable before sent, gated by risk, never sent twice.

mod common;

use apex_model::{OrderState, TradeId};
use apex_oms::{NewOrder, OmsError, OrderKind, Outcome, Refusal, RiskLimits, Side, VenueError};
use common::*;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

fn refusal(result: Result<apex_oms::Submitted, OmsError>) -> Refusal {
    match result {
        Err(OmsError::Refused(refusal)) => refusal,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

fn position_limit(units: &str) -> RiskLimits {
    RiskLimits {
        max_position_quantity: Some(qty(units)),
        ..RiskLimits::unlimited()
    }
}

#[tokio::test]
async fn an_order_is_on_stable_storage_before_the_venue_sees_it() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let release = rig.log.hold("oms.submitted");
    let order = buy("10", "100");

    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(venue.placed(), 0, "sent before the commit resolved");

    release.send(true).unwrap();
    let sent = task.await.unwrap().unwrap();

    assert_eq!(venue.placed(), 1);
    assert_eq!(
        sent.outcome,
        Outcome::Accepted(venue_id(&order.client_order_id))
    );
    assert_eq!(sent.journal_error, None);
    assert_eq!(rig.state(&order), OrderState::Open);
}

#[tokio::test]
async fn the_record_is_already_readable_when_the_venue_is_called() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let log = rig.log.clone();
    let seen = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flag = seen.clone();
    venue.on_place(move |_| {
        flag.store(
            log.kinds().iter().any(|k| k == "oms.submitted"),
            Ordering::SeqCst,
        );
    });

    rig.oms
        .submit(&*venue, buy("1", "100"), None, actor())
        .await
        .unwrap();

    assert!(seen.load(Ordering::SeqCst));
}

#[tokio::test]
async fn nothing_is_sent_when_the_submission_cannot_be_committed() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    rig.log.fail_commit_of("oms.submitted");

    let result = rig
        .oms
        .submit(&*venue, buy("10", "100"), None, actor())
        .await;

    assert!(matches!(result, Err(OmsError::Journal(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
    assert!(rig.oms.unavailable().is_some());
    let next = rig
        .oms
        .submit(&*venue, buy("1", "100"), None, actor())
        .await;
    assert!(matches!(next, Err(OmsError::Unavailable(_))), "{next:?}");
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn nothing_is_sent_when_the_journal_refuses_the_append() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    rig.log.break_now();

    let result = rig
        .oms
        .submit(&*venue, buy("10", "100"), None, actor())
        .await;

    assert!(matches!(result, Err(OmsError::Journal(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn an_outcome_that_cannot_be_recorded_is_still_told_to_the_caller() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    rig.log.fail_commit_of("oms.order");
    let order = buy("10", "100");

    let sent = rig
        .oms
        .submit(&*venue, order.clone(), None, actor())
        .await
        .unwrap();

    assert_eq!(
        sent.outcome,
        Outcome::Accepted(venue_id(&order.client_order_id))
    );
    assert!(sent.journal_error.is_some());
}

#[tokio::test]
async fn a_venue_refusal_rejects_the_order_and_frees_its_room() {
    let rig = Rig::new(position_limit("10")).await;
    let venue = FakeVenue::paper();
    venue.reply_to_place(Err(VenueError::Refused("margin".into())));
    let first = buy("10", "100");

    let sent = rig
        .oms
        .submit(&*venue, first.clone(), None, actor())
        .await
        .unwrap();

    assert_eq!(sent.outcome, Outcome::Refused("margin".into()));
    assert_eq!(rig.state(&first), OrderState::Rejected);
    rig.oms
        .submit(&*venue, buy("10", "100"), None, actor())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unknown_outcome_keeps_its_reservation() {
    let rig = Rig::new(position_limit("10")).await;
    let venue = FakeVenue::paper();
    venue.reply_to_place(Err(VenueError::Unknown("timeout".into())));
    let first = buy("10", "100");

    let sent = rig
        .oms
        .submit(&*venue, first.clone(), None, actor())
        .await
        .unwrap();

    assert_eq!(sent.outcome, Outcome::Unknown("timeout".into()));
    assert_eq!(rig.state(&first), OrderState::Unknown);
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("10"));
    let second = rig
        .oms
        .submit(&*venue, buy("1", "100"), None, actor())
        .await;
    assert!(matches!(refusal(second), Refusal::PositionQuantity { .. }));
    assert_eq!(venue.placed(), 1);
}

#[tokio::test]
async fn a_submission_abandoned_while_with_the_venue_becomes_unknown() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    venue.hang.store(true, Ordering::SeqCst);
    let order = buy("10", "100");
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the venue call", || venue.placed() == 1).await;

    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());

    assert_eq!(rig.state(&order), OrderState::Unknown);
}

#[tokio::test]
async fn a_submission_abandoned_before_it_was_sent_is_cancelled() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let _held = rig.log.hold("oms.submitted");
    let order = buy("10", "100");
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the order", || {
        rig.oms.order(&order.client_order_id).is_some()
    })
    .await;

    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());

    assert_eq!(venue.placed(), 0);
    assert_eq!(rig.state(&order), OrderState::Cancelled);
}

#[tokio::test]
async fn the_position_limit_counts_position_open_orders_and_this_order() {
    let rig = Rig::new(position_limit("100")).await;
    let venue = FakeVenue::paper();
    rig.oms
        .record_fill("paper", outside_fill(Side::Buy, "t1", "50", "10"), actor())
        .await
        .unwrap();
    rig.oms
        .submit(&*venue, buy("30", "10"), None, actor())
        .await
        .unwrap();

    let over = rig
        .oms
        .submit(&*venue, buy("21", "10"), None, actor())
        .await;

    assert_eq!(
        refusal(over),
        Refusal::PositionQuantity {
            would_reach: qty("101"),
            limit: qty("100")
        }
    );
    rig.oms
        .submit(&*venue, buy("20", "10"), None, actor())
        .await
        .unwrap();
    assert!(rig.log.kinds().iter().any(|k| k == "oms.risk_rejected"));
}

#[tokio::test]
async fn reducing_is_never_blocked_but_flipping_past_the_limit_is() {
    let rig = Rig::new(position_limit("100")).await;
    let venue = FakeVenue::paper();
    rig.oms
        .record_fill("paper", outside_fill(Side::Buy, "t1", "500", "10"), actor())
        .await
        .unwrap();

    rig.oms
        .submit(&*venue, sell("500", "10"), None, actor())
        .await
        .unwrap();
    // The first exit is still working, so this one would leave the account short.
    let flip = rig
        .oms
        .submit(&*venue, sell("101", "10"), None, actor())
        .await;

    assert!(matches!(refusal(flip), Refusal::PositionQuantity { .. }));
}

#[tokio::test]
async fn the_value_limits_use_the_larger_price_that_could_apply() {
    let rig = Rig::new(RiskLimits {
        max_order_value: Some(money("1000")),
        ..RiskLimits::unlimited()
    })
    .await;
    let venue = FakeVenue::paper();

    // A sell limit far below the market would fill at the market.
    let hidden = rig
        .oms
        .submit(&*venue, sell("100", "0.01"), Some(px("100")), actor())
        .await;
    assert!(matches!(refusal(hidden), Refusal::OrderValue { .. }));
    // A buy limit cannot pay more than its limit.
    rig.oms
        .submit(&*venue, buy("10", "100"), Some(px("500")), actor())
        .await
        .unwrap();
}

#[tokio::test]
async fn an_unknown_price_rejects() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let market = || order(Side::Buy, "1", OrderKind::Market);
    let stop = |trigger: &str| {
        order(
            Side::Buy,
            "1",
            OrderKind::Stop {
                trigger: px(trigger),
            },
        )
    };

    for (order, mark) in [
        (market(), None),
        (market(), Some(px("0"))),
        (market(), Some(px("-1"))),
        (buy("1", "0"), Some(px("10"))),
        (stop("0"), None),
    ] {
        let result = rig.oms.submit(&*venue, order, mark, actor()).await;
        assert_eq!(refusal(result), Refusal::UnknownPrice);
    }
    assert_eq!(venue.placed(), 0);
    rig.oms
        .submit(&*venue, market(), Some(px("10")), actor())
        .await
        .unwrap();
    rig.oms
        .submit(&*venue, stop("12"), None, actor())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_position_value_and_open_position_limits_apply() {
    let rig = Rig::new(RiskLimits {
        max_position_value: Some(money("1000")),
        max_open_positions: Some(1),
        ..RiskLimits::unlimited()
    })
    .await;
    let venue = FakeVenue::paper();
    rig.oms
        .submit(&*venue, buy("6", "100"), None, actor())
        .await
        .unwrap();

    let too_big = rig
        .oms
        .submit(&*venue, buy("5", "100"), None, actor())
        .await;
    assert!(matches!(refusal(too_big), Refusal::PositionValue { .. }));

    let other = NewOrder::new(
        "NSE:TCS",
        Side::Buy,
        qty("1"),
        OrderKind::Limit { price: px("1") },
    );
    let second = rig.oms.submit(&*venue, other.clone(), None, actor()).await;
    assert_eq!(refusal(second), Refusal::OpenPositions { limit: 1 });

    // Limits are per account: another one has its own room.
    rig.oms
        .submit(&*FakeVenue::named("zerodha"), other, None, actor())
        .await
        .unwrap();
}

#[tokio::test]
async fn quantity_must_be_positive_and_names_must_be_usable() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    for quantity in ["0", "-1"] {
        let result = rig
            .oms
            .submit(&*venue, buy(quantity, "10"), None, actor())
            .await;
        assert_eq!(refusal(result), Refusal::Quantity);
    }
    let mut nameless = buy("1", "10");
    nameless.instrument = String::new();
    let result = rig.oms.submit(&*venue, nameless, None, actor()).await;
    assert!(matches!(result, Err(OmsError::Invalid(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn only_paper_and_zerodha_may_be_sent_orders() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::named("binance");

    let result = rig.oms.submit(&*venue, buy("1", "10"), None, actor()).await;

    assert!(
        matches!(result, Err(OmsError::VenueNotAllowed(_))),
        "{result:?}"
    );
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn a_client_order_id_is_sent_once() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = buy("1", "10");
    rig.oms
        .submit(&*venue, order.clone(), None, actor())
        .await
        .unwrap();

    let again = rig.oms.submit(&*venue, order, None, actor()).await;

    assert!(
        matches!(again, Err(OmsError::DuplicateOrder(_))),
        "{again:?}"
    );
    assert_eq!(venue.placed(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn orders_submitted_at_once_cannot_share_the_same_room() {
    let rig = Rig::new(position_limit("100")).await;
    let venue = FakeVenue::paper();

    let tasks: Vec<_> = (0..60)
        .map(|_| {
            let (oms, venue) = (rig.oms.clone(), venue.clone());
            tokio::spawn(async move { oms.submit(&*venue, buy("10", "1"), None, actor()).await })
        })
        .collect();
    let mut accepted = 0;
    for task in tasks {
        match task.await.unwrap() {
            Ok(_) => accepted += 1,
            Err(OmsError::Refused(Refusal::PositionQuantity { .. })) => {}
            Err(other) => panic!("{other}"),
        }
    }

    assert_eq!(accepted, 10);
    assert_eq!(venue.placed(), 10);
    assert_eq!(
        rig.oms.exposure("paper", "NSE:INFY").working_buy,
        qty("100")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_same_order_asked_for_at_once_is_sent_once() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = buy("1", "10");

    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
            tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
        })
        .collect();
    let mut accepted = 0;
    for task in tasks {
        accepted += usize::from(task.await.unwrap().is_ok());
    }

    assert_eq!(accepted, 1);
    assert_eq!(venue.placed(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_submissions_and_fills_replay_to_the_same_state() {
    let rig = Rig::new(position_limit("1000")).await;
    let venue = FakeVenue::paper();
    let tasks: Vec<_> = (0..40)
        .map(|n| {
            let (oms, venue) = (rig.oms.clone(), venue.clone());
            tokio::spawn(async move {
                let order = buy("5", "10");
                oms.submit(&*venue, order.clone(), None, actor())
                    .await
                    .unwrap();
                let mut fill = fill_of(&order, "x", "2", "10");
                fill.trade_id = TradeId::new(format!("t{n}")).unwrap();
                oms.record_fill("paper", fill, actor()).await.unwrap();
                order
            })
        })
        .collect();
    let mut orders = Vec::new();
    for task in tasks {
        orders.push(task.await.unwrap());
    }
    let before: Vec<_> = orders
        .iter()
        .map(|o| rig.oms.order(&o.client_order_id).unwrap())
        .collect();
    let exposure = rig.oms.exposure("paper", "NSE:INFY");
    let cash = rig.oms.cash("paper");

    let rig = rig.restart().await;

    let after: Vec<_> = orders
        .iter()
        .map(|o| rig.oms.order(&o.client_order_id).unwrap())
        .collect();
    assert_eq!(after, before);
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY"), exposure);
    assert_eq!(exposure.position, qty("80"));
    assert_eq!(exposure.working_buy, qty("120"));
    assert_eq!(rig.oms.cash("paper"), cash);
}
