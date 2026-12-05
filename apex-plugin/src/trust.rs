//! Which keys may sign for which publisher, and what has been revoked.

use crate::keys::PublicKey;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Default)]
pub struct TrustStore {
    publishers: BTreeMap<String, BTreeSet<PublicKey>>,
    revoked_keys: BTreeSet<PublicKey>,
    revoked_packages: BTreeSet<String>,
}

impl TrustStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Accepts packages of `publisher` signed with `key`.
    pub fn trust(&mut self, publisher: &str, key: PublicKey) {
        self.publishers
            .entry(publisher.to_owned())
            .or_default()
            .insert(key);
    }

    pub fn revoke_key(&mut self, key: PublicKey) {
        self.revoked_keys.insert(key);
    }

    /// Refuses one package by the SHA-256 of its file, in hex.
    pub fn revoke_package(&mut self, sha256: &str) {
        self.revoked_packages.insert(sha256.to_ascii_lowercase());
    }

    pub(crate) fn knows(&self, key: &PublicKey) -> bool {
        self.publishers.values().any(|keys| keys.contains(key))
    }

    pub(crate) fn signs_for(&self, key: &PublicKey, publisher: &str) -> bool {
        self.publishers
            .get(publisher)
            .is_some_and(|keys| keys.contains(key))
    }

    pub(crate) fn is_revoked_key(&self, key: &PublicKey) -> bool {
        self.revoked_keys.contains(key)
    }

    pub(crate) fn is_revoked_package(&self, sha256: &str) -> bool {
        self.revoked_packages.contains(sha256)
    }
}
