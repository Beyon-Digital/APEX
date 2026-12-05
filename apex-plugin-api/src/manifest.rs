//! `plugin.toml`: what a plugin is and what it asks for. Unknown keys are errors, so a misspelt
//! permission is never silently ignored.

use crate::limits::Limits;
use crate::network::NetworkPermission;
use semver::Version;
use serde::{Deserialize, Serialize};

pub const MANIFEST_VERSION: u32 = 1;
pub const MAX_MANIFEST_BYTES: usize = 64 * 1024;
/// A credential field shorter than this is refused: redacting it would corrupt unrelated text.
pub const MIN_SECRET_BYTES: usize = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tier {
    /// A WebAssembly component in the host's sandbox.
    Wasm,
    /// A separate process, trusted more than a component.
    Process,
    /// Compiled into the app; first party only.
    Native,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    MarketData,
    Execution,
    ReferenceData,
    News,
    StorageSink,
    Indicator,
    Strategy,
    Ui,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MarketDataCapabilities {
    pub snapshot: bool,
    pub poll: bool,
    /// Decodes frames of a stream the host owns.
    pub decode: bool,
    /// Timeframes of history, for example `1m`; empty means no history.
    pub timeframes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialPermission {
    /// The handle the plugin uses.
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub fields: Vec<String>,
    /// The only hosts the secret may be sent to.
    pub hosts: Vec<String>,
    #[serde(default)]
    pub optional: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Permissions {
    pub network: Vec<NetworkPermission>,
    pub credentials: Vec<CredentialPermission>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub manifest_version: u32,
    /// `<publisher>.<name>`.
    pub id: String,
    pub name: String,
    pub version: Version,
    pub publisher: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    /// The host API it was built against.
    pub api: Version,
    pub tier: Tier,
    pub kinds: Vec<PluginKind>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub market_data: Option<MarketDataCapabilities>,
    #[serde(default)]
    pub permissions: Permissions,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("the manifest is larger than 64 KiB")]
    TooLarge,
    #[error("the manifest cannot be read: {0}")]
    Syntax(String),
    #[error("manifest version {0} is not supported")]
    Version(u32),
    #[error("{field}: {reason}")]
    Invalid { field: String, reason: String },
}

impl Manifest {
    /// Reads and validates a manifest.
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        if text.len() > MAX_MANIFEST_BYTES {
            return Err(ManifestError::TooLarge);
        }
        let syntax = |e: toml::de::Error| ManifestError::Syntax(e.message().to_owned());
        // The version first: a later format may have keys this one refuses.
        let table: toml::Table = toml::from_str(text).map_err(syntax)?;
        if let Some(version) = table.get("manifest_version").and_then(|v| v.as_integer()) {
            if version != i64::from(MANIFEST_VERSION) {
                return Err(ManifestError::Version(
                    u32::try_from(version).unwrap_or(u32::MAX),
                ));
            }
        }
        let manifest: Self = toml::from_str(text).map_err(syntax)?;
        manifest.validate()?;
        Ok(manifest)
    }

    pub fn validate(&self) -> Result<(), ManifestError> {
        if self.manifest_version != MANIFEST_VERSION {
            return Err(ManifestError::Version(self.manifest_version));
        }
        if !is_publisher_id(&self.publisher) {
            return invalid(
                "publisher",
                "2 to 40 lower case letters, digits and inner hyphens",
            );
        }
        if !is_plugin_id(&self.id, &self.publisher) {
            return invalid(
                "id",
                "\"<publisher>.<name>\", the name in lower case letters, digits, hyphens and dots",
            );
        }
        if self.name.trim().is_empty() || !is_line(&self.name, 80) {
            return invalid("name", "1 to 80 printable characters");
        }
        if !is_line(&self.description, 1000) {
            return invalid("description", "at most 1000 printable characters");
        }
        if !is_line(&self.license, 80) {
            return invalid("license", "at most 80 printable characters");
        }
        if self.kinds.is_empty() || !all_distinct(self.kinds.iter()) {
            return invalid("kinds", "at least one kind, each once");
        }
        match &self.market_data {
            Some(market) if self.kinds.contains(&PluginKind::MarketData) => {
                if market.timeframes.len() > 32
                    || !market.timeframes.iter().all(|t| is_timeframe(t))
                    || !all_distinct(market.timeframes.iter())
                {
                    return invalid("market_data.timeframes", "distinct names such as 1m or 1d");
                }
            }
            None if !self.kinds.contains(&PluginKind::MarketData) => {}
            _ => {
                return invalid(
                    "market_data",
                    "this table goes with the kind \"market_data\", and only with it",
                )
            }
        }
        self.validate_permissions()?;
        match self.limits.zero_field() {
            Some(field) => invalid(&format!("limits.{field}"), "must not be zero"),
            None => Ok(()),
        }
    }

    fn validate_permissions(&self) -> Result<(), ManifestError> {
        let network = &self.permissions.network;
        let credentials = &self.permissions.credentials;
        if network.len() > 32 || credentials.len() > 8 {
            return invalid("permissions", "at most 32 network and 8 credential entries");
        }
        for (index, permission) in network.iter().enumerate() {
            if let Some(problem) = permission.problem() {
                return invalid(&format!("permissions.network[{index}]"), &problem);
            }
        }
        for (index, credential) in credentials.iter().enumerate() {
            let field = format!("permissions.credentials[{index}]");
            if !is_word(&credential.name, 32, "_-") {
                return invalid(&field, "a name is lower case letters, digits, '_' and '-'");
            }
            if credentials[..index]
                .iter()
                .any(|c| c.name == credential.name)
            {
                return invalid(&field, "this name is declared twice");
            }
            if credential.fields.is_empty()
                || credential.fields.len() > 8
                || !credential.fields.iter().all(|f| is_word(f, 32, "_"))
                || !all_distinct(credential.fields.iter())
            {
                return invalid(&field, "1 to 8 distinct field names such as api_key");
            }
            if credential.hosts.is_empty()
                || !credential
                    .hosts
                    .iter()
                    .all(|host| network.iter().any(|p| &p.host == host))
            {
                return invalid(&field, "hosts must be named in the network permissions");
            }
            if !is_line(&credential.description, 200) {
                return invalid(
                    &field,
                    "the description is at most 200 printable characters",
                );
            }
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String, ManifestError> {
        toml::to_string(self).map_err(|e| ManifestError::Syntax(e.to_string()))
    }

    pub fn credential(&self, name: &str) -> Option<&CredentialPermission> {
        self.permissions.credentials.iter().find(|c| c.name == name)
    }
}

/// Whether `id` can name a publisher: 2 to 40 lower case letters, digits and inner hyphens.
pub fn is_publisher_id(id: &str) -> bool {
    id.len() >= 2 && is_label(id, 40)
}

fn is_plugin_id(id: &str, publisher: &str) -> bool {
    id.len() <= 100
        && id
            .strip_prefix(publisher)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|name| name.split('.').all(|part| is_label(part, 60)))
}

/// A timeframe name such as `1m` or `1d`.
fn is_timeframe(text: &str) -> bool {
    (1..=8).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Lower case letters, digits and inner hyphens.
fn is_label(text: &str, longest: usize) -> bool {
    is_word(text, longest, "-") && !text.starts_with('-') && !text.ends_with('-')
}

fn is_word(text: &str, longest: usize, also: &str) -> bool {
    (1..=longest).contains(&text.len())
        && text
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || also.contains(c))
}

/// Text safe to show: nothing that moves a cursor or reorders the text around it.
fn is_line(text: &str, longest: usize) -> bool {
    let reorders = |c: char| matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars().count() <= longest && !text.chars().any(|c| c.is_control() || reorders(c))
}

fn all_distinct<T: Ord>(items: impl IntoIterator<Item = T>) -> bool {
    let mut seen = std::collections::BTreeSet::new();
    items.into_iter().all(|item| seen.insert(item))
}

fn invalid<T>(field: &str, reason: &str) -> Result<T, ManifestError> {
    Err(ManifestError::Invalid {
        field: field.into(),
        reason: reason.into(),
    })
}
