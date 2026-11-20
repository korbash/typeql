use super::*;
use crate::formula::ExpressionKind;
use cell_operation::{Argument as Syntax, Datum, TableKey};

#[test]
fn cube_types_keep_named_roles_and_distinguish_levels_from_their_keys() {
    let (mut types, user) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let deals = domain(&mut cells, &user);
    let buyer = constant(&mut cells, &deals, &user, &user, 1);
    let seller = constant(&mut cells, &deals, &user, &user, 2);
    let amount = constant(&mut cells, &deals, &user, &types["Integer"], 4);
    let roll = |cells: &mut Cells, evaluator: &mut Evaluator, key| {
        let formula = CellFormula {
            operation: crate::storage::cell_operation::Operation::Call {
                method: crate::storage::cell_operation::Method::Cube,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(key)],
        };
        let result = evaluate(evaluator, &formula, cells);
        insert(cells, formula, result)
    };
    let buyer_rolled = roll(&mut cells, &mut evaluator, buyer.clone());
    let seller_rolled = roll(&mut cells, &mut evaluator, seller.clone());
    let alias_formula = CellFormula {
        operation: crate::storage::cell_operation::Operation::NamedValue {
            key: crate::storage::CellNameKey::object("demo", "alias"),
            condition: None,
        },
        inputs: vec![CellInput::Cell(buyer_rolled.clone())],
    };
    let alias_value = evaluate(&mut evaluator, &alias_formula, &cells);
    let alias = insert(&mut cells, alias_formula, alias_value);
    let aggregate = |cells: &mut Cells, evaluator: &mut Evaluator, method, first, second, named| {
        let roles = if named {
            [
                TableKey::Name("buyer".into()),
                TableKey::Name("seller".into()),
            ]
        } else {
            [TableKey::Index(1), TableKey::Index(2)]
        };
        let keys = roles
            .into_iter()
            .enumerate()
            .map(|(index, role)| (role, Syntax::Input(index + 1)))
            .collect();
        let formula = CellFormula {
            operation: Operation::Call {
                method: Method::from_name(method).unwrap(),
                arguments: vec![Syntax::Table(
                    [(TableKey::Name("by".into()), Syntax::Table(keys))].into(),
                )],
            },
            inputs: vec![amount.clone(), first, second]
                .into_iter()
                .map(CellInput::Cell)
                .collect(),
        };
        let result = evaluate(evaluator, &formula, cells);
        result.validate_inputs(&formula).unwrap();
        insert(cells, formula, result)
    };
    let total = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        buyer_rolled.clone(),
        seller_rolled.clone(),
        true,
    );
    let average = aggregate(
        &mut cells,
        &mut evaluator,
        "avg",
        seller_rolled.clone(),
        buyer_rolled.clone(),
        true,
    );
    let aliased = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        alias,
        seller_rolled.clone(),
        true,
    );
    let partial = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        buyer.clone(),
        seller_rolled.clone(),
        true,
    );
    let other_partial = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        buyer_rolled.clone(),
        seller.clone(),
        true,
    );
    let detail = aggregate(&mut cells, &mut evaluator, "sum", buyer, seller, false);
    let keys = [
        user.union(&types["String"]).unwrap(),
        types["String"].union(&user).unwrap(),
    ]
    .map(|dtype| {
        let key = constant(&mut cells, &deals, &user, &dtype, 3);
        roll(&mut cells, &mut evaluator, key)
    });
    let typed = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        buyer_rolled.clone(),
        keys[0].clone(),
        true,
    );
    let commuted = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        buyer_rolled.clone(),
        keys[1].clone(),
        true,
    );
    let role_type_changed = aggregate(
        &mut cells,
        &mut evaluator,
        "sum",
        keys[0].clone(),
        buyer_rolled.clone(),
        true,
    );
    let cube_domain = |cells: &Cells, cell: &CellId| {
        let StaticType::Metric(dtype) = &cells[cell].1.r#type else {
            panic!("{:?}", cells[cell]);
        };
        dtype.domain.clone()
    };
    let schema = cube_domain(&cells, &total);
    let Type::Cube(cube) = &schema else {
        panic!("expected cube");
    };
    assert_eq!(
        cube.roles.keys().map(String::as_str).collect::<Vec<_>>(),
        vec!["buyer", "seller"]
    );
    for axis in cube.roles.values() {
        assert!(axis.rolled);
        assert_eq!(axis.dtype.hash().unwrap(), user.hash().unwrap());
    }
    assert_eq!(
        schema.hash().unwrap(),
        cube_domain(&cells, &average).hash().unwrap()
    );
    assert_eq!(
        schema.hash().unwrap(),
        cube_domain(&cells, &aliased).hash().unwrap()
    );
    assert_ne!(
        schema.hash().unwrap(),
        cube_domain(&cells, &typed).hash().unwrap()
    );
    assert_eq!(
        cube_domain(&cells, &typed).hash().unwrap(),
        cube_domain(&cells, &commuted).hash().unwrap()
    );
    assert_ne!(
        cube_domain(&cells, &typed).hash().unwrap(),
        cube_domain(&cells, &role_type_changed).hash().unwrap()
    );
    assert_ne!(
        cube_domain(&cells, &partial).hash().unwrap(),
        cube_domain(&cells, &other_partial).hash().unwrap()
    );
    let cube_key = schema.clone();
    for other in [&user, &cube_domain(&cells, &detail), &types["Unit"]] {
        let key = other.clone();
        assert!(cube_key.disjoint(&key).unwrap());
    }

    let project = |cells: &mut Cells, evaluator: &mut Evaluator, operation, input: &CellId| {
        let formula = CellFormula {
            operation,
            inputs: vec![CellInput::Cell(input.clone())],
        };
        let result = evaluate(evaluator, &formula, cells);
        result.validate_inputs(&formula).unwrap();
        insert(cells, formula, result)
    };
    let population = CellFormula {
        operation: crate::storage::cell_operation::Operation::CubePopulation(
            crate::storage::cell_operation::Argument::Table(
                [
                    (
                        crate::storage::cell_operation::TableKey::Name("seller".into()),
                        crate::storage::cell_operation::Argument::Input(1),
                    ),
                    (
                        crate::storage::cell_operation::TableKey::Name("buyer".into()),
                        crate::storage::cell_operation::Argument::Input(0),
                    ),
                ]
                .into(),
            ),
        ),
        inputs: vec![
            CellInput::Cell(buyer_rolled),
            CellInput::Cell(seller_rolled),
        ],
    };
    let population_value = evaluate(&mut evaluator, &population, &cells);
    population_value.validate_inputs(&population).unwrap();
    let rows = insert(&mut cells, population, population_value);
    let buyer_axis = project(
        &mut cells,
        &mut evaluator,
        Operation::CubeAxis("buyer".into()),
        &rows,
    );
    let seller_axis = project(
        &mut cells,
        &mut evaluator,
        Operation::CubeAxis("seller".into()),
        &rows,
    );
    let row_level = project(&mut cells, &mut evaluator, Operation::CubeLevel, &rows);
    assert_ne!(buyer_axis, seller_axis);
    let (Value::Metric(plan), StaticType::Metric(dtype)) =
        (&cells[&buyer_axis].1.value, &cells[&buyer_axis].1.r#type)
    else {
        panic!("{:?}", cells[&buyer_axis]);
    };
    assert!(plan.properties.nullable);
    assert_eq!(dtype.domain.hash().unwrap(), schema.hash().unwrap());
    let Value::Metric(row_level_plan) = &cells[&row_level].1.value else {
        panic!("expected level projection");
    };
    assert!(!row_level_plan.properties.nullable);
    assert!(
        matches!(&cells[&row_level].1.r#type, StaticType::Metric(dtype)
        if matches!(&dtype.result, Type::CubeLevel(Some(roles)) if roles.len()==2 && roles.values().all(|rolled| *rolled)))
    );
    let level_member = CellFormula {
        operation: crate::storage::cell_operation::Operation::Member(
            crate::storage::cell_operation::Member::default(),
        ),
        inputs: vec![CellInput::Cell(rows.clone()), CellInput::Cell(row_level)],
    };
    let level_value = evaluate(&mut evaluator, &level_member, &cells);
    let level_member = insert(&mut cells, level_member, level_value);
    let buyer_level = project(
        &mut cells,
        &mut evaluator,
        Operation::CubeLevelOnKeys(["buyer".into()].into()),
        &total,
    );
    let total_level = project(
        &mut cells,
        &mut evaluator,
        Operation::CubeLevelOnKeys(Default::default()),
        &total,
    );
    assert_eq!(
        cube_domain(&cells, &buyer_level).hash().unwrap(),
        user.hash().unwrap()
    );
    assert_eq!(
        cube_domain(&cells, &total_level).hash().unwrap(),
        types["Unit"].hash().unwrap()
    );
    let compile = |id: &CellId| {
        let graph = sql_fixture::dimension(&cells, id, "fact", |_, _| {
            serde_json::from_value::<crate::model::Plan>(json!({
                "id":0,"tag":"values","name":"empty_deals","schema":[],"rows":[]
            }))
            .unwrap()
        })
        .unwrap();
        let result = crate::sql::compile_graph(graph).unwrap();
        result.sql
    };
    let population_sql = compile(&rows);
    assert!(
        population_sql.contains("COUNT(1)") && population_sql.contains("GROUPING("),
        "{population_sql}"
    );
    let level_sql = compile(&total_level);
    assert!(
        level_sql.contains(" = 1") && level_sql.contains("GROUPING("),
        "{level_sql}"
    );
    let level_projection_sql = compile(&level_member);
    for part in [
        "ARRAY_CONSTRUCT_COMPACT(",
        "GROUPING(",
        "'buyer'",
        "'seller'",
    ] {
        assert!(
            level_projection_sql.contains(part),
            "{level_projection_sql}"
        );
    }
}
#[test]
fn saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_pair_inputs() {
    let (mut types, item) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let amount = constant(&mut cells, &domain, &item, &types["Integer"], 4);
    let key = constant(&mut cells, &domain, &item, &item, 0);
    let nullable_key = {
        let (mut formula, mut completed) = cells[&key].clone();
        formula.operation = Operation::Fixture(
            "aggregate test".into(),
            Datum::from(json!({"nullable-key":true})),
        );
        let StaticType::Metric(dtype) = &mut completed.r#type else {
            panic!("metric")
        };
        let key = dtype.result.clone();
        let null = evaluator.builtins["Null"].clone();
        let union = key.union(&null).unwrap();
        dtype.result = union.clone();
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.properties.nullable = true;
        let completed = Completed::new(completed.value, completed.r#type).unwrap();
        insert(&mut cells, formula, completed)
    };
    let call = |receiver: &CellId, keys: &[CellId], method: &str| CellFormula {
        operation: Operation::Call {
            method: Method::from_name(method).unwrap(),
            arguments: vec![Syntax::Table(
                [(
                    TableKey::Name("by".into()),
                    Syntax::Table(
                        (1..=keys.len())
                            .map(|i| (TableKey::Index(i), Syntax::Input(i)))
                            .collect(),
                    ),
                )]
                .into(),
            )],
        },
        inputs: std::iter::once(receiver.clone())
            .chain(keys.iter().cloned())
            .map(CellInput::Cell)
            .collect(),
    };
    let formula = call(&amount, std::slice::from_ref(&nullable_key), "sum");
    let result = evaluate(&mut evaluator, &formula, &cells);
    let StaticType::Metric(dtype) = &result.r#type else {
        panic!("{result:?}")
    };
    assert_eq!(
        dtype.domain.hash().unwrap(),
        item.hash().unwrap(),
        "population cannot narrow a User key domain"
    );
    let integer = types["Integer"].clone();
    let null = evaluator.builtins["Null"].clone();
    let result_type = integer.union(&null).unwrap();
    assert_eq!(
        dtype.result.hash().unwrap(),
        result_type.clone().hash().unwrap()
    );
    let Value::Metric(plan) = &result.value else {
        panic!("metric")
    };
    let Source::Group { input, dimensions } = &plan.source else {
        panic!("group")
    };
    assert_eq!(dimensions.len(), 1);
    assert!(
        matches!(input.as_ref(),Source::Filter{input,predicate:Expr::Node(node)} if matches!(input.as_ref(),Source::Input(id) if id==&amount) && matches!(node.as_ref(),Expression { meta, kind: ExpressionKind::NullCheck {value:Expr::Input(id)} } if meta.negated==Some(true) && id==&nullable_key))
    );
    result.validate_inputs(&formula).unwrap();
    let other = constant(&mut cells, &domain, &item, &types["String"], 0);
    let two = call(&amount, &[nullable_key.clone(), other.clone()], "sum");
    let two_result = evaluate(&mut evaluator, &two, &cells);
    let StaticType::Metric(dtype) = &two_result.r#type else {
        panic!("{two_result:?}")
    };
    let domain_type = dtype.domain.clone();
    let Some(crate::sets::Node::Product { left, right, .. }) = domain_type.set_node() else {
        panic!("product")
    };
    assert_eq!(left.hash().unwrap(), item.hash().unwrap());
    assert_eq!(right.hash().unwrap(), types["String"].hash().unwrap());
    let pair = CellFormula {
        operation: crate::storage::cell_operation::Operation::Product {
            pair: true,
            named: false,
            fields: vec![
                crate::storage::cell_operation::Component {
                    name: None,
                    value: crate::storage::cell_operation::Argument::Input(0),
                },
                crate::storage::cell_operation::Component {
                    name: None,
                    value: crate::storage::cell_operation::Argument::Input(1),
                },
            ],
        },
        inputs: vec![
            CellInput::Cell(nullable_key.clone()),
            CellInput::Cell(other.clone()),
        ],
    };
    let pair_result = evaluate(&mut evaluator, &pair, &cells);
    let pair = insert(&mut cells, pair, pair_result);
    let paired = call(&amount, std::slice::from_ref(&pair), "sum");
    let paired_result = evaluate(&mut evaluator, &paired, &cells);
    paired_result.validate_inputs(&paired).unwrap();
    assert_eq!(paired_result.type_hash, two_result.type_hash);
    let Value::Metric(plan) = &paired_result.value else {
        panic!("{paired_result:?}")
    };
    let Source::Group { dimensions, .. } = &plan.source else {
        panic!("group")
    };
    assert!(matches!(&dimensions[0],Expr::PairElement{input,index:0} if input==&pair));
    assert!(matches!(&dimensions[1],Expr::PairElement{input,index:1} if input==&pair));
    assert_eq!(
        paired.inputs,
        vec![CellInput::Cell(amount.clone()), CellInput::Cell(pair)]
    );
    // Different source predicates retain different exact formula/source plans
    // while the aggregate's static key/result types remain identical.
    let filtered = {
        let (mut f, mut c) = cells[&amount].clone();
        f.operation = Operation::Fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":true})),
        );
        let Value::Metric(plan) = &mut c.value else {
            panic!("metric")
        };
        plan.source = Source::Filter {
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: json!(false),
                },
            })),
        };
        let c = Completed::new(c.value, c.r#type).unwrap();
        insert(&mut cells, f, c)
    };
    let filtered_key = {
        let (mut f, mut c) = cells[&nullable_key].clone();
        f.inputs = vec![CellInput::Cell(filtered.clone())];
        f.operation = Operation::Fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered-key":true})),
        );
        let Value::Metric(plan) = &mut c.value else {
            panic!("metric")
        };
        plan.source = Source::Input(filtered.clone());
        let c = Completed::new(c.value, c.r#type).unwrap();
        insert(&mut cells, f, c)
    };
    let filtered_formula = call(&filtered, std::slice::from_ref(&filtered_key), "sum");
    let filtered_result = evaluate(&mut evaluator, &filtered_formula, &cells);
    assert_eq!(filtered_result.type_hash, result.type_hash);
    assert_ne!(filtered_formula.id().unwrap(), formula.id().unwrap());
    let Value::Metric(plan) = &filtered_result.value else {
        panic!("metric")
    };
    let resolved =
        crate::semantic_plan::values::resolve_source(&plan.source, &filtered_formula, |id| {
            Ok(cells[id].clone())
        })
        .unwrap();
    assert!(
        matches!(resolved,Source::Group{input,..} if matches!(input.as_ref(),Source::Filter{input,..} if matches!(input.as_ref(),Source::Filter{..})))
    );
    let changed = constant(&mut cells, &domain, &item, &types["Integer"], 8);
    let changed_formula = call(&changed, std::slice::from_ref(&nullable_key), "sum");
    let changed_result = evaluate(&mut evaluator, &changed_formula, &cells);
    assert_eq!(changed_result.type_hash, result.type_hash);
    assert_ne!(changed_formula.id().unwrap(), formula.id().unwrap());
    let repeated = evaluate(&mut evaluator, &formula, &cells);
    assert_eq!(
        crate::storage::canonical_key(&result).unwrap(),
        crate::storage::canonical_key(&repeated).unwrap()
    );
}

