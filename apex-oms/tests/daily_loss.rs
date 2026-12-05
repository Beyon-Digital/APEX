//! The daily loss halt: tripped by realized losses, kept across restarts, over at the next
//! trading day.

mod common;

use apex_model::OrderState;
use apex_oms::{Halt, OmsError, Refusal, RiskLimits, Side};
use common::*;

fn limit(loss: &str) -> RiskLimits {
    RiskLimits {
        max_daily_loss: Some(money(loss)),
        ..RiskLimits::unlimited()
    }
}

/// Buy one at 1000 and sell it `loss` lower.
async fn lose(rig: &Rig, venue: &str, tag: &str, loss: i64) {
    for (side, trade, price) in [
        (Side::Buy, format!("{tag}-in"), 1000),
        (Side::Sell, format!("{tag}-out"), 1000 - loss),
    ] {
        let fill = outside_fill(side, &trade, "1", &price.to_string());
        rig.oms.record_fill(venue, fill, actor()).await.unwrap();
    }
}

async fn try_buy(rig: &Rig, venue: &'static str) -> Result<(), Refusal> {
    match rig
        .oms
        .submit(&*FakeVenue::named(venue), buy("1", "10"), None, actor())
        .await
    {
        Ok(_) => Ok(()),
        Err(OmsError::Refused(refusal)) => Err(refusal),
        Err(other) => panic!("{other}"),
    }
}

fn is_loss_refusal(result: &Result<(), Refusal>) -> bool {
    matches!(result, Err(Refusal::DailyLoss { .. }))
}

#[tokio::test]
async fn reaching_the_limit_halts_the_account() {
    let rig = Rig::new(limit("100")).await;
    lose(&rig, "paper", "a", 99).await;
    assert_eq!(rig.oms.halt("paper"), None);
    try_buy(&rig, "paper").await.unwrap();

    lose(&rig, "paper", "b", 1).await;

    assert_eq!(
        rig.oms.halt("paper"),
        Some(Halt::DailyLoss {
            day: day(7),
            loss: money("100"),
            limit: money("100")
        })
    );
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
    assert!(rig.log.kinds().iter().any(|k| k == "oms.loss_halt"));
    // Another account has its own day.
    try_buy(&rig, "zerodha").await.unwrap();
}

#[tokio::test]
async fn the_halt_survives_a_restart_and_ends_with_the_trading_day() {
    let rig = Rig::new(limit("100")).await;
    lose(&rig, "paper", "a", 150).await;

    let rig = rig.restart().await;
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
    // A winning trade later in the day does not undo it.
    lose(&rig, "paper", "b", -500).await;
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
    // Nor does a calendar that steps back.
    rig.set_day(6);
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));

    rig.set_day(8);
    assert_eq!(rig.oms.halt("paper"), None);
    assert!(rig.oms.daily_pnl("paper").is_zero());
    try_buy(&rig, "paper").await.unwrap();
}

#[tokio::test]
async fn a_halt_record_lost_in_a_crash_is_made_again() {
    let rig = Rig::new(limit("100")).await;
    rig.log.fail_commit_of("oms.loss_halt");
    rig.oms
        .record_fill("paper", outside_fill(Side::Buy, "in", "1", "1000"), actor())
        .await
        .unwrap();
    let result = rig
        .oms
        .record_fill(
            "paper",
            outside_fill(Side::Sell, "out", "1", "800"),
            actor(),
        )
        .await;
    assert!(result.is_err(), "the halt could not be recorded");
    assert!(!rig.log.kinds().iter().any(|k| k == "oms.loss_halt"));

    let rig = rig.restart().await;

    assert!(matches!(
        rig.oms.halt("paper"),
        Some(Halt::DailyLoss { .. })
    ));
    assert!(rig.log.kinds().iter().any(|k| k == "oms.loss_halt"));
}

#[tokio::test]
async fn a_loss_beyond_a_limit_that_was_lowered_halts_at_the_next_start() {
    let mut rig = Rig::new(limit("1000")).await;
    lose(&rig, "paper", "a", 200).await;
    rig.limits = limit("100");

    let rig = rig.restart().await;

    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
}

#[tokio::test]
async fn a_person_may_lift_the_halt_without_erasing_the_loss() {
    let rig = Rig::new(limit("100")).await;
    lose(&rig, "paper", "a", 150).await;

    rig.oms.clear_loss_halt("paper", actor()).await.unwrap();

    assert_eq!(rig.oms.halt("paper"), None);
    assert_eq!(rig.oms.daily_pnl("paper"), money("-150"));
    try_buy(&rig, "paper").await.unwrap();
    let rig = rig.restart().await;
    assert_eq!(rig.oms.halt("paper"), None);
    // A further full limit trips it again.
    lose(&rig, "paper", "b", 99).await;
    assert_eq!(rig.oms.halt("paper"), None);
    lose(&rig, "paper", "c", 1).await;
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
}

#[tokio::test]
async fn fees_count_towards_the_limit() {
    let rig = Rig::new(limit("100")).await;
    let mut fill = outside_fill(Side::Buy, "t", "1", "10");
    fill.fee = money("100");
    rig.oms.record_fill("paper", fill, actor()).await.unwrap();
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
}

#[tokio::test]
async fn a_trade_counts_on_its_own_day_but_never_on_a_later_one_than_today() {
    let rig = Rig::new(limit("100")).await;
    let trade = |side, id: &str, price: &str, d| {
        let mut fill = outside_fill(side, id, "1", price);
        fill.day = Some(day(d));
        fill
    };
    // Yesterday's loss, fetched today.
    for fill in [
        trade(Side::Buy, "a", "1000", 6),
        trade(Side::Sell, "b", "500", 6),
    ] {
        rig.oms.record_fill("paper", fill, actor()).await.unwrap();
    }
    assert_eq!(rig.oms.realized_pnl("paper", day(6)), money("-500"));
    try_buy(&rig, "paper").await.unwrap();

    // A venue whose calendar is already on tomorrow.
    for fill in [
        trade(Side::Buy, "c", "1000", 8),
        trade(Side::Sell, "d", "500", 8),
    ] {
        rig.oms.record_fill("paper", fill, actor()).await.unwrap();
    }
    assert_eq!(rig.oms.daily_pnl("paper"), money("-500"));
    assert!(is_loss_refusal(&try_buy(&rig, "paper").await));
}

#[tokio::test]
async fn a_halt_that_arrives_before_the_order_is_sent_stops_it() {
    let rig = Rig::new(limit("100")).await;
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
    lose(&rig, "paper", "a", 150).await;
    release.send(true).unwrap();

    let result = task.await.unwrap();

    assert!(
        matches!(result, Err(OmsError::Refused(Refusal::DailyLoss { .. }))),
        "{result:?}"
    );
    assert_eq!(venue.placed(), 0);
    assert_eq!(rig.state(&order), OrderState::Cancelled);
}
