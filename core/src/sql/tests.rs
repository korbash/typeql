use super::*;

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
        row_plan: None,
    };
    assert!(compile_graph(graph)
        .unwrap_err()
        .to_string()
        .contains("cyclic"));
}

#[test]
fn mixed_fact_comparison_does_not_fall_back_to_raw_carriers() {
    use crate::formula::Branch;
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};

    for operator in [Operator::Equal, Operator::NotEqual] {
        for swap_operands in [false, true] {
            let mut expressions = crate::formula::Expressions::standalone();
            let mut add = |kind, fact_domain| {
                expressions
                    .add(Expression {
                        meta: crate::formula::Metadata {
                            fact_domain,
                            ..Default::default()
                        },
                        kind,
                    })
                    .unwrap()
            };
            let user = add(
                ExpressionKind::Literal {
                    value: "shared".into(),
                },
                Some(FactDomain::Nominal(BaseIdentity::Declared(
                    NominalDeclKey {
                        namespace: "fixture".into(),
                        name: "User".into(),
                    },
                ))),
            );
            let raw = add(
                ExpressionKind::Literal {
                    value: "shared".into(),
                },
                None,
            );
            let yes = add(ExpressionKind::Literal { value: true.into() }, None);
            let mixed = add(
                ExpressionKind::Case {
                    branches: vec![Branch {
                        when: yes,
                        then_value: user,
                    }],
                    default: raw,
                },
                None,
            );
            let (left, right) = if swap_operands {
                (raw, mixed)
            } else {
                (mixed, raw)
            };
            let expression = add(
                ExpressionKind::Compare {
                    left,
                    right,
                    operator,
                },
                None,
            );
            let graph = Graph {
                expressions,
                plans: vec![],
                entries: vec![Entry {
                    name: "result".into(),
                    expression,
                }],
                source: Source::Unit,
                row_plan: None,
            };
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
        row_plan: None,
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
            dimensions: vec![dimension],
            metric_source: None,
        })
    };
    let first = aggregate(key);
    let other = aggregate(other_key);
    let population = |dimension| Source::Group {
        input: Box::new(Source::Unit),
        dimensions: vec![dimension],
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
