//! Populations as rows: a recovered population is read from the table or
//! catalog its recovery selects; its filters are conditions on the rows.
use super::layout::Value;
use super::scope::{
    Binding, CteRows, HeldRead, PopulationRows, ProductRole, RecoveredBinding, Rows, RowsId, Scope,
};
use super::{defect, unsupported, Planner, Result};
use crate::datum::Datum;
use crate::model::{Column, StorageKind};
use crate::semantic_plan::domains::Decision;
use crate::semantic_plan::values::{Source, StaticType, Value as Plan};
use crate::semantic_plan::{Expr, Type};
use crate::sql::relation::{Clause, Expression, From, NativeOp, Query, RelationRef, Select};
use crate::sql::{scalar::PhysicalType, Sql};
use crate::storage::bindings::{Contract, Storage};
use crate::storage::{CellFormula, CellId};
use std::collections::{BTreeMap, HashMap, HashSet};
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
        self.rows_with_conditions(formula, source, None, &mut conditions.to_vec())
    }

    /// A known population already has its address. The formula still owns
    /// its predicates, including those of a nested or synthetic source.
    pub(super) fn rows_with_conditions(
        &mut self,
        formula: &CellFormula,
        source: &Source,
        address: Option<&str>,
        conditions: &mut Vec<CellId>,
    ) -> Result<Vec<Scope>> {
        crate::interrupt::planning_charge(1)?;
        let key = match address {
            Some(address) => address.to_owned(),
            None => self.population_key(source, formula)?,
        };
        // Keep the canonical logical identity while temporary cells are
        // available. A nested source can share its enclosing formula, so
        // verify the exact population before using that formula's bound.
        if self.store.query_cost.is_some() && !self.reads.populations.contains_key(&key) {
            let id = match source {
                Source::Input(id) => *id,
                _ => formula.id()?,
            };
            if let Some(cell) = self.fetch.get(&id) {
                if matches!(cell.result.value, Plan::Set { .. })
                    && crate::semantic_plan::source::cell_source(&cell, self.fetch())?
                        .is_some_and(|resolved| resolved.address() == key)
                {
                    if let Some(domain) =
                        crate::semantic_plan::domains::Domain::dimension_cell(&id, self.fetch())?
                    {
                        let origin =
                            crate::sql::relation::cost::Origin::population(id, domain.key()?);
                        self.reads.populations.insert(key.clone(), origin);
                    }
                }
            }
        }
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
        if !self.reader_conditions.is_empty() {
            // Readers of restricted stages are checked against its premises.
            self.population_sources
                .entry(key.clone())
                .or_insert_with(|| source.clone());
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
        if !matches!(source, Source::Read { .. }) && self.attempt.recovery(key)?.is_some() {
            return self.recovered_selects(formula, source, key, conditions);
        }
        let (mut scopes, below) = match source {
            Source::Filter { input, predicate, .. } => {
                let above = conditions.len();
                if let crate::semantic_plan::Expr::Input(cell) = predicate {
                    conditions.push(*cell);
                }
                let scopes = self.rows_with_conditions(formula, input, None, conditions)?;
                conditions.truncate(above);
                let mut kept = Vec::new();
                let mut empty = None;
                for scope in scopes {
                    // The facts of a part on which the narrowing engine types
                    // the predicate `false` pass no filter; on those where it
                    // types it `true` the filter holds without a condition.
                    let holds = match self.rows(scope.rows).part.clone() {
                        Some(part) => self.decided_on_part(formula, predicate, &part)?,
                        None => None,
                    };
                    match holds {
                        Some(false) => {
                            let mut scope = scope;
                            scope.conditions.push(Sql::bool(false));
                            if empty.is_none() { empty = Some(scope); }
                        },
                        Some(true) => kept.push(scope),
                        None => {
                            let population = self.rows(scope.rows).whole.clone();
                            if let Some(population) = &population {
                                self.outer_conditions.push((population.clone(), conditions.clone()));
                            }
                            let filtered = self.filter(formula, predicate, scope);
                            if population.is_some() {
                                self.outer_conditions.pop();
                            }
                            kept.push(filtered?);
                        }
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
                (self.rows_with_conditions(&inner, &source, Some(&below), conditions)?, below)
            }
            Source::Image { input, key: image } => return Ok(vec![self.image(formula, source, input, image, conditions)?]),
            // The groups of a population: the image of its key (one group
            // without a key).
            Source::Group {
                input,
                group_key: Some(group),
            } => return Ok(vec![self.image(formula, source, input, group, conditions)?]),
            Source::Union(members) => return self.union_rows(formula, key, members, conditions),
            Source::Product { parts, roles } => return self.product_rows(formula, key, parts, roles),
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
    /// of a part (`false`: the part passes no filter): it is false when one
    /// of its conjuncts is, true when all of them are.
    fn decided_on_part(
        &mut self,
        formula: &CellFormula,
        predicate: &crate::semantic_plan::Expr,
        part: &Arc<super::scope::Part>,
    ) -> Result<Option<bool>> {
        let truth =
            crate::semantic_plan::Type::builtin(crate::semantic_plan::identity::BuiltinKind::Bool)
                .literal(&true.into())?;
        let mut cells = Vec::new();
        let mut holds = Decision::Proved;
        for (_, conjunct) in self.conjuncts(formula, predicate)? {
            match conjunct {
                crate::semantic_plan::Expr::Input(cell) => cells.push(cell),
                _ => holds = Decision::Unknown,
            }
        }
        for dtype in self.assuming(&cells, part)? {
            holds = holds.and(Decision::selected(dtype.as_ref(), &truth)?);
            if holds == Decision::Disproved {
                break;
            }
        }
        Ok(holds.known())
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
        // Total ranges of a raw instant that the conjuncts imply: scan
        // predicates beside them, whatever order the conjuncts keep.
        let mut implied = Vec::new();
        for (formula, predicate) in &conjuncts {
            let condition = self.expr(formula, predicate, rows)?.sql;
            // The bounds of a range are separate conjuncts: each one is a
            // scan predicate of the stored instant.
            let terms = match condition.0.as_ref() {
                Expression::Native(NativeOp::Predicates { and: true, .. }, terms)
                    if !condition.row_may_raise() =>
                {
                    terms.clone()
                }
                _ => vec![condition],
            };
            implied.extend(self.implied_raw_range(formula, predicate, rows)?);
            for term in terms {
                let range = self.time_range(&term, rows);
                parts.push((term, range));
            }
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
        if parts.len() > 1 && parts.iter().any(|(condition, _)| condition.row_may_raise()) {
            let condition = self.expr(formula, predicate, rows)?.sql;
            parts = vec![(condition, false)];
        }
        for term in implied {
            let range = self.time_range(&term, rows);
            parts.push((term, range));
        }
        for (mut condition, mut range) in parts {
            // SQL AND does not guard evaluation. An inner fallible filter
            // is evaluated only on facts surviving the outer population.
            if condition.row_may_raise() {
                if scope.conditions.is_empty() && !scope.has_read_conditions() {
                    scope.first_fallible_filter = Some(condition.clone());
                } else {
                    condition = self
                        .on_population(super::layout::Value::plain(condition), &scope)
                        .sql;
                    // The latest guarded result subsumes earlier fallible tests.
                    // Total conjuncts remain independent scan predicates.
                    scope.conditions.retain(|test| {
                        Some(test) == scope.first_fallible_filter.as_ref() || !test.row_may_raise()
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
        scope.rows = self.premise(scope.rows, predicate, true)?;
        for (_, conjunct) in &conjuncts {
            if matches!(predicate, Expr::Input(original) if matches!(conjunct, Expr::Input(term) if original == term))
            {
                continue;
            }
            scope.rows = self.premise(scope.rows, conjunct, true)?;
        }
        Ok(scope)
    }

    /// Every operand contributes its rows and the facts of its roles.
    /// Each occurrence has its own aliases, even for a repeated population.
    fn product_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        parts: &[(Source, usize)],
        roles: &[String],
    ) -> Result<Vec<Scope>> {
        let layout = self.shape(crate::formula::ValueShape::Roles(roles.to_vec()));
        let product = formula.id()?;
        let mut combinations = vec![(None, Vec::new(), Vec::new())];
        let mut position = 0;
        for (part, count) in parts {
            let sides = self.product_side(formula, part, key, position)?;
            let role = (*count == 1).then(|| roles[position].clone());
            position += count;
            let extend = |planner: &mut Self,
                          scope,
                          mut fields: Vec<Value>,
                          mut parts: Vec<_>,
                          (side, fact): (Option<Scope>, Value)|
             -> Result<_> {
                if let Some(part) = side
                    .as_ref()
                    .and_then(|side| planner.rows(side.rows).part.clone())
                {
                    parts.push((role.clone(), part));
                }
                let scope = planner.cross_product(scope, side)?;
                if *count == 1 {
                    fields.push(fact);
                } else {
                    for index in 0..*count {
                        fields.push(planner.field_value(&fact, index, PhysicalType::Variant));
                    }
                }
                Ok((scope, fields, parts))
            };
            combinations = match sides.as_slice() {
                [] => return Ok(Vec::new()),
                [side] => combinations
                    .into_iter()
                    .map(|(scope, fields, parts)| extend(self, scope, fields, parts, side.clone()))
                    .collect::<Result<_>>()?,
                _ => {
                    let mut next = Vec::new();
                    for (scope, fields, parts) in combinations {
                        for side in &sides {
                            next.push(extend(
                                self,
                                scope.clone(),
                                fields.clone(),
                                parts.clone(),
                                side.clone(),
                            )?);
                        }
                    }
                    next
                }
            };
        }
        let mut scopes = Vec::with_capacity(combinations.len());
        for (scope, fields, parts) in combinations {
            let mut scope = match scope {
                Some(scope) => scope,
                None => self.unit(Source::Unit.population_key()?),
            };
            scope.rows = self.in_roles(scope.rows, product, parts)?;
            let fact = self.construct_product(layout, fields);
            scope.rows = self.bind(scope.rows, key, Binding::Product { fact });
            scopes.push(scope);
        }
        Ok(scopes)
    }

    /// The pairs of a product are a combination of the parts of their roles:
    /// what a part states about its facts holds for that role of each pair,
    /// so a filter is typed under the parts of all roles at once. The
    /// population of a part describes one role's facts; only a single parted
    /// role keeps it, as the facts of that role.
    fn in_roles(
        &mut self,
        rows: RowsId,
        product: CellId,
        parts: Vec<(Option<String>, Arc<super::scope::Part>)>,
    ) -> Result<RowsId> {
        use crate::semantic_plan::subject::Term;
        use crate::storage::{cell_operation::Operation, CellInput};
        let mut facts = match parts.as_slice() {
            [(_, part)] => part.facts.clone(),
            _ => Vec::new(),
        };
        for (role, part) in &parts {
            let Some(role) = role else { continue };
            // A named role is the prepared projection of the product's facts.
            let projection = CellFormula {
                operation: Operation::PreparedProjection(vec![role.clone()]),
                inputs: vec![CellInput::Cell(product)],
            };
            let receiver = Arc::new(Term::Leaf(projection.id()?));
            for (subject, bound) in &part.facts {
                if let Term::Leaf(selected) = subject {
                    let applied = Term::Apply {
                        function: Arc::new(subject.clone()),
                        selected: *selected,
                        domain: crate::semantic_plan::subject::application_domain(
                            selected,
                            &mut self.fetch,
                        )?,
                        receiver: receiver.clone(),
                    };
                    facts.push((applied, bound.clone()));
                }
            }
        }
        let population = match parts.as_slice() {
            [(_, part)] => part.population.clone(),
            _ => None,
        };
        if facts.is_empty() && population.is_none() {
            return Ok(self.without_part(rows));
        }
        Ok(self.in_part(rows, Arc::new(super::scope::Part { facts, population })))
    }

    fn cross_product(
        &mut self,
        left: Option<Scope>,
        right: Option<Scope>,
    ) -> Result<Option<Scope>> {
        let (mut combined, mut other) = match (left, right) {
            (Some(left), Some(right)) => (left, right),
            (left, right) => return Ok(left.or(right)),
        };
        let alias = self
            .rows(other.rows)
            .alias()
            .ok_or_else(|| crate::CoreError::Internal("product operand without rows".into()))?
            .to_owned();
        // Each role is read from its own row input, which shared lookups
        // found from its rows extend, as they extend the first role. Its
        // read conditions stay with its table read, as for the first role.
        let relation = self.read_relation(&mut other, &alias)?;
        if let crate::sql::relation::RelationRef::Cte(name) = &relation {
            self.role_inputs.insert(name.clone());
        }
        combined
            .joins
            .push(crate::sql::relation::JoinClause::Role(From::aliased(
                relation, &alias,
            )));
        combined.joins.append(&mut other.joins);
        combined.conditions.append(&mut other.conditions);
        combined.guarded_read_conditions = (0, 0);
        combined.first_fallible_filter = None;
        Ok(Some(combined))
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
        scope
            .conditions
            .iter_mut()
            .chain(scope.first_fallible_filter.iter_mut())
            .chain(scope.read_conditions.iter_mut())
            .chain(scope.local_read_conditions.iter_mut())
            .for_each(Sql::column_mapper(|column| {
                (column.relation == old).then(|| column.at(&alias, &column.name))
            }));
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
        position: usize,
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
            return Ok(vec![(None, Value::unit())]);
        }
        let mut sides = Vec::new();
        self.product_path.push(ProductRole {
            product: product.to_owned(),
            position,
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
                let mut part = match self.rows(scope.rows).part.clone() {
                    Some(part) => (*part).clone(),
                    None => super::scope::Part {
                        facts: Vec::new(),
                        population: None,
                    },
                };
                match &mut part.population {
                    Some(population) => {
                        population.excluded.extend(others.iter().cloned());
                        population.parents.push(key.to_owned());
                    }
                    None => {
                        part.population = Some(crate::semantic_plan::evaluation::PartPopulation {
                            included: keys[index].clone(),
                            parents: vec![key.to_owned()],
                            domain: Some(types[index].clone()),
                            excluded: others.clone(),
                        });
                    }
                }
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
        let (tagged, laid) = self.union_inputs(&facts);
        let physical = laid
            .iter()
            .map(Sql::physical)
            .reduce(PhysicalType::common)
            .ok_or_else(|| crate::CoreError::Internal("union without values".into()))?;
        // The fact read back keeps the shape the members share: the tagged
        // layout of facts of several bases, else the shape of a member.
        let layout = self.selection_type(facts.iter(), None);
        let template = facts[0]
            .clone()
            .without_part_proof()
            .with_sql(laid[0].clone());
        let template = if tagged {
            template.with_access(super::layout::Access::EncodedIdentity)
        } else {
            template
        }
        .with_type(layout);
        let mut selects = Vec::new();
        for ((scope, _), fact) in inputs.into_iter().zip(laid) {
            selects.push(self.select(vec![fact.aliased("value")], scope)?);
        }
        let inputs = self.cte(&Query::union(selects, true), "fact_inputs")?;
        let fact = Sql::column("f", "value", physical, true);
        let mut unique = Select::new(vec![fact.clone().aliased("value")]);
        unique.from = Some(From::aliased(inputs, "f"));
        unique.clauses.push(Clause::Group(vec![fact]));
        let relation = self.cte(&unique.query(), "facts")?;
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

    /// Whether a condition bounds a stored instant of the current read by a
    /// constant: a time range of its scan.
    fn time_range(&self, condition: &Sql, rows: RowsId) -> bool {
        use crate::{formula::Operator, sql::relation::Binary};
        if condition.reads_lookup() {
            return false;
        }
        let Expression::Native(
            NativeOp::Binary {
                op:
                    Binary::Operator(
                        Operator::Less
                        | Operator::LessEqual
                        | Operator::Greater
                        | Operator::GreaterEqual,
                    ),
                ..
            },
            sides,
        ) = condition.0.as_ref()
        else {
            return false;
        };
        let [left, right] = sides.as_slice() else {
            return false;
        };
        let current = self.rows(rows);
        let alias = current.alias();
        let stored = |value: &Sql| {
            value
                .as_column()
                .is_some_and(|column| Some(column.relation.as_str()) == alias)
                && value.physical() == PhysicalType::Timestamp
        };
        let free = super::layout::constant;
        let read = current
            .bindings
            .iter()
            .any(|(_, binding)| matches!(binding, Binding::Read { .. }));
        read && ((stored(left) && free(right)) || (stored(right) && free(left)))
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
        let Some((_, recovery)) = self.attempt.recovery(key)? else {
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
                    message: super::recoveries::storage_message(
                        self.store,
                        &format!("set {population}"),
                    ),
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
        let relation = self.row_cte(CteRows::Unit, &row.query(), "unit");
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
        // A partition is the one read of its record: derivation assembles
        // parts only without a table of the whole set (an optional table
        // needs one), and a table of the whole set joins the parts instead.
        let [union_read] = recovery.reads.as_slice() else {
            return defect("a recovered union with joined tables");
        };
        let union = union_read.population.cell(self.store)?;
        let union = self.fetch().cell(&union)?;
        let Some(union_source) = self.set_source(&union)? else {
            return defect("a recovered union without a population");
        };
        let union_key = union_source.address().to_owned();
        // Keep the address of each part, distinct from its terminal read
        // and from the logical union, even if several parts read one table.
        let mut populations = Vec::new();
        for part in &recovery.parts {
            let id = part.population.cell(self.store)?;
            let cell = self.fetch().cell(&id)?;
            let Some(source) = self.set_source(&cell)? else {
                return defect("a part without a population");
            };
            populations.push((cell, source));
        }
        let empty = selection.is_empty();
        let selected = if empty { vec![0] } else { selection };
        let Some(record) = self.record(key)? else {
            return defect("a partition without its selected recovery");
        };
        let domain = self.recovered_domain(recovery)?;
        let mut parts = Vec::new();
        for index in selected {
            let (cell, part) = &populations[index];
            let Plan::Set {
                source: Some(source),
                ..
            } = &cell.result.value
            else {
                return defect("a part without a population");
            };
            let part_key = part.address().to_owned();
            let fact_type = match &cell.result.r#type {
                StaticType::Set(dtype) => Some(dtype.clone()),
                _ => None,
            };
            let mut scopes =
                self.rows_with_conditions(&cell.formula, source, Some(&part_key), &mut Vec::new())?;
            let (Some(mut scope), true) = (scopes.pop(), scopes.is_empty()) else {
                return defect("a part of a recovered union of several selects");
            };
            // The inverse chooses this logical part of a shared carrier. Its
            // total membership test is a predicate of the part's table scan,
            // like a time range: one read variant, whichever select reads it.
            self.scan(&mut scope)?;
            let identity = (scope.rows, key.to_owned(), index);
            if let Some(&known) = self.parts.get(&identity) {
                scope.rows = known;
                if empty {
                    scope.conditions.push(Sql::bool(false));
                }
                parts.push(scope);
                continue;
            }
            let recovered = Binding::Recovered(RecoveredBinding {
                record: record.clone(),
                read: HeldRead::Enumerating(0),
            });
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
            if !rows.fact_value.is_empty() {
                rows.recovered_type = fact_type.clone();
            }
            let excluded = populations
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .map(|(_, (_, source))| source.address().to_owned())
                .collect();
            rows.part = Some(Arc::new(super::scope::Part {
                facts: facts[index].iter().cloned().collect(),
                population: Some(crate::semantic_plan::evaluation::PartPopulation {
                    included: part_key,
                    parents: vec![key.to_owned(), union_key.clone()],
                    domain: fact_type.clone(),
                    excluded,
                }),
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

    /// Move the scan conditions of a population's scope (its storage
    /// inverse and time ranges over stored columns) into a read variant of
    /// its table: the relation of rows whose every row is a fact. The scope
    /// then reads those rows; conditions the scan cannot evaluate remain
    /// conditions of the scope. The one owner of this step for every
    /// population (a part or a whole recovered set).
    fn scan(&mut self, scope: &mut Scope) -> Result<()> {
        let mut pushed = std::mem::take(&mut scope.read_conditions);
        pushed.append(&mut scope.local_read_conditions);
        scope.guarded_read_conditions = (0, 0);
        if pushed.is_empty() {
            return Ok(());
        }
        let rows = self.rows(scope.rows).clone();
        let binding = rows.bindings.iter().find_map(|(_, binding)| match binding {
            Binding::Read { binding } => Some(binding.clone()),
            _ => None,
        });
        let relation = match (binding, rows.alias()) {
            (Some(binding), Some(alias)) => {
                self.filtered_read(&binding, &rows.relation, alias, &mut pushed)?
            }
            _ => None,
        };
        scope.conditions.append(&mut pushed);
        if let Some(relation) = relation {
            scope.rows = self.derive(scope.rows, super::RowChange::Scan(relation));
        }
        Ok(())
    }

    /// The rows of a recovered population: the read that enumerates it in
    /// the query's decision, bound to the population and to the read.
    /// Interned per population.
    pub(super) fn recovered_rows(&mut self, key: &str) -> Result<RowsId> {
        if let Some(known) = self.recovered.get(key) {
            return Ok(*known);
        }
        let Some(record) = self.record(key)? else {
            return defect("recovered rows requested without a selected recovery");
        };
        let recovery = &record.recovery;
        if !recovery.parts.is_empty() {
            return defect("recovered rows requested for a partitioned recovery");
        }
        // The other reads of the record are joined by identity when a
        // property is read (`Planner::joined`), not in Scope.joins.
        let enumerator = self.enumerator(&record);
        let mut rows = self.read_rows(&recovery.reads[enumerator].population)?;
        rows.bindings.push((
            key.to_owned(),
            Binding::Recovered(RecoveredBinding {
                record: record.clone(),
                read: HeldRead::Enumerating(enumerator),
            }),
        ));
        self.recovered_facts(&mut rows, recovery)?;
        rows.whole = Some(key.to_owned());
        let id = self.add_rows(rows);
        self.recovered.insert(key.to_owned(), id);
        Ok(id)
    }

    /// The identity, fact value and domain of rows holding the facts of a
    /// recovered population.
    pub(super) fn recovered_facts(
        &mut self,
        rows: &mut Rows,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<()> {
        rows.optional = false;
        rows.identity = Some(recovery.identity.clone()).filter(|identity| !identity.is_empty());
        rows.fact_value = recovery
            .fact_value
            .iter()
            .map(|projection| (projection.path.clone(), projection.field.clone()))
            .collect();
        let recovered = self.recovery_type(recovery)?;
        rows.domain = match &recovered {
            Some(dtype) => super::stored::nominal_domain(dtype)?,
            None => None,
        };
        if !rows.fact_value.is_empty() {
            rows.recovered_type = recovered;
        }
        Ok(())
    }

    /// The rows of one read of a record: its table read with the row
    /// condition of the table (rule 7: derived from the stored set's filter
    /// or given by `t:with_inverse`) as the predicate of its scan, one
    /// relation that keeps the table's columns. The condition holds at every
    /// read of the table (semantics §5.3), whichever read enumerates.
    pub(super) fn read_rows(
        &mut self,
        population: &crate::storage::bindings::BindingCell,
    ) -> Result<Rows> {
        let population = population.cell(self.store)?;
        let cell = self.fetch().cell(&population)?;
        let Plan::Set {
            source: Some(source),
            ..
        } = &cell.result.value
        else {
            return defect("a recovered population without a source");
        };
        let Some(resolved) = self.set_source(&cell)? else {
            return defect("a recovered population without a source");
        };
        let mut scopes = self.rows_with_conditions(
            &cell.formula,
            source,
            Some(resolved.address()),
            &mut Vec::new(),
        )?;
        let (Some(mut scope), true) = (scopes.pop(), scopes.is_empty()) else {
            return defect("a recovered population of several selects");
        };
        // A storage inverse defines the source's own facts, just as a part
        // inverse does: its total predicates are the scan of the read.
        if !scope.joins.is_empty() || self.rows(scope.rows).part.is_some() {
            return defect("a recovered population whose rows are joined");
        }
        self.scan(&mut scope)?;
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
        Ok(rows)
    }

    /// The base of the facts of a recovered population, when it is one.
    fn recovered_domain(
        &mut self,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<Option<crate::semantic_plan::identity::BaseIdentity>> {
        match self.recovery_type(recovery)? {
            Some(dtype) => Ok(super::stored::nominal_domain(&dtype)?),
            None => Ok(None),
        }
    }

    pub(super) fn recovery_type(
        &mut self,
        recovery: &crate::storage::bindings::Recovery,
    ) -> Result<Option<Type>> {
        let target = recovery.target.cell(self.store)?;
        Ok(match self.fetch().read(&target)?.1.r#type {
            StaticType::Set(dtype) => Some(dtype),
            _ => None,
        })
    }

    /// The relation of a physical read, registered for `finish`.
    pub(super) fn read(&mut self, binding: &str) -> Result<RelationRef> {
        if !self.attempt.recoveries.borrow().permits_reference(binding) {
            return Err(crate::CoreError::UnavailableReference(format!(
                "эталон требует исключённый источник {binding}"
            ))
            .into());
        }
        if let Some(read) = self.reads.get(binding) {
            return Ok(RelationRef::Cte(read.name.clone()));
        }
        let store = self.store;
        let checked =
            store
                .checked_physical_binding(binding)?
                .ok_or_else(|| super::Failure::NoStorage {
                    message: format!("selected physical source {binding} no longer exists"),
                    population: binding.into(),
                    definition: None,
                })?;
        let Contract::Representation(source) = checked.contract else {
            return defect("implementation read is not a representation");
        };
        if self
            .attempt
            .independent
            .is_some_and(|allowed| !allowed.permits(&source))
        {
            return Err(super::Failure::NoStorage {
                message: format!("excluded refresh source {}", source.name),
                population: source.name,
                definition: None,
            });
        }
        // Also guard terminal reads discovered outside the demand pass.
        // Validation reads exactly one specified physical publication.
        if self.untrusted.is_some_and(|test| test.binding != binding) {
            return Err(crate::CoreError::UnavailableReference(
                "условие проверки требует другую таблицу".into(),
            )
            .into());
        }
        if self.untrusted.is_none() && !source.meets_lag(store.query_max_lag) {
            return Err(super::Failure::NoStorage {
                message: super::recoveries::storage_message(
                    store,
                    &format!("table {}", source.name),
                ),
                population: source.name,
                definition: None,
            });
        }
        // The physical columns: those bound directly and those of `t:row`
        // (with their declared types); a full binding is no column, its
        // expression is read over them (derivation).
        let physical_columns = crate::storage::bindings::physical_columns(store, &source)?
            .into_iter()
            .collect::<BTreeMap<_, _>>();
        let mut members = BTreeMap::new();
        for (name, cell) in physical_columns {
            // The test's temporary row carries the same widened physical
            // types. No predicate may rely on the promise it checks.
            let (result, nullable) =
                match self.untrusted.and_then(|test| test.column(binding, &name)) {
                    Some(result) => (result, true),
                    None => crate::storage::bindings::physical_result(cell, self.fetch())?,
                };
            let physical = PhysicalType::logical(&result)?;
            // A column of values of different physical types is read with
            // the kind of each value (`TYPEOF`) in the read.
            let stored_key = match physical {
                PhysicalType::Variant => super::stored::stored_key(&result, &|reference| {
                    self.reference_identity(reference)
                })?,
                _ => None,
            };
            members.insert(
                name.clone(),
                Column {
                    name: name.clone(),
                    kind: result.storage_kind()?,
                    nullable,
                    physical_type: Some(physical),
                    physical: Some(name),
                    stored_key,
                    ..Default::default()
                },
            );
        }
        let scan = source
            .storage
            .table()
            .filter(|_| store.query_cost.is_some())
            .map(|(database, table)| (database.to_owned(), table.to_owned()));
        let (storage, key, scalar_key) = match source.storage {
            Storage::Table {
                database, table, ..
            } => {
                let row_key = store.row_key(binding)?.ok_or_else(|| {
                    crate::CoreError::Internal("implementation read is not a representation".into())
                })?;
                // The fact_key counterexample is precisely a missing key.
                let (key, scalar_key) =
                    if self.untrusted.is_some_and(|test| test.null_keys(binding)) {
                        (Vec::new(), false)
                    } else {
                        let scalar = row_key.is_scalar();
                        (
                            row_key.parts.into_iter().map(|part| part.name).collect(),
                            scalar,
                        )
                    };
                (
                    ReadStorage::Table(crate::storage::bindings::constraints::scan(
                        &database, &table,
                    )),
                    key,
                    scalar_key,
                )
            }
            Storage::Finite { rows } => (ReadStorage::Rows(rows), Vec::new(), false),
        };
        if let ReadStorage::Rows(rows) = &storage {
            // A catalog read is its rows and decoded columns. The nominal
            // population is still carried by the fact recovered from them.
            let identity = crate::storage::canonical_key(&(rows, &members))?;
            if let Some(owner) = self.reads.catalogs.get(&identity) {
                let relation = RelationRef::Cte(self.reads.reads[owner].name.clone());
                self.reads.aliases.insert(binding.to_owned(), owner.clone());
                return Ok(relation);
            }
            self.reads.catalogs.insert(identity, binding.to_owned());
        }
        // Bindings of one stored table are one read when they agree on its
        // row key and on every column they both declare: their rows are the
        // same rows, and one scan predicate is one variant of that read.
        if let ReadStorage::Table(table) = &storage {
            if let Some(owner) = self.reads.tables.get(table).cloned() {
                let read = self
                    .reads
                    .reads
                    .get_mut(&owner)
                    .expect("registered table read");
                let compatible = read.key == key
                    && read.scalar_key == scalar_key
                    && members.iter().all(|(name, column)| {
                        read.members.get(name).is_none_or(|known| {
                            crate::storage::canonical_key(known).ok()
                                == crate::storage::canonical_key(column).ok()
                        })
                    });
                if compatible {
                    for (name, column) in members {
                        read.members.entry(name).or_insert(column);
                    }
                    let relation = RelationRef::Cte(read.name.clone());
                    self.reads.aliases.insert(binding.to_owned(), owner);
                    return Ok(relation);
                }
            } else {
                self.reads.tables.insert(table.clone(), binding.to_owned());
            }
        }
        let name = self.cte_name(&format!("read_{}", &binding[..12.min(binding.len())]));
        self.reads.reads.insert(
            binding.to_owned(),
            Read {
                name: name.clone(),
                scan,
                storage,
                key,
                scalar_key,
                members,
                demanded: Default::default(),
                raw: Default::default(),
                variants: Vec::new(),
            },
        );
        Ok(RelationRef::Cte(name))
    }

    /// Push predicates that can read the original table columns. A
    /// predicate consuming decoded values stays above their projection.
    pub(super) fn filtered_read(
        &mut self,
        binding: &str,
        source: &RelationRef,
        alias: &str,
        predicates: &mut Vec<Sql>,
    ) -> Result<Option<RelationRef>> {
        let read = self
            .reads
            .get(binding)
            .ok_or_else(|| crate::CoreError::Internal("filter of an unregistered read".into()))?;
        // A read variant already carries its own scan predicates: a later
        // pushed predicate narrows the same scan.
        let base = match source {
            _ if !matches!(read.storage, ReadStorage::Table(_)) => return Ok(None),
            RelationRef::Cte(name) if name == &read.name => Vec::new(),
            RelationRef::Cte(name) => {
                match read.variants.iter().find(|(variant, _)| variant == name) {
                    Some((_, predicates)) => predicates.clone(),
                    // Do not replace an already filtered/materialized population or
                    // cross a window boundary by returning to its original carrier.
                    None => return Ok(None),
                }
            }
            _ => return Ok(None),
        };
        let (pushed, decoded): (Vec<_>, Vec<_>) =
            std::mem::take(predicates)
                .into_iter()
                .partition(|predicate| {
                    let mut raw = true;
                    predicate.visit_columns(&mut |column| {
                        raw &= column.relation == alias
                            && read
                                .members
                                .get(&column.name)
                                .is_some_and(|member| member.stored_key.is_none());
                    });
                    raw
                });
        *predicates = decoded;
        if pushed.is_empty() {
            return Ok(None);
        }
        let name = self.cte_name(&format!("read_{}", &binding[..12.min(binding.len())]));
        let read = self
            .reads
            .get_mut(binding)
            .ok_or_else(|| crate::CoreError::Internal("filter of an unregistered read".into()))?;
        let ReadStorage::Table(table) = &read.storage else {
            unreachable!("checked above");
        };
        let raw = crate::sql::table_alias(table);
        let mut predicates = base;
        let mut rename = Sql::column_mapper(|column| {
            (column.relation == alias).then(|| column.at(&raw, &column.name))
        });
        for mut predicate in pushed {
            rename(&mut predicate);
            if !predicates.contains(&predicate) {
                predicates.push(predicate);
            }
        }
        if let Some((name, _)) = read
            .variants
            .iter()
            .find(|(_, conditions)| conditions == &predicates)
        {
            return Ok(Some(RelationRef::Cte(name.clone())));
        }
        read.variants.push((name.clone(), predicates));
        Ok(Some(RelationRef::Cte(name)))
    }

    /// The stored value of a column as it is, without reading its kinds.
    pub(super) fn raw_column(&mut self, binding: &str, rows: &Rows, name: &str) -> Result<Sql> {
        let read = self
            .reads
            .get_mut(binding)
            .ok_or_else(|| crate::CoreError::Internal("column of an unregistered read".into()))?;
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
        let read = self
            .reads
            .get_mut(binding)
            .ok_or_else(|| crate::CoreError::Internal("column of an unregistered read".into()))?;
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
    pub(super) populations: HashMap<String, crate::sql::relation::cost::Origin>,
    pub(super) scan_origins: HashMap<String, crate::sql::relation::cost::Origin>,
    reads: BTreeMap<String, Read>,
    catalogs: HashMap<Vec<u8>, String>,
    /// The binding owning the read of each stored table.
    tables: HashMap<String, String>,
    aliases: HashMap<String, String>,
}

struct Read {
    name: String,
    scan: Option<(String, String)>,
    storage: ReadStorage,
    /// Physical names of the row key.
    key: Vec<String>,
    /// Only a whole scalar key supplies an implicit presence predicate.
    scalar_key: bool,
    members: BTreeMap<String, Column>,
    demanded: std::collections::BTreeSet<String>,
    /// Mixed columns also read as stored (`__typeql_stored_<name>`).
    raw: std::collections::BTreeSet<String>,
    /// Reads of the same table with predicates in the scan: name and
    /// predicates over the table's columns.
    variants: Vec<(String, Vec<Sql>)>,
}

enum ReadStorage {
    Table(String),
    Rows(Vec<BTreeMap<String, Datum>>),
}

impl Reads {
    pub(super) fn reads_catalog(&self, binding: &str) -> bool {
        self.get(binding)
            .is_some_and(|read| matches!(read.storage, ReadStorage::Rows(_)))
    }

    /// Once the read is lowered into literal SELECTs there is no physical
    /// table name to visit. Keep only the bindings of reachable catalog
    /// reads, including publications sharing an identical literal relation.
    pub(super) fn collect_catalogs(
        &self,
        reachable: &HashSet<String>,
        selected: &mut std::collections::BTreeSet<String>,
    ) {
        for binding in self.catalogs.values() {
            if reachable.contains(&self.reads[binding].name) {
                selected.insert(binding.clone());
            }
        }
        for (binding, owner) in &self.aliases {
            if selected.contains(owner) {
                selected.insert(binding.clone());
            }
        }
    }

    fn get(&self, binding: &str) -> Option<&Read> {
        let owner = self.aliases.get(binding).map_or(binding, String::as_str);
        self.reads.get(owner)
    }

    fn get_mut(&mut self, binding: &str) -> Option<&mut Read> {
        let owner = self.aliases.get(binding).map_or(binding, String::as_str);
        self.reads.get_mut(owner)
    }

    /// The physical row key of a table read when `relation` is that read
    /// or one of its scan variants (each row a distinct stored row).
    pub(super) fn row_key(&self, binding: &str, relation: &RelationRef) -> Option<Vec<&str>> {
        let read = self.get(binding)?;
        if !matches!(read.storage, ReadStorage::Table(_)) {
            return None;
        }
        let RelationRef::Cte(name) = relation else {
            return None;
        };
        (name == &read.name || read.variants.iter().any(|(variant, _)| variant == name))
            .then(|| read.key.iter().map(String::as_str).collect())
    }

    /// Whether `relation` is the read of a stored table itself (every
    /// stored row), not a scan variant of it.
    pub(super) fn is_whole_read(&self, binding: &str, relation: &RelationRef) -> bool {
        let Some(read) = self.get(binding) else {
            return false;
        };
        matches!(read.storage, ReadStorage::Table(_))
            && matches!(relation, RelationRef::Cte(name) if name == &read.name)
    }

    pub(super) fn physical_names(&self) -> HashSet<String> {
        self.reads
            .values()
            .flat_map(|read| read.members.keys().cloned())
            .collect()
    }

    /// The CTE of every registered read with its demanded columns.
    pub(super) fn finish(
        self,
        used: &std::collections::HashSet<String>,
        mut shape: impl FnMut(&[String]) -> crate::sql::relation::Shape,
    ) -> std::result::Result<Vec<(String, Query)>, crate::CoreError> {
        let mut reads = self.reads.into_values().collect::<Vec<_>>();
        reads.sort_by(|a, b| a.name.cmp(&b.name));
        reads
            .into_iter()
            .map(|read| {
                let variants = read
                    .variants
                    .iter()
                    .filter(|(name, _)| used.contains(name))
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
                    let base =
                        read.query(&common, &mut shape, self.scan_origins.get(&read.name))?;
                    if !variants.is_empty() {
                        forwarded = base.forward_projection(alias)?;
                    }
                    ctes.push((read.name.clone(), base));
                }
                for (name, predicates) in variants {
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
                        residual.iter_mut().for_each(Sql::column_mapper(|column| {
                            (column.relation == raw).then(|| column.at(alias, &column.name))
                        }));
                        let mut select = Select::new(forwarded.clone());
                        select.cost_origin =
                            self.scan_origins.get(name).cloned().unwrap_or_default();
                        select.from =
                            Some(From::aliased(RelationRef::Cte(read.name.clone()), alias));
                        if !residual.is_empty() {
                            select.scan_filter = true;
                            select.clauses.push(Clause::Where(residual));
                        }
                        select.query()
                    } else {
                        read.query(predicates, &mut shape, self.scan_origins.get(name))?
                    };
                    ctes.push((name.clone(), input));
                }
                Ok(ctes)
            })
            .collect::<std::result::Result<Vec<_>, crate::CoreError>>()
            .map(|ctes| ctes.into_iter().flatten().collect())
    }
}

#[test]
fn shared_filtered_scan_forwards_columns_through_its_value_stage() {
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
                scan: None,
                key: vec!["id".into()],
                scalar_key: true,
                members,
                demanded: ["id".into(), "amount".into()].into(),
                raw: Default::default(),
                variants: vec![("filtered".into(), vec![positive, small])],
            },
        )]),
        ..Reads::default()
    };
    let used = ["items".into(), "filtered".into()].into();
    let ctes = reads
        .finish(&used, |_| crate::sql::relation::Shape::Product {
            roles: None,
            arity: 2,
        })
        .unwrap();
    let mut select = Select::new(vec![Sql::column("s", "id", PhysicalType::Int, false)]);
    select.from = Some(From::aliased(RelationRef::Cte("filtered".into()), "s"));
    super::super::relation::print(&ctes, &select.query()).unwrap();
}

impl Read {
    /// The projection of a column read from `raw`: a mixed column decoded
    /// by the kind of each value, any other column as stored.
    fn projected(
        column: &Column,
        raw: Sql,
        shape: &mut impl FnMut(&[String]) -> crate::sql::relation::Shape,
    ) -> std::result::Result<Sql, crate::CoreError> {
        let Some(layout) = &column.stored_key else {
            return Ok(raw.aliased(&column.name));
        };
        let raw = raw.typed(PhysicalType::Variant);
        let decoded = crate::sql::decode_stored(
            raw.clone(),
            layout,
            &mut Vec::new(),
            &|path| {
                let value = path
                    .iter()
                    .copied()
                    .fold(raw.clone(), crate::sql::stored_element);
                Some(
                    Sql::call(crate::sql::relation::Call::Typeof, [value])
                        .typed(PhysicalType::Text),
                )
            },
            shape,
        )?;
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
        shape: &mut impl FnMut(&[String]) -> crate::sql::relation::Shape,
        origin: Option<&crate::sql::relation::cost::Origin>,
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
                    .map(|column| Self::projected(column, raw(column)?, shape))
                    .collect::<std::result::Result<Vec<_>, crate::CoreError>>()?;
                projection.extend(self.stored(&raw)?);
                if projection.is_empty() {
                    projection.push(Sql::int(1).aliased("__row"));
                }
                let mut select = Select::new(projection);
                select.from = Some(From::aliased(RelationRef::Table(table.clone()), &alias));
                if let Some((database, table)) = &self.scan {
                    // Decoding the mandatory key is part of reading the
                    // table. A nullable physical key needs a real filter.
                    let key_only = predicates.is_empty()
                        && self.scalar_key
                        && self
                            .members
                            .get(&self.key[0])
                            .is_some_and(|column| !column.nullable);
                    select.cost_origin =
                        crate::sql::relation::cost::Origin::scan(database, table, key_only, origin);
                }
                // A row whose whole scalar key is null is not a fact.
                let mut conditions = predicates.to_vec();
                if self.scalar_key {
                    let key_name = &self.key[0];
                    if let Some(column) = self.members.get(key_name) {
                        let key = Sql::column(
                            &alias,
                            key_name,
                            column.physical_type.unwrap_or(PhysicalType::Variant),
                            column.nullable,
                        );
                        // A pushed predicate may already be this test.
                        let tested = |condition: &Sql| match condition.0.as_ref() {
                            crate::sql::relation::Expression::Native(
                                NativeOp::IsNull { negated: true, .. },
                                operands,
                            )
                            | crate::sql::relation::Expression::Value(
                                crate::sql::relation::ValueOp::IsNull(true),
                                operands,
                            ) => operands[0].as_column().is_some_and(|column| {
                                column.relation == alias && &column.name == key_name
                            }),
                            _ => false,
                        };
                        conditions.retain(|condition| !tested(condition));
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
                        projection.push(Self::projected(column, raw(column)?, shape)?);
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
                        .map(|column| Self::projected(column, missing(column)?, shape))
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
    if let Source::Product { parts, roles } = current {
        let mut local = Vec::new();
        let parts = parts
            .into_iter()
            .map(|(part, count)| {
                let (part, conditions) = filter_chain(part);
                local.extend(conditions);
                (part, count)
            })
            .collect();
        local.extend(predicates);
        return (Source::Product { parts, roles }, local);
    }
    (current, predicates)
}
