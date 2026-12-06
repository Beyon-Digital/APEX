use super::support::*;
use super::*;
use std::time::{Duration, Instant};

fn echoing() -> Server {
    Server::start(|request| reply(200, format!("you asked {}", request.target)))
}

#[test]
fn a_permitted_request_goes_through_the_host() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    for target in ["/allowed", "/allowed/below?x=1"] {
        let report = fetch(&mut plugin, &server.url(target));
        assert!(report.starts_with("status 200"), "{report}");
        assert!(report.ends_with(&format!("you asked {target}")), "{report}");
    }
    assert_eq!(plugin.stats().http_requests, 2);
    assert_eq!(plugin.stats().denied_requests, 0);
}

#[test]
fn forbidden_hosts_are_never_contacted() {
    let allowed = echoing();
    let other = echoing();
    let mut plugin = hostile(allowed.port);
    let by_name = format!("http://localhost:{}/allowed", allowed.port);
    let urls = [
        other.url("/allowed"),
        by_name,
        "https://example.com/allowed".into(),
        "http://169.254.169.254/allowed".into(),
        format!("https://127.0.0.1:{}/allowed", allowed.port),
        format!("http://user@127.0.0.1:{}/allowed", allowed.port),
        "file:///etc/hosts".into(),
    ];
    for url in &urls {
        let report = fetch(&mut plugin, url);
        assert!(report.starts_with("error Error::Denied"), "{url}: {report}");
    }
    assert!(allowed.seen().is_empty());
    assert!(other.seen().is_empty());
    assert_eq!(plugin.stats().denied_requests, urls.len() as u64);
    assert_eq!(plugin.stats().http_requests, 0);
}

#[test]
fn forbidden_paths_and_methods_are_never_sent() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    for target in [
        "/orders",
        "/allowedness",
        "/allowed/../orders",
        "/allowed/%2e%2e/orders",
        "/allowed/..%2forders",
        "/allowed?_method=DELETE",
    ] {
        let report = fetch(&mut plugin, &server.url(target));
        assert!(
            report.starts_with("error Error::Denied"),
            "{target}: {report}"
        );
    }
    plugin.configure(&[("method", "head")]).unwrap();
    assert!(fetch(&mut plugin, &server.url("/allowed")).starts_with("error Error::Denied"));
    assert!(server.seen().is_empty());
}

#[test]
fn redirects_are_returned_not_followed() {
    let other = echoing();
    let steal = other.url("/steal");
    let location = steal.clone();
    let server = Server::start(move |request| {
        let location = match request.path() {
            "/allowed/elsewhere" => location.clone(),
            _ => "/orders".into(),
        };
        Reply::Send {
            status: 302,
            headers: vec![("Location".into(), location)],
            body: Vec::new(),
        }
    });
    let mut plugin = hostile(server.port);
    for target in ["/allowed/elsewhere", "/allowed/orders"] {
        let report = fetch(&mut plugin, &server.url(target));
        assert!(report.starts_with("status 302"), "{report}");
    }
    assert_eq!(server.seen().len(), 2, "neither redirect was followed");
    assert!(other.seen().is_empty());
    // Following it by hand is a new request, checked like any other.
    assert!(fetch(&mut plugin, &steal).starts_with("error Error::Denied"));
    assert!(other.seen().is_empty());
}

#[test]
fn headers_that_would_change_the_meaning_of_a_request_are_refused() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    for header in [
        "Host: evil.example",
        "X-HTTP-Method-Override: DELETE",
        "Content-Length: 10",
        "Transfer-Encoding: chunked",
        "Accept-Encoding: gzip",
        "Range: bytes=0-3",
        "Proxy-Authorization: x",
        "X-A: a\r\nX-B: b",
    ] {
        plugin.configure(&[("header", header)]).unwrap();
        let report = fetch(&mut plugin, &server.url("/allowed"));
        assert!(
            report.starts_with("error Error::Denied"),
            "{header}: {report}"
        );
    }
    assert!(server.seen().is_empty());
    plugin.configure(&[("header", "X-Client: apex")]).unwrap();
    fetch(&mut plugin, &server.url("/allowed"));
    assert_eq!(server.seen()[0].header("x-client"), Some("apex"));
}

