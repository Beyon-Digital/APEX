use super::support::*;
use super::*;
use apex_plugin_host::{Failure, HostPolicy, LoadError};
use std::time::{Duration, Instant};

fn with_limits(change: impl FnOnce(&mut apex_plugin_api::Limits)) -> Manifest {
    let mut manifest = hostile_manifest(1);
    change(&mut manifest.limits);
    manifest
}

#[test]
fn an_endless_loop_runs_out_of_fuel() {
    let manifest = with_limits(|l| {
        l.fuel_per_call = 20_000_000;
        l.call_timeout_ms = 30_000;
    });
    let mut plugin = hostile_with(&manifest, no_credentials());
    assert_eq!(fault(&mut plugin, "spin"), Fault::OutOfFuel);
    assert_eq!(plugin.poll().unwrap().len(), 1, "the next call works");
}

#[test]
fn an_endless_loop_is_stopped_by_the_clock_even_without_fuel_counting() {
    let host = Host::new(HostPolicy {
        fuel_metering: false,
        ..local_policy()
    })
    .unwrap();
    let manifest = with_limits(|l| l.call_timeout_ms = 200);
    let mut plugin = load(&host, &manifest, &component(HOSTILE), no_credentials()).unwrap();
    for command in ["spin", "spin-on-host"] {
        let started = Instant::now();
        assert_eq!(fault(&mut plugin, command), Fault::Timeout, "{command}");
        let took = started.elapsed();
        assert!(took >= Duration::from_millis(150), "{took:?}");
        assert!(took < Duration::from_secs(5), "{took:?}");
    }
}

#[test]
fn loops_in_configure_and_subscribe_are_stopped_and_not_remembered() {
    let manifest = with_limits(|l| l.fuel_per_call = 20_000_000);
    let mut plugin = hostile_with(&manifest, no_credentials());
    assert!(matches!(
        plugin.configure(&[("spin-in-configure", "")]),
        Err(PluginError::Fault(Fault::OutOfFuel))
    ));
    assert!(matches!(
        plugin.subscribe(&[(InstrumentId(8), "SPIN")]),
        Err(PluginError::Fault(Fault::OutOfFuel))
    ));
    // Neither is replayed into the new instance.
    let events = plugin.poll().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].instrument(), INSTRUMENT);
}

#[test]
fn memory_is_bounded() {
    let manifest = with_limits(|l| l.memory_bytes = 16 << 20);
    let mut plugin = hostile_with(&manifest, no_credentials());
    assert!(plugin.stats().memory_bytes <= 16 << 20);
    assert_eq!(fault(&mut plugin, "allocate"), Fault::Memory);
    assert_eq!(plugin.poll().unwrap().len(), 1);
}

#[test]
fn a_plugin_that_starts_larger_than_its_limit_does_not_start() {
    let host = Host::new(local_policy()).unwrap();
    let small = with_limits(|l| l.memory_bytes = 64 << 10);
    assert!(matches!(
        load(&host, &small, &component(HOSTILE), no_credentials()),
        Err(LoadError::Start(Fault::Memory))
    ));
    // The host's ceiling holds whatever the manifest asks.
    let mut policy = local_policy();
    policy.ceiling.memory_bytes = 64 << 10;
    let host = Host::new(policy).unwrap();
    assert!(matches!(
        load(
            &host,
            &hostile_manifest(1),
            &component(HOSTILE),
            no_credentials()
        ),
        Err(LoadError::Start(Fault::Memory))
    ));
}

#[test]
fn the_hosts_ceiling_shows_in_the_limits_a_plugin_gets() {
    let mut policy: HostPolicy = local_policy();
    policy.ceiling.call_timeout_ms = 100;
    let host = Host::new(policy).unwrap();
    let plugin = load(
        &host,
        &hostile_manifest(1),
        &component(HOSTILE),
        no_credentials(),
    )
    .unwrap();
    assert_eq!(plugin.limits().call_timeout_ms, 100);
    assert_eq!(plugin.limits().events_per_call, 1000);
}

#[test]
fn traps_cost_the_instance_not_the_host() {
    let mut plugin = hostile(1);
    plugin.configure(&[("anything", "kept")]).unwrap();
    assert_eq!(plugin.poll().unwrap()[0].seq(), 1);
    assert_eq!(plugin.poll().unwrap()[0].seq(), 2);
    assert!(matches!(fault(&mut plugin, "panic"), Fault::Trap(_)));
    // A new instance, with the settings and the subscription again.
    assert_eq!(plugin.poll().unwrap()[0].seq(), 1);
    assert!(matches!(fault(&mut plugin, "recurse"), Fault::Trap(_)));
    assert_eq!(plugin.poll().unwrap()[0].seq(), 1);
    assert_eq!(plugin.stats().instances, 3);
    assert_eq!(plugin.stats().faults, 2);
}

