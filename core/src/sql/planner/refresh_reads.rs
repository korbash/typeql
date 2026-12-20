//! Formula inputs of a refresh. Recovery and scalar translation are shared
//! with ordinary queries. A snapshot only constrains the physical reads.
use super::{layout, Attempt, DisplayFormulas, Failure, Planner};
use crate::{
    semantic_plan::{
        source,
        values::{StaticType, Value},
        Type,
    },
    sql::{
        relation::{self, Dialect, From, Query, RelationRef, Select},
        scalar, PhysicalType, Result, Sql,
    },
    storage::{
        bindings::{constraints, Representation},
        CellFormula, CellId, CellOverlay, LocalCells, ReadCells, Store,
    },
    CoreError,
};
use std::collections::{BTreeMap, BTreeSet};

#[cfg(test)]
mod documents;
mod restrict;
#[cfg(test)]
pub(in crate::sql) mod tests;

type Column = (String, CellId, PhysicalType);
type Ctes = Vec<(String, Query)>;

/// One side of a refresh, keyed by physical scan addresses. Dependencies
/// are those of the selected upstream implementations on this boundary.
#[derive(Clone, Debug, Default)]
pub(crate) struct RefreshReads {
    pub target: String,
    pub(crate) documents: BTreeMap<String, crate::model::DocumentFormat>,
    pub(crate) max_lag: Option<u64>,
    /// Discovery and both pinned projections must make the same choice
    /// about ordering observations within numeric aggregates.
    pub(crate) dialect: Dialect,
    /// Once the executor supplies snapshots, only these inputs are
    /// available, even for a narrower projection of a single slot.
    pub(in crate::sql) pins: BTreeMap<String, RelationRef>,
    /// Old-side inputs proven unchanged by equal positions (including
    /// generation). Equal SQL table names alone never establish this.
    pub(crate) unchanged: BTreeSet<String>,
    /// Once the selected input set is bound, a narrower projection must
    /// not introduce an unrecorded inline publication or an unpinned scan.
    pub(crate) bound_catalogs: Option<BTreeSet<String>>,
    pub dependencies: BTreeMap<String, Vec<String>>,
}

#[derive(Clone, Debug)]
pub(in crate::sql) struct Candidates {
    pub relation: RelationRef,
    /// Ordered names in both the key relation and the requested projection.
    pub keys: Vec<String>,
}

impl RefreshReads {
    pub(crate) fn new(target: String, dialect: Dialect) -> Self {
        Self {
            target,
            dialect,
            ..Default::default()
        }
    }

    pub(crate) fn pin(&mut self, scan: &str, address: &str) -> Result<()> {
        if [scan, address].iter().any(|name| {
            name.split('.')
                .any(|part| part.is_empty() || part.chars().any(char::is_control))
        }) || self.pins.contains_key(scan)
        {
            return Err(format!("invalid or repeated refresh input {scan}").into());
        }
        self.pins
            .insert(scan.to_owned(), RelationRef::Table(address.to_owned()));
        Ok(())
    }
}

/// Exclude the address itself, aliases of that scan and any physical
/// implementation reached through it, using the printer's physical profile.
pub(super) struct Independent {
    max_lag: Option<u64>,
    pub(super) dialect: Dialect,
    denied: BTreeSet<String>,
    available: BTreeSet<String>,
    bound: bool,
}

impl Independent {
    fn new(reads: &RefreshReads) -> Result<Self> {
        if reads.target.is_empty() {
            return Err("missing physical refresh target".into());
        }
        // A request-local traversal, as for CTE dependency ordering.
        // No physical edges are retained in the semantic store.
        let key = |scan: &str| reads.dialect.scan_key(scan);
        let mut consumers = BTreeMap::<String, Vec<String>>::new();
        for (output, inputs) in &reads.dependencies {
            for input in inputs {
                crate::interrupt::planning_charge(1)?;
                consumers.entry(key(input)).or_default().push(key(output));
            }
        }
        for (scan, input) in &reads.pins {
            if let RelationRef::Table(name) = input {
                consumers.entry(key(name)).or_default().push(key(scan));
            }
        }
        let mut pending = vec![key(&reads.target)];
        let mut denied = BTreeSet::new();
        while let Some(scan) = pending.pop() {
            crate::interrupt::planning_charge(1)?;
            if let Some(children) = consumers.remove(&scan) {
                pending.extend(children);
            }
            denied.insert(scan);
        }
        Ok(Self {
            dialect: reads.dialect,
            max_lag: reads.max_lag,
            denied,
            available: reads.pins.keys().cloned().collect(),
            bound: reads.bound_catalogs.is_some() || !reads.pins.is_empty(),
        })
    }

