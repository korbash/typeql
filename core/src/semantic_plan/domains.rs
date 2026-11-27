//! Exact logical populations for name identity and selection. Bounds and proofs
//! are temporary reads of immutable inputs, never another saved dependency graph.
use super::{
    values::{resolve_source, Completed, Source, StaticType, Value},
    Expr, Type,
};
use crate::formula::ExpressionKind;
use crate::{
    formula::Expression,
    storage::{
        cell_operation::{Member, Operation},
        CellFormula, CellId, CellInput,
    },
};
use std::{cell::RefCell, collections::BTreeMap};

type Result<T> = std::result::Result<T, crate::CoreError>;
type FormulaReader<'a> = &'a dyn Fn(&CellId) -> Result<Option<CellFormula>>;

pub(crate) struct Domain {
    upper: Type,
    source: Source,
    filter_test: Option<(crate::recoverability::Term, Type)>,
}

pub(crate) enum Compatibility {
    Equal,
    Compatible,
    Overlap,
    Unknown,
}

impl Domain {
    /// Exact independent root populations have distinct identities.
    pub(crate) fn declared_root(&self) -> Option<&super::identity::NominalDeclKey> {
        use super::identity::BaseIdentity;
        match &self.source {
            Source::Nominal {
                domain: Type::Base(BaseIdentity::Declared(key)),
            } => Some(key),
            _ => None,
        }
    }

    pub(crate) fn is_image(&self) -> bool {
        matches!(self.source, Source::Image { .. })
    }

