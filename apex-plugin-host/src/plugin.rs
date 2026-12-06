//! A running plugin: one instance at a time, replaced after a fault.

use crate::bindings::exports::apex::plugin::market_data as contract;
use crate::bindings::{MarketDataPlugin, MarketDataPluginPre};
use crate::error::{Failure, Fault, LoadError, PluginError};
use crate::host::Runtime;
use crate::market::{self, Bar};
use crate::net::Denial;
use crate::sandbox::{lock, Limiter, Sandbox, Shared};
use apex_md::{Clock, MdEvent, MonotonicClock};
use apex_plugin_api::{Limits, Manifest};
use apex_refdata::InstrumentId;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wasmtime::{Store, Trap, UpdateDeadline};

const MAX_SUBSCRIPTIONS: usize = 10_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub calls: u64,
    pub faults: u64,
    /// Instances built, the first one included.
    pub instances: u64,
    /// Requests that were sent.
    pub http_requests: u64,
    /// Requests refused by permissions or the rules of the host.
    pub denied_requests: u64,
    /// Fuel the last call used, when fuel is counted.
    pub last_fuel: u64,
    /// Size of the instance's linear memories.
    pub memory_bytes: u64,
}

struct Instance {
    store: Store<Sandbox>,
    exports: MarketDataPlugin,
}

type Answer<T> = wasmtime::Result<Result<T, contract::Failure>>;

pub struct Plugin {
    runtime: Arc<Runtime>,
    pre: MarketDataPluginPre<Sandbox>,
    manifest: Manifest,
    limits: Limits,
    shared: Shared,
    instance: Option<Instance>,
    /// What a new instance is told, as the last one was.
    settings: Option<Vec<contract::Setting>>,
    subscriptions: BTreeMap<u32, String>,
    faults_in_a_row: u32,
    stats: Stats,
    clock: MonotonicClock,
}