    fn allows(&self, scan: &str) -> bool {
        !self.denied.contains(&self.dialect.scan_key(scan))
    }

    fn available(&self, scan: &str) -> bool {
        self.allows(scan) && (!self.bound || self.available.contains(scan))
    }

    pub(super) fn permits(&self, source: &Representation) -> bool {
        source.storage.table().is_none_or(|(database, table)| {
            let scan = constraints::scan(database, table);
            self.available(&scan)
        })
    }

    fn attempt<'a>(&'a self, store: &'a Store) -> Attempt<'a> {
        let mut attempt = Attempt::direct(store);
        attempt.request.max_lag = self.max_lag;
        attempt.request.dialect = self.dialect;
        attempt.independent = Some(self);
        attempt
    }
}

/// An aggregate observes the rows of its operand, not Defined(operand).
/// Resolve the same set and its declared type for pairing and ordering.
pub(in crate::sql) fn observation_root(
    fetch: &mut dyn ReadCells,
    mut id: CellId,
) -> Result<Option<(CellId, Type)>> {
    use crate::semantic_plan::values::{Source, Value};
    loop {
        let cell = fetch.source_cell(&id)?;
        match (&cell.result.value, &cell.result.r#type) {
            (Value::Set { .. }, StaticType::Set(domain)) => return Ok(Some((id, domain.clone()))),
            (Value::Metric(plan), _) => {
                let Source::Input(parent) = plan.source else {
                    return Ok(None);
                };
                crate::interrupt::check()?;
                id = parent;
            }
            _ => return Ok(None),
        }
    }
}

/// Impact compares old and new observations by the nominal key, while
/// full and narrow projections may enumerate a stored filter or retry a
/// different recovery. Order by a key only when all these choices use the
/// same injection. A change of that injection then changes the pairing too.
pub(super) fn stable_order(
    attempt: &Attempt<'_>,
    mut source: &crate::semantic_plan::source::ResolvedSource,
    domain: &Type,
    selected: &str,
) -> Result<bool> {
    use crate::semantic_plan::subject::{term, Term};
    use crate::storage::{bindings::RecoveryGoal, cell_operation::Operation, CellInput};
    let store = attempt.store();
    let local_key = match domain.nominal_root() {
        Some(root) => store.cell_base_key(root)?,
        None => None,
    };
    let mut metric = None;
    let mut seen = false;
    loop {
        let eligible = attempt.eligible_recoveries(source.address())?;
        // A membership filter may narrow the type used by identity()
        // while still enumerating its parent. In that case the recovery
        // choices checked here do not cover the key used for pairing.
        let nominal = source.nominal_domain() == Some(domain) && !eligible.is_empty();
        for (binding, recovery) in eligible {
            let Some((id, _)) = layout::recovery_key_metric(store, &recovery)? else {
                return Ok(false);
            };
            let Term::Leaf(key) = term(&id, &mut store.fetch())? else {
                return Ok(false);
            };
            if local_key.is_some_and(|expected| key != expected)
                || metric.replace(key).is_some_and(|prior| prior != key)
            {
                return Ok(false);
            }
            // Ordering is optional. Do not decode a reference, open a
            // lookup, or introduce a scalar operation that the selected
            // dialect cannot print just to get a comparison key.
            for option in recovery.options(RecoveryGoal::Field(&recovery.identity)) {
                let cell = store.require_cell(&option.cell.cell(store)?)?;
                let (Operation::Member(_), [_, CellInput::Cell(column)]) =
                    (&cell.formula.operation, cell.formula.inputs.as_slice())
                else {
                    return Ok(false);
                };
                if !matches!(
                    store.require_cell(column)?.formula.operation,
                    Operation::ImplementationColumn(_)
                ) {
                    return Ok(false);
                }
                seen |= binding == selected;
            }
        }
        let Some((parent, _)) = source.filter() else {
            return Ok(nominal && seen);
        };
        source = parent;
    }
}

