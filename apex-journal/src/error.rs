#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("journal I/O failed: {0}")]
    Io(#[from] std::io::Error),
    #[error("another writer holds the journal in {0}")]
    Locked(String),
    #[error("the journal did not verify: {0}")]
    Verification(crate::Problem),
    #[error("event refused: {0}")]
    InvalidEvent(String),
    #[error("the journal queue is full")]
    QueueFull,
    #[error("the journal stopped after a write failure and must be reopened: {0}")]
    Poisoned(String),
    #[error("the journal is closed")]
    Closed,
    #[error("device key: {0}")]
    Key(String),
}
