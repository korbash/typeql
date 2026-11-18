use super::*;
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
        formula.literals = json!({"nullable-key":true});
        let StaticType::Metric(dtype) = &mut completed.r#type else {
            panic!("metric")
        };
        let key = dtype.result.restore(&mut evaluator.sets).unwrap();
        let null = evaluator.types.0["Null"].clone();
        let union = evaluator.sets.combine("union", &key, &null).unwrap();
        dtype.result = Type::capture(&evaluator.sets, &union).unwrap();
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.properties.nullable = true;
        let completed = Completed::new(completed.value, completed.r#type).unwrap();
        insert(&mut cells, formula, completed)
    };
    let call = |receiver: &CellId, keys: &[CellId], method: &str| CellFormula {
        operation: "call".into(),
        inputs: std::iter::once(receiver.clone())
            .chain(keys.iter().cloned())
            .map(CellInput::Cell)
            .collect(),
        literals: json!({"method":method,"arguments":[{"kind":"table","entries":{"s:by":{"kind":"table","entries":keys.iter().enumerate().map(|(i,_)|(format!("n:{}",i+1),json!({"input":i+1}))).collect::<serde_json::Map<_,_>>()}}}]}),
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
    let integer = types["Integer"].restore(&mut evaluator.sets).unwrap();
    let null = evaluator.types.0["Null"].clone();
    let result_type = evaluator.sets.combine("union", &integer, &null).unwrap();
    assert_eq!(dtype.result.hash().unwrap(), Type::capture(&evaluator.sets, &result_type).unwrap().hash().unwrap());
    let Value::Metric(plan) = &result.value else {
        panic!("metric")
    };
    let Source::Group { input, dimensions } = &plan.source else {
        panic!("group")
    };
    assert_eq!(dimensions.len(), 1);
    assert!(
        matches!(input.as_ref(),Source::Filter{input,predicate:Expr::Node(node)} if matches!(input.as_ref(),Source::Input(id) if id==&amount) && matches!(node.as_ref(),Expression::NullCheck{meta,value:Expr::Input(id)} if meta.negated==Some(true) && id==&nullable_key))
    );
    result.validate_inputs(&formula).unwrap();
    let other = constant(&mut cells, &domain, &item, &types["String"], 0);
    let two = call(&amount, &[nullable_key.clone(), other.clone()], "sum");
    let two_result = evaluate(&mut evaluator, &two, &cells);
    let StaticType::Metric(dtype) = &two_result.r#type else {
        panic!("{two_result:?}")
    };
    let domain_type = dtype.domain.restore(&mut evaluator.sets).unwrap();
    let node = evaluator.sets.node(&domain_type).unwrap();
    assert_eq!(node.tag, "product");
    let left = Type::capture(&evaluator.sets, &node.left).unwrap();
    let right = Type::capture(&evaluator.sets, &node.right).unwrap();
    assert_eq!(left.hash().unwrap(), item.hash().unwrap());
    assert_eq!(right.hash().unwrap(), types["String"].hash().unwrap());
    let pair = CellFormula {
        operation: "pair".into(),
        inputs: vec![
            CellInput::Cell(nullable_key.clone()),
            CellInput::Cell(other.clone()),
        ],
        literals: json!({"values":[{"value":{"input":0}},{"value":{"input":1}}],"named":false}),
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
        f.literals = json!({"filtered":true});
        let Value::Metric(plan) = &mut c.value else {
            panic!("metric")
        };
        plan.source = Source::Filter {
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression::Literal {
                meta: Default::default(),
                value: json!(false),
            })),
        };
        let c = Completed::new(c.value, c.r#type).unwrap();
        insert(&mut cells, f, c)
    };
    let filtered_key = {
        let (mut f, mut c) = cells[&nullable_key].clone();
        f.inputs = vec![CellInput::Cell(filtered.clone())];
        f.literals = json!({"filtered-key":true});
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
            Ok((cells[id].0.clone(), cells[id].1.value.clone()))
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
    let call = |receiver: &CellId, method: &str, args: Json| CellFormula {
        operation: "call".into(),
        inputs: vec![CellInput::Cell(receiver.clone())],
        literals: json!({"method":method,"arguments":args}),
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
            json!([]),
            json!([{"kind":"nil","value":null}]),
            json!([{"kind":"table","entries":{}}]),
        ] {
            let formula = call(receiver, method, args);
            let completed = evaluate(&mut evaluator, &formula, &cells);
            completed.validate_inputs(&formula).unwrap();
            let StaticType::Metric(dtype) = &completed.r#type else {
                panic!("{method} {expected}: {completed:?}")
            };
            assert_eq!(dtype.domain.hash().unwrap(), types["Unit"].hash().unwrap());
            let wanted = types[expected].restore(&mut evaluator.sets).unwrap();
            let null = evaluator.types.0["Null"].clone();
            let wanted = evaluator.sets.combine("union", &wanted, &null).unwrap();
            assert_eq!(
                dtype.result.hash().unwrap(),
                Type::capture(&evaluator.sets, &wanted).unwrap().hash().unwrap()
            );
            let Value::Metric(plan) = completed.value else {
                panic!("metric")
            };
            let Expr::Node(node) = plan.expression else {
                panic!("aggregate")
            };
            let Expression::Aggregate {
                metric,
                dimensions,
                name,
                ..
            } = *node
            else {
                panic!("aggregate")
            };
            assert_eq!(name, method);
            assert!(dimensions.is_empty());
            if receiver == &domain {
                assert!(
                    matches!(metric,Expr::Node(node) if matches!(node.as_ref(),Expression::Literal{value,..} if value==&json!(1)))
                );
            } else {
                assert!(
                    matches!(metric,Expr::Input(id) if id==*receiver),
                    "count is not distinct and preserves its metric input"
                );
            }
        }
    }
    let wrong = call(&string, "sum", json!([]));
    let error = evaluate(&mut evaluator, &wrong, &cells);
    assert!(matches!(&error.value,Value::Error(cause) if cause=="sum requires a numeric metric"));
    let primary = insert(&mut cells, wrong.clone(), error.clone());
    let dependent = call(&primary, "avg", json!([]));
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
        json!([{"kind":"number","value":1}]),
        json!([{"kind":"table","entries":{"s:by":{"kind":"number","value":0}}}]),
        json!([{"kind":"table","entries":{"s:by":{"kind":"table","entries":{"s:bad":{"input":0}}}}}]),
    ] {
        assert!(matches!(
            evaluate(&mut evaluator, &call(&integer, "count", bad), &cells).value,
            Value::Error(_)
        ));
    }
    let foreign = insert(
        &mut cells,
        CellFormula {
            operation: "test-other-domain".into(),
            inputs: vec![],
            literals: json!(null),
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
        literals: json!({"method":"sum","arguments":[{"kind":"table","entries":{"s:by":{"input":1}}}]}),
        operation: "call".into(),
    };
    assert!(
        matches!(evaluate(&mut evaluator,&mismatch,&cells).value,Value::Error(cause) if cause=="aggregation dimension must be derived from the metric source")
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
        Expression::Null {
            meta: Default::default(),
        }
    } else {
        Expression::Literal {
            meta: Default::default(),
            value: literal.clone(),
        }
    }));
    insert(
        cells,
        CellFormula {
            operation: "typed-value".into(),
            inputs: vec![CellInput::Cell(domain.clone())],
            literals: json!({"value":literal,"type":returns}),
        },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(domain.clone()),
                formula: expression.clone(),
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
    let integer = types["Integer"].restore(&mut evaluator.sets).unwrap();
    let null = evaluator.types.0["Null"].clone();
    let nullable = evaluator.sets.combine("union", &integer, &null).unwrap();
    let nullable = Type::capture(&evaluator.sets, &nullable).unwrap();
    let amount = value(&mut cells, &domain, &item, &nullable, json!(null), true);
    let call = |method: &str, key: Option<&CellId>| CellFormula {
        operation: "call".into(),
        inputs: std::iter::once(amount.clone())
            .chain(key.cloned())
            .map(CellInput::Cell)
            .collect(),
        literals: json!({"method":method,"arguments":if key.is_some(){json!([{"kind":"table","entries":{"s:by":{"input":1}}}])}else{json!([])}}),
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
        let wanted = types[expected].restore(&mut evaluator.sets).unwrap();
        let wanted = evaluator.sets.combine("union", &wanted, &null).unwrap();
        let wanted = Type::capture(&evaluator.sets, &wanted).unwrap();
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
    let key = dtype.domain.restore(&mut evaluator.sets).unwrap();
    assert!(
        evaluator.sets.is_empty(&key).unwrap(),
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
    let mut evaluator = Evaluator::new(&types).unwrap();
    let duration = evaluator.types.0["Duration"].clone();
    let calendar = evaluator.types.0["CalendarDuration"].clone();
    for (name, parent, temporal, unit, step) in [
        ("Days", duration, "duration", "day", 86400.),
        ("Months", calendar, "calendar", "month", 1.),
    ] {
        let mut node = Node::syntax(name.into(), "refinement");
        node.parent = parent;
        node.temporal = temporal.into();
        node.unit = unit.into();
        node.step = Some(step);
        let key = evaluator.sets.insert(node).unwrap();
        types.insert(name.into(), Type::capture(&evaluator.sets, &key).unwrap());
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
            operation: "call".into(),
            inputs: vec![CellInput::Cell(amount)],
            literals: json!({"method":method,"arguments":[]}),
        };
        let result = evaluate(&mut evaluator, &formula, &cells);
        let StaticType::Metric(dtype) = result.r#type else {
            panic!("{input}:{method} {result:?}")
        };
        let wanted = types[expected].restore(&mut evaluator.sets).unwrap();
        let null = evaluator.types.0["Null"].clone();
        let wanted = evaluator.sets.combine("union", &wanted, &null).unwrap();
        assert_eq!(dtype.result.hash().unwrap(), Type::capture(&evaluator.sets, &wanted).unwrap().hash().unwrap(), "{input}:{method}");
    }
}

