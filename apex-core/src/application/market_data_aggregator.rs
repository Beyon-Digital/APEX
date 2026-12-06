use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::Result;
use dashmap::DashMap;
use tokio::sync::Mutex;
use tracing::{info, info_span, warn};

use crate::application::data_quality::DataQualityChecker;
use crate::bus::message_bus::{BusMessage, MessageBus, Topic};
use crate::domain::models::*;
use crate::ports::market_data::AdapterHealth;
use crate::ports::market_data::MarketDataPort;
use crate::ports::storage::StoragePort;

/// One selectable data feed for a symbol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedOption {
    pub adapter_id: String,
    /// The feed covers this symbol's instrument namespace.
    pub supports: bool,
    /// The feed is connected and able to stream (for example, authenticated).
    pub ready: bool,
}

/// How long a feed keeps a symbol after its last tick before lower-priority
/// feeds may take over again.
const SOURCE_HOLD: Duration = Duration::from_secs(20);

/// A feed the user pinned keeps its symbol through slower polls and short outages.
const PINNED_HOLD: Duration = Duration::from_secs(60);

/// Decide whether a tick from a feed of `priority` may update `symbol`.
/// A higher-priority feed that ticked within [`SOURCE_HOLD`] blocks lower ones.
fn claim_symbol(
    owners: &DashMap<String, (u8, std::time::Instant)>,
    symbol: &str,
    priority: u8,
) -> bool {
    let now = std::time::Instant::now();
    let mut entry = owners.entry(symbol.to_string()).or_insert((priority, now));
    let (owner_priority, last_seen) = *entry;
    let hold = if owner_priority == u8::MAX {
        PINNED_HOLD
    } else {
        SOURCE_HOLD
    };
    if owner_priority > priority && now.duration_since(last_seen) < hold {
        return false;
    }
    *entry = (priority, now);
    true
}

/// Market Data Aggregator — the system's sensory cortex
pub struct MarketDataAggregator {
    adapters: RwLock<Vec<Arc<dyn MarketDataPort>>>,
    /// Every symbol ever passed to `start`, so adapters registered later
    /// can be brought up to date via `sync_subscriptions`.
    requested_symbols: Arc<RwLock<Vec<Symbol>>>,
    bus: Arc<MessageBus>,
    storage: Option<Arc<dyn StoragePort>>,
    quote_cache: Arc<DashMap<String, Quote>>,
    /// Aged market closes for display only; never published or used to fill orders.
    reference_quote_cache: Arc<DashMap<String, Quote>>,
    tick_buffer: Arc<Mutex<Vec<Tick>>>,
    /// Off unless asked for: see [`set_persist_ticks`](Self::set_persist_ticks).
    persist_ticks: bool,
    symbol_map: HashMap<String, String>,
    /// Symbols each adapter is already streaming — repeat `start` calls only
    /// forward the delta so adapters don't stack duplicate sockets/pollers.
    subscribed_symbols: Arc<DashMap<String, HashSet<String>>>,
    flush_task_started: Arc<AtomicBool>,
    /// Highest-priority feed seen per symbol and when, so a delayed fallback
    /// feed cannot overwrite quotes from a live broker feed.
    source_priority: Arc<DashMap<String, (u8, std::time::Instant)>>,
    /// User's chosen feed per symbol (adapter id). Absent = automatic.
    provider_overrides: Arc<DashMap<String, String>>,
    /// The feed that most recently supplied each symbol's quote.
    symbol_sources: Arc<DashMap<String, String>>,
    /// Symbols that should currently flow. A stream that cannot be stopped keeps
    /// delivering ticks after an unsubscribe; ticks for inactive symbols are dropped.
    active_symbols: Arc<DashMap<String, ()>>,
    /// Bumped whenever an adapter id is (re)registered so a dying stream task can
    /// tell it belongs to a replaced adapter and must not touch the new one's state.
    adapter_generation: Arc<DashMap<String, u64>>,
    generation_counter: Arc<std::sync::atomic::AtomicU64>,
    data_quality_checker: Arc<DataQualityChecker>,
    /// Registered feeds that serve a symbol only when chosen for it.
    pinned_only: Arc<DashMap<String, ()>>,
    /// Held to read while such a feed's tick is applied, and to write while a choice or a
    /// registration changes, so that no tick of one lands after it was withdrawn.
    choice_gate: Arc<RwLock<()>>,
}

impl MarketDataAggregator {
    /// Create a new Market Data Aggregator
    pub fn new(bus: Arc<MessageBus>) -> Self {
        Self {
            adapters: RwLock::new(Vec::new()),
            requested_symbols: Arc::new(RwLock::new(Vec::new())),
            bus,
            storage: None,
            quote_cache: Arc::new(DashMap::new()),
            reference_quote_cache: Arc::new(DashMap::new()),
            tick_buffer: Arc::new(Mutex::new(Vec::new())),
            persist_ticks: false,
            symbol_map: HashMap::new(),
            subscribed_symbols: Arc::new(DashMap::new()),
            flush_task_started: Arc::new(AtomicBool::new(false)),
            source_priority: Arc::new(DashMap::new()),
            provider_overrides: Arc::new(DashMap::new()),
            symbol_sources: Arc::new(DashMap::new()),
            active_symbols: Arc::new(DashMap::new()),
            adapter_generation: Arc::new(DashMap::new()),
            generation_counter: Arc::new(std::sync::atomic::AtomicU64::new(1)),
            data_quality_checker: Arc::new(DataQualityChecker::new()),
            pinned_only: Arc::new(DashMap::new()),
            choice_gate: Arc::new(RwLock::new(())),
        }
    }

