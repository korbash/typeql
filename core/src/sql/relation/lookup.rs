//! Lookups as value nodes (architecture §3.10, «Соединения»): a column of
//! the row of another relation found by keys is a scalar node that names
//! the lookup. A pass over each select turns the distinct lookups it reads
//! into joins: equal lookups (relation, kind and every key) are one join.
use super::*;
#[path = "lookup/coverage.rs"]
mod coverage;
use coverage::Coverage;
pub(super) use coverage::Region;

/// The row of `relation` that a fact of the select finds.
#[derive(Debug)]
pub(in crate::sql) struct Lookup {
    pub(in crate::sql) relation: RelationRef,
    pub(in crate::sql) kind: LookupKind,
    /// The prefix of the alias the join gets.
    pub(in crate::sql) hint: &'static str,
    /// The output of the target that the planner projects as evidence that
    /// a row matched (TRUE on every target row), when it made one.
    pub(in crate::sql) present: Option<String>,
}

// Alias hints affect spelling only; lookup identity is its relation and
// complete matching operation.
impl PartialEq for Lookup {
    fn eq(&self, other: &Self) -> bool {
        self.relation == other.relation && self.kind == other.kind
    }
}
impl Eq for Lookup {}
impl std::hash::Hash for Lookup {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        std::hash::Hash::hash(&(&self.relation, &self.kind), state);
    }
}
impl PartialOrd for Lookup {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for Lookup {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.relation, &self.kind).cmp(&(&other.relation, &other.kind))
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(in crate::sql) enum LookupKind {
    /// The row whose columns equal the keys: a left join, or an inner join
    /// where every fact has a row (a table that stores the whole set).
    Keys { keys: Vec<JoinKey>, inner: bool },
    /// The one row of a relation without keys (a total over all facts).
    Single,
    /// The observation at the latest key at or before the probe (or the
    /// earliest later one with `next`).
    Temporal { probe: Sql, next: bool },
}

impl Lookup {
    /// The key of a scalar group may already have been tested for membership.
    /// A chain of CASE guards with NULL defaults returns either the very same
    /// key or NULL. Reuse its original lookup only if no hit can be masked.
    /// A miss remains a miss. Keep the guards on the projected value itself.
    pub(in crate::sql) fn group(
        relation: RelationRef,
        probe: Sql,
        hint: &'static str,
    ) -> Result<Arc<Self>> {
        let mut current = &probe;
        let mut guarded = None;
        while let Expression::Value(op, parts) = current.0.as_ref() {
            match op {
                ValueOp::Scalar { carrier, .. } if *carrier == parts[0].physical() => {
                    current = &parts[0];
                }
                ValueOp::Case if parts.len() == 3 && parts[2].is_literal_null() => {
                    current = &parts[1];
                    guarded = Some(current);
                }
                _ => break,
            }
        }
        if let Some(key) = guarded.filter(|_| !probe.may_raise() && probe.physical() != PhysicalType::Variant) {
            let prior = Self::equal(relation.clone(), key.clone(), "value", false, hint);
            let mut used = false;
            probe.visit_lookups(&mut |lookup| used |= lookup == &prior);
            if used {
                // Equality cannot match a NULL probe or a NULL group key.
                let found = Sql::found(&prior, "value", key.physical());
                let mut coverage = Coverage::default();
                let missing_key = coverage.null_rows(key)?;
                let missing_row = coverage.null_rows(&found)?;
                let absent = coverage.or(missing_key, missing_row)?;
                let masked = coverage.null_rows(&probe)?;
                if coverage.except(masked, absent)? == Region::EMPTY {
                    return Ok(prior);
                }
            }
        }
        Ok(Self::equal(relation, probe, "value", false, hint))
    }

    /// The row whose `column` equals `probe` (a left join; an inner join
    /// with `inner`, where every fact has a row).
    pub(in crate::sql) fn equal(
        relation: RelationRef,
        probe: Sql,
        column: &str,
        inner: bool,
        hint: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self {
            relation,
            kind: LookupKind::Keys {
                keys: vec![JoinKey {
                    probe,
                    column: column.into(),
                    null_safe: false,
                }],
                inner,
            },
            hint,
            present: None,
        })
    }

    pub(in crate::sql) fn keys(
        relation: RelationRef,
        keys: Vec<JoinKey>,
        hint: &'static str,
    ) -> Arc<Self> {
        Arc::new(Self {
            relation,
            kind: LookupKind::Keys { keys, inner: false },
            hint,
            present: None,
        })
    }

    /// The same lookup into a target whose output `present` the planner
    /// projects as the marker of a matched row.
    pub(in crate::sql) fn with_present(self: &Arc<Self>, present: String) -> Arc<Self> {
        Arc::new(Self {
            relation: self.relation.clone(),
            kind: self.kind.clone(),
            hint: self.hint,
            present: Some(present),
        })
    }

    pub(in crate::sql) fn probes(&self) -> Vec<&Sql> {
        match &self.kind {
            LookupKind::Keys { keys, .. } => keys.iter().map(|key| &key.probe).collect(),
            LookupKind::Single => Vec::new(),
            LookupKind::Temporal { probe, .. } => vec![probe],
        }
    }

    pub(in crate::sql) fn may_raise(&self) -> bool {
        self.probes().into_iter().any(Sql::may_raise)
    }

    pub(in crate::sql) fn has_fallible_probe(&self) -> bool {
        self.probes().into_iter().any(Sql::row_may_raise)
    }

    /// The same lookup with every key probe rewritten.
    pub(in crate::sql) fn map_probes(self: &Arc<Self>, map: &mut dyn FnMut(&Sql) -> Sql) -> Arc<Self> {
        let kind = match &self.kind {
            LookupKind::Keys { keys, inner } => {
                let mut updated = None;
                for (i, key) in keys.iter().enumerate() {
                    let probe = map(&key.probe);
                    if probe != key.probe {
                        updated.get_or_insert_with(|| keys.clone())[i].probe = probe;
                    }
                }
                let Some(keys) = updated else { return self.clone() };
                LookupKind::Keys { keys, inner: *inner }
            }
            LookupKind::Single => return self.clone(),
            LookupKind::Temporal { probe, next } => {
                let updated = map(probe);
                if updated == *probe { return self.clone(); }
                LookupKind::Temporal { probe: updated, next: *next }
            }
        };
        Arc::new(Self {
            relation: self.relation.clone(),
            kind,
            hint: self.hint,
            present: self.present.clone(),
        })
    }

    pub(in crate::sql) fn visit_probes(&self, visit: &mut dyn FnMut(&Sql)) {
        for probe in self.probes() {
            visit(probe);
        }
    }
}

impl Sql {
    /// A lookup guard may discard a whole target only when there are no
    /// selecting rows. Keep fallible guards in their evaluation order.
    pub(in crate::sql) fn excludes_lookup(&self) -> Result<bool> {
        Ok(!self.may_raise() && Coverage::default().true_rows(self)? == Region::EMPTY)
    }

    /// The column `name` of the row `lookup` finds; null where none is found.
    pub(in crate::sql) fn found(lookup: &Arc<Lookup>, name: &str, physical: PhysicalType) -> Self {
        Self::new(Expression::Found(
            lookup.clone(),
            ColumnRef {
                relation: String::new(),
                name: name.into(),
                physical,
                nullable: true,
                literal: None,
            },
        ))
    }

