use super::dates::{scalar, temporal_types};
use super::*;
use crate::formula::ExpressionKind;
use crate::{membership::Check, semantic_plan::membership as kernel};
use cell_operation::{Argument as Syntax, TableKey};
fn set(cells: &mut Cells, dtype: &Type) -> CellId {
    insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Fixture(
                "test-target".into(),
                crate::storage::cell_operation::Datum::from(json!(dtype)),
            ),
            inputs: vec![],
        },
        Completed::new(
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: None,
            },
            StaticType::Set(dtype.clone()),
        )
        .unwrap(),
    )
}
fn check(value: &CellId, target: &CellId) -> CellFormula {
    CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Is,
            arguments: vec![crate::storage::cell_operation::Argument::Input(1)],
        },
        inputs: vec![
            CellInput::Cell(value.clone()),
            CellInput::Cell(target.clone()),
        ],
    }
}
fn plan(result: &Completed) -> &MetricPlan {
    let Value::Metric(plan) = &result.value else {
        panic!("{result:?}")
    };
    assert!(!plan.properties.nullable);
    plan
}
fn nullable(e: &mut Evaluator, t: &Type) -> Type {
    let t = t.clone();
    let null = e.builtins.get("Null").unwrap().to_owned();
    let t = t.union(&null).unwrap();
    t.clone()
}
#[test]
fn literal_membership_is_total_and_keeps_false_zero_empty_string_and_nominal_facts() {
    use crate::membership::{contains, typed_literal};
    use cell_operation::Datum;
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let (null, boolean, zero, empty) = (
        Datum::Null,
        Datum::Boolean(false),
        Datum::Integer(0),
        Datum::String(String::new()),
    );
    for (target, value, want) in [
        ("Null", &null, true),
        ("Number", &null, false),
        ("Bool", &boolean, true),
        ("Number", &zero, true),
        ("String", &empty, true),
    ] {
        assert_eq!(contains(&types[target], value, &e.builtins).unwrap(), want);
    }
    for value in [&null, &boolean, &zero, &empty] {
        assert!(contains(&Type::any(), value, &e.builtins).unwrap());
        assert!(!contains(&Type::empty(), value, &e.builtins).unwrap());
    }
    let nullable = nullable(&mut e, &types["Number"]);
    let contains = |dtype: &Type, value: &Datum| contains(dtype, value, &e.builtins).unwrap();
    assert!(contains(&nullable, &null));
    let other = Type::Base(crate::semantic_plan::identity::BaseIdentity::Declared(
        crate::semantic_plan::identity::NominalDeclKey {
            namespace: "demo".into(),
            name: "Other".into(),
        },
    ));
    assert!(item.disjoint(&other).unwrap());
    let fact = item.literal(&zero).unwrap();
    assert!(fact.subtype(&item).unwrap());
    assert!(!fact.subtype(&other).unwrap());
    assert!(!contains(&item, &zero));
    let error = typed_literal(&item, &zero, &e.builtins).unwrap_err();
    assert!(error.to_string().contains("invalid literal for Item"));

    let exact = |dtype: &Type, value| typed_literal(dtype, &value, &e.builtins).unwrap().0;
    let string = |value: &str| Datum::String(value.into());
    let time = &types["Time"];
    let stamp = |value| exact(time, string(value));
    let week_month = types["Week"].intersection(&types["Month"]).unwrap();
    assert!(stamp("2026-06-01").subtype(&week_month).unwrap());
    assert!(!stamp("2026-07-01").subtype(&week_month).unwrap());
    assert!(stamp("2024-02-29").subtype(&types["Day"]).unwrap());
    assert!(!stamp("2026-01-01T01:01:00Z")
        .subtype(&types["Hour"])
        .unwrap());
    assert!(!contains(time, &string("2026-01-01")));
    assert!(!stamp("2026-01-01").subtype(&types["String"]).unwrap());

    assert_eq!(
        stamp("2026-06-01"),
        exact(&types["Day"], string("2026-06-01T00:00:00.000+00:00"))
    );
    assert_ne!(
        stamp("2026-06-01"),
        exact(&types["String"], string("2026-06-01"))
    );
    assert_eq!(
        exact(&types["Number"], Datum::Integer(1)),
        exact(&types["Number"], Datum::Number(1.))
    );
    assert!(types["Day"].subtype(&types["Hour"]).unwrap());
    assert!(types["Day"].disjoint(&types["String"]).unwrap());
    assert!(!types["Week"].disjoint(&types["Month"]).unwrap());
    assert!(contains(&types["Integer"], &zero));
    assert!(!contains(&types["Integer"], &Datum::Number(0.5)));
    let fraction = Datum::Number(0.1);
    assert!(contains(
        &types["Number"].literal(&fraction).unwrap(),
        &fraction
    ));
    let unit = &types["Unit"];
    assert!(exact(unit, string("unit")).subtype(unit).unwrap());
    for value in [&null, &boolean, &string("unit"), &zero, &empty] {
        assert!(!contains(unit, value));
    }
    let pair = types["Number"].product(&types["String"]);
    let record = pair
        .named_product(&[
            ("amount".into(), types["Number"].clone()),
            ("currency".into(), types["String"].clone()),
        ])
        .unwrap();
    let fields = std::collections::BTreeMap::from([
        ("amount".into(), zero.clone()),
        ("currency".into(), string("usd")),
    ]);
    let list = Datum::List(vec![zero, string("usd")]);
    assert!(contains(&pair, &list));
    assert!(contains(&record, &Datum::Record(fields.clone())));
    assert!(!contains(&record, &list));
    let mut extra = fields;
    extra.insert("extra".into(), Datum::Boolean(true));
    assert!(!contains(&record, &Datum::Record(extra)));
}
#[test]
fn nullable_symbolic_checks_match_the_initial_kernel_and_have_boolean_types_and_distinct_cells() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let nullable_number = nullable(&mut e, &types["Number"]);
    let value = scalar(&mut cells, &domain, &item, &nullable_number, json!(0), true);
    let other_value = scalar(&mut cells, &domain, &item, &nullable_number, json!(1), true);
    let null_value = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Null"],
        json!(null),
        true,
    );
    let any = Type::any();
    let empty = Type::empty();
    for (target, want) in [
        (&types["Null"], "null"),
        (&types["Number"], "nonnull"),
        (&nullable_number, "true"),
        (&any, "true"),
        (&empty, "false"),
    ] {
        let target_cell = set(&mut cells, target);
        let f = check(&value, &target_cell);
        let r = evaluate(&mut e, &f, &cells);
        r.validate_inputs(&f).unwrap();
        let p = plan(&r);
        let StaticType::Metric(dtype) = &r.r#type else {
            panic!()
        };
        assert_eq!(dtype.result.hash().unwrap(), types["Bool"].hash().unwrap());
        match (&p.expression, want) {
            (Expr::Node(n), "null" | "nonnull") => assert!(
                matches!(n.as_ref(),Expression { meta, kind: ExpressionKind::NullCheck {..} } if meta.negated==Some(want=="nonnull"))
            ),
            (Expr::Node(n), _) => assert!(
                matches!(n.as_ref(),Expression { kind: ExpressionKind::Literal {value,..}, .. } if value.as_bool()==Some(want=="true"))
            ),
            _ => panic!("{p:?}"),
        }
        let input = Input {
            cell: value.clone(),
            formula: cells[&value].0.clone(),
            value: cells[&value].1.clone(),
        };
        let receiver = e
            .basic_input(&input, &mut |id| Ok(cells[id].clone()))
            .unwrap()
            .value;
        let target_key = target.clone();
        let direct =
            kernel::apply_many(receiver, vec![(target_key, None)], false, &e.builtins).unwrap();
        assert_eq!(
            crate::storage::canonical_key(&direct.expression).unwrap(),
            crate::storage::canonical_key(&p.expression).unwrap()
        );
        let changed = check(&other_value, &target_cell);
        let changed_result = evaluate(&mut e, &changed, &cells);
        assert_ne!(f.id().unwrap(), changed.id().unwrap());
        assert_eq!(r.type_hash, changed_result.type_hash);
        let all_null = check(&null_value, &target_cell);
        assert!(
            !plan(&evaluate(&mut e, &all_null, &cells))
                .properties
                .nullable
        );
    }
    assert!(
        matches!(
            crate::membership::symbolic(&Type::any(), &Type::any(), &e.builtins, true).unwrap(),
            Check::Lookup(_)
        ),
        "Defined(f) with domain Any still needs its actual population"
    );
    let null = e.builtins.get("Null").unwrap().to_owned();
    let num = e.builtins.get("Number").unwrap().to_owned();
    assert!(matches!(
        crate::membership::symbolic(&null, &num, &e.builtins, false).unwrap(),
        Check::Null { negated: true }
    ));
    let integer = e.builtins.get("Integer").unwrap().to_owned();
    let number = nullable_number.clone();
    assert!(matches!(
        crate::membership::symbolic(&number, &integer, &e.builtins, false).unwrap(),
        Check::Integer
    ));
    let time = e.builtins.get("Time").unwrap().to_owned();
    let day = e.builtins.get("Day").unwrap().to_owned();
    assert!(
        matches!(crate::membership::symbolic(&time,&day,&e.builtins,false).unwrap(),Check::UtcAlignment(Some(call)) if call=="utc_period_day")
    );
}
#[test]
fn metric_as_dimension_uses_nonnullness_and_preserves_target_and_filtered_grouped_sources() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let false_target = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Bool"],
        json!(false),
        false,
    );
    let zero_target = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Number"],
        json!(0),
        false,
    );
    let mut prior = None;
    for target in [&false_target, &zero_target] {
        let f = check(&domain, target);
        let r = evaluate(&mut e, &f, &cells);
        let p = plan(&r);
        let Expr::Node(n) = &p.expression else {
            panic!()
        };
        let Expression {
            kind: ExpressionKind::Coalesce { arguments, .. },
            ..
        } = n.as_ref()
        else {
            panic!("{n:?}")
        };
        assert!(
            matches!(&arguments[0],Expr::Node(n) if matches!(n.as_ref(),Expression { kind: ExpressionKind::InQuery {candidate_source:Source::Filter{predicate:Expr::Node(predicate),..},..}, .. } if matches!(predicate.as_ref(),Expression { meta, kind: ExpressionKind::NullCheck {value:Expr::Input(id)} } if meta.negated==Some(true)&&id==target)))
        );
        r.validate_inputs(&f).unwrap();
        if let Some((old_id, hash)) = &prior {
            assert_ne!(&f.id().unwrap(), old_id);
            assert_eq!(&r.type_hash, hash);
        }
        prior = Some((f.id().unwrap(), r.type_hash));
    }
    let number_target = set(&mut cells, &types["Number"]);
    let aggregate = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Sum,
            arguments: vec![],
        },
        inputs: vec![CellInput::Cell(zero_target.clone())],
    };
    let result = evaluate(&mut e, &aggregate, &cells);
    let aggregate = insert(&mut cells, aggregate, result);
    let f = check(&aggregate, &number_target);
    let result = evaluate(&mut e, &f, &cells);
    assert!(matches!(&plan(&result).source,Source::Input(id) if id==&aggregate));
    let (mut filtered_formula, mut filtered_result) = cells[&zero_target].clone();
    filtered_formula.operation = Operation::Fixture(
        "membership test".into(),
        cell_operation::Datum::from(json!("filtered")),
    );
    let Value::Metric(p) = &mut filtered_result.value else {
        panic!()
    };
    p.source = Source::Filter {
        input: Box::new(Source::Input(domain.clone())),
        predicate: Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Literal {
                value: false.into(),
            },
        })),
    };
    let filtered = insert(&mut cells, filtered_formula, filtered_result);
    let f = check(&filtered, &number_target);
    let r = evaluate(&mut e, &f, &cells);
    assert!(matches!(&plan(&r).source,Source::Input(id) if id==&filtered));
}
#[test]
fn fixed_finite_set_check_and_its_not_complement_lower_to_total_sql_with_an_explicit_query_source()
{
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let dtype = nullable(&mut e, &types["Number"]);
    let number = e.builtins.get("Number").unwrap().to_owned();
    let exact = &number.literal(&0.into()).unwrap();
    let exact = exact.clone();
    let target = set(&mut cells, &exact);
    let domain = domain(&mut cells, &item);
    let candidate = scalar(&mut cells, &domain, &item, &dtype, Json::Null, true);
    let positive = check(&candidate, &target);
    let positive_result = evaluate(&mut e, &positive, &cells);
    let positive = insert(&mut cells, positive, positive_result);
    let negative = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::IsNot,
            arguments: vec![crate::storage::cell_operation::Argument::Input(1)],
        },
        inputs: vec![
            CellInput::Cell(candidate.clone()),
            CellInput::Cell(target.clone()),
        ],
    };
    let negative_result = evaluate(&mut e, &negative, &cells);
    assert_eq!(negative_result.type_hash, cells[&positive].1.type_hash);
    let negative = insert(&mut cells, negative, negative_result);
    for (cell, complement) in [(&positive, false), (&negative, true)] {
        let graph = sql_fixture::dimension(&cells, cell, "checked",
            |_, _| serde_json::from_value::<crate::model::Relation>(json!({"id":0,"tag":"values","name":"Anchor","identity":"id","schema":[{"name":"id","kind":"number"}],"rows":[{"id":1}]})).unwrap(),
        )
        .unwrap();
        let sql = crate::sql::compile_graph(graph).unwrap().sql;
        assert!(sql.contains("COALESCE") && sql.contains("FALSE"), "{sql}");
        assert_eq!(sql.contains("NOT"), complement, "{sql}");
    }
}
#[test]
fn static_namespace_name_reads_reselect_current_cells_with_same_and_different_types() {
    let (types, _) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let first = set(&mut cells, &types["Number"]);
    let mut other_formula = cells[&first].0.clone();
    other_formula.operation = Operation::Fixture(
        "membership test".into(),
        cell_operation::Datum::from(json!({"same-type-distinct-body":true})),
    );
    let same_type = cells[&first].1.clone();
    let other = insert(&mut cells, other_formula, same_type);
    let boolean = set(&mut cells, &types["Bool"]);
    let key = crate::storage::CellNameKey::object("core", "Target");
    let seed = CellFormula {
        operation: crate::storage::cell_operation::Operation::NamedValue {
            key: key.clone(),
            condition: None,
        },
        inputs: vec![CellInput::Name(key.clone())],
    };
    let select = |e: &mut Evaluator, selected: &CellId| {
        e.select(
            &seed,
            |got| {
                assert_eq!(got, &key);
                Ok(vec![(key.clone(), *selected)])
            },
            |id| Ok(cells[id].clone()),
        )
        .unwrap()
    };
    let a = select(&mut e, &first);
    let b = select(&mut e, &other);
    let c = select(&mut e, &boolean);
    let av = evaluate(&mut e, &a, &cells);
    let bv = evaluate(&mut e, &b, &cells);
    let cv = evaluate(&mut e, &c, &cells);
    assert_ne!(a.id().unwrap(), b.id().unwrap());
    assert_eq!(av.type_hash, bv.type_hash);
    assert_ne!(av.type_hash, cv.type_hash);
    for formula in [&a, &b, &c] {
        assert!(formula.inputs.contains(&CellInput::Name(key.clone())));
        evaluate(&mut e, formula, &cells)
            .validate_inputs(formula)
            .unwrap();
    }
}

