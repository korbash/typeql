//! External facts are identified by their logical declarations. Interpret the
//! same equations at publication and when reading a saved refresh definition.
use super::{columns, row_key::RowKey, Operation, Representation};
use crate::{
    refresh::{Changes, Fill},
    semantic_plan::{
        domains::Domain,
        evaluation::{current_fact_input, when_fields},
        identity::{BaseIdentity, BuiltinKind},
        subject::{self, Term},
        values::{StaticType, Value},
        Type,
    },
    sets::{Node, Predicate},
    storage::{CellId, CellInput, ReadCells, Store},
};
use std::collections::{BTreeMap, BTreeSet};

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Debug)]
pub(crate) struct FactContract {
    /// Root identity shared by subsets and filters, independent of physical storage.
    pub root: CellId,
    pub version: String,
    pub ingested_at: String,
    /// None denotes an open upper bound. Values must always be positive.
    pub versions: Option<Vec<i64>>,
}

/// A direct value of the current fact. A relation with a field of the
/// same name refers to another fact and retains its application in the term.
pub(crate) fn direct_field(metric: CellId, fetch: &mut dyn ReadCells) -> Result<Option<CellId>> {
    let Term::Leaf(field) = subject::term(&metric, fetch)? else {
        return Ok(None);
    };
    field_origin(metric, field, fetch)
}