    /// The lookups this value reads, innermost first.
    pub(in crate::sql) fn visit_lookups(&self, visit: &mut dyn FnMut(&Arc<Lookup>)) {
        self.visit_found(&mut |lookup, _| visit(lookup));
    }

    pub(in crate::sql) fn visit_found(
        &self,
        visit: &mut dyn FnMut(&Arc<Lookup>, &ColumnRef),
    ) {
        self.visit_nodes(true, &mut HashSet::new(), &mut |node| {
            if let Expression::Found(lookup, column) = node.0.as_ref() {
                visit(lookup, column);
            }
        });
    }

    /// The value with the work its literals decide removed and without
    /// typing annotations (`Scalar` over the carrier the operand already
    /// has): a key projected from a tuple whose tag is a literal of the
    /// current part is the key column itself. Every rewrite keeps the value.
    pub(in crate::sql) fn decided(&self) -> Sql {
        // Only exactly compared literals decide an equality (`Literal::exact`).
        let same_kind = |a: &Sql, b: &Sql| a.constant()?.sql_equal(b.constant()?);
        self.rewrite(&mut |node| match node.0.as_ref() {
            Expression::Value(ValueOp::Scalar { carrier, .. }, operands)
                if operands[0].physical() == *carrier =>
            {
                Some(operands[0].clone())
            }
            Expression::Value(ValueOp::Equal(_), operands) if operands.len() == 2 => {
                same_kind(&operands[0], &operands[1]).map(Sql::bool)
            }
            Expression::Native(NativeOp::Coalesce, operands)
                if operands.first().is_some_and(|first| first.constant().is_some() && !first.is_literal_null()) =>
            {
                Some(operands[0].clone())
            }
            Expression::Value(ValueOp::Case, parts) if parts.len() % 2 == 1 => {
                let (branches, fallback) = parts.split_at(parts.len() - 1);
                let mut kept = Vec::new();
                for pair in branches.chunks(2) {
                    match pair[0].constant_bool() {
                        Some(false) => continue,
                        Some(true) if kept.is_empty() => return Some(pair[1].clone()),
                        _ => kept.push((pair[0].clone(), pair[1].clone())),
                    }
                }
                if kept.is_empty() {
                    return Some(fallback[0].clone());
                }
                (kept.len() * 2 != branches.len()).then(|| Sql::case(kept, fallback[0].clone()))
            }
            _ => None,
        })
    }

    /// Whether the value reads the row of some lookup.
    pub(in crate::sql) fn reads_lookup(&self) -> bool {
        let mut found = false;
        self.visit_lookups(&mut |_| found = true);
        found
    }

    /// One pure substitution over all roots of one scope. The traversal
    /// table cannot outlive or be rebound to a different substitution.
    /// Callers with effects per occurrence must keep separate walks.
    pub(in crate::sql) fn rewriter(
        map: impl Fn(&Sql, &Sql) -> Option<Sql>,
    ) -> impl FnMut(&mut Sql) {
        Self::scoped_rewriter(true, map)
    }

    pub(super) fn local_rewriter(map: impl Fn(&Sql, &Sql) -> Option<Sql>) -> impl FnMut(&mut Sql) {
        Self::scoped_rewriter(false, map)
    }

    fn scoped_rewriter(
        probes: bool,
        mut map: impl Fn(&Sql, &Sql) -> Option<Sql>,
    ) -> impl FnMut(&mut Sql) {
        let mut memo = HashMap::new();
        move |value| *value = value.rewrite_memo(probes, false, &mut map, &mut memo)
    }

    /// The value with every node rewritten bottom up by `map` (which returns
    /// `None` to keep a node), the probes of lookups included.
    pub(in crate::sql) fn rewrite(&self, map: &mut dyn FnMut(&Sql) -> Option<Sql>) -> Sql {
        self.rewrite_memo(true, false, &mut |_, rebuilt| map(rebuilt), &mut HashMap::new())
    }

    /// The pipeline owns the traversal table for the duration of a substitution.
    pub(in crate::sql) fn rewrite_original_in_scope(
        &self,
        memo: &mut HashMap<SqlId, Sql>,
        map: &mut dyn FnMut(&Sql, &Sql) -> Option<Sql>,
    ) -> Sql {
        self.rewrite_memo(true, false, map, memo)
    }

    /// Ordinary scalar inputs, excluding lookup probes. Reuse an unchanged
    /// node directly. Allocate operands only from the first changed edge.
    pub(super) fn map_inputs(&self, mut child: impl FnMut(&Sql) -> Sql) -> Sql {
        match self.0.as_ref() {
            Expression::Alias { name, value } => {
                let input = child(value);
                if input == *value { self.clone() } else { input.aliased(name) }
            }
            Expression::GroupAggregate(value) => {
                let input = child(value);
                if input == *value { self.clone() } else { input.group_aggregate() }
            }
            Expression::Native(_, parts) | Expression::Value(_, parts) => {
                for (index, part) in parts.iter().enumerate() {
                    let input = child(part);
                    if input != *part {
                        let mut updated = Vec::with_capacity(parts.len());
                        updated.extend_from_slice(&parts[..index]);
                        updated.push(input);
                        updated.extend(parts[index + 1..].iter().map(child));
                        return match self.0.as_ref() {
                            Expression::Native(op, _) => Sql::native(*op, updated),
                            Expression::Value(op, _) => Sql::value(*op, updated),
                            _ => unreachable!(),
                        };
                    }
                }
                self.clone()
            }
            _ => self.clone(),
        }
    }

    fn rewrite_memo(
        &self,
        probes: bool,
        strip_demand: bool,
        map: &mut dyn FnMut(&Sql, &Sql) -> Option<Sql>,
        memo: &mut HashMap<SqlId, Sql>,
    ) -> Sql {
        fn walk(
            value: &Sql,
            probes: bool,
            strip_demand: bool,
            map: &mut dyn FnMut(&Sql, &Sql) -> Option<Sql>,
            memo: &mut HashMap<SqlId, Sql>,
        ) -> Sql {
            let identity = value.1;
            if let Some(known) = memo.get(&identity) {
                return known.clone();
            }
            let mut child = |value: &Sql| walk(value, probes, strip_demand, map, memo);
            let rebuilt = match value.0.as_ref() {
                Expression::Found(lookup, column) if probes => {
                    let updated = lookup.map_probes(&mut child);
                    if Arc::ptr_eq(lookup, &updated) {
                        value.clone()
                    } else {
                        Sql::new(Expression::Found(updated, column.clone()))
                    }
                }
                Expression::Value(ValueOp::LookupDemand, parts) if strip_demand => child(&parts[0]),
                _ => value.map_inputs(child),
            };
            let result = map(value, &rebuilt).unwrap_or(rebuilt);
            memo.insert(identity, result.clone());
            result
        }
        walk(self, probes, strip_demand, map, memo)
    }
}

/// Rows that lookups may not find, as the planner knows them: a found row
/// is missing exactly where its non-null-safe key column, or the presence
/// marker the planner projected into its target, reads NULL; a value is NULL without it when it reads
/// that row, a row found by a key that is NULL then, or chooses only such
/// values.
struct LookupRows;

impl super::presence::Rows for LookupRows {
    type Row = Arc<Lookup>;

    fn witness(&self, tested: &Sql) -> Option<Arc<Lookup>> {
        let mut tested = tested;
        while let Expression::Value(ValueOp::Scalar { .. }, parts) = tested.0.as_ref() {
            tested = &parts[0];
        }
        let Expression::Found(lookup, column) = tested.0.as_ref() else {
            return None;
        };
        let keyed = matches!(&lookup.kind, LookupKind::Keys { keys, .. }
            if keys.iter().any(|key| key.column == column.name && !key.null_safe));
        let marker = lookup.present.as_deref() == Some(column.name.as_str());
        (keyed || marker).then(|| lookup.clone())
    }

