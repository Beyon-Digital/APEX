//! What the user approved. A plugin whose manifest asks for more than its grant does not load, so
//! an update cannot widen its own access.

use crate::manifest::Manifest;
use crate::network::NetworkPermission;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Grant {
    pub network: Vec<NetworkPermission>,
    /// Credential handle to the hosts it may be sent to.
    pub credentials: BTreeMap<String, Vec<String>>,
}

impl Grant {
    /// Approval of everything a manifest asks for.
    pub fn everything(manifest: &Manifest) -> Self {
        Self {
            network: manifest.permissions.network.clone(),
            credentials: manifest
                .permissions
                .credentials
                .iter()
                .map(|c| (c.name.clone(), c.hosts.clone()))
                .collect(),
        }
    }

    /// What the manifest asks for that this grant does not cover, in words for the user. An
    /// optional credential that was declined is not missing; one granted for fewer hosts is.
    pub fn missing(&self, manifest: &Manifest) -> Vec<String> {
        let mut missing = Vec::new();
        for asked in &manifest.permissions.network {
            for &method in &asked.methods {
                for path in &asked.paths {
                    if !self.network.iter().any(|g| g.includes(asked, method, path)) {
                        missing.push(format!(
                            "{} {}://{}:{}{path}",
                            method.as_str(),
                            asked.scheme.as_str(),
                            asked.host,
                            asked.effective_port()
                        ));
                    }
                }
            }
        }
        for asked in &manifest.permissions.credentials {
            match self.credentials.get(&asked.name) {
                Some(hosts) => missing.extend(
                    asked
                        .hosts
                        .iter()
                        .filter(|host| !hosts.contains(host))
                        .map(|host| format!("sending credential {} to {host}", asked.name)),
                ),
                None if !asked.optional => missing.push(format!("credential {}", asked.name)),
                None => {}
            }
        }
        missing
    }
}