    /// Add a market data adapter. Replaces any adapter with the same id.
    /// Safe to call while the aggregator is running; follow with
    /// `sync_subscriptions` to stream already-requested symbols from it.
    pub fn add_adapter(&self, adapter: Arc<dyn MarketDataPort>) {
        info!("Registering market data adapter: {}", adapter.adapter_id());
        let id = adapter.adapter_id().to_string();
        let _choosing = self.choice_gate.write().expect("choice gate poisoned");
        if adapter.pinned_only() {
            self.pinned_only.insert(id.clone(), ());
        } else {
            self.pinned_only.remove(&id);
        }
        let mut adapters = self.adapters.write().expect("adapters lock poisoned");
        adapters.retain(|existing| existing.adapter_id() != id);
        // A replaced adapter starts with a clean subscription slate.
        self.subscribed_symbols.remove(&id);
        let generation = self.generation_counter.fetch_add(1, Ordering::SeqCst);
        self.adapter_generation.insert(id.clone(), generation);
        adapters.push(adapter);
    }

    /// Remove an adapter by id, returning it so the caller can shut it down.
    pub fn remove_adapter(&self, adapter_id: &str) -> Option<Arc<dyn MarketDataPort>> {
        let choosing = self.choice_gate.write().expect("choice gate poisoned");
        let mut adapters = self.adapters.write().expect("adapters lock poisoned");
        let index = adapters
            .iter()
            .position(|adapter| adapter.adapter_id() == adapter_id)?;
        self.subscribed_symbols.remove(adapter_id);
        self.adapter_generation.remove(adapter_id);
        info!("Removed market data adapter: {adapter_id}");
        let removed = adapters.remove(index);
        drop(adapters);
        if self.pinned_only.remove(adapter_id).is_some() {
            let sources = self
                .symbol_sources
                .iter()
                .filter(|source| source.value() == adapter_id)
                .map(|source| source.key().clone());
            let choices = self
                .provider_overrides
                .iter()
                .filter(|choice| choice.value() == adapter_id)
                .map(|choice| choice.key().clone());
            let sent: HashSet<String> = sources.chain(choices).collect();
            for symbol in sent {
                self.withdraw(&symbol);
            }
        }
        drop(choosing);
        // Stop its background tasks and drop its credentials.
        removed.shutdown();
        Some(removed)
    }

    /// Re-run `start` for every symbol requested so far (idempotent per adapter).
    pub async fn sync_subscriptions(&self) -> Result<()> {
        let symbols = self.requested_symbols();
        if symbols.is_empty() {
            return Ok(());
        }
        self.start(&symbols).await
    }

    /// Pin `symbol` to one feed (by adapter id), or `None` to return to automatic.
    pub fn set_provider_override(&self, symbol: &str, adapter_id: Option<&str>) {
        let _choosing = self.choice_gate.write().expect("choice gate poisoned");
        // A change to or from a pinned-only feed starts the symbol afresh: nothing it sent may
        // outlive the choice, and nothing of another source may be read as part of its quote.
        let before = self.provider_override(symbol);
        if before.as_deref() != adapter_id {
            let involved =
                |id: Option<&str>| id.is_some_and(|id| self.pinned_only.contains_key(id));
            let source = self.quote_source(symbol);
            if involved(before.as_deref()) || involved(adapter_id) || involved(source.as_deref()) {
                self.withdraw(symbol);
            }
        }
        match adapter_id {
            Some(id) => {
                self.provider_overrides
                    .insert(symbol.to_string(), id.to_string());
            }
            None => {
                self.provider_overrides.remove(symbol);
            }
        }
        // Let the new choice take effect right away instead of waiting out the hold.
        self.source_priority.remove(symbol);
    }

    /// Forgets every quote held for a symbol and tells the readers of the quote topic.
    fn withdraw(&self, symbol: &str) {
        let held = self.quote_cache.remove(symbol).is_some()
            | self.reference_quote_cache.remove(symbol).is_some()
            | self.symbol_sources.remove(symbol).is_some();
        self.source_priority.remove(symbol);
        if held {
            self.bus.publish(
                Topic::Quote(symbol.to_string()),
                BusMessage::QuoteWithdrawn(Symbol(symbol.to_string())),
            );
        }
    }

    /// Returns every symbol pinned to a feed to automatic selection, as when the feed is
    /// removed for good.
    pub fn forget_choices(&self, adapter_id: &str) {
        let chosen: Vec<String> = self
            .provider_overrides
            .iter()
            .filter(|choice| choice.value() == adapter_id)
            .map(|choice| choice.key().clone())
            .collect();
        for symbol in chosen {
            self.set_provider_override(&symbol, None);
        }
    }

    /// The pinned-only feed the user chose for `symbol`, if that feed is registered.
    pub fn pinned_only_choice(&self, symbol: &str) -> Option<String> {
        self.provider_override(symbol)
            .filter(|id| self.pinned_only.contains_key(id))
    }

