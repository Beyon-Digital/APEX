//! Latency measurement for the market data path.

#![forbid(unsafe_code)]

mod replay;
mod stats;
mod synth;

pub use replay::{apply_cost, replay, timer_resolution_ns, ReplayConfig, ReplayError, Report};
pub use stats::{Summary, TARGET_P50_NS, TARGET_P99_NS};
pub use synth::{generate, Book, Stream, SynthConfig};
