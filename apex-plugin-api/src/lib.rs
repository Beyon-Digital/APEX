//! The contract between APEX and its plugins: the manifest, the host API version, the permission
//! and limit model, and the WIT world a sandboxed plugin is built against.
//!
//! No plugin can place an order. The contract has no order interface, its HTTP methods are `GET`
//! and `HEAD`, and a host loads nothing but market data plugins.

#![forbid(unsafe_code)]

pub mod badge;
pub mod grant;
pub mod limits;
pub mod manifest;
pub mod network;
pub mod version;

pub use badge::Badge;
pub use grant::Grant;
pub use limits::Limits;
pub use manifest::{
    is_publisher_id, CredentialPermission, Manifest, ManifestError, MarketDataCapabilities,
    Permissions, PluginKind, Tier, MANIFEST_VERSION, MAX_MANIFEST_BYTES, MIN_SECRET_BYTES,
};
pub use network::{is_loopback_host, Method, NetworkPermission, Refusal, Scheme};
pub use semver::Version;
pub use version::{api_compatible, host_api, HOST_API};

/// The WIT definition of the contract, for tools that generate bindings.
pub const WIT: &str = include_str!("../wit/plugin.wit");
