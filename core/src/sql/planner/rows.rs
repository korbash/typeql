//! Populations as rows: a recovered population is read from the table or
//! catalog its recovery selects; its filters are conditions on the rows.
use super::scope::{Binding, PopulationRows, ProductRole, Rows, RowsId, Scope};
use super::value::Value;
use super::{defect, unsupported, Planner, Result};
use crate::datum::Datum;
use crate::model::{Column, StorageKind};
use crate::semantic_plan::values::{Source, StaticType, Value as Plan};
use crate::semantic_plan::Expr;
use crate::sql::relation::{Clause, From, NativeOp, Query, RelationRef, Select};
use crate::sql::{scalar::PhysicalType, Sql};
use crate::storage::bindings::{columns, Contract, Storage};
use crate::storage::{CellFormula, CellId};
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

impl Planner<'_> {
    /// The selects over the population of the set `root`: one over its rows,
    /// or one over the rows of each part of a recovered union that its
    /// filters can keep; the filters are conditions on the rows.
    pub(super) fn populations(&mut self, root: &CellId) -> Result<Vec<Scope>> {
        let (formula, value) = self.fetch().read(root)?;
        let source = match value.value {
            Plan::Set {
                source: Some(source),
                ..
            } => source,
            Plan::Set {
                plan: crate::semantic_plan::values::SetPlan::Static(domain),
                source: None,
            } => Source::Nominal { domain },
            _ => return defect("population of a non-set"),
        };
        self.rows_of(&formula, &source, &[])
    }

    /// The selects over the facts of `source` (read in the context of
    /// `formula`). `conditions` are the filter predicates above it that may
    /// rule out parts of a recovered union. Every population on the way is
    /// bound to the rows; the rows of each select are every fact of
    /// `source`.
    pub(super) fn rows_of(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        self.rows_with_conditions(formula, source, &mut conditions.to_vec())
    }

    fn rows_with_conditions(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        conditions: &mut Vec<CellId>,
    ) -> Result<Vec<Scope>> {
        crate::interrupt::planning_charge(1)?;
        let key = self.population_key(source, formula)?;
        let identity = PopulationRows {
            population: key.clone(),
            // A terminal storage read has no parts to choose. Outer
            // filters narrow the consumers, not the physical input.
            parts_selected_by: if matches!(source, Source::Read { .. } | Source::Unit) {
                Vec::new()
            } else {
                conditions.clone()
            },
            path: self.product_path.clone(),
        };
        if let Some(scopes) = self.populations.get(&identity) {
            return Ok(scopes.clone());
        }
        let mut scopes = self.selects_of(formula, source, &key, conditions)?;
        for scope in &mut scopes {
            scope.rows = self.whole(scope.rows, &key);
        }
        self.populations.insert(identity, scopes.clone());
        Ok(scopes)
    }

    fn selects_of(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        key: &str,
        conditions: &mut Vec<CellId>,
    ) -> Result<Vec<Scope>> {
        // A population with a selected implementation is read from it, even
        // when it could be computed (a stored image or filter).
        if !matches!(source, Source::Read { .. }) && self.store.selected_recovery(key)?.is_some() {
            return self.recovered_selects(formula, source, key, conditions);
        }
        let (mut scopes, below) = match source {
            Source::Filter { input, predicate, .. } => {
                let above = conditions.len();
                if let crate::semantic_plan::Expr::Input(cell) = predicate {
                    conditions.push(*cell);
                }
                let scopes = self.rows_with_conditions(formula, input, conditions)?;
                conditions.truncate(above);
                let mut kept = Vec::new();
                let mut empty = None;
                for scope in scopes {
                    // The facts of a part on which the narrowing engine types
                    // the predicate `false` pass no filter; on those where it
                    // types it `true` the filter holds without a condition.
                    let holds = match self.rows(scope.rows).part.clone() {
                        Some(part) => self.decided_on_part(predicate, &part)?,
                        None => None,
                    };
                    match holds {
                        Some(false) => {
                            let mut scope = scope;
                            scope.conditions.push(Sql::bool(false));
                            if empty.is_none() { empty = Some(scope); }
                        },
                        Some(true) => kept.push(scope),
                        None => kept.push(self.filter(formula, predicate, scope)?),
                    }
                }
                let no_facts = kept.is_empty();
                if no_facts { kept.extend(empty); }
                let below = self.population_key(input, formula)?;
                // `D:filter(D:is(P))` keeps facts of `P`: its rows are those of
                // `P` too (the narrowing engine names the population).
                if let crate::semantic_plan::Expr::Input(cell) = predicate {
                    let (predicate_formula, _) = self.fetch().read(cell)?;
                    if let Some((target, false)) =
                        crate::semantic_plan::evaluation::same_fact_population(&predicate_formula, &mut self.fetch)?
                    {
                        for scope in kept.iter_mut().filter(|_| !no_facts) {
                            if let Some(binding) = self.rows(scope.rows).binding(&below).cloned() {
                                scope.rows = self.bind(scope.rows, &target, binding);
                            }
                        }
                    }
                }
                (kept, below)
            }
            Source::Input(id) => {
                let (inner, value) = self.fetch().read(id)?;
                let source = match value.value {
                    Plan::Set {
                        source: Some(source), ..
                    } => source,
                    Plan::Set {
                        plan: crate::semantic_plan::values::SetPlan::Static(domain),
                        source: None,
                    } => Source::Nominal { domain },
                    Plan::Metric(plan) => plan.source,
                    _ => return defect("population of a non-set input"),
                };
                let below = self.population_key(&source, &inner)?;
                (self.rows_with_conditions(&inner, &source, conditions)?, below)
            }
            Source::Image { input, key: image } => return Ok(vec![self.image(formula, source, input, image)?]),
            // The groups of a population: the image of its key (one group
            // without a key).
            Source::Group {
                input,
                group_key: Some(group),
            } => return Ok(vec![self.image(formula, source, input, group)?]),
            Source::Union(members) => return self.union_rows(formula, key, members, conditions),
            Source::Product { left, right, roles } => return self.product_rows(formula, key, left, right, roles),
            Source::Read { binding } => {
                let relation = self.read(binding)?;
                let alias = self.alias("q");
                let rows = Rows::new(relation, &alias, vec![(key.to_owned(), Binding::Read { binding: binding.clone() })]);
                return Ok(vec![Scope::new(self.add_rows(rows))]);
            }
            Source::Unit
            | Source::Nominal {
                domain:
                    crate::semantic_plan::Type::Base(crate::semantic_plan::identity::BaseIdentity::Builtin(
                        crate::semantic_plan::identity::BuiltinKind::Unit,
                    )),
            }
            // The groups of a population without a key: one group.
            | Source::Group { group_key: None, .. } => return Ok(vec![self.unit(key.to_owned())]),
            _ => return self.recovered_selects(formula, source, key, conditions),
        };
        for scope in &mut scopes {
            if self.rows(scope.rows).binding(key).is_none() {
                let binding = self
                    .rows(scope.rows)
                    .binding(&below)
                    .cloned()
                    .ok_or_else(|| {
                        crate::CoreError::Internal("rows without their population".into())
                    })?;
                scope.rows = self.bind(scope.rows, key, binding);
            }
        }
        Ok(scopes)
    }

    /// Whether the narrowing engine decides a filter predicate on the facts
    /// of a part (`false`: the part passes no filter).
    fn decided_on_part(
        &mut self,
        predicate: &crate::semantic_plan::Expr,
        part: &Arc<super::scope::Part>,
    ) -> Result<Option<bool>> {
        let crate::semantic_plan::Expr::Input(cell) = predicate else {
            return Ok(None);
        };
        let truth =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool)
                .literal(&true.into())?;
        Ok(match self.assuming(&[*cell], part)?.pop().flatten() {
            Some(dtype) if dtype.disjoint(&truth)? => Some(false),
            Some(dtype) if dtype.subtype(&truth)? => Some(true),
            _ => None,
        })
    }

    /// The select `scope` with the conditions of a filter predicate, read on
    /// its rows before the filter. A range of instants on a stored column is
    /// a condition of the table read.
    fn filter(
        &mut self,
        formula: &CellFormula,
        predicate: &crate::semantic_plan::Expr,
        mut scope: Scope,
    ) -> Result<Scope> {
        let conjuncts = self.conjuncts(formula, predicate)?;
        // A condition is evaluated on candidate rows: a window in it is
        // computed over its population before the filter, never in `WHERE`.
        let rows = self.before_window(scope.rows);
        let mut parts = Vec::new();
        for (formula, predicate) in &conjuncts {
            let condition = self.expr(formula, predicate, rows)?.sql;
            let range = self.time_range(formula, predicate, &condition, rows)?;
            parts.push((condition, range));
        }
        // A total conjunct already enforced at the input is TRUE on every
        // fact of this population. Remove it before constructing the
        // short-circuit expression, so its enclosing guard is the only test.
        if parts.len() > 1 && parts.iter().any(|(condition, _)| condition.row_may_raise()) {
            parts.retain(|(condition, _)| {
                condition.row_may_raise()
                    || !scope.read_conditions.iter().chain(&scope.local_read_conditions).any(
                        |prior| prior == condition || matches!(
                            (prior.as_column(), condition.as_column()),
                            (Some(prior), Some(current))
                                if prior.relation == current.relation && prior.name == current.name
                        ),
                    )
            });
        }
        // If more than one conjunct remains and a part may fail, preserve
        // the expression's own evaluation order.
        if parts.len() > 1
            && parts
                .iter()
                .any(|(condition, _)| condition.row_may_raise())
        {
            let condition = self.expr(formula, predicate, rows)?.sql;
            parts = vec![(condition, false)];
        }
        for (mut condition, mut range) in parts {
            // SQL AND does not guard evaluation. An inner fallible filter
            // is evaluated only on facts surviving the outer population.
            if condition.row_may_raise() {
                if scope.conditions.is_empty() && !scope.has_read_conditions() {
                    scope.first_fallible_filter = Some(condition.clone());
                } else {
                    condition = self
                        .on_population(super::value::Value::plain(condition), &scope)
                        .sql;
                    // The latest guarded result subsumes earlier fallible tests.
                    // Total conjuncts remain independent scan predicates.
                    scope.conditions.retain(|test| {
                        Some(test) == scope.first_fallible_filter.as_ref()
                            || !test.row_may_raise()
                    });
                    scope.guarded_read_conditions = (
                        scope.read_conditions.len(),
                        scope.local_read_conditions.len(),
                    );
                    range = false;
                }
            }
            let current = self.rows(rows);
            let mut local = !condition.reads_lookup()
                && !condition.contains_window()
                && !condition.row_may_raise()
                && current
                    .bindings
                    .iter()
                    .any(|(_, binding)| matches!(binding, Binding::Read { .. }));
            condition.visit_columns(&mut |column| {
                local &= Some(column.relation.as_str()) == current.alias()
            });
            if range {
                scope.read_conditions.push(condition);
            } else if local {
                scope.local_read_conditions.push(condition);
            } else {
                scope.conditions.push(condition);
            }
        }
        scope.rows = self.filtered(scope.rows);
        Ok(scope)
    }

    /// The rows of a product of populations: the rows of one joined to every
    /// row of the other (Unit has one fact and adds no row). The fact of a
    /// row is the tuple of its roles' facts, each read on its own rows.
    fn product_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        left: &Source,
        right: &Source,
        roles: &[String],
    ) -> Result<Vec<Scope>> {
        // The fact of a row is laid out as a tuple of the product's roles.
        let layout = match roles {
            [] => crate::sql::relation::Shape::Product {
                roles: None,
                arity: 2,
            },
            roles => self.shape(crate::formula::ValueShape::Roles(roles.to_vec())),
        };
        let lefts = self.product_side(formula, left, key, false)?;
        let rights = self.product_side(formula, right, key, true)?;
        let right_key = self.population_key(right, formula)?;
        let mut scopes = Vec::new();
        // Every row of one side joins every row of the other; a side with
        // parts gives one select per part.
        for (left_scope, left_fact) in &lefts {
            for (right_scope, right_fact) in &rights {
                let mut right_fact = right_fact.clone();
                let mut combined = match (left_scope.clone(), right_scope.clone()) {
                    (None, None) => self.unit(Source::Unit.population_key()?),
                    (Some(scope), None) | (None, Some(scope)) => scope,
                    (Some(mut combined), Some(other)) => {
                        // The rows of one population on both sides (a self
                        // product) are two relations of the select.
                        let mut other = other;
                        right_fact = self.fact_of(&right_key, other.rows)?;
                        let theirs = self.rows(other.rows).clone();
                        // The rows of the product take the part of the one side
                        // that has one. With parts on both sides the assumption
                        // of either would hold of one role only: the rows take
                        // none, and each role's fact keeps its part on its own
                        // rows.
                        match (self.rows(combined.rows).part.clone(), theirs.part.clone()) {
                            (None, Some(part)) => combined.rows = self.in_part(combined.rows, part),
                            (Some(_), Some(_)) => combined.rows = self.without_part(combined.rows),
                            _ => {}
                        }
                        let alias = theirs
                            .alias()
                            .ok_or_else(|| {
                                crate::CoreError::Internal("product side without rows".into())
                            })?
                            .to_owned();
                        combined.joins.push(crate::sql::relation::JoinClause::Cross(
                            From::aliased(theirs.relation.clone(), &alias),
                        ));
                        combined.joins.append(&mut other.joins);
                        combined.conditions.append(&mut other.conditions);
                        combined.conditions.append(&mut other.read_conditions);
                        combined.conditions.append(&mut other.local_read_conditions);
                        combined.guarded_read_conditions = (0, 0);
                        combined.first_fallible_filter = None;
                        combined
                    }
                };
                let fact = Value {
                    sql: Sql::value(
                        crate::sql::relation::ValueOp::Product(layout),
                        [left_fact.sql.clone(), right_fact.sql.clone()],
                    ),
                    shape: super::value::Shape::Tuple(
                        layout,
                        vec![left_fact.clone(), right_fact.clone()],
                    ),
                };
                combined.rows = self.bind(combined.rows, key, Binding::Product { fact });
                scopes.push(combined);
            }
        }
        Ok(scopes)
    }

    /// The select `scope` over its rows under a new alias.
    fn realiased(&mut self, mut scope: Scope) -> Scope {
        let mut rows = self.rows(scope.rows).clone();
        let Some(old) = rows.alias().map(str::to_owned) else {
            return scope;
        };
        let alias = self.alias("q");
        rows.origin = None;
        rows.access = super::scope::Access::Alias(alias.clone());
        let rename = |value: &mut Sql| {
            value.map_columns(&|column| {
                (column.relation == old).then(|| column.at(&alias, &column.name))
            })
        };
        scope.conditions.iter_mut().for_each(rename);
        scope.first_fallible_filter.iter_mut().for_each(rename);
        scope.read_conditions.iter_mut().for_each(rename);
        scope.local_read_conditions.iter_mut().for_each(rename);
        scope.rows = self.add_rows(rows);
        scope
    }

    /// The selects of one side of a product with the fact of their rows:
    /// Unit is one fact without rows.
    fn product_side(
        &mut self,
        formula: &CellFormula,
        side: &Source,
        product: &str,
        right: bool,
    ) -> Result<Vec<(Option<Scope>, Value)>> {
        let side_key = self.population_key(side, formula)?;
        let unit = Source::Unit.population_key()?;
        let nominal_unit = Source::Nominal {
            domain: crate::semantic_plan::Type::builtin(
                crate::semantic_plan::identity::BuiltinKind::Unit,
            ),
        }
        .population_key()?;
        if side_key == unit || side_key == nominal_unit {
            let fact = Sql::value(
                crate::sql::relation::ValueOp::Product(crate::sql::relation::Shape::Unit),
                [],
            );
            return Ok(vec![(None, Value::plain(fact))]);
        }
        let mut sides = Vec::new();
        self.product_path.push(ProductRole {
            product: product.to_owned(),
            right,
        });
        let rows = self.rows_of(formula, side, &[]);
        self.product_path.pop();
        for scope in rows? {
            // A recovered population may reuse rows, but each occurrence in
            // a product is a separate role. Give terminal sides fresh aliases
            // before combining them; nested products already did this for
            // each of their roles, including those in their joins.
            let scope = if scope.joins.is_empty()
                && !matches!(
                    self.rows(scope.rows).binding(&side_key),
                    Some(Binding::Product { .. })
                ) {
                self.realiased(scope)
            } else {
                scope
            };
            let fact = self.fact_of(&side_key, scope.rows)?;
            sides.push((Some(scope), fact));
        }
        Ok(sides)
    }

    /// The rows of a union of disjoint populations: the rows of each member,
    /// whose facts belong to that member and to none of the others.
    fn union_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        members: &[Source],
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        // A member listed twice adds no facts.
        let mut keys = Vec::new();
        let mut distinct = Vec::new();
        for member in members {
            let key = self.population_key(member, formula)?;
            if !keys.contains(&key) {
                keys.push(key);
                distinct.push(member.clone());
            }
        }
        let members = distinct.as_slice();
        // Members are parts only when no fact belongs to two of them.
        let mut types = Vec::new();
        for member in members {
            types.push(match member {
                Source::Nominal { domain } => domain.clone(),
                Source::Input(cell) => match self.fetch().read(cell)?.1.r#type {
                    StaticType::Set(dtype) => dtype,
                    _ => return defect("a union member without a set type"),
                },
                filter @ Source::Filter { .. } => match nominal_of(filter) {
                    Some(domain) => domain.clone(),
                    None => return self.overlapping_rows(formula, key, members, conditions),
                },
                _ => return defect("a union member without a set type"),
            });
        }
        for (index, dtype) in types.iter().enumerate() {
            for other in &types[index + 1..] {
                if !dtype.disjoint(other)? {
                    return self.overlapping_rows(formula, key, members, conditions);
                }
            }
        }
        let mut scopes = Vec::new();
        for (index, member) in members.iter().enumerate() {
            // The other members and, for a member that is a union, its own
            // members: the facts of this member belong to none of them.
            let mut others = Vec::new();
            for (other, member) in members.iter().enumerate() {
                if other == index {
                    continue;
                }
                others.push(keys[other].clone());
                if let Source::Union(inner) =
                    crate::semantic_plan::values::resolve_source(member, formula, self.fetch())?
                {
                    for part in inner {
                        others.push(self.population_key(&part, formula)?);
                    }
                }
            }
            for mut scope in self.rows_of(formula, member, conditions)? {
                let binding = self
                    .rows(scope.rows)
                    .binding(&keys[index])
                    .cloned()
                    .ok_or_else(|| {
                        crate::CoreError::Internal("rows without their population".into())
                    })?;
                scope.rows = self.bind(scope.rows, key, binding);
                // A part of a member (a nested union) keeps its own part and
                // is outside the other members too.
                let part = match self.rows(scope.rows).part.clone() {
                    Some(part) => {
                        let mut part = (*part).clone();
                        part.population.excluded.extend(others.iter().cloned());
                        part.population.parents.push(key.to_owned());
                        part
                    }
                    None => super::scope::Part {
                        facts: None,
                        population: crate::semantic_plan::evaluation::PartPopulation {
                            included: keys[index].clone(),
                            parents: vec![key.to_owned()],
                            domain: Some(types[index].clone()),
                            excluded: others.clone(),
                        },
                    },
                };
                scope.rows = self.in_part(scope.rows, Arc::new(part));
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }

    /// The rows of a union whose members may share facts: its resolved
    /// members (nested unions flattened, repeats dropped) as filters over the
    /// populations they narrow. Members over one population are the facts
    /// that pass either filter (all of them when one member is unfiltered).
    fn overlapping_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        members: &[Source],
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let resolved = crate::semantic_plan::values::resolve_source(
            &Source::Union(members.to_vec()),
            formula,
            self.fetch(),
        )?;
        let members = match resolved {
            Source::Union(parts) => parts,
            single => vec![single],
        };
        let mut kept: Vec<(String, Source, Vec<crate::semantic_plan::Expr>)> = Vec::new();
        // A filter of a union is the union of the filters of its members.
        let mut narrowed = Vec::new();
        for member in members {
            match filter_chain(member) {
                (Source::Union(inner), predicates) => {
                    narrowed.extend(inner.into_iter().map(|member| (member, predicates.clone())))
                }
                single => narrowed.push(single),
            }
        }
        for (base, predicates) in narrowed {
            let base_key = self.population_key(&base, formula)?;
            match kept.iter_mut().find(|(known, _, _)| *known == base_key) {
                Some(known) => {
                    known.2 = match (known.2.is_empty(), predicates.is_empty()) {
                        (true, _) | (_, true) => Vec::new(),
                        _ => vec![disjunction(
                            conjunction(std::mem::take(&mut known.2)),
                            conjunction(predicates),
                        )],
                    };
                }
                None => kept.push((base_key, base, predicates)),
            }
        }
        // Members of disjoint bases are parts of the union. A member whose
        // base lies inside an earlier member's base keeps only the facts the
        // earlier member does not hold (where its predicates fail); one
        // inside an unfiltered earlier member adds no facts.
        let mut types = Vec::new();
        for (_, base, _) in &kept {
            let Some(domain) = nominal_of(base) else {
                if kept.len() > 1 {
                    return self.value_union_rows(formula, key, &kept, conditions);
                }
                types.push(None);
                continue;
            };
            types.push(Some(domain.clone()));
        }
        // A member containing another comes first.
        let mut order = (0..kept.len()).collect::<Vec<_>>();
        let mut moved = true;
        while moved {
            moved = false;
            for position in 0..order.len().saturating_sub(1) {
                if let (Some(left), Some(right)) =
                    (&types[order[position]], &types[order[position + 1]])
                {
                    if left.subtype(right)? && !right.subtype(left)? {
                        order.swap(position, position + 1);
                        moved = true;
                    }
                }
            }
        }
        let kept = order
            .iter()
            .map(|index| kept[*index].clone())
            .collect::<Vec<_>>();
        let types = order
            .iter()
            .map(|index| types[*index].clone())
            .collect::<Vec<_>>();
        // Members of pairwise disjoint bases: the parts of a union.
        let mut disjoint = true;
        for (index, left) in types.iter().enumerate() {
            for right in &types[index + 1..] {
                disjoint &= match (left, right) {
                    (Some(left), Some(right)) => left.disjoint(right)?,
                    _ => false,
                };
            }
        }
        if disjoint && kept.len() > 1 {
            let mut sources = Vec::new();
            for (_, base, predicates) in &kept {
                sources.push(match predicates.is_empty() {
                    true => base.clone(),
                    false => Source::Filter {
                        input: Box::new(base.clone()),
                        predicate: conjunction(predicates.clone()),
                        proof: None,
                    },
                });
            }
            let source = Source::Union(sources);
            let below = self.population_key(&source, formula)?;
            let mut scopes = self.rows_of(formula, &source, conditions)?;
            for scope in &mut scopes {
                let binding = self
                    .rows(scope.rows)
                    .binding(&below)
                    .cloned()
                    .ok_or_else(|| {
                        crate::CoreError::Internal("rows without their population".into())
                    })?;
                scope.rows = self.bind(scope.rows, key, binding);
            }
            return Ok(scopes);
        }
        // Members that overlap with neither containing the other are not
        // parts: the rows are the distinct facts of all members.
        for (index, own) in types.iter().enumerate() {
            for other in &types[..index] {
                if let (Some(own), Some(other)) = (own, other) {
                    if !own.disjoint(other)? && !own.subtype(other)? {
                        return self.value_union_rows(formula, key, &kept, conditions);
                    }
                }
            }
        }
        let mut scopes = Vec::new();
        for (index, (_, base, predicates)) in kept.iter().enumerate() {
            let mut excluded = Vec::new();
            let mut empty = false;
            for (earlier, (_, _, earlier_predicates)) in kept[..index].iter().enumerate() {
                let (Some(own), Some(other)) = (&types[index], &types[earlier]) else {
                    continue;
                };
                if own.disjoint(other)? {
                    continue;
                }
                match earlier_predicates.is_empty() {
                    true => empty = true,
                    false => excluded.push(conjunction(earlier_predicates.clone())),
                }
            }
            if empty {
                continue;
            }
            let source = match predicates.is_empty() {
                true => base.clone(),
                false => Source::Filter {
                    input: Box::new(base.clone()),
                    predicate: conjunction(predicates.clone()),
                    proof: None,
                },
            };
            let below = self.population_key(&source, formula)?;
            for mut scope in self.rows_of(formula, &source, conditions)? {
                for predicate in &excluded {
                    let holds = self.expr(formula, predicate, scope.rows)?.sql;
                    let holds = Sql::native(NativeOp::Coalesce, [holds, Sql::bool(false)]);
                    scope.conditions.push(Sql::unary(
                        crate::sql::relation::Unary::Not,
                        holds,
                        true,
                    ));
                }
                let binding = self
                    .rows(scope.rows)
                    .binding(&below)
                    .cloned()
                    .ok_or_else(|| {
                        crate::CoreError::Internal("rows without their population".into())
                    })?;
                scope.rows = self.bind(scope.rows, key, binding);
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }

    /// The rows of a union whose members may share facts and are not parts
    /// (computed populations, or sets that overlap with neither containing
    /// the other): the distinct facts of all members, laid out alike, in one
    /// CTE whose rows hold them as values.
    fn value_union_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        members: &[(String, Source, Vec<crate::semantic_plan::Expr>)],
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let mut inputs = Vec::new();
        for (_, base, predicates) in members {
            let source = match predicates.is_empty() {
                true => base.clone(),
                false => Source::Filter {
                    input: Box::new(base.clone()),
                    predicate: conjunction(predicates.clone()),
                    proof: None,
                },
            };
            let below = self.population_key(&source, formula)?;
            for scope in self.rows_of(formula, &source, conditions)? {
                let fact = self.fact_of(&below, scope.rows)?;
                inputs.push((scope, fact));
            }
        }
        let facts = inputs
            .iter()
            .map(|(_, fact)| fact.clone())
            .collect::<Vec<_>>();
        let mut laid = self.alike(&facts);
        let kinds = laid
            .iter()
            .map(Sql::physical)
            .collect::<std::collections::BTreeSet<_>>();
        if kinds.len() > 1 {
            let common = kinds
                .iter()
                .copied()
                .reduce(PhysicalType::common)
                .ok_or_else(|| crate::CoreError::Internal("union without values".into()))?;
            laid = laid
                .into_iter()
                .map(|value| {
                    if common != PhysicalType::Variant {
                        return crate::sql::scalar::widen(&value, value.physical(), common)
                            .map_err(super::Failure::from);
                    }
                    let others = kinds
                        .iter()
                        .filter(|kind| **kind != value.physical())
                        .map(|kind| (Sql::bool(false), crate::sql::scalar::typed_null(*kind)))
                        .collect::<Vec<_>>();
                    Ok(Sql::case(others, value))
                })
                .collect::<Result<Vec<_>>>()?;
        }
        let physical = laid[0].physical();
        // The fact read back keeps the shape the members share: the tagged
        // layout of facts of several bases, else the shape of a member.
        let template = match super::value::alike_tagged(&facts) {
            true => Value {
                sql: laid[0].clone(),
                shape: super::value::Shape::Tagged,
            },
            false => Value {
                sql: laid[0].clone(),
                shape: facts[0].shape.clone(),
            },
        };
        let mut selects = Vec::new();
        for ((scope, _), fact) in inputs.into_iter().zip(laid) {
            selects.push(self.select(vec![fact.aliased("value")], scope)?);
        }
        let relation = self.cte(&Query::union(selects, false), "facts")?;
        let alias = self.alias("q");
        let mut rows = Rows::new(
            relation,
            &alias,
            vec![(
                key.to_owned(),
                Binding::Value {
                    physical,
                    group: Some(std::sync::Arc::new(template.clone())),
                },
            )],
        );
        rows.domain = match template.bases().as_slice() {
            [base] if !template.tagged() => Some(base.clone()),
            _ => None,
        };
        Ok(vec![Scope::new(self.add_rows(rows))])
    }

    /// The conjuncts of a filter predicate: rows pass a conjunction exactly
    /// when they pass each part, so `a:and_(b)` gives two conditions.
    fn conjuncts(
        &mut self,
        formula: &CellFormula,
        predicate: &Expr,
    ) -> Result<Vec<(CellFormula, Expr)>> {
        let mut parts = Vec::new();
        self.collect_conjuncts(formula, predicate, &mut HashSet::new(), &mut parts)?;
        Ok(parts)
    }

    fn collect_conjuncts(
        &mut self,
        formula: &CellFormula,
        predicate: &Expr,
        seen: &mut HashSet<(CellId, Option<CellId>)>,
        parts: &mut Vec<(CellFormula, Expr)>,
    ) -> Result<()> {
        crate::interrupt::planning_charge(1)?;
        crate::interrupt::count_work(crate::interrupt::WorkKind::Conjuncts);
        let identity = match predicate {
            Expr::Input(id) => Some((*id, None)),
            Expr::Apply { function, receiver } => Some((*function, Some(*receiver))),
            _ => None,
        };
        if identity.is_some_and(|identity| !seen.insert(identity)) {
            return Ok(());
        }
        let (resolved_formula, resolved) = self.resolved(formula, predicate)?;
        if let Expr::Node(node) = &resolved {
            if let crate::formula::ExpressionKind::Boolean {
                operator: crate::formula::Operator::And,
                left,
                right,
            } = &node.kind
            {
                self.collect_conjuncts(&resolved_formula, left, seen, parts)?;
                return self.collect_conjuncts(&resolved_formula, right, seen, parts);
            }
        }
        parts.push((formula.clone(), predicate.clone()));
        Ok(())
    }

    /// Whether a filter condition compares a stored instant column of the
    /// current read with a value that reads no column (`<`, `<=`, `>`,
    /// `>=`), and reads no other row.
    fn time_range(
        &mut self,
        formula: &CellFormula,
        predicate: &crate::semantic_plan::Expr,
        condition: &Sql,
        rows: RowsId,
    ) -> Result<bool> {
        use crate::formula::{ExpressionKind, Operator};
        if condition.reads_lookup() {
            return Ok(false);
        }
        let (formula, predicate) = self.resolved(formula, predicate)?;
        let crate::semantic_plan::Expr::Node(node) = &predicate else {
            return Ok(false);
        };
        let ExpressionKind::Compare {
            operator:
                Operator::Less | Operator::LessEqual | Operator::Greater | Operator::GreaterEqual,
            left,
            right,
        } = &node.kind
        else {
            return Ok(false);
        };
        let left = self.expr(&formula, left, rows)?.sql;
        let right = self.expr(&formula, right, rows)?.sql;
        let current = self.rows(rows).clone();
        let alias = current.alias().map(str::to_owned);
        let stored = |value: &Sql| {
            value
                .as_column()
                .is_some_and(|column| Some(column.relation.as_str()) == alias.as_deref())
                && value.physical() == PhysicalType::Timestamp
        };
        let free = super::value::constant;
        let read = current
            .bindings
            .iter()
            .any(|(_, binding)| matches!(binding, Binding::Read { .. }));
        Ok(read && ((stored(&left) && free(&right)) || (stored(&right) && free(&left))))
    }

    /// The selects over a recovered population: its rows, or the rows of
    /// each part its filters can keep.
    fn recovered_selects(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        key: &str,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let Some((_, recovery)) = self.store.selected_recovery(key)? else {
            let resolved =
                crate::semantic_plan::values::resolve_source(source, formula, self.fetch())?;
            // A declared dimension without a selected implementation has no
            // rows to read: the model does not say where its facts are.
            if let Source::Nominal { domain } = resolved {
                let shown = crate::read_model::TypePresentation::active(&self.diagnostic_path)?
                    .with_definitions(self.store, &domain)?;
                let definition = shown
                    .definition
                    .and_then(|place| self.store.diagnostic_place(&place));
                let place = definition
                    .as_ref()
                    .map(|place| format!(" ({place})"))
                    .unwrap_or_default();
                let population = format!("{}{place}", shown.name);
                return Err(super::Failure::NoStorage {
                    message: format!("no storage is selected for set {population}"),
                    population: shown.name,
                    definition,
                });
            }
            return defect("a non-nominal population sent to recovery without an implementation");
        };
        if recovery.parts.is_empty() {
            return Ok(vec![Scope::new(self.recovered_rows(key)?)]);
        }
        let parts = super::reads::selected_parts(
            &recovery,
            conditions,
            &mut self.evaluator,
            &mut self.fetch,
        )?;
        self.part_rows(key, &recovery, parts)
    }

    /// The one row of the Unit population.
    fn unit(&mut self, key: String) -> Scope {
        let row = Select::new(vec![Sql::bool(true).aliased("value")]);
        let relation = self.name_cte(&row.query(), "unit");
        let alias = self.alias("q");
        let rows = Rows::new(
            relation,
            &alias,
            vec![(
                key,
                Binding::Value {
                    physical: PhysicalType::Bool,
                    group: None,
                },
            )],
        );
        Scope::new(self.add_rows(rows))
    }

    /// The rows of each part of a recovered union that filters with
    /// `conditions` can keep (`reads::selected_parts`), with the assumption
    /// about the part their facts belong to.
    pub(super) fn part_rows(
        &mut self,
        key: &str,
        recovery: &crate::storage::bindings::Recovery,
        super::reads::Parts { selection, facts }: super::reads::Parts,
    ) -> Result<Vec<Scope>> {
        // The partition constructor in derivation returns joins=[], while
        // the vertical-table constructor returns parts=[].
        if !recovery.joins.is_empty() {
            return defect("a recovered union with joined tables");
        }
        let union = recovery.population.cell(self.store)?;
        let (union_formula, union_value) = self.fetch().read(&union)?;
        let Plan::Set {
            source: Some(union_source),
            ..
        } = &union_value.value
        else {
            return defect("a recovered union without a population");
        };
        let union_key = self.population_key(union_source, &union_formula)?;
        // The population of each part: its read, possibly filtered.
        let mut populations = Vec::new();
        for part in &recovery.parts {
            let cell = part.population.cell(self.store)?;
            let (formula, value) = self.fetch().read(&cell)?;
            let Plan::Set {
                source: Some(source),
                ..
            } = value.value
            else {
                return defect("a part without a population");
            };
            let key = self.population_key(&source, &formula)?;
            // Each read represents its declared logical set. Keep that
            // part's semantic bound rather than the union of every part.
            let domain = match value.r#type {
                StaticType::Set(dtype) => Some(dtype),
                _ => None,
            };
            populations.push((formula, source, key, domain));
        }
        let empty = selection.is_empty();
        let selected = if empty { vec![0] } else { selection };
        let fields = Arc::new(self.store.recovery_fields(recovery)?);
        let domain = self.recovered_domain(recovery)?;
        let mut parts = Vec::new();
        for index in selected {
            let (formula, source, part_key, fact_type) = populations[index].clone();
            // Every derived part is one table read plus row filters.
            let mut scopes = self.rows_of(&formula, &source, &[])?;
            let (Some(mut scope), true) = (scopes.pop(), scopes.is_empty()) else {
                return defect("a part of a recovered union of several selects");
            };
            // The inverse chooses this logical part of a shared carrier.
            // Its membership test stays with the part; later population
            // filters still enter the physical scan through their own channel.
            scope.conditions.append(&mut scope.local_read_conditions);
            let identity = (scope.rows, key.to_owned(), index);
            if let Some(&known) = self.parts.get(&identity) {
                scope.rows = known;
                if empty {
                    scope.conditions.push(Sql::bool(false));
                }
                parts.push(scope);
                continue;
            }
            let recovered = Binding::Recovered {
                fields: fields.clone(),
                joins: Arc::new(Vec::new()),
            };
            let mut rows = self.rows(scope.rows).clone();
            rows.bindings.push((union_key.clone(), recovered.clone()));
            rows.bindings.push((key.to_owned(), recovered));
            rows.identity = Some(recovery.identity.clone()).filter(|identity| !identity.is_empty());
            rows.domain = domain.clone();
            rows.fact_value = recovery
                .fact_value
                .iter()
                .map(|projection| (projection.path.clone(), projection.field.clone()))
                .collect();
            let excluded = populations
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, (_, _, key, _))| key.clone())
                .collect();
            rows.part = Some(Arc::new(super::scope::Part {
                facts: facts[index].clone(),
                population: crate::semantic_plan::evaluation::PartPopulation {
                    included: part_key,
                    parents: vec![key.to_owned(), union_key.clone()],
                    domain: fact_type.clone(),
                    excluded,
                },
            }));
            scope.rows = self.add_rows(rows);
            self.parts.insert(identity, scope.rows);
            if empty {
                scope.conditions.push(Sql::bool(false));
            }
            parts.push(scope);
        }
        Ok(parts)
    }

    /// The rows of a recovered population: the read its recovery selects,
    /// bound to the population and to the read. Interned per population.
    pub(super) fn recovered_rows(&mut self, key: &str) -> Result<RowsId> {
        if let Some(known) = self.recovered.get(key) {
            return Ok(*known);
        }
        let Some((_, recovery)) = self.store.selected_recovery(key)? else {
            return defect("recovered rows requested without a selected recovery");
        };
        if !recovery.parts.is_empty() {
            return defect("recovered rows requested for a partitioned recovery");
        }
        // The rows of the recovered population: its read, or the rows its
        // filters keep, read as one relation that keeps the read's columns.
        let population = recovery.population.cell(self.store)?;
        let (formula, value) = self.fetch().read(&population)?;
        let Plan::Set {
            source: Some(source),
            ..
        } = value.value
        else {
            return defect("a recovered population without a source");
        };
        // An unpartitioned recipe's own population is one table read with
        // filters. Vertical tables live in recovery.joins, not Scope.joins.
        let mut scopes = self.rows_of(&formula, &source, &[])?;
        let (Some(mut scope), true) = (scopes.pop(), scopes.is_empty()) else {
            return defect("a recovered population of several selects");
        };
        // A storage inverse defines the source's own facts, just as a part
        // inverse does. It is not a later population filter on that source.
        scope.conditions.append(&mut scope.local_read_conditions);
        if !scope.joins.is_empty() || self.rows(scope.rows).part.is_some() {
            return defect("a recovered population whose rows are joined");
        }
        let mut rows = self.rows(scope.rows).clone();
        if !scope.conditions.is_empty() || scope.has_read_conditions() {
            let alias = rows
                .alias()
                .ok_or_else(|| {
                    crate::CoreError::Internal("a recovered population of found rows".into())
                })?
                .to_owned();
            let projection = Select::new(vec![Sql::all_columns(&alias)]);
            let query = self.select_from(projection, scope, Vec::new())?;
            rows.relation = self.cte(&query, "population")?;
            rows.access = super::scope::Access::Alias(self.alias("q"));
        }
        let fields = Arc::new(self.store.recovery_fields(&recovery)?);
        rows.bindings.push((
            key.to_owned(),
            Binding::Recovered {
                fields,
                joins: Arc::new(recovery.joins.clone()),
            },
        ));
        rows.optional = false;
        rows.identity = Some(recovery.identity.clone()).filter(|identity| !identity.is_empty());
        rows.fact_value = recovery
            .fact_value
            .iter()
            .map(|projection| (projection.path.clone(), projection.field.clone()))
            .collect();
        rows.domain = self.recovered_domain(&recovery)?;
        rows.whole = Some(key.to_owned());
        let id = self.add_rows(rows);
        self.recovered.insert(key.to_owned(), id);
        Ok(id)
    }

    /// The base of the facts of a recovered population, when it is one.
    fn recovered_domain(
        &mut self,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<Option<crate::semantic_plan::identity::BaseIdentity>> {
        let target = recovery.target.cell(self.store)?;
        let StaticType::Set(dtype) = self.fetch().read(&target)?.1.r#type else {
            return Ok(None);
        };
        Ok(super::stored::nominal_domain(&dtype)?)
    }

    /// The relation of a physical read, registered for `finish`.
    pub(super) fn read(&mut self, binding: &str) -> Result<RelationRef> {
        if let Some(read) = self.reads.reads.get(binding) {
            return Ok(RelationRef::Cte(read.name.clone()));
        }
        let store = self.store;
        let checked = store.checked_physical_binding(binding)?.ok_or_else(|| {
            crate::CoreError::Internal("selected physical source no longer exists".into())
        })?;
        let Contract::Representation(source) = checked.contract else {
            return defect("implementation read is not a representation");
        };
        let mut members = BTreeMap::new();
        for (name, cell) in columns(store, &source.selection.cell(store)?)? {
            let (_, value) = self.fetch().read(&cell)?;
            let (Plan::Metric(plan), StaticType::Metric(dtype)) = (value.value, value.r#type)
            else {
                return defect("physical column is not a metric");
            };
            let physical = PhysicalType::logical(&dtype.result)?;
            // A column of values of different physical types is read with
            // the kind of each value (`TYPEOF`) in the read.
            let stored_key = match physical {
                PhysicalType::Variant => super::stored::stored_key(&dtype.result)?,
                _ => None,
            };
            members.insert(
                name.clone(),
                Column {
                    name: name.clone(),
                    kind: dtype.result.storage_kind()?,
                    nullable: plan.properties.nullable,
                    physical_type: Some(physical),
                    physical: Some(name),
                    stored_key,
                    ..Default::default()
                },
            );
        }
        let (storage, key) = match source.storage {
            Storage::Table {
                database, table, ..
            } => {
                let key = store
                    .row_key(binding)?
                    .ok_or_else(|| {
                        crate::CoreError::Internal(
                            "implementation read is not a representation".into(),
                        )
                    })?
                    .parts
                    .into_iter()
                    .map(|part| part.name)
                    .collect();
                (ReadStorage::Table(format!("{database}.{table}")), key)
            }
            Storage::Finite { rows } => (ReadStorage::Rows(rows), Vec::new()),
        };
        let name = self.cte_name(&format!("read_{}", &binding[..12.min(binding.len())]));
        self.reads.reads.insert(
            binding.to_owned(),
            Read {
                name: name.clone(),
                storage,
                key,
                members,
                demanded: Default::default(),
                raw: Default::default(),
                variants: Vec::new(),
            },
        );
        Ok(RelationRef::Cte(name))
    }

    /// A table read filtered in its scan by `predicates` on its rows
    /// (columns of `alias`); a catalog has no scan to filter.
    pub(super) fn filtered_read(
        &mut self,
        binding: &str,
        source: &RelationRef,
        alias: &str,
        predicates: Vec<Sql>,
        project_guard: bool,
    ) -> Result<Option<(RelationRef, Option<String>)>> {
        let read =
            self.reads.reads.get(binding).ok_or_else(|| {
                crate::CoreError::Internal("filter of an unregistered read".into())
            })?;
        if !matches!(read.storage, ReadStorage::Table(_))
            || source != &RelationRef::Cte(read.name.clone())
        {
            // Do not replace an already filtered/materialized population or
            // cross a window boundary by returning to its original carrier.
            return Ok(None);
        }
        let name = self.cte_name(&format!("read_{}", &binding[..12.min(binding.len())]));
        let read =
            self.reads.reads.get_mut(binding).ok_or_else(|| {
                crate::CoreError::Internal("filter of an unregistered read".into())
            })?;
        let ReadStorage::Table(table) = &read.storage else {
            unreachable!("checked above");
        };
        let raw = crate::sql::table_alias(table);
        let predicates = predicates
            .into_iter()
            .map(|mut predicate| {
                predicate.map_columns(&|column| {
                    (column.relation == alias).then(|| column.at(&raw, &column.name))
                });
                predicate
            })
            .collect();
        let guard = project_guard.then(|| {
            let mut column = "__typeql_read_guard".to_owned();
            while read.members.contains_key(&column) {
                column.push('_');
            }
            column
        });
        if let Some((name, _, existing)) = read
            .variants
            .iter_mut()
            .find(|(_, conditions, _)| conditions == &predicates)
        {
            if existing.is_none() {
                *existing = guard.clone();
            }
            return Ok(Some((RelationRef::Cte(name.clone()), guard)));
        }
        read.variants
            .push((name.clone(), predicates, guard.clone()));
        Ok(Some((RelationRef::Cte(name), guard)))
    }

    /// The stored value of a column as it is, without reading its kinds.
    pub(super) fn raw_column(&mut self, binding: &str, rows: &Rows, name: &str) -> Result<Sql> {
        let read =
            self.reads.reads.get_mut(binding).ok_or_else(|| {
                crate::CoreError::Internal("column of an unregistered read".into())
            })?;
        let Some(column) = read.members.get(name) else {
            return defect("column outside the representation");
        };
        let nullable = column.nullable;
        read.raw.insert(name.to_owned());
        Ok(rows.at(
            &format!("__typeql_stored_{name}"),
            PhysicalType::Variant,
            nullable,
        ))
    }

    /// A stored column of a read, demanded from its CTE.
    pub(super) fn column(&mut self, binding: &str, rows: &Rows, name: &str) -> Result<Sql> {
        let read =
            self.reads.reads.get_mut(binding).ok_or_else(|| {
                crate::CoreError::Internal("column of an unregistered read".into())
            })?;
        let Some(column) = read.members.get(name) else {
            return defect("column outside the representation");
        };
        let physical = column.physical_type.unwrap_or(PhysicalType::Variant);
        if physical == PhysicalType::Variant && column.stored_key.is_none() {
            return unsupported(format!(
                "the column {name} of values without a common layout"
            ));
        }
        let nullable = column.nullable;
        read.demanded.insert(name.to_owned());
        // A mixed column is decoded once, in the read: its typed columns
        // are read back as one logical value.
        if column.stored_key.is_some() {
            return Ok(rows.logical(name));
        }
        Ok(rows.at(name, physical, nullable))
    }
}

