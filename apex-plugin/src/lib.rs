//! Packaging and trust for APEX plugins: the signed package format, who is trusted to sign what,
//! and the signed static catalog.
//!
//! A host runs only a [`VerifiedPackage`], and the only way to get one is [`package::verify`].

#![forbid(unsafe_code)]

pub mod catalog;
pub mod component;
pub mod keys;
pub mod package;
pub mod trust;

pub use keys::{KeyError, PublicKey, SigningKey};
pub use package::{Package, PackageError, SignatureState, VerifiedPackage, VerifyError};
pub use trust::TrustStore;