/// Total injective scalar identity of a nominal population (including a
/// filter of it). Use the same metric application for both boundaries.
pub(crate) fn identity(
    store: &Store,
    temporary: &mut LocalCells,
    root: &CellId,
    reads: &RefreshReads,
) -> Result<Option<(CellId, PhysicalType)>> {
    let independent = Independent::new(reads)?;
    let attempt = independent.attempt(store);
    let mut fetch = CellOverlay {
        store,
        local: temporary,
    };
    let StaticType::Set(dtype) = fetch.read(root)?.1.r#type else {
        return Ok(None);
    };
    let Some((metric, key)) = layout::reference_key_metric(&attempt, &dtype)? else {
        return Ok(None);
    };
    let carrier = PhysicalType::logical(&key)?;
    if carrier == PhysicalType::Variant {
        return Ok(None);
    }
    let mut evaluator = crate::semantic_plan::evaluation::Evaluator::new(&store.sdk_types())?;
    let (application, _) = store.temporary_cell(
        &mut evaluator,
        temporary,
        CellFormula::application(*root, metric),
    )?;
    Ok(Some((application, carrier)))
}

struct Projection {
    ctes: Ctes,
    query: Query,
    scans: BTreeSet<String>,
    catalogs: BTreeSet<String>,
}

/// Original physical input addresses, before substituting the pinned
/// relations. Unused alternatives and bypassed formulas are absent.
pub(crate) fn sources(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    reads: &RefreshReads,
) -> Result<Vec<String>> {
    relation::with_interning(|| {
        let independent = Independent::new(reads)?;
        let projected = compile(store, temporary, root, columns, reads, &independent)?;
        Ok(projected.scans.into_iter().collect())
    })
}

#[derive(Default)]
pub(crate) struct SourceDemand {
    /// The chosen computation depends on SQLite's input order through
    /// numeric representatives or a reduction without a proven order.
    pub numeric_choices: BTreeSet<String>,
    pub scans: BTreeMap<String, Option<BTreeSet<String>>>,
    pub catalogs: BTreeSet<String>,
}

/// Impact compares the arguments of a conditional property even when
/// reading its stored value needs just the one column. Seal those equations
/// on the same scan, without adding dependencies on unselected inputs.
pub(crate) fn include_when_arguments(
    store: &Store,
    table: &Representation,
    demand: &mut BTreeSet<String>,
) -> Result<()> {
    use crate::semantic_plan::evaluation::when_fields;
    use crate::storage::bindings::{columns, fact};
    if table.fill.unmanaged() {
        return Ok(());
    }
    let slots = columns(store, &table.selection.cell(store)?)?;
    let mut fetch = store.fetch();
    let mut arguments = BTreeSet::new();
    let mut projections = Vec::new();
    for (name, id) in &slots {
        if demand.contains(name) {
            for input in crate::refresh::states::condition_inputs(*id, &mut fetch)? {
                projections.push(crate::semantic_plan::subject::term(&input, &mut fetch)?);
            }
            if let Some(field) = fact::conditional_field(*id, &mut fetch)? {
                if let Some(predicate) = fetch.cell(&field)?.formula.source_when() {
                    arguments.extend(when_fields(predicate, &mut fetch)?);
                }
            }
        }
    }
    if !arguments.is_empty() || !projections.is_empty() {
        for (name, id) in slots {
            if fact::direct_field(id, &mut fetch)?.is_some_and(|field| arguments.contains(&field))
                || !projections.is_empty()
                    && projections.contains(&crate::semantic_plan::subject::term(&id, &mut fetch)?)
            {
                demand.insert(name);
            }
        }
    }
    Ok(())
}

