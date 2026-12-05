//! The shadow thread. It owns the journal; nothing here runs on the order path.

use super::book::ShadowBook;
use super::breaks::{Breaks, Changes};
use super::record::Observation;
use super::status::JournalBreakDto;
use super::{AppBook, Core, Message, ShadowOptions, JOURNAL_DIR, KEY_DIR, KEY_FILE};
use apex_journal::{
    Actor, ActorKind, DeviceKey, Journal, JournalError, NewEvent, Options, Pending,
    CHECKPOINT_FILE, JOURNAL_FILE,
};
use apex_model::Notional;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Lost events are written to the activity record at most this often.
const GAP_NOTICE_EVERY: Duration = Duration::from_secs(60);

fn own_actor(session: &str) -> Actor {
    Actor::new(ActorKind::System, "apex-tauri").with_session(session)
}

/// Appends to the journal. A full journal queue is waited out here, off the order path, so the
/// pressure reaches the shadow's own bounded queue, which drops with a gap.
struct Writer {
    journal: Arc<Journal>,
    last: Option<Pending>,
}

impl Writer {
    async fn append(&mut self, event: NewEvent) -> Result<(), JournalError> {
        loop {
            match self.journal.append(event.clone()) {
                Ok(pending) => {
                    self.last = Some(pending);
                    return Ok(());
                }
                Err(JournalError::QueueFull) => match self.last.take() {
                    Some(pending) => {
                        pending.await?;
                    }
                    None => tokio::time::sleep(Duration::from_millis(5)).await,
                },
                Err(error) => return Err(error),
            }
        }
    }

    /// Wait for everything appended so far.
    async fn sync(&mut self) -> Result<(), JournalError> {
        if let Some(pending) = self.last.take() {
            pending.await?;
        }
        Ok(())
    }
}

/// One run with an open journal.
struct Session {
    id: String,
    writer: Writer,
    /// `None` while the shadow order manager is off.
    book: Option<ShadowBook>,
}

/// Open the journal, making its device key if, and only if, there is no journal yet.
fn open_journal(data_dir: &Path) -> Result<Journal, String> {
    let dir = data_dir.join(JOURNAL_DIR);
    let key_path = data_dir.join(KEY_DIR).join(KEY_FILE);
    if !key_path.exists() {
        if dir.join(JOURNAL_FILE).exists() || dir.join(CHECKPOINT_FILE).exists() {
            return Err(format!(
                "the journal's device key is missing at {}; no new key was made, because a new one could not continue this journal",
                key_path.display()
            ));
        }
        private_dir(&data_dir.join(KEY_DIR))?;
    }
    let key = DeviceKey::load_or_create(&key_path).map_err(|e| e.to_string())?;
    Journal::open(&dir, &key, Options::default()).map_err(|e| e.to_string())
}

fn private_dir(dir: &Path) -> Result<(), String> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder
        .create(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))
}

impl Session {
    async fn open(core: &Core) -> Result<Session, String> {
        let journal = Arc::new(open_journal(&core.data_dir)?);
        let id = uuid::Uuid::new_v4().to_string();
        let recovered = journal.recoveries().len() as u64;
        let mut session = Session {
            id: id.clone(),
            writer: Writer {
                journal: journal.clone(),
                last: None,
            },
            book: None,
        };
        session
            .note(
                "shadow.session",
                json!({"session": id, "version": env!("CARGO_PKG_VERSION")}),
            )
            .await
            .map_err(|e| e.to_string())?;
        session.writer.sync().await.map_err(|e| e.to_string())?;
        core.opened(journal.clone(), recovered);
        match ShadowBook::open(journal, &id).await {
            Ok(book) => {
                core.book(&book);
                session.book = Some(book);
            }
            Err(reason) => core.book_off(&reason),
        }
        if recovered > 0 {
            core.say(
                "journal.recovered",
                "The audit journal had an unfinished end from an interrupted write; it was moved to quarantine",
                true,
                None,
            );
        }
        Ok(session)
    }

    /// Append a record of the shadow's own.
    async fn note(&mut self, kind: &str, payload: Value) -> Result<(), JournalError> {
        let event = NewEvent::new(own_actor(&self.id), kind, payload);
        self.writer.append(event).await
    }

