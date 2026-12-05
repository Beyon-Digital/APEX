//! Writing events as they come.

use crate::segment::{self, kind, End, Header};
use crate::store::{corrupt, put_file, sync_dir};
use crate::{Content, DataError, Origin, Store};
use apex_md::MdEvent;
use apex_refdata::{InstrumentId, InstrumentKey};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// When a segment is sealed and the next begun. Retention removes whole segments, so these set
/// how finely it can cut.
#[derive(Debug, Clone, Copy)]
pub struct CaptureOptions {
    pub max_segment_bytes: u64,
    /// Longest stretch of event time in one segment.
    pub max_segment_span: Duration,
}

impl Default for CaptureOptions {
    fn default() -> Self {
        Self {
            max_segment_bytes: 64 << 20,
            max_segment_span: Duration::from_secs(3_600),
        }
    }
}

/// What opening a writer did to a segment an earlier writer left unfinished.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub segment: u64,
    /// Bytes cut from its torn end.
    pub bytes: u64,
    /// Where those bytes are kept, if there were any.
    pub quarantine: Option<PathBuf>,
}

/// A segment being appended to.
pub(crate) struct SegmentWriter {
    file: BufWriter<File>,
    hasher: Sha256,
    bytes: u64,
    /// The index of the next frame.
    frames: u64,
}

fn unix_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos()
}

/// A name for one run of a writer.
pub(crate) fn new_session() -> String {
    format!("{:x}-{}", unix_nanos(), std::process::id())
}

/// The magic and the header frame.
pub(crate) fn begin_segment(header: &Header) -> Result<Vec<u8>, DataError> {
    let json = serde_json::to_vec(header).map_err(|e| DataError::Invalid(e.to_string()))?;
    if json.len() > segment::MAX_PAYLOAD {
        return Err(DataError::Invalid("the segment header is too large".into()));
    }
    let mut bytes = segment::MAGIC.to_vec();
    segment::push_frame(&mut bytes, kind::HEADER, 0, &json);
    Ok(bytes)
}

/// The seal frame to follow `before`, which holds `frames` frames.
pub(crate) fn seal_frame(before: Sha256, frames: u64, recovered: u64) -> Vec<u8> {
    let payload = segment::encode_seal(frames - 1, recovered, before.finalize().into());
    let mut out = Vec::new();
    segment::push_frame(&mut out, kind::SEAL, frames, &payload);
    out
}

impl SegmentWriter {
    fn create(store: &Store, header: &Header) -> Result<Self, DataError> {
        let path = store.segment_path(&header.source, header.segment)?;
        let start = begin_segment(header)?;
        put_file(&path, &start)?;
        let file = OpenOptions::new().append(true).open(&path)?;
        Ok(Self {
            file: BufWriter::with_capacity(1 << 16, file),
            hasher: Sha256::new_with_prefix(&start),
            bytes: start.len() as u64,
            frames: 1,
        })
    }

    fn push(&mut self, kind: u8, payload: &[u8]) -> std::io::Result<()> {
        let mut frame = Vec::with_capacity(payload.len() + 32);
        segment::push_frame(&mut frame, kind, self.frames, payload);
        self.file.write_all(&frame)?;
        self.hasher.update(&frame);
        self.bytes += frame.len() as u64;
        self.frames += 1;
        Ok(())
    }

    fn sync(&mut self) -> std::io::Result<()> {
        self.file.flush()?;
        self.file.get_ref().sync_data()
    }

    fn seal(mut self) -> std::io::Result<()> {
        let seal = seal_frame(self.hasher.clone(), self.frames, 0);
        self.file.write_all(&seal)?;
        self.sync()
    }
}

struct Current {
    writer: SegmentWriter,
    defined: HashSet<InstrumentId>,
    /// The event time of the first timed event.
    first_ns: Option<u64>,
    events: u64,
}

/// The one writer of a captured source. It does file I/O, so it belongs on a thread of its own,
/// fed through an `apex-md` ring, and not on the core thread.
///
/// What is appended is durable after [`sync`](Self::sync). [`close`](Self::close) seals the
/// segment; a writer dropped without it leaves what a crash leaves.
pub struct CaptureWriter {
    store: Store,
    source: String,
    options: CaptureOptions,
    session: String,
    keys: HashMap<InstrumentId, InstrumentKey>,
    ids: HashMap<InstrumentKey, InstrumentId>,
    current: Option<Current>,
    next_number: u64,
    recoveries: Vec<Recovery>,
    failed: Option<String>,
    /// Held until the writer is gone, after the segment above.
    _lock: File,
}

