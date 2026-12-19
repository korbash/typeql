use super::*;
use relation::{indent, From, RelationRef, Select};

#[test]
fn indentation_keeps_quoted_literals_byte_for_byte() {
    let sql = "SELECT\n  'ab\ncd' AS \"x\ny\",\n  'a\tb\r\nc' AS v,\n  'it''s\\\\\n' AS w\nFROM t";
    assert_eq!(
        indent(sql),
        "  SELECT\n    'ab\ncd' AS \"x\ny\",\n    'a\tb\r\nc' AS v,\n    'it''s\\\\\n' AS w\n  FROM t"
    );
}

#[test]
fn trusted_storage_and_arithmetic_conversions_fail_loudly() {
    let payload = Sql::logical_column("t", "payload").typed(PhysicalType::Variant);
    let recovered = decode_stored(
        payload.clone(),
        None,
        &crate::model::StoredKey::Scalar(PhysicalType::Int),
        &mut Vec::new(),
        &|_| None,
        &mut |_| Shape::Product { roles: None, arity: 2 },
    )
    .unwrap();
    let operand = decimal_operand(&payload, Some(PhysicalType::Variant)).unwrap();
    let mut select = Select::new(vec![recovered.aliased("id"), operand.aliased("amount")]);
    select.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
    let sql = relation::print(&[], &select.query()).unwrap();

    assert!(
        sql.contains(r#"."payload" AS NUMBER(38,0)) AS "id""#),
        "{sql}"
    );
    assert!(
        sql.contains(r#"."payload" AS DECFLOAT) AS "amount""#),
        "{sql}"
    );
    assert!(!sql.contains("TRY_"), "{sql}");
}
#[test]
fn printed_bytes_are_not_plan_steps() {
    let print = |size| {
        let query = relation::Select::new(vec![Sql::text("x".repeat(size))]).query();
        let (sql, steps) = crate::interrupt::measured_plan(|| relation::print(&[], &query));
        assert!(sql.unwrap().len() > size);
        assert!(steps > 0);
        steps
    };
    assert_eq!(print(1), print(1 << 23));
}
