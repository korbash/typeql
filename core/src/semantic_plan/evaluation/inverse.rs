//! `expr:with_inverse(f)` (semantics §5.4): an explicit, trusted inverse
//! attached to a formula with one metric input. The formula keeps its plan
//! and type; the inverse body is an input of its cell, so it is part of the
//! `CellId`. Only types are checked, never `f(g(x)) = x`.
use super::*;
use crate::invertibility::{forward_input, metric_leaves};

impl Evaluator {
    pub(super) fn inverse(
        &mut self,
        formula: &CellFormula,
        method: Method,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        let forward = inputs.first().ok_or("with_inverse needs a formula")?;
        let (Value::Metric(plan), StaticType::Metric(dtype)) =
            (&forward.value.value, &forward.value.r#type)
        else {
            return Err("with_inverse: обратную можно задать только формуле-метрике".into());
        };
        let mut dyn_fetch = |id: &CellId| fetch(id);
        let input =
            forward_input(&forward.cell, &mut dyn_fetch)?.map_err(crate::CoreError::from)?;
        match (method, inputs.len()) {
            (Method::InverseValue, 1) => {}
            (Method::WithInverse, 2) => {
                let body = &inputs[1];
                let StaticType::Metric(body_type) = &body.value.r#type else {
                    return Err(
                        "with_inverse: функция должна вернуть выражение от своего аргумента".into(),
                    );
                };
                let parameter = crate::invertibility::inverse_value(forward.cell).id()?;
                let leaves = metric_leaves(&body.cell, &mut dyn_fetch)?;
                if leaves != [parameter] {
                    return Err("with_inverse: функция должна вернуть выражение от своего аргумента и литералов".into());
                }
                let (_, input_value) = dyn_fetch(&input)?;
                let StaticType::Metric(input_type) = &input_value.r#type else {
                    return Err("with_inverse: вход формулы должен быть метрикой".into());
                };
                let null = self.builtins.require("Null")?.clone();
                let returned = body_type.result.without_null(&null)?;
                let expected = input_type.result.without_null(&null)?;
                if returned.is_empty()?
                    || returned.disjoint(&expected)?
                    || returned.storage_kind()? != expected.storage_kind()?
                {
                    return Err(format!(
                        "with_inverse: обратная должна вернуть {}, а возвращает {}",
                        expected.presentation()?,
                        returned.presentation()?
                    )
                    .into());
                }
            }
            _ => return Err("with_inverse expects one function".into()),
        }
        // The same value as the forward formula, read through its cell.
        Completed::new(
            Value::Metric(MetricPlan {
                expression: Expr::Input(forward.cell),
                source: Source::Input(forward.cell),
                ..plan.clone()
            }),
            StaticType::Metric(dtype.clone()),
        )
    }
}
