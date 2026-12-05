//! Shadow mode: the audit journal v2 runs next to the live order path, fed with the same events,
//! with no say over any of them. The JSONL ledger, the risk engine and the order manager stay
//! authoritative.
//!
//! Nothing here may block or slow an order: events are offered to a bounded queue and one
//! dedicated thread does all the rest. A full queue loses the event and records the gap.
//!
//! Design: `docs/superpowers/specs/2026-12-05-phase3-wiring-design.md`.

mod book;
mod breaks;
mod record;
mod status;
mod worker;

#[cfg(test)]
mod tests;

pub use status::{JournalState, JournalStatusDto};

use apex_core::application::order_trade_manager::OrderTradeManager;
use apex_core::domain::models::OrderSide;
use apex_core::ports::audit::{OrderAuditEvent, OrderAuditSink};
use apex_journal::Journal;
use record::Observation;
use serde_json::json;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};
use tauri::Emitter;

/// The journal, under the runtime data directory.
pub const JOURNAL_DIR: &str = "journal";
/// Where the journal's device key is kept, apart from the journal it signs.
pub const KEY_DIR: &str = "keys";
pub const KEY_FILE: &str = "journal-device.key";
/// Events that may wait for the shadow thread.
const QUEUE_CAPACITY: usize = 4096;
/// How often the shadow's book is compared with the app's positions.
const COMPARE_EVERY: Duration = Duration::from_secs(30);

pub struct ShadowOptions {
    /// The runtime data directory.
    pub data_dir: PathBuf,
    pub queue_capacity: usize,
    pub compare_every: Duration,
    /// The shadow thread takes this before each message, so a test can stall it.
    #[cfg(test)]
    pub hold: Option<Arc<Mutex<()>>>,
}

impl ShadowOptions {
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            queue_capacity: QUEUE_CAPACITY,
            compare_every: COMPARE_EVERY,
            #[cfg(test)]
            hold: None,
        }
    }
}

/// One position as the app holds it.
pub struct AppPosition {
    pub broker_id: String,
    pub symbol: String,
    /// Signed: negative when short.
    pub quantity: f64,
}

/// The app's positions at one moment.
pub struct AppBook {
    /// The brokers whose positions can be relied on now.
    pub brokers: Vec<String>,
    pub positions: Vec<AppPosition>,
}

enum Message {
    Event(Box<Observation>),
    /// This many events were lost here.
    Gap(u64),
    /// Answered once everything before it is on disk.
    #[cfg(test)]
    Flush(SyncSender<()>),
    #[cfg(test)]
    Compare(Box<AppBook>, SyncSender<()>),
    #[cfg(test)]
    Look(Look),
    Shutdown(SyncSender<()>),
}

/// A test's look at the shadow order manager.
#[cfg(test)]
type Look = Box<dyn FnOnce(Option<&apex_oms::Oms>) + Send>;

#[derive(Default)]
struct Live {
    status: JournalStatusDto,
    journal: Option<Arc<Journal>>,
}

/// What the shadow thread and its callers share.
struct Core {
    data_dir: PathBuf,
    live: Mutex<Live>,
    /// Events lost since the last gap marker. Held only while offering to the queue.
    owed: Mutex<u64>,
    dropped: AtomicU64,
    failed: AtomicU64,
    app: OnceLock<tauri::AppHandle>,
    /// Reads the app's positions.
    positions: OnceLock<PositionSource>,
}

