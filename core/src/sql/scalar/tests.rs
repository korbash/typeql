use super::*;

#[test]
fn snowflake_input_types_match_the_sql_printer() {
    use typeql_protocol::refresh::SchemaProfile;
    use PhysicalType::*;

    for (slot, physical) in [
        ("bool", Bool),
        ("int", Int),
        ("decimal", Decimal),
        ("double", Double),
        ("text", Text),
        ("date", Date),
        ("timestamp", Timestamp),
        ("time", Time),
        ("variant", Variant),
    ] {
        assert_eq!(physical.slot_type(), slot);
        assert_eq!(SchemaProfile::snowflake_type(slot), Some(physical.name()));
    }
}

#[test]
fn implicit_conversion_rejects_loss_even_inside_a_guard() {
    let value = Sql::column("row", "integer", PhysicalType::Int, false);
    let guard = guarded(Sql::column("row", "selected", PhysicalType::Bool, false));
    for policy in [
        CastPolicy::Exact,
        CastPolicy::Guarded(&guard),
        CastPolicy::Try,
    ] {
        assert!(convert(&value, PhysicalType::Int, PhysicalType::Double, policy).is_err());
    }
    assert!(convert(
        &value,
        PhysicalType::Int,
        PhysicalType::Double,
        CastPolicy::Explicit
    )
    .is_ok());
}

#[test]
fn conversion_modes_match_the_result_contract() {
    use PhysicalType::*;
    use crate::sets::TextParser;
    let text = Sql::column("row", "input", Text, false);
    let checked = model_cast(&text, Text, Bool, None).unwrap();
    assert_eq!(checked.physical(), Bool);
    assert!(!checked.nullable());
    assert!(checked.may_raise());

    let selected = Sql::column("row", "selected", Bool, false);
    let guarded = selected_payload(&text, Bool, selected).unwrap();
    assert!(guarded.nullable());
    assert!(guarded.may_raise());

    for (parser, target) in [
        (TextParser::Bool, Bool),
        (TextParser::Number, Decimal),
        (TextParser::Date, Date),
        (TextParser::TimeOfDay, Time),
        (TextParser::Time, Timestamp),
    ] {
        let parsed = parse_text(&text, None, parser, CastMode::Try).unwrap();
        assert_eq!(parsed.physical(), target);
        assert!(parsed.nullable(), "{parser:?}");
        assert!(!parsed.may_raise(), "{parser:?}");

        // A promised parse is total in SQL too, and without NULL.
        let promised = parse_text(&text, None, parser, CastMode::Proven).unwrap();
        assert_eq!(promised.physical(), target);
        assert!(!promised.nullable(), "{parser:?}");
        assert!(!promised.may_raise(), "{parser:?}");
    }

    let date = Sql::column("row", "date", Date, false);
    let error = model_cast(&date, Date, Time, None).unwrap_err();
    assert_eq!(
        error.to_string(),
        "no checked SQL conversion from DATE to TIME"
    );
}

#[test]
fn arithmetic_placement_uses_the_same_rule_before_and_after_lowering() {
    use super::super::ValueOp;
    for physical in [PhysicalType::Int, PhysicalType::Decimal] {
        let value = Sql::column("row", "input", physical, true);
        for (op, may_raise) in [
            (Operator::Add, false),
            (Operator::Subtract, false),
            (Operator::Multiply, false),
            (Operator::Divide, true),
            (Operator::Modulo, true),
        ] {
            let logical = Sql::value(ValueOp::Arithmetic(op), [value.clone(), value.clone()]);
            let native = Sql::binary(op, value.clone(), value.clone(), true);
            assert_eq!(logical.row_may_raise(), may_raise, "{op:?} on {physical:?}");
            assert_eq!(native.row_may_raise(), may_raise, "{op:?} on {physical:?}");
        }
        let division = Sql::binary(Operator::Divide, value.clone(), value.clone(), true);
        assert!(!Sql::binary(Operator::Divide, value.clone(), Sql::int(2), true).row_may_raise());
        assert!(!Sql::compare(crate::sql::relation::Binary::NonzeroDivision, value.clone(), value.clone(), true).row_may_raise());
        let sum = Sql::binary(Operator::Add, value, division, true);
        assert!(sum.row_may_raise());
    }
}

#[test]
fn lowered_inputs_cannot_make_an_implicit_conversion_lossy() {
    use super::super::relation::Expression as SqlExpression;
    use PhysicalType::*;
    let input = Sql::column("row", "input", Variant, false);
    let decimal = Sql::column("row", "decimal", Decimal, false);
    let requested = recover(&input, Variant, Int).unwrap();
    let SqlExpression::Value(super::super::ValueOp::Cast(operation), _) = requested.0.as_ref()
    else {
        panic!("expected a checked conversion");
    };
    assert_eq!(
        apply_cast(&decimal, Decimal, *operation)
            .unwrap_err()
            .to_string(),
        "no checked SQL conversion from DECFLOAT to NUMBER(38,0)"
    );
    assert!(widen_payload(&decimal, Decimal, Int).is_err());

    let boolean = Sql::column("row", "boolean", Bool, false);
    let widened = widen_payload(&boolean, Bool, Decimal).unwrap();
    assert_eq!(widened.physical(), Decimal);
    assert!(!widened.nullable());
    assert_eq!(widened.to_string(), r#"CAST("row"."boolean" AS DECFLOAT)"#);
}

#[test]
fn a_calendar_carrier_cannot_bypass_the_conversion_table() {
    use PhysicalType::*;
    let date = Sql::column("row", "year", Date, true);
    assert_eq!(
        model_cast(&date, Date, Decimal, None)
            .unwrap_err()
            .to_string(),
        "no checked SQL conversion from DATE to DECFLOAT"
    );
}
