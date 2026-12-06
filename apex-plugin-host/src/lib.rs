//! The sandboxed tier of the plugin system: WebAssembly components on wasmtime.
//!
//! A plugin gets no WASI. It reaches the network through one host function, which applies its
//! permissions, and it names credentials by handle without ever seeing them. Memory, CPU, wall
//! time and output are bounded; a plugin that traps or runs away loses its instance, and after a
//! few such faults is disabled, without affecting the host or other plugins.
//!
//! Nothing here can place an order: only market data plugins load, and the contract's HTTP
//! methods are `GET` and `HEAD`.
//!
//! Calls are synchronous and may wait on the network up to the call's deadline, so an application
//! should drive each plugin from a thread of its own.

#![forbid(unsafe_code)]

mod bindings {
    wasmtime::component::bindgen!({
        path: "../apex-plugin-api/wit",
        world: "market-data-plugin",
    });
}

pub mod conformance;
mod credentials;
mod error;
mod host;
mod market;
mod net;
mod plugin;
mod policy;
mod sandbox;

pub use apex_md::{EventKind, MdEvent, Side};
pub use apex_refdata::InstrumentId;
pub use credentials::{CredentialStore, MemoryCredentials, NoCredentials, Secret};
pub use error::{Failure, Fault, HostError, LoadError, PluginError};
pub use host::Host;
pub use market::Bar;
pub use net::Denial;
pub use plugin::{LogLevel, LogLine, Plugin, Stats};
pub use policy::HostPolicy;