type PositionSource = Box<dyn Fn() -> AppBook + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Core {
    fn owed(&self) -> MutexGuard<'_, u64> {
        lock(&self.owed)
    }

    fn take_owed(&self) -> u64 {
        std::mem::take(&mut *self.owed())
    }

    fn count_dropped(&self, events: u64) {
        self.dropped.fetch_add(events, Ordering::SeqCst);
    }

    fn failed(&self, what: &str, error: &str) {
        self.failed.fetch_add(1, Ordering::SeqCst);
        tracing::warn!(event = what, %error, "the shadow could not apply an event");
    }

    fn opened(&self, journal: Arc<Journal>, recovered: u64) {
        let mut live = lock(&self.live);
        live.status.state = JournalState::Open;
        live.status.recovered = recovered;
        live.status.journal_id = Some(journal.journal_id().to_string());
        live.status.public_key = Some(journal.public_key().to_string());
        tracing::info!(
            journal = %journal.journal_id(),
            records = journal.head().seq,
            "audit journal open and verified (shadow mode)"
        );
        live.journal = Some(journal);
    }

    fn stop_using_journal(&self, reason: &str) {
        let mut live = lock(&self.live);
        live.status.state = JournalState::Failed;
        live.status.error = Some(reason.to_string());
        live.status.shadow.running = false;
        live.journal = None;
    }

    fn book(&self, book: &book::ShadowBook) {
        let anomalies = book.oms().anomalies().len() as u64;
        let mut live = lock(&self.live);
        live.status.shadow.running = true;
        live.status.shadow.anomalies = anomalies;
    }

    /// The shadow order manager cannot run. Events are still recorded.
    fn book_off(&self, reason: &str) {
        {
            let mut live = lock(&self.live);
            live.status.shadow.running = false;
            live.status.shadow.error = Some(reason.to_string());
        }
        tracing::error!(%reason, "the shadow order manager is off; events are still journalled");
        self.say(
            "journal.shadow_unavailable",
            "The shadow order manager is off; orders and trading are unaffected",
            false,
            Some(reason.to_string()),
        );
    }

    /// The journal could not be opened. APEX carries on as it would without it.
    fn unavailable(&self, reason: &str) {
        self.stop_using_journal(reason);
        tracing::error!(%reason, "the audit journal is NOT available; trading continues on the existing audit ledger");
        self.say(
            "journal.unavailable",
            "The audit journal could not be opened; trading continues on the existing audit ledger",
            false,
            Some(reason.to_string()),
        );
    }

    /// The journal stopped during the run.
    fn broke(&self, reason: &str) {
        self.stop_using_journal(reason);
        tracing::error!(%reason, "the audit journal FAILED and is not recording until APEX restarts");
        self.say(
            "journal.failed",
            "The audit journal stopped recording until APEX restarts; the existing audit ledger is unaffected",
            false,
            Some(reason.to_string()),
        );
    }

    fn compared(&self, breaks: Vec<status::JournalBreakDto>) {
        let mut live = lock(&self.live);
        live.status.shadow.last_compared_at = Some(chrono::Utc::now().to_rfc3339());
        live.status.breaks = breaks;
    }

    fn closing(&self) {
        let mut live = lock(&self.live);
        live.journal = None;
        live.status.shadow.running = false;
    }

    fn closed(&self) {
        let mut live = lock(&self.live);
        if live.status.state != JournalState::Failed {
            live.status.state = JournalState::Closed;
        }
    }

    /// An entry in the activity record. Called only when a condition changes.
    fn say(&self, action: &str, summary: &str, ok: bool, details: Option<String>) {
        let entry = crate::activity::ActivityDto {
            id: uuid::Uuid::new_v4().to_string(),
            ts: chrono::Utc::now().to_rfc3339(),
            actor: "system".into(),
            action: action.into(),
            kind: "system".into(),
            target_id: "journal".into(),
            summary: summary.into(),
            ok,
            details,
        };
        if let Err(error) = crate::activity::append(&self.data_dir, &entry) {
            tracing::error!(%error, action, "could not write the journal's activity entry");
        }
        if let Some(app) = self.app.get() {
            let _ = app.emit("activity-added", &entry);
        }
    }
}

/// The handle to the shadow thread.
pub struct Shadow {
    queue: SyncSender<Message>,
    core: Arc<Core>,
}

