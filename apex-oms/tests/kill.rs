//! Cancels, the three levels of the kill switch, and flattening.

mod common;

use apex_model::{OrderEvent, OrderState};
use apex_oms::{
    CancelOutcome, FlattenCommand, Halt, KillCommand, KillLevel, NewOrder, OmsError, OrderKind,
    Refusal, Side, VenueError,
};
use common::*;
use std::collections::BTreeMap;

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

async fn holding(rig: &Rig, side: Side, quantity: &str) {
    rig.oms
        .record_fill(
            "paper",
            outside_fill(side, "held", quantity, "100"),
            actor(),
        )
        .await
        .unwrap();
}

fn flat(side: Side, quantity: &str) -> FlattenCommand {
    FlattenCommand {
        venue: "paper".into(),
        instrument: "NSE:INFY".into(),
        side,
        quantity: qty(quantity),
    }
}

fn flattens(commands: &[KillCommand]) -> Vec<FlattenCommand> {
    commands
        .iter()
        .filter_map(|command| match command {
            KillCommand::Flatten(flatten) => Some(flatten.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_cancel_is_a_request_until_the_venue_confirms_it() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = sent(&rig, &venue, buy("10", "100")).await;

    let cancel = rig
        .oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();

    assert_eq!(cancel.outcome, CancelOutcome::Requested);
    assert_eq!(cancel.journal_error, None);
    assert_eq!(rig.state(&order), OrderState::PendingCancel);
    assert_eq!(
        venue.cancels.lock().unwrap()[0],
        (
            order.client_order_id.clone(),
            Some(venue_id(&order.client_order_id))
        )
    );
    assert_eq!(rig.oms.exposure("paper", "NSE:INFY").working_buy, qty("10"));

    // Asking again is allowed and sends again.
    rig.oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();
    assert_eq!(venue.cancels.lock().unwrap().len(), 2);
    rig.oms
        .report(
            "paper",
            &order.client_order_id,
            OrderEvent::Cancelled,
            actor(),
        )
        .await
        .unwrap();
    assert!(rig.oms.exposure("paper", "NSE:INFY").working_buy.is_zero());
}

#[tokio::test]
async fn a_refused_cancel_leaves_the_order_working_and_an_unclear_one_leaves_it_pending() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = sent(&rig, &venue, buy("10", "100")).await;

    venue.reply_to_cancel(Err(VenueError::Refused("too late".into())));
    let refused = rig
        .oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();
    assert_eq!(refused.outcome, CancelOutcome::Refused("too late".into()));
    assert_eq!(rig.state(&order), OrderState::Open);

    venue.reply_to_cancel(Err(VenueError::Unknown("timeout".into())));
    let unclear = rig
        .oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();
    assert_eq!(unclear.outcome, CancelOutcome::Unknown("timeout".into()));
    assert_eq!(rig.state(&order), OrderState::PendingCancel);
}

#[tokio::test]
async fn an_order_that_cannot_be_cancelled_says_why() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = unanswered(&rig, buy("10", "100")).await;

    let result = rig
        .oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await;

    assert!(
        matches!(result, Err(OmsError::NotCancellable(OrderState::Unknown))),
        "{result:?}"
    );
    assert!(venue.cancels.lock().unwrap().is_empty());
}

#[tokio::test]
async fn halt_stops_new_orders_until_a_person_resumes() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    sent(&rig, &venue, buy("1", "100")).await;

    let plan = rig.oms.kill(KillLevel::Halt, "enough", actor());

    assert!(plan.commands.is_empty());
    plan.receipt.durable().await.unwrap();
    // It stays on across a restart and the change of day.
    let rig = rig.restart().await;
    rig.set_day(9);
    assert_eq!(rig.oms.kill_level(), Some(KillLevel::Halt));
    assert!(matches!(rig.oms.halt("zerodha"), Some(Halt::Kill { .. })));
    let refused = rig
        .oms
        .submit(&*venue, buy("1", "100"), None, actor())
        .await;
    assert!(
        matches!(refused, Err(OmsError::Refused(Refusal::Killed(_)))),
        "{refused:?}"
    );

    rig.oms.resume(actor()).await.unwrap();

    assert_eq!(rig.oms.kill_level(), None);
    sent(&rig, &venue, buy("1", "100")).await;
    let rig = rig.restart().await;
    assert_eq!(rig.oms.kill_level(), None);
}

