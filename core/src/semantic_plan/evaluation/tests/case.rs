use super::dates::{scalar, temporal_types};
use super::*;
fn literal(e: &mut Evaluator, cells: &mut Cells, value: Json) -> CellId {
    let carrier = e.builtins[if value.is_null() {
        "Null"
    } else if value.is_boolean() {
        "Bool"
    } else if value.is_number() {
        "Number"
    } else {
        "String"
    }]
    .clone();
    let dtype = if value.is_null() {
        carrier
    } else {
        carrier.literal(&value.clone().into()).unwrap()
    };
    let set = insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                "fixture-type".into(),
                crate::storage::cell_operation::Datum::from(json!(dtype)),
            ),
            inputs: vec![],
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
        operation: crate::storage::cell_operation::Operation::Literal(
            crate::storage::cell_operation::Datum::from(value),
        ),
        inputs: vec![CellInput::Cell(set)],
    };
    let result = evaluate(e, &formula, cells);
    insert(cells, formula, result)
}
fn case(receiver: &CellId, pairs: &[(CellId, CellId)], default: &CellId) -> CellFormula {
    CellFormula {
        operation: crate::storage::cell_operation::Operation::Case,
        inputs: std::iter::once(receiver.clone())
            .chain(pairs.iter().flat_map(|(c, v)| [c.clone(), v.clone()]))
            .chain(std::iter::once(default.clone()))
            .map(CellInput::Cell)
            .collect(),
    }
}
fn result_type(value: &Completed) -> &Type {
    let StaticType::Metric(dtype) = &value.r#type else {
        panic!("{value:?}")
    };
    &dtype.result
}
fn membership(
    evaluator: &mut Evaluator,
    cells: &mut Cells,
    subject: CellId,
    argument: Syntax,
    target: Option<CellId>,
) -> CellId {
    let formula = CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![argument],
        },
        inputs: [Some(subject), target]
            .into_iter()
            .flatten()
            .map(CellInput::Cell)
            .collect(),
    };
    let value = evaluate(evaluator, &formula, cells);
    insert(cells, formula, value)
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
    for (value, expected_sql) in [(json!(false), "FALSE"), (json!(0), "0"), (json!(""), "''")] {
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
            let graph = sql_fixture::dimension(&cells, &id, "choice", |_, _| {
                serde_json::from_value(
                    json!({"id":0,"tag":"table","name":"items","table":table,"schema":[]}),
                )
                .unwrap()
            })
            .unwrap();
            graph.sql
        };
        let sql = compile("one.items");
        assert!(
            sql.lines()
                .any(|line| line.trim() == format!("{expected_sql} AS \"choice\"")),
            "{sql}"
        );
        assert!(!sql.contains("CASE WHEN"), "{sql}");
        // The only filter drops read rows whose declared key is null.
        assert_eq!(
            sql.matches("WHERE").collect::<Vec<_>>(),
            ["WHERE"],
            "branch conditions cannot select root rows: {sql}"
        );
        assert!(
            sql.contains(".\"fixture_id\" IS NOT NULL\n"),
            "{sql}"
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
    let a = a.clone();
    let b = b.clone();
    let key = a.union(&b).unwrap();
    let enumeration = key.clone();
    let side = scalar(&mut cells, &rows, &item, &enumeration, json!("buy"), false);
    let is_buy = membership(&mut e, &mut cells, side, Syntax::Scalar("buy".into()), None);
    let is_sell = membership(
        &mut e,
        &mut cells,
        side,
        Syntax::Scalar("sell".into()),
        None,
    );
    let f = case(
        &rows,
        &[(is_buy, yes.clone()), (is_sell, no.clone())],
        &null,
    );
    let result = evaluate(&mut e, &f, &cells);
    let actual = result_type(&result).clone();
    let expected = e.builtins["Bool"].clone();
    assert!(
        actual.subtype(&expected).unwrap() && expected.subtype(&actual).unwrap(),
        "static exhaustive sets exclude only the unreachable default: {result:?}"
    );
    let incomplete = case(&rows, &[(is_buy, yes)], &null);
    let result = evaluate(&mut e, &incomplete, &cells);
    let key = result_type(&result).clone();
    assert!(!key.disjoint(&e.builtins["Null"]).unwrap());
}
fn result_type_for_literal(cells: &Cells, id: &CellId) -> Type {
    let StaticType::Literal(dtype) = &cells[id].1.r#type else {
        panic!()
    };
    dtype.clone()
}