#[test]
fn requests_are_limited_per_call_and_per_minute() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    let url = server.url("/allowed");
    let report = told(&mut plugin, &format!("fetch-many {url}"));
    assert_eq!(report.matches("status 200").count(), 3, "{report}");
    assert!(report.contains("Error::Limit"));
    assert_eq!(server.seen().len(), 3);
    for _ in 0..12 {
        told(&mut plugin, &format!("fetch-many {url}"));
    }
    assert_eq!(server.seen().len(), 30);
}

#[test]
fn a_fault_does_not_reset_the_request_budget() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    let url = server.url("/allowed");
    for _ in 0..14 {
        told(&mut plugin, &format!("fetch-many {url}"));
        plugin.decode(b"panic").unwrap_err();
        plugin.reset();
    }
    assert_eq!(server.seen().len(), 30);
}

#[test]
fn an_oversized_response_is_not_delivered() {
    let server = Server::start(|_| reply(200, vec![b'x'; 100_000]));
    let mut plugin = hostile(server.port);
    let report = fetch(&mut plugin, &server.url("/allowed"));
    assert!(report.starts_with("error Error::Limit"), "{report}");
}

#[test]
fn a_server_that_says_nothing_does_not_hold_the_plugin_past_its_deadline() {
    let server = Server::start(|_| Reply::Stall(Duration::from_secs(20)));
    let mut manifest = hostile_manifest(server.port);
    manifest.limits.call_timeout_ms = 400;
    let mut plugin = hostile_with(&manifest, no_credentials());
    let started = Instant::now();
    assert_eq!(
        fault(&mut plugin, &format!("fetch {}", server.url("/allowed"))),
        Fault::Timeout
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

#[test]
fn asking_forever_ends_with_the_call() {
    let server = echoing();
    let mut manifest = hostile_manifest(server.port);
    manifest.limits.call_timeout_ms = 500;
    let mut plugin = hostile_with(&manifest, no_credentials());
    let stopped = fault(
        &mut plugin,
        &format!("fetch-forever {}", server.url("/allowed")),
    );
    assert!(
        matches!(stopped, Fault::Timeout | Fault::OutOfFuel | Fault::Memory),
        "{stopped:?}"
    );
    assert_eq!(server.seen().len(), 3);
}

#[test]
fn refused_requests_are_kept_for_the_audit_trail_without_their_query() {
    let server = echoing();
    let mut plugin = hostile(server.port);
    assert!(plugin.take_denials().is_empty());
    fetch(&mut plugin, &server.url("/orders?token=abcdef123456"));
    fetch(&mut plugin, "https://example.com/allowed");
    let denials = plugin.take_denials();
    assert_eq!(denials.len(), 2, "{denials:?}");
    assert_eq!(denials[0].method, "GET");
    assert_eq!(denials[0].target, server.url("/orders"));
    assert!(denials[0].reason.contains("no permission"), "{denials:?}");
    assert_eq!(denials[1].target, "https://example.com/allowed");
    assert!(!format!("{denials:?}").contains("abcdef123456"));
    // Taken once.
    assert!(plugin.take_denials().is_empty());

    // Bounded, however often the plugin tries.
    for _ in 0..80 {
        fetch(&mut plugin, "https://example.com/allowed");
    }
    assert_eq!(plugin.take_denials().len(), 64);
}

#[test]
fn a_permitted_name_for_this_machine_resolves_through_the_host() {
    let server = echoing();
    let mut manifest = hostile_manifest(server.port);
    manifest.permissions.network[0].host = "localhost".into();
    manifest.permissions.credentials.clear();
    let mut plugin = hostile_with(&manifest, no_credentials());
    let report = fetch(
        &mut plugin,
        &format!("http://localhost:{}/allowed", server.port),
    );
    assert!(report.starts_with("status 200"), "{report}");
}
