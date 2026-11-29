//! Exact-Null propagation precedes scalar operand coercion and validation.
use super::*;

impl Evaluator {
    pub(super) fn strict_null(
        &self,
        inputs: &[Input],
        literal_null: bool,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Completed>> {
        let null = self.builtins.require("Null")?;
        if !literal_null
            && !inputs.iter().any(|input| match &input.value.r#type {
                StaticType::Metric(dtype) => &dtype.result == null,
                StaticType::Literal(dtype) => dtype == null,
                _ => false,
            })
        {
            return Ok(None);
        }
        // Keep the operation's fact grain even though its value reads none of
        // the operands. A Unit constant is anchored by a non-Unit peer.
        let mut source = Source::Unit;
        let mut domain = self.builtins.require("Unit")?.clone();
        for input in inputs {
            if let (Value::Metric(plan), StaticType::Metric(dtype)) =
                (&input.value.value, &input.value.r#type)
            {
                domain = dtype.domain.clone();
                let resolved = super::super::values::resolve_source(
                    &plan.source,
                    &input.formula,
                    &mut *fetch,
                )?;
                if !resolved.comparison_key()?.is_unit() {
                    source = Source::Input(input.cell);
                    break;
                }
            }
        }
        Ok(Some(Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: crate::formula::ExpressionKind::Null {},
                })),
                properties: crate::metric_properties::Properties { nullable: true },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: null.clone(),
            }),
        )?))
    }
}
