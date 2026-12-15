//! Partition a union in declaration order. Only overlapping alternatives
//! need the semantic union's flattened, canonically ordered membership.
use super::*;
use crate::semantic_plan::evaluation::PartPopulation;

struct Member {
    declared: Option<Source>,
    recipe: ResolvedSource,
    domain: Type,
}

impl Planner<'_> {
    pub(super) fn union_rows(
        &mut self,
        formula: &CellFormula,
        union: &ResolvedSource,
        declared: Option<&[Source]>,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let mut members = Vec::new();
        if let Some(inputs) = declared {
            let mut seen = HashSet::new();
            for member in inputs {
                crate::interrupt::planning_charge(1)?;
                // The enclosing recipe already checked all input edges.
                let cell = match member {
                    Source::Input(id) => Some(self.fetch().cell(id)?),
                    _ => {
                        // A metric used as Defined(f) can carry an input
                        // whose static type is the metric result. Its exact
                        // alternatives must be compared after resolution.
                        let mut base = member;
                        while let Source::Filter { input, .. } = base {
                            base = input;
                        }
                        if !matches!(base, Source::Nominal { .. }) {
                            return self.overlapping_rows(formula, union, declared, conditions);
                        }
                        None
                    }
                };
                let recipe = match &cell {
                    Some(cell) => source::cell_source(cell, self.fetch())?
                        .ok_or("union member without a source")?,
                    None => source::resolve(member, formula, self.fetch())?,
                };
                if !seen.insert(recipe.id()) {
                    continue;
                }
                let domain = match &cell {
                    Some(cell) => match &cell.result.r#type {
                        StaticType::Set(dtype) => dtype.clone(),
                        _ => return defect("a union member without a set type"),
                    },
                    None => match recipe.unfiltered().nominal_domain() {
                        Some(domain) => domain.clone(),
                        None => return self.overlapping_rows(formula, union, declared, conditions),
                    },
                };
                members.push(Member {
                    declared: Some(member.clone()),
                    recipe,
                    domain,
                });
            }
        } else {
            for recipe in union.ordered_alternatives()? {
                let Some(domain) = recipe.unfiltered().nominal_domain() else {
                    return self.overlapping_rows(formula, union, declared, conditions);
                };
                members.push(Member {
                    declared: None,
                    recipe: recipe.clone(),
                    domain: domain.clone(),
                });
            }
        }
        if let Some((leaves, parents)) = self.nested_members(&members)? {
            return self.disjoint_rows(formula, union.address(), &leaves, parents, conditions);
        }
        if !disjoint(&members)? {
            return self.overlapping_rows(formula, union, declared, conditions);
        }
        self.disjoint_rows(formula, union.address(), &members, Vec::new(), conditions)
    }

    /// A declaration chain ((A | B) | C) | ... otherwise retains the
    /// scopes and aliases of every prefix. Keep one leaf list and one range
    /// per unstored parent. A stored subtree keeps its own recovery boundary.
    fn nested_members(
        &mut self,
        members: &[Member],
    ) -> Result<Option<(Vec<Member>, Vec<(String, std::ops::Range<usize>)>)>> {
        if !members
            .iter()
            .any(|member| matches!(member.recipe.kind(), Kind::Union(_)))
        {
            return Ok(None);
        }
        enum Visit {
            Enter(CellId, Option<CellId>),
            Finish(String, usize),
        }
        let mut pending = Vec::new();
        for member in members.iter().rev() {
            let Some(Source::Input(cell)) = member.declared else {
                return Ok(None);
            };
            pending.push(Visit::Enter(cell, None));
        }
        let mut leaves = Vec::new();
        let mut parents = Vec::new();
        let mut seen = HashMap::new();
        while let Some(visit) = pending.pop() {
            crate::interrupt::planning_charge(1)?;
            let (id, parent) = match visit {
                Visit::Finish(name, start) => {
                    parents.push((name, start..leaves.len()));
                    continue;
                }
                Visit::Enter(id, parent) => (id, parent),
            };
            let cell = self.set_body(&id)?;
            let Some(recipe) = self.set_source(&cell)? else {
                return Ok(None);
            };
            if let Some(previous) = seen.insert(recipe.id(), parent) {
                // Duplicate siblings contribute one set. A repeated subtree
                // under different parents needs the overlap path.
                if previous == parent {
                    continue;
                }
                return Ok(None);
            }
            if let Plan::Set {
                source: Some(Source::Union(children)),
                ..
            } = &cell.result.value
            {
                if matches!(recipe.kind(), Kind::Union(_))
                    && children
                        .iter()
                        .all(|member| matches!(member, Source::Input(_)))
                    && self
                        .attempt
                        .eligible_recoveries(recipe.address())?
                        .is_empty()
                {
                    pending.push(Visit::Finish(recipe.address().to_owned(), leaves.len()));
                    for child in children.iter().rev() {
                        if let Source::Input(id) = child {
                            pending.push(Visit::Enter(*id, Some(recipe.id())));
                        }
                    }
                    continue;
                }
            }
            let StaticType::Set(domain) = &cell.result.r#type else {
                return Ok(None);
            };
            leaves.push(Member {
                declared: Some(Source::Input(id)),
                recipe,
                domain: domain.clone(),
            });
        }
        if parents.is_empty() || !disjoint(&leaves)? {
            return Ok(None);
        }
        Ok(Some((leaves, parents)))
    }

    fn disjoint_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        members: &[Member],
        parents: Vec<(String, std::ops::Range<usize>)>,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let partition =
            Partition::with_parents(members.iter().map(|member| &member.recipe), true, parents)?;
        let mut scopes = Vec::new();
        let mut conditions = conditions.to_vec();
        for (index, member) in members.iter().enumerate() {
            let source = Population {
                declared: member.declared.as_ref(),
                recipe: &member.recipe,
            };
            let included = member.recipe.address();
            for mut scope in self.population_rows(formula, source, &mut conditions)? {
                scope.rows = self.bind_member(scope.rows, key, included)?;
                if partition.has_parents() {
                    let bound = self
                        .rows(scope.rows)
                        .binding(key)
                        .expect("bound union")
                        .clone();
                    scope.rows = self.derive(
                        scope.rows,
                        super::super::RowChange::UnionParents(partition.clone(), index, bound),
                    );
                }
                let mut part = self.rows(scope.rows).part.as_deref().cloned().unwrap_or(
                    super::super::scope::Part {
                        facts: Vec::new(),
                        population: None,
                    },
                );
                let population = part.population.get_or_insert_with(|| PartPopulation {
                    included: included.to_owned(),
                    parents: Vec::new(),
                    domain: Some(member.domain.clone()),
                    excluded: Vec::new(),
                });
                population.parents.push(key.to_owned());
                population.excluded.push((partition.clone(), index));
                scope.rows = self.in_part(scope.rows, Arc::new(part));
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }

    fn bind_member(&mut self, rows: RowsId, key: &str, included: &str) -> Result<RowsId> {
        let binding =
            self.rows(rows).binding(included).cloned().ok_or_else(|| {
                crate::CoreError::Internal("rows without their population".into())
            })?;
        Ok(self.bind(rows, key, binding))
    }

    /// Follow a declaration path to an actual input cell of the common
    /// prefix. Aliases and nested unions do not necessarily expose a filter
    /// at the first edge. Never borrow a predicate or owner from a sibling.
    fn prefix_input(&mut self, parts: Option<&[Source]>, prefix: CellId) -> Result<Option<Source>> {
        let mut next = parts.and_then(|parts| parts.first()).cloned();
        while let Some(source) = next {
            crate::interrupt::planning_charge(1)?;
            next = match source {
                Source::Input(id) => {
                    let owner = self.set_body(&id)?;
                    if self
                        .set_source(&owner)?
                        .is_some_and(|recipe| recipe.id() == prefix)
                    {
                        return Ok(Some(Source::Input(id)));
                    }
                    match &owner.result.value {
                        Plan::Set {
                            source: Some(Source::Union(parts)),
                            ..
                        } => parts.first().cloned(),
                        Plan::Set {
                            source: Some(Source::Filter { input, .. }),
                            ..
                        } => Some(input.as_ref().clone()),
                        _ => None,
                    }
                }
                Source::Union(members) => members.into_iter().next(),
                Source::Filter { input, .. } => Some(*input),
                _ => None,
            };
        }
        Ok(None)
    }

    fn overlapping_rows(
        &mut self,
        formula: &CellFormula,
        union: &ResolvedSource,
        declared: Option<&[Source]>,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let key = union.address();
        let branches = match branches(union)? {
            Branches::Separate(branches) => branches,
            Branches::Siblings { input, predicate } => {
                // Keep the input's declaration when possible. The ordinary
                // filter planner checks its recovery before touching any
                // ancestor, and uses the owner of each earlier predicate.
                let declared = self.prefix_input(declared, input.id())?;
                let (merged, source) = match predicate {
                    Some(predicate) => {
                        let merged = input.filtered(predicate.clone())?;
                        let source = declared.map(|parent| Source::Filter {
                            input: Box::new(parent),
                            predicate,
                            proof: None,
                        });
                        (merged, source)
                    }
                    None => (input, declared),
                };
                let population = Population {
                    recipe: &merged,
                    declared: source.as_ref(),
                };
                let mut scopes =
                    self.population_rows(formula, population, &mut conditions.to_vec())?;
                for scope in &mut scopes {
                    scope.rows = self.bind_member(scope.rows, key, merged.address())?;
                }
                return Ok(scopes);
            }
        };
        let mut members = Vec::with_capacity(branches.len());
        let mut filtered = Vec::with_capacity(branches.len());
        let mut nested_filter = false;
        let mut domains = Vec::with_capacity(branches.len());
        for branch in branches {
            nested_filter |= branch.base.filter().is_some();
            domains.push(branch.base.unfiltered().nominal_domain().cloned());
            filtered.push(branch.predicates.is_some());
            members.push(match branch.predicates {
                None => branch.base,
                Some(tests) => branch
                    .base
                    .filtered(combine(tests, crate::formula::Operator::Or))?,
            });
        }
        if members.is_empty() {
            return Ok(Vec::new());
        }
        if members.len() > 1 {
            let Some(domains) = domains.into_iter().collect::<Option<Vec<_>>>() else {
                return self.value_union_rows(formula, key, &members, conditions);
            };
            let Some(coverage) = Coverage::compare(&domains)? else {
                // Incomparable domains may overlap, so deduplicate by identity.
                return self.value_union_rows(formula, key, &members, conditions);
            };
            if coverage.enclosing.iter().all(Vec::is_empty) {
                // The merged conditions may form a new stored population.
                let merged = ResolvedSource::union_of(members.iter())?;
                let mut scopes = if self.attempt.recovery(merged.address())?.is_some() {
                    self.population_rows(
                        formula,
                        Population {
                            declared: None,
                            recipe: &merged,
                        },
                        &mut conditions.to_vec(),
                    )?
                } else {
                    let parts = members
                        .into_iter()
                        .zip(domains)
                        .map(|(recipe, domain)| Member {
                            declared: None,
                            recipe,
                            domain,
                        })
                        .collect::<Vec<_>>();
                    self.disjoint_rows(formula, merged.address(), &parts, Vec::new(), conditions)?
                };
                for scope in &mut scopes {
                    scope.rows = self.bind_member(scope.rows, key, merged.address())?;
                }
                return Ok(scopes);
            }
            if nested_filter {
                // Coverage was proved for the nominal base, not its hidden
                // filter. Excluding only the outer test would drop facts.
                return self.value_union_rows(formula, key, &members, conditions);
            }
            return self.contained_rows(formula, key, &members, &filtered, coverage, conditions);
        }
        self.contained_rows(
            formula,
            key,
            &members,
            &filtered,
            Coverage {
                order: vec![0],
                enclosing: vec![Vec::new()],
            },
            conditions,
        )
    }

    fn contained_rows(
        &mut self,
        formula: &CellFormula,
        key: &str,
        members: &[ResolvedSource],
        filtered: &[bool],
        coverage: Coverage,
        conditions: &[CellId],
    ) -> Result<Vec<Scope>> {
        let mut scopes = Vec::new();
        let mut conditions = conditions.to_vec();
        for index in coverage.order {
            let recipe = &members[index];
            // Only rows absent from every earlier enclosing population are new.
            let Some(excluded) = coverage.enclosing[index]
                .iter()
                .map(|&parent| {
                    if filtered[parent] {
                        members[parent].filter().map(|(_, predicate)| predicate)
                    } else {
                        None
                    }
                })
                .collect::<Option<Vec<_>>>()
            else {
                continue;
            };
            let population = Population {
                recipe,
                declared: None,
            };
            for mut scope in self.population_rows(formula, population, &mut conditions)? {
                for predicate in &excluded {
                    let holds = self.expr(formula, predicate, scope.rows)?.sql;
                    let holds = Sql::native(NativeOp::Coalesce, [holds, Sql::bool(false)]);
                    scope.conditions.push(Sql::unary(
                        crate::sql::relation::Unary::Not,
                        holds,
                        true,
                    ));
                }
                scope.rows = self.bind_member(scope.rows, key, recipe.address())?;
                scopes.push(scope);
            }
        }
        Ok(scopes)
    }
}