    fn null_without(&self, value: &Sql, row: &Arc<Lookup>) -> bool {
        match value.0.as_ref() {
            Expression::Alias { value, .. } => self.null_without(value, row),
            Expression::Value(ValueOp::Scalar { .. }, parts) => self.null_without(&parts[0], row),
            Expression::Value(ValueOp::Case, arms) => arms
                .iter()
                .skip(1)
                .step_by(2)
                .chain(arms.last())
                .all(|result| result.is_literal_null() || self.null_without(result, row)),
            Expression::Found(found, _) => {
                found == row
                    || matches!(&found.kind, LookupKind::Keys { keys, .. }
                        if keys.iter().any(|key| !key.null_safe && self.null_without(&key.probe, row)))
            }
            _ => value.is_literal_null(),
        }
    }
}

enum DemandNode {
    Value(Vec<usize>),
    Population(Vec<usize>),
    Coalesce(Vec<(usize, Sql)>),
    Branch {
        value: usize,
        use_site: Sql,
        test: usize,
        condition: Sql,
    },
}

#[derive(Default)]
struct DemandGraph {
    postorder: Vec<DemandNode>,
    expressions: HashMap<SqlId, usize>,
    lookups: HashMap<Arc<Lookup>, usize>,
}

impl DemandGraph {
    fn lookup(&mut self, lookup: &Arc<Lookup>) -> Result<usize> {
        if let Some(&known) = self.lookups.get(lookup) {
            return Ok(known);
        }
        crate::interrupt::planning_charge(1)?;
        let probes = lookup
            .probes()
            .into_iter()
            .map(|probe| self.expression(probe))
            .collect::<Result<Vec<_>>>()?;
        let id = self.postorder.len();
        self.postorder.push(DemandNode::Value(probes));
        self.lookups.insert(lookup.clone(), id);
        Ok(id)
    }

    fn expression(&mut self, sql: &Sql) -> Result<usize> {
        let key = sql.1;
        if let Some(&known) = self.expressions.get(&key) {
            return Ok(known);
        }
        crate::interrupt::planning_charge(1)?;
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlDemandNodes);
        let node = match sql.0.as_ref() {
            Expression::Found(lookup, _) => DemandNode::Value(vec![self.lookup(lookup)?]),
            Expression::Value(ValueOp::LookupDemand, parts) => DemandNode::Branch {
                use_site: sql.clone(),
                value: self.expression(&parts[0])?,
                test: self.expression(&parts[1])?,
                condition: parts[1].clone(),
            },
            Expression::Value(ValueOp::Coalesce, parts) if sql.has_fallible_lookup() => {
                DemandNode::Coalesce(parts.iter().map(|part| {
                    Ok((self.expression(part)?, part.clone().is_null(false)))
                }).collect::<Result<_>>()?)
            }
            Expression::Native(NativeOp::Window { .. }, parts)
            | Expression::Value(ValueOp::Window { .. }, parts) => {
                DemandNode::Population(
                    parts.iter().map(|part| self.expression(part)).collect::<Result<_>>()?,
                )
            }
            Expression::GroupAggregate(value) => {
                DemandNode::Population(vec![self.expression(value)?])
            }
            Expression::Alias { value, .. } => DemandNode::Value(vec![self.expression(value)?]),
            Expression::Value(_, parts) | Expression::Native(_, parts) => DemandNode::Value(
                parts
                    .iter()
                    .map(|part| self.expression(part))
                    .collect::<Result<_>>()?,
            ),
            _ => DemandNode::Value(Vec::new()),
        };
        let id = self.postorder.len();
        self.postorder.push(node);
        self.expressions.insert(key, id);
        Ok(id)
    }

    /// Each shared definition is traversed under the union of its incoming
    /// demands, so a diamond in the expression DAG is never expanded into
    /// all paths to the definition.
    fn conditions(&self, roots: Vec<usize>, coverage: &mut Coverage, population: &Demand) -> Result<Vec<Demand>> {
        let mut demands = vec![None; self.postorder.len()];
        for root in roots {
            demands[root] = Some(Demand::Always);
        }
        for (index, node) in self.postorder.iter().enumerate().rev() {
            let demand = demands[index].clone().unwrap();
            let mut add = |child, additional: Demand, coverage: &mut Coverage| -> Result<()> {
                let slot: &mut Option<Demand> = &mut demands[child];
                *slot = Some(match slot.take() {
                    Some(previous) => previous.or(additional, coverage)?,
                    None => additional,
                });
                Ok(())
            };
            match node {
                DemandNode::Value(parts) => {
                    for &part in parts {
                        add(part, demand.clone(), coverage)?;
                    }
                }
                DemandNode::Population(parts) => {
                    for &part in parts {
                        add(part, population.clone(), coverage)?;
                    }
                }
                DemandNode::Coalesce(parts) => {
                    let mut remaining = demand;
                    for (part, missing) in parts {
                        add(*part, remaining.clone(), coverage)?;
                        remaining = remaining.under(missing, coverage)?;
                    }
                }
                DemandNode::Branch {
                    value,
                    test,
                    condition,
                    ..
                } => {
                    add(*test, demand.clone(), coverage)?;
                    add(*value, demand.under(condition, coverage)?, coverage)?;
                }
            }
        }
        Ok(demands.into_iter().map(Option::unwrap).collect())
    }
}

/// Boolean demand is separate from SQL's scalar CASE. Two incoming demands
/// can become known independently, even when either reads a lookup gated by
/// the other. Keep the connectives so scheduling can use the known part.
struct Guard {
    id: usize,
    sql: Sql,
    region: Region,
    kind: GuardKind,
}

enum GuardKind {
    Test,
    And(Arc<Guard>, Sql),
    Or(Arc<Guard>, Arc<Guard>),
}

#[derive(Clone)]
enum Demand {
    Always,
    When(Arc<Guard>),
}

impl Demand {
    fn under(self, condition: &Sql, coverage: &mut Coverage) -> Result<Self> {
        if condition.constant_bool() == Some(true) {
            return Ok(self);
        }
        let region = coverage.true_rows(condition)?;
        self.under_region(condition, region, coverage)
    }

    fn under_region(self, condition: &Sql, region: Region, coverage: &mut Coverage) -> Result<Self> {
        Ok(match self {
            Self::Always => Self::When(Arc::new(Guard {
                id: coverage.next_guard(),
                sql: condition.clone(),
                region,
                kind: GuardKind::Test,
            })),
            Self::When(outer) if outer.sql == *condition => Self::When(outer),
            Self::When(outer) => {
                let both = coverage.and(outer.region, region)?;
                if both == outer.region {
                    Self::When(outer)
                } else {
                    Self::When(Arc::new(Guard {
                id: coverage.next_guard(),
                        sql: Sql::native_case(
                            None, [(outer.sql.clone(), condition.clone())], Some(Sql::bool(false)),
                        ),
                        region: both,
                        kind: GuardKind::And(outer, condition.clone()),
                    }))
                }
            }
        })
    }