#[derive(Default)]
pub(super) struct Reads {
    reads: BTreeMap<String, Read>,
}

struct Read {
    name: String,
    storage: ReadStorage,
    /// Physical names of the row key.
    key: Vec<String>,
    members: BTreeMap<String, Column>,
    demanded: std::collections::BTreeSet<String>,
    /// Mixed columns also read as stored (`__typeql_stored_<name>`).
    raw: std::collections::BTreeSet<String>,
    /// Reads of the same table with predicates in the scan: name and
    /// predicates over the table's columns.
    variants: Vec<(String, Vec<Sql>, Option<String>)>,
}

enum ReadStorage {
    Table(String),
    Rows(Vec<BTreeMap<String, Datum>>),
}

impl Reads {
    pub(super) fn physical_names(&self) -> HashSet<String> {
        self.reads.values().flat_map(|read| read.members.keys().cloned()).collect()
    }

    /// The CTE of every registered read with its demanded columns.
    pub(super) fn finish(
        self,
        used: &std::collections::HashSet<String>,
    ) -> std::result::Result<Vec<(String, Query)>, crate::CoreError> {
        let mut reads = self.reads.into_values().collect::<Vec<_>>();
        reads.sort_by(|a, b| a.name.cmp(&b.name));
        reads
            .into_iter()
            .map(|read| {
                let variants = read
                    .variants
                    .iter()
                    .filter(|(name, _, _)| used.contains(name))
                    .collect::<Vec<_>>();
                let unfiltered = used.contains(&read.name);
                let mut ctes = Vec::new();
                let mut common = Vec::new();
                let alias = "scan";
                let mut forwarded = Vec::new();
                let share = unfiltered || variants.len() > 1;
                if share {
                    if !unfiltered {
                        common.extend(
                            variants[0]
                                .1
                                .iter()
                                .filter(|term| {
                                    variants[1..].iter().all(|variant| variant.1.contains(term))
                                })
                                .cloned(),
                        );
                    }
                    let base = read.query(&common, None)?;
                    if !variants.is_empty() {
                        forwarded = base.forward_projection(alias)?;
                    }
                    ctes.push((read.name.clone(), base));
                }
                for (name, predicates, guard) in variants {
                    let input = if share {
                        let raw = match &read.storage {
                            ReadStorage::Table(table) => crate::sql::table_alias(table),
                            ReadStorage::Rows(_) => {
                                return Err(crate::CoreError::Internal(
                                    "literal rows cannot have table read variants".into(),
                                ));
                            }
                        };
                        let mut residual = predicates
                            .iter()
                            .filter(|term| !common.contains(term))
                            .cloned()
                            .collect::<Vec<_>>();
                        for term in &mut residual {
                            term.map_columns(&|column| {
                                (column.relation == raw).then(|| column.at(alias, &column.name))
                            });
                        }
                        let mut select = Select::new(forwarded.clone());
                        select.from =
                            Some(From::aliased(RelationRef::Cte(read.name.clone()), alias));
                        if let Some(guard) = guard {
                            let predicate = if residual.is_empty() {
                                Sql::bool(true)
                            } else {
                                Sql::predicates(true, false, residual)
                            };
                            select.projection.push(predicate.aliased(guard));
                        } else if !residual.is_empty() {
                            select.clauses.push(Clause::Where(residual));
                        }
                        select.query()
                    } else {
                        read.query(predicates, guard.as_deref())?
                    };
                    if let Some(guard) = guard {
                        let input_name = format!("{name}_guard");
                        ctes.push((input_name.clone(), input));
                        let mut filtered = Select::new(vec![Sql::all_columns("scan")]);
                        filtered.from = Some(From::aliased(RelationRef::Cte(input_name), "scan"));
                        filtered.clauses.push(Clause::Where(vec![Sql::column(
                            "scan",
                            guard,
                            PhysicalType::Bool,
                            true,
                        )]));
                        ctes.push((name.clone(), filtered.query()));
                    } else {
                        ctes.push((name.clone(), input));
                    }
                }
                Ok(ctes)
            })
            .collect::<std::result::Result<Vec<_>, crate::CoreError>>()
            .map(|ctes| ctes.into_iter().flatten().collect())
    }
}