    async fn record(&mut self, core: &Core, observation: Observation) -> Result<(), JournalError> {
        let event = match observation.to_journal(&self.id) {
            Ok(event) => event,
            Err(error) => {
                core.failed(&observation.event.event, &error);
                return Ok(());
            }
        };
        match self.writer.append(event).await {
            Ok(()) => {}
            Err(JournalError::InvalidEvent(error)) => {
                core.failed(&observation.event.event, &error);
            }
            Err(error) => return Err(error),
        }
        self.apply(core, &observation).await
    }

    /// Feed the shadow order manager.
    async fn apply(&mut self, core: &Core, observation: &Observation) -> Result<(), JournalError> {
        let event = &observation.event;
        let Some(book) = &mut self.book else {
            return Ok(());
        };
        if !ShadowBook::concerns(&event.broker_id) {
            return Ok(());
        }
        // The order manager waits for its own records, so before it writes any, what is queued
        // goes to disk and leaves it room.
        if ShadowBook::may_write(&event.event) {
            self.writer.sync().await?;
        }
        if let Err(error) = book.apply(observation, observation.actor(&self.id)).await {
            core.failed(&event.event, &error);
        }
        match book.oms().unavailable() {
            Some(reason) => {
                self.book = None;
                core.book_off(&reason);
            }
            None => core.book(book),
        }
        Ok(())
    }
}

struct Worker {
    core: Arc<Core>,
    /// `None` while the journal is unavailable.
    session: Option<Session>,
    lost: u64,
    lost_said: Option<Instant>,
    breaks: Breaks,
}

impl Worker {
    async fn handle(&mut self, message: Message) {
        match message {
            Message::Event(mut observation) => match &mut self.session {
                Some(session) => {
                    observation.redact();
                    let result = session.record(&self.core, *observation).await;
                    self.check(result);
                }
                None => self.core.count_dropped(1),
            },
            Message::Gap(dropped) => self.gap(dropped).await,
            #[cfg(test)]
            Message::Flush(done) => {
                self.settle().await;
                let _ = done.send(());
            }
            #[cfg(test)]
            Message::Compare(app, done) => {
                self.compare(&app).await;
                let _ = done.send(());
            }
            #[cfg(test)]
            Message::Look(look) => look(
                self.session
                    .as_ref()
                    .and_then(|session| session.book.as_ref())
                    .map(ShadowBook::oms),
            ),
            Message::Shutdown(_) => {}
        }
    }

    async fn gap(&mut self, dropped: u64) {
        let Some(session) = &mut self.session else {
            return; // counted when it was lost
        };
        tracing::warn!(
            dropped,
            "the shadow journal queue was full; events were lost"
        );
        let result = session
            .note(
                "shadow.gap",
                json!({"dropped": dropped, "reason": "queue_full"}),
            )
            .await;
        self.check(result);
        self.lost += dropped;
        if self
            .lost_said
            .is_none_or(|said| said.elapsed() >= GAP_NOTICE_EVERY)
        {
            self.say_losses();
        }
    }

    /// Put the losses not yet mentioned in the activity record.
    fn say_losses(&mut self) {
        if self.lost == 0 {
            return;
        }
        self.core.say(
            "journal.gap",
            "The audit journal fell behind and did not record some events",
            false,
            Some(format!("events_not_recorded={}", self.lost)),
        );
        self.lost = 0;
        self.lost_said = Some(Instant::now());
    }

    /// Compare the book with the app's positions and report what changed. Neither is changed.
    async fn compare(&mut self, app: &AppBook) {
        let Some(session) = &mut self.session else {
            return;
        };
        let Some(book) = &session.book else {
            return;
        };
        let (changes, errors) = self.breaks.compare(book.oms(), app);
        for error in errors {
            self.core.failed("compare", &error);
        }
        let mut result = Ok(());
        for change in &changes {
            if !change.appeared.is_empty() {
                if result.is_ok() {
                    result = session.writer.sync().await;
                }
                let actor = own_actor(&session.id);
                let recorded = book
                    .oms()
                    .reconcile(&change.broker, &change.snapshot, Notional::ZERO, actor)
                    .await;
                if let Err(error) = recorded {
                    self.core.failed("reconcile", &error.to_string());
                }
            }
            report(&self.core, change);
        }
        self.core.compared(self.breaks.confirmed());
        self.check(result);
    }

