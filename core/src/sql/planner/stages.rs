//! Stages: the facts of a population grouped by a key with the aggregates
//! computed on each group (an aggregate, the rows of an image), or kept
//! with a window computed over all of them. A stage is one CTE per grouped
//! population; a fact reads a column of it by a lookup on its group (or its
//! identity).
use super::scope::{Binding, CteRows, Rows, RowsId, Scope, StageInput, StageKey, Union};
use super::layout::{always_null, Access, Value};
use super::conditions::Conjunction;
use super::rows::{Population, PremiseSource};
use crate::semantic_plan::source;
use super::{defect, Planner, Result};
use crate::semantic_plan::evaluation::FilterAssumptions;
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::{Call, Dialect, Lookup, LookupKind, NativeOp, RelationRef, ValueOp};
use crate::sql::{scalar::PhysicalType, Sql};
use crate::storage::{CellFormula, CellId, GraphCell};
use std::sync::Arc;

mod first;
#[cfg(test)]
mod images;

/// The facts of a population grouped by a key (or kept, for a window), with
/// the columns computed on them; its CTE is built when the query is
/// finished.
pub(super) struct Stage {
    /// The select of the input.
    scope: Scope,
    /// The key of the groups; without one the stage is a single row (or
    /// keeps its rows, for a window).
    group: Option<Value>,
    group_cell: Option<CellId>,
    /// The identity of each row of a stage that keeps its rows (a window).
    identity: Option<Value>,
    columns: Vec<Sql>,
    column_positions: std::collections::HashMap<Sql, usize>,
    name: String,
    /// The parts of the input, when it has several.
    union: Option<Union>,
    /// What the stage is computed over; its reads are checked against the
    /// restriction of this input.
    input: StageInput,
    /// Whether the rows are grouped by the key; `false` for a stage read
    /// from a table of its image, whose rows are its groups already.
    grouped: bool,
    /// Ordered selections retain their value's layout across the group lookup.
    selection: Option<first::Selection>,
}

impl Stage {
    /// Original input keys before a union of image inputs coalesces them.
    pub(super) fn image_inputs(&self) -> impl Iterator<Item = (&Scope, &Value)> {
        let single = self.group.iter().filter(|_| self.union.is_none()).map(|key| (&self.scope, key));
        single.chain(self.union.iter().flat_map(|u| u.parts.iter().zip(&u.groups)))
    }
}

#[derive(Clone)]
pub(super) struct WindowColumn {
    pub stage: String,
    pub read: Sql,
}