// Evaluate the public check plan with ordinary SQL null comparison semantics.
// This catches accidental null propagation, rather than asserting only its type.
fn value_of(plan: &ExpressionPlan, cells: &Cells) -> Json {
    match plan {
        Expr::Input(id) => match &cells[id].1.value {
            Value::Metric(plan) => value_of(&plan.expression, cells),
            other => panic!("unexpected check input {other:?}"),
        },
        Expr::Node(node) => match node.as_ref() {
            Expression {
                kind: ExpressionKind::Literal { value, .. },
                ..
            } => value.clone().into(),
            Expression {
                kind: ExpressionKind::Null { .. },
                ..
            } => Json::Null,
            Expression {
                meta,
                kind: ExpressionKind::NullCheck { value },
            } => json!(value_of(value, cells).is_null() != meta.negated.unwrap_or(false)),
            Expression {
                kind: ExpressionKind::Coalesce { arguments, .. },
                ..
            } => arguments
                .iter()
                .map(|v| value_of(v, cells))
                .find(|v| !v.is_null())
                .unwrap_or(Json::Null),
            Expression {
                kind:
                    ExpressionKind::Compare {
                        operator: Operator::Equal,
                        left,
                        right,
                        ..
                    },
                ..
            } => {
                let (l, r) = (value_of(left, cells), value_of(right, cells));
                if l.is_null() || r.is_null() {
                    Json::Null
                } else {
                    json!(l == r)
                }
            }
            Expression {
                kind:
                    ExpressionKind::Unary {
                        operator: Operator::Not,
                        operand,
                        ..
                    },
                ..
            } => json!(!value_of(operand, cells).as_bool().unwrap()),
            Expression {
                kind:
                    ExpressionKind::Boolean {
                        operator: Operator::Or,
                        left,
                        right,
                        ..
                    },
                ..
            } => json!(
                value_of(left, cells).as_bool().unwrap()
                    || value_of(right, cells).as_bool().unwrap()
            ),
            other => panic!("unexpected check operation {other:?}"),
        },
        _ => panic!("unexpected check leaf"),
    }
}
#[test]
fn public_is_truth_table_distinguishes_no_arguments_empty_list_explicit_null_and_long_lists() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let args = [
        (vec![], vec![true, false, false, false]),
        (
            vec![cell_operation::Argument::Table([].into())],
            vec![false, false, false, false],
        ),
        (
            vec![cell_operation::Argument::NULL],
            vec![true, false, false, false],
        ),
        (
            vec![
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Boolean,
                    value: cell_operation::Datum::Boolean(false),
                }),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: cell_operation::Datum::Integer(0),
                }),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::String,
                    value: cell_operation::Datum::String("".into()),
                }),
            ],
            vec![false, true, true, true],
        ),
        (
            vec![
                cell_operation::Argument::NULL,
                cell_operation::Argument::Table(
                    [
                        (
                            cell_operation::TableKey::Index(1),
                            cell_operation::Argument::Scalar(cell_operation::Scalar {
                                kind: crate::semantic_plan::LiteralKind::Boolean,
                                value: cell_operation::Datum::Boolean(false),
                            }),
                        ),
                        (
                            cell_operation::TableKey::Index(2),
                            cell_operation::Argument::Scalar(cell_operation::Scalar {
                                kind: crate::semantic_plan::LiteralKind::Number,
                                value: cell_operation::Datum::Integer(0),
                            }),
                        ),
                        (
                            cell_operation::TableKey::Index(3),
                            cell_operation::Argument::Scalar(cell_operation::Scalar {
                                kind: crate::semantic_plan::LiteralKind::String,
                                value: cell_operation::Datum::String("".into()),
                            }),
                        ),
                    ]
                    .into(),
                ),
            ],
            vec![true, true, true, true],
        ),
    ];
    for (index, (v, carrier)) in [
        (Json::Null, "Null"),
        (json!(false), "Bool"),
        (json!(0), "Number"),
        (json!(""), "String"),
    ]
    .into_iter()
    .enumerate()
    {
        let dtype = nullable(&mut e, &types[carrier]);
        let value = scalar(&mut cells, &domain, &item, &dtype, v, true);
        for (arguments, want) in &args {
            for (method, negated) in [("is", false), ("is_not", true)] {
                let formula = CellFormula {
                    operation: Operation::Call {
                        method: Method::from_name(method).unwrap(),
                        arguments: arguments.clone(),
                    },
                    inputs: vec![CellInput::Cell(value.clone())],
                };
                let result = evaluate(&mut e, &formula, &cells);
                result.validate_inputs(&formula).unwrap();
                assert_eq!(
                    value_of(&plan(&result).expression, &cells),
                    json!(want[index] != negated),
                    "{carrier} {method} {arguments:?}"
                );
                assert_eq!(plan(&result).properties.nullable, false);
            }
        }
    }
    let value = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Number"],
        json!(299),
        false,
    );
    let entries = (1..=300)
        .map(|i| {
            (
                TableKey::Index(i),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: cell_operation::Datum::from(json!(i)),
                }),
            )
        })
        .collect();
    let formula = CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![Syntax::Table(entries)],
        },
        inputs: vec![CellInput::Cell(value.clone())],
    };
    let result = evaluate(&mut e, &formula, &cells);
    assert_eq!(value_of(&plan(&result).expression, &cells), json!(true));
    let number = set(&mut cells, &types["Number"]);
    let boolean = set(&mut cells, &types["Bool"]);
    let mixed = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Is,
            arguments: vec![
                crate::storage::cell_operation::Argument::Dimension(1),
                crate::storage::cell_operation::Argument::Dimension(2),
                crate::storage::cell_operation::Argument::NULL,
            ],
        },
        inputs: vec![
            CellInput::Cell(value),
            CellInput::Cell(number),
            CellInput::Cell(boolean),
        ],
    };
    assert_eq!(
        value_of(&plan(&evaluate(&mut e, &mixed, &cells)).expression, &cells),
        json!(true)
    );
    let always_null = scalar(&mut cells, &domain, &item, &types["Null"], Json::Null, true);
    let checked = check(&domain, &always_null);
    let result = evaluate(&mut e, &checked, &cells);
    assert_eq!(
        value_of(&plan(&result).expression, &cells),
        json!(false),
        "Defined(always-null) is Empty, not Null"
    );
}

