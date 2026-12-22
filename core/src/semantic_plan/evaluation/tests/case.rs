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
fn conditional_fields_ne_with_a_null_operand_cannot_select_a_row() -> Result<()> {
    let (types, item) = temporal_types();
    let mut evaluator = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let x = super::application::field(&mut cells, &rows, &item, &types["Integer"], "x", false, false);
    let nil = literal(&mut evaluator, &mut cells, Json::Null);
    // :literal(nil, T) can carry the declared T | Null instead of the
    // singleton. Neither annotation makes this a presence test.
    for annotation in [types["Null"].clone(), types["Integer"].union(&types["Null"])?] {
        cells.get_mut(&nil).unwrap().1.r#type = StaticType::Literal(annotation);
        let call = |method, left, right| CellFormula {
            operation: Operation::Call { method, arguments: vec![Syntax::Input(1)] },
            inputs: vec![CellInput::Cell(left), CellInput::Cell(right)],
        };
        let formula = call(Method::Literal, x, nil);
        let value = evaluate(&mut evaluator, &formula, &cells);
        let absent = insert(&mut cells, formula, value);
        for (lhs, rhs) in [(x, absent), (absent, x)] {
            let formula = call(Method::Ne, lhs, rhs);
            let value = evaluate(&mut evaluator, &formula, &cells);
            assert_eq!(result_type(&value), &types["Null"]);
            let predicate = insert(&mut cells, formula, value);
            let mut fetch = |id: &CellId| Ok(cells[id].clone());
            assert!(evaluator.predicate_proof(predicate, &mut fetch)?.filter.is_empty()?);
            let mut facts = FilterAssumptions::default();
            assert_eq!(
                evaluator.assume_predicate(predicate, true, &mut facts, &mut fetch, |_| false)?,
                Refinement::Unreachable
            );
        }
    }
    Ok(())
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
    let mut facts = FilterAssumptions::default();
    e.add_predicate_premises(is_one, &mut facts, &mut fetch).unwrap();
    let yes = proof.decision(true).unwrap().unwrap();
    let actual_filter = facts.bound_of(&yes.term).unwrap().unwrap();
    assert_eq!(yes.bound, actual_filter);
    let no = proof.decision(false).unwrap().unwrap();
    assert_eq!(no.term, yes.term);
    assert_eq!(no.excluded, vec![actual_filter.clone()]);
    assert!(no.bound.disjoint(&actual_filter).unwrap());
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

#[test]
fn opposite_outcomes_share_the_live_proof_without_changing_the_subject() -> Result<()> {
    use crate::storage::{GraphCell, ReadCells};
    use std::sync::Arc;
    struct Reader(BTreeMap<CellId, Arc<GraphCell>>);
    impl ReadCells for Reader {
        fn cell(&mut self, id: &CellId) -> Result<Arc<GraphCell>> {
            Ok(self.0[id].clone())
        }
    }
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let optional = types["Number"].union(&types["Null"])?;
    let x = super::application::field(&mut cells, &rows, &item, &optional, "x", false, true);
    let formula = CellFormula {
        operation: Operation::Call {
            method: Method::Ne,
            arguments: vec![Syntax::Scalar(1.into())],
        },
        inputs: vec![CellInput::Cell(x)],
    };
    let value = evaluate(&mut e, &formula, &cells);
    let test = insert(&mut cells, formula, value);
    let one = literal(&mut e, &mut cells, json!(1));
    let expected = types["Number"].literal(&1.into())?.union(&types["Null"])?;
    let actual = evaluate(&mut e, &case(&rows, &[(test, one)], &x), &cells);
    assert!(result_type(&actual).subtype(&expected)? && expected.subtype(result_type(&actual))?);

    let set = subset(&mut cells, rows, &item, test);
    let mut reader = Reader(cells.into_iter().map(|(id, (formula, value))| {
        (id, GraphCell::new(formula, value))
    }).collect());
    let positive = e.set_premises(set, &mut reader)?;
    let proof = e.predicate_proof(test, &mut reader)?;
    let subject = crate::semantic_plan::subject::term(&x, &mut reader)?;
    assert!(positive.bound_of(&subject)?.unwrap().disjoint(&expected)?);
    // A cold rejected proof may be retried after cancellation.
    assert!(matches!(crate::interrupt::cancel_after(0, || proof.decision(false)),
        Err(crate::CoreError::Limit(_))));
    let mut other = Evaluator::new(&types)?;
    let mut negative = FilterAssumptions::default();
    assert_eq!(other.assume_predicate(test, false, &mut negative, &mut reader, |_| false)?, Refinement::Narrower);
    let rejected = negative.bound_of(&subject)?.unwrap();
    assert!(rejected.subtype(&expected)? && expected.subtype(&rejected)?);
    assert!(Arc::ptr_eq(&positive, &other.filter_constraints(&set, &mut reader)?));
    let again = other.predicate_proof(test, &mut reader)?;
    assert!(Arc::ptr_eq(&proof, &again));
    for accepted in [true, false] {
        assert!(matches!(crate::interrupt::cancel_after(0, || proof.decision(accepted)),
            Err(crate::CoreError::Limit(_))));
        assert!(std::ptr::eq(
            proof.decision(accepted)?.unwrap(),
            again.decision(accepted)?.unwrap(),
        ));
    }
    assert_eq!(result_type(&reader.cell(&x)?.result), &optional);
    Ok(())
}

#[test]
fn rejected_ordering_requires_a_total_condition_and_conjunction_does_not_invert_each_operand() -> Result<()> {
    use super::super::case::{Implication, Outcome};
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = &types["Number"];
    let optional = number.union(&types["Null"])?;
    let x = super::application::field(&mut cells, &rows, &item, number, "x", false, false);
    let y = super::application::field(&mut cells, &rows, &item, &optional, "y", false, true);
    let mut make = |method, inputs: Vec<CellId>, argument| {
        let formula = CellFormula {
            operation: Operation::Call { method, arguments: vec![argument] },
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        };
        let value = evaluate(&mut e, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let below = make(Method::Lt, vec![x], Syntax::Scalar(2.into()));
    let maybe = make(Method::Lt, vec![y], Syntax::Scalar(2.into()));
    let both = make(Method::And, vec![below, maybe], Syntax::Input(1));
    let one = number.literal(&1.into())?;
    let two = number.literal(&2.into())?;
    let mut fetch = |id: &CellId| Ok(cells[id].clone());
    let x = crate::semantic_plan::subject::term(&x, &mut fetch)?;
    let y = crate::semantic_plan::subject::term(&y, &mut fetch)?;
    let proof = e.predicate_proof(maybe, &mut fetch)?;
    assert!(proof.implication(Outcome::NotTrue)?.is_none());
    let Some(Implication::Range(_, subject, range)) = proof.implication(Outcome::False)? else {
        panic!("an explicit FALSE comparison has the opposite range");
    };
    assert_eq!(subject, &y);
    assert_eq!(range.contains(&one), Some(false));
    assert_eq!(range.contains(&two), Some(true));
    // A rejected nullable ordering decides only its own value (not TRUE);
    // its operand may still be NULL, so it gets no range.
    let mut facts = FilterAssumptions::default();
    assert_eq!(e.assume_predicate(both, false, &mut facts, &mut fetch, |_| false)?, Refinement::Same);
    assert!(facts.is_empty());
    assert_eq!(e.assume_predicate(maybe, false, &mut facts, &mut fetch, |_| false)?, Refinement::Narrower);
    assert!(facts.range(&y).is_none());
    let own = crate::semantic_plan::subject::term(&maybe, &mut fetch)?;
    let rejected = types["Bool"].literal(&false.into())?.union(&types["Null"])?;
    assert!(facts.bound_of(&own)?.unwrap().subtype(&rejected)?);
    assert_eq!(e.assume_predicate(below, false, &mut facts, &mut fetch, |_| false)?, Refinement::Narrower);
    let range = facts.range(&x).unwrap();
    assert_eq!(range.contains(&one), Some(false));
    assert_eq!(range.contains(&two), Some(true));
    assert!(facts.range(&y).is_none());
    assert_eq!(e.assume_predicate(both, true, &mut facts, &mut fetch, |_| false)?, Refinement::Unreachable);
    assert_eq!(facts.range(&y).unwrap().contains(&two), Some(false));
    Ok(())
}

#[test]
fn filter_case_and_key_read_keep_correlated_roles_on_the_same_parent() -> Result<()> {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let one = types["Number"].literal(&1.into())?;
    let two = types["Number"].literal(&2.into())?;
    let pair = |tag: &Type, code: &Type| Type::named_product(&[
        ("tag".into(), tag.clone()), ("code".into(), code.clone()),
    ]);
    let domain = pair(&one, &two)?.union(&pair(&two, &one)?)?.union(&types["Null"])?;
    let buyer = super::application::field(&mut cells, &rows, &item, &domain, "buyer", false, true);
    let seller = super::application::field(&mut cells, &rows, &item, &domain, "seller", false, true);
    let mut role = |parent, name: &str| {
        let formula = CellFormula {
            operation: Operation::Member(Member { projection: true, name: Some(name.into()), ..Default::default() }),
            inputs: vec![CellInput::Cell(parent)],
        };
        let value = evaluate(&mut e, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let tag = role(buyer, "tag");
    let code = role(buyer, "code");
    let other = role(seller, "code");
    let test = membership(&mut e, &mut cells, tag, Syntax::Scalar(1.into()), None);
    let fallback = literal(&mut e, &mut cells, json!(2));
    let actual = evaluate(&mut e, &case(&rows, &[(test, code)], &fallback), &cells);
    assert_eq!(result_type(&actual), &two);
    let filtered = subset(&mut cells, rows, &item, test);
    let mut fetch = |id: &CellId| Ok(cells[id].clone());
    let dtype = result_type(&cells[&code].1).clone();
    assert_eq!(e.filtered_value_type(&filtered, &code, dtype.clone(), &mut fetch)?, two);
    assert_eq!(e.filtered_value_type(&filtered, &other, dtype.clone(), &mut fetch)?, dtype);
    let key = crate::semantic_plan::subject::term(&code, &mut fetch)?;
    for (selected, expected) in [(true, two), (false, one.union(&types["Null"])?) ] {
        let mut branch = FilterAssumptions::default();
        e.assume_predicate(test, selected, &mut branch, &mut fetch, |_| true)?;
        for actual in [
            branch.key_range(&key, dtype.clone())?,
            e.type_at_read(code, dtype.clone(), None, &branch, &mut fetch, |_| true)?,
        ] {
            assert!(actual.subtype(&expected)? && expected.subtype(&actual)?);
        }
        assert_eq!(e.type_at_read(other, dtype.clone(), None, &branch, &mut fetch, |_| true)?, dtype);
    }
    Ok(())
}

#[test]
fn rejection_outside_a_predicates_population_does_not_exclude_the_default() -> Result<()> {
    let (types, user_type) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let user = domain(&mut cells, &user_type);
    let flag = flag(&mut cells, user, &user_type, &types["Bool"], "is_bot");
    let bot = subset(&mut cells, user, &user_type, flag);
    let one = types["Number"].literal(&1.into())?;
    let tag = super::application::field(&mut cells, &bot, &user_type, &one, "tag", false, false);
    let test = membership(&mut e, &mut cells, tag, Syntax::Scalar(1.into()), None);
    let yes = literal(&mut e, &mut cells, json!("bot"));
    let no = literal(&mut e, &mut cells, json!("user"));
    let actual = evaluate(&mut e, &case(&user, &[(test, yes)], &no), &cells);
    for id in [yes, no] {
        assert!(result_type_for_literal(&cells, &id).subtype(result_type(&actual))?);
    }
    Ok(())
}

/// A condition takes the value of its own outcome. In the
/// continuation of a CASE it is not TRUE, whatever its operands allow, so
/// repeating it selects nothing; another condition stays reachable.
#[test]
fn a_condition_is_not_true_in_its_own_continuation() -> Result<()> {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = &types["Number"];
    let optional = number.union(&types["Null"])?;
    let flags = types["Bool"].union(&types["Null"])?;
    let f = super::application::field(&mut cells, &rows, &item, &flags, "f", true, true);
    let g = super::application::field(&mut cells, &rows, &item, &flags, "g", true, true);
    let y = super::application::field(&mut cells, &rows, &item, &optional, "y", false, true);
    let mut make = |method, inputs: Vec<CellId>, argument| {
        let formula = CellFormula {
            operation: Operation::Call { method, arguments: vec![argument] },
            inputs: inputs.into_iter().map(CellInput::Cell).collect(),
        };
        let value = evaluate(&mut e, &formula, &cells);
        insert(&mut cells, formula, value)
    };
    let both = make(Method::And, vec![f, g], Syntax::Input(1));
    let below = make(Method::Lt, vec![y], Syntax::Scalar(2.into()));
    let absent = make(Method::Is, vec![y], Syntax::Scalar(Datum::Null));
    let first = literal(&mut e, &mut cells, json!(1));
    let second = literal(&mut e, &mut cells, json!(2));
    let other = literal(&mut e, &mut cells, json!(3));
    let without = number.literal(&1.into())?.union(&number.literal(&3.into())?)?;
    let with = without.union(&number.literal(&2.into())?)?;
    // A bare Bool, a conjunction and a nullable ordering, each repeated:
    // the repetition is unreachable. After the same test the other
    // condition (an operand of the conjunction, NULL of the ordered
    // operand, an unrelated flag) is still possible.
    for (test, again, possible) in [(f, f, g), (both, both, f), (below, below, absent)] {
        for (next, expected) in [(again, &without), (possible, &with)] {
            let actual = evaluate(&mut e, &case(&rows, &[(test, first), (next, second)], &other), &cells);
            let actual = result_type(&actual);
            assert!(actual.subtype(expected)? && expected.subtype(actual)?, "{actual:?}");
        }
    }
    Ok(())
}

/// A rejected conjunction says nothing about its operands, also when it is
/// a published metric read by name: `case{{D.both, 1}, {D.f, 2}, default = 3}`
/// gives 2 on a fact with `f` and without `g`.
#[test]
fn a_rejected_named_conjunction_keeps_its_operands_open() -> Result<()> {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let number = &types["Number"];
    let flags = types["Bool"].union(&types["Null"])?;
    let f = super::application::field(&mut cells, &rows, &item, &flags, "f", true, true);
    let g = super::application::field(&mut cells, &rows, &item, &flags, "g", true, true);
    let formula = CellFormula {
        operation: Operation::Call { method: Method::And, arguments: vec![Syntax::Input(1)] },
        inputs: vec![CellInput::Cell(f), CellInput::Cell(g)],
    };
    let value = evaluate(&mut e, &formula, &cells);
    let both = insert(&mut cells, formula, value);
    let declaration = CellFormula {
        operation: Operation::Formula { unique: false },
        inputs: vec![CellInput::Cell(rows), CellInput::Cell(both)],
    };
    let value = evaluate(&mut e, &declaration, &cells);
    let published = insert(&mut cells, declaration, value);
    let read = CellFormula {
        operation: Operation::Member(crate::storage::cell_operation::Member::default()),
        inputs: vec![CellInput::Cell(rows), CellInput::Cell(published)],
    };
    let value = evaluate(&mut e, &read, &cells);
    let named = insert(&mut cells, read, value);
    let first = literal(&mut e, &mut cells, json!(1));
    let second = literal(&mut e, &mut cells, json!(2));
    let other = literal(&mut e, &mut cells, json!(3));
    let expected = [1, 2, 3].into_iter().try_fold(Type::empty(), |all, n| all.union(&number.literal(&n.into())?))?;
    for condition in [both, named] {
        let actual = evaluate(&mut e, &case(&rows, &[(condition, first), (f, second)], &other), &cells);
        let actual = result_type(&actual);
        assert!(actual.subtype(&expected)? && expected.subtype(actual)?, "{actual:?}");
    }
    Ok(())
}

/// The same rule at a reading position: an accepted filter makes its test
/// TRUE, a rejected one leaves FALSE and NULL, and a rejected conjunction
/// says nothing about either operand.
#[test]
fn a_filter_decides_its_own_test_but_not_the_operands_of_a_failed_conjunction() -> Result<()> {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types)?;
    let mut cells = Cells::new();
    let rows = domain(&mut cells, &item);
    let flags = types["Bool"].union(&types["Null"])?;
    let f = super::application::field(&mut cells, &rows, &item, &flags, "f", true, true);
    let g = super::application::field(&mut cells, &rows, &item, &flags, "g", true, true);
    let formula = CellFormula {
        operation: Operation::Call { method: Method::And, arguments: vec![Syntax::Input(1)] },
        inputs: vec![CellInput::Cell(f), CellInput::Cell(g)],
    };
    let value = evaluate(&mut e, &formula, &cells);
    let both = insert(&mut cells, formula, value);
    let mut fetch = |id: &CellId| Ok(cells[id].clone());
    let own = crate::semantic_plan::subject::term(&f, &mut fetch)?;
    let truth = types["Bool"].literal(&true.into())?;
    let falsity = types["Bool"].literal(&false.into())?.union(&types["Null"])?;
    for (accepted, expected) in [(true, &truth), (false, &falsity)] {
        let mut facts = FilterAssumptions::default();
        assert_eq!(e.assume_predicate(f, accepted, &mut facts, &mut fetch, |_| false)?, Refinement::Narrower);
        let bound = facts.bound_of(&own)?.unwrap();
        assert!(bound.subtype(expected)? && expected.subtype(&bound)?, "{bound:?}");
    }
    let mut facts = FilterAssumptions::default();
    e.assume_predicate(both, false, &mut facts, &mut fetch, |_| false)?;
    assert!(facts.bound_of(&own)?.is_none());
    let mut facts = FilterAssumptions::default();
    e.assume_predicate(both, true, &mut facts, &mut fetch, |_| false)?;
    assert_eq!(facts.bound_of(&own)?.unwrap(), truth);
    Ok(())
}
