//! Exact staged write counts and saved read roots for provider-only edits.
use super::*;
use std::collections::BTreeMap;

pub(super) fn counters(
    report: &Value,
    modules: u64,
    cells: u64,
    writes: u64,
    deleted: u64,
    tables: Value,
) {
    let attempt = &report["attempt"];
    for (field, expected) in [
        ("modules_executed", modules),
        ("new_cells", cells),
        ("writes", writes),
        ("deleted_cells", deleted),
        ("factory_calls", 0),
        ("constructor_calls", 0),
    ] {
        assert_eq!(attempt[field], expected, "{field}: {attempt}");
    }
    assert_eq!(attempt["write_tables"], tables, "{attempt}");
}

// Each occurrence is a distinct source root, including repeated uses of one cell.
pub(super) type Reads = BTreeMap<String, Vec<(usize, String)>>;

pub(super) fn reads(
    report: &Value,
    module: &str,
    source: &str,
    expected: &[(&str, usize)],
) -> Reads {
    let mut reads = Reads::new();
    let tokens = typeql_protocol::lua::Tokens::parse(source).unwrap();
    let path = format!("{}.lua", module.replace('.', "/"));
    for row in report["names"].as_array().unwrap() {
        let key = &row[0]["value"]["value"];
        if row[0]["kind"] != "project"
            || row[0]["value"]["kind"] != "member_read"
            || key["module"] != module
        {
            continue;
        }
        assert_eq!(row[2]["metadata"]["declared_by"], module);
        assert_eq!(key["path"], path);
        assert_eq!(key["member_path"], json!([]));
        assert_eq!(key["cell"], row[2]["cell"]);
        let field = key["field"].as_u64().unwrap() as usize;
        let (start, end) = tokens.spans[field];
        reads
            .entry(source[start..end].to_owned())
            .or_default()
            .push((field, key["cell"].as_str().unwrap().to_owned()));
    }
    for rows in reads.values_mut() {
        rows.sort();
        assert!(rows.windows(2).all(|pair| pair[0].0 != pair[1].0));
    }
    let counts = reads
        .iter()
        .map(|(name, rows)| (name.as_str(), rows.len()))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(
        counts,
        expected.iter().copied().collect::<BTreeMap<_, _>>(),
        "{module}: {reads:?}"
    );
    reads
}

// Consumer source is unchanged. Check every token, even where the field's
// new result has the same type as its previous one.
pub(super) fn changed_reads(before: &Reads, after: &Reads, changed: &[&str]) {
    assert!(before.keys().eq(after.keys()));
    for (field, old) in before {
        let new = &after[field];
        assert_eq!(old.len(), new.len());
        for ((token, cell), (next_token, next_cell)) in old.iter().zip(new) {
            assert_eq!(token, next_token, "{field}");
            assert_eq!(
                cell != next_cell,
                changed.contains(&field.as_str()),
                "{field} at {token}"
            );
        }
    }
}
