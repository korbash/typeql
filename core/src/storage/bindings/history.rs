//! Physical roles of primary histories (§4.4, §5.3.1). All paths below come
//! from selected logical projections. A column spelling never identifies a role.
use super::{
    columns,
    row_key::{RowKey, RowKeyRule},
    Operation, Representation, Storage,
};
use crate::{
    contract_fingerprint::refresh_v1 as digest,
    history::{self, Domain, Kind},
    model::DocumentFormat,
    refresh::{Fill, HistoryContract},
    semantic_plan::{
        evaluation::when_fields,
        identity::BuiltinKind,
        values::StaticType,
        Type,
    },
    storage::{CellId, ReadCells, Store},
};
use std::collections::{BTreeMap, BTreeSet};
use typeql_protocol::refresh::{
    BATCH_COLUMN, DELETED, PARAMS_COLUMN, REVISION_COLUMN, VERSION_COLUMN,
};

mod input;
pub(crate) use input::{InputBranch, InputField, KeyLeaf, Wire};

type Result<T> = std::result::Result<T, crate::CoreError>;
type Path = Vec<String>;
type Members = [(String, CellId)];

/// All leaves in type order. Tuple roles are part of the proof even if
/// every component has the same physical type.
fn leaves(dtype: &Type, path: &mut Path, result: &mut Vec<Path>) -> Result<()> {
    let null = Type::builtin(BuiltinKind::Null);
    match dtype.product_layout(&null)? {
        None => result.push(path.clone()),
        Some(fields) => {
            for field in fields.iter() {
                path.push(field.name.clone());
                leaves(&field.dtype, path, result)?;
                path.pop();
            }
        }
    }
    Ok(())
}

/// The same ordered projections define intake, lookup and change journals.
/// Unit is the empty product. It never needs a dummy physical column.
fn id_paths(domain: &Domain) -> Result<Vec<Path>> {
    let mut keys = Vec::new();
    if !domain.id.is_unit_carrier() {
        leaves(&domain.id, &mut vec!["id".into()], &mut keys)?;
    }
    Ok(keys)
}

pub(crate) fn key_paths(domain: &Domain) -> Result<Vec<Vec<String>>> {
    let mut keys = id_paths(domain)?;
    if matches!(
        domain.kind,
        Kind::History | Kind::Filtered | Kind::Branch(_)
    ) {
        keys.push(vec!["revision".into()]);
    }
    Ok(keys)
}

fn check_presence(dtype: &Type, null: &Type, name: &str) -> Result<()> {
    if !crate::semantic_plan::product::leaves_preserve_presence(dtype, null)? {
        return Err(format!(
            "changes field {name} cannot distinguish an absent tuple from a tuple of NULLs"
        )
        .into());
    }
    Ok(())
}