#[test]
fn saved_aggregate_family_empty_keys_fact_count_and_original_error_repair() {
    let (mut types, item) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let integer = value(
        &mut cells,
        &domain,
        &item,
        &types["Integer"],
        json!(0),
        false,
    );
    let boolean = value(
        &mut cells,
        &domain,
        &item,
        &types["Bool"],
        json!(false),
        false,
    );
    let string = value(
        &mut cells,
        &domain,
        &item,
        &types["String"],
        json!(""),
        false,
    );
    let call = |receiver: &CellId, method: &str, arguments: Vec<Syntax>| CellFormula {
        operation: Operation::Call {
            method: Method::from_name(method).unwrap(),
            arguments,
        },
        inputs: vec![CellInput::Cell(receiver.clone())],
    };
    for (receiver, method, expected) in [
        (&integer, "sum", "Integer"),
        (&integer, "avg", "Number"),
        (&integer, "min", "Integer"),
        (&integer, "max", "Integer"),
        (&integer, "count", "Integer"),
        (&integer, "uniq", "Integer"),
        (&boolean, "sum", "Number"),
        (&string, "min", "String"),
        (&domain, "count", "Integer"),
    ] {
        for args in [
            vec![],
            vec![Syntax::NULL],
            vec![Syntax::Table(Default::default())],
        ] {
            let formula = call(receiver, method, args);
            let completed = evaluate(&mut evaluator, &formula, &cells);
            completed.validate_inputs(&formula).unwrap();
            let StaticType::Metric(dtype) = &completed.r#type else {
                panic!("{method} {expected:?}: {completed:?}")
            };
            assert_eq!(dtype.domain.hash().unwrap(), types["Unit"].hash().unwrap());
            let wanted = types[expected].clone();
            let null = evaluator.builtins["Null"].clone();
            let wanted = wanted.union(&null).unwrap();
            assert_eq!(dtype.result.hash().unwrap(), wanted.clone().hash().unwrap());
            let Value::Metric(plan) = completed.value else {
                panic!("metric")
            };
            let Expr::Node(node) = plan.expression else {
                panic!("aggregate")
            };
            let Expression {
                kind:
                    ExpressionKind::Aggregate {
                        metric,
                        dimensions,
                        name,
                        ..
                    },
                ..
            } = *node
            else {
                panic!("aggregate")
            };
            assert_eq!(
                name,
                crate::formula::Aggregate::from_method(Method::from_name(method).unwrap()).unwrap()
            );
            assert!(dimensions.is_empty());
            if receiver == &domain {
                assert!(
                    matches!(metric,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::Literal {value,..}, .. } if value==&json!(1)))
                );
            } else {
                assert!(
                    matches!(metric,Expr::Input(id) if id==*receiver),
                    "count is not distinct and preserves its metric input"
                );
            }
        }
    }
    let wrong = call(&string, "sum", vec![]);
    let error = evaluate(&mut evaluator, &wrong, &cells);
    assert!(
        matches!(&error.value,Value::Error(cause) if cause.as_str()=="sum requires a numeric metric")
    );
    let primary = insert(&mut cells, wrong.clone(), error.clone());
    let dependent = call(&primary, "avg", vec![]);
    let failed = evaluate(&mut evaluator, &dependent, &cells);
    assert_eq!(
        crate::storage::canonical_key(&failed.value).unwrap(),
        crate::storage::canonical_key(&error.value).unwrap()
    );
    let repaired = CellFormula {
        inputs: vec![CellInput::Cell(integer.clone())],
        ..wrong
    };
    assert!(matches!(
        evaluate(&mut evaluator, &repaired, &cells).value,
        Value::Metric(_)
    ));
    for bad in [
        vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
            kind: crate::semantic_plan::LiteralKind::Number,
            value: cell_operation::Datum::Integer(1),
        })],
        vec![cell_operation::Argument::Table(
            [(
                cell_operation::TableKey::Name("by".into()),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: cell_operation::Datum::Integer(0),
                }),
            )]
            .into(),
        )],
        vec![cell_operation::Argument::Table(
            [(
                cell_operation::TableKey::Name("by".into()),
                cell_operation::Argument::Table(
                    [(
                        cell_operation::TableKey::Name("bad".into()),
                        cell_operation::Argument::Input(0),
                    )]
                    .into(),
                ),
            )]
            .into(),
        )],
    ] {
        assert!(matches!(
            evaluate(&mut evaluator, &call(&integer, "count", bad), &cells).value,
            Value::Error(_)
        ));
    }
    let foreign = insert(
        &mut cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Fixture(
                "test-other-domain".into(),
                crate::storage::cell_operation::Datum::Null,
            ),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(types["String"].clone()),
                source: Some(Source::Nominal {
                    domain: types["String"].clone(),
                }),
            },
            StaticType::Set(types["String"].clone()),
        )
        .unwrap(),
    );
    let key = constant(&mut cells, &foreign, &types["String"], &types["String"], 0);
    let mismatch = CellFormula {
        inputs: vec![CellInput::Cell(integer), CellInput::Cell(key)],
        operation: Operation::Call {
            method: Method::Sum,
            arguments: vec![Syntax::Table(
                [(TableKey::Name("by".into()), Syntax::Input(1))].into(),
            )],
        },
    };
    assert!(
        matches!(evaluate(&mut evaluator,&mismatch,&cells).value,Value::Error(cause) if cause.as_str()=="aggregation dimension must be derived from the metric source")
    );
}

