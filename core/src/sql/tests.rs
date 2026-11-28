use super::*;

#[test]
fn row_dependencies_visit_each_edge_once_across_shared_roots() {
    let mut expressions = crate::formula::Expressions::standalone();
    let mut add = |kind| {
        expressions
            .add(Expression {
                meta: Default::default(),
                kind,
            })
            .unwrap()
    };
    let first = add(ExpressionKind::Field {
        plan: 1,
        name: "qty".into(),
    });
    let mut root = first;
    for _ in 0..64 {
        root = add(ExpressionKind::Binary {
            left: root,
            right: root,
            operator: Operator::Add,
        });
    }
    let mut compiler = Compiler::new(Graph {
        expressions,
        plans: vec![Relation {
            id: 1,
            plan: Plan::Values { rows: vec![] },
            name: "Quantities".into(),
            schema: vec![Column {
                name: "qty".into(),
                kind: StorageKind::Number,
                nullable: false,
                unique: false,
                physical: None,
                expression: None,
                physical_type: Some(PhysicalType::Int),
                stored_key: None,
                type_key: None,
                fact_key_column: None,
                raw_probe: None,
            }],
            identity: None,
            fact_domain: None,
            row_key: None,
        }],
        entries: vec![],
        source: Source::Unit,
    });
    let roots = [root, root - 1, first];
    let mut nodes = Vec::new();
    let mut edges = 0;
    compiler
        .walk_roots(&roots, &mut nodes, &mut |_, _| edges += 1)
        .unwrap();
    assert_eq!((nodes.len(), edges), (65, 128));
    assert_eq!(
        compiler.required(&roots, 1).unwrap(),
        BTreeSet::from(["qty".into()])
    );
    assert_eq!(
        compiler.expression_properties(root).unwrap().flags,
        Compiler::ARITHMETIC
    );
    assert_eq!(compiler.properties.len(), 65);
}

#[test]
fn sql_rejects_cyclic_expression_graphs() {
    let mut expressions = crate::formula::Expressions::standalone();
    let expression = expressions
        .add(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Unary {
                operator: Operator::Not,
                operand: 1,
            },
        })
        .unwrap();
    let graph = Graph {
        expressions,
        plans: vec![],
        entries: vec![Entry {
            name: "value".into(),
            expression,
        }],
        source: Source::Unit,
    };
    assert!(compile_graph(graph)
        .unwrap_err()
        .to_string()
        .contains("cyclic"));
}

#[test]
fn mixed_fact_comparison_does_not_fall_back_to_raw_carriers() {
    use crate::formula::Branch;

    for operator in [Operator::Equal, Operator::NotEqual] {
        for swap_operands in [false, true] {
            let mut expressions = crate::formula::Expressions::standalone();
            let mut add = |kind| {
                expressions
                    .add(Expression {
                        meta: Default::default(),
                        kind,
                    })
                    .unwrap()
            };
            let raw = add(ExpressionKind::Literal {
                value: "shared".into(),
            });
            let base = add(ExpressionKind::Literal {
                value: "User".into(),
            });
            let key = add(ExpressionKind::Call {
                name: KEY.into(),
                arguments: vec![base, raw],
            });
            let user = add(ExpressionKind::KeyedValue { carrier: raw, key });
            let yes = add(ExpressionKind::Literal { value: true.into() });
            let mixed = add(ExpressionKind::Case {
                branches: vec![Branch {
                    when: yes,
                    then_value: user,
                }],
                default: raw,
            });
            let (left, right) = if swap_operands {
                (raw, mixed)
            } else {
                (mixed, raw)
            };
            let expression = add(ExpressionKind::Compare {
                left,
                right,
                operator,
            });
            let graph = Graph {
                expressions,
                plans: vec![],
                entries: vec![Entry {
                    name: "result".into(),
                    expression,
                }],
                source: Source::Unit,
            };
            let mut compiler = Compiler::new(graph.clone());
            assert_eq!(
                compiler.fact_keys(left, right).unwrap_err().to_string(),
                "cannot compare a fact with an untyped value"
            );
            assert_eq!(
                compile_graph(graph).unwrap_err().to_string(),
                "cannot compare a fact with an untyped value"
            );
        }
    }
}

#[test]
fn aggregate_stage_diagnostics_distinguish_incompatible_keys_from_missing_planner_state() {
    use crate::CoreError;

    let mut compiler = Compiler::new(Graph {
        expressions: crate::formula::Expressions::standalone(),
        plans: vec![],
        entries: vec![],
        source: Source::Unit,
    });
    let mut add = |kind| {
        compiler
            .graph
            .expressions
            .add(Expression {
                kind,
                meta: Default::default(),
            })
            .unwrap()
    };
    let key = add(ExpressionKind::Literal { value: 1.into() });
    let other_key = add(ExpressionKind::Literal { value: 2.into() });
    let mut aggregate = |dimension| {
        add(ExpressionKind::Aggregate {
            name: Aggregate::Count,
            metric: key,
            group_key: Some(dimension),
            metric_source: None,
        })
    };
    let first = aggregate(key);
    let other = aggregate(other_key);
    let population = |dimension| Source::Group {
        input: Box::new(Source::Unit),
        group_key: Some(dimension),
        dimension_filter: None,
        key: None,
    };
    let mut join = |left, right, source: Option<&Source>| {
        compiler
            .join_aggregate_branches(vec![], 0, vec![vec![left], vec![right]], source)
            .unwrap_err()
    };
    assert_eq!(
        join(first, other, Some(&population(key))),
        CoreError::Invalid("aggregate branches have no common result keys".into())
    );
    assert_eq!(
        join(first, first, None),
        CoreError::Internal("aggregate branches lack a result population".into())
    );
    assert_eq!(
        join(first, first, Some(&Source::Unit)),
        CoreError::Internal("aggregate branches lack a grouped result population".into())
    );
    assert_eq!(
        join(first, first, Some(&population(other_key))),
        CoreError::Invalid("aggregate branches have no proven common group identity".into())
    );
}

