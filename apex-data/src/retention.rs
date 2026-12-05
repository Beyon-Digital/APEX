//! Removing old data, whole segments at a time, only where a rule says to. A plan changes nothing
//! and is what a dry run shows; applying it records each removal before making it.

use crate::record::{from_ns, to_ns};
use crate::segment::{End, Record};
use crate::store::{lock, sync_dir, RETENTION_LOG};
use crate::{DataError, Store, Time};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::Path;
use std::time::Duration;

const LOCK: &str = "retention.lock";

/// What to keep of one source. A source without a rule is never touched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionRule {
    pub source: String,
    /// Remove segments all of whose data is older than this. Age is that of the data itself, so
    /// imported history is as old as what it records.
    pub keep_for: Option<Duration>,
    /// Remove the oldest segments until the source is no larger than this.
    pub max_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Removal {
    pub source: String,
    pub segment: u64,
    pub bytes: u64,
    /// The time of the newest thing in it.
    pub newest: Time,
    /// Of the segment as planned, from its seal.
    pub sha256: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Retained {
    pub source: String,
    pub segment: u64,
    pub bytes: u64,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetentionPlan {
    pub now: Time,
    /// Oldest data first, within each rule.
    pub remove: Vec<Removal>,
    /// The other segments of the sources the rules name, and why they stay.
    pub keep: Vec<Retained>,
}

/// One segment removed, as written to `retention.log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub source: String,
    pub segment: u64,
    pub sha256: String,
    pub bytes: u64,
    pub newest: Time,
    pub removed_at: Time,
    pub reason: String,
}

/// Every whole line of the log. A last line without its newline was never finished, and nothing
/// was removed on the strength of it.
pub(crate) fn read_log(path: &Path) -> Result<Vec<LogEntry>, DataError> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    text.split_inclusive('\n')
        .filter_map(|line| line.strip_suffix('\n'))
        .map(|line| {
            serde_json::from_str(line)
                .map_err(|e| DataError::Invalid(format!("{}: {e}", path.display())))
        })
        .collect()
}

fn append_log(path: &Path, entry: &LogEntry) -> Result<(), DataError> {
    let mut line = serde_json::to_vec(entry).map_err(|e| DataError::Invalid(e.to_string()))?;
    line.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?;
    // Write over a line an interrupted removal left unfinished.
    let held = std::fs::read(path)?;
    let whole = held
        .iter()
        .rposition(|b| *b == b'\n')
        .map_or(0, |at| at + 1);
    file.set_len(whole as u64)?;
    std::io::Seek::seek(&mut file, std::io::SeekFrom::End(0))?;
    file.write_all(&line)?;
    file.sync_all()?;
    Ok(())
}

/// What one segment is, as far as retention cares.
enum State {
    Sealed {
        newest_ns: u64,
        sha256: String,
    },
    /// Why it is left alone whatever the rules say.
    Fixed(&'static str),
}

struct Candidate {
    segment: u64,
    bytes: u64,
    state: State,
}

impl Store {
    fn candidates(&self, source: &str) -> Result<Vec<Candidate>, DataError> {
        if self.segment_numbers(source)?.is_empty() && self.retired(source)?.is_empty() {
            return Err(DataError::NoSource(source.into()));
        }
        let mut found = Vec::new();
        let mut damaged = Vec::new();
        self.inspect(source, |number, outcome| match outcome {
            Ok((scanned, bytes)) => {
                let newest_ns = scanned
                    .records
                    .iter()
                    .map(|record| match record {
                        Record::Event { event, .. } => event.exchange_ts_ns.max(event.recv_ts_ns),
                        Record::Bar { bar, .. } => to_ns(bar.close_time).unwrap_or(u64::MAX),
                    })
                    .max()
                    .unwrap_or(0);
                let state = match scanned.end {
                    End::Unfinished { .. } => State::Fixed("it is not sealed"),
                    End::Sealed { .. } if newest_ns == 0 => {
                        State::Fixed("it holds no time to judge it by")
                    }
                    End::Sealed { sha256, .. } => State::Sealed {
                        newest_ns,
                        sha256: hex::encode(sha256),
                    },
                };
                found.push(Candidate {
                    segment: number,
                    bytes,
                    state,
                });
            }
            Err(_) => damaged.push(number),
        })?;
        for number in damaged {
            let bytes = std::fs::metadata(self.segment_path(source, number)?)?.len();
            found.push(Candidate {
                segment: number,
                bytes,
                state: State::Fixed("it is damaged"),
            });
        }
        found.sort_by_key(|candidate| candidate.segment);
        Ok(found)
    }

