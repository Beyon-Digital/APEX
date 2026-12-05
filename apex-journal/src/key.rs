//! The device key that signs checkpoints.

use crate::record::from_hex;
use crate::JournalError;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair, UnparsedPublicKey, ED25519};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::io::Write;
use std::path::Path;
use std::str::FromStr;
use std::sync::Arc;

/// An Ed25519 public key, written as 64 lowercase hex characters.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct PublicKey(pub [u8; 32]);

impl PublicKey {
    pub(crate) fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        UnparsedPublicKey::new(&ED25519, &self.0)
            .verify(message, signature)
            .is_ok()
    }
}

impl fmt::Display for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&hex::encode(self.0))
    }
}

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PublicKey({self})")
    }
}

impl FromStr for PublicKey {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        from_hex(text.as_bytes())
            .map(PublicKey)
            .ok_or_else(|| "a public key is 64 lowercase hex characters".into())
    }
}

impl TryFrom<String> for PublicKey {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        text.parse()
    }
}

impl From<PublicKey> for String {
    fn from(key: PublicKey) -> String {
        key.to_string()
    }
}

/// The signing key of this installation.
#[derive(Clone)]
pub struct DeviceKey {
    pair: Arc<Ed25519KeyPair>,
    pkcs8: Arc<[u8]>,
}

impl DeviceKey {
    pub fn generate() -> Result<Self, JournalError> {
        let document = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new())
            .map_err(|_| JournalError::Key("the system random source failed".into()))?;
        Self::from_pkcs8(document.as_ref())
    }

    pub fn from_pkcs8(bytes: &[u8]) -> Result<Self, JournalError> {
        let pair = Ed25519KeyPair::from_pkcs8(bytes)
            .map_err(|e| JournalError::Key(format!("not an Ed25519 PKCS#8 key: {e}")))?;
        Ok(Self {
            pair: Arc::new(pair),
            pkcs8: bytes.into(),
        })
    }

    /// The secret, for whoever stores it (a vault or keychain).
    pub fn to_pkcs8(&self) -> &[u8] {
        &self.pkcs8
    }

    /// The key kept in the file at `path`, creating it (mode 0600) the first time. A file that
    /// cannot be read as a key is an error and is left alone.
    pub fn load_or_create(path: &Path) -> Result<Self, JournalError> {
        match std::fs::read(path) {
            Ok(bytes) => return Self::from_pkcs8(&bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(JournalError::Key(format!("{}: {e}", path.display()))),
        }
        let key = Self::generate()?;
        let parent = match path.parent() {
            Some(p) if !p.as_os_str().is_empty() => p,
            _ => Path::new("."),
        };
        std::fs::create_dir_all(parent)?;
        // Written aside and linked into place, so the key file is complete or absent, and a key
        // another process created meanwhile is never overwritten.
        let temp = parent.join(format!(
            ".key-{}-{}",
            std::process::id(),
            hex::encode(&key.public_key().0[..8])
        ));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let linked = options.open(&temp).and_then(|mut file| {
            file.write_all(key.to_pkcs8())?;
            file.sync_all()?;
            std::fs::hard_link(&temp, path)
        });
        let _ = std::fs::remove_file(&temp);
        match linked {
            Ok(()) => {
                crate::sync_dir(parent)?;
                Ok(key)
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                Self::from_pkcs8(&std::fs::read(path)?)
            }
            Err(e) => Err(JournalError::Key(format!("{}: {e}", path.display()))),
        }
    }

    pub fn public_key(&self) -> PublicKey {
        let mut out = [0; 32];
        out.copy_from_slice(self.pair.public_key().as_ref());
        PublicKey(out)
    }

    pub(crate) fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.pair.sign(message).as_ref().to_vec()
    }
}

impl fmt::Debug for DeviceKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "DeviceKey({})", self.public_key())
    }
}
