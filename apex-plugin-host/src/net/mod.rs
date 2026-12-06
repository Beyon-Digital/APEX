//! Everything a plugin sends goes through here.

mod addresses;
mod directives;
mod gate;
mod redact;
mod transport;

pub use gate::Denial;
pub(crate) use gate::{Gate, GateParts};
pub(crate) use transport::client;
