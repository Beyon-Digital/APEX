use apex_plugin_api::{
    api_compatible, host_api, Grant, Limits, Manifest, ManifestError, Method, PluginKind, Tier,
    Version, HOST_API, WIT,
};

const GOOD: &str = r#"
manifest_version = 1
id = "acme.quotes"
name = "Acme quotes"
version = "1.2.3"
publisher = "acme"
api = "0.1.0"
tier = "wasm"
kinds = ["market_data"]

[market_data]
snapshot = true
timeframes = ["1m", "1d"]

[[permissions.network]]
host = "api.acme.example"
methods = ["GET"]
paths = ["/v1/quote", "/v1/history/*"]

[[permissions.credentials]]
name = "acme"
fields = ["api_key", "api_secret"]
hosts = ["api.acme.example"]

[limits]
memory_bytes = 1048576
"#;

const SECOND_HOST: &str = "[[permissions.network]]\nhost = \"b.acme.example\"\nmethods = [\"GET\"]\npaths = [\"/x\"]\n\n[[permissions.credentials]]";

fn changed(from: &str, to: &str) -> String {
    assert!(GOOD.contains(from), "the fixture no longer has {from:?}");
    GOOD.replace(from, to)
}

fn rejected(from: &str, to: &str) -> ManifestError {
    Manifest::parse(&changed(from, to)).expect_err(to)
}

fn invalid_field(from: &str, to: &str, field: &str) {
    match rejected(from, to) {
        ManifestError::Invalid { field: found, .. } => assert_eq!(found, field, "{to}"),
        other => panic!("{to}: {other:?}"),
    }
}

#[test]
fn reads_a_manifest_and_fills_in_the_default_limits() {
    let manifest = Manifest::parse(GOOD).unwrap();
    assert_eq!(manifest.id, "acme.quotes");
    assert_eq!(manifest.version, Version::new(1, 2, 3));
    assert_eq!(manifest.tier, Tier::Wasm);
    assert_eq!(manifest.kinds, [PluginKind::MarketData]);
    assert_eq!(manifest.permissions.network[0].methods, [Method::Get]);
    assert_eq!(manifest.permissions.network[0].effective_port(), 443);
    assert_eq!(manifest.limits.memory_bytes, 1 << 20);
    assert_eq!(
        manifest.limits.fuel_per_call,
        Limits::default().fuel_per_call
    );
    assert!(!manifest.permissions.credentials[0].optional);
}

#[test]
fn a_manifest_survives_writing_and_reading_again() {
    let manifest = Manifest::parse(GOOD).unwrap();
    let again = Manifest::parse(&manifest.to_toml().unwrap()).unwrap();
    assert_eq!(again, manifest);
}

#[test]
fn garbage_unknown_keys_and_unknown_manifest_versions_are_refused() {
    assert!(matches!(
        Manifest::parse("not toml ["),
        Err(ManifestError::Syntax(_))
    ));
    assert!(matches!(Manifest::parse(""), Err(ManifestError::Syntax(_))));
    // A misspelt permission key must not be ignored.
    assert!(matches!(
        rejected("paths = [", "path = ["),
        ManifestError::Syntax(_)
    ));
    assert!(matches!(
        rejected("tier = \"wasm\"", "tier = \"wasm\"\nallow_orders = true"),
        ManifestError::Syntax(_)
    ));
    assert_eq!(
        rejected("manifest_version = 1", "manifest_version = 2"),
        ManifestError::Version(2)
    );
    // The version is reported even when a later format adds keys.
    assert_eq!(
        rejected("manifest_version = 1", "manifest_version = 9\nnew_key = 1"),
        ManifestError::Version(9)
    );
    let long = format!("{GOOD}\n# {}", "x".repeat(70 * 1024));
    assert_eq!(Manifest::parse(&long), Err(ManifestError::TooLarge));
}

#[test]
fn methods_that_write_do_not_parse() {
    for method in ["POST", "PUT", "DELETE", "PATCH", "get", "*"] {
        assert!(matches!(
            rejected("methods = [\"GET\"]", &format!("methods = [\"{method}\"]")),
            ManifestError::Syntax(_)
        ));
    }
}

