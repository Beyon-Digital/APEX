//! Each running plugin has a thread of its own, which alone calls it. Everything else talks to
//! that thread through a channel and reads what it last reported, so a slow or faulting plugin
//! holds up nothing but itself.

use apex_core::domain::models::{Quote, Symbol, Tick, Timeframe, OHLCV};
use apex_model::Px;
use apex_plugin::VerifiedPackage;
use apex_plugin_api::Grant;
use apex_plugin_host::{
    Bar, CredentialStore, Denial, EventKind, Failure, Host, InstrumentId, MdEvent, Plugin,
    PluginError,
};
use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};

/// Attempts at subscribing a symbol that each stop the plugin, after which it is left out.
const MOST_FAULTS_PER_SYMBOL: u32 = 3;
const KEPT_DENIALS: usize = 20;
const KEPT_LOGS: usize = 20;
const LONGEST_BACKOFF: Duration = Duration::from_secs(60);
const IDLE: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Phase {
    Starting,
    Ready,
    /// It cannot be started at all.
    Failed(String),
    /// Stopped by the host after repeated faults, until reset.
    Faulted(String),
}

/// What the thread last had to say.
#[derive(Debug, Clone)]
pub(crate) struct Status {
    pub phase: Phase,
    pub last_ok: Option<DateTime<Utc>>,
    pub last_error: Option<String>,
    /// Symbols being served.
    pub symbols: BTreeSet<String>,
    /// Symbols it will not serve, with why.
    pub rejected: BTreeMap<String, String>,
    pub faults: u64,
    pub requests: u64,
    pub denied: u64,
    pub denials: VecDeque<Denial>,
    pub logs: VecDeque<String>,
}

impl Status {
    pub fn new(phase: Phase) -> Self {
        Self {
            phase,
            last_ok: None,
            last_error: None,
            symbols: BTreeSet::new(),
            rejected: BTreeMap::new(),
            faults: 0,
            requests: 0,
            denied: 0,
            denials: VecDeque::new(),
            logs: VecDeque::new(),
        }
    }
}

pub(crate) type SharedStatus = Arc<Mutex<Status>>;

/// Every update is whole, so a poisoned lock holds nothing half done.
pub(crate) fn lock(status: &SharedStatus) -> MutexGuard<'_, Status> {
    status
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What the thread asks the audit trail to remember.
pub(crate) enum Noted {
    Denied(Denial),
    Stopped(String),
}

pub(crate) type Notes = Arc<dyn Fn(Noted) + Send + Sync>;

pub(crate) enum Command {
    Watch {
        symbols: Vec<String>,
        ticks: mpsc::Sender<Tick>,
    },
    Unwatch(Vec<String>),
    Snapshot {
        symbol: String,
        reply: oneshot::Sender<Result<Quote, String>>,
    },
    History {
        symbol: String,
        timeframe: Timeframe,
        label: String,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        reply: oneshot::Sender<Result<Vec<OHLCV>, String>>,
    },
    Reset,
    Stop,
}

/// How often to ask.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Pace {
    pub every: Duration,
    /// Tests: no stretching for the requests a minute, and a short backoff.
    pub quick: bool,
}

pub(crate) struct Spec {
    pub feed_id: &'static str,
    pub host: Arc<Host>,
    pub package: VerifiedPackage,
    pub grant: Grant,
    pub credentials: Arc<dyn CredentialStore>,
    pub settings: Vec<(String, String)>,
    pub pace: Pace,
}

/// Starts the thread. The returned sender is the only way to it.
pub(crate) fn spawn(
    spec: Spec,
    status: SharedStatus,
    notes: Notes,
    stop: Arc<AtomicBool>,
) -> Result<Sender<Command>, String> {
    let (sender, commands) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name(format!("apex-{}", spec.feed_id))
        .spawn(move || run(spec, &commands, status, notes, &stop))
        .map_err(|e| format!("Could not start a thread for the plugin: {e}"))?;
    Ok(sender)
}

