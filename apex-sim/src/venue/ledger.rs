//! The venue's own view of the account: equity, margin, funding and forced liquidation.

use super::{Exchange, Order, Report, Status};
use crate::fees::OrderFills;
use crate::num;
use crate::{Liquidity, MarginCharge, SimError};
use apex_model::{Notional, Px, Qty, VenueOrderId};
use apex_oms::{BrokerSnapshot, FillReport, OrderKind, Side, SnapshotOrder, SnapshotPosition};

#[derive(Clone, Copy)]
enum Charge {
    Initial,
    Maintenance,
}

/// A price the order itself names, for an instrument that has not had one yet.
fn named_price(order: &Order) -> Option<Px> {
    match order.sent.kind {
        OrderKind::Market => None,
        OrderKind::Limit { price } | OrderKind::StopLimit { price, .. } => Some(price),
        OrderKind::Stop { trigger } => Some(trigger),
    }
}

impl Exchange {
    /// Cash and every position at its mark.
    pub fn equity(&self) -> Result<Notional, SimError> {
        let mut equity = self.cash;
        for (i, held) in self.positions.iter().enumerate() {
            if held.is_zero() {
                continue;
            }
            let value = || {
                let units = num::units(*held, self.specs[i].multiplier)?;
                num::notional(self.markets[i].mark?, units)
            };
            equity = value()
                .and_then(|value| equity.checked_add(value))
                .ok_or(SimError::Arithmetic)?;
        }
        Ok(equity)
    }

    /// The margin a position of `contracts` ties up at `price`.
    fn charge(
        &self,
        instrument: usize,
        contracts: Qty,
        price: Px,
        which: Charge,
    ) -> Option<Notional> {
        if contracts.is_zero() {
            return Some(Notional::ZERO);
        }
        let spec = &self.specs[instrument];
        let side = if contracts.is_positive() {
            spec.margin.long
        } else {
            spec.margin.short
        };
        let size = contracts.checked_abs()?;
        match side {
            MarginCharge::Notional {
                initial,
                maintenance,
            } => {
                let rate = match which {
                    Charge::Initial => initial,
                    Charge::Maintenance => maintenance,
                };
                num::share(
                    rate,
                    num::notional(price, num::units(size, spec.multiplier)?)?,
                )
            }
            MarginCharge::PerContract {
                initial,
                maintenance,
            } => num::times(
                match which {
                    Charge::Initial => initial,
                    Charge::Maintenance => maintenance,
                },
                size,
            ),
        }
    }

    /// Initial margin for the account if every working order, and `new`, filled at its worst.
    fn initial_margin(&self, new: &Order) -> Option<Notional> {
        let mut total = Notional::ZERO;
        for instrument in 0..self.specs.len() {
            let held = self.positions[instrument];
            let (mut buys, mut sells) = (Qty::ZERO, Qty::ZERO);
            let mut price = self.markets[instrument].mark;
            let working = self.open.iter().map(|i| &self.orders[*i]);
            let extra = (new.instrument == instrument).then_some(new);
            for order in working.chain(extra).filter(|o| o.instrument == instrument) {
                let side = match order.side() {
                    Side::Buy => &mut buys,
                    Side::Sell => &mut sells,
                };
                *side = side.checked_add(order.remaining)?;
                price = price.or_else(|| named_price(order));
            }
            if held.is_zero() && buys.is_zero() && sells.is_zero() {
                continue;
            }
            let price = price?;
            let mut worst = Notional::ZERO;
            for position in [held, held.checked_add(buys)?, held.checked_sub(sells)?] {
                worst = worst.max(self.charge(instrument, position, price, Charge::Initial)?);
            }
            total = total.checked_add(worst)?;
        }
        Some(total)
    }