#[test]
fn identity_rules() {
    invalid_field("id = \"acme.quotes\"", "id = \"other.quotes\"", "id");
    invalid_field("id = \"acme.quotes\"", "id = \"acme.\"", "id");
    invalid_field("id = \"acme.quotes\"", "id = \"acme.Quotes\"", "id");
    invalid_field("id = \"acme.quotes\"", "id = \"acme.a/../b\"", "id");
    invalid_field("publisher = \"acme\"", "publisher = \"Ac me\"", "publisher");
    invalid_field("name = \"Acme quotes\"", "name = \"  \"", "name");
    invalid_field("name = \"Acme quotes\"", "name = \"a\\u001bb\"", "name");
    invalid_field("kinds = [\"market_data\"]", "kinds = []", "kinds");
    invalid_field(
        "kinds = [\"market_data\"]",
        "kinds = [\"market_data\", \"market_data\"]",
        "kinds",
    );
    invalid_field(
        "[market_data]\nsnapshot = true\ntimeframes = [\"1m\", \"1d\"]",
        "",
        "market_data",
    );
    invalid_field(
        "kinds = [\"market_data\"]",
        "kinds = [\"news\"]",
        "market_data",
    );
    invalid_field(
        "timeframes = [\"1m\", \"1d\"]",
        "timeframes = [\"1 m\"]",
        "market_data.timeframes",
    );
}

#[test]
fn hosts_must_be_exact_names_or_loopback() {
    for host in [
        "*.acme.example",
        "*",
        "acme",
        "API.acme.example",
        "api.acme.example.",
        "api.acme.example/",
        "user@api.acme.example",
        "api.acme.example:443",
        "10.0.0.1",
        "169.254.169.254",
        "93.184.216.34",
        "[fe80::1]",
        "127.0.0.2",
        "0x7f.1",
        "127.1",
        "",
    ] {
        let text = GOOD.replace("api.acme.example", host);
        assert!(
            matches!(Manifest::parse(&text), Err(ManifestError::Invalid { .. })),
            "{host:?} was accepted"
        );
    }
    for host in [
        "localhost",
        "127.0.0.1",
        "[::1]",
        "a-b.acme.co.in",
        "xn--bcher-kva.example",
    ] {
        Manifest::parse(&GOOD.replace("api.acme.example", host)).expect(host);
    }
}

#[test]
fn plain_http_is_for_loopback_only() {
    invalid_field(
        "methods = [\"GET\"]",
        "scheme = \"http\"\nmethods = [\"GET\"]",
        "permissions.network[0]",
    );
    let local = GOOD.replace("api.acme.example", "127.0.0.1").replace(
        "methods = [\"GET\"]",
        "scheme = \"http\"\nport = 8080\nmethods = [\"GET\"]",
    );
    assert_eq!(
        Manifest::parse(&local).unwrap().permissions.network[0].effective_port(),
        8080
    );
}

#[test]
fn paths_must_be_plain_absolute_paths() {
    for path in [
        "v1",
        "/v1/../admin",
        "/v1/./x",
        "/v1/*/x",
        "/v1*",
        "/v1?x=1",
        "/v1#a",
        "/v%31",
        "/a\\\\b",
        "",
        "/a b",
    ] {
        invalid_field(
            "\"/v1/quote\"",
            &format!("\"{path}\""),
            "permissions.network[0]",
        );
    }
    invalid_field(
        "paths = [\"/v1/quote\", \"/v1/history/*\"]",
        "paths = []",
        "permissions.network[0]",
    );
    invalid_field(
        "methods = [\"GET\"]",
        "methods = []",
        "permissions.network[0]",
    );
    invalid_field(
        "methods = [\"GET\"]",
        "port = 0\nmethods = [\"GET\"]",
        "permissions.network[0]",
    );
}

#[test]
fn a_credential_may_only_go_to_a_host_the_plugin_may_reach() {
    invalid_field(
        "hosts = [\"api.acme.example\"]",
        "hosts = [\"evil.example\"]",
        "permissions.credentials[0]",
    );
    invalid_field(
        "hosts = [\"api.acme.example\"]",
        "hosts = []",
        "permissions.credentials[0]",
    );
    invalid_field(
        "fields = [\"api_key\", \"api_secret\"]",
        "fields = []",
        "permissions.credentials[0]",
    );
    invalid_field(
        "name = \"acme\"\nfields",
        "name = \"a b\"\nfields",
        "permissions.credentials[0]",
    );
    let twice = format!(
        "{GOOD}\n[[permissions.credentials]]\nname = \"acme\"\nfields = [\"k\"]\nhosts = [\"api.acme.example\"]\n"
    );
    assert!(matches!(
        Manifest::parse(&twice),
        Err(ManifestError::Invalid { .. })
    ));
}

