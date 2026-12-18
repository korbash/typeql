//! Upper bounds on logical facts, for one planning pass only. Keys are the
//! canonical populations used by data tests. Physical counts seed inequalities,
//! never identities or premises of the semantic engine.
use super::ObservationKey;
use crate::{
    semantic_plan::{
        domains::Domain,
        identity::{BaseIdentity, BuiltinKind, NominalDeclKey},
        source::ResolvedSource,
        Type,
    },
    sets::Node,
    storage::{
        bindings::{Contract, Storage, TableStorage},
        cell_operation::Operation,
        CellId, CellInput, CellNameKey, ProjectName, Store,
    },
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone, Debug)]
pub(crate) struct Estimate {
    pub(crate) population: String,
    pub(crate) upper: Option<u64>,
    pub(crate) measured: bool,
    pub(crate) estimated: bool,
    pub(crate) overflow: bool,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
struct Limit {
    upper: Option<u64>,
    estimated: bool,
    overflow: bool,
}

impl Limit {
    fn observed(value: Option<&super::Observation>) -> Self {
        Self {
            upper: value.map(|v| v.value),
            estimated: value.is_some_and(|v| v.estimated),
            overflow: false,
        }
    }

    fn known(value: u64) -> Self {
        Self {
            upper: Some(value),
            ..Self::default()
        }
    }

    fn tighten(&mut self, other: Self) -> bool {
        let before = *self;
        self.overflow |= other.overflow;
        if let Some(value) = other.upper {
            // A forecast from another slice cannot tighten a current bound.
            if self
                .upper
                .is_none_or(|old| (other.estimated, value) < (self.estimated, old))
            {
                self.upper = Some(value);
                self.estimated = other.estimated;
            }
        }
        *self != before
    }

    fn combine(self, other: Self, product: bool) -> Self {
        let mut overflow = self.overflow || other.overflow;
        let mut estimated = self.estimated || other.estimated;
        let upper = match (self.upper, other.upper) {
            (Some(0), _) | (_, Some(0)) if product => {
                estimated = ![self, other]
                    .iter()
                    .any(|v| v.upper == Some(0) && !v.estimated);
                Some(0)
            }
            (Some(a), Some(b)) => {
                let value = if product {
                    a.checked_mul(b)
                } else {
                    a.checked_add(b)
                };
                overflow |= value.is_none();
                value
            }
            _ => None,
        };
        Self {
            upper,
            overflow,
            estimated,
        }
    }

    fn excluding(mut self, count: u64) -> Self {
        if !self.estimated {
            if let Some(remainder) = self.upper.and_then(|n| n.checked_sub(count)) {
                self.upper = Some(remainder);
            }
        }
        self
    }
}

enum Rule {
    Subset(CellId),
    Excluding(CellId, u64),
    Sum(Vec<CellId>),
    Product(Vec<CellId>),
}

impl Rule {
    fn inputs(&self) -> &[CellId] {
        match self {
            Self::Subset(id) | Self::Excluding(id, _) => std::slice::from_ref(id),
            Self::Sum(ids) | Self::Product(ids) => ids,
        }
    }

    fn evaluate(&self, limits: &BTreeMap<CellId, Limit>) -> Limit {
        let get = |id: &CellId| limits.get(id).copied().unwrap_or_default();
        match self {
            Self::Subset(id) => get(id),
            Self::Excluding(id, n) => get(id).excluding(*n),
            Self::Sum(ids) => ids
                .iter()
                .map(get)
                .fold(Limit::known(0), |a, b| a.combine(b, false)),
            Self::Product(ids) => ids
                .iter()
                .map(get)
                .fold(Limit::known(1), |a, b| a.combine(b, true)),
        }
    }
}

/// Equal population addresses share one variable. Only improvements wake
/// consumers, including the back edges of partitions and injective images.
#[derive(Default)]
struct Constraints {
    limits: BTreeMap<CellId, Limit>,
    rules: Vec<(CellId, Rule)>,
    users: BTreeMap<CellId, Vec<usize>>,
    pending: BTreeSet<usize>,
}

impl Constraints {
    fn tighten(&mut self, id: CellId, limit: Limit) {
        if self.limits.entry(id).or_default().tighten(limit) {
            if let Some(users) = self.users.get(&id) {
                self.pending.extend(users);
            }
        }
    }

    fn add(&mut self, target: CellId, rule: Rule) {
        let index = self.rules.len();
        for input in rule.inputs() {
            self.users.entry(*input).or_default().push(index);
        }
        self.rules.push((target, rule));
        self.pending.insert(index);
    }

