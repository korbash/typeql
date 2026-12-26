//! The pass that finds the restriction of every stage before the SQL plan
//! (docs/sql-generation.md §7 p. 0). It walks the formulas of the query
//! result and the root population, carrying the
//! premises of the rows a formula is read on; where a formula reads a stage
//! (aggregate, image, window) by a key, the transfer rule of the parent
//! module gives the reader's restriction. Inside a stage the walk continues
//! with the premises of its restricted input, so chains of stages get their
//! restrictions recursively. It builds no rows, layouts or SQL.
//!
//! A position the walk does not recognise reads the stage whole. A read the
//! walk does not see at all is caught by the planner's check (`covers`).
//!
//! The same walk collects the demand on each recovery record (§7 p. 0): the
//! properties read on the facts of its set, wherever they are read (own
//! rows, facts found by a reference or an inverse lookup, stage inputs,
//! filter predicates, product roles). The record of a read
//! is the one the planner finds: the record of the field's population, or,
//! on rows of a stored subset, the record of those rows. A read the walk
//! cannot attribute is not demanded; the planner serves it and counts it.
use crate::sql::planner::materializations::{Demand, FormulaPath, Want};
use crate::sql::planner::Attempt;
use super::{Conjunction, Result};
use crate::semantic_plan::evaluation::{Evaluator, FilterAssumptions};
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::planner::scope::StageInput;
use crate::storage::{CellFormula, CellId, CellOverlay, GraphCell, ReadCells, Store};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// The cells of the walk as one reader.
macro_rules! fetch {
    ($walk:expr) => {
        &mut CellOverlay { store: $walk.store, local: &*$walk.cells }
    };
}

/// More disjuncts than this leave the stage whole.
const MOST_DISJUNCTS: usize = 16;

/// The rows a stage input must keep: all, or the facts satisfying one of
/// the conjunctions.
#[derive(Clone, PartialEq)]
enum Restriction {
    Whole,
    Some(Vec<Conjunction>),
}

impl Restriction {
    /// Adds a reader (`None`: it needs every row); whether this changed.
    fn add(&mut self, reader: Option<Conjunction>) -> bool {
        match (&mut *self, reader) {
            (Self::Whole, _) => false,
            (_, None) => {
                *self = Self::Whole;
                true
            }
            (Self::Some(conjunctions), Some(conjunction)) => {
                if conjunctions.contains(&conjunction) {
                    return false;
                }
                if conjunctions.len() == MOST_DISJUNCTS {
                    *self = Self::Whole;
                } else {
                    conjunctions.push(conjunction);
                }
                true
            }
        }
    }
}

/// A stage the planner will build: its input, key components, readers and
/// the expressions it computes on its input rows.
struct Stage {
    formula: CellFormula,
    input: Source,
    components: Vec<(String, CellId)>,
    /// The readers' restriction, absent before the first reader.
    restriction: Option<Restriction>,
    /// Whether the input was walked with the current restriction.
    walked: bool,
    operands: Vec<(CellFormula, Expr)>,
    operand_keys: HashSet<(CellId, Operand)>,
    context: Option<usize>,
    /// The record of the stage's image whose tables store every measure
    /// read so far (semantics §5.4.2, item 4): its input is not walked.
    /// A measure it does not store withdraws it for good: the stage is
    /// built from its input and walked (all or nothing per stage).
    serving: Option<Serving>,
}

/// A stage served by the record of its image: the record and its measures
/// of this stage, and those the query reads.
struct Serving {
    server: Arc<Server>,
    read: BTreeMap<CellId, Want>,
}

/// The record of an image (or of `Unit`) as a server of the stage of its
/// key: its binding, the population key of the image, and the measures its
/// tables store (`materializations::stage_measures`).
struct Server {
    binding: String,
    image: String,
    measures: BTreeMap<CellId, Want>,
}

/// Which expression of a formula a stage computes on its input rows.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Operand {
    Key,
    Measure,
    /// An operand of a window node, by the node's partition, order and
    /// operand cells and its position among them.
    Window(Vec<Option<CellId>>, usize),
}

/// The rows of a reading position: a population (by key), or the input of
/// a stage as last walked.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Rows {
    Population(String),
    KnownFact(String),
    /// The rows of a context under the filters of a chain.
    Under(usize, usize),
}

/// The facts the rows of a reading position hold: the populations bound to
/// them, the image (stage and population) whose groups they are, and their
/// premises.
struct Context {
    keys: im::HashSet<String>,
    image: Option<(StageInput, String)>,
    /// The population whose premises the rows hold, and the chain of the
    /// filters over them whose premises the rows' readers may assume; the
    /// premises are computed when a reader asks.
    source: Option<Source>,
    chain: usize,
    facts: Option<Arc<FilterAssumptions>>,
}

/// What the readers of some rows know of the rows they need: the filter
/// predicates applied over the rows (an interned chain).
#[derive(Clone, Default)]
struct Above {
    chain: usize,
}

/// A recovery record as the walk attributes demand to it.
struct WalkRecord {
    binding: String,
    index: super::super::materializations::FieldIndex,
    /// The set the record recovers.
    target: Option<crate::semantic_plan::Type>,
    /// The record: its stored formulas.
    recovery: Arc<crate::storage::bindings::Recovery>,
}

struct Walk<'a> {
    whole: &'a HashSet<StageInput>,
    attempt: &'a Attempt<'a>,
    store: &'a Store,
    /// Cells of the query, extended by the identity roles of reference keys.
    cells: &'a mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &'a mut Evaluator,
    contexts: Vec<Context>,
    context_ids: HashMap<Rows, usize>,
    /// Whether this expression read any outer premises in its context.
    visited: HashMap<(CellId, Option<usize>), bool>,
    /// None denotes a walk which never consulted the filters above it.
    /// A context-sensitive walk is cached only under its exact chain.
    populations: HashMap<(String, Option<usize>), usize>,
    /// An enclosing walk may only be shared if no nested reader requested
    /// premises. Memo hits for context-sensitive work propagate that demand.
    reader_checks: usize,
    /// Interned chains of filter predicates: chain `n > 0` is
    /// `chains[n - 1]` = (parent chain, predicate); the chain 0 is empty.
    chains: Vec<(usize, CellId)>,
    chain_ids: HashMap<(usize, CellId), usize>,
    /// The premises of each chain, computed once from its parent's.
    chain_premises: HashMap<usize, Arc<FilterAssumptions>>,
    stages: HashMap<StageInput, Stage>,
    pending: Vec<StageInput>,
    /// The properties read on the facts of each recovery record, by the
    /// record's binding key.
    demand: BTreeMap<String, Demand>,
    /// The recovery record of each population key, once per key, and the
    /// records of the populations each context holds.
    records: HashMap<String, Option<Arc<WalkRecord>>>,
    held: HashMap<usize, Arc<[Arc<WalkRecord>]>>,
    /// Whether a record (by binding) stores a key, once per pair.
    stores: HashMap<(String, CellId), bool>,
    /// The stored formulas of each record already classified.
    classified: HashSet<(String, CellId)>,
    /// The binding of the record selected for each population key.
    owners: HashMap<String, Option<String>>,
    /// Whether a context holds facts of a receiver set as a stored subset.
    subsets: HashMap<(CellId, usize), bool>,
    /// The reference formulas whose promised subset was walked.
    promised: HashSet<CellId>,
    /// The server of the stage of each group population, once per stage.
    servers: HashMap<String, Option<Arc<Server>>>,
}

