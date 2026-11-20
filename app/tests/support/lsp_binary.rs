// Gate uses the release SDK; focused local runs may select a matching debug binary.
pub(super) fn lsp_test_binary() -> std::path::PathBuf {
    std::env::var_os("TYPEQL_TEST_LSP_BINARY")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
                "target/release/typeql-lsp{}",
                std::env::consts::EXE_SUFFIX
            ))
        })
}
