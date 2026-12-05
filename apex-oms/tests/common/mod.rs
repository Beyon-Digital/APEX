//! A fake venue, a journal whose commits can be held or failed, and the rig that joins them.
#![allow(dead_code)]

use apex_journal::{Actor, ActorKind, DeviceKey, Journal, JournalError, NewEvent, Options, Record};
use apex_model::{ClientOrderId, Notional, OrderState, Px, Qty, TradeId, VenueOrderId};
use apex_oms::{
    CommitFuture, EventLog, FillReport, NewOrder, Oms, OmsConfig, OrderKind, RiskLimits, Side,
    Venue, VenueError, VenueOrder,
};
use async_trait::async_trait;
use chrono::NaiveDate;
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

pub fn qty(text: &str) -> Qty {
    text.parse().unwrap()
}

pub fn px(text: &str) -> Px {
    text.parse().unwrap()
}

pub fn money(text: &str) -> Notional {
    text.parse().unwrap()
}

pub fn day(d: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 12, d).unwrap()
}

pub fn actor() -> Actor {
    Actor::new(ActorKind::User, "tester")
}

pub fn order(side: Side, quantity: &str, kind: OrderKind) -> NewOrder {
    NewOrder::new("NSE:INFY", side, qty(quantity), kind)
}

pub fn buy(quantity: &str, price: &str) -> NewOrder {
    order(Side::Buy, quantity, OrderKind::Limit { price: px(price) })
}

pub fn sell(quantity: &str, price: &str) -> NewOrder {
    order(Side::Sell, quantity, OrderKind::Limit { price: px(price) })
}

pub fn venue_id(id: &ClientOrderId) -> VenueOrderId {
    VenueOrderId::new(format!("V-{id}")).unwrap()
}

/// A trade of an order APEX placed.
pub fn fill_of(order: &NewOrder, trade: &str, quantity: &str, price: &str) -> FillReport {
    FillReport {
        client_order_id: Some(order.client_order_id.clone()),
        venue_order_id: Some(venue_id(&order.client_order_id)),
        instrument: order.instrument.clone(),
        side: order.side,
        trade_id: TradeId::new(trade).unwrap(),
        quantity: qty(quantity),
        price: px(price),
        fee: Notional::ZERO,
        day: None,
    }
}

/// A trade of an order APEX knows nothing about.
pub fn outside_fill(side: Side, trade: &str, quantity: &str, price: &str) -> FillReport {
    FillReport {
        client_order_id: None,
        venue_order_id: None,
        instrument: "NSE:INFY".into(),
        side,
        trade_id: TradeId::new(trade).unwrap(),
        quantity: qty(quantity),
        price: px(price),
        fee: Notional::ZERO,
        day: None,
    }
}

type PlaceHook = Box<dyn Fn(&NewOrder) + Send>;

/// Contacts nothing. Replies are scripted; without a script it accepts.
pub struct FakeVenue {
    id: &'static str,
    pub placed: Mutex<Vec<NewOrder>>,
    pub cancels: Mutex<Vec<(ClientOrderId, Option<VenueOrderId>)>>,
    pub lookups_made: Mutex<Vec<ClientOrderId>>,
    place_replies: Mutex<VecDeque<Result<(), VenueError>>>,
    cancel_replies: Mutex<VecDeque<Result<(), VenueError>>>,
    found: Mutex<HashMap<ClientOrderId, Result<Option<VenueOrder>, String>>>,
    on_place: Mutex<Option<PlaceHook>>,
    /// While set, `place` never returns.
    pub hang: AtomicBool,
    answer: Mutex<Option<watch::Receiver<bool>>>,
}

impl FakeVenue {
    pub fn named(id: &'static str) -> Arc<Self> {
        Arc::new(Self {
            id,
            placed: Mutex::default(),
            cancels: Mutex::default(),
            lookups_made: Mutex::default(),
            place_replies: Mutex::default(),
            cancel_replies: Mutex::default(),
            found: Mutex::default(),
            on_place: Mutex::default(),
            hang: AtomicBool::new(false),
            answer: Mutex::default(),
        })
    }

