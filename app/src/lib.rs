mod adapter_process;
pub mod cli;
pub mod connectors;
mod data_test_runner;
mod deadline;
pub use typeql_protocol::inputs;
pub mod lsp;
pub mod platform;
pub use typeql_protocol::protocol;
mod native_lsp;
mod refresh;
mod refresh_runner;
pub mod requests;
pub mod server;
mod saved;
pub mod syntax;
pub mod tool_bridge;
pub mod web;
pub mod worker;
pub mod workspace;

pub mod engine_host;
pub mod model_builder;
pub mod workspace_owner;

mod engine_transport;
pub mod lua_worker;

mod local_transport;

pub mod journal;
#[path = "server/release.rs"]
pub mod release;

// The shared SQL fixture adapter also builds in examples and integration tests.
#[cfg(test)]
extern crate self as typeql_lsp;
#[cfg(test)]
#[allow(dead_code)]
#[path = "../examples/support/sql.rs"]
mod sql_execution;

#[cfg(test)]
mod syntax_propagation_tests;
