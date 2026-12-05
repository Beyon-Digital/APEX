//! Reading the state without changing it or the journal, as a shadow host does.

mod common;

use apex_model::{Notional, VenueOrderId};
use apex_oms::{Break, BrokerSnapshot, Side, SnapshotPosition};
use common::*;

#[tokio::test]
async fn positions_lists_what_is_held_per_account_and_leaves_out_what_is_flat() {
    let rig = Rig::unlimited().await;
    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Buy, "t1", "10", "100"),
            actor(),
        )
        .await
        .unwrap();
    let mut other = outside_fill(Side::Sell, "t2", "3", "50");
    other.instrument = "NSE:TCS".into();
    rig.oms.record_fill("paper", other, actor()).await.unwrap();

    let held = rig.oms.positions("paper");
    assert_eq!(
        held.keys().collect::<Vec<_>>(),
        ["NSE:INFY", "NSE:TCS"],
        "{held:?}"
    );
    assert_eq!(held["NSE:INFY"].quantity, qty("10"));
    assert_eq!(held["NSE:TCS"].quantity, qty("-3"));
    assert!(rig.oms.positions("zerodha").is_empty());

    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Sell, "t3", "10", "101"),
            actor(),
        )
        .await
        .unwrap();
    assert_eq!(
        rig.oms.positions("paper").keys().collect::<Vec<_>>(),
        ["NSE:TCS"]
    );
}

#[tokio::test]
async fn an_order_is_found_by_the_venues_id_even_after_it_has_finished() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = buy("5", "100");
    rig.oms
        .submit(venue.as_ref(), order.clone(), None, actor())
        .await
        .unwrap();
    let id = venue_id(&order.client_order_id);
    rig.oms
        .record_fill("paper", fill_of(&order, "t1", "5", "100"), actor())
        .await
        .unwrap();

    let found = rig.oms.order_by_venue_id("paper", &id).unwrap();
    assert_eq!(found.order.client_order_id, order.client_order_id);
    assert_eq!(found.life.filled(), qty("5"));
    assert!(rig.oms.order_by_venue_id("zerodha", &id).is_none());
    let unknown = VenueOrderId::new("nope").unwrap();
    assert!(rig.oms.order_by_venue_id("paper", &unknown).is_none());
}

#[tokio::test]
async fn compare_reports_the_same_breaks_as_reconcile_and_records_nothing() {
    let rig = Rig::unlimited().await;
    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Buy, "t1", "10", "100"),
            actor(),
        )
        .await
        .unwrap();
    let before = rig.log.kinds();
    let snapshot = BrokerSnapshot {
        positions: vec![SnapshotPosition {
            instrument: "NSE:INFY".into(),
            quantity: qty("7"),
        }],
        cash: None,
        open_orders: None,
    };

    let breaks = rig
        .oms
        .compare("paper", &snapshot, Notional::ZERO)
        .unwrap();

    assert_eq!(
        breaks,
        [Break::Position {
            instrument: "NSE:INFY".into(),
            book: qty("10"),
            broker: qty("7"),
            orders_working: false,
        }]
    );
    assert_eq!(rig.log.kinds(), before);
    assert_eq!(
        rig.oms
            .reconcile("paper", &snapshot, Notional::ZERO, actor())
            .await
            .unwrap(),
        breaks
    );
}