/// A restriction preserves row identity even if the result can no longer
/// serve as the input of current() or as a complete history.
pub(crate) fn materialized_domain(
    cell: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<Domain>> {
    let mut source = cell;
    loop {
        let formula = fetch.cell(&source)?.formula.clone();
        let Some((parent, _)) = crate::semantic_plan::subject::filter_inputs(formula, fetch)? else {
            break;
        };
        source = parent;
    }
    let Some(mut domain) = history::domain(source, fetch)? else {
        return Ok(None);
    };
    if source != cell {
        domain.cell = history::unwrapped(cell, fetch)?;
        if matches!(domain.kind, Kind::History | Kind::Branch(_)) {
            domain.kind = Kind::Filtered;
        }
    }
    Ok(Some(domain))
}

pub(super) fn same_carrier(left: &Domain, right: &Domain) -> bool {
    left.family == right.family
        && matches!(
            (&left.kind, &right.kind),
            (
                Kind::Identity | Kind::Current | Kind::Known,
                Kind::Identity | Kind::Current | Kind::Known
            ) | (
                Kind::History | Kind::Filtered | Kind::Branch(_),
                Kind::History | Kind::Filtered | Kind::Branch(_)
            )
        )
}

/// Index direct copies once in the same order used for direct reads.
/// For changes every equation is an input field or structural metadata.
pub(super) fn projections(
    domain: &Domain,
    members: &Members,
    strict: bool,
    fetch: &mut dyn ReadCells,
) -> Result<BTreeMap<Path, Vec<usize>>> {
    use crate::semantic_plan::domains::Domain as Population;
    let mut found = BTreeMap::<Path, Vec<usize>>::new();
    let target =
        Population::dimension_cell(&domain.cell, fetch)?.ok_or("missing history population")?;
    let keys = key_paths(domain)?;
    let null = Type::builtin(BuiltinKind::Null);
    for (index, (column, metric)) in members.iter().enumerate() {
        let path = match history::projection(*metric, fetch)? {
            Some((owner, path)) if same_carrier(domain, &owner) && (!strict || domain.cell == owner.cell)
                // A Member's domain is that of its receiver. Prove coverage
                // of the selected declaration as well (e.g. live vs known).
                && matches!(Population::dimension_cell(&owner.cell, fetch)?, Some(source) if source.covers(&target)?)
                && (!keys.contains(&path) || matches!(&fetch.cell(metric)?.result.r#type,
                    StaticType::Metric(dtype) if dtype.result.disjoint(&null)?))
                && matches!(Population::metric_cell(metric, fetch)?, Some(source) if source.covers(&target)?) => path,
            _ if strict => return Err(format!(
                "changes column {column} requires a direct projection of this history or a complete reference key"
            ).into()),
            _ => continue,
        };
        found.entry(path).or_default().push(index);
    }
    for copies in found.values_mut() {
        copies.sort_by_key(|index| &members[*index].0);
    }
    // A table of states (managed or read-only) has a physical identity
    // independent of aliases or declaration order. Derived slices, known
    // keys and current() retain their ordinary choice of columns.
    if matches!(domain.kind, Kind::History | Kind::Branch(_)) {
        for path in keys {
            let copies = found.entry(path.clone()).or_default();
            if copies.is_empty() {
                return Err(
                    format!("history requires a direct binding of {}", path.join(".")).into(),
                );
            }
            // Scalar id and revision use reserved physical column names.
            // Product components take their physical names from the bindings.
            let [name] = path.as_slice() else { continue };
            let index = copies.iter().position(|&i| members[i].0 == *name).ok_or_else(|| {
                format!("history requires a direct binding of {name} to the exact NOT NULL column {name}")
            })?;
            copies.swap(0, index);
        }
    }
    Ok(found)
}

/// The source claim is stable under aliases, layout changes and new tags.
pub(super) fn owner(domain: &Domain) -> Result<CellId> {
    Ok(CellId::digest(&crate::canonical::key(&(
        "history",
        &domain.family,
    ))?))
}

struct Checked {
    contract: HistoryContract,
    fingerprints: BTreeMap<String, String>,
}

pub(super) fn selected_copy(
    indices: &[usize],
    members: &Members,
    explicit: Option<&[String]>,
) -> Option<usize> {
    indices
        .iter()
        .copied()
        .find(|&index| explicit.is_none_or(|key| key.contains(&members[index].0)))
}

/// A state reference to a branch or slice includes a membership promise.
/// Changing its exact target must invalidate old evidence even if it uses
/// the same physical pair (id, revision). Deleted is a distinct branch.
fn reference_target(target: &Domain) -> Result<String> {
    Ok(match target.kind {
        Kind::History => "state".into(),
        // Known and current facts share the same family ID encoding.
        // Each branch formula still fingerprints its exact declaration.
        Kind::Identity | Kind::Current | Kind::Known => "identity".into(),
        Kind::Branch(tag) => digest(&("state branch", tag))?,
        Kind::Filtered => digest(&("state slice", target.cell))?,
    })
}

// A read alias adds a declaration to an existing physical key. It
// never supplies a structural role or another input/writer column.
fn input_aliases(
    domain: &Domain,
    members: &Members,
    expressions: &Members,
    fetch: &mut dyn ReadCells,
) -> Result<BTreeMap<String, String>> {
    let mut aliases = BTreeMap::new();
    for (label, expr) in expressions {
        let Operation::RowColumn(column) = fetch.read(expr)?.0.operation else {
            return Err("changes does not support computed row expressions".into());
        };
        if &column == label {
            continue;
        }
        let projection = |slot: &str, fetch: &mut dyn ReadCells| -> Result<Path> {
            let (_, metric) = members.iter().find(|(k, _)| k == slot)
                .ok_or_else(|| format!("changes requires a direct binding of {column}"))?;
            let (_, path) = history::projection(*metric, fetch)?
                .filter(|(owner, _)| owner.cell == domain.cell)
                .ok_or("changes requires a direct history projection")?;
            Ok(path)
        };
        let known = |path: &[String], fetch: &mut dyn ReadCells| -> Result<bool> {
            let [role, id, ..] = path else { return Ok(false) };
            let Some(field) = domain.fields.get(role) else { return Ok(false) };
            Ok(id == "id" && history::reference(*field, fetch)?.is_some_and(|d| d.kind == Kind::Known))
        };
        let source = projection(&column, fetch)?;
        let target = projection(label, fetch)?;
        if !expressions.iter().any(|(name, id)| name == &column && id == expr)
            || source == target || !known(&target, fetch)?
            || !(id_paths(domain)?.contains(&source) || known(&source, fetch)?)
        {
            return Err(format!("changes: {column} can only share an existing key with a direct known reference").into());
        }
        aliases.insert(label.clone(), column);
    }
    Ok(aliases)
}

/// The names that the graph gives to the columns of an input table. A
/// physical key name is a plain identifier without a dot.
pub(crate) fn input_slot(name: &str) -> bool {
    matches!(name, "revision" | "version") || name.contains('.')
}

/// The parts of a table declaration that decode and store its history.
struct Declared<'a> {
    direct_input: bool,
    members: &'a Members,
    expressions: &'a Members,
    explicit: Option<&'a [String]>,
    keys: Option<&'a DocumentFormat>,
    /// Branches in the order of `with_inverse`, or none.
    order: &'a [CellId],
}

