//! Physical object names never become logical tuple roles.
use super::*;
use crate::{
    formula::ValueShape,
    model::{DocumentFormat, DocumentPath, DocumentStorage, StoredKey},
    semantic_plan::identity::BuiltinKind,
    sql::{document, planner},
};

fn formatted(entries: &[(&str, &str)]) -> DocumentFormat {
    DocumentFormat::Mapped(
        Some(DocumentStorage::Text),
        entries
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    )
}

#[test]
fn json_role_keys_reject_collisions_unknown_paths_and_array_indices() -> Result<()> {
    use crate::scalar::validate_document_keys;
    let text = Type::builtin(BuiltinKind::String);
    let nested = Type::named_product(&[("label".into(), text.clone())])?;
    let shape = Type::named_product(&[("record".into(), nested), ("code".into(), text.clone())])?;
    for (entries, reason) in [
        (vec![("record", "code")], "duplicate"),
        (vec![("code", "id"), ("record", "id")], "duplicate"),
        (vec![("record.missing", "id")], "unknown"),
        (vec![("code.label", "id")], "unknown"),
    ] {
        let err = validate_document_keys(&shape, Some(&formatted(&entries))).unwrap_err();
        assert!(err.to_string().contains(reason), "{err}");
    }
    let array = text.product(&shape);
    let err = validate_document_keys(&array, Some(&formatted(&[("1", "first")]))).unwrap_err();
    assert!(err.to_string().contains("array position"), "{err}");
    validate_document_keys(&array, Some(&formatted(&[("2.record.label", "id")])))
}

#[test]
fn json_role_keys_round_trip_without_affecting_typed_paths() -> Result<()> {
    let store = Store::memory()?;
    let db = rusqlite::Connection::open_in_memory().unwrap();
    let input = formatted(&[("sensor", "device"), ("sensor.serial", "id")]);
    let output = formatted(&[("sensor.serial", "id")]);
    let child = Type::named_product(&[("serial".into(), Type::builtin(BuiltinKind::String))])?;
    let dtype = Type::named_product(&[("sensor".into(), child)])?;
    let stored = StoredKey::Product {
        fields: vec![(
            "sensor".into(),
            StoredKey::Product {
                fields: vec![("serial".into(), StoredKey::Scalar(PhysicalType::Text))],
            },
        )],
    };
    let sql = relation::with_interning(|| -> super::super::Result<_> {
        let attempt = Attempt::direct(&store);
        let local = Default::default();
        let displays = Default::default();
        let conditions = Default::default();
        let decisions = Default::default();
        let mut p = planner::planner(&attempt, &local, &displays, &conditions, &decisions, None)?;
        let raw = Sql::column("s", "document", PhysicalType::Text, false);
        let selector = document::selector(
            raw.clone(),
            &["sensor".into(), "serial".into()],
            PhysicalType::Text,
            Some(&input),
        )?;
        let decoded = document::decode(raw.clone(), Some(&input), &stored, &mut |roles| {
            p.shape(ValueShape::Roles(roles.to_vec()))
        })?;
        let value = p.with_layout(layout::Value::plain(decoded), &dtype)?;
        let packed = p.stored_product(value, &dtype, &DocumentPath::new(Some(&output)))?;
        let invalid = document::invalid(raw, &dtype, Some(&input))?;
        let mut query = Select::new(vec![
            selector.aliased("selected"),
            invalid.aliased("invalid"),
            packed.aliased("packed"),
        ]);
        query.from = Some(From::aliased(RelationRef::Table("main.events".into()), "s"));
        let query = query.query();
        let roles = planner::output_roles(&mut p);
        let print =
            |dialect| relation::normalize_for(&[], &query, &roles, &p.layouts, dialect)?.print();
        let snow = print(Dialect::Snowflake)?;
        assert!(
            snow.contains("device.id") && snow.contains("OBJECT_CONSTRUCT_KEEP_NULL"),
            "{snow}"
        );
        assert!(!snow.contains("SYSTEM$TYPEOF"), "{snow}");
        Ok(print(Dialect::Sqlite)?)
    })
    .map_err(Failure::into_error)?;
    db.execute_batch("CREATE TABLE events(document TEXT NOT NULL)")
        .unwrap();
    for (raw, expected) in [
        (
            r#"{"device":{"id":"a","serial":"wrong","extra":3}}"#,
            Some("a"),
        ),
        (r#"{"device":{"serial":"wrong"}}"#, None),
        (r#"{"device":{"id":null}}"#, None),
        (r#"{"device":{"id":42}}"#, None),
        ("{", None),
    ] {
        db.execute("DELETE FROM events", []).unwrap();
        db.execute("INSERT INTO events VALUES (?)", [raw]).unwrap();
        let (actual, bad, packed): (Option<String>, bool, Option<String>) = db
            .query_row(&sql, [], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap();
        assert_eq!(actual.as_deref(), expected, "{raw}");
        assert_eq!(bad, expected.is_none(), "{raw}");
        if expected.is_some() {
            assert_eq!(packed.as_deref(), Some(r#"{"sensor":{"id":"a"}}"#));
        }
    }
    Ok(())
}
