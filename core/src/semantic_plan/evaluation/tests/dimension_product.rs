use super::*;
fn product(
    e: &mut Evaluator,
    cells: &mut Cells,
    left: &CellId,
    right: &CellId,
    named: bool,
) -> CellId {
    let fields = if named {
        [("buyer", "left"), ("seller", "right")]
            .into_iter()
            .enumerate()
            .map(|(index, (name, path))| crate::sets::Component {
                name: name.into(),
                dtype: index,
                path: vec![path.into()],
            })
            .collect()
    } else {
        Vec::new()
    };
    let node = crate::sets::Node::Product {
        left: 0,
        right: 1,
        fields,
    };
    let formula = CellFormula {
        operation: Operation::Set(cell_operation::SetRecipe::Node(node)),
        inputs: vec![
            CellInput::Cell(left.clone()),
            CellInput::Cell(right.clone()),
        ],
    };
    let value = evaluate(e, &formula, cells);
    insert(cells, formula, value)
}
fn project(e: &mut Evaluator, cells: &mut Cells, parent: &CellId, name: &str) -> CellId {
    let (f, _, _) = file_selection(cells, parent, Some(name), None, vec![]);
    let f = e
        .select(
            &f,
            |_| Ok(Vec::<(crate::storage::CellNameKey, CellId)>::new()),
            |id| Ok(cells[id].clone()),
        )
        .unwrap();
    let value = evaluate(e, &f, cells);
    insert(cells, f, value)
}
fn compile(cells: &Cells, id: &CellId, table: &str) -> String {
    let graph=sql_fixture::dimension(&cells, id, "value",|_,_|serde_json::from_value(json!({
        "id":0,"tag":"table","name":"items","table":table,"identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":table,"column":"id"}}]
    })).unwrap()).unwrap();
    crate::sql::compile_graph(graph).unwrap().sql
}
#[test]
fn dimension_products_have_direct_ordered_sources_and_structural_projection_metrics() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let a = domain(&mut cells, &item);
    let aa = product(&mut e, &mut cells, &a, &a, false);
    cells[&aa].1.validate_inputs(&cells[&aa].0).unwrap();
    assert!(matches!(
        &cells[&aa].1.value,
        Value::Set {
            source: Some(Source::Product { .. }),
            ..
        }
    ));
    let left = project(&mut e, &mut cells, &aa, "left");
    let right = project(&mut e, &mut cells, &aa, "right");
    assert_ne!(left, right);
    assert_eq!(cells[&left].1.type_hash, cells[&right].1.type_hash);
    for id in [&left, &right] {
        let StaticType::Metric(dtype) = &cells[id].1.r#type else {
            panic!("{:?}", cells[id].1)
        };
        assert_eq!(dtype.result.hash().unwrap(), item.hash().unwrap());
        let StaticType::Set(parent) = &cells[&aa].1.r#type else {
            panic!("set")
        };
        assert_eq!(dtype.domain.hash().unwrap(), parent.hash().unwrap());
        assert!(cells[id].0.inputs.contains(&CellInput::Cell(aa.clone())));
        assert!(!cells[id].0.inputs.contains(&CellInput::Cell(a.clone())));
    }
    let nested = product(&mut e, &mut cells, &aa, &a, false);
    let prefix = project(&mut e, &mut cells, &nested, "left");
    let nested_right = project(&mut e, &mut cells, &prefix, "right");
    let StaticType::Metric(dtype) = &cells[&nested_right].1.r#type else {
        panic!("nested projection")
    };
    assert_eq!(dtype.result.hash().unwrap(), item.hash().unwrap());
    let StaticType::Set(parent) = &cells[&nested].1.r#type else {
        panic!("set")
    };
    assert_eq!(dtype.domain.hash().unwrap(), parent.hash().unwrap());
    let named = product(&mut e, &mut cells, &a, &a, true);
    let buyer = project(&mut e, &mut cells, &named, "buyer");
    let seller = project(&mut e, &mut cells, &named, "seller");
    assert_ne!(buyer, seller);
    assert_eq!(cells[&buyer].1.type_hash, cells[&seller].1.type_hash);
    let missing = project(&mut e, &mut cells, &named, "absent");
    assert!(
        matches!(&cells[&missing].1.value,Value::Error(cause) if cause.contains("no metric absent"))
    );
    let ls = compile(&cells, &left, "fixture.items");
    let rs = compile(&cells, &right, "fixture.items");
    assert!(ls.contains("CROSS JOIN"), "{ls}");
    assert_ne!(ls, rs, "self-product roles must render separately");
    assert_ne!(ls, compile(&cells, &left, "fixture.other"));
    assert!(
        compile(&cells, &nested_right, "fixture.items")
            .matches("CROSS JOIN")
            .count()
            >= 2
    );
}

