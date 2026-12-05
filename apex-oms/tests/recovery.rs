//! Crash and restart: what may be working is listed for lookup, and nothing is ever sent again.

mod common;

use apex_journal::{Actor, ActorKind, DeviceKey, Journal, NewEvent, Options};
use apex_model::{OrderEvent, OrderState};
use apex_oms::{
    BrokerSnapshot, FillReport, FlattenCommand, KillLevel, NewOrder, Oms, OmsConfig, OmsError,
    Resolution, RiskLimits, Side, VenueError, VenueOrder, VenueState,
};
use common::*;
use serde_json::json;
use std::sync::atomic::Ordering;
use std::sync::Arc;

async fn sent(rig: &Rig, venue: &FakeVenue, order: NewOrder) -> NewOrder {
    rig.oms
        .submit(venue, order.clone(), None, actor())
        .await
        .unwrap();
    order
}

async fn unanswered(rig: &Rig, order: NewOrder) -> NewOrder {
    let venue = FakeVenue::paper();
    venue.reply_to_place(Err(VenueError::Unknown("timeout".into())));
    sent(rig, &venue, order).await
}

fn found(order: &NewOrder, filled: &str, fills: Vec<FillReport>, state: VenueState) -> VenueOrder {
    VenueOrder {
        venue_order_id: venue_id(&order.client_order_id),
        quantity: order.quantity,
        filled: qty(filled),
        fills,
        state,
    }
}

#[tokio::test]
async fn an_order_caught_by_a_crash_while_being_sent_comes_back_unknown_and_is_not_resent() {
    let rig = Rig::new(RiskLimits {
        max_position_quantity: Some(qty("10")),
        ..RiskLimits::unlimited()
    })
    .await;
    let venue = FakeVenue::paper();
    venue.hang.store(true, Ordering::SeqCst);
    let order = buy("10", "100");
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the venue call", || venue.placed() == 1).await;

    let after = rig.crash_image().await;

    assert_eq!(after.state(&order), OrderState::Unknown);
    let lookups = after.oms.pending_lookups();
    assert_eq!(lookups.len(), 1);
    assert_eq!(lookups[0].venue, "paper");
    assert_eq!(lookups[0].client_order_id, order.client_order_id);
    assert_eq!(lookups[0].venue_order_id, None);
    assert_eq!(lookups[0].state, OrderState::Unknown);
    assert_eq!(
        after.oms.exposure("paper", "NSE:INFY").working_buy,
        qty("10")
    );
    // The same order asked for again is refused, so a retry cannot double it.
    let fresh = FakeVenue::paper();
    let again = after
        .oms
        .submit(&*fresh, order.clone(), None, actor())
        .await;
    assert!(
        matches!(again, Err(OmsError::DuplicateOrder(_))),
        "{again:?}"
    );
    assert_eq!(fresh.placed(), 0);
    // The move to unknown is itself on record.
    let recorded =
        after.log.records().into_iter().any(|r| {
            r.kind == "oms.order" && r.payload["change"]["type"] == json!("outcome_unknown")
        });
    assert!(recorded);
    task.abort();
}

#[tokio::test]
async fn working_orders_are_listed_for_lookup_after_a_restart() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let open = sent(&rig, &venue, buy("10", "100")).await;
    let done = sent(&rig, &venue, buy("1", "100")).await;
    let unknown = unanswered(&rig, buy("2", "100")).await;
    rig.oms
        .record_fill("paper", fill_of(&open, "t1", "4", "100"), actor())
        .await
        .unwrap();
    rig.oms
        .record_fill("paper", fill_of(&done, "t2", "1", "100"), actor())
        .await
        .unwrap();

    let rig = rig.restart().await;

    let mut listed: Vec<_> = rig
        .oms
        .pending_lookups()
        .into_iter()
        .map(|l| (l.client_order_id, l.state, l.venue_order_id.is_some()))
        .collect();
    listed.sort_by(|a, b| a.0.cmp(&b.0));
    let mut expected = vec![
        (open.client_order_id, OrderState::PartiallyFilled, true),
        (unknown.client_order_id, OrderState::Unknown, false),
    ];
    expected.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(listed, expected);
    assert_eq!(venue.placed(), 2, "a restart sends nothing");
}

#[tokio::test]
async fn an_order_the_venue_does_not_find_stays_unknown() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    let venue = FakeVenue::paper();

    let result = rig
        .oms
        .resolve(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();

    assert_eq!(result, Resolution::NotFound);
    assert_eq!(rig.state(&order), OrderState::Unknown);
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("10"));
    assert_eq!(venue.placed(), 0);

    venue.knows(&order.client_order_id, Err("unreachable".into()));
    let failed = rig
        .oms
        .resolve(&*venue, &order.client_order_id, actor())
        .await;
    assert!(matches!(failed, Err(OmsError::Venue(_))), "{failed:?}");
    assert_eq!(rig.state(&order), OrderState::Unknown);
}

#[tokio::test]
async fn a_found_order_takes_the_venues_trades_and_state() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    rig.oms
        .record_fill("paper", fill_of(&order, "t1", "4", "100"), actor())
        .await
        .unwrap();
    let venue = FakeVenue::paper();
    let fills = vec![
        fill_of(&order, "t1", "4", "100"),
        fill_of(&order, "t2", "2", "101"),
    ];
    venue.knows(
        &order.client_order_id,
        Ok(Some(found(&order, "6", fills, VenueState::Cancelled))),
    );

    let result = rig
        .oms
        .resolve(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();

    assert_eq!(result, Resolution::Updated(OrderState::Cancelled));
    assert_eq!(rig.position(), qty("6"));
    assert!(rig.oms.exposure("paper", "NSE:INFY").working_buy.is_zero());
    let record = rig.oms.order(&order.client_order_id).unwrap();
    assert_eq!(
        record.life.venue_order_id(),
        Some(&venue_id(&order.client_order_id))
    );
    assert!(rig.oms.pending_lookups().is_empty());
}