fn value(
    cells: &mut Cells,
    domain: &CellId,
    domain_type: &Type,
    returns: &Type,
    literal: Json,
    nullable: bool,
) -> CellId {
    let expression = Expr::Node(Box::new(if literal.is_null() {
        Expression {
            meta: Default::default(),
            kind: ExpressionKind::Null {},
        }
    } else {
        Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: literal.clone(),
            },
        }
    }));
    insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Fixture(
                "typed-value".into(),
                crate::storage::cell_operation::Datum::from(
                    json!({"value":literal,"type":returns}),
                ),
            ),
            inputs: vec![CellInput::Cell(domain.clone())],
        },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(domain.clone()),

                expression,
                properties: Properties {
                    nullable,
                    unused: false,
                    unused_origins: None,
                },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: domain_type.clone(),
                result: returns.clone(),
            }),
        )
        .unwrap(),
    )
}

#[test]
fn saved_aggregate_nullable_values_empty_key_domain_and_nonnull_false_zero_empty_string() {
    let (mut types, item) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let integer = types["Integer"].clone();
    let null = evaluator.builtins["Null"].clone();
    let nullable = integer.union(&null).unwrap();
    let nullable = nullable.clone();
    let amount = value(&mut cells, &domain, &item, &nullable, json!(null), true);
    let call = |method: &str, key: Option<&CellId>| CellFormula {
        operation: Operation::Call {
            method: Method::from_name(method).unwrap(),
            arguments: if key.is_some() {
                vec![Syntax::Table(
                    [(TableKey::Name("by".into()), Syntax::Input(1))].into(),
                )]
            } else {
                vec![]
            },
        },
        inputs: std::iter::once(amount.clone())
            .chain(key.cloned())
            .map(CellInput::Cell)
            .collect(),
    };
    for (method, expected) in [
        ("sum", "Integer"),
        ("avg", "Number"),
        ("min", "Integer"),
        ("max", "Integer"),
        ("count", "Integer"),
        ("uniq", "Integer"),
    ] {
        let result = evaluate(&mut evaluator, &call(method, None), &cells);
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        let Value::Metric(plan) = &result.value else {
            panic!("metric")
        };
        assert!(plan.properties.nullable);
        let wanted = types[expected].clone();
        let wanted = wanted.union(&null).unwrap();
        let wanted = wanted.clone();
        assert_eq!(dtype.result.hash().unwrap(), wanted.hash().unwrap());
    }
    let missing = value(
        &mut cells,
        &domain,
        &item,
        &types["Null"],
        json!(null),
        true,
    );
    let empty = evaluate(&mut evaluator, &call("count", Some(&missing)), &cells);
    let StaticType::Metric(dtype) = empty.r#type else {
        panic!("metric")
    };
    let key = dtype.domain.clone();
    assert!(
        key.is_empty().unwrap(),
        "all-null key creates no group domain"
    );
    for (literal, kind) in [
        (json!(false), "Bool"),
        (json!(0), "Integer"),
        (json!(""), "String"),
    ] {
        let key = value(&mut cells, &domain, &item, &types[kind], literal, false);
        let result = evaluate(&mut evaluator, &call("count", Some(&key)), &cells);
        let Value::Metric(plan) = result.value else {
            panic!("metric")
        };
        assert!(
            matches!(plan.source,Source::Group{input,..} if matches!(input.as_ref(),Source::Input(_))),
            "false, zero and empty string do not get null filters"
        );
    }
    let by_dimension = call("count", Some(&domain));
    let result = evaluate(&mut evaluator, &by_dimension, &cells);
    let StaticType::Metric(dtype) = result.r#type else {
        panic!("metric")
    };
    assert_eq!(dtype.domain.hash().unwrap(), item.hash().unwrap());
}