fn subset(cells: &mut Cells, user: CellId, dtype: &Type, predicate: CellId) -> CellId {
    let source = Source::Filter {
        proof: None,
        input: Box::new(Source::Input(user)),
        predicate: Expr::Input(predicate),
    };
    insert(
        cells,
        CellFormula {
            operation: Operation::fixture("subset".into(), Datum::Null),
            inputs: vec![CellInput::Cell(user), CellInput::Cell(predicate)],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(source),
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}

fn flag(cells: &mut Cells, user: CellId, dtype: &Type, boolean: &Type, name: &str) -> CellId {
    let flag = scalar(cells, &user, dtype, boolean, json!(name), false);
    let Value::Metric(metric) = &mut cells.get_mut(&flag).unwrap().1.value else {
        panic!("expected a metric");
    };
    metric.expression = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Field {
            plan: Source::Input(user),
            name: name.into(),
        },
    }));
    flag
}

#[test]
fn prepared_alias_keeps_the_defined_observation_for_application() {
    let (types, item) = temporal_types();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let nullable = types["Bool"].union(&types["Null"]).unwrap();
    let confirmed = scalar(&mut cells, &rows, &item, &nullable, Json::Null, true);
    let mut evaluated = |evaluator: &mut Evaluator, operation, inputs: Vec<CellId>| {
        let formula = CellFormula {
            operation,
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        };
        let value = evaluate(evaluator, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let defined = evaluated(&mut evaluator, Operation::Defined, vec![confirmed]);
    let prepared = evaluated(
        &mut evaluator,
        Operation::PreparedFields(vec![]),
        vec![defined],
    );
    let alias = evaluated(
        &mut evaluator,
        Operation::NamedValue {
            key: crate::storage::CellNameKey::object("exports", "alias"),
            condition: None,
        },
        vec![prepared],
    );
    let result = evaluator
        .application(
            &alias,
            &cells[&alias].1,
            &confirmed,
            &cells[&confirmed].1,
            &mut |id: &CellId| Ok(cells[id].clone()),
        )
        .unwrap();
    assert_eq!(result_type(&result), &types["Bool"]);
}

#[test]
fn case_membership_checks_the_related_fact_not_the_receiver() {
    let (types, user_type) = temporal_types();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = domain(&mut cells, &user_type);
    let active_flag = flag(&mut cells, user, &user_type, &types["Bool"], "active");
    let active = subset(&mut cells, user, &user_type, active_flag);
    let manager = scalar(
        &mut cells,
        &active,
        &user_type,
        &user_type,
        json!("manager"),
        false,
    );
    let active_label = literal(&mut evaluator, &mut cells, json!("active"));
    let other = literal(&mut evaluator, &mut cells, json!("other"));
    let expected = result_type_for_literal(&cells, &active_label)
        .union(&result_type_for_literal(&cells, &other))
        .unwrap();
    let condition = membership(
        &mut evaluator,
        &mut cells,
        manager,
        Syntax::Input(1),
        Some(active),
    );
    let classification = case(&active, &[(condition, active_label)], &other);
    let actual = evaluate(&mut evaluator, &classification, &cells);
    assert_eq!(result_type(&actual), &expected);
    let classification = insert(&mut cells, classification, actual);
    let is_active = CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![Syntax::Scalar("active".into())],
        },
        inputs: vec![CellInput::Cell(classification)],
    };
    let actual = evaluate(&mut evaluator, &is_active, &cells);
    assert_eq!(result_type(&actual), &types["Bool"]);
    let Value::Metric(plan) = actual.value else {
        panic!("expected a check")
    };
    let Expr::Node(expression) = plan.expression else {
        panic!("expected a comparison")
    };
    let ExpressionKind::Coalesce { arguments } = expression.kind else {
        panic!("expected a total comparison: {expression:?}");
    };
    assert!(matches!(arguments.as_slice(), [Expr::Node(comparison), _]
        if matches!(comparison.kind, ExpressionKind::Compare { operator: Operator::Equal, .. })));
}