/// Exact column demand after pruning and before substituting the pinned
/// relations. A wildcard or a scan without a local alias conservatively
/// requires every equation of that scan.
pub(crate) fn source_columns(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    reads: &RefreshReads,
) -> Result<SourceDemand> {
    relation::with_interning(|| {
        let independent = Independent::new(reads)?;
        let plan = compile(store, temporary, root, columns, reads, &independent)?;
        let mut demand = SourceDemand::from_query(&plan.ctes, &plan.query);
        for name in plan.scans {
            demand.scans.entry(name).or_insert(None);
        }
        demand.catalogs = plan.catalogs;
        Ok(demand)
    })
}

impl SourceDemand {
    /// Inspect the unredirected reads while physical aliases and the CTE
    /// dependency order are still available to both refresh and FK plans.
    pub(in crate::sql) fn from_query(ctes: &[(String, Query)], query: &Query) -> Self {
        let mut demand = Self::default();
        let mut stages = BTreeMap::new();
        for (stage, body) in ctes
            .iter()
            .map(|(name, query)| (Some(name.as_str()), query))
            .chain([(None, query)])
        {
            body.visit_selects(&mut |select| {
                inspect_select(
                    select,
                    &mut demand.scans,
                    &stages,
                    &mut demand.numeric_choices,
                );
            });
            if let Some(name) = stage.filter(|_| !demand.numeric_choices.is_empty()) {
                stages.insert(name, std::mem::take(&mut demand.numeric_choices));
            }
        }
        demand
    }
}

/// Follow the actual projection in CTE dependency order. A stored numeric
/// value has a journal. Choosing between equal values or accumulating a
/// sum without a stable order can change a result despite an empty delta.
fn inspect_select(
    select: &Select,
    used: &mut BTreeMap<String, Option<BTreeSet<String>>>,
    stages: &BTreeMap<&str, BTreeSet<String>>,
    choices: &mut BTreeSet<String>,
) {
    use relation::{Expression, JoinClause};
    let mut scans = BTreeMap::<&str, &str>::new();
    let mut sensitive = BTreeMap::new();
    let joins = select.joins.iter().map(|join| match join {
        JoinClause::Cross(from)
        | JoinClause::Role(from)
        | JoinClause::Equal { target: from, .. }
        | JoinClause::Temporal { target: from, .. }
        | JoinClause::On { target: from, .. } => from,
    });
    let inputs = select.from.iter().chain(joins);
    for from in inputs.clone() {
        match &from.relation {
            RelationRef::Table(scan) => {
                if let Some(alias) = &from.alias {
                    scans.insert(alias, scan);
                    used.entry(scan.clone())
                        .or_insert_with(|| Some(BTreeSet::new()));
                } else {
                    used.insert(scan.clone(), None);
                }
            }
            RelationRef::Cte(name) => {
                if let Some(fields) = stages.get(name.as_str()) {
                    sensitive.insert(from.alias.as_deref().unwrap_or(name), fields);
                }
            }
            _ => {}
        }
    }
    numeric_choices(select, &sensitive, choices);
    if scans.is_empty() {
        return;
    }
    let flattened = inputs.filter_map(|input| match &input.relation {
        RelationRef::Flatten(expression) => Some(expression),
        _ => None,
    });
    for value in select.expressions().chain(flattened) {
        if let Expression::AllColumns(alias) = value.0.as_ref() {
            if let Some(&scan) = scans.get(alias.as_str()) {
                used.insert(scan.to_owned(), None);
            }
        }
        value.visit_columns(&mut |column| {
            if let Some(&scan) = scans.get(column.relation.as_str()) {
                if let Some(Some(names)) = used.get_mut(scan) {
                    names.insert(column.name.clone());
                }
            }
        });
    }
    // The target half of an equijoin is a named field, not a scalar node.
    for join in &select.joins {
        if let JoinClause::Temporal {
            target:
                From {
                    relation: RelationRef::Table(scan),
                    ..
                },
            ..
        } = join
        {
            used.insert(scan.clone(), None);
        }
        if let JoinClause::Equal {
            target:
                From {
                    relation: RelationRef::Table(scan),
                    ..
                },
            keys,
            ..
        } = join
        {
            if let Some(Some(names)) = used.get_mut(scan) {
                names.extend(keys.iter().map(|key| key.column.clone()));
            }
        }
    }
}