    /// The cached quote, unless a pinned-only feed was chosen for the symbol: the price a live
    /// order may be valued from.
    pub fn verified_quote(&self, symbol: &str) -> Option<Quote> {
        let _reading = self.choice_gate.read().expect("choice gate poisoned");
        match self.pinned_only_choice(symbol) {
            Some(_) => None,
            None => self.get_cached_quote(symbol),
        }
    }

    /// Takes back from each pinned-only feed the symbols no longer chosen for it.
    async fn release_unchosen(&self) {
        let adapters: Vec<Arc<dyn MarketDataPort>> = self
            .adapters
            .read()
            .expect("adapters lock poisoned")
            .clone();
        for adapter in adapters.iter().filter(|a| a.pinned_only()) {
            let id = adapter.adapter_id();
            let released: Vec<Symbol> = match self.subscribed_symbols.get_mut(id) {
                Some(mut known) => {
                    let gone: Vec<String> = known
                        .iter()
                        .filter(|symbol| self.provider_override(symbol).as_deref() != Some(id))
                        .cloned()
                        .collect();
                    gone.into_iter()
                        .filter(|symbol| known.remove(symbol))
                        .map(Symbol)
                        .collect()
                }
                None => continue,
            };
            if released.is_empty() {
                continue;
            }
            if let Err(error) = adapter.unsubscribe(&released).await {
                warn!(adapter = %id, %error, "Unsubscribe failed");
            }
        }
    }

    /// The feed pinned for `symbol`, if any.
    pub fn provider_override(&self, symbol: &str) -> Option<String> {
        self.provider_overrides.get(symbol).map(|v| v.clone())
    }

    /// The feed currently supplying `symbol`'s quotes.
    pub fn quote_source(&self, symbol: &str) -> Option<String> {
        self.symbol_sources.get(symbol).map(|v| v.clone())
    }

    /// Every registered feed with whether it can serve `symbol` right now.
    pub fn feed_options(&self, symbol: &Symbol) -> Vec<FeedOption> {
        self.adapters
            .read()
            .expect("adapters lock poisoned")
            .iter()
            .map(|adapter| FeedOption {
                adapter_id: adapter.adapter_id().to_string(),
                supports: adapter.supports_symbol(symbol),
                ready: adapter.subscription_ready(),
            })
            .collect()
    }

    /// Stop tracking symbols: they are no longer re-subscribed on new adapters and
    /// polling adapters stop fetching them. `keep` lists symbols other consumers
    /// still need (strategy sessions, alerts, automations); those are left running.
    /// Feeds whose streams cannot be stopped stay marked as subscribed (so adding
    /// the symbol again does not open a second stream) and their ticks are dropped
    /// while the symbol is inactive.
    pub async fn unsubscribe_except(
        &self,
        symbols: &[Symbol],
        keep: &std::collections::HashSet<String>,
    ) {
        let symbols: Vec<Symbol> = symbols
            .iter()
            .filter(|s| !keep.contains(&s.0))
            .cloned()
            .collect();
        if symbols.is_empty() {
            return;
        }
        for symbol in &symbols {
            self.active_symbols.remove(&symbol.0);
        }
        self.requested_symbols
            .write()
            .expect("requested symbols lock poisoned")
            .retain(|s| !symbols.contains(s));
        let adapters: Vec<Arc<dyn MarketDataPort>> = self
            .adapters
            .read()
            .expect("adapters lock poisoned")
            .clone();
        for adapter in adapters {
            if !adapter.releases_on_unsubscribe() {
                continue;
            }
            let id = adapter.adapter_id().to_string();
            let owned: Vec<Symbol> = match self.subscribed_symbols.get_mut(&id) {
                Some(mut known) => symbols
                    .iter()
                    .filter(|s| known.remove(&s.0))
                    .cloned()
                    .collect(),
                None => continue,
            };
            if owned.is_empty() {
                continue;
            }
            if let Err(error) = adapter.unsubscribe(&owned).await {
                warn!(adapter = %id, %error, "Unsubscribe failed");
            }
        }
    }

    /// Stop tracking symbols nobody else needs.
    pub async fn unsubscribe(&self, symbols: &[Symbol]) {
        self.unsubscribe_except(symbols, &std::collections::HashSet::new())
            .await;
    }

    /// Symbols requested through `start` so far.
    pub fn requested_symbols(&self) -> Vec<Symbol> {
        self.requested_symbols
            .read()
            .expect("requested symbols lock poisoned")
            .clone()
    }

    /// Register a symbol alias mapping
    pub fn add_symbol_mapping(&mut self, alias: String, canonical: String) {
        self.symbol_map.insert(alias, canonical);
    }

    /// Attach a storage backend for durable tick persistence.
    /// Store every tick in the attached storage.
    pub fn set_persist_ticks(&mut self, persist: bool) {
        self.persist_ticks = persist;
    }

    pub fn set_storage(&mut self, storage: Arc<dyn StoragePort>) {
        self.storage = Some(storage);
    }

    /// Get the shared quote cache
    pub fn quote_cache(&self) -> Arc<DashMap<String, Quote>> {
        self.quote_cache.clone()
    }

    /// Resolve a symbol to its canonical form
    pub fn resolve_symbol(&self, symbol: &str) -> String {
        self.symbol_map
            .get(symbol)
            .cloned()
            .unwrap_or_else(|| symbol.to_string())
    }