impl Shadow {
    /// Start the shadow. The journal is opened and verified on its own thread, so this returns at
    /// once and never fails: what goes wrong is reported by [`status`](Self::status).
    pub fn start(options: ShadowOptions) -> Arc<Shadow> {
        let (queue, inbox) = mpsc::sync_channel(options.queue_capacity.max(1));
        let core = Arc::new(Core {
            data_dir: options.data_dir.clone(),
            live: Mutex::new(Live {
                status: JournalStatusDto {
                    directory: options.data_dir.join(JOURNAL_DIR).display().to_string(),
                    ..JournalStatusDto::default()
                },
                journal: None,
            }),
            owed: Mutex::new(0),
            dropped: AtomicU64::new(0),
            failed: AtomicU64::new(0),
            app: OnceLock::new(),
            positions: OnceLock::new(),
        });
        let shared = core.clone();
        let thread = std::thread::Builder::new()
            .name("apex-shadow".into())
            .spawn(move || {
                let watched = shared.clone();
                let run = AssertUnwindSafe(move || worker::run(shared, options, inbox));
                // A bug in here must not be silent. Callers carry on either way.
                if catch_unwind(run).is_err() {
                    watched.broke("the shadow thread panicked");
                }
            });
        if let Err(error) = thread {
            core.unavailable(&format!("the shadow thread could not start: {error}"));
        }
        Arc::new(Shadow { queue, core })
    }