/// Independently declared roots are disjoint by definition. Send only
/// shared roots and unknown carriers to the ordinary set solver. One
/// unknown carrier should add a single scan, not all pairs of known roots.
fn compare_candidates<'a>(
    domains: impl Iterator<Item = &'a Type>,
    mut compare: impl FnMut(usize, usize) -> Result<bool>,
) -> Result<bool> {
    let mut by_root = HashMap::<_, Vec<usize>>::new();
    let mut unknown = Vec::new();
    let mut considered = Vec::new();
    for (i, domain) in domains.enumerate() {
        let mut visit = |j| {
            crate::interrupt::planning_charge(1)?;
            compare(i, j)
        };
        match domain.nominal_roots() {
            Some(roots) => {
                for root in roots {
                    let candidates = by_root.entry(root).or_default();
                    for &j in candidates.iter() {
                        if considered[j] != i && !visit(j)? {
                            return Ok(false);
                        }
                        considered[j] = i;
                    }
                    candidates.push(i);
                }
                for &j in &unknown {
                    if !visit(j)? {
                        return Ok(false);
                    }
                }
            }
            None => {
                for j in 0..i {
                    if !visit(j)? {
                        return Ok(false);
                    }
                }
                unknown.push(i);
            }
        }
        considered.push(i);
    }
    Ok(true)
}

