use apex_plugin_api::network::{authorise, MAX_URL_BYTES};
use apex_plugin_api::{Method, NetworkPermission, Refusal, Scheme};

fn permission() -> NetworkPermission {
    NetworkPermission {
        host: "api.acme.example".into(),
        port: None,
        scheme: Scheme::Https,
        methods: vec![Method::Get],
        paths: vec!["/v1/quote".into(), "/v1/history/*".into()],
    }
}

fn ask(url: &str) -> Result<String, Refusal> {
    authorise([&permission()], Method::Get, url).map(String::from)
}

#[test]
fn allows_what_is_declared() {
    for url in [
        "https://api.acme.example/v1/quote",
        "https://API.ACME.example:443/v1/quote?symbols=A,B&x=%2F",
        "https://api.acme.example/v1/history/INFY",
        "https://api.acme.example/v1/history/a/b",
    ] {
        ask(url).expect(url);
    }
    assert_eq!(
        ask("https://API.acme.example/v1/quote#frag").unwrap(),
        "https://api.acme.example/v1/quote",
        "the fragment is never sent"
    );
}

#[test]
fn refuses_other_hosts_and_ports() {
    for url in [
        "https://evil.example/v1/quote",
        "https://api.acme.example.evil.example/v1/quote",
        "https://sub.api.acme.example/v1/quote",
        "https://api.acme.example./v1/quote",
        "https://api.acme.example:8443/v1/quote",
        "https://127.0.0.1/v1/quote",
        "https://evil.example\\@api.acme.example/v1/quote",
        "https://evil.example#@api.acme.example/v1/quote",
        "https://evil.example?@api.acme.example/v1/quote",
    ] {
        assert!(
            matches!(ask(url), Err(Refusal::Host(_))),
            "{url}: {:?}",
            ask(url)
        );
    }
}

#[test]
fn refuses_other_schemes_user_names_and_nonsense() {
    assert_eq!(
        ask("http://api.acme.example/v1/quote"),
        Err(Refusal::Scheme)
    );
    assert_eq!(ask("ftp://api.acme.example/v1/quote"), Err(Refusal::Scheme));
    assert_eq!(ask("file:///etc/passwd"), Err(Refusal::Scheme));
    assert_eq!(
        ask("https://api.acme.example@evil.example/v1/quote"),
        Err(Refusal::UserInfo)
    );
    assert_eq!(
        ask("https://u:p@api.acme.example/v1/quote"),
        Err(Refusal::UserInfo)
    );
    assert_eq!(ask("/v1/quote"), Err(Refusal::Url));
    assert_eq!(ask(""), Err(Refusal::Url));
    let long = format!(
        "https://api.acme.example/v1/quote?{}",
        "x".repeat(MAX_URL_BYTES)
    );
    assert_eq!(ask(&long), Err(Refusal::TooLong));
}

#[test]
fn refuses_paths_outside_the_permission() {
    for url in [
        "https://api.acme.example/",
        "https://api.acme.example/v1/quotes",
        "https://api.acme.example/v1/quote/",
        "https://api.acme.example/v1/history",
        "https://api.acme.example/v1/history/",
        "https://api.acme.example/v1/historyx/a",
        "https://api.acme.example/V1/quote",
        "https://api.acme.example//v1/quote",
        // Dot segments are resolved before the check.
        "https://api.acme.example/v1/history/../orders",
        "https://api.acme.example/v1/history/%2e%2e/orders",
        "https://api.acme.example/v1/history/a/..\\..\\orders",
    ] {
        assert!(
            matches!(ask(url), Err(Refusal::Route { .. })),
            "{url}: {:?}",
            ask(url)
        );
    }
}

#[test]
fn refuses_encodings_a_server_might_decode_into_another_path() {
    for url in [
        "https://api.acme.example/v1/history/..%2forders",
        "https://api.acme.example/v1/history/..%2Forders",
        "https://api.acme.example/v1/history/..%5corders",
        "https://api.acme.example/v1/history/a%2eb",
        "https://api.acme.example/v1/history/%252e%252e%252forders",
        "https://api.acme.example/v1/history/a%00",
        // Some servers drop what follows ';' in a segment, and then resolve the dots.
        "https://api.acme.example/v1/history/..;/orders",
        "https://api.acme.example/v1/history/..;x=1/orders",
        "https://api.acme.example/v1/history/.;/orders",
    ] {
        assert_eq!(ask(url), Err(Refusal::EncodedPath), "{url}");
    }
    ask("https://api.acme.example/v1/history/a;b..;").expect("a parameter after a name");
}

#[test]
fn refuses_a_method_override_in_the_query() {
    for url in [
        "https://api.acme.example/v1/quote?_method=DELETE",
        "https://api.acme.example/v1/quote?a=1&_METHOD=post",
        "https://api.acme.example/v1/quote?%5Fmethod=post",
    ] {
        assert_eq!(ask(url), Err(Refusal::MethodOverride), "{url}");
    }
}

#[test]
fn the_method_must_be_declared() {
    let refused = authorise(
        [&permission()],
        Method::Head,
        "https://api.acme.example/v1/quote",
    );
    assert!(matches!(
        refused,
        Err(Refusal::Route { method: "HEAD", .. })
    ));
}

#[test]
fn no_permissions_means_no_network() {
    assert!(matches!(
        authorise([], Method::Get, "https://api.acme.example/v1/quote"),
        Err(Refusal::Host(_))
    ));
}

#[test]
fn a_refusal_never_repeats_the_query() {
    let refusal = ask("https://api.acme.example/orders?token=hunter2hunter2").unwrap_err();
    assert!(!refusal.to_string().contains("hunter2"), "{refusal}");
}

#[test]
fn loopback_http_with_a_port_and_a_root_prefix() {
    let local = NetworkPermission {
        host: "[::1]".into(),
        port: Some(9000),
        scheme: Scheme::Http,
        methods: vec![Method::Get],
        paths: vec!["/*".into()],
    };
    authorise([&local], Method::Get, "http://[::1]:9000/anything").unwrap();
    assert!(authorise([&local], Method::Get, "http://[::1]:9001/anything").is_err());
    assert!(authorise([&local], Method::Get, "https://[::1]:9000/anything").is_err());
}
