use super::dates::{scalar, temporal_types};
use super::*;
fn literal(e: &mut Evaluator, cells: &mut Cells, value: Json) -> CellId {
    let carrier = e.types.0[if value.is_null() {
        "Null"
    } else if value.is_boolean() {
        "Bool"
    } else if value.is_number() {
        "Number"
    } else {
        "String"
    }]
    .clone();
    let key = if value.is_null() {
        carrier
    } else {
        crate::membership::literal(&mut e.sets, &value, &carrier).unwrap()
    };
    let dtype = Type::capture(&e.sets, &key).unwrap();
    let set = insert(
        cells,
        CellFormula {
            operation: "fixture-type".into(),
            inputs: vec![],
            literals: json!(dtype),
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype),
        )
        .unwrap(),
    );
    let formula = CellFormula {
        operation: "literal".into(),
        inputs: vec![CellInput::Cell(set)],
        literals: value,
    };
    let result = evaluate(e, &formula, cells);
    insert(cells, formula, result)
}
fn case(receiver: &CellId, pairs: &[(CellId, CellId)], default: &CellId) -> CellFormula {
    CellFormula {
        operation: "case".into(),
        inputs: std::iter::once(receiver.clone())
            .chain(pairs.iter().flat_map(|(c, v)| [c.clone(), v.clone()]))
            .chain(std::iter::once(default.clone()))
            .map(CellInput::Cell)
            .collect(),
        literals: Json::Null,
    }
}
fn result_type(value: &Completed) -> &Type {
    let StaticType::Metric(dtype) = &value.r#type else {
        panic!("{value:?}")
    };
    &dtype.result
}
#[test]
fn ordered_case_keeps_falsy_values_and_exhaustive_singleton_sets_without_filtering_rows() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let yes = literal(&mut e, &mut cells, json!(true));
    let no = literal(&mut e, &mut cells, json!(false));
    let null = literal(&mut e, &mut cells, Json::Null);
    let wrong = literal(&mut e, &mut cells, json!("wrong"));
    for value in [json!(false), json!(0), json!("")] {
        let value = literal(&mut e, &mut cells, value);
        let f = case(
            &rows,
            &[
                (no.clone(), wrong.clone()),
                (yes.clone(), value.clone()),
                (yes.clone(), wrong.clone()),
            ],
            &wrong,
        );
        let result = evaluate(&mut e, &f, &cells);
        result.validate_inputs(&f).unwrap();
        let StaticType::Literal(exact) = &cells[&value].1.r#type else {
            panic!()
        };
        assert_eq!(result_type(&result).hash().unwrap(), exact.hash().unwrap());
        let Value::Metric(plan) = &result.value else {
            panic!()
        };
        assert!(!plan.properties.nullable);
        assert!(matches!(&plan.source,Source::Input(id) if id==&rows));
        let id = insert(&mut cells, f, result);
        let compile = |table: &str| {
            let graph = crate::semantic_plan::presentation::graph(
                &id,
                "choice",
                "snowflake",
                |id| Ok(cells[id].clone()),
                |_, _| {
                    Ok(serde_json::from_value(
                        json!({"id":0,"tag":"table","name":"items","table":table,"schema":[]}),
                    )
                    .unwrap())
                },
            )
            .unwrap();
            crate::sql::compile_graph(graph).unwrap()["sql"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        let sql = compile("one.items");
        assert!(
            sql.contains("CASE WHEN FALSE") && sql.contains("WHEN TRUE"),
            "{sql}"
        );
        assert!(
            !sql.contains("WHERE"),
            "branch conditions cannot select root rows: {sql}"
        );
        assert_ne!(sql, compile("two.items"));
    }
    for f in [
        case(&rows, &[(yes.clone(), null.clone())], &wrong),
        case(&rows, &[(no.clone(), wrong.clone())], &null),
    ] {
        let result = evaluate(&mut e, &f, &cells);
        assert_eq!(
            result_type(&result).hash().unwrap(),
            types["Null"].hash().unwrap()
        );
    }
    let buy = literal(&mut e, &mut cells, json!("buy"));
    let sell = literal(&mut e, &mut cells, json!("sell"));
    let a = result_type_for_literal(&cells, &buy);
    let b = result_type_for_literal(&cells, &sell);
    let a = a.restore(&mut e.sets).unwrap();
    let b = b.restore(&mut e.sets).unwrap();
    let key = e.sets.combine("union", &a, &b).unwrap();
    let enumeration = Type::capture(&e.sets, &key).unwrap();
    let side = scalar(&mut cells, &rows, &item, &enumeration, json!("buy"), false);
    let f = case(
        &side,
        &[(buy.clone(), yes.clone()), (sell.clone(), no.clone())],
        &null,
    );
    let result = evaluate(&mut e, &f, &cells);
    let actual = result_type(&result).restore(&mut e.sets).unwrap();
    let expected = e.types.0["Bool"].clone();
    assert!(
        e.sets.subtype(&actual, &expected).unwrap() && e.sets.subtype(&expected, &actual).unwrap(),
        "static exhaustive sets exclude only the unreachable default: {result:?}"
    );
    let incomplete = case(&side, &[(buy, yes)], &null);
    let result = evaluate(&mut e, &incomplete, &cells);
    let key = result_type(&result).restore(&mut e.sets).unwrap();
    assert!(!e.sets.disjoint(&key, &e.types.0["Null"]).unwrap());
}
fn result_type_for_literal(cells: &Cells, id: &CellId) -> Type {
    let StaticType::Literal(dtype) = &cells[id].1.r#type else {
        panic!()
    };
    dtype.clone()
}