#[tokio::test]
async fn cancel_all_names_every_order_that_may_be_working() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let open = sent(&rig, &venue, buy("10", "100")).await;
    let unknown = unanswered(&rig, buy("2", "100")).await;
    let done = sent(&rig, &venue, buy("1", "100")).await;
    rig.oms
        .record_fill("paper", fill_of(&done, "t", "1", "100"), actor())
        .await
        .unwrap();

    let plan = rig.oms.kill(KillLevel::CancelAll, "enough", actor());

    assert_eq!(plan.commands.len(), 2);
    assert!(plan.commands.contains(&KillCommand::Cancel {
        venue: "paper".into(),
        client_order_id: open.client_order_id.clone(),
        venue_order_id: Some(venue_id(&open.client_order_id)),
    }));
    assert!(plan.commands.contains(&KillCommand::Lookup {
        venue: "paper".into(),
        client_order_id: unknown.client_order_id.clone(),
    }));
    // Nothing was done to the orders; the host carries the commands out.
    assert!(venue.cancels.lock().unwrap().is_empty());
}

#[tokio::test]
async fn levels_only_rise() {
    let rig = Rig::unlimited().await;
    rig.oms.kill(KillLevel::Flatten, "a", actor());
    let plan = rig.oms.kill(KillLevel::Halt, "b", actor());
    assert_eq!(plan.level, KillLevel::Flatten);
    assert_eq!(rig.oms.kill_level(), Some(KillLevel::Flatten));
}

#[tokio::test]
async fn flatten_closes_what_is_not_already_being_closed() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Buy, "10").await;
    let exit = sent(&rig, &venue, sell("4", "100")).await;

    let plan = rig.oms.kill(KillLevel::Flatten, "out", actor());

    assert_eq!(flattens(&plan.commands), vec![flat(Side::Sell, "6")]);
    rig.oms
        .cancel(&*venue, &exit.client_order_id, actor())
        .await
        .unwrap();
    rig.oms
        .report(
            "paper",
            &exit.client_order_id,
            OrderEvent::Cancelled,
            actor(),
        )
        .await
        .unwrap();
    assert_eq!(
        flattens(&rig.oms.kill_commands()),
        vec![flat(Side::Sell, "10")]
    );
}

