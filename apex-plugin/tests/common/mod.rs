#![allow(dead_code)]

use apex_plugin::{package, SigningKey, TrustStore};

/// The smallest component: a header and nothing else.
pub const EMPTY_COMPONENT: &[u8] = b"\0asm\x0d\x00\x01\x00";
/// The smallest core module.
pub const EMPTY_MODULE: &[u8] = b"\0asm\x01\x00\x00\x00";

pub fn manifest(publisher: &str, version: &str) -> String {
    format!(
        r#"
manifest_version = 1
id = "{publisher}.quotes"
name = "Quotes"
version = "{version}"
publisher = "{publisher}"
api = "0.1.0"
tier = "wasm"
kinds = ["market_data"]

[market_data]
snapshot = true

[[permissions.network]]
host = "api.acme.example"
methods = ["GET"]
paths = ["/v1/quote"]
"#
    )
}

pub fn signed(publisher: &str, version: &str, key: &SigningKey) -> Vec<u8> {
    let unsigned = package::pack(&manifest(publisher, version), EMPTY_COMPONENT).unwrap();
    package::sign(&unsigned, key).unwrap()
}

pub fn trusting(publisher: &str, key: &SigningKey) -> TrustStore {
    let mut trust = TrustStore::new();
    trust.trust(publisher, key.public_key());
    trust
}

pub fn key() -> SigningKey {
    SigningKey::generate().unwrap()
}

/// A fresh directory under the build's temporary folder.
pub fn directory(name: &str) -> std::path::PathBuf {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}