    fn or(self, other: Self, coverage: &mut Coverage) -> Result<Self> {
        let (Self::When(left), Self::When(right)) = (self, other) else {
            return Ok(Self::Always);
        };
        let region = coverage.or(left.region, right.region)?;
        Ok(if left.id == right.id
            || (matches!((&left.kind, &right.kind), (GuardKind::Test, GuardKind::Test))
                && left.sql == right.sql)
        {
            Self::When(left)
        } else if let Some(sql) = coverage.independent(region) {
            if region == Region::ALL {
                Self::Always
            } else {
                Self::When(Arc::new(Guard {
                id: coverage.next_guard(),
                    sql,
                    region,
                    kind: GuardKind::Test,
                }))
            }
        } else {
            // A region can absorb another region without absorbing its
            // evaluation order. The dominated term may be the only guard
            // that can start a lookup before the dominating term is ready.
            let sql = if region == left.region {
                left.sql.clone()
            } else if region == right.region {
                right.sql.clone()
            } else {
                Sql::native_case(
                    None, [(left.sql.clone(), Sql::bool(true))], Some(right.sql.clone()),
                )
            };
            Self::When(Arc::new(Guard {
                id: coverage.next_guard(),
                sql,
                region,
                kind: GuardKind::Or(left, right),
            }))
        })
    }

    fn region(&self) -> Region {
        match self {
            Self::Always => Region::ALL,
            Self::When(guard) => guard.region,
        }
    }

    fn sql(&self) -> Option<&Sql> {
        match self {
            Self::Always => None,
            Self::When(guard) => Some(&guard.sql),
        }
    }
}

struct Components<K> {
    index: HashMap<K, usize>,
    stack: Vec<K>,
    live: HashSet<K>,
    ordered: Vec<Vec<K>>,
}

impl<K: Clone + Eq + Hash> Components<K> {
    /// Tarjan's algorithm yields each component after its dependencies.
    fn connect(
        &mut self,
        lookup: &K,
        edges: &HashMap<K, Vec<K>>,
    ) -> Result<usize> {
        crate::interrupt::planning_charge(1 + edges[lookup].len())?;
        let index = self.index.len();
        self.index.insert(lookup.clone(), index);
        self.stack.push(lookup.clone());
        self.live.insert(lookup.clone());
        let mut low = index;
        for next in &edges[lookup] {
            let bound = match self.index.get(next) {
                None => self.connect(next, edges)?,
                Some(&prior) if self.live.contains(next) => prior,
                Some(_) => continue,
            };
            low = low.min(bound);
        }
        if low == index {
            let start = self.stack.iter().rposition(|item| item == lookup).unwrap();
            let component = self.stack.split_off(start);
            for item in &component {
                self.live.remove(item);
            }
            self.ordered.push(component);
        }
        Ok(low)
    }
}

fn dependency_components<K: Clone + Eq + Hash>(
    roots: impl IntoIterator<Item = K>,
    edges: &HashMap<K, Vec<K>>,
) -> Result<Vec<Vec<K>>> {
    let mut components = Components {
        index: HashMap::new(),
        stack: Vec::new(),
        live: HashSet::new(),
        ordered: Vec::new(),
    };
    for root in roots {
        if !components.index.contains_key(&root) {
            components.connect(&root, edges)?;
        }
    }
    Ok(components.ordered)
}

/// A lookup in a cyclic component can become readable in different stages
/// for different facts. A stage's permission is independent of whether the
/// lookup found a row, or whether the found row had NULL in a column.
enum Joined {
    Direct(String),
    Staged {
        columns: Vec<(Region, Sql, String)>,
        ready: Sql,
        region: Region,
    },
}

impl Joined {
    fn region(&self) -> Region {
        match self {
            Self::Direct(_) => Region::ALL,
            Self::Staged { region, .. } => *region,
        }
    }

    fn column(&self, lookup: &Lookup, column: &ColumnRef) -> Sql {
        let leaf = |alias: &str| column.at(alias, &column.name);
        match self {
            Self::Direct(alias) => leaf(alias),
            Self::Staged { columns, .. } => {
                let masked_matches_null = matches!(&lookup.kind, LookupKind::Keys { keys, .. }
                    if keys.iter().all(|key| key.null_safe));
                if masked_matches_null {
                    Sql::case(
                        columns
                            .iter()
                            .map(|(_, guard, alias)| (guard.clone(), leaf(alias))),
                        Sql::null(),
                    )
                } else if let [(_, _, alias)] = columns.as_slice() {
                    leaf(alias)
                } else {
                    Sql::value(
                        ValueOp::Coalesce,
                        columns.iter().map(|(_, _, alias)| leaf(alias)),
                    )
                }
            }
        }
    }
}

struct Resolution<'a> {
    joined: &'a HashMap<Arc<Lookup>, Joined>,
    values: HashMap<SqlId, Sql>,
    readiness: HashMap<SqlId, Sql>,
    use_sites: HashMap<SqlId, Sql>,
}

impl Resolution<'_> {
    fn new(joined: &HashMap<Arc<Lookup>, Joined>) -> Resolution<'_> {
        Resolution {
            joined,
            values: HashMap::new(),
            readiness: HashMap::new(),
            use_sites: HashMap::new(),
        }
    }

    fn value(&mut self, value: &Sql) -> Sql {
        value.rewrite_memo(
            false,
            true,
            &mut |original, node| {
                if let Some(value) = self.use_sites.get(&original.1) {
                    return Some(value.clone());
                }
                match node.0.as_ref() {
                    Expression::Found(lookup, column) => Some(
                        self.joined
                            .get(lookup)
                            .map_or_else(Sql::null, |joined| joined.column(lookup, column)),
                    ),
                    _ => None,
                }
            },
            &mut self.values,
        )
    }

    fn choose(&self, when: Sql, yes: Sql, no: Sql) -> Sql {
        Sql::native_case(None, [(when, yes)], Some(no))
    }

    /// Sufficient permission to evaluate the value. Readiness is distinct
    /// from NULL and follows the original CASE and COALESCE order.
    fn ready(&mut self, value: &Sql) -> Result<Sql> {
        if let Expression::Found(lookup, _) = value.0.as_ref() {
            return Ok(match self.joined.get(lookup) {
                Some(Joined::Direct(_)) => Sql::bool(true),
                Some(Joined::Staged { ready, .. }) => ready.clone(),
                None => Sql::bool(false),
            });
        }
        if let Some(known) = self.readiness.get(&value.1) {
            return Ok(known.clone());
        }
        crate::interrupt::planning_charge(1)?;
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlReadinessSteps);
        let ready = self.inputs_ready(value)?;
        self.readiness.insert(value.1, ready.clone());
        Ok(ready)
    }

    fn inputs_ready(&mut self, value: &Sql) -> Result<Sql> {
        Ok(match value.0.as_ref() {
            Expression::Value(ValueOp::LookupDemand, parts) => self.ready(&parts[0])?,
            Expression::Value(ValueOp::Case, parts) => {
                let (fallback, cases) = parts.split_last().expect("CASE has a default");
                self.case_ready(None, cases, Some(fallback))?
            }
            Expression::Native(NativeOp::Case { simple, fallback }, parts) => {
                let offset = usize::from(*simple);
                let end = parts.len() - usize::from(*fallback);
                self.case_ready((*simple).then(|| &parts[0]), &parts[offset..end], parts.get(end))?
            }
            Expression::Value(ValueOp::Coalesce, parts)
            | Expression::Native(NativeOp::Coalesce, parts) => {
                let mut ready = Sql::bool(true);
                for part in parts.iter().rev() {
                    let part_ready = self.ready(part)?;
                    if ready.constant_bool() != Some(true) {
                        let present = Sql::native(
                            NativeOp::IsNull { negated: true, wrapped: true },
                            [self.value(part)],
                        );
                        ready = Sql::permission_or(present, ready);
                    }
                    ready = Sql::permission_and(part_ready, ready);
                }
                ready
            }
            _ => {
                let mut ready = Sql::bool(true);
                for part in super::share::inputs(value) {
                    ready = Sql::permission_and(ready, self.ready(part)?);
                }
                ready
            }
        })
    }

    fn case_ready(
        &mut self,
        subject: Option<&Sql>,
        arms: &[Sql],
        fallback: Option<&Sql>,
    ) -> Result<Sql> {
        let mut ready = fallback.map(|fallback| self.ready(fallback)).transpose()?
            .unwrap_or_else(|| Sql::bool(true));
        for arm in arms.rchunks_exact(2) {
            let test_ready = self.ready(&arm[0])?;
            let then_ready = self.ready(&arm[1])?;
            if then_ready != ready {
                let test = self.value(&arm[0]);
                let test = match subject {
                    Some(subject) => Sql::compare(
                        Binary::Operator(Operator::Equal), self.value(subject), test, true,
                    ),
                    None => test,
                };
                ready = self.choose(test, then_ready, ready);
            }
            ready = Sql::permission_and(test_ready, ready);
        }
        if let Some(subject) = subject {
            ready = Sql::permission_and(self.ready(subject)?, ready);
        }
        Ok(ready)
    }
}

