mod common;

use common::*;
use std::path::Path;
use std::process::{Command, Output};

fn run(directory: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_apex-plugin"))
        .current_dir(directory)
        .args(args)
        .output()
        .unwrap()
}

fn ok(directory: &Path, args: &[&str]) -> String {
    let output = run(directory, args);
    assert!(
        output.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn status(directory: &Path, args: &[&str]) -> i32 {
    run(directory, args).status.code().unwrap()
}

#[test]
fn pack_sign_verify_and_inspect() {
    let at = directory("cli-package");
    std::fs::write(at.join("plugin.toml"), manifest("acme", "1.0.0")).unwrap();
    // A core module is made into a component on the way in.
    std::fs::write(at.join("plugin.wasm"), EMPTY_MODULE).unwrap();

    let public = ok(&at, &["keygen", "publisher.key"]).trim().to_owned();
    assert_eq!(public.len(), 64);
    assert_eq!(status(&at, &["keygen", "publisher.key"]), 2, "overwrote");

    ok(
        &at,
        &[
            "pack",
            "--manifest",
            "plugin.toml",
            "--wasm",
            "plugin.wasm",
            "--out",
            "u.apexplug",
        ],
    );
    let trusted = format!("acme={public}");
    assert_eq!(
        status(&at, &["verify", "u.apexplug", "--publisher", &trusted]),
        1,
        "unsigned"
    );
    ok(
        &at,
        &[
            "sign",
            "u.apexplug",
            "--key",
            "publisher.key",
            "--out",
            "s.apexplug",
        ],
    );
    let verified = ok(&at, &["verify", "s.apexplug", "--publisher", &trusted]);
    assert!(verified.contains("acme.quotes 1.0.0"), "{verified}");

    let seen = ok(&at, &["inspect", "s.apexplug"]);
    for expected in [
        "acme.quotes",
        "GET https://api.acme.example:443 /v1/quote",
        &public,
        "not checked against any trusted key",
    ] {
        assert!(seen.contains(expected), "{expected:?} is not in\n{seen}");
    }

    let mut bytes = std::fs::read(at.join("s.apexplug")).unwrap();
    bytes[40] ^= 1;
    std::fs::write(at.join("t.apexplug"), bytes).unwrap();
    assert_eq!(
        status(&at, &["verify", "t.apexplug", "--publisher", &trusted]),
        1
    );
    assert_eq!(status(&at, &["inspect", "t.apexplug"]), 1);

    let stranger = ok(&at, &["keygen", "stranger.key"]).trim().to_owned();
    assert_eq!(
        status(
            &at,
            &[
                "verify",
                "s.apexplug",
                "--publisher",
                &format!("acme={stranger}")
            ]
        ),
        1
    );
}

#[test]
fn a_catalog_is_signed_and_verified() {
    let at = directory("cli-catalog");
    let root = ok(&at, &["keygen", "root.key"]).trim().to_owned();
    std::fs::write(
        at.join("index.json"),
        r#"{"serial":1,"issued_at":0,"expires_at":99999999999,"publishers":[],"plugins":[]}"#,
    )
    .unwrap();
    ok(
        &at,
        &[
            "sign",
            "index.json",
            "--key",
            "root.key",
            "--out",
            "catalog.json",
        ],
    );
    let seen = ok(&at, &["verify", "catalog.json", "--root-key", &root]);
    assert!(seen.contains("serial 1"), "{seen}");
    assert_eq!(
        status(
            &at,
            &[
                "verify",
                "catalog.json",
                "--root-key",
                &root,
                "--min-serial",
                "2"
            ]
        ),
        1
    );
}

#[test]
fn wrong_usage_is_not_a_failed_verification() {
    let at = directory("cli-usage");
    for args in [
        &[][..],
        &["frobnicate"],
        &["verify"],
        &["verify", "missing.apexplug", "--publisher", "acme=zz"],
        &[
            "pack",
            "--manifest",
            "missing",
            "--wasm",
            "missing",
            "--out",
            "x",
        ],
        &["sign", "x", "--key"],
        &["inspect", "a", "b"],
    ] {
        assert_eq!(status(&at, args), 2, "{args:?}");
    }
}
