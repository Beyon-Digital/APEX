//! Fills, the book built from them, and venue reports that arrive twice, late or out of order.

mod common;

use apex_model::{OrderEvent, OrderState};
use apex_oms::{Applied, FillOutcome, OmsError, Side, VenueError};
use common::*;

async fn sent(rig: &Rig, order: apex_oms::NewOrder) -> apex_oms::NewOrder {
    rig.oms
        .submit(&*FakeVenue::paper(), order.clone(), None, actor())
        .await
        .unwrap();
    order
}

/// Sent with an unknown outcome: nothing back from the venue yet.
async fn unanswered(rig: &Rig, order: apex_oms::NewOrder) -> apex_oms::NewOrder {
    let venue = FakeVenue::paper();
    venue.reply_to_place(Err(VenueError::Unknown("timeout".into())));
    rig.oms
        .submit(&*venue, order.clone(), None, actor())
        .await
        .unwrap();
    order
}

async fn outside(rig: &Rig, side: Side, trade: &str, quantity: &str, price: &str) {
    rig.oms
        .record_fill("paper", outside_fill(side, trade, quantity, price), actor())
        .await
        .unwrap();
}

#[tokio::test]
async fn the_book_follows_fills_at_average_cost() {
    let rig = Rig::unlimited().await;
    outside(&rig, Side::Buy, "t1", "10", "100").await;
    outside(&rig, Side::Buy, "t2", "10", "110").await;
    outside(&rig, Side::Sell, "t3", "5", "120").await;

    let position = rig.oms.position("paper", "NSE:INFY");
    assert_eq!(position.quantity, qty("15"));
    assert_eq!(position.cost, money("1575"));
    assert_eq!(rig.oms.daily_pnl("paper"), money("75"));
    assert_eq!(rig.oms.cash("paper"), money("-1500"));

    // Through zero: 15 close at 90, 5 open short at 90.
    outside(&rig, Side::Sell, "t4", "20", "90").await;
    let position = rig.oms.position("paper", "NSE:INFY");
    assert_eq!(position.quantity, qty("-5"));
    assert_eq!(position.cost, money("-450"));
    assert_eq!(rig.oms.daily_pnl("paper"), money("-150"));

    outside(&rig, Side::Buy, "t5", "5", "80").await;
    let position = rig.oms.position("paper", "NSE:INFY");
    assert!(position.quantity.is_zero());
    assert!(position.cost.is_zero());
    assert_eq!(rig.oms.daily_pnl("paper"), money("-100"));
    // Flat again, so the money moved is exactly the P&L.
    assert_eq!(rig.oms.cash("paper"), money("-100"));
}

#[tokio::test]
async fn cost_basis_leaves_nothing_behind_after_uneven_closes() {
    let rig = Rig::unlimited().await;
    outside(&rig, Side::Buy, "t1", "1", "100").await;
    outside(&rig, Side::Buy, "t2", "2", "101").await;
    for trade in ["a", "b", "c"] {
        outside(&rig, Side::Sell, trade, "1", "101").await;
    }
    assert!(rig.oms.position("paper", "NSE:INFY").cost.is_zero());
    assert_eq!(rig.oms.daily_pnl("paper"), money("1"));
}

#[tokio::test]
async fn fees_come_out_of_cash_and_pnl() {
    let rig = Rig::unlimited().await;
    let mut fill = outside_fill(Side::Buy, "t1", "1", "100");
    fill.fee = money("2.5");
    rig.oms.record_fill("paper", fill, actor()).await.unwrap();

    assert_eq!(rig.oms.cash("paper"), money("-102.5"));
    assert_eq!(rig.oms.daily_pnl("paper"), money("-2.5"));
}

#[tokio::test]
async fn cost_basis_and_realized_pnl_survive_a_restart() {
    let rig = Rig::unlimited().await;
    outside(&rig, Side::Buy, "t1", "10", "100").await;
    outside(&rig, Side::Sell, "t2", "4", "110").await;

    let rig = rig.restart().await;
    assert_eq!(rig.oms.daily_pnl("paper"), money("40"));
    // The next day, closing yesterday's position still knows what it cost.
    rig.set_day(8);
    outside(&rig, Side::Sell, "t3", "6", "90").await;

    assert_eq!(rig.oms.daily_pnl("paper"), money("-60"));
    assert_eq!(rig.oms.realized_pnl("paper", day(7)), money("40"));
}