/// The restriction of each stage whose readers all know their key, and the
/// demand on each recovery record.
pub(in crate::sql::planner) fn collect(
    attempt: &Attempt<'_>,
    cells: &mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &mut Evaluator,
    root: &CellId,
    columns: &[(String, Option<CellId>)],
    whole: &HashSet<StageInput>,
    late: &std::collections::BTreeSet<CellId>,
) -> super::Result<(HashMap<StageInput, super::Restricted>, BTreeMap<String, Demand>)> {
    crate::interrupt::planning_charge(1)?;
    let store = attempt.store();
    let (restrictions, demand) = {
        let mut walk = Walk {
            attempt,
            whole,
            store,
            cells: &mut *cells,
            evaluator: &mut *evaluator,
            contexts: Vec::new(),
            context_ids: HashMap::new(),
            visited: HashMap::new(),
            populations: HashMap::new(),
            reader_checks: 0,
            chains: Vec::new(),
            chain_ids: HashMap::new(),
            chain_premises: HashMap::new(),
            stages: HashMap::new(),
            pending: Vec::new(),
            demand: BTreeMap::new(),
            records: HashMap::new(),
            held: HashMap::new(),
            stores: HashMap::new(),
            classified: HashSet::new(),
            owners: HashMap::new(),
            subsets: HashMap::new(),
            promised: HashSet::new(),
            servers: HashMap::new(),
        };
        walk.result(root, columns)?;
        for cell in late {
            walk.late_measure(cell)?;
        }
        while let Some(stage) = walk.pending.pop() {
            walk.walk_stage(&stage)?;
        }
        // A stage served by a record demands its measures of the record and
        // is no stage input: its readers find its rows by the key.
        let mut demand = walk.demand;
        let mut restrictions = Vec::new();
        for (stage, entry) in walk.stages {
            if let Some(Serving { server, read }) = entry.serving.filter(|serving| !serving.read.is_empty()) {
                let wanted = demand.entry(server.binding.clone()).or_default();
                demand_measures(wanted, &read);
                wanted.stages.insert(
                    stage.population().to_owned(),
                    super::super::materializations::StageDemand { image: server.image.clone(), measures: read },
                );
                continue;
            }
            if let Some(Restriction::Some(conjunctions)) = entry.restriction {
                restrictions.push((stage, conjunctions));
            }
        }
        (restrictions, demand)
    };
    Ok((super::synthesize(store, cells, evaluator, restrictions)?, demand))
}

/// A measure reached through an image's stored formula was expanded to
/// collect all readers. Only a stage that survived every reader takes
/// those measures from the record, overriding the provisional expansion.
fn demand_measures(demand: &mut Demand, read: &BTreeMap<CellId, Want>) {
    for want in read.values() {
        if let Want::Cell(key) = want {
            demand.computed.remove(key);
        }
        demand.wants.insert(want.clone());
    }
}

impl super::super::recoveries::PathRecords for Walk<'_> {
    type Error = crate::CoreError;

    fn overlay(&self) -> CellOverlay<'_> {
        CellOverlay { store: self.store, local: &*self.cells }
    }

    fn stored_path(&mut self, population: &str, path: &[CellId]) -> Result<Option<(String, CellId)>> {
        let Some(record) = self.record(population)? else { return Ok(None) };
        let found = record.index.stored_path(path, self.store, self.cells, self.evaluator)?;
        Ok(found.map(|key| (record.binding.clone(), key)))
    }
}

