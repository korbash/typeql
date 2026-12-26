//! Applicability of source fields uses the regular selected expression graph.
use super::*;
use crate::semantic_plan::subject::{cells, member_inputs};
use crate::storage::ReadCells;
use std::collections::BTreeSet;

const SAME_FACT: &str =
    "declare option when requires unconditional scalar properties of the same fact";

impl Evaluator {
    pub(super) fn validate_when(
        &self,
        domain: &Type,
        predicate: CellId,
        fetch: &mut dyn ReadCells,
    ) -> Result<()> {
        let null = self.builtins.require("Null")?;
        let cell = fetch.cell(&predicate)?;
        let expected = "declare option when expects a Bool expression, optionally nullable";
        let fields = when_fields(predicate, fetch)?;
        let result = match &cell.result.r#type {
            StaticType::Metric(metric) => {
                if !domain.subtype(&metric.domain)? {
                    return Err(SAME_FACT.into());
                }
                &metric.result
            }
            StaticType::Literal(literal) => literal,
            _ => return Err(expected.into()),
        };
        if !result.subtype(&self.builtins.require("Bool")?.union(null)?)? {
            return Err(expected.into());
        }
        for field in fields {
            let source = fetch.cell(&field)?;
            let StaticType::Metric(metric) = &source.result.r#type else {
                return Err(SAME_FACT.into());
            };
            // Both are declared bases. A property inherited from a parent
            // still reads this fact. A partially applicable property cannot
            // serve as a discriminator for the wider base.
            if !domain.subtype(&metric.domain)? {
                return Err(SAME_FACT.into());
            }
            let scalar = metric.result.without_null(null)?;
            if !scalar.is_empty()? && scalar.display_scalar_kind(None)?.is_none() {
                return Err(SAME_FACT.into());
            }
        }
        Ok(())
    }
}

/// Selected base properties of a when predicate. Storage and refresh use
/// precisely these inputs, including arguments that do not change its truth.
pub(crate) fn when_fields(
    predicate: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<BTreeSet<CellId>> {
    let mut pending = vec![predicate];
    let mut seen = BTreeSet::new();
    let mut fields = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !seen.insert(id) {
            continue;
        }
        let cell = fetch.cell(&id)?;
        let formula = &cell.formula;
        match &formula.operation {
            Operation::SourceField { key, .. } => {
                if formula.source_when().is_some() {
                    return Err(format!(
                        "declare option when cannot read conditional property {}",
                        key.name
                    )
                    .into());
                }
                fields.insert(id);
            }
            Operation::Member(member) if !member.projection => {
                let (receiver, selected) = member_inputs(formula, fetch)?.ok_or(SAME_FACT)?;
                // In particular, a relation back to the same base changes
                // the fact even though both ends have the same type.
                if !is_base_declaration(receiver, false, fetch)? {
                    return Err(SAME_FACT.into());
                }
                pending.push(selected);
            }
            Operation::Literal(_) | Operation::TypedLiteral { .. } => {}
            Operation::NamedValue { .. }
            | Operation::Call {
                method:
                    Method::And
                    | Method::Eq
                    | Method::Ne
                    | Method::Lt
                    | Method::Lte
                    | Method::Gt
                    | Method::Gte
                    | Method::Literal,
                ..
            } => pending.extend(cells(formula)),
            Operation::Call {
                method: Method::Is | Method::IsNot,
                ..
            } => {
                let mut inputs = cells(formula).into_iter();
                pending.push(inputs.next().ok_or(SAME_FACT)?);
                static_targets(inputs, fetch)?;
            }
            // A value taken on another fact, including a total.
            Operation::Call {
                method: Method::At, ..
            } => return Err(SAME_FACT.into()),
            Operation::Call { method, .. } => {
                return Err(
                    format!("declare option when does not support :{}()", method.name()).into(),
                );
            }
            _ => return Err(SAME_FACT.into()),
        }
    }
    Ok(fields)
}

// An is/is_not target can itself be a computed population or the defined
// inputs of a metric. Neither is a static test on a single fact.
fn static_targets(targets: impl Iterator<Item = CellId>, fetch: &mut dyn ReadCells) -> Result<()> {
    let mut pending = targets.collect::<Vec<_>>();
    let mut seen = BTreeSet::new();
    while let Some(target) = pending.pop() {
        if !seen.insert(target) {
            continue;
        }
        let cell = fetch.cell(&target)?;
        match cell.formula.operation {
            Operation::Literal(_) | Operation::TypedLiteral { .. } | Operation::Unit => {}
            Operation::Set(_) | Operation::SetExpression { .. } | Operation::NamedValue { .. } => {
                pending.extend(cells(&cell.formula));
            }
            _ => {
                return Err(
                    "declare option when requires literals or static types in is/is_not".into(),
                )
            }
        }
    }
    Ok(())
}
