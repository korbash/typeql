//! Project direct immutable member/call inputs into the composition kernel.
use super::*;
use crate::{
    formula::Metadata,
    semantic_plan::{application as kernel, domains::Domain, membership::Population, Lookup},
    temporal::Builtins,
};
impl Evaluator {
    pub(super) fn lookup_call(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let method = formula.literals["method"].as_str().ok_or("lookup has no method")?;
        let mut inputs = formula.inputs.iter().filter_map(|input| match input {
            CellInput::Cell(id) => Some(id),
            _ => None,
        });
        let function = inputs.next().ok_or("lookup needs a metric")?;
        let receiver = inputs.next().ok_or("lookup needs a receiver")?;
        let arguments = formula.literals["arguments"].as_array().ok_or("lookup needs a receiver")?;
        if inputs.next().is_some() || arguments.first().and_then(|arg| arg["input"].as_u64()) != Some(1) {
            return Err(format!("{method} needs a scalar receiver").into());
        }
        let (function_formula, target) = fetch(function)?;
        target.validate_inputs(&function_formula)?;
        let (receiver_formula, input) = fetch(receiver)?;
        input.validate_inputs(&receiver_formula)?;
        let (plan, dtype) = match (&target.value, &target.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) if plan.shape == crate::model::MetricShape::Scalar => (plan, dtype),
            (Value::Error(cause), _) => return Err(cause.clone().into()),
            _ => return Err(format!("{method} requires a scalar metric").into()),
        };
        let (receiver_type, domain, source) = match (&input.value, &input.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype)) if plan.shape == crate::model::MetricShape::Scalar =>
                (&dtype.result, dtype.domain.clone(), Source::Input(receiver.clone())),
            (Value::Set { .. }, StaticType::Set(dtype)) =>
                (dtype, dtype.clone(), Source::Input(receiver.clone())),
            (Value::Literal { .. }, StaticType::Literal(dtype)) =>
                (dtype, Type::capture(&self.sets, self.types.get("Unit")?)?, Source::Unit),
            (Value::Error(cause), _) => return Err(cause.clone().into()),
            _ => return Err(format!("{method} needs a scalar receiver").into()),
        };
        let (lookup, key, result) = if method == "asof" {
            let next = match arguments.as_slice() {
                [_] => false,
                [_, options] if options["kind"] == "nil" => false,
                [_, options] if options["kind"] == "table" => {
                    let options = options["entries"].as_object().ok_or("asof expects an options table")?;
                    match options.get("s:fallback") {
                        None if options.is_empty() => false,
                        Some(value) if options.len() == 1 && value["value"] == "next" => true,
                        Some(value) if options.len() == 1 && value["value"] == "none" => false,
                        _ => return Err("asof fallback must be 'next' or 'none'".into()),
                    }
                }
                _ => return Err("asof expects one receiver and optional fallback".into()),
            };
            let source = super::super::values::resolve_source(&plan.source, &function_formula, |id| {
                let (formula, value) = fetch(id)?;
                value.validate_inputs(&formula)?;
                Ok((formula, value.value))
            })?;
            if !matches!(source, Source::Group { dimensions, .. } if dimensions.len() == 1) {
                return Err("asof requires exactly one grouping key".into());
            }
            let key = dtype.domain.restore(&mut self.sets)?;
            if !matches!(crate::semantics::storage_kind(&mut self.sets, &key)?.as_str(),
                "number" | "string" | "date" | "datetime" | "time")
            {
                return Err("asof requires an ordered grouping key".into());
            }
            (Lookup::Asof { next }, key, &dtype.result)
        } else {
            if arguments.len() != 1 {
                return Err("inverse expects one receiver".into());
            }
            if !plan.unique {
                return Err("metric is not invertible".into());
            }
            (Lookup::Inverse, dtype.result.restore(&mut self.sets)?, &dtype.domain)
        };
        let null = self.types.get("Null")?;
        let receiver_type = receiver_type.restore(&mut self.sets)?;
        let nonnull = crate::set_ops::nonnull(&mut self.sets, &receiver_type, null)?;
        if !self.sets.subtype(&nonnull, &key)? {
            return Err(format!("{method} receiver is incompatible with the lookup key").into());
        }
        let empty = self.sets.is_empty(&nonnull)?;
        let (expression, result) = if empty {
            (Expr::Node(Box::new(Expression::Null { meta: Metadata::default() })), null.into())
        } else {
            let result = result.restore(&mut self.sets)?;
            let result = self.sets.combine("union", &result, null)?;
            (Expr::Lookup { function: function.clone(), receiver: receiver.clone(), lookup }, result)
        };
        let mut properties = plan.properties.clone();
        properties.nullable = true;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,
                formula: expression.clone(),
                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType { domain, result: Type::capture(&self.sets, &result)? }),
        )
    }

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
        let mut result = dtype.result.restore(&mut self.sets)?;
        let source = Source::Input(selected_id.clone());
        let (selected_formula, _) = fetch(selected_id)?;
        let resolved =
            super::super::values::resolve_source(&plan.source, &selected_formula, |id| {
                let (formula, value) = fetch(id)?;
                value.validate_inputs(&formula)?;
                Ok((formula, value.value))
            })?;
        // Defined(f) proves an observation for f. A known populated group
        // with identical input and keys also proves a non-null observation
        // for any aggregate whose input is non-null on every fact in that group.
        if let Value::Set { plan: domain, source, .. } = &receiver.value {
            let mut defined = matches!(domain, super::super::values::SetPlan::Defined(metric) if metric == selected_id);
            if !defined && plan.properties.nullable && matches!(&resolved, Source::Group { dimensions, .. } if !dimensions.is_empty()) {
                if let (Some(source), Expr::Node(node)) = (source, &plan.expression) {
                    if let Expression::Aggregate { metric, .. } = node.as_ref() {
                        let observed = match metric {
                            Expr::Node(node) => matches!(node.as_ref(), Expression::Literal { value, .. } if !value.is_null()),
                            Expr::Input(input) => {
                                let (formula, value) = fetch(input)?;
                                value.validate_inputs(&formula)?;
                                matches!(value.value, Value::Metric(plan) if !plan.properties.nullable)
                            }
                            _ => false,
                        };
                        if observed {
                            let (formula, _) = fetch(receiver_id)?;
                            let population = super::super::values::resolve_source(source, &formula, |id| {
                                let (formula, value) = fetch(id)?;
                                value.validate_inputs(&formula)?;
                                Ok((formula, value.value))
                            })?;
                            defined = resolved.covers(&population)?;
                        }
                    }
                }
            }
            if defined {
                result = crate::set_ops::nonnull(&mut self.sets, &result, self.types.get("Null")?)?;
            }
        }
        // Aggregation remains total on its key domain, including empty groups.
        let mut dynamic = resolved.dynamic_population(false);
        if dynamic && matches!(&receiver.value, Value::Set { .. }) {
            let (receiver_formula, _) = fetch(receiver_id)?;
            if let (Some(domain), Some(receiver)) = (
                Domain::metric(&selected_formula, selected, fetch)?,
                Domain::dimension(&receiver_formula, receiver, fetch)?,
            ) {
                dynamic = !domain.covers(&mut self.sets, &receiver)?;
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
            parameter: false,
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
        let unique = plan.unique && !properties.nullable && match &receiver.value {
            Value::Set { .. } => true,
            Value::Metric(receiver) => receiver.unique,
            _ => false,
        };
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
                unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &output.analysis.returns)?,
            }),
        )
    }
}