#[test]
fn repeated_faults_disable_the_plugin_until_the_user_says_otherwise() {
    let mut plugin = hostile(1);
    fault(&mut plugin, "panic");
    fault(&mut plugin, "panic");
    plugin.poll().unwrap();
    // A good call in between starts the count again.
    fault(&mut plugin, "panic");
    fault(&mut plugin, "panic");
    assert!(!plugin.is_disabled());
    fault(&mut plugin, "panic");
    assert!(plugin.is_disabled());
    assert_eq!(plugin.poll(), Err(PluginError::Disabled));
    plugin.reset();
    assert_eq!(plugin.poll().unwrap().len(), 1);
}

#[test]
fn one_plugins_fault_leaves_another_running() {
    let host = Host::new(local_policy()).unwrap();
    let code = component(HOSTILE);
    let manifest = with_limits(|l| l.fuel_per_call = 20_000_000);
    let mut bad = load(&host, &manifest, &code, no_credentials()).unwrap();
    let mut good = load(&host, &manifest, &code, no_credentials()).unwrap();
    good.subscribe(&[(INSTRUMENT, "X")]).unwrap();
    assert_eq!(good.poll().unwrap()[0].seq(), 1);
    for command in ["spin", "allocate", "panic"] {
        fault(&mut bad, command);
    }
    assert_eq!(good.poll().unwrap()[0].seq(), 2);
}

#[test]
fn a_plugins_own_refusal_is_not_a_fault() {
    let mut plugin = hostile(1);
    for _ in 0..5 {
        assert!(matches!(
            plugin.configure(&[("refuse", "")]),
            Err(PluginError::Plugin(Failure::Config(_)))
        ));
    }
    assert!(!plugin.is_disabled());
    assert_eq!(plugin.stats().faults, 0);
    assert_eq!(plugin.stats().instances, 1);
}

#[test]
fn logs_are_bounded_and_made_safe_to_print() {
    let mut plugin = hostile(1);
    plugin.decode(b"log-spam").unwrap();
    let logs = plugin.take_logs();
    assert!(!logs.is_empty() && logs.len() <= 256, "{}", logs.len());
    assert!(logs
        .iter()
        .all(|l| l.message.len() <= 1100 && !l.message.chars().any(char::is_control)));
    assert!(plugin.take_logs().is_empty());
}

#[test]
fn a_huge_value_is_not_copied_into_the_host() {
    let mut plugin = hostile(1);
    assert!(matches!(fault(&mut plugin, "log-huge"), Fault::Trap(_)));
    assert!(plugin.take_logs().is_empty());
}

#[test]
fn output_that_breaks_the_contract_is_thrown_away() {
    let mut plugin = hostile(1);
    for command in ["forge", "bad-scale", "negative-quantity", "flood"] {
        plugin.reset();
        assert!(
            matches!(
                plugin.decode(command.as_bytes()),
                Err(PluginError::Contract(_))
            ),
            "{command}"
        );
    }
    for symbol in ["HIGH-BELOW-LOW", "OUT-OF-ORDER", "FLOOD"] {
        plugin.reset();
        assert!(
            matches!(
                plugin.history(symbol, "1m", 0, 10),
                Err(PluginError::Contract(_))
            ),
            "{symbol}"
        );
    }
    plugin.reset();
    assert_eq!(plugin.history("FINE", "1m", 0, 10).unwrap().len(), 2);
}

#[test]
fn repeated_contract_breaks_disable_the_plugin() {
    let mut plugin = hostile(1);
    for _ in 0..3 {
        assert!(plugin.decode(b"forge").is_err());
    }
    assert!(plugin.is_disabled());
}

#[test]
fn the_host_refuses_what_it_should_not_pass_on() {
    let mut plugin = hostile(1);
    // The same instrument twice, and one that was never subscribed.
    assert!(matches!(
        plugin.subscribe(&[(INSTRUMENT, "Y")]),
        Err(PluginError::Request(_))
    ));
    assert!(matches!(
        plugin.snapshot(&[InstrumentId(99)]),
        Err(PluginError::Request(_))
    ));
    plugin.unsubscribe(&[INSTRUMENT]).unwrap();
    assert!(plugin.poll().unwrap().is_empty());
}