#[derive(Default, Clone)]
struct Book {
    bid: Option<Px>,
    ask: Option<Px>,
    last: Option<Px>,
    open: Option<Px>,
    change: Option<Px>,
    volume: u64,
    exchange_ts_ns: Option<u64>,
}

struct Watched {
    instrument: InstrumentId,
    subscribed: bool,
    faults: u32,
    ticks: mpsc::Sender<Tick>,
    book: Book,
}

struct Worker {
    feed_id: &'static str,
    plugin: Plugin,
    pace: Pace,
    status: SharedStatus,
    notes: Notes,
    watched: BTreeMap<String, Watched>,
    next_instrument: u32,
    snapshot: bool,
    failures: u32,
    due: Instant,
    /// Requests the last round took, which the pace has to allow for.
    last_round: u64,
}

fn number(value: Px) -> f64 {
    // Through its decimal text, so that the nearest f64 is the one taken.
    value.to_string().parse().unwrap_or(f64::NAN)
}

fn quantity(value: apex_model::Qty) -> u64 {
    u64::try_from(value.raw() / apex_model::SCALE).unwrap_or(0)
}

fn tick(feed: &str, symbol: &str, book: &Book) -> Option<Tick> {
    let last = number(book.last?);
    let bid = book.bid.map(number);
    let ask = book.ask.map(number);
    let bid = bid.unwrap_or_else(|| ask.map_or(last, |ask| ask.min(last)));
    let ask = ask.unwrap_or_else(|| bid.max(last));
    // The venue's time when it states one; the checks downstream decide whether it is fresh.
    let time = book
        .exchange_ts_ns
        .and_then(|ns| i64::try_from(ns).ok())
        .map(DateTime::from_timestamp_nanos)
        .unwrap_or_else(Utc::now);
    Some(Tick {
        time,
        symbol: Symbol(symbol.to_string()),
        bid,
        ask,
        last,
        volume: book.volume,
        source: feed.to_string(),
        open: book.open.map(number),
        change_pct: book.change.map(number),
    })
}

fn apply(book: &mut Book, event: &MdEvent) -> bool {
    match event.kind() {
        EventKind::LastPrice | EventKind::Trade => book.last = event.price().or(book.last),
        EventKind::BestBid => book.bid = event.price(),
        EventKind::BestAsk => book.ask = event.price(),
        EventKind::DayVolume => book.volume = event.qty().map_or(0, quantity),
        EventKind::DayOpen => book.open = event.price(),
        EventKind::ChangePct => book.change = event.price(),
        // Order books are not shown for plugin feeds.
        _ => return false,
    }
    true
}

fn bar(symbol: &str, timeframe: &Timeframe, bar: &Bar) -> Option<OHLCV> {
    Some(OHLCV {
        time: DateTime::from_timestamp_millis(bar.time_ms)?,
        symbol: Symbol(symbol.to_string()),
        timeframe: timeframe.clone(),
        open: number(bar.open),
        high: number(bar.high),
        low: number(bar.low),
        close: number(bar.close),
        volume: bar.volume.map_or(0, quantity),
    })
}

/// Words from a plugin or the host, kept short.
fn short(text: String) -> String {
    text.chars().take(300).collect()
}

impl Worker {
    /// Takes up what the last call left behind.
    fn harvest(&mut self) {
        let stats = self.plugin.stats();
        let denials = self.plugin.take_denials();
        let logs = self.plugin.take_logs();
        let mut status = lock(&self.status);
        status.faults = stats.faults;
        status.requests = stats.http_requests;
        status.denied = stats.denied_requests;
        for line in logs {
            if status.logs.len() == KEPT_LOGS {
                status.logs.pop_front();
            }
            status.logs.push_back(short(line.message));
        }
        for denial in &denials {
            if status.denials.len() == KEPT_DENIALS {
                status.denials.pop_front();
            }
            status.denials.push_back(denial.clone());
        }
        status.symbols = self
            .watched
            .iter()
            .filter(|(_, w)| w.subscribed)
            .map(|(symbol, _)| symbol.clone())
            .collect();
        drop(status);
        for denial in denials {
            (self.notes)(Noted::Denied(denial));
        }
    }

