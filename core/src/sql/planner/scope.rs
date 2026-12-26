//! The rows facts are read from, and the select a population becomes.
//!
//! Rows are interned: a value translated on rows depends only on the cell
//! and the rows (their relation, bindings, part and stage), never on the
//! select being built. Binding another population to rows is a new record.
use super::super::relation::{JoinClause, Lookup, RelationRef};
use super::super::scalar::PhysicalType;
use super::super::Sql;
use crate::storage::CellId;
use crate::semantic_plan::source::Partition;
use std::sync::Arc;

/// The index of interned rows (`Planner::rows`).
pub(super) type RowsId = usize;

/// One operation is both the interning key and the complete row update.
/// The parent RowsId supplies every field which the operation leaves alone.
#[derive(PartialEq)]
pub(super) enum RowChange {
    Bind(String, Binding),
    UnionParents(Partition, usize, Binding),
    Whole(Option<String>),
    Part(Option<Arc<Part>>),
    Stage(usize),
    BeforeWindow,
    PendingGuard,
    ClearSubject,
    Domain(Option<crate::semantic_plan::identity::BaseIdentity>),
    Symbolic(String),
    /// The same row read for a fact found from it, not for its own fact.
    Reach(Option<crate::semantic_plan::identity::BaseIdentity>),
    RestrictedLookup,
    Scan(RelationRef),
    Assume { predicate: CellId, accepted: bool, premises: Premises },
}

impl RowChange {
    pub fn apply(&self, rows: &mut Rows) {
        match self {
            Self::Bind(key, binding) => rows.bindings.push((key.clone(), binding.clone())),
            Self::UnionParents(partition, index, binding) => {
                rows.bindings.parents.push_back((partition.clone(), *index, binding.clone()));
            }
            Self::Whole(key) => rows.whole = key.clone(),
            Self::Part(part) => rows.part = part.clone(),
            Self::Stage(stage) => rows.stage = Some(*stage),
            Self::BeforeWindow => rows.before_window = true,
            Self::PendingGuard => rows.pending_population_guard = true,
            Self::ClearSubject => {
                rows.premises.clear();
                rows.clear_branch();
            }
            Self::Domain(domain) => rows.domain = domain.clone(),
            Self::Symbolic(key) => rows.symbolic_population = Some(key.clone()),
            Self::Reach(domain) => {
                *rows = Rows {
                    origin: rows.origin,
                    optional: rows.optional,
                    before_window: rows.before_window,
                    access: rows.access.clone(),
                    domain: domain.clone(),
                    ..Rows::new(rows.relation.clone(), "", Vec::new())
                };
            }
            Self::RestrictedLookup => rows.lookup_filter = true,
            Self::Scan(relation) => rows.relation = relation.clone(),
            Self::Assume { premises, .. } => rows.premises = premises.clone(),
        }
    }
}

impl Eq for RowChange {}

/// Avoid traversing saved recipes and shared term DAGs for a hash. Collisions
/// are checked against the full binding, premises and terms by PartialEq.
impl std::hash::Hash for RowChange {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        use std::hash::Hash;
        std::mem::discriminant(self).hash(state);
        match self {
            Self::Bind(key, binding) => {
                key.hash(state);
                std::mem::discriminant(binding).hash(state);
                match binding {
                    Binding::Read { binding } => binding.hash(state),
                    Binding::Recovered(bound) => (&bound.record.binding, bound.read).hash(state),
                    Binding::Value { physical, group } => (physical, group).hash(state),
                    Binding::Product { fact } => fact.hash(state),
                    Binding::Projection(projection) => projection.fact.hash(state),
                }
            }
            Self::UnionParents(partition, index, _) => (partition, index).hash(state),
            Self::Whole(key) => key.hash(state),
            Self::Part(Some(part)) => {
                part.population.hash(state);
                for (term, dtype) in &part.facts {
                    term.bucket().hash(state);
                    Hash::hash(dtype, state);
                }
            }
            Self::Stage(stage) => stage.hash(state),
            Self::Domain(domain) | Self::Reach(domain) => domain.hash(state),
            Self::Symbolic(key) => key.hash(state),
            Self::Scan(relation) => relation.hash(state),
            Self::Assume { predicate, accepted, .. } => (predicate, accepted).hash(state),
            Self::Part(None) | Self::BeforeWindow | Self::PendingGuard
            | Self::ClearSubject | Self::RestrictedLookup => {}
        }
    }
}