impl Plugin {
    pub(crate) fn start(
        runtime: Arc<Runtime>,
        pre: MarketDataPluginPre<Sandbox>,
        manifest: Manifest,
        limits: Limits,
        shared: Shared,
    ) -> Result<Self, LoadError> {
        let mut plugin = Self {
            runtime,
            pre,
            manifest,
            limits,
            shared,
            instance: None,
            settings: None,
            subscriptions: BTreeMap::new(),
            faults_in_a_row: 0,
            stats: Stats::default(),
            clock: MonotonicClock::new(),
        };
        let instance = plugin.instantiate().map_err(LoadError::Start)?;
        plugin.instance = Some(instance);
        Ok(plugin)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// What the plugin actually gets, after the host's ceiling.
    pub fn limits(&self) -> Limits {
        self.limits
    }

    pub fn stats(&self) -> Stats {
        let outside = lock(&self.shared);
        Stats {
            http_requests: outside.gate.sent,
            denied_requests: outside.gate.denied,
            memory_bytes: self
                .instance
                .as_ref()
                .map_or(0, |i| i.store.data().limiter.used as u64),
            ..self.stats
        }
    }

    /// The requests refused since the last time they were taken; the oldest are dropped first.
    pub fn take_denials(&mut self) -> Vec<Denial> {
        lock(&self.shared).gate.denials.drain(..).collect()
    }

    /// The lines logged since the last time they were taken; the oldest are dropped first.
    pub fn take_logs(&mut self) -> Vec<LogLine> {
        lock(&self.shared).logs.drain(..).collect()
    }

    pub fn is_disabled(&self) -> bool {
        self.faults_in_a_row >= self.runtime.policy.max_faults
    }

    /// Enables a disabled plugin again, as the user asked.
    pub fn reset(&mut self) {
        self.faults_in_a_row = 0;
    }

    fn timeout(&self) -> Duration {
        Duration::from_millis(self.limits.call_timeout_ms)
    }

    /// Runs guest code with a fresh budget of fuel, time and requests.
    fn metered<T>(
        &mut self,
        store: &mut Store<Sandbox>,
        run: impl FnOnce(&mut Store<Sandbox>) -> wasmtime::Result<T>,
    ) -> Result<T, Fault> {
        let deadline = Instant::now() + self.timeout();
        lock(&self.shared).gate.begin_call(deadline);
        store.data_mut().limiter.refused = false;
        let fuel = self.limits.fuel_per_call;
        let counted = self.runtime.policy.fuel_metering;
        if counted {
            store
                .set_fuel(fuel)
                .map_err(|e| Fault::Trap(e.to_string()))?;
        }
        // The clock is looked at every tick, so a late tick does not stretch the deadline.
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(move |_| {
            if Instant::now() >= deadline {
                Err(Trap::Interrupt.into())
            } else {
                Ok(UpdateDeadline::Continue(1))
            }
        });
        let result = run(store);
        if counted {
            self.stats.last_fuel = fuel.saturating_sub(store.get_fuel().unwrap_or(0));
        }
        // A call that waited on the host past its deadline has not met it either.
        let late = Instant::now() >= deadline;
        match result {
            Ok(_) if late => Err(Fault::Timeout),
            Ok(value) => Ok(value),
            Err(error) => Err(classify(&error, store.data().limiter.refused, late)),
        }
    }

    fn instantiate(&mut self) -> Result<Instance, Fault> {
        let sandbox = Sandbox {
            limiter: Limiter::new(self.limits.memory_bytes),
            shared: self.shared.clone(),
        };
        let mut store = Store::new(&self.runtime.engine, sandbox);
        store.limiter(|sandbox| &mut sandbox.limiter);
        store.set_hostcall_fuel(self.runtime.policy.transfer_bytes);
        let pre = self.pre.clone();
        let exports = self.metered(&mut store, |store| pre.instantiate(store))?;
        self.stats.instances += 1;
        Ok(Instance { store, exports })
    }

    fn call<T>(
        &mut self,
        instance: &mut Instance,
        run: impl FnOnce(&contract::Guest, &mut Store<Sandbox>) -> Answer<T>,
    ) -> Result<T, PluginError> {
        let Instance { store, exports } = instance;
        let guest = exports.apex_plugin_market_data();
        self.metered(store, |store| run(guest, store))
            .map_err(PluginError::Fault)?
            .map_err(|failure| PluginError::Plugin(said(failure)))
    }

    /// A new instance, told what the one before it was told.
    fn revive(&mut self) -> Result<Instance, PluginError> {
        let mut instance = self.instantiate().map_err(PluginError::Fault)?;
        if let Some(settings) = self.settings.clone() {
            self.call(&mut instance, |guest, store| {
                guest.call_configure(store, &settings)
            })?;
        }
        if !self.subscriptions.is_empty() {
            let all: Vec<contract::Subscription> = self
                .subscriptions
                .iter()
                .map(|(instrument, symbol)| contract::Subscription {
                    instrument: *instrument,
                    symbol: symbol.clone(),
                })
                .collect();
            self.call(&mut instance, |guest, store| {
                guest.call_subscribe(store, &all)
            })?;
        }
        Ok(instance)
    }

    /// One call of the contract, its result checked before it counts as a success.
    fn run<R, T>(
        &mut self,
        run: impl FnOnce(&contract::Guest, &mut Store<Sandbox>) -> Answer<R>,
        check: impl FnOnce(&mut Self, R) -> Result<T, String>,
    ) -> Result<T, PluginError> {
        if self.is_disabled() {
            return Err(PluginError::Disabled);
        }
        self.stats.calls += 1;
        let mut instance = match self.instance.take() {
            Some(instance) => instance,
            None => match self.revive() {
                Ok(instance) => instance,
                Err(error) => {
                    if matches!(error, PluginError::Fault(_)) {
                        self.count_fault();
                    }
                    return Err(error);
                }
            },
        };
        let answer = self.call(&mut instance, run);
        if matches!(answer, Err(PluginError::Fault(_))) {
            // The instance cannot be entered again, and its state cannot be trusted.
            self.count_fault();
            return Err(answer.err().unwrap_or(PluginError::Disabled));
        }
        self.instance = Some(instance);
        match answer {
            Ok(value) => match check(self, value) {
                Ok(checked) => {
                    self.faults_in_a_row = 0;
                    Ok(checked)
                }
                Err(broken) => {
                    self.count_fault();
                    Err(PluginError::Contract(broken))
                }
            },
            Err(refused) => {
                self.faults_in_a_row = 0;
                Err(refused)
            }
        }
    }

    fn count_fault(&mut self) {
        self.stats.faults += 1;
        self.faults_in_a_row = self.faults_in_a_row.saturating_add(1);
    }

    fn events(&mut self, list: Vec<contract::Event>) -> Result<Vec<MdEvent>, String> {
        market::events(
            list,
            &self.subscriptions,
            self.limits.events_per_call,
            self.clock.now_ns(),
        )
    }

    pub fn configure(&mut self, settings: &[(&str, &str)]) -> Result<(), PluginError> {
        let settings: Vec<contract::Setting> = settings
            .iter()
            .map(|(key, value)| contract::Setting {
                key: (*key).to_owned(),
                value: (*value).to_owned(),
            })
            .collect();
        let sent = settings.clone();
        self.run(
            move |guest, store| guest.call_configure(store, &sent),
            |plugin, ()| {
                plugin.settings = Some(settings);
                Ok(())
            },
        )
    }

    /// Instrument ids are the caller's; each may be subscribed once.
    pub fn subscribe(&mut self, subscriptions: &[(InstrumentId, &str)]) -> Result<(), PluginError> {
        let mut added = BTreeMap::new();
        for (instrument, symbol) in subscriptions {
            if self.subscriptions.contains_key(&instrument.0)
                || added.insert(instrument.0, (*symbol).to_owned()).is_some()
            {
                return Err(PluginError::Request(format!(
                    "instrument {} is already subscribed",
                    instrument.0
                )));
            }
        }
        if self.subscriptions.len() + added.len() > MAX_SUBSCRIPTIONS {
            return Err(PluginError::Request("too many subscriptions".into()));
        }
        let sent: Vec<contract::Subscription> = subscriptions
            .iter()
            .map(|(instrument, symbol)| contract::Subscription {
                instrument: instrument.0,
                symbol: (*symbol).to_owned(),
            })
            .collect();
        self.run(
            move |guest, store| guest.call_subscribe(store, &sent),
            |plugin, ()| {
                plugin.subscriptions.extend(added);
                Ok(())
            },
        )
    }

    fn subscribed(&self, instruments: &[InstrumentId]) -> Result<Vec<u32>, PluginError> {
        instruments
            .iter()
            .map(|instrument| {
                self.subscriptions
                    .contains_key(&instrument.0)
                    .then_some(instrument.0)
                    .ok_or_else(|| {
                        PluginError::Request(format!(
                            "instrument {} is not subscribed",
                            instrument.0
                        ))
                    })
            })
            .collect()
    }

    pub fn unsubscribe(&mut self, instruments: &[InstrumentId]) -> Result<(), PluginError> {
        let ids = self.subscribed(instruments)?;
        let sent = ids.clone();
        self.run(
            move |guest, store| guest.call_unsubscribe(store, &sent),
            |plugin, ()| {
                for id in ids {
                    plugin.subscriptions.remove(&id);
                }
                Ok(())
            },
        )
    }

    pub fn snapshot(&mut self, instruments: &[InstrumentId]) -> Result<Vec<MdEvent>, PluginError> {
        let ids = self.subscribed(instruments)?;
        self.run(
            move |guest, store| guest.call_snapshot(store, &ids),
            Self::events,
        )
    }

    pub fn poll(&mut self) -> Result<Vec<MdEvent>, PluginError> {
        self.run(|guest, store| guest.call_poll(store), Self::events)
    }

    /// One frame of a stream the caller owns.
    pub fn decode(&mut self, frame: &[u8]) -> Result<Vec<MdEvent>, PluginError> {
        self.run(|guest, store| guest.call_decode(store, frame), Self::events)
    }

    pub fn history(
        &mut self,
        symbol: &str,
        timeframe: &str,
        from_ms: i64,
        to_ms: i64,
    ) -> Result<Vec<Bar>, PluginError> {
        if from_ms > to_ms {
            return Err(PluginError::Request(
                "the range ends before it starts".into(),
            ));
        }
        self.run(
            |guest, store| guest.call_history(store, symbol, timeframe, from_ms, to_ms),
            |plugin, bars| market::bars(bars, plugin.limits.events_per_call),
        )
    }
}

fn said(failure: contract::Failure) -> Failure {
    let short = |mut message: String| {
        let mut end = message.len().min(1024);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message
    };
    match failure {
        contract::Failure::Config(m) => Failure::Config(short(m)),
        contract::Failure::UnknownSymbol(m) => Failure::UnknownSymbol(short(m)),
        contract::Failure::Unsupported(m) => Failure::Unsupported(short(m)),
        contract::Failure::Upstream(m) => Failure::Upstream(short(m)),
        contract::Failure::InvalidData(m) => Failure::InvalidData(short(m)),
    }
}

fn classify(error: &wasmtime::Error, memory_refused: bool, late: bool) -> Fault {
    match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => Fault::OutOfFuel,
        Some(Trap::Interrupt) => Fault::Timeout,
        // A refused allocation usually ends in the guest aborting.
        _ if memory_refused => Fault::Memory,
        _ if late => Fault::Timeout,
        Some(trap) => Fault::Trap(trap.to_string()),
        None => Fault::Trap(error.root_cause().to_string()),
    }
}