#[test]
fn shared_scan_guard_forwards_columns_through_its_value_stage() {
    use crate::formula::Operator;

    let members = ["id", "amount"]
        .into_iter()
        .map(|name| {
            (
                name.into(),
                Column {
                    name: name.into(),
                    physical_type: Some(PhysicalType::Int),
                    ..Default::default()
                },
            )
        })
        .collect();
    let table = "fixture.ITEM";
    let alias = crate::sql::table_alias(table);
    let amount = Sql::column(&alias, "amount", PhysicalType::Int, false);
    let value = Sql::binary(Operator::Add, amount, Sql::int(1), false);
    let positive = Sql::binary(Operator::Greater, value.clone(), Sql::int(0), false);
    let small = Sql::binary(Operator::Less, value, Sql::int(5), false);
    let reads = Reads {
        reads: BTreeMap::from([(
            "item".into(),
            Read {
                name: "items".into(),
                storage: ReadStorage::Table(table.into()),
                key: vec!["id".into()],
                members,
                demanded: ["id".into(), "amount".into()].into(),
                raw: Default::default(),
                variants: vec![(
                    "filtered".into(),
                    vec![positive, small],
                    Some("guard".into()),
                )],
            },
        )]),
    };
    let used = ["items".into(), "filtered".into()].into();
    let ctes = reads.finish(&used).unwrap();
    let mut select = Select::new(vec![Sql::column("s", "id", PhysicalType::Int, false)]);
    select.from = Some(From::aliased(RelationRef::Cte("filtered".into()), "s"));
    super::super::relation::print(&ctes, &select.query()).unwrap();
}

