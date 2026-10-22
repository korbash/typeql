#[path = "../build_fingerprint.rs"]
mod fingerprint;
#[test]
fn comments_and_formatting_do_not_invalidate_but_persisted_types_do() {
    let hash = |source: &str| fingerprint::fingerprint([("explorer/graph.rs", source)]);
    assert_eq!(
        hash("struct Data { value: u64 }"),
        hash(
            "//! module docs\n// hello\n/// documentation\nstruct Data { /* note */ value : u64 }"
        )
    );
    assert_ne!(
        hash("struct Data { value: u64 }"),
        hash("struct Data { value: String }")
    );
    assert_ne!(
        fingerprint::fingerprint([("model.rs", "struct Data;")]),
        fingerprint::fingerprint([("views.rs", "struct Data;")])
    );
}
