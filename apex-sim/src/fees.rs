//! Fee schedules as data: versioned, dated, sourced, and never presented as authoritative unless
//! somebody has marked them verified.

use crate::num;
use apex_model::{Notional, Px, Qty};
use apex_oms::Side;
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Whether a fill added liquidity or took it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Liquidity {
    Maker,
    Taker,
}

/// What a charge is a charge on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Basis {
    /// A fraction of price times units. A negative one is a rebate.
    Turnover {
        rate: Px,
    },
    PerUnit {
        amount: Notional,
    },
    PerContract {
        amount: Notional,
    },
    /// Once for an order that has any fill the charge applies to.
    PerOrder {
        amount: Notional,
    },
    /// A fraction of other charges, as a goods and services tax is.
    OnCharges {
        rate: Px,
        of: Vec<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeeCharge {
    pub name: String,
    /// `None`: both sides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    /// `None`: makers and takers alike.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub liquidity: Option<Liquidity>,
    pub basis: Basis,
    /// Most this charge comes to for one order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cap: Option<Notional>,
}

/// One version of one set of charges.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FeeSchedule {
    pub id: String,
    pub version: u32,
    pub effective_from: NaiveDate,
    /// Where the figures came from.
    pub source: String,
    /// Whether a person has checked the figures against that source.
    pub verified: bool,
    pub currency: String,
    pub charges: Vec<FeeCharge>,
}

