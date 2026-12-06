//! What a package is and asks for, as the user is shown it, and whether what they agreed to
//! covers it. There is no unsigned path.

use super::store::{Record, Registry};
use apex_plugin::package::{self, Package, SignatureState};
use apex_plugin::{PublicKey, TrustStore, VerifiedPackage};
use apex_plugin_api::{
    api_compatible, host_api, is_loopback_host, Grant, Limits, Manifest, PluginKind, Tier,
};
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Trust {
    /// Nothing of this publisher is trusted yet.
    NewPublisher,
    /// The publisher is trusted with another key.
    NewKey,
    Trusted,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct NetworkView {
    pub scheme: String,
    pub host: String,
    pub port: u16,
    pub methods: Vec<String>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CredentialAsk {
    pub name: String,
    pub description: String,
    pub fields: Vec<String>,
    pub hosts: Vec<String>,
    pub optional: bool,
}

/// What is already installed under the same id.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct InstalledView {
    pub version: String,
    pub same_key: bool,
    /// "update" | "reinstall" | "older"
    pub change: &'static str,
    /// What this package asks for beyond what was granted.
    pub asks_more: Vec<String>,
}

/// Everything shown before a package may be installed.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PackagePreview {
    pub sha256: String,
    pub size: u64,
    pub id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub description: String,
    pub license: String,
    pub api: String,
    pub publisher_key: String,
    pub fingerprint: String,
    pub trust: Trust,
    pub network: Vec<NetworkView>,
    pub credentials: Vec<CredentialAsk>,
    /// As the host will apply them.
    pub limits: Limits,
    pub timeframes: Vec<String>,
    /// The grant that approves all of it.
    pub requested: Grant,
    pub installed: Option<InstalledView>,
    /// Why it cannot be installed.
    pub problem: Option<String>,
}

/// The user's answer to a preview.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct InstallRequest {
    /// The package file, in base64.
    pub package: String,
    /// The file and the key that were shown.
    pub sha256: String,
    pub publisher_key: String,
    pub trust_publisher: bool,
    pub grant: Grant,
}

/// `SHA256:` and the digest of the key in groups, for comparing by eye.
pub(crate) fn fingerprint(key: &PublicKey) -> String {
    let digest = hex::encode(Sha256::digest(key.0));
    let groups: Vec<&str> = (0..digest.len())
        .step_by(4)
        .map(|at| &digest[at..(at + 4).min(digest.len())])
        .collect();
    format!("SHA256:{}", groups.join(" "))
}

/// A package file as the interface sends it.
pub(crate) fn decode(text: &str) -> Result<Vec<u8>, String> {
    if text.len() > package::MAX_PACKAGE_BYTES / 3 * 4 + 8 {
        return Err("The file is larger than a plugin package may be.".into());
    }
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .map_err(|_| "The file could not be read.".to_string())
}

/// A package whose signature is intact. Whom to trust is not yet decided.
pub(crate) struct Signed {
    pub manifest: Manifest,
    pub key: PublicKey,
    pub sha256: String,
}

pub(crate) fn read_signed(bytes: &[u8]) -> Result<Signed, String> {
    let refused = |reason: String| format!("This file cannot be installed: {reason}.");
    let read = Package::read(bytes).map_err(|e| refused(e.to_string()))?;
    let key = match read.signature() {
        SignatureState::Intact(key) => key,
        SignatureState::Unsigned => return Err(refused("the package is not signed".into())),
        SignatureState::Broken => {
            return Err(refused("the signature does not match the contents".into()))
        }
    };
    let manifest = read.manifest().map_err(|e| refused(e.to_string()))?;
    Ok(Signed {
        manifest,
        key,
        sha256: package::sha256_hex(bytes),
    })
}

