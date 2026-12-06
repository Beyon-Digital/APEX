//! Data plugins in the app: installing signed packages with the user's consent, keeping what was
//! granted, and running each enabled one as a market data feed.
//!
//! A plugin has no execution side here or anywhere: nothing in this module builds an execution
//! adapter, registers a broker or touches the order manager.
//!
//! Design: `docs/superpowers/specs/2026-12-06-phase6-app-wiring-design.md`.

mod consent;
mod credentials;
mod feed;
mod running;
mod store;
#[cfg(test)]
mod tests;
mod worker;

#[cfg(test)]
pub(crate) use consent::Trust;
pub(crate) use consent::{InstallRequest, PackagePreview};

use crate::activity;
use crate::vault::{Vault, VaultStatus};
use apex_core::application::market_data_aggregator::MarketDataAggregator;
use apex_core::domain::adapter::{
    AdapterCapabilities, FeedQuality, LiveOrderEntry, MarketDataCapability, Maturity,
    ShortingCapability,
};
use apex_plugin::package::Package;
use apex_plugin::PublicKey;
use apex_plugin_api::{Grant, Limits, Manifest, MIN_SECRET_BYTES};
use apex_plugin_host::{CredentialStore, Host, HostPolicy, NoCredentials};
use running::{interned, Names, Running};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;
use store::{Record, Registry, Store};
use worker::{Noted, Notes, Pace, Phase, Spec};

/// What every plugin feed id starts with. No built-in feed id holds a colon.
pub(crate) const FEED_PREFIX: &str = "plugin:";

const DEFAULT_POLL_SECONDS: u32 = 5;
const POLL_SECONDS: std::ops::RangeInclusive<u32> = 2..=3600;
const MOST_SETTINGS: usize = 16;
const LONGEST_SETTING: usize = 512;
const LONGEST_SECRET: usize = 4096;
/// Distinct refused requests of one plugin written to the audit trail in a run of the app.
const AUDITED_DENIALS: usize = 20;

pub(crate) fn feed_id(plugin_id: &str) -> String {
    format!("{FEED_PREFIX}{plugin_id}")
}

