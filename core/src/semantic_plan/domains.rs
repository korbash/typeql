//! Exact logical populations for name identity and selection. Bounds and proofs
//! are temporary reads of immutable inputs, never another saved dependency graph.
use super::{
    values::{resolve_source, Completed, ExpressionPlan, Source, StaticType, Value},
    Expr, Type,
};
use crate::{
    formula::Expression,
    sets::Engine,
    storage::{CellFormula, CellId, CellInput},
};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, collections::BTreeMap};

type Result<T> = std::result::Result<T, crate::CoreError>;

pub(crate) struct Domain {
    upper: Type,
    source: Source,
}

/// Comparison in one set engine. Engine-native set requests already carry
/// nominal identity in their loaded nodes and need no persistent Type.
pub(crate) struct DomainView<'a> {
    upper: String,
    source: Option<&'a Source>,
}

impl DomainView<'_> {
    pub(crate) fn from_set(upper: String) -> Self {
        Self {
            upper,
            source: None,
        }
    }

    pub(crate) fn covers(&self, sets: &mut Engine, receiver: &Self) -> Result<bool> {
        if sets.is_empty(&receiver.upper)? {
            return Ok(true);
        }
        // A product and a group can carry structural fact identity in their
        // type schema in addition to the population recipe.
        if sets.disjoint(&self.upper, &receiver.upper)? {
            return Ok(false);
        }
        match (self.source, receiver.source) {
            (Some(domain), Some(receiver_source)) => {
                covers(sets, domain, receiver_source, &receiver.upper)
            }
            (None | Some(Source::Nominal { .. }), _) => sets.subtype(&receiver.upper, &self.upper),
            _ => Ok(false),
        }
    }

    pub(crate) fn disjoint(&self, sets: &mut Engine, other: &Self) -> Result<bool> {
        if sets.disjoint(&self.upper, &other.upper)? {
            return Ok(true);
        }
        match (self.source, other.source) {
            (Some(a), Some(b)) => disjoint(sets, a, b),
            _ => Ok(false),
        }
    }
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

    pub(crate) fn covers(&self, sets: &mut Engine, receiver: &Self) -> Result<bool> {
        let receiver = receiver.in_engine(sets)?;
        self.in_engine(sets)?.covers(sets, &receiver)
    }

    pub(crate) fn equivalent(&self, sets: &mut Engine, other: &Self) -> Result<bool> {
        Ok(self.covers(sets, other)? && other.covers(sets, self)?)
    }

    pub(crate) fn disjoint(&self, sets: &mut Engine, other: &Self) -> Result<bool> {
        let other = other.in_engine(sets)?;
        self.in_engine(sets)?.disjoint(sets, &other)
    }

    pub(crate) fn in_engine(&self, sets: &mut Engine) -> Result<DomainView<'_>> {
        Ok(DomainView {
            upper: self.upper.restore(sets)?,
            source: Some(&self.source),
        })
    }

    pub(crate) fn compatibility(&self, sets: &mut Engine, other: &Self) -> Result<Compatibility> {
        let ab = self.covers(sets, other)?;
        let ba = other.covers(sets, self)?;
        if ab && ba {
            return Ok(Compatibility::Equal);
        }
        if self.disjoint(sets, other)? {
            return Ok(Compatibility::Compatible);
        }
        // Exact static types use the set algebra directly. For a dynamic
        // population the absence of a coverage proof cannot prove strictness.
        let static_pair = matches!(self.source, Source::Nominal { .. })
            && matches!(other.source, Source::Nominal { .. });
        let a_only = static_pair && !ba || self.has_facts_outside(sets, other)?;
        let b_only = static_pair && !ab || other.has_facts_outside(sets, self)?;
        if ab && a_only || ba && b_only {
            return Ok(Compatibility::Compatible);
        }
        if a_only && b_only {
            let a = lower(sets, &self.source)?;
            let b = lower(sets, &other.source)?;
            if !sets.disjoint(&a, &b)? {
                return Ok(Compatibility::Overlap);
            }
        }
        Ok(Compatibility::Unknown)
    }

    fn has_facts_outside(&self, sets: &mut Engine, other: &Self) -> Result<bool> {
        let lower = lower(sets, &self.source)?;
        let upper = other.upper.restore(sets)?;
        Ok(!sets.subtype(&lower, &upper)?)
    }
}

fn covers(sets: &mut Engine, domain: &Source, receiver: &Source, upper: &str) -> Result<bool> {
    match (domain, receiver) {
        (Source::Nominal { domain }, _) => {
            let a = domain.restore(sets)?;
            if sets.subtype(upper, &a)? {
                return Ok(true);
            }
        }
        _ if domain.covers(receiver)? => return Ok(true),
        _ => {}
    }
    if let Source::Nominal { domain } = receiver {
        if domain.restore(sets)? == "0" {
            return Ok(true);
        }
    }
    match (domain, receiver) {
        (Source::Nominal { domain: a }, Source::Nominal { domain: b }) => {
            let a = a.restore(sets)?;
            let b = b.restore(sets)?;
            sets.subtype(&b, &a)
        }
        (_, Source::Union(parts)) => {
            for part in parts {
                if !covers(sets, domain, part, upper)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Source::Union(parts), _) => {
            for part in parts {
                if covers(sets, part, receiver, upper)? {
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
            covers(sets, a, b, upper)
        }
        (_, Source::Filter { input, predicate }) => {
            Ok(constant(predicate) == Some(false) || covers(sets, domain, input, upper)?)
        }
        _ => Ok(false),
    }
}

fn disjoint(sets: &mut Engine, a: &Source, b: &Source) -> Result<bool> {
    match (a, b) {
        (Source::Nominal { domain: a }, Source::Nominal { domain: b }) => {
            let a = a.restore(sets)?;
            let b = b.restore(sets)?;
            sets.disjoint(&a, &b)
        }
        (Source::Union(parts), other) | (other, Source::Union(parts)) => {
            for part in parts {
                if !disjoint(sets, part, other)? {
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
            disjoint(sets, input, other)
        }
        _ => Ok(false),
    }
}

fn lower(sets: &mut Engine, source: &Source) -> Result<String> {
    match source {
        Source::Nominal { domain } => known_members(sets, domain),
        Source::Union(parts) => {
            let mut lower_bound = "0".to_owned();
            for part in parts {
                let part = lower(sets, part)?;
                lower_bound = sets.combine("union", &lower_bound, &part)?;
            }
            Ok(lower_bound)
        }
        Source::Filter { input, predicate } if constant(predicate) == Some(true) => {
            lower(sets, input)
        }
        _ => Ok("0".into()),
    }
}

fn known_members(sets: &mut Engine, domain: &Type) -> Result<String> {
    if let Type::Set(node) = domain {
        if node.tag == "union" {
            let mut members = "0".to_owned();
            for part in &node.parts {
                let part = known_members(sets, part)?;
                members = sets.combine("union", &members, &part)?;
            }
            return Ok(members);
        }
    }
    if contains_opaque_subset(domain) {
        Ok("0".into())
    } else {
        domain.restore(sets)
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
            Source::Cube { input, axes, schema } => Source::Cube {
                input: Box::new(self.source(*input)?),
                axes: axes.into_iter().map(|axis| self.expression(axis)).collect::<Result<_>>()?,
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
            Expr::Lookup { function, receiver, lookup } => Expr::Lookup {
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
