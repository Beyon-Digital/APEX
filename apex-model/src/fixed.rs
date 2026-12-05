//! Fixed-point numbers: an `i128` counting units of 10^-12. Twelve places cover 8-decimal crypto
//! quantities with room to spare, and the range is about ±1.7e26. Every operation is checked;
//! nothing rounds unless the caller names how.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;

/// Decimal places every value carries.
pub const DECIMALS: u32 = 12;
/// Units per whole.
pub const SCALE: i128 = 1_000_000_000_000;

/// What to do with the digits below the smallest unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rounding {
    TowardZero,
    AwayFromZero,
    /// To the nearest unit; a tie goes to the even one.
    HalfEven,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ParseFixedError {
    #[error("empty number")]
    Empty,
    #[error("not a plain decimal number (digits, an optional leading '-', an optional '.')")]
    InvalidFormat,
    #[error("more than 12 decimal places cannot be held exactly")]
    TooPrecise,
    #[error("number is out of range")]
    Overflow,
}

fn parse_raw(text: &str) -> Result<i128, ParseFixedError> {
    use ParseFixedError::*;
    if text.is_empty() {
        return Err(Empty);
    }
    let (negative, unsigned) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let (whole, fraction) = match unsigned.split_once('.') {
        Some((_, "")) => return Err(InvalidFormat),
        Some(parts) => parts,
        None => (unsigned, ""),
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || !digits(whole) || !digits(fraction) {
        return Err(InvalidFormat);
    }
    let fraction = fraction.trim_end_matches('0');
    if fraction.len() > DECIMALS as usize {
        return Err(TooPrecise);
    }
    let push = |total: u128, digit: u8| {
        total
            .checked_mul(10)
            .and_then(|t| t.checked_add(u128::from(digit - b'0')))
            .ok_or(Overflow)
    };
    let mut magnitude = whole.bytes().try_fold(0u128, push)?;
    for position in 0..DECIMALS as usize {
        magnitude = push(
            magnitude,
            fraction.as_bytes().get(position).copied().unwrap_or(b'0'),
        )?;
    }
    signed(magnitude, negative).ok_or(Overflow)
}

fn signed(magnitude: u128, negative: bool) -> Option<i128> {
    if negative {
        (magnitude <= i128::MIN.unsigned_abs()).then(|| (magnitude as i128).wrapping_neg())
    } else {
        i128::try_from(magnitude).ok()
    }
}

fn write_raw(raw: i128, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    let scale = SCALE.unsigned_abs();
    let magnitude = raw.unsigned_abs();
    let mut text = (magnitude / scale).to_string();
    let fraction = magnitude % scale;
    if fraction != 0 {
        let padded = format!("{fraction:012}");
        text.push('.');
        text.push_str(padded.trim_end_matches('0'));
    }
    // `pad_integral` honours width and ignores precision, so `{:.2}` can never cut digits off.
    f.pad_integral(raw >= 0, "", &text)
}

/// The full 256-bit product, as (high, low).
fn widening_mul(a: u128, b: u128) -> (u128, u128) {
    const LOW: u128 = u64::MAX as u128;
    let (a1, a0) = (a >> 64, a & LOW);
    let (b1, b0) = (b >> 64, b & LOW);
    let (p00, p01, p10, p11) = (a0 * b0, a0 * b1, a1 * b0, a1 * b1);
    let middle = (p00 >> 64) + (p01 & LOW) + (p10 & LOW);
    let low = (middle << 64) | (p00 & LOW);
    let high = p11 + (p01 >> 64) + (p10 >> 64) + (middle >> 64);
    (high, low)
}

/// `a * b / divisor` with a 256-bit intermediate. `None` on division by zero or if the result
/// does not fit.
fn mul_div(a: i128, b: i128, divisor: i128, rounding: Rounding) -> Option<i128> {
    if divisor == 0 {
        return None;
    }
    let negative = (a < 0) ^ (b < 0) ^ (divisor < 0);
    let (high, low) = widening_mul(a.unsigned_abs(), b.unsigned_abs());
    let divisor = divisor.unsigned_abs();
    if high >= divisor {
        return None; // the quotient needs more than 128 bits
    }
    // Long division, one bit at a time. The divisor is at most 2^127 and the remainder stays
    // below it, so the shift never overflows.
    let (mut remainder, mut quotient) = (high, 0u128);
    for bit in (0..128).rev() {
        remainder = (remainder << 1) | ((low >> bit) & 1);
        quotient <<= 1;
        if remainder >= divisor {
            remainder -= divisor;
            quotient |= 1;
        }
    }
    let round_up = match rounding {
        Rounding::TowardZero => false,
        Rounding::AwayFromZero => remainder != 0,
        Rounding::HalfEven => {
            let rest = divisor - remainder;
            remainder > rest || (remainder == rest && quotient & 1 == 1)
        }
    };
    if round_up {
        quotient = quotient.checked_add(1)?;
    }
    signed(quotient, negative)
}

macro_rules! fixed {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(i128);

        impl $name {
            pub const ZERO: Self = Self(0);

            /// From units of 10^-12.
            pub const fn from_raw(raw: i128) -> Self {
                Self(raw)
            }

            /// In units of 10^-12.
            pub const fn raw(self) -> i128 {
                self.0
            }

            pub const fn from_int(whole: i64) -> Self {
                // |i64| * 10^12 is far inside i128.
                Self(whole as i128 * SCALE)
            }

            pub fn checked_add(self, other: Self) -> Option<Self> {
                self.0.checked_add(other.0).map(Self)
            }

            pub fn checked_sub(self, other: Self) -> Option<Self> {
                self.0.checked_sub(other.0).map(Self)
            }

            pub fn checked_neg(self) -> Option<Self> {
                self.0.checked_neg().map(Self)
            }

            pub fn checked_abs(self) -> Option<Self> {
                self.0.checked_abs().map(Self)
            }

            pub fn checked_mul_int(self, factor: i64) -> Option<Self> {
                self.0.checked_mul(i128::from(factor)).map(Self)
            }

            pub fn is_zero(self) -> bool {
                self.0 == 0
            }

            pub fn is_positive(self) -> bool {
                self.0 > 0
            }

            pub fn is_negative(self) -> bool {
                self.0 < 0
            }

            /// Whether this is a whole number of `step`s (a tick or a lot). A zero step has none.
            pub fn is_multiple_of(self, step: Self) -> bool {
                step.0 != 0 && self.0.checked_rem(step.0).is_none_or(|rest| rest == 0)
            }
        }

        impl FromStr for $name {
            type Err = ParseFixedError;

            fn from_str(text: &str) -> Result<Self, ParseFixedError> {
                parse_raw(text).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write_raw(self.0, f)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({self})", stringify!($name))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            // Strings only: a JSON number would already have been through an f64.
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                String::deserialize(deserializer)?
                    .parse()
                    .map_err(serde::de::Error::custom)
            }
        }
    };
}

fixed!(
    /// A price. May be negative (spreads, some futures).
    Px
);
fixed!(
    /// A quantity of an instrument; signed, so a position can be short.
    Qty
);
fixed!(
    /// An amount of money: price times quantity, in the instrument's currency.
    Notional
);

impl Px {
    pub fn checked_notional(self, quantity: Qty, rounding: Rounding) -> Option<Notional> {
        mul_div(self.0, quantity.0, SCALE, rounding).map(Notional)
    }
}

impl Notional {
    /// The price per unit that gives this amount over `quantity`.
    pub fn checked_div_qty(self, quantity: Qty, rounding: Rounding) -> Option<Px> {
        mul_div(self.0, SCALE, quantity.0, rounding).map(Px)
    }

    /// The share of this amount that `part` of `whole` units carry, with one rounding.
    pub fn checked_pro_rata(self, part: Qty, whole: Qty, rounding: Rounding) -> Option<Notional> {
        mul_div(self.0, part.0, whole.0, rounding).map(Notional)
    }
}