impl Walk<'_> {
    /// The root rows and the requested output expressions.
    fn result(
        &mut self,
        root: &CellId,
        columns: &[(String, Option<CellId>)],
    ) -> Result<()> {
        let (formula, value) = fetch!(self).read(root)?;
        let Some(source) = crate::semantic_plan::values::population_of(value.value) else {
            return Ok(());
        };
        let context = self.population(&formula, &source, &Above::default())?;
        for id in columns.iter().filter_map(|(_, column)| column.as_ref()) {
            let cell = fetch!(self).cell(id)?;
            let formula = &cell.formula;
            match &cell.result.value {
                Plan::Metric(plan) => self.expression(formula, &plan.expression, Some(context))?,
                Plan::Literal { expression } => self.expression(formula, expression, Some(context))?,
                _ => {}
            }
        }
        Ok(())
    }

    fn key(&mut self, source: &Source, formula: &CellFormula) -> super::Result<String> {
        crate::semantic_plan::values::population_key(source, formula, fetch!(self) as &mut dyn ReadCells)
    }

    fn context(&mut self, rows: Rows, context: Context) -> usize {
        if let Some(&known) = self.context_ids.get(&rows) {
            return known;
        }
        self.contexts.push(context);
        self.context_ids.insert(rows, self.contexts.len() - 1);
        self.contexts.len() - 1
    }

    fn chain(&mut self, parent: usize, predicate: CellId) -> usize {
        if let Some(&known) = self.chain_ids.get(&(parent, predicate)) {
            return known;
        }
        self.chains.push((parent, predicate));
        self.chain_ids.insert((parent, predicate), self.chains.len());
        self.chains.len()
    }

    /// The premises of the rows of a context, computed once when a reader
    /// asks: those of its population (`Evaluator::source_premises`, the
    /// planner's owner too) and of a stage restriction.
    fn facts(&mut self, context: usize) -> Result<Arc<FilterAssumptions>> {
        self.reader_checks += 1;
        if let Some(known) = &self.contexts[context].facts {
            return Ok(known.clone());
        }
        let mut facts = match self.contexts[context].source.clone() {
            Some(source) => self.evaluator.source_premises(&source, fetch!(self))?,
            None => Arc::default(),
        };
        let chain = self.contexts[context].chain;
        if chain != 0 {
            let mut extended = (*facts).clone();
            extended.extend(&*self.chain_facts(chain)?)?;
            facts = Arc::new(extended);
        }
        self.contexts[context].facts = Some(facts.clone());
        Ok(facts)
    }

    /// The premises of the filters of a chain, each computed once from its
    /// parent's (a chain of `n` filters costs `n` premises, not `n²`).
    fn chain_facts(&mut self, chain: usize) -> Result<Arc<FilterAssumptions>> {
        self.reader_checks += 1;
        let mut pending = Vec::new();
        let mut current = chain;
        let mut facts = loop {
            if current == 0 {
                break Arc::<FilterAssumptions>::default();
            }
            if let Some(known) = self.chain_premises.get(&current) {
                break known.clone();
            }
            pending.push(current);
            current = self.chains[current - 1].0;
        };
        while let Some(link) = pending.pop() {
            let predicate = self.chains[link - 1].1;
            let mut extended = (*facts).clone();
            self.evaluator.add_predicate_premises(predicate, &mut extended, fetch!(self))?;
            facts = Arc::new(extended);
            self.chain_premises.insert(link, facts.clone());
        }
        Ok(facts)
    }

    /// The facts of `source` enumerated as rows. `above` are the premises
    /// of the filters applied over these rows by their reader: rows that
    /// fail them are not needed, so an image at the bottom reads only the
    /// groups they admit. The predicate of a filter is read on the rows of
    /// its input. One walk per population and readers above.
    fn population(&mut self, formula: &CellFormula, source: &Source, above: &Above) -> Result<usize> {
        crate::interrupt::planning_charge(1)?;
        let key = self.key(source, formula)?;
        let mut walked = (key.clone(), None);
        if let Some(&known) = self.populations.get(&walked) {
            return Ok(known);
        }
        walked.1 = Some(above.chain);
        if let Some(&known) = self.populations.get(&walked) {
            self.reader_checks += 1;
            return Ok(known);
        }
        let before = self.reader_checks;
        #[cfg(test)]
        crate::interrupt::count_work(crate::interrupt::WorkKind::PopulationDemandWalks);
        let (mut keys, image) = match source {
            // A population with a selected implementation is read from it.
            _ if !matches!(source, Source::Read { .. }) && self.record(&key)?.is_some() => {
                // Enumeration alone (e.g. a fact count) also needs a
                // choice in the row-independence check and cost search.
                if self.attempt.include_enumeration() {
                    if let Some(record) = self.record(&key)? {
                        self.demand.entry(record.binding.clone()).or_default();
                    }
                }
                (im::HashSet::new(), None)
            }
            Source::Input(cell) => {
                let (inner, value) = fetch!(self).read(cell)?;
                let below = match value.value {
                    Plan::Set { source: Some(source), .. } => Some(source),
                    Plan::Metric(plan) => Some(plan.source),
                    _ => None,
                };
                match below {
                    Some(below) => {
                        let id = self.population(&inner, &below, above)?;
                        (self.contexts[id].keys.clone(), self.contexts[id].image.clone())
                    }
                    None => (im::HashSet::new(), None),
                }
            }
            Source::Filter { input, predicate, .. } => {
                let mut narrowed = above.clone();
                if let Expr::Input(cell) = predicate {
                    narrowed.chain = self.chain(above.chain, *cell);
                }
                let id = self.population(formula, input, &narrowed)?;
                let reading = self.under_filters(id, above)?;
                self.expression(formula, predicate, Some(reading))?;
                (self.contexts[id].keys.clone(), self.contexts[id].image.clone())
            }
            Source::Image { input, key: group } | Source::Group { input, group_key: Some(group) } => {
                let stage = match source {
                    Source::Group { .. } => StageInput::Group(key.clone()),
                    _ => StageInput::group(input, Some(group), formula, fetch!(self) as &mut dyn ReadCells)?,
                };
                self.stage(&stage, formula, input, Some(group))?;
                // Groups enumerated as rows are built from the input.
                self.withdraw(&stage);
                let facts = self.chain_facts(above.chain)?;
                let roles = super::image_roles(self.evaluator, fetch!(self), &key, &facts)?;
                let reader = self.conjunction(&stage, roles)?;
                self.read(&stage, reader);
                self.operand(&stage, formula, group, Operand::Key)?;
                (im::HashSet::new(), Some((stage, key.clone())))
            }
            Source::Union(members) => {
                for member in members {
                    self.population(formula, member, above)?;
                }
                (im::HashSet::new(), None)
            }
            Source::Product { parts, .. } => {
                for (part, _) in parts {
                    self.population(formula, part, &Above::default())?;
                }
                (im::HashSet::new(), None)
            }
            Source::Nominal { .. } if super::super::history::derived(formula) => {
                self.history_population(formula)?;
                (im::HashSet::new(), None)
            }
            Source::Read { .. } | Source::Unit | Source::Nominal { .. } | Source::Group { group_key: None, .. } => {
                (im::HashSet::new(), None)
            }
        };
        keys.insert(key.clone());
        let id = self.context(Rows::Population(key), Context { keys, image, source: Some(source.clone()), chain: 0, facts: None });
        if self.reader_checks == before {
            walked.1 = None;
        }
        self.populations.insert(walked, id);
        Ok(id)
    }

    fn history_population(&mut self, formula: &CellFormula) -> Result<()> {
        // A report predicate is evaluated on live keys. Only the
        // history's own filters may restrict the latest revision.
        if let Some(inputs) = super::super::history::evidence(formula, self.store, fetch!(self))? {
            for (history, fields) in inputs {
                let (declaration, value) = fetch!(self).read(&history)?;
                let Plan::Set { source: Some(source), .. } = value.value else {
                    return Err("missing primary history source".into());
                };
                let input = self.population(&declaration, &source, &Above::default())?;
                for field in fields {
                    self.visit(&field, Some(input))?;
                }
            }
        } else if let Some(current) = super::super::history::current(formula) {
            let input =
                self.population(formula, &Source::Input(current.input), &Above::default())?;
            for field in [current.id, current.revision, current.version] {
                self.visit(&field, Some(input))?;
            }
        } else if let Some(domain) = crate::history::domain(formula.id()?, fetch!(self))? {
            // A whole history not selected is read by its declared branches,
            // each as its own population (`Planner::populations`): a branch
            // cell is the unwrapped declaration, which need not be an input
            // of the history formula (a published branch is its name there).
            for branch in domain.variants.into_values() {
                let (declaration, value) = fetch!(self).read(&branch)?;
                let Plan::Set { source: Some(source), .. } = value.value else {
                    return Err(crate::CoreError::Internal("a history branch without its population".into()));
                };
                self.population(&declaration, &source, &Above::default())?;
            }
        }
        Ok(())
    }

    /// The rows of `id` on which a filter predicate is read: its value
    /// matters only on the rows that pass the filters over it (`above`), so
    /// a stage read in it needs only the groups those rows admit; on any
    /// other row it may find none, and the row is dropped anyway. The
    /// planner gives these readers the same premises
    /// (`Planner::reader_facts`).
    fn under_filters(&mut self, id: usize, above: &Above) -> Result<usize> {
        if above.chain == 0 {
            return Ok(id);
        }
        let context = Context {
            keys: self.contexts[id].keys.clone(),
            image: self.contexts[id].image.clone(),
            source: self.contexts[id].source.clone(),
            chain: above.chain,
            facts: None,
        };
        Ok(self.context(Rows::Under(id, above.chain), context))
    }

    /// Registers a stage the planner will build over `input`.
    fn stage(&mut self, stage: &StageInput, formula: &CellFormula, input: &Source, key: Option<&Expr>) -> Result<()> {
        if self.stages.contains_key(stage) {
            return Ok(());
        }
        crate::interrupt::planning_charge(1)?;
        let components = match key {
            Some(key) => {
                super::prepare_identity_roles(self.attempt, self.cells, self.evaluator, key)?;
                super::components(self.attempt, fetch!(self), key)?
            }
            None => Vec::new(),
        };
        let serving = match stage {
            StageInput::Group(population) => self.server(population, formula, input, key)?
                .map(|server| Serving { server, read: BTreeMap::new() }),
            StageInput::Window(_) => None,
        };
        self.stages.insert(stage.clone(), Stage {
            formula: formula.clone(),
            input: input.clone(),
            components,
            restriction: None,
            walked: false,
            operands: Vec::new(),
            operand_keys: HashSet::new(),
            context: None,
            serving,
        });
        Ok(())
    }

    /// The record of the image of a stage of groups (of `Unit` without a
    /// key) that stores some of its measures, once per stage
    /// (`materializations::stage_images`, `stage_measures`).
    fn server(&mut self, group: &str, formula: &CellFormula, input: &Source, key: Option<&Expr>) -> Result<Option<Arc<Server>>> {
        if let Some(known) = self.servers.get(group) {
            return Ok(known.clone());
        }
        let mut server = None;
        for image in super::super::materializations::stage_images(input, key, formula, fetch!(self))? {
            let Some(record) = self.record(&image)? else { continue };
            let measures = super::super::materializations::stage_measures(
                &record.recovery,
                &image,
                group,
                record.target.as_ref(),
                fetch!(self),
            )?;
            if !measures.is_empty() {
                server = Some(Arc::new(Server { binding: record.binding.clone(), image, measures }));
            }
            break;
        }
        self.servers.insert(group.to_owned(), server.clone());
        Ok(server)
    }

    /// A read of the measure `formula` of a stage the record of its image
    /// serves: the record's want joins the stage's demand, and the input is
    /// not walked. A measure the record does not store withdraws the stage:
    /// its input is walked with every reader and operand seen so far.
    fn served(&mut self, stage: &StageInput, formula: &CellFormula) -> Result<()> {
        let Some(entry) = self.stages.get_mut(stage) else { return Ok(()) };
        let Some(serving) = &mut entry.serving else { return Ok(()) };
        let measure = formula.id()?;
        match serving.server.measures.get(&measure) {
            Some(want) => {
                serving.read.insert(measure, want.clone());
            }
            None => self.withdraw(stage),
        }
        Ok(())
    }

    /// Reopen a missed reader without assuming anything about its rows.
    /// The ordinary aggregate path either adds its stored recipe or
    /// withdraws the group and demands all readers' operands together.
    fn late_measure(&mut self, cell: &CellId) -> Result<()> {
        crate::interrupt::planning_charge(1)?;
        let (formula, value) = fetch!(self).read(cell)?;
        if let Plan::Metric(plan) = &value.value {
            if let Source::Group { input, group_key } = &plan.source {
                let stage = StageInput::grouped_cell(cell, fetch!(self))?;
                self.stage(&stage, &formula, input, group_key.as_ref())?;
                return self.aggregate(&stage, &formula, &plan.expression, group_key.as_ref(), None);
            }
        }
        Err(crate::CoreError::Internal("a late measure without its aggregate".into()))
    }

    /// A stage built from its input after all (`served`).
    fn withdraw(&mut self, stage: &StageInput) {
        let Some(entry) = self.stages.get_mut(stage) else { return };
        if entry.serving.take().is_some() && entry.restriction.is_some() {
            entry.walked = false;
            self.pending.push(stage.clone());
        }
    }

    /// The reader's conjunction on the key components of `stage`.
    fn conjunction(&mut self, stage: &StageInput, roles: Vec<(String, super::Known)>) -> super::Result<Option<Conjunction>> {
        let components = self.stages.get(stage).map(|entry| entry.components.clone()).unwrap_or_default();
        super::conjunction(fetch!(self), &components, roles)
    }

    /// An expression the stage computes on its input rows.
    fn operand(&mut self, stage: &StageInput, formula: &CellFormula, expr: &Expr, operand: Operand) -> Result<()> {
        let identity = (formula.id()?, operand);
        let Some(entry) = self.stages.get_mut(stage) else { return Ok(()) };
        if !entry.operand_keys.insert(identity) {
            return Ok(());
        }
        entry.operands.push((formula.clone(), expr.clone()));
        if let Some(context) = entry.context {
            self.expression(formula, expr, Some(context))?;
        }
        Ok(())
    }

    /// Records a reader; a changed restriction walks the input again.
    fn read(&mut self, stage: &StageInput, reader: Option<Conjunction>) {
        let Some(entry) = self.stages.get_mut(stage) else { return };
        let reader = reader.filter(|_| !self.whole.contains(stage));
        let changed = match &mut entry.restriction {
            Some(restriction) => restriction.add(reader),
            None => {
                entry.restriction = Some(match reader {
                    Some(conjunction) => Restriction::Some(vec![conjunction]),
                    None => Restriction::Whole,
                });
                true
            }
        };
        if changed {
            entry.walked = false;
            self.pending.push(stage.clone());
        }
    }

    /// Walks the restricted input of a stage (`super::restricted_source`,
    /// the source the planner builds) and every operand on its rows.
    fn walk_stage(&mut self, stage: &StageInput) -> Result<()> {
        let Some(entry) = self.stages.get_mut(stage) else { return Ok(()) };
        let Some(restriction) = entry.restriction.clone() else { return Ok(()) };
        // A served stage reads no input (until withdrawn).
        if entry.walked {
            return Ok(());
        }
        if let Some(Serving { server, .. }) = &entry.serving {
            // A single choice for the whole population and key. A later
            // reader with a missing measure still withdraws the server and
            // reopens every operand through the ordinary pending queue.
            if self.attempt.stage_stored(stage.population(), &server.binding, &server.image)? {
                return Ok(());
            }
            entry.serving = None;
        }
        entry.walked = true;
        let (formula, input) = (entry.formula.clone(), entry.input.clone());
        let source = match &restriction {
            Restriction::Some(conjunctions) => {
                let predicate = super::Synthesis { store: self.store, cells: &mut *self.cells, evaluator: &mut *self.evaluator }
                    .predicate(conjunctions)?;
                match predicate {
                    Some(predicate) => super::restricted_source(&input, predicate),
                    None => input,
                }
            }
            Restriction::Whole => input,
        };
        let context = self.population(&formula, &source, &Above::default())?;
        let entry = self.stages.get_mut(stage).expect("registered stage");
        entry.context = Some(context);
        let operands = entry.operands.clone();
        for (formula, expr) in operands {
            self.expression(&formula, &expr, Some(context))?;
        }
        Ok(())
    }

    /// A cell read on the current fact of `context` (`None`: on facts the
    /// walk does not know).
    fn visit(&mut self, cell: &CellId, context: Option<usize>) -> Result<()> {
        crate::interrupt::planning_charge(1)?;
        let key = (*cell, context);
        if let Some(&sensitive) = self.visited.get(&key) {
            self.reader_checks += usize::from(sensitive);
            return Ok(());
        }
        // An unfinished visit is conservatively context-sensitive. Reusing
        // a completed scalar expression (e.g. id + id) needn't invalidate
        // the population cache when neither read consulted outer premises.
        self.visited.insert(key, true);
        let before = self.reader_checks;
        self.visit_body(cell, context)?;
        if self.reader_checks == before {
            self.visited.insert(key, false);
        }
        Ok(())
    }

    fn visit_body(&mut self, cell: &CellId, context: Option<usize>) -> Result<()> {
        let (formula, value) = fetch!(self).read(cell)?;
        // A stored formula of a record is demanded of it; the walk does not
        // go inside (its inputs, if it is computed, are its request).
        if let Plan::Metric(plan) = &value.value {
            if self.demand_stored(cell, &formula, &plan.source, context)? {
                return Ok(());
            }
            let attempt = self.attempt;
            if let Some(path) = attempt.stored_continuation(*cell, &formula, &plan.expression, self)? {
                self.visit(&path.receiver, context)?;
                return self.visit(&path.function, None);
            }
        }
        match &value.value {
            Plan::Metric(plan) => match &plan.source {
                Source::Group { input, group_key } => {
                    let stage = StageInput::grouped_cell(cell, fetch!(self))?;
                    self.stage(&stage, &formula, input, group_key.as_ref())?;
                    // The group of the current fact: known on an image, or
                    // by the identity of the current fact.
                    let reader = match (context, group_key) {
                        (Some(id), Some(key)) => {
                            let facts = self.facts(id)?;
                            let roles = match self.contexts[id].image.clone() {
                                Some((_, image)) => super::image_roles(self.evaluator, fetch!(self), &image, &facts)?,
                                None => match super::key_type(fetch!(self), key)? {
                                    Some(dtype) => super::current_roles(self.attempt, &dtype, &facts)?,
                                    None => Vec::new(),
                                },
                            };
                            self.conjunction(&stage, roles)?
                        }
                        _ => None,
                    };
                    self.aggregate(&stage, &formula, &plan.expression, group_key.as_ref(), reader)?;
                }
                source => {
                    self.expression(&formula, &plan.expression, context)?;
                    self.set(&formula, source, context)?;
                }
            },
            Plan::Literal { expression } => self.expression(&formula, expression, context)?,
            Plan::Set { source: Some(source), .. } => self.set(&formula, source, context)?,
            _ => {}
        }
        Ok(())
    }

    /// An aggregate read by `reader` (none: whole), computed in its stage.
    fn aggregate(
        &mut self,
        stage: &StageInput,
        formula: &CellFormula,
        measure: &Expr,
        key: Option<&Expr>,
        reader: Option<Conjunction>,
    ) -> Result<()> {
        self.served(stage, formula)?;
        self.read(stage, reader);
        if let Some(key) = key {
            self.operand(stage, formula, key, Operand::Key)?;
        }
        self.operand(stage, formula, measure, Operand::Measure)
    }

    /// A set read on the current fact: its predicates where the rows hold
    /// its base, otherwise its facts are enumerated.
    fn set(&mut self, formula: &CellFormula, source: &Source, context: Option<usize>) -> Result<()> {
        let Some(id) = context else {
            self.population(formula, source, &Above::default())?;
            return Ok(());
        };
        let key = self.key(source, formula)?;
        if self.contexts[id].keys.contains(&key) {
            return Ok(());
        }
        match source {
            Source::Input(cell) => {
                let (inner, value) = fetch!(self).read(cell)?;
                match value.value {
                    Plan::Set { source: Some(below), .. } => self.set(&inner, &below, context),
                    Plan::Metric(plan) => self.set(&inner, &plan.source, context),
                    _ => Ok(()),
                }
            }
            Source::Filter { input, predicate, .. } => {
                self.expression(formula, predicate, context)?;
                self.set(formula, input, context)
            }
            Source::Nominal { .. } | Source::Unit => Ok(()),
            _ => {
                self.population(formula, source, &Above::default())?;
                Ok(())
            }
        }
    }

    /// An expression read on the current fact of `context`.
    fn expression(&mut self, formula: &CellFormula, expr: &Expr, context: Option<usize>) -> Result<()> {
        match expr {
            Expr::Input(cell) => self.visit(cell, context),
            // Physical dependencies belong to reference_keys after the
            // supplier is known. Visiting every alternative would demand
            // inverse keys the selected implementation does not read.
            Expr::ImplementationChoice(_) => Ok(()),
            Expr::Apply { function, receiver } => self.apply(function, receiver, context),
            Expr::Lookup { function, receiver, lookup } => {
                self.visit(receiver, context)?;
                if let crate::semantic_plan::Lookup::DiscriminatedInverse { selected } = lookup {
                    self.visit(selected, None)?;
                }
                // The found facts, or a stage read by another rule, are not
                // the current fact.
                self.visit(function, None)
            }
            Expr::Node(node) => self.node(formula, node, context),
        }
    }

    fn apply(&mut self, function: &CellId, receiver: &CellId, context: Option<usize>) -> Result<()> {
        let (receiver_formula, receiver_value) = fetch!(self).read(receiver)?;
        match &receiver_value.value {
            Plan::Set { .. } => {
                let source = crate::semantic_plan::values::population_of(receiver_value.value.clone());
                let held = match (&source, context) {
                    (Some(source), Some(id)) => {
                        let key = self.key(source, &receiver_formula)?;
                        self.contexts[id].keys.contains(&key) || self.contexts[id].image.is_some()
                    }
                    _ => false,
                };
                if let (Some(source), false) = (&source, held) {
                    self.set(&receiver_formula, source, context)?;
                }
                // `total:at(S)` reads the group of the current fact itself:
                // what the rows know of it holds whether or not they are
                // proven facts of `S` (outside `S` the read is NULL).
                let group = matches!(
                    fetch!(self).read(function)?.1.value,
                    Plan::Metric(ref plan) if matches!(plan.source, Source::Group { group_key: Some(_), .. })
                );
                // Rows of a stored subset hold the facts of its declared
                // base (`Planner::holder`): the metric is read on them.
                let subset = match (&source, context) {
                    (Some(source), Some(id)) if !held => self.holds_subset(receiver, &receiver_formula, source, id)?,
                    _ => false,
                };
                self.visit(function, if held || group || subset { context } else { None })
            }
            Plan::Metric(_) | Plan::Literal { .. } => {
                self.visit(receiver, context)?;
                let (formula, value) = fetch!(self).read(function)?;
                match &value.value {
                    Plan::Metric(plan) => match &plan.source {
                        Source::Group { input, group_key: Some(key) } => {
                            let stage = StageInput::grouped_cell(function, fetch!(self))?;
                            self.stage(&stage, &formula, input, Some(key))?;
                            let reader = match context {
                                Some(id) => {
                                    let facts = self.facts(id)?;
                                    let roles = super::value_roles(self.attempt, self.evaluator, fetch!(self), receiver, &facts)?;
                                    self.conjunction(&stage, roles)?
                                }
                                None => None,
                            };
                            self.aggregate(&stage, &formula, &plan.expression, Some(key), reader)
                        }
                        _ => {
                            self.demand_on_subset(receiver, function)?;
                            let resolved = crate::semantic_plan::source::for_cell(function, fetch!(self))?;
                            if super::super::history::carries_key(&resolved, fetch!(self))? {
                                // A typed receiver binds the key. Its domain input
                                // can be a payload-free signature for a cyclic field.
                                let key = resolved.address().to_owned();
                                let held = self.context(Rows::KnownFact(key.clone()), Context {
                                    keys: std::iter::once(key).collect(), image: None,
                                    source: None, chain: 0, facts: None,
                                });
                                return self.visit(function, Some(held));
                            }
                            self.visit(function, None)
                        }
                    },
                    _ => self.visit(function, None),
                }
            }
            _ => self.visit(function, None),
        }
    }

    /// A node read on the current fact of `context`, by the rows each of its
    /// operands is read on (`operands::reads`, the translation's owner too).
    fn node(&mut self, formula: &CellFormula, node: &super::super::values::Node, context: Option<usize>) -> Result<()> {
        use super::super::operands::Reads;
        match super::super::operands::reads(node) {
            Reads::Pointwise(operands) => {
                for operand in operands {
                    self.expression(formula, operand, context)?;
                }
                Ok(())
            }
            Reads::Field { plan, .. } => {
                self.demand_field(formula, plan, context)?;
                use crate::storage::cell_operation::Operation;
                // The ID of a known object is intrinsic to the typed
                // receiver, including an image of primary references.
                // Its key signature is not another enumeration.
                if matches!(&formula.operation, Operation::HistoryProjection(role) if role == "id")
                    && {
                        let source = crate::semantic_plan::source::for_cell(&formula.id()?, fetch!(self))?;
                        super::super::history::carries_key(&source, fetch!(self))?
                    }
                {
                    return Ok(());
                }
                if let Some(id) = context {
                    let key = self.key(plan, formula)?;
                    if self.contexts[id].keys.contains(&key) && matches!(formula.operation, Operation::HistoryProjection(_)) {
                        return Ok(());
                    }
                }
                self.population(formula, plan, &Above::default())?;
                Ok(())
            }
            // Inside a measure the operands are read on the input rows, the
            // rows of `context`.
            Reads::Measure { metric, group_key, .. } => {
                self.expression(formula, metric, context)?;
                if let Some(key) = group_key {
                    self.expression(formula, key, context)?;
                }
                Ok(())
            }
            Reads::First { metric, group_key, order_by } => {
                self.expression(formula, metric, context)?;
                if let Some(key) = group_key {
                    self.expression(formula, key, context)?;
                }
                for order in order_by {
                    self.expression(formula, order, context)?;
                }
                Ok(())
            }
            Reads::Window { population, partition_by, operands } => {
                let Some(population) = population else { return Ok(()) };
                let stage = StageInput::window(population, formula, fetch!(self) as &mut dyn ReadCells)?;
                self.stage(&stage, formula, population, None)?;
                let reader = match context {
                    Some(id) if !partition_by.is_empty() && self.holds(formula, population, id)? => {
                        let facts = self.facts(id)?;
                        super::partition_reader(self.attempt, self.evaluator, fetch!(self), partition_by, &facts)?
                    }
                    _ => None,
                };
                self.read(&stage, reader);
                // The operands are computed on the rows of the stage.
                let window = operands.iter().map(|expr| match expr {
                    Expr::Input(cell) => Some(*cell),
                    _ => None,
                }).collect::<Vec<_>>();
                for (index, operand) in operands.into_iter().enumerate() {
                    self.operand(&stage, formula, operand, Operand::Window(window.clone(), index))?;
                }
                Ok(())
            }
            // The input rows are enumerated; the walk does not attribute the
            // facts the input operands are read on.
            Reads::Top { probe, other, ranked, by, input } => {
                if let Some(source) = input {
                    self.population(formula, source, &Above::default())?;
                }
                self.expression(formula, probe, context)?;
                self.expression(formula, other, context)?;
                self.expression(formula, ranked, None)?;
                self.expression(formula, by, None)
            }
            Reads::InQuery { probe, candidate, candidates } => {
                self.population(formula, candidates, &Above::default())?;
                self.expression(formula, probe, context)?;
                self.expression(formula, candidate, None)
            }
        }
    }

    /// The recovery record selected for a population key, once per key.
    fn record(&mut self, key: &str) -> Result<Option<Arc<WalkRecord>>> {
        Ok(walk_record(self.attempt, &mut CellOverlay { store: self.store, local: &*self.cells }, &mut self.records, key)?)
    }

    /// The records of the populations the rows of `context` hold, once per
    /// context.
    fn held_records(&mut self, context: usize) -> Result<Arc<[Arc<WalkRecord>]>> {
        if let Some(known) = self.held.get(&context) {
            return Ok(known.clone());
        }
        let mut records = Vec::new();
        // Resolving a record can be a search branch. Visit populations in
        // a stable order even when their bindings are not known yet.
        let keys = self.contexts[context].keys.clone();
        let mut keys = keys.iter().collect::<Vec<_>>();
        self.attempt.order_populations(&mut keys);
        for key in keys {
            if let Some(record) = self.record(key)? {
                records.push(record);
            }
        }
        records.sort_by(|a, b| a.binding.cmp(&b.binding));
        let records: Arc<[Arc<WalkRecord>]> = records.into();
        self.held.insert(context, records.clone());
        Ok(records)
    }

    /// Whether the rows of `context` are recovered for a subset of the
    /// declared set the receiver `source` names (`Planner::holder`): a
    /// metric of the set is read on them. Once per receiver and context.
    fn holds_subset(&mut self, receiver: &CellId, formula: &CellFormula, source: &Source, context: usize) -> Result<bool> {
        if let Some(&known) = self.subsets.get(&(*receiver, context)) {
            return Ok(known);
        }
        let records = self.held_records(context)?;
        let mut holds = false;
        if !records.is_empty() {
            let resolved = crate::semantic_plan::source::resolve(source, formula, fetch!(self) as &mut dyn ReadCells)?;
            if let Some(domain) = resolved.nominal_domain() {
                for record in records.iter() {
                    if let Some(target) = &record.target {
                        if super::super::materializations::holds_facts_of(target, domain)? {
                            holds = true;
                            break;
                        }
                    }
                }
            }
        }
        self.subsets.insert((*receiver, context), holds);
        Ok(holds)
    }

    /// A declared property of the population `plan` read on the facts of
    /// `context`: the record of the population when the rows hold it (or the
    /// facts are not known), else the record of the rows' stored subset
    /// whose view promises the same property (`Planner::field`).
    fn demand_field(&mut self, formula: &CellFormula, plan: &Source, context: Option<usize>) -> Result<()> {
        let key = self.key(plan, formula)?;
        let field = formula.id()?;
        if let Some(id) = context.filter(|id| !self.contexts[*id].keys.contains(&key)) {
            let mut found = false;
            for record in self.held_records(id)?.iter() {
                if let Some(column) = record.index.declared(&field) {
                    self.demand.entry(record.binding.clone()).or_default().wants.insert(Want::Field(column.to_owned()));
                    found = true;
                }
            }
            if found {
                return Ok(());
            }
        }
        if let Some(record) = self.record(&key)? {
            if let Some(column) = record.index.declared(&field) {
                self.demand
                    .entry(record.binding.clone())
                    .or_default()
                    .wants
                    .insert(Want::Field(column.to_owned()));
            } else if matches!(&formula.operation, crate::storage::cell_operation::Operation::HistoryProjection(name) if name == "batch")
            {
                for column in ["(history:batch.generation)", "(history:batch.id)"] {
                    self.demand
                        .entry(record.binding.clone())
                        .or_default()
                        .wants
                        .insert(Want::Field(column.to_owned()));
                }
            }
        } else {
            for input in super::super::history::inputs(formula, fetch!(self))? {
                self.visit(&input, None)?;
            }
        }
        self.promised_subset(formula)
    }

    /// A property of a base without its own recovery read on a fact of a stored
    /// subset the receiver's value is (`Planner::apply_on_typed_fact`):
    /// demanded of the subset's record that promises it.
    fn demand_on_subset(&mut self, receiver: &CellId, function: &CellId) -> Result<()> {
        use super::super::materializations as m;
        let Some(subset) = crate::recoverability::reference_type(&fetch!(self).read(receiver)?.1.r#type)? else {
            return Ok(());
        };
        let mut records = SubsetLookup { attempt: self.attempt, overlay: CellOverlay { store: self.store, local: &*self.cells }, records: &mut self.records };
        let Some((key, field)) = m::declared_on_subset(&mut records, function, &subset)? else {
            return Ok(());
        };
        if let Some(record) = self.record(&key)? {
            self.demand.entry(record.binding.clone()).or_default().wants.insert(Want::Field(field));
        }
        Ok(())
    }

    /// A reference declared into a filtered subset checks the subset's
    /// condition on the found fact (rule 4, `Planner::within_promised`):
    /// its predicate is read on the facts the reference finds.
    fn promised_subset(&mut self, formula: &CellFormula) -> Result<()> {
        use crate::storage::cell_operation::Operation;
        let (Operation::SourceField { .. }, Some(crate::storage::CellInput::Cell(set))) =
            (&formula.operation, formula.inputs.get(1))
        else {
            return Ok(());
        };
        if !self.promised.insert(formula.id()?) {
            return Ok(());
        }
        let (set_formula, completed) = fetch!(self).read(set)?;
        let Some(source) = crate::semantic_plan::values::population_of(completed.value) else {
            return Ok(());
        };
        let resolved = crate::semantic_plan::source::resolve(&source, &set_formula, fetch!(self) as &mut dyn ReadCells)?;
        for member in resolved.ordered_alternatives()? {
            if let Some((_, predicate)) = member.filter() {
                self.expression(&set_formula, predicate, None)?;
            }
        }
        Ok(())
    }

    /// A metric read on the facts of a record whose tables store it (a
    /// computed formula, a measure of a stored image; semantics §5.4.2,
    /// items 3 and 4): demanded of the record (`Planner::stored_read`),
    /// with its inputs when it is a pure scalar formula over the same fact.
    /// The record is one the rows of `context` hold, or, on facts the walk
    /// does not know (found by a reference), the record of the metric's
    /// population. Whether it was demanded: the walk then does not go
    /// inside the formula.
    fn demand_stored(&mut self, cell: &CellId, formula: &CellFormula, source: &Source, context: Option<usize>) -> Result<bool> {
        let records = match context {
            Some(id) => self.held_records(id)?,
            None => {
                let key = self.key(source, formula)?;
                match self.record(&key)? {
                    Some(record) => Arc::from([record]),
                    None => return Ok(false),
                }
            }
        };
        if records.is_empty() {
            return Ok(false);
        }
        let key = crate::semantic_plan::values::stored_key(*cell, fetch!(self))?;
        for record in records.iter() {
            let key = record.index.stored_key(key, fetch!(self))?;
            if !self.record_stores(record, &key) {
                continue;
            }
            let attempt = self.attempt;
            match attempt.formula_path(&record.binding, key, || self.stage_measure(&key, record))? {
                FormulaPath::Classify => self.classify(record, key)?,
                FormulaPath::Expand => {
                    self.demand.entry(record.binding.clone()).or_default().computed.insert(key);
                    return Ok(false);
                }
                FormulaPath::Read => {}
            }
            self.demand.entry(record.binding.clone()).or_default().wants.insert(Want::Cell(key));
            return Ok(true);
        }
        Ok(false)
    }

    /// Follow publications and applications on a set only. The existing
    /// stage server checks the exact image, coverage and measure identity.
    /// A composition through another fact remains a separate choice.
    fn stage_measure(&mut self, key: &CellId, record: &WalkRecord) -> Result<bool> {
        let mut cell = *key;
        let mut seen = HashSet::new();
        while seen.insert(cell) {
            crate::interrupt::planning_charge(1)?;
            let (formula, value) = fetch!(self).read(&cell)?;
            let Plan::Metric(plan) = value.value else { break };
            if let Source::Group { input, group_key } = &plan.source {
                let stage = StageInput::grouped_cell(&cell, fetch!(self))?;
                let server = self.server(stage.population(), &formula, input, group_key.as_ref())?;
                return Ok(server.is_some_and(|server| {
                    server.binding == record.binding && server.measures.contains_key(&cell)
                }));
            }
            cell = match plan.expression {
                Expr::Input(inner) => inner,
                Expr::Apply { function, receiver }
                    if matches!(fetch!(self).read(&receiver)?.1.value, Plan::Set { .. }) => function,
                _ => break,
            };
        }
        Ok(false)
    }

    fn record_stores(&mut self, record: &WalkRecord, key: &CellId) -> bool {
        record_stores(&mut self.stores, record, key)
    }

    /// Records whether a demanded stored formula is computed from inputs
    /// (`materializations::scalar_inputs`), and of each stored formula
    /// among them; once per record and formula.
    fn classify(&mut self, record: &Arc<WalkRecord>, key: CellId) -> Result<()> {
        let mut pending = vec![key];
        while let Some(key) = pending.pop() {
            crate::interrupt::planning_charge(1)?;
            if !self.classified.insert((record.binding.clone(), key)) {
                continue;
            }
            let mut classify = Classify {
                attempt: self.attempt,
                overlay: CellOverlay { store: self.store, local: &*self.cells },
                owners: &mut self.owners,
                stores: &mut self.stores,
                record,
            };
            let Some(inputs) = super::super::materializations::scalar_inputs(&mut classify, &key)? else {
                continue;
            };
            pending.extend(inputs.iter().filter_map(|input| match input {
                Want::Cell(nested) => Some(*nested),
                Want::Field(_) => None,
            }));
            self.demand.entry(record.binding.clone()).or_default().inputs.insert(key, inputs);
        }
        Ok(())
    }

    /// Whether the current fact of `context` is a fact of the window's
    /// population (its filters aside: a fact outside it finds no row).
    fn holds(&mut self, formula: &CellFormula, population: &Source, context: usize) -> Result<bool> {
        let resolved = crate::semantic_plan::source::resolve(
            population, formula, fetch!(self) as &mut dyn ReadCells,
        )?;
        Ok(self.contexts[context].keys.contains(resolved.unfiltered().address()))
    }
}