/// Any local choice in an emitted projection prevents a proof, even
/// when its consumer is reached through other (possibly narrowed) CTEs.
pub(in crate::sql) fn order_independent(ctes: &Ctes) -> bool {
    let inputs = BTreeMap::new();
    let mut choices = BTreeSet::new();
    ctes.iter().all(|(_, query)| {
        query.visit_selects(&mut |select| numeric_choices(select, &inputs, &mut choices));
        choices.is_empty()
    })
}

/// A filter using a chosen value can affect membership. Otherwise propagate
/// the requirement through only the outputs that read that value, including
/// expressions such as a cast of a previous stage's MIN.
fn numeric_choices(
    select: &Select,
    inputs: &BTreeMap<&str, &BTreeSet<String>>,
    out: &mut BTreeSet<String>,
) {
    use relation::{Call, Clause, Expression, JoinClause, NativeOp};
    let reads_choice = |value: &Sql| {
        value.contains(|node| match node {
            Expression::Native(
                NativeOp::Call(Call::Min | Call::Max | Call::Sum | Call::Avg),
                args,
            ) => args.len() == 1 && args[0].physical().has_numeric_classes(),
            Expression::Column(col) => inputs
                .get(col.relation.as_str())
                .is_some_and(|fields| fields.contains(&col.name)),
            _ => false,
        })
    };
    let membership = select
        .expressions()
        .skip(select.projection.len())
        .any(reads_choice)
        || select.joins.iter().any(|join| match join {
            JoinClause::Equal { target, keys, .. } => target
                .alias
                .as_deref()
                .and_then(|alias| inputs.get(alias))
                .is_some_and(|fields| keys.iter().any(|k| fields.contains(&k.column))),
            _ => false,
        });
    let group = select.clauses.iter().find_map(|clause| match clause {
        Clause::Group(keys) | Clause::GroupingSets { keys, .. } => Some(keys),
        _ => None,
    });
    for value in &select.projection {
        let numeric_key = select.distinct && value.physical().has_numeric_classes()
            || group.is_some_and(|keys| {
                keys.iter().any(|key| {
                    key.physical().has_numeric_classes()
                        && value.contains(|node| node == key.0.as_ref())
                })
            });
        if membership || numeric_key || reads_choice(value) {
            // Flat projection emits named scalar fields before printer aliases.
            match value.0.as_ref() {
                Expression::Alias { name, .. } => {
                    out.insert(name.clone());
                }
                Expression::Column(col) => {
                    out.insert(col.name.clone());
                }
                _ => {}
            }
        }
    }
}

/// Append a raw formula projection to the caller's relational DAG. The
/// caller keeps one relation::with_interning scope for all its operations.
pub(crate) fn view_sql(
    store: &Store,
    root: &CellId,
    columns: &[Column],
    reads: &RefreshReads,
) -> Result<String> {
    relation::with_interning(|| {
        let input = compile(
            store,
            &LocalCells::new(),
            root,
            columns,
            reads,
            &Independent::new(reads)?,
        )?;
        if !input.scans.iter().eq(reads.pins.keys()) {
            return Err("view projection differs from its declared inputs".into());
        }
        relation::print_for(&input.ctes, &input.query, reads.dialect)
    })
}