struct Available<'a> {
    coverage: &'a mut Coverage,
    joined: &'a HashMap<Arc<Lookup>, Joined>,
    values: HashMap<Sql, Region>,
    demands: HashMap<usize, Region>,
    proved: HashMap<Region, Region>,
    rendered: HashMap<(usize, Region), Sql>,
}

impl<'a> Available<'a> {
    fn new(coverage: &'a mut Coverage, joined: &'a HashMap<Arc<Lookup>, Joined>) -> Self {
        Self {
            coverage,
            joined,
            values: HashMap::new(),
            demands: HashMap::new(),
            proved: HashMap::new(),
            rendered: HashMap::new(),
        }
    }

    fn ready(&mut self, value: &Sql) -> Result<Region> {
        if let Some(&known) = self.values.get(value) {
            return Ok(known);
        }
        let region = self.definition(value)?;
        self.values.insert(value.clone(), region);
        Ok(region)
    }

    fn definition(&mut self, value: &Sql) -> Result<Region> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlReadinessSteps);
        crate::interrupt::planning_charge(1)?;
        Ok(match value.0.as_ref() {
            Expression::Found(lookup, _) => self.joined.get(lookup).map_or(Region::EMPTY, Joined::region),
            Expression::Alias { value, .. }
            | Expression::GroupAggregate(value) => self.ready(value)?,
            Expression::Value(ValueOp::LookupDemand, parts) => self.ready(&parts[0])?,
            Expression::Value(ValueOp::Case, parts) => {
                let (fallback, cases) = parts.split_last().expect("CASE has a default");
                self.case(None, cases, Some(fallback))?
            }
            Expression::Native(NativeOp::Case { simple, fallback }, parts) => {
                let offset = usize::from(*simple);
                let end = parts.len() - usize::from(*fallback);
                self.case(
                    (*simple).then(|| &parts[0]),
                    &parts[offset..end],
                    parts.get(end),
                )?
            }
            Expression::Value(ValueOp::Coalesce, parts)
            | Expression::Native(NativeOp::Coalesce, parts) => {
                let mut pending = Region::ALL;
                let mut ready = Region::EMPTY;
                for part in parts {
                    let part_ready = self.ready(part)?;
                    pending = self.coverage.and(pending, part_ready)?;
                    let is_null = self.coverage.null_rows(part)?;
                    let present = self.coverage.except(pending, is_null)?;
                    ready = self.coverage.or(ready, present)?;
                    pending = self.coverage.and(pending, is_null)?;
                }
                self.coverage.or(ready, pending)?
            }
            Expression::Value(_, parts) | Expression::Native(_, parts) => {
                let mut ready = Region::ALL;
                for part in parts {
                    let part_ready = self.ready(part)?;
                    ready = self.coverage.and(ready, part_ready)?;
                    if ready == Region::EMPTY {
                        break;
                    }
                }
                ready
            }
            _ => Region::ALL,
        })
    }

    fn case(
        &mut self,
        subject: Option<&Sql>,
        arms: &[Sql],
        otherwise: Option<&Sql>,
    ) -> Result<Region> {
        let mut pending = match subject {
            Some(subject) => self.ready(subject)?,
            None => Region::ALL,
        };
        let mut ready = Region::EMPTY;
        for arm in arms.chunks_exact(2) {
            let when_ready = self.ready(&arm[0])?;
            pending = self.coverage.and(pending, when_ready)?;
            if pending == Region::EMPTY {
                break;
            }
            let test = subject.map_or_else(
                || arm[0].clone(),
                |subject| Sql::binary(Operator::Equal, subject.clone(), arm[0].clone(), false),
            );
            let yes = self.coverage.true_rows(&test)?;
            let selected = self.coverage.and(pending, yes)?;
            let body = self.ready(&arm[1])?;
            let result = self.coverage.and(selected, body)?;
            ready = self.coverage.or(ready, result)?;
            pending = self.coverage.except(pending, yes)?;
        }
        if let Some(otherwise) = otherwise {
            let fallback = self.ready(otherwise)?;
            pending = self.coverage.and(pending, fallback)?;
        }
        self.coverage.or(ready, pending)
    }

    fn test(&mut self, value: &Sql) -> Result<Region> {
        let available = self.ready(value)?;
        let yes = self.coverage.true_rows(value)?;
        self.coverage.and(available, yes)
    }

    fn demand(&mut self, guard: &Arc<Guard>) -> Result<Region> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlReadinessSteps);
        let identity = guard.id;
        if let Some(&region) = self.demands.get(&identity) {
            return Ok(region);
        }
        crate::interrupt::planning_charge(1)?;
        let region = match &guard.kind {
            GuardKind::Test => {
                let ready = self.ready(&guard.sql)?;
                self.coverage.and(ready, guard.region)?
            }
            GuardKind::And(left, right) => {
                let left = self.demand(left)?;
                if left == Region::EMPTY {
                    left
                } else {
                    let right = self.test(right)?;
                    self.coverage.and(left, right)?
                }
            }
            GuardKind::Or(left, right) => {
                let left = self.demand(left)?;
                let right = self.demand(right)?;
                self.coverage.or(left, right)?
            }
        };
        self.demands.insert(identity, region);
        Ok(region)
    }

    /// If a test is unavailable, use only those facts on which both
    /// outcomes would permit the read. This removes dependencies that
    /// cancel across alternatives of a demand.
    fn known(&mut self, region: Region) -> Result<Region> {
        let Some(node) = self.coverage.node(region) else {
            return Ok(region);
        };
        if let Some(&known) = self.proved.get(&region) {
            return Ok(known);
        }
        crate::interrupt::planning_charge(1)?;
        let test = self.coverage.test(node.atom).clone();
        let readiness = self.ready(&test)?;
        let no = self.known(node.no)?;
        let yes = self.known(node.yes)?;
        let known = self.coverage.decision(node.atom, no, yes)?;
        let known = if readiness == Region::ALL {
            known
        } else {
            let when_ready = self.coverage.and(readiness, known)?;
            let either = self.coverage.and(no, yes)?;
            self.coverage.or(when_ready, either)?
        };
        self.proved.insert(region, known);
        Ok(known)
    }

    fn guard(
        &mut self,
        resolve: &mut Resolution<'_>,
        guard: &Arc<Guard>,
        within: Region,
    ) -> Result<Sql> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::SqlReadinessSteps);
        let key = (guard.id, within);
        if let Some(value) = self.rendered.get(&key) {
            return Ok(value.clone());
        }
        let value = self.render_guard(resolve, guard, within)?;
        self.rendered.insert(key, value.clone());
        Ok(value)
    }

    fn render_guard(
        &mut self,
        resolve: &mut Resolution<'_>,
        guard: &Arc<Guard>,
        within: Region,
    ) -> Result<Sql> {
        let available = self.demand(guard)?;
        if self.coverage.and(within, available)? == Region::EMPTY {
            return Ok(Sql::bool(false));
        }
        if self.coverage.except(within, available)? == Region::EMPTY {
            return Ok(Sql::bool(true));
        }
        Ok(match &guard.kind {
            GuardKind::Test => self.guard_test(resolve, &guard.sql, within, available)?,
            GuardKind::And(left, right) => {
                let scope = self.demand(left)?;
                let prefix = self.coverage.and(within, scope)?;
                let left = self.guard(resolve, left, within)?;
                let right_rows = self.test(right)?;
                let right = self.guard_test(resolve, right, prefix, right_rows)?;
                resolve.choose(left, right, Sql::bool(false))
            }
            GuardKind::Or(left, right) => {
                let scope = self.demand(left)?;
                let rest = self.coverage.except(within, scope)?;
                let left = self.guard(resolve, left, within)?;
                let right = self.guard(resolve, right, rest)?;
                resolve.choose(left, Sql::bool(true), right)
            }
        }
        )
    }

    fn guard_test(
        &mut self,
        resolve: &mut Resolution<'_>,
        value: &Sql,
        within: Region,
        yes: Region,
    ) -> Result<Sql> {
        if self.coverage.and(within, yes)? == Region::EMPTY {
            return Ok(Sql::bool(false));
        }
        if self.coverage.except(within, yes)? == Region::EMPTY {
            return Ok(Sql::bool(true));
        }
        let ready = self.ready(value)?;
        let allowed = self.coverage.and(within, ready)?;
        let test = resolve.value(value);
        if allowed == within {
            Ok(test)
        } else {
            let ready = resolve.ready(value)?;
            Ok(resolve.choose(ready, test, Sql::bool(false)))
        }
    }
}

