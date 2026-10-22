//! Keep pure records and algorithms independent of adapters and UI state.
use std::{fs, path::Path};
#[test]
fn lower_layers_do_not_import_request_routers_or_ui() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for (file, forbidden) in [
        (
            "model.rs",
            &["context", "catalog", "arena", "storage", "explorer", "sql"][..],
        ),
        (
            "formula.rs",
            &["context", "catalog", "arena", "storage", "explorer", "sql"][..],
        ),
        (
            "sets.rs",
            &[
                "context",
                "catalog",
                "dimensions",
                "semantics",
                "explorer",
                "sql",
            ][..],
        ),
        (
            "set_ops.rs",
            &[
                "context",
                "catalog",
                "dimensions",
                "semantics",
                "explorer",
                "sql",
            ][..],
        ),
        ("inspection.rs", &["explorer"][..]),
    ] {
        let source = fs::read_to_string(root.join(file)).unwrap();
        let production = source.split("#[cfg(test)]").next().unwrap();
        for dependency in forbidden {
            assert!(
                !production.contains(&format!("crate::{dependency}")),
                "{file} must not depend on {dependency}; keep routing and state above this layer"
            );
        }
    }
}
