//! The `.apexplug` file:
//!
//! ```text
//! "APEXPKG1" | u32le manifest length | u32le component length | manifest | component
//! [ "APEXSIG1" | 32-byte Ed25519 public key | 64-byte signature ]
//! ```
//!
//! Two members and no paths: there is nothing to traverse and nothing may follow. The signature
//! covers a domain string and every byte before its own block.

use crate::component::is_component;
use crate::keys::{PublicKey, SigningKey};
use crate::trust::TrustStore;
use apex_plugin_api::{Manifest, ManifestError, MAX_MANIFEST_BYTES};
use sha2::{Digest, Sha256};
use std::sync::Arc;

pub const EXTENSION: &str = "apexplug";
pub const MAX_COMPONENT_BYTES: usize = 16 << 20;

pub(crate) const MAGIC: &[u8; 8] = b"APEXPKG1";
const SIGNATURE_MAGIC: &[u8; 8] = b"APEXSIG1";
const DOMAIN: &[u8] = b"apex-plugin/package/v1\0";
const HEADER: usize = 16;
const SIGNATURE_BLOCK: usize = 8 + 32 + 64;
/// The largest file that can be a package.
pub const MAX_PACKAGE_BYTES: usize =
    HEADER + MAX_MANIFEST_BYTES + MAX_COMPONENT_BYTES + SIGNATURE_BLOCK;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PackageError {
    #[error("not a plugin package")]
    NotAPackage,
    #[error("the package ends before its contents do")]
    Truncated,
    #[error("there are unexpected bytes after the package")]
    TrailingBytes,
    #[error("the {0} is larger than a package may hold")]
    TooLarge(&'static str),
    #[error("the code is not a WebAssembly component")]
    NotAComponent,
    #[error("the manifest is not UTF-8")]
    NotText,
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error("the package is already signed")]
    AlreadySigned,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    #[error(transparent)]
    Package(#[from] PackageError),
    #[error("the package is not signed")]
    Unsigned,
    #[error("the signature does not match the contents")]
    BadSignature,
    #[error("the signing key {0} is not trusted")]
    UntrustedKey(PublicKey),
    #[error("the signing key {0} is revoked")]
    RevokedKey(PublicKey),
    #[error("this package is revoked")]
    RevokedPackage,
    #[error("the key {key} does not sign for publisher {publisher}")]
    WrongPublisher { publisher: String, key: PublicKey },
}

/// What can be said about a signature without deciding whom to trust.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignatureState {
    Unsigned,
    /// The contents are as the holder of this key signed them. It says nothing about who that is.
    Intact(PublicKey),
    Broken,
}

/// A package taken apart, not yet trusted.
#[derive(Debug, Clone)]
pub struct Package<'a> {
    manifest: &'a [u8],
    component: &'a [u8],
    signed: &'a [u8],
    signature: Option<(PublicKey, &'a [u8])>,
}

impl<'a> Package<'a> {
    /// Checks the structure only.
    pub fn read(bytes: &'a [u8]) -> Result<Self, PackageError> {
        if !bytes.starts_with(MAGIC) {
            return Err(PackageError::NotAPackage);
        }
        let length = |at: usize| {
            bytes
                .get(at..at + 4)
                .and_then(|b| b.try_into().ok())
                .map(|b| u32::from_le_bytes(b) as usize)
                .ok_or(PackageError::Truncated)
        };
        let (manifest, component) = (length(8)?, length(12)?);
        if manifest > MAX_MANIFEST_BYTES {
            return Err(PackageError::TooLarge("manifest"));
        }
        if component > MAX_COMPONENT_BYTES {
            return Err(PackageError::TooLarge("component"));
        }
        // Both are small, so this cannot overflow.
        let end = HEADER + manifest + component;
        let signed = bytes.get(..end).ok_or(PackageError::Truncated)?;
        let rest = &bytes[end..];
        let signature = if rest.is_empty() {
            None
        } else if rest.len() == SIGNATURE_BLOCK && rest.starts_with(SIGNATURE_MAGIC) {
            let mut key = [0; 32];
            key.copy_from_slice(&rest[8..40]);
            Some((PublicKey(key), &rest[40..]))
        } else if rest.len() < SIGNATURE_BLOCK {
            return Err(PackageError::Truncated);
        } else {
            return Err(PackageError::TrailingBytes);
        };
        Ok(Self {
            manifest: &signed[HEADER..HEADER + manifest],
            component: &signed[HEADER + manifest..],
            signed,
            signature,
        })
    }

