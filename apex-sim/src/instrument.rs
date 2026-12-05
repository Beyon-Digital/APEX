//! What the simulator has to know about an instrument to trade it.

use crate::{FillModel, NextBar};
use apex_model::{Notional, Px, Qty};
use apex_refdata::InstrumentKey;
use serde::Serialize;

/// What holding one side of a position ties up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MarginCharge {
    /// Fractions of the position's value.
    Notional { initial: Px, maintenance: Px },
    /// An amount for each contract.
    PerContract {
        initial: Notional,
        maintenance: Notional,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Margin {
    pub long: MarginCharge,
    pub short: MarginCharge,
}

impl Margin {
    /// A long is paid for in full and cannot be called. A short, where allowed, sets aside its
    /// value and is called below half of it.
    pub fn paid_in_full() -> Self {
        let whole = Px::from_int(1);
        Self {
            long: MarginCharge::Notional {
                initial: whole,
                maintenance: Px::ZERO,
            },
            short: MarginCharge::Notional {
                initial: whole,
                maintenance: Px::from_raw(apex_model::SCALE / 2),
            },
        }
    }

    /// The same charge long and short.
    pub fn both(charge: MarginCharge) -> Self {
        Self {
            long: charge,
            short: charge,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct InstrumentSpec {
    pub key: InstrumentKey,
    /// Must be the run's currency.
    pub currency: String,
    /// Units of the underlying one contract stands for.
    pub multiplier: Qty,
    /// Smallest price step, where orders must respect one.
    pub tick_size: Option<Px>,
    /// Smallest order step in contracts, where there is one.
    pub lot_size: Option<Qty>,
    pub margin: Margin,
    pub shortable: bool,
    /// The id of a schedule in the run's fee book.
    pub fees: String,
    pub fill: FillModel,
}

impl InstrumentSpec {
    /// Paid for in full, one unit a contract, not shortable, filled on the next bar.
    pub fn equity(key: InstrumentKey, currency: &str, fees: &str) -> Self {
        Self {
            key,
            currency: currency.into(),
            multiplier: Qty::from_int(1),
            tick_size: None,
            lot_size: None,
            margin: Margin::paid_in_full(),
            shortable: false,
            fees: fees.into(),
            fill: FillModel::NextBar(NextBar::default()),
        }
    }

    /// Margined on its value, long or short.
    pub fn future(
        key: InstrumentKey,
        currency: &str,
        fees: &str,
        multiplier: Qty,
        initial: Px,
        maintenance: Px,
    ) -> Self {
        Self {
            multiplier,
            margin: Margin::both(MarginCharge::Notional {
                initial,
                maintenance,
            }),
            shortable: true,
            ..Self::equity(key, currency, fees)
        }
    }

    /// A future without expiry; funding arrives as data.
    pub fn perpetual(
        key: InstrumentKey,
        currency: &str,
        fees: &str,
        multiplier: Qty,
        initial: Px,
        maintenance: Px,
    ) -> Self {
        Self::future(key, currency, fees, multiplier, initial, maintenance)
    }

    /// The name the order manager keeps it under.
    pub fn name(&self) -> String {
        self.key.to_string()
    }
}