#[test]
fn saved_product_results_and_names_survive_store_reopen() {
    use crate::storage::{CellName, Store};
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let a = domain(&mut cells, &item);
    let aa = product(&mut e, &mut cells, &a, &a, true);
    let buyer = project(&mut e, &mut cells, &aa, "buyer");
    let directory = std::env::temp_dir().join(format!(
        "typeql-product-reopen-{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    ));
    std::fs::create_dir_all(&directory).unwrap();
    let path = directory.join("model.redb");
    fn save(db: &Store, cells: &Cells, id: &CellId) {
        if db.cell_formula(id).unwrap().is_some() {
            return;
        }
        for input in &cells[id].0.inputs {
            if let CellInput::Cell(input) = input {
                save(db, cells, input);
            }
        }
        assert_eq!(db.cell_put(&cells[id].0).unwrap(), *id);
        db.cell_complete(id, &cells[id].1).unwrap();
    }
    {
        let db = Store::shared(&path).unwrap();
        save(&db, &cells, &buyer);
        db.cell_bind(
            "demo",
            "Product",
            &CellName {
                source: None,
                cell: aa.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        db.cell_bind(
            "demo",
            "buyer",
            &CellName {
                source: None,
                cell: buyer.clone(),
                metadata: crate::storage::NameMetadata::fixture("fixture", None, None),
            },
        )
        .unwrap();
        db.commit().unwrap();
    }
    {
        let db = Store::shared(&path).unwrap();
        for (name, id) in [("Product", &aa), ("buyer", &buyer)] {
            assert_eq!(&db.cell_name("demo", name).unwrap().unwrap().cell, id);
            let f = db.cell_formula(id).unwrap().unwrap();
            let value = db.cell_result_required(id).unwrap();
            assert_eq!(f, cells[id].0);
            assert_eq!(value.type_hash, cells[id].1.type_hash);
            value.validate_inputs(&f).unwrap();
            assert_eq!(
                crate::storage::canonical_key(&value.value).unwrap(),
                crate::storage::canonical_key(&cells[id].1.value).unwrap()
            );
        }
        assert!(matches!(
            db.cell_result_required(&aa).unwrap().value,
            Value::Set {
                source: Some(Source::Product { .. }),
                ..
            }
        ));
        db.abort().unwrap();
    }
    std::fs::remove_dir_all(directory).unwrap();
}
#[test]
fn dimension_product_inputs_substitute_with_separate_formula_type_and_primary_error_identity() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let a = domain(&mut cells, &item);
    let read = |e: &mut Evaluator, cells: &mut Cells, name: &str| {
        let f = CellFormula {
            operation: crate::storage::cell_operation::Operation::NamedValue {
                key: crate::storage::CellNameKey::object("demo", name),
                condition: None,
            },
            inputs: vec![
                CellInput::Cell(a.clone()),
                CellInput::Name(crate::storage::CellNameKey::object("demo", name)),
            ],
        };
        let value = evaluate(e, &f, cells);
        insert(cells, f, value)
    };
    let one = read(&mut e, &mut cells, "A");
    let two = read(&mut e, &mut cells, "Alias");
    let first = product(&mut e, &mut cells, &one, &two, false);
    let swapped = product(&mut e, &mut cells, &two, &one, false);
    assert_ne!(first, swapped);
    assert_eq!(cells[&first].1.type_hash, cells[&swapped].1.type_hash);
    for side in ["left", "right"] {
        let before = project(&mut e, &mut cells, &first, side);
        let after = project(&mut e, &mut cells, &swapped, side);
        assert_ne!(before, after);
        assert_eq!(cells[&before].1.type_hash, cells[&after].1.type_hash);
    }
    let error = insert(
        &mut cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Error(
                "original dimension failure".into(),
            ),
            inputs: vec![],
        },
        Completed::new(
            Value::Error("original dimension failure".into()),
            StaticType::Error,
        )
        .unwrap(),
    );
    let broken = product(&mut e, &mut cells, &one, &error, false);
    let failed = project(&mut e, &mut cells, &broken, "left");
    assert!(
        matches!(&cells[&failed].1.value,Value::Error(cause) if cause.as_str()=="original dimension failure")
    );
    let repaired = product(&mut e, &mut cells, &one, &two, false);
    assert_eq!(first, repaired);
    let recovered = project(&mut e, &mut cells, &repaired, "left");
    assert!(matches!(&cells[&recovered].1.value, Value::Metric(_)));
}
#[test]
fn null_components_remain_tuple_facts_and_false_zero_empty_are_bound_values() {
    let (types, _) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let mut leaves = Vec::new();
    for (dtype, value) in [
        ("Null", Json::Null),
        ("Bool", json!(false)),
        ("Integer", json!(0)),
        ("String", json!("")),
    ] {
        // The test binding uses the literal as its row value.
        let f = CellFormula {
            operation: Operation::fixture(
                "finite binding".into(),
                cell_operation::Datum::from(value),
            ),
            inputs: vec![],
        };
        let completed = Completed::new(
            Value::Set {
                plan: SetPlan::Static(types[dtype].clone()),
                source: None,
            },
            StaticType::Set(types[dtype].clone()),
        )
        .unwrap();
        leaves.push(insert(&mut cells, f, completed));
    }
    let a = product(&mut e, &mut cells, &leaves[0], &leaves[1], false);
    let b = product(&mut e, &mut cells, &leaves[2], &leaves[3], false);
    let all = product(&mut e, &mut cells, &a, &b, false);
    let prefix = project(&mut e, &mut cells, &all, "left");
    let null = project(&mut e, &mut cells, &prefix, "left");
    let StaticType::Metric(dtype) = &cells[&null].1.r#type else {
        panic!("null projection")
    };
    assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
    let flag = project(&mut e, &mut cells, &prefix, "right");
    let graph=sql_fixture::dimension(&cells, &flag, "flag",|owner,_| {
        let Operation::Fixture(crate::storage::test_support::FixtureOperation(_, value)) = &cells[owner].0.operation else { panic!("finite binding") };
        let value = Json::from(value.clone());
        serde_json::from_value(json!({"id":0,"tag":"values","identity":"value","schema":[{"name":"value","kind":if value.is_boolean(){"boolean"}else if value.is_number(){"number"}else{"string"},"nullable":value.is_null()}],"rows":[{"value":value}]})).unwrap()
    }).unwrap();
    let sql = crate::sql::compile_graph(graph).unwrap().sql;
    assert!(
        sql.contains("FALSE") && sql.contains("NULL") && sql.contains("''") && sql.contains("0"),
        "{sql}"
    );
    assert!(
        sql.contains("ARRAY_CONSTRUCT"),
        "a tuple containing null must remain a tuple: {sql}"
    );
}