/// A use of a population in the relational plan. The population key includes
/// its filters and grouping keys. The access path distinguishes the two
/// current facts even when a product uses the same population on both sides.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct PopulationRows {
    pub population: String,
    pub parts_selected_by: Vec<CellId>,
    pub path: Vec<ProductRole>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct ProductRole {
    pub product: String,
    pub position: usize,
}

/// The physical input of row operators, before their local filters. Binding
/// another name or proving facts about a part does not change this input.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct RowInput {
    pub origin: RowsId,
    pub relation: RelationRef,
}

/// A new grain of rows obtained from a population. The dependency level
/// separates stages that consume the result of earlier row operations.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct StageKey {
    pub input: StageInput,
    pub level: usize,
}

/// What a stage is computed over: the groups of a population by a key (an
/// aggregate, an image) or all facts of a population (a window). Stages of
/// every level over one input read the same input rows; the readers'
/// restriction of a stage input (`conditions`) is keyed by this.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(in crate::sql) enum StageInput {
    Group(String),
    Window(String),
}

impl StageInput {
    /// An unchanged grouped source has its address on the owning cell.
    pub fn grouped_cell(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> std::result::Result<Self, crate::CoreError> {
        let source = crate::semantic_plan::source::for_cell(id, fetch)?;
        debug_assert!(source.is_group());
        Ok(Self::Group(source.address().to_owned()))
    }

    /// A synthetic grouping (e.g. the groups corresponding to an image).
    pub fn group(
        input: &crate::semantic_plan::values::Source,
        key: Option<&crate::semantic_plan::Expr>,
        formula: &crate::storage::CellFormula,
        fetch: impl crate::storage::ReadCells,
    ) -> std::result::Result<Self, crate::CoreError> {
        let input = crate::semantic_plan::source::resolve(input, formula, fetch)?;
        Self::group_recipe(&input, key)
    }

    pub fn group_recipe(
        input: &crate::semantic_plan::source::ResolvedSource,
        key: Option<&crate::semantic_plan::Expr>,
    ) -> std::result::Result<Self, crate::CoreError> {
        use crate::semantic_plan::source::{Kind, ResolvedSource};
        let group = ResolvedSource::new(Kind::Group { input: input.clone(), key: key.cloned(), values: None })?;
        Ok(Self::Group(group.address().to_owned()))
    }

    /// All facts of `population` read in the context of `formula`.
    pub fn window(
        population: &crate::semantic_plan::values::Source,
        formula: &crate::storage::CellFormula,
        fetch: impl crate::storage::ReadCells,
    ) -> std::result::Result<Self, crate::CoreError> {
        Ok(Self::Window(crate::semantic_plan::values::population_key(population, formula, fetch)?))
    }

    pub fn population(&self) -> &str {
        match self {
            Self::Group(population) | Self::Window(population) => population,
        }
    }
}

/// Rows prepared as a lookup target. Keys refer to the unlowered population
/// and the operation on it; aliases of generated joins are immaterial.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum LookupTarget {
    Filtered {
        rows: RowsId,
        conditions: Vec<Sql>,
        scan_conditions: Vec<Sql>,
    },
    ComputedKey { rows: RowsId, value: Sql },
    Present(RowsId),
    Joined { binding: String, target: CellId },
}

