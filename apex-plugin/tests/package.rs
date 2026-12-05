mod common;

use apex_plugin::component::{componentize, is_component};
use apex_plugin::package::{self, sha256_hex, MAX_COMPONENT_BYTES};
use apex_plugin::{Package, PackageError, SignatureState, TrustStore, VerifyError};
use common::*;

#[test]
fn a_signed_package_verifies_and_gives_back_its_contents() {
    let key = key();
    let bytes = signed("acme", "1.0.0", &key);
    let verified = package::verify(&bytes, &trusting("acme", &key)).unwrap();
    assert_eq!(verified.manifest().id, "acme.quotes");
    assert_eq!(verified.component(), EMPTY_COMPONENT);
    assert_eq!(verified.signer(), key.public_key());
    assert_eq!(verified.sha256(), sha256_hex(&bytes));
}

#[test]
fn every_single_flipped_byte_is_caught() {
    let key = key();
    let bytes = signed("acme", "1.0.0", &key);
    let trust = trusting("acme", &key);
    for index in 0..bytes.len() {
        let mut tampered = bytes.clone();
        tampered[index] ^= 0x01;
        assert!(
            package::verify(&tampered, &trust).is_err(),
            "a change at byte {index} of {} went unnoticed",
            bytes.len()
        );
    }
}