fn disjoint(members: &[Member]) -> Result<bool> {
    compare_candidates(members.iter().map(|member| &member.domain), |i, j| {
        Ok(members[i].domain.disjoint(&members[j].domain)?)
    })
}

struct Coverage {
    order: Vec<usize>,
    enclosing: Vec<Vec<usize>>,
}

impl Coverage {
    /// Compare each pair once. Preserve the stable adjacent ordering of
    /// incomparable/disjoint bases, moving containing bases before subsets.
    fn compare(domains: &[Type]) -> Result<Option<Self>> {
        let mut subset = HashSet::new();
        if !compare_candidates(domains.iter(), |i, j| {
            let (own, other) = (&domains[i], &domains[j]);
            if own.disjoint(other)? {
                return Ok(true);
            }
            let inside = own.subtype(other)?;
            let outside = other.subtype(own)?;
            if inside {
                subset.insert((i, j));
            }
            if outside {
                subset.insert((j, i));
            }
            Ok(inside || outside)
        })? {
            return Ok(None);
        }
        let mut order = Vec::new();
        for i in 0..domains.len() {
            let mut position = order.len();
            while position > 0 {
                let previous = order[position - 1];
                if !subset.contains(&(previous, i)) || subset.contains(&(i, previous)) {
                    break;
                }
                position -= 1;
            }
            order.insert(position, i);
        }
        let mut position = vec![0; domains.len()];
        for (i, &member) in order.iter().enumerate() {
            position[member] = i;
        }
        let mut enclosing = vec![Vec::new(); domains.len()];
        for &(member, parent) in &subset {
            if position[parent] < position[member] {
                enclosing[member].push(parent);
            } else if !subset.contains(&(parent, member)) {
                return Ok(None);
            }
        }
        for parents in &mut enclosing {
            parents.sort_unstable_by_key(|&parent| position[parent]);
        }
        Ok(Some(Self { order, enclosing }))
    }
}

