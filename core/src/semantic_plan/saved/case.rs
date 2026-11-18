//! Ordered choice over direct immutable cells. Initial construction and saved
//! substitution enter this same typed body; narrowing never filters its source.
use super::*;
use crate::{
    formula::{Branch, Metadata},
    temporal::Builtins,
};
impl Evaluator {
    fn case_value(
        &mut self,
        receiver: &Input,
        value: &Input,
        narrowed: Option<&str>,
        population: Option<&super::super::values::ResolvedSourceKey>,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<(ExpressionPlan, String)> {
        match (&value.value.value, &value.value.r#type) {
            (Value::Literal { .. }, StaticType::Literal(dtype)) => Ok((
                Expr::Input(value.cell.clone()),
                dtype.restore(&mut self.sets)?,
            )),
            (Value::Metric(plan), StaticType::Metric(dtype)) => {
                crate::metrics::require_scalar(plan.shape, "case branch")?;
                // Values already computed on the receiver's exact domain are
                // ordinary scalar operands. A narrower function is pulled back
                // through the original receiver, using branch-local analysis.
                let same_domain = match &receiver.value.r#type {
                    StaticType::Metric(receiver_type) => {
                        receiver_type.domain.hash()? == dtype.domain.hash()?
                    }
                    _ => false,
                };
                let resolved =
                    super::super::values::resolve_source(&plan.source, &value.formula, |id| {
                        let (formula, value) = fetch(id)?;
                        Ok((formula, value.value))
                    })?;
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
                    return Ok((
                        Expr::Input(value.cell.clone()),
                        dtype.result.restore(&mut self.sets)?,
                    ));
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
                let result=if population.is_some_and(|population|resolved.comparison_key().ok().as_ref()==Some(population)) {
                    match &value.value.r#type {StaticType::Metric(dtype)=>dtype.result.restore(&mut self.sets)?,_=>unreachable!()}
                }else{dtype.result.restore(&mut self.sets)?};
                Ok((plan.expression,result))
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
        let resolved_receiver=super::super::values::resolve_source(&operand.source,formula,|id|{let (formula,value)=fetch(id)?;Ok((formula,value.value))})?;
        let populations=match resolved_receiver {Source::Union(parts)=>parts,source=>vec![source]};
        let mut uncovered=populations.iter().map(Source::comparison_key).collect::<Result<std::collections::BTreeSet<_>>>()?;
        let mut returns = "0".to_owned();
        let mut remaining = operand.temporal_type.clone();
        let mut branches = Vec::new();
        for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
            let condition = &pair[0];
            let mut branch_population=None;
            let mut possible = !self.sets.is_empty(&remaining)?;
            let (when, narrowed) = match (&condition.value.value, &condition.value.r#type) {
                (Value::Metric(_), StaticType::Metric(dtype)) => {
                    let declared = dtype.result.restore(&mut self.sets)?;
                    let kind = crate::semantics::storage_kind(&mut self.sets, &declared)?;
                    if !matches!(kind.as_str(), "boolean" | "null") {
                        return Err("case condition must be a set or Bool metric".into());
                    }
                    let (when, key) = self.case_value(receiver, condition, None, None, fetch)?;
                    let true_type = crate::membership::literal(
                        &mut self.sets,
                        &serde_json::json!(true),
                        self.types.get("Bool")?,
                    )?;
                    possible &= !self.sets.disjoint(&key, &true_type)?;
                    if self.sets.subtype(&key, &true_type)? {
                        remaining = "0".into();
                    }
                    (when, None)
                }
                (Value::Literal { .. }, StaticType::Literal(dtype)) => {
                    let key = dtype.restore(&mut self.sets)?;
                    if crate::semantics::storage_kind(&mut self.sets, &key)? == "boolean" {
                        let true_type = crate::membership::literal(
                            &mut self.sets,
                            &serde_json::json!(true),
                            self.types.get("Bool")?,
                        )?;
                        possible &= !self.sets.disjoint(&key, &true_type)?;
                        if self.sets.subtype(&key, &true_type)? {
                            remaining = "0".into();
                        }
                        (Expr::Input(condition.cell.clone()), None)
                    } else {
                        let narrowed = self.sets.combine("intersection", &remaining, &key)?;
                        possible &= !self.sets.is_empty(&narrowed)?;
                        let complement = self.sets.negate(&key)?;
                        remaining = self.sets.combine("intersection", &remaining, &complement)?;
                        let check = crate::membership::symbolic(
                            &mut self.sets,
                            &operand.temporal_type,
                            &key,
                            &self.types,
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
                    if let Some(population)=&population {
                        let source=super::super::values::resolve_source(&population.source,formula,|id|{let (formula,value)=fetch(id)?;Ok((formula,value.value))})?;
                        let key=source.comparison_key()?;uncovered.remove(&key);branch_population=Some(key);
                    }
                    let narrowed = self.sets.combine("intersection", &remaining, &target)?;
                    possible &= !self.sets.is_empty(&narrowed)?;
                    if !population.as_ref().is_some_and(|p| p.dynamic) {
                        let complement = self.sets.negate(&target)?;
                        remaining = self.sets.combine("intersection", &remaining, &complement)?;
                    }
                    let check = crate::membership::symbolic(
                        &mut self.sets,
                        &operand.temporal_type,
                        &target,
                        &self.types,
                        population.as_ref().is_some_and(|p| p.dynamic),
                    )?;
                    let populations = population
                        .into_iter()
                        .map(|p| {
                            Ok(super::super::membership::Population {
                                target: p.target,
                                kind: p.kind,
                                candidate: expression(p.candidate)?,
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
            let (then_value, result) =
                self.case_value(receiver, &pair[1], narrowed.as_deref(), branch_population.as_ref(), fetch)?;
            if possible {
                returns = self.sets.combine("union", &returns, &result)?;
            }
            branches.push(Branch { when, then_value });
        }
        if !self.sets.is_empty(&remaining)? && !uncovered.is_empty() {
            returns = self.sets.combine("union", &returns, &default_type)?;
        }
        let nullable = !self.sets.disjoint(&returns, self.types.get("Null")?)?;
        let expression = Expr::Node(Box::new(Expression::Case {
            meta: Metadata::default(),
            branches,
            default,
        }));
        let parents = inputs
            .iter()
            .filter_map(|input| {
                metric(input)
                    .ok()
                    .map(|(plan, _)| crate::metric_create::ParentProperties {
                        shape: plan.shape,
                        nullable: plan.properties.nullable,
                        unused: plan.properties.unused,
                        unused_origins: plan.properties.unused_origins.clone(),
                    })
            })
            .collect::<Vec<_>>();
        let properties = crate::metric_create::infer_properties(
            crate::metric_create::PropertyDeclaration {
                shape: crate::model::MetricShape::Scalar,
                nullable: Some(nullable),
                explicit_returns: true,
                unused: false,
                unused_origins: None,
                name: None,
            },
            &parents,
        );
        Completed::new(
            Value::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Input(receiver.cell.clone()),
                formula: expression.clone(),
                expression,
                properties,
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain,
                result: Type::capture(&self.sets, &returns)?,
            }),
        )
    }
}
