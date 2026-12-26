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
            if let (Value::Metric(_), StaticType::Metric(dtype)) =
                (&input.value.value, &input.value.r#type)
            {
                domain = dtype.domain.clone();
                let resolved = source::for_cell(&input.cell, fetch)?;
                if !resolved.comparison_key().is_unit() {
                    source = Source::Input(input.cell);
                    break;
                }
            }
        }
        let empty = domain.is_empty()?;
        Ok(Some(Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                expression: Expr::Node(Box::new(Expression {
                    meta: Default::default(),
                    kind: crate::formula::ExpressionKind::Null {},
                })),
                properties: crate::metric_properties::Properties { nullable: !empty },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: if empty { Type::empty() } else { null.clone() },
            }),
        )?))
    }
}