/// Cut the torn end off the last segment, keeping a copy, and seal it.
fn recover(store: &Store, source: &str) -> Result<Option<Recovery>, DataError> {
    let Some(&number) = store.segment_numbers(source)?.last() else {
        return Ok(None);
    };
    let (scanned, _) = store
        .scan_segment(source, number)?
        .map_err(|damage| corrupt(source, number, damage))?;
    let holds = (scanned.header.origin, scanned.header.content);
    if holds != (Origin::Capture, Content::Events) {
        return Err(DataError::SourceMismatch {
            source_name: source.into(),
            holds: format!("{} {}", holds.0, holds.1),
            wanted: "captured events".into(),
        });
    }
    let End::Unfinished { torn } = scanned.end else {
        return Ok(None);
    };
    let path = store.segment_path(source, number)?;
    let bytes = std::fs::read(&path)?;
    let good = scanned.good_len;
    let mut quarantine = None;
    if torn > 0 {
        let aside = store.source_dir(source)?.join("quarantine");
        std::fs::create_dir_all(&aside)?;
        let copy = aside.join(format!("{number:08}.{good}.{}", unix_nanos()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&copy)?;
        file.write_all(&bytes[good..])?;
        file.sync_all()?;
        sync_dir(&aside)?;
        sync_dir(&store.source_dir(source)?)?;
        quarantine = Some(copy);
    }
    let mut file = OpenOptions::new().append(true).open(&path)?;
    file.set_len(good as u64)?;
    let hasher = Sha256::new_with_prefix(&bytes[..good]);
    file.write_all(&seal_frame(hasher, scanned.frames, torn as u64))?;
    file.sync_all()?;
    Ok(Some(Recovery {
        segment: number,
        bytes: torn as u64,
        quarantine,
    }))
}

impl CaptureWriter {
    /// Open `source` for capture, making it if it is new. A segment an earlier writer left
    /// unfinished is recovered and sealed first; a damaged one stops the opening, untouched.
    pub fn open(
        store: &Store,
        source: &str,
        options: CaptureOptions,
    ) -> Result<CaptureWriter, DataError> {
        let lock = store.lock_source(source)?;
        let recoveries = recover(store, source)?.into_iter().collect();
        Ok(CaptureWriter {
            store: store.clone(),
            source: source.into(),
            options,
            session: new_session(),
            keys: HashMap::new(),
            ids: HashMap::new(),
            current: None,
            next_number: store.next_number(source)?,
            recoveries,
            failed: None,
            _lock: lock,
        })
    }

    pub fn recoveries(&self) -> &[Recovery] {
        &self.recoveries
    }

    /// Say what instrument `id` stands for in the events to come. The file keeps the key.
    pub fn register(&mut self, id: InstrumentId, key: InstrumentKey) -> Result<(), DataError> {
        let same_id = self.keys.get(&id).is_none_or(|known| *known == key);
        let same_key = self.ids.get(&key).is_none_or(|known| *known == id);
        if !same_id || !same_key {
            return Err(DataError::Invalid(format!(
                "id {} and {key} do not match an earlier registration",
                id.0
            )));
        }
        self.ids.insert(key.clone(), id);
        self.keys.insert(id, key);
        Ok(())
    }

    pub fn append(&mut self, event: &MdEvent) -> Result<(), DataError> {
        self.check()?;
        let id = event.instrument();
        if !self.keys.contains_key(&id) {
            return Err(DataError::UnknownInstrument(id.0));
        }
        let written = self.write(id, event);
        self.poisoned(written)
    }

    fn write(&mut self, id: InstrumentId, event: &MdEvent) -> Result<(), DataError> {
        let time = event.exchange_ts_ns().unwrap_or(event.recv_ts_ns());
        let span = u64::try_from(self.options.max_segment_span.as_nanos()).unwrap_or(u64::MAX);
        let full = self.current.as_ref().is_some_and(|current| {
            current.events > 0
                && (current.writer.bytes >= self.options.max_segment_bytes
                    || current
                        .first_ns
                        .is_some_and(|first| time.saturating_sub(first) >= span))
        });
        if full {
            if let Some(current) = self.current.take() {
                current.writer.seal()?;
            }
        }
        let current = match &mut self.current {
            Some(current) => current,
            empty => {
                let header = Header::new(
                    &self.source,
                    self.next_number,
                    Origin::Capture,
                    Content::Events,
                    &self.session,
                    None,
                );
                let writer = SegmentWriter::create(&self.store, &header)?;
                self.next_number += 1;
                empty.insert(Current {
                    writer,
                    defined: HashSet::new(),
                    first_ns: None,
                    events: 0,
                })
            }
        };
        if current.defined.insert(id) {
            let payload = segment::encode_instrument(id.0, &self.keys[&id]);
            current.writer.push(kind::INSTRUMENT, &payload)?;
        }
        current
            .writer
            .push(kind::EVENT, &segment::encode_event(id.0, event))?;
        current.events += 1;
        if time != 0 {
            current.first_ns.get_or_insert(time);
        }
        Ok(())
    }

    /// Make everything appended so far durable.
    pub fn sync(&mut self) -> Result<(), DataError> {
        self.check()?;
        let synced = match &mut self.current {
            Some(current) => current.writer.sync().map_err(DataError::from),
            None => Ok(()),
        };
        self.poisoned(synced)
    }

    /// Seal the segment being written.
    pub fn close(mut self) -> Result<(), DataError> {
        self.check()?;
        match self.current.take() {
            Some(current) => Ok(current.writer.seal()?),
            None => Ok(()),
        }
    }

    fn check(&self) -> Result<(), DataError> {
        match &self.failed {
            Some(reason) => Err(DataError::Failed(reason.clone())),
            None => Ok(()),
        }
    }

    /// After a failed write the end of the file is not known, so nothing may follow it.
    fn poisoned(&mut self, outcome: Result<(), DataError>) -> Result<(), DataError> {
        if let Err(error) = &outcome {
            self.failed = Some(error.to_string());
        }
        outcome
    }
}