/// None means an unfiltered alternative already contributes the entire base.
struct Branch {
    base: ResolvedSource,
    predicates: Option<Vec<Expr>>,
}

enum Branches {
    Siblings {
        input: ResolvedSource,
        predicate: Option<Expr>,
    },
    Separate(Vec<Branch>),
}

/// Index one path from the leaf towards the root. The first intersection
/// of each remaining path with that index gives its deepest shared filter.
/// The largest such offset is the deepest filter common to every path.
/// Mark traversed tails too, so another path can stop there immediately.
fn shared_prefix<'a>(members: &[&'a ResolvedSource]) -> Result<Option<&'a ResolvedSource>> {
    let [first, rest @ ..] = members else {
        return Ok(None);
    };
    if rest.is_empty() || !members.iter().all(|member| member.filter().is_some()) {
        return Ok(None);
    }
    let mut path = Vec::new();
    let mut offsets = HashMap::new();
    let mut current = *first;
    while let Some((parent, _)) = current.filter() {
        crate::interrupt::planning_charge(1)?;
        offsets.insert(current.id(), path.len());
        path.push(current);
        current = parent;
    }
    let mut common = 0;
    let mut tail = Vec::new();
    for &member in rest {
        let mut current = member;
        let offset = loop {
            if let Some(&offset) = offsets.get(&current.id()) {
                break offset;
            }
            let Some((parent, _)) = current.filter() else {
                return Ok(None);
            };
            crate::interrupt::planning_charge(1)?;
            tail.push(current.id());
            current = parent;
        };
        common = common.max(offset);
        for id in tail.drain(..) {
            offsets.insert(id, offset);
        }
    }
    Ok(Some(path[common]))
}

