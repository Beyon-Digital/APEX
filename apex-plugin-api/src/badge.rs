//! What the conformance suite concluded about a plugin. It says the plugin keeps the contract, not
//! that its data is right or its author honest.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Badge {
    Conformant,
    Experimental,
}
