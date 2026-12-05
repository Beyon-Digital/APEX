//! The journal handle and the single thread that owns the files.

use crate::record::{self, GENESIS_KIND, RECOVERED_KIND};
use crate::verify;
use crate::{
    now_us, sync_dir, Actor, ActorKind, Checkpoint, DeviceKey, Hash, JournalError, NewEvent,
    PublicKey, Record, VerifyOptions, CHECKPOINT_FILE, JOURNAL_FILE, LOCK_FILE, QUARANTINE_DIR,
};
use serde::Serialize;
use std::fs::{File, OpenOptions};
use std::future::Future;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock};
use std::task::{Context, Poll};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

#[derive(Debug, Clone)]
pub struct Options {
    /// Sign a checkpoint after this many records. 0 turns the count trigger off.
    pub checkpoint_every: u64,
    /// Sign a checkpoint once a record has gone this long without one.
    pub checkpoint_idle: Option<Duration>,
    /// Most records written under one fsync.
    pub max_batch: usize,
    /// Most appends waiting for the writer before `append` refuses.
    pub queue_capacity: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            checkpoint_every: 256,
            checkpoint_idle: Some(Duration::from_secs(1)),
            max_batch: 1024,
            queue_capacity: 8192,
        }
    }
}

/// A record that is on stable storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commit {
    pub seq: u64,
    pub hash: Hash,
}

/// An append on its way to the disk. Await it, or [`wait`](Pending::wait) on a thread that is not
/// running async tasks. Dropping it does not withdraw the event.
#[must_use = "the event is not durable until this resolves"]
pub struct Pending(oneshot::Receiver<Result<Commit, JournalError>>);

impl Pending {
    /// Block until the event is durable. Panics if called from inside an async runtime.
    pub fn wait(self) -> Result<Commit, JournalError> {
        self.0.blocking_recv().unwrap_or(Err(JournalError::Closed))
    }
}

impl Future for Pending {
    type Output = Result<Commit, JournalError>;

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<Self::Output> {
        Pin::new(&mut self.0)
            .poll(context)
            .map(|received| received.unwrap_or(Err(JournalError::Closed)))
    }
}

/// Counts since this handle was opened.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    /// Records made durable.
    pub records: u64,
    /// Fsyncs that did so.
    pub batches: u64,
    /// Checkpoints signed by the writer.
    pub checkpoints: u64,
}

enum Message {
    Append {
        tail: String,
        reply: oneshot::Sender<Result<Commit, JournalError>>,
    },
    Checkpoint {
        reply: oneshot::Sender<Result<Checkpoint, JournalError>>,
    },
}

/// What the writer has made durable.
#[derive(Clone, Copy)]
struct Durable {
    head: Commit,
    len: u64,
}

struct Shared {
    durable: Mutex<Durable>,
    records: AtomicU64,
    batches: AtomicU64,
    checkpoints: AtomicU64,
    /// Set once, when a write fails. Nothing is written afterwards.
    poisoned: OnceLock<String>,
}

impl Shared {
    fn durable(&self) -> Durable {
        *self.durable.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn check(&self) -> Result<(), JournalError> {
        match self.poisoned.get() {
            Some(reason) => Err(JournalError::Poisoned(reason.clone())),
            None => Ok(()),
        }
    }
}

/// Where record bytes go. A trait so that tests can hold or fail an fsync.
pub(crate) trait LogSink: Send {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    fn sync(&mut self) -> std::io::Result<()>;
}

impl LogSink for File {
    fn append(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write_all(bytes)
    }

    fn sync(&mut self) -> std::io::Result<()> {
        // On Apple platforms the standard library issues F_FULLFSYNC here.
        self.sync_data()
    }
}

/// A torn end that opening removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Recovery {
    /// The file it was cut from.
    pub file: String,
    pub offset: u64,
    pub bytes: u64,
    /// SHA-256 of the removed bytes.
    pub sha256: Hash,
    /// Where those bytes are kept.
    pub quarantine: PathBuf,
    pub last_good_seq: u64,
}

/// The one writer of a journal directory.
pub struct Journal {
    dir: PathBuf,
    sender: Option<SyncSender<Message>>,
    writer: Option<JoinHandle<()>>,
    shared: Arc<Shared>,
    journal_id: String,
    public_key: PublicKey,
    recoveries: Vec<Recovery>,
    /// Held until after the writer has stopped.
    _lock: File,
}

impl Journal {
    /// Open the journal in `dir`, creating it if there is none.
    ///
    /// Everything on disk is verified first. A torn end, as an interrupted write leaves it, is
    /// moved to `quarantine/` and the fact recorded; any other damage is
    /// [`JournalError::Verification`] and nothing is changed. Blocks while it reads and syncs.
    pub fn open(dir: &Path, key: &DeviceKey, options: Options) -> Result<Journal, JournalError> {
        Self::open_with(dir, key, options, |file| Box::new(file))
    }

