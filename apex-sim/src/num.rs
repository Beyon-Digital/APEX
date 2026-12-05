//! The few products and quotients of fixed-point values the simulator needs. `apex-model` does the
//! 256-bit arithmetic; these only name what the digits stand for.

use apex_model::{Notional, Px, Qty, Rounding};

/// Price times units.
pub(crate) fn notional(price: Px, units: Qty) -> Option<Notional> {
    price.checked_notional(units, Rounding::HalfEven)
}

fn product(a: i128, b: i128) -> Option<i128> {
    Px::from_raw(a)
        .checked_notional(Qty::from_raw(b), Rounding::HalfEven)
        .map(Notional::raw)
}

/// A fraction of an amount.
pub(crate) fn share(rate: Px, amount: Notional) -> Option<Notional> {
    product(rate.raw(), amount.raw()).map(Notional::from_raw)
}

/// A fraction of a quantity.
pub(crate) fn fraction(rate: Px, quantity: Qty) -> Option<Qty> {
    product(rate.raw(), quantity.raw()).map(Qty::from_raw)
}

/// An amount each, times how many.
pub(crate) fn times(each: Notional, count: Qty) -> Option<Notional> {
    product(each.raw(), count.raw()).map(Notional::from_raw)
}

/// The units that `contracts` of an instrument stand for.
pub(crate) fn units(contracts: Qty, multiplier: Qty) -> Option<Qty> {
    let raw = product(contracts.raw(), multiplier.raw())?;
    // Only an exact product: anything rounded would not convert back.
    let exact = Qty::from_raw(raw);
    (self::contracts(exact, multiplier) == Some(contracts)).then_some(exact)
}

/// The contracts that `units` come to, if a whole number of 10^-12.
pub(crate) fn contracts(units: Qty, multiplier: Qty) -> Option<Qty> {
    let raw = Notional::from_raw(units.raw())
        .checked_div_qty(multiplier, Rounding::TowardZero)?
        .raw();
    (product(raw, multiplier.raw()) == Some(units.raw())).then(|| Qty::from_raw(raw))
}

/// For statistics only: never for money that is kept.
pub(crate) fn to_f64(amount: Notional) -> f64 {
    amount.raw() as f64 / apex_model::SCALE as f64
}