impl Read {
    /// The projection of a column read from `raw`: a mixed column decoded
    /// by the kind of each value, any other column as stored.
    fn projected(column: &Column, raw: Sql) -> std::result::Result<Sql, crate::CoreError> {
        let Some(layout) = &column.stored_key else {
            return Ok(raw.aliased(&column.name));
        };
        let raw = raw.typed(PhysicalType::Variant);
        let decoded = crate::sql::decode_stored(raw.clone(), layout, &mut Vec::new(), &|path| {
            let value = path
                .iter()
                .copied()
                .fold(raw.clone(), crate::sql::stored_element);
            Some(Sql::call(crate::sql::relation::Call::Typeof, [value]).typed(PhysicalType::Text))
        })?;
        Ok(decoded.aliased(&column.name))
    }

    /// The stored values of the mixed columns read as stored.
    fn stored(
        &self,
        value: &dyn Fn(&Column) -> std::result::Result<Sql, crate::CoreError>,
    ) -> std::result::Result<Vec<Sql>, crate::CoreError> {
        self.raw
            .iter()
            .filter_map(|name| self.members.get(name))
            .map(|column| Ok(value(column)?.aliased(&format!("__typeql_stored_{}", column.name))))
            .collect()
    }

    fn query(
        &self,
        predicates: &[Sql],
        guard: Option<&str>,
    ) -> std::result::Result<Query, crate::CoreError> {
        let demanded = self
            .demanded
            .iter()
            .filter_map(|name| self.members.get(name))
            .collect::<Vec<_>>();
        match &self.storage {
            ReadStorage::Table(table) => {
                let alias = crate::sql::table_alias(table);
                let raw = |column: &Column| {
                    let physical = match column.stored_key {
                        Some(_) => PhysicalType::Variant,
                        None => column.physical_type.unwrap_or(PhysicalType::Variant),
                    };
                    Ok(Sql::column(&alias, &column.name, physical, column.nullable))
                };
                let mut projection = demanded
                    .iter()
                    .map(|column| Self::projected(column, raw(column)?))
                    .collect::<std::result::Result<Vec<_>, crate::CoreError>>()?;
                projection.extend(self.stored(&raw)?);
                if projection.is_empty() {
                    projection.push(Sql::int(1).aliased("__row"));
                }
                if let Some(guard) = guard {
                    projection
                        .push(Sql::predicates(true, false, predicates.to_vec()).aliased(guard));
                }
                let mut select = Select::new(projection);
                select.from = Some(From::aliased(RelationRef::Table(table.clone()), &alias));
                // A row whose whole scalar key is null is not a fact.
                let mut conditions = predicates.to_vec();
                if let [key] = self.key.as_slice() {
                    if let Some(column) = self.members.get(key) {
                        let key = Sql::column(
                            &alias,
                            key,
                            column.physical_type.unwrap_or(PhysicalType::Variant),
                            column.nullable,
                        );
                        conditions.insert(
                            0,
                            Sql::native(
                                NativeOp::IsNull {
                                    negated: true,
                                    wrapped: false,
                                },
                                [key],
                            ),
                        );
                    }
                }
                if !conditions.is_empty() {
                    select.clauses.push(Clause::Where(conditions));
                }
                Ok(select.query())
            }
            ReadStorage::Rows(rows) => {
                let row = |values: Vec<Sql>, empty: bool| {
                    let mut values = values;
                    if values.is_empty() {
                        values.push(Sql::int(1).aliased("__row"));
                    }
                    let mut select = Select::new(values);
                    select.inline = true;
                    if empty {
                        select.clauses.push(Clause::Where(vec![Sql::bool(false)]));
                    }
                    select.query()
                };
                let mut selects = Vec::new();
                for values in rows {
                    let mut projection = Vec::new();
                    let raw = |column: &Column| {
                        catalog_value(column, values.get(&column.name).unwrap_or(&Datum::Null))
                    };
                    for column in &demanded {
                        projection.push(Self::projected(column, raw(column)?)?);
                    }
                    projection.extend(self.stored(&raw)?);
                    selects.push(row(projection, false));
                }
                if selects.is_empty() {
                    let missing = |column: &Column| {
                        let physical = match column.stored_key {
                            Some(_) => PhysicalType::Variant,
                            None => column.physical_type.unwrap_or(PhysicalType::Variant),
                        };
                        Ok(crate::sql::scalar::typed_null(physical).typed(physical))
                    };
                    let mut projection = demanded
                        .iter()
                        .map(|column| Self::projected(column, missing(column)?))
                        .collect::<std::result::Result<Vec<_>, crate::CoreError>>()?;
                    projection.extend(self.stored(&missing)?);
                    selects.push(row(projection, true));
                }
                Ok(Query::union(selects, true))
            }
        }
    }
}

