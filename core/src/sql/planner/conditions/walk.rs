//! The pass that finds the restriction of every stage before the SQL plan
//! (docs/sql-generation.md §7 p. 0). It walks the formulas of the query
//! result, the root population and its display formulas, carrying the
//! premises of the rows a formula is read on; where a formula reads a stage
//! (aggregate, image, window) by a key, the transfer rule of the parent
//! module gives the reader's restriction. Inside a stage the walk continues
//! with the premises of its restricted input, so chains of stages get their
//! restrictions recursively. It builds no rows, layouts or SQL.
//!
//! A position the walk does not recognise reads the stage whole. A read the
//! walk does not see at all is caught by the planner's check (`covers`).
use super::{Conjunction, Result};
use crate::dimension_display::DisplayFormulas;
use crate::semantic_plan::evaluation::{Evaluator, FilterAssumptions};
use crate::semantic_plan::values::{Completed, Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::planner::scope::StageInput;
use crate::storage::{CellFormula, CellId, CellOverlay, GraphCell, ReadCells, Store};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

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
                conjunctions.push(conjunction);
                if conjunctions.len() > MOST_DISJUNCTS {
                    *self = Self::Whole;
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
    /// Incremented by every walk of the input; names the input rows.
    version: usize,
    /// Whether the input was walked with the current restriction.
    walked: bool,
    operands: Vec<(CellFormula, Expr)>,
    operand_keys: HashSet<(CellId, Operand)>,
    context: Option<usize>,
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
    Stage(StageInput, usize),
}

/// The facts the rows of a reading position hold: the populations bound to
/// them, the image (stage and population) whose groups they are, and their
/// premises.
struct Context {
    keys: im::HashSet<String>,
    image: Option<(StageInput, String)>,
    /// The population whose premises the rows hold, and premises added by a
    /// stage restriction; the premises are computed when a reader asks.
    source: Option<Source>,
    added: Option<Arc<FilterAssumptions>>,
    facts: Option<Arc<FilterAssumptions>>,
}

/// What the readers of some rows know of the rows they need: the premises
/// of a stage restriction and the filter predicates applied over the rows
/// (an interned chain, gathered only when an image is reached).
#[derive(Clone, Default)]
struct Above {
    facts: Arc<FilterAssumptions>,
    origin: Option<(StageInput, usize)>,
    chain: usize,
}

struct Walk<'a> {
    store: &'a Store,
    fetch: CellOverlay<'a>,
    evaluator: &'a mut Evaluator,
    contexts: Vec<Context>,
    context_ids: HashMap<Rows, usize>,
    visited: HashSet<(CellId, Option<usize>)>,
    populations: HashMap<(String, Option<(StageInput, usize)>, usize), usize>,
    /// Interned chains of filter predicates: chain `n > 0` is
    /// `chains[n - 1]` = (parent chain, predicate); the chain 0 is empty.
    chains: Vec<(usize, CellId)>,
    chain_ids: HashMap<(usize, CellId), usize>,
    stages: HashMap<StageInput, Stage>,
    pending: Vec<StageInput>,
}

