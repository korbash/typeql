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
) -> CellId {
    let formula = CellFormula {
        operation: Operation::Product {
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
            |id: &CellId| Ok(cells[id].clone()),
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
    {
        let parent = product(
            &mut e,
            &mut cells,
            &[a.clone(), b.clone(), text.clone()],
            None,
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
        // Presentation resolves the nested tuple through the preceding projection.
        let nested = insert(&mut cells, f, nested);
        let graph = sql_fixture::dimension(&cells, &nested, "projected",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":"id"}]})).unwrap()).unwrap();
        let sql = crate::sql::compile_graph(graph).unwrap().sql;
        assert!(sql.contains("22"), "{sql}");
    }
    let named = product(&mut e, &mut cells, &[a, b], Some(&["buyer", "seller"]));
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
fn selected_nullable_tuple_projection_preserves_whole_parent_guard_original_error_and_repair() {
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
    );
    let key = item.clone();
    let null = e.builtins["Null"].clone();
    let optional = key.union(&null).unwrap();
    let optional = optional.clone();
    let receiver = super::application::field(
        &mut cells, &domain, &item, &optional, "receiver", false, true,
    );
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
    let (f, scalar) = projection(&mut e, &mut cells, &left, "right");
    let scalar = insert(&mut cells, f.clone(), scalar);
    let graph = sql_fixture::dimension(&cells, &scalar, "item",|_,_|serde_json::from_value(json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":"id"},{"name":"receiver","kind":"number","physical":"receiver","nullable":true}]})).unwrap()).unwrap();
    let sql = crate::sql::compile_graph(graph).unwrap().sql;
    assert!(
        sql.contains("CASE WHEN")
            && sql.contains("IS NOT NULL")
            && !sql.contains("GET(")
            && !sql.contains("ARRAY_CONSTRUCT"),
        "{sql}"
    );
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

/// The fact of an image is the value of its key (semantics §5.4): the stored
/// projections that cover every role are its identity, without a declared
/// metric. A scalar image is covered by its identity projection; a base
/// dimension has no such identity.
#[test]
fn image_identity_is_the_tuple_of_its_covering_projections() {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let day = constant(&mut cells, &domain, &item, &types["Integer"], 1);
    let country = constant(&mut cells, &domain, &item, &types["String"], 0);
    let key = product(
        &mut e,
        &mut cells,
        &[day, country],
        Some(&["day", "country"]),
    );
    let image = |e: &mut Evaluator, cells: &mut Cells, key: &CellId| {
        let formula = CellFormula {
            operation: Operation::Image,
            inputs: vec![CellInput::Cell(*key)],
        };
        let completed = evaluate(e, &formula, cells);
        let StaticType::Set(dtype) = completed.r#type.clone() else {
            panic!("image is a dimension: {completed:?}")
        };
        (insert(cells, formula, completed), dtype)
    };
    let prepared = |e: &mut Evaluator, cells: &mut Cells, image: &CellId, path: &[&str]| {
        let formula = CellFormula {
            operation: Operation::PreparedProjection(path.iter().map(|s| s.to_string()).collect()),
            inputs: vec![CellInput::Cell(*image)],
        };
        let completed = evaluate(e, &formula, cells);
        insert(cells, formula, completed)
    };
    let identity = |cells: &Cells, dtype: &Type, members: &[(String, CellId)]| {
        crate::storage::bindings::row_key::fact_projections(dtype, members, &mut |id: &CellId| {
            Ok(cells[id].clone())
        })
        .unwrap()
    };

    let (days, dtype) = image(&mut e, &mut cells, &key);
    let roles = match dtype.set_node() {
        Some(crate::sets::Node::Product { fields, .. }) => fields
            .iter()
            .map(|field| (field.name.clone(), field.path.clone()))
            .collect::<Vec<_>>(),
        other => panic!("named image key: {other:?}"),
    };
    assert_eq!(
        roles,
        [
            ("country".to_owned(), vec!["left".to_owned()]),
            ("day".to_owned(), vec!["right".to_owned()])
        ]
    );
    let day_field = prepared(&mut e, &mut cells, &days, &["right"]);
    let country_field = prepared(&mut e, &mut cells, &days, &["left"]);
    let members = vec![
        ("day".to_owned(), day_field),
        ("country".to_owned(), country_field),
    ];
    // Both roles are needed, in role order; no logical cell is added.
    let before = cells.len();
    assert_eq!(
        identity(&cells, &dtype, &members),
        Some(vec![
            (1, vec!["left".to_owned()]),
            (0, vec!["right".to_owned()])
        ])
    );
    assert_eq!(cells.len(), before);
    // One stored role alone does not identify the fact.
    assert_eq!(identity(&cells, &dtype, &members[..1]), None);

    // A scalar image is identified by its identity projection.
    let (labels, scalar) = image(&mut e, &mut cells, &country);
    let label = prepared(&mut e, &mut cells, &labels, &[]);
    assert_eq!(
        identity(&cells, &scalar, &[("label".to_owned(), label)]),
        Some(vec![(0, vec![])])
    );

    // A base dimension's facts are not key values.
    assert_eq!(identity(&cells, &item, &[("day".to_owned(), day)]), None);
}

#[test]
fn a_named_role_selects_its_own_position_in_each_tuple_alternative() -> Result<()> {
    let (types, item) = setup();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let plain = value(
        &mut cells,
        &rows,
        &item,
        &types["String"],
        json!("plain"),
        false,
    );
    let x = types["String"].literal(&"x".into())?;
    let xv = value(&mut cells, &rows, &item, &x, json!("x"), false);
    let y = types["String"].literal(&"y".into())?;
    let yv = value(&mut cells, &rows, &item, &y, json!("y"), false);
    let left = product(&mut e, &mut cells, &[plain, xv], Some(&["a", "tag"]));
    let right = product(&mut e, &mut cells, &[yv, plain], Some(&["tag", "z"]));
    let flag = super::application::field(
        &mut cells,
        &rows,
        &item,
        &types["Bool"],
        "flag",
        false,
        false,
    );
    let case = CellFormula {
        operation: Operation::Case,
        inputs: [rows, flag, left, right]
            .into_iter()
            .map(CellInput::Cell)
            .collect(),
    };
    let result = evaluate(&mut e, &case, &cells);
    let chosen = insert(&mut cells, case, result);
    let (projected, result) = projection(&mut e, &mut cells, &chosen, "tag");
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("{result:?}");
    };
    assert_eq!(dtype.result, x.join(&y)?);
    let projected = insert(&mut cells, projected, result);
    let graph = sql_fixture::dimension(&cells, &projected, "tag", |_, _| {
        serde_json::from_value(
            json!({"id":0,"tag":"table","name":"facts","table":"fixture.facts",
            "identity":"id","schema":[{"name":"id","kind":"number","physical":"id"},
            {"name":"flag","kind":"boolean","physical":"flag"}]}),
        )
        .unwrap()
    })?;
    let sql = crate::sql::compile_graph(graph)?.sql;
    assert!(
        sql.contains("'x'") && sql.contains("'y'") && sql.contains(r#"AS "tag""#),
        "{sql}"
    );
    Ok(())
}
