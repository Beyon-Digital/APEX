//! What the operator of the host allows, whatever a plugin asks for or a user grants.

use apex_plugin_api::Limits;

#[derive(Debug, Clone)]
pub struct HostPolicy {
    /// The most any plugin gets of each limit.
    pub ceiling: Limits,
    /// Whether plugins with loopback permissions may load. Off: a plugin could otherwise talk to
    /// whatever else listens on this machine.
    pub allow_loopback: bool,
    /// Count fuel. Turning it off leaves only the wall time limit on CPU; it exists to measure
    /// what counting costs.
    pub fuel_metering: bool,
    /// Faults in a row after which a plugin is disabled.
    pub max_faults: u32,
    /// The most a plugin may hand the host in one value, strings and lists included.
    pub transfer_bytes: usize,
}

impl Default for HostPolicy {
    fn default() -> Self {
        Self {
            ceiling: Limits::CEILING,
            allow_loopback: false,
            fuel_metering: true,
            max_faults: 3,
            transfer_bytes: 8 << 20,
        }
    }
}
