//! Test-only entry point. The refresh runner and CLI under test always
//! come from the release package selected by typeql-dev.
#[path = "../../tools/typeql-dev/src/snowflake_refresh/suite.rs"]
mod suite;

fn main() -> std::process::ExitCode {
    let backend = suite::Backend {
        query: typeql_lsp::connectors::snowflake::query,
        hash_sql: typeql_lsp::connectors::snowflake::registry::fixture_hash_sql,
        carrier: typeql_protocol::refresh::SchemaProfile::snowflake_type,
    };
    if suite::run(backend, &uuid::Uuid::new_v4().simple().to_string()).is_err() {
        std::process::ExitCode::FAILURE
    } else {
        std::process::ExitCode::SUCCESS
    }
}