#[test]
fn owned_aggregate_presentation_preserves_pre_group_filters_pair_keys_and_fact_counts() {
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
    let null = evaluator.types.0["Null"].clone();
    let string = types["String"].restore(&mut evaluator.sets).unwrap();
    let nullable = evaluator.sets.combine("union", &string, &null).unwrap();
    let nullable = Type::capture(&evaluator.sets, &nullable).unwrap();
    let field = |cells: &mut Cells, name: &str, dtype: &Type, nullable: bool| {
        let expression = Expr::Node(Box::new(Expression::Field {
            meta: Default::default(),
            plan: Source::Input(domain.clone()),
            name: name.into(),
        }));
        insert(
            cells,
            CellFormula {
                operation: "field-fixture".into(),
                inputs: vec![CellInput::Cell(domain.clone())],
                literals: json!({"field":name,"type":dtype}),
            },
            Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source: Source::Input(domain.clone()),
                    formula: expression.clone(),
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
        operation: "pair".into(),
        inputs: vec![CellInput::Cell(key.clone()), CellInput::Cell(flag)],
        literals: json!({"values":[{"value":{"input":0}},{"value":{"input":1}}],"named":false}),
    };
    let pair_result = evaluate(&mut evaluator, &pair, &cells);
    let pair = insert(&mut cells, pair, pair_result);
    let compile = |cells: &Cells, id: &CellId| {
        let graph=crate::semantic_plan::presentation::graph(id,"total","snowflake",|id|Ok(cells[id].clone()),|_,_|Ok(serde_json::from_value::<crate::model::Plan>(json!({"id":0,"tag":"table","name":"facts","table":"db.facts","identity":"id","schema":[{"name":"id","kind":"number","physical":{"table":"db.facts","column":"id"}},{"name":"amount","kind":"number","physical":{"table":"db.facts","column":"amount"}},{"name":"buyer","kind":"string","nullable":true,"physical":{"table":"db.facts","column":"buyer"}},{"name":"flag","kind":"boolean","physical":{"table":"db.facts","column":"flag"}}]})).unwrap())).unwrap();
        crate::sql::compile_graph(graph).unwrap()["sql"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for (receiver, method, wanted) in [
        (&amount, "sum", "SUM("),
        (&amount, "count", "COUNT("),
        (&amount, "uniq", "COUNT(DISTINCT "),
        (&domain, "count", "COUNT(1)"),
    ] {
        let formula = CellFormula {
            operation: "call".into(),
            inputs: vec![
                CellInput::Cell(receiver.clone()),
                CellInput::Cell(pair.clone()),
            ],
            literals: json!({"method":method,"arguments":[{"kind":"table","entries":{"s:by":{"input":1}}}]}),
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
        formula.literals = json!({"filtered":"amount"});
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.source = Source::Filter {
            input: Box::new(plan.source.clone()),
            predicate: Expr::Node(Box::new(Expression::Literal {
                meta: Default::default(),
                value: json!(false),
            })),
        };
        insert(&mut cells, formula, completed)
    };
    let filtered_key = {
        let (mut formula, mut completed) = cells[&key].clone();
        formula.inputs.push(CellInput::Cell(filtered.clone()));
        formula.literals = json!({"filtered":"buyer"});
        let Value::Metric(plan) = &mut completed.value else {
            panic!("metric")
        };
        plan.source = Source::Input(filtered.clone());
        insert(&mut cells, formula, completed)
    };
    let formula = CellFormula {
        operation: "call".into(),
        inputs: vec![CellInput::Cell(filtered), CellInput::Cell(filtered_key)],
        literals: json!({"method":"sum","arguments":[{"kind":"table","entries":{"s:by":{"input":1}}}]}),
    };
    let completed = evaluate(&mut evaluator, &formula, &cells);
    let cell = insert(&mut cells, formula, completed);
    let sql = compile(&cells, &cell);
    assert!(
        sql.contains("WHERE") && sql.contains("FALSE") && sql.contains("IS NOT NULL"),
        "source predicate and key filter must both precede grouping: {sql}"
    );
}
