//! The pre-trade gate. Pure: it reads the state and says yes, with the price it valued the order
//! at, or why not. The caller holds the lock, so the answer and the reservation are one step.

use crate::state::State;
use crate::{Halt, NewOrder, OrderKind, Refusal, RiskLimits, Side};
use apex_model::{Notional, Px, Qty, Rounding};
use chrono::NaiveDate;

/// The price to check an order at: never lower than what it could trade at, as far as is known.
/// `None` when that is not known.
fn valuation(order: &NewOrder, mark: Option<Px>) -> Option<Px> {
    let mark = mark.filter(|p| p.is_positive());
    let known = |price: Px| price.is_positive().then_some(price);
    let or_mark = |price: Px| mark.map_or(price, |mark| mark.max(price));
    match order.kind {
        OrderKind::Market => mark,
        OrderKind::Limit { price } => known(price).map(|price| match order.side {
            Side::Buy => price,
            Side::Sell => or_mark(price),
        }),
        OrderKind::Stop { trigger } => known(trigger).map(or_mark),
        OrderKind::StopLimit { trigger, price } => {
            known(trigger)?;
            known(price).map(|price| match order.side {
                Side::Buy => price,
                Side::Sell => or_mark(price),
            })
        }
    }
}

impl From<Halt> for Refusal {
    fn from(halt: Halt) -> Self {
        match halt {
            Halt::Kill { reason, .. } => Refusal::Killed(reason),
            Halt::DailyLoss { day, loss, limit } => Refusal::DailyLoss { day, loss, limit },
        }
    }
}

pub(crate) fn assess(
    state: &State,
    limits: &RiskLimits,
    venue: &str,
    order: &NewOrder,
    mark: Option<Px>,
    today: NaiveDate,
) -> Result<Px, Refusal> {
    if let Some(halt) = state.halt(venue, today, limits.max_daily_loss) {
        return Err(halt.into());
    }
    if !order.quantity.is_positive() {
        return Err(Refusal::Quantity);
    }
    let price = valuation(order, mark).ok_or(Refusal::UnknownPrice)?;
    let value_of = |quantity: Qty| -> Result<Notional, Refusal> {
        price
            .checked_notional(quantity, Rounding::AwayFromZero)
            .ok_or(Refusal::OutOfRange)
    };
    if let Some(limit) = limits.max_order_value {
        let value = value_of(order.quantity)?;
        if value > limit {
            return Err(Refusal::OrderValue { value, limit });
        }
    }

    // The position this could leave behind if it and every working order on its side fill.
    let exposure = state.exposure(venue, &order.instrument);
    let working = match order.side {
        Side::Buy => exposure.working_buy,
        Side::Sell => exposure.working_sell,
    };
    let worst = working
        .checked_add(order.quantity)
        .and_then(|total| order.side.signed(total))
        .and_then(|change| exposure.position.checked_add(change))
        .ok_or(Refusal::OutOfRange)?;
    // Limits never stand in the way of reducing: same side of zero, and no further from it.
    let reducing = match order.side {
        Side::Sell => exposure.position.is_positive() && !worst.is_negative(),
        Side::Buy => exposure.position.is_negative() && !worst.is_positive(),
    };
    if reducing {
        return Ok(price);
    }
    let size = worst.checked_abs().ok_or(Refusal::OutOfRange)?;
    if let Some(limit) = limits.max_position_quantity {
        if size > limit {
            return Err(Refusal::PositionQuantity {
                would_reach: size,
                limit,
            });
        }
    }
    if let Some(limit) = limits.max_position_value {
        let would_reach = value_of(size)?;
        if would_reach > limit {
            return Err(Refusal::PositionValue { would_reach, limit });
        }
    }
    if let Some(limit) = limits.max_open_positions {
        let open = state.open_instruments(venue);
        if !open.contains(order.instrument.as_str()) && open.len() >= limit {
            return Err(Refusal::OpenPositions { limit });
        }
    }
    Ok(price)
}
