//! A signed statement that the journal had a given head at a given length.

use crate::record::from_hex;
use crate::{DeviceKey, Hash, PublicKey};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

const VERSION: u32 = 2;

/// One line of `checkpoints.log`. A copy kept elsewhere is an anchor: proof of what the journal
/// held then.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    pub v: u32,
    pub journal_id: String,
    /// The last record covered.
    pub seq: u64,
    /// That record's hash.
    pub head: Hash,
    pub ts_us: i64,
    pub public_key: PublicKey,
    /// Ed25519 over the fields above, 128 hex characters.
    pub signature: String,
}

impl Checkpoint {
    pub(crate) fn sign(
        key: &DeviceKey,
        journal_id: &str,
        seq: u64,
        head: Hash,
        ts_us: i64,
    ) -> Self {
        let mut checkpoint = Self {
            v: VERSION,
            journal_id: journal_id.into(),
            seq,
            head,
            ts_us,
            public_key: key.public_key(),
            signature: String::new(),
        };
        checkpoint.signature = hex::encode(key.sign(&checkpoint.message()));
        checkpoint
    }

    fn message(&self) -> Vec<u8> {
        format!(
            "apex-journal-checkpoint-v{}\njournal_id={:?}\nseq={}\nhead={}\nts_us={}\npublic_key={}\n",
            self.v, self.journal_id, self.seq, self.head, self.ts_us, self.public_key
        )
        .into_bytes()
    }

    /// Whether the signature matches the fields under the key the checkpoint names. Whether that
    /// key is the right one is the verifier's question.
    pub fn verify_signature(&self) -> bool {
        from_hex::<64>(self.signature.as_bytes())
            .is_some_and(|signature| self.public_key.verifies(&self.message(), &signature))
    }
}

impl fmt::Display for Checkpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&serde_json::to_string(self).map_err(|_| fmt::Error)?)
    }
}

impl FromStr for Checkpoint {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let checkpoint: Checkpoint =
            serde_json::from_str(text).map_err(|e| format!("not a checkpoint: {e}"))?;
        if checkpoint.v != VERSION {
            return Err(format!("unknown checkpoint version {}", checkpoint.v));
        }
        Ok(checkpoint)
    }
}
