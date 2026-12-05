//! The engine all plugins share, and the checks a package passes before it runs.

use crate::bindings::{MarketDataPlugin, MarketDataPluginPre};
use crate::credentials::CredentialStore;
use crate::error::{HostError, LoadError};
use crate::net::{self, Gate, GateParts};
use crate::plugin::Plugin;
use crate::policy::HostPolicy;
use crate::sandbox::{Outside, Sandbox};
use apex_plugin::VerifiedPackage;
use apex_plugin_api::{api_compatible, host_api, is_loopback_host, Grant, PluginKind, Tier};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;
use wasmtime::component::{Component, HasSelf, Linker};
use wasmtime::{Config, Engine};

/// How often a running plugin is interrupted to look at the clock.
const TICK: Duration = Duration::from_millis(5);

/// What the host and its plugins share. It lives as long as any of them.
pub(crate) struct Runtime {
    pub engine: Engine,
    pub policy: HostPolicy,
    io: Option<tokio::runtime::Runtime>,
    stop: Arc<AtomicBool>,
    ticker: Option<JoinHandle<()>>,
}

impl Runtime {
    fn io(&self) -> &tokio::runtime::Handle {
        self.io
            .as_ref()
            .expect("the runtime is only taken on drop")
            .handle()
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(ticker) = self.ticker.take() {
            let _ = ticker.join();
        }
        // Not waited for, so that dropping inside another runtime is harmless.
        if let Some(io) = self.io.take() {
            io.shutdown_background();
        }
    }
}

pub struct Host {
    runtime: Arc<Runtime>,
    linker: Linker<Sandbox>,
}

fn setup(error: impl std::fmt::Display) -> HostError {
    HostError::Setup(error.to_string())
}

impl Host {
    pub fn new(policy: HostPolicy) -> Result<Self, HostError> {
        let mut config = Config::new();
        config.wasm_component_model(true);
        config.epoch_interruption(true);
        config.consume_fuel(policy.fuel_metering);
        let engine = Engine::new(&config).map_err(setup)?;
        let mut linker = Linker::new(&engine);
        MarketDataPlugin::add_to_linker::<_, HasSelf<_>>(&mut linker, |sandbox| sandbox)
            .map_err(setup)?;
        let io = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .thread_name("apex-plugin-io")
            .enable_all()
            .build()
            .map_err(setup)?;
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let (engine, stop) = (engine.clone(), stop.clone());
            std::thread::Builder::new()
                .name("apex-plugin-clock".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(TICK);
                        engine.increment_epoch();
                    }
                })
                .map_err(setup)?
        };
        Ok(Self {
            runtime: Arc::new(Runtime {
                engine,
                policy,
                io: Some(io),
                stop,
                ticker: Some(ticker),
            }),
            linker,
        })
    }

    /// Starts a verified package with what the user granted it.
    pub fn load(
        &self,
        package: &VerifiedPackage,
        grant: &Grant,
        credentials: Arc<dyn CredentialStore>,
    ) -> Result<Plugin, LoadError> {
        let manifest = package.manifest().clone();
        let policy = &self.runtime.policy;
        if manifest.tier != Tier::Wasm {
            return Err(LoadError::Tier(manifest.tier));
        }
        // Market data alone: in particular, nothing that could be asked to place an order.
        if let Some(kind) = manifest
            .kinds
            .iter()
            .find(|kind| **kind != PluginKind::MarketData)
        {
            return Err(LoadError::UnsupportedKind(*kind));
        }
        if !api_compatible(&host_api(), &manifest.api) {
            return Err(LoadError::Api {
                host: host_api(),
                plugin: manifest.api,
            });
        }
        let missing = grant.missing(&manifest);
        if !missing.is_empty() {
            return Err(LoadError::NotGranted(missing));
        }
        let network = manifest.permissions.network.clone();
        if !policy.allow_loopback && network.iter().any(|p| is_loopback_host(&p.host)) {
            return Err(LoadError::LoopbackNotAllowed);
        }
        let limits = manifest.limits.capped(&policy.ceiling);

        let component = Component::from_binary(&self.runtime.engine, package.component())
            .map_err(|e| LoadError::Compile(format!("{e:#}")))?;
        let link = |e: wasmtime::Error| LoadError::Link(format!("{e:#}"));
        let pre = self.linker.instantiate_pre(&component).map_err(link)?;
        let pre = MarketDataPluginPre::new(pre).map_err(link)?;

        let handles = manifest
            .permissions
            .credentials
            .iter()
            .filter(|c| grant.credentials.contains_key(&c.name))
            .cloned()
            .collect();
        let gate = Gate::new(GateParts {
            plugin: manifest.id.clone(),
            network,
            handles,
            store: credentials,
            limits,
            runtime: self.runtime.io().clone(),
            client: net::client(policy.allow_loopback).map_err(setup)?,
        });
        let outside = Outside {
            gate,
            logs: VecDeque::new(),
        };
        Plugin::start(
            self.runtime.clone(),
            pre,
            manifest,
            limits,
            Arc::new(Mutex::new(outside)),
        )
    }
}