#[tokio::test]
async fn a_repeated_fill_is_counted_once() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    let fill = fill_of(&order, "t1", "4", "100");

    let first = rig.oms.record_fill("paper", fill.clone(), actor()).await;
    let records = rig.log.records().len();
    let again = rig.oms.record_fill("paper", fill.clone(), actor()).await;

    assert_eq!(first.unwrap(), FillOutcome::Counted);
    assert_eq!(again.unwrap(), FillOutcome::Duplicate);
    assert_eq!(rig.log.records().len(), records, "a repeat is not recorded");
    assert_eq!(rig.position(), qty("4"));
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("6"));

    let rig = rig.restart().await;
    let after = rig.oms.record_fill("paper", fill, actor()).await.unwrap();
    assert_eq!(after, FillOutcome::Duplicate);
    assert_eq!(rig.position(), qty("4"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fill_reported_by_many_at_once_is_counted_once() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (oms, fill) = (rig.oms.clone(), fill_of(&order, "t1", "4", "100"));
            tokio::spawn(async move { oms.record_fill("paper", fill, actor()).await.unwrap() })
        })
        .collect();
    let mut counted = 0;
    for task in tasks {
        counted += usize::from(task.await.unwrap() == FillOutcome::Counted);
    }
    assert_eq!(counted, 1);
    assert_eq!(rig.position(), qty("4"));
}

#[tokio::test]
async fn a_trade_id_reused_with_other_figures_is_a_conflict_not_a_second_fill() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    rig.oms
        .record_fill("paper", fill_of(&order, "t1", "4", "100"), actor())
        .await
        .unwrap();

    let other = rig
        .oms
        .record_fill("paper", fill_of(&order, "t1", "5", "100"), actor())
        .await
        .unwrap();

    assert!(matches!(other, FillOutcome::Conflict(_)), "{other:?}");
    assert_eq!(rig.position(), qty("4"));
    assert_eq!(rig.oms.anomalies().len(), 1);
    let rig = rig.restart().await;
    assert_eq!(rig.oms.anomalies().len(), 1);
}

#[tokio::test]
async fn the_same_trade_id_at_another_venue_is_another_trade() {
    let rig = Rig::unlimited().await;
    outside(&rig, Side::Buy, "t1", "1", "100").await;
    let other = rig
        .oms
        .record_fill(
            "zerodha",
            outside_fill(Side::Buy, "t1", "2", "100"),
            actor(),
        )
        .await
        .unwrap();
    assert_eq!(other, FillOutcome::Counted);
    assert_eq!(rig.position(), qty("1"));
    assert_eq!(rig.oms.position("zerodha", "NSE:INFY").quantity, qty("2"));
}

#[tokio::test]
async fn partial_fills_move_room_from_the_order_to_the_position() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    for (trade, quantity) in [("t2", "3"), ("t1", "7")] {
        rig.oms
            .record_fill("paper", fill_of(&order, trade, quantity, "99"), actor())
            .await
            .unwrap();
    }
    assert_eq!(rig.state(&order), OrderState::Filled);
    let exposure = rig.oms.exposure("paper", "NSE:INFY");
    assert_eq!(exposure.position, qty("10"));
    assert!(exposure.working_buy.is_zero());
}

#[tokio::test]
async fn a_fill_may_overtake_the_acknowledgement() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = buy("10", "100");
    let answer = venue.hold_answers();
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the venue call", || venue.placed() == 1).await;
    rig.oms
        .record_fill("paper", fill_of(&order, "t1", "10", "100"), actor())
        .await
        .unwrap();
    answer.send(true).unwrap();

    let sent = task.await.unwrap().unwrap();
    assert_eq!(sent.journal_error, None);

    let record = rig.oms.order(&order.client_order_id).unwrap();
    assert_eq!(record.life.state(), OrderState::Filled);
    assert_eq!(
        record.life.venue_order_id(),
        Some(&venue_id(&order.client_order_id))
    );
    assert!(rig.oms.anomalies().is_empty());
}

#[tokio::test]
async fn a_fill_naming_only_a_venue_id_joins_its_order_when_the_acknowledgement_arrives() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    let mut early = fill_of(&order, "t1", "4", "100");
    early.client_order_id = None;
    rig.oms.record_fill("paper", early, actor()).await.unwrap();
    assert_eq!(rig.state(&order), OrderState::Unknown);

    rig.oms
        .report(
            "paper",
            &order.client_order_id,
            OrderEvent::Ack {
                venue_order_id: venue_id(&order.client_order_id),
            },
            actor(),
        )
        .await
        .unwrap();

    let exposure = rig.oms.exposure("paper", "NSE:INFY");
    assert_eq!(exposure.position, qty("4"));
    assert_eq!(exposure.working_buy, qty("6"));
    assert_eq!(rig.state(&order), OrderState::PartiallyFilled);
    let rig = rig.restart().await;
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY"), exposure);
}

#[tokio::test]
async fn a_fill_booked_without_its_order_is_attached_when_a_repeat_names_it() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    let named = fill_of(&order, "t1", "4", "100");
    let mut bare = named.clone();
    bare.client_order_id = None;
    bare.venue_order_id = None;
    rig.oms
        .record_fill("paper", bare.clone(), actor())
        .await
        .unwrap();

    let linked = rig.oms.record_fill("paper", named.clone(), actor()).await;

    assert_eq!(linked.unwrap(), FillOutcome::Linked);
    assert_eq!(rig.position(), qty("4"));
    assert_eq!(rig.state(&order), OrderState::PartiallyFilled);
    for repeat in [named, bare] {
        let outcome = rig.oms.record_fill("paper", repeat, actor()).await;
        assert_eq!(outcome.unwrap(), FillOutcome::Duplicate);
    }
}