/// Lookups read by this expression after the demand annotations have been
/// erased. The annotation's test is only needed if it survives in a key.
fn dependencies(value: &Sql, visit: &mut impl FnMut(&Arc<Lookup>)) -> Result<()> {
    let mut pending = vec![value];
    let mut seen = HashSet::new();
    while let Some(value) = pending.pop() {
        if !seen.insert(value.1) {
            continue;
        }
        crate::interrupt::planning_charge(1)?;
        match value.0.as_ref() {
            Expression::Found(lookup, _) => visit(lookup),
            Expression::Alias { value, .. }
            | Expression::GroupAggregate(value) => pending.push(value),
            Expression::Value(ValueOp::LookupDemand, parts) => pending.push(&parts[0]),
            Expression::Value(_, parts) | Expression::Native(_, parts) => {
                pending.extend(parts.iter().rev());
            }
            _ => {}
        }
    }
    Ok(())
}

fn append_join(lookup: &Lookup, name: &str, staged: bool, joins: &mut Vec<JoinClause>) {
    let target = From::aliased(lookup.relation.clone(), name);
    joins.push(match &lookup.kind {
        LookupKind::Keys { keys, inner } => JoinClause::Equal {
            target,
            keys: keys.clone(),
            inner: *inner && !staged,
        },
        LookupKind::Single => JoinClause::Cross(target),
        LookupKind::Temporal { probe, next } => JoinClause::Temporal {
            target,
            probe: probe.clone(),
            fallback: if *next {
                crate::formula::AsofFallback::Next
            } else {
                crate::formula::AsofFallback::None
            },
        },
    });
}

fn exclude_previous(previous: Option<&Joined>, active: Sql) -> Sql {
    match previous {
        Some(Joined::Staged { ready, .. }) => {
            Sql::case([(ready.clone(), Sql::bool(false))], active)
        }
        _ => active,
    }
}

/// Each lookup encountered on a fact is first demanded by a test or a key
/// whose own lookups already ran on that fact. Within a cyclic component,
/// advance these per-fact dependencies in order. With k distinct lookups,
/// at most k stages can discover a new lookup on any fact.
fn stage_component<'a>(
    keys: &[Arc<Lookup>],
    demand: &impl Fn(&Arc<Lookup>) -> &'a Demand,
    coverage: &mut Coverage,
    joined: &mut HashMap<Arc<Lookup>, Joined>,
    joins: &mut Vec<JoinClause>,
    alias: &mut dyn FnMut(&str) -> String,
) -> Result<()> {
    loop {
        crate::interrupt::planning_charge(keys.len())?;
        let mut resolve = Resolution::new(joined);
        let mut available = Available::new(coverage, joined);
        let mut pending = Vec::new();
        for lookup in keys {
            let before = joined.get(lookup).map_or(Region::EMPTY, Joined::region);
            let request = demand(lookup);
            if available.coverage.except(request.region(), before)? == Region::EMPTY {
                continue;
            }
            let mut probe_region = Region::ALL;
            for probe in lookup.probes() {
                let ready = available.ready(probe)?;
                probe_region = available.coverage.and(probe_region, ready)?;
            }
            let request_region = request.region();
            let ordered = match request {
                Demand::Always => Region::ALL,
                Demand::When(condition) => available.demand(condition)?,
            };
            // The decision diagram can remove tests and reorder the remainder
            // only if all of them are total. Subtraction can introduce tests
            // from prior stages, so check the final region as well.
            let exact = if available.coverage.is_total(request_region)? {
                let known = available.known(request_region)?;
                let discovered = available.coverage.and(known, probe_region)?;
                let added = available.coverage.except(discovered, before)?;
                (available.coverage.except(ordered, known)? == Region::EMPTY
                    && available.coverage.is_total(added)?)
                    .then_some(added)
            } else {
                None
            };
            let (added, active) = if let Some(added) = exact {
                let condition = available.coverage.render(added)?;
                // The rendered expression is temporary. Its nodes cannot
                // share the identity-keyed memo for live guards and probes.
                (added, Resolution::new(joined).value(&condition))
            } else {
                let within = available.coverage.except(Region::ALL, before)?;
                let eligible = available.coverage.and(ordered, probe_region)?;
                let added = available.coverage.and(eligible, within)?;
                if added == Region::EMPTY {
                    continue;
                }
                let mut active = match request {
                    Demand::Always => Sql::bool(true),
                    Demand::When(condition) => available.guard(&mut resolve, condition, within)?,
                };
                if available.coverage.except(ordered, probe_region)? != Region::EMPTY {
                    for probe in lookup.probes() {
                        active = Sql::permission_and(active, resolve.ready(probe)?);
                    }
                }
                // guard() is simplified under within. Its SQL has no
                // guarantee outside that region, even if the unsimplified
                // demand is disjoint from the previous stage.
                (added, exclude_previous(joined.get(lookup), active))
            };
            if added == Region::EMPTY {
                continue;
            }
            let ready = match joined.get(lookup) {
                Some(Joined::Staged { ready, .. }) => {
                    Sql::permission_or(ready.clone(), active.clone())
                }
                _ => active.clone(),
            };
            let rewritten = lookup.map_probes(&mut |probe| {
                Sql::case([(active.clone(), resolve.value(probe))], Sql::null())
            });
            let complete = available.coverage.or(before, added)?;
            #[cfg(debug_assertions)]
            {
                debug_assert_ne!(complete, before, "lookup stage must extend its coverage");
                debug_assert_ne!(active.constant_bool(), Some(false), "stage has no SQL permission");
            }
            pending.push((lookup.clone(), rewritten, complete, added, active, ready));
        }
        if pending.is_empty() {
            // Requests originate in an acyclic expression. On each row a
            // first unserved read must have an already evaluable path from
            // a root (including its probe). We have tried those paths.
            // Remaining abstract regions assume a read that never occurs.
            break;
        }
        for (lookup, rewritten, complete, added, active, ready) in pending {
            let name = alias(lookup.hint);
            append_join(&rewritten, &name, true, joins);
            let entry = joined.entry(lookup).or_insert_with(|| Joined::Staged {
                columns: Vec::new(),
                ready: Sql::bool(false),
                region: Region::EMPTY,
            });
            let Joined::Staged {
                columns,
                ready: permission,
                region,
            } = entry
            else {
                return Err(crate::CoreError::Internal(
                    "lookup staged after its final join".into(),
                ));
            };
            *permission = ready;
            *region = complete;
            columns.push((added, active, name));
        }
    }
    Ok(())
}