#[test]
fn case_reads_a_related_metric_explicitly_on_the_receiver() {
    let (types, user_type) = temporal_types();
    let mut evaluator = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let user = domain(&mut cells, &user_type);
    let active_flag = flag(&mut cells, user, &user_type, &types["Bool"], "active");
    let admin_flag = flag(&mut cells, user, &user_type, &types["Bool"], "admin");
    let active = subset(&mut cells, user, &user_type, active_flag);
    let admin = subset(&mut cells, user, &user_type, admin_flag);
    let manager = scalar(
        &mut cells,
        &active,
        &user_type,
        &user_type,
        json!("manager"),
        false,
    );
    let user_name = scalar(
        &mut cells,
        &user,
        &user_type,
        &types["String"],
        json!("name"),
        false,
    );
    let default = literal(&mut evaluator, &mut cells, Json::Null);
    let applied = CellFormula {
        operation: Operation::Call {
            method: Method::At,
            arguments: vec![Syntax::Input(1)],
        },
        inputs: vec![CellInput::Cell(user_name), CellInput::Cell(manager)],
    };
    let value = evaluate(&mut evaluator, &applied, &cells);
    let Value::Metric(plan) = &value.value else {
        panic!("expected a related metric")
    };
    assert!(matches!(plan.expression, Expr::Apply { receiver, function }
        if receiver == manager && function == user_name));
    let manager_name = insert(&mut cells, applied, value);
    let condition = membership(
        &mut evaluator,
        &mut cells,
        manager,
        Syntax::Input(1),
        Some(admin),
    );
    let formula = case(&active, &[(condition, manager_name)], &default);
    let actual = evaluate(&mut evaluator, &formula, &cells);
    assert_eq!(
        result_type(&actual),
        &types["String"].union(&types["Null"]).unwrap()
    );
    let Value::Metric(plan) = actual.value else {
        panic!("expected a case")
    };
    let Expr::Node(expression) = plan.expression else {
        panic!("expected a case expression")
    };
    let ExpressionKind::Case { branches, .. } = expression.kind else {
        panic!("expected case branches")
    };
    assert!(
        matches!(branches[0].then_value, Expr::Apply { function, receiver }
        if function == manager_name && receiver == active)
    );
}