    fn solve(&mut self) -> Result<()> {
        // Limit propagation even on cyclic inequalities. An unfinished
        // relaxation can only miss an improvement.
        let mut budget = 65_536usize;
        while let Some(index) = self.pending.pop_first() {
            crate::interrupt::check()?;
            let (target, rule) = &self.rules[index];
            let Some(left) = budget.checked_sub(1 + rule.inputs().len()) else {
                self.pending.insert(index);
                break;
            };
            budget = left;
            self.tighten(*target, rule.evaluate(&self.limits));
        }
        Ok(())
    }
}

#[derive(Default)]
struct Catalog {
    domains: BTreeMap<CellId, Domain>,
    tables: BTreeMap<String, CellId>,
}

pub(crate) struct Bounds<'a> {
    store: &'a Store,
    statistics: Option<&'a super::QueryStatistics<'a>>,
    facts: Constraints,
    measured: BTreeMap<CellId, Limit>,
    sources: BTreeSet<CellId>,
    queue: VecDeque<ResolvedSource>,
    catalogs: BTreeMap<Vec<NominalDeclKey>, Catalog>,
    requested: BTreeSet<CellId>,
}

impl<'a> Bounds<'a> {
    pub(crate) fn new(
        store: &'a Store,
        statistics: Option<&'a super::QueryStatistics<'a>>,
    ) -> Self {
        Self {
            store,
            statistics,
            facts: Constraints::default(),
            measured: BTreeMap::new(),
            sources: BTreeSet::new(),
            queue: VecDeque::new(),
            catalogs: BTreeMap::new(),
            requested: BTreeSet::new(),
        }
    }

    pub(crate) fn observation(&self, key: &ObservationKey) -> Option<&super::Observation> {
        self.statistics?.read(key)
    }

    fn logical(&self, population: &str) -> Limit {
        Limit::observed(self.observation(&ObservationKey::Logical {
            population: population.to_owned(),
        }))
    }

    fn physical(&self, key: &ObservationKey, population: CellId) -> Limit {
        let rows = self.observation(key);
        Limit::observed(rows.filter(|r| r.bounds(population)))
    }

    fn estimate_key(&self, population: &str) -> Estimate {
        let id = population.parse::<CellId>().ok();
        let direct = id
            .and_then(|id| self.measured.get(&id).copied())
            .unwrap_or_else(|| self.logical(population));
        let mut limit = direct;
        if let Some(inferred) = id.and_then(|id| self.facts.limits.get(&id)) {
            limit.tighten(*inferred);
        }
        Estimate {
            population: population.to_owned(),
            upper: limit.upper,
            measured: direct.upper.is_some()
                && direct.upper == limit.upper
                && direct.estimated == limit.estimated,
            estimated: limit.estimated && limit.upper.is_some(),
            overflow: limit.overflow,
        }
    }

    pub(crate) fn estimate(&mut self, cell: &CellId, key: &CellId) -> Result<Estimate> {
        // A request-local dimension may already have left its overlay.
        if self.store.cell(cell).is_none() {
            return Ok(self.estimate_key(&key.to_string()));
        }
        let domain = match self.store.cell_dimension_domain(cell)? {
            Some(domain) => domain,
            None => Domain::metric_cell(cell, &mut self.store.fetch())?
                .ok_or("expected a population for row estimation")?,
        };
        let row = self.store.require_cell(cell)?;
        if let (Operation::Image, Some(CellInput::Cell(key))) =
            (&row.formula.operation, row.formula.inputs.first())
        {
            if !self.requested.contains(&domain.key()?) && self.store.invertibility(key)?.is_some()
            {
                if let Some((input, _)) = domain.population().observed_key() {
                    self.facts.add(input.id(), Rule::Subset(domain.key()?));
                }
            }
        }
        self.estimate_domain(&domain)
    }

    pub(crate) fn estimate_domain(&mut self, domain: &Domain) -> Result<Estimate> {
        self.request(domain)?;
        while let Some(source) = self.queue.pop_front() {
            crate::interrupt::check()?;
            self.expand(&source)?;
        }
        self.facts.solve()?;
        Ok(self.estimate_key(&domain.key()?.to_string()))
    }

    fn seed(&mut self, id: CellId) {
        if !self.measured.contains_key(&id) {
            let direct = self.logical(&id.to_string());
            self.measured.insert(id, direct);
            self.facts.tighten(id, direct);
        }
    }

    fn visit(&mut self, source: &ResolvedSource) -> CellId {
        let id = source.id();
        if self.sources.insert(id) {
            self.seed(id);
            self.queue.push_back(source.clone());
        }
        id
    }