/// Verifies a package against the keys the user trusts, plus `also` for its own publisher.
pub(crate) fn verify(
    bytes: &[u8],
    registry: &Registry,
    also: Option<(&str, PublicKey)>,
) -> Result<VerifiedPackage, String> {
    let mut trust = TrustStore::new();
    for (publisher, keys) in &registry.publishers {
        for key in keys {
            trust.trust(publisher, *key);
        }
    }
    if let Some((publisher, key)) = also {
        trust.trust(publisher, key);
    }
    package::verify(bytes, &trust).map_err(|e| format!("The package is not accepted: {e}."))
}

/// Why this app cannot run a package, whatever the user grants.
fn problem(
    manifest: &Manifest,
    allow_loopback: bool,
    installed: Option<&Record>,
    key: &PublicKey,
) -> Option<String> {
    if manifest.tier != Tier::Wasm {
        return Some("Only sandboxed WebAssembly plugins can be installed.".into());
    }
    if manifest.kinds != [PluginKind::MarketData] {
        return Some(
            "Only market data plugins can be installed. No plugin can place an order.".into(),
        );
    }
    if !api_compatible(&host_api(), &manifest.api) {
        return Some(format!(
            "It was built for plugin API {}; this app implements {}.",
            manifest.api,
            host_api()
        ));
    }
    if !allow_loopback
        && manifest
            .permissions
            .network
            .iter()
            .any(|p| is_loopback_host(&p.host))
    {
        return Some("It asks for access to this machine, which APEX does not allow.".into());
    }
    let quotes = manifest
        .market_data
        .as_ref()
        .is_some_and(|m| m.snapshot || m.poll);
    if !quotes {
        return Some("It offers no quotes APEX can ask for. Streams are not supported yet.".into());
    }
    if installed.is_some_and(|record| record.key != *key) {
        return Some(
            "The installed copy was signed with another key. Remove it first if you mean to replace it."
                .into(),
        );
    }
    None
}

/// What `manifest` asks for beyond `record`'s grant and limits, in words.
pub(crate) fn asks_more(record: &Record, manifest: &Manifest, limits: &Limits) -> Vec<String> {
    let mut more = record.grant.missing(manifest);
    // An optional credential that was declined is not missing, but a new one is news.
    for credential in &manifest.permissions.credentials {
        if credential.optional && !record.grant.credentials.contains_key(&credential.name) {
            more.push(format!(
                "optionally, credential {} sent to {}",
                credential.name,
                credential.hosts.join(", ")
            ));
        }
    }
    more.extend(raised(&record.limits, limits));
    more
}

/// The limits of `now` that are above those granted.
pub(crate) fn raised(granted: &Limits, now: &Limits) -> Vec<String> {
    let all = |l: &Limits| {
        [
            ("bytes of memory", l.memory_bytes),
            ("fuel a call", l.fuel_per_call),
            ("milliseconds a call", l.call_timeout_ms),
            ("requests a call", u64::from(l.http_requests_per_call)),
            ("requests a minute", u64::from(l.http_requests_per_minute)),
            ("bytes in a response", l.response_bytes),
            ("items a call", u64::from(l.events_per_call)),
        ]
    };
    all(granted)
        .iter()
        .zip(all(now))
        .filter(|((_, before), (_, after))| after > before)
        .map(|((_, before), (what, after))| format!("up to {after} {what} (granted {before})"))
        .collect()
}

pub(crate) fn limits_of(manifest: &Manifest) -> Limits {
    manifest.limits.capped(&Limits::CEILING)
}