fn branches(union: &ResolvedSource) -> Result<Branches> {
    let ordered = union.ordered_alternatives()?;
    // Only the exact same input qualifies. Testing the nominal carrier
    // instead would erase hidden filters, roles and recovery boundaries.
    if let Some(prefix) = shared_prefix(&ordered)? {
        let predicate = if ordered.iter().any(|member| member.id() == prefix.id()) {
            // An unfiltered occurrence already contributes every fact.
            None
        } else {
            let mut tests = Vec::with_capacity(ordered.len());
            for member in ordered {
                let (_, tail) = filter_chain(member, Some(prefix.id()))?;
                tests.push(combine(tail, crate::formula::Operator::And));
            }
            Some(combine(tests, crate::formula::Operator::Or))
        };
        return Ok(Branches::Siblings {
            input: prefix.clone(),
            predicate,
        });
    }
    let mut seen = HashMap::new();
    let mut kept = Vec::<Branch>::new();
    for member in ordered {
        let (base, predicates) = filter_chain(member, None)?;
        for part in base.ordered_alternatives()? {
            crate::interrupt::planning_charge(1)?;
            let index = *seen.entry(part.id()).or_insert_with(|| {
                kept.push(Branch {
                    base: part.clone(),
                    predicates: Some(Vec::new()),
                });
                kept.len() - 1
            });
            if predicates.is_empty() {
                kept[index].predicates = None;
            } else if let Some(alternatives) = &mut kept[index].predicates {
                alternatives.push(combine(predicates.clone(), crate::formula::Operator::And));
            }
        }
    }
    Ok(Branches::Separate(kept))
}