/// Whether a table of the record supplies the stored formula `key`, once
/// per record and key.
fn record_stores(stores: &mut HashMap<(String, CellId), bool>, record: &WalkRecord, key: &CellId) -> bool {
    *stores
        .entry((record.binding.clone(), *key))
        .or_insert_with(|| Want::Cell(*key).options(&record.recovery).next().is_some())
}

/// The recovery record selected for a population key, once per key.
fn walk_record(
    attempt: &Attempt<'_>,
    overlay: &mut CellOverlay<'_>,
    records: &mut HashMap<String, Option<Arc<WalkRecord>>>,
    key: &str,
) -> super::Result<Option<Arc<WalkRecord>>> {
    if let Some(known) = records.get(key) {
        return Ok(known.clone());
    }
    let store = overlay.store;
    let record = match attempt.recovery(key)? {
        Some((binding, recovery)) => {
            let index = super::super::materializations::FieldIndex::build(store, &recovery)?;
            let target = recovery.target.cell(store)?;
            let target = match overlay.read(&target)?.1.r#type {
                crate::semantic_plan::values::StaticType::Set(dtype) => Some(dtype),
                _ => None,
            };
            Some(Arc::new(WalkRecord { binding, index, target, recovery }))
        }
        None => None,
    };
    records.insert(key.to_owned(), record.clone());
    Ok(record)
}

