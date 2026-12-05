use super::frames::*;
use super::support::*;
use super::*;
use apex_plugin_api::{Grant, Limits};
use apex_plugin_example_md::session::Session;
use apex_plugin_host::{EventKind, Failure, HostPolicy, MemoryCredentials};

fn demo(server: &Server, credentials: Arc<dyn CredentialStore>) -> Plugin {
    let host = Host::new(local_policy()).unwrap();
    let mut plugin = load(
        &host,
        &example_manifest(server.port),
        &component(EXAMPLE),
        credentials,
    )
    .unwrap();
    plugin.configure(&[("base_url", &server.url(""))]).unwrap();
    plugin
}

fn keys(secret: &str) -> Arc<MemoryCredentials> {
    let mut vault = MemoryCredentials::new();
    vault.set("apex-examples.demo-md", "demo", "api_key", API_KEY);
    vault.set("apex-examples.demo-md", "demo", "api_secret", secret);
    Arc::new(vault)
}

#[test]
fn the_shipped_manifest_loads_on_a_host_with_default_policy() {
    let manifest = shipped_manifest();
    let host = Host::new(HostPolicy::default()).unwrap();
    let plugin = host
        .load(
            &verified(&manifest, &component(EXAMPLE)),
            &Grant::everything(&manifest),
            no_credentials(),
        )
        .unwrap();
    assert!(plugin.limits().memory_bytes <= Limits::default().memory_bytes);
}

#[test]
fn quotes_snapshots_polls_and_history() {
    let server = exchange();
    let mut plugin = demo(&server, no_credentials());
    plugin.subscribe(&[(InstrumentId(1), "INFY")]).unwrap();

    let events = plugin.snapshot(&[InstrumentId(1)]).unwrap();
    assert_eq!(
        events.iter().map(|e| e.kind()).collect::<Vec<_>>(),
        [
            EventKind::BestBid,
            EventKind::BestAsk,
            EventKind::LastPrice,
            EventKind::DayVolume
        ]
    );
    assert_eq!(events[0].price().unwrap().to_string(), "1501.2");
    assert_eq!(events[1].price().unwrap().to_string(), "1501.25");
    assert_eq!(events[3].qty().unwrap().to_string(), "12345");
    assert_eq!(events[0].exchange_ts_ns(), Some(1_796_000_000_000_000_000));
    assert!(events[3].is_end_of_batch() && !events[0].is_end_of_batch());

    assert!(plugin.poll().unwrap().is_empty(), "nothing has changed");

    let bars = plugin.history("INFY", "1m", 60_000, 180_000).unwrap();
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].time_ms, 60_000);
    assert_eq!(bars[0].low.to_string(), "1495.5");
    assert_eq!(bars[1].volume, None);

    assert!(matches!(
        plugin.subscribe(&[(InstrumentId(2), "NOPE")]),
        Err(PluginError::Plugin(Failure::UnknownSymbol(_)))
    ));
    assert!(matches!(
        plugin.history("INFY", "7m", 0, 1),
        Err(PluginError::Plugin(Failure::Unsupported(_)))
    ));
    assert_eq!(plugin.stats().faults, 0);
    assert!(plugin
        .take_logs()
        .iter()
        .any(|l| l.message.contains("subscribed")));
}

#[test]
fn private_requests_are_keyed_and_signed_by_the_host() {
    let server = exchange();
    let mut plugin = demo(&server, keys(API_SECRET));
    plugin.subscribe(&[(InstrumentId(1), "INFY")]).unwrap();
    assert_eq!(plugin.snapshot(&[InstrumentId(1)]).unwrap().len(), 4);
    let seen = server.seen();
    assert_eq!(seen[0].path(), "/v1/instruments");
    assert_eq!(seen[0].header("x-api-key"), None, "the list is public");
    assert_eq!(seen[1].header("x-api-key"), Some(API_KEY));
    assert!(seen[1].parameter("signature").is_some());

    let mut wrong = demo(&server, keys("not-the-secret-at-all"));
    wrong.subscribe(&[(InstrumentId(1), "INFY")]).unwrap();
    assert!(matches!(
        wrong.snapshot(&[InstrumentId(1)]),
        Err(PluginError::Plugin(Failure::Upstream(message))) if message.contains("refused")
    ));
}

#[test]
fn a_frame_decodes_the_same_inside_the_sandbox_as_outside() {
    let server = exchange();
    let mut plugin = demo(&server, no_credentials());
    plugin
        .subscribe(&[(InstrumentId(1), "INFY"), (InstrumentId(2), "TCS")])
        .unwrap();
    let frame = frame(&[
        full(INFY, 150_120, 5000, 149_000, 1_796_000_000),
        quote(2_953_217, 410_000, 7, 409_000),
        ltp(INFY, 150_125),
        ltp(1, 1),
    ]);
    let inside = plugin.decode(&frame).unwrap();

    struct Offline;
    impl apex_plugin_example_md::session::Exchange for Offline {
        fn get(
            &mut self,
            _: &str,
        ) -> Result<(u16, Vec<u8>), apex_plugin_example_md::protocol::Failure> {
            Ok((
                200,
                br#"{"instruments":[{"symbol":"INFY","token":408065},{"symbol":"TCS","token":2953217}]}"#
                    .to_vec(),
            ))
        }
    }
    let mut native = Session::default();
    native
        .subscribe(&mut Offline, &[(1, "INFY".into()), (2, "TCS".into())])
        .unwrap();
    let outside = native.decode(&frame).unwrap();

    assert_eq!(inside.len(), outside.len());
    assert_eq!(inside.len(), 17 + 3 + 1);
    for (a, b) in inside.iter().zip(&outside) {
        assert_eq!(a.instrument().0, b.instrument);
        assert_eq!(format!("{:?}", a.kind()), format!("{:?}", b.kind));
        assert_eq!(a.seq(), b.sequence);
        assert_eq!(a.exchange_ts_ns(), b.exchange_ts_ns);
        assert_eq!(a.is_end_of_batch(), !b.more_follows);
        let decimal = |d: apex_plugin_example_md::protocol::Decimal| {
            i128::from(d.mantissa) * 10i128.pow(12 - u32::from(d.scale))
        };
        assert_eq!(a.price().map(|p| p.raw()), b.price.map(decimal));
        assert_eq!(a.qty().map(|q| q.raw()), b.quantity.map(decimal));
    }
    assert!(matches!(
        plugin.decode(&frame[..frame.len() - 1]),
        Err(PluginError::Plugin(Failure::InvalidData(_)))
    ));
}
