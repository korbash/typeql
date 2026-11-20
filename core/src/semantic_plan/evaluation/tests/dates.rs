use super::*;
use crate::formula::ExpressionKind;
use crate::semantic_plan::{basic as kernel, dates};
use cell_operation::{Argument as Syntax, Datum};
pub(super) fn temporal_types() -> (BTreeMap<String, Type>, Type) {
    use crate::semantic_plan::identity::{BaseIdentity as B, BuiltinKind as K};
    let (mut types, item) = setup();
    for (name, kind) in [
        ("Unit", K::Unit),
        ("Time", K::Time),
        ("TimeOfDay", K::TimeOfDay),
        ("Duration", K::Duration),
        ("CalendarDuration", K::CalendarDuration),
    ] {
        types.insert(name.into(), Type::Base(B::Builtin(kind)));
    }
    let mut refine = |name: &str, parent: &str, temporal: &str, unit: &str, step: Option<f64>| {
        let predicate =
            crate::sets::Predicate::from_syntax(None, Some(temporal), Some(unit), step).unwrap();
        types.insert(name.into(), Type::refined(types[parent].clone(), predicate));
    };
    for (name, parent, unit, step) in [
        ("Second", "Time", "second", Some(1.)),
        ("Minute", "Second", "minute", Some(60.)),
        ("Hour", "Minute", "hour", Some(3600.)),
        ("Day", "Hour", "day", Some(86400.)),
        ("Week", "Day", "week", Some(604800.)),
        ("Month", "Day", "month", None),
        ("Quarter", "Month", "quarter", None),
        ("Year", "Quarter", "year", None),
    ] {
        refine(name, parent, "instant", unit, step);
    }
    for (name, parent, step) in [
        ("Seconds", "Duration", 1.),
        ("Minutes", "Seconds", 60.),
        ("Hours", "Minutes", 3600.),
        ("Days", "Hours", 86400.),
        ("Weeks", "Days", 604800.),
    ] {
        refine(name, parent, "duration", "", Some(step));
    }
    for (name, parent, step) in [
        ("Months", "CalendarDuration", 1.),
        ("Quarters", "Months", 3.),
        ("Years", "Quarters", 12.),
    ] {
        refine(name, parent, "calendar", "", Some(step));
    }
    types.insert("Date".into(), types["Day"].clone());
    (types, item)
}
#[test]
fn calendar_inclusion_preserves_coarser_precision_and_overlap() {
    let (types, _) = temporal_types();
    let subtype = |a, b| types[a].subtype(&types[b]).unwrap();
    assert!(subtype("Year", "Month"));
    assert!(subtype("Day", "Minute"));
    assert!(!subtype("Week", "Month"));
    assert!(!subtype("Month", "Week"));
    assert!(!types["Week"].disjoint(&types["Month"]).unwrap());
    let truth = types["Bool"].literal(&true.into()).unwrap();
    assert!(types["Day"]
        .product(&truth)
        .subtype(&types["Hour"].product(&types["Bool"]))
        .unwrap());
}
pub(super) fn scalar(
    cells: &mut Cells,
    domain: &CellId,
    item: &Type,
    dtype: &Type,
    v: Json,
    nullable: bool,
) -> CellId {
    let expr = Expr::Node(Box::new(Expression {
        meta: Metadata::default(),
        kind: ExpressionKind::Literal {
            value: v.clone().into(),
        },
    }));
    insert(
        cells,
        CellFormula {
            operation: crate::storage::cell_operation::Operation::Fixture(
                "test-date".into(),
                crate::storage::cell_operation::Datum::from(json!({"value":v,"type":dtype})),
            ),
            inputs: vec![CellInput::Cell(domain.clone())],
        },
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(domain.clone()),
                expression: expr,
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
}
fn call(receiver: &CellId, method: &str, arguments: Vec<Syntax>, peers: &[CellId]) -> CellFormula {
    CellFormula {
        operation: Operation::Call {
            method: Method::from_name(method).unwrap(),
            arguments,
        },
        inputs: std::iter::once(receiver.clone())
            .chain(peers.iter().cloned())
            .map(CellInput::Cell)
            .collect(),
    }
}
fn result_is(e: &mut Evaluator, c: &Completed, t: &Type, nullable: bool) {
    let StaticType::Metric(dtype) = &c.r#type else {
        panic!("{c:?}")
    };
    let actual = dtype.result.clone();
    let mut expected = t.clone();
    if nullable {
        expected = expected.union(e.builtins.get("Null").unwrap()).unwrap();
    }
    assert!(
        actual.subtype(&expected).unwrap() && expected.subtype(&actual).unwrap(),
        "{actual:?} != {expected:?}"
    );
    let Value::Metric(p) = &c.value else {
        panic!("metric")
    };
    assert_eq!(p.properties.nullable, nullable);
}
#[test]
fn saved_temporal_family_uses_owned_scalar_kernel_for_precision_options_and_nullable_operands() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let domain = domain(&mut cells, &item);
    for nullable in [false, true] {
        let mut dtype = types["Time"].clone();
        if nullable {
            let t = dtype.clone();
            let t = t.union(e.builtins.get("Null").unwrap()).unwrap();
            dtype = t.clone();
        }
        let time = scalar(
            &mut cells,
            &domain,
            &item,
            &dtype,
            json!("2026-06-01T12:34:56Z"),
            nullable,
        );
        for (method, expected) in [
            ("to_second", "Second"),
            ("to_minute", "Minute"),
            ("to_hour", "Hour"),
            ("to_day", "Day"),
            ("to_week", "Week"),
            ("to_month", "Month"),
            ("to_quarter", "Quarter"),
            ("to_year", "Year"),
            ("to_date", "Day"),
            ("to_datetime", "Time"),
            ("to_time", "TimeOfDay"),
        ] {
            let formula = call(&time, method, vec![], &[]);
            let result = evaluate(&mut e, &formula, &cells);
            result_is(&mut e, &result, &types[expected], nullable);
            result.validate_inputs(&formula).unwrap();
            let input = Input {
                cell: time.clone(),
                formula: cells[&time].0.clone(),
                value: cells[&time].1.clone(),
            };
            let receiver = e
                .basic_input(&input, &mut |id| Ok(cells[id].clone()))
                .unwrap();
            let operation = kernel::Operation::Date(
                dates::decode(
                    Method::from_name(method).unwrap(),
                    crate::storage_kind::StorageKind::DateTime,
                    &mut vec![],
                )
                .unwrap()
                .unwrap(),
            );
            let direct: crate::semantic_plan::BinaryValue =
                kernel::apply(&operation, receiver, vec![], &e.builtins, None).unwrap();
            let Value::Metric(plan) = &result.value else {
                panic!("metric")
            };
            assert_eq!(
                serde_json::to_value(&plan.expression).unwrap(),
                serde_json::to_value(direct.expression).unwrap()
            );
            assert!(matches!(&plan.source,Source::Input(id) if id==&time));
        }
        for args in [
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::String,
                value: cell_operation::Datum::String("month".into()),
            })],
            vec![cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("unit".into()),
                    cell_operation::Argument::Scalar(cell_operation::Scalar {
                        kind: crate::semantic_plan::LiteralKind::String,
                        value: cell_operation::Datum::String("month".into()),
                    }),
                )]
                .into(),
            )],
            vec![],
        ] {
            let mut full = vec![Syntax::Input(1)];
            full.extend(args);
            let f = call(&time, "diff", full, std::slice::from_ref(&time));
            let r = evaluate(&mut e, &f, &cells);
            result_is(&mut e, &r, &types["Number"], nullable);
        }
        let f = call(
            &time,
            "to_timezone",
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::String,
                value: cell_operation::Datum::String("Europe/Moscow".into()),
            })],
            &[],
        );
        let r = evaluate(&mut e, &f, &cells);
        result_is(&mut e, &r, &types["Time"], nullable);
    }
    for (input, method, args, expected) in [
        ("String", "to_datetime", vec![], "Time"),
        ("String", "to_date", vec![], "Day"),
        ("String", "to_time", vec![], "TimeOfDay"),
        (
            "String",
            "to_datetime",
            vec![cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("format".into()),
                    cell_operation::Argument::Scalar(cell_operation::Scalar {
                        kind: crate::semantic_plan::LiteralKind::String,
                        value: cell_operation::Datum::String("YYYY-MM-DD".into()),
                    }),
                )]
                .into(),
            )],
            "Time",
        ),
        (
            "Number",
            "to_datetime",
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::String,
                value: cell_operation::Datum::String("second".into()),
            })],
            "Time",
        ),
        (
            "Number",
            "to_datetime",
            vec![cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("unit".into()),
                    cell_operation::Argument::Scalar(cell_operation::Scalar {
                        kind: crate::semantic_plan::LiteralKind::String,
                        value: cell_operation::Datum::String("millisecond".into()),
                    }),
                )]
                .into(),
            )],
            "Time",
        ),
        ("TimeOfDay", "to_hour", vec![], "Number"),
        ("Hours", "in_seconds", vec![], "Integer"),
        ("Duration", "in_seconds", vec![], "Number"),
        ("Months", "in_months", vec![], "Integer"),
        ("Month", "to_day", vec![], "Month"),
        ("Hour", "to_minute", vec![], "Hour"),
        ("Day", "to_datetime", vec![], "Day"),
        ("Null", "to_date", vec![], "Null"),
    ] {
        let receiver = scalar(
            &mut cells,
            &domain,
            &item,
            &types[input],
            if input == "String" {
                json!("2026-06-01")
            } else {
                json!(0)
            },
            input == "Null",
        );
        let milliseconds = args
            .first()
            .and_then(|arg| arg.option("unit"))
            .and_then(Syntax::value)
            .and_then(Datum::as_str)
            == Some("millisecond");
        let f = call(&receiver, method, args, &[]);
        let r = evaluate(&mut e, &f, &cells);
        result_is(&mut e, &r, &types[expected], input == "Null");
        if input == "Number" && milliseconds {
            let Value::Metric(plan) = &r.value else {
                panic!()
            };
            assert!(
                matches!(&plan.expression,Expr::Node(n) if matches!(n.as_ref(),Expression { kind: ExpressionKind::Call {arguments,..}, .. } if matches!(&arguments[0],Expr::Node(n) if matches!(n.as_ref(),Expression { kind: ExpressionKind::Binary {operator:Operator::Divide,..}, .. }))))
            );
        }
    }
    // Null value inputs remain strict through format and timezone operands.
    let null = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Null"],
        json!(null),
        true,
    );
    let text = scalar(
        &mut cells,
        &domain,
        &item,
        &types["String"],
        json!("2026-06-01"),
        false,
    );
    let instant = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Time"],
        json!("2026-06-01"),
        false,
    );
    for f in [
        call(
            &text,
            "to_date",
            vec![cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("format".into()),
                    cell_operation::Argument::Input(1),
                )]
                .into(),
            )],
            std::slice::from_ref(&null),
        ),
        call(
            &instant,
            "to_timezone",
            vec![cell_operation::Argument::Input(1)],
            std::slice::from_ref(&null),
        ),
    ] {
        let r = evaluate(&mut e, &f, &cells);
        result_is(&mut e, &r, &types["Null"], true);
    }
    // Typed and literal arguments use the same source/argument rules.
    let string = scalar(
        &mut cells,
        &domain,
        &item,
        &types["String"],
        json!("2026-06-01"),
        false,
    );
    let format = scalar(
        &mut cells,
        &domain,
        &item,
        &types["String"],
        json!("YYYY-MM-DD"),
        false,
    );
    let f = call(
        &string,
        "to_date",
        vec![cell_operation::Argument::Table(
            [(
                cell_operation::TableKey::Name("format".into()),
                cell_operation::Argument::Input(1),
            )]
            .into(),
        )],
        &[format],
    );
    let r = evaluate(&mut e, &f, &cells);
    result_is(&mut e, &r, &types["Day"], false);
    let time = scalar(
        &mut cells,
        &domain,
        &item,
        &types["Time"],
        json!("2026-06-01"),
        false,
    );
    let f = call(
        &time,
        "diff",
        vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
            kind: crate::semantic_plan::LiteralKind::String,
            value: cell_operation::Datum::String("2026-05-01".into()),
        })],
        &[],
    );
    let r = evaluate(&mut e, &f, &cells);
    assert!(
        matches!(r.value,Value::Error(cause) if cause.contains("diff start expects a temporal metric"))
    );
}
#[test]
fn saved_temporal_errors_retain_causes_and_repair_and_equal_types_keep_distinct_sources() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let d = domain(&mut cells, &item);
    for (input, method, args, cause) in [
        ("Number", "to_datetime", vec![], "requires unit"),
        (
            "Number",
            "to_datetime",
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::String,
                value: cell_operation::Datum::String("week".into()),
            })],
            "unit must be",
        ),
        (
            "Time",
            "diff",
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::Number,
                value: cell_operation::Datum::Integer(1),
            })],
            "diff start expects",
        ),
        (
            "Time",
            "diff",
            vec![
                cell_operation::Argument::Input(0),
                cell_operation::Argument::Scalar(cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::String,
                    value: cell_operation::Datum::String("fortnight".into()),
                }),
            ],
            "unsupported date difference",
        ),
        (
            "Time",
            "to_timezone",
            vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
                kind: crate::semantic_plan::LiteralKind::String,
                value: cell_operation::Datum::String("".into()),
            })],
            "non-empty timezone",
        ),
        ("Duration", "in_months", vec![], "calendar duration"),
        (
            "String",
            "to_date",
            vec![cell_operation::Argument::Table(
                [(
                    cell_operation::TableKey::Name("format".into()),
                    cell_operation::Argument::Scalar(cell_operation::Scalar {
                        kind: crate::semantic_plan::LiteralKind::Number,
                        value: cell_operation::Datum::Integer(1),
                    }),
                )]
                .into(),
            )],
            "format must be a string",
        ),
    ] {
        let a = scalar(&mut cells, &d, &item, &types[input], json!(0), false);
        let f = call(&a, method, args, &[]);
        let error = evaluate(&mut e, &f, &cells);
        let Value::Error(actual) = &error.value else {
            panic!("{input} {method}: {error:?}")
        };
        assert!(actual.contains(cause), "{actual:?}");
        let id = insert(&mut cells, f, error.clone());
        let downstream = call(&id, "to_date", vec![], &[]);
        assert_eq!(
            serde_json::to_value(evaluate(&mut e, &downstream, &cells).value).unwrap(),
            serde_json::to_value(error.value).unwrap()
        );
    }
    let a = scalar(
        &mut cells,
        &d,
        &item,
        &types["Time"],
        json!("2026-06-01"),
        false,
    );
    let b = scalar(
        &mut cells,
        &d,
        &item,
        &types["Time"],
        json!("2026-07-01"),
        false,
    );
    let fa = call(&a, "to_month", vec![], &[]);
    let fb = call(&b, "to_month", vec![], &[]);
    let ra = evaluate(&mut e, &fa, &cells);
    let rb = evaluate(&mut e, &fb, &cells);
    assert_eq!(ra.type_hash, rb.type_hash);
    assert_ne!(fa.id().unwrap(), fb.id().unwrap());
    assert_ne!(
        serde_json::to_value(&ra.value).unwrap(),
        serde_json::to_value(&rb.value).unwrap()
    );
    let invalid = call(
        &a,
        "diff",
        vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
            kind: crate::semantic_plan::LiteralKind::Number,
            value: cell_operation::Datum::Integer(0),
        })],
        &[],
    );
    assert!(matches!(
        evaluate(&mut e, &invalid, &cells).value,
        Value::Error(_)
    ));
    let repaired = call(&a, "diff", vec![cell_operation::Argument::Input(1)], &[b]);
    result_is(
        &mut e,
        &evaluate(&mut Evaluator::new(&types).unwrap(), &repaired, &cells),
        &types["Number"],
        false,
    );
}
#[test]
fn saved_date_after_filtered_temporal_max_preserves_owned_group_source_and_arithmetic() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let d = domain(&mut cells, &item);
    let a = scalar(
        &mut cells,
        &d,
        &item,
        &types["Hour"],
        json!("2026-06-01T12:00:00Z"),
        false,
    );
    let filtered = {
        let (mut f, mut c) = cells[&a].clone();
        f.operation = Operation::Fixture("filtered date".into(), Datum::Boolean(true));
        let Value::Metric(p) = &mut c.value else {
            panic!()
        };
        p.source = Source::Filter {
            input: Box::new(Source::Input(d.clone())),
            predicate: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Literal { value: true.into() },
            })),
        };
        insert(&mut cells, f, c)
    };
    let f = call(&filtered, "max", vec![], &[]);
    let result = evaluate(&mut e, &f, &cells);
    let max = insert(&mut cells, f, result);
    let round = call(&max, "to_day", vec![], &[]);
    let r = evaluate(&mut e, &round, &cells);
    result_is(&mut e, &r, &types["Day"], true);
    let Value::Metric(p) = &r.value else { panic!() };
    let source =
        crate::semantic_plan::values::resolve_source(&p.source, &round, |id| Ok(cells[id].clone()))
            .unwrap();
    assert!(
        matches!(source,Source::Group{input,..} if matches!(input.as_ref(),Source::Filter{..}))
    );
    let plain_max_formula = call(&a, "max", vec![], &[]);
    let plain_max = evaluate(&mut e, &plain_max_formula, &cells);
    let plain_max = insert(&mut cells, plain_max_formula, plain_max);
    let plain_date = evaluate(&mut e, &call(&plain_max, "to_day", vec![], &[]), &cells);
    assert_eq!(plain_date.type_hash, r.type_hash);
    assert_ne!(
        serde_json::to_value(plain_date.value).unwrap(),
        serde_json::to_value(r.value).unwrap()
    );
    let duration = scalar(&mut cells, &d, &item, &types["Hours"], json!(7200), false);
    let plus = add(&a, &duration);
    let r = evaluate(&mut e, &plus, &cells);
    result_is(&mut e, &r, &types["Hour"], false);
    let elapsed = CellFormula {
        operation: crate::storage::cell_operation::Operation::Binary {
            operator: crate::formula::Operator::Subtract,
            operands: [None, None],
        },
        inputs: vec![CellInput::Cell(a.clone()), CellInput::Cell(a)],
    };
    let r = evaluate(&mut e, &elapsed, &cells);
    result_is(&mut e, &r, &types["Hours"], false);
    let bad = add(&filtered, &filtered);
    assert!(
        matches!(evaluate(&mut e,&bad,&cells).value,Value::Error(cause) if cause.contains("timestamp + timestamp"))
    );
}