fn check(domain: &Domain, declared: &Declared<'_>, fetch: &mut dyn ReadCells) -> Result<Checked> {
    let Declared {
        members,
        expressions,
        explicit,
        ..
    } = *declared;
    if !matches!(domain.kind, Kind::History) {
        return Err(
            "changes requires a complete history with all live branches and Deleted".into(),
        );
    }
    let slots = projections(domain, members, true, fetch)?;
    let aliases = input_aliases(domain, members, expressions, fetch)?;
    let copies = |path: &[String]| -> Result<&Vec<usize>> {
        slots.get(path).ok_or_else(|| {
            format!("changes requires a direct binding of {}", path.join(".")).into()
        })
    };
    let mut fingerprints = BTreeMap::new();
    let mut structure = |path: Path| -> Result<String> {
        let indices = copies(&path)?;
        let fingerprint = digest(&("history role", &domain.family, &path))?;
        for &index in indices {
            fingerprints.insert(members[index].0.clone(), fingerprint.clone());
        }
        let index = selected_copy(indices, members, explicit).unwrap_or(indices[0]);
        Ok(members[index].0.clone())
    };
    let key = id_paths(domain)?
        .into_iter()
        .map(&mut structure)
        .collect::<Result<Vec<_>>>()?;
    let revision = structure(vec!["revision".into()])?;
    let version = structure(vec!["version".into()])?;
    let generation = structure(vec!["batch".into(), "generation".into()])?;
    let batch_id = structure(vec!["batch".into(), "id".into()])?;
    for name in &key {
        if [BATCH_COLUMN, REVISION_COLUMN, VERSION_COLUMN, PARAMS_COLUMN].contains(&name.as_str()) {
            return Err(format!("changes key column {name} is bound by the input protocol").into());
        }
    }
    if declared.direct_input {
        // Any other column would be one more the loader has to supply.
        let extra = members.iter().map(|(column, _)| column).find(|column| {
            !key.contains(column) && !input_slot(column) && !column.starts_with(super::ROW_SLOT)
        });
        if let Some(column) = extra {
            return Err(format!(
                "H:changes binds each key column once and nothing else, {column} is extra"
            )
            .into());
        }
    }
    let mut branches = BTreeMap::new();
    let mut branch_formulas = BTreeMap::new();
    if domain.contract.is_none() {
        branches.insert(DELETED, BTreeMap::new());
        branch_formulas.insert(DELETED, BTreeMap::new());
    } else if declared.keys.is_some() {
        return Err("tq.family uses from on a field instead of a params key map".into());
    }
    let null = Type::builtin(BuiltinKind::Null);
    for (&tag, fields) in &domain.branches {
        let mut branch = BTreeMap::new();
        let mut formulas = BTreeMap::new();
        let declared = fields.values().copied().collect::<BTreeSet<_>>();
        for (name, &field) in fields {
            let source = fetch.cell(&field)?;
            let Operation::SourceField { key, .. } = &source.formula.operation else {
                return Err("missing history branch field declaration".into());
            };
            let StaticType::Metric(dtype) = &source.result.r#type else {
                return Err("invalid history branch field".into());
            };
            if let Some(predicate) = source.formula.source_when() {
                if !when_fields(predicate, fetch)?.is_subset(&declared) {
                    return Err(format!(
                        "changes requires direct when arguments on branch {tag} for {name}"
                    )
                    .into());
                }
            }
            let mut paths = Vec::new();
            let target = if let Some(target) = history::reference(field, fetch)? {
                let roles = key_paths(&target)?;
                if roles.is_empty()
                    && (!dtype.result.disjoint(&null)? || source.formula.source_when().is_some())
                {
                    return Err(format!("changes field {name}: an optional reference with an empty key needs an explicit presence discriminator").into());
                }
                for mut path in roles {
                    path.insert(0, name.clone());
                    paths.push(path);
                }
                let kind = reference_target(&target)?;
                Some((target.family, kind))
            } else if dtype.result.has_product_type() && slots.contains_key(&vec![name.clone()]) {
                // A whole product has its own presence bit (the column's
                // SQL NULL). Keep the existing split representation otherwise.
                paths.push(vec![name.clone()]);
                None
            } else {
                check_presence(&dtype.result, &null, name)?;
                leaves(
                    &dtype.result.without_null(&null)?,
                    &mut vec![name.clone()],
                    &mut paths,
                )?;
                None
            };
            for path in paths {
                let result = if target.is_none() {
                    dtype
                        .result
                        .project_roles(&path[1..], &null)?
                        .ok_or("missing history field role")?
                } else {
                    dtype.result.clone()
                };
                let nullable = !result.disjoint(&null)? || source.formula.source_when().is_some();
                let fingerprint = digest(&(
                    "history field",
                    &domain.family,
                    &key.namespace,
                    &path,
                    &target,
                ))?;
                let formula = digest(&("history branch", tag, field, &fingerprint))?;
                for &index in copies(&path)? {
                    let column = &members[index].0;
                    if fingerprints
                        .insert(column.clone(), fingerprint.clone())
                        .is_some_and(|old| old != fingerprint)
                    {
                        return Err(format!("changes column {column} refers to incompatible fields across history branches").into());
                    }
                    if aliases.contains_key(column) {
                        // The declaration participates in validation, but
                        // only the primary slot is written or cleared.
                        continue;
                    }
                    formulas.insert(column.clone(), formula.clone());
                    branch.insert(column.clone(), nullable);
                }
            }
        }
        branches.insert(tag, branch);
        branch_formulas.insert(tag, formulas);
    }
    if let Some((column, _)) = members
        .iter()
        .find(|(column, _)| !fingerprints.contains_key(column))
    {
        return Err(format!("changes column {column} is not an input role of this history").into());
    }
    let identity = digest(&(
        "history",
        &domain.family,
        domain.id.identity(),
        domain.revision.identity(),
    ))?;
    let decoding = input::fingerprint(
        &input::branches(domain, declared.order, fetch)?,
        declared.keys,
        domain,
    )?;
    Ok(Checked {
        contract: HistoryContract {
            family: domain.contract.is_some(),
            targets: Vec::new(),
            identity,
            key,
            revision,
            version,
            generation,
            batch_id,
            branches,
            branch_formulas,
            decoding,
        },
        fingerprints,
    })
}