    /// Subscribe to symbols across all adapters and start processing
    #[tracing::instrument(skip(self, symbols))]
    pub async fn start(&self, symbols: &[Symbol]) -> Result<()> {
        let mut subscribed_any = false;
        let mut last_error = None;

        {
            let mut requested = self
                .requested_symbols
                .write()
                .expect("requested symbols lock poisoned");
            for symbol in symbols {
                if !requested.contains(symbol) {
                    requested.push(symbol.clone());
                }
                self.active_symbols.insert(symbol.0.clone(), ());
            }
        }

        self.release_unchosen().await;

        // Snapshot so the lock is never held across an await point.
        let adapters: Vec<Arc<dyn MarketDataPort>> = self
            .adapters
            .read()
            .expect("adapters lock poisoned")
            .clone();

        for adapter in &adapters {
            if !adapter.subscription_ready() {
                continue;
            }
            let adapter_id = adapter.adapter_id().to_string();
            let chosen_only = adapter.pinned_only();
            let eligible: Vec<Symbol> = symbols
                .iter()
                .filter(|s| adapter.supports_symbol(s))
                .filter(|s| {
                    !chosen_only
                        || self.provider_override(&s.0).as_deref() == Some(adapter_id.as_str())
                })
                .cloned()
                .collect();
            if eligible.is_empty() {
                continue;
            }

            // Forward only symbols this adapter hasn't seen yet — polling
            // adapters extend their shared set, WS adapters get one stream per
            // distinct call; resubscribing the same universe would leak tasks.
            let new_symbols: Vec<Symbol> = {
                let mut known = self
                    .subscribed_symbols
                    .entry(adapter_id.clone())
                    .or_default();
                eligible
                    .iter()
                    .filter(|s| known.insert(s.0.clone()))
                    .cloned()
                    .collect()
            };
            if new_symbols.is_empty() {
                // Existing successful subscriptions satisfy an idempotent start.
                subscribed_any = true;
                continue;
            }

            let mut tick_stream = match adapter.subscribe(&new_symbols).await {
                Ok(stream) => stream,
                Err(err) => {
                    warn!(adapter = %adapter_id, error = %err, "Market data adapter subscription failed");
                    // Unmark so a later `start` can retry this adapter.
                    let mut known = self
                        .subscribed_symbols
                        .entry(adapter_id.clone())
                        .or_default();
                    for s in &new_symbols {
                        known.remove(&s.0);
                    }
                    last_error = Some(err);
                    continue;
                }
            };

            subscribed_any = true;
            let bus = self.bus.clone();
            let quote_cache = self.quote_cache.clone();
            let reference_quote_cache = self.reference_quote_cache.clone();
            // Nothing a feed the app does not answer for sends is kept on disk.
            let persist_ticks = self.persist_ticks && self.storage.is_some() && !chosen_only;
            let choice_gate = self.choice_gate.clone();
            let pinned_only = self.pinned_only.clone();
            let tick_buffer = self.tick_buffer.clone();
            let data_quality_checker = self.data_quality_checker.clone();
            let subscribed_symbols = self.subscribed_symbols.clone();
            let source_priority = self.source_priority.clone();
            let active_symbols = self.active_symbols.clone();
            let adapter_generation = self.adapter_generation.clone();
            let my_generation = self
                .adapter_generation
                .get(&adapter_id)
                .map(|g| *g)
                .unwrap_or(0);
            let provider_overrides = self.provider_overrides.clone();
            let symbol_sources = self.symbol_sources.clone();
            let priority = adapter.priority();

            // Spawn a task per adapter to read from its tick stream
            tokio::spawn(async move {
                while let Some(tick) = tick_stream.recv().await {
                    let symbol_key = tick.symbol.0.clone();
                    if !active_symbols.contains_key(&symbol_key) {
                        continue; // unsubscribed, but this feed's stream cannot be stopped
                    }
                    let span =
                        info_span!("tick_pipeline", symbol = %symbol_key, source = %adapter_id);

                    let tick_clone = {
                        // A pinned-only feed's tick counts while its symbol is still chosen and
                        // its registration is the current one. The gate is held until applied.
                        let _choosing =
                            chosen_only.then(|| choice_gate.read().expect("choice gate poisoned"));
                        if chosen_only
                            && (provider_overrides
                                .get(&symbol_key)
                                .is_none_or(|v| v.as_str() != adapter_id)
                                || adapter_generation.get(&adapter_id).map(|g| *g)
                                    != Some(my_generation))
                        {
                            continue;
                        }

                        // Validate tick with data quality checker
                        if data_quality_checker.validate_tick(&tick).is_err()
                            || tick.time > chrono::Utc::now() + chrono::Duration::seconds(5)
                        {
                            // Retain a well-formed historical close for the UI only. It
                            // must not enter the bus, trading cache, or strategy stream.
                            if tick.time <= chrono::Utc::now()
                                && data_quality_checker.validate_tick_values(&tick).is_ok()
                            {
                                let reference = Quote {
                                    symbol: tick.symbol.clone(),
                                    bid: tick.bid,
                                    ask: tick.ask,
                                    last: tick.last,
                                    open: tick.open.unwrap_or(tick.last),
                                    high: tick.last,
                                    low: tick.last,
                                    volume: tick.volume,
                                    change_pct: tick.change_pct.unwrap_or(0.0),
                                    vwap: tick.last,
                                    updated_at: tick.time,
                                };
                                // Shown with its source, even when it is only a dated figure.
                                if chosen_only && !quote_cache.contains_key(&symbol_key) {
                                    symbol_sources.insert(symbol_key.clone(), adapter_id.clone());
                                }
                                let mut entry = reference_quote_cache
                                    .entry(symbol_key)
                                    .or_insert_with(|| reference.clone());
                                if reference.updated_at > entry.updated_at {
                                    *entry = reference;
                                }
                            }
                            continue;
                        }

                        // Only a tick that passed validation may take ownership of the symbol,
                        // otherwise a feed sending garbage could lock out a healthy one.
                        // The user's chosen feed outranks everything while it is ticking; if
                        // it goes quiet the normal hold timeout lets another feed fill in.
                        let chosen = provider_overrides
                            .get(&symbol_key)
                            .map(|v| v.as_str() == adapter_id)
                            .unwrap_or(false);
                        let effective = if chosen { u8::MAX } else { priority };
                        if !claim_symbol(&source_priority, &symbol_key, effective) {
                            continue; // a higher-priority feed is live for this symbol
                        }
                        // Nothing of a pinned-only feed's quote is read as part of another
                        // source's, or the other way round.
                        let carried = symbol_sources.get(&symbol_key).is_none_or(|before| {
                            before.as_str() == adapter_id
                                || !(chosen_only || pinned_only.contains_key(before.as_str()))
                        });
                        if symbol_sources
                            .get(&symbol_key)
                            .map(|v| v.as_str() != adapter_id)
                            .unwrap_or(true)
                        {
                            symbol_sources.insert(symbol_key.clone(), adapter_id.clone());
                        }

                        span.in_scope(|| {
                            // Update quote cache; accumulate day OHLC across ticks so
                            // WS feeds that only report last-trades still show a real
                            // open/high/low and the change % reported by poll adapters.
                            let prev = quote_cache
                                .get(&symbol_key)
                                .map(|q| q.clone())
                                .filter(|_| carried);
                            let quote = Quote {
                                symbol: tick.symbol.clone(),
                                bid: tick.bid,
                                ask: tick.ask,
                                last: tick.last,
                                open: tick
                                    .open
                                    .or_else(|| prev.as_ref().map(|p| p.open))
                                    .unwrap_or(tick.last),
                                high: prev
                                    .as_ref()
                                    .map(|p| p.high.max(tick.last))
                                    .unwrap_or(tick.last),
                                low: prev
                                    .as_ref()
                                    .map(|p| p.low.min(tick.last))
                                    .unwrap_or(tick.last),
                                volume: tick.volume,
                                change_pct: tick
                                    .change_pct
                                    .or_else(|| prev.as_ref().map(|p| p.change_pct))
                                    .unwrap_or(0.0),
                                vwap: tick.last,
                                updated_at: tick.time,
                            };
                            quote_cache.insert(symbol_key.clone(), quote.clone());

                            // Publish to message bus
                            bus.publish(
                                Topic::Tick(symbol_key.clone()),
                                BusMessage::TickData(tick.clone()),
                            );
                            bus.publish(Topic::Quote(symbol_key), BusMessage::QuoteData(quote));

                            tick
                        })
                    };

                    // Add to tick buffer for batch write
                    if persist_ticks {
                        tick_buffer.lock().await.push(tick_clone);
                    }
                }
                // Only clean up if this adapter registration is still the current one; a
                // replaced adapter's dying stream must not wipe the new one's state.
                let current = adapter_generation.get(&adapter_id).map(|g| *g).unwrap_or(0);
                if current == my_generation {
                    if let Some(mut known) = subscribed_symbols.get_mut(&adapter_id) {
                        for symbol in &new_symbols {
                            known.remove(&symbol.0);
                        }
                    }
                }
                warn!("Tick stream ended for adapter: {}", adapter_id);
            });
        }

        if !subscribed_any && !adapters.is_empty() {
            if let Some(err) = last_error {
                return Err(err);
            }
        }

        // Start tick buffer flush task (every 100ms)
        if !self.flush_task_started.swap(true, Ordering::SeqCst) {
            let tick_buffer = self.tick_buffer.clone();
            let storage = self.storage.clone();
            tokio::spawn(async move {
                let mut interval = tokio::time::interval(Duration::from_millis(100));
                loop {
                    interval.tick().await;
                    let ticks: Vec<Tick> = {
                        let mut buffer = tick_buffer.lock().await;
                        if buffer.is_empty() {
                            continue;
                        }
                        buffer.drain(..).collect()
                    };

                    if let Some(storage) = storage.as_ref() {
                        if let Err(error) = storage.write_ticks(&ticks).await {
                            warn!(error = %error, tick_count = ticks.len(), "Failed to persist tick batch");
                        }
                    }
                }
            });
        }

        Ok(())
    }