/// Identities of row relations built directly by a consumer. The expressions
/// in a key are access operands on already identified rows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum CteRows {
    Unit,
    Observation { stage: usize, column: usize },
    SetParameter { name: String, carrier: PhysicalType },
    Members { population: String, rows: RowsId, key: Sql },
    NullWitness { population: String, rows: RowsId, test: Sql },
    TopInput { population: String, values: Vec<(RowsId, Sql, Sql)> },
    Top { input: Box<Self>, limit: u64 },
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct TranslationKey {
    pub cell: CellId,
    pub context: TranslationRows,
    pub inputs: Arc<[(CellId, NarrowedRead)]>,
}

#[derive(Clone, PartialEq, Eq, Hash)]
pub(super) struct NarrowedRead {
    pub value: Option<crate::semantic_plan::Type>,
    /// A recovered reference's identity has its own typed representation.
    pub identity: Option<crate::semantic_plan::Type>,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum TranslationRows {
    Constant,
    /// An alias of the read itself, with no reads of part or stage facts.
    Input(RowsId),
    /// Bindings, part and stage can all affect this translation.
    Bound(RowsId),
}

/// The rows of one population: how a column of them is read, and how a
/// field of each population bound to them is read.
#[derive(Clone, PartialEq)]
pub(super) struct Rows {
    pub origin: Option<RowsId>,
    pub relation: RelationRef,
    pub access: Access,
    /// Population keys whose facts are these rows.
    pub bindings: Bindings,
    /// Found by a lookup: a fact may be missing, so every column is nullable.
    pub optional: bool,
    /// A target narrowed by a population filter. The probe alone does not
    /// establish that the lookup finds a fact of that population.
    pub lookup_filter: bool,
    /// These rows still need the membership guard of the population a
    /// metric declares itself on. A type proved on that population cannot
    /// establish unconditional totality before the guard.
    pub pending_population_guard: bool,
    /// The property that identifies a fact of the rows.
    pub identity: Option<String>,
    /// The base of the facts of the rows.
    pub domain: Option<crate::semantic_plan::identity::BaseIdentity>,
    /// A fact that is the value of its key (a stored image): the recovered
    /// fields at their paths in the key's tuple, in place of `identity`.
    pub fact_value: Vec<(Vec<String>, String)>,
    pub recovered_type: Option<crate::semantic_plan::Type>,
    /// The population whose every fact is a row here (a window over it is
    /// computed on these rows).
    pub whole: Option<String>,
    /// This expression is consumed before SQL's window phase (WHERE,
    /// GROUP BY, aggregate operand, or a preceding window's operand).
    pub before_window: bool,
    /// The part of a recovered union the facts belong to.
    pub part: Option<Arc<Part>>,
    /// Filters in force at this reading position, in evaluation order.
    pub premises: Premises,
    /// The same bound rows before the current chain of CASE decisions.
    pub branch_start: Option<RowsId>,
    pub branch_types: Arc<crate::semantic_plan::evaluation::FilterAssumptions>,
    pub impossible: bool,
    /// The groups whose aggregates are computed on these rows (a stage).
    pub stage: Option<usize>,
    /// Grouping that enumerates these rows, when the rows are an image.
    pub image_stage: Option<usize>,
    /// Population of the explicit symbolic fact being evaluated here. This
    /// is distinct from `whole`: a reference does not enumerate its population.
    pub symbolic_population: Option<String>,
}

/// How a column of the rows is read: a column of the relation under its
/// alias in the select, or a column of the row a lookup finds.
#[derive(Clone, PartialEq)]
pub(super) enum Access {
    Alias(String),
    Found(Arc<Lookup>),
}

/// Only enumerating rows may reach another supplier by identity.
/// Joined rows must decode every field on the read already joined.
#[derive(Clone, Copy, PartialEq, Hash)]
pub(super) enum HeldRead {
    Enumerating(usize),
    Joined(usize),
}

impl HeldRead {
    pub fn index(self) -> usize {
        match self {
            Self::Enumerating(index) | Self::Joined(index) => index,
        }
    }

