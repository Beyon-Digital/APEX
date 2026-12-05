//! The folder everything is kept in.

use crate::segment::{scan, Damage, End, Scanned};
use crate::{Content, DataError, Origin};
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const MARKER: &str = "APEX-DATA-STORE";
const MARKER_TEXT: &str = "apex-data store 1\n";
const STREAMS: &str = "streams";
const LOCK: &str = "lock";
pub(crate) const RETENTION_LOG: &str = "retention.log";

/// Make a file's creation, rename or removal in `dir` durable.
pub(crate) fn sync_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}

/// Put a file in place whole or not at all: written aside, synced, then renamed.
pub(crate) fn put_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let aside = path.with_extension("tmp");
    let mut file = File::create(&aside)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    std::fs::rename(&aside, path)?;
    match path.parent() {
        Some(parent) => sync_dir(parent),
        None => Ok(()),
    }
}

/// Hold `path` exclusively for as long as the file lives.
pub(crate) fn lock(path: &Path, what: &str) -> Result<File, DataError> {
    let file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(file),
        Err(std::fs::TryLockError::WouldBlock) => Err(DataError::Locked(what.into())),
        Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Whether `name` can name a source.
pub fn check_source_name(name: &str) -> Result<(), DataError> {
    if valid_source(name) {
        Ok(())
    } else {
        Err(DataError::SourceName(name.into()))
    }
}

fn valid_source(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit())
        && name
            .bytes()
            .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'-'))
}

fn file_name(number: u64) -> String {
    format!("{number:08}.seg")
}

/// What one source holds, from the headers of its segments.
pub(crate) type Kind = (Origin, Content);

/// A segment that verified.
pub(crate) struct Verified {
    pub number: u64,
    pub end: End,
    pub good_len: usize,
}

/// A folder of market data, by source.
#[derive(Debug, Clone)]
pub struct Store {
    root: PathBuf,
}

