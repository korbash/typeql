use super::*;
use crate::formula::ExpressionKind;
use cell_operation::{Argument as Syntax, Datum, TableKey};

#[test]
fn saved_aggregates_have_key_domains_pre_group_null_filters_and_direct_tuple_inputs() {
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
        formula.operation = Operation::fixture(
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
    let call = |receiver: &CellId, key: &CellId, method: &str| CellFormula {
        operation: Operation::Call {
            method: Method::from_name(method).unwrap(),
            arguments: vec![Syntax::Table(
                [(TableKey::Name("by".into()), Syntax::Input(1))].into(),
            )],
        },
        inputs: vec![CellInput::Cell(*receiver), CellInput::Cell(*key)],
    };
    let formula = call(&amount, &nullable_key, "sum");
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
    let Source::Group { input, group_key } = &plan.source else {
        panic!("group")
    };
    assert!(matches!(group_key, Some(Expr::Input(id)) if id == &nullable_key));
    assert!(
        matches!(input.as_ref(),Source::Filter{input,predicate:Expr::Node(node),..} if matches!(input.as_ref(),Source::Input(id) if id==&amount) && matches!(node.as_ref(),Expression { meta, kind: ExpressionKind::NullCheck {value:Expr::Input(id)} } if meta.negated && id==&nullable_key))
    );
    result.validate_inputs(&formula).unwrap();
    let other = constant(&mut cells, &domain, &item, &types["String"], 0);
    let tuple = CellFormula {
        operation: crate::storage::cell_operation::Operation::Product {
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
    let tuple_result = evaluate(&mut evaluator, &tuple, &cells);
    let tuple = insert(&mut cells, tuple, tuple_result);
    let two = call(&amount, &tuple, "sum");
    let two_result = evaluate(&mut evaluator, &two, &cells);
    let StaticType::Metric(dtype) = &two_result.r#type else {
        panic!("{two_result:?}")
    };
    let domain_type = dtype.domain.clone();
    let Some(crate::sets::Node::Product { fields }) = domain_type.logical_node() else {
        panic!("product")
    };
    assert_eq!(
        fields[0].dtype.hash().unwrap(),
        item.union(&null).unwrap().hash().unwrap()
    );
    assert_eq!(fields[1].dtype.hash().unwrap(), types["String"].hash().unwrap());
    let Value::Metric(plan) = &two_result.value else {
        panic!("{two_result:?}");
    };
    assert!(matches!(&plan.source, Source::Group { input, group_key }
        if matches!(input.as_ref(), Source::Input(id) if id == &amount)
            && matches!(group_key, Some(Expr::Input(id)) if id == &tuple)));
    // Different source predicates retain different exact formula/source plans
    // while the aggregate's static key/result types remain identical.
    let filtered = {
        let (mut f, mut c) = cells[&amount].clone();
        f.operation = Operation::fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":true})),
        );
        let Value::Metric(plan) = &mut c.value else {
            panic!("metric")
        };
        plan.source = Source::Filter {
            proof: None,
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: false.into(),
                },
            })),
        };
        let c = Completed::new(c.value, c.r#type).unwrap();
        insert(&mut cells, f, c)
    };
    let filtered_key = {
        let (mut f, mut c) = cells[&nullable_key].clone();
        f.inputs = vec![CellInput::Cell(filtered.clone())];
        f.operation = Operation::fixture(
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
    let filtered_formula = call(&filtered, &filtered_key, "sum");
    let filtered_result = evaluate(&mut evaluator, &filtered_formula, &cells);
    assert_eq!(filtered_result.type_hash, result.type_hash);
    assert_ne!(filtered_formula.id().unwrap(), formula.id().unwrap());
    let Value::Metric(plan) = &filtered_result.value else {
        panic!("metric")
    };
    let resolved = crate::semantic_plan::values::resolve_source(
        &plan.source,
        &filtered_formula,
        |id: &CellId| Ok(cells[id].clone()),
    )
    .unwrap();
    assert!(
        matches!(resolved,Source::Group{input,..} if matches!(input.as_ref(),Source::Filter{input,..} if matches!(input.as_ref(),Source::Filter{..})))
    );
    let changed = constant(&mut cells, &domain, &item, &types["Integer"], 8);
    let changed_formula = call(&changed, &nullable_key, "sum");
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
                        group_key,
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
            assert!(group_key.is_none());
            if receiver == &domain {
                assert!(
                    matches!(metric,Expr::Node(node) if matches!(node.as_ref(),Expression { kind: ExpressionKind::Literal {value,..}, .. } if value==&1.into()))
                );
            } else {
                assert!(
                    matches!(metric,Expr::Input(id) if id==*receiver),
                    "count is not distinct and preserves its metric input"
                );
            }
        }
    }
    for method in ["sum", "avg"] {
        let error = evaluate(&mut evaluator, &call(&boolean, method, vec![]), &cells);
        let Value::Error(cause) = &error.value else {
            panic!("{method} over Bool: {error:?}")
        };
        assert_eq!(
            cause.as_str(),
            format!("{method} requires a numeric metric; to count true values use count over a filter: D:filter(predicate):count()")
        );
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
        vec![cell_operation::Argument::Scalar(
            cell_operation::Datum::Integer(1),
        )],
        vec![cell_operation::Argument::Table(
            [(
                cell_operation::TableKey::Name("by".into()),
                cell_operation::Argument::Scalar(cell_operation::Datum::Integer(0)),
            )]
            .into(),
        )],
        vec![cell_operation::Argument::Table(
            [(
                cell_operation::TableKey::Name("by".into()),
                cell_operation::Argument::Table(
                    [(
                        cell_operation::TableKey::Index(1),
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
            operation: crate::storage::cell_operation::Operation::fixture(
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
        matches!(evaluate(&mut evaluator,&mismatch,&cells).value,Value::Error(cause) if cause.as_str()=="aggregation key must be derived from the metric source; derive the key from the aggregated dimension")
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
                value: literal.clone().into(),
            },
        }
    }));
    insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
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
                properties: Properties { nullable },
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
    assert!(matches!(result.value, Value::Error(cause)
        if cause.as_str() == "aggregation by requires a scalar key metric"));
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
fn aggregate_presentation_preserves_pre_group_filters_and_fact_counts() {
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
                operation: crate::storage::cell_operation::Operation::fixture(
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
                    properties: Properties { nullable },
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
    let compile = |cells: &Cells, id: &CellId| {
        let graph=sql_fixture::dimension(&cells, id, "total",|_,_|serde_json::from_value::<sql_fixture::Relation>(json!({"id":0,"tag":"table","name":"facts","table":"db.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":"id"},{"name":"amount","kind":"number","physical":"amount"},{"name":"buyer","kind":"string","nullable":true,"physical":"buyer"},{"name":"flag","kind":"boolean","physical":"flag"}]})).unwrap()).unwrap();
        graph.sql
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
                    [(TableKey::Name("by".into()), Syntax::Input(1))].into(),
                )],
            },
            inputs: vec![CellInput::Cell(receiver.clone()), CellInput::Cell(key)],
        };
        let completed = evaluate(&mut evaluator, &formula, &cells);
        let cell = insert(&mut cells, formula, completed);
        let sql = compile(&cells, &cell);
        assert!(sql.contains(wanted), "{sql}");
        let null_filter = sql.find("IS NOT NULL").expect("nullable key filter");
        let grouping = sql.find("GROUP BY").expect("grouping");
        assert!(null_filter < grouping, "{sql}");
        if method != "uniq" {
            assert!(
                !sql.contains("SUM(DISTINCT") && !sql.contains("COUNT(DISTINCT"),
                "{sql}"
            );
        }
        let repeated = compile(&cells, &cell);
        assert_eq!(sql, repeated);
    }
    // Filtering changes the population, but the fields still refer to the
    // original metric cells registered in the recovery's target selection.
    let filtered = {
        let (mut formula, mut completed) = cells[&amount].clone();
        formula.operation = Operation::fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":"amount"})),
        );
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        formula.inputs.push(CellInput::Cell(amount));
        plan.expression = Expr::Input(amount);
        plan.source = Source::Filter {
            proof: None,
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal {
                    value: false.into(),
                },
            })),
        };
        insert(&mut cells, formula, completed)
    };
    let filtered_key = {
        let (mut formula, mut completed) = cells[&key].clone();
        formula.inputs = vec![CellInput::Cell(filtered), CellInput::Cell(key)];
        formula.operation = Operation::fixture(
            "aggregate test".into(),
            Datum::from(json!({"filtered":"buyer"})),
        );
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.expression = Expr::Input(key);
        plan.source = Source::Input(filtered);
        insert(&mut cells, formula, completed)
    };
    let formula = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Sum,
            arguments: vec![crate::storage::cell_operation::Argument::Table(
                [(TableKey::Name("by".into()), Syntax::Input(1))].into(),
            )],
        },
        inputs: vec![CellInput::Cell(filtered), CellInput::Cell(filtered_key)],
    };
    let completed = evaluate(&mut evaluator, &formula, &cells);
    let cell = insert(&mut cells, formula, completed);
    let sql = compile(&cells, &cell);
    let empty_source = sql.find("WHERE FALSE").expect("empty source filter");
    let grouping = sql.find("GROUP BY").expect("grouping");
    assert!(empty_source < grouping, "empty source filter must precede grouping: {sql}");
    assert!(!sql.contains("IS NOT NULL"), "empty source needs no key filter: {sql}");
}

#[test]
fn exact_null_aggregates_have_null_results_and_preserve_group_sources() {
    let (types, item) = setup();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let n = application::field(&mut cells, &rows, &item, &types["Null"], "n", false, true);
    for method in [
        Method::Sum,
        Method::Count,
        Method::Uniq,
        Method::Avg,
        Method::Min,
        Method::Max,
    ] {
        let formula = CellFormula {
            operation: Operation::Call {
                method,
                arguments: vec![],
            },
            inputs: vec![CellInput::Cell(n)],
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(dtype) = &result.r#type else {
            panic!("{result:?}")
        };
        assert_eq!(dtype.result, types["Null"], "{method:?}");
        assert_eq!(dtype.domain, types["Unit"], "{method:?}");
        let Value::Metric(plan) = &result.value else {
            panic!("{result:?}")
        };
        assert!(
            matches!(&plan.source, Source::Group { input, group_key: None } if matches!(input.as_ref(), Source::Input(cell) if *cell == n))
        );
        assert!(plan.properties.nullable);
    }
}