/// The walk's records as `materializations::declared_on_subset` asks them.
struct SubsetLookup<'w> {
    attempt: &'w Attempt<'w>,
    overlay: CellOverlay<'w>,
    records: &'w mut HashMap<String, Option<Arc<WalkRecord>>>,
}

impl crate::sql::planner::materializations::SubsetRecords for SubsetLookup<'_> {
    fn recovered(&mut self, key: &str) -> super::Result<bool> {
        Ok(walk_record(self.attempt, &mut self.overlay, self.records, key)?.is_some())
    }

    fn declared(&mut self, key: &str, function: &CellId, behind: &CellId) -> super::Result<Option<String>> {
        Ok(walk_record(self.attempt, &mut self.overlay, self.records, key)?
            .and_then(|record| record.index.declared(function).or(record.index.declared(behind)).map(str::to_owned)))
    }

    fn fetch(&mut self) -> &mut dyn ReadCells {
        &mut self.overlay
    }
}

/// A record as `materializations::scalar_inputs` classifies its stored
/// formulas.
struct Classify<'w> {
    attempt: &'w Attempt<'w>,
    overlay: CellOverlay<'w>,
    owners: &'w mut HashMap<String, Option<String>>,
    stores: &'w mut HashMap<(String, CellId), bool>,
    record: &'w WalkRecord,
}

