//! Immutable semantic values. These data carry no external handles, SQL text,
//! positions or declaration records. All CellId leaves must be formula inputs.
use super::{Expr, Type, TypeId};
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

    pub(crate) fn covers(&self, receiver: &Source) -> Result<bool> {
        super::domains::source_covers(self, receiver, None)
    }

    pub(super) fn observed_key(&self) -> Option<(&Self, &Expr)> {
        match self {
            Self::Image { input, key } | Self::Group { input, group_key: Some(key) } => {
                Some((input, key))
            }
            _ => None,
        }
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
    fn source_comparison_checks_the_current_predicate_before_its_input() {
        fn chain(count: usize) -> Source {
            let mut source = Source::Unit;
            for i in 0..count {
                source = Source::Filter {
                    input: Box::new(source),
                    predicate: Expr::Input(CellId::fixture(&format!("p{i}"))),
                    proof: None,
                };
            }
            source
        }
        let left = chain(500);
        let mut right = left.clone();
        let Source::Filter { predicate, .. } = &mut right else {
            unreachable!()
        };
        *predicate = Expr::Input(CellId::fixture("different"));
        let (equal, work) = crate::interrupt::measured_work(|| left.same_recipe(&right).unwrap());
        assert!(!equal);
        assert_eq!(work, 0);
        let (reflexive, work) =
            crate::interrupt::measured_work(|| left.same_recipe(&left).unwrap());
        assert!(reflexive);
        assert_eq!(work, 0);
        let copied = left.clone();
        let (equal_copy, work) =
            crate::interrupt::measured_work(|| left.same_recipe(&copied).unwrap());
        assert!(equal_copy);
        assert_eq!(work, 500);
        assert_eq!(
            left.comparison_key().unwrap() == right.comparison_key().unwrap(),
            equal
        );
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
    /// Compare operation arguments before descending into population inputs.
    /// Serializing a filter's full input for each failed comparison revisits
    /// every remaining prefix of a chain. Proof annotations are not recipe
    /// identity (they are skipped by the serialized comparison key too).
    pub(crate) fn same_recipe(&self, other: &Self) -> Result<bool> {
        let mut pending = vec![(self, other)];
        while let Some((a, b)) = pending.pop() {
            // Header equality is part of the caller's proof step. Charge
            // traversal of population inputs, not an extra step for every
            // atomic comparison in the surrounding type proof. Cancellation
            // still applies when a comparison needs no descent.
            crate::interrupt::charge(0)?;
            // Emptiness compares a population with itself. Its input grain
            // is the same immutable object, not another recipe to traverse.
            if std::ptr::eq(a, b) {
                continue;
            }
            match (a, b) {
                (Self::Unit, Self::Unit) => {}
                (Self::Input(a), Self::Input(b)) if a == b => {}
                (Self::Read { binding: a }, Self::Read { binding: b }) if a == b => {}
                (Self::Nominal { domain: a }, Self::Nominal { domain: b }) if a == b => {}
                (
                    Self::Filter {
                        input: a,
                        predicate: x,
                        ..
                    },
                    Self::Filter {
                        input: b,
                        predicate: y,
                        ..
                    },
                )
                | (Self::Image { input: a, key: x }, Self::Image { input: b, key: y }) => {
                    if crate::storage::canonical_key(x)? != crate::storage::canonical_key(y)? {
                        return Ok(false);
                    }
                    crate::interrupt::charge(1)?;
                    pending.push((a, b));
                }
                (
                    Self::Group {
                        input: a,
                        group_key: x,
                    },
                    Self::Group {
                        input: b,
                        group_key: y,
                    },
                ) => {
                    if crate::storage::canonical_key(x)? != crate::storage::canonical_key(y)? {
                        return Ok(false);
                    }
                    crate::interrupt::charge(1)?;
                    pending.push((a, b));
                }
                (
                    Self::Product {
                        left: a,
                        right: b,
                        roles: x,
                    },
                    Self::Product {
                        left: c,
                        right: d,
                        roles: y,
                    },
                ) if x == y => {
                    crate::interrupt::charge(2)?;
                    pending.extend([(a.as_ref(), c.as_ref()), (b.as_ref(), d.as_ref())]);
                }
                (Self::Union(a), Self::Union(b)) if a.len() == b.len() => {
                    crate::interrupt::charge(a.len())?;
                    pending.extend(a.iter().zip(b))
                }
                _ => return Ok(false),
            }
        }
        Ok(true)
    }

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
