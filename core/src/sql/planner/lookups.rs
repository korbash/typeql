//! Facts found by a key: `function:inverse(key)` (one lookup of the rows of
//! the function's population, or of each part of its recovered union), the
//! historical value of `asof`, and membership in a population or a set
//! parameter. Each is a lookup node (`relation::Lookup`); equal lookups are
//! one join.
use super::scope::{Binding, CteRows, LookupTarget, RowsId, Scope};
use super::layout::{lookup_keys, LookupKeys, Value};
use super::{defect, Planner, Result};
use crate::formula::ExpressionKind;
use crate::semantic_plan::values::{Source, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::{Clause, Lookup, LookupKind, Select};
use crate::sql::{scalar, scalar::PhysicalType, ParameterRole, Sql};
use crate::storage::{CellFormula, CellId};
use std::sync::Arc;

impl Planner<'_> {
    /// `function:inverse(receiver)`: the fact of the function's population
    /// whose value of `function` is the receiver, read by a lookup of its
    /// rows on that column (of each part's rows, for a recovered union).
    pub(super) fn lookup(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        lookup: &crate::semantic_plan::Lookup,
        rows: RowsId,
    ) -> Result<Value> {
        use crate::semantic_plan::Lookup as Operation;
        if let Operation::Asof { next } = lookup {
            return self.asof(function, receiver, *next, rows);
        }
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(plan) = &value.value else {
            return defect("inverse of a non-metric");
        };
        let key = self.population_key(&plan.source, &formula)?;
        let recovery = self.store.selected_recovery(&key)?;
        let Some(stored_type) = self.declared_value_type(function)? else {
            return defect("an inverse key without a value type");
        };
        let probe_type = if matches!(lookup, Operation::Inverse) {
            let Some(declared) = self.declared_value_type(receiver)? else {
                return defect("an inverse probe without a value type");
            };
            if recovery.as_ref().is_some_and(|(_, recovery)| !recovery.parts.is_empty()) {
                self.inverse_key_range(receiver, rows)?
            } else {
                declared
            }
        } else {
            stored_type.clone()
        };
        if !super::reads::inverse_keys_overlap(&stored_type, &probe_type)? {
            return Ok(Value::null());
        }
        let probe = match lookup {
            Operation::Inverse => {
                let reading = self.input_rows(*receiver, rows)?;
                self.cell(receiver, reading)?
            }
            Operation::DiscriminatedInverse { selected } =>
                Value::plain(self.discriminated_probe(function, receiver, selected, rows)?),
            Operation::Asof { .. } => unreachable!(),
        };
        // The rows of the population, or of each part of a recovered union:
        // a part found by the key is joined on the key's columns.
        let targets = match recovery {
            Some((_, recovery)) if !recovery.parts.is_empty() => {
                let parts = super::reads::inverse_parts(
                    &recovery,
                    function,
                    &probe_type,
                    &mut self.evaluator,
                    &mut self.fetch,
                )?;
                let mut targets = Vec::new();
                if parts.selection.is_empty() {
                    return Ok(Value::null());
                }
                for part in self.part_rows(&key, &recovery, parts)? {
                    targets.push(self.lookup_target(part)?);
                }
                targets
            }
            Some(_) => {
                let target = self.recovered_rows(&key)?;
                let source = crate::semantic_plan::values::resolve_source(
                    &plan.source, &formula, self.fetch(),
                )?;
                let target = if source.dynamic_population(true) {
                    self.derive(target, "restricted-lookup".into(), |rows| {
                        rows.lookup_filter = true;
                    })
                } else {
                    target
                };
                vec![target]
            }
            // An image is looked up in its own rows by the columns of its key.
            None => {
                let mut targets = Vec::new();
                for scope in self.rows_of(&formula, &plan.source, &[])? {
                    if self.rows(scope.rows).part.is_some() && matches!(lookup, Operation::Inverse) {
                        let probe_type = self.inverse_key_range(receiver, rows)?;
                        let stored_type = self.type_on_rows(function, stored_type.clone(), scope.rows)?;
                        if !super::reads::inverse_keys_overlap(&stored_type, &probe_type)? {
                            continue;
                        }
                    }
                    targets.push(self.lookup_target(scope)?);
                }
                targets
            }
        };
        let mut found = Vec::new();
        for target in targets {
            // The probe is the key of the current row of these very rows:
            // the found fact is that row, read without a join.
            if let Some(identity) = self.same_rows_fact(&key, function, &probe, target, rows)? {
                found.push((identity.sql.clone().is_null(true), identity));
                continue;
            }
            let stored = self.cell(function, target)?;
            let (target, stored) = self.keyed(target, &stored)?;
            let probe = match probe.tagged() {
                true => probe.clone().with_sql(self.tag(&probe)),
                false => probe.clone(),
            };
            let Some(LookupKeys { keys, tests, witness }) = lookup_keys(self, &stored, &probe)? else {
                // The key never names a fact of these rows.
                continue;
            };
            // A non-null-safe equality cannot match a null key. For tuples
            // use a nonnullable component, or project an explicit row marker.
            let (target, witness, carrier, present) = match witness {
                Some((column, carrier)) => (target, column, carrier, None),
                None => {
                    let (target, marker) = self.present_rows(target)?;
                    (target, marker.clone(), PhysicalType::Bool, Some(marker))
                }
            };
            let lookup = Lookup::keys(self.rows(target).relation.clone(), keys, "q");
            let lookup = match present {
                Some(marker) => lookup.with_present(marker),
                None => lookup,
            };
            let rows_found = self.found(target, lookup.clone());
            let identity = self.fact_of(&key, rows_found)?;
            let witness = Sql::found(&lookup, &witness, carrier);
            let strict = identity.sql.nulls_with(&witness);
            let present = witness.is_null(true);
            // Tuple reconstruction is not strict in its components. Guard
            // the whole decoded fact by evidence that a row actually matched.
            let tested = !tests.is_empty();
            let needs_guard = !strict || tested;
            let present = Sql::predicates(true, false, tests.into_iter().chain([present]));
            let identity = if needs_guard {
                self.choice(vec![(present.clone(), identity)], Value::null())
            } else {
                identity
            };
            found.push((present, identity));
        }
        Ok(match found.len() {
            0 => Value::null(),
            1 => found.pop().expect("one fact").1,
            _ => self.choice(found, Value::null()),
        })
    }

    /// The fact of the lookup target found on the current row itself. Every
    /// row of a lookup target's relation is a fact of its population; when
    /// the current rows read the same relation and the target's key computed
    /// on the current row is the probe (the same SQL node), the key's
    /// injectivity makes the current row the only row it finds when the probe
    /// is present. The fact is then the target's rows read under the current
    /// access.
    fn same_rows_fact(
        &mut self,
        key: &str,
        function: &CellId,
        probe: &Value,
        target: RowsId,
        rows: RowsId,
    ) -> Result<Option<Value>> {
        let (current, wanted) = (self.rows(rows), self.rows(target));
        if !self.same_read(current, wanted)
            || wanted.alias().is_none()
            || wanted.lookup_filter
            || wanted.pending_population_guard
            || wanted.binding(key).is_none()
        {
            return Ok(None);
        }
        let held = match self.same_rows.get(&(target, rows)) {
            Some(&held) => held,
            None => {
                let mut held = wanted.clone();
                held.relation = current.relation.clone();
                held.access = current.access.clone();
                held.optional = current.optional;
                // Translations of a read are shared by the rows of one origin
                // (one alias of one relation): these rows are read under the
                // current alias.
                held.origin = current.origin;
                held.whole = None;
                let id = self.add_rows(held);
                self.same_rows.insert((target, rows), id);
                id
            }
        };
        if self.cell(function, held)?.sql.decided() != probe.sql.decided() {
            return Ok(None);
        }
        // A missing probe finds no fact: `f(null)` is null.
        let fact = self.fact_of(key, held)?;
        Ok(Some(if probe.sql.nullable() {
            self.choice(vec![(super::layout::missing(probe, true), fact)], Value::null())
        } else {
            fact
        }))
    }

    /// Whether every current row is a row of the target's relation: the
    /// same relation, or the target reads a stored table whole (no residual
    /// condition) and the current rows read that table or one of its scan
    /// variants. The target's key is then the table's row key on the
    /// current row.
    fn same_read(&self, current: &super::scope::Rows, wanted: &super::scope::Rows) -> bool {
        if current.relation == wanted.relation {
            return true;
        }
        wanted.bindings.iter().any(|(_, binding)| match binding {
            Binding::Read { binding } => {
                self.reads.is_whole_read(binding, &wanted.relation)
                    && self.reads.row_key(binding, &current.relation).is_some()
            }
            _ => false,
        })
    }

    /// A recovered reference can retain its nominal type while its identity
    /// narrows to the type of the key supplied by a direct inverse read.
    pub(super) fn narrowed_identity_type(
        &mut self,
        cell: CellId,
        base: RowsId,
        rows: RowsId,
    ) -> Result<Option<crate::semantic_plan::Type>> {
        let (_, completed) = self.fetch().read(&cell)?;
        let Plan::Metric(metric) = &completed.value else { return Ok(None); };
        let Expr::Lookup { function, receiver, lookup: crate::semantic_plan::Lookup::Inverse } =
            &metric.expression else { return Ok(None); };
        let (formula, value) = self.fetch().read(function)?;
        let Plan::Metric(key) = &value.value else { return Ok(None); };
        let population = self.population_key(&key.source, &formula)?;
        let Some((_, recovery)) = self.store.selected_recovery(&population)? else { return Ok(None); };
        if recovery.parts.is_empty() { return Ok(None); }
        let current = self.inverse_key_range(receiver, rows)?;
        let original = self.inverse_key_range(receiver, base)?;
        Ok((current != original).then_some(current))
    }

    /// The logical value range of a probe before it chooses recovery parts.
    /// An explicitly typed literal still has one value, and a product
    /// carries the ranges of its role values even when the declared type of
    /// a role is wider.
    fn inverse_key_range(&mut self, cell: &CellId, rows: RowsId) -> Result<crate::semantic_plan::Type> {
        if let Some(known) = self.key_ranges.get(&(*cell, rows)) { return Ok(known.clone()); }
        let Some(declared) = self.declared_value_type(cell)? else {
            return defect("an inverse probe without a value type");
        };
        let dtype = self.type_on_rows(cell, declared, rows)?;
        if dtype.is_empty()? { return Ok(dtype); }
        let (_, completed) = self.fetch().read(cell)?;
        let range = match &completed.value {
            Plan::Metric(metric) => self.probe_expression_range(&metric.expression, dtype, rows)?,
            Plan::Literal { expression } => self.probe_expression_range(expression, dtype, rows)?,
            _ => dtype,
        };
        let term = crate::recoverability::term(cell, &mut self.fetch)?;
        let range = self.probe_term_range(&term, range, rows)?;
        self.key_ranges.insert((*cell, rows), range.clone());
        Ok(range)
    }

    fn probe_term_range(
        &self,
        term: &crate::recoverability::Term,
        dtype: crate::semantic_plan::Type,
        rows: RowsId,
    ) -> Result<crate::semantic_plan::Type> {
        use crate::recoverability::Term;
        use crate::semantic_plan::{identity::BuiltinKind, Type};
        let null = Type::builtin(BuiltinKind::Null);
        let mut dtype = self.type_in_branch(term, dtype, rows, true)?;
        if let Term::Tuple(fields) = term {
            for (name, field) in fields {
                let Some(projected) = dtype.role_projection(name, &null)? else { continue; };
                let range = self.probe_term_range(field, projected.dtype, rows)?;
                dtype = dtype.restrict_projection(std::slice::from_ref(name), &range, &null)?;
            }
        }
        Ok(dtype)
    }

    fn probe_expression_range(
        &mut self,
        expression: &Expr,
        mut dtype: crate::semantic_plan::Type,
        rows: RowsId,
    ) -> Result<crate::semantic_plan::Type> {
        use crate::semantic_plan::{identity::BuiltinKind, Type};
        let null = Type::builtin(BuiltinKind::Null);
        match expression {
            Expr::Input(cell) => Ok(dtype.restrict(&self.inverse_key_range(cell, rows)?)?),
            Expr::Node(node) => {
                match &node.kind {
                    ExpressionKind::Literal { value } => Ok(dtype.literal(value)?),
                    ExpressionKind::Null {} => Ok(null),
                    _ => {
                        if let Some(fields) = &node.meta.named_fields {
                            for field in fields {
                                let Some(projected) = dtype.role_projection(&field.name, &null)? else { continue; };
                                let range = self.probe_expression_range(&field.value, projected.dtype, rows)?;
                                dtype = dtype.restrict_projection(std::slice::from_ref(&field.name), &range, &null)?;
                            }
                        }
                        Ok(dtype)
                    }
                }
            }
            _ => Ok(dtype),
        }
    }

    /// The rows with a marker of a matched row: TRUE on every row, under a
    /// fresh name no column of the rows has. The marker is known by the
    /// lookup that reads it, never by its name.
    fn present_rows(&mut self, rows: RowsId) -> Result<(RowsId, String)> {
        let key = LookupTarget::Present(rows);
        if let Some(&known) = self.lookup_targets.get(&key) {
            return Ok((known, self.present_markers[&known].clone()));
        }
        let current = self.rows(rows).clone();
        let alias = current.alias().ok_or_else(|| {
            crate::CoreError::Internal("lookup target without an alias".into())
        })?;
        let taken = self.reads.physical_names();
        let mut marker = self.alias("__typeql_present_");
        while taken.contains(&marker) {
            marker.push('_');
        }
        let query = self.select(
            vec![Sql::all_columns(alias), Sql::bool(true).aliased(&marker)],
            Scope::new(rows),
        )?;
        let target = self.record_target(key, query, current, "lookup_rows");
        self.present_markers.insert(target, marker.clone());
        Ok((target, marker))
    }

    /// A filtered population is looked up in its filtered relation, while
    /// keeping the typed row bindings used to decode the found fact.
    fn lookup_target(&mut self, scope: super::scope::Scope) -> Result<RowsId> {
        // Scope joins are products. Their projections/tuples have no checked
        // injectivity proof (tuple injectivity requires one source image), so
        // inverse() rejects them. Physical vertical joins live in Rows instead.
        if !scope.joins.is_empty() {
            return defect("a lookup into joined rows");
        }
        let rows = scope.rows;
        if scope.conditions.is_empty() && !scope.has_read_conditions() {
            return Ok(rows);
        }
        let key = LookupTarget::Filtered {
            rows,
            conditions: scope.conditions.clone(),
            scan_conditions: scope.read_conditions.iter().chain(&scope.local_read_conditions).cloned().collect(),
        };
        if let Some(&known) = self.lookup_targets.get(&key) {
            return Ok(known);
        }
        let current = self.rows(rows).clone();
        let alias = current
            .alias()
            .ok_or_else(|| crate::CoreError::Internal("lookup population without an alias".into()))?
            .to_owned();
        let query = self.select(vec![Sql::all_columns(&alias)], scope)?;
        Ok(self.record_target(key, query, current, "lookup_population"))
    }

    /// The rows of a lookup with each computed component of the key they
    /// are found by (a decoded property) projected as a column of theirs,
    /// so the lookup joins on columns.
    fn keyed(&mut self, rows: RowsId, target: &Value) -> Result<(RowsId, Value)> {
        let key = LookupTarget::ComputedKey { rows, value: target.sql.clone() };
        let current = self.rows(rows).clone();
        let Some(alias) = current.alias().map(str::to_owned) else {
            return Ok((rows, target.clone()));
        };
        let mut computed = Vec::new();
        let target = self.projected_keys(
            target,
            &|name, value| Sql::column(&alias, name, value.physical(), true),
            &mut computed,
        )?;
        if computed.is_empty() {
            return Ok((rows, target));
        }
        if let Some(&known) = self.lookup_targets.get(&key) {
            return Ok((known, target));
        }
        let mut projection = vec![Sql::all_columns(&alias)];
        projection.extend(
            computed
                .into_iter()
                .map(|(name, value)| value.aliased(&name)),
        );
        let query = self.select(projection, Scope::new(rows))?;
        let keyed = self.record_target(key, query, current, "keyed");
        Ok((keyed, target))
    }

    /// The key of a lookup into a union of kinds stored in one column: where
    /// `selected` holds, the stored value read as the kind of the function.
    fn discriminated_probe(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        selected: &CellId,
        rows: RowsId,
    ) -> Result<Sql> {
        let crate::semantic_plan::values::StaticType::Metric(metric) =
            self.fetch().read(function)?.1.r#type
        else {
            return defect("discriminated lookup of a non-metric");
        };
        let carrier = PhysicalType::logical(&metric.result)?;
        let (receiver_formula, _) = self.fetch().read(receiver)?;
        let (formula, expr) = self.resolved(&receiver_formula, &Expr::Input(*receiver))?;
        let Expr::Node(node) = &expr else {
            return defect("discriminated key that is not a stored column");
        };
        let ExpressionKind::Field { plan, name } = &node.kind else {
            return defect("discriminated key that is not a stored column");
        };
        let key = self.population_key(plan, &formula)?;
        let current = self.rows(rows).clone();
        // DiscriminatedInverse is generated by rule 4 over this read's column;
        // the public inverse API cannot construct its selected-column operand.
        let Some(Binding::Read { binding }) = current.binding(&key).cloned() else {
            return defect("a discriminated key outside the read");
        };
        let guard = self.cell(selected, rows)?.sql;
        // A column of one kind is read as it is stored; a mixed column is
        // read as stored and converted where the discriminator selects it.
        let stored = self.column(&binding, &current, name)?;
        if stored.physical() == carrier {
            return Ok(Sql::case([(guard, stored)], Sql::null()));
        }
        let raw = self.raw_column(&binding, &current, name)?;
        Ok(scalar::selected_payload(&raw, carrier, guard)?)
    }

    /// `function:asof(receiver)`: the value of a metric of groups keyed by
    /// time at the latest key at or before the receiver (or the earliest
    /// later one with `next`), read by a temporal lookup of its stage.
    fn asof(
        &mut self,
        function: &CellId,
        receiver: &CellId,
        next: bool,
        rows: RowsId,
    ) -> Result<Value> {
        let probe = self.cell(receiver, rows)?.sql;
        let (index, column) = self.stage_column(function)?;
        // A temporal lookup may read any group.
        self.check_read(index, &None)?;
        let physical = self.stage_physical(index, column);
        let stage = crate::sql::relation::RelationRef::Cte(self.stage_name(index));
        let group = self
            .stage_group_physical(index)
            .ok_or_else(|| crate::CoreError::Internal("asof of an ungrouped metric".into()))?;
        let alias = "s";
        let mut observations = crate::sql::relation::Select::new(vec![
            Sql::column(alias, "value", group, true).aliased("__key"),
            Sql::column(alias, &format!("__value_{}", column + 1), physical, true)
                .aliased("__value"),
        ]);
        observations.from = Some(crate::sql::relation::From::aliased(stage, alias));
        let target = self.row_cte(
            CteRows::Observation { stage: index, column },
            &observations.query(),
            "observed",
        );
        let lookup = Arc::new(Lookup {
            relation: target,
            kind: LookupKind::Temporal { probe, next },
            hint: "asof_",
            present: None,
        });
        Ok(Value::plain(
            Sql::found(&lookup, "__value", physical).typed_nullable(physical, true),
        ))
    }

    /// `x:is(parameter)` for a set parameter: one lookup of the distinct
    /// values of the JSON array.
    pub(super) fn set_parameter(
        &mut self,
        formula: &CellFormula,
        probe: &Expr,
        name: &str,
        meta: &crate::formula::Metadata<Expr, Source, Source>,
        node: &super::values::Node,
        rows: RowsId,
    ) -> Result<Sql> {
        self.parameter(super::values::parameter(
            name,
            name,
            meta,
            ParameterRole::Set,
        ))?;
        let target = meta
            .physical_type
            .or(node.meta.physical_type)
            .ok_or_else(|| crate::CoreError::Internal("set parameter has no SQL carrier".into()))?;
        let member = scalar::recover(&Sql::flatten_value(), PhysicalType::Variant, target)?;
        let mut set = Select::new(vec![member.clone().aliased("__value")]);
        set.clauses.push(Clause::Group(vec![member]));
        set.inline = true;
        let json = Sql::parameter(
            name,
            PhysicalType::Text,
            meta.value_type.as_ref().is_none_or(|data| data.nullable),
        );
        set.from = Some(crate::sql::relation::From::plain(
            crate::sql::relation::RelationRef::Flatten(json),
        ));
        let set = self.row_cte(
            CteRows::SetParameter { name: name.to_owned(), carrier: target },
            &set.query(),
            "members",
        );
        let probe = self.expr(formula, probe, rows)?.sql;
        let lookup = Lookup::equal(set, probe.clone(), "__value", false, "member_");
        let matched = Sql::found(&lookup, "__value", probe.physical());
        Ok(Sql::case(
            [(probe.is_null(false), Sql::null())],
            matched.is_null(true),
        ))
    }

    /// `x:is(P)` on the current fact: decided by the part of the rows, by a
    /// lookup that found the fact among the facts of `P`, by the base of a
    /// fact of several bases, or by membership among the distinct facts of
    /// `P`.
    pub(super) fn in_query(
        &mut self,
        formula: &CellFormula,
        probe: &Expr,
        candidate: &Expr,
        candidate_source: &Source,
        rows: RowsId,
    ) -> Result<Sql> {
        // The current fact of a part that decides the population.
        if let Some(part) = self.rows(rows).part.clone() {
            if let Some(inside) = self.part_member(formula, probe, candidate_source, &part, rows)? {
                return Ok(Sql::bool(inside));
            }
        }
        let found = self.expr(formula, probe, rows)?;
        // A fact of rows that enumerate the population (read there, found
        // there, or a role of a product over it) is in it exactly when it is
        // present.
        if self.fact_identity(formula, candidate)? {
            let key = self.population_key(candidate_source, formula)?;
            if let super::layout::Access::Fact { rows: Some(at), .. } = &found.shape {
                if self.rows(*at).binding(&key).is_some() {
                    return Ok(found.sql.is_null(true));
                }
            }
            // A known base decides membership without enumerating that base.
            if let super::layout::Access::Fact {
                base: Some(base), ..
            } = &found.shape
            {
                if let Some(candidate) = self.whole_base(formula, candidate_source)? {
                    return Ok(if *base == candidate {
                        found.sql.clone().is_null(true)
                    } else {
                        Sql::bool(false)
                    });
                }
            }
            // A fact whose identity carries its base is in a whole base when
            // it has that base.
            if found.tagged() {
                if let Some(base) = self.whole_base(formula, candidate_source)? {
                    return Ok(self.of_base(&found, &base));
                }
            }
        }
        if let Some(member) = self.member_by_filters(formula, &found, candidate, candidate_source)? {
            return Ok(member);
        }
        self.membership(formula, &found, candidate, candidate_source)
    }

    /// A fact of rows that enumerate a set which filters (through views)
    /// narrow to `source` is in `source` exactly when it passes those
    /// filters (`filters_on_rows`). A missing fact gives NULL.
    fn member_by_filters(
        &mut self,
        formula: &CellFormula,
        found: &Value,
        candidate: &Expr,
        source: &Source,
    ) -> Result<Option<Sql>> {
        let super::layout::Access::Fact { rows: Some(at), .. } = &found.shape else { return Ok(None) };
        if !self.fact_identity(formula, candidate)? {
            return Ok(None);
        }
        let Some((tests, _)) = self.filters_on_rows(formula, source, *at)? else { return Ok(None) };
        Ok(Some(Sql::case([(super::layout::missing(found, false), Sql::null())], tests)))
    }

    /// When `rows` enumerate a set that filters (through views) narrow to
    /// `source`: the filters' predicates read on the rows (NULL read as not
    /// passing) and the key of the enumerated set. The current fact is in
    /// `source` exactly when the predicates hold. A predicate that may fail
    /// is not read here (it is evaluated only where the filters below it
    /// pass).
    pub(super) fn filters_on_rows(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        rows: RowsId,
    ) -> Result<Option<(Sql, String)>> {
        let mut level = (formula.clone(), source.clone());
        let mut predicates = Vec::new();
        for _ in 0..crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            let (current, source) = level.clone();
            level = match source {
                Source::Filter { input, predicate, .. } => {
                    predicates.push((current.clone(), predicate));
                    (current, *input)
                }
                Source::Input(cell) => {
                    let (inner, value) = self.fetch().read(&cell)?;
                    match value.value {
                        Plan::Set { source: Some(below), .. } => (inner, below),
                        Plan::Metric(plan) => (inner, plan.source),
                        _ => return Ok(None),
                    }
                }
                _ => return Ok(None),
            };
            if predicates.is_empty() {
                continue;
            }
            let key = self.population_key(&level.1, &level.0)?;
            if self.rows(rows).binding(&key).is_none() {
                continue;
            }
            let mut tests = Vec::new();
            for (formula, predicate) in predicates.iter().rev() {
                let test = self.expr(formula, predicate, rows)?.sql;
                if test.row_may_raise() {
                    return Ok(None);
                }
                tests.push(Sql::native(crate::sql::relation::NativeOp::Coalesce, [test, Sql::bool(false)]));
            }
            return Ok(Some((Sql::predicates(true, true, tests), key)));
        }
        Ok(None)
    }

    /// Whether `probe` is a value of `candidate` on some fact of `source`: a
    /// lookup of the distinct non-null candidates. A null probe gives null.
    fn membership(
        &mut self,
        formula: &CellFormula,
        probe: &Value,
        candidate: &Expr,
        source: &Source,
    ) -> Result<Sql> {
        let population = self.population_key(source, formula)?;
        let unique = self.fact_identity(formula, candidate)?;
        let probe_bases = probe.bases();
        let mut matches = Vec::new();
        for mut scope in self.rows_of(formula, source, &[])? {
            if unique && !probe.can_name_part(self.rows(scope.rows).part.as_deref()) {
                continue;
            }
            let member = self.expr(formula, candidate, scope.rows)?;
            if let super::layout::Access::Fact { rows: Some(member_rows), .. } = &member.shape {
                if !probe.can_name_part(self.rows(*member_rows).part.as_deref()) { continue; }
            }
            let member_bases = member.bases();
            if !probe_bases.is_empty() && !member_bases.is_empty()
                && !member_bases.iter().any(|base| probe_bases.contains(base))
            {
                continue;
            }
            let probe = self.lookup_key(probe, &member)?;
            let member = self.write_key(&member)?;
            scope.conditions.push(member.clone().is_null(true));
            let identity = CteRows::Members {
                population: population.clone(),
                rows: scope.rows,
                key: member.clone(),
            };
            let select = Select::new(vec![member.clone().aliased("__value_1")]);
            let clauses = if unique { Vec::new() } else { vec![Clause::Group(vec![member])] };
            let query = self.select_from(select, scope, clauses)?;
            let relation = self.row_cte(identity, &query, "members");
            let carrier = probe.physical();
            let lookup = Lookup::equal(relation, probe, "__value_1", false, "member_");
            let matched = Sql::found(&lookup, "__value_1", carrier);
            matches.push(matched.is_null(true));
        }
        Ok(Sql::case(
            [(super::layout::missing(probe, false), Sql::null())],
            Sql::predicates(false, true, matches),
        ))
    }
}
