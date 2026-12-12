//! Reader conditions (docs/sql-generation.md §4.1, §7 p. 0): a stage input
//! keeps only the rows its readers can need. A reader knows the key it reads
//! within a literal, a finite set of literals or a range of literals when the
//! premises of the rows it is read on say so (the transfer rule below); the
//! restriction of a stage is the `OR` of its readers' restrictions.
//!
//! Two owners use one rule. The pass (`walk`) runs before the SQL plan and
//! collects the restriction of every stage; the planner builds the stage
//! input as the ordinary filter of the population by that restriction. Then,
//! at every read of a restricted stage, the planner derives the reader's own
//! restriction from its rows with the same rule and checks that the stage
//! covers it (`covers`). A read the stage does not cover is never served:
//! the query is planned again with that stage whole (`Failure::Uncovered`),
//! and the miss is counted (`WorkKind::ReaderConditionMisses`). So the pass
//! can only lose an optimisation, never rows.
mod walk;

use super::scope::StageInput;
use crate::recoverability::Term;
use crate::semantic_plan::evaluation::{Evaluator, FilterAssumptions, Interval};
use crate::semantic_plan::values::{Source, StaticType, Value as Plan};
use crate::semantic_plan::{Expr, Type};
use crate::storage::cell_operation::{Argument, Method, Operation};
use crate::storage::{CellFormula, CellId, CellInput, CellOverlay, GraphCell, ReadCells, Store};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

pub(super) use walk::collect;

type Result<T> = std::result::Result<T, crate::CoreError>;

/// What a reader knows about one value: literals, or a range of literals.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Constraint {
    Values(Vec<Type>),
    Range(Interval),
}

/// Conditions on components of the stage key (metrics on the input facts),
/// all of which hold for the rows a reader needs.
pub(super) type Conjunction = Vec<(CellId, Constraint)>;

/// A restricted stage input: the filter predicate the planner applies and
/// the conjunctions it is built from (the check compares readers with them).
pub(super) struct Restricted {
    pub predicate: CellId,
    pub conjunctions: Vec<Conjunction>,
}

/// What is known of a value on the rows of a reader.
pub(super) struct Known {
    dtype: Option<Type>,
    range: Option<Interval>,
}

/// The roles of a key and the metric giving each on the input facts. A
/// constant component (a rolled cube role) is absent: a condition on it
/// never reaches the input. A key naming facts of a population with a
/// selected identity has the roles of that identity (`identity_parts`).
pub(super) fn components(store: &Store, fetch: &mut dyn ReadCells, key: &Expr) -> Result<Vec<(String, CellId)>> {
    let Expr::Input(cell) = key else { return Ok(Vec::new()) };
    let (formula, _) = fetch.read(cell)?;
    let mut components = Vec::new();
    match &formula.operation {
        Operation::Product { fields, .. } => {
            for (index, field) in fields.iter().enumerate() {
                let role = field.name.clone().unwrap_or_else(|| (index + 1).to_string());
                let input = field.value.input().and_then(|index| formula.inputs.get(index));
                if let Some(CellInput::Cell(component)) = input {
                    components.push((role, *component));
                }
            }
        }
        _ => match identity_parts(store, fetch, cell)? {
            Some(parts) => components = parts,
            None => components.push((String::new(), *cell)),
        },
    }
    let mut variable = Vec::new();
    for (role, component) in components {
        if matches!(fetch.read(&component)?.1.value, Plan::Metric(_)) {
            variable.push((role, component));
        }
    }
    Ok(variable)
}

/// The selected identity of the facts a reference value names: the total
/// injective metric, its term and its roles.
struct Identity {
    metric: CellId,
    term: Term,
    roles: Vec<String>,
}

fn identity_of(store: &Store, dtype: &Type) -> Result<Option<Identity>> {
    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    let Some((metric, value)) = super::layout::reference_key_metric(store, &dtype.without_null(&null)?)? else {
        return Ok(None);
    };
    let value = value.without_null(&null)?;
    let Some(fields) = value.product_layout(&null)? else { return Ok(None) };
    let roles = fields.iter().map(|field| field.name.clone()).collect::<Vec<_>>();
    if roles.iter().any(String::is_empty) {
        return Ok(None);
    }
    let term = crate::recoverability::term(&metric, &mut store.fetch())?;
    Ok(Some(Identity { metric, term, roles }))
}

