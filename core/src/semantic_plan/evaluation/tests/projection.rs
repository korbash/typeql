use super::*;
use crate::formula::ExpressionKind;
fn value(
    cells: &mut Cells,
    domain: &CellId,
    domain_type: &Type,
    returns: &Type,
    value: Json,
    nullable: bool,
) -> CellId {
    let id = constant(cells, domain, domain_type, returns, 0);
    let (mut formula, mut completed) = cells[&id].clone();
    formula.operation = Operation::fixture(
        "nullable projection".into(),
        cell_operation::Datum::from(json!({"value":value,"type":returns})),
    );
    let Value::Metric(plan) = &mut completed.value else {
        panic!("metric")
    };
    plan.properties.nullable = nullable;
    plan.expression = Expr::Node(Box::new(if value.is_null() {
        Expression {
            meta: Default::default(),
            kind: ExpressionKind::Null {},
        }
    } else {
        Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: value.into(),
            },
        }
    }));
    insert(
        cells,
        formula,
        Completed::new(completed.value, completed.r#type).unwrap(),
    )
}
fn product(
    e: &mut Evaluator,
    cells: &mut Cells,
    parts: &[CellId],
    names: Option<&[&str]>,
    pair: bool,
) -> CellId {
    let formula = CellFormula {
        operation: Operation::Product {
            pair,
            named: names.is_some(),
            fields: parts
                .iter()
                .enumerate()
                .map(|(index, _)| cell_operation::Component {
                    name: names.map(|names| names[index].to_owned()),
                    value: cell_operation::Argument::Input(index),
                })
                .collect(),
        },
        inputs: parts.iter().cloned().map(CellInput::Cell).collect(),
    };
    let completed = evaluate(e, &formula, cells);
    insert(cells, formula, completed)
}
fn projection(
    e: &mut Evaluator,
    cells: &mut Cells,
    parent: &CellId,
    name: &str,
) -> (CellFormula, Completed) {
    let (formula, _, _) = file_selection(cells, parent, Some(name), None, vec![]);
    let selected = e
        .select(
            &formula,
            |_| Ok(Vec::<(crate::storage::CellNameKey, CellId)>::new()),
            |id| Ok(cells[id].clone()),
        )
        .unwrap();
    let completed = evaluate(e, &selected, cells);
    (selected, completed)
}
#[test]
fn public_projections_keep_order_same_type_roles_nested_shapes_and_parent_cells() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let a = constant(&mut cells, &domain, &item, &types["Integer"], 11);
    let b = constant(&mut cells, &domain, &item, &types["Integer"], 22);
    let text = constant(&mut cells, &domain, &item, &types["String"], 0);
    for pair in [false, true] {
        let parent = product(
            &mut e,
            &mut cells,
            &[a.clone(), b.clone(), text.clone()],
            None,
            pair,
        );
        let (f, right) = projection(&mut e, &mut cells, &parent, "right");
        assert!(f.inputs.contains(&CellInput::Cell(parent.clone())));
        assert!(!f.inputs.contains(&CellInput::Cell(text.clone())));
        let StaticType::Metric(dtype) = &right.r#type else {
            panic!("{right:?}")
        };
        assert_eq!(dtype.domain.hash().unwrap(), item.hash().unwrap());
        assert_eq!(
            dtype.result.hash().unwrap(),
            types["String"].hash().unwrap()
        );
        let Value::Metric(plan) = &right.value else {
            panic!("metric")
        };
        assert!(matches!(&plan.source, Source::Input(id) if id==&parent));
        assert!(
            matches!(&plan.expression,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::Call { arguments, .. }, .. } if matches!(&arguments[0],Expr::Input(input) if input==&parent)))
        );
        let (f, left) = projection(&mut e, &mut cells, &parent, "left");
        let left = insert(&mut cells, f, left);
        let (f, nested) = projection(&mut e, &mut cells, &left, "right");
        let StaticType::Metric(dtype) = &nested.r#type else {
            panic!("{nested:?}")
        };
        assert_eq!(
            dtype.result.hash().unwrap(),
            types["Integer"].hash().unwrap()
        );
        // Presentation resolves PairElement through the preceding projection.
        let nested = insert(&mut cells, f, nested);
        let graph = sql_fixture::dimension(&cells, &nested, "projected",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":"fixture.facts","column":"id"}}]})).unwrap()).unwrap();
        let sql = crate::sql::compile_graph(graph).unwrap().sql;
        assert!(sql.contains("22"), "{sql}");
    }
    let named = product(
        &mut e,
        &mut cells,
        &[a, b],
        Some(&["buyer", "seller"]),
        false,
    );
    let (first, buyer) = projection(&mut e, &mut cells, &named, "buyer");
    let (second, seller) = projection(&mut e, &mut cells, &named, "seller");
    assert_eq!(buyer.type_hash, seller.type_hash);
    assert_ne!(first.id().unwrap(), second.id().unwrap());
    assert_ne!(
        crate::storage::canonical_key(&buyer.value).unwrap(),
        crate::storage::canonical_key(&seller.value).unwrap()
    );
    let (_, missing) = projection(&mut e, &mut cells, &named, "left");
    assert!(matches!(missing.value,Value::Error(cause) if cause.contains("no metric left")));
}