#[test]
fn public_target_lists_keep_defined_populations_and_always_null_metrics_distinct_from_null_literals(
) {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    let f = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Bool"],
        json!(false),
        false,
    );
    let g = scalar(
        &mut cells,
        &domain,
        &item,
        &types["String"],
        json!(""),
        false,
    );
    let absent = scalar(&mut cells, &domain, &item, &types["Null"], Json::Null, true);
    let multiple = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Is,
            arguments: vec![
                crate::storage::cell_operation::Argument::Input(1),
                crate::storage::cell_operation::Argument::Table(
                    [(
                        crate::storage::cell_operation::TableKey::Index(1),
                        crate::storage::cell_operation::Argument::Input(2),
                    )]
                    .into(),
                ),
            ],
        },
        inputs: vec![
            CellInput::Cell(domain.clone()),
            CellInput::Cell(f.clone()),
            CellInput::Cell(g.clone()),
        ],
    };
    let result = evaluate(&mut e, &multiple, &cells);
    result.validate_inputs(&multiple).unwrap();
    let encoded = serde_json::to_string(&plan(&result).expression).unwrap();
    assert!(
        encoded.contains(&f.to_string()) && encoded.contains(&g.to_string()),
        "both exact Defined populations must survive {encoded}"
    );
    let value = scalar(&mut cells, &domain, &item, &types["Null"], Json::Null, true);
    let result = evaluate(&mut e, &check(&value, &absent), &cells);
    assert_eq!(value_of(&plan(&result).expression, &cells), json!(false));
    let null = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Is,
            arguments: vec![crate::storage::cell_operation::Argument::NULL],
        },
        inputs: vec![CellInput::Cell(value.clone())],
    };
    assert_eq!(
        value_of(&plan(&evaluate(&mut e, &null, &cells)).expression, &cells),
        json!(true)
    );
    let value = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Number"],
        json!(299),
        false,
    );
    let entries = (1..=300)
        .map(|i| {
            (
                TableKey::Index(i),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: cell_operation::Datum::from(json!(i)),
                }),
            )
        })
        .collect();
    let long = CellFormula {
        operation: Operation::Call {
            method: Method::Is,
            arguments: vec![Syntax::Table(entries)],
        },
        inputs: vec![CellInput::Cell(value.clone())],
    };
    let result = evaluate(&mut e, &long, &cells);
    result.validate_inputs(&long).unwrap();
    assert_eq!(value_of(&plan(&result).expression, &cells), json!(true));
    serde_json::to_value(&result).unwrap(); // balanced plan stays within codec depth
    let number = set(&mut cells, &types["Number"]);
    let mixed = CellFormula {
        operation: crate::storage::cell_operation::Operation::Call {
            method: crate::storage::cell_operation::Method::Is,
            arguments: vec![
                crate::storage::cell_operation::Argument::Scalar(
                    crate::storage::cell_operation::Scalar {
                        kind: crate::semantic_plan::LiteralKind::Boolean,
                        value: crate::storage::cell_operation::Datum::Boolean(false),
                    },
                ),
                crate::storage::cell_operation::Argument::Dimension(1),
                crate::storage::cell_operation::Argument::NULL,
            ],
        },
        inputs: vec![CellInput::Cell(value.clone()), CellInput::Cell(number)],
    };
    assert_eq!(
        value_of(&plan(&evaluate(&mut e, &mixed, &cells)).expression, &cells),
        json!(true)
    );
    for entries in [
        [(
            TableKey::Name("name".into()),
            cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::Number,
                value: cell_operation::Datum::Integer(1),
            }),
        )]
        .into(),
        [(
            TableKey::Index(2),
            cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::Number,
                value: cell_operation::Datum::Integer(1),
            }),
        )]
        .into(),
        [(TableKey::Index(1), Syntax::Table(Default::default()))].into(),
    ] {
        let bad = CellFormula {
            operation: Operation::Call {
                method: Method::Is,
                arguments: vec![Syntax::Table(entries)],
            },
            inputs: vec![CellInput::Cell(value.clone())],
        };
        assert!(
            matches!(evaluate(&mut e,&bad,&cells).value,Value::Error(cause) if cause.contains("list"))
        );
    }
}