    /// Get a snapshot quote for a symbol from cache
    pub fn get_cached_quote(&self, symbol: &str) -> Option<Quote> {
        self.quote_cache.get(symbol).map(|q| q.clone())
    }

    /// Return the latest available quote for display, including a dated close.
    /// Callers executing orders or strategies must use `get_cached_quote`.
    pub fn get_display_quote(&self, symbol: &str) -> Option<Quote> {
        let live = self.get_cached_quote(symbol);
        let reference = self.reference_quote_cache.get(symbol).map(|q| q.clone());
        match (live, reference) {
            (Some(a), Some(b)) => Some(if a.updated_at >= b.updated_at { a } else { b }),
            (Some(q), None) | (None, Some(q)) => Some(q),
            (None, None) => None,
        }
    }

    /// Get the number of registered adapters
    pub fn adapter_count(&self) -> usize {
        self.adapters.read().expect("adapters lock poisoned").len()
    }

    /// Snapshot market data adapter health by adapter id.
    pub fn adapter_health(&self) -> Vec<(String, AdapterHealth)> {
        self.adapters
            .read()
            .expect("adapters lock poisoned")
            .iter()
            .filter(|adapter| adapter.subscription_ready())
            .map(|adapter| (adapter.adapter_id().to_string(), adapter.health()))
            .collect()
    }

