//! A change of record layout must not change semantic identities or the
//! interpretation of previously published refresh and data-test contracts.
use super::{under_any, within};

pub(super) fn forbidden(module: &str, dependency: &str) -> bool {
    if within(module, "canonical") {
        return under_any(dependency, &["storage", "contract_fingerprint"]);
    }
    if within(module, "contract_fingerprint") {
        return under_any(dependency, &["storage", "canonical"]);
    }
    if under_any(
        module,
        &[
            "storage::record",
            "storage::cells::codec",
            "storage::cells::name_key",
            "storage::cells::users",
        ],
    ) {
        return under_any(dependency, &["canonical", "contract_fingerprint"]);
    }
    // Consumers can still read the graph and resolve CellIds. They must
    // use the versioned contract encoder, even while the bytes coincide.
    if matches!(module, "refresh::plan::definition" | "data_tests")
        && within(dependency, "canonical")
    {
        return true;
    }
    within(dependency, "storage::canonical_key")
}

#[test]
fn separates_identities_contracts_and_records_through_aliases() {
    use super::violations;
    for (module, source) in [
        ("canonical", "fn key() { crate::storage::encode(value); }"),
        (
            "contract_fingerprint",
            "use super::canonical as bytes; fn digest() { bytes::key(value); }",
        ),
        ("storage::record", "use crate::canonical::key as encode;"),
        (
            "storage::cells::users",
            "use crate::contract_fingerprint as hash;",
        ),
        (
            "refresh::plan::definition",
            "fn digest() { crate::canonical::key(value); }",
        ),
        (
            "semantic_plan::domains",
            "use crate::storage as db; fn id() { db::canonical_key(value); }",
        ),
    ] {
        assert!(
            !violations(module, source).is_empty(),
            "{module} accepted {source}"
        );
    }
}