    pub(crate) fn open_with(
        dir: &Path,
        key: &DeviceKey,
        options: Options,
        sink: impl FnOnce(File) -> Box<dyn LogSink>,
    ) -> Result<Journal, JournalError> {
        std::fs::create_dir_all(dir)?;
        let lock = acquire(dir)?;
        let journal_path = dir.join(JOURNAL_FILE);
        let found = if journal_path.exists() || dir.join(CHECKPOINT_FILE).exists() {
            let options = VerifyOptions {
                expected_signer: Some(key.public_key()),
                anchors: Vec::new(),
            };
            let inspection = verify::inspect(dir, &options)?;
            if let Some(problem) = inspection.report.problems.first() {
                return Err(JournalError::Verification(problem.clone()));
            }
            Some(inspection)
        } else {
            None
        };
        let mut recoveries = Vec::new();
        if let Some(inspection) = &found {
            let report = &inspection.report;
            let torn = [
                (JOURNAL_FILE, &report.torn_tail, inspection.journal_len),
                (
                    CHECKPOINT_FILE,
                    &report.torn_checkpoint,
                    inspection.checkpoint_len,
                ),
            ];
            for (file, torn, keep) in torn {
                if torn.is_some() {
                    recoveries.push(cut(dir, file, keep, report.records)?);
                }
            }
        }
        let append = |path: &Path| OpenOptions::new().create(true).append(true).open(path);
        let mut log = append(&journal_path)?;
        let checkpoints = append(&dir.join(CHECKPOINT_FILE))?;
        let existing = found.filter(|i| i.report.records > 0);
        // A new journal, or one whose last run ended before signing everything it wrote.
        let unsigned = existing
            .as_ref()
            .is_none_or(|i| i.report.covered_seq < i.report.records);
        let (journal_id, head, len) = match existing {
            None => create(&mut log, key)?,
            Some(inspection) => {
                let report = inspection.report;
                let head = Commit {
                    seq: report.records,
                    hash: report.head.unwrap_or_default(),
                };
                (
                    report.journal_id.unwrap_or_default(),
                    head,
                    inspection.journal_len,
                )
            }
        };
        // A process that died between writing and syncing leaves records that only the page cache
        // holds. They must be durable before anything is written after them.
        log.sync_all()?;
        sync_dir(dir)?;

        let shared = Arc::new(Shared {
            durable: Mutex::new(Durable { head, len }),
            records: AtomicU64::new(0),
            batches: AtomicU64::new(0),
            checkpoints: AtomicU64::new(0),
            poisoned: OnceLock::new(),
        });
        let mut writer = Writer {
            log: sink(log),
            checkpoints,
            key: key.clone(),
            journal_id: journal_id.clone(),
            head,
            len,
            options: options.clone(),
            uncovered: 0,
            uncovered_since: None,
            shared: shared.clone(),
        };
        if unsigned {
            writer.checkpoint()?;
        }
        if !recoveries.is_empty() {
            let notes = recoveries
                .iter()
                .map(recovery_note)
                .collect::<Result<Vec<_>, _>>()?;
            writer.write_batch(&notes)?;
            writer.checkpoint()?;
        }
        let (sender, receiver) = mpsc::sync_channel(options.queue_capacity.max(1));
        let thread = std::thread::Builder::new()
            .name("apex-journal-writer".into())
            .spawn(move || writer.run(receiver))?;
        Ok(Journal {
            dir: dir.to_path_buf(),
            sender: Some(sender),
            writer: Some(thread),
            shared,
            journal_id,
            public_key: key.public_key(),
            recoveries,
            _lock: lock,
        })
    }

    /// What opening had to repair.
    pub fn recoveries(&self) -> &[Recovery] {
        &self.recoveries
    }

    pub fn journal_id(&self) -> &str {
        &self.journal_id
    }

    pub fn public_key(&self) -> PublicKey {
        self.public_key
    }

    /// The newest durable record.
    pub fn head(&self) -> Commit {
        self.shared.durable().head
    }

    pub fn stats(&self) -> Stats {
        Stats {
            records: self.shared.records.load(Ordering::SeqCst),
            batches: self.shared.batches.load(Ordering::SeqCst),
            checkpoints: self.shared.checkpoints.load(Ordering::SeqCst),
        }
    }

    /// Queue an event. Never touches the disk and never blocks. The event is durable, and has its
    /// place in the order, only once the returned [`Pending`] resolves.
    pub fn append(&self, event: NewEvent) -> Result<Pending, JournalError> {
        self.shared.check()?;
        let tail = record::prepare(&event)?;
        let (reply, receiver) = oneshot::channel();
        let sender = self.sender.as_ref().ok_or(JournalError::Closed)?;
        match sender.try_send(Message::Append { tail, reply }) {
            Ok(()) => Ok(Pending(receiver)),
            Err(TrySendError::Full(_)) => Err(JournalError::QueueFull),
            Err(TrySendError::Disconnected(_)) => Err(JournalError::Closed),
        }
    }

