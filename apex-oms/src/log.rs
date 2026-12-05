//! Where events go: the journal, behind a trait so that tests can hold or fail a commit.

use apex_journal::{Commit, Journal, JournalError, NewEvent, Record};
use std::future::Future;
use std::pin::Pin;

/// Resolves once the event is on stable storage.
pub type CommitFuture = Pin<Box<dyn Future<Output = Result<Commit, JournalError>> + Send>>;

pub trait EventLog: Send + Sync {
    /// Queue an event without blocking. Events are written in the order of these calls, and none
    /// is durable unless all earlier ones are.
    fn append(&self, event: NewEvent) -> Result<CommitFuture, JournalError>;

    /// Hand every durable record to `visit`, in order.
    fn replay(&self, visit: &mut dyn FnMut(Record)) -> Result<(), JournalError>;
}

impl EventLog for Journal {
    fn append(&self, event: NewEvent) -> Result<CommitFuture, JournalError> {
        Ok(Box::pin(Journal::append(self, event)?))
    }

    fn replay(&self, visit: &mut dyn FnMut(Record)) -> Result<(), JournalError> {
        Journal::replay(self, 1, visit)
    }
}
