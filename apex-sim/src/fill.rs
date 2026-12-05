//! How orders are filled: the models and their settings. The matching itself is the venue's.

use apex_model::{Px, Rounding};
use apex_oms::Side;
use serde::Serialize;

/// How much worse than the reference price a market or stop order fills.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Slippage {
    #[default]
    None,
    /// A fraction of the price, then rounded onto the tick, against the order.
    Rate(Px),
    /// Whole ticks. Needs a tick size.
    Ticks(u32),
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct NextBar {
    pub slippage: Slippage,
    /// A resting limit fills when the price only reaches it.
    pub fill_on_touch: bool,
    /// Most of a bar's volume the orders may take, as a fraction.
    pub max_volume_share: Option<Px>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct TickFill {
    pub slippage: Slippage,
    /// A resting limit fills on a trade at its price, not only through it.
    pub fill_on_touch: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FillModel {
    /// Bars: nothing fills before the next bar to open after the order arrives.
    NextBar(NextBar),
    /// Trades and top-of-book quotes.
    Tick(TickFill),
    /// Depth: market orders walk the book, resting ones wait their turn.
    QueuePosition,
}

impl FillModel {
    pub(crate) fn slippage(self) -> Slippage {
        match self {
            FillModel::NextBar(model) => model.slippage,
            FillModel::Tick(model) => model.slippage,
            FillModel::QueuePosition => Slippage::None,
        }
    }
}

impl Slippage {
    /// The price an order of `side` gets when the market is at `price`. `None` if out of range.
    pub(crate) fn apply(self, side: Side, price: Px, tick: Option<Px>) -> Option<Px> {
        let moved = match self {
            Slippage::None => return Some(price),
            Slippage::Rate(rate) => {
                let part = price
                    .checked_notional(apex_model::Qty::from_raw(rate.raw()), Rounding::HalfEven)?;
                Px::from_raw(part.raw())
            }
            Slippage::Ticks(count) => tick?.checked_mul_int(count.into())?,
        };
        let worse = match side {
            Side::Buy => price.checked_add(moved)?,
            Side::Sell => price.checked_sub(moved)?,
        };
        let Some(tick) = tick.filter(|tick| tick.is_positive()) else {
            return Some(worse);
        };
        let below = worse.raw().div_euclid(tick.raw()) * tick.raw();
        Some(Px::from_raw(match side {
            Side::Buy if below != worse.raw() => below.checked_add(tick.raw())?,
            _ => below,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(text: &str) -> Px {
        text.parse().unwrap()
    }

    #[test]
    fn slippage_only_ever_hurts() {
        let rate = Slippage::Rate(px("0.0001"));
        let tick = Some(px("0.5"));
        assert_eq!(rate.apply(Side::Buy, px("100"), tick), Some(px("100.5")));
        assert_eq!(rate.apply(Side::Sell, px("100"), tick), Some(px("99.5")));
        assert_eq!(rate.apply(Side::Buy, px("100"), None), Some(px("100.01")));
        let two = Slippage::Ticks(2);
        assert_eq!(two.apply(Side::Sell, px("100"), tick), Some(px("99")));
        assert_eq!(
            Slippage::None.apply(Side::Buy, px("100.2"), tick),
            Some(px("100.2"))
        );
    }
}
