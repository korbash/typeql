//! Exercise the real Lua declaration bridge, publication and saved-name wave.
use super::*;

fn managed_schema() -> String {
    SCHEMA.into()
}
fn table(options: &str, body: &str) -> String {
    format!(
        r#"
local d = tq.use('sales').Deal
local w = tq.namespace('warehouse')
local a = d:materialized_as{{database='fixture', table='STATE', {options}}}
{body}
w.State = a
"#
    )
}

const BINDINGS: &str = "a.ID=d.id.key[1]; a.AMOUNT=d.amount";
const INPUT: &str = "input={database='raw',table='SOURCE'}";

fn rejected_table(p: &mut Project, options: &str, body: &str, expected: &str) {
    rejected_table_with_diagnostics(p, options, body, &[expected]);
}

fn rejected_table_with_diagnostics(p: &mut Project, options: &str, body: &str, expected: &[&str]) {
    rejected_source(p, &table(options, body), expected);
}

fn rejected_source(p: &mut Project, source: &str, expected: &[&str]) {
    p.write("storage.lua", Some(source));
    let model = build(p);
    let diagnostics = model.checked_diagnostics(None).unwrap();
    assert_eq!(
        diagnostics.len(),
        expected.len(),
        "{source}: {diagnostics:?}"
    );
    for (diagnostic, expected) in diagnostics.iter().zip(expected) {
        let message = diagnostic.to_string();
        assert!(
            message.contains("storage.lua") && message.contains(*expected),
            "{source}: {message}"
        );
    }
    // An invalid table can carry a diagnostic, but exposes no usable slots.
    let schema = json!(model.schema().unwrap());
    assert!(
        schema
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("fields").is_none()),
        "{schema}"
    );
}

#[test]
fn invalid_options_never_publish_equations() {
    let mut p = project(&managed_schema(), &table("refresh={mode='full'}", BINDINGS));
    Reader::open(&mut p).sales(None, "STATE");
    for (options, expected) in [
        ("changes={}, refresh={}", "mutually exclusive"),
        ("changes={}", "changes.input"),
        ("changes={input={}}", "changes.input.database"),
        ("changes={input={database='raw'}}", "changes.input.table"),
        (
            "changes={input={database='fixture',table='STATE'}}",
            "separate",
        ),
        ("changes={input={junk=1}}", "changes.input option junk"),
        ("changes={junk=1}", "changes option junk"),
        (
            "on_schema_change='stop'",
            "materialized_as option on_schema_change",
        ),
        (
            "refresh={mode='full',on_schema_change='stop'}",
            "refresh option on_schema_change",
        ),
        (
            "changes={input={database='raw',table='T',on_schema_change='stop'}}",
            "changes.input option on_schema_change",
        ),
        ("refresh={junk=1}", "refresh option junk"),
        ("refresh={}", "refresh.mode"),
        ("refresh={mode='auto'}", "refresh.mode"),
        ("refresh={mode='full', every=60}", "refresh.every"),
        (
            "refresh={mode='full', every=tq.minutes(0)}",
            "refresh.every",
        ),
        ("refresh={mode='full', every=tq.hours(-1)}", "refresh.every"),
        (
            "refresh={mode='full', every=tq.hours(9223372036854775807)}",
            "every overflows seconds",
        ),
        ("refresh={mode='full'}, optional=true", "optional"),
        ("refresh={mode='full'}, key={'NO'}", "row key column NO"),
    ] {
        rejected_table(&mut p, options, BINDINGS, expected);
    }
    rejected_table(
        &mut p,
        &format!("changes={{{INPUT}}}"),
        BINDINGS,
        "changes requires a complete history",
    );
    // Both the duration constructor and the publication reject this value.
    rejected_table_with_diagnostics(
        &mut p,
        "refresh={mode='full', every=tq.hours(1.5)}",
        BINDINGS,
        &["duration count must be a finite integer", "refresh.every"],
    );
    for (options, expected) in [
        ("allow_delete=true", "changes option allow_delete"),
        ("on_schema_change='ignore'", "changes.on_schema_change"),
        ("on_schema_change='Stop'", "changes.on_schema_change"),
        ("on_schema_change=false", "changes.on_schema_change"),
        ("on_schema_change=1", "changes.on_schema_change"),
        ("on_schema_change={}", "changes.on_schema_change"),
        ("mutable={}", "changes option mutable"),
    ] {
        rejected_table(
            &mut p,
            &format!("changes={{{INPUT}, {options}}}"),
            BINDINGS,
            expected,
        );
    }
    for (body, expected) in [
        ("a.ID=d.id.key[1]; a.AMOUNT=tq.unused", "tq.unused"),
        (
            "local row=a:row{ID=tq.Integer}; a[row.ID]=d.id.key[1]",
            "full bindings",
        ),
        ("a:row{RAW=tq.Integer}; a.ID=d.id.key[1]", "RAW"),
        ("a.ID=d.id.key[1]; a.updated_at=d.id.key[1]", "updated_at"),
        (
            "a.ID=d.id.key[1]; a:with_inverse(function(r) return r:filter(r.ID:gt(0)) end)",
            "t:with_inverse",
        ),
    ] {
        rejected_table(&mut p, "refresh={mode='full'}", body, expected);
    }
    rejected_table(
        &mut p,
        "refresh={mode='full'},key={'AMOUNT'}",
        "a.AMOUNT=d.amount",
        "recoverable fact identity",
    );
    p.write(
        "storage.lua",
        Some(&table("refresh={mode='incremental'}", BINDINGS)),
    );
    Reader::open(&mut p).sales(None, "STATE");
}

