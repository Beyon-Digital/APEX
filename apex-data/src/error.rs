use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum DataError {
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error(
        "{} is not an apex-data store; one is only made in a missing or empty folder",
        .0.display()
    )]
    NotAStore(PathBuf),
    #[error("'{0}' is not a source name: 1 to 64 of a-z, 0-9, '.', '_' and '-', starting with a letter or digit")]
    SourceName(String),
    #[error("the store has no source '{0}'")]
    NoSource(String),
    #[error("source '{source_name}' holds {holds}, not {wanted}")]
    SourceMismatch {
        source_name: String,
        holds: String,
        wanted: String,
    },
    #[error("source '{0}' is being written by someone else")]
    Locked(String),
    #[error("source '{source_name}', segment {segment}, offset {offset}: {reason}")]
    Corrupt {
        source_name: String,
        segment: u64,
        offset: u64,
        reason: String,
    },
    #[error("instrument id {0} has not been given a key")]
    UnknownInstrument(u32),
    /// The request itself cannot be carried out as stated.
    #[error("{0}")]
    Invalid(String),
    #[error("an earlier write failed, so nothing more is written: {0}")]
    Failed(String),
}
