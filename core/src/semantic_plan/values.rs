//! Immutable semantic values. These data carry no external handles, SQL text,
//! positions or declaration records. All CellId leaves must be formula inputs.
use super::{Expr, Type};
use crate::formula::ExpressionKind;
use crate::storage::{CellFormula, CellId, CellInput};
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
        left: Box<Source>,
        right: Box<Source>,
        roles: Vec<String>,
    },
    Nominal {
        domain: Type,
    },
    Filter {
        input: Box<Source>,
        predicate: Expr,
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
    fn tree_size(&self, limit: usize) -> usize {
        let mut memo = std::collections::HashMap::new();
        let mut types = Vec::new();
        fn collect<'a>(dtype: &'a StaticType, types: &mut Vec<&'a Type>) {
            match dtype {
                StaticType::Metric(metric) => types.extend([&metric.domain, &metric.result]),
                StaticType::Set(dtype) | StaticType::Literal(dtype) => types.push(dtype),
                StaticType::Composition(members) => {
                    for (_, member) in members {
                        collect(member, types);
                    }
                }
                _ => {}
            }
        }
        collect(self, &mut types);
        types.into_iter().fold(0usize, |size, dtype| {
            size.saturating_add(dtype.tree_size(limit, &mut memo))
                .min(limit.saturating_add(1))
        })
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
        use sha2::{Digest, Sha256};
        // A result type is stored and hashed as a tree. A formula whose type
        // repeats a shared part, such as `tq.tuple(x, x)` in a loop, would grow
        // it exponentially: such a result is an error instead (review 8, 4.5).
        let (value, r#type) = if r#type.tree_size(MAX_TYPE_NODES) > MAX_TYPE_NODES {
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
        let type_hash = format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(&r#type)?)
        );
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
        use sha2::{Digest, Sha256};
        Ok(format!(
            "owned:{:x}",
            Sha256::digest(crate::storage::canonical_key(self)?)
        ))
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

    pub(super) fn observed_key(&self) -> Option<(&Self, &Expr)> {
        match self {
            Self::Image { input, key }
            | Self::Group {
                input,
                group_key: Some(key),
            } => Some((input, key)),
            _ => None,
        }
    }

    pub(crate) fn covers(&self, receiver: &Source) -> Result<bool> {
        super::domains::source_covers(self, receiver, None)
    }
    /// Terminal read rows have an execution-local separator, not public facts.
    /// Group keys are explicit typed values; internal case/membership checks
    /// may still use raw row identity without converting it to a scalar value.
    pub(crate) fn execution_local_identity(&self) -> bool {
        match self {
            Source::Read { .. } => true,
            Source::Filter { input, .. } => input.execution_local_identity(),
            Source::Union(parts) => parts.iter().any(Source::execution_local_identity),
            Source::Product { left, right, .. } => {
                left.execution_local_identity() || right.execution_local_identity()
            }
            _ => false,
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
            Source::Product { left, right, .. } => {
                left.dynamic_population(include_groups) || right.dynamic_population(include_groups)
            }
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
            Source::Product { left, right, .. } => {
                left.visit_inputs(visit)?;
                right.visit_inputs(visit)
            }
            Source::Filter { input, predicate } => {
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
    fn visit_inputs(&self, visit: &mut impl FnMut(&CellId) -> Result<()>) -> Result<()> {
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
thread_local! {
    /// Resolved source of each input cell. A source follows its input chain to
    /// the root, so without this every link of a long chain walks the whole
    /// chain again (review 8, 4.5). Results of a CellId never change; the
    /// cache is dropped at each semantic command.
    static RESOLVED: std::cell::RefCell<std::collections::HashMap<CellId, Source>> =
        std::cell::RefCell::new(std::collections::HashMap::new());
}
const RESOLVED_LIMIT: usize = 1 << 16;
pub(crate) fn forget_resolved_sources() {
    RESOLVED.with(|cache| cache.borrow_mut().clear());
}
/// Source input resolution walks immutable cells only. It may inspect transitive
/// inputs, but that expansion never becomes the caller's saved result or edges.
pub(crate) fn population_key(
    source: &Source,
    formula: &CellFormula,
    fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<String> {
    resolve_source(source, formula, fetch)?.population_key()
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
    mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<Source> {
    fn walk(
        source: &Source,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        active: &mut BTreeSet<CellId>,
    ) -> Result<Source> {
        match source {
            Source::Input(id) => {
                if !formula
                    .inputs
                    .iter()
                    .any(|input| matches!(input,CellInput::Cell(input) if input==id))
                {
                    return Err("source reference outside formula inputs".into());
                }
                if let Some(resolved) = RESOLVED.with(|cache| cache.borrow().get(id).cloned()) {
                    return Ok(resolved);
                }
                if !active.insert(id.clone()) {
                    return Err("cycle in immutable source inputs".into());
                }
                let (input_formula, value) = fetch(id)?;
                value.validate_inputs(&input_formula)?;
                let source = match value.value {
                    Value::Metric(metric) => metric.source,
                    Value::Set {
                        source: Some(source),
                        ..
                    } => source,
                    Value::Set {
                        plan: SetPlan::Static(domain),
                        source: None,
                    } => Source::Nominal { domain },
                    _ => return Err("input has no logical source".into()),
                };
                let resolved = walk(&source, &input_formula, fetch, active)?;
                active.remove(id);
                RESOLVED.with(|cache| {
                    let mut cache = cache.borrow_mut();
                    if cache.len() >= RESOLVED_LIMIT {
                        cache.clear();
                    }
                    cache.insert(*id, resolved.clone());
                });
                Ok(resolved)
            }
            Source::Unit | Source::Read { .. } | Source::Nominal { .. } => Ok(source.clone()),
            Source::Union(parts) => {
                let mut normalized = Vec::new();
                for part in parts {
                    match walk(part, formula, fetch, active)? {
                        Source::Union(parts) => normalized.extend(parts),
                        part => normalized.push(part),
                    }
                }
                let mut keyed = normalized
                    .into_iter()
                    .map(|part| Ok((crate::storage::canonical_key(&part)?, part)))
                    .collect::<Result<Vec<_>>>()?;
                keyed.sort_by(|a, b| a.0.cmp(&b.0));
                keyed.dedup_by(|a, b| a.0 == b.0);
                if keyed.len() == 1 {
                    Ok(keyed.pop().unwrap().1)
                } else {
                    Ok(Source::Union(
                        keyed.into_iter().map(|(_, part)| part).collect(),
                    ))
                }
            }
            Source::Product { left, right, roles } => Ok(Source::Product {
                left: Box::new(walk(left, formula, fetch, active)?),
                right: Box::new(walk(right, formula, fetch, active)?),
                roles: roles.clone(),
            }),
            Source::Filter { input, predicate } => Ok(Source::Filter {
                input: Box::new(walk(input, formula, fetch, active)?),
                predicate: predicate.clone(),
            }),
            Source::Image { input, key } => Ok(Source::Image {
                input: Box::new(walk(input, formula, fetch, active)?),
                key: key.clone(),
            }),
            Source::Group { input, group_key } => Ok(Source::Group {
                input: Box::new(walk(input, formula, fetch, active)?),
                group_key: group_key.clone(),
            }),
        }
    }
    walk(source, formula, &mut fetch, &mut BTreeSet::new())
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
    bytes: Vec<u8>,
    unit: bool,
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
            bytes: name.as_bytes().into(),
            unit: name == "unit",
        }
    }
}
impl Source {
    pub(crate) fn comparison_key(&self) -> Result<ResolvedSourceKey> {
        Ok(ResolvedSourceKey {
            bytes: crate::storage::canonical_key(self)?,
            unit: matches!(self, Source::Unit),
        })
    }
}

/// Parameters retain their declaration through selected members and aliases.
/// This walk reads immutable formal inputs and never introduces stored edges.
pub(crate) fn is_parameter(
    cell: &CellId,
    mut fetch: impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    let mut active = BTreeSet::new();
    let mut cell = cell.clone();
    loop {
        if !active.insert(cell.clone()) {
            return Err("cycle in immutable parameter inputs".into());
        }
        let (formula, value) = fetch(&cell)?;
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
