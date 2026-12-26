//! Project direct immutable member/call inputs into the composition kernel.
use super::*;
use crate::formula::ExpressionKind;
use crate::{
    formula::{Branch, Metadata},
    semantic_plan::{
        application as kernel,
        domains::Domain,
        membership::{self as checks, Population},
        Lookup,
    },
};
use cell_operation::{Argument as Syntax, Datum};
/// A decision about fixed inputs. Branch assumptions never enter a saved
/// cell or the name selector.
struct Applied<'a> {
    plan: &'a MetricPlan,
    domain: Type,
    metric_domain: Type,
    dynamic: bool,
    analysis: kernel::Analysis,
}

fn population(
    selected: CellId,
    target: Type,
    dynamic: bool,
    static_source: Option<ResolvedSource>,
) -> Result<Population> {
    let source = Source::Input(selected);
    Ok(Population {
        kind: target.storage_kind()?,
        target,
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
        static_source,
    })
}

/// Only a known ID source proves membership. Two ID types may overlap
/// while their populations do not, so type compatibility alone cannot
/// justify eliding an inverse lookup.
fn on_id_image(
    function: &CellId,
    operation: &CellFormula,
    argument: &CellId,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    if !matches!(
        operation.operation,
        Operation::Call {
            method: Method::Id,
            ..
        }
    ) {
        return Ok(false);
    }
    let Some(CellInput::Cell(original)) = operation.inputs.first() else {
        return Ok(false);
    };
    if !matches!(fetch.read(original)?.1.r#type, StaticType::Set(_)) {
        // For ID(f(x)) inversion must still recover x, not f(x).
        return Ok(false);
    }
    if argument == function {
        return Ok(true);
    }
    let Some((image, _, path)) = crate::semantic_plan::subject::image_projection(*argument, fetch)?
    else {
        return Ok(false);
    };
    let (definition, _) = fetch.read(&image)?;
    Ok(path.is_empty()
        && matches!(definition.operation, Operation::Image)
        && definition.inputs.first() == Some(&CellInput::Cell(*function)))
}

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
            let source = source::for_cell(function, fetch)?;
            if !matches!(source.kind(), Kind::Group { key: Some(_), .. }) {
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
        // A whole projection of this very image needs no lookup.
        if method == Method::Inverse
            && !nonnull.is_empty()?
            && on_id_image(function, &function_formula, receiver, fetch)?
        {
            let expression = super::super::product::project_role(
                Expr::Input(*receiver),
                key,
                crate::semantic_plan::identity::ID_ROLE,
                null,
            )?;
            return Completed::new(
                Value::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source,
                    expression,
                    properties: crate::metric_properties::Properties {
                        nullable: !result.disjoint(null)?,
                    },
                    unique: result.disjoint(null)?,
                }),
                StaticType::Metric(MetricType {
                    domain,
                    result: result.clone(),
                }),
            );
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
        // `f:at(x)` names no metric: the argument is a key of the built
        // expression. A key outside its domain is a mismatch of key types.
        let passed = match &inputs[1].1.r#type {
            StaticType::Metric(dtype) => Some(&dtype.result),
            StaticType::Set(dtype) | StaticType::Literal(dtype) => Some(dtype),
            _ => None,
        };
        if let (StaticType::Metric(function), Some(passed)) = (&inputs[0].1.r#type, passed) {
            let null = self.builtins.require("Null")?;
            if !passed.subtype(null)? && passed.disjoint(&function.domain)? {
                return Err(key_mismatch(&function.domain, passed, null)?.into());
            }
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
        constraints: Option<&super::case::FilterConstraints>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let Applied {
            plan,
            domain,
            metric_domain,
            dynamic,
            analysis,
        } = self.analyze_application(
            receiver_id,
            receiver,
            selected_id,
            selected,
            narrowed,
            covered,
            constraints,
            fetch,
        )?;
        let population = population(*selected_id, metric_domain, dynamic, None)?;
        let expression = kernel::expression(*selected_id, *receiver_id, population, &analysis)?;
        let mut properties = plan.properties.clone();
        properties.nullable = analysis.nullable();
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

                expression,
                properties,
                unique,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: analysis.returns,
            }),
        )
    }

    /// One statically selected function over disjoint populations. Lower it
    /// to the ordinary CASE and Apply expressions, testing membership rather
    /// than the result of a branch (which may itself legitimately be NULL).
    pub(super) fn piecewise_application(
        &mut self,
        (receiver_id, receiver): &(CellId, Completed),
        selected: &[(CellId, Completed)],
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Completed> {
        let (input, domain) = match &receiver.r#type {
            StaticType::Metric(dtype) => (&dtype.result, &dtype.domain),
            StaticType::Set(dtype) => (dtype, dtype),
            _ => return Err("member receiver is not a dimension or metric".into()),
        };
        let null = self.builtins.require("Null")?.clone();
        let receiver_domain = Domain::receiver_cell(receiver_id, fetch)?
            .unwrap_or_else(|| Domain::typed(input.clone()));
        let mut branches = Vec::new();
        let mut returns = Vec::new();
        let mut domains = Vec::new();
        for (function, value) in selected {
            let exact = Domain::metric_cell(function, fetch)?.ok_or_else(broken("missing branch domain"))?;
            // A case branch may narrow a previously selected function to
            // just part of its domain. Keep the saved selection, but never
            // apply a disjoint branch to this narrowed receiver.
            if receiver_domain.disjoint(&exact)? {
                continue;
            }
            let applied = self.analyze_application(
                receiver_id,
                receiver,
                function,
                value,
                None,
                false,
                None,
                fetch,
            )?;
            let check = crate::membership::Check::Lookup(applied.metric_domain.clone());
            let target = population(
                *function,
                applied.metric_domain,
                applied.dynamic,
                exact.declared_root().map(|_| exact.population().clone()),
            )?;
            let when = checks::build(&check, &Expr::Input(*receiver_id), &[target])?;
            branches.push(Branch {
                when,
                then_value: Expr::Apply {
                    function: *function,
                    receiver: *receiver_id,
                },
            });
            // Membership excludes this branch's outer application guards.
            // Preserve a nullable property even when the whole function covers.
            returns.push(
                if applied.analysis.presence == kernel::Presence::MayBeNull {
                    applied.analysis.returns
                } else {
                    applied.analysis.returns.without_null(&null)?
                },
            );
            domains.push(exact);
        }
        if domains.is_empty()
            || !Domain::union(&domains.iter().collect::<Vec<_>>())?.covers(&receiver_domain)?
        {
            returns.push(null.clone());
        }
        let result = Type::join_parts(returns)?;
        let nullable = !result.disjoint(&null)?;
        let default = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Null {},
        }));
        let expression = if branches.is_empty() {
            default
        } else {
            Expr::Node(Box::new(Expression {
                meta: Metadata {
                    ordered_case: true,
                    ..Default::default()
                },
                kind: ExpressionKind::Case { branches, default },
            }))
        };
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(*receiver_id),
                expression,
                properties: crate::metric_properties::Properties { nullable },
                // Individual inverses do not prove disjoint images.
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result,
            }),
        )
    }

    /// Analyze the exact selected member for an editor request without
    /// building a graph of temporary applications for all completions.
    pub(crate) fn member_analysis(
        &mut self,
        receiver_id: &CellId,
        receiver: &Completed,
        selected_id: &CellId,
        selected: &Completed,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<kernel::Analysis> {
        Ok(self
            .analyze_application(
                receiver_id,
                receiver,
                selected_id,
                selected,
                None,
                false,
                None,
                fetch,
            )?
            .analysis)
    }

    fn analyze_application<'a>(
        &mut self,
        receiver_id: &CellId,
        receiver: &Completed,
        selected_id: &CellId,
        selected: &'a Completed,
        narrowed: Option<&Type>,
        covered: bool,
        constraints: Option<&super::case::FilterConstraints>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Applied<'a>> {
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
        // A state proven to lie in some branches of its history has the
        // fields of those branches only.
        if crate::history::reference_type(&metric_domain) {
            if let Some(bound) = self.history_receiver_bound(*selected_id, &receiver_type, fetch)? {
                result = result.restrict(&bound)?;
            }
        }
        use kernel::Presence;
        let mut presence = Presence::Total;
        use super::super::source::{self, Kind};
        let resolved = source::for_cell(selected_id, fetch)?;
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
                        defined = kernel::direct_set_metric(&observed.value, fetch)?
                            == Some(*selected_id);
                    }
                }
            }
            if defined {
                presence = Presence::Defined;
            } else if plan.properties.nullable
                && matches!(resolved.kind(), Kind::Group { key: Some(_), .. })
            {
                if let (Some(_), Expr::Node(node)) = (source, &plan.expression) {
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
                            let population = source::for_cell(receiver_id, fetch)?;
                            if resolved.covers(&population)? {
                                presence = Presence::ObservedGroup;
                            }
                        }
                    }
                }
            }
            if matches!(presence, Presence::Defined | Presence::ObservedGroup) {
                result = result.without_null(self.builtins.require("Null")?)?;
            }
            if matches!(source, Some(Source::Input(_) | Source::Filter { .. })) {
                if plan.properties.nullable && presence == Presence::Total {
                    presence = Presence::Refined;
                }
                result = match constraints {
                    Some(constraints) => self.apply_filter_constraints(
                        *selected_id,
                        &crate::semantic_plan::subject::term(selected_id, fetch)?,
                        result,
                        constraints,
                        fetch,
                    )?,
                    None => self.filtered_value_type(receiver_id, selected_id, result, fetch)?,
                };
            } else if plan.properties.nullable {
                result = self.unfiltered_field_type(*selected_id, result, fetch)?;
            }
        }
        // Aggregates already account for empty observations in their result.
        // A non-null value at the grain of populated groups (such as a row
        // number) can still be absent when applied to a key outside those rows.
        let keyed_group = matches!(resolved.kind(), Kind::Group { key: Some(_), .. });
        let mut dynamic =
            !covered && (resolved.dynamic(false) || keyed_group && !plan.properties.nullable);
        if dynamic && crate::history::total_key_image(&metric_domain, &resolved, fetch)? {
            dynamic = false;
        }
        // Enumerated facts exist. A reference only promises its target set.
        let mut promised = false;
        if dynamic {
            // A present reference can promise a filtered target even though
            // the reference is optional. Only omit null from this proof if
            // the outer application separately guards it.
            let facts = if metric_domain.disjoint(self.builtins.require("Null")?)? {
                Domain::values_cell(receiver_id, fetch)?
            } else {
                Domain::receiver_cell(receiver_id, fetch)?
            };
            if let (Some(domain), Some(facts)) = (
                Domain::metric_cell(selected_id, fetch)?,
                facts,
            ) {
                let covered = domain.covers(&facts)?;
                promised = covered && !matches!(receiver.value, Value::Set { .. });
                dynamic = !covered;
            }
        }
        // A lookup of a state or profile can miss. The structural key of
        // Known is already carried by a present reference, and a present
        // `K.latest` is a state found in the history itself. The composition
        // kernel still checks the receiver for null and domain coverage.
        if crate::history::reference_type(&metric_domain) {
            let lookup = match Domain::dimension_cell(receiver_id, fetch)? {
                None => true,
                Some(set) => {
                    let population = set.population().unfiltered();
                    // Domain already reduces a complete history key image
                    // to its nominal population. Compare canonical populations.
                    population.observed_key().is_some()
                        && Domain::metric_cell(selected_id, fetch)?.is_none_or(|owner| {
                            owner.population().unfiltered().id() != population.id()
                        })
                }
            };
            if lookup
                && !crate::history::is_known_key(selected_id, fetch)?
                && !crate::history::is_latest_state(receiver_id, fetch)?
            {
                result = result.union(self.builtins.require("Null")?)?;
            }
        }
        let mut analysis = kernel::analyze(
            &receiver_type,
            &metric_domain,
            &result,
            dynamic,
            presence,
            &self.builtins,
        )?;
        analysis.guard_target = promised && !analysis.empty;
        Ok(Applied {
            plan,
            domain,
            metric_domain,
            dynamic: dynamic || promised,
            analysis,
        })
    }
}

/// The first role whose types cannot meet explains a mismatch of tuple keys.
fn key_mismatch(expected: &Type, passed: &Type, null: &Type) -> Result<String> {
    let mut message = format!(
        "at: the key has type {}, the expression is defined on {}",
        passed.qualified()?,
        expected.qualified()?
    );
    if let (Some(expected), Some(passed)) =
        (expected.product_layout(null)?, passed.product_layout(null)?)
    {
        for field in expected.iter() {
            let Some(other) = passed.iter().find(|other| other.name == field.name) else {
                continue;
            };
            if other.dtype.without_null(null)?.disjoint(&field.dtype)? {
                message.push_str(&format!(
                    "; role {} has type {}, expected {}",
                    field.name,
                    other.dtype.qualified()?,
                    field.dtype.qualified()?
                ));
                break;
            }
        }
    }
    Ok(message)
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
