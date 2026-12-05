use crate::Refusal;
use apex_journal::JournalError;
use apex_model::{ClientOrderId, OrderState, TransitionError};

#[derive(Debug, thiserror::Error)]
pub enum OmsError {
    #[error("risk check failed: {0}")]
    Refused(Refusal),
    #[error("orders may not be sent to '{0}'")]
    VenueNotAllowed(String),
    #[error("order {0} already exists")]
    DuplicateOrder(ClientOrderId),
    #[error("no order {0}")]
    UnknownOrder(ClientOrderId),
    #[error("order {order} belongs to '{venue}'")]
    WrongVenue { order: ClientOrderId, venue: String },
    #[error("{0}")]
    Invalid(String),
    #[error("an order that is {0:?} cannot be cancelled")]
    NotCancellable(OrderState),
    #[error("the report does not fit the order: {0}")]
    Transition(TransitionError),
    #[error("not flattening: {0}")]
    Flatten(String),
    #[error("the venue could not be asked: {0}")]
    Venue(String),
    #[error("not recorded: {0}")]
    Journal(#[from] JournalError),
    #[error("the order manager stopped after a journal failure and must be reopened: {0}")]
    Unavailable(String),
    #[error("journal record {seq} cannot be applied: {detail}")]
    History { seq: u64, detail: String },
}