    fn plan_rule(&self, rule: &RetentionRule, plan: &mut RetentionPlan) -> Result<(), DataError> {
        let mut candidates = self.candidates(&rule.source)?;
        let mut total: u64 = candidates.iter().map(|c| c.bytes).sum();
        // Oldest data first; what cannot be removed at the end.
        candidates.sort_by_key(|c| match c.state {
            State::Sealed { newest_ns, .. } => (newest_ns, c.segment),
            State::Fixed(_) => (u64::MAX, c.segment),
        });
        let now_ns = to_ns(plan.now).unwrap_or(0);
        let cutoff = rule
            .keep_for
            .map(|keep| now_ns.saturating_sub(u64::try_from(keep.as_nanos()).unwrap_or(u64::MAX)));
        let mut kept = Vec::new();
        for candidate in candidates {
            let keep = |reason: &str| Retained {
                source: rule.source.clone(),
                segment: candidate.segment,
                bytes: candidate.bytes,
                reason: reason.into(),
            };
            let (newest_ns, sha256) = match candidate.state {
                State::Fixed(why) => {
                    kept.push(keep(why));
                    continue;
                }
                State::Sealed {
                    newest_ns,
                    ref sha256,
                } => (newest_ns, sha256.clone()),
            };
            let old = cutoff.is_some_and(|cutoff| newest_ns < cutoff);
            let over = rule.max_bytes.is_some_and(|limit| total > limit);
            let reason = match (old, over) {
                (true, _) => "all of it is older than the rule keeps",
                (false, true) => "the source is over its size limit",
                (false, false) => {
                    kept.push(keep("the rules keep it"));
                    continue;
                }
            };
            total -= candidate.bytes;
            plan.remove.push(Removal {
                source: rule.source.clone(),
                segment: candidate.segment,
                bytes: candidate.bytes,
                newest: from_ns(newest_ns),
                sha256,
                reason: reason.into(),
            });
        }
        kept.sort_by_key(|retained| retained.segment);
        plan.keep.extend(kept);
        Ok(())
    }

    /// What the rules would remove as of `now`. Nothing is changed.
    pub fn plan_retention(
        &self,
        rules: &[RetentionRule],
        now: Time,
    ) -> Result<RetentionPlan, DataError> {
        let mut named = BTreeSet::new();
        for rule in rules {
            self.source_dir(&rule.source)?;
            if rule.keep_for.is_none() && rule.max_bytes.is_none() {
                return Err(DataError::Invalid(format!(
                    "the rule for '{}' names neither an age nor a size",
                    rule.source
                )));
            }
            if !named.insert(&rule.source) {
                return Err(DataError::Invalid(format!(
                    "there are two rules for '{}'",
                    rule.source
                )));
            }
        }
        let mut plan = RetentionPlan {
            now,
            remove: Vec::new(),
            keep: Vec::new(),
        };
        for rule in rules {
            self.plan_rule(rule, &mut plan)?;
        }
        Ok(plan)
    }

    /// Carry a plan out. If any segment is no longer what was planned, nothing is removed.
    pub fn apply_retention(&self, plan: &RetentionPlan) -> Result<Vec<Removal>, DataError> {
        let _lock = lock(&self.path().join(LOCK), "retention")?;
        for removal in &plan.remove {
            let unchanged = self
                .scan_segment(&removal.source, removal.segment)?
                .is_ok_and(|(scanned, _)| {
                    matches!(scanned.end, End::Sealed { sha256, .. }
                        if hex::encode(sha256) == removal.sha256)
                });
            if !unchanged {
                return Err(DataError::Invalid(format!(
                    "segment {} of '{}' is not as it was planned; plan again",
                    removal.segment, removal.source
                )));
            }
        }
        let log = self.path().join(RETENTION_LOG);
        let mut removed = Vec::new();
        for removal in &plan.remove {
            append_log(
                &log,
                &LogEntry {
                    source: removal.source.clone(),
                    segment: removal.segment,
                    sha256: removal.sha256.clone(),
                    bytes: removal.bytes,
                    newest: removal.newest,
                    removed_at: plan.now,
                    reason: removal.reason.clone(),
                },
            )?;
            sync_dir(self.path())?;
            std::fs::remove_file(self.segment_path(&removal.source, removal.segment)?)?;
            sync_dir(&self.source_dir(&removal.source)?)?;
            removed.push(removal.clone());
        }
        Ok(removed)
    }
}
