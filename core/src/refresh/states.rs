//! Links between accepted states and projections used by refresh requests.
//! The domain returned here identifies the underlying operation. Comparisons
//! must still evaluate the original (possibly filtered) expression on each cut.
use crate::{
    history::{self, Domain, Kind},
    semantic_plan::{
        evaluation::when_fields,
        values::{Source, Value},
    },
    storage::{cell_operation::Operation, CellId, ReadCells},
    CoreError,
};
use std::collections::BTreeSet;

type Result<T> = std::result::Result<T, CoreError>;

pub(crate) fn population(mut root: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Domain>> {
    loop {
        crate::interrupt::check()?;
        if let Some(domain) = history::domain(root, fetch)? {
            if !matches!(domain.kind, Kind::Filtered) {
                return Ok(Some(domain));
            }
        }
        let cell = fetch.cell(&root)?;
        let Value::Set {
            source: Some(source),
            ..
        } = &cell.result.value
        else {
            return Ok(None);
        };
        let source = match source {
            Source::Filter { input, .. } => input.as_ref(),
            _ => source,
        };
        let Source::Input(parent) = source else {
            return Ok(None);
        };
        root = *parent;
    }
}

/// Recover a structural key by its selected projection, never by its
/// physical name. In particular buyer.id is not an ID of this fact.
pub(crate) fn key_path(
    metric: CellId,
    domain: &Domain,
    fetch: &mut dyn ReadCells,
) -> Result<Option<Vec<String>>> {
    let Some((owner, path)) = history::projection(metric, fetch)? else {
        return Ok(None);
    };
    // A current projection applied to a wider identity population can
    // disappear without any change of the primary key. Do not use that
    // guarded application as evidence of a stable structural role.
    if domain.family != owner.family
        || domain.cell != owner.cell
            && !matches!((&domain.kind, &owner.kind), (Kind::Current, Kind::Identity))
    {
        return Ok(None);
    }
    let structural = match path.first().map(String::as_str) {
        Some("id") => true,
        Some("revision") => matches!(domain.kind, Kind::History | Kind::Branch(_)),
        _ => false,
    };
    Ok(structural.then_some(path))
}

/// A conditional value can remain NULL while its controlling arguments
/// change. Re-express the arguments as projections of the same state or
/// current fact. The version distinguishes different branch predicates.
pub(crate) fn condition_inputs(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<BTreeSet<CellId>> {
    let mut inputs = BTreeSet::new();
    let Some((domain, path)) = history::projection(metric, fetch)? else {
        return Ok(inputs);
    };
    let Some(name) = path.first() else {
        return Ok(inputs);
    };
    for fields in domain.branches.values() {
        let Some(field) = fields.get(name) else {
            continue;
        };
        let Some(when) = fetch.cell(field)?.formula.source_when() else {
            continue;
        };
        for argument in when_fields(when, fetch)? {
            let cell = fetch.cell(&argument)?;
            let Operation::SourceField { key, .. } = &cell.formula.operation else {
                return Err(CoreError::UnavailableReference(
                    "unmapped history condition".into(),
                ));
            };
            let id = domain.fields.get(&key.name).ok_or_else(|| {
                CoreError::UnavailableReference(format!("no history projection for {}", key.name))
            })?;
            inputs.insert(*id);
        }
        if let Some(version) = domain.fields.get("version") {
            inputs.insert(*version);
        }
    }
    Ok(inputs)
}
