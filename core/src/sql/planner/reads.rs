//! Reads of recovered populations.
use crate::semantic_plan::{
    evaluation::Evaluator, identity::BuiltinKind, values::StaticType, Type,
};
use crate::storage::{
    bindings::{Recovery, RecoveryPart},
    CellId, ReadCells,
};

type Result<T> = std::result::Result<T, crate::CoreError>;

/// The facts of each part of a recovered population, from the recovery
/// record: the discriminator metric restricted at its roles to the part's
/// literals, or to its bound when it has none (`None` when unknown), with the
/// term of the discriminator metric.
struct PartFacts {
    subject: crate::recoverability::Term,
    facts: Vec<Option<Type>>,
}

fn part_facts_of(recovery: &Recovery, fetch: &mut dyn ReadCells) -> Result<Option<PartFacts>> {
    let Some(discriminator) = &recovery.discriminator else {
        return Ok(None);
    };
    if recovery.parts.is_empty() {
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
    let mut facts = Vec::new();
    for part in &recovery.parts {
        facts.push(match part_values(part, &discriminated)? {
            Some(values) => Some(part_facts(
                &declared.result,
                &discriminator.roles,
                &values,
                &null,
            )?),
            None => None,
        });
    }
    Ok(Some(PartFacts {
        subject: crate::recoverability::term(&discriminator.metric, fetch)?,
        facts,
    }))
}

/// The types of `conditions` on the facts of each part, in part order;
/// `None` for a condition that the narrowing leaves undecided or a part whose
/// facts are unknown.
/// The values of the discriminator term on the facts of each part, in part
/// order (`None` for a part whose facts are unknown or without a
/// discriminator).
pub(super) fn facts_of_parts(
    recovery: &Recovery,
    fetch: &mut dyn ReadCells,
) -> Result<Vec<Option<(crate::recoverability::Term, Type)>>> {
    Ok(match part_facts_of(recovery, fetch)? {
        Some(parts) => parts
            .facts
            .into_iter()
            .map(|facts| facts.map(|facts| (parts.subject.clone(), facts)))
            .collect(),
        None => vec![None; recovery.parts.len()],
    })
}

fn types_on_parts(
    parts: &PartFacts,
    conditions: &[CellId],
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
) -> Result<Vec<Vec<Option<Type>>>> {
    parts
        .facts
        .iter()
        .map(|facts| match facts {
            Some(facts) => evaluator.types_assuming(
                conditions,
                &crate::semantic_plan::evaluation::Assumption {
                    facts: Some((parts.subject.clone(), facts.clone())),
                    part: None,
                },
                fetch,
            ),
            None => Ok(vec![None; conditions.len()]),
        })
        .collect()
}

/// The parts of a recovered population that filters with `conditions` can
/// keep, in part order, or `None` when they keep every part.
///
/// A part is not read when, on the facts of that part, the type of a filter
/// predicate does not meet `true`. The type comes from the narrowing of the
/// evaluator, as on a `case` branch; no SQL expression is evaluated. A part
/// whose exclusion is not proven is read.
pub(super) fn selected_parts(
    recovery: &Recovery,
    conditions: &[CellId],
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
) -> Result<Option<Vec<usize>>> {
    if conditions.is_empty() {
        return Ok(None);
    }
    let Some(parts) = part_facts_of(recovery, fetch)? else {
        return Ok(None);
    };
    let truth = Type::builtin(BuiltinKind::Bool).literal(&true.into())?;
    let mut selected = Vec::new();
    for (index, predicates) in types_on_parts(&parts, conditions, evaluator, fetch)?
        .into_iter()
        .enumerate()
    {
        let mut excluded = false;
        for predicate in predicates.into_iter().flatten() {
            excluded |= predicate.disjoint(&truth)?;
        }
        if !excluded {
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
