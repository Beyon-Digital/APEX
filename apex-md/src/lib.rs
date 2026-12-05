//! APEX market data.

#![forbid(unsafe_code)]

mod book;
mod bridge;
mod clock;
mod conflate;
mod engine;
mod event;
mod ring;
mod runner;

pub use book::{BookStatus, BookUpdate, L2Book, Level, ResyncReason};
pub use bridge::{px_from_f64, px_to_f64, BridgeError, TickAssembler, TickEncoder};
pub use clock::{Clock, MonotonicClock};
pub use conflate::{Quoted, UiQuote};
pub use engine::{Core, CoreConfig, CoreStats, Handler};
pub use event::{EventKind, MdEvent, Side};
pub use ring::{ring, Consumer, Producer};
pub use runner::{spawn, CorePanicked, CoreThread, Idle, RunConfig};
