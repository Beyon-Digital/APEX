mod common;

use apex_plugin::catalog::{self, CatalogError, Entry, Index, Publisher, Release};
use apex_plugin::package::sha256_hex;
use apex_plugin::{SigningKey, VerifyError};
use apex_plugin_api::{host_api, Badge, Version};
use common::*;

const NOW: u64 = 1_800_000_000;

fn release(version: &str, package: &[u8], signer: &SigningKey) -> Release {
    Release {
        version: Version::parse(version).unwrap(),
        api: Version::new(0, 1, 0),
        url: format!("packages/quotes-{version}.apexplug"),
        sha256: sha256_hex(package),
        size: package.len() as u64,
        signer: signer.public_key(),
        badge: Badge::Conformant,
        yanked: false,
    }
}

struct World {
    root: SigningKey,
    publisher: SigningKey,
    package: Vec<u8>,
    index: Index,
}

fn world() -> World {
    let root = key();
    let publisher = key();
    let package = signed("acme", "1.0.0", &publisher);
    let index = Index {
        serial: 5,
        issued_at: NOW - 100,
        expires_at: NOW + 100,
        publishers: vec![Publisher {
            id: "acme".into(),
            keys: vec![publisher.public_key()],
        }],
        plugins: vec![Entry {
            id: "acme.quotes".into(),
            publisher: "acme".into(),
            name: "Quotes".into(),
            versions: vec![release("1.0.0", &package, &publisher)],
        }],
        revoked_keys: vec![],
        revoked_packages: vec![],
    };
    World {
        root,
        publisher,
        package,
        index,
    }
}

impl World {
    fn file(&self) -> String {
        catalog::sign(&serde_json::to_string(&self.index).unwrap(), &self.root).unwrap()
    }

    fn read(&self) -> Result<catalog::Catalog, CatalogError> {
        catalog::verify(self.file().as_bytes(), &[self.root.public_key()], NOW, None)
    }

    fn download(&self, bytes: &[u8]) -> Result<(), CatalogError> {
        self.read()
            .unwrap()
            .check_download("acme.quotes", &Version::new(1, 0, 0), bytes)
            .map(|_| ())
    }
}

#[test]
fn a_catalog_round_trips_and_accepts_the_listed_package() {
    let world = world();
    let catalog = world.read().unwrap();
    assert_eq!(catalog.index(), &world.index);
    assert_eq!(catalog.key(), world.root.public_key());
    let verified = catalog
        .check_download("acme.quotes", &Version::new(1, 0, 0), &world.package)
        .unwrap();
    assert_eq!(verified.manifest().id, "acme.quotes");
}

#[test]
fn only_a_pinned_root_may_sign_the_catalog() {
    let world = world();
    let file = world.file();
    assert_eq!(
        catalog::verify(file.as_bytes(), &[key().public_key()], NOW, None).unwrap_err(),
        CatalogError::UntrustedKey
    );
    assert_eq!(
        catalog::verify(file.as_bytes(), &[], NOW, None).unwrap_err(),
        CatalogError::UntrustedKey
    );
}

#[test]
fn a_tampered_catalog_is_refused() {
    let world = world();
    let file = world.file();
    let tampered = file.replace("\\\"serial\\\":5", "\\\"serial\\\":9");
    assert_ne!(tampered, file);
    assert_eq!(
        catalog::verify(tampered.as_bytes(), &[world.root.public_key()], NOW, None).unwrap_err(),
        CatalogError::BadSignature
    );
    assert!(matches!(
        catalog::verify(b"{}", &[world.root.public_key()], NOW, None),
        Err(CatalogError::Syntax(_))
    ));
}

#[test]
fn a_catalog_signature_is_not_a_package_signature() {
    // The same key signs both; the domains keep them apart.
    let world = world();
    let file = world.file().replace("apex-catalog/1", "apex-catalog/2");
    assert_eq!(
        catalog::verify(file.as_bytes(), &[world.root.public_key()], NOW, None).unwrap_err(),
        CatalogError::Format("apex-catalog/2".into())
    );
}

#[test]
fn stale_and_rolled_back_catalogs_are_refused() {
    let world = world();
    let file = world.file();
    let roots = [world.root.public_key()];
    assert_eq!(
        catalog::verify(file.as_bytes(), &roots, NOW + 100, None).unwrap_err(),
        CatalogError::Expired(NOW + 100)
    );
    assert_eq!(
        catalog::verify(file.as_bytes(), &roots, NOW, Some(6)).unwrap_err(),
        CatalogError::RolledBack {
            offered: 5,
            seen: 6
        }
    );
    catalog::verify(file.as_bytes(), &roots, NOW, Some(5)).unwrap();
}

