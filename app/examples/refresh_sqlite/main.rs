//! The server and this standalone executor share the same SQLite implementation.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    typeql_lsp::server::refresh_sqlite::run_stdio()
}