    fn typed(&mut self, dtype: &Type) -> CellId {
        self.visit(Domain::typed(dtype.clone()).population())
    }

    fn request(&mut self, domain: &Domain) -> Result<()> {
        let id = self.visit(domain.population());
        if self.requested.insert(id) {
            if domain.is_empty()? {
                self.facts.tighten(id, Limit::known(0));
            }
            let upper = self.typed(domain.upper());
            if id != upper {
                self.facts.add(id, Rule::Subset(upper));
            }
            self.catalog(domain)?;
        }
        Ok(())
    }

    fn expand(&mut self, source: &ResolvedSource) -> Result<()> {
        let id = source.id();
        if let Some(dtype) = source.nominal_domain() {
            self.expand_type(id, dtype)?;
        } else if let Some((input, _)) = source.filter().or_else(|| source.observed_key()) {
            // Images and keyed groups have at most one result per input
            // fact. A nullable key carries its own non-null input filter.
            let parent = self.visit(input);
            self.facts.add(id, Rule::Subset(parent));
        } else if let Some(parts) = source.union_members() {
            let mut ids = Vec::new();
            let mut common = None;
            let mut same_input = true;
            for part in parts {
                ids.push(self.visit(part));
                let mut root = part;
                while let Some((input, _)) = root.filter() {
                    root = input;
                }
                let parent = self.visit(root);
                same_input &= *common.get_or_insert(parent) == parent;
            }
            if let Some(parent) = common.filter(|_| same_input) {
                self.facts.add(id, Rule::Subset(parent));
            }
            self.facts.add(id, Rule::Sum(ids));
        } else if let Some(parts) = source.product_parts() {
            // The second component is tuple width, not multiplicity.
            let ids = parts.iter().map(|(part, _)| self.visit(part)).collect();
            self.facts.add(id, Rule::Product(ids));
        } else if source.is_group() || source.is_unit() {
            // All keyed groups passed through observed_key above.
            self.facts.tighten(id, Limit::known(1));
        }
        Ok(())
    }

    fn expand_type(&mut self, id: CellId, dtype: &Type) -> Result<()> {
        if let Some(parent) = dtype.refinement_parent() {
            let parent = self.typed(parent);
            self.facts.add(id, Rule::Subset(parent));
        }
        match dtype.logical_node() {
            Some(Node::Empty) => self.facts.tighten(id, Limit::known(0)),
            Some(Node::Literal { .. }) => self.facts.tighten(id, Limit::known(1)),
            Some(Node::Union { parts }) => {
                if let Some(first) = parts.first() {
                    let common = first.carrier();
                    if parts.iter().all(|part| part.carrier() == common) && dtype != common {
                        let parent = self.typed(common);
                        self.facts.add(id, Rule::Subset(parent));
                    }
                }
                let ids = parts.iter().map(|part| self.typed(part)).collect();
                self.facts.add(id, Rule::Sum(ids));
            }
            Some(Node::Product { fields }) => {
                let ids = fields
                    .iter()
                    .map(|field| self.typed(&field.dtype))
                    .collect();
                self.facts.add(id, Rule::Product(ids));
            }
            Some(Node::Intersection { parts }) => {
                for part in parts {
                    let bound = self.typed(part);
                    self.facts.add(id, Rule::Subset(bound));
                }
                // A ∩ !B. A count of rows in a table for B cannot stand
                // in for the number of facts actually removed from A.
                if let [left, right] = parts.as_slice() {
                    for (base, excluded) in [(left, right), (right, left)] {
                        if let Some(Node::Negate { parent }) = excluded.logical_node() {
                            let child = self.typed(parent);
                            if let Some(count) = self.exact(child) {
                                if parent.subtype(base)? {
                                    let base = self.typed(base);
                                    self.facts.add(id, Rule::Excluding(base, count));
                                }
                            }
                        }
                    }
                }
            }
            _ => match dtype {
                Type::Base(BaseIdentity::Builtin(BuiltinKind::Bool)) => {
                    self.facts.tighten(id, Limit::known(2))
                }
                Type::Base(BaseIdentity::Builtin(BuiltinKind::Unit | BuiltinKind::Null)) => {
                    self.facts.tighten(id, Limit::known(1))
                }
                _ => {}
            },
        }
        // Static domains also serve as input populations and as value
        // ranges (for example the User in Deal.buyer:image()).
        if dtype.nominal_root().is_some() && !self.requested.contains(&id) {
            self.catalog(&Domain::typed(dtype.clone()))?;
        }
        Ok(())
    }

