//! Comparing the book with what the broker says, without taking its word for it.

mod common;

use apex_model::{Notional, VenueOrderId};
use apex_oms::{
    Break, BrokerSnapshot, NewOrder, OmsError, Side, SnapshotOrder, SnapshotPosition, VenueError,
};
use common::*;

fn holds(instrument: &str, quantity: &str) -> SnapshotPosition {
    SnapshotPosition {
        instrument: instrument.into(),
        quantity: qty(quantity),
    }
}

fn snapshot(positions: Vec<SnapshotPosition>) -> BrokerSnapshot {
    BrokerSnapshot {
        positions,
        cash: None,
        open_orders: None,
    }
}

async fn reconcile(rig: &Rig, snapshot: BrokerSnapshot) -> Vec<Break> {
    rig.oms
        .reconcile("paper", &snapshot, Notional::ZERO, actor())
        .await
        .unwrap()
}

async fn bought(rig: &Rig, quantity: &str, price: &str) {
    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Buy, "t1", quantity, price),
            actor(),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn a_matching_snapshot_has_no_breaks_and_is_recorded() {
    let rig = Rig::unlimited().await;
    bought(&rig, "10", "100").await;

    // Several rows for one instrument add up, as with two products of one share.
    let breaks = reconcile(
        &rig,
        BrokerSnapshot {
            positions: vec![holds("NSE:INFY", "4"), holds("NSE:INFY", "6")],
            cash: Some(money("-1000")),
            open_orders: Some(vec![]),
        },
    )
    .await;

    assert!(breaks.is_empty(), "{breaks:?}");
    assert!(rig.log.kinds().iter().any(|k| k == "oms.reconciled"));
}

#[tokio::test]
async fn differences_are_reported_and_nothing_is_overwritten() {
    let rig = Rig::unlimited().await;
    bought(&rig, "10", "100").await;

    let breaks = reconcile(
        &rig,
        BrokerSnapshot {
            positions: vec![holds("NSE:TCS", "3")],
            cash: Some(money("5000")),
            open_orders: None,
        },
    )
    .await;

    assert_eq!(
        breaks,
        vec![
            Break::Position {
                instrument: "NSE:INFY".into(),
                book: qty("10"),
                broker: qty("0"),
                orders_working: false,
            },
            Break::Position {
                instrument: "NSE:TCS".into(),
                book: qty("0"),
                broker: qty("3"),
                orders_working: false,
            },
            Break::Cash {
                book: money("-1000"),
                broker: money("5000"),
            },
        ]
    );
    assert_eq!(rig.position(), qty("10"));
    assert_eq!(rig.oms.cash("paper"), money("-1000"));
}

#[tokio::test]
async fn cash_within_the_tolerance_is_not_a_break() {
    let rig = Rig::unlimited().await;
    bought(&rig, "10", "100").await;
    let mut near = snapshot(vec![holds("NSE:INFY", "10")]);
    near.cash = Some(money("-1000.5"));

    let breaks = rig
        .oms
        .reconcile("paper", &near, money("0.5"), actor())
        .await
        .unwrap();

    assert!(breaks.is_empty(), "{breaks:?}");
}

#[tokio::test]
async fn orders_on_one_side_only_are_reported() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let accept = |order: NewOrder| {
        let (oms, venue) = (rig.oms.clone(), venue.clone());
        async move {
            oms.submit(&*venue, order.clone(), None, actor())
                .await
                .unwrap();
            order
        }
    };
    let listed = accept(buy("1", "10")).await;
    let missing = accept(buy("2", "10")).await;
    venue.reply_to_place(Err(VenueError::Unknown("timeout".into())));
    let unresolved = accept(buy("3", "10")).await;
    let at_broker = |order: &NewOrder| SnapshotOrder {
        venue_order_id: venue_id(&order.client_order_id),
        client_order_id: Some(order.client_order_id.clone()),
    };
    let foreign = SnapshotOrder {
        venue_order_id: VenueOrderId::new("elsewhere").unwrap(),
        client_order_id: None,
    };
    // Without a client order id, the venue's id is enough.
    let mut by_venue_id = at_broker(&listed);
    by_venue_id.client_order_id = None;

    let breaks = reconcile(
        &rig,
        BrokerSnapshot {
            positions: vec![],
            cash: None,
            open_orders: Some(vec![by_venue_id, at_broker(&unresolved), foreign.clone()]),
        },
    )
    .await;

    assert_eq!(breaks.len(), 3, "{breaks:?}");
    assert!(breaks.contains(&Break::UnknownOrder {
        venue_order_id: foreign.venue_order_id,
        client_order_id: None,
    }));
    assert!(breaks.contains(&Break::UnresolvedOrderWorking {
        client_order_id: unresolved.client_order_id.clone(),
        venue_order_id: venue_id(&unresolved.client_order_id),
    }));
    assert!(breaks.contains(&Break::MissingOrder {
        client_order_id: missing.client_order_id.clone(),
    }));
    // None of the orders changed.
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("6"));
}

#[tokio::test]
async fn a_position_break_says_whether_orders_were_working() {
    let rig = Rig::unlimited().await;
    rig.oms
        .submit(&*FakeVenue::paper(), buy("5", "10"), None, actor())
        .await
        .unwrap();

    let breaks = reconcile(&rig, snapshot(vec![holds("NSE:INFY", "5")])).await;

    assert!(matches!(
        breaks[..],
        [Break::Position {
            orders_working: true,
            ..
        }]
    ));
}

#[tokio::test]
async fn a_person_corrects_the_book_with_a_reason_and_no_pnl() {
    let rig = Rig::unlimited().await;
    bought(&rig, "10", "100").await;

    rig.oms
        .adjust_position(
            "paper",
            "NSE:INFY",
            qty("-4"),
            px("500"),
            "sold at the broker before APEX",
            actor(),
        )
        .await
        .unwrap();
    rig.oms
        .adjust_position("paper", "NSE:TCS", qty("3"), px("50"), "holding", actor())
        .await
        .unwrap();
    rig.oms
        .adjust_cash("paper", money("10000"), "opening balance", actor())
        .await
        .unwrap();

    let rig = rig.restart().await;
    assert_eq!(rig.oms.position("paper", "NSE:INFY").cost, money("600"));
    assert_eq!(rig.oms.position("paper", "NSE:TCS").cost, money("150"));
    assert_eq!(rig.oms.cash("paper"), money("9000"));
    assert!(rig.oms.daily_pnl("paper").is_zero());
    let mut agreed = snapshot(vec![holds("NSE:INFY", "6"), holds("NSE:TCS", "3")]);
    agreed.cash = Some(money("9000"));
    assert!(reconcile(&rig, agreed).await.is_empty());

    for (quantity, price, reason) in [("0", "1", "x"), ("1", "0", "x"), ("1", "1", " ")] {
        let result = rig
            .oms
            .adjust_position(
                "paper",
                "NSE:INFY",
                qty(quantity),
                px(price),
                reason,
                actor(),
            )
            .await;
        assert!(matches!(result, Err(OmsError::Invalid(_))), "{result:?}");
    }
    let unexplained = rig.oms.adjust_cash("paper", money("1"), "", actor()).await;
    assert!(
        matches!(unexplained, Err(OmsError::Invalid(_))),
        "{unexplained:?}"
    );
}