/// The restriction of each stage whose readers all know their key.
pub(in crate::sql::planner) fn collect(
    store: &Store,
    cells: &mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &mut Evaluator,
    root: &CellId,
    columns: &[(String, Option<(CellFormula, Completed)>)],
    display: &DisplayFormulas,
) -> Result<HashMap<StageInput, super::Restricted>> {
    let restrictions = {
        let mut walk = Walk {
            store,
            fetch: CellOverlay { store, local: cells },
            evaluator: &mut *evaluator,
            contexts: Vec::new(),
            context_ids: HashMap::new(),
            visited: HashSet::new(),
            populations: HashMap::new(),
            chains: Vec::new(),
            chain_ids: HashMap::new(),
            stages: HashMap::new(),
            pending: Vec::new(),
        };
        walk.result(root, columns, display)?;
        while let Some(stage) = walk.pending.pop() {
            walk.walk_stage(&stage)?;
        }
        walk.stages.into_iter()
            .filter_map(|(stage, entry)| match entry.restriction {
                Some(Restriction::Some(conjunctions)) => Some((stage, conjunctions)),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    super::synthesize(store, cells, evaluator, restrictions)
}

impl Walk<'_> {
    fn reader(&mut self) -> &mut dyn ReadCells {
        &mut self.fetch
    }

    /// The root rows with the displayed columns and the display formulas:
    /// the row formula on the root rows, those of types on facts found
    /// elsewhere.
    fn result(
        &mut self,
        root: &CellId,
        columns: &[(String, Option<(CellFormula, Completed)>)],
        display: &DisplayFormulas,
    ) -> Result<()> {
        let (formula, value) = self.fetch.read(root)?;
        let Some(source) = crate::semantic_plan::values::population_of(value.value) else {
            return Ok(());
        };
        let context = self.population(&formula, &source, &Above::default())?;
        for (formula, value) in columns.iter().filter_map(|(_, column)| column.as_ref()) {
            match &value.value {
                Plan::Metric(plan) => self.expression(formula, &plan.expression, Some(context))?,
                Plan::Literal { expression } => self.expression(formula, expression, Some(context))?,
                _ => {}
            }
        }
        if let Some(row) = &display.row {
            self.visit(&row.cell, Some(context))?;
        }
        for formula in display.by_type() {
            self.visit(&formula.cell, None)?;
        }
        Ok(())
    }

    fn key(&mut self, source: &Source, formula: &CellFormula) -> Result<String> {
        crate::semantic_plan::values::population_key(source, formula, self.reader())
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
        if let Some(known) = &self.contexts[context].facts {
            return Ok(known.clone());
        }
        let mut facts = match self.contexts[context].source.clone() {
            Some(source) => self.evaluator.source_premises(&source, &mut self.fetch)?,
            None => Arc::default(),
        };
        if let Some(added) = self.contexts[context].added.clone() {
            let mut extended = (*facts).clone();
            extended.extend(&added)?;
            facts = Arc::new(extended);
        }
        self.contexts[context].facts = Some(facts.clone());
        Ok(facts)
    }

    /// The premises of the filters over an image, gathered once reached.
    fn above_facts(&mut self, above: &Above) -> Result<FilterAssumptions> {
        let mut facts = (*above.facts).clone();
        let mut chain = above.chain;
        while chain != 0 {
            let (parent, predicate) = self.chains[chain - 1];
            self.evaluator.add_predicate_premises(predicate, &mut facts, &mut self.fetch)?;
            chain = parent;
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
        let walked = (key.clone(), above.origin.clone(), above.chain);
        if let Some(&known) = self.populations.get(&walked) {
            return Ok(known);
        }
        let (mut keys, image) = match source {
            // A population with a selected implementation is read from it.
            _ if !matches!(source, Source::Read { .. }) && self.store.selected_recovery(&key)?.is_some() => {
                (im::HashSet::new(), None)
            }
            Source::Input(cell) => {
                let (inner, value) = self.fetch.read(cell)?;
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
                self.expression(formula, predicate, Some(id))?;
                (self.contexts[id].keys.clone(), self.contexts[id].image.clone())
            }
            Source::Image { input, key: group } | Source::Group { input, group_key: Some(group) } => {
                let stage = StageInput::group(input, Some(group), formula, self.reader())?;
                self.stage(&stage, formula, input, Some(group))?;
                let facts = self.above_facts(above)?;
                let roles = super::image_roles(self.evaluator, &mut self.fetch, &key, &facts)?;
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
            Source::Read { .. } | Source::Unit | Source::Nominal { .. } | Source::Group { group_key: None, .. } => {
                (im::HashSet::new(), None)
            }
        };
        keys.insert(key.clone());
        let id = self.context(Rows::Population(key), Context { keys, image, source: Some(source.clone()), added: None, facts: None });
        self.populations.insert(walked, id);
        Ok(id)
    }

    /// Registers a stage the planner will build over `input`.
    fn stage(&mut self, stage: &StageInput, formula: &CellFormula, input: &Source, key: Option<&Expr>) -> Result<()> {
        if self.stages.contains_key(stage) {
            return Ok(());
        }
        let components = match key {
            Some(key) => super::components(&mut self.fetch, key)?,
            None => Vec::new(),
        };
        self.stages.insert(stage.clone(), Stage {
            formula: formula.clone(),
            input: input.clone(),
            components,
            restriction: None,
            version: 0,
            walked: false,
            operands: Vec::new(),
            operand_keys: HashSet::new(),
            context: None,
        });
        Ok(())
    }

    /// The reader's conjunction on the key components of `stage`.
    fn conjunction(&mut self, stage: &StageInput, roles: Vec<(String, super::Known)>) -> Result<Option<Conjunction>> {
        let components = self.stages.get(stage).map(|entry| entry.components.clone()).unwrap_or_default();
        super::conjunction(&mut self.fetch, &components, roles)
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

    /// Walks the input of a stage with the premises its restriction gives
    /// the input rows, and every operand on them.
    fn walk_stage(&mut self, stage: &StageInput) -> Result<()> {
        let Some(entry) = self.stages.get_mut(stage) else { return Ok(()) };
        let Some(restriction) = entry.restriction.clone() else { return Ok(()) };
        if entry.walked {
            return Ok(());
        }
        entry.walked = true;
        entry.version += 1;
        let version = entry.version;
        let (formula, input) = (entry.formula.clone(), entry.input.clone());
        let premises = match &restriction {
            Restriction::Some(conjunctions) => super::restriction_premises(&mut self.fetch, conjunctions)?,
            Restriction::Whole => FilterAssumptions::default(),
        };
        let above = Above {
            facts: Arc::new(premises.clone()),
            origin: Some((stage.clone(), version)),
            chain: 0,
        };
        let rows = self.population(&formula, &input, &above)?;
        let context = Context {
            keys: self.contexts[rows].keys.clone(),
            image: self.contexts[rows].image.clone(),
            source: self.contexts[rows].source.clone(),
            added: Some(Arc::new(premises)),
            facts: None,
        };
        let context = self.context(Rows::Stage(stage.clone(), version), context);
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
        if !self.visited.insert((*cell, context)) {
            return Ok(());
        }
        crate::interrupt::planning_charge(1)?;
        let (formula, value) = self.fetch.read(cell)?;
        match &value.value {
            Plan::Metric(plan) => match &plan.source {
                Source::Group { input, group_key } => {
                    let stage = StageInput::group(input, group_key.as_ref(), &formula, self.reader())?;
                    self.stage(&stage, &formula, input, group_key.as_ref())?;
                    // The group of the current fact, known on an image.
                    let reader = match context.and_then(|id| self.contexts[id].image.clone()) {
                        Some((_, image)) if group_key.is_some() => {
                            let facts = self.facts(context.expect("image context"))?;
                            let roles = super::image_roles(self.evaluator, &mut self.fetch, &image, &facts)?;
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
                let (inner, value) = self.fetch.read(cell)?;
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
        let (receiver_formula, receiver_value) = self.fetch.read(receiver)?;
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
                self.visit(function, if held { context } else { None })
            }
            Plan::Metric(_) | Plan::Literal { .. } => {
                self.visit(receiver, context)?;
                let (formula, value) = self.fetch.read(function)?;
                match &value.value {
                    Plan::Metric(plan) => match &plan.source {
                        Source::Group { input, group_key: Some(key) } => {
                            let stage = StageInput::group(input, Some(key), &formula, self.reader())?;
                            self.stage(&stage, &formula, input, Some(key))?;
                            let reader = match context {
                                Some(id) => {
                                    let facts = self.facts(id)?;
                                    let roles = super::value_roles(self.evaluator, &mut self.fetch, receiver, &facts)?;
                                    self.conjunction(&stage, roles)?
                                }
                                None => None,
                            };
                            self.aggregate(&stage, &formula, &plan.expression, Some(key), reader)
                        }
                        _ => self.visit(function, None),
                    },
                    _ => self.visit(function, None),
                }
            }
            _ => self.visit(function, None),
        }
    }

    fn node(&mut self, formula: &CellFormula, node: &super::super::values::Node, context: Option<usize>) -> Result<()> {
        use crate::formula::ExpressionKind;
        match &node.kind {
            ExpressionKind::Window { partition_by, .. } => {
                let Some(population) = &node.meta.source_type else { return Ok(()) };
                let stage = StageInput::window(population, formula, self.reader())?;
                self.stage(&stage, formula, population, None)?;
                let reader = match context {
                    Some(id) if !partition_by.is_empty() && self.holds(formula, population, id)? => {
                        let facts = self.facts(id)?;
                        super::partition_reader(self.evaluator, &mut self.fetch, partition_by, &facts)?
                    }
                    _ => None,
                };
                self.read(&stage, reader);
                // The operands are computed on the rows of the stage.
                let mut operands = Vec::new();
                node.kind.visit_refs(&mut |expr| { operands.push(expr.clone()); Ok(()) }, &mut |_| Ok(()), &mut |_| Ok(()))?;
                let window = operands.iter().map(|expr| match expr {
                    Expr::Input(cell) => Some(*cell),
                    _ => None,
                }).collect::<Vec<_>>();
                for (index, operand) in operands.iter().enumerate() {
                    self.operand(&stage, formula, operand, Operand::Window(window.clone(), index))?;
                }
                Ok(())
            }
            ExpressionKind::Aggregate { metric, group_key, .. } => {
                // Inside a measure: its operands are read on the input rows.
                self.expression(formula, metric, context)?;
                if let Some(key) = group_key {
                    self.expression(formula, key, context)?;
                }
                Ok(())
            }
            ExpressionKind::Top { value, by, other, input_source, .. } => {
                if let Some(source) = input_source {
                    self.population(formula, source, &Above::default())?;
                }
                self.expression(formula, value, context)?;
                self.expression(formula, other, context)?;
                self.expression(formula, value, None)?;
                self.expression(formula, by, None)
            }
            ExpressionKind::InQuery { value, candidate, candidate_source } => {
                self.population(formula, candidate_source, &Above::default())?;
                self.expression(formula, value, context)?;
                self.expression(formula, candidate, None)
            }
            _ => {
                let mut expressions = Vec::new();
                let mut sources = Vec::new();
                node.kind.visit_refs(
                    &mut |expr| { expressions.push(expr.clone()); Ok(()) },
                    &mut |plan| { sources.push(plan.clone()); Ok(()) },
                    &mut |_| Ok(()),
                )?;
                node.kind.visit_refs(&mut |_| Ok(()), &mut |_| Ok(()), &mut |source| { sources.push(source.clone()); Ok(()) })?;
                for expr in expressions {
                    self.expression(formula, &expr, context)?;
                }
                for source in sources {
                    self.population(formula, &source, &Above::default())?;
                }
                Ok(())
            }
        }
    }

    /// Whether the current fact of `context` is a fact of the window's
    /// population (its filters aside: a fact outside it finds no row).
    fn holds(&mut self, formula: &CellFormula, population: &Source, context: usize) -> Result<bool> {
        let mut base = population.clone();
        loop {
            match crate::semantic_plan::values::resolve_source(&base, formula, self.reader())? {
                Source::Filter { input, .. } => base = *input,
                other => {
                    base = other;
                    break;
                }
            }
        }
        let base = self.key(&base, formula)?;
        Ok(self.contexts[context].keys.contains(&base))
    }
}