    /// Sign a checkpoint now, covering everything appended before this call. Blocks; not for use
    /// inside an async runtime.
    pub fn checkpoint(&self) -> Result<Checkpoint, JournalError> {
        let (reply, receiver) = oneshot::channel();
        self.sender
            .as_ref()
            .ok_or(JournalError::Closed)?
            .send(Message::Checkpoint { reply })
            .map_err(|_| JournalError::Closed)?;
        receiver
            .blocking_recv()
            .unwrap_or(Err(JournalError::Closed))
    }

    /// Hand every durable record from `from` onwards to `visit`, in order.
    pub fn replay(&self, from: u64, mut visit: impl FnMut(Record)) -> Result<(), JournalError> {
        let len = self.shared.durable().len;
        let file = File::open(self.dir.join(JOURNAL_FILE))?;
        verify::read_chain(file.take(len), |record| {
            if record.seq >= from {
                visit(record);
            }
        })
    }

    /// Write out what is queued, sign a final checkpoint and release the journal.
    pub fn close(mut self) -> Result<(), JournalError> {
        self.stop();
        self.shared.check()
    }

    fn stop(&mut self) {
        self.sender = None;
        if let Some(writer) = self.writer.take() {
            if writer.join().is_err() {
                let _ = self
                    .shared
                    .poisoned
                    .set("the writer thread panicked".into());
            }
        }
    }
}

impl Drop for Journal {
    fn drop(&mut self) {
        self.stop();
    }
}

fn acquire(dir: &Path) -> Result<File, JournalError> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join(LOCK_FILE))?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => {
            Err(JournalError::Locked(dir.display().to_string()))
        }
        Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
    }
}

/// Remove everything from `offset` on, keeping a durable copy in `quarantine/` first: nothing
/// that was ever in a journal file is destroyed.
fn cut(dir: &Path, name: &str, offset: u64, last_good_seq: u64) -> Result<Recovery, JournalError> {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.join(name))?;
    file.seek(SeekFrom::Start(offset))?;
    let mut removed = Vec::new();
    file.read_to_end(&mut removed)?;

    let aside = dir.join(QUARANTINE_DIR);
    std::fs::create_dir_all(&aside)?;
    let quarantine = aside.join(format!("{name}.{offset}.{}", now_us()));
    let mut copy = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&quarantine)?;
    copy.write_all(&removed)?;
    copy.sync_all()?;
    sync_dir(&aside)?;
    sync_dir(dir)?;

    file.set_len(offset)?;
    file.sync_all()?;
    Ok(Recovery {
        file: name.into(),
        offset,
        bytes: removed.len() as u64,
        sha256: Hash::of(&[&removed]),
        quarantine,
        last_good_seq,
    })
}

/// The journal's own record of a recovery.
fn recovery_note(recovery: &Recovery) -> Result<String, JournalError> {
    let kept_as = recovery.quarantine.file_name().unwrap_or_default();
    record::encode_tail(&NewEvent::new(
        Actor::new(ActorKind::System, "apex-journal"),
        RECOVERED_KIND,
        serde_json::json!({
            "file": recovery.file,
            "offset": recovery.offset,
            "bytes": recovery.bytes,
            "sha256": recovery.sha256,
            "quarantine": kept_as.to_string_lossy(),
            "last_good_seq": recovery.last_good_seq,
        }),
    ))
}

/// Write the genesis record of a new journal.
fn create(log: &mut File, key: &DeviceKey) -> Result<(String, Commit, u64), JournalError> {
    let mut id = [0u8; 16];
    ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut id)
        .map_err(|_| JournalError::Key("the system random source failed".into()))?;
    let journal_id = hex::encode(id);
    let genesis = NewEvent::new(
        Actor::new(ActorKind::System, "apex-journal"),
        GENESIS_KIND,
        serde_json::json!({
            "journal_id": journal_id,
            "format": 2,
            "public_key": key.public_key(),
        }),
    );
    let (line, hash) = record::encode(1, 1, Hash::ZERO, now_us(), &record::encode_tail(&genesis)?);
    log.write_all(line.as_bytes())?;
    Ok((journal_id, Commit { seq: 1, hash }, line.len() as u64))
}

struct Writer {
    log: Box<dyn LogSink>,
    checkpoints: File,
    key: DeviceKey,
    journal_id: String,
    head: Commit,
    len: u64,
    options: Options,
    /// Records since the last checkpoint, and when the oldest of them was written.
    uncovered: u64,
    uncovered_since: Option<Instant>,
    shared: Arc<Shared>,
}