/// A predicate on a product operand belongs to that role. Moving it up
/// would conflate A × filtered(A) and filtered(A) × A.
fn filter_chain(
    source: &ResolvedSource,
    stop: Option<CellId>,
) -> Result<(ResolvedSource, Vec<Expr>)> {
    let mut predicates = Vec::new();
    let mut current = source;
    while let Some((parent, predicate)) = current.filter() {
        if Some(current.id()) == stop {
            break;
        }
        crate::interrupt::planning_charge(1)?;
        predicates.push(predicate.clone());
        current = parent;
    }
    predicates.reverse();
    Ok((current.clone(), predicates))
}

/// Balance in the existing left-to-right order so wide filters have
/// logarithmic expression depth.
fn combine(mut terms: Vec<Expr>, op: crate::formula::Operator) -> Expr {
    while terms.len() > 1 {
        let mut paired = Vec::with_capacity(terms.len().div_ceil(2));
        let mut iter = terms.into_iter();
        while let Some(left) = iter.next() {
            paired.push(match iter.next() {
                Some(right) => boolean(op, left, right),
                None => left,
            });
        }
        terms = paired;
    }
    terms.pop().expect("nonempty boolean expression")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interrupt::measured_plan;
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};

    fn predicate(i: usize) -> Expr {
        Expr::Input(CellId::digest(&i.to_be_bytes()))
    }

    fn height(expr: &Expr) -> usize {
        match expr {
            Expr::Node(node) => match &node.kind {
                crate::formula::ExpressionKind::Boolean { left, right, .. } => {
                    1 + height(left).max(height(right))
                }
                _ => panic!("unexpected expression"),
            },
            _ => 0,
        }
    }

    #[test]
    fn nested_union_keeps_filter_work_linear_and_boolean_depth_logarithmic(
    ) -> std::result::Result<(), crate::CoreError> {
        for width in [16, 64, 256, 1024] {
            let base = ResolvedSource::new(Kind::Read("R".into()))?;
            let mut joined = base.filtered(predicate(0))?;
            for i in 1..width {
                let next = base.filtered(predicate(i))?;
                joined = ResolvedSource::union_of([&joined, &next, &joined].into_iter())?;
            }
            let (branches, visits) = measured_plan(|| {
                branches(&joined)
                    .map_err(crate::sql::planner::Failure::into_error)
                    .unwrap()
            });
            let Branches::Separate(mut kept) = branches else {
                panic!("no shared prefix")
            };
            assert_eq!(kept.len(), 1);
            let tests = kept.pop().unwrap().predicates.unwrap();
            assert_eq!(tests.len(), width);
            assert!(visits <= 4 * width, "width={width} visits={visits}");
            let predicate = combine(tests, crate::formula::Operator::Or);
            assert_eq!(height(&predicate), width.ilog2() as usize);
        }
        Ok(())
    }

    #[test]
    fn sibling_filters_retain_the_prefix_once_and_only_copy_the_tails(
    ) -> std::result::Result<(), crate::CoreError> {
        for n in [8, 32, 128, 512] {
            let mut prefix = ResolvedSource::new(Kind::Read("R".into()))?;
            for i in 0..n {
                prefix = prefix.filtered(predicate(i))?;
            }
            let siblings = (n..2 * n)
                .map(|i| prefix.filtered(predicate(i)).unwrap())
                .collect::<Vec<_>>();
            let joined = ResolvedSource::union_of(siblings.iter())?;
            let (result, visits) = measured_plan(|| branches(&joined));
            let Branches::Siblings {
                input,
                predicate: Some(predicate),
            } = result.map_err(crate::sql::planner::Failure::into_error)?
            else {
                panic!("common prefix lost")
            };
            assert_eq!(input.id(), prefix.id());
            assert_eq!(height(&predicate), n.ilog2() as usize);
            // The first pass also constructs order keys for the root,
            // n shared filters and n outer filters.
            // The common-prefix index sees all 2n filters once. Only
            // the n tails are walked to construct the combined expression.
            assert_eq!(visits, 5 * n + 1);
            let (_, cached) = measured_plan(|| branches(&joined));
            assert_eq!(cached, 3 * n);
        }
        Ok(())
    }

    #[test]
    fn common_filter_requires_exact_inputs_and_can_absorb_shorter_paths(
    ) -> std::result::Result<(), crate::CoreError> {
        let root = ResolvedSource::new(Kind::Read("R".into()))?;
        let prefix = root.filtered(predicate(0))?;
        let one = prefix.filtered(predicate(1))?;
        let two = prefix.filtered(predicate(2))?.filtered(predicate(3))?;
        let other = root.filtered(predicate(4))?;
        let common = |members: &[&ResolvedSource]| {
            shared_prefix(members)
                .map(|p| p.map(ResolvedSource::id))
                .map_err(crate::sql::planner::Failure::into_error)
        };
        assert_eq!(common(&[&one, &two])?, Some(prefix.id()));
        assert_eq!(common(&[&two, &one, &other])?, None);
        let all = ResolvedSource::union_of([&prefix, &one, &two].into_iter())?;
        let kept = branches(&all).map_err(crate::sql::planner::Failure::into_error)?;
        assert!(
            matches!(kept, Branches::Siblings { input, predicate: None } if input.id() == prefix.id())
        );
        Ok(())
    }

    #[test]
    fn unrelated_restricted_stage_shares_outer_filter_chain(
    ) -> std::result::Result<(), crate::CoreError> {
        use crate::formula::{Expression, ExpressionKind, Metadata};
        use crate::interrupt::{WorkCounters, WorkKind};
        use crate::semantic_plan::{
            identity::BuiltinKind,
            values::{Completed, SetPlan},
        };
        use crate::sql::planner::{conditions::Restricted, scope::StageInput, Attempt, Failure};
        use crate::storage::{cell_operation::Operation, CellInput};

        let store = crate::storage::Store::memory()?;
        let yes = store.save_cell(
            CellFormula {
                operation: Operation::fixture("true".into(), Default::default()),
                inputs: vec![],
            },
            Completed::new(
                Plan::Literal {
                    expression: Expr::Node(Box::new(Expression {
                        meta: Metadata::default(),
                        kind: ExpressionKind::Literal { value: true.into() },
                    })),
                },
                StaticType::Literal(Type::builtin(BuiltinKind::Bool)),
            )?,
        )?;
        let dtype = Type::builtin(BuiltinKind::Unit);
        let mut current = None;
        let depth = 128;
        for i in 0..=depth {
            let (source, inputs) = match current {
                None => (Source::Unit, vec![]),
                Some(rows) => (
                    Source::Filter {
                        input: Box::new(Source::Input(rows)),
                        predicate: Expr::Input(yes),
                        proof: None,
                    },
                    vec![CellInput::Cell(rows), CellInput::Cell(yes)],
                ),
            };
            current = Some(store.save_cell(
                CellFormula {
                    operation: Operation::fixture(format!("step{i}"), Default::default()),
                    inputs,
                },
                Completed::new(
                    Plan::Set {
                        plan: SetPlan::Static(dtype.clone()),
                        source: Some(source),
                    },
                    StaticType::Set(dtype.clone()),
                )?,
            )?);
        }
        let temporary = Default::default();
        let formulas = Default::default();
        let conditions = HashMap::from([(
            StageInput::Group("unrelated aggregate".into()),
            Restricted {
                predicate: yes,
                conjunctions: Vec::new(),
            },
        )]);
        let decisions = Default::default();
        let context = Attempt::direct(&store);
        let mut planner = crate::sql::planner::planner(
            &context,
            &temporary,
            &formulas,
            &conditions,
            &decisions,
            None,
        )
        .map_err(Failure::into_error)?;
        let work = WorkCounters::default();
        let _active = work.enter();
        let scopes = planner
            .populations(&current.unwrap())
            .map_err(Failure::into_error)?;
        let copies = work.count(WorkKind::PopulationConditions);
        assert_eq!(scopes.len(), 1);
        eprintln!("unrelated restricted reader, depth={depth}, copied conditions={copies}");
        assert!(copies <= 4 * depth, "depth={depth} copies={copies}");
        assert!(planner.outer_conditions.is_empty());
        Ok(())
    }

    #[test]
    fn long_filter_chains_visit_each_predicate_once() -> std::result::Result<(), crate::CoreError> {
        for depth in [32, 128, 512] {
            let base = ResolvedSource::new(Kind::Unit)?;
            let mut source = base.clone();
            for i in 0..depth {
                source = source.filtered(predicate(i))?;
            }
            let ((root, terms), visits) = measured_plan(|| {
                filter_chain(&source, None)
                    .map_err(crate::sql::planner::Failure::into_error)
                    .unwrap()
            });
            assert_eq!(root.id(), base.id());
            assert_eq!((visits, terms.len()), (depth, depth));
            assert_eq!(
                height(&combine(terms, crate::formula::Operator::And)),
                depth.ilog2() as usize
            );
        }
        Ok(())
    }

    #[test]
    fn distinct_declared_roots_share_one_exclusion_index(
    ) -> std::result::Result<(), crate::CoreError> {
        for n in [16, 64, 256] {
            let mut members = (0..n)
                .map(|i| {
                    let domain = Type::Base(BaseIdentity::Declared(NominalDeclKey {
                        namespace: "demo".into(),
                        name: format!("P{i}"),
                    }));
                    let recipe = ResolvedSource::new(Kind::Nominal(domain.clone())).unwrap();
                    Member {
                        declared: None,
                        domain,
                        recipe,
                    }
                })
                .collect::<Vec<_>>();
            let (index, visits) = measured_plan(|| {
                assert!(disjoint(&members)
                    .map_err(crate::sql::planner::Failure::into_error)
                    .unwrap());
                Partition::new(members.iter().map(|member| &member.recipe), true).unwrap()
            });
            assert_eq!(visits, n);
            let mut size = 0;
            for (i, own) in members.iter().enumerate() {
                let part = PartPopulation {
                    included: own.recipe.address().to_owned(),
                    parents: vec!["whole".into()],
                    domain: Some(own.domain.clone()),
                    excluded: vec![(index.clone(), i)],
                };
                assert_eq!(part.contains(own.recipe.address()), Some(true));
                assert_eq!(
                    part.contains(members[(i + 1) % n].recipe.address()),
                    Some(false)
                );
                assert_eq!(part.contains("elsewhere"), None);
                size += crate::canonical::key(&part)?.len();
            }
            assert!(size <= n * 512, "{n} entries serialized as {size} bytes");
            members.push(Member {
                declared: None,
                recipe: ResolvedSource::new(Kind::Unit)?,
                domain: Type::builtin(crate::semantic_plan::identity::BuiltinKind::Unit),
            });
            let (mixed, visits) = measured_plan(|| disjoint(&members));
            assert!(mixed.map_err(crate::sql::planner::Failure::into_error)?);
            assert!(visits <= 5 * n, "n={n} visits={visits}");
            let domains = members
                .iter()
                .map(|member| member.domain.clone())
                .collect::<Vec<_>>();
            let (coverage, visits) = measured_plan(|| Coverage::compare(&domains));
            let coverage = coverage
                .map_err(crate::sql::planner::Failure::into_error)?
                .expect("disjoint");
            assert!(coverage.enclosing.iter().all(Vec::is_empty));
            assert!(visits <= 5 * n, "n={n} visits={visits}");
        }
        Ok(())
    }
}