impl Planner<'_> {
    /// A group, top or window operand reads its own population. Guard
    /// fallible operands with that population's filters before sharing them
    /// with a SQL phase that might evaluate on the input rows.
    fn candidate_operand(
        &mut self,
        formula: &CellFormula,
        expr: &Expr,
        scope: &Scope,
    ) -> Result<Value> {
        let rows = self.before_window(scope.rows);
        let value = self.expr(formula, expr, rows)?;
        Ok(self.on_population(value, scope))
    }

    /// A fallible operand reads the surviving population. Name its guard
    /// before embedding it, so a later filter reads the previous result.
    pub(super) fn on_population(&mut self, value: Value, scope: &Scope) -> Value {
        if value.sql.row_may_raise()
            && (!scope.conditions.is_empty() || scope.has_read_conditions())
        {
            let guard = Self::population_condition(scope).expect("population guard");
            let value = super::guard::guarded(value, &guard);
            return self.choice(vec![(guard, value)], Value::null());
        }
        value
    }

    fn population_condition(scope: &Scope) -> Option<Sql> {
        if scope.conditions.is_empty() && !scope.has_read_conditions() {
            return None;
        }
        let mut parts = Vec::new();
        if !scope.conditions.is_empty() {
            let first = scope.first_fallible_filter.as_ref().filter(|first| {
                scope
                    .conditions
                    .iter()
                    .any(|condition| condition != *first && condition.row_may_raise())
            });
            parts.extend(
                scope
                    .conditions
                    .iter()
                    .filter(|condition| Some(*condition) != first)
                    .cloned(),
            );
        }
        let (read, local) = scope.guarded_read_conditions;
        if let Some(read) = scope.read_conditions.get(read..) {
            parts.extend(read.iter().cloned());
        }
        if let Some(local) = scope.local_read_conditions.get(local..) {
            parts.extend(local.iter().cloned());
        }
        let guard = Sql::predicates(true, false, parts);
        Some(guard)
    }

    /// A read of the stage `index` by a reader that needs the rows of
    /// `reader` (`None`: every row). A restricted stage serves it only if
    /// its restriction covers the reader (docs/sql-generation.md §7 p. 0);
    /// otherwise the query is planned again with the stage whole.
    pub(super) fn check_read(&self, index: usize, reader: &Option<Conjunction>) -> Result<()> {
        self.check_input(&self.stages[index].input, reader)
    }

    fn check_input(&self, stage: &StageInput, reader: &Option<Conjunction>) -> Result<()> {
        match self.reader_conditions.get(stage) {
            Some(restricted) if !super::conditions::covers(&restricted.conjunctions, reader) => {
                Err(super::Failure::Uncovered(stage.clone()))
            }
            _ => Ok(()),
        }
    }

    /// The premises of the population the rows enumerate, computed once.
    pub(super) fn rows_facts(&mut self, rows: RowsId) -> Result<Arc<FilterAssumptions>> {
        let Some(key) = self.rows(rows).whole.clone() else { return Ok(Arc::default()) };
        if let Some(known) = self.population_facts.get(&key) {
            return Ok(known.clone());
        }
        let facts = match self.population_sources.get(&key).cloned() {
            Some(PremiseSource::Declared(source)) => self.evaluator.source_premises(&source, &mut self.fetch)?,
            Some(PremiseSource::Synthetic(source)) => self.evaluator.resolved_premises(&source, &mut self.fetch)?,
            None => Arc::default(),
        };
        self.population_facts.insert(key, facts.clone());
        Ok(facts)
    }

    /// What a stage read inside a filter predicate on `rows` knows: the
    /// premises of the rows and of the filters over the predicate. The
    /// predicate matters only on rows passing those filters; a read finding
    /// no group elsewhere changes no result row (`Walk::under_filters`).
    fn reader_facts(&mut self, rows: RowsId) -> Result<Arc<FilterAssumptions>> {
        let facts = self.rows_facts(rows)?;
        let Some(key) = self.rows(rows).whole.clone() else { return Ok(facts) };
        let Some((_, outer, len)) = self.outer_conditions.iter().rev()
            .find(|(population, _, _)| *population == key) else {
            return Ok(facts);
        };
        if *len == 0 {
            return Ok(facts);
        }
        #[cfg(test)]
        crate::interrupt::count_work_units(crate::interrupt::WorkKind::PopulationConditions, *len as u64);
        let memo = (key, outer[..*len].to_vec());
        if let Some(known) = self.outer_facts.get(&memo) {
            return Ok(known.clone());
        }
        let mut extended = (*facts).clone();
        for condition in &memo.1 {
            self.evaluator.add_predicate_premises(*condition, &mut extended, &mut self.fetch)?;
        }
        let extended = Arc::new(extended);
        self.outer_facts.insert(memo, extended.clone());
        Ok(extended)
    }

    /// What a read of the restricted group stage `stage` by `key` on `rows`
    /// needs: the roles of the receiver's value, or of the image fact the
    /// rows hold (the transfer rule of `conditions`). Computed only for a
    /// restricted stage.
    fn group_reader(
        &mut self,
        stage: &StageInput,
        key: &Expr,
        receiver: Option<&GraphCell>,
        rows: RowsId,
    ) -> Result<Option<Conjunction>> {
        if !self.reader_conditions.contains_key(stage) {
            return Ok(None);
        }
        let facts = self.reader_facts(rows)?;
        let roles = match receiver {
            Some(cell) if matches!(cell.result.value, Plan::Metric(_) | Plan::Literal { .. }) => {
                super::conditions::value_roles(self.attempt, &mut self.evaluator, &mut self.fetch, &cell.formula.id()?, &facts)?
            }
            _ => {
                let image = self.rows(rows).bindings.iter()
                    .find(|(_, binding)| matches!(binding, Binding::Value { .. }))
                    .map(|(key, _)| key.clone());
                let own = receiver.is_none() && self.rows(rows).recovered_key().is_some()
                    && self.rows(rows).value_binding().is_none();
                match image.filter(|_| !own) {
                    Some(image) => super::conditions::image_roles(&mut self.evaluator, &mut self.fetch, &image, &facts)?,
                    None if !own => match super::conditions::key_type(&mut self.fetch, key)? {
                        Some(dtype) => super::conditions::current_roles(self.attempt, &dtype, &facts)?,
                        None => return Ok(None),
                    },
                    None => return Ok(None),
                }
            }
        };
        let components = super::conditions::components(self.attempt, &mut self.fetch, key)?;
        Ok(super::conditions::conjunction(&mut self.fetch, &components, roles)?)
    }

    /// An aggregate `function` on the current fact of `rows` (or on the key
    /// value of `receiver`, `total:at(key)`): a column of the stage that
    /// groups the function's input by its key.
    pub(super) fn aggregate(
        &mut self,
        function: &CellId,
        receiver: Option<&GraphCell>,
        rows: RowsId,
    ) -> Result<Value> {
        let cell = self.fetch().cell(function)?;
        let value = &cell.result;
        let Plan::Metric(plan) = &value.value else {
            return defect("aggregate of a non-metric");
        };
        let Source::Group {
            group_key: group, ..
        } = &plan.source
        else {
            return defect("aggregate of an ungrouped metric");
        };
        // On the current fact of rows that hold the record serving its
        // stage (the image's own rows), the measure is read on the rows.
        // A pointwise application rebinds the current fact. The enclosing
        // row can still hold a different image or a recovered storage key.
        // Only an explicit receiver supersedes that binding.
        if group.is_some() && receiver.is_none() {
            if let Some(key) = self.rows(rows).symbolic_population.clone() {
                let fact = self.fact_of(&key, rows)?;
                return self.aggregate_at(function, Some(fact), rows, None);
            }
        }
        if receiver.is_none_or(|cell| matches!(cell.result.value, Plan::Set { .. })) {
            if let Some(served) = self.own_served(function, rows)? {
                return Ok(served);
            }
        }
        let reader = match group {
            Some(key) => {
                let stage = StageInput::grouped_cell(function, self.fetch())?;
                self.group_reader(&stage, key, receiver, rows)?
            }
            None => None,
        };
        let fact = match (group, receiver) {
            // `total:at(key)` reads the group of a key value.
            (Some(_), Some(cell)) => Some(match cell.result.value {
                Plan::Metric(_) => self.metric(&cell.formula, &cell.result, rows)?,
                _ => self.fact(cell, rows)?,
            }),
            // The group of the current fact: the recovered fact of the rows,
            // or the value of an image row.
            (Some(_), None) => Some(match self.rows(rows).recovered_key() {
                Some(own) if self.rows(rows).value_binding().is_none() => {
                    self.fact_of(&own, rows)?
                }
                _ => self.fact_of_groups(rows)?,
            }),
            // Without a key the stage is one row.
            (None, _) => None,
        };
        self.aggregate_at(function, fact, rows, reader)
    }

    /// The aggregate `function` of the group whose key is `fact` (the only
    /// group without a key).
    pub(super) fn aggregate_at(
        &mut self,
        function: &CellId,
        fact: Option<Value>,
        rows: RowsId,
        reader: Option<Conjunction>,
    ) -> Result<Value> {
        let (index, position) = self.stage_column(function)?;
        self.check_read(index, &reader)?;
        let physical = self.stage_physical(index, position);
        let column = format!("__value_{}", position + 1);
        let current = self.rows(rows).clone();
        let relation = RelationRef::Cte(self.stages[index].name.clone());
        let lookup = match fact {
            Some(fact) => {
                let group = self.stages[index].group.clone().ok_or_else(|| {
                    crate::CoreError::Internal("a key of groups without a key".into())
                })?;
                if current.image_stage == Some(index) && current.origin.is_some_and(|origin| {
                    self.group_key_reads.get(&(origin, fact.sql.1)) == Some(&index)
                }) {
                    return Ok(Value::plain(current.at(&column, physical, true)));
                }
                let probe = self.lookup_key(&fact, &group)?;
                Lookup::group(relation, probe, "metric_")?
            }
            // A total read from a table of `Unit` is found by its constant
            // key: a table without its row reads null, rows stay.
            None if !self.stages[index].grouped => {
                Lookup::equal(relation, Sql::bool(true), "value", false, "metric_")
            }
            None => Arc::new(Lookup {
                relation,
                kind: LookupKind::Single,
                hint: "metric_",
                present: None,
            }),
        };
        let value = Sql::found(&lookup, &column, physical).typed_nullable(physical, true);
        Ok(self.stage_value(index, value))
    }

    /// The stage of a metric of groups and the position of its column.
    pub(super) fn stage_column(&mut self, function: &CellId) -> Result<(usize, usize)> {
        if let Some(&known) = self.measures.get(function) {
            return Ok(known);
        }
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(plan) = &value.value else {
            return defect("stage of a non-metric");
        };
        let Source::Group { input, group_key } = &plan.source else {
            return defect("metric of groups without a grouped source");
        };
        let input_key = StageInput::grouped_cell(function, self.fetch())?;
        if let Expr::Node(node) = &plan.expression {
            if matches!(node.kind, ExpressionKind::First { .. }) {
                let position = self.first_stage(&formula, input, input_key, node)?;
                self.measures.insert(*function, position);
                return Ok(position);
            }
        }
        let population = input_key.population().to_owned();
        if let Some(position) = self.served_column(function, &input_key, group_key.is_some())? {
            self.measures.insert(*function, position);
            return Ok(position);
        }
        let key = StageKey { input: input_key.clone(), level: self.aggregate_depth(function)? };
        let mut existing = self.stage_indices.get(&key).copied();
        if existing.is_none()
            && self.pending_images.contains_key(&population)
            && !self.reads_earlier_groups(&value.value, &key)?
        {
            existing = self.pending_images.remove(&population);
        }
        let index = match existing {
            Some(index) => index,
            None => {
                let (scope, group, union) =
                    self.stage_input(&formula, input, group_key.as_ref(), false, &input_key)?;
                let name = self.cte_name("aggregate");
                self.stages.push(Stage {
                    scope,
                    group,
                    group_cell: None,
                    identity: None,
                    columns: Vec::new(),
                    column_positions: Default::default(),
                    name,
                    union,
                    input: input_key.clone(),
                    grouped: true,
                    selection: None,
                });
                self.stages.len() - 1
            }
        };
        self.stage_indices.insert(key, index);
        let rows = self.stages[index].scope.rows;
        let rows = self.in_stage(rows, index);
        let aggregated = self.metric(&formula, &value, rows)?.sql;
        let position = (index, self.stage_add(index, aggregated));
        self.measures.insert(*function, position);
        Ok(position)
    }

    /// The column of the measure `function` of a stage whose rows the
    /// decision reads from a table of its image (semantics §5.4.2, item 4):
    /// one stage per serving record (every stage input it serves, whatever
    /// the level of their measures, shares one read of its rows), whose rows
    /// are the recovered facts of the image (its groups, no grouping) keyed
    /// by the image fact (`true` for the one fact of `Unit`), and whose
    /// columns are the stored measures.
    /// Readers find a group by its key as in any stage; a key without a row
    /// reads null. A missed measure reopens demand for the entire stage.
    fn served_column(&mut self, function: &CellId, input: &StageInput, keyed: bool) -> Result<Option<(usize, usize)>> {
        let Some((image, want)) = self.decisions.served_measure(input, function)? else {
            return Ok(None);
        };
        let Some(record) = self.record(&image)? else {
            return defect("a served stage without the record of its image");
        };
        let index = match self.served_stages.get(&image) {
            Some(&index) => index,
            None => {
                let rows = self.recovered_rows(&image)?;
                let group = match keyed {
                    true => self.fact_of(&image, rows)?,
                    false => Value::plain(Sql::bool(true)),
                };
                let name = self.cte_name("aggregate");
                self.stages.push(Stage {
                    scope: Scope::new(rows),
                    group: Some(group),
                    group_cell: None,
                    identity: None,
                    columns: Vec::new(),
                    column_positions: Default::default(),
                    name,
                    union: None,
                    input: input.clone(),
                    grouped: false,
                    selection: None,
                });
                let index = self.stages.len() - 1;
                self.served_stages.insert(image, index);
                index
            }
        };
        let rows = self.stages[index].scope.rows;
        let value = self.record_want(&record, &want, rows)?;
        Ok(Some((index, self.stage_add(index, value.sql))))
    }

    /// An image can supply a measure unless that measure reads the image's
    /// rows (or a previous measure of them). Giving those readers the
    /// still-unbuilt image would make its input depend on its own output.
    fn reads_earlier_groups(&mut self, value: &Plan, group: &StageKey) -> Result<bool> {
        let (StageInput::Group(population), level) = (&group.input, group.level) else {
            return defect("an image measure without a group key");
        };
        let mut pending = Vec::new();
        value.visit_inputs(&mut |input| {
            pending.push(*input);
            Ok(())
        })?;
        let mut seen = std::collections::HashSet::new();
        while let Some(id) = pending.pop() {
            if !seen.insert(id) {
                continue;
            }
            let (formula, value) = self.fetch().read(&id)?;
            let source = match &value.value {
                Plan::Metric(plan) => Some(&plan.source),
                Plan::Set { source, .. } => source.as_ref(),
                _ => None,
            };
            let earlier = match source {
                Some(Source::Group { .. }) if self.aggregate_depth(&id)? < level => {
                    StageInput::grouped_cell(&id, self.fetch())?.population() == population.as_str()
                }
                Some(Source::Image { input, key }) => {
                    StageInput::group(input, Some(key), &formula, self.fetch())?.population() == population.as_str()
                }
                _ => false,
            };
            if earlier {
                return Ok(true);
            }
            value.value.visit_inputs(&mut |input| {
                pending.push(*input);
                Ok(())
            })?;
        }
        Ok(false)
    }

    pub(super) fn aggregate_depth(&mut self, cell: &CellId) -> Result<usize> {
        use crate::semantic_plan::values::{StageDepth, ValueProperty};
        Ok(StageDepth::derive(cell, self.fetch())?.0 as usize)
    }

    fn stage_add(&mut self, index: usize, column: Sql) -> usize {
        let stage = &mut self.stages[index];
        *stage.column_positions.entry(column.clone()).or_insert_with(|| {
            let position = stage.columns.len();
            stage.columns.push(column);
            position
        })
    }

    pub(super) fn stage_physical(&self, index: usize, position: usize) -> PhysicalType {
        self.stages[index].columns[position].physical()
    }

    pub(super) fn stage_name(&self, index: usize) -> String {
        self.stages[index].name.clone()
    }

    pub(super) fn stage_group_physical(&self, index: usize) -> Option<PhysicalType> {
        self.stages[index]
            .group
            .as_ref()
            .map(|group| group.sql.physical())
    }

    /// Whether a requested metric is the image's grouping key, by its
    /// canonical formula term, before any SQL or parameters are produced.
    pub(super) fn is_group_key(&mut self, function: &CellId, rows: RowsId) -> Result<bool> {
        let key = self.rows(rows).image_stage
            .and_then(|index| self.stages[index].group_cell);
        match key {
            Some(key) => Ok(crate::semantic_plan::subject::term(function, self.fetch())?
                == crate::semantic_plan::subject::term(&key, self.fetch())?),
            None => Ok(false),
        }
    }

    /// The fact of rows whose facts are values (groups, an image).
    pub(super) fn fact_of_groups(&mut self, rows: RowsId) -> Result<Value> {
        // image() installs a Value binding; aggregate() handles recovered
        // facts separately.
        let current = self.rows(rows).clone();
        let Some(key) = current
            .bindings
            .iter()
            .find(|(_, binding)| matches!(binding, Binding::Value { .. }))
            .map(|(key, _)| key.clone())
        else {
            return defect("the group of a fact of recovered rows");
        };
        self.fact_of(&key, rows)
    }

    /// The rows a stage groups and the key of its groups: the one select of
    /// the input, or the selects of its parts. A part whose key is always
    /// null has no aggregate group. A full image does retain that fact,
    /// while :image() filters it out explicitly. Several parts meet in a union whose
    /// columns are the values each part gives. The groups of an image are
    /// its rows, so its key is never replaced by the stored key behind it.
    /// When every reader of the stage knows the key it reads only within a
    /// literal set or range (`conditions`), the input is that filter of the
    /// population: an ordinary filter, so a range reaches the table read
    /// and the parts it rules out are not read.
    pub(super) fn stage_input(
        &mut self,
        formula: &CellFormula,
        input: &Source,
        key: Option<&Expr>,
        image: bool,
        stage: &StageInput,
    ) -> Result<(Scope, Option<Value>, Option<Union>)> {
        let recipe = source::resolve(input, formula, self.fetch())?;
        let population = Population { recipe: &recipe, declared: Some(input) };
        self.stage_population(formula, population, key, image, stage)
    }

    fn stage_population(
        &mut self,
        formula: &CellFormula,
        input: Population<'_>,
        key: Option<&Expr>,
        image: bool,
        stage: &StageInput,
    ) -> Result<(Scope, Option<Value>, Option<Union>)> {
        let restricted;
        let declared;
        let input = match self.reader_conditions.get(stage) {
            Some(condition) => {
                self.restricted_inputs += 1;
                restricted = input.recipe.filtered(Expr::Input(condition.predicate))?;
                declared = input.declared.map(|source| super::conditions::restricted_source(source, condition.predicate));
                Population { recipe: &restricted, declared: declared.as_ref() }
            }
            None => input,
        };
        let mut parts = Vec::new();
        let mut empty = None;
        for mut scope in self.population_rows(formula, input, &mut Vec::new())? {
            let group = match key {
                Some(key) => {
                    let group = self.candidate_operand(formula, key, &scope)?;
                    if !image && always_null(&group.sql) {
                        scope.conditions.push(Sql::bool(false));
                        if empty.is_none() {
                            empty = Some((scope, group));
                        }
                        continue;
                    }
                    Some(match image {
                        true => group,
                        false => self.stored_group_key(group, &mut scope),
                    })
                }
                None => None,
            };
            parts.push((scope, group));
        }
        if parts.len() == 1 {
            let (scope, group) = parts.pop().expect("one part");
            return Ok((scope, group, None));
        }
        if parts.is_empty() {
            if let Some((scope, group)) = empty {
                return Ok((scope, Some(group), None));
            }
            return defect("a population without a typed empty scope");
        }
        let name = self.cte_name("parts");
        let alias = self.alias("q");
        let rows = self.add_rows(Rows::new(
            RelationRef::Cte(name.clone()),
            &alias,
            Vec::new(),
        ));
        let (scopes, groups): (Vec<_>, Vec<_>) = parts.into_iter().unzip();
        let mut union = Union {
            name,
            rows,
            parts: scopes,
            groups: groups.into_iter().flatten().collect(),
            columns: Vec::new(),
            column_positions: Default::default(),
        };
        let group = self.union_group(&mut union)?;
        Ok((Scope::new(rows), group, Some(union)))
    }

    /// The group key of a union of parts as its column (none without a key).
    fn union_group(&mut self, union: &mut Union) -> Result<Option<Value>> {
        match union.groups.is_empty() {
            true => Ok(None),
            false => {
                let groups = union.groups.clone();
                self.union_value(union, &groups).map(Some)
            }
        }
    }

    /// The column of a union of parts whose value in each part is `values`:
    /// laid out alike, the facts of several bases carrying their bases.
    fn union_value(&mut self, union: &mut Union, values: &[Value]) -> Result<Value> {
        let (tagged, sqls) = self.union_inputs(values);
        let column = union.column(&self.rows[union.rows], sqls)?;
        let base = match values
            .iter()
            .map(Value::bases)
            .collect::<Vec<_>>()
            .concat()
            .as_slice()
        {
            [base, rest @ ..] if rest.iter().all(|other| other == base) => Some(base.clone()),
            _ => None,
        };
        let layout = self.selection_type(values.iter(), None);
        let value = match (tagged, base) {
            (true, _) => Value::plain(column).with_access(Access::EncodedIdentity),
            (false, Some(base)) => Value::fact(column, Some(base), None),
            (false, None) => Value::plain(column),
        };
        Ok(value.with_type(layout))
    }

    /// The identity of each observation, before grouping. A union must
    /// carry the same typed key (including base tags) as a window lookup.
    fn stage_identity(
        &mut self,
        key: &str,
        rows: RowsId,
        union: Option<&mut Union>,
    ) -> Result<Value> {
        let Some(union) = union else {
            return self.fact_of(key, rows);
        };
        let mut facts = Vec::new();
        for part in &union.parts {
            facts.push(self.fact_of(key, part.rows)?);
        }
        self.union_value(union, &facts)
    }

    /// An unordered floating-point reduction can change after a physical
    /// rewrite of the same observations. Use only a total fact identity.
    /// Otherwise source_columns marks this reduction as order-sensitive.
    fn observation_order(
        &mut self,
        index: usize,
        formula: &CellFormula,
        node: &super::values::Node,
    ) -> Result<Option<Sql>> {
        let ExpressionKind::Aggregate {
            metric_source: Some(Source::Input(input)),
            ..
        } = &node.kind
        else {
            return Ok(None);
        };
        let Some((root, domain)) = super::refresh_reads::observation_root(self.fetch(), *input)?
        else {
            return Ok(None);
        };
        // History contracts fix the same injection on every implementation.
        // A state has a revision in addition to the complete business ID.
        // Current and the key image each enumerate one fact per business ID.
        if let Some(history) = crate::refresh::states::population(root, self.fetch())? {
            // The stable payload is the identity of the bound key fact.
            // No separately named ID projection needs to survive a save.
            let key = history.state_key.unwrap_or(history.cell);
            let fact = self.stage_operand(index, formula, &Expr::Input(key))?;
            let key = self.write_key(&fact)?;
            return Ok(Some(Sql::value(ValueOp::Order { nulls_last: true }, [key])));
        }
        let source = crate::semantic_plan::source::for_cell(&root, self.fetch())?;
        let nominal = super::stored::nominal_domain(&domain)?.is_some();
        let stage = &self.stages[index];
        let input = std::slice::from_ref(&stage.scope);
        let parts = stage
            .union
            .as_ref()
            .map_or(input, |union| union.parts.as_slice());
        let Some(key) = parts
            .first()
            .and_then(|part| self.rows(part.rows).whole.clone())
        else {
            return Ok(None);
        };
        for part in parts {
            let rows = self.rows(part.rows);
            match rows.binding(&key) {
                Some(Binding::Recovered(bound))
                    if rows.identity.is_some()
                        && super::refresh_reads::stable_order(
                            self.attempt,
                            &source,
                            &domain,
                            &bound.record.binding,
                        )? => {}
                // A reference in an image or product may carry a different
                // injection than the one used to pair its observations.
                Some(Binding::Product { fact })
                    if !nominal && !fact.layout.contains_nominal_sort() => {}
                Some(Binding::Value {
                    group: Some(group), ..
                }) if !nominal && !group.layout.contains_nominal_sort() => {}
                _ => return Ok(None),
            }
        }
        let rows = stage.scope.rows;
        let mut union = self.stages[index].union.take();
        let fact = self.stage_identity(&key, rows, union.as_mut());
        self.stages[index].union = union;
        let key = match fact.and_then(|fact| self.write_key(&fact)) {
            Ok(key) => key,
            // A measure can be readable without a recipe for a public
            // observation key. Keep all other planning failures visible.
            Err(super::Failure::NoStorage { .. } | super::Failure::Unsupported(..)) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        Ok(Some(Sql::value(ValueOp::Order { nulls_last: true }, [key])))
    }

    /// Read an operand on the complete stage input, including a union
    /// whose parts can use different physical columns or literal keys.
    fn stage_operand(
        &mut self,
        index: usize,
        formula: &CellFormula,
        metric: &Expr,
    ) -> Result<Value> {
        match self.stages[index]
            .union
            .as_ref()
            .map(|union| union.parts.clone())
        {
            Some(parts) => {
                // The value in a part may read other aggregates of the same
                // stage, which add their own columns to the union.
                let mut values = Vec::new();
                for part in parts {
                    values.push(self.candidate_operand(formula, metric, &part)?);
                }
                let mut union = self.stages[index].union.take().ok_or_else(|| {
                    crate::CoreError::Internal("union of a stage without parts".into())
                })?;
                let value = self.union_value(&mut union, &values);
                self.stages[index].union = Some(union);
                value
            }
            None => {
                // Aggregates evaluate operands on the input population too.
                // WHERE and a CTE boundary cannot guard a checked conversion
                // or arithmetic in their argument.
                let scope = self.stages[index].scope.clone();
                self.candidate_operand(formula, metric, &scope)
            }
        }
    }

    /// Last revision on the exact input of current(). Never inherit a
    /// restriction from a reader of a different image of these keys.
    pub(super) fn last_revisions(
        &mut self,
        formula: &CellFormula,
        input: CellId,
        key: CellId,
        revision: CellId,
    ) -> Result<(RelationRef, Value)> {
        let identity = (input, key, revision);
        if let Some(stage) = self.last_states.get(&identity) {
            return Ok(stage.clone());
        }
        let input = Source::Input(input);
        let by = Expr::Input(key);
        let stage = StageInput::group(&input, Some(&by), formula, self.fetch())?;
        self.check_input(&stage, &None)?;
        let (scope, group, union) = self.stage_input(formula, &input, Some(&by), true, &stage)?;
        let Some(group) = group else {
            return defect("current without a key");
        };
        let name = self.cte_name("last_revision");
        let index = self.stages.len();
        self.stages.push(Stage {
            scope,
            group: Some(group.clone()),
            group_cell: Some(key),
            identity: None,
            columns: Vec::new(),
            column_positions: Default::default(),
            name: name.clone(),
            union,
            input: stage,
            grouped: true,
            selection: None,
        });
        let value = self.stage_operand(index, formula, &Expr::Input(revision))?;
        self.stage_add(index, Sql::call(Call::Max, [value.sql]).group_aggregate());
        let stage = (RelationRef::Cte(name), group);
        self.last_states.insert(identity, stage.clone());
        Ok(stage)
    }

    /// The value of the aggregate node on `rows` (the rows of a stage, or
    /// the union of the parts of its input).
    pub(super) fn aggregated(
        &mut self,
        formula: &CellFormula,
        node: &super::values::Node,
        name: crate::formula::Aggregate,
        metric: &Expr,
        rows: RowsId,
    ) -> Result<Sql> {
        use crate::formula::Aggregate;
        let Some(index) = self.rows(rows).stage else {
            return defect("aggregate without its input stage");
        };
        let value = self.stage_operand(index, formula, metric)?;
        let constructed = value.is_present_product();
        let value = match value.tagged() {
            true => self.tag(&value),
            false => value.sql,
        };
        let physical = value.physical();
        let boolean = node.meta.metric_type == Some(crate::model::StorageKind::Boolean);
        let bool_int = |value| {
            Sql::native_case(
                Some(value),
                [
                    (Sql::bool(true), Sql::int(1)),
                    (Sql::bool(false), Sql::int(0)),
                ],
                None,
            )
        };
        let aggregate = match name {
            Aggregate::Sum if boolean => Sql::call(Call::Sum, [bool_int(value)]),
            Aggregate::Avg | Aggregate::Sum => {
                let value = if name == Aggregate::Avg && physical == PhysicalType::Int {
                    crate::sql::decimal_operand(&value, Some(physical))?
                } else {
                    value
                };
                let order = if value.physical().has_numeric_classes()
                    && self
                        .attempt
                        .independent
                        .is_some_and(|reads| reads.dialect == Dialect::Sqlite)
                {
                    self.observation_order(index, formula, node)?
                } else {
                    None
                };
                let call = Call::aggregate(name);
                match order {
                    Some(order) => Sql::native(NativeOp::OrderedAggregate(call), [value, order]),
                    None => Sql::call(call, [value]),
                }
            }
            Aggregate::Uniq => Sql::value(ValueOp::DistinctCount, [value]),
            Aggregate::Count => {
                // A constructed tuple has a presence marker even when
                // every field is null. Do not retain stages producing its
                // unused fields until physical lowering discovers that.
                let observation = if constructed && !value.row_may_raise() {
                    Sql::int(1)
                } else {
                    value
                };
                Sql::value(ValueOp::Count, [observation])
            }
            Aggregate::Min | Aggregate::Max if boolean => Sql::native_case(
                Some(Sql::call(Call::aggregate(name), [bool_int(value)])),
                [
                    (Sql::int(1), Sql::bool(true)),
                    (Sql::int(0), Sql::bool(false)),
                ],
                None,
            ),
            name => Sql::call(Call::aggregate(name), [value]),
        };
        Ok(aggregate.group_aggregate())
    }

    /// The rows of an image: the stage grouping its input by the key, whose
    /// aggregates of the same input and key are columns of it.
    pub(super) fn image(
        &mut self,
        formula: &CellFormula,
        image: &str,
        input: Population<'_>,
        key: &Expr,
        conditions: &[CellId],
    ) -> Result<Scope> {
        let image = image.to_owned();
        let input_key = StageInput::group_recipe(input.recipe, Some(key))?;
        // The image rows are read by the filters above them (`conditions`):
        // they need only the groups those filters admit.
        if self.reader_conditions.contains_key(&input_key) {
            let mut facts = FilterAssumptions::default();
            for condition in conditions {
                self.evaluator.add_predicate_premises(*condition, &mut facts, &mut self.fetch)?;
            }
            let roles = super::conditions::image_roles(&mut self.evaluator, &mut self.fetch, &image, &facts)?;
            let components = super::conditions::components(self.attempt, &mut self.fetch, key)?;
            let reader = super::conditions::conjunction(&mut self.fetch, &components, roles)?;
            self.check_input(&input_key, &reader)?;
        }
        let grouped = input_key.population().to_owned();
        let (scope, group, union) = self.stage_population(formula, input, Some(key), true, &input_key)?;
        let group =
            group.ok_or_else(|| crate::CoreError::Internal("image without a key".into()))?;
        let name = self.cte_name("image");
        let alias = self.alias("q");
        let mut rows = Rows::new(
            RelationRef::Cte(name.clone()),
            &alias,
            vec![(
                image.clone(),
                Binding::Value {
                    physical: group.sql.physical(),
                    group: Some(std::sync::Arc::new(group.clone())),
                },
            )],
        );
        rows.domain = match group.bases().as_slice() {
            [base] if !group.tagged() => Some(base.clone()),
            _ => None,
        };
        rows.whole = Some(image);
        let index = self.stages.len();
        rows.image_stage = Some(index);
        self.pending_images.entry(grouped).or_insert(index);
        self.stages.push(Stage {
            scope,
            group: Some(group),
            group_cell: match key {
                Expr::Input(cell) => Some(*cell),
                _ => None,
            },
            identity: None,
            columns: Vec::new(),
            column_positions: Default::default(),
            name,
            union,
            input: input_key,
            grouped: true,
            selection: None,
        });
        let rows = self.add_rows(rows);
        Ok(Scope::new(rows))
    }

    /// The window of a node on `rows`: on the rows themselves when they are
    /// every fact of the window's population; otherwise in a stage of that
    /// population, read by a lookup on the fact's identity.
    pub(super) fn windowed(
        &mut self,
        formula: &CellFormula,
        node: &super::values::Node,
        rows: RowsId,
    ) -> Result<Value> {
        let Some(population) = &node.meta.source_type else {
            return defect("window without a population");
        };
        let source = crate::semantic_plan::source::resolve(population, formula, self.fetch())?;
        let current = self.rows(rows).clone();
        let mut depth = 0;
        Expr::Node(Box::new(node.clone())).visit_inputs(&mut |input| {
            depth = depth.max(
                self.aggregate_depth(input)
                    .map_err(|failure| match failure {
                        super::Failure::Error(error) => error,
                        _ => crate::CoreError::Internal("window dependency analysis failed".into()),
                    })?,
            );
            Ok(())
        })?;
        if depth == 0
            && !current.before_window
            && current.stage.is_none()
            && current.whole.as_deref() == Some(source.address())
            && current.part.is_none()
            && !matches!(
                current.binding(source.address()),
                Some(Binding::Projection(_))
            )
        {
            let population_rows = current.branch_start.unwrap_or(rows);
            return self.window(node, &mut |planner, expr| {
                planner.expr(formula, expr, population_rows)
            });
        }
        self.window_stage(formula, node, population, &source, depth, rows)
    }

    /// The window of `node` with operands translated by `operand`.
    fn window(
        &mut self,
        node: &super::values::Node,
        operand: &mut dyn FnMut(&mut Self, &Expr) -> Result<Value>,
    ) -> Result<Value> {
        let ExpressionKind::Window {
            name,
            metric,
            arguments,
            partition_by,
            order_by,
        } = &node.kind
        else {
            return defect("window of another expression");
        };
        let mut args = Vec::new();
        let template = if *name != crate::formula::Window::RowNumber {
            let value = operand(self, metric)?;
            args.push(if value.tagged() {
                self.tag(&value)
            } else {
                value.sql.clone()
            });
            Some(value)
        } else {
            None
        };
        for argument in arguments {
            args.push(operand(self, argument)?.sql);
        }
        // A fact whose partition key is null belongs to no partition and
        // gets null, like a dropped grouping key.
        let mut partition = Vec::new();
        let mut missing = Vec::new();
        for key in partition_by {
            let value = operand(self, key)?;
            let key = self.write_key(&value)?;
            if key.nullable() {
                missing.push(key.clone().is_null(false));
            }
            partition.push(key);
        }
        let mut order = Vec::new();
        for key in order_by {
            order.push(Sql::value(
                ValueOp::Order { nulls_last: true },
                [operand(self, key)?.sql],
            ));
        }
        let window = Sql::value(
            ValueOp::WindowResult,
            [Sql::window(Some(*name), args, partition, order, false)],
        );
        let sql = if missing.is_empty() {
            window
        } else {
            Sql::case(
                [(Sql::predicates(false, false, missing), Sql::null())],
                window,
            )
        };
        Ok(match template {
            Some(value) => super::layout::reshaped(&value, sql),
            None => Value::plain(sql),
        })
    }

    /// A window over all facts of `population` computed in a stage of their
    /// rows (the union of its parts when it has several), keyed by each
    /// fact's identity; a fact reads its value by a lookup on its identity.
    fn window_stage(
        &mut self,
        formula: &CellFormula,
        node: &super::values::Node,
        population: &Source,
        source: &crate::semantic_plan::source::ResolvedSource,
        depth: usize,
        rows: RowsId,
    ) -> Result<Value> {
        let key = source.address();
        // A reader may hold the fact of the input of a filter. The join to
        // the window stage tests membership of the filtered population and
        // returns null for facts absent from it.
        let rows = if self.rows(rows).binding(key).is_some() {
            rows
        } else {
            let Some(binding) = self.holder(source, &mut Vec::new(), rows)? else {
                return defect("a window over a population the rows do not hold");
            };
            self.bind(rows, key, binding)
        };
        let input_key = StageInput::Window(key.to_owned());
        let stage_key = StageKey { input: input_key.clone(), level: depth };
        let index = match self.stage_indices.get(&stage_key).copied() {
            Some(index) => index,
            None => {
                let (scope, _, mut union) = self.stage_input(formula, population, None, false, &input_key)?;
                let identity = self.stage_identity(key, scope.rows, union.as_mut())?;
                let name = self.cte_name("window");
                self.stages.push(Stage {
                    scope,
                    group: None,
                    group_cell: None,
                    identity: Some(identity),
                    columns: Vec::new(),
                    column_positions: Default::default(),
                    name,
                    union,
                    input: input_key.clone(),
                    grouped: true,
                    selection: None,
                });
                let index = self.stages.len() - 1;
                self.stage_indices.insert(stage_key, index);
                index
            }
        };
        if self.reader_conditions.contains_key(&self.stages[index].input) {
            let ExpressionKind::Window { partition_by, .. } = &node.kind else {
                return defect("window of another expression");
            };
            let facts = self.reader_facts(rows)?;
            let reader = super::conditions::partition_reader(self.attempt, &mut self.evaluator, &mut self.fetch, partition_by, &facts)?;
            self.check_read(index, &reader)?;
        }
        // The window on the stage rows: each operand computed in every part.
        let scope = self.stages[index].scope.clone();
        let window = self.window(node, &mut |planner, expr| {
            let parts = planner.stages[index]
                .union
                .as_ref()
                .map(|union| union.parts.clone());
            match parts {
                Some(parts) => {
                    let values = parts
                        .iter()
                        .map(|part| planner.candidate_operand(formula, expr, part))
                        .collect::<Result<Vec<_>>>()?;
                    let mut union = planner.stages[index].union.take().ok_or_else(|| {
                        crate::CoreError::Internal("window without its parts".into())
                    })?;
                    let value = planner.union_value(&mut union, &values);
                    planner.stages[index].union = Some(union);
                    value
                }
                None => planner.candidate_operand(formula, expr, &scope),
            }
        });
        let window = window?;
        let physical = window.sql.physical();
        let position = self.stage_add(index, window.sql.clone());
        // The fact of the current rows, found on its identity.
        let fact = self.fact_of(key, rows)?;
        let identity = self.stages[index]
            .identity
            .clone()
            .ok_or_else(|| crate::CoreError::Internal("window stage without identities".into()))?;
        let probe = self.lookup_key(&fact, &identity)?;
        let relation = RelationRef::Cte(self.stages[index].name.clone());
        let column = format!("__value_{}", position + 1);
        // A restricted stage holds only the partitions its readers need;
        // an inline reader of the whole population never reads it.
        if depth == 0 && self.stages[index].union.is_none()
            && !self.reader_conditions.contains_key(&self.stages[index].input)
        {
            // A direct reader may have translated this same window before a
            // later reader needed its result as input to another row stage.
            // Once the stage exists, the direct reader takes its own row's
            // value too. The identity must be that of the window population.
            let stage_rows = self.stages[index].scope.rows;
            if let Some(origin) = self.rows(stage_rows).origin {
                let own = self.write_key(&identity)?;
                let on_input = Lookup::equal(relation.clone(), own, "__key_1", false, "window_");
                let read = Sql::found(&on_input, &column, physical)
                    .typed_nullable(physical, window.sql.nullable());
                self.window_columns.entry((origin, key.to_owned())).or_default().insert(
                    window.sql.clone(),
                    WindowColumn { stage: self.stages[index].name.clone(), read },
                );
            }
        }
        let lookup = Lookup::equal(
            relation,
            probe,
            "__key_1",
            false,
            "window_",
        );
        Ok(super::layout::reshaped(
            &window,
            Sql::found(&lookup, &column, physical).typed_nullable(physical, true),
        ))
    }

    /// `top`: the `limit` values of the input with the largest totals of
    /// `by` keep their value; any other value is `other`; null stays null.
    pub(super) fn top(
        &mut self,
        formula: &CellFormula,
        node: &super::values::Node,
        rows: RowsId,
    ) -> Result<Value> {
        let ExpressionKind::Top {
            value: ranked,
            by,
            other,
            limit,
            input_source,
        } = &node.kind
        else {
            return defect("top of another expression");
        };
        let Some(source) = input_source else {
            return defect("top without its input");
        };
        // The values and weights of the input, in one select or in the union
        // of its parts' selects, laid out alike with the probe.
        let inputs = self.rows_of(formula, source, &[])?;
        let probe = self.expr(formula, ranked, rows)?;
        let mut values = Vec::new();
        let mut weights = Vec::new();
        for scope in &inputs {
            values.push(self.candidate_operand(formula, ranked, scope)?);
            weights.push(self.candidate_operand(formula, by, scope)?.sql);
        }
        values.push(probe.clone());
        let mut laid = self.union_inputs(&values).1;
        let probe_sql = laid.pop().expect("probe");
        let identity = CteRows::TopInput {
            population: self.population_key(source, formula)?,
            values: inputs.iter().zip(&laid).zip(&weights)
                .map(|((scope, candidate), weight)| (scope.rows, candidate.clone(), weight.clone()))
                .collect(),
        };
        let weighed = weights
            .first()
            .map(Sql::physical)
            .unwrap_or(PhysicalType::Decimal);
        let (scope, candidate, weight) = match inputs.len() {
            1 => {
                let mut scope = inputs.into_iter().next().expect("one select");
                let candidate = laid.pop().expect("candidate");
                scope.conditions.push(candidate.clone().is_null(true));
                (scope, candidate, weights.pop().expect("weight"))
            }
            _ => {
                let mut selects = Vec::new();
                for ((mut scope, candidate), weight) in inputs.into_iter().zip(laid).zip(weights) {
                    scope.conditions.push(candidate.clone().is_null(true));
                    selects.push(self.select(
                        vec![candidate.aliased("__input_1"), weight.aliased("__input_2")],
                        scope,
                    )?);
                }
                let physical = probe_sql.physical();
                let relation = self.row_cte(
                    identity.clone(),
                    &crate::sql::relation::Query::union(selects),
                    "top_input",
                );
                let alias = self.alias("q");
                let rows = self.add_rows(Rows::new(relation, &alias, Vec::new()));
                let candidate = match physical {
                    PhysicalType::Variant => self.rows(rows).logical("__input_1"),
                    physical => self.rows(rows).at("__input_1", physical, true),
                };
                let weight = Sql::column(&alias, "__input_2", weighed, true);
                (Scope::new(rows), candidate, weight)
            }
        };
        let select =
            crate::sql::relation::Select::new(vec![candidate.clone().aliased("__value_1")]);
        let clauses = vec![
            crate::sql::relation::Clause::Group(vec![candidate.clone()]),
            crate::sql::relation::Clause::Order(vec![
                Sql::native(
                    crate::sql::relation::NativeOp::Order {
                        ascending: false,
                        nulls_last: true,
                    },
                    [Sql::call(Call::Sum, [weight])],
                ),
                Sql::value(ValueOp::Order { nulls_last: false }, [candidate]),
            ]),
            crate::sql::relation::Clause::Limit(*limit),
        ];
        let query = self.select_from(select, scope, clauses)?;
        let candidates = self.row_cte(
            CteRows::Top { input: Box::new(identity), limit: *limit }, &query, "top",
        );
        let lookup = Lookup::equal(candidates, probe_sql.clone(), "__value_1", false, "top_");
        let matched = Sql::found(&lookup, "__value_1", probe_sql.physical());
        let other = self.expr(formula, other, rows)?;
        Ok(self.choice(
            vec![
                (matched.is_null(true), probe),
                (probe_sql.is_null(false), Value::null()),
            ],
            other,
        ))
    }

    /// The CTE of every stage: the union of its parts, then the grouped
    /// select with its columns.
    pub(super) fn finish_stages(&mut self, root: &crate::sql::relation::Query) -> Result<()> {
        fn dependencies(query: &crate::sql::relation::Query) -> std::collections::HashSet<String> {
            let mut names = std::collections::HashSet::new();
            query.visit_inputs(&mut |name| {
                names.insert(name.to_owned());
            });
            names
        }
        let scope_query = |scope: &Scope, values: Vec<Sql>| {
            let mut select = crate::sql::relation::Select::new(values);
            select.from = Some(crate::sql::relation::From::plain(
                self.rows(scope.rows).relation.clone(),
            ));
            select.joins = scope.joins.clone();
            select.clauses.push(crate::sql::relation::Clause::Where(
                scope
                    .conditions
                    .iter()
                    .chain(&scope.read_conditions)
                    .chain(&scope.local_read_conditions)
                    .cloned()
                    .collect(),
            ));
            select.query()
        };
        let mut edges = std::collections::HashMap::new();
        for (name, query) in &self.ctes {
            edges.insert(name.clone(), dependencies(query));
        }
        for stage in &self.stages {
            let values = stage
                .columns
                .iter()
                .cloned()
                .chain(stage.group.iter().map(|value| value.sql.clone()))
                .chain(stage.identity.iter().map(|value| value.sql.clone()))
                .collect();
            let mut reads = dependencies(&scope_query(&stage.scope, values));
            if let Some(union) = &stage.union {
                reads.insert(union.name.clone());
                let mut inputs = std::collections::HashSet::new();
                for (index, part) in union.parts.iter().enumerate() {
                    inputs.extend(dependencies(&scope_query(
                        part,
                        union
                            .columns
                            .iter()
                            .map(|values| values[index].clone())
                            .collect(),
                    )));
                }
                edges.insert(union.name.clone(), inputs);
            }
            edges.insert(stage.name.clone(), reads);
        }
        let mut pending = dependencies(root).into_iter().collect::<Vec<_>>();
        let mut used = std::collections::HashSet::new();
        while let Some(name) = pending.pop() {
            if used.insert(name.clone()) {
                if let Some(reads) = edges.get(&name) {
                    pending.extend(reads.iter().cloned());
                }
            }
        }
        for stage in std::mem::take(&mut self.stages) {
            if !used.contains(&stage.name) {
                continue;
            }
            let scope = stage.scope;
            if let Some(union) = stage.union {
                let mut selects = Vec::new();
                for (index, part) in union.parts.into_iter().enumerate() {
                    let mut projection = union
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(position, values)| {
                            values[index]
                                .clone()
                                .aliased(&format!("__input_{}", position + 1))
                        })
                        .collect::<Vec<_>>();
                    if projection.is_empty() {
                        projection.push(Sql::int(1).aliased("__row"));
                    }
                    selects.push(self.select(projection, part)?);
                }
                self.record_cte(union.name, crate::sql::relation::Query::union(selects));
            }
            let group = stage.group.map(|group| self.write_key(&group)).transpose()?;
            let identity = stage.identity.map(|identity| self.write_key(&identity)).transpose()?;
            let mut projection = group
                .iter()
                .map(|group| group.clone().aliased("value"))
                .collect::<Vec<_>>();
            projection.extend(
                identity
                    .iter()
                    .map(|identity| identity.clone().aliased("__key_1")),
            );
            projection.extend(
                stage.columns.iter().enumerate().map(|(index, column)| {
                    column.clone().aliased(&format!("__value_{}", index + 1))
                }),
            );
            if projection.is_empty() {
                projection.push(Sql::int(1).aliased("__row"));
            }
            // Groups by the whole row key of one read are its rows: each
            // group is one row, and an aggregate of one value is that value.
            let single = match &group {
                _ if !stage.grouped => Some(projection.clone()),
                Some(group) if self.groups_rows(group, &scope) => projection
                    .iter()
                    .map(single_row_value)
                    .collect::<Option<Vec<_>>>(),
                _ => None,
            };
            let clauses = match single {
                Some(single) => {
                    projection = single;
                    Vec::new()
                }
                None => group
                    .map(|group| crate::sql::relation::Clause::Group(vec![group]))
                    .into_iter()
                    .collect(),
            };
            let query = self.select_with(projection, scope, clauses)?;
            let query = match stage.selection {
                Some(selection) => self.selected_rows(query, selection),
                None => query,
            };
            self.record_cte(stage.name, query);
        }
        Ok(())
    }
    /// Whether `group` is the whole row key of the one read `scope` selects
    /// from, without joins or lookups: every group is one row of the read.
    fn groups_rows(&self, group: &Sql, scope: &Scope) -> bool {
        let rows = self.rows(scope.rows);
        let (Some(alias), Some(column)) = (rows.alias(), group.as_column()) else {
            return false;
        };
        if !scope.joins.is_empty()
            || column.relation != alias
            || scope.conditions.iter().any(Sql::reads_lookup)
        {
            return false;
        }
        rows.bindings.iter().any(|(_, binding)| match binding {
            Binding::Read { binding } => self
                .reads
                .row_key(binding, &rows.relation)
                .is_some_and(|key| key == [column.name.as_str()]),
            _ => false,
        })
    }

    /// An unrestricted key lookup may group by the probe. Any group that
    /// has no corresponding fact remains inaccessible to readers. Filtered
    /// targets and recovered parts must keep the presence test.
    fn stored_group_key(&self, group: Value, scope: &mut Scope) -> Value {
        let Access::Fact { rows: Some(target), .. } = &group.shape else {
            return group;
        };
        let target = self.rows(*target);
        if target.lookup_filter || target.part.is_some() {
            return group;
        }
        stored_key(group, scope)
    }
}

