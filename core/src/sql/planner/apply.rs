//! Application `receiver.function`: the formula of the function on the
//! receiver's fact. On rows that hold the receiver's facts it is translated
//! on those rows; on a fact found elsewhere, on the rows where it was found
//! or, known only by its identity, on the rows a lookup of that identity
//! finds.
use super::scope::{Binding, HeldRead, RecoveredBinding, RowsId, Scope};
use super::layout::{Access, Value};
use super::{defect, unsupported, Planner, Result};
use crate::semantic_plan::source::{cell_source, ResolvedSource};
use crate::semantic_plan::values::{Source, StaticType, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::Lookup;
use crate::sql::scalar::PhysicalType;
use crate::sql::Sql;
use crate::storage::{CellFormula, CellId, GraphCell};
use std::sync::Arc;

/// The read supplying a value, with evidence of a match for a filtered
/// part. A decoded key (even a constant) identifies the row but need not
/// become NULL when the left join misses it.
struct FieldRows {
    rows: RowsId,
    witness: Option<Sql>,
}

impl FieldRows {
    fn direct(rows: RowsId) -> Self {
        Self { rows, witness: None }
    }

    fn decode(&self, planner: &mut Planner<'_>, cell: &CellId) -> Result<Value> {
        let value = planner.decode(cell, self.rows)?;
        Ok(self.guard(planner, value))
    }

    fn guard(&self, planner: &mut Planner<'_>, value: Value) -> Value {
        let Some(witness) = &self.witness else { return value };
        if value.sql.nulls_with(witness) {
            return value;
        }
        let present = witness.clone().is_null(true);
        let value = super::guard::guarded(value, &present);
        planner.choice(vec![(present, value)], Value::null())
    }
}

/// The planner's records as `materializations::declared_on_subset` asks
/// them.
struct PlannerRecords<'p, 'a>(&'p mut Planner<'a>);

impl super::materializations::SubsetRecords for PlannerRecords<'_, '_> {
    fn recovered(&mut self, key: &str) -> std::result::Result<bool, crate::CoreError> {
        Ok(self.0.attempt.recovery(key)?.is_some())
    }

    fn declared(&mut self, key: &str, function: &CellId, behind: &CellId) -> std::result::Result<Option<String>, crate::CoreError> {
        let record = self.0.record(key).map_err(super::Failure::into_error)?;
        Ok(record.and_then(|record| record.index.declared(function).or(record.index.declared(behind)).map(str::to_owned)))
    }

    fn fetch(&mut self) -> &mut dyn crate::storage::ReadCells {
        &mut self.0.fetch
    }
}

pub(super) struct MetricPart {
    scope: Scope,
    identity: Value,
    name: String,
    columns: Vec<Value>,
    positions: std::collections::HashMap<CellId, usize>,
    /// A reader tests that the part holds a fact: its key is read even when
    /// no metric is.
    tested: bool,
}

impl Planner<'_> {
    /// The stored function already includes the guards on every later
    /// step. The intermediate fact may itself be absent, even when a
    /// recipe for the stored function can return a non-null constant.
    /// choose_continuation excludes nullable cuts that can observe null.
    pub(super) fn apply_continuation(
        &mut self,
        path: super::recoveries::Continuation,
        rows: RowsId,
    ) -> Result<Value> {
        let reading = self.input_rows(path.receiver, rows)?;
        let fact = self.cell(&path.receiver, reading)?;
        let value = self.apply_on_fact(&path.function, &fact, rows)?;
        if !fact.sql.nullable() {
            return Ok(value);
        }
        let present = fact.sql.clone().is_null(true);
        let value = super::guard::guarded(value, &present);
        Ok(self.choice(vec![(present, value)], Value::null()))
    }

    pub(super) fn apply(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        rows: RowsId,
    ) -> Result<Value> {
        let cell = self.fetch().cell(receiver)?;
        let value = &cell.result;
        if !matches!(value.value, Plan::Set { .. }) && self.grouped(function)? {
            // A total over the whole input does not depend on the receiver:
            // a stored one is read on the current rows. Any other group is
            // the receiver's.
            if self.keyless(function)? {
                if let Some(stored) = self.stored_read(function, rows)? {
                    return Ok(stored);
                }
            }
            return self.aggregate(function, Some(&cell), rows);
        }
        match &value.value {
            Plan::Set { .. } => self.apply_on_set(function, &cell, rows),
            Plan::Literal { .. } => {
                let argument = self.cell(receiver, rows)?;
                self.apply_on_fact(function, &argument, rows)
            }
            Plan::Metric(_) => {
                let reading = self.input_rows(*receiver, rows)?;
                let fact = self.cell(receiver, reading)?;
                if let Some(dtype) = crate::recoverability::reference_type(&value.r#type)? {
                    if let Some(value) = self.declared_on_subset(function, &fact, &dtype)? {
                        return Ok(value);
                    }
                }
                self.apply_on_fact(function, &fact, rows)
            }
            _ => defect("application on a value that is neither a set, a metric nor a literal"),
        }
    }

    /// `set.function` on the current fact of `rows`.
    fn apply_on_set(
        &mut self,
        function: &CellId,
        cell: &GraphCell,
        rows: RowsId,
    ) -> Result<Value> {
        let formula = &cell.formula;
        let value = &cell.result;
        let source = cell_source(cell, self.fetch())?
            .ok_or_else(|| crate::CoreError::Internal("set without a population".into()))?;
        let key = source.address();
        let current = self.rows(rows).clone();
        if let Some(Binding::Product { fact }) = current.binding(key) {
            if source.nominal_domain().is_some() && !fact.always_null() {
                return self.apply_on_fact(function, fact, rows);
            }
        }
        if current.binding(key).is_none() {
            // An image enumerates its key's output facts, not the population
            // where the key was evaluated. Apply the selected function to
            // that value, preserving its base/tuple/choice identity.
            if let Some(own) = current
                .whole
                .as_ref()
                .filter(|own| matches!(current.binding(own), Some(Binding::Value { .. })))
            {
                let fact = self.fact_of(own, rows)?;
                return self.apply_on_fact(function, &fact, rows);
            }
            let nominal = source.nominal_domain();
            let membership = match current.part.as_ref().and_then(|part| part.population.as_ref()) {
                Some(part) => part.membership(key, nominal)?,
                None => None,
            };
            if membership == Some(false) {
                return Ok(Value::null());
            }
            // A fact of a base disjoint from the receiver is outside it.
            if let (Some(base), StaticType::Set(dtype)) = (&current.domain, &value.r#type) {
                if dtype.disjoint(&crate::semantic_plan::Type::Base(base.clone()))? {
                    return Ok(Value::null());
                }
            }
            // The facts of a part of a recovered union that lie in a declared
            // set are facts of it: the metric reads the fact.
            if nominal.is_some() && membership == Some(true) {
                if let Some(own) = current.recovered_key() {
                    let fact = self.fact_of(&own, rows)?;
                    return self.apply_on_fact(function, &fact, rows);
                }
            }
            // The rows of a stored history hold the states of each of its
            // branches: a metric of a branch reads the state where it has the
            // label of the branch, and is null on the other states.
            if !self.grouped(function)? {
                if let Some(branch) = self.held_branch(formula.id()?, rows)? {
                    let held = self.bind(rows, key, Binding::Projection(branch.projection));
                    let value = super::guard::guarded(self.cell(function, held)?, &branch.holds);
                    return Ok(self.choice(vec![(branch.holds, value)], Value::null()));
                }
            }
            // Rows recovered for a declared set that contains this one hold
            // its facts among others: the metric reads the fact where it
            // belongs to the set.
            if let (Some(domain), Some(own)) = (source.nominal_domain(), current.recovered_key()) {
                if let Some(inner) = self.recovered_type(&own)? {
                    if domain.subtype(&inner)? && !inner.subtype(domain)? {
                        let fact = self.fact_of(&own, rows)?;
                        return self.apply_on_fact(function, &fact, rows);
                    }
                }
            }
            // The rows of `current()` hold one state for each object. A set
            // of the same keys contains the object and names it by the key.
            if let (Some(_), StaticType::Set(dtype), Some(own)) =
                (&current.domain, &value.r#type, current.whole.as_ref())
            {
                if matches!(current.binding(own), Some(Binding::Projection(_)))
                    && super::stored::nominal_domain(dtype)? == current.domain
                    && super::history::carries_key(&source, self.fetch())?
                {
                    let fact = self.fact_of(own, rows)?;
                    return self.apply_on_fact(function, &fact, rows);
                }
            }
            // A union one of whose members the rows hold, a set that contains
            // their recovered population, or a filter of such a set (where its
            // predicate holds; elsewhere the metric is null).
            let mut predicates = Vec::new();
            if let Some(binding) = self.holder(&source, &mut predicates, rows)? {
                let held = self.bind(rows, key, binding);
                let guarded = if predicates.is_empty() || self.rows(held).pending_population_guard {
                    held
                } else {
                    self.derive(held, super::RowChange::PendingGuard)
                };
                let result = match self.grouped(function)? {
                    true => self.aggregate(function, Some(cell), guarded)?,
                    false => self.cell(function, guarded)?,
                };
                return self.where_holds(formula, &predicates, result, held);
            }
            // A symbolic application has one explicit current population.
            // Read its fact, never an unrelated product retained in the rows.
            if let Some(population) = current
                .symbolic_population
                .as_ref()
                .or(current.whole.as_ref())
            {
                if let Some(Binding::Product { fact }) = current.binding(population) {
                    if nominal.is_some() || membership == Some(true) {
                        return self.apply_on_fact(function, fact, rows);
                    }
                    // A filtered set has no rows of its own here: the metric
                    // is read on the fact where the set contains it.
                    if let (true, Some(_), Plan::Set { source: Some(set), .. }) =
                        (current.symbolic_population.is_some(), source.filter(), &value.value)
                    {
                        let holds = match self.known_membership(formula, fact, &source)? {
                            Some(holds) => holds,
                            None => {
                                let member = Expr::Node(Box::new(crate::formula::Expression {
                                    meta: Default::default(),
                                    kind: crate::formula::ExpressionKind::Field {
                                        plan: set.clone(),
                                        name: crate::model::FACT_IDENTITY.into(),
                                    },
                                }));
                                self.membership(formula, fact, &member, set, rows)?
                            }
                        };
                        let value = super::guard::guarded(self.apply_on_fact(function, fact, rows)?, &holds);
                        return Ok(self.choice(vec![(holds, value)], Value::null()));
                    }
                }
            }
            // An image of facts holds the facts themselves: a metric of its
            // groups reads the group of the current fact.
            if self.grouped(function)? && source.is_image() {
                if let Some(own) = current.recovered_key() {
                    if let Some(served) = self.own_served(function, rows)? {
                        return Ok(served);
                    }
                    let fact = self.fact_of(&own, rows)?;
                    return self.aggregate_at(function, Some(fact), rows, None);
                }
            }
            // The read of another table of the set of the current rows.
            let recovered = current
                .bindings
                .iter()
                .find_map(|(_, binding)| match binding {
                    Binding::Recovered(bound) => bound.read.enumerator().map(|held| (bound.record.clone(), held)),
                    _ => None,
                });
            if let Some((record, held)) = recovered {
                if let Some(index) = self.population_read(&record, held, key)? {
                    let joined = self.joined(held, &record, index, rows)?;
                    let value = self.cell(function, joined.rows)?;
                    return Ok(joined.guard(self, value));
                }
            }
            // On the rows of groups, the metric of the grouped facts that is
            // the key of the groups is the group itself.
            if self.is_group_key(function, rows)? {
                return self.fact_of_groups(rows);
            }
            return unsupported("a metric whose input set is unavailable in this view");
        }
        // A formula stored with the recovered facts (a computed formula, a
        // measure of a stored image) is read, not computed again.
        if let Some(stored) = self.stored_read(function, rows)? {
            return Ok(stored);
        }
        if self.grouped(function)? {
            return self.aggregate(function, Some(cell), rows);
        }
        // Rows whose facts are values (an image of facts) read a metric of
        // another population on the fact they hold.
        if let Some(Binding::Value { .. }) = current.binding(key) {
            if let Some(population) = self.cell_population(function)? {
                if current.binding(&population).is_none() {
                    let fact = self.fact_of_groups(rows)?;
                    return self.apply_on_fact(function, &fact, rows);
                }
            }
        }
        self.cell(function, rows)
    }

    /// `function` on a fact: on the rows where it was found, on each fact of
    /// a choice, or on the rows a lookup of its identity finds.
    pub(super) fn apply_on_fact(
        &mut self,
        function: &CellId,
        fact: &Value,
        rows: RowsId,
    ) -> Result<Value> {
        // The application expression carries the exact domain guard.
        // Within it, evaluate the body on the null fact itself; a test
        // of that argument need not be strict.
        if fact.sql.nullable() {
            let null = crate::semantic_plan::Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Null,
            );
            if let StaticType::Metric(metric) = &self.fetch().cell(function)?.result.r#type {
                if !metric.domain.disjoint(&null)? {
                    let population = crate::semantic_plan::source::for_cell(function, self.fetch())?;
                    let held = self.bind_fact(rows, population.address(), Value::null())?;
                    let absent = self.cell(function, held)?;
                    if fact.always_null() {
                        return Ok(absent);
                    }
                    let present = if metric.domain.subtype(&null)? {
                        Value::null()
                    } else {
                        self.apply_present(function, fact, rows)?
                    };
                    let missing = super::layout::missing(fact, false);
                    let absent = super::guard::guarded(absent, &missing);
                    let present = super::guard::guarded(present, &super::layout::missing(fact, true));
                    return Ok(self.choice(vec![(missing, absent)], present));
                }
            }
        }
        self.apply_present(function, fact, rows)
    }

    fn apply_present(&mut self, function: &CellId, fact: &Value, rows: RowsId) -> Result<Value> {
        if fact.always_null() {
            return Ok(Value::null());
        }
        let cell = self.fetch().cell(function)?;
        let Plan::Metric(plan) = &cell.result.value else {
            return defect("application of a non-metric");
        };
        let Some(source) = cell_source(&cell, self.fetch())? else {
            return defect("metric without a population");
        };
        let population = source.address();
        if source.union_members().is_some() {
            // One binding can supply the entire union, including stored
            // branch tags. Its lookup already found the row for this fact.
            if let Some((found, key)) = fact.held_row() {
                if self.rows(found).binding(population).is_some() {
                    if let Some(value) = self.stored_read(function, found)? {
                        let present = key.clone().is_null(true);
                        let value = super::guard::guarded(value, &present);
                        return Ok(if value.sql.nulls_with(key) {
                            value
                        } else {
                            self.choice(vec![(present, value)], Value::null())
                        });
                    }
                }
            }
            // A pointwise formula may read the held fact. Its actual rows
            // bind just the populations they enumerate; a filtered sibling
            // is never presumed true because the union contains the fact.
            let pointwise = self.aggregate_depth(function)? == 0
                || (self.holds_population(fact, population)
                    && crate::semantic_plan::values::pointwise_field(function, self.fetch())?);
            if pointwise {
                if let Access::Fact { rows: at, .. } = &fact.shape {
                    if let Some(holds) = self.known_membership(&cell.formula, fact, &source)? {
                        if holds == Sql::bool(false) {
                            return Ok(Value::null());
                        }
                        // The presence guard below limits evaluation to this
                        // very lookup hit. Its partition identifies which
                        // physical recipe supplies the key, even for LEFT JOIN.
                        let held = match *at {
                            Some(found) => self.bind_symbolic(found, population, fact.clone()),
                            None => self.bind_fact(rows, population, fact.clone())?,
                        };
                        let result = self.cell(function, held)?;
                        let result = super::guard::guarded(result, &holds);
                        return Ok(self.choice(vec![(holds, result)], Value::null()));
                    }
                }
            }
            // Windows and aggregates retain their declaration population.
            if !matches!(fact.shape, Access::Routes(_)) || !pointwise {
                return self.derived_metric(function, fact, &cell.formula, &plan.source, population);
            }
        }
        match &fact.shape {
            Access::Routes(arms) => {
                let mut results = Vec::new();
                for (when, arm) in arms.arms().iter().cloned() {
                    // An alternative that is no fact (a number among facts)
                    // has no value of the function.
                    let result = match arm.shape {
                        Access::Plain => Value::null(),
                        _ => self.apply_on_fact(function, &arm, rows)?,
                    };
                    results.push((when, result));
                }
                return Ok(self.choice(results, Value::null()));
            }
            // A scalar image contains values, not the declared facts
            // that happen to use those values as their local keys.
            Access::Fact { base: None, rows: Some(at), product: None, .. }
                if self.rows(*at).scalar_image(fact.sql.physical())
                    && source.nominal_domain().is_some_and(|domain| domain.nominal_root().is_some()) =>
            {
                return Ok(Value::null());
            }
            // A fact of a base outside the function's domain gives null.
            Access::Fact {
                base: Some(base), ..
            } => {
                if let StaticType::Metric(metric) = &cell.result.r#type {
                    if metric
                        .domain
                        .disjoint(&crate::semantic_plan::Type::Base(base.clone()))?
                    {
                        return Ok(Value::null());
                    }
                }
            }
            _ => {}
        }
        if let Some(value) = self.batch_field(&cell.formula, fact)? {
            return Ok(value);
        }
        // The rows where the fact was read or found hold the function's
        // population.
        if let Access::Fact {
            rows: Some(found), ..
        } = &fact.shape
        {
            if self.rows(*found).binding(population).is_some() {
                return self.cell(function, *found);
            }
            // A state on the rows of its stored history is a state of a
            // branch where it has the label of the branch: a formula or a
            // property of the branch reads it there, and nothing is looked up.
            if let (
                crate::storage::cell_operation::Operation::Formula { .. }
                | crate::storage::cell_operation::Operation::SourceField { .. },
                Some(crate::storage::CellInput::Cell(domain)),
            ) = (&cell.formula.operation, cell.formula.inputs.first())
            {
                if let Some(branch) = self.held_branch(*domain, *found)? {
                    let held = self.bind(*found, population, Binding::Projection(branch.projection));
                    let holds = Sql::predicates(true, true, [fact.sql.clone().is_null(true), branch.holds]);
                    let value = super::guard::guarded(self.cell(function, held)?, &holds);
                    return Ok(self.choice(vec![(holds, value)], Value::null()));
                }
            }
            // An inverse may have found the fact in a separately stored
            // subset. Its rows bind the subset alone, even when they already
            // supply this declaration of the parent. Keep the lookup's
            // presence test: a recipe need not be strict in its columns.
            if let (Some(domain), Some(key)) = (source.nominal_domain(), self.rows(*found).recovered_key()) {
                if let Some(inner) = self.recovered_type(&key)? {
                    if super::materializations::holds_facts_of(&inner, domain)? {
                        if let Some(value) = self.declared_read(function, *found)? {
                            if self.rows(*found).optional {
                                let present = fact.sql.clone().is_null(true);
                                let value = super::guard::guarded(value, &present);
                                return Ok(self.choice(vec![(present, value)], Value::null()));
                            }
                            return Ok(value);
                        }
                    }
                }
            }
        }
        // A rolled Unit is no fact of a declared base, but a check on
        // Unit itself still has its ordinary Boolean result.
        if fact.is_unit() {
            if let StaticType::Metric(metric) = &cell.result.r#type {
                let unit = crate::semantic_plan::Type::builtin(
                    crate::semantic_plan::identity::BuiltinKind::Unit,
                );
                if !metric.domain.disjoint(&unit)? {
                    let held = self.bind_fact(rows, population, Value::unit())?;
                    return self.cell(function, held);
                }
            }
            return Ok(Value::null());
        }
        // A population without storage of its own (a value type, a union of
        // bases) has no rows to find the fact in: the function reads the fact
        // itself, and its parts find their own rows.
        if self.attempt.recovery(population)?.is_none() {
            if super::history::carries_key(&source, self.fetch())? {
                // A typed fact already belongs to Known. Only enumeration
                // (including an arbitrary inverse) needs incoming histories.
                let fact = self.fact_within(fact, &source)?;
                let held = self.bind_fact(rows, population, fact.clone())?;
                let value = self.cell(function, held)?;
                if fact.sql.nullable() {
                    return Ok(self.choice(vec![(super::layout::missing(&fact, true), value)], Value::null()));
                }
                return Ok(value);
            }
            if source.nominal_domain().is_some() && self.derived_history(&plan.source)? {
                return self.derived_metric(
                    function,
                    fact,
                    &cell.formula,
                    &plan.source,
                    population,
                );
            }
            if source.filter().is_some() {
                // The rows of the fact enumerate a set that filters narrow to
                // the function's population: it is read on those rows where
                // the filters pass, without finding the fact again.
                if let Access::Fact { rows: Some(found), .. } = &fact.shape {
                    if let Some((tests, below)) = self.filters_on_rows(&cell.formula, &source, *found)? {
                        let binding = self.rows(*found).binding(&below).cloned()
                            .ok_or_else(|| crate::CoreError::Internal("rows without their population".into()))?;
                        let held = self.bind(*found, population, binding);
                        let value = self.cell(function, held)?;
                        return Ok(self.choice(vec![(tests, value)], Value::null()));
                    }
                }
                return self.derived_metric(function, fact, &cell.formula, &plan.source, population);
            }
            let fact = self.fact_within(fact, &source)?;
            let held = self.bind_fact(rows, population, fact)?;
            return self.cell(function, held);
        }
        self.derived_metric(function, fact, &cell.formula, &plan.source, population)
    }

    /// A property of a base without a recovery that the record of the stored
    /// subset `dtype` promises, on a fact of the subset (a reference carries
    /// it by its key): read on the subset's rows found by the fact's
    /// identity (`Walk::demand_on_subset` demands it). `None` otherwise.
    fn declared_on_subset(
        &mut self,
        function: &CellId,
        fact: &Value,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<Option<Value>> {
        let Some((population, _)) =
            super::materializations::declared_on_subset(&mut PlannerRecords(self), function, dtype)?
        else {
            return Ok(None);
        };
        let cell = self.fetch().cell(function)?;
        let subset = Source::Nominal { domain: dtype.clone() };
        // Rows where the fact was found that hold the subset read it there.
        if let Access::Fact { rows: Some(found), .. } = &fact.shape {
            if let Some(value) = self.declared_read(function, *found)? {
                return Ok(Some(value));
            }
        }
        Ok(Some(self.derived_metric(function, fact, &cell.formula, &subset, &population)?))
    }

    /// An encoded identity carries its base beside its key. A set of one base
    /// reads the bare key where the identity has that base.
    fn fact_within(&mut self, fact: &Value, source: &ResolvedSource) -> Result<Value> {
        let base = match source.nominal_domain().map(super::stored::nominal_domain).transpose()?.flatten() {
            Some(base) if matches!(fact.shape, Access::EncodedIdentity) => base,
            _ => return Ok(fact.clone()),
        };
        let carrier = match self.read_kind(&crate::semantic_plan::Type::Base(base.clone()))? {
            Some(super::layout::ReadKind::Reference { key, .. }) => key,
            _ => PhysicalType::Variant,
        };
        Ok(self.fact_of_base(fact, &base, carrier))
    }

    /// Whether `fact` is the one the rows enumerate: read on the same row, or
    /// the value or the symbolic fact these rows already stand for.
    fn own_fact(&mut self, fact: &Value, rows: RowsId) -> Result<bool> {
        if let Some(at) = match &fact.shape {
            Access::Fact { rows: Some(at), .. } => Some(*at),
            _ => None,
        } {
            let (at, current) = (self.rows(at), self.rows(rows));
            return Ok(at.relation == current.relation && at.access == current.access);
        }
        let current = self.rows(rows);
        for key in [&current.symbolic_population, &current.whole].into_iter().flatten().cloned().collect::<Vec<_>>() {
            if matches!(self.rows(rows).binding(&key), Some(Binding::Value { .. } | Binding::Product { .. }))
                && self.fact_of(&key, rows)? == *fact
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The rows where `fact` is the current fact of `key`. The bindings of the
    /// rows describe the fact they enumerate. They say nothing about another
    /// fact found through a reference or a role, even one of the same set.
    fn bind_fact(&mut self, rows: RowsId, key: &str, fact: Value) -> Result<RowsId> {
        let same_row = matches!(fact.shape, Access::Fact { rows: Some(at), .. } if at == rows)
            && !self.rows(rows).optional;
        let domain = match &fact.shape {
            Access::Fact { base, .. } => base.clone(),
            _ => None,
        };
        let rows = if same_row {
            rows
        } else if self.own_fact(&fact, rows)? {
            let rows = self.without_part(rows);
            let rows = if self.rows(rows).premises.is_empty() && self.rows(rows).branch_start.is_none() {
                rows
            } else {
                self.derive(rows, super::RowChange::ClearSubject)
            };
            self.derive(rows, super::RowChange::Domain(domain))
        } else {
            self.derive(rows, super::RowChange::Reach(domain))
        };
        Ok(self.bind_symbolic(rows, key, fact))
    }

    fn bind_symbolic(&mut self, rows: RowsId, key: &str, fact: Value) -> RowsId {
        let rows = self.bind(rows, key, Binding::Product { fact });
        if self.rows(rows).symbolic_population.as_deref() == Some(key) {
            return rows;
        }
        self.derive(rows, super::RowChange::Symbolic(key.to_owned()))
    }

    /// The rows of each part of a population that its metrics are read on,
    /// allocated once for the population.
    fn population_parts(&mut self, formula: &CellFormula, source: &Source, population: &str) -> Result<Vec<usize>> {
        if let Some(parts) = self.metric_populations.get(population) {
            return Ok(parts.clone());
        }
        let mut parts = Vec::new();
        for scope in self.rows_of(formula, source, &[])? {
            let identity = self.fact_of(population, scope.rows)?;
            let name = self.cte_name("metric_part");
            parts.push(self.metric_parts.len());
            self.metric_parts.push(MetricPart {
                scope, identity, name, columns: Vec::new(), positions: Default::default(), tested: false,
            });
        }
        self.metric_populations.insert(population.to_owned(), parts.clone());
        Ok(parts)
    }

    /// The lookup of `fact` among the rows of one part by the identity of
    /// its facts, with the witness of a found row. None when the fact never
    /// names a row of the part.
    fn part_lookup(&mut self, part: usize, fact: &Value) -> Result<Option<(Arc<Lookup>, Sql)>> {
        let target = &self.metric_parts[part];
        if !fact.can_name_part(self.rows(target.scope.rows).part.as_deref()) {
            return Ok(None);
        }
        let identity = target.identity.clone();
        if !fact.may_share_fact(&identity) {
            return Ok(None);
        }
        let probe = self.lookup_key(fact, &identity)?;
        if super::layout::always_null(&probe) {
            return Ok(None);
        }
        let relation = crate::sql::relation::RelationRef::Cte(self.metric_parts[part].name.clone());
        let lookup = Lookup::equal(relation, probe, "__key", false, "metric_");
        let present = Sql::found(&lookup, "__key", identity.sql.physical()).is_null(true);
        Ok(Some((lookup, present)))
    }

    /// Whether `fact` is a fact of the population: a row of one of its parts
    /// has its identity. The lookup is the one its metrics are read through,
    /// so the test and the values of one fact are one join.
    pub(super) fn held_by_parts(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        population: &str,
        fact: &Value,
    ) -> Result<Sql> {
        let mut found = Vec::new();
        for part in self.population_parts(formula, source, population)? {
            if let Some((_, present)) = self.part_lookup(part, fact)? {
                self.metric_parts[part].tested = true;
                found.push(present);
            }
        }
        Ok(Sql::predicates(false, true, found))
    }

    /// Read a metric on the rows of each reachable part of its declaration
    /// domain. The parts keep their own keys and share every requested
    /// metric through the same lookup on those keys.
    fn derived_metric(
        &mut self,
        function: &CellId,
        fact: &Value,
        formula: &CellFormula,
        source: &Source,
        population: &str,
    ) -> Result<Value> {
        let mut found = Vec::new();
        for part in self.population_parts(formula, source, population)? {
            let Some((lookup, present)) = self.part_lookup(part, fact)? else { continue };
            let position = match self.metric_parts[part].positions.get(function).copied() {
                Some(position) => position,
                None => {
                    let rows = self.metric_parts[part].scope.rows;
                    let value = self.cell(function, rows)?;
                    let part = &mut self.metric_parts[part];
                    let position = part.columns.len();
                    part.columns.push(value);
                    part.positions.insert(*function, position);
                    position
                }
            };
            let value = &self.metric_parts[part].columns[position];
            let column = format!("__metric_{}", position + 1);
            let read = Sql::found(&lookup, &column, value.sql.physical());
            found.push((present, super::layout::reshaped(value, read)));
        }
        Ok(match found.len() {
            0 => Value::null(),
            1 => found.pop().expect("one part").1,
            _ => self.choice(found, Value::null()),
        })
    }

    pub(super) fn finish_metric_parts(&mut self) -> Result<()> {
        for part in std::mem::take(&mut self.metric_parts) {
            if part.columns.is_empty() && !part.tested { continue; }
            let mut projection = vec![self.write_key(&part.identity)?.aliased("__key")];
            projection.extend(part.columns.into_iter().enumerate().map(|(index, column)| {
                let sql = if column.tagged() { self.tag(&column) } else { column.sql };
                sql.aliased(&format!("__metric_{}", index + 1))
            }));
            let query = self.select(projection, part.scope)?;
            self.record_cte(part.name, query);
        }
        Ok(())
    }

    /// The rows `prototype` reached through `lookup`.
    pub(super) fn found(&mut self, prototype: RowsId, lookup: Arc<Lookup>) -> RowsId {
        self.found_optional(prototype, lookup, true)
    }

    /// The rows `prototype` reached through `lookup`; `optional` where a
    /// fact may have no row.
    pub(super) fn found_optional(
        &mut self,
        prototype: RowsId,
        lookup: Arc<Lookup>,
        optional: bool,
    ) -> RowsId {
        if let Some(known) = self.found_rows.get(&(prototype, lookup.clone(), optional)) {
            return *known;
        }
        let mut rows = self.rows(prototype).clone();
        rows.access = super::scope::Access::Found(lookup.clone());
        rows.optional = optional;
        rows.whole = None;
        let found = self.add_rows(rows);
        self.found_rows.insert((prototype, lookup, optional), found);
        found
    }

    /// How `rows` hold the facts of a set they do not bind: a member of a
    /// union they bind, a recovered part of a declared set, the value facts
    /// of an image, or the input of a filter, whose predicates are added to
    /// `predicates`.
    pub(super) fn holder(
        &mut self,
        source: &ResolvedSource,
        predicates: &mut Vec<Expr>,
        rows: RowsId,
    ) -> Result<Option<Binding>> {
        let current = self.rows(rows).clone();
        // Callers checked the whole population. Follow only the recipes
        // below it, keeping the innermost matching filter as the boundary.
        if let Some((input, predicate)) = source.filter() {
            crate::interrupt::check()?;
            let held = match current.binding(input.address()) {
                Some(binding) => Some(binding.clone()),
                None => self.holder(input, predicates, rows)?,
            };
            if held.is_some() {
                predicates.push(predicate.clone());
            }
            return Ok(held);
        }
        if let Some(domain) = source.nominal_domain() {
            // Rows recovered for a part of the set hold its facts.
            for (bound, binding) in current.bindings.iter() {
                if let Some(inner) = self.recovered_type(bound)? {
                    if super::materializations::holds_facts_of(&inner, domain)? {
                        return Ok(Some(binding.clone()));
                    }
                }
            }
        }
        // A fact of an image or of groups is its value. The application
        // keeps its own membership.
        if source.is_image() || source.is_group() {
            return Ok(current.bindings.iter()
                .find(|(_, binding)| matches!(binding, Binding::Value { .. }))
                .map(|(_, binding)| binding.clone()));
        }
        Ok(source.first_bound_member(
            current.bindings.iter().map(|(key, binding)| (key.as_str(), binding)),
            |key| current.binding(key),
        )?.cloned())
    }

    /// Whether `function` is evaluated on groups of another population.
    pub(super) fn grouped(&mut self, function: &CellId) -> Result<bool> {
        let cell = self.fetch().cell(function)?;
        Ok(matches!(
            &cell.result.value,
            Plan::Metric(plan) if matches!(plan.source, Source::Group { .. })
        ))
    }

    /// Whether `function` is a total over its whole input (groups without a
    /// key): its value does not depend on the fact it is read on.
    fn keyless(&mut self, function: &CellId) -> Result<bool> {
        let cell = self.fetch().cell(function)?;
        Ok(matches!(
            &cell.result.value,
            Plan::Metric(plan) if matches!(plan.source, Source::Group { group_key: None, .. })
        ))
    }

    /// A formula stored in a table of the record the current rows recover
    /// (semantics §5.4.2, items 3 and 4: a computed formula of the set, a
    /// measure of a stored image): its column, from the read the decision
    /// takes it from, unless the decision computes it. The match is the
    /// cell itself through publications on the same population
    /// (`semantic_plan::values::stored_key`), never the same formula read
    /// on another fact or published on a narrower set.
    pub(super) fn stored_read(&mut self, function: &CellId, rows: RowsId) -> Result<Option<Value>> {
        let recovered = self.recovered_bindings(rows);
        if recovered.is_empty() {
            return Ok(None);
        }
        let own = crate::semantic_plan::values::stored_key(*function, self.fetch())?;
        for RecoveredBinding { record, read } in recovered.iter().cloned() {
            let held = read.enumerator();
            use super::materializations::{ValueRead, Want};
            let own = record.index.stored_key(own, self.fetch())?;
            match self.value_read(rows, &record, held, &Want::Cell(own))? {
                ValueRead::Unavailable => continue,
                ValueRead::Compute => return Ok(None),
                ValueRead::Read { index, implementation } => {
                    let Some(held) = held else { return defect("stored read without a row") };
                    let on = self.field_rows(held, &record, index, rows)?;
                    let value = on.decode(self, &implementation)?;
                    return self.applicable_reference(own, rows, value).map(Some);
                }
            }
        }
        Ok(None)
    }

    /// What `want` of `record` is on `rows`, which hold its facts: a
    /// property by its recipe, a stored formula from the read the decision
    /// takes it from (a stage served by the record reads its measures so).
    pub(super) fn record_want(
        &mut self,
        record: &super::materializations::Record,
        want: &super::materializations::Want,
        rows: RowsId,
    ) -> Result<Value> {
        use super::materializations::ValueRead;
        let bound = self.recovered_bindings(rows).iter().find(|bound| {
            bound.record.binding == record.binding && bound.read.enumerator().is_some()
        }).cloned();
        let Some(RecoveredBinding { record, read: HeldRead::Enumerating(held) }) = bound else {
            return defect("a want of a record read on rows that do not hold its read");
        };
        let ValueRead::Read { index, implementation } = self.value_read(rows, &record, Some(held), want)? else {
            return defect("a served measure without its recipe");
        };
        let on = self.field_rows(held, &record, index, rows)?;
        on.decode(self, &implementation)
    }

    /// A measure of a stage served by the record whose facts `rows` hold
    /// (the image's own rows, semantics §5.4.2 item 4): read on them, not
    /// through a second read of the table by the key.
    pub(super) fn own_served(&mut self, function: &CellId, rows: RowsId) -> Result<Option<Value>> {
        if self.decisions.stages.is_empty() {
            return Ok(None);
        }
        let cell = self.fetch().cell(function)?;
        let Plan::Metric(plan) = &cell.result.value else { return Ok(None) };
        let Source::Group { group_key: Some(_), .. } = &plan.source else { return Ok(None) };
        let stage = super::scope::StageInput::grouped_cell(function, self.fetch())?;
        let Some((image, want)) = self.decisions.served_measure(&stage, function)? else { return Ok(None) };
        // Rows that hold a read of the image's record hold its facts.
        let Some(record) = self.record(&image)? else { return Ok(None) };
        if !self.recovered_bindings(rows).iter().any(|bound| bound.record.binding == record.binding && bound.read.enumerator().is_some()) {
            return Ok(None);
        }
        Ok(Some(self.record_want(&record, &want, rows)?))
    }

    /// A property of a wider set read on rows of a stored subset whose
    /// record promises it (`FieldIndex::declared`, as `field` reads it):
    /// its recipe, from the read the decision takes it from.
    fn declared_read(&mut self, function: &CellId, rows: RowsId) -> Result<Option<Value>> {
        let behind = self.metric_behind(*function)?;
        for bound in self.recovered_bindings(rows).iter() {
            let record = &bound.record;
            let Some(name) = record.index.declared(function).or(record.index.declared(&behind)) else {
                continue;
            };
            if let Some((decoded, on)) = self.recorded_field(bound, name, rows)? {
                let declaration = self.fetch().cell(&behind)?;
                let value = self.promised_field(&declaration.formula, &decoded, on)?;
                return self.applicable_reference(behind, rows, value).map(Some);
            }
        }
        Ok(None)
    }

    /// The records whose populations `rows` hold, with the read each rows
    /// hold, once per rows. Joined prototypes never choose a supplier.
    fn recovered_bindings(&self, rows: RowsId) -> Arc<Vec<RecoveredBinding>> {
        let reads = self.rows(rows).bindings.recovered();
        #[cfg(test)]
        crate::interrupt::count_work_units(crate::interrupt::WorkKind::RecoveredRowBindings, reads.len() as u64);
        reads
    }

    /// The implementation of property `name` of a recovered population and
    /// the rows it is read on: the read these rows hold, or the read of the
    /// record the decision takes it from, joined by identity.
    fn recorded_field(
        &mut self,
        bound: &RecoveredBinding,
        name: &str,
        rows: RowsId,
    ) -> Result<Option<(CellId, FieldRows)>> {
        use super::materializations::{ValueRead, Want};
        let record = &bound.record;
        let held = match bound.read {
            HeldRead::Joined(index) => {
                return Ok(self.fixed_field(record, index, name)?.map(|cell| (cell, FieldRows::direct(rows))));
            }
            HeldRead::Enumerating(held) => held,
        };
        let ValueRead::Read { index, implementation } =
            self.value_read(rows, record, Some(held), &Want::Field(name.into()))?
        else {
            return Ok(None);
        };
        let on = self.field_rows(held, record, index, rows)?;
        Ok(Some((implementation, on)))
    }

    /// The metric a cell names: through publications (`Input`) and
    /// applications on the metric's own population, which are the metric
    /// itself. An application on another fact is a different value.
    fn metric_behind(&mut self, start: CellId) -> Result<CellId> {
        Ok(crate::semantic_plan::values::metric_behind(start, self.fetch())?)
    }

    /// The set type of the population recovered under `key`, if any.
    pub(super) fn recovered_type(
        &mut self,
        key: &str,
    ) -> Result<Option<crate::semantic_plan::Type>> {
        let Some((_, recovery)) = self.attempt.recovery(key)? else {
            return Ok(None);
        };
        self.recovery_type(&recovery)
    }

    pub(super) fn set_source(&mut self, cell: &GraphCell) -> Result<Option<ResolvedSource>> {
        if !matches!(cell.result.value, Plan::Set { .. }) {
            return Ok(None);
        }
        Ok(cell_source(cell, self.fetch())?)
    }

    /// The population key of the facts a metric cell is evaluated on.
    pub(super) fn cell_population(&mut self, cell: &CellId) -> Result<Option<String>> {
        let cell = self.fetch().cell(cell)?;
        if !matches!(cell.result.value, Plan::Metric(_)) {
            return Ok(None);
        }
        Ok(cell_source(&cell, self.fetch())?
            .map(|source| source.address().to_owned()))
    }

    /// The population key of the read of a recovery.
    pub(super) fn read_key(
        &mut self,
        population: &crate::storage::bindings::BindingCell,
    ) -> Result<Option<String>> {
        let read = population.cell(self.store)?;
        let cell = self.fetch().cell(&read)?;
        Ok(self.set_source(&cell)?
            .and_then(|source| source.terminal_read().map(|(_, key)| key.to_owned())))
    }

    fn field_rows(
        &mut self,
        held: usize,
        record: &Arc<super::materializations::Record>,
        index: usize,
        rows: RowsId,
    ) -> Result<FieldRows> {
        if index == held {
            return Ok(FieldRows::direct(rows));
        }
        self.joined(held, record, index, rows)
    }

    /// The rows of read `index` of the record of `rows`, joined by
    /// identity: inner when it is a table of the whole set, left otherwise.
    /// The table is read with its row condition (`read_rows`): rows of it
    /// that are not facts never join.
    fn joined(
        &mut self,
        held: usize,
        record: &Arc<super::materializations::Record>,
        index: usize,
        rows: RowsId,
    ) -> Result<FieldRows> {
        let recovery = &record.recovery;
        let current = self.rows(rows).clone();
        let joined = &recovery.reads[index];
        self.joined_reads.entry(rows).or_default().insert(joined.binding.clone());
        let target = recovery.target.cell(self.store)?;
        let key = super::scope::LookupTarget::Joined {
            binding: joined.binding.clone(),
            target,
        };
        // Every fact has a row of a table that stores the whole set. Rows
        // that may be missing (a lookup) keep a left join: an inner join
        // would drop the facts that hold them.
        let inner = joined.kind == crate::storage::bindings::ReadKind::Whole && !current.optional;
        // A part is absent outside its population. An optional table
        // instead evaluates its equations over a row of NULL columns.
        let found = |planner: &mut Self, target, lookup: Arc<Lookup>, name: &str, carrier| {
            let witness = (joined.kind == crate::storage::bindings::ReadKind::Part)
                .then(|| Sql::found(&lookup, name, carrier));
            let rows = planner.found_optional(target, lookup, !inner);
            FieldRows { rows, witness }
        };
        // A fact that is the value of its key (an image) is found by the
        // columns of its projections.
        if current.identity.is_none() {
            let prototype = match self.lookup_targets.get(&key) {
                Some(&known) => known,
                None => {
                    let rows = self.joined_rows(record, index)?;
                    let prototype = self.add_rows(rows);
                    self.lookup_targets.insert(key, prototype);
                    prototype
                }
            };
            // An empty identity with no projections is the empty key of
            // a single fact (RowKeyRule::SingleRow). Its key matches every
            // existing row, including a row whose measures are all NULL.
            if recovery.identity.is_empty() && !recovery.is_fact_value() {
                let (target, marker) = self.present_rows(prototype)?;
                let lookup = Lookup::equal(
                    self.rows(target).relation.clone(), Sql::bool(true), &marker, inner, "q",
                );
                return Ok(found(self, target, lookup, &marker, PhysicalType::Bool));
            }
            let Some(own) = current.recovered_key() else {
                return defect("a join of rows without an identity");
            };
            let probe = self.fact_of(&own, rows)?;
            let Some(target_key) = self.rows(prototype).recovered_key() else {
                return defect("joined rows without their population");
            };
            let stored = self.fact_of(&target_key, prototype)?;
            let (target_rows, stored) = self.keyed(prototype, &stored)?;
            let Some(super::layout::LookupKeys { keys, tests, witness }) =
                super::layout::lookup_keys(self, &stored, &probe)?
            else {
                return defect("joined rows whose key does not match the fact");
            };
            if !tests.is_empty() {
                return defect("a joined fact value whose key needs a type test");
            }
            // A non-null-safe equality cannot match a null key component: a
            // tuple without a nonnullable component matches a row marker.
            let (target_rows, (column, carrier), present) = match witness {
                Some(key) => (target_rows, key, None),
                None => {
                    let (target_rows, marker) = self.present_rows(target_rows)?;
                    (target_rows, (marker.clone(), PhysicalType::Bool), Some(marker))
                }
            };
            let lookup = Lookup::keys(self.rows(target_rows).relation.clone(), keys, "q");
            let lookup = match present {
                Some(marker) => lookup.with_present(marker),
                None => lookup,
            };
            return Ok(found(self, target_rows, lookup, &column, carrier));
        }
        let Some(identity) = current.identity.clone() else {
            return defect("a join of rows without an identity");
        };
        let own = self.identity_recipe(record, held, &identity)?;
        let probe = self.decode(&own, rows)?;
        let theirs = self.identity_recipe(record, index, &recovery.identity)?;
        let prototype = match self.lookup_targets.get(&key) {
            Some(&known) => known,
            None => {
                let rows = self.joined_rows(record, index)?;
                let Some(alias) = rows.alias().map(str::to_owned) else {
                    return defect("a joined table read without an alias");
                };
                let prototype = self.add_rows(rows.clone());
                let column = self.decode(&theirs, prototype)?;
                // The promised identity may be a decoded formula.
                let key_column = self.write_key(&column)?.aliased("__typeql_identity");
                let query = self.select(
                    vec![Sql::all_columns(&alias), key_column],
                    super::scope::Scope::new(prototype),
                )?;
                self.record_target(key, query, rows, "joined")
            }
        };
        let target_identity = self.decode(&theirs, prototype)?;
        let probe = self.lookup_key(&probe, &target_identity)?;
        let carrier = self.write_key(&target_identity)?.physical();
        let lookup = Lookup::equal(
            self.rows(prototype).relation.clone(),
            probe,
            "__typeql_identity",
            inner,
            "q",
        );
        Ok(found(self, prototype, lookup, "__typeql_identity", carrier))
    }

    /// The rows of a joined read of a record: its table with its row
    /// condition, bound to the record's population by the read's recipes.
    fn joined_rows(
        &mut self,
        record: &Arc<super::materializations::Record>,
        index: usize,
    ) -> Result<super::scope::Rows> {
        let recovery = &record.recovery;
        let joined = &recovery.reads[index];
        let mut rows = self.read_rows(&joined.population)?;
        let target = recovery.target.cell(self.store)?;
        let target = self.fetch().cell(&target)?;
        let Some(source) = self.set_source(&target)? else {
            return defect("a joined read of a record without a population");
        };
        rows.bindings.push((
            source.address().to_owned(),
            Binding::Recovered(RecoveredBinding { record: record.clone(), read: HeldRead::Joined(index) }),
        ));
        self.recovered_facts(&mut rows, recovery)?;
        Ok(rows)
    }

    /// Partition-wide recipes cover every arm. A guarded expression can
    /// demand a field on fewer arms. Use only a recipe for the exact table
    /// already held by this arm, never a sibling or a fresh lookup.
    fn part_field(
        &mut self,
        bound: &RecoveredBinding,
        field: &CellId,
        rows: RowsId,
    ) -> Result<Option<CellId>> {
        use crate::storage::bindings::{Contract, ReadKind};
        let parts = &bound.record.recovery.parts;
        if parts.is_empty() {
            return Ok(None);
        }
        let Some(binding) = self.rows(rows).bindings.iter().find_map(|(_, held)| match held {
            Binding::Read { binding } if parts.iter().any(|part| part.binding == *binding) =>
                Some(binding.clone()),
            _ => None,
        }) else { return Ok(None) };
        let Some(physical) = self.store.checked_physical_binding(&binding)? else {
            return Ok(None);
        };
        let Contract::Representation(source) = physical.contract else { return Ok(None) };
        let domain = source.domain.cell(self.store)?;
        let population = crate::semantic_plan::source::for_cell(&domain, self.fetch())?;
        let Some(record) = self.record(population.address())? else { return Ok(None) };
        let Some(column) = record.index.declared(field) else { return Ok(None) };
        let Some(read) = record.recovery.reads.iter().position(|read|
            read.kind == ReadKind::Whole && read.binding == binding
        ) else { return Ok(None) };
        self.fixed_field(&record, read, column)
    }

    /// A field of a population bound to the rows.
    pub(super) fn field(
        &mut self,
        formula: &CellFormula,
        plan: &Source,
        name: &str,
        rows: RowsId,
    ) -> Result<Value> {
        let key = self.population_key(plan, formula)?;
        let current = self.rows(rows).clone();
        // The fact itself of the population.
        if name == crate::model::FACT_IDENTITY && current.binding(&key).is_some() {
            return self.fact_of(&key, rows);
        }
        if let Some(value) = self.history_field(formula, &key, name, rows)? {
            return Ok(value);
        }
        match current.binding(&key).cloned() {
            Some(Binding::Projection(projection)) => self.project_state(&projection, name, rows),
            Some(Binding::Read { binding }) => {
                if let crate::storage::cell_operation::Operation::ImplementationRole {
                    roles, carrier, ..
                } = &formula.operation {
                    // Independent checks keep the original document in the
                    // column. A normal read exposes it beside the typed value.
                    let raw = if self.untrusted.and_then(|u| u.column(&binding, name)).is_some() {
                        self.column(&binding, &current, name)?
                    } else {
                        self.raw_column(&binding, &current, name)?
                    };
                    let storage = self.document_storage(&binding, name);
                    return Ok(Value::plain(crate::sql::document::selector(raw, roles, *carrier, storage)?));
                }
                Ok(Value::plain(self.column(&binding, &current, name)?))
            }
            Some(Binding::Recovered(bound)) => {
                // The read the property is taken from: the one these rows
                // hold, or another read of the record joined by identity.
                // The author's view may rename this declaration, or use its
                // spelling for a different declaration in another namespace.
                let field = formula.id()?;
                if let Some(column) = bound.record.index.declared(&field) {
                    if let Some((decoded, on)) = self.recorded_field(&bound, column, rows)? {
                        let value = self.promised_field(formula, &decoded, on)?;
                        return self.applicable_reference(field, rows, value);
                    }
                }
                if let Some(decoded) = self.part_field(&bound, &field, rows)? {
                    let value = self.promised_field(formula, &decoded, FieldRows::direct(rows))?;
                    return self.applicable_reference(field, rows, value);
                }
                if let Some(value) = self.branch_field(formula, name, rows)? {
                    return Ok(value);
                }
                self.attempt.recoveries.borrow_mut().failed_on(&bound.record.binding);
                Err(super::Failure::NoStorage {
                    message: super::recoveries::storage_message(
                        self.attempt.request.max_lag,
                        &format!("metric {}", crate::semantic_plan::identity::metric_label(name)),
                    ),
                    population: key,
                    definition: None,
                })
            }
            Some(Binding::Value { .. }) => defect("a field of a fact that is a value"),
            Some(Binding::Product { fact }) => {
                // A state of a branch of a history that the rows know by
                // its identity alone: its declared property is the property
                // of the stored history on that state.
                if let Some(value) = self.state_field(formula, name, &fact, rows)? {
                    return Ok(value);
                }
                defect("a field of a product other than its roles")
            }
            None => {
                // A field declared on a wider population, read on rows whose
                // recovery decodes this very field (a stored subset).
                let field = formula.id()?;
                for bound in self.recovered_bindings(rows).iter() {
                    let Some(column) = bound.record.index.declared(&field) else {
                        continue;
                    };
                    if let Some((decoded, on)) = self.recorded_field(bound, column, rows)? {
                        let value = on.decode(self, &decoded)?;
                        let value = self.within_promised(formula, value)?;
                        return self.applicable_reference(field, rows, value);
                    }
                }
                if let Some(value) = self.branch_field(formula, name, rows)? {
                    return Ok(value);
                }
                // A property of the fact these rows were reached for, declared
                // on another set that holds it.
                if let Some(symbolic) = &current.symbolic_population {
                    if let Some(Binding::Product { fact }) = current.binding(symbolic) {
                        return self.apply_on_fact(&field, fact, rows);
                    }
                }
                let read = self
                    .recovered_bindings(rows)
                    .iter()
                    .map(|bound| bound.record.binding.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                self.attempt.recoveries.borrow_mut().failed_on(&read);
                unsupported(format!("property {name}, which is not stored for this set"))
            }
        }
    }

    pub(super) fn batch_component(
        &mut self,
        bound: &RecoveredBinding,
        column: &str,
        rows: RowsId,
    ) -> Result<Value> {
        let Some((decoded, on)) = self.recorded_field(bound, column, rows)? else {
            return unsupported(format!("missing history binding for {column}"));
        };
        on.decode(self, &decoded)
    }

    /// A recovered property read on `rows`: a reference into a filtered
    /// subset checks the subset on the found fact (rule 4), from whichever
    /// read of the record the property comes.
    fn promised_field(&mut self, formula: &CellFormula, decoded: &CellId, on: FieldRows) -> Result<Value> {
        let population = self.cell_population(decoded)?;
        let value = on.decode(self, decoded)?;
        if population.is_none_or(|population| self.rows(on.rows).binding(&population).is_some()) {
            return self.within_promised(formula, value);
        }
        Ok(value)
    }

    /// A reference declared into a filtered subset and recovered by the
    /// lookup of its wider base: a found fact outside the subset gives null
    /// (semantics §5.4.1, rule 4). The subset's condition is evaluated on the
    /// found fact.
    fn within_promised(&mut self, formula: &CellFormula, value: Value) -> Result<Value> {
        use crate::storage::cell_operation::Operation;
        let (Operation::SourceField { .. }, Some(crate::storage::CellInput::Cell(set))) =
            (&formula.operation, formula.inputs.get(1))
        else {
            return Ok(value);
        };
        // With no subset restriction the original routes remain intact,
        // including a shared physical row of a nominal union.
        let set = self.fetch().cell(set)?;
        let Some(source) = self.set_source(&set)? else { return Ok(value) };
        let Some(predicate) = source.nullable_filter_predicate()? else { return Ok(value) };
        // A lookup's row-presence guard is a choice even for one base.
        // Validate the promised subset on each found fact before restoring
        // that guard; the choice must not bypass rule 4's membership check.
        if let Access::Routes(arms) = &value.shape {
            let mut checked = Vec::new();
            for (when, arm) in arms.arms().iter().cloned() {
                checked.push((when, self.within_promised(formula, arm)?));
            }
            return Ok(self.choice(checked, Value::null()));
        }
        let Access::Fact {
            rows: Some(found), ..
        } = value.shape
        else {
            return Ok(value);
        };
        let holds = self.expr(&set.formula, predicate, found)?.sql;
        let holds = Sql::native(
            crate::sql::relation::NativeOp::Coalesce,
            [holds, Sql::bool(false)],
        );
        let value = super::guard::guarded(value, &holds);
        Ok(self.choice(vec![(holds, value)], Value::null()))
    }

    /// Whether `expr` is the fact itself of its population.
    pub(super) fn fact_identity(&mut self, formula: &CellFormula, expr: &Expr) -> Result<bool> {
        Ok(matches!(
            self.resolved(formula, expr)?.1,
            Expr::Node(node) if matches!(&node.kind, crate::formula::ExpressionKind::Field { name, .. } if name == crate::model::FACT_IDENTITY)
        ))
    }
}


#[test]
fn prepared_metric_and_read_keys_reuse_source_recipes() -> std::result::Result<(), crate::CoreError> {
    use crate::interrupt::{WorkCounters, WorkKind};
    use crate::semantic_plan::{
        identity::BuiltinKind,
        values::{Completed, MetricPlan, MetricType, SetPlan},
        Type,
    };
    use crate::storage::{cell_operation::Operation, NameOwner};

    let store = crate::context::current().store.clone();
    let dtype = Type::builtin(BuiltinKind::Number);
    let literal = Expr::Node(Box::new(crate::formula::Expression {
        meta: Default::default(),
        kind: crate::formula::ExpressionKind::Literal { value: true.into() },
    }));
    let metric = store.save_cell(
        CellFormula { operation: Operation::Formula { unique: false }, inputs: vec![] },
        Completed::new(
            Plan::Metric(MetricPlan {
                shape: crate::model::MetricShape::Scalar,
                source: Source::Nominal { domain: dtype.clone() },
                expression: literal.clone(),
                properties: crate::metric_properties::Properties { nullable: false },
                unique: false,
            }),
            StaticType::Metric(MetricType {
                domain: dtype.clone(),
                result: Type::builtin(BuiltinKind::Bool),
            }),
        )?,
    )?;
    let read = Source::Read { binding: "events".into() };
    let expected_key = read.population_key()?;
    let filtered = store.save_cell(
        CellFormula { operation: Operation::ImplementationRead("events".into()), inputs: vec![] },
        Completed::new(
            Plan::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: Some(Source::Filter { input: Box::new(read), predicate: literal, proof: None }),
            },
            StaticType::Set(dtype),
        )?,
    )?;
    let slot = store.physical_input("events", "read", filtered, NameOwner::from_module("events"))?;
    let temporary = Default::default();
    let conditions = Default::default();
    let decisions = Default::default();
    let context = super::Attempt::direct(&store);
    let mut planner = super::planner(&context, &temporary, &conditions, &decisions, None)
        .map_err(super::Failure::into_error)?;
    let work = WorkCounters::default();
    let _guard = work.enter();
    let result = planner.apply_on_fact(&metric, &Value::null(), 0).map_err(super::Failure::into_error)?;
    assert!(result.always_null());
    let applied = work.count(WorkKind::SourceRecipes);
    let key = planner.read_key(&slot).map_err(super::Failure::into_error)?;
    assert_eq!(key, Some(expected_key));
    let keyed = work.count(WorkKind::SourceRecipes) - applied;
    assert_eq!((applied, keyed), (0, 0));
    Ok(())
}

#[test]
fn shared_union_fact_keeps_the_first_bound_member_even_if_null() -> std::result::Result<(), crate::CoreError> {
    use crate::interrupt::{WorkCounters, WorkKind};
    use crate::semantic_plan::{identity::BuiltinKind, values::{Completed, SetPlan}, Type};
    use crate::storage::cell_operation::Operation;
    use crate::sql::relation::RelationRef;

    let store = crate::context::current().store.clone();
    let temporary = Default::default();
    let conditions = Default::default();
    let decisions = Default::default();
    let context = super::Attempt::direct(&store);
    let mut planner = super::planner(&context, &temporary, &conditions, &decisions, None)
        .map_err(super::Failure::into_error)?;
    let dtype = Type::builtin(BuiltinKind::Number);
    let mut counts = Vec::new();
    for size in [4, 8, 16] {
        let members = (0..size).rev().map(|i| Source::Read { binding: format!("table{i:02}") }).collect();
        let source = Source::Union(members);
        let id = store.save_cell(
            CellFormula {
                operation: Operation::fixture(format!("union-{size}"), Default::default()),
                inputs: vec![],
            },
            Completed::new(
                Plan::Set { plan: SetPlan::Static(dtype.clone()), source: Some(source) },
                StaticType::Set(dtype.clone()),
            )?,
        )?;
        let first = Source::Read { binding: "table00".into() }.population_key()?;
        let last = Source::Read { binding: format!("table{:02}", size - 1) }.population_key()?;
        let work = WorkCounters::default();
        let _guard = work.enter();
        for overlap in [false, true] {
            let mut bindings = vec![(last.clone(), Binding::Product { fact: Value::plain(Sql::int(42)) })];
            if overlap {
                bindings.push((first.clone(), Binding::Product { fact: Value::null() }));
            }
            let rows = planner.add_rows(super::scope::Rows::new(RelationRef::Cte("part".into()), "p", bindings));
            for _ in 0..2 {
                let value = planner.cell(&id, rows).map_err(super::Failure::into_error)?;
                assert_eq!(value.always_null(), overlap);
                if !overlap {
                    assert!(value.sql == Sql::int(42));
                }
            }
        }
        counts.push(work.count(WorkKind::SourceRecipes));
    }
    assert_eq!(counts, [0; 3]);
    Ok(())
}

#[test]
fn part_application_uses_the_fact_domain_not_a_discriminator_value() -> std::result::Result<(), crate::CoreError> {
    use crate::semantic_plan::{
        evaluation::PartPopulation,
        identity::BuiltinKind,
        values::{Completed, SetPlan},
        Type,
    };
    use crate::sql::relation::RelationRef;
    use crate::storage::cell_operation::Operation;
    use super::scope::{Part, Rows};

    let store = crate::context::current().store.clone();
    let temporary = Default::default();
    let conditions = Default::default();
    let decisions = Default::default();
    let context = super::Attempt::direct(&store);
    let mut planner = super::planner(&context, &temporary, &conditions, &decisions, None)
        .map_err(super::Failure::into_error)?;
    let number = Type::builtin(BuiltinKind::Number);
    let string = Type::builtin(BuiltinKind::String);
    let id = store.save_cell(
        CellFormula { operation: Operation::fixture("nominal-number".into(), Default::default()), inputs: vec![] },
        Completed::new(
            Plan::Set {
                plan: SetPlan::Static(number.clone()),
                source: Some(Source::Nominal { domain: number.clone() }),
            },
            StaticType::Set(number.clone()),
        )?,
    )?;
    let cell = store.require_cell(&id)?;
    let tag = crate::semantic_plan::subject::Term::Leaf(CellId::digest(b"tag"));
    let population = PartPopulation {
        included: "strings".into(), parents: vec!["whole".into()],
        domain: Some(string), excluded: Vec::new(),
    };
    for facts in [vec![(tag, number.literal(&1.into())?)], Vec::new()] {
        // There is no physical read for this metric on a disjoint part.
        // The planner must decide Null before probing any recovered field.
        let mut rows = Rows::new(RelationRef::Cte("part".into()), "p", vec![
            ("strings".into(), Binding::Recovered(RecoveredBinding {
                record: super::materializations::Record::fixture(),
                read: HeldRead::Enumerating(0),
            })),
        ]);
        rows.part = Some(Arc::new(Part { facts, population: Some(population.clone()) }));
        let rows = planner.add_rows(rows);
        let value = planner.apply_on_set(&CellId::digest(b"unavailable"), &cell, rows)
            .map_err(super::Failure::into_error)?;
        assert!(value.always_null());
    }
    Ok(())
}