type Append = (String, oneshot::Sender<Result<Commit, JournalError>>);

impl Writer {
    fn run(mut self, receiver: Receiver<Message>) {
        loop {
            let first = match self.idle_deadline() {
                Some(deadline) => {
                    receiver.recv_timeout(deadline.saturating_duration_since(Instant::now()))
                }
                None => receiver.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            let first = match first {
                Ok(message) => message,
                Err(RecvTimeoutError::Timeout) => {
                    let _ = self.checkpoint();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            };
            // Everything that queued up while the last fsync ran goes under the next one.
            let mut appends = Vec::new();
            let mut requests = Vec::new();
            let mut next = Some(first);
            while let Some(message) = next {
                match message {
                    Message::Append { tail, reply } => appends.push((tail, reply)),
                    Message::Checkpoint { reply } => requests.push(reply),
                }
                next = (appends.len() < self.options.max_batch.max(1))
                    .then(|| receiver.try_recv().ok())
                    .flatten();
            }
            if !appends.is_empty() {
                self.commit(appends);
            }
            if !requests.is_empty() {
                for reply in requests {
                    let _ = reply.send(self.checkpoint());
                }
            } else if self.checkpoint_due() {
                let _ = self.checkpoint();
            }
        }
        if self.uncovered > 0 {
            let _ = self.checkpoint();
        }
    }

    fn idle_deadline(&self) -> Option<Instant> {
        self.uncovered_since?
            .checked_add(self.options.checkpoint_idle?)
    }

    fn checkpoint_due(&self) -> bool {
        (self.options.checkpoint_every > 0 && self.uncovered >= self.options.checkpoint_every)
            || self
                .idle_deadline()
                .is_some_and(|deadline| Instant::now() >= deadline)
    }

    /// Write a batch under one fsync and only then tell its callers.
    fn commit(&mut self, appends: Vec<Append>) {
        let (tails, replies): (Vec<_>, Vec<_>) = appends.into_iter().unzip();
        match self.write_batch(&tails) {
            Ok(commits) => {
                for (reply, commit) in replies.into_iter().zip(commits) {
                    let _ = reply.send(Ok(commit));
                }
            }
            Err(_) => {
                for reply in replies {
                    // Poisoned, with the reason.
                    let _ = reply.send(Err(self
                        .shared
                        .check()
                        .err()
                        .unwrap_or(JournalError::Closed)));
                }
            }
        }
    }

    /// Chain, write and sync one batch. A failure poisons the journal: nothing may be written
    /// after bytes whose fate is unknown, and a failed fsync is not worth retrying.
    fn write_batch(&mut self, tails: &[String]) -> Result<Vec<Commit>, JournalError> {
        self.shared.check()?;
        let first = self.head.seq + 1;
        let mut head = self.head;
        let mut bytes = Vec::new();
        let mut commits = Vec::with_capacity(tails.len());
        for tail in tails {
            let seq = head.seq + 1;
            let (line, hash) = record::encode(seq, first, head.hash, now_us(), tail);
            bytes.extend_from_slice(line.as_bytes());
            head = Commit { seq, hash };
            commits.push(head);
        }
        if let Err(e) = self.log.append(&bytes).and_then(|()| self.log.sync()) {
            return Err(JournalError::Poisoned(
                self.poison(format!("writing the journal: {e}")),
            ));
        }
        let count = commits.len() as u64;
        self.head = head;
        self.len += bytes.len() as u64;
        *self
            .shared
            .durable
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Durable {
            head,
            len: self.len,
        };
        self.shared.records.fetch_add(count, Ordering::SeqCst);
        self.shared.batches.fetch_add(1, Ordering::SeqCst);
        self.uncovered += count;
        self.uncovered_since.get_or_insert_with(Instant::now);
        Ok(commits)
    }

    /// Sign the durable head and make that durable too.
    fn checkpoint(&mut self) -> Result<Checkpoint, JournalError> {
        self.uncovered_since = None;
        self.shared.check()?;
        let checkpoint = Checkpoint::sign(
            &self.key,
            &self.journal_id,
            self.head.seq,
            self.head.hash,
            now_us(),
        );
        let written = self
            .checkpoints
            .write_all(format!("{checkpoint}\n").as_bytes())
            .and_then(|()| self.checkpoints.sync_data());
        if let Err(e) = written {
            return Err(JournalError::Poisoned(
                self.poison(format!("writing a checkpoint: {e}")),
            ));
        }
        self.uncovered = 0;
        self.shared.checkpoints.fetch_add(1, Ordering::SeqCst);
        Ok(checkpoint)
    }

    fn poison(&mut self, reason: String) -> String {
        self.uncovered = 0;
        self.uncovered_since = None;
        let _ = self.shared.poisoned.set(reason.clone());
        reason
    }
}

#[cfg(test)]
mod tests;