    fn stopped(&mut self, why: &str) {
        let first = {
            let mut status = lock(&self.status);
            let first = !matches!(status.phase, Phase::Faulted(_));
            status.phase = Phase::Faulted(why.to_string());
            status.last_error = Some(why.to_string());
            first
        };
        if first {
            (self.notes)(Noted::Stopped(why.to_string()));
        }
    }

    fn is_faulted(&self) -> bool {
        matches!(lock(&self.status).phase, Phase::Faulted(_))
    }

    /// Records a failed call, and whether the host has now stopped the plugin.
    fn failed(&mut self, error: &PluginError) {
        let text = short(error.to_string());
        self.failures = self.failures.saturating_add(1);
        lock(&self.status).last_error = Some(text.clone());
        if self.plugin.is_disabled() {
            self.stopped(&text);
        }
    }

    fn reject(&mut self, symbol: &str, why: String) {
        lock(&self.status)
            .rejected
            .insert(symbol.to_string(), short(why));
    }

    fn subscribe_pending(&mut self, stop: &AtomicBool) {
        let pending: Vec<(String, InstrumentId)> = {
            let status = lock(&self.status);
            self.watched
                .iter()
                .filter(|(symbol, w)| !w.subscribed && !status.rejected.contains_key(*symbol))
                .map(|(symbol, w)| (symbol.clone(), w.instrument))
                .collect()
        };
        for (symbol, instrument) in pending {
            if stop.load(Ordering::Relaxed) || self.plugin.is_disabled() {
                return;
            }
            match self.plugin.subscribe(&[(instrument, &symbol)]) {
                Ok(()) => {
                    if let Some(w) = self.watched.get_mut(&symbol) {
                        w.subscribed = true;
                        w.faults = 0;
                    }
                }
                Err(PluginError::Plugin(
                    refusal @ (Failure::UnknownSymbol(_) | Failure::Unsupported(_)),
                )) => self.reject(&symbol, refusal.to_string()),
                Err(error) => {
                    if matches!(error, PluginError::Fault(_)) {
                        let faults = self.watched.get_mut(&symbol).map_or(0, |w| {
                            w.faults += 1;
                            w.faults
                        });
                        if faults >= MOST_FAULTS_PER_SYMBOL && !self.plugin.is_disabled() {
                            self.reject(&symbol, "asking for it keeps stopping the plugin".into());
                        }
                    }
                    self.failed(&error);
                }
            }
            self.harvest();
        }
    }

    fn deliver(&mut self, events: &[MdEvent]) {
        let mut touched: BTreeMap<u32, Option<u64>> = BTreeMap::new();
        let by_instrument: BTreeMap<u32, String> = self
            .watched
            .iter()
            .map(|(symbol, w)| (w.instrument.0, symbol.clone()))
            .collect();
        for event in events {
            let id = event.instrument().0;
            let Some(watched) = by_instrument
                .get(&id)
                .and_then(|symbol| self.watched.get_mut(symbol))
            else {
                continue;
            };
            if apply(&mut watched.book, event) {
                let time = touched.entry(id).or_default();
                *time = (*time).max(event.exchange_ts_ns());
            }
        }
        for (id, time) in touched {
            let Some(symbol) = by_instrument.get(&id) else {
                continue;
            };
            let Some(watched) = self.watched.get_mut(symbol) else {
                continue;
            };
            watched.book.exchange_ts_ns = time;
            if let Some(tick) = tick(self.feed_id, symbol, &watched.book) {
                // A reader that has fallen behind loses ticks rather than holding the plugin.
                let _ = watched.ticks.try_send(tick);
            }
        }
    }

