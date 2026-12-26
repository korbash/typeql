//! Immutable semantic values. These data carry no external handles, SQL text,
//! positions or declaration records. All CellId leaves must be formula inputs.
use super::{source::{cell_source, ResolvedSource}, Expr, Type, TypeId};
use crate::formula::ExpressionKind;
use crate::storage::{CellFormula, CellId, CellInput, GraphCell, ReadCells};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
type Result<T> = std::result::Result<T, crate::CoreError>;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Source {
    Unit,
    /// Terminal parameter of an explicit physical implementation, rather than
    /// a company dimension or a request to compute represented expressions.
    Read {
        binding: String,
    },
    Input(CellId),
    Union(Vec<Source>),
    Product {
        /// Each population contributes one fact, or this many spliced positional roles.
        parts: Vec<(Source, usize)>,
        roles: Vec<String>,
    },
    Nominal {
        domain: Type,
    },
    Filter {
        input: Box<Source>,
        predicate: Expr,
        #[serde(skip)]
        proof: Option<std::sync::Arc<super::evaluation::FilterBound>>,
    },
    Image {
        input: Box<Source>,
        key: Expr,
    },
    Group {
        input: Box<Source>,
        group_key: Option<Expr>,
    },
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct MetricType {
    pub domain: Type,
    pub result: Type,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct MetricPlan {
    pub shape: crate::model::MetricShape,
    pub source: Source,
    pub expression: Expr,
    pub properties: crate::metric_properties::Properties,
    pub unique: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum SetPlan {
    Static(Type),
    Defined(CellId),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum Value {
    Metric(MetricPlan),
    Set {
        plan: SetPlan,
        source: Option<Source>,
    },
    Literal {
        expression: Expr,
    },
    Namespace(String),
    Callable(crate::lua_boundary::CallableKey),
    Scope(crate::scope::FileScope),
    Composition {
        members: Vec<(String, CellId)>,
        constraints: Vec<CellId>,
    },
    /// A checked table, with the proof that its rows are facts.
    Table(Box<crate::table_key::KeyProof>),
    Error(crate::error::SemanticError),
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) enum StaticType {
    Metric(MetricType),
    Set(Type),
    Literal(Type),
    Namespace,
    Callable,
    Scope,
    Composition(Vec<(String, StaticType)>),
    Error,
}
/// Largest result type, in nodes written out as a tree.
pub(crate) const MAX_TYPE_NODES: usize = 1 << 16;
impl StaticType {
    pub(crate) fn tree_size(&self) -> usize {
        match self {
            Self::Metric(metric) => metric.domain.tree_size().saturating_add(metric.result.tree_size()),
            Self::Set(dtype) | Self::Literal(dtype) => dtype.tree_size(),
            Self::Composition(members) => members.iter().fold(0usize, |size, (_, member)| {
                size.saturating_add(member.tree_size())
            }),
            _ => 0,
        }
    }

    pub(crate) fn identity(&self) -> TypeId {
        match self {
            Self::Metric(metric) => TypeId::metric(metric.domain.identity(), metric.result.identity()),
            Self::Set(dtype) => TypeId::tagged(b"dimension", &[dtype.identity()]),
            Self::Literal(dtype) => TypeId::tagged(b"literal", &[dtype.identity()]),
            Self::Namespace => TypeId::tagged(b"namespace", &[]),
            Self::Callable => TypeId::tagged(b"callable", &[]),
            Self::Scope => TypeId::tagged(b"scope", &[]),
            Self::Composition(members) => TypeId::of(&(
                "composition",
                members.iter().map(|(name, dtype)| (name, dtype.identity())).collect::<Vec<_>>(),
            )),
            Self::Error => TypeId::tagged(b"error", &[]),
        }
    }
}
#[derive(Clone, Debug, Serialize)]
pub struct Completed {
    pub(crate) value: Value,
    pub(crate) r#type: StaticType,
    /// Length of the longest input chain ending at this result (see
    /// `depth::MAX_FORMULA_DEPTH`).
    pub(crate) depth: u32,
}
impl Completed {
    /// The builder records which expression supplied an alias. Its selected
    /// definition already has a signature, including the exact population.
    pub(crate) fn named_reference(selected: CellId, value: &Self) -> Result<Self> {
        let plan = match (&value.value, &value.r#type) {
            (Value::Metric(plan), StaticType::Metric(_)) => Value::Metric(MetricPlan {
                expression: Expr::Input(selected),
                source: Source::Input(selected),
                ..plan.clone()
            }),
            (Value::Set { source, .. }, StaticType::Set(dtype)) => Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source: source.as_ref().map(|_| Source::Input(selected)),
            },
            _ => return Err("namespace value reference is not a dimension or metric".into()),
        };
        Self::new(plan, value.r#type.clone())
    }

    /// Identity of the static type. Equal bounds of different exact sets
    /// share it, see `Domain::signature_id`.
    pub(crate) fn type_id(&self) -> TypeId {
        self.r#type.identity()
    }

    pub(crate) fn new(value: Value, r#type: StaticType) -> Result<Self> {
        // A result type is stored as a tree. A formula whose type
        // repeats a shared part, such as `tq.tuple(x, x)` in a loop, would grow
        // it exponentially: such a result is an error instead (review 8, 4.5).
        let limit = MAX_TYPE_NODES;
        let (value, r#type) = if r#type.tree_size() > limit {
            (
                Value::Error(crate::error::SemanticError::new(
                    crate::error::SemanticErrorKind::TypeSize,
                    format!("the result type has more than {limit} nodes"),
                )),
                StaticType::Error,
            )
        } else {
            (value, r#type)
        };
        Ok(Self {
            value,
            r#type,
            depth: 0,
        })
    }
    pub(crate) fn validate_inputs(&self, formula: &CellFormula) -> Result<()> {
        let allowed = formula
            .inputs
            .iter()
            .filter_map(|input| match input {
                CellInput::Cell(id) => Some(id),
                _ => None,
            })
            .collect::<BTreeSet<_>>();
        self.value.visit_inputs(&mut |id| {
            if allowed.contains(id) {
                Ok(())
            } else {
                Err(crate::CoreError::Internal(format!("result refers to cell {id} outside its formula inputs")))
            }
        })
    }
}
impl Expr {
    pub(crate) fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
        match self {
            Expr::Input(id) => visit(id),
            Expr::ImplementationChoice(inputs) => inputs.iter().try_for_each(visit),
            Expr::Apply { function, receiver } => {
                visit(function)?;
                visit(receiver)
            }
            Expr::Lookup {
                function,
                receiver,
                lookup,
            } => {
                visit(function)?;
                visit(receiver)?;
                if let super::Lookup::DiscriminatedInverse { selected } = lookup {
                    visit(selected)?;
                }
                Ok(())
            }
            Expr::Node(node) => {
                // Collect borrowed links first so the closures do not borrow the
                // caller's visitor simultaneously. No subtree is cloned.
                let mut expressions = Vec::new();
                let mut sources = Vec::new();
                let mut plans = Vec::new();
                node.visit_refs(
                    &mut |expr| {
                        expressions.push(expr);
                        Ok(())
                    },
                    &mut |plan| {
                        plans.push(plan);
                        Ok(())
                    },
                    &mut |source| {
                        sources.push(source);
                        Ok(())
                    },
                )?;
                for expr in expressions {
                    expr.visit_inputs(visit)?;
                }
                for source in plans.into_iter().chain(sources) {
                    source.visit_inputs(visit)?;
                }
                Ok(())
            }
        }
    }
}
impl Source {
    pub(crate) fn population_key(&self) -> Result<String> {
        super::source::ResolvedSource::owned_address(self)
    }

    pub(super) fn declared_input(&self) -> Result<Option<&CellId>> {
        match self {
            Self::Input(id) => Ok(Some(id)),
            Self::Unit => Ok(None),
            _ => Err(crate::CoreError::Internal(
                "operation produced an undeclared source".into(),
            )),
        }
    }

    pub(crate) fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
        match self {
            Source::Unit | Source::Read { .. } | Source::Nominal { .. } => Ok(()),
            Source::Input(id) => visit(id),
            Source::Union(parts) => {
                for part in parts {
                    part.visit_inputs(visit)?;
                }
                Ok(())
            }
            Source::Product { parts, .. } => {
                for (part, _) in parts {
                    part.visit_inputs(visit)?;
                }
                Ok(())
            }
            Source::Filter {
                input, predicate, ..
            } => {
                input.visit_inputs(visit)?;
                predicate.visit_inputs(visit)
            }
            Source::Image { input, key } => {
                input.visit_inputs(visit)?;
                key.visit_inputs(visit)
            }
            Source::Group { input, group_key } => {
                input.visit_inputs(visit)?;
                if let Some(key) = group_key {
                    key.visit_inputs(visit)?;
                }
                Ok(())
            }
        }
    }
}
impl Value {
    pub(crate) fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
        match self {
            Value::Metric(metric) => {
                metric.source.visit_inputs(visit)?;
                metric.expression.visit_inputs(visit)
            }
            Value::Set { plan, source } => {
                if let SetPlan::Defined(id) = plan {
                    visit(id)?;
                }
                if let Some(source) = source {
                    source.visit_inputs(visit)?;
                }
                Ok(())
            }
            Value::Literal { expression } => expression.visit_inputs(visit),
            Value::Composition {
                members,
                constraints,
            } => {
                for id in members.iter().map(|(_, id)| id).chain(constraints) {
                    visit(id)?;
                }
                Ok(())
            }
            Value::Namespace(_) | Value::Callable(_) | Value::Scope(_) | Value::Table(_) | Value::Error(_) => Ok(()),
        }
    }
}
/// Source input resolution walks immutable cells only. It may inspect transitive
/// inputs, but that expansion never becomes the caller's saved result or edges.
pub(crate) fn population_key(
    source: &Source,
    formula: &CellFormula,
    fetch: impl crate::storage::ReadCells,
) -> Result<String> {
    Ok(super::source::resolve(source, formula, fetch)?
        .address()
        .to_owned())
}

/// Follow only publications and unguarded reads on a set. A guarded
/// application is a case expression. A relation reads a different fact.
/// source_cell keeps branch-local narrowing out of both comparisons.
fn metric_link(
    cell: &GraphCell,
    fetch: &mut dyn ReadCells,
) -> Result<Option<(CellId, Option<ResolvedSource>)>> {
    let Value::Metric(plan) = &cell.result.value else { return Ok(None) };
    match &plan.expression {
        Expr::Input(inner) => Ok(Some((*inner, None))),
        Expr::Apply { function, receiver } => {
            let set = fetch.source_cell(receiver)?;
            if !matches!(set.result.value, Value::Set { .. }) {
                return Ok(None);
            }
            Ok(cell_source(&set, fetch)?.map(|facts| (*function, Some(facts))))
        }
        Expr::ImplementationChoice(_) | Expr::Lookup { .. } | Expr::Node(_) => Ok(None),
    }
}

/// A property can be read on a filter of its declaration population.
/// This lookup does not prove that the two expressions are interchangeable.
pub(crate) fn metric_behind(start: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    MetricOrigin::Property.find(start, fetch)
}

/// Stored formula identity requires the exact population on both sides
/// of each link. A publication restricted to Bot may be Null on User
/// even if its body is total. No table or planning context enters the key.
pub(crate) fn stored_key(start: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    MetricOrigin::Stored.find(start, fetch)
}

/// A member on a related fact remains an application, including the guards
/// generated from its typed receiver and exact selected declaration. Lookup
/// scopes and name subscriptions do not change that application. Only follow
/// ordinary member links; a narrowed publication, arbitrary CASE or stage
/// keeps its own stored key. The comparison token is never a graph input.
#[derive(Debug, PartialEq, Eq, Hash)]
struct StoredApplication {
    population: CellId,
    root: CellId,
    steps: Vec<(CellId, TypeId)>,
}

fn stored_application(
    mut key: CellId,
    fetch: &mut dyn ReadCells,
) -> Result<Option<StoredApplication>> {
    use crate::storage::cell_operation::Operation;
    let mut steps = Vec::new();
    let mut population = None;
    loop {
        let cell = fetch.source_cell(&key)?;
        let Operation::Member(member) = &cell.formula.operation else { break };
        if member.projection || member.condition.is_some() {
            break;
        }
        let Some((receiver, selected)) = super::subject::member_inputs(&cell.formula, fetch)?
        else { break };
        let input = fetch.source_cell(&receiver)?;
        if !matches!(input.result.value, Value::Metric(_))
            || !matches!(cell.result.value, Value::Metric(_))
        {
            break;
        }
        if population.is_none() {
            population = cell_source(&cell, fetch)?.map(|source| source.id());
        }
        steps.push((selected, input.result.r#type.identity()));
        key = stored_key(receiver, fetch)?;
    }
    Ok(population.map(|population| StoredApplication {
        population,
        root: key,
        steps,
    }))
}

/// A record's sorted formulas give each equivalent path one real cell.
/// The consumer retains every recipe and its own table, including ties.
#[derive(Default)]
pub(crate) struct StoredApplications(std::collections::HashMap<StoredApplication, CellId>);

impl StoredApplications {
    pub(crate) fn register(&mut self, key: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
        let Some(application) = stored_application(key, fetch)? else {
            return Ok(key);
        };
        Ok(*self.0.entry(application).or_insert(key))
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// A synthetic application on another fact can only be read from
    /// the index if that exact typed path is actually stored there.
    pub(crate) fn find(&self, key: CellId, fetch: &mut dyn ReadCells) -> Result<Option<CellId>> {
        if self.is_empty() {
            return Ok(None);
        }
        let application = stored_application(key, fetch)?;
        Ok(application.and_then(|app| self.0.get(&app).copied()))
    }

    pub(crate) fn resolve(&self, key: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
        Ok(self.find(key, fetch)?.unwrap_or(key))
    }
}

#[derive(Clone, Copy)]
enum MetricOrigin {
    Property,
    Stored,
}

impl MetricOrigin {
    fn slot(self, cell: &GraphCell) -> &std::sync::OnceLock<Option<std::sync::Arc<CellId>>> {
        match self {
            Self::Property => &cell.metric_behind,
            Self::Stored => &cell.queries().stored_key,
        }
    }

    fn find(self, mut id: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
        crate::interrupt::charge(0)?;
        let mut cell = fetch.source_cell(&id)?;
        let mut seen = std::collections::HashSet::new();
        let mut path = Vec::new();
        let known = loop {
            if let Some(target) = self.slot(&cell).get() {
                if path.is_empty() {
                    return Ok(target.as_deref().copied().unwrap_or(id));
                }
                break target.as_ref();
            }
            crate::interrupt::check()?;
            if !matches!(cell.result.value, Value::Metric(_)) {
                break None;
            }
            if matches!(self, Self::Property) {
                crate::interrupt::count_work(crate::interrupt::WorkKind::MetricOrigins);
            }
            let Some((inner, facts)) = metric_link(&cell, fetch)? else { break None };
            if !seen.insert(id) {
                return Err(crate::CoreError::Internal("cycle in metric origins".into()));
            }
            let next = fetch.source_cell(&inner)?;
            match self {
                Self::Property => {
                    if let Some(facts) = facts {
                        if !matches!(next.result.value, Value::Metric(_)) {
                            break None;
                        }
                        let Some(target) = cell_source(&next, fetch)? else { break None };
                        if !facts.filters_from(&target)? {
                            break None;
                        }
                    }
                }
                Self::Stored => {
                    if !matches!(next.result.value, Value::Metric(_)) {
                        break None;
                    }
                    let Some(own) = cell_source(&cell, fetch)? else { break None };
                    if facts.is_some_and(|facts| facts.id() != own.id()) {
                        break None;
                    }
                    let Some(target) = cell_source(&next, fetch)? else { break None };
                    if target.id() != own.id() {
                        break None;
                    }
                }
            }
            path.push(cell);
            id = inner;
            cell = next;
        };
        // None means the cell is its own origin. Terminal reads need no
        // allocation. All links share one ID without owning any graph cells.
        crate::interrupt::charge(0)?;
        if self.slot(&cell).get().is_none() {
            let _ = self.slot(&cell).set(None);
        }
        let result = known.map_or(id, |key| **key);
        if !path.is_empty() {
            let target = known.cloned().unwrap_or_else(|| std::sync::Arc::new(id));
            for link in path {
                let _ = self.slot(&link).set(Some(target.clone()));
            }
        }
        Ok(result)
    }
}

/// Dependencies of a completed value, interpreted independently of any
/// reader's assumptions. A property selects its own inputs and combines
/// their answers. No slot is locked while reading another cell.
pub(crate) trait ValueProperty: Clone {
    fn slot(cell: &GraphCell) -> &std::sync::OnceLock<Self>;
    fn inputs(cell: &GraphCell, pending: &mut Vec<CellId>) -> Result<Self>;
    fn combine(&mut self, input: Self);
    fn finish(self, value: &Completed) -> Result<Self>;
    fn complete(&self) -> bool { false }

    fn derive(root: &CellId, fetch: &mut dyn ReadCells) -> Result<Self> {
        let mut id = *root;
        let mut active = std::collections::HashSet::new();
        let mut pending = Vec::new();
        struct Frame<T> {
            id: CellId,
            cell: std::sync::Arc<GraphCell>,
            base: usize,
            partial: T,
        }
        let mut path = Vec::<Frame<Self>>::new();
        loop {
            crate::interrupt::charge(0)?;
            let cell = fetch.source_cell(&id)?;
            if let Some(known) = Self::slot(&cell).get() {
                if let Some(parent) = path.last_mut() {
                    parent.partial.combine(known.clone());
                } else {
                    return Ok(known.clone());
                }
            } else {
                crate::interrupt::check()?;
                if !active.insert(id) {
                    return Err(crate::CoreError::Internal("cycle in immutable value inputs".into()));
                }
                let base = pending.len();
                let partial = Self::inputs(&cell, &mut pending)?;
                path.push(Frame { id, cell, base, partial });
            }
            // Finish all frames whose direct inputs have now been consumed.
            while let Some(Frame { base, partial, .. }) = path.last() {
                if partial.complete() {
                    pending.truncate(*base);
                }
                if pending.len() > *base {
                    break;
                }
                let Frame { id: done, cell, partial, .. } = path.pop().unwrap();
                let answer = partial.finish(&cell.result)?;
                crate::interrupt::charge(0)?;
                let _ = Self::slot(&cell).set(answer.clone());
                active.remove(&done);
                let Some(parent) = path.last_mut() else { return Ok(answer) };
                parent.partial.combine(answer);
            }
            id = pending.pop().expect("unvisited input");
        }
    }
}

/// Whether retyping this scalar under extra premises can encounter a
/// conditional property. An application may also apply to a related fact:
/// the narrowing evaluator checks that it is the current fact before
/// transferring any bounds. The property is independent of those bounds.
#[derive(Clone, Copy)]
pub(crate) struct ConditionalRead(bool);

pub(crate) fn reads_conditional(cell: &CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    Ok(ConditionalRead::derive(cell, fetch)?.0)
}

impl CellFormula {
    pub(super) fn conditional_result(&self) -> bool {
        self.source_when().is_some()
            || matches!(
                self.operation,
                crate::storage::cell_operation::Operation::HistoryProjection(_)
            )
    }
}

impl ValueProperty for ConditionalRead {
    fn slot(cell: &GraphCell) -> &std::sync::OnceLock<Self> {
        &cell.queries().conditional_read
    }

    fn inputs(cell: &GraphCell, pending: &mut Vec<CellId>) -> Result<Self> {
        if cell.formula.conditional_result() {
            return Ok(Self(true));
        }
        if let Value::Metric(plan) = &cell.result.value {
            use crate::storage::cell_operation::Operation;
            let member = matches!(
                cell.formula.operation,
                Operation::Member(_) | Operation::PiecewiseMember(_)
            );
            plan.expression.visit_inputs(&mut |input| {
                if member || super::evaluation::current_fact_input(&cell.formula, input) {
                    pending.push(*input);
                }
                Ok(())
            })?;
        }
        Ok(Self(false))
    }

    fn combine(&mut self, input: Self) {
        self.0 |= input.0;
    }

    fn complete(&self) -> bool {
        self.0
    }

    fn finish(self, _: &Completed) -> Result<Self> {
        Ok(self)
    }
}

/// Whether the field expression needs its own aggregate or window stage.
/// A set operand is tested for membership in its original population.
/// Computing that population can require earlier stages even for a
/// pointwise field on a row already found in it.
#[derive(Clone, Copy)]
pub(crate) struct PointwiseField(bool);

pub(crate) fn pointwise_field(cell: &CellId, fetch: &mut dyn ReadCells) -> Result<bool> {
    Ok(PointwiseField::derive(cell, fetch)?.0)
}

impl ValueProperty for PointwiseField {
    fn slot(cell: &GraphCell) -> &std::sync::OnceLock<Self> {
        &cell.queries().pointwise_field
    }

    fn inputs(cell: &GraphCell, pending: &mut Vec<CellId>) -> Result<Self> {
        let expression = match &cell.result.value {
            Value::Metric(plan) => &plan.expression,
            Value::Literal { expression } => expression,
            Value::Set { .. } => return Ok(Self(true)),
            _ => return Ok(Self(false)),
        };
        if introduces_stage(expression) {
            return Ok(Self(false));
        }
        expression.visit_inputs(&mut |input| {
            pending.push(*input);
            Ok(())
        })?;
        Ok(Self(true))
    }

    fn combine(&mut self, input: Self) {
        self.0 &= input.0;
    }

    fn complete(&self) -> bool { !self.0 }

    fn finish(self, _: &Completed) -> Result<Self> { Ok(self) }
}

fn introduces_stage(expression: &Expr) -> bool {
    matches!(expression, Expr::Node(node) if matches!(node.kind,
        ExpressionKind::Aggregate { .. } | ExpressionKind::First { .. } | ExpressionKind::Window { .. }))
}

/// Maximum number of aggregate/window operations on an input path.
/// Follow the completed value's actual dependencies, not all formula edges
/// (which include name resolution). Physical stage placement remains local.
#[derive(Clone, Copy)]
pub(crate) struct StageDepth(pub u32);

impl ValueProperty for StageDepth {
    fn slot(cell: &GraphCell) -> &std::sync::OnceLock<Self> {
        &cell.queries().stage_depth
    }

    fn inputs(cell: &GraphCell, pending: &mut Vec<CellId>) -> Result<Self> {
        cell.result.value.visit_inputs(&mut |input| {
            pending.push(*input);
            Ok(())
        })?;
        Ok(Self(0))
    }

    fn combine(&mut self, input: Self) {
        self.0 = self.0.max(input.0);
    }

    fn finish(self, value: &Completed) -> Result<Self> {
        let expression = match &value.value {
            Value::Metric(plan) => Some(&plan.expression),
            Value::Literal { expression } => Some(expression),
            _ => None,
        };
        let stage = expression.is_some_and(introduces_stage);
        crate::interrupt::count_work(crate::interrupt::WorkKind::StageDepths);
        Ok(Self(self.0 + u32::from(stage)))
    }
}

/// Which input a pointwise scalar can observe. The choice of actual
/// rows, including missing records and branch guards, is query-local.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum ScalarAccess {
    Constant,
    Read(std::sync::Arc<str>),
    Context,
}

impl ScalarAccess {
    fn expression(expression: &Expr, pending: &mut Vec<CellId>) -> Result<Self> {
        use ExpressionKind::*;
        match expression {
            Expr::Input(id) => {
                pending.push(*id);
                Ok(Self::Constant)
            }
            Expr::Node(node) => match &node.kind {
                Literal { .. } | Null {} | Unit {} => Ok(Self::Constant),
                Field { plan: plan @ Source::Read { .. }, name }
                    if name != crate::model::FACT_IDENTITY =>
                {
                    Ok(Self::Read(plan.population_key()?.into()))
                }
                Binary { left, right, .. } | Compare { left, right, .. }
                | Boolean { left, right, .. } => {
                    let mut access = Self::expression(left, pending)?;
                    if access != Self::Context {
                        access.combine(Self::expression(right, pending)?);
                    }
                    Ok(access)
                }
                Unary { operand, .. } | NullCheck { value: operand } => Self::expression(operand, pending),
                Call { arguments, .. } | Coalesce { arguments } => {
                    let mut access = Self::Constant;
                    for argument in arguments {
                        access.combine(Self::expression(argument, pending)?);
                        if access == Self::Context {
                            break;
                        }
                    }
                    Ok(access)
                }
                _ => Ok(Self::Context),
            },
            _ => Ok(Self::Context),
        }
    }
}

impl ValueProperty for ScalarAccess {
    fn slot(cell: &GraphCell) -> &std::sync::OnceLock<Self> {
        &cell.queries().scalar_access
    }

    fn inputs(cell: &GraphCell, pending: &mut Vec<CellId>) -> Result<Self> {
        let expression = match &cell.result.value {
            Value::Metric(plan) if !matches!(plan.source, Source::Group { .. }) => &plan.expression,
            Value::Literal { expression } => expression,
            _ => return Ok(Self::Context),
        };
        let base = pending.len();
        let access = Self::expression(expression, pending)?;
        if access == Self::Context {
            pending.truncate(base);
        } else {
            pending[base..].reverse();
        }
        Ok(access)
    }

    fn combine(&mut self, input: Self) {
        match (&*self, input) {
            (Self::Constant, value) => *self = value,
            (_, Self::Constant) => (),
            (Self::Read(left), Self::Read(right)) if *left == right => (),
            _ => *self = Self::Context,
        }
    }

    fn complete(&self) -> bool {
        *self == Self::Context
    }

    fn finish(self, value: &Completed) -> Result<Self> {
        use crate::storage_kind::StorageKind;
        crate::interrupt::count_work(crate::interrupt::WorkKind::CellAccesses);
        if matches!(self, Self::Read(_)) {
            let StaticType::Metric(dtype) = &value.r#type else { return Ok(Self::Context) };
            if matches!(dtype.result, Type::Absent) {
                return Ok(Self::Context);
            }
            // A uniform scalar kind is required at every step. A variant
            // may observe the part selected by the current reader.
            let (_, kind) = dtype.result.scalar_storage()?;
            if matches!(kind, StorageKind::Any | StorageKind::Unknown | StorageKind::Record) {
                return Ok(Self::Context);
            }
        }
        Ok(self)
    }
}

pub(crate) fn population_of(value: Value) -> Option<Source> {
    match value {
        Value::Set {
            source: Some(source),
            ..
        } => Some(source),
        Value::Set {
            plan: SetPlan::Static(domain),
            ..
        } => Some(Source::Nominal { domain }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        formula::{Expression, Metadata, Operator},
        metric_properties::Properties,
    };
    use std::collections::BTreeMap;
    fn scalar_type(name: &str) -> Type {
        use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};
        Type::Base(if name == "Number" {
            BaseIdentity::Builtin(BuiltinKind::Number)
        } else {
            BaseIdentity::Declared(NominalDeclKey {
                namespace: "demo".into(),
                name: name.into(),
            })
        })
    }
    fn formula(operation: &str, inputs: &[&str]) -> CellFormula {
        CellFormula {
            operation: crate::storage::cell_operation::Operation::fixture(
                operation.into(),
                Default::default(),
            ),
            inputs: inputs
                .iter()
                .map(|id| CellInput::Cell(CellId::fixture(*id)))
                .collect(),
        }
    }
    fn metric(source: Source, expression: Expr) -> Value {
        Value::Metric(MetricPlan {
            shape: crate::model::MetricShape::Scalar,
            source,
            expression,
            properties: Properties { nullable: false },
            unique: false,
        })
    }
    fn add(left: &str, right: &str) -> Expr {
        Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Binary {
                operator: Operator::Add,
                left: Expr::Input(CellId::fixture(left)),
                right: Expr::Input(CellId::fixture(right)),
            },
        }))
    }
    #[test]
    fn stored_applications_match_across_scopes_only_on_the_same_path() -> Result<()> {
        use crate::storage::{CellOverlay, Store};
        let store = Store::memory()?;
        let id = CellId::fixture;
        let mut cells = BTreeMap::new();
        let deal = scalar_type("Deal");
        let user = scalar_type("User");
        let base = Source::Nominal { domain: deal.clone() };
        let relation = StaticType::Metric(MetricType {
            domain: deal.clone(), result: user.clone(),
        });
        let result = StaticType::Metric(MetricType {
            domain: deal.clone(), result: scalar_type("Number"),
        });
        for name in ["buyer", "seller"] {
            cells.insert(id(name), GraphCell::new(
                formula(name, &[]),
                Completed::new(metric(base.clone(), Expr::unit()), relation.clone())?,
            ));
        }
        for name in ["country", "city"] {
            cells.insert(id(name), GraphCell::new(
                formula(name, &[]),
                Completed::new(
                    metric(Source::Nominal { domain: user.clone() }, Expr::unit()),
                    StaticType::Metric(MetricType {
                        domain: user.clone(), result: scalar_type("Number"),
                    }),
                )?,
            ));
        }
        let restricted = Source::Filter {
            input: Box::new(base.clone()), predicate: Expr::Input(id("paid")), proof: None,
        };
        cells.insert(id("paid_buyer"), GraphCell::new(
            formula("restricted", &["paid", "buyer"]),
            Completed::new(
                metric(restricted, Expr::Input(id("buyer"))),
                relation.clone(),
            )?,
        ));
        // Lookup and publication cells differ between model and report.
        for name in ["local", "imported"] {
            cells.insert(id(name), GraphCell::new(
                formula(name, &["buyer"]),
                Completed::new(metric(base.clone(), Expr::Input(id("buyer"))), relation.clone())?,
            ));
        }
        for (name, receiver, selected) in [
            ("stored", "local", "country"),
            ("query", "imported", "country"),
            ("seller_country", "seller", "country"),
            ("paid_country", "paid_buyer", "country"),
            ("other", "local", "city"),
        ] {
            let input = id(receiver);
            let expression = Expr::Apply { receiver: input, function: id(selected) };
            cells.insert(id(name), GraphCell::new(
                CellFormula::application(input, id(selected)),
                Completed::new(metric(Source::Input(input), expression), result.clone())?,
            ));
        }
        let mut fetch = CellOverlay { store: &store, local: &cells };
        let mut key = |name: &str| stored_application(id(name), &mut fetch);
        let stored = key("stored")?.expect("composition");
        assert_eq!(key("query")?.as_ref(), Some(&stored));
        for other in ["seller_country", "paid_country", "other"] {
            assert_ne!(key(other)?.as_ref(), Some(&stored));
        }
        let mut index = StoredApplications::default();
        index.register(id("stored"), &mut fetch)?;
        assert_eq!(index.find(id("query"), &mut fetch)?, Some(id("stored")));
        assert_eq!(index.find(id("paid_country"), &mut fetch)?, None);
        Ok(())
    }

    #[test]
    fn stored_formula_keys_require_exact_population_and_survive_interruption() -> Result<()> {
        use crate::storage::{CellOverlay, Store};
        use std::sync::{Arc, atomic::{AtomicBool, Ordering}};
        let id = CellId::fixture;
        let store = Store::memory()?;
        let domain = scalar_type("User");
        let dtype = StaticType::Metric(MetricType {
            domain: domain.clone(), result: scalar_type("Number"),
        });
        let mut cells = BTreeMap::new();
        let base = Source::Nominal { domain: domain.clone() };
        let filtered = Source::Filter {
            input: Box::new(base.clone()), predicate: Expr::Input(id("predicate")), proof: None,
        };
        let mut insert = |name: &str, inputs: &[&str], value, dtype| -> Result<()> {
            let formula = formula(name, inputs);
            let result = Completed::new(value, dtype)?;
            result.validate_inputs(&formula)?;
            cells.insert(id(name), GraphCell::new(formula, result));
            Ok(())
        };
        insert("body", &[], metric(base.clone(), Expr::unit()), dtype.clone())?;
        insert("published", &["body"], metric(base.clone(), Expr::Input(id("body"))), dtype.clone())?;
        insert("alias", &["published"], metric(base.clone(), Expr::Input(id("published"))), dtype.clone())?;
        insert("bot", &["predicate"], Value::Set {
            plan: SetPlan::Static(domain.clone()), source: Some(filtered.clone()),
        }, StaticType::Set(domain.clone()))?;
        insert("partial", &["predicate", "body"], metric(filtered.clone(), Expr::Input(id("body"))), dtype.clone())?;
        insert("read", &["bot", "body"], metric(Source::Input(id("bot")), Expr::Apply {
            function: id("body"), receiver: id("bot"),
        }), dtype.clone())?;
        insert("on_bot", &["bot", "partial"], metric(Source::Input(id("bot")), Expr::Apply {
            function: id("partial"), receiver: id("bot"),
        }), dtype.clone())?;
        insert("relation", &["body", "published"], metric(base, Expr::Apply {
            function: id("body"), receiver: id("published"),
        }), dtype)?;
        let mut fetch = CellOverlay { store: &store, local: &cells };
        let key = |name: &str, fetch: &mut CellOverlay<'_>| stored_key(id(name), fetch);
        let limited = crate::interrupt::cancel_after(1, || key("alias", &mut fetch));
        assert!(matches!(limited, Err(crate::CoreError::Limit(_))));
        for name in ["alias", "published", "body"] {
            assert!(cells[&id(name)].queries().stored_key.get().is_none());
        }
        assert_eq!(key("alias", &mut fetch)?, id("body"));
        for name in ["alias", "published", "body"] {
            assert_eq!(crate::interrupt::cancel_after(0, || key(name, &mut fetch))?, id("body"));
        }
        let flag = Arc::new(AtomicBool::new(true));
        crate::interrupt::install(flag.clone());
        let cancelled = key("alias", &mut fetch);
        flag.store(false, Ordering::Release);
        assert!(matches!(cancelled, Err(crate::CoreError::Limit(message)) if message == crate::interrupt::CANCELLED));
        assert_eq!(key("partial", &mut fetch)?, id("partial"));
        assert_eq!(key("on_bot", &mut fetch)?, id("partial"));
        assert_eq!(key("read", &mut fetch)?, id("read"));
        assert_eq!(metric_behind(id("read"), &mut fetch)?, id("body"));
        assert_eq!(key("relation", &mut fetch)?, id("relation"));
        Ok(())
    }

    #[test]
    fn properties_follow_original_inputs_and_retry_after_failed_reads() -> Result<()> {
        use crate::storage::{CellOverlay, Store};
        use crate::interrupt::{cancel_after, WorkCounters, WorkKind};
        use std::sync::Arc;
        let id = CellId::fixture;
        let store = Store::memory()?;
        let domain = scalar_type("User");
        let dtype = StaticType::Metric(MetricType {
            domain: domain.clone(), result: scalar_type("Number"),
        });
        let cell = |name: &str, inputs: &[&str], expression, dtype| {
            let formula = formula(name, inputs);
            let result = Completed::new(metric(Source::Unit, expression), dtype)?;
            result.validate_inputs(&formula)?;
            Ok::<_, crate::CoreError>(GraphCell::new(formula, result))
        };
        let alias = cell("alias", &["input"], Expr::Input(id("input")), dtype.clone())?;
        let mut cells = BTreeMap::from([(id("alias"), alias.clone())]);
        let derive = |cells: &BTreeMap<CellId, Arc<GraphCell>>| {
            let mut fetch = CellOverlay { store: &store, local: cells };
            [
                metric_behind(id("alias"), &mut fetch).map(drop),
                StageDepth::derive(&id("alias"), &mut fetch).map(drop),
                ScalarAccess::derive(&id("alias"), &mut fetch).map(drop),
            ]
        };
        let empty = || {
            assert!(alias.metric_behind.get().is_none());
            assert!(alias.queries().stage_depth.get().is_none());
            assert!(alias.queries().scalar_access.get().is_none());
        };
        assert!(derive(&cells).iter().all(Result::is_err));
        empty();
        cells.insert(id("input"), cell("back", &["alias"], Expr::Input(id("alias")), dtype.clone())?);
        assert!(derive(&cells).iter().all(|result| matches!(result, Err(crate::CoreError::Internal(_)))));
        empty();

        let field = Expr::Node(Box::new(Expression {
            meta: Metadata::default(),
            kind: ExpressionKind::Field { plan: Source::Read { binding: "events".into() }, name: "cost".into() },
        }));
        let original = cell("field", &[], field.clone(), dtype.clone())?;
        cells.insert(id("input"), original.clone());
        assert!(cancel_after(1, || derive(&cells)).iter().all(Result::is_err));
        empty();
        // An evaluator narrowing types for one branch must not change the
        // scalar classification of a shared dependency.
        struct Narrowed<'a> {
            base: CellOverlay<'a>,
            narrowed: Arc<GraphCell>,
        }
        impl ReadCells for Narrowed<'_> {
            fn cell(&mut self, _: &CellId) -> Result<Arc<GraphCell>> {
                Ok(self.narrowed.clone())
            }
            fn source_cell(&mut self, id: &CellId) -> Result<Arc<GraphCell>> {
                self.base.cell(id)
            }
        }
        let narrowed = cell("field", &[], field, StaticType::Metric(MetricType {
            domain: domain.clone(), result: domain,
        }))?;
        let mut fetch = Narrowed {
            base: CellOverlay { store: &store, local: &cells },
            narrowed: narrowed.clone(),
        };
        let work = WorkCounters::default();
        let _guard = work.enter();
        assert_eq!(metric_behind(id("alias"), &mut fetch)?, id("input"));
        assert_eq!(StageDepth::derive(&id("alias"), &mut fetch)?.0, 0);
        assert!(matches!(ScalarAccess::derive(&id("alias"), &mut fetch)?, ScalarAccess::Read(_)));
        assert!(narrowed.queries().scalar_access.get().is_none());
        assert!(original.queries().scalar_access.get().is_some());
        assert!(cancel_after(0, || derive(&cells)).iter().all(Result::is_ok));
        for kind in [WorkKind::StageDepths, WorkKind::MetricOrigins, WorkKind::CellAccesses] {
            assert_eq!(work.count(kind), 2);
        }
        // The same expression with a variant type requires all row context.
        let variant = BTreeMap::from([(id("variant"), narrowed)]);
        let mut variant = CellOverlay { store: &store, local: &variant };
        assert!(matches!(ScalarAccess::derive(&id("variant"), &mut variant)?, ScalarAccess::Context));

        let flag = Arc::new(std::sync::atomic::AtomicBool::new(true));
        crate::interrupt::install(flag.clone());
        let cancelled = derive(&cells);
        flag.store(false, std::sync::atomic::Ordering::Release);
        assert!(cancelled.iter().all(|result| matches!(result,
            Err(crate::CoreError::Limit(message)) if message == crate::interrupt::CANCELLED)));
        Ok(())
    }

    #[test]
    fn a_transitive_source_walk_keeps_only_direct_inputs_in_the_saved_descendant() {
        let domain = scalar_type("Item");
        let mut cells = BTreeMap::new();
        cells.insert(
            CellId::fixture("domain"),
            (
                formula("dimension", &[]),
                Value::Set {
                    plan: SetPlan::Static(domain.clone()),
                    source: Some(Source::Nominal {
                        domain: domain.clone(),
                    }),
                },
            ),
        );
        for name in ["a", "b", "e"] {
            let expression = Expr::Node(Box::new(Expression {
                meta: Metadata::default(),
                kind: ExpressionKind::Field {
                    plan: Source::Input(CellId::fixture("domain")),
                    name: name.into(),
                },
            }));
            cells.insert(
                CellId::fixture(name),
                (
                    formula("field", &["domain"]),
                    metric(Source::Input(CellId::fixture("domain")), expression),
                ),
            );
        }
        cells.insert(
            CellId::fixture("c"),
            (
                formula("binary", &["a", "b"]),
                metric(Source::Input(CellId::fixture("a")), add("a", "b")),
            ),
        );
        let d_formula = formula("binary", &["c", "e"]);
        let value = metric(Source::Input(CellId::fixture("c")), add("c", "e"));
        let completed = Completed::new(
            value,
            StaticType::Metric(MetricType {
                domain: domain.clone(),
                result: scalar_type("Number"),
            }),
        )
        .unwrap();
        completed.validate_inputs(&d_formula).unwrap();
        let source = |id: &str| Source::Input(CellId::fixture(id));
        let mut visited = Vec::new();
        let mut fetch = |id: &CellId| {
            visited.push(id.clone());
            let (formula, value) = cells
                .get(id)
                .cloned()
                .ok_or("missing immutable test input")?;
            let dtype = match value {
                Value::Set { .. } => StaticType::Set(domain.clone()),
                _ => StaticType::Metric(MetricType {
                    domain: domain.clone(),
                    result: scalar_type("Number"),
                }),
            };
            Ok((formula, Completed::new(value, dtype)?))
        };
        let c_source = super::super::source::resolve(&source("c"), &d_formula, &mut fetch).unwrap();
        let e_source = super::super::source::resolve(&source("e"), &d_formula, &mut fetch).unwrap();
        assert_eq!(c_source.id(), e_source.id());
        assert!(super::super::source::resolve(&source("a"), &d_formula, &mut fetch).is_err());
        assert!(
            visited.contains(&CellId::fixture("a")) && visited.contains(&CellId::fixture("domain"))
        );
        // Resolution inspected A transitively, but the result still has only C/E.
        completed.validate_inputs(&d_formula).unwrap();
        let Value::Metric(mut bad) = completed.value else {
            panic!("metric result")
        };
        bad.source = source("a");
        let bad = Completed::new(Value::Metric(bad), completed.r#type).unwrap();
        assert!(bad.validate_inputs(&d_formula).is_err());
    }
    #[test]
    fn a_saved_result_cannot_hide_a_cell_reference_in_an_expression_plan() {
        let formula = formula("binary", &["a", "b"]);
        let value = metric(Source::Unit, add("a", "hidden"));
        let completed = Completed::new(
            value,
            StaticType::Metric(MetricType {
                domain: scalar_type("Item"),
                result: scalar_type("Number"),
            }),
        )
        .unwrap();
        assert!(completed.validate_inputs(&formula).is_err());
    }
}

