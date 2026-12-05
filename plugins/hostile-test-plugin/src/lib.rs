//! A plugin that misbehaves on request, so that the host's defences can be tested from the inside.
//! Never ship it.
//!
//! `decode` takes a command as text. `poll` and `snapshot` are well behaved: one last price per
//! subscription, with the number of calls this instance has served as the sequence.

#[cfg(target_arch = "wasm32")]
mod guest;
