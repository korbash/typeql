//! Support and identity are symbolic operations over the same immutable source.
use super::*;
use crate::formula::ExpressionKind;
use crate::temporal::Builtins;
impl Evaluator {
    pub(super) fn require_public_fact(
        &mut self,
        id: &CellId,
        value: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<()> {
        let Value::Set {
            source: Some(source),
            ..
        } = &value.value
        else {
            return Ok(());
        };
        let (formula, _) = fetch(id)?;
        let source = super::super::values::resolve_source(source, &formula, &mut *fetch)?;
        if source.execution_local_identity() {
            return Err("physical read rows have no public scalar fact identity; use declared columns or grouped keys".into());
        }
        Ok(())
    }

    pub(super) fn support(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let first = inputs
            .first()
            .ok_or("support needs a dimension or metric")?;
        let (domain, nullable) = match &first.value.r#type {
            StaticType::Set(dtype) => (dtype.clone(), false),
            StaticType::Metric(dtype) => (
                dtype.domain.clone(),
                !dtype.result.disjoint(self.builtins.require("Null")?)?,
            ),
            _ => return Err("support needs a dimension or metric".into()),
        };
        let source = Source::Input(first.cell.clone());
        let fact = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Field {
                plan: source.clone(),
                name: crate::model::FACT_IDENTITY.into(),
            },
        }));
        if matches!(formula.operation, Operation::Fact) {
            self.require_public_fact(&first.cell, &first.value, fetch)?;
            if !matches!(first.value.r#type, StaticType::Set(_)) {
                return Err("fact expects a dimension".into());
            }
            return Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source,
                    expression: fact,
                    properties: crate::metric_properties::Properties {
                        nullable: false,
                        unused: false,
                        unused_origins: None,
                    },
                    unique: true,
                }),
                StaticType::Metric(MetricType {
                    domain: domain.clone(),
                    result: domain,
                }),
            );
        }
        let present = if nullable {
            Expr::Node(Box::new(Expression {
                meta: crate::formula::Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                kind: ExpressionKind::NullCheck {
                    value: Expr::Input(first.cell.clone()),
                },
            }))
        } else {
            Expr::Node(Box::new(Expression {
                meta: Default::default(),
                kind: ExpressionKind::Literal { value: true.into() },
            }))
        };
        if matches!(formula.operation, Operation::Defined) {
            let source = if nullable {
                Source::Filter {
                    input: Box::new(source),
                    predicate: present,
                }
            } else {
                source
            };
            return Completed::new(
                Value::Set {
                    plan: super::super::values::SetPlan::Defined(first.cell.clone()),
                    source: Some(source),
                },
                StaticType::Set(domain),
            );
        }
        let unit = Type::Base(super::super::identity::BaseIdentity::Builtin(
            super::super::identity::BuiltinKind::Unit,
        ));
        let returns = if nullable {
            unit.union(self.builtins.require("Null")?)?
        } else {
            unit
        };
        let expression = Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Case {
                branches: vec![crate::formula::Branch {
                    when: present,
                    then_value: Expr::Node(Box::new(Expression {
                        meta: Default::default(),
                        kind: ExpressionKind::Literal {
                            value: "unit".into(),
                        },
                    })),
                }],
                default: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: ExpressionKind::Null {},
                })),
            },
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,

                expression,
                properties: crate::metric_properties::Properties {
                    nullable,
                    unused: false,
                    unused_origins: None,
                },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: returns,
            }),
        )
    }
}
