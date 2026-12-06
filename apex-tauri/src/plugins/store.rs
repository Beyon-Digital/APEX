//! What is kept about installed plugins: trusted publisher keys, grants, limits and settings in
//! `registry.json`, and each package under its own hash. Credential values are not here; they are
//! in the vault.

use apex_plugin::PublicKey;
use apex_plugin_api::{Grant, Limits};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const FORMAT: u32 = 1;

/// One installed plugin.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Record {
    pub id: String,
    pub version: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub publisher: String,
    /// The key that signed the installed package.
    pub key: PublicKey,
    pub sha256: String,
    pub enabled: bool,
    /// Exactly what the user granted.
    pub grant: Grant,
    /// The limits shown when it was granted.
    pub limits: Limits,
    #[serde(default)]
    pub settings: BTreeMap<String, String>,
    pub poll_seconds: u32,
    pub installed_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Registry {
    format: u32,
    /// Publisher id to the keys the user trusts for it.
    pub publishers: BTreeMap<String, BTreeSet<PublicKey>>,
    pub plugins: Vec<Record>,
}

impl Default for Registry {
    fn default() -> Self {
        Self {
            format: FORMAT,
            publishers: BTreeMap::new(),
            plugins: Vec::new(),
        }
    }
}

impl Registry {
    pub fn get(&self, id: &str) -> Option<&Record> {
        self.plugins.iter().find(|p| p.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Record> {
        self.plugins.iter_mut().find(|p| p.id == id)
    }

    pub fn trusts(&self, publisher: &str, key: &PublicKey) -> bool {
        self.publishers
            .get(publisher)
            .is_some_and(|keys| keys.contains(key))
    }

    /// Forgets the trust in every key no installed plugin of its publisher was signed with.
    pub fn forget_unused_keys(&mut self) {
        let used: BTreeSet<(&str, PublicKey)> = self
            .plugins
            .iter()
            .map(|p| (p.publisher.as_str(), p.key))
            .collect();
        for (publisher, keys) in &mut self.publishers {
            keys.retain(|key| used.contains(&(publisher.as_str(), *key)));
        }
        self.publishers.retain(|_, keys| !keys.is_empty());
    }
}

/// The folder the plugins are kept in.
pub(crate) struct Store {
    dir: PathBuf,
}

impl Store {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("plugins"),
        }
    }

    fn registry_path(&self) -> PathBuf {
        self.dir.join("registry.json")
    }

    pub fn package_path(&self, sha256: &str) -> PathBuf {
        self.dir.join("packages").join(format!("{sha256}.apexplug"))
    }

    /// An empty registry when nothing was ever installed. An unreadable one is an error and is
    /// left alone.
    pub fn read(&self) -> Result<Registry, String> {
        let path = self.registry_path();
        let unreadable = |reason: String| {
            format!(
                "The list of installed plugins cannot be read ({reason}). No plugin is loaded and nothing is changed. The file is {}.",
                path.display()
            )
        };
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Registry::default()),
            Err(e) => return Err(unreadable(e.to_string())),
        };
        let registry: Registry =
            serde_json::from_str(&text).map_err(|e| unreadable(e.to_string()))?;
        if registry.format != FORMAT {
            return Err(unreadable(format!(
                "format {} is not supported",
                registry.format
            )));
        }
        // The hash names a file, so it has to be one.
        let hex = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if let Some(bad) = registry.plugins.iter().find(|p| !hex(&p.sha256)) {
            return Err(unreadable(format!("{} has no usable package hash", bad.id)));
        }
        Ok(registry)
    }

    pub fn write(&self, registry: &Registry) -> Result<(), String> {
        let text = serde_json::to_string_pretty(registry).map_err(|e| e.to_string())?;
        write_atomically(&self.registry_path(), text.as_bytes())
    }

    pub fn write_package(&self, sha256: &str, bytes: &[u8]) -> Result<(), String> {
        write_atomically(&self.package_path(sha256), bytes)
    }

    pub fn read_package(&self, sha256: &str) -> Result<Vec<u8>, String> {
        let path = self.package_path(sha256);
        let size = std::fs::metadata(&path)
            .map_err(|e| format!("The installed package cannot be read: {e}"))?
            .len();
        if size > apex_plugin::package::MAX_PACKAGE_BYTES as u64 {
            return Err("The installed package is larger than a package may be".into());
        }
        std::fs::read(&path).map_err(|e| format!("The installed package cannot be read: {e}"))
    }

    pub fn delete_package(&self, sha256: &str) {
        if let Err(error) = std::fs::remove_file(self.package_path(sha256)) {
            if error.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(%error, "could not delete a plugin package");
            }
        }
    }
}

/// Written beside the target and renamed over it, so a reader finds the old file or the new one.
fn write_atomically(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let failed = |e: std::io::Error| format!("Could not write {}: {e}", path.display());
    let dir = path.parent().ok_or_else(|| "no folder".to_string())?;
    std::fs::create_dir_all(dir).map_err(failed)?;
    let temporary = path.with_extension("new");
    let mut file = std::fs::File::create(&temporary).map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.sync_all().map_err(failed)?;
    drop(file);
    std::fs::rename(&temporary, path).map_err(failed)
}