/// Lossless comparison data for this computation only. It is never serialized
/// or persisted, and cannot establish freshness or validate a saved name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct ResolvedSourceKey {
    pub(super) address: CellId,
    pub(super) unit: bool,
}
impl std::fmt::Display for ResolvedSourceKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(if self.unit { "unit" } else { "logical source" })
    }
}
impl ResolvedSourceKey {
    pub(super) fn is_unit(&self) -> bool {
        self.unit
    }
    #[cfg(test)]
    pub(super) fn fixture(name: &str) -> Self {
        Self {
            address: CellId::digest(name.as_bytes()),
            unit: name == "unit",
        }
    }
}
impl Source {
    pub(crate) fn comparison_key(&self) -> Result<ResolvedSourceKey> {
        if matches!(self, Self::Unit) {
            return Ok(super::source::ResolvedSource::unit_key());
        }
        Ok(super::source::ResolvedSource::owned(self)?.comparison_key())
    }
}

/// Parameters retain their declaration through selected members and aliases.
/// This walk reads immutable formal inputs and never introduces stored edges.
pub(crate) fn is_parameter(
    cell: &CellId,
    mut fetch: impl crate::storage::ReadCells,
) -> Result<bool> {
    let mut active = BTreeSet::new();
    let mut cell = cell.clone();
    loop {
        if !active.insert(cell.clone()) {
            return Err(crate::CoreError::Internal("cycle in immutable parameter inputs".into()));
        }
        let (formula, value) = fetch.read(&cell)?;
        value.validate_inputs(&formula)?;
        let expression = match value.value {
            Value::Metric(plan) => plan.expression,
            Value::Error(cause) => return Err(cause.into()),
            _ => return Ok(false),
        };
        match expression {
            Expr::Input(input) => cell = input,
            Expr::Apply { function, .. } => cell = function,
            Expr::Node(node) => {
                return Ok(matches!(
                    *node,
                    crate::formula::Expression {
                        kind: ExpressionKind::Parameter { .. },
                        ..
                    }
                ))
            }
            _ => return Ok(false),
        }
    }
}