    /// One round of asking.
    fn round(&mut self, stop: &AtomicBool) {
        let before = self.plugin.stats().http_requests;
        let failures = self.failures;
        self.subscribe_pending(stop);
        let ids: Vec<InstrumentId> = self
            .watched
            .values()
            .filter(|w| w.subscribed)
            .map(|w| w.instrument)
            .collect();
        let mut answered = false;
        if !ids.is_empty() {
            // A pull plugin may need two requests for an instrument.
            let most = (self.plugin.limits().http_requests_per_call / 2).max(1) as usize;
            let groups: Vec<&[InstrumentId]> = if self.snapshot {
                ids.chunks(most).collect()
            } else {
                vec![&ids[..]]
            };
            for group in groups {
                if stop.load(Ordering::Relaxed) || self.plugin.is_disabled() {
                    break;
                }
                let answer = if self.snapshot {
                    self.plugin.snapshot(group)
                } else {
                    self.plugin.poll()
                };
                match answer {
                    Ok(events) => {
                        answered = true;
                        self.deliver(&events);
                        self.harvest();
                    }
                    Err(error) => {
                        answered = false;
                        self.failed(&error);
                        self.harvest();
                        break;
                    }
                }
            }
        }
        if self.plugin.is_disabled() && !self.is_faulted() {
            self.stopped("it faulted repeatedly");
        }
        if answered && self.failures == failures {
            self.failures = 0;
            let mut status = lock(&self.status);
            status.last_ok = Some(Utc::now());
            status.last_error = None;
        }
        self.harvest();
        self.last_round = self.plugin.stats().http_requests - before;
        self.due = Instant::now() + self.delay();
    }

    /// The user's interval, stretched to stay inside the requests a minute, and doubled while
    /// calls fail.
    fn delay(&self) -> Duration {
        let mut every = self.pace.every;
        if !self.pace.quick {
            let a_minute = u64::from(self.plugin.limits().http_requests_per_minute.max(1));
            // A tenth spare, for history and new symbols.
            let needed = Duration::from_millis(self.last_round.saturating_mul(66_000) / a_minute);
            every = every.max(needed);
        }
        let backed_off = every.saturating_mul(1 << self.failures.min(4));
        let longest = if self.pace.quick {
            Duration::from_millis(500)
        } else {
            LONGEST_BACKOFF
        };
        backed_off.min(longest.max(every))
    }

    fn watch(&mut self, symbols: Vec<String>, ticks: &mpsc::Sender<Tick>) {
        for symbol in symbols {
            match self.watched.get_mut(&symbol) {
                Some(watched) => watched.ticks = ticks.clone(),
                None => {
                    let instrument = InstrumentId(self.next_instrument);
                    self.next_instrument += 1;
                    self.watched.insert(
                        symbol,
                        Watched {
                            instrument,
                            subscribed: false,
                            faults: 0,
                            ticks: ticks.clone(),
                            book: Book::default(),
                        },
                    );
                }
            }
        }
        self.due = Instant::now();
    }

    fn unwatch(&mut self, symbols: &[String]) {
        for symbol in symbols {
            if let Some(watched) = self.watched.remove(symbol) {
                if watched.subscribed && !self.plugin.is_disabled() {
                    if let Err(error) = self.plugin.unsubscribe(&[watched.instrument]) {
                        self.failed(&error);
                    }
                }
            }
        }
        self.harvest();
    }

    fn snapshot_of(&mut self, symbol: &str) -> Result<Quote, String> {
        let book = self
            .watched
            .get(symbol)
            .filter(|w| w.book.last.is_some())
            .map(|w| w.book.clone())
            .ok_or_else(|| format!("No quote of {symbol} yet"))?;
        let tick = tick(self.feed_id, symbol, &book).ok_or("No price yet")?;
        Ok(Quote {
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
        })
    }

