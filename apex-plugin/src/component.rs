//! A plugin is shipped as a WebAssembly component. Rust builds a core module for
//! `wasm32-unknown-unknown` that carries its interface; this wraps it, with a library, so no other
//! target or tool is needed.

use wit_component::ComponentEncoder;

#[derive(Debug, thiserror::Error)]
pub enum ComponentError {
    #[error("not a WebAssembly module or component")]
    NotWasm,
    #[error("the module cannot be made into a component: {0}")]
    Encode(String),
}

const COMPONENT_PREFIX: &[u8] = b"\0asm\x0d\x00\x01\x00";
const MODULE_PREFIX: &[u8] = b"\0asm\x01\x00\x00\x00";

pub fn is_component(bytes: &[u8]) -> bool {
    bytes.starts_with(COMPONENT_PREFIX)
}

/// The component form of `wasm`, which may already be one.
pub fn componentize(wasm: &[u8]) -> Result<Vec<u8>, ComponentError> {
    if is_component(wasm) {
        return Ok(wasm.to_vec());
    }
    if !wasm.starts_with(MODULE_PREFIX) {
        return Err(ComponentError::NotWasm);
    }
    ComponentEncoder::default()
        .validate(true)
        .module(wasm)
        .and_then(|mut encoder| encoder.encode())
        .map_err(|e| ComponentError::Encode(format!("{e:#}")))
}
