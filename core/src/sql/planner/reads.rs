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
    let Some(facts) = part_bounds(&declared.result, &discriminator.roles, &recovery.parts)? else {
        return Ok(None);
    };
    Ok(Some(PartFacts {
        subject: crate::recoverability::term(&discriminator.metric, fetch)?,
        facts,
    }))
}

fn part_bounds(
    declared: &Type,
    roles: &[String],
    parts: &[RecoveryPart],
) -> Result<Option<Vec<Option<Type>>>> {
    let null = Type::builtin(BuiltinKind::Null);
    let Some(discriminated) = declared.project_roles(roles, &null)? else {
        return Ok(None);
    };
    let mut facts = Vec::with_capacity(parts.len());
    for part in parts {
        facts.push(match part_values(part, &discriminated)? {
            Some(values) => Some(declared.restrict_projection(roles, &values, &null)?),
            None => None,
        });
    }
    Ok(Some(facts))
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
fn nested_discriminator_preserves_correlated_parts_and_rejects_null() -> Result<()> {
    use crate::storage::bindings::BindingCell;

    let null = Type::builtin(BuiltinKind::Null);
    let string = Type::builtin(BuiltinKind::String);
    let number = Type::builtin(BuiltinKind::Number);
    let path = ["key".into(), "kind".into()];
    let mut previous = None;
    for width in [16, 32, 64] {
        let mut declared = null.clone();
        let mut selected = Type::empty();
        let mut expected = Type::empty();
        for index in 0..width {
            let tag = string.literal(&format!("tag-{index}").into())?;
            let (role, payload) = if index % 2 == 0 { ("left", &string) } else { ("right", &number) };
            let key = Type::named_product(&[("kind".into(), tag.clone()), ("value".into(), payload.clone())])?;
            let part = Type::named_product(&[("key".into(), key), (role.into(), payload.clone())])?;
            declared = declared.union(&part)?;
            if index < 2 {
                selected = selected.union(&tag)?;
                expected = expected.union(&part)?;
            }
        }
        let part = RecoveryPart {
            population: BindingCell::named("table", "part"),
            binding: "table".into(),
            bound: Some(selected),
            literals: Vec::new(),
        };
        let (actual, work) = crate::interrupt::measured_work(|| {
            part_bounds(&declared, &path, &[part])
        });
        let narrowed = actual?.unwrap().pop().unwrap().unwrap();
        assert!(narrowed.disjoint(&null)?);
        assert!(narrowed.subtype(&expected)? && expected.subtype(&narrowed)?);
        eprintln!("nested discriminator width={width}, work={work}");
        if let Some(last) = previous {
            assert!(work <= 3 * last, "width={width}, work={work}, previous={last}");
        }
        previous = Some(work);
    }
    Ok(())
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