#[test]
fn the_latest_release_that_fits_the_host() {
    let mut world = world();
    let entry = &mut world.index.plugins[0];
    let mut newer = entry.versions[0].clone();
    newer.version = Version::new(1, 2, 0);
    let mut withdrawn = newer.clone();
    withdrawn.version = Version::new(1, 3, 0);
    withdrawn.yanked = true;
    let mut future = newer.clone();
    future.version = Version::new(2, 0, 0);
    future.api = Version::new(0, 2, 0);
    entry.versions.extend([withdrawn, future, newer]);
    let catalog = world.read().unwrap();
    let latest = catalog.latest("acme.quotes", &host_api()).unwrap();
    assert_eq!(latest.version, Version::new(1, 2, 0));
    assert!(catalog.latest("acme.nothing", &host_api()).is_none());
    assert!(catalog
        .latest("acme.quotes", &Version::new(0, 3, 0))
        .is_none());
}

#[test]
fn a_download_must_be_exactly_what_is_listed() {
    let mut world = world();
    world.download(&world.package).unwrap();

    // Another package properly signed by the same publisher.
    let other = signed("acme", "1.0.1", &world.publisher);
    assert!(matches!(
        world.download(&other),
        Err(CatalogError::Mismatch(_))
    ));
    let mut tampered = world.package.clone();
    *tampered.last_mut().unwrap() ^= 1;
    assert_eq!(
        world.download(&tampered),
        Err(CatalogError::Mismatch("hash"))
    );
    let catalog = world.read().unwrap();
    assert_eq!(
        catalog
            .check_download("acme.quotes", &Version::new(9, 0, 0), &world.package)
            .unwrap_err(),
        CatalogError::Unknown
    );

    // The listing names a different version than the package holds.
    world.index.plugins[0].versions[0] = release("1.0.0", &other, &world.publisher);
    assert_eq!(
        world.download(&other),
        Err(CatalogError::Mismatch("version"))
    );
}

#[test]
fn a_download_signed_by_someone_else_is_refused() {
    let mut world = world();
    let stranger = key();
    let forged = signed("acme", "1.0.0", &stranger);
    // The listing claims the publisher's key.
    world.index.plugins[0].versions[0] = release("1.0.0", &forged, &world.publisher);
    assert_eq!(
        world.download(&forged),
        Err(CatalogError::Mismatch("signer"))
    );
    // The listing names the stranger's key, which the publisher does not have.
    world.index.plugins[0].versions[0] = release("1.0.0", &forged, &stranger);
    assert!(matches!(
        catalog::sign(&serde_json::to_string(&world.index).unwrap(), &world.root),
        Err(CatalogError::Invalid(_))
    ));
}

#[test]
fn revocations_in_the_catalog_apply_to_downloads() {
    let mut world = world();
    world.index.revoked_packages = vec![sha256_hex(&world.package)];
    assert_eq!(
        world.download(&world.package),
        Err(CatalogError::Package(VerifyError::RevokedPackage))
    );
    world.index.revoked_packages.clear();
    world.index.revoked_keys = vec![world.publisher.public_key()];
    assert_eq!(
        world.download(&world.package),
        Err(CatalogError::Package(VerifyError::RevokedKey(
            world.publisher.public_key()
        )))
    );
}

#[test]
fn an_inconsistent_index_is_not_signed() {
    type Spoil = fn(&mut Index);
    let spoils: [(&str, Spoil); 9] = [
        ("unknown publisher", |i| i.publishers.clear()),
        ("another's id", |i| i.plugins[0].id = "other.quotes".into()),
        ("listed twice", |i| {
            let copy = i.plugins[0].clone();
            i.plugins.push(copy);
        }),
        ("version twice", |i| {
            let copy = i.plugins[0].versions[0].clone();
            i.plugins[0].versions.push(copy);
        }),
        ("bad hash", |i| {
            i.plugins[0].versions[0].sha256 = "ab".into()
        }),
        ("parent path", |i| {
            i.plugins[0].versions[0].url = "../x".into()
        }),
        ("plain http", |i| {
            i.plugins[0].versions[0].url = "http://x.example/p".into()
        }),
        ("absolute path", |i| {
            i.plugins[0].versions[0].url = "/etc/passwd".into()
        }),
        ("never valid", |i| i.expires_at = i.issued_at),
    ];
    for (what, spoil) in spoils {
        let mut world = world();
        spoil(&mut world.index);
        let result = catalog::sign(&serde_json::to_string(&world.index).unwrap(), &world.root);
        assert!(
            matches!(result, Err(CatalogError::Invalid(_))),
            "{what}: {result:?}"
        );
    }
    assert!(matches!(
        catalog::sign("{\"serial\":1}", &key()),
        Err(CatalogError::Syntax(_))
    ));
}
