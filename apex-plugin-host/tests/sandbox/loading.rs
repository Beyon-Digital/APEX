use super::support::*;
use super::*;
use apex_plugin_api::{Grant, MarketDataCapabilities, PluginKind, Tier, Version};
use apex_plugin_host::{HostPolicy, LoadError, MdEvent};
use wasm_encoder::{Component, ComponentImportSection, ComponentTypeRef, ComponentTypeSection};

fn refusal(manifest: &Manifest, code: &[u8]) -> LoadError {
    let host = Host::new(local_policy()).unwrap();
    match load(&host, manifest, code, no_credentials()) {
        Ok(_) => panic!("it loaded"),
        Err(error) => error,
    }
}

#[test]
fn a_verified_package_loads_and_answers() {
    let mut plugin = hostile(1);
    let events: Vec<MdEvent> = plugin.poll().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].instrument(), INSTRUMENT);
    assert_eq!(events[0].price().unwrap().to_string(), "100");
    assert!(
        events[0].recv_ts_ns() > 0,
        "the host stamps the receive time"
    );
    assert_eq!(plugin.manifest().id, "tester.hostile");
    assert_eq!(plugin.stats().faults, 0);
}

#[test]
fn another_api_version_is_refused() {
    let code = component(HOSTILE);
    for version in ["0.2.0", "0.1.1", "1.0.0", "0.1.0-rc.1"] {
        let mut manifest = hostile_manifest(1);
        manifest.api = Version::parse(version).unwrap();
        assert!(
            matches!(refusal(&manifest, &code), LoadError::Api { .. }),
            "{version}"
        );
    }
}

#[test]
fn only_the_sandboxed_tier_loads() {
    for tier in [Tier::Process, Tier::Native] {
        let mut manifest = hostile_manifest(1);
        manifest.tier = tier;
        assert!(matches!(
            refusal(&manifest, &component(HOSTILE)),
            LoadError::Tier(found) if found == tier
        ));
    }
}

#[test]
fn nothing_but_market_data_loads_so_nothing_can_place_orders() {
    for kind in [
        PluginKind::Execution,
        PluginKind::Strategy,
        PluginKind::StorageSink,
    ] {
        let mut both = hostile_manifest(1);
        both.kinds = vec![PluginKind::MarketData, kind];
        let mut alone = hostile_manifest(1);
        alone.kinds = vec![kind];
        alone.market_data = None::<MarketDataCapabilities>;
        for manifest in [both, alone] {
            assert!(matches!(
                refusal(&manifest, &component(HOSTILE)),
                LoadError::UnsupportedKind(found) if found == kind
            ));
        }
    }
}

#[test]
fn what_was_not_granted_is_refused() {
    let host = Host::new(local_policy()).unwrap();
    let old = hostile_manifest(1);
    let grant = Grant::everything(&old);
    let mut update = old.clone();
    update.permissions.network[0].paths.push("/orders".into());
    let package = verified(&update, &component(HOSTILE));
    match host.load(&package, &grant, no_credentials()) {
        Err(LoadError::NotGranted(missing)) => {
            assert_eq!(missing, ["GET http://127.0.0.1:1/orders"]);
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    assert!(matches!(
        host.load(&package, &Grant::default(), no_credentials()),
        Err(LoadError::NotGranted(_))
    ));
}

#[test]
fn loopback_needs_the_operator() {
    let host = Host::new(HostPolicy::default()).unwrap();
    assert!(matches!(
        load(
            &host,
            &hostile_manifest(1),
            &component(HOSTILE),
            no_credentials()
        ),
        Err(LoadError::LoopbackNotAllowed)
    ));
}

#[test]
fn a_component_that_wants_more_than_the_contract_does_not_start() {
    let mut types = ComponentTypeSection::new();
    types
        .function()
        .params(std::iter::empty::<(&str, wasm_encoder::ComponentValType)>())
        .result(None);
    let mut imports = ComponentImportSection::new();
    imports.import("read-the-vault", ComponentTypeRef::Func(0));
    let mut component = Component::new();
    component.section(&types).section(&imports);
    match refusal(&hostile_manifest(1), &component.finish()) {
        LoadError::Link(message) => assert!(message.contains("read-the-vault"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_component_without_the_exports_or_that_is_junk_does_not_start() {
    let empty = Component::new().finish();
    assert!(matches!(
        refusal(&hostile_manifest(1), &empty),
        LoadError::Link(_)
    ));
    let mut junk = empty;
    junk.extend([0xff; 64]);
    assert!(matches!(
        refusal(&hostile_manifest(1), &junk),
        LoadError::Compile(_)
    ));
}