#[tokio::test]
async fn a_flatten_order_is_a_recorded_market_order_that_cannot_flip_the_position() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Sell, "10").await;

    let early = rig
        .oms
        .flatten(&*venue, &flat(Side::Buy, "10"), BTreeMap::new(), actor())
        .await;
    assert!(matches!(early, Err(OmsError::Flatten(_))), "{early:?}");
    rig.oms.kill(KillLevel::CancelAll, "stop", actor());
    let still = rig
        .oms
        .flatten(&*venue, &flat(Side::Buy, "10"), BTreeMap::new(), actor())
        .await;
    assert!(matches!(still, Err(OmsError::Flatten(_))), "{still:?}");
    rig.oms.kill(KillLevel::Flatten, "out", actor());
    for wrong in [
        flat(Side::Sell, "1"),
        flat(Side::Buy, "11"),
        flat(Side::Buy, "0"),
    ] {
        let result = rig
            .oms
            .flatten(&*venue, &wrong, BTreeMap::new(), actor())
            .await;
        assert!(matches!(result, Err(OmsError::Flatten(_))), "{result:?}");
    }
    assert_eq!(venue.placed(), 0);

    // No price is needed to get out.
    let params = BTreeMap::from([("product".to_string(), "MIS".to_string())]);
    let sent = rig
        .oms
        .flatten(&*venue, &flat(Side::Buy, "10"), params.clone(), actor())
        .await
        .unwrap();

    let placed = venue.placed.lock().unwrap()[0].clone();
    assert_eq!(placed.client_order_id, sent.client_order_id);
    assert_eq!(placed.kind, OrderKind::Market);
    assert_eq!(placed.side, Side::Buy);
    assert_eq!(placed.quantity, qty("10"));
    assert_eq!(placed.params, params);
    assert!(rig.oms.order(&sent.client_order_id).unwrap().flatten);
    // It is working, so there is nothing left to flatten.
    assert!(flattens(&rig.oms.kill_commands()).is_empty());
    let twice = rig
        .oms
        .flatten(&*venue, &flat(Side::Buy, "10"), BTreeMap::new(), actor())
        .await;
    assert!(matches!(twice, Err(OmsError::Flatten(_))), "{twice:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn flatten_commands_carried_out_at_once_close_the_position_once() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Buy, "10").await;
    rig.oms.kill(KillLevel::Flatten, "out", actor());

    let tasks: Vec<_> = (0..20)
        .map(|_| {
            let (oms, venue) = (rig.oms.clone(), venue.clone());
            tokio::spawn(async move {
                oms.flatten(&*venue, &flat(Side::Sell, "10"), BTreeMap::new(), actor())
                    .await
            })
        })
        .collect();
    for task in tasks {
        let _ = task.await.unwrap();
    }

    assert_eq!(venue.placed(), 1);
}

#[tokio::test]
async fn a_flatten_order_that_cannot_be_recorded_is_not_sent() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Buy, "10").await;
    rig.oms.kill(KillLevel::Flatten, "out", actor());
    rig.log.fail_commit_of("oms.submitted");

    let result = rig
        .oms
        .flatten(&*venue, &flat(Side::Sell, "10"), BTreeMap::new(), actor())
        .await;

    assert!(matches!(result, Err(OmsError::Journal(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn the_kill_switch_works_with_a_broken_journal() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = sent(&rig, &venue, buy("10", "100")).await;
    rig.log.break_now();

    let plan = rig.oms.kill(KillLevel::CancelAll, "disk gone", actor());

    assert_eq!(rig.oms.kill_level(), Some(KillLevel::CancelAll));
    assert_eq!(plan.commands.len(), 1);
    assert!(plan.receipt.durable().await.is_err());
    let cancel = rig
        .oms
        .cancel(&*venue, &order.client_order_id, actor())
        .await
        .unwrap();
    assert_eq!(cancel.outcome, CancelOutcome::Requested);
    assert!(cancel.journal_error.is_some());
    assert_eq!(venue.cancels.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_cancel_does_not_wait_for_the_disk_before_going_out() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let order = sent(&rig, &venue, buy("10", "100")).await;
    let release = rig.log.hold("oms.order");
    let task = {
        let (oms, venue, id) = (rig.oms.clone(), venue.clone(), order.client_order_id);
        tokio::spawn(async move { oms.cancel(&*venue, &id, actor()).await })
    };

    eventually("the cancel", || venue.cancels.lock().unwrap().len() == 1).await;

    release.send(true).unwrap();
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn a_kill_that_arrives_before_the_order_is_sent_stops_it() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let release = rig.log.hold("oms.submitted");
    let order = buy("1", "10");
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the order", || {
        rig.oms.order(&order.client_order_id).is_some()
    })
    .await;
    rig.oms.kill(KillLevel::Halt, "stop", actor());
    release.send(true).unwrap();

    let result = task.await.unwrap();

    assert!(
        matches!(result, Err(OmsError::Refused(Refusal::Killed(_)))),
        "{result:?}"
    );
    assert_eq!(venue.placed(), 0);
    assert_eq!(rig.state(&order), OrderState::Cancelled);
}

#[tokio::test]
async fn getting_out_is_allowed_after_a_loss_halt_too() {
    let rig = Rig::new(apex_oms::RiskLimits {
        max_daily_loss: Some(money("10")),
        ..apex_oms::RiskLimits::unlimited()
    })
    .await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Buy, "10").await;
    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Sell, "loss", "5", "90"),
            actor(),
        )
        .await
        .unwrap();
    rig.oms.kill(KillLevel::Flatten, "out", actor());

    rig.oms
        .flatten(&*venue, &flat(Side::Sell, "5"), BTreeMap::new(), actor())
        .await
        .unwrap();

    assert_eq!(venue.placed(), 1);
}