pub(in crate::sql) fn project(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    reads: &RefreshReads,
    candidates: Option<&Candidates>,
    ctes: &mut Ctes,
) -> Result<RelationRef> {
    let independent = Independent::new(reads)?;
    let plan = compile(store, temporary, root, columns, reads, &independent)?;
    for scan in &plan.scans {
        // Discovery may propose reads without pins. A projection executes
        // against a specific cut, even when discovery supplied no inputs.
        let pin = reads.pins.get(scan).ok_or_else(|| {
            CoreError::UnavailableReference(format!("missing refresh input pin for {scan}"))
        })?;
        check_pin(pin, ctes, &independent)?;
    }
    let mut names = BTreeMap::new();
    let map = |query: Query, names: &BTreeMap<String, RelationRef>| {
        query
            .map_ctes(&|id| names.get(id).cloned())
            .map_tables(&|name| reads.pins.get(name).cloned())
    };
    let restricted = if let Some(keys) = candidates {
        let mut fetch = CellOverlay {
            store,
            local: temporary,
        };
        let population = source::for_cell(root, &mut fetch)?;
        Some(restrict::keys(ctes, keys, columns, |id| {
            // The key of a group can be a column of a left lookup. Its SQL
            // probe alone need not carry the non-null promise of the key on
            // the result. Use that promise only on the metric's own rows.
            let cell = fetch.cell(id)?;
            let Value::Metric(value) = &cell.result.value else {
                return Ok(true);
            };
            Ok(value.properties.nullable
                || !population.filters_from(&source::for_cell(id, &mut fetch)?)?)
        })?)
    } else {
        None
    };
    let start = ctes.len();
    for (name, body) in plan.ctes {
        let input = append(ctes, map(body, &names));
        names.insert(name, input);
    }
    let mut query = map(plan.query, &names);
    if let Some(keys) = restricted {
        query = restrict::apply(ctes, start, query, &keys, columns)?;
    }
    Ok(append(ctes, query))
}

fn append(ctes: &mut Ctes, query: Query) -> RelationRef {
    let name = format!("__refresh_input_{}", ctes.len());
    ctes.push((name.clone(), query));
    RelationRef::Cte(name)
}

/// A prebuilt relation may be a normalized state, but never a read of
/// the result under an intermediate name. Inspect only the pin's inputs.
fn check_pin(pin: &RelationRef, ctes: &Ctes, independent: &Independent) -> Result<()> {
    let mut pending = match pin {
        RelationRef::Table(scan) if independent.allows(scan) => return Ok(()),
        RelationRef::Cte(name) => BTreeSet::from([name.clone()]),
        _ => {
            return Err(CoreError::UnavailableReference(
                "invalid refresh input pin".into(),
            ))
        }
    };
    for (name, query) in ctes.iter().rev() {
        if !pending.remove(name) {
            continue;
        }
        let mut denied = None;
        query.visit_tables(&mut |scan| {
            if !independent.allows(scan) {
                denied = Some(scan.to_owned());
            }
        });
        if let Some(scan) = denied {
            return Err(CoreError::UnavailableReference(format!(
                "excluded pinned input {scan}"
            )));
        }
        query.visit_inputs(&mut |name| {
            pending.insert(name.to_owned());
        });
    }
    if let Some(name) = pending.first() {
        return Err(CoreError::UnavailableReference(format!(
            "unresolved refresh input {name}"
        )));
    }
    Ok(())
}

fn compile(
    store: &Store,
    temporary: &LocalCells,
    root: &CellId,
    columns: &[Column],
    reads: &RefreshReads,
    independent: &Independent,
) -> Result<Projection> {
    let mut attempt = independent.attempt(store);
    let demand: Vec<_> = columns
        .iter()
        .map(|(name, id, _)| (name.clone(), Some(*id)))
        .collect();
    let formulas = DisplayFormulas::default();
    Type::with_proof_memo(|| loop {
        let result = super::with_decisions(
            &attempt,
            root,
            &demand,
            &formulas,
            temporary,
            attempt.request.mode,
            |local, conditions, decisions| {
                let mut planner =
                    super::planner(&attempt, local, &formulas, conditions, decisions, None)?;
                let mut output = planner.raw_projection(root, columns, &reads.documents)?;
                let mut catalogs = BTreeSet::new();
                let ctes = planner.finish_with_catalogs(&mut output, Some(&mut catalogs))?;
                if reads
                    .bound_catalogs
                    .as_ref()
                    .is_some_and(|known| !catalogs.is_subset(known))
                {
                    return super::unsupported("unrecorded refresh catalog");
                }
                if !planner.parameters.is_empty() {
                    return super::unsupported("a refresh formula requiring query parameters");
                }
                let roles = super::output_roles(&mut planner);
                let (ctes, query) =
                    relation::flat::normalize(&ctes, &output, &roles, &planner.layouts)?;
                let mut scans = BTreeSet::new();
                for body in ctes.iter().map(|(_, query)| query).chain([&query]) {
                    body.visit_tables(&mut |name| {
                        scans.insert(name.to_owned());
                    });
                }
                if let Some(scan) = scans.iter().find(|scan| !independent.available(scan)) {
                    return super::unsupported(format!("excluded refresh source {scan}"));
                }
                Ok(Projection {
                    ctes,
                    query,
                    scans,
                    catalogs,
                })
            },
        );
        match result {
            Err(error @ (Failure::NoStorage { .. } | Failure::Unsupported(..))) => {
                if !attempt.recoveries.get_mut().retry(false) {
                    let slots = columns
                        .iter()
                        .map(|c| c.0.as_str())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(CoreError::UnavailableReference(format!(
                        "no independent implementation of {} [{}]: {}",
                        reads.target,
                        slots,
                        error.into_error()
                    )));
                }
                crate::interrupt::planning_charge(1)?;
            }
            result => return result.map_err(Failure::into_error),
        }
    })
}