    pub fn paper() -> Arc<Self> {
        Self::named("paper")
    }

    pub fn placed(&self) -> usize {
        self.placed.lock().unwrap().len()
    }

    pub fn reply_to_place(&self, reply: Result<(), VenueError>) {
        self.place_replies.lock().unwrap().push_back(reply);
    }

    pub fn reply_to_cancel(&self, reply: Result<(), VenueError>) {
        self.cancel_replies.lock().unwrap().push_back(reply);
    }

    /// `place` takes the order but does not answer until `true` is sent.
    pub fn hold_answers(&self) -> watch::Sender<bool> {
        let (release, held) = watch::channel(false);
        *self.answer.lock().unwrap() = Some(held);
        release
    }

    pub fn knows(&self, id: &ClientOrderId, found: Result<Option<VenueOrder>, String>) {
        self.found.lock().unwrap().insert(id.clone(), found);
    }

    pub fn on_place(&self, hook: impl Fn(&NewOrder) + Send + 'static) {
        *self.on_place.lock().unwrap() = Some(Box::new(hook));
    }
}

#[async_trait]
impl Venue for FakeVenue {
    fn id(&self) -> &str {
        self.id
    }

    async fn place(&self, order: &NewOrder) -> Result<VenueOrderId, VenueError> {
        self.placed.lock().unwrap().push(order.clone());
        if let Some(hook) = self.on_place.lock().unwrap().as_ref() {
            hook(order);
        }
        if self.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        let held = self.answer.lock().unwrap().clone();
        if let Some(mut held) = held {
            let _ = held.wait_for(|open| *open).await;
        }
        tokio::task::yield_now().await;
        let reply = self.place_replies.lock().unwrap().pop_front();
        reply
            .unwrap_or(Ok(()))
            .map(|()| venue_id(&order.client_order_id))
    }

    async fn cancel(
        &self,
        client_order_id: &ClientOrderId,
        venue_order_id: Option<&VenueOrderId>,
    ) -> Result<(), VenueError> {
        self.cancels
            .lock()
            .unwrap()
            .push((client_order_id.clone(), venue_order_id.cloned()));
        self.cancel_replies
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Ok(()))
    }

    async fn lookup(&self, client_order_id: &ClientOrderId) -> Result<Option<VenueOrder>, String> {
        self.lookups_made
            .lock()
            .unwrap()
            .push(client_order_id.clone());
        self.found
            .lock()
            .unwrap()
            .get(client_order_id)
            .cloned()
            .unwrap_or(Ok(None))
    }
}

/// A real journal with faults that can be switched on.
pub struct TestLog {
    journal: Journal,
    broken: AtomicBool,
    fail_commit_of: Mutex<Option<&'static str>>,
    hold: Mutex<Option<(&'static str, watch::Receiver<bool>)>>,
    queue_full: AtomicBool,
}

impl TestLog {
    fn new(journal: Journal) -> Arc<Self> {
        Arc::new(Self {
            journal,
            broken: AtomicBool::new(false),
            fail_commit_of: Mutex::default(),
            hold: Mutex::default(),
            queue_full: AtomicBool::new(false),
        })
    }

    /// Every append from now on is refused, as by a poisoned journal.
    pub fn break_now(&self) {
        self.broken.store(true, Ordering::SeqCst);
    }

    /// The next event of this kind is taken but never reaches the disk, and the journal is
    /// broken from then on.
    pub fn fail_commit_of(&self, kind: &'static str) {
        *self.fail_commit_of.lock().unwrap() = Some(kind);
    }

    /// The next append is refused because the queue is full; the journal itself is fine.
    pub fn refuse_once(&self) {
        self.queue_full.store(true, Ordering::SeqCst);
    }

    /// Commits of this kind do not resolve until `true` is sent.
    pub fn hold(&self, kind: &'static str) -> watch::Sender<bool> {
        let (release, held) = watch::channel(false);
        *self.hold.lock().unwrap() = Some((kind, held));
        release
    }

    pub fn records(&self) -> Vec<Record> {
        let mut out = Vec::new();
        self.journal.replay(1, |record| out.push(record)).unwrap();
        out
    }