fn published(store: &Store, rep: &Representation) -> Result<Option<Checked>> {
    if !matches!(rep.fill, Fill::Changes(_)) {
        return Ok(None);
    }
    let mut fetch = store.fetch();
    let Some(domain) = history::domain(rep.domain.cell(store)?, &mut fetch)? else {
        return Ok(None);
    };
    let declared = Declared {
        direct_input: rep.storage.direct_input(),
        members: &columns(store, &rep.selection.cell(store)?)?,
        expressions: &super::row_slots(store, rep)?,
        explicit: match &rep.storage {
            Storage::Table(table) => table.key.as_deref(),
            Storage::Finite { .. } => None,
        },
        keys: input::keys(rep),
        order: &decode_order(store, rep)?,
    };
    check(&domain, &declared, &mut fetch).map(Some)
}

fn decode_order(store: &Store, rep: &Representation) -> Result<Vec<CellId>> {
    rep.decode_order()
        .iter()
        .map(|branch| branch.cell(store))
        .collect()
}

/// The decoder of the input table: its branches in the order in which a row
/// tries them, and the names of their fields in the document.
pub(crate) fn decoder<'a>(
    store: &Store,
    rep: &'a Representation,
) -> Result<(Vec<InputBranch>, Option<&'a DocumentFormat>)> {
    let mut fetch = store.fetch();
    let domain = history::domain(rep.domain.cell(store)?, &mut fetch)?
        .ok_or("changes requires a complete history")?;
    let branches = input::branches(&domain, &decode_order(store, rep)?, &mut fetch)?;
    Ok((branches, input::keys(rep)))
}