    pub fn manifest(&self) -> Result<Manifest, PackageError> {
        let text = std::str::from_utf8(self.manifest).map_err(|_| PackageError::NotText)?;
        Ok(Manifest::parse(text)?)
    }

    pub fn component(&self) -> &'a [u8] {
        self.component
    }

    pub fn signature(&self) -> SignatureState {
        match self.signature {
            None => SignatureState::Unsigned,
            Some((key, signature)) if key.verifies(DOMAIN, self.signed, signature) => {
                SignatureState::Intact(key)
            }
            Some(_) => SignatureState::Broken,
        }
    }
}

/// An unsigned package of a manifest and a component.
pub fn pack(manifest: &str, component: &[u8]) -> Result<Vec<u8>, PackageError> {
    Manifest::parse(manifest)?;
    if !is_component(component) {
        return Err(PackageError::NotAComponent);
    }
    if component.len() > MAX_COMPONENT_BYTES {
        return Err(PackageError::TooLarge("component"));
    }
    let mut out = MAGIC.to_vec();
    out.extend((manifest.len() as u32).to_le_bytes());
    out.extend((component.len() as u32).to_le_bytes());
    out.extend_from_slice(manifest.as_bytes());
    out.extend_from_slice(component);
    Ok(out)
}

pub fn sign(package: &[u8], key: &SigningKey) -> Result<Vec<u8>, PackageError> {
    if Package::read(package)?.signature.is_some() {
        return Err(PackageError::AlreadySigned);
    }
    let signature = key.sign(DOMAIN, package);
    Ok([
        package,
        SIGNATURE_MAGIC,
        &key.public_key().0,
        signature.as_slice(),
    ]
    .concat())
}

/// A package whose signature, signer, publisher and manifest have all been checked.
#[derive(Debug, Clone)]
pub struct VerifiedPackage {
    manifest: Manifest,
    component: Arc<[u8]>,
    signer: PublicKey,
    sha256: String,
}

impl VerifiedPackage {
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn component(&self) -> &[u8] {
        &self.component
    }

    pub fn signer(&self) -> PublicKey {
        self.signer
    }

    /// Of the whole file, in hex.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

/// The signature is checked before anything the package says is read.
pub fn verify(package: &[u8], trust: &TrustStore) -> Result<VerifiedPackage, VerifyError> {
    let read = Package::read(package)?;
    let signer = match read.signature() {
        SignatureState::Unsigned => return Err(VerifyError::Unsigned),
        SignatureState::Broken => return Err(VerifyError::BadSignature),
        SignatureState::Intact(key) => key,
    };
    if trust.is_revoked_key(&signer) {
        return Err(VerifyError::RevokedKey(signer));
    }
    if !trust.knows(&signer) {
        return Err(VerifyError::UntrustedKey(signer));
    }
    let sha256 = sha256_hex(package);
    if trust.is_revoked_package(&sha256) {
        return Err(VerifyError::RevokedPackage);
    }
    let manifest = read.manifest()?;
    if !trust.signs_for(&signer, &manifest.publisher) {
        return Err(VerifyError::WrongPublisher {
            publisher: manifest.publisher,
            key: signer,
        });
    }
    if !is_component(read.component()) {
        return Err(PackageError::NotAComponent.into());
    }
    Ok(VerifiedPackage {
        manifest,
        component: read.component().into(),
        signer,
        sha256,
    })
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
