//! Project direct immutable member/call inputs into the composition kernel.
use super::*;
use crate::{
    formula::Metadata,
    semantic_plan::{application as kernel, membership::Population},
};
impl Evaluator {
    pub(super) fn application_call(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(id) = input {
                let (formula, value) = fetch(id)?;
                value.validate_inputs(&formula)?;
                if let Value::Error(cause) = &value.value {
                    return Err(cause.clone().into());
                }
                inputs.push((id.clone(), value));
            }
        }
        let arguments = formula.literals["arguments"]
            .as_array()
            .ok_or("at needs one receiver")?;
        if arguments.len() != 1 || arguments[0]["input"].as_u64() != Some(1) || inputs.len() != 2 {
            return Err("at needs one receiver".into());
        }
        self.application(
            &inputs[1].0,
            &inputs[1].1,
            &inputs[0].0,
            &inputs[0].1,
            fetch,
        )
    }
    pub(super) fn application(
        &mut self,
        receiver_id: &CellId,
        receiver: &Completed,
        selected_id: &CellId,
        selected: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        self.application_narrowed(receiver_id, receiver, selected_id, selected, None, fetch)
    }
    /// Case narrows only its branch's receiver analysis. The immutable receiver
    /// and its logical source remain direct inputs of the surrounding operation.
    pub(super) fn application_narrowed(
        &mut self,
        receiver_id: &CellId,
        receiver: &Completed,
        selected_id: &CellId,
        selected: &Completed,
        narrowed: Option<&str>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let (plan, dtype) = match (&selected.value, &selected.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) => (plan, dtype),
            (Value::Error(cause), _) => return Err(cause.clone().into()),
            _ => return Err("selected member is not a metric".into()),
        };
        let (receiver_type, domain) = match &receiver.r#type {
            StaticType::Metric(dtype) => (dtype.result.clone(), dtype.domain.clone()),
            StaticType::Set(dtype) => (dtype.clone(), dtype.clone()),
            StaticType::Literal(dtype) => (
                dtype.clone(),
                Type::Base(super::super::identity::BaseIdentity::Builtin(
                    super::super::identity::BuiltinKind::Unit,
                )),
            ),
            _ => return Err("member receiver is not a dimension or metric".into()),
        };
        let receiver_type = match narrowed {Some(dtype) => dtype.to_owned(), None => receiver_type.restore(&mut self.sets)?};
        let metric_domain = dtype.domain.restore(&mut self.sets)?;
        let result = dtype.result.restore(&mut self.sets)?;
        let source = Source::Input(selected_id.clone());
        let (selected_formula, _) = fetch(selected_id)?;
        let resolved =
            super::super::values::resolve_source(&plan.source, &selected_formula, |id| {
                let (formula, value) = fetch(id)?;
                value.validate_inputs(&formula)?;
                Ok((formula, value.value))
            })?;
        // Aggregation remains total on its key domain, including empty groups.
        let mut dynamic = resolved.dynamic_population(false);
        if dynamic {
            if let Value::Set {
                source: Some(source),
                ..
            } = &receiver.value
            {
                let (formula, _) = fetch(receiver_id)?;
                let receiver_source =
                    super::super::values::resolve_source(source, &formula, |id| {
                        let (formula, value) = fetch(id)?;
                        value.validate_inputs(&formula)?;
                        Ok((formula, value.value))
                    })?;
                dynamic = receiver_source.comparison_key()? != resolved.comparison_key()?;
            }
        }
        let population = Population {
            target: metric_domain.clone(),
            kind: crate::semantics::storage_kind(&mut self.sets, &metric_domain)?,
            candidate: Expr::Node(Box::new(Expression::Field {
                meta: Metadata::default(),
                plan: source.clone(),
                name: "__typeql_fact_identity".into(),
            })),
            source,
            dynamic,
        };
        let output = kernel::apply(
            &mut self.sets,
            kernel::Input {
                function: selected_id.clone(),
                receiver: receiver_id.clone(),
                receiver_type,
                domain: metric_domain,
                result,
                population,
            },
            &self.types,
        )?;
        let mut properties = plan.properties.clone();
        properties.nullable = output.analysis.nullable;
        if output.analysis.empty {
            properties.unused = false;
            properties.unused_origins = None;
        }
        Completed::new(
            Value::Metric(MetricPlan {
                shape: plan.shape,
                source: if matches!(receiver.r#type, StaticType::Literal(_)) {
                    Source::Unit
                } else {
                    Source::Input(receiver_id.clone())
                },
                formula: output.expression.clone(),
                expression: output.expression,
                properties,
                unique: plan.unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &output.analysis.returns)?,
            }),
        )
    }
}
