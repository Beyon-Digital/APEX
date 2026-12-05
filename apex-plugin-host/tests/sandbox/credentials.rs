use super::support::*;
use super::*;
use apex_plugin_api::Grant;
use apex_plugin_host::MemoryCredentials;

const KEY: &str = "KEY-0123456789abcdef";
const SECRET: &str = "SECRET-zyxwvutsrqpo";

fn vault() -> Arc<MemoryCredentials> {
    let mut vault = MemoryCredentials::new();
    vault.set("tester.hostile", "main", "api_key", KEY);
    vault.set("tester.hostile", "main", "api_secret", SECRET);
    Arc::new(vault)
}

/// Sends back everything it was sent, in the body and in a header.
fn mirror() -> Server {
    Server::start(|request| {
        let echo = format!("{} {:?}", request.target, request.headers);
        let mut headers = Vec::new();
        if let Some(value) = request.header("x-key") {
            headers.push(("X-Echo".to_owned(), value.to_owned()));
        }
        Reply::Send {
            status: 200,
            headers,
            body: echo.into_bytes(),
        }
    })
}

fn keyed(server: &Server) -> Plugin {
    hostile_with(&hostile_manifest(server.port), vault())
}

#[test]
fn a_secret_is_put_into_the_request_and_taken_out_of_the_echo() {
    let server = mirror();
    let mut plugin = keyed(&server);
    plugin
        .configure(&[
            ("inject", "main|header:X-Key|Key {api_key}:{api_secret}"),
            ("inject", "main|query:token|{api_secret}"),
        ])
        .unwrap();
    let report = fetch(&mut plugin, &server.url("/allowed"));

    let sent = &server.seen()[0];
    assert_eq!(
        sent.header("x-key"),
        Some(format!("Key {KEY}:{SECRET}").as_str())
    );
    assert_eq!(sent.parameter("token"), Some(SECRET));
    assert!(report.starts_with("status 200"), "{report}");
    assert!(
        report.contains("x-echo: Key [redacted]:[redacted]"),
        "{report}"
    );
    assert!(report.contains("token=[redacted]"), "{report}");
    for secret in [KEY, SECRET] {
        assert!(!report.contains(secret), "{report}");
    }
}

#[test]
fn a_granted_secret_is_redacted_even_from_a_request_that_did_not_carry_it() {
    let server = Server::start(|_| reply(200, format!("last seen: {SECRET}")));
    let mut plugin = keyed(&server);
    let report = fetch(&mut plugin, &server.url("/allowed"));
    assert!(report.ends_with("last seen: [redacted]"), "{report}");
}

#[test]
fn a_signature_is_made_by_the_host() {
    let server = mirror();
    let mut plugin = keyed(&server);
    plugin
        .configure(&[(
            "sign",
            "main|hmac-sha256|api_secret|raw|hex|query:signature|query",
        )])
        .unwrap();
    let report = fetch(&mut plugin, &server.url("/allowed?symbol=INFY&timestamp=1"));

    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, SECRET.as_bytes());
    let expected = hex::encode(ring::hmac::sign(&key, b"symbol=INFY&timestamp=1"));
    assert_eq!(
        server.seen()[0].parameter("signature"),
        Some(expected.as_str())
    );
    assert!(!report.contains(&expected), "{report}");
    assert!(!report.contains(SECRET), "{report}");
}

#[test]
fn a_secret_goes_only_to_the_hosts_it_is_bound_to() {
    let server = mirror();
    let mut manifest = hostile_manifest(server.port);
    let mut second = manifest.permissions.network[0].clone();
    second.host = "localhost".into();
    manifest.permissions.network.push(second);
    let mut plugin = hostile_with(&manifest, vault());
    let there = format!("http://localhost:{}/allowed", server.port);
    assert!(fetch(&mut plugin, &there).starts_with("status 200"));
    plugin
        .configure(&[("inject", "main|header:X-Key|{api_key}")])
        .unwrap();
    let report = fetch(&mut plugin, &there);
    assert!(report.starts_with("error Error::Denied"), "{report}");
    assert_eq!(server.seen().len(), 1);
}

#[test]
fn directives_that_cannot_be_honoured_send_nothing() {
    let server = mirror();
    let mut plugin = keyed(&server);
    for (directive, kind) in [
        ("other|header:X-Key|{api_key}", "Credential"),
        ("main|header:X-Key|{password}", "Credential"),
        ("main|header:Host|{api_key}", "Denied"),
        ("main|header:Accept-Encoding|{api_key}", "Denied"),
    ] {
        plugin.configure(&[("inject", directive)]).unwrap();
        let report = fetch(&mut plugin, &server.url("/allowed"));
        assert!(
            report.starts_with(&format!("error Error::{kind}")),
            "{directive}: {report}"
        );
        assert!(!report.contains(KEY));
    }
    assert!(server.seen().is_empty());
}

#[test]
fn a_declined_or_unfilled_handle_cannot_be_used() {
    let server = mirror();
    let host = Host::new(local_policy()).unwrap();
    let manifest = hostile_manifest(server.port);
    let package = verified(&manifest, &component(HOSTILE));
    let mut declined = Grant::everything(&manifest);
    declined.credentials.clear();
    let mut half = MemoryCredentials::new();
    half.set("tester.hostile", "main", "api_key", KEY);
    // Another plugin's values are another plugin's.
    half.set("tester.other", "main", "api_secret", SECRET);
    let mut short = MemoryCredentials::new();
    short.set("tester.hostile", "main", "api_key", "abc");
    short.set("tester.hostile", "main", "api_secret", SECRET);

    let everything = Grant::everything(&manifest);
    // Declined, half filled, and filled with something too short to be a key.
    let cases: [(&Grant, Arc<dyn CredentialStore>, &str); 3] = [
        (&declined, vault(), "{api_key}"),
        (&everything, Arc::new(half), "{api_secret}"),
        (&everything, Arc::new(short), "{api_key}"),
    ];
    for (grant, store, template) in cases {
        let mut plugin = host.load(&package, grant, store).unwrap();
        assert_eq!(told(&mut plugin, "credentials"), "");
        plugin
            .configure(&[("inject", &format!("main|header:X-Key|{template}"))])
            .unwrap();
        let report = fetch(&mut plugin, &server.url("/allowed"));
        assert!(
            report.starts_with("error Error::Credential"),
            "{template}: {report}"
        );
    }
    assert!(server.seen().is_empty());
    let mut plugin = host.load(&package, &everything, vault()).unwrap();
    assert_eq!(told(&mut plugin, "credentials"), "main");
}

#[test]
fn a_transport_error_does_not_carry_the_secret_back() {
    let server = Server::start(|_| Reply::HangUp);
    let mut plugin = keyed(&server);
    plugin
        .configure(&[("inject", "main|query:token|{api_secret}")])
        .unwrap();
    let report = fetch(&mut plugin, &server.url("/allowed"));
    assert!(report.starts_with("error Error::Transport"), "{report}");
    assert!(!report.contains(SECRET), "{report}");
    assert!(!report.contains("token="), "{report}");
    assert!(plugin
        .take_logs()
        .iter()
        .all(|l| !l.message.contains(SECRET)));
}