/// A projected value of a group that is one row: an aggregate that returns
/// its only value (`MIN`, `MAX`, and `SUM` of the same carrier) is that value.
/// Other aggregates (a count, an average) keep the grouping.
fn single_row_value(value: &Sql) -> Option<Sql> {
    use crate::sql::relation::{Call, Expression, NativeOp};
    if value.reads_lookup() || value.contains_window() {
        return None;
    }
    let mut failed = false;
    let single = value.rewrite(&mut |node| {
        let Expression::GroupAggregate(inner) = node.0.as_ref() else {
            return None;
        };
        let stripped = inner.rewrite(&mut |call| match call.0.as_ref() {
            Expression::Native(NativeOp::Call(Call::Min | Call::Max), args) if args.len() == 1 => {
                Some(args[0].clone())
            }
            Expression::Native(
                NativeOp::Call(Call::Sum) | NativeOp::OrderedAggregate(Call::Sum),
                args,
            ) if call.physical() == args[0].physical() => Some(args[0].clone()),
            _ => None,
        });
        failed |= stripped.contains(|expression| {
            matches!(
                expression,
                Expression::Native(
                    NativeOp::Call(Call::Min | Call::Max | Call::Sum | Call::Avg | Call::Count)
                        | NativeOp::OrderedAggregate(_),
                    _
                ) | Expression::Value(ValueOp::Count | ValueOp::DistinctCount, _)
            )
        });
        Some(stripped)
    });
    (!failed).then_some(single)
}

