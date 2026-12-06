//! Plugin credentials in the vault.
//!
//! A value is kept under the plugin id **and the publisher key**, and is encrypted together with
//! the hosts the user saw when typing it. It is released only while every host the plugin may now
//! send it to is among those, so neither an update nor an edited registry can send it somewhere
//! new. With the vault locked nothing is released.

use crate::vault::Vault;
use apex_plugin::PublicKey;
use apex_plugin_api::CredentialPermission;
use apex_plugin_host::{CredentialStore, Secret};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;
use zeroize::Zeroizing;

/// The vault's namespace for one plugin of one publisher key. No adapter id looks like it.
pub(crate) fn namespace(id: &str, key: &PublicKey) -> String {
    format!("plugin:{id}@{key}")
}

pub(crate) fn field_name(handle: &str, field: &str) -> String {
    format!("{handle}.{field}")
}

#[derive(Serialize, Deserialize)]
struct Stored {
    /// The hosts shown when the value was typed.
    hosts: Vec<String>,
    value: String,
}

pub(crate) fn store(
    vault: &Vault,
    namespace: &str,
    handle: &str,
    field: &str,
    hosts: &[String],
    value: &str,
) -> Result<(), String> {
    let stored = Stored {
        hosts: hosts.to_vec(),
        value: value.to_string(),
    };
    let text = Zeroizing::new(serde_json::to_string(&stored).map_err(|e| e.to_string())?);
    vault.set_secret(namespace, &field_name(handle, field), &text)
}

/// The value, if it may be sent to every one of `hosts`.
fn load(
    vault: &Vault,
    namespace: &str,
    handle: &str,
    field: &str,
    hosts: &[String],
) -> Option<Secret> {
    let text = Zeroizing::new(
        vault
            .get_secret(namespace, &field_name(handle, field))
            .ok()??,
    );
    let stored: Stored = serde_json::from_str(&text).ok()?;
    let value = Zeroizing::new(stored.value);
    hosts
        .iter()
        .all(|host| stored.hosts.contains(host))
        .then(|| Secret::new(value.as_str()))
}

/// The hosts a handle of one plugin may be sent to: those of its manifest and of its grant.
pub(crate) fn bound_hosts(
    declared: &CredentialPermission,
    granted: Option<&Vec<String>>,
) -> Option<Vec<String>> {
    let mut hosts = declared.hosts.clone();
    for host in granted? {
        if !hosts.contains(host) {
            hosts.push(host.clone());
        }
    }
    Some(hosts)
}

/// Whether a stored value of a handle is complete and still usable.
pub(crate) fn state(
    vault: &Vault,
    namespace: &str,
    declared: &CredentialPermission,
    hosts: Option<&[String]>,
) -> &'static str {
    let names = vault.secret_fields(namespace).unwrap_or_default();
    let complete = declared
        .fields
        .iter()
        .all(|field| names.contains(&field_name(&declared.name, field)));
    let Some(hosts) = hosts.filter(|_| complete) else {
        return "none";
    };
    let released = !vault.is_unlocked()
        || declared
            .fields
            .iter()
            .all(|field| load(vault, namespace, &declared.name, field, hosts).is_some());
    if released {
        "set"
    } else {
        "needs_reentry"
    }
}

/// The vault as one plugin's host sees it.
pub(crate) struct VaultCredentials {
    pub vault: Arc<Vault>,
    pub plugin: String,
    pub namespace: String,
    /// Granted handles and the hosts each may be sent to.
    pub handles: BTreeMap<String, Vec<String>>,
}

impl CredentialStore for VaultCredentials {
    fn get(&self, plugin: &str, handle: &str, field: &str) -> Option<Secret> {
        if plugin != self.plugin {
            return None;
        }
        let hosts = self.handles.get(handle)?;
        load(&self.vault, &self.namespace, handle, field, hosts)
    }
}
