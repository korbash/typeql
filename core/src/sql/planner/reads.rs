//! Reads of recovered populations.
use crate::semantic_plan::{
    evaluation::Evaluator, identity::BuiltinKind, values::StaticType, Type,
};
use crate::storage::{
    bindings::{Recovery, RecoveryPart},
    CellId, ReadCells,
};

type Result<T> = std::result::Result<T, crate::CoreError>;

/// The parts of a recovered population that filters with `conditions` can
/// keep, in part order, or `None` when they keep every part.
///
/// A part is not read when, on the facts of that part, the type of a filter
/// predicate does not meet `true`. The facts of a part are described by the
/// recovery record: the discriminator metric restricted at its roles to the
/// part's literals, or to its bound when it has none. The type comes from
/// the narrowing of the evaluator, as on a `case` branch; no SQL expression
/// is evaluated. A part whose exclusion is not proven is read.
pub(crate) fn selected_parts(
    recovery: &Recovery,
    conditions: &[CellId],
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
) -> Result<Option<Vec<usize>>> {
    let Some(discriminator) = &recovery.discriminator else {
        return Ok(None);
    };
    if recovery.parts.is_empty() {
        return Ok(None);
    }
    if conditions.is_empty() {
        return Ok(None);
    }
    let StaticType::Metric(declared) = fetch.read(&discriminator.metric)?.1.r#type else {
        return Ok(None);
    };
    let null = Type::builtin(BuiltinKind::Null);
    let mut discriminated = declared.result.clone();
    for role in &discriminator.roles {
        let Some(projection) = discriminated.role_projection(role, &null)? else {
            return Ok(None);
        };
        discriminated = projection.dtype;
    }
    let subject = crate::recoverability::term(&discriminator.metric, fetch)?;
    let truth = Type::builtin(BuiltinKind::Bool).literal(&true.into())?;
    let mut selected = Vec::new();
    for (index, part) in recovery.parts.iter().enumerate() {
        let Some(values) = part_values(part, &discriminated)? else {
            selected.push(index);
            continue;
        };
        let assumed = part_facts(&declared.result, &discriminator.roles, &values, &null)?;
        let mut possible = true;
        for condition in conditions {
            // A predicate the narrowed inputs cannot type proves nothing.
            let predicate = match evaluator.type_assuming(condition, &subject, &assumed, fetch) {
                Ok(predicate) => predicate,
                Err(error) if !error.invalidates_command() => continue,
                Err(error) => return Err(error),
            };
            if predicate.disjoint(&truth)? {
                possible = false;
                break;
            }
        }
        if possible {
            selected.push(index);
        }
    }
    Ok((selected.len() < recovery.parts.len()).then_some(selected))
}

/// The values of the discriminator metric on the facts of a part: the
/// alternatives of its declared union whose discriminator meets `values`.
fn part_facts(declared: &Type, roles: &[String], values: &Type, null: &Type) -> Result<Type> {
    use crate::sets::Node;
    let Some(Node::Union { parts }) = declared.set_node() else {
        return declared.restrict_projection(roles, values, null);
    };
    let mut facts = Type::empty();
    for alternative in parts {
        let mut discriminator = Some(alternative.clone());
        for role in roles {
            discriminator = match discriminator {
                Some(value) => value.role_projection(role, null)?.map(|role| role.dtype),
                None => None,
            };
        }
        let kept = match discriminator {
            Some(discriminator) if discriminator.disjoint(values)? => None,
            Some(_) => Some(alternative.restrict_projection(roles, values, null)?),
            None => Some(alternative.clone()),
        };
        if let Some(kept) = kept {
            facts = facts.union(&kept)?;
        }
    }
    Ok(facts)
}

/// The discriminator values of a part: its literals in the carrier of the
/// discriminator, or its bound.
fn part_values(part: &RecoveryPart, discriminated: &Type) -> Result<Option<Type>> {
    if !part.literals.is_empty() {
        let carrier = discriminated
            .finite_literals()
            .and_then(|literals| literals.into_iter().next())
            .map(|(primitive, _)| primitive)
            .or_else(|| part.bound.clone());
        if let Some(carrier) = carrier {
            let mut values = Type::empty();
            for literal in &part.literals {
                values = values.join(&carrier.literal(literal)?)?;
            }
            return Ok(Some(values));
        }
    }
    Ok(part.bound.clone())
}

/// The conditions of the chain of filters that defines `domain`.
pub(crate) fn filter_conditions(domain: &CellId, fetch: &mut dyn ReadCells) -> Result<Vec<CellId>> {
    use crate::storage::{cell_operation::Operation, CellInput};
    let mut current = *domain;
    let mut conditions = Vec::new();
    loop {
        let (formula, _) = fetch.read(&current)?;
        match (&formula.operation, formula.inputs.as_slice()) {
            (
                Operation::Call {
                    method: crate::operations::Method::Filter,
                    ..
                },
                [CellInput::Cell(parent), CellInput::Cell(condition)],
            ) => {
                conditions.push(*condition);
                current = *parent;
            }
            (
                Operation::NamedValue { .. } | Operation::PreparedFields(_),
                [CellInput::Cell(parent), ..],
            ) => current = *parent,
            _ => return Ok(conditions),
        }
    }
}
