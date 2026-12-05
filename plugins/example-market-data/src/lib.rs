//! An example APEX market data plugin for an invented demo exchange.
//!
//! The exchange has a small REST interface with decimal strings, and a binary stream whose frames
//! have the layout of Zerodha's KiteTicker, which is what the cost of the sandbox is measured on.
//!
//! Everything that is not glue is ordinary Rust, tested natively. The glue in `guest` exists only
//! in the WebAssembly build.

pub mod protocol;
pub mod session;

#[cfg(target_arch = "wasm32")]
mod guest;