pub(crate) fn contract(store: &Store, rep: &Representation) -> Result<Option<HistoryContract>> {
    let Some(mut checked) = published(store, rep)? else {
        return Ok(None);
    };
    if checked.contract.family {
        let domain = history::domain(rep.domain.cell(store)?, &mut store.fetch())?
            .ok_or("missing family history")?;
        let mut targets = BTreeMap::new();
        for link in family_links(store, &domain, false)? {
            targets.insert(
                link.address.clone(),
                typeql_protocol::refresh::HistoryTarget {
                    address: link.address,
                    key: link.target_key,
                    identity: link.identity,
                },
            );
        }
        checked.contract.targets = targets.into_values().collect();
    }
    Ok(Some(checked.contract))
}

/// A reference to an object depends only on the family's stable header.
/// Resolve the acceptance policy separately in the current snapshot, so
/// reciprocal links need no recursive history or contract construction.
pub(crate) fn family_history(store: &Store, target: &Domain) -> Result<Domain> {
    let binding = store
        .cell_get_name(&history::family_name(&target.family))?
        .ok_or("missing target family definition")?;
    history::domain(binding.cell, &mut store.fetch())?
        .filter(|d| d.contract.is_some() && d.family == target.family)
        .ok_or_else(|| "missing target family history".into())
}