#[test]
fn saved_aggregate_duration_rules_reuse_temporal_typing() {
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind};
    let (mut types, item) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(BaseIdentity::Builtin(BuiltinKind::Unit)),
    );
    types.insert(
        "Duration".into(),
        Type::Base(BaseIdentity::Builtin(BuiltinKind::Duration)),
    );
    types.insert(
        "CalendarDuration".into(),
        Type::Base(BaseIdentity::Builtin(BuiltinKind::CalendarDuration)),
    );
    for name in [
        "Weeks", "Days", "Hours", "Minutes", "Seconds", "Years", "Quarters", "Months",
    ] {
        types.insert(name.into(), types["Time"].clone());
    }
    let duration = types["Duration"].clone();
    let calendar = types["CalendarDuration"].clone();
    for (name, parent, temporal, unit, step) in [
        ("Days", duration, "duration", "day", 86400.),
        ("Months", calendar, "calendar", "month", 1.),
    ] {
        let predicate =
            crate::sets::Predicate::from_syntax(None, Some(temporal), Some(unit), Some(step))
                .unwrap();
        types.insert(name.into(), Type::refined(parent, predicate));
    }
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    for (input, method, expected) in [
        ("Days", "sum", "Days"),
        ("Days", "avg", "Duration"),
        ("Months", "sum", "Months"),
        ("Months", "avg", "Number"),
    ] {
        let amount = value(&mut cells, &domain, &item, &types[input], json!(2), false);
        let formula = CellFormula {
            operation: crate::storage::cell_operation::Operation::Call {
                method: crate::storage::cell_operation::Method::from_name(method).unwrap(),
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(amount)],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(dtype) = result.r#type else {
            panic!("{input}:{method} {result:?}")
        };
        let wanted = types[expected].clone();
        let null = evaluator.builtins["Null"].clone();
        let wanted = wanted.union(&null).unwrap();
        assert_eq!(
            dtype.result.hash().unwrap(),
            wanted.clone().hash().unwrap(),
            "{input}:{method}"
        );
    }
}

