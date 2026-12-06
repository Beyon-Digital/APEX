//! An example APEX market data plugin that reads a real public API: Coinbase's market data, which
//! needs no account and no key. It asks only for `GET` on `/products/*` of one host.
//!
//! Everything that is not glue is ordinary Rust, tested natively against a stand-in. The glue in
//! `guest` exists only in the WebAssembly build.

pub mod session;

#[cfg(target_arch = "wasm32")]
mod guest;