pub(crate) struct FamilyLink {
    pub target: crate::semantic_plan::identity::NominalDeclKey,
    pub address: typeql_protocol::refresh::Address,
    pub target_key: Vec<String>,
    pub identity: String,
    pub paths: Vec<Path>,
    pub field: String,
    pub versions: Vec<i64>,
}

/// Enumerate exactly the direct, active reference declarations. A check
/// needs targets without version 0, diagnostics need those allowing it.
pub(crate) fn family_links(
    store: &Store,
    domain: &Domain,
    waiting: bool,
) -> Result<Vec<FamilyLink>> {
    use super::{BindingKind, Contract};
    use typeql_protocol::refresh::Address;
    let mut groups = BTreeMap::new();
    for (&version, fields) in &domain.branches {
        for (field, &cell) in fields {
            let Some(target) = history::reference(cell, &mut store.fetch())? else {
                continue;
            };
            if target.kind != Kind::Known {
                continue;
            }
            let group = groups
                .entry((field.clone(), target.family.clone()))
                .or_insert_with(|| (target, Vec::new()));
            group.1.push(version);
        }
    }
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let published_tables = store.published_bindings(BindingKind::Table)?;
    let mut links = Vec::new();
    for ((field, family), (reference, versions)) in groups {
        let target = family_history(store, &reference)?;
        let contract = target
            .contract
            .as_ref()
            .ok_or("missing target family contract")?;
        if contract.allows_waiting() != waiting {
            continue;
        }
        let mut archive = None;
        for (_, entry) in &published_tables {
            let Contract::Representation(rep) = &entry.contract else {
                continue;
            };
            if !matches!(rep.fill, Fill::Changes(_)) {
                continue;
            }
            let Some(candidate) = history::domain(rep.domain.cell(store)?, &mut store.fetch())?
            else {
                continue;
            };
            if candidate.kind != Kind::History || candidate.family != family {
                continue;
            }
            let (database, table) = rep.storage.table().ok_or("missing family writer")?;
            let address = Address {
                database: database.into(),
                table: table.into(),
            };
            // Read only the target's own layout, never its outbound links.
            let layout = published(store, rep)?
                .ok_or("missing history input")?
                .contract;
            if archive
                .replace((address, layout.key, layout.identity))
                .is_some()
            {
                return Err("multiple input histories for one family".into());
            }
        }
        let (address, target_key, identity) = archive.ok_or_else(|| {
            crate::CoreError::UnavailableReference(format!(
                "missing history for {} referenced by {field}",
                history::family_label(&family).unwrap_or(&family.name)
            ))
        })?;
        let mut paths = key_paths(&reference)?;
        for path in &mut paths {
            path.insert(0, field.clone());
        }
        if paths.len() != target_key.len() {
            return Err("incompatible reference and target key".into());
        }
        links.push(FamilyLink {
            target: family,
            address,
            target_key,
            identity,
            paths,
            field,
            versions,
        });
    }
    Ok(links)
}

pub(crate) fn fingerprints(
    store: &Store,
    rep: &Representation,
) -> Result<BTreeMap<String, String>> {
    Ok(published(store, rep)?
        .ok_or("missing changes history")?
        .fingerprints)
}

/// Return the required logical roles for a managed history row.
pub(crate) fn validate(
    cell: CellId,
    members: &Members,
    expressions: &Members,
    fill: &Fill,
    direct_input: bool,
    json: &BTreeMap<String, DocumentFormat>,
    order: &[CellId],
    fetch: &mut dyn ReadCells,
) -> Result<Option<Vec<Path>>> {
    if fill.unmanaged() {
        return Ok(None);
    }
    let Some(domain) = materialized_domain(cell, fetch)? else {
        if matches!(fill, Fill::Changes(_)) {
            return Err("changes requires a complete history, use refresh for derived sets".into());
        }
        return Ok(None);
    };
    if matches!(fill, Fill::Changes(_)) {
        let keys = json.get(PARAMS_COLUMN).filter(|_| direct_input);
        let declared = Declared {
            direct_input,
            members,
            expressions,
            explicit: None,
            keys,
            order,
        };
        check(&domain, &declared, fetch)?;
        input::validate_keys(&input::branches(&domain, order, fetch)?, keys)?;
    }
    key_paths(&domain).map(Some)
}