    /// Stop using a journal that has failed.
    fn check(&mut self, result: Result<(), JournalError>) {
        if let Err(error) = result {
            self.session = None;
            self.core.broke(&error.to_string());
        }
    }

    /// Write down any loss not yet written and wait for the disk.
    async fn settle(&mut self) {
        let owed = self.core.take_owed();
        if owed > 0 {
            self.gap(owed).await;
        }
        self.sync().await;
    }

    async fn sync(&mut self) {
        if let Some(session) = &mut self.session {
            let result = session.writer.sync().await;
            self.check(result);
        }
    }

    /// Finish and release the journal, which signs a final checkpoint.
    async fn close(&mut self) {
        self.settle().await;
        self.say_losses();
        self.core.closing();
        self.session = None;
    }
}

/// Put what a comparison changed in the log and the activity record.
fn report(core: &Core, change: &Changes) {
    let broker = &change.broker;
    if !change.appeared.is_empty() {
        let details = describe(&change.appeared);
        tracing::warn!(%broker, %details, "the shadow order book differs from the app's positions");
        core.say(
            "journal.break",
            &format!(
                "The shadow order book differs from the app's positions at {broker} ({} instrument(s)); nothing was changed",
                change.appeared.len()
            ),
            false,
            Some(details),
        );
    }
    if !change.cleared.is_empty() {
        let instruments: Vec<&str> = change
            .cleared
            .iter()
            .map(|b| b.instrument.as_str())
            .collect();
        let details = instruments.join(", ");
        tracing::info!(%broker, %details, "the shadow order book agrees with the app again");
        core.say(
            "journal.break_cleared",
            &format!(
                "The shadow order book agrees with the app's positions again at {broker} ({} instrument(s))",
                change.cleared.len()
            ),
            true,
            Some(details),
        );
    }
}

fn describe(breaks: &[JournalBreakDto]) -> String {
    breaks
        .iter()
        .map(|b| format!("{}: book {}, app {}", b.instrument, b.book, b.app))
        .collect::<Vec<_>>()
        .join("; ")
}

/// A queued message, or a loss that happened after everything queued.
fn queued(core: &Core, inbox: &Receiver<Message>) -> Result<Message, TryRecvError> {
    match inbox.try_recv() {
        Err(TryRecvError::Empty) => {}
        other => return other,
    }
    // Under the producers' lock an empty queue stays empty, so the marker lands in its place.
    let mut owed = core.owed();
    match inbox.try_recv() {
        Err(TryRecvError::Empty) if *owed > 0 => Ok(Message::Gap(std::mem::take(&mut *owed))),
        other => other,
    }
}

pub(super) fn run(core: Arc<Core>, options: ShadowOptions, inbox: Receiver<Message>) {
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            core.unavailable(&error.to_string());
            return;
        }
    };
    let session = match runtime.block_on(Session::open(&core)) {
        Ok(session) => Some(session),
        Err(reason) => {
            core.unavailable(&reason);
            None
        }
    };
    let mut worker = Worker {
        core: core.clone(),
        session,
        lost: 0,
        lost_said: None,
        breaks: Breaks::default(),
    };
    let every = options.compare_every;
    let mut next_compare = Instant::now() + every;
    // The app's positions, waiting for the queue to be worked off before they are compared.
    let mut due: Option<AppBook> = None;
    loop {
        if Instant::now() >= next_compare {
            next_compare = Instant::now() + every;
            due = core.positions.get().map(|read| read());
        }
        let message = match queued(&core, &inbox) {
            Ok(message) => Some(message),
            Err(TryRecvError::Disconnected) => break,
            Err(TryRecvError::Empty) => {
                if let Some(app) = due.take() {
                    runtime.block_on(worker.compare(&app));
                    continue;
                }
                runtime.block_on(worker.sync());
                match inbox.recv_timeout(next_compare.saturating_duration_since(Instant::now())) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            }
        };
        #[cfg(test)]
        let _stalled = options
            .hold
            .as_ref()
            .map(|hold| hold.lock().unwrap_or_else(|p| p.into_inner()));
        match message {
            Some(Message::Shutdown(done)) => {
                runtime.block_on(worker.close());
                core.closed();
                let _ = done.send(());
                return;
            }
            Some(message) => runtime.block_on(worker.handle(message)),
            None => {}
        }
    }
    runtime.block_on(worker.close());
    core.closed();
}
