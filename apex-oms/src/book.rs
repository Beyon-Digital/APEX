//! The position and cash book, built from fills alone.

use crate::event::Trade;
use crate::Side;
use apex_model::{Notional, Px, Qty, Rounding, TradeId};
use chrono::NaiveDate;
use std::collections::{BTreeMap, BTreeSet};

/// An open position and what it cost.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Position {
    /// Signed: negative when short.
    pub quantity: Qty,
    /// Signed cost of the open quantity; the average price is `cost / quantity`.
    pub cost: Notional,
}

impl Position {
    /// The position after a trade of `change` units (negative to sell) at `price`, with the P&L
    /// it realizes. Average cost: a reduction releases cost in proportion, and what crosses zero
    /// opens at the trade price. `None` if a figure is out of range.
    pub(crate) fn traded(self, change: Qty, price: Px) -> Option<(Position, Notional)> {
        let value = price.checked_notional(change, Rounding::HalfEven)?;
        let quantity = self.quantity.checked_add(change)?;
        if self.quantity.is_zero() || self.quantity.is_positive() == change.is_positive() {
            let cost = self.cost.checked_add(value)?;
            return Some((Position { quantity, cost }, Notional::ZERO));
        }
        let held = self.quantity.checked_abs()?;
        let closing = change.checked_abs()?.min(held);
        let closing_change = if change.is_positive() {
            closing
        } else {
            closing.checked_neg()?
        };
        let released = self
            .cost
            .checked_pro_rata(closing, held, Rounding::HalfEven)?;
        let closed_value = price.checked_notional(closing_change, Rounding::HalfEven)?;
        let realized = closed_value.checked_neg()?.checked_sub(released)?;
        let cost = self
            .cost
            .checked_sub(released)?
            .checked_add(value.checked_sub(closed_value)?)?;
        Some((Position { quantity, cost }, realized))
    }
}

/// One venue trade as it stands in the book.
#[derive(Debug, Clone)]
pub(crate) struct Entry {
    pub trade: Trade,
    /// Whether the question of which order it belongs to is closed. An open one waits for a
    /// repeat or an acknowledgement that names its order.
    pub settled: bool,
}

/// The book of one account.
#[derive(Debug, Default)]
pub(crate) struct Account {
    pub positions: BTreeMap<String, Position>,
    /// Net money moved by fills, fees and recorded adjustments.
    pub cash: Notional,
    /// Realized P&L net of fees, per trading day.
    pub realized: BTreeMap<NaiveDate, Notional>,
    pub trades: BTreeMap<TradeId, Entry>,
    /// The trades still waiting for their order.
    pub unsettled: BTreeSet<TradeId>,
}

/// What a trade will do to the book, worked out before anything is changed.
#[derive(Debug)]
pub(crate) struct Booking {
    position: Position,
    cash: Notional,
    realized: Notional,
}

impl Account {
    pub fn position(&self, instrument: &str) -> Position {
        self.positions.get(instrument).copied().unwrap_or_default()
    }

    pub fn realized_on(&self, day: NaiveDate) -> Notional {
        self.realized.get(&day).copied().unwrap_or_default()
    }

    pub fn plan(&self, trade: &Trade) -> Option<Booking> {
        let change = trade.side.signed(trade.quantity)?;
        let (position, gained) = self
            .position(&trade.instrument)
            .traded(change, trade.price)?;
        let value = trade
            .price
            .checked_notional(trade.quantity, Rounding::HalfEven)?;
        let cash = match trade.side {
            Side::Buy => self.cash.checked_sub(value)?,
            Side::Sell => self.cash.checked_add(value)?,
        };
        Some(Booking {
            position,
            cash: cash.checked_sub(trade.fee)?,
            realized: self
                .realized_on(trade.day)
                .checked_add(gained)?
                .checked_sub(trade.fee)?,
        })
    }

    pub fn enter(&mut self, trade: Trade, booking: Booking, settled: bool) {
        self.positions
            .insert(trade.instrument.clone(), booking.position);
        self.cash = booking.cash;
        self.realized.insert(trade.day, booking.realized);
        if !settled {
            self.unsettled.insert(trade.trade_id.clone());
        }
        self.trades
            .insert(trade.trade_id.clone(), Entry { trade, settled });
    }

    /// The trade now belongs to `order`.
    pub fn settle(&mut self, id: &TradeId, order: &apex_model::ClientOrderId) {
        if let Some(entry) = self.trades.get_mut(id) {
            entry.settled = true;
            entry.trade.client_order_id = Some(order.clone());
        }
        self.unsettled.remove(id);
    }
}