/// The fills of one order so far, which is what charges are worked out on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OrderFills {
    maker: Totals,
    taker: Totals,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Totals {
    turnover: Notional,
    units: Qty,
    contracts: Qty,
    any: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FeeError {
    #[error("the fee data could not be read: {0}")]
    Unreadable(String),
    #[error("fee schedule '{id}': {reason}")]
    Invalid { id: String, reason: String },
    #[error("a fee is out of range")]
    OutOfRange,
}

impl OrderFills {
    pub fn add(
        &mut self,
        liquidity: Liquidity,
        price: Px,
        units: Qty,
        contracts: Qty,
    ) -> Result<(), FeeError> {
        let totals = match liquidity {
            Liquidity::Maker => &mut self.maker,
            Liquidity::Taker => &mut self.taker,
        };
        let added = || {
            Some(Totals {
                turnover: totals.turnover.checked_add(num::notional(price, units)?)?,
                units: totals.units.checked_add(units)?,
                contracts: totals.contracts.checked_add(contracts)?,
                any: true,
            })
        };
        *totals = added().ok_or(FeeError::OutOfRange)?;
        Ok(())
    }

    /// The totals a charge applies to.
    fn of(&self, liquidity: Option<Liquidity>) -> Option<Totals> {
        Some(match liquidity {
            Some(Liquidity::Maker) => self.maker,
            Some(Liquidity::Taker) => self.taker,
            None => Totals {
                turnover: self.maker.turnover.checked_add(self.taker.turnover)?,
                units: self.maker.units.checked_add(self.taker.units)?,
                contracts: self.maker.contracts.checked_add(self.taker.contracts)?,
                any: self.maker.any || self.taker.any,
            },
        })
    }
}

impl FeeSchedule {
    /// No charges at all.
    pub fn free(id: &str, currency: &str, effective_from: NaiveDate) -> Self {
        Self {
            id: id.into(),
            version: 1,
            effective_from,
            source: "no charges, by choice of whoever set up the run".into(),
            verified: false,
            currency: currency.into(),
            charges: Vec::new(),
        }
    }

    /// A fraction of turnover that differs between makers and takers.
    pub fn maker_taker(
        id: &str,
        currency: &str,
        maker: Px,
        taker: Px,
        effective_from: NaiveDate,
        source: &str,
    ) -> Self {
        let charge = |name: &str, liquidity, rate| FeeCharge {
            name: name.into(),
            side: None,
            liquidity: Some(liquidity),
            basis: Basis::Turnover { rate },
            cap: None,
        };
        Self {
            id: id.into(),
            version: 1,
            effective_from,
            source: source.into(),
            verified: false,
            currency: currency.into(),
            charges: vec![
                charge("maker", Liquidity::Maker, maker),
                charge("taker", Liquidity::Taker, taker),
            ],
        }
    }

    /// Each charge on an order of `side` with these fills, in the order listed.
    pub fn charges(
        &self,
        side: Side,
        fills: &OrderFills,
    ) -> Result<Vec<(String, Notional)>, FeeError> {
        let mut out: Vec<(String, Notional)> = Vec::with_capacity(self.charges.len());
        for charge in &self.charges {
            let amount = if charge.side.is_some_and(|only| only != side) {
                Some(Notional::ZERO)
            } else {
                amount(charge, fills, &out)
            };
            let amount = amount.ok_or(FeeError::OutOfRange)?;
            out.push((charge.name.clone(), amount));
        }
        Ok(out)
    }

    pub fn total(&self, side: Side, fills: &OrderFills) -> Result<Notional, FeeError> {
        self.charges(side, fills)?
            .into_iter()
            .try_fold(Notional::ZERO, |sum, (_, amount)| sum.checked_add(amount))
            .ok_or(FeeError::OutOfRange)
    }

    fn validate(&self) -> Result<(), FeeError> {
        let refuse = |reason: String| {
            Err(FeeError::Invalid {
                id: self.id.clone(),
                reason,
            })
        };
        if self.id.is_empty() {
            return refuse("it has no id".into());
        }
        if self.source.trim().is_empty() {
            return refuse("it does not say where its figures came from".into());
        }
        if self.currency.is_empty() {
            return refuse("it has no currency".into());
        }
        let mut named = BTreeSet::new();
        for charge in &self.charges {
            if let Basis::OnCharges { of, .. } = &charge.basis {
                if let Some(missing) = of.iter().find(|name| !named.contains(name.as_str())) {
                    return refuse(format!(
                        "'{}' is charged on '{missing}', which is not listed before it",
                        charge.name
                    ));
                }
            }
            named.insert(charge.name.as_str());
        }
        Ok(())
    }
}

/// One charge, given those before it.
fn amount(
    charge: &FeeCharge,
    fills: &OrderFills,
    before: &[(String, Notional)],
) -> Option<Notional> {
    let totals = fills.of(charge.liquidity)?;
    let amount = match &charge.basis {
        Basis::Turnover { rate } => num::share(*rate, totals.turnover)?,
        Basis::PerUnit { amount } => num::times(*amount, totals.units)?,
        Basis::PerContract { amount } => num::times(*amount, totals.contracts)?,
        Basis::PerOrder { amount } if totals.any => *amount,
        Basis::PerOrder { .. } => Notional::ZERO,
        Basis::OnCharges { rate, of } => {
            let base = before
                .iter()
                .filter(|(name, _)| of.contains(name))
                .try_fold(Notional::ZERO, |sum, (_, amount)| sum.checked_add(*amount))?;
            num::share(*rate, base)?
        }
    };
    Some(charge.cap.map_or(amount, |cap| amount.min(cap)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    schedules: Vec<FeeSchedule>,
}

/// Every version of every schedule a run may use.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FeeBook {
    schedules: Vec<FeeSchedule>,
}

const INDIA: &str = include_str!("../fees/india.json");

impl FeeBook {
    pub fn new() -> Self {
        Self::default()
    }

    /// `{"schedules": [...]}`.
    pub fn from_json(text: &str) -> Result<Self, FeeError> {
        let file: File =
            serde_json::from_str(text).map_err(|e| FeeError::Unreadable(e.to_string()))?;
        let mut book = Self::new();
        for schedule in file.schedules {
            book.add(schedule)?;
        }
        Ok(book)
    }

    /// The Indian equity and F&O charges shipped with the crate. **Unverified**: see each
    /// schedule's `source`.
    pub fn india_unverified() -> Self {
        // Checked by the tests; an empty book would refuse every run that asked for one.
        Self::from_json(INDIA).unwrap_or_default()
    }

    pub fn add(&mut self, schedule: FeeSchedule) -> Result<(), FeeError> {
        schedule.validate()?;
        let taken = self
            .schedules
            .iter()
            .any(|s| s.id == schedule.id && s.version == schedule.version);
        if taken {
            return Err(FeeError::Invalid {
                id: schedule.id,
                reason: format!("version {} is already in the book", schedule.version),
            });
        }
        self.schedules.push(schedule);
        Ok(())
    }

    pub fn schedules(&self) -> impl Iterator<Item = &FeeSchedule> {
        self.schedules.iter()
    }

    /// The version of `id` in force on `day`: the latest to have taken effect.
    pub fn in_force(&self, id: &str, day: NaiveDate) -> Option<&FeeSchedule> {
        self.schedules
            .iter()
            .filter(|s| s.id == id && s.effective_from <= day)
            .max_by_key(|s| (s.effective_from, s.version))
    }
}
