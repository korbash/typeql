//! Exact logical populations for name identity and selection. Bounds and proofs
//! are temporary reads of immutable inputs, never another saved dependency graph.
use super::{
    values::{resolve_source, Completed, ExpressionPlan, Source, StaticType, Value},
    Expr, Type,
};
use crate::{
    formula::Expression,
    storage::{CellFormula, CellId, CellInput},
};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap};

type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) struct Domain {
    upper: Type,
    source: Source,
}

pub(crate) enum Compatibility {
    Equal,
    Compatible,
    Overlap,
    Unknown,
}

impl Domain {
    pub(crate) fn typed(upper: Type) -> Self {
        Self {
            source: Source::Nominal {
                domain: upper.clone(),
            },
            upper,
        }
    }

    pub(crate) fn nonnull(self, upper: Type) -> Self {
        if matches!(self.source, Source::Nominal { .. }) {
            Self::typed(upper)
        } else {
            Self { upper, ..self }
        }
    }

    pub(crate) fn dimension(
        formula: &CellFormula,
        value: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<Self>> {
        let StaticType::Set(upper) = &value.r#type else {
            return Ok(None);
        };
        let Value::Set {
            source: Some(source),
            ..
        } = &value.value
        else {
            return Ok(Some(Self::typed(upper.clone())));
        };
        Self::resolve(upper, source, formula, fetch).map(Some)
    }