impl Store {
    /// Open the store at `root`, making one if the folder is missing or empty.
    pub fn create(root: &Path) -> Result<Store, DataError> {
        if root.join(MARKER).exists() {
            return Self::open(root);
        }
        let empty = match std::fs::read_dir(root) {
            Ok(mut entries) => entries.next().is_none(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotADirectory => false,
            Err(error) => return Err(error.into()),
        };
        if !empty {
            return Err(DataError::NotAStore(root.into()));
        }
        std::fs::create_dir_all(root)?;
        // The marker first: a folder left half made is then still a store.
        put_file(&root.join(MARKER), MARKER_TEXT.as_bytes())?;
        std::fs::create_dir_all(root.join(STREAMS))?;
        sync_dir(root)?;
        Self::open(root)
    }

    /// Open the store at `root`, which must be one.
    pub fn open(root: &Path) -> Result<Store, DataError> {
        match std::fs::read_to_string(root.join(MARKER)) {
            Ok(text) if text == MARKER_TEXT => Ok(Store { root: root.into() }),
            Ok(_) => Err(DataError::NotAStore(root.into())),
            Err(error)
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                Err(DataError::NotAStore(root.into()))
            }
            Err(error) => Err(error.into()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.root
    }

    /// Whether a source holds events or bars. Every segment of it is checked.
    pub fn content(&self, source: &str) -> Result<Content, DataError> {
        Ok(self.verify(source)?.0 .1)
    }

    /// The names of the sources, in order.
    pub fn sources(&self) -> Result<Vec<String>, DataError> {
        let entries = match std::fs::read_dir(self.root.join(STREAMS)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut names = Vec::new();
        for entry in entries {
            let entry = entry?;
            if let Some(name) = entry.file_name().to_str() {
                if entry.file_type()?.is_dir() && valid_source(name) {
                    names.push(name.to_string());
                }
            }
        }
        names.sort();
        Ok(names)
    }

    pub(crate) fn source_dir(&self, source: &str) -> Result<PathBuf, DataError> {
        check_source_name(source)?;
        Ok(self.root.join(STREAMS).join(source))
    }

    pub(crate) fn segment_path(&self, source: &str, number: u64) -> Result<PathBuf, DataError> {
        Ok(self.source_dir(source)?.join(file_name(number)))
    }

    /// Make the source's folder if need be and hold it for writing.
    pub(crate) fn lock_source(&self, source: &str) -> Result<File, DataError> {
        let dir = self.source_dir(source)?;
        if !dir.is_dir() {
            std::fs::create_dir_all(&dir)?;
            sync_dir(&self.root.join(STREAMS))?;
        }
        lock(&dir.join(LOCK), source)
    }

    /// The numbers of the segments present, ascending; none for a source that is not there.
    pub(crate) fn segment_numbers(&self, source: &str) -> Result<Vec<u64>, DataError> {
        let entries = match std::fs::read_dir(self.source_dir(source)?) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error.into()),
        };
        let mut numbers = Vec::new();
        for entry in entries {
            let name = entry?.file_name();
            let number = name
                .to_str()
                .and_then(|name| name.strip_suffix(".seg"))
                .and_then(|stem| stem.parse::<u64>().ok())
                .filter(|number| Some(file_name(*number).as_str()) == name.to_str());
            numbers.extend(number);
        }
        numbers.sort_unstable();
        Ok(numbers)
    }

    /// The number the next segment of a source gets: one never used before.
    pub(crate) fn next_number(&self, source: &str) -> Result<u64, DataError> {
        let present = self.segment_numbers(source)?.last().copied().unwrap_or(0);
        let retired = self.retired(source)?.last().copied().unwrap_or(0);
        Ok(present.max(retired) + 1)
    }

    /// Numbers of segments retention has removed.
    pub(crate) fn retired(&self, source: &str) -> Result<BTreeSet<u64>, DataError> {
        Ok(crate::retention::read_log(&self.root.join(RETENTION_LOG))?
            .into_iter()
            .filter(|entry| entry.source == source)
            .map(|entry| entry.segment)
            .collect())
    }

    /// Read and check one segment against its place in the store.
    pub(crate) fn scan_segment(
        &self,
        source: &str,
        number: u64,
    ) -> Result<Result<(Scanned, u64), Damage>, DataError> {
        let bytes = std::fs::read(self.segment_path(source, number)?)?;
        Ok(scan(&bytes).and_then(|scanned| {
            if scanned.header.source != source || scanned.header.segment != number {
                return Err(Damage {
                    offset: 0,
                    reason: format!(
                        "its header says segment {} of '{}'",
                        scanned.header.segment, scanned.header.source
                    ),
                });
            }
            Ok((scanned, bytes.len() as u64))
        }))
    }

    /// Hand each segment of a source, in order, to `visit`, checked on its own and against the
    /// others.
    pub(crate) fn inspect(
        &self,
        source: &str,
        mut visit: impl FnMut(u64, Result<(Scanned, u64), Damage>),
    ) -> Result<(), DataError> {
        let numbers = self.segment_numbers(source)?;
        let last = numbers.last().copied();
        let mut kind: Option<Kind> = None;
        for number in numbers {
            let outcome = self
                .scan_segment(source, number)?
                .and_then(|(scanned, len)| {
                    let own = (scanned.header.origin, scanned.header.content);
                    if *kind.get_or_insert(own) != own {
                        return Err(Damage {
                            offset: 0,
                            reason: format!(
                                "it holds {} {}, unlike the segments before it",
                                own.0, own.1
                            ),
                        });
                    }
                    if Some(number) != last && matches!(scanned.end, End::Unfinished { .. }) {
                        return Err(Damage {
                            offset: scanned.good_len as u64,
                            reason: "it is unfinished but is not the last segment".into(),
                        });
                    }
                    Ok((scanned, len))
                });
            visit(number, outcome);
        }
        Ok(())
    }

    /// Check every segment of a source before any of it is used.
    pub(crate) fn verify(&self, source: &str) -> Result<(Kind, Vec<Verified>), DataError> {
        let mut kind = None;
        let mut verified = Vec::new();
        let mut failed = None;
        self.inspect(source, |number, outcome| match outcome {
            Ok((scanned, _)) => {
                kind.get_or_insert((scanned.header.origin, scanned.header.content));
                verified.push(Verified {
                    number,
                    end: scanned.end,
                    good_len: scanned.good_len,
                });
            }
            Err(damage) => {
                failed.get_or_insert((number, damage));
            }
        })?;
        if let Some((segment, damage)) = failed {
            return Err(corrupt(source, segment, damage));
        }
        match kind {
            Some(kind) => Ok((kind, verified)),
            None => Err(DataError::NoSource(source.into())),
        }
    }

    /// Read a segment again after [`verify`](Self::verify), no further than was verified.
    pub(crate) fn read_verified(
        &self,
        source: &str,
        segment: &Verified,
    ) -> Result<Scanned, DataError> {
        let mut bytes = std::fs::read(self.segment_path(source, segment.number)?)?;
        bytes.truncate(segment.good_len);
        scan(&bytes).map_err(|damage| corrupt(source, segment.number, damage))
    }
}

pub(crate) fn corrupt(source: &str, segment: u64, damage: Damage) -> DataError {
    DataError::Corrupt {
        source_name: source.into(),
        segment,
        offset: damage.offset,
        reason: damage.reason,
    }
}