    /// Whether the venue will have an order that has just arrived, and if not why.
    pub(super) fn admit(&self, index: usize) -> Result<Result<(), String>, SimError> {
        let order = &self.orders[index];
        let spec = &self.specs[order.instrument];
        if spec.key.expiry().is_some_and(|expiry| self.day > expiry) {
            return Ok(Err("the contract has expired".into()));
        }
        let held = self.positions[order.instrument];
        let same_side = self
            .open
            .iter()
            .map(|i| &self.orders[*i])
            .filter(|o| o.instrument == order.instrument && o.side() == order.side())
            .try_fold(order.remaining, |sum, o| sum.checked_add(o.remaining))
            .ok_or(SimError::Arithmetic)?;
        let worst = match order.side() {
            Side::Buy => held.checked_add(same_side),
            Side::Sell => held.checked_sub(same_side),
        }
        .ok_or(SimError::Arithmetic)?;
        if !spec.shortable && order.side() == Side::Sell && worst.is_negative() {
            return Ok(Err(format!(
                "{} cannot be sold short: {held} held",
                spec.name()
            )));
        }
        // Getting smaller is never refused.
        let reducing = match order.side() {
            Side::Sell => held.is_positive() && !worst.is_negative(),
            Side::Buy => held.is_negative() && !worst.is_positive(),
        };
        if reducing {
            return Ok(Ok(()));
        }
        let Some(needed) = self.initial_margin(order) else {
            return Ok(Err("there is no price yet to margin the order at".into()));
        };
        let equity = self.equity()?;
        if needed > equity {
            return Ok(Err(format!(
                "insufficient margin: {needed} needed, equity {equity}"
            )));
        }
        Ok(Ok(()))
    }

    /// Close everything that can be called, if equity no longer covers maintenance. Says whether
    /// it did.
    pub fn check_margin(&mut self) -> Result<bool, SimError> {
        let mut called = Vec::new();
        let mut needed = Notional::ZERO;
        for (instrument, held) in self.positions.iter().enumerate() {
            let Some(mark) = self.markets[instrument].mark else {
                continue;
            };
            let charge = self
                .charge(instrument, *held, mark, Charge::Maintenance)
                .ok_or(SimError::Arithmetic)?;
            if charge.is_positive() {
                needed = needed.checked_add(charge).ok_or(SimError::Arithmetic)?;
                called.push((instrument, *held, mark));
            }
        }
        if called.is_empty() || self.equity()? >= needed {
            return Ok(false);
        }
        for index in self.open.iter().copied().collect::<Vec<_>>() {
            self.cancel(index);
        }
        for (instrument, held, mark) in called {
            let side = if held.is_positive() {
                Side::Sell
            } else {
                Side::Buy
            };
            let price = self.slipped(instrument, side, mark)?;
            let size = held.checked_abs().ok_or(SimError::Arithmetic)?;
            let mut done = OrderFills::default();
            let report = self.book(instrument, side, size, price, Liquidity::Taker, &mut done)?;
            let report = FillReport {
                venue_order_id: VenueOrderId::new(format!("L{}", self.trades)).ok(),
                ..report
            };
            self.publish(instrument, None, size, report, Liquidity::Taker);
        }
        self.liquidations += 1;
        Ok(true)
    }

    /// Longs pay a positive rate to shorts, on the value at the mark.
    pub fn funding(&mut self, instrument: usize, rate: Px) -> Result<(), SimError> {
        let held = self.positions[instrument];
        if held.is_zero() {
            return Ok(());
        }
        let paid = || {
            let units = num::units(held, self.specs[instrument].multiplier)?;
            let value = num::notional(self.markets[instrument].mark?, units)?;
            let amount = num::share(rate, value)?.checked_neg()?;
            Some((
                amount,
                self.cash.checked_add(amount)?,
                self.funding_paid.checked_add(amount)?,
            ))
        };
        let (amount, cash, total) = paid().ok_or(SimError::Arithmetic)?;
        self.cash = cash;
        self.funding_paid = total;
        self.reports.push(Report::Funding { instrument, amount });
        Ok(())
    }

    /// What a broker would say the account holds.
    pub fn snapshot(&self) -> Result<BrokerSnapshot, SimError> {
        let mut positions = Vec::new();
        for (instrument, held) in self.positions.iter().enumerate() {
            let spec = &self.specs[instrument];
            positions.push(SnapshotPosition {
                instrument: spec.name(),
                quantity: num::units(*held, spec.multiplier).ok_or(SimError::Arithmetic)?,
            });
        }
        let open_orders = self
            .orders
            .iter()
            .enumerate()
            .filter(|(_, o)| matches!(o.status, Status::InFlight | Status::Working))
            .filter_map(|(index, o)| {
                Some(SnapshotOrder {
                    venue_order_id: o.venue_order_id(index)?,
                    client_order_id: Some(o.sent.client_order_id.clone()),
                })
            })
            .collect();
        Ok(BrokerSnapshot {
            positions,
            cash: Some(self.cash),
            open_orders: Some(open_orders),
        })
    }
}
