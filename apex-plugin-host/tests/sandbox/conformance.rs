use super::frames::*;
use super::support::*;
use super::*;
use apex_plugin_api::Badge;
use apex_plugin_host::conformance::{run, HistoryQuery, Scenario};

fn scenario(server: &Server) -> Scenario {
    Scenario {
        settings: vec![("base_url".into(), server.url(""))],
        symbols: vec!["INFY".into(), "TCS".into()],
        unknown_symbol: "NOT-LISTED".into(),
        frames: vec![
            frame(&[full(INFY, 150_120, 5000, 149_000, 1_796_000_000)]),
            frame(&[ltp(2_953_217, 410_000), quote(INFY, 150_125, 5001, 149_000)]),
            vec![0],
        ],
        history: Some(HistoryQuery {
            symbol: "INFY".into(),
            timeframe: "1m".into(),
            from_ms: 60_000,
            to_ms: 600_000,
        }),
    }
}

#[test]
fn the_example_plugin_conforms() {
    let server = exchange();
    let host = Host::new(local_policy()).unwrap();
    let mut plugin = load(
        &host,
        &example_manifest(server.port),
        &component(EXAMPLE),
        no_credentials(),
    )
    .unwrap();
    let report = run(&mut plugin, &scenario(&server));
    for check in &report.checks {
        assert_eq!(check.failure, None, "{}", check.name);
    }
    assert_eq!(report.checks.len(), 11);
    assert_eq!(report.badge, Badge::Conformant);
}

#[test]
fn a_plugin_that_breaks_the_contract_stays_experimental() {
    let server = exchange();
    let host = Host::new(local_policy()).unwrap();
    let mut manifest = hostile_manifest(server.port);
    manifest.limits.fuel_per_call = 20_000_000;
    let mut plugin = load(&host, &manifest, &component(HOSTILE), no_credentials()).unwrap();
    let scenario = Scenario {
        settings: Vec::new(),
        symbols: vec!["A".into()],
        unknown_symbol: "NOT-LISTED".into(),
        frames: vec![b"spin".to_vec()],
        history: Some(HistoryQuery {
            symbol: "OUT-OF-ORDER".into(),
            timeframe: "1m".into(),
            from_ms: 0,
            to_ms: 10,
        }),
    };
    let report = run(&mut plugin, &scenario);
    assert_eq!(report.badge, Badge::Experimental);
    let failed = report.failed();
    for expected in [
        "an unknown symbol is refused",
        "stream frames decode",
        "history is ordered and in range",
        "no fault and no refused request",
    ] {
        assert!(failed.contains(&expected), "{expected}: {failed:?}");
    }
}

#[test]
fn a_scenario_without_inputs_for_a_declared_capability_cannot_pass() {
    let server = exchange();
    let host = Host::new(local_policy()).unwrap();
    let mut plugin = load(
        &host,
        &example_manifest(server.port),
        &component(EXAMPLE),
        no_credentials(),
    )
    .unwrap();
    let mut incomplete = scenario(&server);
    incomplete.frames.clear();
    incomplete.history = None;
    let report = run(&mut plugin, &incomplete);
    assert_eq!(report.badge, Badge::Experimental);
    assert_eq!(
        report.failed(),
        ["stream frames decode", "history is ordered and in range"]
    );
}