/// Independently follow the root expressions after scheduling. Mark as
/// blocked the rows that can reach an unserved read, visiting only the
/// selected CASE arm or the evaluated prefix of COALESCE. This check uses
/// neither the scheduler's merged demands nor either ready() method.
#[cfg(debug_assertions)]
fn verify_staged_reads(
    roots: &[Sql],
    joined: &HashMap<Arc<Lookup>, Joined>,
    coverage: &mut Coverage,
) -> Result<()> {
    struct Verify<'a> {
        joined: &'a HashMap<Arc<Lookup>, Joined>,
        coverage: &'a mut Coverage,
        blocked: HashMap<SqlId, Region>,
    }

    impl Verify<'_> {
        fn blocked(&mut self, value: &Sql) -> Result<Region> {
            let identity = value.1;
            if let Some(&known) = self.blocked.get(&identity) {
                return Ok(known);
            }
            crate::interrupt::planning_charge(1)?;
            let mut blocked = Region::EMPTY;
            match value.0.as_ref() {
                Expression::Found(lookup, _) => {
                    let served = self.joined.get(lookup).map_or(Region::EMPTY, Joined::region);
                    blocked = self.coverage.except(Region::ALL, served)?;
                    for probe in lookup.probes() {
                        let missing = self.blocked(probe)?;
                        blocked = self.coverage.or(blocked, missing)?;
                    }
                }
                Expression::Alias { value: input, .. }
                | Expression::GroupAggregate(input) => blocked = self.blocked(input)?,
                Expression::Value(ValueOp::LookupDemand, parts) => blocked = self.blocked(&parts[0])?,
                Expression::Value(ValueOp::Case, parts) => {
                    let (fallback, arms) = parts.split_last().expect("CASE has a default");
                    blocked = self.choice(None, arms, Some(fallback))?;
                }
                Expression::Native(NativeOp::Case { simple, fallback }, parts) => {
                    let start = usize::from(*simple);
                    let end = parts.len() - usize::from(*fallback);
                    blocked = self.choice((*simple).then(|| &parts[0]), &parts[start..end], parts.get(end))?;
                }
                Expression::Value(ValueOp::Coalesce, parts) | Expression::Native(NativeOp::Coalesce, parts) => {
                    let mut reaches = Region::ALL;
                    for part in parts {
                        self.check(part, &mut reaches, &mut blocked)?;
                        let missing = self.coverage.null_rows(part)?;
                        reaches = self.coverage.and(reaches, missing)?;
                    }
                }
                Expression::Value(_, parts) | Expression::Native(_, parts) => {
                    for part in parts {
                        let missing = self.blocked(part)?;
                        blocked = self.coverage.or(blocked, missing)?;
                    }
                }
                _ => {}
            }
            self.blocked.insert(identity, blocked);
            Ok(blocked)
        }

        fn check(&mut self, value: &Sql, reaches: &mut Region, blocked: &mut Region) -> Result<()> {
            let missing = self.blocked(value)?;
            let here = self.coverage.and(*reaches, missing)?;
            *blocked = self.coverage.or(*blocked, here)?;
            *reaches = self.coverage.except(*reaches, here)?;
            Ok(())
        }

        fn choice(&mut self, subject: Option<&Sql>, arms: &[Sql], fallback: Option<&Sql>) -> Result<Region> {
            let mut reaches = Region::ALL;
            let mut blocked = Region::EMPTY;
            if let Some(subject) = subject {
                self.check(subject, &mut reaches, &mut blocked)?;
            }
            for arm in arms.chunks_exact(2) {
                self.check(&arm[0], &mut reaches, &mut blocked)?;
                let selects = match subject {
                    None => self.coverage.true_rows(&arm[0])?,
                    Some(subject) => self.coverage.true_rows(&Sql::binary(
                        Operator::Equal, subject.clone(), arm[0].clone(), false,
                    ))?,
                };
                let mut selected = self.coverage.and(reaches, selects)?;
                self.check(&arm[1], &mut selected, &mut blocked)?;
                reaches = self.coverage.except(reaches, selects)?;
            }
            if let Some(fallback) = fallback {
                self.check(fallback, &mut reaches, &mut blocked)?;
            }
            Ok(blocked)
        }
    }

    let mut verify = Verify { joined, coverage, blocked: HashMap::new() };
    for root in roots {
        assert_eq!(verify.blocked(root)?, Region::EMPTY, "reachable unserved staged lookup in {root:?}");
    }
    Ok(())
}

/// A scalar projection or presence test can read the stage covering its
/// entire annotated use. Specialize that leaf once at the annotation;
/// compound expressions retain their shared definitions.
fn lookup_leaf(value: &Sql) -> Option<&Arc<Lookup>> {
    match value.0.as_ref() {
        Expression::Found(lookup, _) => Some(lookup),
        Expression::Alias { value, .. } => lookup_leaf(value),
        Expression::Value(
            ValueOp::Scalar { .. } | ValueOp::Identity(_) | ValueOp::IsNull(_),
            parts,
        )
        | Expression::Native(NativeOp::IsNull { .. }, parts) => lookup_leaf(&parts[0]),
        Expression::Value(ValueOp::Case, parts)
            if parts.len() == 3 && parts[2].is_literal_null() =>
        {
            let when = lookup_leaf(&parts[0])?;
            let then = lookup_leaf(&parts[1])?;
            (when == then).then_some(when)
        }
        _ => None,
    }
}

