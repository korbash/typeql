//! Typed transformations shared by the persistent arena and the external graph
//! adapter. Walk state belongs to one operation, never to a catalogue revision.
use crate::formula::{Expression, FormulaSource, Id, Metadata};
use std::collections::{HashMap, HashSet};
type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) enum Transform {
    Pullback {
        from: Id,
        parent: Id,
        projection: HashMap<String, Id>,
    },
    Rebase {
        from: Id,
        to: Id,
        names: HashMap<String, String>,
    },
}

pub(crate) trait Store {
    fn expression(&self, id: Id) -> Result<Expression>;
    fn insert(&mut self, expression: Expression) -> Result<Id>;
    fn identity(&self, plan: Id) -> Result<Option<String>>;
    fn source(&self, source: &FormulaSource) -> Result<crate::catalog::Source>;
}

/// Both roots use the same memo. Boundary children are not visited, and a node
/// that does not change retains its original ID, including all its metadata.
pub(crate) fn transform<S: Store>(
    store: &mut S,
    roots: &[Id],
    operation: &Transform,
) -> Result<(Vec<Id>, usize)> {
    fn visit<S: Store>(
        store: &mut S,
        id: Id,
        operation: &Transform,
        memo: &mut HashMap<Id, Id>,
        active: &mut HashSet<Id>,
    ) -> Result<Id> {
        if let Some(id) = memo.get(&id) {
            return Ok(*id);
        }
        if !active.insert(id) {
            return Err("cyclic expression graph".into());
        }
        let mut expression = store.expression(id)?;
        let result = match (&expression, operation) {
            (
                Expression::Field { plan, name, .. },
                Transform::Pullback {
                    from,
                    parent,
                    projection,
                },
            ) if plan == from => {
                if let Some(value) = projection.get(name) {
                    store.expression(*value)?;
                    *value
                } else if store.identity(*from)?.as_deref() == Some(name.as_str()) {
                    store.expression(*parent)?;
                    *parent
                } else {
                    store.insert(Expression::Property {
                        meta: Metadata {
                            target_plan: Some(*from),
                            origin: Some(id),
                            ..Metadata::default()
                        },
                        parent: *parent,
                        name: name.clone(),
                    })?
                }
            }
            (Expression::Field { plan, name, .. }, Transform::Rebase { from, to, names }) => {
                if plan == from {
                    store.insert(Expression::Field {
                        meta: Metadata {
                            origin: Some(id),
                            ..Metadata::default()
                        },
                        plan: *to,
                        name: names.get(name).unwrap_or(name).clone(),
                    })?
                } else {
                    id
                }
            }
            _ => {
                let mut changed = false;
                let metric_relation = matches!(expression, Expression::MetricRelation { .. });
                let in_query = matches!(expression, Expression::InQuery { .. });
                let range_contains = matches!(expression, Expression::RangeContains { .. });
                expression.map_links(false, &mut |child, name| {
                    if child == 0 || name == "field_parent" {
                        return Ok(child);
                    }
                    if matches!(operation, Transform::Rebase { .. })
                        && (metric_relation && name != "parent"
                            || in_query && name == "candidate"
                            || range_contains && name == "parameter")
                    {
                        return Ok(child);
                    }
                    let next = visit(store, child, operation, memo, active)?;
                    changed |= next != child;
                    Ok(next)
                })?;
                if let Transform::Rebase { from, to, .. } = operation {
                    let slot = match &mut expression {
                        Expression::Aggregate { metric_source, .. } => metric_source.as_mut(),
                        Expression::Top { input_source, .. } => input_source.as_mut(),
                        _ => None,
                    };
                    if let Some(source) = slot {
                        if store.source(source)?.id == Some(*from) {
                            *source = FormulaSource::Data(Box::new(crate::catalog::Source {
                                tag: "plan".into(),
                                id: Some(*to),
                                ..crate::catalog::Source::default()
                            }));
                            changed = true;
                        }
                    }
                }
                if changed {
                    expression.mark_origin(id);
                    store.insert(expression)?
                } else {
                    id
                }
            }
        };
        active.remove(&id);
        memo.insert(id, result);
        Ok(result)
    }
    let mut memo = HashMap::new();
    let mut active = HashSet::new();
    let values = roots
        .iter()
        .map(|id| visit(store, *id, operation, &mut memo, &mut active))
        .collect::<Result<Vec<_>>>()?;
    Ok((values, memo.len()))
}