    pub(crate) fn typed(upper: Type) -> Self {
        Self {
            source: Source::Nominal {
                domain: upper.clone(),
            },
            upper,
            filter_test: None,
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
        Self::dimension_with_formulas(formula, value, fetch, None)
    }

    pub(crate) fn dimension_with_formulas(
        formula: &CellFormula,
        value: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        read_formula: Option<FormulaReader<'_>>,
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
        Self::resolve(upper, source, formula, fetch, read_formula).map(Some)
    }

    pub(crate) fn declaration_cell(formula: &CellFormula) -> Option<CellId> {
        match (&formula.operation, formula.inputs.first()) {
            (
                Operation::Formula { .. }
                | Operation::DisplayFormula
                | Operation::LiftLiteral
                | Operation::SourceField { .. },
                Some(CellInput::Cell(input)),
            ) => Some(*input),
            _ => None,
        }
    }

    pub(crate) fn metric(
        formula: &CellFormula,
        value: &Completed,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
    ) -> Result<Option<Self>> {
        // Declaration domains are authoritative even when the metric body
        // failed, or when a literal body uses the Unit execution source.
        if let Some(input) = Self::declaration_cell(formula) {
            let (formula, value) = fetch(&input)?;
            return Self::dimension(&formula, &value, fetch);
        }
        let (StaticType::Metric(dtype), Value::Metric(plan)) = (&value.r#type, &value.value) else {
            return Ok(None);
        };
        Self::resolve(&dtype.domain, &plan.source, formula, fetch, None).map(Some)
    }

    fn resolve(
        upper: &Type,
        source: &Source,
        formula: &CellFormula,
        fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
        read_formula: Option<FormulaReader<'_>>,
    ) -> Result<Self> {
        let source = resolve_source(source, formula, &mut *fetch)?;
        if !source.dynamic_population(true) {
            return Ok(Self::typed(upper.clone()));
        }
        let mut keys = PopulationKeys {
            fetch,
            read_formula,
            memo: BTreeMap::new(),
        };
        Ok(Self {
            source: keys.source(source)?,
            upper: upper.clone(),
            filter_test: None,
        })
    }

    /// The canonical address of this population recipe. Lexical lookup
    /// edges can change the declaration input cell without changing the
    /// selected cells or predicate that define the population.
    pub(crate) fn key(&self) -> Result<CellId> {
        Ok(CellId::digest(&crate::storage::canonical_key(
            &self.source,
        )?))
    }

    pub(crate) fn covers(&self, receiver: &Self) -> Result<bool> {
        if receiver.is_empty()? {
            return Ok(true);
        }
        if self.upper.disjoint(&receiver.upper)? {
            return Ok(false);
        }
        source_covers(&self.source, &receiver.source, Some(&receiver.upper))
    }

    pub(crate) fn equivalent(&self, other: &Self) -> Result<bool> {
        Ok(self.covers(other)? && other.covers(self)?)
    }

    pub(crate) fn disjoint(&self, other: &Self) -> Result<bool> {
        Ok(self.upper.disjoint(&other.upper)?
            || disjoint(&self.source, &other.source)?
            || self.is_empty()?
            || other.is_empty()?)
    }

    fn is_empty(&self) -> Result<bool> {
        Ok(self.upper.is_empty()? || disjoint(&self.source, &self.source)?)
    }

    pub(crate) fn with_filter_test(
        mut self,
        term: crate::recoverability::Term,
        bound: Type,
    ) -> Self {
        self.filter_test = Some((term, bound));
        self
    }

    pub(crate) fn compatibility(&self, other: &Self) -> Result<Compatibility> {
        let mut typed_disjoint = false;
        let mut ab = false;
        let mut ba = false;
        if let (
            Source::Filter { input: a, .. },
            Source::Filter { input: b, .. },
            Some((subject_a, bound_a)),
            Some((subject_b, bound_b)),
        ) = (
            &self.source,
            &other.source,
            &self.filter_test,
            &other.filter_test,
        ) {
            if subject_a == subject_b && a.comparison_key()? == b.comparison_key()? {
                ab = bound_b.subtype(bound_a)?;
                ba = bound_a.subtype(bound_b)?;
                typed_disjoint = bound_a.disjoint(bound_b)?;
            }
        }
        let ab = ab || self.covers(other)?;
        let ba = ba || other.covers(self)?;
        if ab && ba {
            return Ok(Compatibility::Equal);
        }
        if ab || ba || typed_disjoint || self.disjoint(other)? {
            return Ok(Compatibility::Compatible);
        }
        if self.has_facts_outside(other)?
            && other.has_facts_outside(self)?
            && (self.has_facts_inside(other)? || other.has_facts_inside(self)?)
        {
            return Ok(Compatibility::Overlap);
        }
        Ok(Compatibility::Unknown)
    }

    fn has_facts_inside(&self, other: &Self) -> Result<bool> {
        for witness in witnesses(&self.source) {
            if other.covers(&Self::typed(witness))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_facts_outside(&self, other: &Self) -> Result<bool> {
        for witness in witnesses(&self.source) {
            if other.disjoint(&Self::typed(witness))? {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

/// A logical domain supplies a proven bound. Execution-source callers can use
/// the same population rules without asserting a bound on a physical read.
pub(super) fn source_covers(
    domain: &Source,
    receiver: &Source,
    upper: Option<&Type>,
) -> Result<bool> {
    if let (Source::Nominal { domain }, Some(upper)) = (domain, upper) {
        if upper.subtype(domain)? {
            return Ok(true);
        }
    }
    if domain.comparison_key()? == receiver.comparison_key()? {
        return Ok(true);
    }
    if let Source::Nominal { domain } = receiver {
        if upper.is_some() && domain.is_empty()? {
            return Ok(true);
        }
    }
    if let Source::Filter { input, predicate } = receiver {
        if constant(predicate) == Some(false) || source_covers(domain, input, upper)? {
            return Ok(true);
        }
    }
    // A filter whose predicate is proven true keeps its whole input, as in
    // `Emailed & User` for `Emailed ⊆ User`.
    if let Source::Filter { input, predicate } = domain {
        if constant(predicate) == Some(true) && source_covers(input, receiver, upper)? {
            return Ok(true);
        }
    }
    if let (Some((input, key)), Some((candidate, other_key))) =
        (domain.observed_key(), receiver.observed_key())
    {
        return Ok(crate::storage::canonical_key(key)?
            == crate::storage::canonical_key(other_key)?
            && source_covers(input, candidate, None)?);
    }
    match (domain, receiver) {
        (Source::Nominal { domain: a }, Source::Nominal { domain: b }) if upper.is_some() => {
            b.subtype(a)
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
            source_covers(a, b, upper)
        }
        (_, Source::Union(parts)) => {
            for part in parts {
                if !source_covers(domain, part, upper)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Source::Union(parts), _) => {
            for part in parts {
                if source_covers(part, receiver, upper)? {
                    return Ok(true);
                }
            }
            Ok(false)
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

// A complete base population or a literal supplies a witness in the
// logical type universe. An arbitrary subset can be empty.
fn witnesses(source: &Source) -> Vec<Type> {
    match source {
        Source::Nominal { domain } => nominal_witnesses(domain),
        Source::Union(parts) => parts.iter().flat_map(witnesses).collect(),
        _ => Vec::new(),
    }
}

fn nominal_witnesses(domain: &Type) -> Vec<Type> {
    match domain {
        Type::Base(_) => vec![domain.clone()],
        Type::Set(node) => match node.as_ref() {
            crate::sets::Node::Union { parts } => {
                parts.iter().flat_map(nominal_witnesses).collect()
            }
            crate::sets::Node::Literal {
                primitive: Type::Base(_),
                ..
            } => vec![domain.clone()],
            _ => vec![],
        },
        _ => Vec::new(),
    }
}

fn constant(predicate: &Expr) -> Option<bool> {
    match predicate {
        Expr::Node(node) => match node.as_ref() {
            Expression {
                kind: ExpressionKind::Literal { value, .. },
                ..
            } => value.as_bool(),
            _ => None,
        },
        _ => None,
    }
}

fn contradictory(a: &Expr, b: &Expr) -> Result<bool> {
    use crate::formula::Operator::*;
    use crate::storage::canonical_key;
    let (Expr::Node(a), Expr::Node(b)) = (a, b) else {
        return Ok(false);
    };
    if let (
        Expression {
            meta: am,
            kind: ExpressionKind::NullCheck { value: a },
        },
        Expression {
            meta: bm,
            kind: ExpressionKind::NullCheck { value: b },
        },
    ) = (a.as_ref(), b.as_ref())
    {
        return Ok(am.negated != bm.negated && canonical_key(a)? == canonical_key(b)?);
    }
    if let (
        Expression {
            kind:
                ExpressionKind::Compare {
                    operator: a,
                    left: al,
                    right: ar,
                    ..
                },
            ..
        },
        Expression {
            kind:
                ExpressionKind::Compare {
                    operator: b,
                    left: bl,
                    right: br,
                    ..
                },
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
    key: &Expr,
    fetch: &mut impl FnMut(&CellId) -> Result<(CellFormula, Completed)>,
) -> Result<bool> {
    while let Source::Filter { input, .. } = source {
        source = input;
    }
    let Source::Group {
        group_key: Some(dimension),
        ..
    } = source
    else {
        return Ok(false);
    };
    let mut keys = PopulationKeys {
        fetch,
        read_formula: None,
        memo: BTreeMap::new(),
    };
    let key = keys.expression(key.clone())?;
    let dimension = keys.expression(dimension.clone())?;
    Ok(crate::storage::canonical_key(&dimension)? == crate::storage::canonical_key(&key)?)
}

/// Predicate fingerprints refer to the chosen argument and function, without
/// the Name/Scope subscriptions that made the choice incremental. The keys
/// used in this temporary Source are comparison tokens, never graph inputs.
struct PopulationKeys<'a, F> {
    fetch: &'a mut F,
    read_formula: Option<FormulaReader<'a>>,
    memo: BTreeMap<CellId, CellId>,
}

impl<F: FnMut(&CellId) -> Result<(CellFormula, Completed)>> PopulationKeys<'_, F> {
    fn cell(&mut self, id: CellId) -> Result<CellId> {
        self.cell_key(id, false)?
            .ok_or("missing population input".into())
    }

    fn cell_key(&mut self, id: CellId, skip_scope: bool) -> Result<Option<CellId>> {
        if let Some(key) = self.memo.get(&id) {
            return Ok(Some(*key));
        }
        let formula = self
            .read_formula
            .map(|read| read(&id))
            .transpose()?
            .flatten();
        let (formula, value) = match formula {
            Some(formula) => (formula, None),
            None => {
                let (formula, value) = (self.fetch)(&id)?;
                (formula, Some(value))
            }
        };
        let scope = matches!(formula.operation, Operation::Scope(_));
        if skip_scope && scope {
            return Ok(None);
        }
        let key = self.canonical_cell(id, formula, value)?;
        if !scope {
            self.memo.insert(id, key);
        }
        Ok(Some(key))
    }

    fn canonical_cell(
        &mut self,
        id: CellId,
        formula: CellFormula,
        value: Option<Completed>,
    ) -> Result<CellId> {
        // A declared property is identified by its precise declaration key.
        // Its result type supplies inference premises, not a second identity
        // for the predicate that reads that property.
        if let Operation::SourceField { key, .. } = &formula.operation {
            return Ok(CellId::digest(&crate::storage::canonical_key(key)?));
        }
        let mut inputs = Vec::new();
        for input in formula.inputs {
            let CellInput::Cell(input) = input else {
                continue;
            };
            if let Some(key) = self.cell_key(input, formula.operation.is_lookup())? {
                inputs.push(key);
            }
        }
        if matches!(formula.operation, Operation::NamedValue { .. }) && inputs.len() == 1 {
            return Ok(inputs[0]);
        }
        // Most predicate nodes are formulas on facts. Only operations
        // that can return a set need its completed type for the nominal key.
        let known_nonset = matches!(
            formula.operation,
            Operation::Formula { .. }
                | Operation::DisplayFormula
                | Operation::LiftLiteral
                | Operation::Scope(_)
                | Operation::Binary { .. }
                | Operation::Unary(_)
                | Operation::Case
                | Operation::Product { .. }
                | Operation::Member(_)
                | Operation::Interface(_)
                | Operation::Literal(_)
                | Operation::TypedLiteral { .. }
        );
        let value = match value {
            Some(value) => Some(value),
            None if known_nonset => None,
            None => Some((self.fetch)(&id)?.1),
        };
        let key = if let Some(Completed {
            r#type: StaticType::Set(dtype),
            value:
                Value::Set {
                    source: None | Some(Source::Nominal { .. }),
                    ..
                },
            ..
        }) = value
        {
            Domain::typed(dtype).key()?
        } else {
            // Lexical resolution inputs are preconditions, not population identity.
            let operation = match formula.operation {
                Operation::Member(member) => Operation::Member(Member {
                    name: if member.projection { member.name } else { None },
                    projection: member.projection,
                    path: member.path,
                    ..Default::default()
                }),
                Operation::Interface(mut interface) => {
                    interface.name = None;
                    interface.scope = crate::storage::cell_operation::AccessScope {
                        key: crate::storage::CellNameKey::QualifiedScope,
                        qualified: false,
                    };
                    interface.condition = None;
                    Operation::Interface(interface)
                }
                operation => operation,
            };
            CellId::digest(&crate::storage::canonical_key(&(operation, inputs))?)
        };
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
            Source::Product { left, right, roles } => Source::Product {
                left: Box::new(self.source(*left)?),
                right: Box::new(self.source(*right)?),
                roles,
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
            Source::Image { input, key } => Source::Image {
                input: Box::new(self.source(*input)?),
                key: self.expression(key)?,
            },
            Source::Group { input, group_key } => Source::Group {
                input: Box::new(self.source(*input)?),
                group_key: group_key.map(|key| self.expression(key)).transpose()?,
            },
            source => source,
        })
    }

    fn filter_predicate(&mut self, input: &Source, mut predicate: Expr) -> Result<Expr> {
        if let Expr::Input(id) = &predicate {
            let (formula, value) = (self.fetch)(id)?;
            if let Value::Metric(plan) = value.value {
                if matches!(&plan.expression, Expr::Node(node) if matches!(node.as_ref(),
                    Expression { kind: ExpressionKind::NullCheck {..}, .. } | Expression { kind: ExpressionKind::Compare {..}, .. } | Expression { kind: ExpressionKind::Literal {..}, .. }))
                {
                    let population = resolve_source(&plan.source, &formula, &mut self.fetch)?;
                    if population.covers(input)? || matches!(population, Source::Unit) {
                        predicate = plan.expression;
                    }
                }
            }
        }
        self.expression(predicate)
    }

    fn expression(&mut self, expression: Expr) -> Result<Expr> {
        Ok(match expression {
            Expr::Input(id) => Expr::Input(self.cell(id)?),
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
                lookup: match lookup {
                    super::Lookup::DiscriminatedInverse { selected } => {
                        super::Lookup::DiscriminatedInverse {
                            selected: self.cell(selected)?,
                        }
                    }
                    other => other,
                },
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::{BaseIdentity, NominalDeclKey};

    fn literal(value: bool) -> Expr {
        Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal {
                value: value.into(),
            },
        }))
    }

    /// Review 7, 5.11: `Emailed & User` filters Emailed by a predicate that
    /// is proven true, so the intersection equals Emailed in both directions.
    #[test]
    fn a_filter_proven_true_equals_its_input() {
        let user = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "shop".into(),
            name: "User".into(),
        }));
        let emailed = Source::Filter {
            input: Box::new(Source::Nominal {
                domain: user.clone(),
            }),
            predicate: Expr::Input(CellId::fixture("email-defined")),
        };
        let both = Source::Filter {
            input: Box::new(emailed.clone()),
            predicate: literal(true),
        };
        assert!(source_covers(&emailed, &both, Some(&user)).unwrap());
        assert!(source_covers(&both, &emailed, Some(&user)).unwrap());
        let none = Source::Filter {
            input: Box::new(emailed.clone()),
            predicate: literal(false),
        };
        assert!(!source_covers(&none, &emailed, Some(&user)).unwrap());
    }
}
