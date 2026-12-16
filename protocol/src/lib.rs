//! Shared transport, input snapshots and wire contracts. This
//! crate has no dependency on the semantic engine, Lua runtime or HTTP server.
pub mod contract;
pub mod inputs;
pub mod lua;
pub mod protocol;
pub mod read_manifest;
pub mod refresh;

pub mod engine;