/// A leaf identifies an equivalent computation, not necessarily a saved
/// cell. In particular a role on a filtered product can have the synthetic
/// identity of a prepared projection. Follow only real expression inputs
/// and use the normalized leaf solely to confirm the declaration.
fn field_origin(
    mut metric: CellId,
    leaf: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<CellId>> {
    loop {
        crate::interrupt::check()?;
        let cell = fetch.cell(&metric)?;
        let next = match &cell.formula.operation {
            Operation::SourceField { .. } => return Ok((metric == leaf).then_some(metric)),
            Operation::NamedValue { .. } | Operation::Refine(_) => {
                subject::cells(&cell.formula).first().copied()
            }
            Operation::Member(member) if member.projection => None,
            Operation::Member(_) | Operation::Formula { unique: false } => {
                crate::semantic_plan::application::direct_set_metric(&cell.result.value, fetch)?
            }
            _ => None,
        };
        let Some(next) = next else { return Ok(None) };
        metric = next;
    }
}

/// A reference may be represented by the total injective key of its target.
/// The presence obligation belongs to the relation on this row.
pub(crate) fn conditional_field(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<CellId>> {
    Ok(conditional_binding(metric, fetch)?.map(|binding| binding.field))
}

/// For a direct property its declaration also types the stored value. For
/// a reference the declaration owns the condition, but its key types the column.
pub(crate) struct PropertyBinding {
    pub(crate) field: CellId,
    pub(super) carrier: CellId,
    target_domain: Option<CellId>,
}

impl PropertyBinding {
    /// Selected injective metric and its exact declaration domain.
    pub(crate) fn reference(&self) -> Option<(CellId, CellId)> {
        self.target_domain.map(|domain| (self.carrier, domain))
    }
}

pub(super) fn conditional_binding(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<PropertyBinding>> {
    binding(metric, fetch, true)
}

pub(crate) fn property_binding(
    metric: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<PropertyBinding>> {
    binding(metric, fetch, false)
}

fn binding(
    metric: CellId,
    fetch: &mut dyn ReadCells,
    conditional_only: bool,
) -> Result<Option<PropertyBinding>> {
    let binding = match subject::term(&metric, fetch)? {
        Term::Leaf(leaf) => {
            let Some(field) = field_origin(metric, leaf, fetch)? else {
                return Ok(None);
            };
            if conditional_only && fetch.cell(&field)?.formula.source_when().is_none() {
                return Ok(None);
            }
            PropertyBinding {
                field,
                carrier: field,
                target_domain: None,
            }
        }
        Term::Apply {
            selected,
            receiver,
            domain: Some(domain),
            ..
        } => {
            let Term::Leaf(leaf) = receiver.as_ref() else {
                return Ok(None);
            };
            let Some(path) = crate::recoverability::application_paths(metric, fetch)?.next() else {
                return Ok(None);
            };
            if path.path() != [selected] {
                return Ok(None);
            }
            let Some(field) = field_origin(path.receiver, *leaf, fetch)? else {
                return Ok(None);
            };
            if (conditional_only && fetch.cell(&field)?.formula.source_when().is_none())
                || crate::invertibility::invertibility(&selected, fetch)?.is_none()
            {
                return Ok(None);
            }
            // An injective key on a strict subset can omit a present
            // reference. Its NULL would be indistinguishable from absence.
            let Some(result) = fetch.cell(&field)?.formula.source_declared_type() else {
                return Ok(None);
            };
            let Some(target) = Domain::dimension_cell(&result, fetch)? else {
                return Ok(None);
            };
            let Some(key) = Domain::metric_cell(&selected, fetch)? else {
                return Ok(None);
            };
            let nonnull = target
                .upper()
                .without_null(&Type::builtin(BuiltinKind::Null))?;
            if !key.covers(&target.nonnull(nonnull))? {
                return Ok(None);
            }
            PropertyBinding {
                field,
                carrier: selected,
                target_domain: Some(domain),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(binding))
}

fn version_literals(dtype: &Type) -> Result<Option<Vec<i64>>> {
    let integer = Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
    if *dtype == integer {
        return Ok(None);
    }
    let error = "changes requires version of type tq.Integer or a nonempty set of positive integer literals";
    if !dtype.subtype(&integer)? {
        return Err(error.into());
    }
    let literals = dtype
        .finite_literals()
        .filter(|v| !v.is_empty())
        .ok_or(error)?;
    let mut result = Vec::with_capacity(literals.len());
    for (_, value) in literals {
        result.push(
            value
                .positive_integer()
                .and_then(|v| i64::try_from(v).ok())
                .ok_or(error)?,
        );
    }
    result.sort_unstable();
    Ok(Some(result))
}

/// A base descendant keeps the identity of its carrier, including when
/// that carrier is built in. Tuples, Unit and projection-only groups have
/// no external declaration to which the ingestion contract could belong.
fn declared_carrier(dtype: &Type) -> Result<Option<&Type>> {
    if dtype.is_unit_carrier() {
        return Ok(None);
    }
    match dtype {
        Type::Base(BaseIdentity::Declared(_)) | Type::OpaqueSubset { .. } => {
            return Ok(Some(dtype.carrier()));
        }
        _ => {}
    }
    let Some(Node::Union { parts } | Node::Intersection { parts }) = dtype.logical_node() else {
        return Ok(None);
    };
    let mut root = None;
    for part in parts {
        if let Some(carrier) = declared_carrier(part)? {
            if root.replace(carrier).is_some_and(|other| other != carrier) {
                return Err("changes requires a single fact identity, publish separate inputs for independent roots".into());
            }
        }
    }
    Ok(root)
}

fn external_root(
    domain: &Domain,
    members: &[(String, CellId)],
    fetch: &mut dyn ReadCells,
) -> Result<Option<CellId>> {
    let mut source = domain.population();
    while let Some((parent, _)) = source.filter() {
        source = parent;
    }
    if source.is_image() || source.is_group() {
        let mut owns_fields = false;
        for (_, metric) in members {
            if direct_field(*metric, fetch)?.is_some() {
                owns_fields = true;
                break;
            }
        }
        if !owns_fields {
            return Ok(None);
        }
    }
    let dtype = source.nominal_domain().unwrap_or(domain.upper());
    declared_carrier(dtype)?
        .map(|root| Domain::typed(root.clone()).key())
        .transpose()
}

/// Invalid or derived tables must never claim another table's history.
/// Their own immutable writer cell is a private key until the next name wave.
pub(crate) fn owner_key(writer: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    let checked = fetch.cell(&writer)?;
    if matches!(checked.result.value, Value::Error(_)) {
        return Ok(writer);
    }
    let [CellInput::Cell(rep), CellInput::Cell(domain), ..] = checked.formula.inputs.as_slice()
    else {
        return Err("missing changes writer domain".into());
    };
    let declaration = fetch.cell(rep)?;
    let Some(CellInput::Cell(selection)) = declaration.formula.inputs.first() else {
        return Err("missing changes writer equations".into());
    };
    let selection = fetch.cell(selection)?;
    let Value::Composition { members, .. } = &selection.result.value else {
        return Err("missing changes column formulas".into());
    };
    if let Some(history) = crate::history::domain(*domain, fetch)? {
        return super::history::owner(&history);
    }
    let domain = Domain::dimension_cell(domain, fetch)?.ok_or("missing changes domain")?;
    Ok(external_root(&domain, members, fetch)?.unwrap_or(writer))
}

fn identify(
    domain: &Domain,
    members: &[(String, CellId)],
    fetch: &mut dyn ReadCells,
) -> Result<Option<FactContract>> {
    let Some(root) = external_root(domain, members, fetch)? else {
        return Ok(None);
    };
    let mut version = None;
    let mut ingested_at = None;
    for (column, metric) in members {
        let Some(field) = direct_field(*metric, fetch)? else {
            continue;
        };
        let cell = fetch.cell(&field)?;
        let Operation::SourceField { key, .. } = &cell.formula.operation else {
            unreachable!()
        };
        let name = key.name.as_str();
        if !matches!(name, "version" | "ingested_at") {
            continue;
        }
        let Some(owner) = Domain::metric_cell(&field, fetch)? else {
            return Err(format!("missing declaration domain for {name}").into());
        };
        if !owner.covers(domain)? {
            return Err(format!("changes requires {name} declared on the same fact").into());
        }
        if cell.formula.source_when().is_some() {
            return Err(format!("changes requires {name} declared without when").into());
        }
        let StaticType::Metric(dtype) = &cell.result.r#type else {
            return Err(format!("invalid declaration of {name}").into());
        };
        if name == "version" {
            let versions = version_literals(&dtype.result)?;
            if version.replace((column.clone(), versions)).is_some() {
                return Err("changes requires exactly one direct binding of version".into());
            }
        } else {
            if dtype.result != Type::builtin(BuiltinKind::Time) {
                return Err("changes requires ingested_at of type tq.Time".into());
            }
            if ingested_at.replace(column.clone()).is_some() {
                return Err("changes requires exactly one direct binding of ingested_at".into());
            }
        }
    }
    let (version, versions) =
        version.ok_or("changes requires a direct binding of the declared version property")?;
    let ingested_at = ingested_at
        .ok_or("changes requires a direct binding of the declared ingested_at property")?;
    Ok(Some(FactContract {
        root,
        version,
        ingested_at,
        versions,
    }))
}

pub(crate) fn contract(store: &Store, rep: &Representation) -> Result<Option<FactContract>> {
    if !matches!(rep.fill, Fill::Changes(_))
        || crate::history::domain(rep.domain.cell(store)?, &mut store.fetch())?.is_some()
    {
        return Ok(None);
    }
    let domain = store
        .cell_dimension_domain(&rep.domain.cell(store)?)?
        .ok_or("missing changes domain")?;
    let members = columns(store, &rep.selection.cell(store)?)?;
    identify(&domain, &members, &mut store.fetch())
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Read {
    /// Applicability checks on one row stop at a relation.
    Row,
    /// The value of an equation on an already selected fact.
    Value,
    /// Membership or enumeration also observes the filters of the source.
    Population,
}

// The same cell can be read both as a value and as a population. In
// particular, reading a stable ID on a filter does not test the filter.
type Visited = BTreeSet<(CellId, Read)>;

fn row_fields(
    root: CellId,
    seen: &mut Visited,
    read: Read,
    fetch: &mut dyn ReadCells,
    mut visit: impl FnMut(CellId, &str, Option<CellId>),
) -> Result<()> {
    let mut pending = vec![(root, read)];
    while let Some((id, read)) = pending.pop() {
        crate::interrupt::check()?;
        if !seen.insert((id, read)) {
            continue;
        }
        let cell = fetch.cell(&id)?;
        if let Operation::SourceField { key, .. } = &cell.formula.operation {
            let predicate = cell.formula.source_when();
            visit(id, &key.name, predicate);
            pending.extend(predicate.map(|predicate| (predicate, read)));
            continue;
        }
        if read == Read::Population {
            // Follow the completed population, including chained filters,
            // defined sets and images, without walking lookup candidates.
            cell.result.value.visit_inputs(&mut |input| {
                pending.push((*input, Read::Population));
                Ok(())
            })?;
            continue;
        }
        if !matches!(cell.result.r#type, StaticType::Metric(_)) {
            continue;
        }
        if read == Read::Row {
            use crate::operations::Evaluation;
            match &cell.formula.operation {
                Operation::Member(_) => {
                    if let Some((receiver, _)) = subject::member_inputs(&cell.formula, fetch)? {
                        if matches!(fetch.cell(&receiver)?.result.r#type, StaticType::Metric(_)) {
                            pending.push((receiver, read));
                            continue;
                        }
                    }
                }
                // A stored measure is a result, not a row of its source.
                Operation::Call { method, .. }
                    if matches!(
                        method.evaluator(),
                        Evaluation::Aggregate | Evaluation::Lookup | Evaluation::Window
                    ) =>
                {
                    continue
                }
                _ => {}
            }
        }
        // A membership target, a measured population or a guarded
        // application can observe a subset. Its receiver on this row
        // remains a plain value, just like a direct read on that subset.
        let population_inputs = read == Read::Value
            && match cell.formula.operation {
                Operation::Call { .. } => true,
                Operation::Member(_) => {
                    crate::semantic_plan::application::direct_set_metric(&cell.result.value, fetch)?
                        .is_none()
                }
                _ => false,
            };
        for input in subject::cells(&cell.formula) {
            let access = if population_inputs && !current_fact_input(&cell.formula, &input) {
                Read::Population
            } else {
                read
            };
            pending.push((input, access));
        }
    }
    Ok(())
}

/// Index the declarations that can constrain a stored value. Unlike a
/// row-local predicate check, a migration needs to consider expressions
/// through other rows too. Keep the first witness for each declaration.
pub(crate) fn observed_fields<T: Copy>(
    columns: impl IntoIterator<Item = (T, CellId)>,
    fetch: &mut dyn ReadCells,
) -> Result<BTreeMap<CellId, T>> {
    let mut fields = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (column, root) in columns {
        let read = match fetch.cell(&root)?.result.r#type {
            StaticType::Set(_) => Read::Population,
            _ => Read::Value,
        };
        row_fields(root, &mut seen, read, fetch, |field, _, _| {
            fields.entry(field).or_insert(column);
        })?;
    }
    Ok(fields)
}

fn key_uses_metadata(
    metric: CellId,
    seen: &mut Visited,
    fetch: &mut dyn ReadCells,
) -> Result<bool> {
    let mut unstable = false;
    row_fields(metric, seen, Read::Value, fetch, |_, name, _| {
        unstable |= matches!(name, "version" | "ingested_at");
    })?;
    Ok(unstable)
}

enum FieldCoverage {
    Full,
    Partial,
    Disjoint,
}

fn field_coverage(
    field: CellId,
    domain: &Domain,
    fetch: &mut dyn ReadCells,
) -> Result<FieldCoverage> {
    let owner = Domain::metric_cell(&field, fetch)?.ok_or("missing conditional property domain")?;
    Ok(if owner.covers(domain)? {
        FieldCoverage::Full
    } else if owner.disjoint(domain)? {
        FieldCoverage::Disjoint
    } else {
        FieldCoverage::Partial
    })
}

#[derive(Default)]
pub(crate) struct RowWhenFields {
    /// A guarded read needs both a membership witness and its predicate.
    pub partial: BTreeSet<CellId>,
    /// The declaration covers the row, even if its value needs recovery.
    pub covered: BTreeSet<CellId>,
}

pub(crate) fn row_when_fields(
    metric: CellId,
    domain: &Domain,
    fetch: &mut dyn ReadCells,
) -> Result<RowWhenFields> {
    let mut candidates = Vec::new();
    row_fields(
        metric,
        &mut BTreeSet::new(),
        Read::Row,
        fetch,
        |id, _, predicate| {
            if predicate.is_some() {
                candidates.push(id);
            }
        },
    )?;
    let mut result = RowWhenFields::default();
    for field in candidates {
        match field_coverage(field, domain, fetch)? {
            FieldCoverage::Full => result.covered.insert(field),
            FieldCoverage::Partial => result.partial.insert(field),
            FieldCoverage::Disjoint => continue,
        };
    }
    Ok(result)
}

/// An explicit physical key promises uniqueness. Its independent recovery
/// proof cannot use a mutable value, the version or the first arrival time.
pub(crate) fn identity_columns(
    changes: &Changes,
    domain: &CellId,
    members: &[(String, CellId)],
    fetch: &mut dyn ReadCells,
) -> Result<Vec<(String, CellId)>> {
    let domain = Domain::dimension_cell(domain, fetch)?.ok_or("missing changes domain")?;
    if external_root(&domain, members, fetch)?.is_none() {
        return Ok(members.to_vec());
    }
    let mut stable = Vec::new();
    let mut verified = Visited::new();
    for (column, metric) in members {
        if changes.mutable.contains_key(column) {
            continue;
        }
        if key_uses_metadata(*metric, &mut verified, fetch)? {
            // Only reuse traversals that proved every visited input stable.
            verified.clear();
        } else {
            stable.push((column.clone(), *metric));
        }
    }
    Ok(stable)
}

pub(crate) fn validate(
    changes: &Changes,
    domain: &CellId,
    members: &[(String, CellId)],
    key: &RowKey,
    fetch: &mut dyn ReadCells,
) -> Result<()> {
    let domain = Domain::dimension_cell(domain, fetch)?.ok_or("missing changes domain")?;
    if let Some(contract) = identify(&domain, members, fetch)? {
        if changes.mutable.contains_key(&contract.ingested_at) {
            return Err(format!(
                "changes.mutable cannot include ingested_at column {}",
                contract.ingested_at
            )
            .into());
        }
        let mut seen = Visited::new();
        for part in &key.parts {
            if key_uses_metadata(part.metric, &mut seen, fetch)? {
                return Err(format!(
                    "changes key column {} cannot depend on version or ingested_at",
                    part.column
                )
                .into());
            }
        }
    }
    validate_when_bindings("changes", &domain, members, fetch).map(drop)
}

/// Validate predicates against the actual, selected declarations. Names
/// alone would accept a different namespace or a field of a related row.
/// Return the direct predicate arguments for evaluation of catalog rows.
pub(crate) fn validate_when_bindings(
    kind: &str,
    domain: &Domain,
    members: &[(String, CellId)],
    fetch: &mut dyn ReadCells,
) -> Result<BTreeSet<CellId>> {
    let mut bound = BTreeSet::new();
    let mut required = BTreeMap::new();
    let mut observed = BTreeSet::new();
    let mut conditional = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for (column, metric) in members {
        if let Some(field) = direct_field(*metric, fetch)? {
            bound.insert(field);
        }
        if let Some(field) = conditional_field(*metric, fetch)? {
            observed.insert(field);
            let predicate = fetch
                .cell(&field)?
                .formula
                .source_when()
                .expect("conditional field");
            for argument in when_fields(predicate, fetch)? {
                required.insert(argument, column);
            }
        }
        row_fields(
            *metric,
            &mut seen,
            Read::Row,
            fetch,
            |id, name, predicate| {
                if predicate.is_some() {
                    conditional.insert(id, (name.to_owned(), column));
                }
            },
        )?;
    }
    for (field, (name, column)) in conditional {
        match field_coverage(field, domain, fetch)? {
            FieldCoverage::Partial => return Err(format!(
                "{kind} column {column} cannot check when for {name} outside its declaration domain, restrict the input to that domain"
            ).into()),
            FieldCoverage::Full if !observed.contains(&field) => {
                return Err(format!("{kind} column {column} cannot check when for {name}, add a direct binding of {name}").into());
            }
            _ => {}
        }
    }
    for (argument, column) in &required {
        if !bound.contains(argument) {
            let field = fetch.cell(argument)?;
            let Operation::SourceField { key, .. } = &field.formula.operation else {
                unreachable!()
            };
            return Err(format!(
                "{kind} column {column} requires a direct binding of {} for when",
                key.name
            )
            .into());
        }
    }
    Ok(required.into_keys().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{datum::Datum, model::PhysicalType};

    #[test]
    fn closed_versions_must_be_positive_integers_and_need_no_contiguous_range() -> Result<()> {
        let integer = Type::refined(Type::builtin(BuiltinKind::Number), Predicate::Integer);
        let one = integer.literal(&Datum::Integer(1))?;
        let closed = one.union(&integer.literal(&Datum::Integer(3))?)?;
        assert_eq!(version_literals(&integer)?, None);
        assert_eq!(version_literals(&closed)?, Some(vec![1, 3]));
        assert_eq!(PhysicalType::logical(&closed)?, PhysicalType::Int);
        for v in [0, -1] {
            assert!(
                version_literals(&closed.union(&integer.literal(&Datum::Integer(v))?)?).is_err()
            );
        }
        assert!(version_literals(&closed.union(&Type::builtin(BuiltinKind::Null))?).is_err());
        Ok(())
    }

    #[test]
    fn declared_descendants_keep_the_root_and_unit_does_not_acquire_an_owner() -> Result<()> {
        use crate::semantic_plan::identity::NominalDeclKey;
        let key = |name: &str| NominalDeclKey {
            namespace: "shop".into(),
            name: name.into(),
        };
        let deal = Type::Base(BaseIdentity::Declared(key("Deal")));
        let user = Type::Base(BaseIdentity::Declared(key("User")));
        let subset = Type::subset(key("Recent"), deal.clone());
        assert_eq!(declared_carrier(&subset)?, Some(&deal));
        assert!(declared_carrier(&deal.union(&user)?).is_err());
        let maybe = Type::subset(key("Maybe"), Type::builtin(BuiltinKind::Unit));
        assert_eq!(declared_carrier(&maybe)?, None);
        assert_eq!(declared_carrier(&deal.product(&user))?, None);
        let strings = Type::builtin(BuiltinKind::String);
        let email = Type::subset(key("Email"), strings.clone());
        assert_eq!(declared_carrier(&email)?, Some(&strings));
        Ok(())
    }
}
