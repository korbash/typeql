//! Project direct immutable member/call inputs into the composition kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::{
    formula::Metadata,
    semantic_plan::{application as kernel, domains::Domain, membership::Population, Lookup},
};
use cell_operation::{Argument as Syntax, Datum};
impl Evaluator {
    pub(super) fn lookup_call(
        &mut self,
        formula: &CellFormula,
        method: Method,
        arguments: &[Syntax],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let name = method.name();
        let mut inputs = formula.inputs.iter().filter_map(|input| match input {
            CellInput::Cell(id) => Some(id),
            _ => None,
        });
        let function = inputs.next().ok_or("lookup needs a metric")?;
        let receiver = inputs.next().ok_or("lookup needs a receiver")?;
        let selected = if matches!(formula.operation, Operation::DiscriminatedInverse) {
            Some(
                *inputs
                    .next()
                    .ok_or("discriminated inverse needs a condition")?,
            )
        } else {
            None
        };
        if inputs.next().is_some() || arguments.first().and_then(Syntax::input) != Some(1) {
            return Err(format!("{name} needs a scalar receiver").into());
        }
        let (function_formula, target) = fetch.read(function)?;
        target.validate_inputs(&function_formula)?;
        let (receiver_formula, input) = fetch.read(receiver)?;
        input.validate_inputs(&receiver_formula)?;
        let (plan, dtype) = match (&target.value, &target.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype))
                if plan.shape == crate::model::MetricShape::Scalar =>
            {
                (plan, dtype)
            }
            (Value::Error(cause), _) => return Err(cause.clone().into()),
            _ => return Err(format!("{name} requires a scalar metric").into()),
        };
        let (receiver_type, domain, source) = match (&input.value, &input.r#type) {
            (Value::Metric(plan), StaticType::Metric(dtype))
                if plan.shape == crate::model::MetricShape::Scalar =>
            {
                (
                    &dtype.result,
                    dtype.domain.clone(),
                    Source::Input(receiver.clone()),
                )
            }
            (Value::Set { .. }, StaticType::Set(dtype)) => {
                (dtype, dtype.clone(), Source::Input(receiver.clone()))
            }
            (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                (dtype, self.builtins.require("Unit")?.clone(), Source::Unit)
            }
            (Value::Error(cause), _) => return Err(cause.clone().into()),
            _ => return Err(format!("{name} needs a scalar receiver").into()),
        };
        let (lookup, key, result) = if method == Method::Asof {
            let next = match arguments {
                [_] => false,
                [_, options] if options.is_null() => false,
                [_, options] if options.table().is_some() => {
                    options.validate_option_names(&["fallback"], "asof")?;
                    match options.option("fallback").filter(|value| !value.is_null()) {
                        None => false,
                        Some(value) if value.value().and_then(Datum::as_str) == Some("next") => {
                            true
                        }
                        Some(value) if value.value().and_then(Datum::as_str) == Some("none") => {
                            false
                        }
                        _ => return Err("asof fallback must be 'next' or 'none'".into()),
                    }
                }
                _ => return Err("asof expects one receiver and optional fallback".into()),
            };
            let source =
                super::super::values::resolve_source(&plan.source, &function_formula, &mut *fetch)?;
            if !matches!(
                source,
                Source::Group {
                    group_key: Some(_),
                    ..
                }
            ) {
                return Err("asof requires exactly one grouping key".into());
            }
            let key = &dtype.domain;
            if !matches!(
                key.storage_kind()?,
                crate::storage_kind::StorageKind::Number
                    | crate::storage_kind::StorageKind::String
                    | crate::storage_kind::StorageKind::Date
                    | crate::storage_kind::StorageKind::DateTime
                    | crate::storage_kind::StorageKind::Time
            ) {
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
            let lookup = if let Some(selected) = selected {
                Lookup::DiscriminatedInverse { selected }
            } else {
                Lookup::Inverse
            };
            (lookup, &dtype.result, &dtype.domain)
        };
        let null = self.builtins.require("Null")?;
        let nonnull = receiver_type.without_null(null)?;
        // `id⁻¹(k) = null` for `k` outside the image: an inverse receiver only
        // has to overlap the key type, e.g. a tuple with a nullable component
        // (semantics.md §5.1). An ordered asof key must be a subtype.
        let compatible = if matches!(
            lookup,
            Lookup::Inverse | Lookup::DiscriminatedInverse { .. }
        ) {
            nonnull.is_empty()? || !nonnull.intersection(key)?.is_empty()?
        } else {
            nonnull.subtype(key)?
        };
        if !compatible {
            return Err(format!("{name} receiver is incompatible with the lookup key").into());
        }
        let empty = nonnull.is_empty()?;
        let (expression, result) = if empty {
            (
                Expr::Node(Box::new(Expression {
                    meta: Metadata::default(),
                    kind: ExpressionKind::Null {},
                })),
                null.clone(),
            )
        } else {
            let result = result.union(null)?;
            (
                Expr::Lookup {
                    function: function.clone(),
                    receiver: receiver.clone(),
                    lookup,
                },
                result,
            )
        };
        let mut properties = plan.properties.clone();
        properties.nullable = true;
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source,

                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType { domain, result }),
        )
    }

    pub(super) fn application_call(
        &mut self,
        formula: &CellFormula,
        arguments: &[Syntax],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            if let CellInput::Cell(id) = input {
                let (formula, value) = fetch.read(id)?;
                value.validate_inputs(&formula)?;
                if let Value::Error(cause) = &value.value {
                    return Err(cause.clone().into());
                }
                inputs.push((id.clone(), value));
            }
        }

        if arguments.len() != 1 || arguments[0].input() != Some(1) || inputs.len() != 2 {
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
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        self.application_narrowed(
            receiver_id,
            receiver,
            selected_id,
            selected,
            None,
            false,
            None,
            fetch,
        )
    }
    /// Case narrows only its branch's receiver analysis. The immutable receiver
    /// and its logical source remain direct inputs of the surrounding operation.
    pub(super) fn application_narrowed(
        &mut self,
        receiver_id: &CellId,
        receiver: &Completed,
        selected_id: &CellId,
        selected: &Completed,
        narrowed: Option<&Type>,
        covered: bool,
        constraints: Option<&[(crate::recoverability::Term, Type)]>,
        fetch: &mut dyn crate::storage::ReadCells,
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
        let receiver_type = narrowed.cloned().unwrap_or(receiver_type);
        let metric_domain = dtype.domain.clone();
        let mut result = dtype.result.clone();
        let source = Source::Input(selected_id.clone());
        let (selected_formula, _) = fetch.read(selected_id)?;
        let resolved =
            super::super::values::resolve_source(&plan.source, &selected_formula, &mut *fetch)?;
        // Defined(f) proves an observation for f. A known populated group
        // with identical input and keys also proves a non-null observation
        // for any aggregate whose input is non-null on every fact in that group.
        if let Value::Set { source, .. } = &receiver.value {
            let mut defined = false;
            if plan.properties.nullable {
                if let Some(metric) = defined_observation(receiver, fetch)? {
                    defined = metric == *selected_id;
                    if !defined {
                        let (_, observed) = fetch.read(&metric)?;
                        if let Value::Metric(observed) = observed.value {
                            if let Expr::Apply { function, receiver } = observed.expression {
                                // A direct dimension read observes this metric on the
                                // displayed facts. A self-relation observes other facts.
                                if function == *selected_id {
                                    defined =
                                        matches!(fetch.read(&receiver)?.1.value, Value::Set { .. });
                                }
                            }
                        }
                    }
                }
            }
            if !defined
                && plan.properties.nullable
                && matches!(
                    &resolved,
                    Source::Group {
                        group_key: Some(_),
                        ..
                    }
                )
            {
                if let (Some(source), Expr::Node(node)) = (source, &plan.expression) {
                    if let Expression {
                        kind: ExpressionKind::Aggregate { metric, .. },
                        ..
                    } = node.as_ref()
                    {
                        let observed = match metric {
                            Expr::Node(node) => {
                                matches!(node.as_ref(), Expression { kind: ExpressionKind::Literal { value, .. }, .. } if !value.is_null())
                            }
                            Expr::Input(input) => {
                                let (formula, value) = fetch.read(input)?;
                                value.validate_inputs(&formula)?;
                                matches!(value.value, Value::Metric(plan) if !plan.properties.nullable)
                            }
                            _ => false,
                        };
                        if observed {
                            let (formula, _) = fetch.read(receiver_id)?;
                            let population = super::super::values::resolve_source(
                                source,
                                &formula,
                                &mut *fetch,
                            )?;
                            defined = resolved.covers(&population)?;
                        }
                    }
                }
            }
            if !defined && plan.properties.nullable {
                defined = super::support::filter_observes(receiver, selected_id, fetch)?;
            }
            if defined {
                result = result.without_null(self.builtins.require("Null")?)?;
            }
            if matches!(source, Some(Source::Input(_) | Source::Filter { .. })) {
                result = match constraints {
                    Some(constraints) => self.apply_filter_constraints(
                        &crate::recoverability::term(selected_id, fetch)?,
                        result,
                        constraints,
                    )?,
                    None => self.filtered_value_type(receiver_id, selected_id, result, fetch)?,
                };
            }
        }
        // Aggregates already account for empty observations in their result.
        // A non-null value at the grain of populated groups (such as a row
        // number) can still be absent when applied to a key outside those rows.
        let keyed_group = matches!(
            &resolved,
            Source::Group {
                group_key: Some(_),
                ..
            }
        );
        let mut dynamic = !covered
            && (resolved.dynamic_population(false) || keyed_group && !plan.properties.nullable);
        if dynamic && matches!(&receiver.value, Value::Set { .. }) {
            let (receiver_formula, _) = fetch.read(receiver_id)?;
            if let (Some(domain), Some(receiver)) = (
                Domain::metric(&selected_formula, selected, fetch)?,
                Domain::dimension(&receiver_formula, receiver, fetch)?,
            ) {
                dynamic = !domain.covers(&receiver)?;
            }
        }
        let population = Population {
            target: metric_domain.clone(),
            kind: metric_domain.storage_kind()?,
            candidate: Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Field {
                    plan: source.clone(),
                    name: crate::model::FACT_IDENTITY.into(),
                },
            })),
            source,
            dynamic,
            parameter: false,
            whole: false,
        };
        let output = kernel::apply(
            kernel::Input {
                function: selected_id.clone(),
                receiver: receiver_id.clone(),
                receiver_type,
                domain: metric_domain,
                result,
                population,
            },
            &self.builtins,
        )?;
        let mut properties = plan.properties.clone();
        properties.nullable = output.analysis.nullable;
        let unique = plan.unique
            && !properties.nullable
            && match &receiver.value {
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

                expression: output.expression,
                properties,
                unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: output.analysis.returns,
            }),
        )
    }
}

fn defined_observation(
    receiver: &Completed,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<Option<CellId>> {
    use super::super::values::SetPlan;
    // Named dimensions retain their exact population through their direct input.
    // Follow the alias only for this proof and keep its CellId in the application.
    let mut value = &receiver.value;
    let mut selected;
    while let Value::Set { plan, source } = value {
        if let SetPlan::Defined(metric) = plan {
            return Ok(Some(*metric));
        }
        let Some(Source::Input(input)) = source else {
            break;
        };
        let (formula, result) = fetch.read(input)?;
        if !matches!(
            formula.operation,
            Operation::NamedValue { .. } | Operation::PreparedFields(_) | Operation::Defined
        ) {
            break;
        }
        selected = result;
        value = &selected.value;
    }
    Ok(None)
}