#[test]
fn truncated_and_extended_packages_are_refused() {
    let key = key();
    let bytes = signed("acme", "1.0.0", &key);
    let trust = trusting("acme", &key);
    for length in 0..bytes.len() {
        assert!(
            package::verify(&bytes[..length], &trust).is_err(),
            "{length} bytes were accepted"
        );
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(
        package::verify(&longer, &trust).unwrap_err(),
        VerifyError::Package(PackageError::TrailingBytes)
    );
}

#[test]
fn lengths_that_lie_are_refused_without_reading_past_the_end() {
    let key = key();
    let mut bytes = signed("acme", "1.0.0", &key);
    bytes[12..16].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        Package::read(&bytes).unwrap_err(),
        PackageError::TooLarge("component")
    );
    bytes[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
    assert_eq!(
        Package::read(&bytes).unwrap_err(),
        PackageError::TooLarge("manifest")
    );
    assert_eq!(
        Package::read(b"PK\x03\x04 something else").unwrap_err(),
        PackageError::NotAPackage
    );
}

#[test]
fn an_unsigned_package_does_not_verify() {
    let unsigned = package::pack(&manifest("acme", "1.0.0"), EMPTY_COMPONENT).unwrap();
    assert_eq!(
        package::verify(&unsigned, &trusting("acme", &key())).unwrap_err(),
        VerifyError::Unsigned
    );
    assert_eq!(
        Package::read(&unsigned).unwrap().signature(),
        SignatureState::Unsigned
    );
}

#[test]
fn the_wrong_signer_is_refused() {
    let publisher = key();
    let stranger = key();
    let bytes = signed("acme", "1.0.0", &stranger);
    assert_eq!(
        package::verify(&bytes, &trusting("acme", &publisher)).unwrap_err(),
        VerifyError::UntrustedKey(stranger.public_key())
    );
    // A trusted publisher cannot publish under another's name.
    let mut trust = trusting("acme", &publisher);
    trust.trust("other", stranger.public_key());
    assert_eq!(
        package::verify(&bytes, &trust).unwrap_err(),
        VerifyError::WrongPublisher {
            publisher: "acme".into(),
            key: stranger.public_key()
        }
    );
    assert!(package::verify(&bytes, &TrustStore::new()).is_err());
}

#[test]
fn a_signature_moved_from_another_package_is_refused() {
    let key = key();
    let old = signed("acme", "1.0.0", &key);
    let new = package::pack(&manifest("acme", "2.0.0"), EMPTY_COMPONENT).unwrap();
    let mut forged = new.clone();
    forged.extend_from_slice(&old[old.len() - 104..]);
    assert_eq!(
        package::verify(&forged, &trusting("acme", &key)).unwrap_err(),
        VerifyError::BadSignature
    );
    assert_eq!(
        Package::read(&forged).unwrap().signature(),
        SignatureState::Broken
    );
}

#[test]
fn revocation_by_key_and_by_package() {
    let key = key();
    let bytes = signed("acme", "1.0.0", &key);
    let mut trust = trusting("acme", &key);
    trust.revoke_package(&sha256_hex(&bytes).to_uppercase());
    assert_eq!(
        package::verify(&bytes, &trust).unwrap_err(),
        VerifyError::RevokedPackage
    );
    let mut trust = trusting("acme", &key);
    trust.revoke_key(key.public_key());
    assert_eq!(
        package::verify(&bytes, &trust).unwrap_err(),
        VerifyError::RevokedKey(key.public_key())
    );
}

#[test]
fn a_malformed_manifest_is_refused_even_when_properly_signed() {
    let key = key();
    for manifest in ["not toml [", "manifest_version = 1"] {
        assert!(matches!(
            package::pack(manifest, EMPTY_COMPONENT),
            Err(PackageError::Manifest(_))
        ));
    }
    // Built by hand, as a hostile packer would.
    let text = manifest_bytes(b"manifest_version = 1\nid = 3\n");
    let bytes = package::sign(&text, &key).unwrap();
    assert!(matches!(
        package::verify(&bytes, &trusting("acme", &key)),
        Err(VerifyError::Package(PackageError::Manifest(_)))
    ));
    let bytes = package::sign(&manifest_bytes(&[0xff, 0xfe]), &key).unwrap();
    assert_eq!(
        package::verify(&bytes, &trusting("acme", &key)).unwrap_err(),
        VerifyError::Package(PackageError::NotText)
    );
}

fn manifest_bytes(manifest: &[u8]) -> Vec<u8> {
    let mut out = b"APEXPKG1".to_vec();
    out.extend((manifest.len() as u32).to_le_bytes());
    out.extend((EMPTY_COMPONENT.len() as u32).to_le_bytes());
    out.extend_from_slice(manifest);
    out.extend_from_slice(EMPTY_COMPONENT);
    out
}

#[test]
fn only_a_component_of_a_sensible_size_is_packed() {
    let text = manifest("acme", "1.0.0");
    assert_eq!(
        package::pack(&text, EMPTY_MODULE).unwrap_err(),
        PackageError::NotAComponent
    );
    assert_eq!(
        package::pack(&text, b"MZ").unwrap_err(),
        PackageError::NotAComponent
    );
    let mut huge = EMPTY_COMPONENT.to_vec();
    huge.resize(MAX_COMPONENT_BYTES + 1, 0);
    assert_eq!(
        package::pack(&text, &huge).unwrap_err(),
        PackageError::TooLarge("component")
    );
}

#[test]
fn a_package_is_signed_once() {
    let key = key();
    let bytes = signed("acme", "1.0.0", &key);
    assert_eq!(
        package::sign(&bytes, &key).unwrap_err(),
        PackageError::AlreadySigned
    );
}

#[test]
fn componentizing() {
    assert_eq!(componentize(EMPTY_COMPONENT).unwrap(), EMPTY_COMPONENT);
    assert!(is_component(&componentize(EMPTY_MODULE).unwrap()));
    assert!(componentize(b"hello").is_err());
    assert!(componentize(b"\0asm\x01\x00\x00\x00\xff\xff\xff").is_err());
}

#[test]
fn key_files_are_private_and_never_overwritten() {
    let directory = directory("keys");
    let path = directory.join("publisher.key");
    let key = key();
    key.save_new(&path).unwrap();
    assert!(key.save_new(&path).is_err());
    assert_eq!(
        apex_plugin::SigningKey::load(&path).unwrap().public_key(),
        key.public_key()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