pub(crate) fn validate_key(expected: &[Path], key: &RowKey) -> Result<()> {
    // history_key normalizes copies and physical order to the logical
    // roles. Each omitted role needs its own exact literal in this order.
    let mut parts = key.parts.iter();
    let fixed = key.fixed.as_ref().map_or(&[][..], |roles| roles.as_slice());
    let mut literals = fixed.iter().peekable();
    let rule = if expected.is_empty() {
        RowKeyRule::SingleRow
    } else {
        RowKeyRule::InjectiveMetric
    };
    let complete = key.rule == rule
        && expected.len() == key.parts.len() + fixed.len()
        && expected.iter().enumerate().all(|(index, path)| {
            if let Some(fixed) = literals.next_if(|fixed| fixed.index == index) {
                return fixed.role == path.join(".");
            }
            parts.next().is_some_and(|part| part.role == *path)
        });
    if !complete {
        return Err(format!(
            "managed history key must use the complete identity ({})",
            expected
                .iter()
                .map(|p| p.join("."))
                .collect::<Vec<_>>()
                .join(", ")
        )
        .into());
    }
    Ok(())
}

/// Evidence for the inverse of image.id or current.id when the only
/// enumerator is the input history. The former needs all observed keys.
/// The latter must additionally select the last tag, including Deleted.
pub(crate) struct Lookup {
    pub population: crate::semantic_plan::domains::Domain,
    pub state_key: CellId,
    pub version: Option<CellId>,
}

