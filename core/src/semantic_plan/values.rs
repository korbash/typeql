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
    fn tree_size(&self) -> usize {
        match self {
            Self::Metric(metric) => metric.domain.tree_size().saturating_add(metric.result.tree_size()),
            Self::Set(dtype) | Self::Literal(dtype) => dtype.tree_size(),
            Self::Composition(members) => members.iter().fold(0usize, |size, (_, member)| {
                size.saturating_add(member.tree_size())
            }),
            _ => 0,
        }
    }

    fn identity(&self) -> TypeId {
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
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Completed {
    pub(crate) value: Value,
    pub(crate) r#type: StaticType,
    pub type_hash: String,
    /// Length of the longest input chain ending at this result (see
    /// `depth::MAX_FORMULA_DEPTH`).
    #[serde(default)]
    pub(crate) depth: u32,
}
impl Completed {
    pub(crate) fn new(value: Value, r#type: StaticType) -> Result<Self> {
        // A result type is stored as a tree. A formula whose type
        // repeats a shared part, such as `tq.tuple(x, x)` in a loop, would grow
        // it exponentially: such a result is an error instead (review 8, 4.5).
        let (value, r#type) = if r#type.tree_size() > MAX_TYPE_NODES {
            (
                Value::Error(crate::error::SemanticError::new(
                    crate::error::SemanticErrorKind::General,
                    format!("the result type has more than {MAX_TYPE_NODES} nodes"),
                )),
                StaticType::Error,
            )
        } else {
            (value, r#type)
        };
        let type_hash = r#type.identity().hex();
        Ok(Self {
            value,
            r#type,
            type_hash,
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
                Err(format!("result refers to cell {} outside its formula inputs", id).into())
            }
        })
    }
}
impl Expr {
    pub(crate) fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
        match self {
            Expr::Input(id) => visit(id),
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

    /// After resolving inputs, these populations retain constraints not present in their static type.
    pub(crate) fn dynamic_population(&self, include_groups: bool) -> bool {
        match self {
            Source::Read { .. } => true,
            Source::Filter { .. } => true,
            Source::Image { .. } => true,
            Source::Group { .. } => include_groups,
            Source::Union(parts) => parts
                .iter()
                .any(|part| part.dynamic_population(include_groups)),
            Source::Product { parts, .. } => parts.iter().any(|(part, _)| part.dynamic_population(include_groups)),
            _ => false,
        }
    }
    fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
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
            Value::Namespace(_) | Value::Callable(_) | Value::Scope(_) | Value::Error(_) => Ok(()),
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
        Expr::Lookup { .. } | Expr::Node(_) => Ok(None),
    }
}

/// A property can be read on a filter of its declaration population.
/// This lookup does not prove that the two expressions are interchangeable.
pub(crate) fn metric_behind(start: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    let mut current = start;
    let mut seen = std::collections::HashSet::new();
    while seen.insert(current) {
        crate::interrupt::check()?;
        let cell = fetch.source_cell(&current)?;
        let Some((inner, facts)) = metric_link(&cell, fetch)? else { break };
        if let Some(facts) = facts {
            let selected = fetch.source_cell(&inner)?;
            if !matches!(selected.result.value, Value::Metric(_)) {
                break;
            }
            let Some(target) = cell_source(&selected, fetch)? else { break };
            if !facts.filters_from(&target)? {
                break;
            }
        }
        current = inner;
    }
    Ok(current)
}

/// Stored formula identity requires the exact population on both sides
/// of each link. A publication restricted to Bot may be Null on User
/// even if its body is total. No table or planning context enters the key.
pub(crate) fn stored_key(start: CellId, fetch: &mut dyn ReadCells) -> Result<CellId> {
    crate::interrupt::charge(0)?;
    let mut current = start;
    let mut cell = fetch.source_cell(&current)?;
    let mut seen = std::collections::HashSet::new();
    let mut path = Vec::new();
    let key = loop {
        if let Some(key) = cell.stored_key.get() {
            break *key;
        }
        crate::interrupt::check()?;
        if !seen.insert(current) {
            return Err(crate::CoreError::Internal("cycle in stored formula inputs".into()));
        }
        if !matches!(cell.result.value, Value::Metric(_)) {
            return Ok(current);
        }
        path.push(cell.clone());
        let Some((inner, facts)) = metric_link(&cell, fetch)? else { break current };
        let Some(own) = cell_source(&cell, fetch)? else { break current };
        if facts.is_some_and(|facts| facts.id() != own.id()) {
            break current;
        }
        let next = fetch.source_cell(&inner)?;
        if !matches!(next.result.value, Value::Metric(_)) {
            break current;
        }
        let Some(target) = cell_source(&next, fetch)? else { break current };
        if target.id() != own.id() {
            break current;
        }
        current = inner;
        cell = next;
    };
    // Only fully proved paths populate the slots. An overlay owns its
    // synthetic cells, so their slots have the same lifetime as the overlay.
    crate::interrupt::charge(0)?;
    for cell in path {
        let _ = cell.stored_key.set(key);
    }
    Ok(key)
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

pub(crate) fn resolve_source(
    source: &Source,
    formula: &CellFormula,
    fetch: impl crate::storage::ReadCells,
) -> Result<Source> {
    super::source::resolve(source, formula, fetch)?.expanded()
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
        let limited = crate::interrupt::with_test_plan_budget(1, || key("alias", &mut fetch));
        assert!(matches!(limited, Err(crate::CoreError::Limit(_))));
        for name in ["alias", "published", "body"] {
            assert!(cells[&id(name)].stored_key.get().is_none());
        }
        assert_eq!(key("alias", &mut fetch)?, id("body"));
        for name in ["alias", "published", "body"] {
            assert_eq!(crate::interrupt::with_test_plan_budget(0, || key(name, &mut fetch))?, id("body"));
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
        let c_source = resolve_source(&source("c"), &d_formula, &mut fetch).unwrap();
        let e_source = resolve_source(&source("e"), &d_formula, &mut fetch).unwrap();
        assert_eq!(
            crate::storage::canonical_key(&c_source).unwrap(),
            crate::storage::canonical_key(&e_source).unwrap()
        );
        assert!(resolve_source(&source("a"), &d_formula, &mut fetch).is_err());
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
            return Err("cycle in immutable parameter inputs".into());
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