    fn exact(&self, id: CellId) -> Option<u64> {
        self.measured.get(&id).filter(|m| !m.estimated)?.upper
    }

    fn catalog(&mut self, domain: &Domain) -> Result<()> {
        let roots = domain.nominal_roots().unwrap_or_default();
        if !self.catalogs.contains_key(&roots) {
            let catalog = self.load(&roots)?;
            self.catalogs.insert(roots.clone(), catalog);
        }
        let id = domain.key()?;
        // Direct tables and partitions have already seeded their own
        // variables. Only test the requested population against candidates
        // in its root range, never the cartesian product of the catalogue.
        if !self.requested.contains(&id) {
            return Ok(());
        }
        let parent = domain.population().filter().map(|(input, _)| input.id());
        let upper = Domain::typed(domain.upper().clone());
        for (&candidate, other) in &self.catalogs[&roots].domains {
            if id == candidate {
                continue;
            }
            crate::interrupt::check()?;
            if other.covers(domain)? {
                self.facts.add(id, Rule::Subset(candidate));
            } else if let Some(count) = self.exact(candidate) {
                if domain.disjoint(other)? {
                    if let Some(input) = parent {
                        if other
                            .population()
                            .filter()
                            .is_some_and(|(source, _)| source.id() == input)
                        {
                            self.facts.add(id, Rule::Excluding(input, count));
                        }
                    }
                    if upper.key()? != id && upper.covers(other)? {
                        self.facts.add(id, Rule::Excluding(upper.key()?, count));
                    }
                }
            }
        }
        Ok(())
    }