    /// Offer one event. Never waits for the shadow thread or the disk.
    fn offer(&self, message: Message) {
        let mut owed = self.core.owed();
        // The marker of an earlier loss goes in first, so that the gap is where it happened.
        if *owed > 0 && self.queue.try_send(Message::Gap(*owed)).is_ok() {
            *owed = 0;
        }
        let sent = *owed == 0
            && match self.queue.try_send(message) {
                Ok(()) => true,
                Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) => false,
            };
        if !sent {
            *owed += 1;
            self.core.count_dropped(1);
        }
    }

    fn observation(&self, observation: Observation) {
        self.offer(Message::Event(Box::new(observation)));
    }

    /// An event of the order trail, and whether the audit ledger took it.
    #[cfg(test)]
    pub fn observe(&self, event: &OrderAuditEvent, ledger_recorded: bool) {
        self.observation(Observation::new(event.clone(), Some(ledger_recorded)));
    }

    fn risk(&self, name: &str, actor: &str, data: serde_json::Value) {
        let event = OrderAuditEvent {
            order_id: String::new(),
            broker_id: String::new(),
            event: name.into(),
            actor: actor.into(),
            source: None,
            data,
        };
        self.observation(Observation::new(event, None));
    }

    /// The halt and day P&L the risk engine started this run with.
    pub fn risk_state(
        &self,
        halted: bool,
        reason: Option<String>,
        session_pnl: f64,
        max_daily_loss: f64,
    ) {
        self.risk(
            "risk_state",
            "system",
            json!({
                "halted": halted,
                "reason": reason,
                "session_pnl": session_pnl,
                "max_daily_loss": max_daily_loss,
            }),
        );
    }

    /// Someone reset the trading halt. The figures are those from before the reset.
    pub fn risk_reset(
        &self,
        actor: &str,
        was_halted: bool,
        reason: Option<String>,
        session_pnl: f64,
        max_daily_loss: f64,
    ) {
        self.risk(
            "risk_reset",
            actor,
            json!({
                "was_halted": was_halted,
                "reason": reason,
                "session_pnl": session_pnl,
                "max_daily_loss": max_daily_loss,
            }),
        );
    }

    /// Where activity entries are announced once the window exists.
    pub fn set_app_handle(&self, app: tauri::AppHandle) {
        let _ = self.core.app.set(app);
    }

    /// Reads the end of the checkpoint file: not for the order path.
    pub fn status(&self) -> JournalStatusDto {
        let (mut status, journal) = {
            let live = lock(&self.core.live);
            (live.status.clone(), live.journal.clone())
        };
        status.open = status.state == JournalState::Open;
        status.verified = status.open;
        status.dropped_events = self.core.dropped.load(Ordering::SeqCst);
        status.failed_events = self.core.failed.load(Ordering::SeqCst);
        if let Some(journal) = journal {
            status.last_seq = Some(journal.head().seq);
            status.last_checkpoint = status::last_checkpoint(
                &self.core.data_dir.join(JOURNAL_DIR),
                journal.journal_id(),
                &journal.public_key(),
            );
        }
        status
    }

    /// Look at the shadow order manager after everything offered so far. `None` if it is off.
    #[cfg(test)]
    pub fn with_book<T: Send + 'static>(
        &self,
        look: impl FnOnce(&apex_oms::Oms) -> T + Send + 'static,
    ) -> Option<T> {
        let (reply, answer) = mpsc::sync_channel(1);
        let look = Box::new(move |oms: Option<&apex_oms::Oms>| {
            let _ = reply.send(oms.map(look));
        });
        self.queue.send(Message::Look(look)).ok()?;
        answer
            .recv_timeout(Duration::from_secs(60))
            .expect("the shadow thread did not answer")
    }

    /// Compare against the positions of this order manager: the paper account, and the others
    /// that may be sent orders while they are signed in.
    pub fn watch_orders(&self, otm: &Arc<OrderTradeManager>) {
        // Weak: the order manager holds the sink that holds this handle.
        let otm = Arc::downgrade(otm);
        self.watch_positions(move || {
            let Some(otm) = otm.upgrade() else {
                return AppBook {
                    brokers: Vec::new(),
                    positions: Vec::new(),
                };
            };
            let mut brokers = otm.authenticated_broker_ids();
            brokers.retain(|broker| apex_oms::ORDER_VENUES.contains(&broker.as_str()));
            let positions = otm
                .get_positions()
                .into_iter()
                .map(|position| AppPosition {
                    quantity: match position.side {
                        OrderSide::Buy => position.quantity,
                        OrderSide::Sell => -position.quantity.abs(),
                    },
                    broker_id: position.broker_id,
                    symbol: position.symbol.0,
                })
                .collect();
            AppBook { brokers, positions }
        });
    }

    /// Where the app's positions are read from when it is time to compare. Set once.
    pub fn watch_positions(&self, source: impl Fn() -> AppBook + Send + Sync + 'static) {
        let _ = self.core.positions.set(Box::new(source));
    }

    /// Compare now with the positions the watched source reads.
    #[cfg(test)]
    pub fn compare_watched(&self) {
        if let Some(read) = self.core.positions.get() {
            self.compare_now(read());
        }
    }

    /// Compare now, after everything offered so far.
    #[cfg(test)]
    pub fn compare_now(&self, app: AppBook) {
        let (done, finished) = mpsc::sync_channel(1);
        let message = Message::Compare(Box::new(app), done);
        if self.queue.send(message).is_ok() {
            finished
                .recv_timeout(Duration::from_secs(60))
                .expect("the shadow thread did not answer");
        }
    }

    /// Wait until everything offered so far is on disk.
    #[cfg(test)]
    pub fn flush(&self) {
        let (done, finished) = mpsc::sync_channel(1);
        if self.queue.send(Message::Flush(done)).is_ok() {
            finished
                .recv_timeout(Duration::from_secs(60))
                .expect("the shadow thread did not answer");
        }
    }

    /// Work off the queue and close the journal, waiting at most `timeout`. Returns whether it
    /// finished.
    pub fn shutdown(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let (done, finished) = mpsc::sync_channel(1);
        let mut message = Message::Shutdown(done);
        loop {
            match self.queue.try_send(message) {
                Ok(()) => break,
                // Already gone.
                Err(TrySendError::Disconnected(_)) => return true,
                Err(TrySendError::Full(back)) => message = back,
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        finished
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .is_ok()
    }
}

/// The order audit sink with the shadow listening. The inner sink is asked first and its answer
/// is returned unchanged.
pub struct ShadowSink<S> {
    inner: S,
    shadow: Arc<Shadow>,
}

impl<S: OrderAuditSink> ShadowSink<S> {
    pub fn new(inner: S, shadow: Arc<Shadow>) -> Self {
        Self { inner, shadow }
    }
}

impl<S: OrderAuditSink> OrderAuditSink for ShadowSink<S> {
    fn record(&self, event: OrderAuditEvent) -> Result<(), String> {
        let copy = event.clone();
        let result = self.inner.record(event);
        self.shadow
            .observation(Observation::new(copy, Some(result.is_ok())));
        result
    }
}
