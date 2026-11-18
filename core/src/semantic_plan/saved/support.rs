//! Support and identity are symbolic operations over the same immutable source.
use super::*;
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
        let source = super::super::values::resolve_source(source, &formula, |id| {
            let (formula, value) = fetch(id)?;
            Ok((formula, value.value))
        })?;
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
            StaticType::Metric(dtype) => {
                let key = dtype.result.restore(&mut self.sets)?;
                (
                    dtype.domain.clone(),
                    !self.sets.disjoint(&key, self.types.get("Null")?)?,
                )
            }
            _ => return Err("support needs a dimension or metric".into()),
        };
        let source = Source::Input(first.cell.clone());
        let fact = Expr::Node(Box::new(Expression::Field {
            meta: Default::default(),
            plan: source.clone(),
            name: "__typeql_fact_identity".into(),
        }));
        if formula.operation == "fact" {
            self.require_public_fact(&first.cell, &first.value, fetch)?;
            if !matches!(first.value.r#type, StaticType::Set(_)) {
                return Err("fact expects a dimension".into());
            }
            return Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source,
                    expression: fact.clone(),
                    formula: fact,
                    properties: crate::metric_create::Properties {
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
            Expr::Node(Box::new(Expression::NullCheck {
                meta: crate::formula::Metadata {
                    negated: Some(true),
                    ..Default::default()
                },
                value: Expr::Input(first.cell.clone()),
            }))
        } else {
            Expr::Node(Box::new(Expression::Literal {
                meta: Default::default(),
                value: true.into(),
            }))
        };
        if formula.operation == "defined" {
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
        let condition = if formula.operation == "membership" {
            let check = CellFormula {
                operation: "membership-check".into(),
                ..formula.clone()
            };
            let value = self.membership(&check, fetch)?;
            let Value::Metric(plan) = value.value else {
                return Err("membership check has no boolean expression".into());
            };
            Expr::Node(Box::new(Expression::Boolean {
                meta: Default::default(),
                operator: Operator::And,
                left: present,
                right: plan.expression,
            }))
        } else {
            present
        };
        let unit = Type::Base(super::super::identity::BaseIdentity::Builtin(
            super::super::identity::BuiltinKind::Unit,
        ));
        let returns = if nullable || formula.operation == "membership" {
            let unit = unit.restore(&mut self.sets)?;
            let key = self.sets.combine("union", &unit, self.types.get("Null")?)?;
            Type::capture(&self.sets, &key)?
        } else {
            unit
        };
        let expression = Expr::Node(Box::new(Expression::Case {
            meta: Default::default(),
            branches: vec![crate::formula::Branch {
                when: condition,
                then_value: Expr::Node(Box::new(Expression::Literal {
                    meta: Default::default(),
                    value: "unit".into(),
                })),
            }],
            default: Expr::Node(Box::new(Expression::Null {
                meta: Default::default(),
            })),
        }));
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                formula: expression.clone(),
                expression,
                properties: crate::metric_create::Properties {
                    nullable: nullable || formula.operation == "membership",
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