pub(crate) fn lookup(metric: CellId, fetch: &mut dyn ReadCells) -> Result<Option<Lookup>> {
    if !matches!(
        fetch.cell(&metric)?.formula.operation,
        Operation::HistoryProjection(_)
    ) {
        return Ok(None);
    }
    let Some((domain, path)) = history::projection(metric, fetch)? else {
        return Ok(None);
    };
    if path != ["id"] || !matches!(domain.kind, Kind::Identity | Kind::Current) {
        return Ok(None);
    }
    let Some(history) = history::source_history(domain.cell, fetch)? else {
        return Ok(None);
    };
    let Some(state_key) = history.state_key else {
        return Ok(None);
    };
    let version = if matches!(domain.kind, Kind::Current) {
        Some(
            *history
                .fields
                .get("version")
                .ok_or("missing history version")?,
        )
    } else {
        None
    };
    let population = crate::semantic_plan::domains::Domain::dimension_cell(&history.cell, fetch)?
        .ok_or("missing history input for a primary key")?;
    Ok(Some(Lookup {
        population,
        state_key,
        version,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::NominalDeclKey;

    fn domain(kind: Kind) -> Result<Domain> {
        let text = Type::builtin(BuiltinKind::String);
        Ok(Domain {
            cell: CellId::fixture("history"),
            declaration: CellId::fixture("family"),
            family: NominalDeclKey {
                namespace: "primary".into(),
                name: "Deal".into(),
            },
            id: text,
            revision: Type::builtin(BuiltinKind::Time),
            kind,
            fields: BTreeMap::new(),
            branches: BTreeMap::new(),
            variants: BTreeMap::new(),
            contract: None,
            own_history: None,
            state_key: None,
        })
    }

    #[test]
    fn only_state_references_need_revision() -> Result<()> {
        let history = domain(Kind::History)?;
        let identity = domain(Kind::Identity)?;
        let current = domain(Kind::Current)?;
        let paths = |d: &Domain| -> Result<Vec<String>> {
            Ok(key_paths(d)?.iter().map(|p| p.join(".")).collect())
        };
        assert_eq!(paths(&history)?, ["id", "revision"]);
        assert_eq!(paths(&current)?, ["id"]);
        assert_eq!(paths(&current)?, paths(&identity)?);
        assert!(same_carrier(&current, &identity));
        assert!(!same_carrier(&history, &identity));
        Ok(())
    }

    #[test]
    fn optional_products_must_preserve_absence() -> Result<()> {
        let null = Type::builtin(BuiltinKind::Null);
        let text = Type::builtin(BuiltinKind::String);
        let optional = text.union(&null)?;
        let tuple = |first: Type, second: Type| {
            Type::named_product(&[("a".into(), first), ("b".into(), second)])
        };
        let nullable = tuple(optional.clone(), optional.clone())?;
        assert!(check_presence(&nullable, &null, "payload").is_ok());
        assert!(check_presence(&nullable.union(&null)?, &null, "payload").is_err());
        let left = tuple(text.clone(), optional.clone())?;
        let right = tuple(optional, text)?;
        assert!(check_presence(&left.union(&right)?.union(&null)?, &null, "payload").is_ok());
        Ok(())
    }

    #[test]
    fn sliced_state_keys_require_revision_and_allow_selected_copies() -> Result<()> {
        use super::super::row_key::RowKeyPart;
        let mut history = domain(Kind::Filtered)?;
        history.id = Type::builtin(BuiltinKind::Number);
        let expected = key_paths(&history)?;
        let members = ["A", "B", "R"].map(|s| (s.to_string(), CellId::fixture(s)));
        let explicit = vec!["R".to_owned(), "B".to_owned()];
        assert_eq!(selected_copy(&[0, 1], &members, Some(&explicit)), Some(1));
        assert_eq!(selected_copy(&[0], &members, Some(&explicit)), None);
        let part = |index: usize, role: &str| RowKeyPart {
            name: members[index].0.clone(),
            column: members[index].0.clone(),
            metric: members[index].1,
            role: vec![role.to_owned()],
            role_name: role.to_owned(),
            dtype: Type::builtin(BuiltinKind::Number),
        };
        let mut key = RowKey {
            rule: RowKeyRule::InjectiveMetric,
            null_excludes_row: false,
            parts: vec![part(1, "id")],
            fixed: None,
            premises: vec![],
        };
        assert!(validate_key(&expected, &key).is_err());
        key.parts.push(part(2, "revision"));
        validate_key(&expected, &key)?;
        key.rule = RowKeyRule::Explicit;
        assert!(validate_key(&expected, &key).is_err());
        Ok(())
    }

    #[test]
    fn a_reference_key_does_not_replace_the_membership_promise() -> Result<()> {
        let mut slice = domain(Kind::Filtered)?;
        let before = reference_target(&slice)?;
        slice.cell = CellId::fixture("another predicate");
        assert_ne!(before, reference_target(&slice)?);
        let live = domain(Kind::Branch(Some(1)))?;
        let deleted = domain(Kind::Branch(None))?;
        assert_eq!(key_paths(&slice)?, key_paths(&live)?);
        assert_eq!(key_paths(&slice)?, key_paths(&deleted)?);
        assert_ne!(reference_target(&live)?, reference_target(&deleted)?);
        Ok(())
    }

    #[test]
    fn history_writer_follows_the_family_across_additional_versions() -> Result<()> {
        let original = domain(Kind::History)?;
        let mut next = original.clone();
        next.cell = CellId::fixture("extended");
        next.branches.insert(7, BTreeMap::new());
        assert_eq!(owner(&original)?, owner(&next)?);
        next.family.name = "User".into();
        assert_ne!(owner(&original)?, owner(&next)?);
        assert!(!same_carrier(&original, &next));
        Ok(())
    }
}
