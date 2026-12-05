//! The record of what retention has removed.

use crate::DataError;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// One segment removed, as written to `retention.log`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LogEntry {
    pub source: String,
    pub segment: u64,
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