#[test]
fn managed_tables_need_a_writable_column_and_only_unit_can_use_an_empty_key() {
    let mut p = project(&managed_schema(), &table("key={}", BINDINGS));
    Reader::open(&mut p);
    for mode in ["refresh={mode='incremental'}", "refresh={mode='full'}"] {
        rejected_table(
            &mut p,
            &format!("{mode}, key={{}}"),
            BINDINGS,
            "only a single-row refresh target can have an empty row key",
        );
        let unit = format!(
            "local w=tq.namespace('warehouse')
             local a=tq.Unit:materialized_as{{database='fixture', table='STATE', {mode}}}
             w.State=a"
        );
        rejected_source(
            &mut p,
            &unit,
            &["managed table requires at least one short binding"],
        );
    }
}

#[test]
fn nullable_scalar_key_cannot_hide_a_written_fact_even_with_a_separate_identity() {
    let schema = managed_schema().replace("'amount', tq.Integer", "'amount', tq.Integer | nil");
    let body = "a.ID=d.id.key[1]; a.CODE=d.amount";
    let mut p = project(&schema, &table("key={'CODE'}", body));
    // The existing read-only contract continues to permit a NULL scalar key.
    Reader::open(&mut p);
    for mode in ["refresh={mode='incremental'}", "refresh={mode='full'}"] {
        rejected_table(
            &mut p,
            &format!("{mode}, key={{'CODE'}}"),
            body,
            "managed scalar row key CODE must be non-null",
        );
        p.write(
            "storage.lua",
            Some(&table(&format!("{mode}, key={{'ID','CODE'}}"), body)),
        );
        Reader::open(&mut p);
    }
}

#[test]
fn writer_address_is_exclusive_across_modules_and_repaired_without_replaying_the_other() {
    let source = table("refresh={mode='incremental'}", BINDINGS);
    let other = table("refresh={mode='full'}", BINDINGS).replace("w.State", "w.Alias");
    let mut p = project(&managed_schema(), &source);
    for file in ["a.lua", "z.lua"] {
        Reader::open(&mut p);
        p.write(file, Some(&other));
        for _ in 0..2 {
            let model = build(&mut p);
            let errors = model.checked_diagnostics(None).unwrap();
            assert_eq!(errors.len(), 1, "{errors:?}");
            assert!(
                errors[0]
                    .to_string()
                    .contains("duplicate writer for fixture.STATE"),
                "{errors:?}"
            );
            let schema = json!(model.schema().unwrap());
            assert_eq!(
                schema
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter(|t| t.get("fields").is_some())
                    .count(),
                1
            );
            drop(model);
            p.restart();
        }
        p.write(file, Some(&other.replace("'fixture'", "'second'")));
        Reader::open(&mut p);
        p.write(file, Some(&other.replace("refresh={mode='full'}", "")));
        Reader::open(&mut p);
        p.write(file, None);
    }
    p.write("storage.lua", Some(&format!("{source}\n{other}")));
    let errors = build(&mut p).checked_diagnostics(None).unwrap();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0]
            .to_string()
            .contains("duplicate writer for fixture.STATE"),
        "{errors:?}"
    );
}

#[test]
fn fill_and_every_do_not_change_formula_identity_read_choice_or_freshness() {
    let tables = STORAGE;
    let mut p = project(&managed_schema(), &tables);
    let initial = Reader::open(&mut p);
    let columns = initial.sales(Some(900), "RECENT");
    let sql = initial.compile("sales", None).unwrap().query.sql.clone();
    for fill in [
        "refresh={mode='incremental',every=tq.minutes(1)}",
        "refresh={mode='full'}",
    ] {
        let storage = tables.replace("'ARCHIVE'", &format!("'ARCHIVE', {fill}"));
        p.write("storage.lua", Some(&storage));
        let reader = Reader::open(&mut p);
        assert_eq!(reader.sales(Some(900), "RECENT"), columns);
        reader.unavailable("sales", Some(899));
        assert_eq!(reader.compile("sales", None).unwrap().query.sql, sql);
        let live = storage.replace("'ARCHIVE'", "'ARCHIVE',max_lag=tq.minutes(0)");
        p.write("storage.lua", Some(&live));
        assert_eq!(Reader::open(&mut p).sales(Some(0), "ARCHIVE"), columns);
    }
}