    pub fn kinds(&self) -> Vec<String> {
        self.records().into_iter().map(|r| r.kind).collect()
    }

    pub fn journal(&self) -> &Journal {
        &self.journal
    }
}

fn poisoned() -> JournalError {
    JournalError::Poisoned("no space left".into())
}

impl EventLog for TestLog {
    fn append(&self, event: NewEvent) -> Result<CommitFuture, JournalError> {
        if self.broken.load(Ordering::SeqCst) {
            return Err(poisoned());
        }
        if self.queue_full.swap(false, Ordering::SeqCst) {
            return Err(JournalError::QueueFull);
        }
        if *self.fail_commit_of.lock().unwrap() == Some(event.kind.as_str()) {
            self.break_now();
            return Ok(Box::pin(async { Err(poisoned()) }));
        }
        let held = self
            .hold
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(kind, _)| *kind == event.kind)
            .map(|(_, held)| held.clone());
        let pending = self.journal.append(event)?;
        match held {
            None => Ok(Box::pin(pending)),
            Some(mut held) => Ok(Box::pin(async move {
                let _ = held.wait_for(|open| *open).await;
                pending.await
            })),
        }
    }

    fn replay(&self, visit: &mut dyn FnMut(Record)) -> Result<(), JournalError> {
        self.journal.replay(1, visit)
    }
}

/// A directory removed when dropped.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "apex-oms-test-{}-{nanos}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// An order manager over a journal in a temporary directory, with a calendar the test turns.
pub struct Rig {
    pub oms: Arc<Oms>,
    pub log: Arc<TestLog>,
    pub today: Arc<Mutex<NaiveDate>>,
    pub limits: RiskLimits,
    pub key: DeviceKey,
    pub dir: TempDir,
}

impl Rig {
    pub async fn new(limits: RiskLimits) -> Rig {
        let key = DeviceKey::generate().unwrap();
        let today = Arc::new(Mutex::new(day(7)));
        Self::open(TempDir::new(), key, today, limits).await
    }

    pub async fn unlimited() -> Rig {
        Self::new(RiskLimits::unlimited()).await
    }

    async fn open(
        dir: TempDir,
        key: DeviceKey,
        today: Arc<Mutex<NaiveDate>>,
        limits: RiskLimits,
    ) -> Rig {
        let journal = Journal::open(dir.path(), &key, Options::default()).unwrap();
        let log = TestLog::new(journal);
        let clock = today.clone();
        let oms = Oms::open(
            log.clone(),
            OmsConfig {
                limits: limits.clone(),
            },
            Arc::new(move || *clock.lock().unwrap()),
        )
        .await
        .unwrap();
        Rig {
            oms: Arc::new(oms),
            log,
            today,
            limits,
            key,
            dir,
        }
    }

    pub fn set_day(&self, d: u32) {
        *self.today.lock().unwrap() = day(d);
    }

    /// Close everything and open again on the same directory.
    pub async fn restart(self) -> Rig {
        let Rig {
            oms,
            log,
            today,
            limits,
            key,
            dir,
        } = self;
        drop(oms);
        assert_eq!(Arc::strong_count(&log), 1, "something still holds the log");
        drop(log);
        Self::open(dir, key, today, limits).await
    }

    /// A second manager on a copy of what the disk holds right now, as after a crash. The first
    /// one is untouched.
    pub async fn crash_image(&self) -> Rig {
        let copy = TempDir::new();
        for name in [apex_journal::JOURNAL_FILE, apex_journal::CHECKPOINT_FILE] {
            std::fs::copy(self.dir.path().join(name), copy.path().join(name)).unwrap();
        }
        let today = Arc::new(Mutex::new(*self.today.lock().unwrap()));
        Self::open(copy, self.key.clone(), today, self.limits.clone()).await
    }

    pub fn state(&self, order: &NewOrder) -> OrderState {
        self.oms.order(&order.client_order_id).unwrap().life.state()
    }

    pub fn position(&self) -> Qty {
        self.oms.position("paper", "NSE:INFY").quantity
    }
}

/// Wait until `done` holds, for at most five seconds.
pub async fn eventually(what: &str, done: impl Fn() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}
