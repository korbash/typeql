//! Shared transport, input snapshots and cooperative process ownership. This
//! crate has no dependency on the semantic engine, Lua runtime or HTTP server.
pub mod contract;
pub mod inputs;
pub mod owner_lock;
pub mod protocol;

pub mod engine;