#[test]
fn aggregate_presentation_preserves_pre_group_filters_pair_keys_and_fact_counts() {
    let (mut types, item) = setup();
    types.insert(
        "Unit".into(),
        Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
            crate::semantic_plan::identity::BuiltinKind::Unit,
        )),
    );
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let null = evaluator.builtins["Null"].clone();
    let string = types["String"].clone();
    let nullable = string.union(&null).unwrap();
    let nullable = nullable.clone();
    let field = |cells: &mut Cells, name: &str, dtype: &Type, nullable: bool| {
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: Source::Input(domain.clone()),
                name: name.into(),
            },
        }));
        insert(
            cells,
            CellFormula {
                operation: crate::storage::cell_operation::Operation::Fixture(
                    "field-fixture".into(),
                    crate::storage::cell_operation::Datum::from(json!({"field":name,"type":dtype})),
                ),
                inputs: vec![CellInput::Cell(domain.clone())],
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),

                    expression,
                    properties: Properties {
                        nullable,
                        unused: false,
                        unused_origins: None,
                    },
                    unique: false,
                }),
                StaticType::Metric(MetricType {
                    domain: item.clone(),
                    result: dtype.clone(),
                }),
            )
            .unwrap(),
        )
    };
    let amount = field(&mut cells, "amount", &types["Integer"], false);
    let key = field(&mut cells, "buyer", &nullable, true);
    let flag = field(&mut cells, "flag", &types["Bool"], false);
    let pair = CellFormula {
        operation: crate::storage::cell_operation::Operation::Product {
            pair: true,
            named: false,
            fields: vec![
                crate::storage::cell_operation::Component {
                    name: None,
                    value: crate::storage::cell_operation::Argument::Input(0),
                },
                crate::storage::cell_operation::Component {
                    name: None,
                    value: crate::storage::cell_operation::Argument::Input(1),
                },
            ],
        },
        inputs: vec![CellInput::Cell(key.clone()), CellInput::Cell(flag)],
    };
    let pair_result = evaluate(&mut evaluator, &pair, &cells);
    let pair = insert(&mut cells, pair, pair_result);
    let compile = |cells: &Cells, id: &CellId| {
        let graph=sql_fixture::dimension(&cells, id, "total",|_,_|serde_json::from_value::<crate::model::Plan>(json!({"id":0,"tag":"table","name":"facts","table":"db.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":"db.facts","column":"id"}},{"name":"amount","kind":"number","physical":{"table":"db.facts","column":"amount"}},{"name":"buyer","kind":"string","nullable":true,"physical":{"table":"db.facts","column":"buyer"}},{"name":"flag","kind":"boolean","physical":{"table":"db.facts","column":"flag"}}]})).unwrap()).unwrap();
        crate::sql::compile_graph(graph).unwrap().sql
    };
    for (receiver, method, wanted) in [
        (&amount, "sum", "SUM("),
        (&amount, "count", "COUNT("),
        (&amount, "uniq", "COUNT(DISTINCT "),
        (&domain, "count", "COUNT(1)"),
    ] {
        let formula = CellFormula {
            operation: crate::storage::cell_operation::Operation::Call {
                method: crate::storage::cell_operation::Method::from_name(method).unwrap(),
                arguments: vec![crate::storage::cell_operation::Argument::Table(
                    [(
                        crate::storage::cell_operation::TableKey::Name("by".into()),
                        crate::storage::cell_operation::Argument::Input(1),
                    )]
                    .into(),
                )],
            },
            inputs: vec![
                CellInput::Cell(receiver.clone()),
                CellInput::Cell(pair.clone()),
            ],
        };
        let completed = evaluate(&mut evaluator, &formula, &cells);
        let cell = insert(&mut cells, formula, completed);
        let sql = compile(&cells, &cell);
        assert!(sql.contains(wanted), "{sql}");
        assert!(
            sql.contains("WHERE") && sql.contains("IS NOT NULL") && sql.contains("GROUP BY"),
            "{sql}"
        );
        if method != "uniq" {
            assert!(
                !sql.contains("SUM(DISTINCT") && !sql.contains("COUNT(DISTINCT"),
                "{sql}"
            );
        }
        let repeated = compile(&cells, &cell);
        assert_eq!(sql, repeated);
    }
    let filtered = {
        let (mut formula, mut completed) = cells[&amount].clone();
        formula.operation = Operation::Fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":"amount"})),
        );
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.source = Source::Filter {
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: json!(false),
                },
            })),
        };
        insert(&mut cells, formula, completed)
    };
    let filtered_key = {
        let (mut formula, mut completed) = cells[&key].clone();
        formula.inputs.push(CellInput::Cell(filtered.clone()));
        formula.operation = Operation::Fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":"buyer"})),
        );
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.source = Source::Input(filtered.clone());
        insert(&mut cells, formula, completed)
    };
    let formula = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Sum,
            arguments: vec![crate::storage::cell_operation::Argument::Table(
                [(
                    crate::storage::cell_operation::TableKey::Name("by".into()),
                    crate::storage::cell_operation::Argument::Input(1),
                )]
                .into(),
            )],
        },
        inputs: vec![CellInput::Cell(filtered), CellInput::Cell(filtered_key)],
    };
    let completed = evaluate(&mut evaluator, &formula, &cells);
    let cell = insert(&mut cells, formula, completed);
    let sql = compile(&cells, &cell);
    assert!(
        sql.contains("WHERE") && sql.contains("FALSE") && sql.contains("IS NOT NULL"),
        "source predicate and key filter must both precede grouping: {sql}"
    );
}
