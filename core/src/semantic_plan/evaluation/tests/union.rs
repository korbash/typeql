use super::*;
fn dimension(cells: &mut Cells, dtype: &Type) -> CellId {
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::fixture(
            "fixture-union-dimension".into(),
            crate::storage::cell_operation::Datum::from(json!(dtype)),
        ),
        inputs: vec![],
    };
    insert(
        cells,
        f,
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(Source::Nominal {
                    domain: dtype.clone(),
                }),
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}
fn union(e: &mut Evaluator, cells: &mut Cells, parts: &[CellId]) -> CellId {
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::OneOf,
        inputs: parts.iter().cloned().map(CellInput::Cell).collect(),
    };
    let value = evaluate(e, &f, cells);
    insert(cells, f, value)
}
#[test]
fn union_preserves_disjoint_nominal_facts_and_deduplicates_type_without_new_base() {
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};
    let (types, a) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let b = Type::Base(BaseIdentity::Declared(NominalDeclKey {
        namespace: "demo".into(),
        name: "Other".into(),
    }));
    let ai = dimension(&mut cells, &a);
    let bi = dimension(&mut cells, &b);
    let ab = union(&mut e, &mut cells, &[ai.clone(), bi.clone(), ai.clone()]);
    let ba = union(&mut e, &mut cells, &[bi.clone(), ai.clone()]);
    assert_ne!(ab, ba);
    assert_eq!(cells[&ab].1.type_hash, cells[&ba].1.type_hash);
    let aa = union(&mut e, &mut cells, &[ai.clone(), ai.clone()]);
    assert_eq!(cells[&aa].1.type_hash, cells[&ai].1.type_hash);
    let ak = a.clone();
    let bk = b.clone();
    assert!(ak.disjoint(&bk).unwrap());
    let StaticType::Set(dtype) = cells[&ab].1.r#type.clone() else {
        panic!("union set")
    };
    let entry = super::dates::scalar(&mut cells, &ab, &dtype, &types["Number"], json!(1), false);
    let graph=sql_fixture::dimension(&cells, &entry, "value",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":"id"}]})).unwrap()).unwrap();
    let sql = crate::sql::compile_graph(graph).unwrap().sql;
    assert!(sql.contains("UNION"), "{sql}");
    assert!(sql.contains("__typeql_fact_identity"), "{sql}");
    // A and B may have the same stored ID; the short discriminator still
    // separates them. Adding A twice must reuse its discriminator.
    let discriminator = |value| {
        let prefix = format!("{value} AS \"__typeql_fact_identity_");
        sql.lines()
            .filter_map(move |line| line.trim().strip_prefix(&prefix))
    };
    let root_a = discriminator(1).collect::<Vec<_>>();
    let root_b = discriminator(2).collect::<Vec<_>>();
    assert_eq!(root_a.len(), 2, "{sql}");
    assert_eq!(root_b.len(), 1, "{sql}");
    assert_eq!(root_a[0], root_a[1]);
    assert_eq!(root_a[0], root_b[0]);
    assert!(
        !sql.contains("base:") && !sql.contains("ARRAY_CONSTRUCT"),
        "{sql}"
    );
    cells[&ab].1.validate_inputs(&cells[&ab].0).unwrap();
}
#[test]
fn metric_union_uses_defined_input_facts_and_keeps_falsy_values() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = dimension(&mut cells, &item);
    for (name, value) in [
        ("Bool", json!(false)),
        ("Number", json!(0)),
        ("String", json!("")),
    ] {
        let metric = super::dates::scalar(&mut cells, &rows, &item, &types[name], value, false);
        let result = union(&mut e, &mut cells, &[metric.clone(), metric]);
        assert_eq!(cells[&result].1.type_hash, cells[&rows].1.type_hash);
        assert!(
            matches!(&cells[&result].1.value,Value::Set{source:Some(Source::Union(parts)),..} if parts.iter().all(|part|matches!(part,Source::Filter{..})))
        );
    }
    let metric = super::dates::scalar(&mut cells, &rows, &item, &types["Null"], Json::Null, true);
    let result = union(&mut e, &mut cells, &[metric.clone(), metric]);
    let StaticType::Set(dtype) = &cells[&result].1.r#type else {
        panic!("dimension")
    };
    let key = dtype.clone();
    assert!(key.is_empty().unwrap());
}