/// Same-name fields take precedence, then the first matching formula key.
#[cfg(test)]
pub(crate) fn rebase_names(
    source: &[(String, Option<String>)],
    target: &[(String, Option<String>)],
) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for (name, key) in source {
        if target.iter().any(|(other, _)| other == name) {
            continue;
        }
        if let Some(key) = key {
            if let Some((alias, _)) = target.iter().find(|(_, other)| other.as_ref() == Some(key)) {
                names.insert(name.clone(), alias.clone());
            }
        }
    }
    names
}

struct Registered<'a> {
    arena: &'a mut crate::arena::Arena,
    catalog: &'a crate::catalog::Catalog,
}
impl Registered<'_> {
    fn close_source(&self, source: &mut FormulaSource) -> Result<()> {
        if let FormulaSource::Runtime { _runtime } = source {
            *source = FormulaSource::Data(Box::new(self.catalog.sources.runtime_typed(*_runtime)?));
        }
        fn validate(
            source: &crate::catalog::Source,
            catalog: &crate::catalog::Catalog,
        ) -> Result<()> {
            if source.tag == "plan" {
                if let Some(id) = source.id {
                    if !catalog.plans.contains_key(&(id as u64))? {
                        return Err(format!("unknown registered plan {id}").into());
                    }
                }
            }
            if let Some(input) = &source.input {
                validate(input, catalog)?;
            }
            for source in source.alternatives.iter().chain(&source.branches) {
                validate(source, catalog)?;
            }
            Ok(())
        }
        if let FormulaSource::Data(source) = source {
            validate(source, self.catalog)?;
        }
        Ok(())
    }
}
impl Store for Registered<'_> {
    fn expression(&self, id: Id) -> Result<Expression> {
        self.arena.get(id)
    }
    fn insert(&mut self, mut expression: Expression) -> Result<Id> {
        // capture/finish previously resolved sources only in returned new nodes.
        // Preserve that snapshot behaviour without materializing a formula graph.
        match &mut expression {
            Expression::InQuery {
                candidate_source, ..
            } => self.close_source(candidate_source)?,
            Expression::MetricRelation { value_source, .. } => self.close_source(value_source)?,
            Expression::Aggregate {
                metric_source: Some(source),
                ..
            } => self.close_source(source)?,
            Expression::Top {
                input_source: Some(source),
                ..
            } => self.close_source(source)?,
            _ => (),
        }
        let meta = expression.meta_mut();
        if let Some(FormulaSource::Runtime { _runtime }) = &meta.source_type {
            if let Some(plan) = self.catalog.runtime_targets.get(_runtime) {
                if !self.catalog.plans.contains_key(plan)? {
                    return Err(format!("unknown registered target plan {plan}").into());
                }
                meta.target_plan = Some(*plan as Id);
            }
        }
        // origin is transient graph provenance: finish removes it on persistent
        // registration. Other metadata (including field_parent) stays intact.
        meta.origin = None;
        self.arena.intern_typed(expression)
    }
    fn identity(&self, plan: Id) -> Result<Option<String>> {
        Ok(self
            .catalog
            .plans
            .get(&(plan as u64))?
            .and_then(|plan| plan.identity))
    }
    fn source(&self, source: &FormulaSource) -> Result<crate::catalog::Source> {
        Ok(match source {
            FormulaSource::Stored { source_id } => {
                serde_json::from_value(self.catalog.sources.expand(*source_id)?)
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?
            }
            FormulaSource::Data(source) => source.as_ref().clone(),
            FormulaSource::Runtime { _runtime } => {
                self.catalog.sources.runtime_record(*_runtime)?.data.clone()
            }
        })
    }
}