pub(crate) fn preview(
    bytes: &[u8],
    registry: &Registry,
    allow_loopback: bool,
) -> Result<PackagePreview, String> {
    let Signed {
        manifest,
        key,
        sha256,
    } = read_signed(bytes)?;
    // Whatever else is true, the package has to be a sound one.
    verify(bytes, registry, Some((&manifest.publisher, key)))?;
    let trust = if registry.trusts(&manifest.publisher, &key) {
        Trust::Trusted
    } else if registry.publishers.contains_key(&manifest.publisher) {
        Trust::NewKey
    } else {
        Trust::NewPublisher
    };
    let limits = limits_of(&manifest);
    let record = registry.get(&manifest.id);
    let installed = record.map(|record| {
        let before = apex_plugin_api::Version::parse(&record.version).ok();
        InstalledView {
            version: record.version.clone(),
            same_key: record.key == key,
            change: match before {
                Some(before) if manifest.version < before => "older",
                Some(before) if manifest.version == before => "reinstall",
                _ => "update",
            },
            asks_more: asks_more(record, &manifest, &limits),
        }
    });
    Ok(PackagePreview {
        sha256,
        size: bytes.len() as u64,
        id: manifest.id.clone(),
        name: manifest.name.clone(),
        version: manifest.version.to_string(),
        publisher: manifest.publisher.clone(),
        description: manifest.description.clone(),
        license: manifest.license.clone(),
        api: manifest.api.to_string(),
        publisher_key: key.to_string(),
        fingerprint: fingerprint(&key),
        trust,
        network: manifest
            .permissions
            .network
            .iter()
            .map(|p| NetworkView {
                scheme: p.scheme.as_str().into(),
                host: p.host.clone(),
                port: p.effective_port(),
                methods: p.methods.iter().map(|m| m.as_str().into()).collect(),
                paths: p.paths.clone(),
            })
            .collect(),
        credentials: manifest
            .permissions
            .credentials
            .iter()
            .map(|c| CredentialAsk {
                name: c.name.clone(),
                description: c.description.clone(),
                fields: c.fields.clone(),
                hosts: c.hosts.clone(),
                optional: c.optional,
            })
            .collect(),
        limits,
        timeframes: manifest
            .market_data
            .as_ref()
            .map(|m| m.timeframes.clone())
            .unwrap_or_default(),
        requested: Grant::everything(&manifest),
        installed,
        problem: problem(&manifest, allow_loopback, record, &key),
    })
}

/// The grant must ask for nothing the manifest does not, and cover what it requires.
fn check_grant(grant: &Grant, manifest: &Manifest) -> Result<(), String> {
    let everything = Grant::everything(manifest);
    for permission in &grant.network {
        let mut only = manifest.clone();
        only.permissions.network = vec![permission.clone()];
        only.permissions.credentials.clear();
        if !everything.missing(&only).is_empty() {
            return Err(format!(
                "The grant includes access to {} that the plugin does not ask for.",
                permission.host
            ));
        }
    }
    for (handle, hosts) in &grant.credentials {
        let declared = manifest.credential(handle);
        if !declared.is_some_and(|c| hosts.iter().all(|h| c.hosts.contains(h))) {
            return Err(format!(
                "The grant includes a use of credential {handle} that the plugin does not ask for."
            ));
        }
    }
    let missing = grant.missing(manifest);
    if !missing.is_empty() {
        return Err(format!("These were not granted: {}.", missing.join("; ")));
    }
    Ok(())
}

/// A package the user agreed to, verified.
pub(crate) struct Agreed {
    pub package: VerifiedPackage,
    pub limits: Limits,
    /// The key was not trusted for this publisher before.
    pub newly_trusted: bool,
}

pub(crate) fn agree(
    bytes: &[u8],
    request: &InstallRequest,
    registry: &Registry,
    allow_loopback: bool,
) -> Result<Agreed, String> {
    let Signed {
        manifest,
        key,
        sha256,
    } = read_signed(bytes)?;
    if sha256 != request.sha256 {
        return Err("This is not the file that was shown. Choose it again.".into());
    }
    if key.to_string() != request.publisher_key {
        return Err("The package is signed with another key than the one shown.".into());
    }
    let trusted = registry.trusts(&manifest.publisher, &key);
    if !trusted && !request.trust_publisher {
        return Err(format!(
            "Installing needs your trust in the key of {}. Nothing was installed.",
            manifest.publisher
        ));
    }
    if let Some(problem) = problem(&manifest, allow_loopback, registry.get(&manifest.id), &key) {
        return Err(problem);
    }
    check_grant(&request.grant, &manifest)?;
    let limits = limits_of(&manifest);
    let package = verify(bytes, registry, Some((&manifest.publisher, key)))?;
    Ok(Agreed {
        package,
        limits,
        newly_trusted: !trusted,
    })
}
