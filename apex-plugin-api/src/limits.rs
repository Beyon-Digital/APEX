//! What a plugin may consume. A manifest asks; the host grants the smaller of that and its own
//! ceiling.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Limits {
    /// Total of all the plugin's linear memories.
    pub memory_bytes: u64,
    /// CPU budget of one call, in wasmtime fuel.
    pub fuel_per_call: u64,
    /// Wall time of one call, requests included.
    pub call_timeout_ms: u64,
    pub http_requests_per_call: u32,
    pub http_requests_per_minute: u32,
    /// Size of one response body.
    pub response_bytes: u64,
    /// Events or bars returned by one call.
    pub events_per_call: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_bytes: 32 << 20,
            fuel_per_call: 200_000_000,
            call_timeout_ms: 5_000,
            http_requests_per_call: 8,
            http_requests_per_minute: 120,
            response_bytes: 4 << 20,
            events_per_call: 10_000,
        }
    }
}

impl Limits {
    /// The most a host grants unless its operator says otherwise.
    pub const CEILING: Self = Self {
        memory_bytes: 256 << 20,
        fuel_per_call: 10_000_000_000,
        call_timeout_ms: 30_000,
        http_requests_per_call: 64,
        http_requests_per_minute: 600,
        response_bytes: 16 << 20,
        events_per_call: 100_000,
    };

    /// Each limit, no larger than `ceiling`'s.
    pub fn capped(&self, ceiling: &Self) -> Self {
        Self {
            memory_bytes: self.memory_bytes.min(ceiling.memory_bytes),
            fuel_per_call: self.fuel_per_call.min(ceiling.fuel_per_call),
            call_timeout_ms: self.call_timeout_ms.min(ceiling.call_timeout_ms),
            http_requests_per_call: self
                .http_requests_per_call
                .min(ceiling.http_requests_per_call),
            http_requests_per_minute: self
                .http_requests_per_minute
                .min(ceiling.http_requests_per_minute),
            response_bytes: self.response_bytes.min(ceiling.response_bytes),
            events_per_call: self.events_per_call.min(ceiling.events_per_call),
        }
    }

    /// The name of the first limit that would stop a plugin from running at all.
    pub fn zero_field(&self) -> Option<&'static str> {
        [
            ("memory_bytes", self.memory_bytes),
            ("fuel_per_call", self.fuel_per_call),
            ("call_timeout_ms", self.call_timeout_ms),
            ("response_bytes", self.response_bytes),
            ("events_per_call", u64::from(self.events_per_call)),
        ]
        .into_iter()
        .find_map(|(name, value)| (value == 0).then_some(name))
    }
}
