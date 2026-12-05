//! The host, from outside: real components built from this repository, signed, verified and run,
//! against servers on this machine only.

#[path = "../../../plugins/example-market-data/tests/frames/mod.rs"]
mod frames;
#[path = "../support/mod.rs"]
mod support;

mod conformance;
mod credentials;
mod example;
mod limits;
mod loading;
mod network;

use apex_plugin_api::Manifest;
use apex_plugin_host::{CredentialStore, Failure, Fault, Host, InstrumentId, Plugin, PluginError};
use std::sync::Arc;
use support::*;

pub const INSTRUMENT: InstrumentId = InstrumentId(7);

/// A loaded hostile fixture with one subscription.
pub fn hostile_with(manifest: &Manifest, credentials: Arc<dyn CredentialStore>) -> Plugin {
    let host = Host::new(local_policy()).unwrap();
    let mut plugin = load(&host, manifest, &component(HOSTILE), credentials).unwrap();
    plugin.subscribe(&[(INSTRUMENT, "X")]).unwrap();
    plugin
}

pub fn hostile(port: u16) -> Plugin {
    hostile_with(&hostile_manifest(port), no_credentials())
}

/// Asks the fixture to do something and expects it to be stopped.
pub fn fault(plugin: &mut Plugin, command: &str) -> Fault {
    match plugin.decode(command.as_bytes()) {
        Err(PluginError::Fault(fault)) => fault,
        other => panic!("{command}: {other:?}"),
    }
}

/// Asks the fixture to do something and returns what it reports having seen.
pub fn told(plugin: &mut Plugin, command: &str) -> String {
    match plugin.decode(command.as_bytes()) {
        Err(PluginError::Plugin(Failure::Upstream(report))) => report,
        other => panic!("{command}: {other:?}"),
    }
}

pub fn fetch(plugin: &mut Plugin, url: &str) -> String {
    told(plugin, &format!("fetch {url}"))
}