fn specialize_uses(
    graph: &DemandGraph,
    conditions: &[Demand],
    coverage: &mut Coverage,
    joined: &HashMap<Arc<Lookup>, Joined>,
) -> Result<HashMap<SqlId, Sql>> {
    let mut sites = HashMap::new();
    if !joined
        .values()
        .any(|entry| matches!(entry, Joined::Staged { .. }))
    {
        return Ok(sites);
    }
    for (node, parent) in graph.postorder.iter().zip(conditions) {
        let DemandNode::Branch {
            use_site,
            condition,
            ..
        } = node
        else {
            continue;
        };
        let Expression::Value(ValueOp::LookupDemand, parts) = use_site.0.as_ref() else {
            continue;
        };
        let body = &parts[0];
        let Some(lookup) = lookup_leaf(body) else {
            continue;
        };
        let Some(Joined::Staged { columns, .. }) = joined.get(lookup) else {
            continue;
        };
        let own = coverage.true_rows(condition)?;
        let within = coverage.and(parent.region(), own)?;
        for (region, _, alias) in columns {
            if within != Region::EMPTY && coverage.except(within, *region)? == Region::EMPTY {
                let value = body.rewrite_memo(
                    false,
                    true,
                    &mut |_, rebuilt| match rebuilt.0.as_ref() {
                        Expression::Found(_, column) => Some(column.at(alias, &column.name)),
                        _ => None,
                    },
                    &mut HashMap::new(),
                );
                sites.insert(use_site.1, value);
                break;
            }
        }
    }
    Ok(sites)
}

pub(in crate::sql) fn hoist_lookups(
    mut select: Select,
    alias: &mut dyn FnMut(&str) -> String,
) -> Result<Select> {
    let mut expressions = Vec::new();
    let mut remove_guards = super::presence::without_presence_guards(&LookupRows);
    select.expressions_mut(|value| {
        if value.reads_lookup() {
            remove_guards(value);
            expressions.push(value.clone());
        }
    });
    if expressions.is_empty() {
        return Ok(select);
    }
    let mut graph = DemandGraph::default();
    let roots = expressions
        .iter()
        .map(|value| graph.expression(value))
        .collect::<Result<Vec<_>>>()?;
    let mut coverage = Coverage::default();
    let population = Sql::predicates(
        true,
        true,
        select.clauses.iter().filter_map(|clause| match clause {
            Clause::Where(terms) => Some(terms),
            _ => None,
        }).flatten().cloned(),
    );
    let population = Demand::Always.under(&population, &mut coverage)?;
    let conditions = graph.conditions(roots, &mut coverage, &population)?;
    let demand = |lookup: &Arc<Lookup>| &conditions[graph.lookups[lookup]];
    let mut edges = HashMap::new();
    for lookup in graph.lookups.keys() {
        let mut depends_on = Vec::new();
        let mut seen = HashSet::new();
        let mut record = |other: &Arc<Lookup>| {
            if seen.insert(other.clone()) {
                depends_on.push(other.clone());
            }
        };
        for probe in lookup.probes() {
            dependencies(probe, &mut record)?;
        }
        if lookup.probes().into_iter().any(Sql::local_failure) {
            if let Some(guard) = demand(lookup).sql() {
                dependencies(guard, &mut record)?;
            }
        }
        edges.insert(lookup.clone(), depends_on);
    }
    let mut roots = Vec::new();
    for value in &expressions {
        dependencies(value, &mut |lookup| roots.push(lookup.clone()))?;
    }
    let mut joined = HashMap::new();
    #[cfg(debug_assertions)]
    let mut staged = false;
    for component in dependency_components(roots, &edges)? {
        let lookup = &component[0];
        if component.len() > 1 || edges[lookup].contains(lookup) {
            #[cfg(debug_assertions)]
            {
                staged = true;
            }
            stage_component(
                &component,
                &demand,
                &mut coverage,
                &mut joined,
                &mut select.joins,
                alias,
            )?;
        } else {
            let mut resolve = Resolution::new(&joined);
            let guard = if lookup.probes().into_iter().any(Sql::local_failure) {
                demand(lookup).sql().map(|value| resolve.value(value))
            } else {
                None
            };
            let rewritten = lookup.map_probes(&mut |probe| {
                let value = resolve.value(probe);
                match &guard {
                    Some(guard)
                        if value.local_failure() =>
                    {
                        Sql::case([(guard.clone(), value)], Sql::null())
                    }
                    _ => value,
                }
            });
            let name = alias(lookup.hint);
            append_join(&rewritten, &name, false, &mut select.joins);
            joined.insert(lookup.clone(), Joined::Direct(name));
        }
    }
    let mut resolve = Resolution::new(&joined);
    resolve.use_sites = specialize_uses(&graph, &conditions, &mut coverage, &joined)?;
    #[cfg(debug_assertions)]
    if staged {
        crate::interrupt::with_planning_work(|| verify_staged_reads(&expressions, &joined, &mut coverage))?;
    }
    select.expressions_mut(|value| {
        if graph.expressions.contains_key(&value.1) {
            *value = resolve.value(value);
        }
    });
    Ok(select)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(debug_assertions)]
    fn a_stalled_stage_is_valid_only_if_its_remaining_reads_are_unreachable() {
        let lookup = Lookup::equal(RelationRef::Cte("target".into()), Sql::int(1), "id", false, "q");
        let value = Sql::found(&lookup, "value", PhysicalType::Text);
        let joined = HashMap::new();
        let mut coverage = Coverage::default();
        verify_staged_reads(
            &[Sql::case([(Sql::bool(false), value.clone())], Sql::null())],
            &joined,
            &mut coverage,
        ).unwrap();
        assert!(std::panic::catch_unwind(|| {
            verify_staged_reads(&[value], &joined, &mut Coverage::default()).unwrap();
        }).is_err());
    }

    #[test]
    fn only_a_guard_covering_every_hit_can_reuse_a_group() -> Result<()> {
        let target = RelationRef::Cte("groups".into());
        let probe = Sql::column("s", "key", PhysicalType::Text, true);
        let other = Sql::column("s", "other", PhysicalType::Text, true);
        let lookup = Lookup::group(target.clone(), probe.clone(), "member_")?;
        let hit = Sql::found(&lookup, "value", PhysicalType::Text).is_null(true);
        let guarded = |when: Sql, key: &Sql, fallback: Sql| {
            Sql::case([(when, key.clone())], fallback)
        };
        let checked = guarded(hit.clone(), &probe, Sql::null());
        assert_eq!(Lookup::group(target.clone(), checked.clone(), "metric_")?, lookup);

        let enabled = Sql::column("s", "enabled", PhysicalType::Bool, true);
        let narrower = Sql::predicates(true, true, [hit.clone(), enabled]);
        for (relation, key) in [
            (RelationRef::Cte("others".into()), checked),
            (target.clone(), guarded(narrower, &probe, Sql::null())),
            (target.clone(), guarded(hit.clone(), &other, Sql::null())),
            (target, guarded(hit, &probe, other)),
        ] {
            let ordinary = Lookup::equal(relation.clone(), key.clone(), "value", false, "metric_");
            assert_eq!(Lookup::group(relation, key, "metric_")?, ordinary);
        }
        Ok(())
    }

    #[test]
    fn equal_lookups_with_different_hints_share_one_join() {
        let relation = RelationRef::Cte("target".into());
        let first = Lookup::equal(relation.clone(), Sql::int(1), "id", false, "left_");
        let second = Lookup::equal(relation, Sql::int(1), "id", false, "right_");
        let mut select = Select::new(vec![
            Sql::found(&first, "a", PhysicalType::Text),
            Sql::found(&second, "b", PhysicalType::Text),
        ]);
        select.from = Some(From::aliased(RelationRef::Cte("input".into()), "i"));
        let mut count = 0;
        let joined = hoist_lookups(select, &mut |_| {
            count += 1;
            format!("q{count}")
        })
        .unwrap();
        assert_eq!(joined.joins.len(), 1);
    }
}
