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

pub(super) struct Parts {
    pub(super) selection: Vec<usize>,
    pub(super) facts: Vec<Option<(crate::recoverability::Term, Type)>>,
}

pub(super) fn inverse_keys_overlap(stored: &Type, probe: &Type) -> Result<bool> {
    let null = Type::builtin(BuiltinKind::Null);
    Ok(!stored.without_null(&null)?.disjoint(&probe.without_null(&null)?)?)
}

/// Select by the result types of the key on each part. A product whose
/// discriminator or payload cannot match the probe has no inverse there.
pub(super) fn inverse_parts(
    recovery: &Recovery,
    key: &CellId,
    probe: &Type,
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
) -> Result<Parts> {
    select_parts(recovery, &[*key], evaluator, fetch, |dtype| {
        Ok(!inverse_keys_overlap(&dtype, probe)?)
    })
}

#[test]
fn disjoint_key_types_exclude_a_part_before_its_join() {
    use crate::datum::Datum;
    let string = Type::builtin(BuiltinKind::String);
    let left = string.literal(&Datum::String("left".into())).unwrap();
    let right = string.literal(&Datum::String("right".into())).unwrap();
    let null = Type::builtin(BuiltinKind::Null);
    assert!(!inverse_keys_overlap(&left.union(&null).unwrap(), &right).unwrap());
    // Components of an inhabited product may match through their nulls.
    let left = left.union(&null).unwrap();
    let right = right.union(&null).unwrap();
    assert!(inverse_keys_overlap(&left.product(&string), &right.product(&string)).unwrap());
}

/// The parts of a recovered population that filters with `conditions` can
/// keep, in part order.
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
) -> Result<Parts> {
    let truth = Type::builtin(BuiltinKind::Bool).literal(&true.into())?;
    select_parts(recovery, conditions, evaluator, fetch, |dtype| {
        dtype.disjoint(&truth)
    })
}

fn select_parts(
    recovery: &Recovery,
    inputs: &[CellId],
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
    excludes: impl Fn(Type) -> Result<bool>,
) -> Result<Parts> {
    let facts = match part_facts_of(recovery, fetch)? {
        Some(parts) => parts
            .facts
            .into_iter()
            .map(|facts| facts.map(|facts| (parts.subject.clone(), facts)))
            .collect::<Vec<_>>(),
        None => vec![None; recovery.parts.len()],
    };
    let mut selection = Vec::new();
    'part: for (index, fact) in facts.iter().enumerate() {
        if fact.is_some() && !inputs.is_empty() {
            let assumption = crate::semantic_plan::evaluation::Assumption {
                facts: fact.iter().cloned().collect(),
                part: None,
            };
            for dtype in evaluator
                .types_assuming(inputs, &assumption, fetch)?
                .into_iter()
                .flatten()
            {
                if excludes(dtype)? {
                    continue 'part;
                }
            }
        }
        selection.push(index);
    }
    Ok(Parts { selection, facts })
}

/// The values of the discriminator metric on the facts of a part: the
/// alternatives of its declared union whose discriminator meets `values`.
fn part_facts(declared: &Type, roles: &[String], values: &Type, null: &Type) -> Result<Type> {
    use crate::sets::Node;
    let Some(Node::Union { parts }) = declared.logical_node() else {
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
