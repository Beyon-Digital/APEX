//! Where secrets come from. They are kept per plugin and handle, live only in the host, and are
//! wiped when dropped.

use std::collections::HashMap;
use std::fmt;
use zeroize::Zeroizing;

#[derive(Clone)]
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(Zeroizing::new(value.into()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// The application's vault, as the host sees it.
pub trait CredentialStore: Send + Sync {
    /// The value of one field of a handle of one plugin.
    fn get(&self, plugin: &str, handle: &str, field: &str) -> Option<Secret>;
}

/// For plugins that are given nothing.
#[derive(Debug, Default)]
pub struct NoCredentials;

impl CredentialStore for NoCredentials {
    fn get(&self, _: &str, _: &str, _: &str) -> Option<Secret> {
        None
    }
}

#[derive(Debug, Default)]
pub struct MemoryCredentials(HashMap<(String, String, String), Secret>);

impl MemoryCredentials {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set(&mut self, plugin: &str, handle: &str, field: &str, value: &str) {
        self.0.insert(
            (plugin.into(), handle.into(), field.into()),
            Secret::new(value),
        );
    }
}

impl CredentialStore for MemoryCredentials {
    fn get(&self, plugin: &str, handle: &str, field: &str) -> Option<Secret> {
        self.0
            .get(&(plugin.into(), handle.into(), field.into()))
            .cloned()
    }
}
