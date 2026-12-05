//! A reference to a tradable (or quotable) instrument, with only what its source states.

use serde::{Deserialize, Serialize};

/// Broad kind of an instrument.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetClass {
    Equity,
    Etf,
    Fund,
    Index,
    Future,
    Option,
    Currency,
    Commodity,
    Crypto,
    Prediction,
}

/// What a source knows about one instrument. A field it does not state is absent: nothing is
/// defaulted, because a guessed tick or lot size would look like a fact.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct InstrumentRef {
    /// The APEX symbol to subscribe and order with.
    pub key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub venue: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_class: Option<AssetClass>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tick_size: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lot_size: Option<f64>,
    /// Decimal places needed to write the tick size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub price_precision: Option<u8>,
    /// Registry id of the adapter that supplied this.
    pub source: String,
}

impl InstrumentRef {
    pub fn new(key: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            name: None,
            venue: None,
            asset_class: None,
            tick_size: None,
            lot_size: None,
            price_precision: None,
            source: source.into(),
        }
    }

    /// Set the tick size and the precision that follows from it. A tick that is missing or not
    /// a positive number leaves both absent.
    pub fn with_tick_size(mut self, tick: Option<f64>) -> Self {
        self.tick_size = tick.filter(|t| t.is_finite() && *t > 0.0);
        self.price_precision = self.tick_size.and_then(price_precision_for_tick);
        self
    }
}

/// Decimal places needed to write `tick` exactly, up to 8; `None` when it is not a positive
/// number or needs more.
pub fn price_precision_for_tick(tick: f64) -> Option<u8> {
    if !(tick.is_finite() && tick > 0.0) {
        return None;
    }
    (0..=8u8).find(|decimals| {
        let scaled = tick * 10f64.powi(i32::from(*decimals));
        let nearest = scaled.round();
        nearest >= 1.0 && (scaled - nearest).abs() <= nearest * 1e-9
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_fields_are_left_out_of_the_json() {
        let bare = InstrumentRef::new("AAPL", "yahoo_finance");
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            serde_json::json!({"key": "AAPL", "source": "yahoo_finance"})
        );
    }

    #[test]
    fn known_fields_are_written_with_snake_case_asset_classes() {
        let full = InstrumentRef {
            name: Some("Reliance".into()),
            venue: Some("NSE".into()),
            asset_class: Some(AssetClass::Equity),
            lot_size: Some(1.0),
            ..InstrumentRef::new("RELIANCE.NS", "zerodha")
        }
        .with_tick_size(Some(0.05));
        assert_eq!(
            serde_json::to_value(&full).unwrap(),
            serde_json::json!({
                "key": "RELIANCE.NS", "name": "Reliance", "venue": "NSE", "asset_class": "equity",
                "tick_size": 0.05, "lot_size": 1.0, "price_precision": 2, "source": "zerodha"
            })
        );
    }

    #[test]
    fn price_precision_is_the_decimals_of_the_tick() {
        for (tick, decimals) in [
            (5.0, 0),
            (1.0, 0),
            (0.5, 1),
            (0.05, 2),
            (0.25, 2),
            (0.0025, 4),
            (0.00000001, 8),
        ] {
            assert_eq!(price_precision_for_tick(tick), Some(decimals), "{tick}");
        }
        for tick in [0.0, -0.05, f64::NAN, f64::INFINITY, 0.0000000001] {
            assert_eq!(price_precision_for_tick(tick), None, "{tick}");
        }
    }

    #[test]
    fn a_missing_or_nonsense_tick_gives_neither_tick_nor_precision() {
        for tick in [None, Some(0.0), Some(-1.0), Some(f64::NAN)] {
            let instrument = InstrumentRef::new("X", "y").with_tick_size(tick);
            assert_eq!(
                (instrument.tick_size, instrument.price_precision),
                (None, None)
            );
        }
    }
}