#[test]
fn saved_temporal_binary_literals_and_cells_reach_the_same_validator() {
    let (types, item) = temporal_types();
    let mut e = Evaluator::new(&types).unwrap();
    let mut cells = Cells::new();
    let d = domain(&mut cells, &item);
    let hour = scalar(
        &mut cells,
        &d,
        &item,
        &types["Hour"],
        json!("2026-06-01T12:00:00Z"),
        false,
    );
    let number = scalar(&mut cells, &d, &item, &types["Integer"], json!(1), false);
    let numeric = add(&hour, &number);
    let literal = CellFormula {
        operation: crate::storage::cell_operation::Operation::Binary {
            operator: crate::formula::Operator::Add,
            operands: [
                None,
                Some(crate::storage::cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: crate::storage::cell_operation::Datum::Integer(1),
                }),
            ],
        },
        inputs: vec![CellInput::Cell(hour.clone())],
    };
    let typed = evaluate(&mut e, &numeric, &cells);
    let raw = evaluate(&mut e, &literal, &cells);
    assert!(
        matches!(&typed.value,Value::Error(cause) if cause.as_str()=="a timestamp accepts a duration; timestamp + timestamp is undefined")
    );
    assert_eq!(
        serde_json::to_value(typed).unwrap(),
        serde_json::to_value(raw).unwrap()
    );
    // Fixing the operand to a duration repairs the operation without changing
    // the arithmetic body; numeric duration scaling keeps its precision.
    let hours = scalar(&mut cells, &d, &item, &types["Hours"], json!(3600), false);
    let repaired = evaluate(&mut e, &add(&hour, &hours), &cells);
    result_is(&mut e, &repaired, &types["Hour"], false);
    let scale = CellFormula {
        operation: crate::storage::cell_operation::Operation::Binary {
            operator: crate::formula::Operator::Multiply,
            operands: [
                None,
                Some(crate::storage::cell_operation::Scalar {
                    kind: crate::semantic_plan::LiteralKind::Number,
                    value: crate::storage::cell_operation::Datum::Integer(2),
                }),
            ],
        },
        inputs: vec![CellInput::Cell(hours)],
    };
    let scaled = evaluate(&mut e, &scale, &cells);
    result_is(&mut e, &scaled, &types["Hours"], false);
    // Comparisons retain their nominal/receiver anchoring and diagnostics.
    let compare = call(
        &hour,
        "eq",
        vec![cell_operation::Argument::Scalar(cell_operation::Scalar {
            kind: crate::semantic_plan::LiteralKind::Number,
            value: cell_operation::Datum::Integer(1),
        })],
        &[],
    );
    assert!(
        matches!(evaluate(&mut e,&compare,&cells).value,Value::Error(cause) if cause.contains("literal type")&&cause.contains("incompatible"))
    );
}