    fn history(
        &mut self,
        symbol: &str,
        timeframe: &Timeframe,
        label: &str,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<OHLCV>, String> {
        let answer = self.plugin.history(
            symbol,
            label,
            from.timestamp_millis(),
            to.timestamp_millis(),
        );
        let result = match answer {
            Ok(bars) => Ok(bars
                .iter()
                .filter_map(|b| bar(symbol, timeframe, b))
                .collect()),
            Err(error) => {
                let text = short(error.to_string());
                if self.plugin.is_disabled() {
                    self.stopped(&text);
                }
                Err(text)
            }
        };
        self.harvest();
        result
    }

    fn reset(&mut self) {
        self.plugin.reset();
        self.failures = 0;
        for watched in self.watched.values_mut() {
            watched.faults = 0;
        }
        let mut status = lock(&self.status);
        status.phase = Phase::Ready;
        status.last_error = None;
        status.rejected.clear();
        drop(status);
        self.due = Instant::now();
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Watch { symbols, ticks } => self.watch(symbols, &ticks),
            Command::Unwatch(symbols) => self.unwatch(&symbols),
            Command::Snapshot { symbol, reply } => {
                if !reply.is_closed() {
                    let _ = reply.send(self.snapshot_of(&symbol));
                }
            }
            Command::History {
                symbol,
                timeframe,
                label,
                from,
                to,
                reply,
            } => {
                // Nobody is left waiting for the answer: do not spend a call on it.
                if !reply.is_closed() {
                    let _ = reply.send(self.history(&symbol, &timeframe, &label, from, to));
                }
            }
            Command::Reset => self.reset(),
            Command::Stop => {}
        }
    }
}

/// Answers what is asked of a plugin that could not be started, until it is told to stop.
fn refuse_all(commands: &Receiver<Command>, why: &str) {
    while let Ok(command) = commands.recv() {
        match command {
            Command::Snapshot { reply, .. } => {
                let _ = reply.send(Err(why.to_string()));
            }
            Command::History { reply, .. } => {
                let _ = reply.send(Err(why.to_string()));
            }
            Command::Stop => return,
            _ => {}
        }
    }
}

fn start(spec: &Spec) -> Result<Plugin, String> {
    let mut plugin = spec
        .host
        .load(&spec.package, &spec.grant, spec.credentials.clone())
        .map_err(|e| short(e.to_string()))?;
    let settings: Vec<(&str, &str)> = spec
        .settings
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    plugin
        .configure(&settings)
        .map_err(|e| format!("It did not accept its settings: {}", short(e.to_string())))?;
    Ok(plugin)
}

fn run(
    spec: Spec,
    commands: &Receiver<Command>,
    status: SharedStatus,
    notes: Notes,
    stop: &AtomicBool,
) {
    let plugin = match start(&spec) {
        Ok(plugin) => plugin,
        Err(why) => {
            lock(&status).phase = Phase::Failed(why.clone());
            return refuse_all(commands, &why);
        }
    };
    let snapshot = plugin
        .manifest()
        .market_data
        .as_ref()
        .is_some_and(|m| m.snapshot);
    lock(&status).phase = Phase::Ready;
    let mut worker = Worker {
        feed_id: spec.feed_id,
        plugin,
        pace: spec.pace,
        status,
        notes,
        watched: BTreeMap::new(),
        next_instrument: 1,
        snapshot,
        failures: 0,
        due: Instant::now(),
        last_round: 0,
    };
    worker.harvest();
    while !stop.load(Ordering::Relaxed) {
        let polling = !worker.watched.is_empty() && !worker.is_faulted();
        let wait = if polling {
            worker.due.saturating_duration_since(Instant::now())
        } else {
            IDLE
        };
        // Everything already asked for is done before the next round.
        let first = match commands.recv_timeout(wait) {
            Ok(command) => Some(command),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let mut next = first;
        while let Some(command) = next {
            if matches!(command, Command::Stop) || stop.load(Ordering::Relaxed) {
                return;
            }
            worker.handle(command);
            next = match commands.try_recv() {
                Ok(command) => Some(command),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => return,
            };
        }
        if !worker.watched.is_empty() && !worker.is_faulted() && Instant::now() >= worker.due {
            worker.round(stop);
        }
    }
}