    pub(crate) fn metric(
        formula: &CellFormula,
        value: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<Self>> {
        // Declaration domains are authoritative even when the metric body
        // failed, or when a literal body uses the Unit execution source.
        if matches!(
            formula.operation.as_str(),
            "formula" | "source-field" | "identity-field" | "identity-representation"
        ) {
            if let Some(CellInput::Cell(input)) = formula.inputs.first() {
                let (formula, value) = fetch(input)?;
                return Self::dimension(&formula, &value, fetch);
            }
        }
        let (StaticType::Metric(dtype), Value::Metric(plan)) = (&value.r#type, &value.value) else {
            return Ok(None);
        };
        Self::resolve(&dtype.domain, &plan.source, formula, fetch).map(Some)
    }

    fn resolve(
        upper: &Type,
        source: &Source,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Self> {
        let source = resolve_source(source, formula, |id| {
            let (formula, value) = fetch(id)?;
            value.validate_inputs(&formula)?;
            Ok((formula, value.value))
        })?;
        if !source.dynamic_population(true) {
            return Ok(Self::typed(upper.clone()));
        }
        let mut keys = PopulationKeys {
            fetch,
            memo: BTreeMap::new(),
        };
        Ok(Self {
            source: keys.source(source)?,
            upper: upper.clone(),
        })
    }

    /// A digest addresses the represented population through its immutable
    /// candidate. Different digests only locate different recipes.
    pub(crate) fn key(&self) -> Result<String> {
        if let Source::Nominal { domain } = &self.source {
            return domain.hash();
        }
        Ok(format!(
            "{:x}",
            Sha256::digest(crate::storage::canonical_key(&(
                "domain",
                &self.source,
                &self.upper
            ))?)
        ))
    }

    pub(crate) fn covers(&self, receiver: &Self) -> Result<bool> {
        if receiver.upper.is_empty()? {
            return Ok(true);
        }
        if self.upper.disjoint(&receiver.upper)? {
            return Ok(false);
        }
        covers(&self.source, &receiver.source, &receiver.upper)
    }

    pub(crate) fn equivalent(&self, other: &Self) -> Result<bool> {
        Ok(self.covers(other)? && other.covers(self)?)
    }

    pub(crate) fn disjoint(&self, other: &Self) -> Result<bool> {
        Ok(self.upper.disjoint(&other.upper)? || disjoint(&self.source, &other.source)?)
    }

    pub(crate) fn compatibility(&self, other: &Self) -> Result<Compatibility> {
        let ab = self.covers(other)?;
        let ba = other.covers(self)?;
        if ab && ba {
            return Ok(Compatibility::Equal);
        }
        if self.disjoint(other)? {
            return Ok(Compatibility::Compatible);
        }
        // Exact static types use semantic subtyping in both directions.
        // This includes declared refinements with a known parent. Their
        // members still require a separate lower bound to prove overlap.
        // Dynamic populations need a witness to prove strictness.
        let static_pair = matches!(self.source, Source::Nominal { .. })
            && matches!(other.source, Source::Nominal { .. });
        let a_only = static_pair && !ba || self.has_facts_outside(other)?;
        let b_only = static_pair && !ab || other.has_facts_outside(self)?;
        if ab && a_only || ba && b_only {
            return Ok(Compatibility::Compatible);
        }
        if a_only && b_only {
            let a = lower(&self.source)?;
            let b = lower(&other.source)?;
            if !a.disjoint(&b)? {
                return Ok(Compatibility::Overlap);
            }
        }
        Ok(Compatibility::Unknown)
    }

    fn has_facts_outside(&self, other: &Self) -> Result<bool> {
        let lower = lower(&self.source)?;
        Ok(!lower.subtype(&other.upper)? && !contains_opaque_subset(&other.upper))
    }
}

fn covers(domain: &Source, receiver: &Source, upper: &Type) -> Result<bool> {
    match (domain, receiver) {
        (Source::Nominal { domain }, _) => {
            if upper.subtype(domain)? {
                return Ok(true);
            }
        }
        _ if domain.covers(receiver)? => return Ok(true),
        _ => {}
    }
    if let Source::Nominal { domain } = receiver {
        if domain.is_empty()? {
            return Ok(true);
        }
    }
    match (domain, receiver) {
        (Source::Nominal { domain: a }, Source::Nominal { domain: b }) => b.subtype(a),
        (_, Source::Union(parts)) => {
            for part in parts {
                if !covers(domain, part, upper)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Source::Union(parts), _) => {
            for part in parts {
                if covers(part, receiver, upper)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        (
            Source::Filter {
                input: a,
                predicate: ap,
            },
            Source::Filter {
                input: b,
                predicate: bp,
            },
        ) if crate::storage::canonical_key(ap)? == crate::storage::canonical_key(bp)? => {
            covers(a, b, upper)
        }
        (_, Source::Filter { input, predicate }) => {
            Ok(constant(predicate) == Some(false) || covers(domain, input, upper)?)
        }
        _ => Ok(false),
    }
}

fn disjoint(a: &Source, b: &Source) -> Result<bool> {
    match (a, b) {
        (Source::Nominal { domain: a }, Source::Nominal { domain: b }) => a.disjoint(b),
        (Source::Union(parts), other) | (other, Source::Union(parts)) => {
            for part in parts {
                if !disjoint(part, other)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Source::Filter { predicate: a, .. }, Source::Filter { predicate: b, .. })
            if contradictory(a, b)? =>
        {
            Ok(true)
        }
        (Source::Filter { input, predicate }, other)
        | (other, Source::Filter { input, predicate }) => {
            if constant(predicate) == Some(false) {
                return Ok(true);
            }
            disjoint(input, other)
        }
        _ => Ok(false),
    }
}

fn lower(source: &Source) -> Result<Type> {
    match source {
        Source::Nominal { domain } => known_members(domain),
        Source::Union(parts) => {
            let mut lower_bound = Type::empty();
            for part in parts {
                let part = lower(part)?;
                lower_bound = lower_bound.union(&part)?;
            }
            Ok(lower_bound)
        }
        Source::Filter { input, predicate } if constant(predicate) == Some(true) => lower(input),
        _ => Ok(Type::empty()),
    }
}

fn known_members(domain: &Type) -> Result<Type> {
    if let Type::Set(node) = domain {
        if node.tag == "union" {
            let mut members = Type::empty();
            for part in &node.parts {
                let part = known_members(part)?;
                members = members.union(&part)?;
            }
            return Ok(members);
        }
    }
    if contains_opaque_subset(domain) {
        Ok(Type::empty())
    } else {
        Ok(domain.clone())
    }
}

fn contains_opaque_subset(domain: &Type) -> bool {
    match domain {
        Type::OpaqueSubset { .. } => true,
        Type::Set(node) => [&node.parent, &node.left, &node.right, &node.primitive]
            .into_iter()
            .chain(&node.parts)
            .chain(node.fields.iter().map(|field| &field.dtype))
            .any(contains_opaque_subset),
        _ => false,
    }
}

fn constant(predicate: &ExpressionPlan) -> Option<bool> {
    match predicate {
        Expr::Node(node) => match node.as_ref() {
            Expression::Literal { value, .. } => value.as_bool(),
            _ => None,
        },
        _ => None,
    }
}

fn contradictory(a: &ExpressionPlan, b: &ExpressionPlan) -> Result<bool> {
    use crate::formula::Operator::*;
    use crate::storage::canonical_key;
    let (Expr::Node(a), Expr::Node(b)) = (a, b) else {
        return Ok(false);
    };
    if let (
        Expression::NullCheck { value: a, meta: am },
        Expression::NullCheck { value: b, meta: bm },
    ) = (a.as_ref(), b.as_ref())
    {
        return Ok(
            am.negated.unwrap_or_default() != bm.negated.unwrap_or_default()
                && canonical_key(a)? == canonical_key(b)?,
        );
    }
    if let (
        Expression::Compare {
            operator: a,
            left: al,
            right: ar,
            ..
        },
        Expression::Compare {
            operator: b,
            left: bl,
            right: br,
            ..
        },
    ) = (a.as_ref(), b.as_ref())
    {
        let opposite = matches!(
            (a, b),
            (Equal, NotEqual)
                | (NotEqual, Equal)
                | (Less, GreaterEqual)
                | (GreaterEqual, Less)
                | (LessEqual, Greater)
                | (Greater, LessEqual)
        );
        return Ok(opposite
            && canonical_key(al)? == canonical_key(bl)?
            && canonical_key(ar)? == canonical_key(br)?);
    }
    Ok(false)
}

/// Group keys remain available at the group grain even when their original
/// declaration was on the input facts. Use the same alias-insensitive formula
/// identity as logical populations.
pub(super) fn is_group_key(
    mut source: &Source,
    key: &ExpressionPlan,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    while let Source::Filter { input, .. } = source {
        source = input;
    }
    let Source::Group { dimensions, .. } = source else {
        return Ok(false);
    };
    let mut keys = PopulationKeys { fetch, memo: BTreeMap::new() };
    let key = crate::storage::canonical_key(&keys.expression(key.clone())?)?;
    for dimension in dimensions {
        let dimension = keys.expression(dimension.clone())?;
        if crate::storage::canonical_key(&dimension)? == key {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Predicate fingerprints refer to the chosen argument and function, without
/// the Name/Scope subscriptions that made the choice incremental. The keys
/// used in this temporary Source are comparison tokens, never graph inputs.
struct PopulationKeys<'a, F> {
    fetch: &'a mut F,
    memo: BTreeMap<CellId, CellId>,
}

impl<F: FnMut(&CellId) -> Result<(CellFormula, Completed)>> PopulationKeys<'_, F> {
    fn cell(&mut self, id: CellId) -> Result<CellId> {
        if let Some(key) = self.memo.get(&id) {
            return Ok(key.clone());
        }
        let (mut formula, value) = (self.fetch)(&id)?;
        let mut inputs = Vec::new();
        for input in formula.inputs {
            let CellInput::Cell(input) = input else {
                continue;
            };
            if matches!(formula.operation.as_str(), "member" | "lookup-read")
                && (self.fetch)(&input)?.0.operation == "scope"
            {
                continue;
            }
            inputs.push(self.cell(input)?);
        }
        let key = if formula.operation == "lookup-read"
            && formula.literals["lookup"]["method"] == "value"
            && inputs.len() == 1
        {
            inputs.pop().unwrap()
        } else if let (
            StaticType::Set(dtype),
            Value::Set {
                source: None | Some(Source::Nominal { .. }),
                ..
            },
        ) = (&value.r#type, &value.value)
        {
            CellId(dtype.hash()?)
        } else {
            if matches!(formula.operation.as_str(), "member" | "lookup-read")
                && formula.literals["lookup"].is_object()
            {
                let projection_name = formula.literals["projection"]
                    .as_bool()
                    .unwrap_or_default()
                    .then(|| formula.literals["lookup"]["name"].clone());
                formula.literals.as_object_mut().unwrap().remove("lookup");
                if let Some(name) = projection_name {
                    formula.literals["component"] = name;
                }
            }
            CellId(format!(
                "{:x}",
                Sha256::digest(crate::storage::canonical_key(&(
                    &formula.operation,
                    inputs,
                    &formula.literals
                ))?)
            ))
        };
        self.memo.insert(id, key.clone());
        Ok(key)
    }

    fn source(&mut self, source: Source) -> Result<Source> {
        Ok(match source {
            Source::Input(id) => Source::Input(self.cell(id)?),
            Source::Union(parts) => {
                let mut parts = parts
                    .into_iter()
                    .map(|part| {
                        let part = self.source(part)?;
                        Ok((crate::storage::canonical_key(&part)?, part))
                    })
                    .collect::<Result<Vec<_>>>()?;
                parts.sort_by(|a, b| a.0.cmp(&b.0));
                parts.dedup_by(|a, b| a.0 == b.0);
                if parts.len() == 1 {
                    parts.pop().unwrap().1
                } else {
                    Source::Union(parts.into_iter().map(|(_, part)| part).collect())
                }
            }
            Source::Product { left, right } => Source::Product {
                left: Box::new(self.source(*left)?),
                right: Box::new(self.source(*right)?),
            },
            Source::Filter { input, predicate } => {
                let predicate = self.filter_predicate(&input, predicate)?;
                let input = self.source(*input)?;
                let repeated = if let Source::Filter {
                    predicate: previous,
                    ..
                } = &input
                {
                    crate::storage::canonical_key(previous)?
                        == crate::storage::canonical_key(&predicate)?
                } else {
                    false
                };
                if constant(&predicate) == Some(true) || repeated {
                    input
                } else {
                    Source::Filter {
                        input: Box::new(input),
                        predicate,
                    }
                }
            }
            Source::Group { input, dimensions } => Source::Group {
                input: Box::new(self.source(*input)?),
                dimensions: dimensions
                    .into_iter()
                    .map(|dim| self.expression(dim))
                    .collect::<Result<_>>()?,
            },
            Source::Cube {
                input,
                axes,
                schema,
            } => Source::Cube {
                input: Box::new(self.source(*input)?),
                axes: axes
                    .into_iter()
                    .map(|axis| self.expression(axis))
                    .collect::<Result<_>>()?,
                schema,
            },
            source => source,
        })
    }

    fn filter_predicate(
        &mut self,
        input: &Source,
        mut predicate: ExpressionPlan,
    ) -> Result<ExpressionPlan> {
        if let Expr::Input(id) = &predicate {
            let (formula, value) = (self.fetch)(id)?;
            if let Value::Metric(plan) = value.value {
                if matches!(&plan.expression, Expr::Node(node) if matches!(node.as_ref(),
                    Expression::NullCheck { .. } | Expression::Compare { .. } | Expression::Literal { .. }))
                {
                    let population = resolve_source(&plan.source, &formula, |id| {
                        let (formula, value) = (self.fetch)(id)?;
                        value.validate_inputs(&formula)?;
                        Ok((formula, value.value))
                    })?;
                    if population.covers(input)? || matches!(population, Source::Unit) {
                        predicate = plan.expression;
                    }
                }
            }
        }
        self.expression(predicate)
    }

    fn expression(&mut self, expression: ExpressionPlan) -> Result<ExpressionPlan> {
        Ok(match expression {
            Expr::Input(id) => Expr::Input(self.cell(id)?),
            Expr::PairElement { input, index } => Expr::PairElement {
                input: self.cell(input)?,
                index,
            },
            Expr::Apply { function, receiver } => Expr::Apply {
                function: self.cell(function)?,
                receiver: self.cell(receiver)?,
            },
            Expr::Lookup {
                function,
                receiver,
                lookup,
            } => Expr::Lookup {
                function: self.cell(function)?,
                receiver: self.cell(receiver)?,
                lookup,
            },
            Expr::Node(node) => {
                let keys = RefCell::new(self);
                Expr::Node(Box::new(node.try_map_refs(
                    &mut |expr| keys.borrow_mut().expression(expr),
                    &mut |source| keys.borrow_mut().source(source),
                    &mut |source| keys.borrow_mut().source(source),
                )?))
            }
        })
    }
}
