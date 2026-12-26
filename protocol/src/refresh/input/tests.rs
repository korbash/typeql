use super::*;
use crate::refresh::tests::history;

fn layout(profile: SchemaProfile) -> BTreeMap<String, InputColumn> {
    let (int, document) = match profile {
        SchemaProfile::Sqlite => ("INTEGER", "JSON"),
        SchemaProfile::Snowflake => ("NUMBER(38,0)", "VARIANT"),
    };
    [
        ("_batch_id", int, false),
        ("id", int, false),
        ("revision", int, false),
        ("version", int, false),
        ("params", document, true),
    ]
    .into_iter()
    .map(|(name, ty, nullable)| {
        let ty = ty.into();
        (name.into(), InputColumn { ty, nullable })
    })
    .collect()
}

#[test]
fn every_protocol_column_is_exact_required_and_lossless() {
    let (plan, _) = history::history(0);
    let d = plan.definition;
    for profile in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let valid = layout(profile);
        d.validate_input(&valid, profile).unwrap();
        for name in ["_batch_id", "id", "revision", "version", "params"] {
            let mut changed = valid.clone();
            let column = changed.remove(name).unwrap();
            assert!(d.validate_input(&changed, profile).is_err(), "{name}");
            changed.insert(name.to_uppercase(), column);
            assert!(d.validate_input(&changed, profile).is_err(), "{name}");
            let mut lossy = valid.clone();
            lossy.get_mut(name).unwrap().ty = "DOUBLE".into();
            let error = d.validate_input(&lossy, profile).unwrap_err();
            assert!(error.contains(name), "{error}");
            let mut nullable = valid.clone();
            nullable.get_mut(name).unwrap().nullable = true;
            let accepted = d.validate_input(&nullable, profile).is_ok();
            assert_eq!(accepted, name == "params");
        }
        let mut extra = valid.clone();
        extra.insert("loaded_at".into(), valid["id"].clone());
        d.validate_input(&extra, profile).unwrap();
    }
}

#[test]
fn family_input_requires_a_document_and_ignores_loader_versions() {
    let (plan, _) = history::history(0);
    let mut d = plan.definition;
    d.history.as_mut().unwrap().family = true;
    for profile in [SchemaProfile::Sqlite, SchemaProfile::Snowflake] {
        let mut columns = layout(profile);
        columns.remove(VERSION_COLUMN);
        assert!(d
            .validate_input(&columns, profile)
            .unwrap_err()
            .contains("params"));
        let document = d.input_document(profile).unwrap();
        assert!(!document.nullable);
        columns.insert(PARAMS_COLUMN.into(), document);
        d.validate_input(&columns, profile).unwrap();
        columns.insert(
            VERSION_COLUMN.into(),
            InputColumn {
                ty: "TEXT".into(),
                nullable: true,
            },
        );
        d.validate_input(&columns, profile).unwrap();
        columns.remove(REVISION_COLUMN);
        assert!(d.validate_input(&columns, profile).is_err());
    }
}

#[test]
fn a_document_in_a_text_column_is_not_a_snowflake_input() {
    let (plan, _) = history::history(0);
    for ty in ["VARCHAR", "TEXT", "OBJECT"] {
        let mut columns = layout(SchemaProfile::Snowflake);
        columns.get_mut("params").unwrap().ty = ty.into();
        let check = plan
            .definition
            .validate_input(&columns, SchemaProfile::Snowflake);
        assert!(check.is_err());
    }
}

#[test]
fn composite_and_empty_keys_take_exactly_the_bound_columns() {
    let (plan, _) = history::history(0);
    let profile = SchemaProfile::Sqlite;
    let mut d = plan.definition;
    let mut empty = d.clone();
    empty.history.as_mut().unwrap().key.clear();
    empty.slots.remove(0);
    empty.key.remove(0);
    let mut columns = layout(profile);
    columns.remove("id");
    empty.validate_input(&columns, profile).unwrap();

    d.history.as_mut().unwrap().key.insert(0, "region".into());
    d.key.insert(0, "region".into());
    d.slots.push(Slot {
        name: "region".into(),
        ty: "text".into(),
        nullable: false,
        formula: "region".into(),
    });
    let mut columns = layout(profile);
    assert!(d.validate_input(&columns, profile).is_err());
    let region = InputColumn {
        ty: "TEXT".into(),
        nullable: false,
    };
    columns.insert("region".into(), region);
    d.validate_input(&columns, profile).unwrap();
}
