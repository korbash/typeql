//! Application `receiver.function`: the formula of the function on the
//! receiver's fact. On rows that hold the receiver's facts it is translated
//! on those rows; on a fact found elsewhere, on the rows where it was found
//! or, known only by its identity, on the rows a lookup of that identity
//! finds.
use super::scope::{Binding, RowsId, Scope};
use super::layout::{Access, Value};
use super::{defect, unsupported, Planner, Result};
use crate::semantic_plan::domains::Domain;
use crate::semantic_plan::values::{Source, StaticType, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::Lookup;
use crate::sql::Sql;
use crate::storage::{CellFormula, CellId};
use std::sync::Arc;

pub(super) struct MetricPart {
    scope: Scope,
    identity: Value,
    name: String,
    columns: Vec<Value>,
    positions: std::collections::HashMap<CellId, usize>,
}

impl Planner<'_> {
    pub(super) fn apply(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        rows: RowsId,
    ) -> Result<Value> {
        let (formula, value) = self.fetch().read(receiver)?;
        if !matches!(value.value, Plan::Set { .. }) && self.grouped(function)? {
            // A total over the whole input does not depend on the receiver:
            // a stored one is read on the current rows. Any other group is
            // the receiver's.
            if self.keyless(function)? {
                if let Some(stored) = self.stored_metric(function, rows)? {
                    return Ok(stored);
                }
            }
            return self.aggregate(function, Some((&formula, &value)), rows);
        }
        match &value.value {
            Plan::Set { .. } => self.apply_on_set(function, &formula, &value, rows),
            Plan::Metric(_) => {
                let reading = self.input_rows(*receiver, rows)?;
                let fact = self.cell(receiver, reading)?;
                self.apply_on_fact(function, &fact, rows)
            }
            _ => defect("application on a value that is neither a set nor a metric"),
        }
    }

    /// `set.function` on the current fact of `rows`.
    fn apply_on_set(
        &mut self,
        function: &CellId,
        formula: &CellFormula,
        value: &crate::semantic_plan::values::Completed,
        rows: RowsId,
    ) -> Result<Value> {
        let source = crate::semantic_plan::values::population_of(value.value.clone())
            .ok_or_else(|| crate::CoreError::Internal("set without a population".into()))?;
        let key = self.population_key(&source, formula)?;
        let current = self.rows(rows).clone();
        if let Some(Binding::Product { fact }) = current.binding(&key) {
            let resolved =
                crate::semantic_plan::values::resolve_source(&source, formula, self.fetch())?;
            if matches!(resolved, Source::Nominal { .. }) {
                return self.apply_on_fact(function, fact, rows);
            }
        }
        if current.binding(&key).is_none() {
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
            // The facts of a part are outside the other parts.
            if current
                .part
                .as_ref()
                .and_then(|part| part.population.as_ref())
                .is_some_and(|population| population.excluded.contains(&key))
            {
                return Ok(Value::null());
            }
            // A fact of a base disjoint from the receiver is outside it.
            if let (Some(base), StaticType::Set(dtype)) = (&current.domain, &value.r#type) {
                if dtype.disjoint(&crate::semantic_plan::Type::Base(base.clone()))? {
                    return Ok(Value::null());
                }
            }
            let resolved =
                crate::semantic_plan::values::resolve_source(&source, formula, self.fetch())?;
            // The facts of a part of a recovered union that lie in a declared
            // set are facts of it: the metric reads the fact.
            if let (Some(part), Source::Nominal { domain }) = (current.part.clone(), &resolved) {
                let inside = match part.population.as_ref().and_then(|population| population.contains(&key)) {
                    Some(inside) => inside,
                    None => match part.facts.as_slice() {
                        [(_, facts)] => facts.subtype(domain)?,
                        _ => false,
                    },
                };
                if let (true, Some(own)) = (inside, current.recovered_key()) {
                    let fact = self.fact_of(&own, rows)?;
                    return self.apply_on_fact(function, &fact, rows);
                }
            }
            // Rows recovered for a declared set that contains this one hold
            // its facts among others: the metric reads the fact where it
            // belongs to the set.
            if let (Source::Nominal { domain }, Some(own)) = (&resolved, current.recovered_key()) {
                if let Some(inner) = self.recovered_type(&own)? {
                    if domain.subtype(&inner)? && !inner.subtype(domain)? {
                        let fact = self.fact_of(&own, rows)?;
                        return self.apply_on_fact(function, &fact, rows);
                    }
                }
            }
            // A union one of whose members the rows hold, a set that contains
            // their recovered population, or a filter of such a set (where its
            // predicate holds; elsewhere the metric is null).
            let mut predicates = Vec::new();
            if let Some(binding) = self.holder(&resolved, formula, &mut predicates, rows)? {
                let held = self.bind(rows, &key, binding);
                let guarded = if predicates.is_empty() || self.rows(held).pending_population_guard {
                    held
                } else {
                    self.derive(held, "pending population guard".into(), |rows| {
                        rows.pending_population_guard = true;
                    })
                };
                let result = match self.grouped(function)? {
                    true => self.aggregate(function, Some((formula, value)), guarded)?,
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
                    if matches!(resolved, Source::Nominal { .. })
                        || current
                            .part
                            .as_ref()
                            .and_then(|part| part.population.as_ref())
                            .is_some_and(|population| population.contains(&key) == Some(true))
                    {
                        return self.apply_on_fact(function, fact, rows);
                    }
                }
            }
            // An image of facts holds the facts themselves: a metric of its
            // groups reads the group of the current fact.
            if self.grouped(function)? && matches!(resolved, Source::Image { .. }) {
                if let Some(own) = current.recovered_key() {
                    let fact = self.fact_of(&own, rows)?;
                    return self.aggregate_at(function, Some(fact), rows, None);
                }
            }
            // The read of another table of the set of the current rows.
            let recovered = current
                .bindings
                .iter()
                .find_map(|(_, binding)| match binding {
                    Binding::Recovered { fields, joins } => Some((fields.clone(), joins.clone())),
                    _ => None,
                });
            if let Some((fields, joins)) = recovered {
                for joined in joins.iter() {
                    if self.read_key(joined)?.as_deref() == Some(key.as_str()) {
                        let joined = self.joined(&fields, joined, rows)?;
                        return self.cell(function, joined);
                    }
                }
            }
            // On the rows of groups, the metric of the grouped facts that is
            // the key of the groups is the group itself.
            if self.is_group_key(function, rows)? {
                return self.fact_of_groups(rows);
            }
            return unsupported("a metric whose input set is unavailable in this view");
        }
        // A metric of groups stored with the recovered facts (a stored image)
        // is read, not computed again.
        if !current.fact_value.is_empty() || self.grouped(function)? {
            if let Some(stored) = self.stored_metric(function, rows)? {
                return Ok(stored);
            }
        }
        if self.grouped(function)? {
            return self.aggregate(function, Some((formula, value)), rows);
        }
        // Rows whose facts are values (an image of facts) read a metric of
        // another population on the fact they hold.
        if let Some(Binding::Value { .. }) = current.binding(&key) {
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
        let (function_formula, function_value) = self.fetch().read(function)?;
        if let Plan::Metric(plan) = &function_value.value {
            let source = crate::semantic_plan::values::resolve_source(
                &plan.source,
                &function_formula,
                self.fetch(),
            )?;
            if let Source::Union(members) = &source {
                // A pointwise formula on a union of whole nominal populations
                // can read a known fact directly. Its domain still guards null
                // and facts outside the union. Windows and aggregates retain
                // their declaration population's relation.
                if let Access::Fact {
                    base: Some(base), ..
                } = &fact.shape
                {
                    let dtype = crate::semantic_plan::Type::Base(base.clone());
                    let mut keys = Vec::new();
                    let mut inside = false;
                    let mut nominal = true;
                    for member in members {
                        match member {
                            Source::Nominal { domain } => {
                                inside |= dtype.subtype(domain)?;
                                keys.push(self.population_key(member, &function_formula)?);
                            }
                            _ => nominal = false,
                        }
                    }
                    if nominal && inside && self.aggregate_depth(function)? == 0 {
                        let key = self.population_key(&plan.source, &function_formula)?;
                        let mut held = self.bind_fact(rows, &key, fact.clone());
                        // Bind each constituent explicitly on this fact. Nested
                        // applications replace their own bindings, so no search
                        // through unrelated product/union facts is needed.
                        for member in keys {
                            held =
                                self.bind(held, &member, Binding::Product { fact: fact.clone() });
                        }
                        let result = self.cell(function, held)?;
                        return Ok(self.choice(
                            vec![(fact.sql.clone().is_null(true), result)],
                            Value::null(),
                        ));
                    }
                }
                // One relation and one lookup for the entire union reference,
                // rather than a separate relation/lookup for each alternative.
                if !matches!(fact.shape, Access::Routes(_)) || self.aggregate_depth(function)? > 0 {
                    return self.derived_metric(function, fact, &function_formula, &plan.source);
                }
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
            // A fact of a base outside the function's domain gives null.
            Access::Fact {
                base: Some(base), ..
            } => {
                if let StaticType::Metric(metric) = self.fetch().read(function)?.1.r#type {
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
        let population = self
            .cell_population(function)?
            .ok_or_else(|| crate::CoreError::Internal("application of a non-metric".into()))?;
        // The rows where the fact was read or found hold the function's
        // population.
        if let Access::Fact {
            rows: Some(found), ..
        } = &fact.shape
        {
            if self.rows(*found).binding(&population).is_some() {
                return self.cell(function, *found);
            }
        }
        // Unit (a rolled cube role) is no fact of a declared base.
        if fact.always_null() || fact.is_unit() {
            return Ok(Value::null());
        }
        // A population without storage of its own (a value type, a union of
        // bases) has no rows to find the fact in: the function reads the fact
        // itself, and its parts find their own rows.
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(plan) = &value.value else {
            return defect("application of a non-metric");
        };
        let key = self.population_key(&plan.source, &formula)?;
        if self.store.selected_recovery(&key)?.is_none() {
            let source =
                crate::semantic_plan::values::resolve_source(&plan.source, &formula, self.fetch())?;
            if matches!(source, Source::Union(_) | Source::Filter { .. }) {
                // The rows of the fact enumerate a set that filters narrow to
                // the function's population: it is read on those rows where
                // the filters pass, without finding the fact again.
                if let Access::Fact { rows: Some(found), .. } = &fact.shape {
                    if let Some((tests, below)) = self.filters_on_rows(&formula, &plan.source, *found)? {
                        let binding = self.rows(*found).binding(&below).cloned()
                            .ok_or_else(|| crate::CoreError::Internal("rows without their population".into()))?;
                        let held = self.bind(*found, &population, binding);
                        let value = self.cell(function, held)?;
                        return Ok(self.choice(vec![(tests, value)], Value::null()));
                    }
                }
                return self.derived_metric(function, fact, &formula, &plan.source);
            }
            let held = self.bind_fact(rows, &key, fact.clone());
            return self.cell(function, held);
        }
        self.derived_metric(function, fact, &formula, &plan.source)
    }

    /// Read a metric whose value already travels with the reference as its
    /// storage key, including null for an absent reference.
    pub(super) fn carried_metric(
        &mut self,
        function: &CellId,
        fact: &Value,
        dtype: &crate::semantic_plan::Type,
    ) -> Result<Option<Value>> {
        if let Some(base) = super::stored::nominal_domain(dtype)? {
            if let Some((key, result)) = self.reference_key_metric(dtype)? {
                let same = *function == key
                    || (self.metric_behind(*function)? == self.metric_behind(key)?
                        && match Domain::metric_cell(function, &mut self.fetch)? {
                            Some(domain) => domain.covers(&Domain::typed(dtype.clone()))?,
                            None => false,
                        });
                if same {
                    use crate::sql::{relation::ValueOp, scalar, scalar::PhysicalType};
                    let carrier = PhysicalType::logical(&result)?;
                    let payload = self.payload(fact, &base, carrier);
                    let sql = if super::layout::always_null(&payload) && !payload.may_raise() {
                        scalar::typed_null(carrier)
                    } else if carrier != PhysicalType::Variant && payload.physical() != carrier {
                        Sql::value(ValueOp::IdentityPayload { carrier, exact: false }, [payload])
                    } else {
                        payload
                    };
                    return Ok(Some(self.with_layout(Value::plain(sql), &result)?));
                }
            }
        }
        Ok(None)
    }

    /// Apply a metric on a typed reference. A declared subset may recover
    /// its facts by another total injective metric of the base. Read the
    /// base through that key when the reference carries it.
    pub(super) fn apply_on_typed_fact(
        &mut self,
        function: &CellId,
        fact: &Value,
        dtype: &crate::semantic_plan::Type,
        rows: RowsId,
    ) -> Result<Value> {
        if dtype.refinement_parent().is_none() || dtype.nominal_root().is_none() {
            return self.apply_on_fact(function, fact, rows);
        }
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(plan) = &value.value else {
            return defect("application of a non-metric");
        };
        let source = crate::semantic_plan::values::resolve_source(
            &plan.source,
            &formula,
            self.fetch(),
        )?;
        let Source::Nominal { domain } = source else {
            return self.apply_on_fact(function, fact, rows);
        };
        if domain.nominal_root() != dtype.nominal_root()
            || !dtype.subtype(&domain)?
            || domain.subtype(dtype)?
        {
            return self.apply_on_fact(function, fact, rows);
        }
        if let Access::Fact { rows: Some(found), .. } = &fact.shape {
            if let Some(value) = self.stored_metric(function, *found)? {
                return Ok(value);
            }
        }
        if let Some(key) = self.shared_subset_key(dtype, &domain)? {
            if let Some(probe) = self.carried_metric(&key, fact, dtype)? {
                return self.derived_metric_on_key(function, &probe, &formula, &plan.source, Some(key));
            }
        }
        self.apply_on_fact(function, fact, rows)
    }

    /// The subset key can find base rows only if the same metric is also
    /// total and injective on the base.
    fn shared_subset_key(
        &mut self,
        subset: &crate::semantic_plan::Type,
        base: &crate::semantic_plan::Type,
    ) -> Result<Option<CellId>> {
        let (Some((carried, _)), Some((identity, _))) = (
            self.reference_key_metric(subset)?,
            self.reference_key_metric(base)?,
        ) else {
            return Ok(None);
        };
        let carried = self.metric_behind(carried)?;
        if carried == self.metric_behind(identity)? {
            return Ok(None);
        }
        let (_, key) = self.fetch().read(&carried)?;
        let Plan::Metric(metric) = key.value else { return Ok(None); };
        if !metric.unique || metric.properties.nullable {
            return Ok(None);
        }
        let Some(domain) = Domain::metric_cell(&carried, &mut self.fetch)? else {
            return Ok(None);
        };
        Ok(domain.covers(&Domain::typed(base.clone()))?.then_some(carried))
    }

    fn bind_fact(&mut self, rows: RowsId, key: &str, fact: Value) -> RowsId {
        // Part and base assumptions describe the current row's fact, not
        // another fact found through a reference or a role of a product.
        let same_fact = matches!(fact.shape, Access::Fact { rows: Some(at), .. } if at == rows)
            && !self.rows(rows).optional;
        let rows = if same_fact {
            rows
        } else {
            let rows = self.without_part(rows);
            let rows = if self.rows(rows).premises.is_empty() && self.rows(rows).branch_start.is_none() {
                rows
            } else {
                self.derive(rows, "symbolic premises".into(), |other| {
                    other.premises.clear();
                    other.clear_branch();
                })
            };
            let domain = match &fact.shape {
                Access::Fact { base, .. } => base.clone(),
                _ => None,
            };
            self.derive(rows, format!("symbolic-domain:{domain:?}"), |rows| {
                rows.domain = domain
            })
        };
        let rows = self.bind(rows, key, Binding::Product { fact });
        if self.rows(rows).symbolic_population.as_deref() == Some(key) {
            return rows;
        }
        let key = key.to_owned();
        self.derive(rows, format!("symbolic:{key}"), |rows| {
            rows.symbolic_population = Some(key)
        })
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
    ) -> Result<Value> {
        self.derived_metric_on_key(function, fact, formula, source, None)
    }

    fn derived_metric_on_key(
        &mut self,
        function: &CellId,
        fact: &Value,
        formula: &CellFormula,
        source: &Source,
        key: Option<CellId>,
    ) -> Result<Value> {
        let population = self.population_key(source, formula)?;
        let target = (population.clone(), key);
        let parts = match self.metric_populations.get(&target) {
            Some(parts) => parts.clone(),
            None => {
                let mut parts = Vec::new();
                for scope in self.rows_of(formula, source, &[])? {
                    let identity = match key {
                        Some(metric) => self.cell(&metric, scope.rows)?,
                        None => self.fact_of(&population, scope.rows)?,
                    };
                    let name = self.cte_name("metric_part");
                    parts.push(self.metric_parts.len());
                    self.metric_parts.push(MetricPart {
                        scope, identity, name, columns: Vec::new(), positions: Default::default(),
                    });
                }
                self.metric_populations.insert(target, parts.clone());
                parts
            }
        };
        let known_bases = fact.bases();
        let mut found = Vec::new();
        for part in parts {
            let target = &self.metric_parts[part];
            if !fact.can_name_part(self.rows(target.scope.rows).part.as_deref()) { continue; }
            let identity = target.identity.clone();
            let base = identity.bases().into_iter().next();
            if base.as_ref().is_some_and(|base| !known_bases.is_empty() && !known_bases.contains(base)) {
                continue;
            }
            let probe = self.lookup_key(fact, &identity)?;
            if super::layout::always_null(&probe) { continue; }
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
            let part = &self.metric_parts[part];
            let relation = crate::sql::relation::RelationRef::Cte(part.name.clone());
            let lookup = Lookup::equal(relation, probe, "__key", false, "metric_");
            let value = &part.columns[position];
            let column = format!("__metric_{}", position + 1);
            let read = Sql::found(&lookup, &column, value.sql.physical());
            let present = Sql::found(&lookup, "__key", identity.sql.physical()).is_null(true);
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
            if part.columns.is_empty() { continue; }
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
        source: &Source,
        formula: &CellFormula,
        predicates: &mut Vec<Expr>,
        rows: RowsId,
    ) -> Result<Option<Binding>> {
        let current = self.rows(rows).clone();
        if let Some(binding) = current.binding(&self.population_key(source, formula)?) {
            return Ok(Some(binding.clone()));
        }
        match source {
            Source::Union(members) => {
                for member in members {
                    if let Some(binding) = current.binding(&self.population_key(member, formula)?) {
                        return Ok(Some(binding.clone()));
                    }
                }
            }
            Source::Filter {
                input, predicate, ..
            } => {
                let held = self.holder(input, formula, predicates, rows)?;
                if held.is_some() {
                    predicates.push(predicate.clone());
                }
                return Ok(held);
            }
            // The type of a declared set is its population.
            Source::Nominal { domain } => {
                // Rows recovered for a part of the set hold its facts.
                for (bound, binding) in current.bindings.iter() {
                    if let Some(inner) = self.recovered_type(bound)? {
                        if inner.subtype(domain)? {
                            return Ok(Some(binding.clone()));
                        }
                    }
                }
            }
            // A fact of an image or of groups is its value: rows whose facts
            // are values hold it (the application keeps its own membership).
            Source::Image { .. } | Source::Group { .. } => {
                if let Some((_, binding)) = current
                    .bindings
                    .iter()
                    .find(|(_, binding)| matches!(binding, Binding::Value { .. }))
                {
                    return Ok(Some(binding.clone()));
                }
            }
            _ => {}
        }
        Ok(None)
    }

    /// Whether `function` is evaluated on groups of another population.
    pub(super) fn grouped(&mut self, function: &CellId) -> Result<bool> {
        let (_, value) = self.fetch().read(function)?;
        Ok(matches!(
            &value.value,
            Plan::Metric(plan) if matches!(plan.source, Source::Group { .. })
        ))
    }

    /// Whether `function` is a total over its whole input (groups without a
    /// key): its value does not depend on the fact it is read on.
    fn keyless(&mut self, function: &CellId) -> Result<bool> {
        let (_, value) = self.fetch().read(function)?;
        Ok(matches!(
            &value.value,
            Plan::Metric(plan) if matches!(plan.source, Source::Group { group_key: None, .. })
        ))
    }

    /// A metric stored in the table the current rows recover (a stored
    /// image or summary): its recovered field. The column's formula must be
    /// the metric itself (through publications), not the same metric read
    /// on another fact.
    pub(super) fn stored_metric(
        &mut self,
        function: &CellId,
        rows: RowsId,
    ) -> Result<Option<Value>> {
        let recovered = self
            .rows(rows)
            .bindings
            .iter()
            .filter_map(|(key, binding)| match binding {
                Binding::Recovered { fields, .. } => Some((key.clone(), fields.clone())),
                _ => None,
            })
            .collect::<Vec<_>>();
        if recovered.is_empty() {
            return Ok(None);
        }
        let own = self.metric_behind(*function)?;
        for (key, fields) in recovered {
            let Some((_, recovery)) = self.store.selected_recovery(&key)? else {
                continue;
            };
            let selection = recovery.target_selection.cell(self.store)?;
            let mut stored = None;
            for (name, cell) in crate::storage::bindings::columns(self.store, &selection)? {
                if self.metric_behind(cell)? == own {
                    stored = fields.get(&name).copied();
                    break;
                }
            }
            if let Some(decoded) = stored {
                return Ok(Some(self.cell(&decoded, rows)?));
            }
        }
        Ok(None)
    }

    /// The metric a cell names: through publications (`Input`) and
    /// applications on the metric's own population, which are the metric
    /// itself. An application on another fact is a different value.
    fn metric_behind(&mut self, start: CellId) -> Result<CellId> {
        let mut current = start;
        let mut seen = std::collections::HashSet::new();
        while seen.insert(current) {
            let (_, value) = self.fetch().read(&current)?;
            let Plan::Metric(plan) = value.value else {
                break;
            };
            current = match plan.expression {
                Expr::Input(inner) => inner,
                Expr::Apply { function, receiver } => {
                    let (receiver_formula, receiver_value) = self.fetch().read(&receiver)?;
                    let (Some(own), Plan::Metric(inner)) = (
                        crate::semantic_plan::values::population_of(receiver_value.value),
                        self.fetch().read(&function)?.1.value,
                    ) else {
                        break;
                    };
                    // The receiver's facts are facts of the function's own
                    // population (that population or a filter of it).
                    let (function_formula, _) = self.fetch().read(&function)?;
                    let target = self.population_key(&inner.source, &function_formula)?;
                    let mut facts = crate::semantic_plan::values::resolve_source(
                        &own,
                        &receiver_formula,
                        self.fetch(),
                    )?;
                    let mut same = false;
                    loop {
                        if self.population_key(&facts, &receiver_formula)? == target {
                            same = true;
                            break;
                        }
                        match facts {
                            Source::Filter { input, .. } => facts = *input,
                            _ => break,
                        }
                    }
                    if !same {
                        break;
                    }
                    function
                }
                _ => break,
            };
        }
        Ok(current)
    }

    /// The set type of the population recovered under `key`, if any.
    pub(super) fn recovered_type(
        &mut self,
        key: &str,
    ) -> Result<Option<crate::semantic_plan::Type>> {
        let Some((_, recovery)) = self.store.selected_recovery(key)? else {
            return Ok(None);
        };
        self.recovery_type(&recovery)
    }

    /// The population key of the facts a metric cell is evaluated on.
    pub(super) fn cell_population(&mut self, cell: &CellId) -> Result<Option<String>> {
        let (formula, value) = self.fetch().read(cell)?;
        Ok(match &value.value {
            Plan::Metric(plan) => Some(self.population_key(&plan.source, &formula)?),
            _ => None,
        })
    }

    /// The population key of the read of a recovery.
    pub(super) fn read_key(
        &mut self,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<Option<String>> {
        Ok(match self.read_of(recovery)? {
            Some(binding) => Some(Source::Read { binding }.population_key()?),
            None => None,
        })
    }

    /// The binding of the table a recovery reads. A table that stores a
    /// subset holds only the subset's rows, so its filter needs no condition.
    pub(super) fn read_of(
        &mut self,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<Option<String>> {
        let read = recovery.population.cell(self.store)?;
        let (formula, value) = self.fetch().read(&read)?;
        let Plan::Set {
            source: Some(source),
            ..
        } = &value.value
        else {
            return Ok(None);
        };
        let mut source =
            crate::semantic_plan::values::resolve_source(source, &formula, self.fetch())?;
        while let Source::Filter { input, .. } = source {
            source = *input;
        }
        Ok(match source {
            Source::Read { binding } => Some(binding),
            _ => None,
        })
    }

    /// The rows of another table of the set of `rows`, joined by identity:
    /// inner when it stores every fact, left otherwise.
    pub(super) fn joined(
        &mut self,
        fields: &std::collections::BTreeMap<String, CellId>,
        joined: &crate::storage::bindings::Recovery,
        rows: RowsId,
    ) -> Result<RowsId> {
        let current = self.rows(rows).clone();
        let Some(identity) = current.identity.clone() else {
            return defect("a join of rows without an identity");
        };
        let Some(own) = fields.get(&identity) else {
            return defect("identity without a recovered field");
        };
        let probe = self.cell(own, rows)?;
        // derive_recovery builds each join population from one published
        // table read and its row filters, never a product or union.
        let Some(binding) = self.read_of(joined)? else {
            return defect("a joined table that is not a single read");
        };
        let read_key = Source::Read {
            binding: binding.clone(),
        }
        .population_key()?;
        let joined_fields = Arc::new(self.store.recovery_fields(joined)?);
        let target = joined.target.cell(self.store)?;
        let Some(theirs) = joined_fields.get(&joined.identity).copied() else {
            return defect("joined table without an identity field");
        };
        let key = super::scope::LookupTarget::Joined {
            binding: binding.clone(),
            target,
            identity: theirs,
        };
        let prototype = match self.lookup_targets.get(&key) {
            Some(&known) => known,
            None => {
                let relation = self.read(&binding)?;
                let (target_formula, target_value) = self.fetch().read(&target)?;
                let mut bindings = vec![(read_key, Binding::Read { binding })];
                if let Some(source) = crate::semantic_plan::values::population_of(target_value.value) {
                    let key = self.population_key(&source, &target_formula)?;
                    bindings.push((
                        key,
                        Binding::Recovered {
                            fields: joined_fields,
                            joins: Arc::new(Vec::new()),
                        },
                    ));
                }
                let alias = self.alias("t");
                let rows = super::scope::Rows::new(relation, &alias, bindings);
                let prototype = self.add_rows(rows.clone());
                let column = self.cell(&theirs, prototype)?;
                // The promised identity may be a decoded formula.
                let key_column = self.write_key(&column)?.aliased("__typeql_identity");
                let query = self.select(
                    vec![Sql::all_columns(&alias), key_column],
                    super::scope::Scope::new(prototype),
                )?;
                self.record_target(key, query, rows, "joined")
            }
        };
        // Rows that may be missing (a lookup) keep a left join: an inner
        // join would drop the facts that hold them.
        let target_identity = self.cell(&theirs, prototype)?;
        let probe = self.lookup_key(&probe, &target_identity)?;
        let lookup = Lookup::equal(
            self.rows(prototype).relation.clone(),
            probe,
            "__typeql_identity",
            joined.inner_join && !current.optional,
            "q",
        );
        // Every fact has a row of a table that stores the whole set.
        Ok(self.found_optional(prototype, lookup, !(joined.inner_join && !current.optional)))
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
        match current.binding(&key).cloned() {
            Some(Binding::Read { binding }) => {
                Ok(Value::plain(self.column(&binding, &current, name)?))
            }
            Some(Binding::Recovered { fields, joins }) => {
                if let Some(decoded) = fields.get(name).copied() {
                    // A property decoded from another table of the set is read
                    // from that table, joined by identity.
                    let source = self.cell_population(&decoded)?;
                    if source
                        .as_ref()
                        .is_none_or(|source| current.binding(source).is_some())
                    {
                        let value = self.cell(&decoded, rows)?;
                        return self.within_promised(formula, value);
                    }
                    for joined in joins.iter() {
                        if self.read_key(joined)?.as_ref() == source.as_ref() {
                            let joined = self.joined(&fields, joined, rows)?;
                            return self.cell(&decoded, joined);
                        }
                    }
                    return self.cell(&decoded, rows);
                }
                for joined in joins.iter() {
                    let joined_fields = self.store.recovery_fields(joined)?;
                    if let Some(decoded) = joined_fields.get(name).copied() {
                        let joined = self.joined(&fields, joined, rows)?;
                        return self.cell(&decoded, joined);
                    }
                }
                Err(
                    crate::CoreError::from(format!("no storage is selected for metric {name}"))
                        .into(),
                )
            }
            Some(Binding::Value { .. }) => defect("a field of a fact that is a value"),
            Some(Binding::Product { .. }) => defect("a field of a product other than its roles"),
            None => {
                // A field declared on a wider population, read on rows whose
                // recovery decodes this very field (a stored subset).
                let field = formula.id()?;
                for (bound, binding) in current
                    .bindings
                    .iter()
                    .map(|(key, value)| (key.clone(), value.clone()))
                {
                    let Binding::Recovered { fields, .. } = binding else {
                        continue;
                    };
                    let Some((_, recovery)) = self.store.selected_recovery(&bound)? else {
                        continue;
                    };
                    let target = crate::storage::bindings::columns(
                        self.store,
                        &recovery.target_selection.cell(self.store)?,
                    )?;
                    if let Some(decoded) = target
                        .iter()
                        .find(|(_, declared)| *declared == field)
                        .and_then(|(column, _)| fields.get(column))
                        .copied()
                    {
                        let value = self.cell(&decoded, rows)?;
                        return self.within_promised(formula, value);
                    }
                }
                unsupported(format!("property {name}, which is not stored for this set"))
            }
        }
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
        // The declared result: the subset itself or its union with Null.
        let null =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let (set_formula, completed) = self.fetch().read(set)?;
        let Some(source) = crate::semantic_plan::values::population_of(completed.value) else {
            return Ok(value);
        };
        let resolved =
            crate::semantic_plan::values::resolve_source(&source, &set_formula, self.fetch())?;
        let mut members = match resolved {
            Source::Union(members) => members,
            single => vec![single],
        };
        let mut kept = Vec::new();
        for member in members.drain(..) {
            match &member {
                Source::Nominal { domain } if domain.subtype(&null)? => {}
                _ => kept.push(member),
            }
        }
        if let [Source::Filter { predicate, .. }] = kept.as_slice() {
            let predicate = predicate.clone();
            let holds = self.expr(&set_formula, &predicate, found)?.sql;
            let holds = Sql::native(
                crate::sql::relation::NativeOp::Coalesce,
                [holds, Sql::bool(false)],
            );
            let value = super::guard::guarded(value, &holds);
            return Ok(self.choice(vec![(holds, value)], Value::null()));
        }
        Ok(value)
    }

    /// The base whose facts are exactly the facts of `source`, when it is
    /// one.
    pub(super) fn whole_base(
        &mut self,
        formula: &CellFormula,
        source: &Source,
    ) -> Result<Option<crate::semantic_plan::identity::BaseIdentity>> {
        let dtype = match source {
            Source::Nominal { domain } => domain.clone(),
            Source::Input(cell) => match self.fetch().read(cell)?.1.r#type {
                StaticType::Set(dtype) => dtype,
                StaticType::Metric(metric) => metric.domain,
                _ => return Ok(None),
            },
            _ => return Ok(None),
        };
        let crate::semantic_plan::Type::Base(base) = dtype.clone() else {
            return Ok(None);
        };
        let whole = Source::Nominal { domain: dtype }.population_key()?;
        let key = self.population_key(source, formula)?;
        Ok((key == whole).then_some(base))
    }

    /// Whether `expr` is the fact itself of its population.
    pub(super) fn fact_identity(&mut self, formula: &CellFormula, expr: &Expr) -> Result<bool> {
        Ok(matches!(
            self.resolved(formula, expr)?.1,
            Expr::Node(node) if matches!(&node.kind, crate::formula::ExpressionKind::Field { name, .. } if name == crate::model::FACT_IDENTITY)
        ))
    }
}