#[tokio::test]
async fn an_order_settled_by_hand_before_it_was_sent_is_not_sent() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    let release = rig.log.hold("oms.submitted");
    let order = buy("1", "10");
    let task = {
        let (oms, venue, order) = (rig.oms.clone(), venue.clone(), order.clone());
        tokio::spawn(async move { oms.submit(&*venue, order, None, actor()).await })
    };
    eventually("the order", || {
        rig.oms.order(&order.client_order_id).is_some()
    })
    .await;
    let by_hand = {
        let (oms, id) = (rig.oms.clone(), order.client_order_id.clone());
        tokio::spawn(async move {
            oms.report("paper", &id, OrderEvent::Cancelled, actor())
                .await
        })
    };
    eventually("the report", || rig.state(&order) == OrderState::Cancelled).await;
    release.send(true).unwrap();

    let result = task.await.unwrap();

    assert!(matches!(result, Err(OmsError::Invalid(_))), "{result:?}");
    by_hand.await.unwrap().unwrap();
    assert_eq!(venue.placed(), 0);
}

#[tokio::test]
async fn a_flatten_order_overtaken_by_the_position_closing_is_not_sent() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    holding(&rig, Side::Buy, "10").await;
    rig.oms.kill(KillLevel::Flatten, "out", actor());
    let release = rig.log.hold("oms.submitted");
    let task = {
        let (oms, venue) = (rig.oms.clone(), venue.clone());
        tokio::spawn(async move {
            oms.flatten(&*venue, &flat(Side::Sell, "10"), BTreeMap::new(), actor())
                .await
        })
    };
    eventually("the order", || !rig.oms.pending_lookups().is_empty()).await;
    // Closed at the broker by hand in the meantime.
    rig.oms
        .record_fill(
            "paper",
            outside_fill(Side::Sell, "by-hand", "10", "100"),
            actor(),
        )
        .await
        .unwrap();
    release.send(true).unwrap();

    let result = task.await.unwrap();

    assert!(matches!(result, Err(OmsError::Flatten(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
    assert!(rig.oms.pending_lookups().is_empty());
}

#[tokio::test]
async fn a_kill_the_journal_had_no_room_for_is_written_before_anything_else() {
    let rig = Rig::unlimited().await;
    rig.log.refuse_once();

    let plan = rig.oms.kill(KillLevel::Halt, "busy disk", actor());

    assert_eq!(rig.oms.kill_level(), Some(KillLevel::Halt));
    assert!(plan.receipt.durable().await.is_err());
    assert_eq!(rig.oms.unavailable(), None);
    holding(&rig, Side::Buy, "1").await;
    let rig = rig.restart().await;
    assert_eq!(rig.oms.kill_level(), Some(KillLevel::Halt));
}

#[tokio::test]
async fn a_full_journal_queue_refuses_an_order_without_stopping_the_manager() {
    let rig = Rig::unlimited().await;
    let venue = FakeVenue::paper();
    rig.log.refuse_once();

    let result = rig.oms.submit(&*venue, buy("1", "10"), None, actor()).await;

    assert!(matches!(result, Err(OmsError::Journal(_))), "{result:?}");
    assert_eq!(venue.placed(), 0);
    assert!(rig.oms.exposure("paper", "NSE:INFY").working_buy.is_zero());
    sent(&rig, &venue, buy("1", "10")).await;
}