impl Planner<'_> {
    // Encode only at the target boundary. Use typed role projections,
    // never a display formula or a lookup on a second population.
    fn stored_product(
        &mut self,
        value: layout::Value,
        dtype: &Type,
        path: &crate::model::DocumentPath<'_>,
    ) -> super::Result<Sql> {
        use crate::sql::{document::Op, relation::Call};
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let Some(fields) = dtype.product_layout(&null)? else {
            return super::unsupported("a stored product needs a fixed set of roles");
        };
        let positional = fields[0].name == "1";
        let mut args = Vec::new();
        for field in fields.iter() {
            let (key, child) = path.child(&field.name);
            if !positional {
                args.push(Sql::text(key.to_owned()));
            }
            let ty = PhysicalType::logical(&field.dtype)?;
            let part = self.role_value(&value, &field.name, ty);
            args.push(if ty == PhysicalType::Variant {
                self.stored_product(part, &field.dtype, &child)?
            } else if layout::always_null(&part.sql) {
                scalar::typed_null(ty)
            } else {
                part.sql
            });
        }
        let stored = Sql::call(Call::Document(Op::Pack { positional }), args);
        Ok(if value.is_present_product() {
            stored
        } else {
            Sql::case(
                [(value.sql.is_null(true), stored)],
                scalar::typed_null(PhysicalType::Variant),
            )
        })
    }

    /// Read precisely the requested formulas. No display formulas, string
    /// conversions, implicit row labels or user-visible metric expansion.
    fn raw_projection(
        &mut self,
        root: &CellId,
        columns: &[Column],
        documents: &BTreeMap<String, crate::model::DocumentFormat>,
    ) -> super::Result<Query> {
        let mut parts = Vec::new();
        for scope in self.populations(root)? {
            let mut projection = Vec::new();
            for (name, id, physical) in columns {
                let value = self.cell(id, scope.rows)?;
                let value = self.on_population(value, &scope);
                if *physical == PhysicalType::Variant {
                    let (dtype, _) = crate::storage::bindings::physical_result(*id, self.fetch())?;
                    let path = crate::model::DocumentPath::new(documents.get(name));
                    projection.push(self.stored_product(value, &dtype, &path)?.aliased(name));
                    continue;
                }
                let sql = value.sql;
                let scalar = if layout::always_null(&sql) {
                    scalar::typed_null(*physical)
                } else if sql.physical() == *physical {
                    sql
                } else if sql.physical().common(*physical) == *physical {
                    scalar::widen(&sql, sql.physical(), *physical)?
                } else {
                    return super::unsupported(format!("incompatible refresh column {name}"));
                };
                projection.push(scalar.aliased(name));
            }
            if projection.is_empty() {
                projection.push(Sql::int(1).aliased("__row"));
            }
            parts.push(self.select(projection, scope)?);
        }
        match parts.len() {
            0 => super::defect("refresh population without a typed scope"),
            1 => Ok(parts.pop().expect("one part")),
            _ => Ok(Query::union(parts, true)),
        }
    }
}
