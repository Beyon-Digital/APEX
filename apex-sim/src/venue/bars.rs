//! The next-bar model. A bar is held against the orders twice: its open when it opens, and its
//! range when it closes. Only orders that were at the venue when it opened take part, and one that
//! arrived in answer to the open takes part in the range alone.

use super::{acceptable, reached, whole, Exchange};
use crate::num;
use crate::{Bar, FillModel, Liquidity, NextBar, SimError};
use apex_model::Px;

impl Exchange {
    fn bar_model(&self, instrument: usize) -> NextBar {
        match self.specs[instrument].fill {
            FillModel::NextBar(model) => model,
            _ => NextBar::default(),
        }
    }

    pub fn bar_open(&mut self, instrument: usize, bar: &Bar) -> Result<(), SimError> {
        let model = self.bar_model(instrument);
        self.markets[instrument].mark = Some(bar.open);
        self.markets[instrument].forming = Some(bar.open_time);
        self.markets[instrument].budget = match model.max_volume_share {
            None => None,
            Some(share) => Some(num::fraction(share, bar.volume).ok_or(SimError::Arithmetic)?),
        };
        for index in self.open_in(instrument) {
            let order = &self.orders[index];
            if order.eligible_from > bar.open_time {
                continue;
            }
            let (side, mut arriving) = (order.side(), order.fresh);
            if let Some(trigger) = order.trigger() {
                if !reached(side, trigger, bar.open) {
                    continue;
                }
                self.orders[index].triggered = true;
                arriving = true;
            }
            match self.orders[index].limit() {
                None => self.take_bar(instrument, index, bar.open)?,
                Some(limit) if acceptable(side, limit, bar.open) => {
                    // Waiting for this open it added liquidity; just come, it takes it.
                    let liquidity = if arriving {
                        Liquidity::Taker
                    } else {
                        Liquidity::Maker
                    };
                    self.fill_bar(instrument, index, bar.open, liquidity)?;
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    pub fn bar_close(&mut self, instrument: usize, bar: &Bar) -> Result<(), SimError> {
        let model = self.bar_model(instrument);
        let working = self.open_in(instrument);
        let cancelling: Vec<usize> = working
            .iter()
            .copied()
            .filter(|index| self.orders[*index].cancel_waits)
            .collect();
        for index in working {
            let order = &self.orders[index];
            if order.eligible_from > bar.open_time {
                continue;
            }
            let (side, fresh) = (order.side(), order.fresh);
            // The extreme that goes against a stop, and the one that favours a limit.
            let (against, towards) = match side {
                apex_oms::Side::Buy => (bar.high, bar.low),
                apex_oms::Side::Sell => (bar.low, bar.high),
            };
            self.orders[index].fresh = false;
            if let Some(trigger) = self.orders[index].trigger() {
                if !reached(side, trigger, against) {
                    continue;
                }
                self.orders[index].triggered = true;
                match self.orders[index].limit() {
                    // For an order that came after an open already beyond the trigger, the worse
                    // of the two.
                    None => {
                        let price = if reached(side, trigger, bar.open) {
                            bar.open
                        } else {
                            trigger
                        };
                        self.take_bar(instrument, index, price)?;
                    }
                    // What happened after the trigger inside this bar is not known.
                    Some(_) => self.orders[index].eligible_from = bar.close_time,
                }
                continue;
            }
            // A market order, or a stop become one, waits for an open.
            let Some(limit) = self.orders[index].limit() else {
                continue;
            };
            let through = acceptable(side, limit, towards) && towards != limit;
            if through || (model.fill_on_touch && towards == limit) {
                let liquidity = if fresh && acceptable(side, limit, bar.open) {
                    Liquidity::Taker
                } else {
                    Liquidity::Maker
                };
                self.fill_bar(instrument, index, limit, liquidity)?;
            }
        }
        self.markets[instrument].mark = Some(bar.close);
        self.markets[instrument].forming = None;
        // The cancels that waited for the bar: they take what it left, if anything.
        for index in cancelling {
            if self.open.contains(&index) {
                self.cancel(index);
            } else {
                let id = self.orders[index].sent.client_order_id.clone();
                self.too_late(id);
            }
        }
        Ok(())
    }

    /// Take the market at `reference`, with slippage.
    fn take_bar(&mut self, instrument: usize, index: usize, reference: Px) -> Result<(), SimError> {
        let price = self.slipped(instrument, self.orders[index].side(), reference)?;
        self.fill_bar(instrument, index, price, Liquidity::Taker)
    }

    /// Fill as much of an order as the bar has left to give.
    fn fill_bar(
        &mut self,
        instrument: usize,
        index: usize,
        price: Px,
        liquidity: Liquidity,
    ) -> Result<(), SimError> {
        let mut size = self.orders[index].remaining;
        if let Some(budget) = self.markets[instrument].budget {
            size = size.min(budget);
            if let Some(lot) = self.specs[instrument].lot_size {
                size = whole(size, lot);
            }
        }
        if !size.is_positive() {
            return Ok(());
        }
        if let Some(budget) = &mut self.markets[instrument].budget {
            *budget = budget.checked_sub(size).ok_or(SimError::Arithmetic)?;
        }
        self.fill(index, size, price, liquidity)
    }
}
