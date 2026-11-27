//! Support and identity are symbolic operations over the same immutable source.
use super::*;
use crate::formula::ExpressionKind;
impl Evaluator {
    pub(super) fn require_public_fact(
        &mut self,
        id: &CellId,
        value: &Completed,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<()> {
        let Value::Set {
            source: Some(source),
            ..
        } = &value.value
        else {
            return Ok(());
        };
        let (formula, _) = fetch.read(id)?;
        let source = super::super::values::resolve_source(source, &formula, &mut *fetch)?;
        if source.execution_local_identity() {
            return Err("physical read rows have no public scalar fact identity; use declared columns or grouped keys".into());
        }
        Ok(())
    }

    pub(super) fn support(
        &mut self,
        formula: &CellFormula,
        fetch: &mut dyn crate::storage::ReadCells,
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
        let present = if nullable {
            Expr::Node(Box::new(Expression {
                meta: crate::formula::Metadata {
                    negated: true,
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
                    proof: Some(Self::presence_filter_bound(first.cell, true, fetch)?),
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
                    then_value: Expr::unit(),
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
                properties: crate::metric_properties::Properties { nullable },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: returns,
            }),
        )
    }
}

/// Whether a filter on the receiver's population proves `f` non-null: a
/// population filtered by `x.f:is_not()` (or `:is_not(nil)`) observes `f` on
/// each of its facts, and so does every further filter of it.
pub(super) fn filter_observes(
    receiver: &Completed,
    function: &CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    let Value::Set {
        source: Some(source),
        ..
    } = &receiver.value
    else {
        return Ok(false);
    };
    let mut source = source.clone();
    let mut visited = std::collections::BTreeSet::new();
    loop {
        match source {
            Source::Filter {
                input, predicate, ..
            } => {
                if let Expr::Input(test) = &predicate {
                    let (formula, _) = fetch.read(test)?;
                    if let Operation::Call {
                        method: Method::IsNot,
                        arguments,
                    } = &formula.operation
                    {
                        let null_only = arguments.iter().all(|argument| argument.is_null());
                        if let (true, Some(CellInput::Cell(subject))) =
                            (null_only, formula.inputs.first())
                        {
                            let (_, tested) = fetch.read(subject)?;
                            if let Value::Metric(MetricPlan {
                                expression: Expr::Apply { function: read, .. },
                                ..
                            }) = &tested.value
                            {
                                if read == function {
                                    return Ok(true);
                                }
                            }
                        }
                    }
                }
                source = *input;
            }
            Source::Input(cell) => {
                if !visited.insert(cell) {
                    return Ok(false);
                }
                let (_, value) = fetch.read(&cell)?;
                match value.value {
                    Value::Set {
                        source: Some(next), ..
                    } => source = next,
                    _ => return Ok(false),
                }
            }
            _ => return Ok(false),
        }
    }
}
