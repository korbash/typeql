//! A key image proves existence. Agreement of several keys additionally
//! needs the identity of the fact reached by each lookup.
use super::*;
use crate::semantic_plan::subject::TermBucket;
use crate::storage::bindings::equations::Reference;
use std::collections::HashMap;

struct Probe<'a> {
    reference: Reference<'a>,
    targets: Vec<&'a Table<'a>>,
}

pub(super) fn append<'a>(
    store: &Store,
    batch: &mut Batch,
    actual: &'a Table<'a>,
    catalog: &Catalog<'a>,
) -> Result<()> {
    // The bucket narrows the search only. In particular two projections
    // of the same tuple may refer to different people.
    let mut index: HashMap<TermBucket, Vec<usize>> = HashMap::new();
    let mut roles: Vec<Vec<Probe<'a>>> = Vec::new();
    for slot in &actual.rows.equations {
        let Some(reference) = slot.reference_key(store)? else {
            continue;
        };
        if let crate::semantic_plan::subject::Term::Leaf(field) = reference.receiver {
            // The key image of one history promises a state of its own, so
            // this check stays. Only Known promises nothing beyond the key.
            if crate::history::is_known_key(&reference.key, &mut store.fetch())?
                && (crate::history::witness(*field, reference.key, &mut store.fetch())?
                    || crate::history::declared_known_key(*field, reference.key, &mut store.fetch())?)
            {
                // Known has no physical copy. Subtype promises and secondary
                // readers are checked against the logical population.
                continue;
            }
        }
        let mut targets = images(store, batch, actual, catalog, &reference, None)?;
        match reference.membership(store) {
            Ok(Some((domain, name))) if domain != reference.domain => {
                targets = images(
                    store,
                    batch,
                    actual,
                    catalog,
                    &reference,
                    Some((domain, name)),
                )?;
            }
            Ok(_) => {}
            Err(error) if error.invalidates_data_test() => return Err(error),
            // The declaration image is still useful, but cannot establish
            // joint identity for a receiver whose coverage is unknown.
            Err(_) => targets.clear(),
        }
        let bucket = index.entry(reference.receiver.bucket()).or_default();
        let role = bucket
            .iter()
            .copied()
            .find(|&i| roles[i][0].reference.receiver == reference.receiver)
            .unwrap_or_else(|| {
                let i = roles.len();
                roles.push(Vec::new());
                bucket.push(i);
                i
            });
        roles[role].push(Probe { reference, targets });
    }
    for mut probes in roles {
        if probes
            .iter()
            .any(|p| p.reference.key != probes[0].reference.key)
        {
            // Choose the witness independently of the physical column order.
            probes.sort_by_key(|probe| (probe.reference.key, probe.reference.slot.target));
            consistency(store, batch, actual, &probes)?;
        }
    }
    Ok(())
}

/// Keep the successful pinned sources for the joint proof. Do not select
/// a second set of sources based on physical column names.
fn images<'a>(
    store: &Store,
    batch: &mut Batch,
    actual: &Table<'_>,
    catalog: &Catalog<'a>,
    reference: &Reference<'_>,
    membership: Option<(CellId, String)>,
) -> Result<Vec<&'a Table<'a>>> {
    let (domain, subject, purpose) = match &membership {
        Some((domain, _)) => (
            *domain,
            Subject::Membership(reference.slot, *domain),
            "непустая ссылка принадлежит объявленному подмножеству",
        ),
        None => (
            reference.domain,
            Subject::Field(reference.slot),
            "непустая ссылка принадлежит образу выбранного ключа",
        ),
    };
    let check = Claim {
        actual,
        subject,
        kind: CheckKind::Reference,
        purpose,
    };
    let mut targets = Vec::new();
    let mut unavailable = None;
    for target in catalog
        .full(domain)
        .filter(|target| actual.independent(target))
    {
        let query = sql::compile(
            store,
            &actual.rows,
            &target.rows,
            &[],
            Comparison::Reference {
                probe: &reference.slot.label,
                target_key: reference.key,
            },
            &batch.previous,
        );
        match query {
            Ok(plan) => {
                check.record(store, batch, &[target], Ok(plan))?;
                targets.push(target);
            }
            Err(error) if error.invalidates_data_test() => return Err(error),
            Err(error) => unavailable = Some(error),
        }
    }
    if targets.is_empty() {
        if membership.is_none()
            && batch
                .pinned
                .get(actual.rows.binding)
                .and_then(|checked| checked.references.get(&reference.slot.label))
                == Some(&domain)
        {
            return Ok(targets);
        }
        let error = unavailable.unwrap_or_else(|| {
            CoreError::UnavailableReference(match membership {
                Some((_, name)) => {
                    format!("нет независимого подтверждения принадлежности к {name}")
                }
                None => "нет независимого полного перечисления образа выбранного ключа".into(),
            })
        });
        check.record(
            store,
            batch,
            &[],
            Err(sql::blocked(store, &actual.rows, [reference.key], error)?),
        )?;
    }
    Ok(targets)
}

fn consistency(
    store: &Store,
    batch: &mut Batch,
    actual: &Table<'_>,
    probes: &[Probe<'_>],
) -> Result<()> {
    let slots = probes.iter().map(|p| p.reference.slot).collect::<Vec<_>>();
    let check = Claim {
        actual,
        subject: Subject::Keys(&slots),
        kind: CheckKind::ReferenceConsistency,
        purpose: "ключи одной ссылки либо все пусты, либо каждый однозначно указывает на один и тот же факт",
    };
    let mut unavailable = None;
    // Prefer a complete witness on one row set. Across publications
    // require the same logical row key including its ordered roles.
    for split in [false, true] {
        for seed in &probes[0].targets {
            crate::interrupt::check()?;
            if seed.rows.key.is_empty() || (split && seed.key.is_none()) {
                continue;
            }
            let mut partners = vec![*seed];
            let mut keys = Vec::new();
            for probe in probes {
                let target = probe
                    .targets
                    .iter()
                    .copied()
                    .find(|t| t.rows.binding == seed.rows.binding)
                    .or_else(|| {
                        if !split {
                            return None;
                        }
                        probe.targets.iter().copied().find(|t| {
                            t.domain == seed.domain
                                && t.key == seed.key
                                && partners.iter().all(|other| {
                                    other.rows.binding == t.rows.binding || other.independent(t)
                                })
                        })
                    });
                let Some(target) = target else { break };
                if !partners
                    .iter()
                    .any(|t| t.rows.binding == target.rows.binding)
                {
                    partners.push(target);
                }
                keys.push((probe.reference.slot, probe.reference.key, &target.rows));
            }
            if keys.len() != probes.len() || (split && partners.len() == 1) {
                continue;
            }
            match sql::reference_consistency(store, &actual.rows, &keys, &batch.previous) {
                Ok(plan) => return check.record(store, batch, &partners, Ok(plan)),
                Err(error) if error.invalidates_data_test() => return Err(error),
                Err(error) => unavailable = Some(error),
            }
        }
    }
    let error = unavailable.unwrap_or_else(|| {
        CoreError::UnavailableReference(
            "нет независимого полного перечисления с общей идентичностью для всех ключей ссылки"
                .into(),
        )
    });
    let keys = probes.iter().map(|p| p.reference.key);
    check.record(
        store,
        batch,
        &[],
        Err(sql::blocked(store, &actual.rows, keys, error)?),
    )
}