#[tokio::test]
async fn a_late_fill_after_a_cancel_is_counted() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    rig.oms
        .report(
            "paper",
            &order.client_order_id,
            OrderEvent::Cancelled,
            actor(),
        )
        .await
        .unwrap();

    rig.oms
        .record_fill("paper", fill_of(&order, "t1", "3", "100"), actor())
        .await
        .unwrap();

    assert_eq!(rig.state(&order), OrderState::Cancelled);
    assert_eq!(rig.position(), qty("3"));
    assert!(rig.oms.exposure("paper", "NSE:INFY").working_buy.is_zero());
}

#[tokio::test]
async fn a_real_trade_the_order_cannot_take_is_counted_and_reported() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;

    let over = rig
        .oms
        .record_fill("paper", fill_of(&order, "t1", "11", "100"), actor())
        .await
        .unwrap();

    assert!(matches!(over, FillOutcome::Unmatched(_)), "{over:?}");
    assert_eq!(rig.position(), qty("11"));
    assert_eq!(rig.state(&order), OrderState::Open);

    let mut wrong_side = fill_of(&order, "t2", "1", "100");
    wrong_side.side = Side::Sell;
    let wrong = rig
        .oms
        .record_fill("paper", wrong_side, actor())
        .await
        .unwrap();
    assert!(matches!(wrong, FillOutcome::Unmatched(_)), "{wrong:?}");
    assert_eq!(rig.position(), qty("10"));
    assert_eq!(rig.oms.anomalies().len(), 2);
}

#[tokio::test]
async fn a_fill_without_a_positive_quantity_and_price_is_refused() {
    let rig = Rig::unlimited().await;
    for (quantity, price) in [("0", "100"), ("-1", "100"), ("1", "0")] {
        let result = rig
            .oms
            .record_fill(
                "paper",
                outside_fill(Side::Buy, "t", quantity, price),
                actor(),
            )
            .await;
        assert!(matches!(result, Err(OmsError::Invalid(_))), "{result:?}");
    }
    assert!(rig.position().is_zero());
}

#[tokio::test]
async fn repeated_and_contradicting_reports() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    let id = &order.client_order_id;
    let ack = || OrderEvent::Ack {
        venue_order_id: venue_id(id),
    };
    let report = |event| rig.oms.report("paper", id, event, actor());

    assert_eq!(report(ack()).await.unwrap(), Applied::Duplicate);
    assert_eq!(
        report(OrderEvent::Cancelled).await.unwrap(),
        Applied::Recorded
    );
    assert_eq!(
        report(OrderEvent::Cancelled).await.unwrap(),
        Applied::Duplicate
    );
    assert!(rig.oms.anomalies().is_empty());

    let contradiction = report(OrderEvent::Expired).await;
    assert!(
        matches!(contradiction, Err(OmsError::Transition(_))),
        "{contradiction:?}"
    );
    assert_eq!(rig.oms.anomalies().len(), 1);
    assert_eq!(rig.state(&order), OrderState::Cancelled);
}

#[tokio::test]
async fn reports_that_only_the_manager_may_make_are_refused() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    for event in [
        OrderEvent::Submit,
        OrderEvent::RequestCancel,
        OrderEvent::OutcomeUnknown { reason: "x".into() },
    ] {
        let result = rig
            .oms
            .report("paper", &order.client_order_id, event, actor())
            .await;
        assert!(matches!(result, Err(OmsError::Invalid(_))), "{result:?}");
    }
    let elsewhere = rig
        .oms
        .report(
            "zerodha",
            &order.client_order_id,
            OrderEvent::Expired,
            actor(),
        )
        .await;
    assert!(
        matches!(elsewhere, Err(OmsError::WrongVenue { .. })),
        "{elsewhere:?}"
    );
    assert_eq!(rig.state(&order), OrderState::Open);
}

#[tokio::test]
async fn a_venue_amendment_changes_the_room_the_order_takes() {
    let rig = Rig::unlimited().await;
    let order = sent(&rig, buy("10", "100")).await;
    rig.oms
        .report(
            "paper",
            &order.client_order_id,
            OrderEvent::Amended {
                quantity: qty("25"),
            },
            actor(),
        )
        .await
        .unwrap();
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("25"));
}

#[tokio::test]
async fn trades_arriving_in_the_wrong_order_reach_the_same_book() {
    let rig = Rig::unlimited().await;
    // The sale is reported before the purchase it closed.
    outside(&rig, Side::Sell, "t2", "5", "110").await;
    outside(&rig, Side::Buy, "t1", "5", "100").await;

    assert!(rig.position().is_zero());
    assert_eq!(rig.oms.daily_pnl("paper"), money("50"));
    assert_eq!(rig.oms.cash("paper"), money("50"));
}