    pub fn enumerator(self) -> Option<usize> {
        match self {
            Self::Enumerating(index) => Some(index),
            Self::Joined(_) => None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub(super) struct RecoveredBinding {
    pub record: Arc<super::materializations::Record>,
    pub read: HeldRead,
}

/// How a field of a population bound to the rows is read.
#[derive(Clone, PartialEq)]
pub(super) enum Binding {
    /// A physical read: a field is a stored column.
    Read { binding: String },
    Recovered(RecoveredBinding),
    /// A population whose fact is the value of a column (an image): its
    /// physical type and the value of the key it was grouped by, whose shape
    /// (components, bases) the fact read back keeps.
    Value {
        physical: PhysicalType,
        group: Option<Arc<super::layout::Value>>,
    },
    /// A symbolic fact bound to its population: a tuple for a product, or
    /// a fact passed to a pointwise formula of a derived population.
    Product { fact: super::layout::Value },
    /// States on a declared branch or a current fact on its last live state.
    Projection(Arc<super::history::Projection>),
}

/// The select a population becomes: its rows, the joins that produce them
/// (a product) and the conditions on them.
#[derive(Clone)]
pub(super) struct Scope {
    pub rows: RowsId,
    pub joins: Vec<JoinClause>,
    pub conditions: Vec<Sql>,
    /// Conditions on stored columns of the read, evaluated in the table scan.
    pub read_conditions: Vec<Sql>,
    /// Total local population filters, distinct from a recovered part selector.
    pub local_read_conditions: Vec<Sql>,
    pub guarded_read_conditions: (usize, usize),
    pub first_fallible_filter: Option<Sql>,
}

/// The rows of a stage whose input has several parts: the union of a select
/// of each part. A value aggregated on the union is a column of it, computed
/// in each part (with that part's assumption).
pub(super) struct Union {
    pub name: String,
    pub rows: RowsId,
    pub parts: Vec<Scope>,
    /// The group key of the stage in each part (none without a key).
    pub groups: Vec<super::layout::Value>,
    /// The values of each column, one per part.
    pub columns: Vec<Vec<Sql>>,
    pub column_positions: std::collections::HashMap<Vec<Sql>, usize>,
}

/// Persistent filter assumptions carried by a row context.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Premises {
    facts: Arc<crate::semantic_plan::evaluation::FilterAssumptions>,
    decisions: im::HashSet<(CellId, bool)>,
}

impl Premises {
    pub fn is_empty(&self) -> bool { self.decisions.is_empty() }

    pub fn contains(&self, predicate: CellId, accepted: bool) -> bool {
        self.decisions.contains(&(predicate, accepted))
    }

    pub fn record(&mut self, predicate: CellId, accepted: bool) {
        self.decisions.insert((predicate, accepted));
    }

    pub fn facts_mut(&mut self) -> &mut crate::semantic_plan::evaluation::FilterAssumptions {
        Arc::make_mut(&mut self.facts)
    }

    pub fn facts(&self) -> &crate::semantic_plan::evaluation::FilterAssumptions { &self.facts }

    pub fn clear(&mut self) { *self = Self::default(); }
}

/// What is known about the facts of rows read from parts: the values of
/// terms on them and, for the facts of one population, the part it is in.
/// The pairs of a product carry the facts of the parts of all their roles.
#[derive(Clone, PartialEq)]
pub(super) struct Part {
    pub facts: Vec<(crate::semantic_plan::subject::Term, crate::semantic_plan::Type)>,
    pub population: Option<crate::semantic_plan::evaluation::PartPopulation>,
}

impl Union {
    /// The column of the union (read on its `rows`) whose value in each part
    /// is `values`.
    pub fn column(&mut self, rows: &Rows, values: Vec<Sql>) -> super::Result<Sql> {
        // A value that reads no row is the same in every part.
        if values.iter().all(|value| *value == values[0]) && super::layout::constant(&values[0]) {
            return Ok(values[0].clone());
        }
        let physical = values.iter()
            .filter(|value| !super::layout::always_null(value))
            .map(Sql::physical)
            .reduce(PhysicalType::common)
            .unwrap_or(PhysicalType::Text);
        let nullable = values.iter().any(Sql::nullable);
        let position = *self.column_positions.entry(values.clone()).or_insert_with(|| {
            let position = self.columns.len();
            self.columns.push(values);
            position
        });
        let name = format!("__input_{}", position + 1);
        Ok(match physical {
            PhysicalType::Variant => rows.logical(&name),
            physical => rows.at(&name, physical, nullable),
        })
    }
}

impl Part {
    pub fn assumption(&self) -> crate::semantic_plan::evaluation::Assumption {
        crate::semantic_plan::evaluation::Assumption {
            facts: self.facts.clone(),
            part: self.population.clone(),
        }
    }
}

impl Rows {
    /// A clone of a branch's inherited premises identifies the same chain.
    pub fn same_premises(&self, other: &Self) -> bool {
        (self.premises.is_empty() && other.premises.is_empty())
            || Arc::ptr_eq(&self.premises.facts, &other.premises.facts)
    }

    pub fn clear_branch(&mut self) {
        self.branch_start = None;
        self.branch_types = Arc::default();
        self.impossible = false;
    }

    pub fn new(relation: RelationRef, alias: &str, bindings: Vec<(String, Binding)>) -> Self {
        Self {
            origin: None,
            relation,
            access: Access::Alias(alias.to_owned()),
            bindings: bindings.into_iter().collect(),
            optional: false,
            lookup_filter: false,
            pending_population_guard: false,
            identity: None,
            domain: None,
            fact_value: Vec::new(),
            recovered_type: None,
            whole: None,
            before_window: false,
            part: None,
            premises: Premises::default(),
            branch_start: None,
            branch_types: Arc::default(),
            impossible: false,
            stage: None,
            image_stage: None,
            symbolic_population: None,
        }
    }

    pub fn binding(&self, key: &str) -> Option<&Binding> {
        self.bindings.by_name.get(key).or_else(|| {
            self.bindings.parents.iter().rev().find_map(|(partition, index, binding)| {
                partition.included_parent(*index, key).then_some(binding)
            })
        })
    }

    /// The alias of rows of the select itself (not found by a lookup).
    pub fn alias(&self) -> Option<&str> {
        match &self.access {
            Access::Alias(alias) => Some(alias),
            Access::Found(_) => None,
        }
    }

    /// The column `name` of the rows.
    pub fn at(&self, name: &str, physical: PhysicalType, nullable: bool) -> Sql {
        let nullable = nullable || self.optional;
        match &self.access {
            Access::Alias(alias) => Sql::column(alias, name, physical, nullable),
            Access::Found(lookup) => Sql::found(lookup, name, physical),
        }
        .typed_nullable(physical, nullable)
    }

    /// A column of the rows that carries a composite value (laid out in
    /// typed columns by the relational lowering).
    pub fn logical(&self, name: &str) -> Sql {
        match &self.access {
            Access::Alias(alias) => Sql::logical_column(alias, name),
            Access::Found(lookup) => Sql::found(lookup, name, PhysicalType::Variant),
        }
    }

    /// The population key of the recovered facts of the rows, if any.
    pub fn recovered_key(&self) -> Option<String> {
        if let Some(key) = &self.whole {
            if matches!(self.binding(key), Some(Binding::Projection(_))) {
                return Some(key.clone());
            }
        }
        self.bindings
            .iter()
            .find(|(_, binding)| matches!(binding, Binding::Recovered(_)))
            .map(|(key, _)| key.clone())
    }

    /// A grouped scalar value cannot be confused with a nominal fact
    /// that uses the same SQL carrier for its key.
    pub fn scalar_image(&self, carrier: PhysicalType) -> bool {
        self.image_stage.is_some()
            && self.domain.is_none()
            && carrier != PhysicalType::Variant
            && self.value_binding() == Some((carrier, false))
    }

    /// The fact value of rows whose facts are values (an image).
    pub fn value_binding(&self) -> Option<(PhysicalType, bool)> {
        self.bindings.iter().find_map(|(_, binding)| match binding {
            Binding::Value { physical, group } => Some((
                *physical,
                group.as_ref().is_some_and(|group| group.tagged()),
            )),
            _ => None,
        })
    }
}

impl Scope {
    pub fn has_read_conditions(&self) -> bool {
        !self.read_conditions.is_empty() || !self.local_read_conditions.is_empty()
    }

    pub fn new(rows: RowsId) -> Self {
        Self {
            rows,
            joins: Vec::new(),
            conditions: Vec::new(),
            read_conditions: Vec::new(),
            local_read_conditions: Vec::new(),
            guarded_read_conditions: (0, 0),
            first_fallible_filter: None,
        }
    }
}

/// Physical reads are independent of how many logical aliases name
/// them. Keep first-occurrence order for distinct records and reads.
#[derive(Clone, Default, PartialEq)]
struct PhysicalBindings {
    raw: bool,
    recovered: Arc<Vec<RecoveredBinding>>,
}

impl PhysicalBindings {
    fn include(&mut self, binding: &Binding) {
        match binding {
            Binding::Read { .. } => self.raw = true,
            Binding::Recovered(read) if !self.recovered.iter().any(|known| {
                known.read == read.read && (Arc::ptr_eq(&known.record, &read.record) || known.record == read.record)
            }) => {
                Arc::make_mut(&mut self.recovered).push(read.clone());
            }
            _ => {}
        }
    }
}

/// Ordered bindings of derived rows share their unchanged prefixes. A filter
/// adds one population; cloning the whole Vec at every derived Rows made a
/// chain quadratic even when no SQL expression was duplicated.
#[derive(Clone, Default, PartialEq)]
pub(super) struct Bindings {
    by_name: im::OrdMap<String, Binding>,
    physical: PhysicalBindings,
    order: im::Vector<String>,
    // Parent aliases are bindings, even after branch assumptions are cleared.
    parents: im::Vector<(Partition, usize, Binding)>,
}
impl Bindings {
    pub fn push(&mut self, (key, value): (String, Binding)) {
        if self.by_name.contains_key(&key) {
            if let Some(position) = self.order.iter().position(|name| name == &key) {
                self.order.remove(position);
            }
            // Replacing a key also moves its read after the other keys.
            let mut retained = PhysicalBindings::default();
            for (_, binding) in self.iter() {
                retained.include(binding);
            }
            self.physical = retained;
        }
        self.physical.include(&value);
        self.order.push_back(key.clone());
        self.by_name.insert(key, value);
    }
    pub fn has_raw_read(&self) -> bool {
        self.physical.raw
    }
    pub fn recovered(&self) -> Arc<Vec<RecoveredBinding>> {
        self.physical.recovered.clone()
    }
    pub fn iter(&self) -> impl Iterator<Item = (&String, &Binding)> {
        self.order
            .iter()
            .map(|key| (key, self.by_name.get(key).expect("ordered row binding")))
    }
}
impl FromIterator<(String, Binding)> for Bindings {
    fn from_iter<I: IntoIterator<Item = (String, Binding)>>(values: I) -> Self {
        let mut result = Self::default();
        for value in values {
            result.push(value);
        }
        result
    }
}

#[cfg(test)]
mod binding_tests {
    use super::*;

    #[test]
    fn stored_union_leaf_binds_every_enclosing_unstored_union() -> Result<(), crate::CoreError> {
        use crate::semantic_plan::source::{Kind, ResolvedSource};
        let [a, b, c, d] = ["a","b","c","d"].map(|name| ResolvedSource::new(Kind::Read(name.into())).unwrap());
        let ab = ResolvedSource::union_of([&a, &b].into_iter())?;
        let abc = ResolvedSource::union_of([&ab, &c].into_iter())?;
        let parts = Partition::with_parents(
            [&ab, &c, &d].into_iter(), true,
            vec![(abc.address().to_owned(), 0..2)],
        )?;
        let stored = Binding::Recovered(RecoveredBinding {
            record: super::super::materializations::Record::fixture(),
            read: HeldRead::Enumerating(0),
        });
        let mut rows = Rows::new(RelationRef::Cte("ab".into()), "q", vec![(ab.address().to_owned(), stored.clone())]);
        RowChange::UnionParents(parts.clone(), 0, stored.clone()).apply(&mut rows);
        RowChange::Part(None).apply(&mut rows);
        assert!(rows.binding(abc.address()) == Some(&stored));
        assert!(rows.binding(a.address()).is_none());
        assert!(!parts.excludes(1, abc.address()));
        assert!(parts.excludes(2, abc.address()));
        Ok(())
    }

    #[test]
    fn joined_bindings_keep_the_physical_read_even_when_fields_match() {
        let record = super::super::materializations::Record::fixture();
        let bind = |read| RowChange::Bind("facts".into(), Binding::Recovered(RecoveredBinding {
            record: record.clone(), read,
        }));
        assert!(bind(HeldRead::Joined(0)) == bind(HeldRead::Joined(0)));
        assert!(bind(HeldRead::Joined(0)) != bind(HeldRead::Joined(1)));
        assert!(bind(HeldRead::Joined(0)) != bind(HeldRead::Enumerating(0)));

        let mut other = super::super::materializations::Record::fixture();
        let same_read = |record| RowChange::Bind("facts".into(), Binding::Recovered(RecoveredBinding {
            record, read: HeldRead::Joined(0),
        }));
        assert!(bind(HeldRead::Joined(0)) == same_read(other.clone()));
        Arc::get_mut(&mut other).unwrap().decision.enumerator = 1;
        assert!(bind(HeldRead::Joined(0)) != same_read(other));
    }

    #[test]
    fn derived_bindings_share_values_and_preserve_order_and_replacement() {
        let record = super::super::materializations::Record::fixture();
        let binding = Binding::Recovered(RecoveredBinding {
            record: record.clone(), read: HeldRead::Joined(0),
        });
        let original: Bindings = (0..500)
            .map(|i| (format!("p{i}"), binding.clone()))
            .collect();
        let count = Arc::strong_count(&record);
        let mut derived = original.clone();
        assert_eq!(
            Arc::strong_count(&record),
            count,
            "cloning rows must not clone every binding"
        );
        assert!(original.order.ptr_eq(&derived.order));
        assert_eq!(original.recovered().len(), 1);
        assert!(Arc::ptr_eq(&original.recovered(), &derived.recovered()));
        derived.push((
            "p0".into(),
            Binding::Read {
                binding: "replacement".into(),
            },
        ));
        assert!(matches!(
            original.by_name.get("p0"),
            Some(Binding::Recovered(_))
        ));
        assert!(matches!(
            derived.by_name.get("p0"),
            Some(Binding::Read { .. })
        ));
        assert_eq!(derived.iter().count(), 500);
        assert_eq!(derived.iter().last().unwrap().0, "p0");
        assert_eq!(original.iter().next().unwrap().0, "p0");
        assert!(derived.has_raw_read());
        assert!(!original.has_raw_read());
        let enumerator = Binding::Recovered(RecoveredBinding {
            record: record.clone(), read: HeldRead::Enumerating(0),
        });
        derived.push(("p0".into(), enumerator));
        assert!(!derived.has_raw_read());
        assert_eq!(derived.recovered().len(), 2);
        assert!(derived.recovered()[0].read == HeldRead::Joined(0));
        assert!(derived.recovered()[1].read == HeldRead::Enumerating(0));
    }
}
