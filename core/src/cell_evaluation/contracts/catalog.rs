//! A catalog's finite rows are part of the saved representation recipe.
//! Check the actual left sides of its equations on every recomputation.
use super::*;
use crate::{
    datum::Datum,
    semantic_plan::{
        domains::{Decision, Domain},
        evaluation::FilterAssumptions,
        subject::{self, Term},
    },
    sets::Node,
    storage::{bindings::fact, ReadCells},
};

type Row = BTreeMap<String, Datum>;

// Full bindings on a catalog have no physical inputs. A literal on the
// left is the same on every row. An unknown value is distinct from NULL.
fn observed<'a>(
    row: &'a Row,
    constants: &'a BTreeMap<&str, Option<Datum>>,
    name: &str,
) -> Option<&'a Datum> {
    match constants.get(name) {
        Some(value) => value.as_ref(),
        None => Some(row.get(name).unwrap_or(&Datum::Null)),
    }
}

// Preserve the actual carrier (in particular Time vs String), even
// when the declaration is nullable or a closed union of literals.
fn catalog_literal(types: &crate::temporal::Types, dtype: &Type, value: &Datum) -> Result<Type> {
    if let Some(Node::Union { parts } | Node::Intersection { parts }) = dtype.logical_node() {
        for part in parts {
            if crate::membership::accepts(part, value, types)? {
                return catalog_literal(types, part, value);
            }
        }
    }
    dtype.literal(value)
}

pub(super) fn validate_catalog_rows(
    evidence: &mut TypeEvidence<'_>,
    domain: CellId,
    rows: &[Row],
    mut singleton_scope: Option<Vec<CellId>>,
    members: &[(String, CellId)],
    slots: &[(String, CellId)],
    types: &BTreeMap<String, Type>,
    fetch: &mut dyn ReadCells,
) -> Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    // One possible nominal fact. Like the read, use the explicit inverse
    // when given, otherwise the stored dimension's chain of filters.
    if let Some(scope) = &mut singleton_scope {
        if scope.is_empty() {
            let mut cell = domain;
            while let Some((parent, predicate)) =
                subject::filter_inputs(fetch.read(&cell)?.0, fetch)?
            {
                scope.push(predicate);
                cell = parent;
            }
        }
        if scope.is_empty() {
            return Err("a catalog with an empty local key may contain at most one row".into());
        }
    }
    let mut possible = 0;
    let mut matched = 0;
    let mut constants = BTreeMap::new();
    for (label, expression) in slots {
        if !matches!(
            fetch.cell(expression)?.formula.operation,
            Operation::RowColumn(_)
        ) {
            constants.insert(label.as_str(), subject::literal(expression, fetch)?);
        }
    }

    let domain =
        Domain::dimension_cell(&domain, fetch)?.ok_or("catalog requires a dimension schema")?;
    let required = fact::validate_when_bindings("catalog", &domain, members, fetch)?;
    let mut arguments = Vec::new();
    let mut conditions = Vec::new();
    let mut inverses = Vec::new();
    for (name, metric) in members {
        if let Some(field) = fact::conditional_field(*metric, fetch)? {
            conditions.push((name, fetch.cell(&field)?));
        } else if let Some(field) = fact::direct_field(*metric, fetch)? {
            if singleton_scope.is_some() || required.contains(&field) {
                arguments.push((name, field));
            }
            if crate::invertibility::invertibility(&field, fetch)?.is_some() {
                inverses.push((name, field));
            }
        }
    }
    for (index, row) in rows.iter().enumerate() {
        crate::interrupt::check()?;
        for name in row.keys() {
            if !types.contains_key(name) || constants.contains_key(name.as_str()) {
                return Err(format!("catalog record names no column {name}").into());
            }
        }
        for (name, dtype) in types {
            // A full binding's type has already been checked at its slot.
            if constants.contains_key(name.as_str()) {
                continue;
            }
            let value = row.get(name).unwrap_or(&Datum::Null);
            if !crate::membership::accepts(dtype, value, evidence.builtins())? {
                return Err(format!("catalog value does not belong to column {name}").into());
            }
        }
        if conditions.is_empty() && singleton_scope.is_none() {
            continue;
        }

        // Supply only literals of the selected unconditional declarations
        // to the same proof used for filters and CASE branches. In
        // particular a stored copy of the predicate is never evidence.
        let number = index + 1;
        let read = |name: &str| {
            observed(row, &constants, name).ok_or_else(|| {
                format!("catalog row {number} cannot establish the value of column {name} for when")
            })
        };
        let mut facts = FilterAssumptions::default();
        for &(name, field) in &arguments {
            let subject = Term::Leaf(field);
            let literal = catalog_literal(evidence.builtins(), &types[name], read(name)?)?;
            if facts
                .bound_of(&subject)?
                .is_some_and(|previous| previous != literal)
            {
                return Err(format!("catalog row {number} has conflicting values for when argument in column {name}").into());
            }
            facts.insert(subject, literal)?;
        }
        if let Some(scope) = &singleton_scope {
            let mut selected = Decision::Proved;
            for &predicate in scope {
                selected = selected.and(evidence.condition_decision(predicate, &facts, fetch)?);
            }
            if selected != Decision::Disproved {
                possible += 1;
            }
            if selected == Decision::Proved {
                matched += 1;
            }
        }
        for (name, field) in &conditions {
            let Some(bound) = evidence.conditional_bound(&field.formula, &facts, fetch)? else {
                return Err(
                    format!("catalog row {number} cannot prove when for column {name}").into(),
                );
            };
            // The broad column check already enforces T for non-null
            // values. A total injective key witnesses reference presence
            // in exactly the same way as a direct scalar column.
            let null = evidence.builtins().require("Null")?;
            let absent = read(name)?.is_null();
            if absent && bound.disjoint(null)? || !absent && bound.subtype(null)? {
                let expected = if absent { "a value" } else { "NULL" };
                return Err(format!(
                    "catalog row {number} violates when for column {name}, expected {expected}"
                )
                .into());
            }
        }
    }
    if matched > 1 {
        return Err(
            "a catalog with an empty local key may contain at most one qualifying row".into(),
        );
    }
    if possible > 1 {
        return Err("cannot prove that at most one catalog row matches the empty local key".into());
    }
    // A declared inverse for a catalog column promises distinct literals.
    for (name, leaf) in inverses {
        let (formula, value) = fetch.read(&leaf)?;
        let (Operation::SourceField { key, .. }, StaticType::Metric(dtype)) =
            (formula.operation, value.r#type)
        else {
            continue;
        };
        let mut seen = std::collections::HashSet::new();
        for row in rows {
            let value = observed(row, &constants, name)
                .ok_or_else(|| format!("catalog cannot check inverse for column {name}"))?;
            if !value.is_null() && !seen.insert(value) {
                let label = crate::semantic_plan::identity::metric_label(&key.name);
                let metric = format!("{}.{label}", dtype.domain.presentation()?);
                return Err(format!(
                    "значение {value} колонки {name} повторяется в записях каталога, а {metric} объявлена inverse = true"
                )
                .into());
            }
        }
    }
    Ok(())
}