fn catalog_value(column: &Column, value: &Datum) -> std::result::Result<Sql, crate::CoreError> {
    debug_assert!(column.kind != StorageKind::Unknown);
    crate::sql::catalog_value(column, value)
}

fn boolean(
    operator: crate::formula::Operator,
    left: crate::semantic_plan::Expr,
    right: crate::semantic_plan::Expr,
) -> crate::semantic_plan::Expr {
    crate::semantic_plan::Expr::Node(Box::new(crate::formula::Expression {
        meta: Default::default(),
        kind: crate::formula::ExpressionKind::Boolean {
            operator,
            left,
            right,
        },
    }))
}

/// All of the predicates.
fn conjunction(predicates: Vec<crate::semantic_plan::Expr>) -> crate::semantic_plan::Expr {
    let mut predicates = predicates.into_iter();
    let first = predicates.next().expect("a predicate");
    predicates.fold(first, |left, right| {
        boolean(crate::formula::Operator::And, left, right)
    })
}

/// Either predicate.
fn disjunction(
    left: crate::semantic_plan::Expr,
    right: crate::semantic_plan::Expr,
) -> crate::semantic_plan::Expr {
    boolean(crate::formula::Operator::Or, left, right)
}

/// The declared set a resolved population filters, if any.
fn nominal_of(source: &Source) -> Option<&crate::semantic_plan::Type> {
    match source {
        Source::Nominal { domain } => Some(domain),
        Source::Filter { input, .. } => nominal_of(input),
        _ => None,
    }
}

/// A resolved population as the filters over the population they narrow:
/// the predicates of every `Filter` above it, innermost first.
fn filter_chain(source: Source) -> (Source, Vec<crate::semantic_plan::Expr>) {
    let mut predicates = Vec::new();
    let mut current = source;
    while let Source::Filter {
        input, predicate, ..
    } = current
    {
        predicates.push(predicate);
        current = *input;
    }
    predicates.reverse();
    // The filters of the sides of a product filter its rows: each predicate
    // reads the facts of its own side.
    if let Source::Product { left, right, roles } = current {
        let (left, mut left_predicates) = filter_chain(*left);
        let (right, right_predicates) = filter_chain(*right);
        left_predicates.extend(right_predicates);
        left_predicates.extend(predicates);
        return (
            Source::Product {
                left: Box::new(left),
                right: Box::new(right),
                roles,
            },
            left_predicates,
        );
    }
    (current, predicates)
}