#[test]
fn selected_nullable_pair_projection_preserves_whole_parent_guard_original_error_and_repair() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let integer = constant(&mut cells, &domain, &item, &types["Integer"], 7);
    let pair = product(
        &mut e,
        &mut cells,
        &[integer.clone(), integer.clone(), integer.clone()],
        None,
        true,
    );
    let key = item.clone();
    let null = e.builtins["Null"].clone();
    let optional = key.union(&null).unwrap();
    let optional = optional.clone();
    let receiver = value(&mut cells, &domain, &item, &optional, json!(1), true);
    let f = CellFormula {
        operation: crate::storage::cell_operation::Operation::Member(
            crate::storage::cell_operation::Member::default(),
        ),
        inputs: vec![CellInput::Cell(receiver), CellInput::Cell(pair)],
    };
    let applied = evaluate(&mut e, &f, &cells);
    let applied = insert(&mut cells, f, applied);
    let (f, left) = projection(&mut e, &mut cells, &applied, "left");
    let Value::Metric(plan) = &left.value else {
        panic!("{left:?}")
    };
    assert!(plan.properties.nullable);
    let left = insert(&mut cells, f, left);
    let graph = sql_fixture::dimension(&cells, &left, "prefix",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":"fixture.facts","column":"id"}}]})).unwrap()).unwrap();
    let sql = crate::sql::compile_graph(graph).unwrap().sql;
    assert!(
        sql.contains("GET(CASE WHEN")
            && sql.contains("ARRAY_CONSTRUCT")
            && sql.contains("IS NOT NULL"),
        "{sql}"
    );
    let (f, _) = projection(&mut e, &mut cells, &left, "right");
    let parent_error = insert(
        &mut cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Error(
                "original product failure".into(),
            ),
            inputs: vec![],
        },
        Completed::new(
            Value::Error("original product failure".into()),
            StaticType::Error,
        )
        .unwrap(),
    );
    let failed = CellFormula {
        inputs: vec![CellInput::Cell(parent_error)],
        ..f.clone()
    };
    let result = evaluate(&mut e, &failed, &cells);
    assert!(matches!(result.value,Value::Error(cause) if cause=="original product failure"));
    assert!(matches!(
        evaluate(&mut e, &f, &cells).value,
        Value::Metric(_)
    ));
    // An entirely null applied pair still projects to null, without needing
    // components of an unreachable product or inventing a population.
    let only_null = value(&mut cells, &domain, &item, &types["Null"], Json::Null, true);
    let (_, projected) = projection(&mut e, &mut cells, &only_null, "right");
    let StaticType::Metric(dtype) = projected.r#type else {
        panic!("{projected:?}")
    };
    assert_eq!(dtype.result.hash().unwrap(), types["Null"].hash().unwrap());
}
