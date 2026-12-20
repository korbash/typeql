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
            source: Some(_),
            ..
        } = &value.value
        else {
            return Ok(());
        };
        let source = source::for_cell(id, fetch)?;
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

impl Evaluator {
    pub(super) fn fact_identity(
        &mut self,
        formula: &CellFormula,
        arguments: &[cell_operation::Argument],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        use crate::semantic_plan::identity::ID_ROLE;
        if !arguments.is_empty() {
            return Err("id expects no arguments".into());
        }
        let inputs = self.check_inputs(formula, fetch)?;
        let [receiver] = inputs.as_slice() else {
            return Err("id requires one receiver".into());
        };
        self.require_public_fact(&receiver.cell, &receiver.value, fetch)?;
        let (domain, dtype, unique) = match (&receiver.value.value, &receiver.value.r#type) {
            (Value::Set { .. }, StaticType::Set(dtype)) => (dtype, dtype, true),
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "id")?;
                (&dtype.domain, &dtype.result, plan.unique)
            }
            _ => return Err("id requires a dimension or scalar metric".into()),
        };
        let result = Type::product_from_roles(vec![crate::sets::Component {
            name: ID_ROLE.into(),
            dtype: dtype.clone(),
        }]);
        let mut expression = Expr::call("tuple", vec![Expr::Input(receiver.cell)]);
        if let Expr::Node(node) = &mut expression {
            node.meta_mut().shape = Some(crate::formula::ValueShape::Roles(vec![ID_ROLE.into()]));
        }
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(receiver.cell),
                expression,
                properties: crate::metric_properties::Properties { nullable: false },
                unique,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result,
            }),
        )
    }
}