#[test]
fn one_literal_type_through_case_choose_coalesce_and_filter() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = insert(
        &mut cells,
        CellFormula {
            operation: Operation::fixture("test-number".into(), Datum::Null),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(types["Number"].clone()),
                source: None,
            },
            StaticType::Set(types["Number"].clone()),
        )
        .unwrap(),
    );
    let field = CellFormula {
        operation: Operation::SourceField {
            key: crate::semantic_plan::identity::MetricDeclKey {
                namespace: "demo".into(),
                domain: rows,
                name: "value".into(),
            },
            fixture_identity: false,
            unique: false,
        },
        inputs: vec![CellInput::Cell(rows), CellInput::Cell(number)],
    };
    let field_result = evaluate(&mut e, &field, &cells);
    let x = insert(&mut cells, field, field_result);
    let one = literal(&mut e, &mut cells, json!(1));
    let call = |method, head, arguments, refs: &[CellId]| CellFormula {
        operation: Operation::Call { method, arguments },
        inputs: std::iter::once(head)
            .chain(refs.iter().copied())
            .map(CellInput::Cell)
            .collect(),
    };
    let other = call(Method::Ne, x, vec![Syntax::Scalar(Datum::Number(1.0))], &[]);
    let condition = evaluate(&mut e, &other, &cells);
    let other = insert(&mut cells, other, condition);
    let is_one = call(Method::Eq, x, vec![Syntax::Scalar(Datum::Number(1.0))], &[]);
    let condition = evaluate(&mut e, &is_one, &cells);
    let is_one = insert(&mut cells, is_one, condition);
    let actual_case = evaluate(&mut e, &case(&rows, &[(other, one)], &x), &cells);
    let actual_choose = evaluate(
        &mut e,
        &call(
            Method::Choose,
            other,
            vec![Syntax::Input(1), Syntax::Input(2)],
            &[one, x],
        ),
        &cells,
    );
    let lifted = case(&rows, &[], &one);
    let lifted_result = evaluate(&mut e, &lifted, &cells);
    let lifted = insert(&mut cells, lifted, lifted_result);
    let actual_coalesce = evaluate(
        &mut e,
        &call(
            Method::Coalesce,
            lifted,
            vec![Syntax::Scalar(Datum::Number(2.0))],
            &[],
        ),
        &cells,
    );
    let mut fetch = |id: &CellId| Ok(cells[id].clone());
    let proof = e.predicate_proof(is_one, &mut fetch).unwrap();
    let (subject, actual_filter) = e.filter_premise(is_one, &mut fetch).unwrap().exact.unwrap();
    let yes = proof.branch_bound(true, &mut fetch).unwrap().unwrap();
    assert_eq!(yes.term, subject);
    assert_eq!(yes.bound, actual_filter);
    let no = proof.branch_bound(false, &mut fetch).unwrap().unwrap();
    assert_eq!(no.term, subject);
    assert_eq!(no.excluded, vec![actual_filter.clone()]);
    let (_, remainder) = proof.restriction(false).unwrap().unwrap();
    assert!(remainder.disjoint(&actual_filter).unwrap());
    assert_eq!(no.bound.restrict(&actual_filter.negate()).unwrap(), remainder);
    let expected = types["Number"].literal(&Datum::Integer(1)).unwrap();
    for (path, actual) in [
        ("case", result_type(&actual_case)),
        ("coalesce", result_type(&actual_coalesce)),
        ("filter", &actual_filter),
        ("choose", result_type(&actual_choose)),
    ] {
        assert!(
            actual.subtype(&expected).unwrap() && expected.subtype(actual).unwrap(),
            "{path}: {actual:?} differs from {expected:?}"
        );
    }
}

#[test]
fn existing_case_guard_assumptions_and_unknown_default_feed_coalesce() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let optional = types["Number"].union(&types["Null"]).unwrap();
    let x = scalar(&mut cells, &rows, &item, &optional, json!(0), true);
    let key = membership(&mut e, &mut cells, x, Syntax::Scalar(Datum::Null), None);
    let zero = literal(&mut e, &mut cells, json!(0));
    let optional_guard = types["Bool"].union(&types["Null"]).unwrap();
    let unknown = scalar(&mut cells, &rows, &item, &optional_guard, json!(null), true);
    for (guard, success, default, expected) in [
        (key, zero, x, &types["Number"]),
        (unknown, zero, x, &optional),
    ] {
        let selected = case(&rows, &[(guard, success)], &default);
        let result = evaluate(&mut e, &selected, &cells);
        let selected = insert(&mut cells, selected, result);
        let fallback = CellFormula {
            operation: Operation::Call {
                method: Method::Coalesce,
                arguments: vec![Syntax::Input(1)],
            },
            inputs: vec![CellInput::Cell(selected), CellInput::Cell(x)],
        };
        let result = evaluate(&mut e, &fallback, &cells);
        let actual = result_type(&result);
        assert!(
            actual.subtype(expected).unwrap() && expected.subtype(actual).unwrap(),
            "{actual:?} differs from {expected:?}"
        );
    }
}