    fn load(&mut self, roots: &[NominalDeclKey]) -> Result<Catalog> {
        let mut catalog = Catalog::default();
        for (name, _) in self.store.catalog_bindings(roots) {
            crate::interrupt::check()?;
            let CellNameKey::Project(ProjectName::Binding(binding)) = name else {
                continue;
            };
            if !self.store.physical_is_published(&binding)? {
                continue;
            }
            let Some(Contract::Representation(table)) =
                self.store.physical_binding(&binding)?.map(|b| b.contract)
            else {
                continue;
            };
            let Some(domain) = self
                .store
                .cell_dimension_domain(&table.domain.cell(self.store)?)?
            else {
                continue;
            };
            let id = domain.key()?;
            self.seed(id);
            catalog.domains.insert(id, domain);
            if table.optional {
                continue;
            }
            let rows = match table.storage {
                Storage::Finite { rows } => Limit::known(rows.len() as u64),
                Storage::Table(TableStorage {
                    database, table, ..
                }) => self.physical(&ObservationKey::Physical { database, table }, id),
            };
            self.facts.tighten(id, rows);
            catalog.tables.insert(binding, id);
        }
        for (name, _) in self.store.catalog_requests(roots) {
            crate::interrupt::check()?;
            let CellNameKey::Project(ProjectName::Recovery { binding, .. }) = name else {
                continue;
            };
            if !self.store.physical_is_published(&binding)? {
                continue;
            }
            let Some(Contract::Recovery(recovery)) =
                self.store.physical_binding(&binding)?.map(|b| b.contract)
            else {
                continue;
            };
            if !recovery.is_automatic() || recovery.parts.is_empty() {
                continue;
            }
            let Some(parts) = recovery
                .parts
                .iter()
                .map(|part| catalog.tables.get(&part.binding).copied())
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let Some(domain) = self
                .store
                .cell_dimension_domain(&recovery.target.cell(self.store)?)?
            else {
                continue;
            };
            let id = domain.key()?;
            self.seed(id);
            catalog.domains.insert(id, domain);
            self.facts.add(id, Rule::Sum(parts));
        }
        Ok(catalog)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_upper_bound_and_reuse_depend_on_coverage() -> Result<()> {
        use crate::statistics::QueryStatistics;
        use crate::statistics::{PlanningOptions, StatisticsSnapshot};
        use std::sync::Arc;

        let store = Store::memory()?;
        let paid = CellId::fixture("paid");
        let key = ObservationKey::Physical {
            database: "db".into(),
            table: "paid".into(),
        };
        let reader = |covered: bool| {
            let mut snapshot = StatisticsSnapshot::fixture([(key.clone(), 1)]);
            if !covered {
                Arc::make_mut(&mut snapshot.0)
                    .get_mut(&key)
                    .unwrap()
                    .uncovered
                    .insert(paid.to_string());
            }
            PlanningOptions {
                snapshot,
                budget_ms: 100,
            }
        };
        let gap = reader(false);
        let complete = reader(true);
        let partial = QueryStatistics::new(&gap);
        let whole = QueryStatistics::new(&complete);
        assert_eq!(
            Bounds::new(&store, Some(&partial))
                .physical(&key, paid)
                .upper,
            None
        );
        assert_eq!(gap.get(&key), Some(1));
        assert_eq!(
            Bounds::new(&store, Some(&whole)).physical(&key, paid).upper,
            Some(1)
        );
        let inputs = partial.take_inputs();
        assert!(!inputs.valid(Some(&complete))?);
        assert!(inputs.valid(Some(&gap))?);
        Ok(())
    }

    #[test]
    fn small_sets_and_overlapping_parts() -> Result<()> {
        let [a, b, union, intersection, difference, product] =
            ["A", "B", "A|B", "A&B", "A-B", "A*B"].map(CellId::fixture);
        // All pairs of subsets of four facts, including empty, equal and
        // overlapping sets. Give the first table a possible unrelated row.
        for left in 0u32..16 {
            for right in 0u32..16 {
                let count = |bits: u32| u64::from(bits.count_ones());
                for extra in 0..=1 {
                    let mut graph = Constraints::default();
                    graph.tighten(a, Limit::known(count(left) + extra));
                    graph.tighten(b, Limit::known(count(right)));
                    graph.tighten(union, Limit::known(4));
                    graph.add(union, Rule::Sum(vec![a, b]));
                    graph.add(intersection, Rule::Subset(a));
                    graph.add(intersection, Rule::Subset(b));
                    graph.add(difference, Rule::Subset(a));
                    if right & !left == 0 {
                        graph.add(difference, Rule::Excluding(a, count(right)));
                    }
                    graph.add(product, Rule::Product(vec![a, b]));
                    graph.solve()?;
                    for (id, actual) in [
                        (union, count(left | right)),
                        (intersection, count(left & right)),
                        (difference, count(left & !right)),
                        (product, count(left) * count(right)),
                    ] {
                        assert!(graph.limits[&id].upper.unwrap() >= actual);
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn unknown_cycles_improve_only_with_evidence() -> Result<()> {
        let [a, b, c] = ["a", "b", "c"].map(CellId::fixture);
        let mut graph = Constraints::default();
        graph.add(a, Rule::Subset(b));
        graph.add(b, Rule::Subset(a));
        graph.add(c, Rule::Sum(vec![a, b]));
        graph.solve()?;
        assert_eq!(graph.limits[&c].upper, None);
        graph.tighten(b, Limit::known(8));
        graph.solve()?;
        assert_eq!(graph.limits[&c].upper, Some(16));
        graph.tighten(a, Limit::known(0));
        graph.solve()?;
        assert_eq!(graph.limits[&c].upper, Some(0));
        Ok(())
    }

    #[test]
    fn finite_ranges_include_null_components_and_grand_total() -> Result<()> {
        let store = Store::memory()?;
        let mut bounds = Bounds::new(&store, None);
        let boolean = Type::builtin(BuiltinKind::Bool);
        let nullable = boolean.union(&Type::builtin(BuiltinKind::Null))?;
        let tuple = Type::named_product(&[("a".into(), nullable), ("b".into(), boolean)])?;
        for (dtype, expected) in [
            (tuple, Some(6)),
            (Type::builtin(BuiltinKind::Unit), Some(1)),
            (Type::empty(), Some(0)),
            (Type::builtin(BuiltinKind::String), None),
        ] {
            let domain = Domain::typed(dtype);
            let estimate = bounds.estimate_domain(&domain)?;
            assert_eq!(estimate.upper, expected);
            assert!(!estimate.measured && !estimate.estimated && !estimate.overflow);
            assert_eq!(bounds.estimate_key(&estimate.population).upper, expected);
        }
        Ok(())
    }

    #[test]
    fn checked_arithmetic_and_slice_compatibility() {
        let largest = Limit::known(u64::MAX);
        for product in [false, true] {
            let mut size = largest.combine(Limit::known(2), product);
            assert!(size.overflow && size.upper.is_none());
            size.tighten(Limit::known(5));
            assert!(size.overflow && size.upper == Some(5));
        }
        assert_eq!(
            Limit::default().combine(Limit::known(0), true),
            Limit::known(0)
        );
        let stale = Limit {
            estimated: true,
            ..Limit::known(4)
        };
        assert_eq!(stale.excluding(3), stale);
        assert_eq!(Limit::known(4).excluding(3).upper, Some(1));
        assert_eq!(Limit::known(4).excluding(5).upper, Some(4));
    }
}
