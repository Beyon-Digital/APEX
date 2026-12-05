//! The tick model. Every open order has already arrived, so each event it meets is one that
//! happened afterwards.

use super::{acceptable, middle, reached, Exchange};
use crate::{FillModel, Liquidity, Quote, SimError, TickFill};
use apex_model::{Px, Qty};
use apex_oms::Side;

impl Exchange {
    fn tick_model(&self, instrument: usize) -> TickFill {
        match self.specs[instrument].fill {
            FillModel::Tick(model) => model,
            _ => TickFill::default(),
        }
    }

    pub fn quote(&mut self, instrument: usize, quote: &Quote) -> Result<(), SimError> {
        let market = &mut self.markets[instrument];
        market.quoted = true;
        if !market.traded {
            let either = quote.bid.or(quote.ask).map(|level| level.price);
            market.mark = middle(quote.bid, quote.ask).or(market.mark).or(either);
        }
        let traded = market.traded;
        let mut offered = quote.ask.map_or(Qty::ZERO, |level| level.qty);
        let mut wanted = quote.bid.map_or(Qty::ZERO, |level| level.qty);
        for index in self.open_in(instrument) {
            let side = self.orders[index].side();
            let (level, left) = match side {
                Side::Buy => (quote.ask, &mut offered),
                Side::Sell => (quote.bid, &mut wanted),
            };
            let Some(level) = level else {
                continue;
            };
            if let Some(trigger) = self.orders[index].trigger() {
                // Where there are trades, they set stops off.
                if !traded && reached(side, trigger, level.price) {
                    self.orders[index].triggered = true;
                }
                continue;
            }
            let arriving = std::mem::replace(&mut self.orders[index].fresh, false);
            match self.orders[index].limit() {
                None => {
                    let price = self.slipped(instrument, side, level.price)?;
                    self.fill_from(index, left, price, Liquidity::Taker)?;
                }
                Some(limit) if acceptable(side, limit, level.price) => {
                    let (price, liquidity) = if arriving {
                        (level.price, Liquidity::Taker)
                    } else {
                        (limit, Liquidity::Maker)
                    };
                    self.fill_from(index, left, price, liquidity)?;
                }
                Some(_) => {}
            }
        }
        Ok(())
    }

    pub fn print(&mut self, instrument: usize, price: Px, size: Qty) -> Result<(), SimError> {
        let model = self.tick_model(instrument);
        let market = &mut self.markets[instrument];
        market.traded = true;
        market.mark = Some(price);
        let quoted = market.quoted;
        let mut left = size;
        for index in self.open_in(instrument) {
            let side = self.orders[index].side();
            if let Some(trigger) = self.orders[index].trigger() {
                // It executes from the next event.
                if reached(side, trigger, price) {
                    self.orders[index].triggered = true;
                }
                continue;
            }
            match self.orders[index].limit() {
                None if !quoted => {
                    let price = self.slipped(instrument, side, price)?;
                    self.fill_from(index, &mut left, price, Liquidity::Taker)?;
                }
                None => {}
                Some(limit) => {
                    let through = acceptable(side, limit, price) && price != limit;
                    if through || (model.fill_on_touch && price == limit) {
                        self.fill_from(index, &mut left, limit, Liquidity::Maker)?;
                    }
                }
            }
        }
        Ok(())
    }
}