/// A plugin's name wherever it stands for a feed: it always says what it is.
fn label(name: &str) -> String {
    format!("{name} (plugin)")
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct CredentialView {
    pub name: String,
    pub description: String,
    pub fields: Vec<String>,
    pub hosts: Vec<String>,
    pub optional: bool,
    pub granted: bool,
    /// "none" | "set" | "needs_reentry". Values are never shown.
    pub stored: &'static str,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct DenialView {
    pub method: String,
    pub target: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct RejectedView {
    pub symbol: String,
    pub reason: String,
}

/// An installed plugin as it is now.
#[derive(Debug, Clone, Serialize)]
pub(crate) struct PluginView {
    pub id: String,
    pub feed_id: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    pub description: String,
    pub publisher_key: String,
    pub fingerprint: String,
    pub sha256: String,
    pub enabled: bool,
    /// "disabled" | "starting" | "idle" | "running" | "error" | "faulted" | "unusable"
    pub state: String,
    pub message: Option<String>,
    pub last_ok_at: Option<String>,
    pub symbols: Vec<String>,
    pub rejected: Vec<RejectedView>,
    pub faults: u64,
    pub requests: u64,
    pub denied: u64,
    pub denials: Vec<DenialView>,
    pub logs: Vec<String>,
    pub grant: Grant,
    pub limits: Limits,
    pub timeframes: Vec<String>,
    pub credentials: Vec<CredentialView>,
    pub settings: BTreeMap<String, String>,
    pub poll_seconds: u32,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct PluginList {
    pub plugins: Vec<PluginView>,
    pub vault_unlocked: bool,
    pub vault_initialized: bool,
    /// Why the list could not be read; nothing can be changed while it is set.
    pub problem: Option<String>,
}

/// What an installation did, for the audit trail.
pub(crate) struct Installed {
    pub view: PluginView,
    pub newly_trusted: bool,
    pub previous_version: Option<String>,
}

#[derive(Default, Clone, Copy)]
struct Options {
    loopback: bool,
    quick: bool,
}

type Audited = Arc<Mutex<HashMap<String, HashSet<(String, String, String)>>>>;

pub(crate) struct PluginService {
    store: Store,
    data_dir: PathBuf,
    vault: Arc<Vault>,
    aggregator: Arc<MarketDataAggregator>,
    /// An error means the file on disk could not be read; it is then never written.
    registry: Mutex<Result<Registry, String>>,
    options: Mutex<Options>,
    host: OnceLock<Result<Arc<Host>, String>>,
    running: Mutex<BTreeMap<String, Arc<Running>>>,
    /// One change at a time.
    changes: tokio::sync::Mutex<()>,
    audited: Audited,
}

/// Every update is a whole assignment, so a poisoned lock holds nothing half done.
fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn not_installed(id: &str) -> String {
    format!("No plugin {id} is installed.")
}

impl PluginService {
    pub fn open(data_dir: &Path, vault: Arc<Vault>, aggregator: Arc<MarketDataAggregator>) -> Self {
        let store = Store::new(data_dir);
        let registry = store.read();
        if let Err(error) = &registry {
            tracing::error!(%error, "plugins are not loaded");
        }
        Self {
            store,
            data_dir: data_dir.to_path_buf(),
            vault,
            aggregator,
            registry: Mutex::new(registry),
            options: Mutex::new(Options::default()),
            host: OnceLock::new(),
            running: Mutex::new(BTreeMap::new()),
            changes: tokio::sync::Mutex::new(()),
            audited: Audited::default(),
        }
    }

    /// Tests talk to servers on this machine, which the app that ships never lets a plugin do.
    #[cfg(test)]
    pub fn allow_local_hosts_and_poll_quickly(&self) {
        *held(&self.options) = Options {
            loopback: true,
            quick: true,
        };
        assert!(self.host.get().is_none(), "set before any plugin is run");
    }

    fn registry(&self) -> Result<Registry, String> {
        held(&self.registry).clone()
    }

    fn record(&self, id: &str) -> Result<Record, String> {
        self.registry()?
            .get(id)
            .cloned()
            .ok_or_else(|| not_installed(id))
    }

    fn save(&self, registry: Registry) -> Result<(), String> {
        self.store.write(&registry)?;
        *held(&self.registry) = Ok(registry);
        Ok(())
    }

    fn host(&self) -> Result<Arc<Host>, String> {
        let loopback = held(&self.options).loopback;
        self.host
            .get_or_init(|| {
                Host::new(HostPolicy {
                    allow_loopback: loopback,
                    ..HostPolicy::default()
                })
                .map(Arc::new)
                .map_err(|e| e.to_string())
            })
            .clone()
    }

    /// The manifest of an installed package, if its file is still sound.
    fn manifest(&self, record: &Record) -> Result<Manifest, String> {
        let bytes = self.store.read_package(&record.sha256)?;
        if apex_plugin::package::sha256_hex(&bytes) != record.sha256 {
            return Err("The installed package has been changed on disk.".into());
        }
        Package::read(&bytes)
            .and_then(|p| p.manifest())
            .map_err(|e| e.to_string())
    }

    fn credentials_for(&self, record: &Record, manifest: &Manifest) -> Arc<dyn CredentialStore> {
        let handles = manifest
            .permissions
            .credentials
            .iter()
            .filter_map(|declared| {
                let granted = record.grant.credentials.get(&declared.name);
                let hosts = credentials::bound_hosts(declared, granted)?;
                Some((declared.name.clone(), hosts))
            })
            .collect();
        Arc::new(credentials::VaultCredentials {
            vault: self.vault.clone(),
            plugin: record.id.clone(),
            namespace: credentials::namespace(&record.id, &record.key),
            handles,
        })
    }

    /// The credentials of an installed plugin, as its sandbox is given them.
    #[cfg(test)]
    pub fn credential_store(&self, id: &str) -> Option<Arc<dyn CredentialStore>> {
        let record = self.record(id).ok()?;
        let manifest = self.manifest(&record).ok()?;
        Some(self.credentials_for(&record, &manifest))
    }

    /// Everything the thread needs, from a package that still verifies and still asks for no
    /// more than was granted.
    fn spec(&self, record: &Record, feed: &'static str) -> Result<Spec, String> {
        let registry = self.registry()?;
        let bytes = self.store.read_package(&record.sha256)?;
        let package = consent::verify(&bytes, &registry, None)?;
        if package.sha256() != record.sha256
            || package.signer() != record.key
            || package.manifest().id != record.id
        {
            return Err("The installed package is not the one that was approved.".into());
        }
        let more = consent::raised(&record.limits, &consent::limits_of(package.manifest()));
        if !more.is_empty() {
            return Err(format!(
                "The package asks for more than was granted: {}.",
                more.join("; ")
            ));
        }
        let quick = held(&self.options).quick;
        Ok(Spec {
            feed_id: feed,
            host: self.host()?,
            credentials: self.credentials_for(record, package.manifest()),
            package,
            grant: record.grant.clone(),
            settings: record
                .settings
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            pace: Pace {
                every: if quick {
                    Duration::from_millis(150)
                } else {
                    Duration::from_secs(u64::from(record.poll_seconds))
                },
                quick,
            },
        })
    }

    fn notes(&self, id: &str, name: &str) -> Notes {
        let (data_dir, id, name) = (self.data_dir.clone(), id.to_string(), label(name));
        let audited = self.audited.clone();
        Arc::new(move |noted| match noted {
            Noted::Denied(denial) => {
                let key = (
                    denial.method.to_string(),
                    denial.target.clone(),
                    denial.reason.clone(),
                );
                {
                    let mut audited = held(&audited);
                    let seen = audited.entry(id.clone()).or_default();
                    if seen.len() >= AUDITED_DENIALS || !seen.insert(key) {
                        return;
                    }
                }
                activity::record_background(
                    &data_dir,
                    "plugin.denied",
                    &id,
                    &format!("Refused {name}: {} {}", denial.method, denial.target),
                    false,
                    Some(denial.reason),
                );
            }
            Noted::Stopped(why) => activity::record_background(
                &data_dir,
                "plugin.fault",
                &id,
                &format!("{name} was stopped after repeated faults"),
                false,
                Some(why),
            ),
        })
    }

    /// Starts a plugin and registers its feed. A plugin that cannot start is registered too, so
    /// that it says why wherever it was chosen.
    fn launch(&self, record: &Record) {
        self.halt(&record.id);
        let feed = interned(&feed_id(&record.id));
        let manifest = self.manifest(record).ok();
        let timeframes = manifest
            .as_ref()
            .and_then(|m| m.market_data.as_ref())
            .map(|m| m.timeframes.clone())
            .unwrap_or_default();
        let patience = Duration::from_millis(record.limits.call_timeout_ms)
            .saturating_mul(2)
            .saturating_add(Duration::from_secs(2));
        let names = Names {
            feed_id: feed,
            label: label(&record.name),
            timeframes,
            patience,
        };
        let spec = self.spec(record, feed);
        let running = Arc::new(Running::start(
            names,
            spec,
            self.notes(&record.id, &record.name),
        ));
        held(&self.running).insert(record.id.clone(), running.clone());
        self.aggregator
            .add_adapter(Arc::new(feed::PluginFeed(running)));
    }

    /// Takes a plugin's feed away, which withdraws its quotes and ends its thread.
    fn halt(&self, id: &str) {
        let running = held(&self.running).remove(id);
        if let Some(running) = running {
            self.aggregator.remove_adapter(running.feed_id);
        }
    }

    async fn resubscribe(&self) {
        if let Err(error) = self.aggregator.sync_subscriptions().await {
            tracing::warn!(%error, "could not subscribe symbols on the feeds");
        }
    }

    /// Starts every enabled plugin. Each compiles on its own thread, so this does not wait.
    pub async fn start(&self) {
        let _one = self.changes.lock().await;
        let Ok(registry) = self.registry() else {
            return;
        };
        for record in registry.plugins.iter().filter(|p| p.enabled) {
            self.launch(record);
        }
        self.resubscribe().await;
    }

    fn view_of(&self, record: &Record) -> PluginView {
        let manifest = self.manifest(record);
        let running = held(&self.running).get(&record.id).cloned();
        let status = running.as_ref().map(|r| r.status());
        let (state, message) = match &status {
            _ if !record.enabled => ("disabled", None),
            None => (
                "unusable",
                Some(
                    manifest
                        .as_ref()
                        .err()
                        .cloned()
                        .unwrap_or_else(|| "It was not started.".into()),
                ),
            ),
            Some(status) => match &status.phase {
                Phase::Failed(why) => ("unusable", Some(why.clone())),
                Phase::Faulted(why) => ("faulted", Some(why.clone())),
                Phase::Starting => ("starting", None),
                Phase::Ready => match &status.last_error {
                    Some(error) => ("error", Some(error.clone())),
                    None if status.symbols.is_empty() => ("idle", None),
                    None if status.last_ok.is_none() => ("starting", None),
                    None => ("running", None),
                },
            },
        };
        let namespace = credentials::namespace(&record.id, &record.key);
        let declared = manifest
            .as_ref()
            .map(|m| m.permissions.credentials.clone())
            .unwrap_or_default();
        let views = declared
            .iter()
            .map(|c| {
                let granted = record.grant.credentials.get(&c.name);
                let hosts = credentials::bound_hosts(c, granted);
                CredentialView {
                    name: c.name.clone(),
                    description: c.description.clone(),
                    fields: c.fields.clone(),
                    hosts: c.hosts.clone(),
                    optional: c.optional,
                    granted: granted.is_some(),
                    stored: credentials::state(&self.vault, &namespace, c, hosts.as_deref()),
                }
            })
            .collect();
        let status = status.unwrap_or_else(|| worker::Status::new(Phase::Starting));
        PluginView {
            id: record.id.clone(),
            feed_id: feed_id(&record.id),
            name: record.name.clone(),
            version: record.version.clone(),
            publisher: record.publisher.clone(),
            description: record.description.clone(),
            publisher_key: record.key.to_string(),
            fingerprint: consent::fingerprint(&record.key),
            sha256: record.sha256.clone(),
            enabled: record.enabled,
            state: state.into(),
            message,
            last_ok_at: status.last_ok.map(|at| at.to_rfc3339()),
            symbols: status.symbols.into_iter().collect(),
            rejected: status
                .rejected
                .into_iter()
                .map(|(symbol, reason)| RejectedView { symbol, reason })
                .collect(),
            faults: status.faults,
            requests: status.requests,
            denied: status.denied,
            denials: status
                .denials
                .into_iter()
                .map(|d| DenialView {
                    method: d.method.into(),
                    target: d.target,
                    reason: d.reason,
                })
                .collect(),
            logs: status.logs.into_iter().collect(),
            grant: record.grant.clone(),
            limits: record.limits,
            timeframes: manifest
                .ok()
                .and_then(|m| m.market_data)
                .map(|m| m.timeframes)
                .unwrap_or_default(),
            credentials: views,
            settings: record.settings.clone(),
            poll_seconds: record.poll_seconds,
            installed_at: record.installed_at.clone(),
            updated_at: record.updated_at.clone(),
        }
    }

    pub fn list(&self) -> PluginList {
        let status = self.vault.status();
        let (plugins, problem) = match self.registry() {
            Ok(registry) => (
                registry.plugins.iter().map(|r| self.view_of(r)).collect(),
                None,
            ),
            Err(problem) => (Vec::new(), Some(problem)),
        };
        PluginList {
            plugins,
            vault_unlocked: status == VaultStatus::Unlocked,
            vault_initialized: status != VaultStatus::Uninitialized,
            problem,
        }
    }

    pub fn inspect(&self, package: &str) -> Result<PackagePreview, String> {
        let registry = self.registry()?;
        let bytes = consent::decode(package)?;
        let loopback = held(&self.options).loopback;
        consent::preview(&bytes, &registry, loopback)
    }

    pub async fn install(&self, request: &InstallRequest) -> Result<Installed, String> {
        let _one = self.changes.lock().await;
        let mut registry = self.registry()?;
        let bytes = consent::decode(&request.package)?;
        let loopback = held(&self.options).loopback;
        let agreed = consent::agree(&bytes, request, &registry, loopback)?;

        // It has to start before anything is written. Compiling takes a while: not on a thread
        // that serves the interface.
        let host = self.host()?;
        let (package, grant) = (agreed.package.clone(), request.grant.clone());
        tokio::task::spawn_blocking(move || {
            host.load(&package, &grant, Arc::new(NoCredentials))
                .map(drop)
                .map_err(|e| format!("The plugin cannot be started, so it was not installed: {e}."))
        })
        .await
        .map_err(|e| format!("The plugin could not be checked: {e}"))??;

        let manifest = agreed.package.manifest();
        let sha256 = agreed.package.sha256().to_string();
        let key: PublicKey = agreed.package.signer();
        let previous = registry.get(&manifest.id).cloned();
        let record = Record {
            id: manifest.id.clone(),
            version: manifest.version.to_string(),
            name: manifest.name.clone(),
            description: manifest.description.clone(),
            publisher: manifest.publisher.clone(),
            key,
            sha256: sha256.clone(),
            enabled: previous.as_ref().is_none_or(|p| p.enabled),
            grant: request.grant.clone(),
            limits: agreed.limits,
            settings: previous
                .as_ref()
                .map(|p| p.settings.clone())
                .unwrap_or_default(),
            poll_seconds: previous
                .as_ref()
                .map_or(DEFAULT_POLL_SECONDS, |p| p.poll_seconds),
            installed_at: previous
                .as_ref()
                .map_or_else(now, |p| p.installed_at.clone()),
            updated_at: now(),
        };
        self.store.write_package(&sha256, &bytes)?;
        registry
            .publishers
            .entry(record.publisher.clone())
            .or_default()
            .insert(key);
        match registry.get_mut(&record.id) {
            Some(existing) => *existing = record.clone(),
            None => registry.plugins.push(record.clone()),
        }
        registry.forget_unused_keys();
        self.save(registry)?;
        if let Some(previous) = previous.as_ref().filter(|p| p.sha256 != sha256) {
            self.store.delete_package(&previous.sha256);
        }
        if record.enabled {
            self.launch(&record);
            self.resubscribe().await;
        }
        Ok(Installed {
            view: self.view_of(&record),
            newly_trusted: agreed.newly_trusted,
            previous_version: previous.map(|p| p.version),
        })
    }

    pub async fn set_enabled(&self, id: &str, enabled: bool) -> Result<PluginView, String> {
        let _one = self.changes.lock().await;
        let mut registry = self.registry()?;
        let record = registry.get_mut(id).ok_or_else(|| not_installed(id))?;
        record.enabled = enabled;
        record.updated_at = now();
        let record = record.clone();
        self.save(registry)?;
        if enabled {
            self.launch(&record);
            self.resubscribe().await;
        } else {
            self.halt(id);
        }
        Ok(self.view_of(&record))
    }

    /// Clears faults, or starts again a plugin that could not be started.
    pub async fn reset(&self, id: &str) -> Result<PluginView, String> {
        let _one = self.changes.lock().await;
        let record = self.record(id)?;
        if !record.enabled {
            return Err("Enable the plugin first.".into());
        }
        let running = held(&self.running).get(id).cloned();
        match running {
            Some(running) if !running.failed() => running.reset()?,
            _ => self.launch(&record),
        }
        self.resubscribe().await;
        Ok(self.view_of(&record))
    }

    pub async fn save_settings(
        &self,
        id: &str,
        poll_seconds: u32,
        settings: &BTreeMap<String, String>,
    ) -> Result<PluginView, String> {
        let _one = self.changes.lock().await;
        if !POLL_SECONDS.contains(&poll_seconds) {
            return Err(format!(
                "Ask every {} to {} seconds.",
                POLL_SECONDS.start(),
                POLL_SECONDS.end()
            ));
        }
        if settings.len() > MOST_SETTINGS {
            return Err(format!("At most {MOST_SETTINGS} settings."));
        }
        let name_ok = |k: &str| {
            (1..=32).contains(&k.len())
                && k.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        };
        for (key, value) in settings {
            if !name_ok(key) {
                return Err(format!(
                    "`{key}` is not a setting name: lower case letters, digits and _."
                ));
            }
            if value.len() > LONGEST_SETTING || value.chars().any(char::is_control) {
                return Err(format!(
                    "The value of {key} must be one line of at most {LONGEST_SETTING} bytes."
                ));
            }
        }
        let mut registry = self.registry()?;
        let record = registry.get_mut(id).ok_or_else(|| not_installed(id))?;
        record.poll_seconds = poll_seconds;
        record.settings = settings.clone();
        record.updated_at = now();
        let record = record.clone();
        self.save(registry)?;
        if record.enabled {
            self.launch(&record);
            self.resubscribe().await;
        }
        Ok(self.view_of(&record))
    }

    fn unlocked(&self, what: &str) -> Result<(), String> {
        match self.vault.status() {
            VaultStatus::Unlocked => Ok(()),
            VaultStatus::Locked => Err(format!("The vault is locked. Unlock it to {what}.")),
            VaultStatus::Uninitialized => Err(format!(
                "There is no credential vault yet. Create the vault to {what}."
            )),
        }
    }

    /// Stores every field of one granted credential. Returns the field names.
    pub async fn set_credential(
        &self,
        id: &str,
        handle: &str,
        values: &HashMap<String, String>,
    ) -> Result<Vec<String>, String> {
        let _one = self.changes.lock().await;
        let record = self.record(id)?;
        let manifest = self.manifest(&record)?;
        let declared = manifest
            .credential(handle)
            .ok_or_else(|| format!("The plugin has no credential {handle}."))?;
        let hosts = credentials::bound_hosts(declared, record.grant.credentials.get(handle))
            .ok_or_else(|| {
                format!(
                    "Credential {handle} was not granted. Install the package again to grant it."
                )
            })?;
        self.unlocked("store plugin credentials")?;
        if let Some(unknown) = values.keys().find(|k| !declared.fields.contains(k)) {
            return Err(format!(
                "`{unknown}` is not a field of credential {handle}."
            ));
        }
        for (field, value) in values {
            let length = value.trim().len();
            if !(MIN_SECRET_BYTES..=LONGEST_SECRET).contains(&length) {
                return Err(format!(
                    "{field} must be {MIN_SECRET_BYTES} to {LONGEST_SECRET} characters."
                ));
            }
        }
        if let Some(missing) = declared.fields.iter().find(|f| !values.contains_key(*f)) {
            return Err(format!("{missing} is missing."));
        }
        let namespace = credentials::namespace(&record.id, &record.key);
        for field in &declared.fields {
            let value = values.get(field).map(|v| v.trim()).unwrap_or_default();
            credentials::store(&self.vault, &namespace, handle, field, &hosts, value)?;
        }
        Ok(declared.fields.clone())
    }

    pub async fn clear_credential(&self, id: &str, handle: &str) -> Result<(), String> {
        let _one = self.changes.lock().await;
        let record = self.record(id)?;
        self.unlocked("remove plugin credentials")?;
        let namespace = credentials::namespace(&record.id, &record.key);
        let prefix = credentials::field_name(handle, "");
        for field in self.vault.secret_fields(&namespace)? {
            if field.starts_with(&prefix) {
                self.vault.delete_secret(&namespace, &field)?;
            }
        }
        Ok(())
    }

    /// Removes the package, the grant, the stored credentials, the trust in a key nothing else
    /// uses, and every choice of its feed.
    pub async fn remove(&self, id: &str) -> Result<PluginView, String> {
        let _one = self.changes.lock().await;
        let mut registry = self.registry()?;
        let record = registry.get(id).cloned().ok_or_else(|| not_installed(id))?;
        let namespace = credentials::namespace(&record.id, &record.key);
        let stored = !self.vault.secret_fields(&namespace)?.is_empty();
        if stored {
            self.unlocked("remove the plugin and its stored credentials")?;
        }
        let mut view = self.view_of(&record);
        registry.plugins.retain(|p| p.id != id);
        registry.forget_unused_keys();
        self.save(registry)?;
        self.halt(id);
        self.aggregator.forget_choices(&feed_id(id));
        if stored {
            self.vault.delete_adapter(&namespace)?;
        }
        self.store.delete_package(&record.sha256);
        view.enabled = false;
        Ok(view)
    }

    fn running_feed(&self, feed: &str) -> Option<Arc<Running>> {
        let id = feed.strip_prefix(FEED_PREFIX)?;
        held(&self.running).get(id).cloned()
    }

    /// The name of a plugin feed.
    pub fn feed_label(&self, feed: &str) -> Option<String> {
        self.running_feed(feed).map(|r| r.label.clone())
    }

    /// Why a plugin feed cannot be chosen for a symbol right now.
    pub fn unavailable_reason(&self, feed: &str, symbol: &str) -> Option<String> {
        let running = self.running_feed(feed)?;
        match running.status().phase {
            Phase::Faulted(_) => {
                Some("Stopped after repeated faults. Reset it under Settings > Market data.".into())
            }
            Phase::Failed(_) => Some("Cannot run. See Settings > Market data.".into()),
            _ => running
                .rejection(symbol)
                .map(|_| "The plugin does not know this symbol.".into()),
        }
    }

    /// The plugin that gives the history of a symbol: the one chosen for it, if it has the
    /// timeframe.
    pub fn history_source(&self, symbol: &str, timeframe: &str) -> Option<Arc<Running>> {
        let chosen = self.aggregator.pinned_only_choice(symbol)?;
        self.running_feed(&chosen)
            .filter(|r| r.timeframes.iter().any(|t| t == timeframe))
    }

    /// Each enabled plugin as an adapter: market data, and never orders.
    pub fn capabilities(&self) -> Vec<AdapterCapabilities> {
        let running = held(&self.running);
        running
            .values()
            .map(|r| AdapterCapabilities {
                id: r.feed_id.into(),
                display_name: r.label.clone(),
                short_name: "PL".into(),
                maturity: Maturity::Experimental,
                asset_classes: Vec::new(),
                configurable: false,
                market_data: Some(MarketDataCapability {
                    feed_id: r.feed_id.into(),
                    feed_name: r.label.clone(),
                    quality: FeedQuality::Plugin,
                    depth: false,
                }),
                execution: None,
                shorting: ShortingCapability {
                    supported: false,
                    enabled: false,
                },
                live_order_entry: LiveOrderEntry {
                    allowed: false,
                    blocked_reason: Some(format!(
                        "Live orders are disabled for {}: plugins supply data and take no orders.",
                        r.label
                    )),
                },
            })
            .collect()
    }
}
