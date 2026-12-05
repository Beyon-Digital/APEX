//! Charges worked out by hand. The Indian rates are unverified data; these tests pin the
//! arithmetic done on them, not that they are right.

use apex_model::{Notional, Px, Qty};
use apex_oms::Side;
use apex_sim::{FeeBook, FeeError, FeeSchedule, Liquidity, OrderFills};
use chrono::NaiveDate;

fn money(text: &str) -> Notional {
    text.parse().unwrap()
}

fn px(text: &str) -> Px {
    text.parse().unwrap()
}

fn qty(text: &str) -> Qty {
    text.parse().unwrap()
}

fn date(y: i32, m: u32, d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, d).unwrap()
}

/// The charge on one fill that is the whole order.
fn charge(schedule: &str, day: NaiveDate, side: Side, price: &str, units: &str) -> Notional {
    let book = FeeBook::india_unverified();
    let schedule = book.in_force(schedule, day).unwrap();
    let mut fills = OrderFills::default();
    fills
        .add(Liquidity::Taker, px(price), qty(units), qty(units))
        .unwrap();
    schedule.total(side, &fills).unwrap()
}

#[test]
fn equity_delivery_buy() {
    // Turnover 15 000: tax 15, exchange 0.4455, SEBI 0.015, stamp 2.25, GST 18% of 0.4605.
    assert_eq!(
        charge(
            "zerodha-nse-equity-delivery",
            date(2026, 1, 5),
            Side::Buy,
            "1500",
            "10"
        ),
        money("17.79339")
    );
}

#[test]
fn equity_intraday_sell() {
    // Turnover 50 000: brokerage 15, tax 12.5, exchange 1.485, SEBI 0.05, GST 2.9763.
    assert_eq!(
        charge(
            "zerodha-nse-equity-intraday",
            date(2026, 1, 5),
            Side::Sell,
            "500",
            "100"
        ),
        money("32.0113")
    );
}

#[test]
fn futures_each_way_and_across_the_change_of_version() {
    let id = "zerodha-nse-equity-futures";
    // Buy, turnover 1 800 000: brokerage capped at 20, exchange 31.14, SEBI 1.8, stamp 36,
    // GST 9.5292.
    assert_eq!(
        charge(id, date(2026, 3, 31), Side::Buy, "24000", "75"),
        money("98.4692")
    );
    // Sell, turnover 1 807 500: brokerage 20, tax 361.5, exchange 31.26975, SEBI 1.8075,
    // GST 9.553905.
    assert_eq!(
        charge(id, date(2026, 3, 31), Side::Sell, "24100", "75"),
        money("424.131155")
    );
    // From 1 April 2026 the tax on the sale is 0.05%: 903.75.
    assert_eq!(
        charge(id, date(2026, 4, 1), Side::Sell, "24100", "75"),
        money("966.381155")
    );
}

#[test]
fn options_are_charged_on_premium_with_flat_brokerage() {
    // Turnover 15 000: brokerage 20, exchange 5.2545, SEBI 0.015, stamp 0.45, GST 4.54851.
    assert_eq!(
        charge(
            "zerodha-nse-equity-options",
            date(2026, 1, 5),
            Side::Buy,
            "200",
            "75"
        ),
        money("30.26801")
    );
}

#[test]
fn a_cap_applies_once_to_an_order_however_it_fills() {
    let book = FeeBook::india_unverified();
    let schedule = book
        .in_force("zerodha-nse-equity-futures", date(2026, 1, 5))
        .unwrap();
    let mut fills = OrderFills::default();
    let mut paid = Notional::ZERO;
    for _ in 0..2 {
        let before = schedule.total(Side::Buy, &fills).unwrap();
        fills
            .add(Liquidity::Taker, px("24000"), qty("75"), qty("75"))
            .unwrap();
        let fee = schedule
            .total(Side::Buy, &fills)
            .unwrap()
            .checked_sub(before)
            .unwrap();
        paid = paid.checked_add(fee).unwrap();
    }
    // Twice the 98.4692 of one lot, less the second brokerage and its GST.
    assert_eq!(paid, money("173.3384"));
    let brokerage = schedule
        .charges(Side::Buy, &fills)
        .unwrap()
        .into_iter()
        .find(|(name, _)| name == "brokerage")
        .unwrap()
        .1;
    assert_eq!(brokerage, money("20"));
}

#[test]
fn every_indian_schedule_says_where_it_came_from_and_that_it_is_unverified() {
    let book = FeeBook::india_unverified();
    let all: Vec<&FeeSchedule> = book.schedules().collect();
    assert!(all.len() >= 6);
    for schedule in all {
        assert!(!schedule.verified, "{}", schedule.id);
        assert!(schedule.source.to_lowercase().contains("not checked"));
        assert!(schedule.effective_from >= date(2024, 10, 1));
        assert_eq!(schedule.currency, "INR");
    }
    // Nothing is assumed about a day before the first version.
    assert!(book
        .in_force("zerodha-nse-equity-futures", date(2024, 9, 30))
        .is_none());
    let version = |day| {
        book.in_force("zerodha-nse-equity-futures", day)
            .unwrap()
            .version
    };
    assert_eq!(version(date(2024, 10, 1)), 1);
    assert_eq!(version(date(2026, 3, 31)), 1);
    assert_eq!(version(date(2026, 4, 1)), 2);
}

#[test]
fn maker_and_taker_rates_apply_to_their_own_fills() {
    let schedule = FeeSchedule::maker_taker(
        "perp",
        "USDT",
        px("-0.0001"),
        px("0.0005"),
        date(2026, 1, 1),
        "a made-up venue",
    );
    let mut fills = OrderFills::default();
    fills
        .add(Liquidity::Maker, px("100"), qty("10"), qty("10"))
        .unwrap();
    fills
        .add(Liquidity::Taker, px("100"), qty("20"), qty("20"))
        .unwrap();
    // A rebate of 0.1 and a charge of 1.
    assert_eq!(schedule.total(Side::Sell, &fills).unwrap(), money("0.9"));
    assert!(!schedule.verified);
}

#[test]
fn a_schedule_that_cannot_be_trusted_is_refused() {
    let load = |text: &str| FeeBook::from_json(text).unwrap_err();
    let schedule = |source: &str, of: &str| {
        format!(
            r#"{{"schedules":[{{"id":"x","version":1,"effective_from":"2026-01-01","source":"{source}",
            "verified":false,"currency":"INR","charges":[
            {{"name":"gst","basis":{{"type":"on_charges","rate":"0.18","of":["{of}"]}}}}]}}]}}"#
        )
    };
    assert!(matches!(
        load(&schedule("", "gst")),
        FeeError::Invalid { .. }
    ));
    // A charge on charges may only name ones listed before it.
    assert!(matches!(
        load(&schedule("somewhere", "brokerage")),
        FeeError::Invalid { .. }
    ));
    assert!(matches!(load("{}"), FeeError::Unreadable(_)));

    let mut book = FeeBook::new();
    book.add(FeeSchedule::free("free", "INR", date(2020, 1, 1)))
        .unwrap();
    assert!(book
        .add(FeeSchedule::free("free", "INR", date(2021, 1, 1)))
        .is_err());
}