impl crate::sql::planner::materializations::ScalarRecord for Classify<'_> {
    fn own(&mut self, key: &str) -> std::result::Result<bool, crate::CoreError> {
        let owner = match self.owners.get(key) {
            Some(owner) => owner.clone(),
            None => {
                let owner = self.attempt.recovery(key)?.map(|(binding, _)| binding);
                self.owners.insert(key.to_owned(), owner.clone());
                owner
            }
        };
        Ok(owner.as_deref() == Some(self.record.binding.as_str()))
    }

    fn declared(&mut self, field: &CellId) -> Option<String> {
        self.record.index.declared(field).map(str::to_owned)
    }

    fn stored(&mut self, cell: &CellId) -> std::result::Result<Option<CellId>, crate::CoreError> {
        let key = crate::semantic_plan::values::stored_key(*cell, &mut self.overlay)?;
        let key = self.record.index.stored_key(key, &mut self.overlay)?;
        Ok(record_stores(self.stores, self.record, &key).then_some(key))
    }

    fn fetch(&mut self) -> &mut dyn ReadCells {
        &mut self.overlay
    }
}

#[test]
fn a_served_stage_claims_its_measures_without_reinstating_other_stored_reads() {
    let stored = CellId::fixture("daily.sum");
    let composition = CellId::fixture("buyer.country");
    let mut demand = Demand::default();
    demand.computed.extend([stored, composition]);
    let read = BTreeMap::from([
        (CellId::fixture("sum(amount)"), Want::Cell(stored)),
        (CellId::fixture("count()"), Want::Field("count".into())),
    ]);
    demand_measures(&mut demand, &read);
    assert_eq!(demand.wants, read.into_values().collect());
    assert_eq!(demand.computed, [composition].into_iter().collect());
}

#[test]
fn cancellation_stops_demand_before_reading_any_cells() {
    let store = Store::memory().unwrap();
    let mut evaluator = Evaluator::new(&Default::default()).unwrap();
    let result = crate::interrupt::cancel_after(0, || {
        collect(
            &Attempt::direct(&store),
            &mut BTreeMap::new(),
            &mut evaluator,
            &CellId::fixture("unread root"),
            &[],
            &HashSet::new(),
            &std::collections::BTreeSet::from([CellId::fixture("unread late measure")]),
        )
    });
    assert!(matches!(result, Err(crate::CoreError::Limit(m)) if m == crate::interrupt::CANCELLED));
}
