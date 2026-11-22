//! Ordered choice over direct immutable cells. Initial construction and saved
//! substitution enter this same typed body; narrowing never filters its source.
use super::*;
use crate::formula::ExpressionKind;
use crate::formula::{Branch, Metadata};
use crate::semantic_plan::domains::Domain;
impl Evaluator {
    fn case_value(
        &mut self,
        receiver: &Input,
        value: &Input,
        narrowed: Option<&Type>,
        population: Option<&super::super::values::ResolvedSourceKey>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<(Expr, Type)> {
        match (&value.value.value, &value.value.r#type) {
            (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                Ok((Expr::Input(value.cell.clone()), dtype.clone()))
            }
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "case branch")?;
                // Values already computed on the receiver's exact domain are
                // ordinary scalar operands. A narrower function is pulled back
                // through the original receiver, using branch-local analysis.
                let same_domain = if let (Some(receiver), Some(branch)) = (
                    Domain::metric(&receiver.formula, &receiver.value, fetch)?,
                    Domain::metric(&value.formula, &value.value, fetch)?,
                ) {
                    receiver.equivalent(&branch)?
                } else {
                    false
                };
                let resolved = super::super::values::resolve_source(
                    &plan.source,
                    &value.formula,
                    &mut *fetch,
                )?;
                if same_domain {
                    let receiver = self.check_operand(receiver, fetch)?;
                    let source = resolved.comparison_key()?;
                    if source != receiver.source_key && !matches!(resolved, Source::Unit) {
                        return Err(format!(
                            "metric source mismatch: {source} vs {}",
                            receiver.source_key
                        )
                        .into());
                    }
                }
                if same_domain || matches!(resolved, Source::Unit) {
                    let result = match narrowed {
                        Some(narrowed) if value.cell == receiver.cell => {
                            dtype.result.intersection(narrowed)?
                        }
                        _ => dtype.result.clone(),
                    };
                    return Ok((Expr::Input(value.cell.clone()), result));
                }
                let applied = self.application_narrowed(
                    &receiver.cell,
                    &receiver.value,
                    &value.cell,
                    &value.value,
                    narrowed,
                    fetch,
                )?;
                let (Value::Metric(plan), StaticType::Metric(dtype)) =
                    (applied.value, applied.r#type)
                else {
                    return Err("case branch application did not produce a metric".into());
                };
                // A dimension branch checks the exact runtime population. A
                // value defined on that same population is inside its domain
                // here, even when both populations share a wider static type.
                let result = if population.is_some_and(|population| {
                    resolved.comparison_key().ok().as_ref() == Some(population)
                }) {
                    match &value.value.r#type {
                        StaticType::Metric(dtype) => dtype.result.clone(),
                        _ => unreachable!(),
                    }
                } else {
                    dtype.result.clone()
                };
                Ok((plan.expression, result))
            }
            _ => Err("case branch expects a scalar value or metric".into()),
        }
    }
    pub(super) fn case(
        &mut self,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Completed> {
        let inputs = self.check_inputs(formula, fetch)?;
        if inputs.len() < 2 || inputs.len() % 2 != 0 {
            return Err("case needs a receiver, condition/value pairs and default".into());
        }
        let receiver = &inputs[0];
        let operand = self.check_operand(receiver, fetch)?;
        let domain = match &receiver.value.r#type {
            StaticType::Metric(dtype) => dtype.domain.clone(),
            StaticType::Set(dtype) => dtype.clone(),
            StaticType::Literal(_) => Type::Base(super::super::identity::BaseIdentity::Builtin(
                super::super::identity::BuiltinKind::Unit,
            )),
            _ => return Err("case needs a dimension or metric receiver".into()),
        };
        let default = inputs.last().unwrap();
        let (default, default_type) = self.case_value(receiver, default, None, None, fetch)?;
        // Dimension receivers test their current fact. A metric receiver tests
        // its result, which need not belong to its input population.
        let mut uncovered = if matches!(receiver.value.r#type, StaticType::Set(_)) {
            let resolved =
                super::super::values::resolve_source(&operand.source, formula, &mut *fetch)?;
            let populations = match resolved {
                Source::Union(parts) => parts,
                source => vec![source],
            };
            Some(
                populations
                    .iter()
                    .map(Source::comparison_key)
                    .collect::<Result<std::collections::BTreeSet<_>>>()?,
            )
        } else {
            None
        };
        let mut returns = Type::empty();
        let mut remaining = operand.value_type.clone();
        let mut branches = Vec::new();
        for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
            let condition = &pair[0];
            let mut branch_population = None;
            let mut possible = !remaining.is_empty()?;
            let (when, narrowed) = match (&condition.value.value, &condition.value.r#type) {
                (Value::Metric(_), StaticType::Metric(dtype)) => {
                    let declared = dtype.result.clone();
                    let kind = declared.storage_kind()?;
                    if !matches!(
                        kind,
                        crate::storage_kind::StorageKind::Boolean
                            | crate::storage_kind::StorageKind::Null
                    ) {
                        return Err("case condition must be a set or Bool metric".into());
                    }
                    let (when, key) = self.case_value(receiver, condition, None, None, fetch)?;
                    let true_type = self.builtins.require("Bool")?.literal(&true.into())?;
                    possible &= !key.disjoint(&true_type)?;
                    if key.subtype(&true_type)? {
                        remaining = Type::empty();
                    }
                    (when, None)
                }
                (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                    let key = dtype.clone();
                    if key.storage_kind()? == crate::storage_kind::StorageKind::Boolean {
                        let true_type = self.builtins.require("Bool")?.literal(&true.into())?;
                        possible &= !key.disjoint(&true_type)?;
                        if key.subtype(&true_type)? {
                            remaining = Type::empty();
                        }
                        (Expr::Input(condition.cell.clone()), None)
                    } else {
                        let narrowed = remaining.intersection(&key)?;
                        possible &= !narrowed.is_empty()?;
                        let complement = key.negate();
                        remaining = remaining.intersection(&complement)?;
                        let check = crate::membership::symbolic(
                            &operand.value_type,
                            &key,
                            &self.builtins,
                            false,
                        )?;
                        (
                            super::super::membership::build(
                                &check,
                                &Expr::Input(receiver.cell.clone()),
                                &[],
                            )?,
                            Some(narrowed),
                        )
                    }
                }
                (Value::Set { .. }, StaticType::Set(_)) => {
                    let (target, population) = self.membership_target(condition, fetch)?;
                    if let Some(population) = &population {
                        let source = super::super::values::resolve_source(
                            &population.source,
                            formula,
                            &mut *fetch,
                        )?;
                        let key = source.comparison_key()?;
                        if let Some(uncovered) = &mut uncovered {
                            uncovered.remove(&key);
                        }
                        branch_population = Some(key);
                    }
                    let narrowed = remaining.intersection(&target)?;
                    possible &= !narrowed.is_empty()?;
                    if !population.as_ref().is_some_and(|p| p.dynamic) {
                        let complement = target.negate();
                        remaining = remaining.intersection(&complement)?;
                    }
                    let check = crate::membership::symbolic(
                        &operand.value_type,
                        &target,
                        &self.builtins,
                        population.as_ref().is_some_and(|p| p.dynamic),
                    )?;
                    let populations = population
                        .into_iter()
                        .map(|p| {
                            Ok(super::super::membership::Population {
                                target: p.target,
                                kind: p.kind,
                                candidate: p.candidate,
                                source: p.source,
                                dynamic: p.dynamic,
                                parameter: p.parameter,
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let when = super::super::membership::build(
                        &check,
                        &Expr::Input(receiver.cell.clone()),
                        &populations,
                    )?;
                    (when, Some(narrowed))
                }
                _ => return Err("case condition must be a set or Bool metric".into()),
            };
            let (then_value, result) = self.case_value(
                receiver,
                &pair[1],
                narrowed.as_ref(),
                branch_population.as_ref(),
                fetch,
            )?;
            if possible {
                returns = returns.union(&result)?;
            }
            branches.push(Branch { when, then_value });
        }
        if !remaining.is_empty()? && uncovered.is_none_or(|parts| !parts.is_empty()) {
            returns = returns.union(&default_type)?;
        }
        let nullable = !returns.disjoint(self.builtins.require("Null")?)?;
        let expression = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Case { branches, default },
        }));
        let properties = inferred_properties(crate::model::MetricShape::Scalar, nullable, &inputs);
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(receiver.cell.clone()),

                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: returns,
            }),
        )
    }
}
