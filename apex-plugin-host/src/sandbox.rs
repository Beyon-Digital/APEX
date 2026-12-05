//! What lives inside one instance's store: its memory limit and the host side of its imports.

use crate::bindings::apex::plugin::{clock, credentials, http, log};
use crate::net::Gate;
use crate::plugin::{LogLevel, LogLine};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};
use wasmtime::ResourceLimiter;

const MAX_LOG_LINES: usize = 256;
const MAX_LOG_BYTES: usize = 1024;
const MAX_TABLE_ELEMENTS: usize = 100_000;

/// What outlives an instance.
pub(crate) struct Outside {
    pub gate: Gate,
    pub logs: VecDeque<LogLine>,
}

pub(crate) type Shared = Arc<Mutex<Outside>>;

/// A poisoned lock holds nothing half done: every update is a single push or a counter.
pub(crate) fn lock(shared: &Shared) -> MutexGuard<'_, Outside> {
    shared
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Bounds the memory of one instance, all its linear memories together.
pub(crate) struct Limiter {
    limit: usize,
    pub used: usize,
    /// Something was refused since the call began.
    pub refused: bool,
}

impl Limiter {
    pub(crate) fn new(limit: u64) -> Self {
        Self {
            limit: usize::try_from(limit).unwrap_or(usize::MAX),
            used: 0,
            refused: false,
        }
    }
}

impl ResourceLimiter for Limiter {
    fn memory_growing(
        &mut self,
        current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let total = self.used.saturating_add(desired.saturating_sub(current));
        if total > self.limit {
            self.refused = true;
            return Ok(false);
        }
        self.used = total;
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        let allowed = desired <= MAX_TABLE_ELEMENTS;
        self.refused |= !allowed;
        Ok(allowed)
    }

    fn instances(&self) -> usize {
        16
    }

    fn tables(&self) -> usize {
        16
    }

    fn memories(&self) -> usize {
        4
    }
}

pub(crate) struct Sandbox {
    pub limiter: Limiter,
    pub shared: Shared,
}

impl http::Host for Sandbox {
    fn send(&mut self, request: http::Request) -> Result<http::Response, http::Error> {
        lock(&self.shared).gate.send(request)
    }
}

impl credentials::Host for Sandbox {
    fn available(&mut self) -> Vec<String> {
        lock(&self.shared).gate.available()
    }
}

impl log::Host for Sandbox {
    fn write(&mut self, level: log::Level, message: String) {
        let level = match level {
            log::Level::Debug => LogLevel::Debug,
            log::Level::Info => LogLevel::Info,
            log::Level::Warn => LogLevel::Warn,
            log::Level::Error => LogLevel::Error,
        };
        let mut end = message.len().min(MAX_LOG_BYTES);
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        // A plugin's words must not drive a terminal or fake another line.
        let message = message[..end]
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        let logs = &mut lock(&self.shared).logs;
        if logs.len() == MAX_LOG_LINES {
            logs.pop_front();
        }
        logs.push_back(LogLine { level, message });
    }
}

impl clock::Host for Sandbox {
    fn now_ms(&mut self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or_default()
    }
}
