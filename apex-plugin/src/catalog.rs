//! The catalog: a static, signed list of plugins and their releases.
//!
//! The file is `{ "format", "key", "signature", "index" }`, where `index` is the list as a JSON
//! string and the signature covers those exact bytes, so no canonical form of JSON is needed.

use crate::keys::{PublicKey, SigningKey};
use crate::package::{self, Package, SignatureState, VerifiedPackage, VerifyError};
use crate::trust::TrustStore;
use apex_plugin_api::{api_compatible, is_publisher_id, Badge, Version};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub const FORMAT: &str = "apex-catalog/1";
pub const MAX_BYTES: usize = 8 << 20;
const DOMAIN: &[u8] = b"apex-plugin/catalog/v1\0";

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CatalogError {
    #[error("the catalog cannot be read: {0}")]
    Syntax(String),
    #[error("catalog format {0:?} is not supported")]
    Format(String),
    #[error("the catalog is not signed by a pinned key")]
    UntrustedKey,
    #[error("the signature does not match the catalog")]
    BadSignature,
    #[error("the catalog expired at {0}")]
    Expired(u64),
    #[error("the catalog is older (serial {offered}) than one already seen (serial {seen})")]
    RolledBack { offered: u64, seen: u64 },
    #[error("invalid catalog: {0}")]
    Invalid(String),
    #[error("the catalog has no such plugin or release")]
    Unknown,
    #[error("the download does not match the catalog: {0}")]
    Mismatch(&'static str),
    #[error(transparent)]
    Package(#[from] VerifyError),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Publisher {
    pub id: String,
    pub keys: Vec<PublicKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Release {
    pub version: Version,
    pub api: Version,
    /// Where to fetch the package: an https URL, or a path relative to the catalog.
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub signer: PublicKey,
    pub badge: Badge,
    #[serde(default)]
    pub yanked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    pub id: String,
    pub publisher: String,
    pub name: String,
    pub versions: Vec<Release>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    /// Rises with every publication.
    pub serial: u64,
    /// Seconds since the Unix epoch.
    pub issued_at: u64,
    pub expires_at: u64,
    pub publishers: Vec<Publisher>,
    pub plugins: Vec<Entry>,
    #[serde(default)]
    pub revoked_keys: Vec<PublicKey>,
    #[serde(default)]
    pub revoked_packages: Vec<String>,
}

impl Index {
    fn parse(text: &str) -> Result<Self, CatalogError> {
        let index: Self =
            serde_json::from_str(text).map_err(|e| CatalogError::Syntax(e.to_string()))?;
        match index.problem() {
            Some(problem) => Err(CatalogError::Invalid(problem)),
            None => Ok(index),
        }
    }

    fn problem(&self) -> Option<String> {
        if self.expires_at <= self.issued_at {
            return Some("it expires before it is issued".into());
        }
        let mut publishers = BTreeSet::new();
        for publisher in &self.publishers {
            if !is_publisher_id(&publisher.id) || !publishers.insert(&publisher.id) {
                return Some(format!(
                    "publisher {:?} is misnamed or listed twice",
                    publisher.id
                ));
            }
        }
        if !self.revoked_packages.iter().all(|hash| is_sha256(hash)) {
            return Some("a revoked package is not a SHA-256".into());
        }
        let mut ids = BTreeSet::new();
        for plugin in &self.plugins {
            let id = &plugin.id;
            let named = id
                .strip_prefix(plugin.publisher.as_str())
                .and_then(|rest| rest.strip_prefix('.'))
                .is_some_and(|name| {
                    !name.is_empty()
                        && name.bytes().all(|b| {
                            b.is_ascii_lowercase() || b.is_ascii_digit() || b"-.".contains(&b)
                        })
                });
            if !named || !ids.insert(id) {
                return Some(format!("plugin {id:?} is misnamed or listed twice"));
            }
            let Some(publisher) = self.publishers.iter().find(|p| p.id == plugin.publisher) else {
                return Some(format!("{id}: its publisher is not listed"));
            };
            if plugin.name.chars().count() > 80 || plugin.name.chars().any(char::is_control) {
                return Some(format!("{id}: the name is not printable"));
            }
            let mut versions = BTreeSet::new();
            for release in &plugin.versions {
                let what = format!("{id} {}", release.version);
                if !versions.insert(&release.version) {
                    return Some(format!("{what} is listed twice"));
                }
                if !is_sha256(&release.sha256)
                    || release.size == 0
                    || release.size > package::MAX_PACKAGE_BYTES as u64
                {
                    return Some(format!("{what}: no usable hash and size"));
                }
                if !is_download_location(&release.url) {
                    return Some(format!("{what}: neither https nor a relative path"));
                }
                if !publisher.keys.contains(&release.signer) {
                    return Some(format!("{what}: the signer is not the publisher's key"));
                }
            }
        }
        None
    }
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_download_location(url: &str) -> bool {
    let plain = url.len() <= 2048
        && url.bytes().all(|b| b.is_ascii_graphic() && b != b'\\')
        && !url.split('/').any(|part| part == "..");
    let relative = !url.starts_with('/') && !url.contains(':');
    !url.is_empty() && plain && (relative || url.starts_with("https://"))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    format: String,
    key: PublicKey,
    signature: String,
    index: String,
}

/// Checks an index and signs it, returning the catalog file.
pub fn sign(index: &str, key: &SigningKey) -> Result<String, CatalogError> {
    Index::parse(index)?;
    let envelope = Envelope {
        format: FORMAT.into(),
        key: key.public_key(),
        signature: hex::encode(key.sign(DOMAIN, index.as_bytes())),
        index: index.to_owned(),
    };
    serde_json::to_string_pretty(&envelope).map_err(|e| CatalogError::Syntax(e.to_string()))
}

/// An index whose signature, freshness and contents have been checked.
#[derive(Debug, Clone)]
pub struct Catalog {
    index: Index,
    key: PublicKey,
}

/// Reads a catalog file signed by one of `roots`, not expired at `now` and not older than
/// `last_serial`.
pub fn verify(
    file: &[u8],
    roots: &[PublicKey],
    now: u64,
    last_serial: Option<u64>,
) -> Result<Catalog, CatalogError> {
    if file.len() > MAX_BYTES {
        return Err(CatalogError::Syntax("larger than 8 MiB".into()));
    }
    let envelope: Envelope =
        serde_json::from_slice(file).map_err(|e| CatalogError::Syntax(e.to_string()))?;
    if envelope.format != FORMAT {
        return Err(CatalogError::Format(envelope.format));
    }
    if !roots.contains(&envelope.key) {
        return Err(CatalogError::UntrustedKey);
    }
    let signature = hex::decode(&envelope.signature).map_err(|_| CatalogError::BadSignature)?;
    if !envelope
        .key
        .verifies(DOMAIN, envelope.index.as_bytes(), &signature)
    {
        return Err(CatalogError::BadSignature);
    }
    let index = Index::parse(&envelope.index)?;
    if now >= index.expires_at {
        return Err(CatalogError::Expired(index.expires_at));
    }
    if let Some(seen) = last_serial.filter(|seen| index.serial < *seen) {
        return Err(CatalogError::RolledBack {
            offered: index.serial,
            seen,
        });
    }
    Ok(Catalog {
        index,
        key: envelope.key,
    })
}

impl Catalog {
    pub fn index(&self) -> &Index {
        &self.index
    }

    pub fn key(&self) -> PublicKey {
        self.key
    }

    /// The publishers' keys and the revocations, as package verification wants them.
    pub fn trust_store(&self) -> TrustStore {
        let mut trust = TrustStore::new();
        for publisher in &self.index.publishers {
            for key in &publisher.keys {
                trust.trust(&publisher.id, *key);
            }
        }
        for key in &self.index.revoked_keys {
            trust.revoke_key(*key);
        }
        for hash in &self.index.revoked_packages {
            trust.revoke_package(hash);
        }
        trust
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.index.plugins.iter().find(|plugin| plugin.id == id)
    }

    /// The newest release of `id` that is not withdrawn or revoked and runs on `host`.
    pub fn latest(&self, id: &str, host: &Version) -> Option<&Release> {
        self.entry(id)?
            .versions
            .iter()
            .filter(|r| !r.yanked && r.version.pre.is_empty() && api_compatible(host, &r.api))
            .filter(|r| {
                !self.index.revoked_keys.contains(&r.signer)
                    && !self.index.revoked_packages.contains(&r.sha256)
            })
            .max_by(|a, b| a.version.cmp(&b.version))
    }

    /// Accepts a downloaded package only if it is exactly the release the catalog lists.
    pub fn check_download(
        &self,
        id: &str,
        version: &Version,
        package: &[u8],
    ) -> Result<VerifiedPackage, CatalogError> {
        let entry = self.entry(id).ok_or(CatalogError::Unknown)?;
        let release = entry
            .versions
            .iter()
            .find(|r| &r.version == version)
            .ok_or(CatalogError::Unknown)?;
        let expect = |holds: bool, what| holds.then_some(()).ok_or(CatalogError::Mismatch(what));
        expect(!release.yanked, "the release is withdrawn")?;
        expect(package.len() as u64 == release.size, "size")?;
        expect(package::sha256_hex(package) == release.sha256, "hash")?;
        let signature = Package::read(package)
            .map_err(VerifyError::from)?
            .signature();
        expect(
            signature == SignatureState::Intact(release.signer),
            "signer",
        )?;
        let verified = package::verify(package, &self.trust_store())?;
        let manifest = verified.manifest();
        expect(manifest.id == entry.id, "id")?;
        expect(manifest.publisher == entry.publisher, "publisher")?;
        expect(manifest.version == release.version, "version")?;
        expect(manifest.api == release.api, "api")?;
        Ok(verified)
    }
}