#[tokio::test]
async fn a_found_order_that_is_working_or_refused() {
    let rig = Rig::unlimited().await;
    let working = unanswered(&rig, buy("10", "100")).await;
    let refused = unanswered(&rig, buy("3", "100")).await;
    let venue = FakeVenue::paper();
    venue.knows(
        &working.client_order_id,
        Ok(Some(found(&working, "0", vec![], VenueState::Working))),
    );
    venue.knows(
        &refused.client_order_id,
        Ok(Some(found(
            &refused,
            "0",
            vec![],
            VenueState::Rejected("margin".into()),
        ))),
    );

    for order in [&working, &refused] {
        rig.oms
            .resolve(&*venue, &order.client_order_id, actor())
            .await
            .unwrap();
    }

    assert_eq!(rig.state(&working), OrderState::Open);
    assert_eq!(rig.state(&refused), OrderState::Rejected);
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("10"));
}

#[tokio::test]
async fn a_final_state_waits_until_every_trade_behind_it_has_been_seen() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    let venue = FakeVenue::paper();
    let fills = vec![fill_of(&order, "t1", "2", "100")];
    venue.knows(
        &order.client_order_id,
        Ok(Some(found(&order, "5", fills, VenueState::Cancelled))),
    );

    let result = rig
        .oms
        .resolve(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();

    assert_eq!(result, Resolution::MissingTrades(qty("3")));
    assert_eq!(rig.state(&order), OrderState::PartiallyFilled);
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("8"));
    assert_eq!(rig.oms.anomalies().len(), 1);
}

#[tokio::test]
async fn trades_are_taken_even_when_the_venues_quantity_cannot_be_applied() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = sent(&rig, &venue, buy("10", "100")).await;
    rig.oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();
    let mut changed = found(
        &order,
        "3",
        vec![fill_of(&order, "t1", "3", "100")],
        VenueState::Cancelled,
    );
    changed.quantity = qty("12");
    venue.knows(&order.client_order_id, Ok(Some(changed)));

    let result = rig
        .oms
        .resolve(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();

    assert_eq!(result, Resolution::Updated(OrderState::Cancelled));
    assert_eq!(rig.position(), qty("3"));
}

/// The host runs these on a multi-threaded runtime, so every future has to be `Send`.
#[tokio::test]
async fn the_futures_can_cross_threads() {
    fn send<T: Send>(_: T) {}
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let oms = &rig.oms;
    let id = buy("1", "1").client_order_id;
    let flatten = FlattenCommand {
        venue: "paper".into(),
        instrument: "NSE:INFY".into(),
        side: Side::Sell,
        quantity: qty("1"),
    };
    let snapshot = BrokerSnapshot {
        positions: vec![],
        cash: None,
        open_orders: None,
    };
    send(oms.submit(&*venue, buy("1", "1"), None, actor()));
    send(oms.cancel(&*venue, &id, actor()));
    send(oms.resolve(&*venue, &id, actor()));
    send(oms.report("paper", &id, OrderEvent::Expired, actor()));
    send(oms.record_fill("paper", outside_fill(Side::Buy, "t", "1", "1"), actor()));
    send(oms.flatten(&*venue, &flatten, Default::default(), actor()));
    send(oms.resume(actor()));
    send(oms.clear_loss_halt("paper", actor()));
    send(oms.adjust_position("paper", "NSE:INFY", qty("1"), px("1"), "x", actor()));
    send(oms.adjust_cash("paper", money("1"), "x", actor()));
    send(oms.reconcile("paper", &snapshot, money("0"), actor()));
    send(oms.kill(KillLevel::Halt, "x", actor()).receipt.durable());
}

#[tokio::test]
async fn a_person_can_state_that_an_unknown_order_was_never_placed() {
    let rig = Rig::unlimited().await;
    let order = unanswered(&rig, buy("10", "100")).await;
    rig.oms
        .report(
            "paper",
            &order.client_order_id,
            OrderEvent::Rejected {
                reason: "checked at the broker: no such order".into(),
            },
            actor(),
        )
        .await
        .unwrap();
    assert!(rig.oms.exposure("paper", "NSE:INFY").working_buy.is_zero());
}

async fn reopened_with(kind: &str, payload: serde_json::Value) -> Result<(), OmsError> {
    let dir = TempDir::new();
    let key = DeviceKey::generate().unwrap();
    let journal = Arc::new(Journal::open(dir.path(), &key, Options::default()).unwrap());
    journal
        .append(NewEvent::new(
            Actor::new(ActorKind::System, "test"),
            kind,
            payload,
        ))
        .unwrap()
        .await
        .unwrap();
    Oms::open(
        journal,
        OmsConfig {
            limits: RiskLimits::unlimited(),
        },
        Arc::new(|| day(7)),
    )
    .await
    .map(|_| ())
}

#[tokio::test]
async fn a_history_that_cannot_be_understood_stops_the_open() {
    for (kind, payload) in [
        ("oms.from_the_future", json!({"event": "from_the_future"})),
        ("oms.fill", json!({"event": "opened"})),
        (
            "oms.order",
            json!({"event": "order", "client_order_id": "missing", "change": {"type": "expired"}}),
        ),
    ] {
        let result = reopened_with(kind, payload).await;
        assert!(
            matches!(result, Err(OmsError::History { .. })),
            "{kind}: {result:?}"
        );
    }
}

#[tokio::test]
async fn records_of_other_parts_of_the_app_are_ignored() {
    reopened_with("legacy.order", json!({"anything": 1}))
        .await
        .unwrap();
}