#[test]
fn a_limit_of_zero_is_refused() {
    invalid_field(
        "memory_bytes = 1048576",
        "memory_bytes = 0",
        "limits.memory_bytes",
    );
    invalid_field(
        "memory_bytes = 1048576",
        "fuel_per_call = 0",
        "limits.fuel_per_call",
    );
    // A plugin that makes no requests at all is fine.
    Manifest::parse(&changed(
        "memory_bytes = 1048576",
        "http_requests_per_call = 0",
    ))
    .unwrap();
}

#[test]
fn the_host_caps_every_limit() {
    let asked = Limits {
        memory_bytes: u64::MAX,
        fuel_per_call: 5,
        call_timeout_ms: u64::MAX,
        http_requests_per_call: u32::MAX,
        http_requests_per_minute: 1,
        response_bytes: u64::MAX,
        events_per_call: u32::MAX,
    };
    let ceiling = Limits::CEILING;
    assert_eq!(
        asked.capped(&ceiling),
        Limits {
            fuel_per_call: 5,
            http_requests_per_minute: 1,
            ..ceiling
        }
    );
}

#[test]
fn api_versions() {
    let v = |text: &str| Version::parse(text).unwrap();
    assert!(api_compatible(&v("0.1.0"), &v("0.1.0")));
    assert!(api_compatible(&v("0.1.4"), &v("0.1.0")));
    assert!(!api_compatible(&v("0.1.0"), &v("0.1.4")), "host is older");
    assert!(
        !api_compatible(&v("0.2.0"), &v("0.1.0")),
        "0.x minor breaks"
    );
    assert!(!api_compatible(&v("0.1.0"), &v("0.2.0")));
    assert!(api_compatible(&v("1.4.0"), &v("1.2.7")));
    assert!(!api_compatible(&v("1.2.0"), &v("1.3.0")));
    assert!(!api_compatible(&v("2.0.0"), &v("1.0.0")));
    assert!(!api_compatible(&v("0.1.0"), &v("0.1.0-beta.1")));
    assert_eq!(host_api(), v(HOST_API));
}

#[test]
fn the_wit_package_carries_the_host_api_version() {
    assert!(WIT.contains(&format!("package apex:plugin@{HOST_API};")));
}

#[test]
fn an_update_that_asks_for_more_is_not_covered_by_the_old_grant() {
    let old = Manifest::parse(GOOD).unwrap();
    let grant = Grant::everything(&old);
    assert_eq!(grant.missing(&old), Vec::<String>::new());

    let narrower = Manifest::parse(&changed("\"/v1/history/*\"", "\"/v1/history/day\"")).unwrap();
    assert!(grant.missing(&narrower).is_empty());

    for (from, to) in [
        ("\"/v1/quote\"", "\"/v1/quote\", \"/v1/account\""),
        ("\"/v1/quote\"", "\"/v1/*\""),
        ("methods = [\"GET\"]", "methods = [\"GET\", \"HEAD\"]"),
        ("methods = [\"GET\"]", "port = 8443\nmethods = [\"GET\"]"),
        ("[[permissions.credentials]]", SECOND_HOST),
    ] {
        let wider = Manifest::parse(&changed(from, to)).unwrap();
        assert!(!grant.missing(&wider).is_empty(), "{to} was covered");
    }

    // A credential sent somewhere new needs approval again.
    let moved = changed("[[permissions.credentials]]", SECOND_HOST).replace(
        "hosts = [\"api.acme.example\"]",
        "hosts = [\"api.acme.example\", \"b.acme.example\"]",
    );
    let moved = Manifest::parse(&moved).unwrap();
    let mut network_only = Grant::everything(&moved);
    network_only.credentials = grant.credentials.clone();
    assert_eq!(network_only.missing(&moved).len(), 1);
}

#[test]
fn a_required_credential_must_be_granted_and_an_optional_one_may_be_declined() {
    let required = Manifest::parse(GOOD).unwrap();
    let mut grant = Grant::everything(&required);
    grant.credentials.clear();
    assert_eq!(grant.missing(&required).len(), 1);
    let optional = Manifest::parse(&changed(
        "hosts = [\"api.acme.example\"]",
        "hosts = [\"api.acme.example\"]\noptional = true",
    ))
    .unwrap();
    assert!(grant.missing(&optional).is_empty());
    assert!(!Grant::default().missing(&optional).is_empty(), "network");
}

#[test]
fn a_grant_can_be_stored() {
    let grant = Grant::everything(&Manifest::parse(GOOD).unwrap());
    let text = serde_json::to_string(&grant).unwrap();
    assert_eq!(serde_json::from_str::<Grant>(&text).unwrap(), grant);
}