    /// Number of actively cached subscriptions/quotes.
    pub fn active_subscription_count(&self) -> usize {
        self.quote_cache.len()
    }
}

#[cfg(test)]
mod pinned_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    struct RoutedFeed {
        ready: Arc<AtomicBool>,
        requests: Arc<std::sync::Mutex<Vec<Vec<String>>>>,
    }
    #[async_trait::async_trait]
    impl MarketDataPort for RoutedFeed {
        fn subscription_ready(&self) -> bool {
            self.ready.load(Ordering::SeqCst)
        }
        fn supports_symbol(&self, symbol: &Symbol) -> bool {
            symbol.0.contains('/')
        }
        async fn subscribe(
            &self,
            symbols: &[Symbol],
        ) -> Result<crate::ports::market_data::TickStream> {
            self.requests
                .lock()
                .unwrap()
                .push(symbols.iter().map(|s| s.0.clone()).collect());
            let (_tx, rx) = tokio::sync::mpsc::channel(1);
            Ok(rx)
        }
        async fn unsubscribe(&self, _: &[Symbol]) -> Result<()> {
            Ok(())
        }
        async fn get_snapshot(&self, _: &Symbol) -> Result<Quote> {
            anyhow::bail!("unused")
        }
        async fn get_historical_ohlcv(
            &self,
            _: &Symbol,
            _: Timeframe,
            _: chrono::DateTime<Utc>,
            _: chrono::DateTime<Utc>,
        ) -> Result<Vec<OHLCV>> {
            Ok(vec![])
        }
        fn adapter_id(&self) -> &'static str {
            "routed"
        }
        fn health(&self) -> AdapterHealth {
            AdapterHealth::Healthy
        }
    }

    #[tokio::test]
    async fn skips_unready_feed_routes_symbols_and_retries_ended_streams() {
        let ready = Arc::new(AtomicBool::new(false));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let mut agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        agg.add_adapter(Arc::new(RoutedFeed {
            ready: ready.clone(),
            requests: requests.clone(),
        }));
        let symbols = [Symbol("AAPL".into()), Symbol("BTC/USDT".into())];
        agg.start(&symbols).await.unwrap();
        assert!(requests.lock().unwrap().is_empty());
        assert!(agg.adapter_health().is_empty());
        ready.store(true, Ordering::SeqCst);
        agg.start(&symbols).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        agg.start(&symbols).await.unwrap();
        assert_eq!(
            *requests.lock().unwrap(),
            vec![vec!["BTC/USDT".to_string()], vec!["BTC/USDT".to_string()]]
        );
    }

    struct SubscriptionAdapter {
        fail: bool,
    }
    #[async_trait::async_trait]
    impl MarketDataPort for SubscriptionAdapter {
        async fn subscribe(&self, _: &[Symbol]) -> Result<crate::ports::market_data::TickStream> {
            if self.fail {
                anyhow::bail!("not authenticated");
            }
            let (_tx, rx) = tokio::sync::mpsc::channel(1);
            Ok(rx)
        }
        async fn unsubscribe(&self, _: &[Symbol]) -> Result<()> {
            Ok(())
        }
        async fn get_snapshot(&self, _: &Symbol) -> Result<Quote> {
            anyhow::bail!("unused")
        }
        async fn get_historical_ohlcv(
            &self,
            _: &Symbol,
            _: Timeframe,
            _: chrono::DateTime<Utc>,
            _: chrono::DateTime<Utc>,
        ) -> Result<Vec<OHLCV>> {
            Ok(vec![])
        }
        fn adapter_id(&self) -> &'static str {
            if self.fail {
                "failed"
            } else {
                "good"
            }
        }
        fn health(&self) -> AdapterHealth {
            AdapterHealth::Healthy
        }
    }
    #[tokio::test]
    async fn repeated_subscription_survives_unrelated_adapter_failure() {
        let mut agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        agg.add_adapter(Arc::new(SubscriptionAdapter { fail: false }));
        agg.add_adapter(Arc::new(SubscriptionAdapter { fail: true }));
        let symbols = [Symbol("BTC-USD".into())];
        assert!(agg.start(&symbols).await.is_ok());
        assert!(agg.start(&symbols).await.is_ok());
    }

    struct TickAdapter(Vec<Tick>);
    #[async_trait::async_trait]
    impl MarketDataPort for TickAdapter {
        async fn subscribe(&self, _: &[Symbol]) -> Result<crate::ports::market_data::TickStream> {
            let (tx, rx) = tokio::sync::mpsc::channel(8);
            for tick in &self.0 {
                tx.send(tick.clone()).await?;
            }
            Ok(rx)
        }
        async fn unsubscribe(&self, _: &[Symbol]) -> Result<()> {
            Ok(())
        }
        async fn get_snapshot(&self, _: &Symbol) -> Result<Quote> {
            anyhow::bail!("unused")
        }
        async fn get_historical_ohlcv(
            &self,
            _: &Symbol,
            _: Timeframe,
            _: chrono::DateTime<Utc>,
            _: chrono::DateTime<Utc>,
        ) -> Result<Vec<OHLCV>> {
            Ok(vec![])
        }
        fn adapter_id(&self) -> &'static str {
            "test-ticks"
        }
        fn health(&self) -> AdapterHealth {
            AdapterHealth::Healthy
        }
    }

    #[tokio::test]
    async fn old_close_is_display_only_and_invalid_ticks_are_excluded() {
        let now = Utc::now();
        let tick = Tick {
            time: now - chrono::Duration::hours(5),
            symbol: Symbol("AAPL".into()),
            bid: 150.0,
            ask: 151.0,
            last: 150.5,
            volume: 12,
            source: "test".into(),
            open: Some(149.0),
            change_pct: Some(1.0),
        };
        let mut invalid = tick.clone();
        invalid.time = now - chrono::Duration::hours(4);
        invalid.last = f64::NAN;
        let mut future = tick.clone();
        future.time = now + chrono::Duration::seconds(30);
        future.last = 160.0;
        let bus = Arc::new(MessageBus::new());
        let mut events = bus.subscribe(Topic::Quote("*".into()));
        let mut agg = MarketDataAggregator::new(bus);
        agg.add_adapter(Arc::new(TickAdapter(vec![tick, invalid, future])));
        agg.start(&[Symbol("AAPL".into())]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(agg.get_cached_quote("AAPL").is_none());
        assert_eq!(agg.get_display_quote("AAPL").unwrap().last, 150.5);
        assert!(events.try_recv().is_err());
    }

    #[derive(Default)]
    pub(super) struct TickCounter(pub(super) std::sync::atomic::AtomicUsize);
    #[async_trait::async_trait]
    impl StoragePort for TickCounter {
        async fn write_ticks(&self, ticks: &[Tick]) -> Result<()> {
            self.0.fetch_add(ticks.len(), Ordering::SeqCst);
            Ok(())
        }
        async fn write_ohlcv(&self, _: &[OHLCV]) -> Result<()> {
            Ok(())
        }
        async fn query_ohlcv(&self, _: OHLCVQuery) -> Result<Vec<OHLCV>> {
            Ok(vec![])
        }
        async fn write_order(&self, _: &Order) -> Result<()> {
            Ok(())
        }
        async fn update_order(&self, _: &Order) -> Result<()> {
            Ok(())
        }
        async fn query_orders(&self, _: OrderQuery) -> Result<Vec<Order>> {
            Ok(vec![])
        }
        async fn write_position(&self, _: &Position) -> Result<()> {
            Ok(())
        }
        async fn query_positions(&self, _: &str) -> Result<Vec<Position>> {
            Ok(vec![])
        }
    }

    async fn ticks_written(persist: Option<bool>) -> usize {
        let storage = Arc::new(TickCounter::default());
        let mut agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        agg.set_storage(storage.clone());
        if let Some(persist) = persist {
            agg.set_persist_ticks(persist);
        }
        agg.add_adapter(Arc::new(TickAdapter(vec![Tick {
            time: Utc::now(),
            symbol: Symbol("AAPL".into()),
            bid: 150.0,
            ask: 151.0,
            last: 150.5,
            volume: 12,
            source: "test".into(),
            open: None,
            change_pct: None,
        }])));
        agg.start(&[Symbol("AAPL".into())]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        storage.0.load(Ordering::SeqCst)
    }

    #[tokio::test]
    async fn ticks_are_only_stored_when_asked_for() {
        assert_eq!(ticks_written(None).await, 0);
        assert_eq!(ticks_written(Some(true)).await, 1);
    }

    #[test]
    fn test_create_aggregator() {
        let bus = Arc::new(MessageBus::new());
        let agg = MarketDataAggregator::new(bus);
        assert_eq!(agg.adapter_count(), 0);
    }

    #[test]
    fn test_symbol_mapping() {
        let bus = Arc::new(MessageBus::new());
        let mut agg = MarketDataAggregator::new(bus);
        agg.add_symbol_mapping("REL".into(), "RELIANCE.NS".into());
        assert_eq!(agg.resolve_symbol("REL"), "RELIANCE.NS");
        assert_eq!(agg.resolve_symbol("AAPL"), "AAPL");
    }

    #[tokio::test]
    async fn test_quote_cache() {
        let bus = Arc::new(MessageBus::new());
        let agg = MarketDataAggregator::new(bus);

        // Initially empty
        assert!(agg.get_cached_quote("AAPL").is_none());

        // Manually insert a quote
        agg.quote_cache.insert(
            "AAPL".into(),
            Quote {
                symbol: Symbol("AAPL".into()),
                bid: 150.0,
                ask: 150.05,
                last: 150.02,
                open: 149.0,
                high: 151.0,
                low: 148.5,
                volume: 10000,
                change_pct: 0.5,
                vwap: 149.8,
                updated_at: Utc::now(),
            },
        );

        let quote = agg.get_cached_quote("AAPL").unwrap();
        assert_eq!(quote.symbol.0, "AAPL");
        assert!((quote.last - 150.02).abs() < 0.001);
    }

    #[test]
    fn higher_priority_feed_blocks_fallback_until_it_goes_quiet() {
        let owners = DashMap::new();
        assert!(
            claim_symbol(&owners, "RELIANCE.NS", 0),
            "fallback may tick first"
        );
        assert!(
            claim_symbol(&owners, "RELIANCE.NS", 1),
            "broker feed takes over"
        );
        assert!(
            !claim_symbol(&owners, "RELIANCE.NS", 0),
            "fallback is now blocked"
        );
        assert!(claim_symbol(&owners, "RELIANCE.NS", 1));
        assert!(
            claim_symbol(&owners, "AAPL", 0),
            "other symbols are unaffected"
        );

        // Once the broker feed has been quiet past the hold time, the fallback resumes.
        owners.insert(
            "RELIANCE.NS".to_string(),
            (
                1,
                std::time::Instant::now() - SOURCE_HOLD - Duration::from_secs(1),
            ),
        );
        assert!(claim_symbol(&owners, "RELIANCE.NS", 0));
    }

    #[test]
    fn pinning_a_feed_beats_priority_and_clears_the_hold() {
        let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        assert_eq!(agg.provider_override("AAPL"), None);
        agg.set_provider_override("AAPL", Some("yahoo"));
        assert_eq!(agg.provider_override("AAPL").as_deref(), Some("yahoo"));
        agg.source_priority
            .insert("AAPL".into(), (1, std::time::Instant::now()));
        // Pinning drops any hold a previous owner had so the change is instant.
        agg.set_provider_override("AAPL", Some("zerodha_kite"));
        assert!(agg.source_priority.get("AAPL").is_none());
        agg.set_provider_override("AAPL", None);
        assert_eq!(agg.provider_override("AAPL"), None);
        assert_eq!(agg.quote_source("AAPL"), None);
    }

    #[tokio::test]
    async fn unsubscribe_keeps_symbols_other_consumers_still_need() {
        let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        let wanted = Symbol("RELIANCE.NS".into());
        let other = Symbol("TCS.NS".into());
        agg.active_symbols.insert(wanted.0.clone(), ());
        agg.active_symbols.insert(other.0.clone(), ());
        agg.requested_symbols
            .write()
            .unwrap()
            .extend([wanted.clone(), other.clone()]);
        let keep: std::collections::HashSet<String> = ["RELIANCE.NS".to_string()].into();
        agg.unsubscribe_except(&[wanted.clone(), other.clone()], &keep)
            .await;
        assert!(
            agg.active_symbols.contains_key("RELIANCE.NS"),
            "a live strategy still needs it"
        );
        assert!(!agg.active_symbols.contains_key("TCS.NS"));
        assert_eq!(agg.requested_symbols(), vec![wanted]);
    }

    #[test]
    fn replacing_an_adapter_bumps_its_generation() {
        struct Dummy;
        #[async_trait::async_trait]
        impl MarketDataPort for Dummy {
            async fn subscribe(
                &self,
                _: &[Symbol],
            ) -> Result<crate::ports::market_data::TickStream> {
                let (_tx, rx) = tokio::sync::mpsc::channel(1);
                Ok(rx)
            }
            async fn unsubscribe(&self, _: &[Symbol]) -> Result<()> {
                Ok(())
            }
            async fn get_snapshot(&self, _: &Symbol) -> Result<Quote> {
                anyhow::bail!("unused")
            }
            async fn get_historical_ohlcv(
                &self,
                _: &Symbol,
                _: Timeframe,
                _: chrono::DateTime<Utc>,
                _: chrono::DateTime<Utc>,
            ) -> Result<Vec<OHLCV>> {
                Ok(vec![])
            }
            fn adapter_id(&self) -> &'static str {
                "dummy"
            }
            fn health(&self) -> AdapterHealth {
                AdapterHealth::Healthy
            }
        }
        let agg = MarketDataAggregator::new(Arc::new(MessageBus::new()));
        agg.add_adapter(Arc::new(Dummy));
        let first = *agg.adapter_generation.get("dummy").unwrap();
        agg.add_adapter(Arc::new(Dummy));
        let second = *agg.adapter_generation.get("dummy").unwrap();
        assert!(
            second > first,
            "a dying stream from the first registration must be able to tell"
        );
        assert!(agg.remove_adapter("dummy").is_some());
        assert!(agg.adapter_generation.get("dummy").is_none());
    }

    #[test]
    fn a_pinned_feed_keeps_its_symbol_longer_than_an_automatic_one() {
        let owners = DashMap::new();
        let long_ago = |secs: u64| std::time::Instant::now() - Duration::from_secs(secs);
        // An automatic owner quiet for 30s loses the symbol; a pinned one does not.
        owners.insert("A".to_string(), (1u8, long_ago(30)));
        assert!(claim_symbol(&owners, "A", 0));
        owners.insert("B".to_string(), (u8::MAX, long_ago(30)));
        assert!(
            !claim_symbol(&owners, "B", 0),
            "pinned feed polling slowly must not flap"
        );
        owners.insert("C".to_string(), (u8::MAX, long_ago(90)));
        assert!(
            claim_symbol(&owners, "C", 0),
            "a pinned feed that is truly dead is eventually replaced"
        );
    }
}
