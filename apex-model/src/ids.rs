//! Order identifiers.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdError {
    #[error("a client order id is 1 to 20 ASCII letters and digits")]
    ClientOrderId,
    #[error("a venue identifier is 1 to 128 bytes without control characters")]
    VenueId,
}

macro_rules! text_id {
    ($(#[$doc:meta])* $name:ident, $error:ident, $valid:expr) => {
        $(#[$doc])*
        #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(try_from = "String", into = "String")]
        pub struct $name(String);

        impl $name {
            pub fn new(text: impl Into<String>) -> Result<Self, IdError> {
                let text = text.into();
                let valid: fn(&str) -> bool = $valid;
                if valid(&text) {
                    Ok(Self(text))
                } else {
                    Err(IdError::$error)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;

            fn try_from(text: String) -> Result<Self, IdError> {
                Self::new(text)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(text: &str) -> Result<Self, IdError> {
                Self::new(text)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.pad(&self.0)
            }
        }
    };
}

/// Longest tag the strictest venue we send to accepts (Zerodha).
const CLIENT_ID_MAX: usize = 20;

fn venue_id(text: &str) -> bool {
    !text.is_empty() && text.len() <= 128 && !text.chars().any(char::is_control)
}

text_id!(
    /// The id APEX gives an order before sending it, so it can always be searched for.
    ClientOrderId,
    ClientOrderId,
    |text| !text.is_empty()
        && text.len() <= CLIENT_ID_MAX
        && text.bytes().all(|b| b.is_ascii_alphanumeric())
);
text_id!(
    /// The id a venue gave an order. Unique only within that venue.
    VenueOrderId,
    VenueId,
    venue_id
);
text_id!(
    /// The id a venue gave one fill. Unique only within that venue.
    TradeId,
    VenueId,
    venue_id
);

impl ClientOrderId {
    /// A new id: `ax` and 18 base-32 characters carrying 90 random bits.
    pub fn generate() -> Self {
        const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";
        let bytes = uuid::Uuid::new_v4().into_bytes();
        // Bytes 6 and 8 of a v4 UUID carry the fixed version and variant bits.
        let mut random = bytes
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != 6 && *i != 8)
            .fold(0u128, |acc, (_, byte)| (acc << 8) | u128::from(*byte));
        let mut id = String::from("ax");
        for _ in id.len()..CLIENT_ID_MAX {
            id.push(char::from(ALPHABET[(random & 31) as usize]));
            random >>= 5;
        }
        Self(id)
    }
}