/// No context helper is invoked while these borrows are held: Store methods
/// access the two already-borrowed typed stores directly.
#[cfg(test)]
pub(crate) fn registered(roots: &[Id], operation: &Transform) -> Result<Vec<Id>> {
    crate::context::with(|context| {
        let catalog = context.catalog.borrow();
        let mut arena = context.arena.borrow_mut();
        let plans = match operation {
            Transform::Pullback {
                from,
                parent,
                projection,
            } => {
                arena.get(*parent)?;
                for id in projection.values() {
                    arena.get(*id)?;
                }
                [*from, 0]
            }
            Transform::Rebase { from, to, .. } => [*from, *to],
        };
        for plan in plans.into_iter().filter(|plan| *plan != 0) {
            if !catalog.plans.contains_key(&(plan as u64))? {
                return Err(format!("unknown registered plan {plan}").into());
            }
        }
        let (result, visits) = transform(
            &mut Registered {
                arena: &mut arena,
                catalog: &catalog,
            },
            roots,
            operation,
        )?;
        crate::diagnostics::add(&context.stats.transform_visits, visits as u64);
        Ok(result)
    })
}

/// Keys are computed against current registered sources. The cache is local to
/// this operation so rebinding a runtime source cannot leave a stale key.
pub(crate) fn registered_keys(roots: &[Id]) -> Result<Vec<String>> {
    crate::context::with(|context| {
        crate::diagnostics::add(&context.stats.field_key_calls, 1);
        let catalog = context.catalog.borrow();
        let mut arena = context.arena.borrow_mut();
        for id in roots {
            arena.get(*id)?;
        }
        let store = Registered {
            arena: &mut arena,
            catalog: &catalog,
        };
        let mut keys = Keys {
            store: &store,
            memo: HashMap::new(),
            active: HashSet::new(),
        };
        roots.iter().map(|id| keys.key(*id)).collect()
    })
}
struct Keys<'a, S> {
    store: &'a S,
    memo: HashMap<Id, String>,
    active: HashSet<Id>,
}
impl<S: Store> Keys<'_, S> {
    fn list(&mut self, ids: &[Id]) -> Result<String> {
        ids.iter()
            .map(|id| self.key(*id))
            .collect::<Result<Vec<_>>>()
            .map(|keys| keys.join(","))
    }
    fn key(&mut self, id: Id) -> Result<String> {
        if id == 0 {
            return Ok("nil".into());
        }
        if let Some(key) = self.memo.get(&id) {
            return Ok(key.clone());
        }
        if !self.active.insert(id) {
            return Err("cyclic expression graph".into());
        }
        let e = self.store.expression(id)?;
        let key = match &e {
            Expression::Field { plan, name, .. } => format!("field({plan},{name})"),
            Expression::Literal { value, .. } => format!("literal({value})"),
            Expression::Null { .. } => "null".into(),
            Expression::Parameter { name, .. } => format!("parameter({name})"),
            Expression::Binary {
                operator,
                left,
                right,
                ..
            }
            | Expression::Compare {
                operator,
                left,
                right,
                ..
            }
            | Expression::Boolean {
                operator,
                left,
                right,
                ..
            } => format!(
                "{}({operator},{},{})",
                e.tag(),
                self.key(*left)?,
                self.key(*right)?
            ),
            Expression::Unary {
                operator, operand, ..
            } => format!("unary({operator},{})", self.key(*operand)?),
            Expression::Call {
                name, arguments, ..
            } => format!("call({name},{})", self.list(arguments)?),
            Expression::Coalesce { arguments, .. } => {
                format!("coalesce({})", self.list(arguments)?)
            }
            Expression::Case {
                branches, default, ..
            } => {
                let parts = branches
                    .iter()
                    .map(|branch| {
                        Ok(format!(
                            "{}->{}",
                            self.key(branch.when)?,
                            self.key(branch.then_value)?
                        ))
                    })
                    .collect::<Result<Vec<_>>>()?;
                format!("case({},else={})", parts.join(","), self.key(*default)?)
            }
            Expression::In {
                value, candidates, ..
            } => format!("in({},{})", self.key(*value)?, self.list(candidates)?),
            Expression::InQuery {
                value, candidate, ..
            } => format!("in_query({},{})", self.key(*value)?, self.key(*candidate)?),
            Expression::NullCheck { meta, value } => format!(
                "null_check({},{})",
                meta.negated.unwrap_or(false),
                self.key(*value)?
            ),
            Expression::RangeContains {
                parameter, value, ..
            } => format!(
                "range_contains({},{})",
                self.key(*parameter)?,
                self.key(*value)?
            ),
            Expression::Aggregate {
                meta,
                name,
                metric,
                dimensions,
                ..
            } => format!(
                "aggregate({name},{},{}{})",
                self.key(*metric)?,
                self.list(dimensions)?,
                if let Some(id) = meta.dimension_filter.filter(|id| *id > 0) {
                    format!(",defined:{}", self.key(id)?)
                } else {
                    String::new()
                }
            ),
            Expression::Window {
                name,
                metric,
                arguments,
                partition_by,
                order_by,
                ..
            } => format!(
                "window({name},{},args={},partition={},order={})",
                self.key(*metric)?,
                self.list(arguments)?,
                self.list(partition_by)?,
                self.list(order_by)?
            ),
            Expression::Cube { value, .. } | Expression::GroupingFlag { value, .. } => format!(
                "{}({})",
                if matches!(e, Expression::Cube { .. }) {
                    "cube"
                } else {
                    "grouping"
                },
                self.key(*value)?
            ),
            Expression::Top {
                value,
                by,
                other,
                limit,
                ..
            } => format!(
                "top({limit},{},{},{})",
                self.key(*value)?,
                self.key(*by)?,
                self.key(*other)?
            ),
            Expression::Pair { values, .. } => format!("pair({})", self.list(values)?),
            Expression::ValueUnion { alternatives, .. } => {
                format!("value_union({})", self.list(alternatives)?)
            }
            Expression::Relation { parent, target, .. } => format!(
                "relation({},{}.{})",
                self.key(*parent)?,
                target.table,
                target.column
            ),
            Expression::MetricRelation {
                meta,
                parent,
                key,
                value,
                value_source,
            } => {
                let source = self.store.source(value_source)?;
                let name = if source.tag == "unit" {
                    "unit".into()
                } else if let Some(key) = source.key {
                    key
                } else {
                    format!(
                        "plan:{}",
                        source
                            .id
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "null".into())
                    )
                };
                format!(
                    "metric_relation({},{},{},source:{name}{})",
                    self.key(*parent)?,
                    self.key(*key)?,
                    self.key(*value)?,
                    meta.asof
                        .as_ref()
                        .map(|asof| format!(",asof:{asof}"))
                        .unwrap_or_default()
                )
            }
            Expression::Record { plan, .. } => format!("record({plan})"),
            Expression::Property { parent, name, .. } => {
                format!("property({},{name})", self.key(*parent)?)
            }
            Expression::Result { meta } => format!(
                "result({})",
                serde_json::to_string(&meta.description)
                    .map_err(|e| crate::CoreError::Invalid(e.to_string()))?
            ),
            Expression::Struct { name, .. } | Expression::Unused { name, .. } => {
                format!("{}({name})", e.tag())
            }
            Expression::Group { .. } => return Err("unknown formula node group".into()),
        };
        self.active.remove(&id);
        self.memo.insert(id, key.clone());
        Ok(key)
    }
}

/// Measures only the internal metric transformation, including its field keys.
#[cfg(test)]
pub(crate) fn metric_transform<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    crate::context::with(|context| {
        struct Scope<'a>(&'a crate::diagnostics::Stats);
        impl Drop for Scope<'_> {
            fn drop(&mut self) {
                self.0.transform_depth.set(self.0.transform_depth.get() - 1);
            }
        }
        crate::diagnostics::add(&context.stats.transform_calls, 1);
        context
            .stats
            .transform_depth
            .set(context.stats.transform_depth.get() + 1);
        let _scope = Scope(&context.stats);
        f()
    })
}