fn stored_key(group: Value, scope: &mut Scope) -> Value {
    use crate::sql::relation::Expression;
    let found = match group.sql.0.as_ref() {
        Expression::Value(ValueOp::Scalar { .. }, parts) => &parts[0],
        _ => &group.sql,
    };
    let Expression::Found(lookup, column) = found.0.as_ref() else {
        return group;
    };
    let LookupKind::Keys { keys, inner: false } = &lookup.kind else {
        return group;
    };
    let [key] = keys.as_slice() else {
        return group;
    };
    if key.column != column.name || key.probe.as_column().is_none() {
        return group;
    }
    let probe = key.probe.clone();
    let replaced = found.clone();
    for condition in &mut scope.conditions {
        *condition = condition.rewrite(&mut |node| (*node == replaced).then(|| probe.clone()));
    }
    super::layout::reshaped(&group, probe)
}

#[test]
fn shared_group_projections() -> std::result::Result<(), crate::CoreError> {
    use crate::interrupt::{WorkCounters, WorkKind::*};
    use crate::semantic_plan::{identity::BuiltinKind, values::{metric_behind, Completed, MetricPlan, MetricType, ScalarAccess, StageDepth, StaticType, ValueProperty}, Type};
    use crate::storage::{Store, CellName, CellInput, NameMetadata, cell_operation::Operation};
    let path = std::env::temp_dir().join(format!("typeql-shared-group-{}-{}.redb",
        std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    let db = Store::open(&path)?;
    let dtype = Type::builtin(BuiltinKind::Number);
    let work = WorkCounters::default();
    let _guard = work.enter();
    eprintln!("Cell={} input={}", std::mem::size_of::<GraphCell>(), std::mem::size_of::<CellInput>());
    let counts = || [StageDepths, MetricOrigins, GroupRecipes, CellAccesses].map(|kind| work.count(kind));
    let save = |label: &str, input: Option<CellId>, expression: Expr, source| {
        db.save_cell(
            CellFormula {
                operation: Operation::fixture(label.into(), Default::default()),
                inputs: input.into_iter().map(CellInput::Cell).collect(),
            },
            Completed::new(
                Plan::Metric(MetricPlan {
                    shape: crate::model::MetricShape::Scalar,
                    source, expression,
                    properties: crate::metric_properties::Properties { nullable: false },
                    unique: false,
                }),
                StaticType::Metric(MetricType { domain: dtype.clone(), result: dtype.clone() }),
            )?,
        )
    };
    let node = |kind| Expr::Node(Box::new(crate::formula::Expression { meta: Default::default(), kind }));
    let body = save("body", None, node(ExpressionKind::Unit {}), Source::Unit)?;
    let mut shared = body;
    for _ in 0..32 {
        shared = save("alias", Some(shared), Expr::Input(shared), Source::Input(shared))?;
    }
    let mut projections = Vec::new();
    for label in ["first", "second"] {
        let publication = save(label, Some(shared), Expr::Input(shared), Source::Input(shared))?;
        let source = Source::Group { input: Box::new(Source::Input(publication)), group_key: None };
        let aggregate = save("sum", Some(publication), node(ExpressionKind::Aggregate {
            name: crate::formula::Aggregate::Sum, metric: Expr::Input(publication),
            group_key: None, metric_source: None,
        }), source)?;
        db.cell_bind("fixtures", label, &CellName {
            cell: aggregate, source: None, metadata: NameMetadata::fixture("fixture", None, None),
        })?;
        projections.push((publication, aggregate));
    }
    assert_eq!(counts(), [0, 0, 2, 0]);
    let run = |db: &Store, (publication, aggregate): (CellId, CellId)| -> std::result::Result<[u64; 4], crate::CoreError> {
        let tmp = Default::default();
        let conditions = Default::default();
        let decisions = Default::default();
        let context = super::Attempt::direct(db);
        let mut planner = super::planner(&context, &tmp, &conditions, &decisions, None)
            .map_err(super::Failure::into_error)?;
        let before = counts();
        for _ in 0..3 {
            assert_eq!(planner.aggregate_depth(&aggregate).map_err(super::Failure::into_error)?, 1);
            assert_eq!(metric_behind(publication, planner.fetch())?, body);
            assert!(matches!(ScalarAccess::derive(&publication, planner.fetch())?, ScalarAccess::Constant));
            StageInput::grouped_cell(&aggregate, planner.fetch())?;
        }
        let after = counts();
        let delta = std::array::from_fn(|i| after[i] - before[i]);
        eprintln!("depth, origin, group, access = {delta:?}");
        Ok(delta)
    };
    // The builder has already resolved both group recipes. Each projection
    // uses a fresh planner. Only the two new cells need depth analysis.
    assert_eq!(run(&db, projections[0])?, [35, 34, 0, 34]);
    assert_eq!(run(&db, projections[0])?, [0; 4]);
    assert_eq!(run(&db, projections[1])?, [2, 1, 0, 1]);

    // A changed formula has its own depth. Its old input is still shared.
    let aggregate = projections[0].1;
    let window = save("lag", Some(aggregate), node(ExpressionKind::Window {
        name: crate::formula::Window::Lag, metric: Expr::Input(aggregate),
        arguments: vec![], partition_by: vec![], order_by: vec![],
    }), Source::Input(aggregate))?;
    {
        let before = work.count(StageDepths);
        assert_eq!(StageDepth::derive(&window, &mut db.fetch())?.0, 2);
        assert_eq!(StageDepth::derive(&aggregate, &mut db.fetch())?.0, 1);
        assert_eq!(work.count(StageDepths) - before, 1);
    }
    db.commit()?;
    drop(db);
    let db = Store::open(&path)?;
    // Reopening reconstructs empty slots, including the source recipes.
    assert_eq!(run(&db, projections[0])?, [35, 34, 1, 34]);
    assert_eq!(run(&db, projections[0])?, [0; 4]);
    assert_eq!(run(&db, projections[1])?, [2, 1, 1, 1]);
    drop(db);
    std::fs::remove_file(path).unwrap();
    Ok(())
}