/// The function and argument of a value that is an inverse lookup on the
/// current fact.
fn inverse_lookup(fetch: &mut dyn ReadCells, mut cell: CellId) -> Result<Option<(CellId, CellId)>> {
    for _ in 0..crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
        let Plan::Metric(plan) = fetch.read(&cell)?.1.value else { return Ok(None) };
        match plan.expression {
            Expr::Lookup { function, receiver, lookup: crate::semantic_plan::Lookup::Inverse } => {
                return Ok(Some((function, receiver)));
            }
            Expr::Input(inner) if inner != cell => cell = inner,
            // A metric read on the current fact of a set (`first.buyout`)
            // is that metric's value on the fact.
            Expr::Apply { function, receiver }
                if function != cell && matches!(fetch.read(&receiver)?.1.value, Plan::Set { .. }) =>
            {
                cell = function;
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// The roles of a reference value `cell` and the metric giving each on the
/// current fact. An inverse lookup of the identity by a tuple names the fact
/// whose identity is the tuple, so its roles are the tuple's components
/// (`id(id⁻¹(t)) = t` wherever the fact is found; elsewhere the value is
/// NULL and has no group). Otherwise a role is the identity of the value
/// projected, whose cells `prepare_identity_roles` adds.
fn identity_parts(store: &Store, fetch: &mut dyn ReadCells, cell: &CellId) -> Result<Option<Vec<(String, CellId)>>> {
    let Some(dtype) = declared(fetch, cell)? else { return Ok(None) };
    let Some(identity) = identity_of(store, &dtype)? else { return Ok(None) };
    if let Some(parts) = identity_tuple(fetch, &identity, *cell)? {
        return Ok(Some(parts));
    }
    let mut parts = Vec::new();
    for (role, formula) in identity_role_formulas(&identity, *cell)? {
        let id = formula.id()?;
        if fetch.read(&id).is_err() {
            return Ok(None);
        }
        if !role.is_empty() {
            parts.push((role, id));
        }
    }
    Ok(Some(parts))
}

/// The components of the identity tuple an inverse lookup of `identity`
/// reads, by role.
fn identity_tuple(fetch: &mut dyn ReadCells, identity: &Identity, cell: CellId) -> Result<Option<Vec<(String, CellId)>>> {
    let Some((function, argument)) = inverse_lookup(fetch, cell)? else { return Ok(None) };
    if crate::recoverability::term(&function, fetch)? != identity.term {
        return Ok(None);
    }
    let (formula, _) = fetch.read(&argument)?;
    let Operation::Product { fields, .. } = &formula.operation else { return Ok(None) };
    let mut parts = Vec::new();
    for role in &identity.roles {
        let field = fields.iter().find(|field| field.name.as_deref() == Some(role.as_str()));
        let input = field.and_then(|field| field.value.input()).and_then(|index| formula.inputs.get(index));
        let Some(CellInput::Cell(component)) = input else { return Ok(None) };
        parts.push((role.clone(), *component));
    }
    Ok(Some(parts))
}

/// `value.identity` (role `""`) and `value.identity.role` for every role
/// of the identity.
fn identity_role_formulas(identity: &Identity, value: CellId) -> Result<Vec<(String, CellFormula)>> {
    use crate::storage::cell_operation::Member;
    let applied = CellFormula {
        operation: Operation::Member(Member::default()),
        inputs: vec![CellInput::Cell(value), CellInput::Cell(identity.metric)],
    };
    let applied_id = applied.id()?;
    let mut formulas = vec![(String::new(), applied)];
    for role in &identity.roles {
        formulas.push((role.clone(), CellFormula {
            operation: Operation::Member(Member { name: Some(role.clone()), projection: true, ..Default::default() }),
            inputs: vec![CellInput::Cell(applied_id)],
        }));
    }
    Ok(formulas)
}

/// Adds the cells of the identity roles of a reference key that is not an
/// inverse lookup by a tuple, so that conditions on its roles are ordinary
/// predicates on the input facts.
pub(super) fn prepare_identity_roles(
    store: &Store,
    cells: &mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &mut Evaluator,
    key: &Expr,
) -> Result<()> {
    let Expr::Input(cell) = key else { return Ok(()) };
    let mut fetch = CellOverlay { store, local: &*cells };
    if !matches!(fetch.read(cell)?.0.operation, Operation::Product { .. } | Operation::Literal(_)) {
        let Some(dtype) = declared(&mut fetch, cell)? else { return Ok(()) };
        let Some(identity) = identity_of(store, &dtype)? else { return Ok(()) };
        if identity_tuple(&mut fetch, &identity, *cell)?.is_some() {
            return Ok(());
        }
        for (_, formula) in identity_role_formulas(&identity, *cell)? {
            let id = formula.id()?;
            if cells.contains_key(&id) || store.cell(&id).is_some() {
                continue;
            }
            let value = evaluator.evaluate(&formula, CellOverlay { store, local: &*cells })?;
            if !matches!(value.value, Plan::Metric(_)) {
                return Ok(());
            }
            cells.insert(id, GraphCell::new(formula, value));
        }
    }
    Ok(())
}

/// The roles of the identity of the current fact, a fact of the reference
/// type `dtype`, on rows with `facts`.
pub(super) fn current_roles(store: &Store, dtype: &Type, facts: &FilterAssumptions) -> Result<Vec<(String, Known)>> {
    let found = identity_of(store, dtype)?;
    let Some(identity) = found else { return Ok(Vec::new()) };
    let parent = Arc::new(identity.term.clone());
    identity.roles.iter().map(|role| {
        let term = Term::Project { parent: parent.clone(), role: role.clone() };
        Ok((role.clone(), Known { dtype: facts.bound_of(&term)?, range: facts.range(&term) }))
    }).collect()
}

/// The declared value type of a key.
pub(super) fn key_type(fetch: &mut dyn ReadCells, key: &Expr) -> Result<Option<Type>> {
    match key {
        Expr::Input(cell) => declared(fetch, cell),
        _ => Ok(None),
    }
}

fn declared(fetch: &mut dyn ReadCells, cell: &CellId) -> Result<Option<Type>> {
    Ok(match fetch.read(cell)?.1.r#type {
        StaticType::Metric(metric) => Some(metric.result),
        StaticType::Literal(dtype) => Some(dtype),
        _ => None,
    })
}

/// What `facts` say of the value of `cell` on the current fact: its exact
/// literal, its narrowed type, and a range of it.
pub(super) fn known(
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
    cell: &CellId,
    facts: &FilterAssumptions,
) -> Result<Known> {
    let mut dtype = evaluator.exact_literal(*cell, fetch)?;
    if dtype.is_none() && !facts.is_empty() {
        dtype = evaluator.types_on_filter(&[*cell], facts, None, fetch)?.pop().flatten();
    }
    if dtype.is_none() {
        dtype = declared(fetch, cell)?;
    }
    let range = match facts.is_empty() {
        true => None,
        false => facts.range(&crate::recoverability::term(cell, fetch)?),
    };
    Ok(Known { dtype, range })
}

/// The roles of the fact of an image (population `image`) on rows with
/// `facts`: a role is read by a prepared field projecting it from the image
/// (`key:image{"day"}`), the subject of a premise.
pub(super) fn image_roles(
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
    image: &str,
    facts: &FilterAssumptions,
) -> Result<Vec<(String, Known)>> {
    let mut fields = Vec::new();
    for subject in facts.subjects() {
        if let Term::Leaf(cell) = subject {
            if !fields.contains(cell) {
                fields.push(*cell);
            }
        }
    }
    let mut roles = Vec::new();
    for field in fields {
        let (formula, _) = fetch.read(&field)?;
        let (Operation::PreparedProjection(path), [CellInput::Cell(domain)]) =
            (&formula.operation, formula.inputs.as_slice())
        else {
            continue;
        };
        let role = match path.as_slice() {
            [] => String::new(),
            [role] => role.clone(),
            _ => continue,
        };
        let domain = Source::Input(*domain);
        if crate::semantic_plan::values::population_key(&domain, &formula, &mut *fetch)? != image {
            continue;
        }
        roles.push((role, known(evaluator, fetch, &field, facts)?));
    }
    Ok(roles)
}

/// The roles of the key value `value` on rows with `facts`: the roles of a
/// tuple, or of the identity of the fact a reference names.
pub(super) fn value_roles(
    store: &Store,
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
    value: &CellId,
    facts: &FilterAssumptions,
) -> Result<Vec<(String, Known)>> {
    let whole = known(evaluator, fetch, value, facts)?;
    let Some(dtype) = whole.dtype.clone() else { return Ok(Vec::new()) };
    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    let names = dtype.product_layout(&null)?.map(|fields| {
        fields.iter().map(|field| field.name.clone()).collect::<Vec<_>>()
    });
    let Some(names) = names else {
        let reference = declared(fetch, value)?;
        let identity = match &reference {
            Some(reference) => identity_of(store, reference)?,
            None => None,
        };
        let Some(identity) = identity else { return Ok(vec![(String::new(), whole)]) };
        if let Some(parts) = identity_tuple(fetch, &identity, *value)? {
            let mut roles = Vec::new();
            for (role, part) in parts {
                roles.push((role, known(evaluator, fetch, &part, facts)?));
            }
            return Ok(roles);
        }
        let parent = Arc::new(Term::Apply {
            function: Arc::new(identity.term.clone()),
            selected: identity.metric,
            domain: crate::recoverability::application_domain(&identity.metric, fetch)?,
            receiver: Arc::new(crate::recoverability::term(value, fetch)?),
        });
        return identity.roles.iter().map(|role| {
            let term = Term::Project { parent: parent.clone(), role: role.clone() };
            Ok((role.clone(), Known { dtype: facts.bound_of(&term)?, range: facts.range(&term) }))
        }).collect();
    };
    let term = crate::recoverability::term(value, fetch)?;
    let mut roles = Vec::new();
    for name in names {
        let role_type = dtype.role_projection(&name, &null)?.map(|projection| projection.dtype);
        let role_term = match &term {
            Term::Tuple(parts) => parts.iter()
                .find(|(role, _)| *role == name)
                .map(|(_, part)| part.as_ref().clone()),
            term => Some(Term::Project { parent: Arc::new(term.clone()), role: name.clone() }),
        };
        let range = role_term.and_then(|term| facts.range(&term));
        roles.push((name, Known { dtype: role_type, range }));
    }
    Ok(roles)
}

/// The conjunction on `components` for what is known of the roles of the
/// key they are read by. A literal set that does not narrow the
/// component's own type says nothing.
pub(super) fn conjunction(
    fetch: &mut dyn ReadCells,
    components: &[(String, CellId)],
    roles: Vec<(String, Known)>,
) -> Result<Option<Conjunction>> {
    let mut conjunction = Vec::new();
    for (role, known) in roles {
        let Some((_, component)) = components.iter().find(|(name, _)| *name == role) else { continue };
        let Some(declared) = declared(fetch, component)? else { continue };
        if let Some(constraint) = constraint_of(&declared, known, &role) {
            conjunction.push((*component, constraint));
        }
    }
    Ok(finished(conjunction))
}

/// A window read on rows with `facts`: what they say of each component of
/// its partition keys.
pub(super) fn partition_reader(
    store: &Store,
    evaluator: &mut Evaluator,
    fetch: &mut dyn ReadCells,
    partition_by: &[Expr],
    facts: &FilterAssumptions,
) -> Result<Option<Conjunction>> {
    if facts.is_empty() {
        return Ok(None);
    }
    let mut conjunction = Vec::new();
    for key in partition_by {
        for (role, component) in components(store, fetch, key)? {
            let known = known(evaluator, fetch, &component, facts)?;
            let Some(declared) = declared(fetch, &component)? else { continue };
            if let Some(constraint) = constraint_of(&declared, known, &role) {
                conjunction.push((component, constraint));
            }
        }
    }
    Ok(finished(conjunction))
}

fn finished(mut conjunction: Conjunction) -> Option<Conjunction> {
    if conjunction.is_empty() {
        return None;
    }
    conjunction.sort_by_key(|(cell, _)| *cell);
    Some(conjunction)
}

/// Whether a stage restricted to `conjunctions` holds every row the reader
/// needs: some conjunction of the stage is implied by the reader's.
pub(super) fn covers(conjunctions: &[Conjunction], reader: &Option<Conjunction>) -> bool {
    let Some(reader) = reader else { return false };
    conjunctions.iter().any(|stage| {
        stage.iter().all(|(component, needed)| {
            reader.iter().any(|(cell, known)| cell == component && implies(known, needed))
        })
    })
}

fn implies(known: &Constraint, needed: &Constraint) -> bool {
    match (known, needed) {
        (Constraint::Values(known), Constraint::Values(needed)) => {
            known.iter().all(|value| needed.contains(value))
        }
        (Constraint::Values(known), Constraint::Range(needed)) => {
            known.iter().all(|value| needed.contains(value) == Some(true))
        }
        (Constraint::Range(known), Constraint::Range(needed)) => needed.encloses(known),
        (Constraint::Range(_), Constraint::Values(_)) => false,
    }
}

/// The input of a stage restricted by `predicate`: the ordinary filter of
/// the input. Stage reads inside the input's own filters know it as a
/// premise of the filters above them (`Walk::under_filters`,
/// `Planner::reader_facts`).
pub(super) fn restricted_source(input: &Source, predicate: CellId) -> Source {
    Source::Filter { input: Box::new(input.clone()), predicate: Expr::Input(predicate), proof: None }
}

/// The constraint a known type and range give beyond the declared type of
/// the component they are applied to. A null key value has no group and no
/// window partition, so the literals of a whole key (`role` empty) need not
/// admit NULL. A tuple with a null component is a fact, so a role of a tuple
/// key keeps NULL: a known type that admits Null gives no literal set there.
/// A range comes from a comparison, which fails on NULL, so a range proves
/// the value present.
fn constraint_of(declared: &Type, known: Known, role: &str) -> Option<Constraint> {
    let Known { dtype: narrowed, range } = known;
    let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
    let clean = |dtype: &Type| dtype.without_null(&null).ok();
    let declared = clean(declared)?;
    let range = range.filter(|range| !range.unbounded());
    // Without a range, a role of a tuple key may be NULL unless its known
    // type proves otherwise (an unknown type proves nothing).
    let present = range.is_some() || role.is_empty()
        || narrowed.as_ref().is_some_and(|narrowed| narrowed.disjoint(&null).unwrap_or(false));
    let literals = narrowed.as_ref()
        .filter(|_| present)
        .and_then(clean)
        .filter(|narrowed| *narrowed != declared)
        .and_then(|narrowed| narrowed.finite_literals())
        .and_then(|literals| literals.into_iter()
            .map(|(primitive, value)| primitive.literal(&value).ok())
            .collect::<Option<Vec<_>>>());
    match (literals, range) {
        (Some(values), range) if !values.is_empty() => {
            let values = match range {
                Some(range) => values.into_iter()
                    .filter(|value| range.contains(value) != Some(false))
                    .collect(),
                None => values,
            };
            (!values.is_empty()).then_some(Constraint::Values(values))
        }
        (_, Some(range)) => Some(Constraint::Range(range)),
        _ => None,
    }
}

/// The filter predicate of each restriction; its cells are added to `cells`.
/// A restriction that cannot be written is dropped (the stage stays whole).
pub(super) fn synthesize(
    store: &Store,
    cells: &mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &mut Evaluator,
    restrictions: Vec<(StageInput, Vec<Conjunction>)>,
) -> Result<HashMap<StageInput, Restricted>> {
    let mut predicates = HashMap::new();
    for (stage, conjunctions) in restrictions {
        let predicate = Synthesis { store, cells: &mut *cells, evaluator: &mut *evaluator }.predicate(&conjunctions)?;
        if let Some(predicate) = predicate {
            predicates.insert(stage, Restricted { predicate, conjunctions });
        }
    }
    Ok(predicates)
}

/// Builds a restriction as an ordinary filter predicate on the input facts:
/// `OR` of conjunctions of `=`, `OR` of `=` and range comparisons.
struct Synthesis<'a> {
    store: &'a Store,
    cells: &'a mut BTreeMap<CellId, Arc<GraphCell>>,
    evaluator: &'a mut Evaluator,
}

impl Synthesis<'_> {
    fn cell(&mut self, formula: CellFormula) -> Result<Option<CellId>> {
        let id = formula.id()?;
        if self.cells.contains_key(&id) || self.store.cell(&id).is_some() {
            return Ok(Some(id));
        }
        let value = self.evaluator.evaluate(&formula, CellOverlay { store: self.store, local: self.cells })?;
        if matches!(value.value, Plan::Error(_)) {
            return Ok(None);
        }
        self.cells.insert(id, GraphCell::new(formula, value));
        Ok(Some(id))
    }

    /// The scalar type a literal compared with `component` is written in:
    /// the component's own named type (a day stays a day), unless it is a
    /// union.
    fn carrier(&mut self, component: CellId) -> Result<Option<Type>> {
        let (_, value) = CellOverlay { store: self.store, local: self.cells }.read(&component)?;
        let StaticType::Metric(metric) = value.r#type else { return Ok(None) };
        let null = Type::builtin(crate::semantic_plan::identity::BuiltinKind::Null);
        let carrier = metric.result.without_null(&null)?;
        let union = matches!(carrier.logical_node(), Some(crate::sets::Node::Union { .. }));
        Ok((!union && carrier.finite_literals().is_none()).then_some(carrier))
    }

    /// A literal cell of `literal`, in `carrier` when that type admits it.
    fn literal(&mut self, literal: &Type, carrier: Option<Type>) -> Result<Option<CellId>> {
        let Some((primitive, value)) = literal.single_literal() else { return Ok(None) };
        if let Some(carrier) = carrier {
            if let Some(cell) = self.typed_literal(&carrier, value)? {
                return Ok(Some(cell));
            }
        }
        self.typed_literal(primitive, value)
    }

    fn typed_literal(&mut self, primitive: &Type, value: &crate::datum::Datum) -> Result<Option<CellId>> {
        let value = value.clone();
        let mut failed = false;
        let dtype = crate::module_graph::type_cell_for(primitive, &mut |formula| {
            match self.cell(formula)? {
                Some(id) => Ok(id),
                None => {
                    failed = true;
                    Err("type cell".into())
                }
            }
        });
        let dtype = match dtype {
            Ok(dtype) => dtype,
            Err(_) if failed => return Ok(None),
            Err(error) => return Err(error),
        };
        self.cell(CellFormula {
            operation: Operation::TypedLiteral { value, singleton: true, duration: false },
            inputs: vec![CellInput::Cell(dtype)],
        })
    }

    fn call(&mut self, method: Method, left: CellId, right: CellId) -> Result<Option<CellId>> {
        self.cell(CellFormula {
            operation: Operation::Call { method, arguments: vec![Argument::Input(1)] },
            inputs: vec![CellInput::Cell(left), CellInput::Cell(right)],
        })
    }

    fn compare(&mut self, method: Method, component: CellId, literal: &Type) -> Result<Option<CellId>> {
        let carrier = self.carrier(component)?;
        match self.literal(literal, carrier)? {
            Some(literal) => self.call(method, component, literal),
            None => Ok(None),
        }
    }

    fn fold(&mut self, method: Method, parts: Vec<CellId>) -> Result<Option<CellId>> {
        let mut parts = parts.into_iter();
        let Some(mut result) = parts.next() else { return Ok(None) };
        for part in parts {
            match self.call(method, result, part)? {
                Some(next) => result = next,
                None => return Ok(None),
            }
        }
        Ok(Some(result))
    }

    fn constraint(&mut self, component: CellId, constraint: &Constraint) -> Result<Option<CellId>> {
        let mut parts = Vec::new();
        match constraint {
            Constraint::Values(values) => {
                for value in values {
                    let Some(equal) = self.compare(Method::Eq, component, value)? else { return Ok(None) };
                    parts.push(equal);
                }
                self.fold(Method::Or, parts)
            }
            Constraint::Range(range) => {
                if let Some(end) = &range.lower {
                    let method = if end.inclusive { Method::Gte } else { Method::Gt };
                    let Some(test) = self.compare(method, component, &end.literal)? else { return Ok(None) };
                    parts.push(test);
                }
                if let Some(end) = &range.upper {
                    let method = if end.inclusive { Method::Lte } else { Method::Lt };
                    let Some(test) = self.compare(method, component, &end.literal)? else { return Ok(None) };
                    parts.push(test);
                }
                self.fold(Method::And, parts)
            }
        }
    }

    fn predicate(&mut self, conjunctions: &[Conjunction]) -> Result<Option<CellId>> {
        let mut disjuncts = Vec::new();
        for conjunction in conjunctions {
            let mut parts = Vec::new();
            for (component, constraint) in conjunction {
                let Some(part) = self.constraint(*component, constraint)? else { return Ok(None) };
                parts.push(part);
            }
            let Some(conjunction) = self.fold(Method::And, parts)? else { return Ok(None) };
            disjuncts.push(conjunction);
        }
        self.fold(Method::Or, disjuncts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::datum::Datum;
    use crate::semantic_plan::evaluation::End;
    use crate::semantic_plan::identity::BuiltinKind;

    fn end_at(literal: Type, inclusive: bool) -> End {
        End { literal, inclusive }
    }

    fn number() -> Type {
        Type::builtin(BuiltinKind::Number)
    }

    fn null() -> Type {
        Type::builtin(BuiltinKind::Null)
    }

    fn literal(value: i64) -> Type {
        number().literal(&Datum::Integer(value)).unwrap()
    }

    fn known(dtype: Option<Type>, range: Option<Interval>) -> Known {
        Known { dtype, range }
    }

    fn nullable(dtype: Type) -> Type {
        dtype.union(&null()).unwrap()
    }

    fn values(constraint: Option<Constraint>) -> Option<Vec<Type>> {
        match constraint {
            Some(Constraint::Values(values)) => Some(values),
            _ => None,
        }
    }

    fn range(lower: Option<(i64, bool)>, upper: Option<(i64, bool)>) -> Interval {
        Interval {
            lower: lower.map(|(value, inclusive)| end_at(literal(value), inclusive)),
            upper: upper.map(|(value, inclusive)| end_at(literal(value), inclusive)),
        }
    }

    #[test]
    fn a_null_key_value_has_no_group_but_a_null_tuple_component_is_a_fact() {
        let declared = nullable(number());
        let two_or_null = nullable(literal(2));
        // A whole key: NULL has no group, the literal set is exact.
        let whole = constraint_of(&declared, known(Some(two_or_null.clone()), None), "");
        assert_eq!(values(whole), Some(vec![literal(2)]));
        // A role of a tuple key: (NULL, user) is a group, so no literal set.
        assert!(constraint_of(&declared, known(Some(two_or_null), None), "day").is_none());
        // A role known present keeps its literals.
        let present = constraint_of(&declared, known(Some(literal(2)), None), "day");
        assert_eq!(values(present), Some(vec![literal(2)]));
        // An unknown type proves nothing about NULL on a role.
        assert!(constraint_of(&declared, known(None, None), "day").is_none());
    }

    #[test]
    fn a_range_proves_presence_and_filters_literals() {
        let declared = nullable(number());
        let from_two = range(Some((2, true)), None);
        let on_role = constraint_of(&declared, known(Some(declared.clone()), Some(from_two.clone())), "day");
        assert!(matches!(on_role, Some(Constraint::Range(range)) if range == from_two));
        let set = literal(1).union(&literal(3)).unwrap();
        let filtered = constraint_of(&declared, known(Some(set), Some(from_two)), "day");
        assert_eq!(values(filtered), Some(vec![literal(3)]));
        // An unbounded range says nothing.
        assert!(constraint_of(&declared, known(None, Some(range(None, None))), "").is_none());
    }

    #[test]
    fn nothing_beyond_the_declared_type_and_non_literal_knowledge_give_no_constraint() {
        let declared = nullable(number());
        // The reader knows only the declared type.
        assert!(constraint_of(&declared, known(Some(declared.clone()), None), "").is_none());
        // `is_null`: only NULL, which no group of a whole key holds.
        assert!(constraint_of(&declared, known(Some(null()), None), "").is_none());
        // A negative premise on an open type: no finite set.
        let not_two = number().restrict(&literal(2).negate()).unwrap();
        assert!(constraint_of(&declared, known(Some(not_two), None), "").is_none());
        // A negative premise on a finite type: the remaining literals.
        let three = literal(1).union(&literal(2)).unwrap().union(&literal(3)).unwrap();
        let rest = three.restrict(&literal(2).negate()).unwrap();
        let mut kept = values(constraint_of(&nullable(three), known(Some(rest), None), "")).unwrap();
        kept.sort_by_key(|value| format!("{value:?}"));
        let mut expected = vec![literal(1), literal(3)];
        expected.sort_by_key(|value| format!("{value:?}"));
        assert_eq!(kept, expected);
        // A literal or the rolled Unit is not a finite literal set.
        let or_unit = literal(2).union(&Type::builtin(BuiltinKind::Unit)).unwrap();
        assert!(constraint_of(&declared, known(Some(or_unit), None), "").is_none());
    }

    #[test]
    fn booleans_and_numbers_are_literal_sets() {
        let boolean = Type::builtin(BuiltinKind::Bool);
        let truth = boolean.literal(&Datum::Boolean(true)).unwrap();
        assert_eq!(values(constraint_of(&boolean, known(Some(truth.clone()), None), "")), Some(vec![truth]));
        // A reader knowing 3.0 is covered by a stage restricted to 3.
        let day = CellId::digest(b"day");
        let three = number().literal(&Datum::Number(3.0)).unwrap();
        let stage = vec![vec![(day, Constraint::Values(vec![literal(3)]))]];
        assert!(covers(&stage, &Some(vec![(day, Constraint::Values(vec![three]))])));
        // A boolean role known true or null keeps NULL groups: no condition.
        let truth_or_null = boolean.literal(&Datum::Boolean(true)).unwrap().union(&null()).unwrap();
        assert!(constraint_of(&nullable(boolean.clone()), known(Some(truth_or_null), None), "paid").is_none());
    }

    #[test]
    fn coverage_needs_one_stage_conjunction_implied_by_the_reader() {
        let day = CellId::digest(b"day");
        let user = CellId::digest(b"user");
        let only = |constraint| vec![(day, constraint)];
        let stage = vec![only(Constraint::Values(vec![literal(2)])), only(Constraint::Values(vec![literal(3)]))];
        // A reader of day 2 is covered; one of days {2, 3} needs a single
        // conjunction holding both.
        assert!(covers(&stage, &Some(only(Constraint::Values(vec![literal(2)])))));
        assert!(!covers(&stage, &Some(only(Constraint::Values(vec![literal(2), literal(3)])))));
        assert!(covers(&[only(Constraint::Values(vec![literal(2), literal(3)]))], &Some(only(Constraint::Values(vec![literal(3)])))));
        // A reader without a condition is never covered by a restriction.
        assert!(!covers(&stage, &None));
        // A reader knowing more components is covered; one knowing fewer is not.
        let both = vec![(day, Constraint::Values(vec![literal(2)])), (user, Constraint::Values(vec![literal(1)]))];
        assert!(covers(&stage, &Some(both.clone())));
        assert!(!covers(&[both], &Some(only(Constraint::Values(vec![literal(2)])))));
    }

    #[test]
    fn ranges_cover_by_their_ends() {
        let day = CellId::digest(b"day");
        let stage = |interval| vec![vec![(day, Constraint::Range(interval))]];
        let reader = |constraint| Some(vec![(day, constraint)]);
        let closed = range(Some((2, true)), Some((4, true)));
        let half_open = range(Some((2, true)), Some((4, false)));
        assert!(covers(&stage(closed.clone()), &reader(Constraint::Range(half_open.clone()))));
        assert!(!covers(&stage(half_open.clone()), &reader(Constraint::Range(closed.clone()))));
        // A one-sided reader is not covered by a two-sided stage.
        assert!(!covers(&stage(closed.clone()), &reader(Constraint::Range(range(Some((2, true)), None)))));
        // Literals inside the range are covered, at an open end they are not.
        assert!(covers(&stage(half_open.clone()), &reader(Constraint::Values(vec![literal(2), literal(3)]))));
        assert!(!covers(&stage(half_open), &reader(Constraint::Values(vec![literal(4)]))));
        // A range never implies a literal set.
        assert!(!covers(&[vec![(day, Constraint::Values(vec![literal(2)]))]], &reader(Constraint::Range(closed))));
    }

    #[test]
    fn coverage_does_not_round_a_reader_into_the_stage_range() {
        let key = CellId::digest(b"large integer");
        let upper = number().literal(&Datum::Integer(i64::MAX)).unwrap();
        let next = number().literal(&Datum::Unsigned(1 << 63)).unwrap();
        let interval = Interval { lower: None, upper: Some(end_at(upper.clone(), true)) };
        let stage = vec![vec![(key, Constraint::Range(interval))]];
        let reader = |value| Some(vec![(key, Constraint::Values(vec![value]))]);
        assert!(covers(&stage, &reader(upper)));
        assert!(!covers(&stage, &reader(next)));
    }

    #[test]
    fn instants_and_text_have_no_common_order() {
        let time = Type::builtin(BuiltinKind::Time).literal(&Datum::String("2026-01-01T00:00:00Z".into())).unwrap();
        let text = Type::builtin(BuiltinKind::String).literal(&Datum::String("2026-01-01T00:00:00Z".into())).unwrap();
        let day = CellId::digest(b"day");
        let interval = Interval { lower: Some(end_at(time, true)), upper: None };
        assert!(!covers(&[vec![(day, Constraint::Range(interval))]], &Some(vec![(day, Constraint::Values(vec![text]))])));
    }
}