/// A recovered image is identified by its key rebuilt from the decoded
/// projections. Its fact resolves to the typed key column, which carries the
/// same role tag as the computed image key, so readers of either join.
#[test]
fn a_recovered_image_fact_is_its_typed_key_like_the_computed_image() {
    use crate::formula::NamedField;
    use crate::model::{Column, Plan, Relation, StorageKind, FACT_VALUE_IDENTITY};
    let mut expressions = crate::formula::Expressions::standalone();
    let mut add =
        |meta: crate::formula::Metadata, kind| expressions.add(Expression { meta, kind }).unwrap();
    let field = |name: &str| ExpressionKind::Field {
        plan: 1,
        name: name.into(),
    };
    let country = add(Default::default(), field("country"));
    let day = add(Default::default(), field("day"));
    let named = crate::formula::Metadata {
        named_fields: Some(vec![
            NamedField {
                name: "country".into(),
                value: country,
            },
            NamedField {
                name: "day".into(),
                value: day,
            },
        ]),
        ..Default::default()
    };
    let tuple = add(
        named,
        ExpressionKind::Call {
            name: "tuple".into(),
            arguments: vec![country, day],
        },
    );
    let exact = add(
        Default::default(),
        ExpressionKind::ExactKey { value: tuple },
    );
    let fact = add(Default::default(), field(FACT));
    let key_column = format!("{FACT_VALUE_IDENTITY}_fact_key");
    let column = |name: &str, expression: Option<usize>, key: Option<String>| Column {
        name: name.into(),
        kind: StorageKind::Any,
        expression,
        fact_key_column: key,
        ..Default::default()
    };
    let graph = Graph {
        expressions,
        plans: vec![Relation {
            id: 1,
            plan: Plan::Result {
                result_source: Source::Unit,
            },
            name: "bound_dimension".into(),
            schema: vec![
                column("country", None, None),
                column("day", None, None),
                column(&key_column, Some(exact), None),
                column(FACT_VALUE_IDENTITY, Some(tuple), Some(key_column.clone())),
            ],
            identity: Some(FACT_VALUE_IDENTITY.into()),
            fact_domain: None,
            row_key: None,
        }],
        entries: vec![],
        source: Source::Unit,
    };
    let mut compiler = Compiler::new(graph);
    // The recovered fact reads the typed key column.
    let resolved = compiler.fact_key(fact).unwrap().expect("typed fact");
    assert_eq!(
        compiler.expr(resolved).unwrap().kind,
        ExpressionKind::Field {
            plan: 1,
            name: key_column,
        }
    );
    // Roles stay in the shape, while the key arguments remain its two leaves.
    let typed = compiler.fact_key(tuple).unwrap().expect("typed tuple");
    let tuple = compiler.expr(typed).unwrap();
    let ExpressionKind::Call { name, arguments } = tuple.kind else {
        panic!("tuple key")
    };
    assert_eq!(name, "tuple");
    assert_eq!(arguments, [country, day]);
    assert_eq!(
        tuple.meta.shape,
        Some(ValueShape::Roles(vec!["country".into(), "day".into()]))
    );
}

#[test]
fn indentation_keeps_quoted_literals_byte_for_byte() {
    let sql = "SELECT\n  'ab\ncd' AS \"x\ny\",\n  'a\tb\r\nc' AS v,\n  'it''s\\\\\n' AS w\nFROM t";
    assert_eq!(
        indent(sql),
        "  SELECT\n    'ab\ncd' AS \"x\ny\",\n    'a\tb\r\nc' AS v,\n    'it''s\\\\\n' AS w\n  FROM t"
    );
}

#[test]
fn trusted_storage_and_arithmetic_conversions_fail_loudly() {
    let payload = Sql::logical_column("t", "payload").typed(PhysicalType::Variant);
    let recovered = decode_stored(
        payload.clone(),
        &crate::model::StoredKey::Scalar(PhysicalType::Int),
        &mut Vec::new(),
        &|_| None,
    )
    .unwrap();
    let operand = decimal_operand(&payload, Some(PhysicalType::Variant)).unwrap();
    let mut select = Select::new(vec![recovered.aliased("id"), operand.aliased("amount")]);
    select.from = Some(From::aliased(RelationRef::Table("input".into()), "t"));
    let sql = relation::print(&[], &select.query()).unwrap();

    assert!(
        sql.contains(r#"CAST("t"."payload" AS NUMBER(38,0)) AS "id""#),
        "{sql}"
    );
    assert!(
        sql.contains(r#"CAST("t"."payload" AS DECFLOAT) AS "amount""#),
        "{sql}"
    );
    assert!(!sql.contains("TRY_"), "{sql}");
}
