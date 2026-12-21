//! Exact logical populations for name identity and selection. Bounds and proofs
//! are temporary reads of immutable inputs, never another saved dependency graph.
use super::{
    source::{self, Kind, ResolvedSource},
    values::{Completed, Source, StaticType, Value},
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
use std::cell::RefCell;

type Result<T> = std::result::Result<T, crate::CoreError>;

#[derive(Clone)]
pub(crate) struct Domain {
    upper: Type,
    source: ResolvedSource,
}

pub(crate) enum Compatibility {
    Equal,
    Compatible,
    Nested,
    Overlap,
    Unknown,
}

/// Evidence for a proposition about a population. A failed search is
/// inconclusive. Errors (including cancellation) travel through Result.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Decision {
    Proved,
    Disproved,
    Unknown,
}

impl Decision {
    pub(crate) fn known(self) -> Option<bool> {
        match self {
            Self::Proved => Some(true),
            Self::Disproved => Some(false),
            Self::Unknown => None,
        }
    }

    /// Does every row select this branch or filter? NULL rejects a row
    /// just like FALSE, but does not establish a FALSE comparison.
    pub(crate) fn selected(dtype: Option<&Type>, truth: &Type) -> Result<Self> {
        Ok(match dtype {
            Some(dtype) if dtype.disjoint(truth)? => Self::Disproved,
            Some(dtype) if dtype.subtype(truth)? => Self::Proved,
            _ => Self::Unknown,
        })
    }

    pub(crate) fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::Disproved, _) | (_, Self::Disproved) => Self::Disproved,
            (Self::Proved, Self::Proved) => Self::Proved,
            _ => Self::Unknown,
        }
    }
}

impl Domain {
    pub(crate) fn population(&self) -> &ResolvedSource {
        &self.source
    }

    pub(crate) fn upper(&self) -> &Type {
        &self.upper
    }

    /// Exact independent root populations have distinct identities.
    pub(crate) fn declared_root(&self) -> Option<&super::identity::NominalDeclKey> {
        use super::identity::BaseIdentity;
        match self.source.kind() {
            Kind::Nominal(Type::Base(BaseIdentity::Declared(key))) => Some(key),
            _ => None,
        }
    }

    pub(crate) fn nominal_roots(&self) -> Option<Vec<super::identity::NominalDeclKey>> {
        self.upper.nominal_roots()
    }

    /// Partition candidate searches only. Branches of a history and their
    /// union share a root, not necessarily a declaration domain. Proven empty
    /// domains can coincide across roots, so keep them visible to every group.
    pub(crate) fn comparison_root(&self) -> Result<Option<super::identity::NominalDeclKey>> {
        let Some(mut roots) = self.nominal_roots() else {
            return Ok(None);
        };
        if roots.len() != 1 || self.is_empty()? {
            return Ok(None);
        }
        Ok(roots.pop())
    }

    pub(crate) fn is_image(&self) -> bool {
        matches!(self.source.kind(), Kind::Image { .. })
    }

    pub(crate) fn image_input_type(&self) -> Option<&Type> {
        let Kind::Image { input, .. } = self.source.kind() else {
            return None;
        };
        let mut source = input;
        loop {
            match source.kind() {
                Kind::Filter { input, .. } => source = input,
                Kind::Nominal(domain) => return Some(domain),
                _ => return None,
            }
        }
    }

    pub(crate) fn typed(upper: Type) -> Self {
        Self {
            source: ResolvedSource::nominal(upper.clone()),
            upper,
        }
    }

    /// Restrict one function to the applicable parts of its domain. Keep
    /// actual populations for filters and images, even at equal upper bounds.
    pub(crate) fn union(parts: &[&Self]) -> Result<Self> {
        let upper = Type::join_parts(parts.iter().map(|d| d.upper.clone()).collect())?;
        if parts
            .iter()
            .all(|d| matches!(d.source.kind(), Kind::Nominal(_)))
        {
            return Ok(Self::typed(upper));
        }
        let source = ResolvedSource::union_of(parts.iter().map(|d| &d.source))?;
        Ok(Self { upper, source })
    }

    pub(crate) fn nonnull(self, upper: Type) -> Self {
        if matches!(self.source.kind(), Kind::Nominal(_)) {
            Self::typed(upper)
        } else {
            Self { upper, ..self }
        }
    }

    pub(crate) fn dimension_cell(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Self>> {
        let cell = fetch.cell(id)?;
        if let Some(domain) = cell.dimension.get() {
            return Ok(domain.clone());
        }
        let domain = match &cell.result.r#type {
            StaticType::Set(upper) => Self::of_cell(upper, &cell, fetch).map(Some)?,
            _ => None,
        };
        let _ = cell.dimension.set(domain.clone());
        Ok(domain)
    }

    /// A declared field's result population, before its optional null.
    /// Preserve the source of a dynamic set even when it has a scalar carrier.
    pub(crate) fn field_target(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Self>> {
        let field = super::values::stored_key(*id, fetch)?;
        let cell = fetch.cell(&field)?;
        let (Operation::SourceField { .. }, Some(CellInput::Cell(set))) =
            (&cell.formula.operation, cell.formula.inputs.get(1))
        else {
            return Ok(None);
        };
        let Some(mut target) = Self::dimension_cell(set, fetch)? else {
            return Ok(None);
        };
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        let upper = target.upper.without_null(&null)?;
        if upper != target.upper {
            if let Kind::Union(parts) = target.source.kind() {
                target.source = ResolvedSource::union_of(parts.iter().filter(|part| {
                    part.nominal_domain() != Some(&null)
                }))?;
            }
            target = target.nonnull(upper);
        }
        Ok(Some(target))
    }

    pub(crate) fn declaration_cell(formula: &CellFormula) -> Option<CellId> {
        match (&formula.operation, formula.inputs.first()) {
            (
                Operation::Formula { .. }
                | Operation::DisplayFormula
                | Operation::LiftLiteral
                | Operation::HistoryProjection(_)
                | Operation::SourceField { .. },
                Some(CellInput::Cell(input)),
            ) => Some(*input),
            _ => None,
        }
    }

    pub(crate) fn metric_cell(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Self>> {
        let cell = fetch.cell(id)?;
        if let Some(domain) = cell.declaration_domain.get() {
            return Ok(domain.clone());
        }
        let domain = if let Some(input) = Self::declaration_cell(&cell.formula) {
            Self::dimension_cell(&input, fetch)?
        } else if let StaticType::Metric(dtype) = &cell.result.r#type {
            Some(Self::of_cell(&dtype.domain, &cell, fetch)?)
        } else {
            None
        };
        let _ = cell.declaration_domain.set(domain.clone());
        Ok(domain)
    }

    fn of_cell(
        upper: &Type,
        cell: &crate::storage::GraphCell,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Self> {
        match source::cell_source(cell, fetch)? {
            Some(source) => Self::with_source(upper, source, fetch),
            None => Ok(Self::typed(upper.clone())),
        }
    }

    fn with_source(
        upper: &Type,
        source: ResolvedSource,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Self> {
        if !source.dynamic(true) || crate::history::total_key_image(upper, &source, fetch)? {
            return Ok(Self::typed(upper.clone()));
        }
        let mut keys = PopulationKeys { fetch };
        Ok(Self {
            source: keys.resolved(&source)?,
            upper: upper.clone(),
        })
    }

    /// The canonical address of this population recipe. Lexical lookup
    /// edges can change the declaration input cell without changing the
    /// selected cells or predicate that define the population.
    pub(crate) fn key(&self) -> Result<CellId> {
        Ok(self.source.id())
    }

    pub(crate) fn covers(&self, receiver: &Self) -> Result<bool> {
        Ok(self.coverage(receiver)? == Decision::Proved)
    }

    fn coverage(&self, receiver: &Self) -> Result<Decision> {
        // The same population at the same bound covers itself, including
        // the empty case. A narrowing can retain the source address while
        // changing the upper bound (see nonnull), so check both.
        if self.source.id() == receiver.source.id() && self.upper == receiver.upper {
            return Ok(Decision::Proved);
        }
        if receiver.is_empty()? {
            return Ok(Decision::Proved);
        }
        // A disjoint upper bound supplies no witness of a receiver fact.
        if self.upper.disjoint(&receiver.upper)? {
            return Ok(Decision::Unknown);
        }
        Ok(if covers(&self.source, &receiver.source, Some(&receiver.upper))? {
            Decision::Proved
        } else {
            Decision::Unknown
        })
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

    pub(crate) fn is_empty(&self) -> Result<bool> {
        Ok(self.upper.is_empty()? || source_empty(&self.source)?)
    }

    pub(crate) fn compatibility(&self, other: &Self) -> Result<Compatibility> {
        let ab = self.coverage(other)?;
        let ba = other.coverage(self)?;
        if ab.and(ba) == Decision::Proved {
            return Ok(Compatibility::Equal);
        }
        // Equal empty populations repeat the same declaration key. A single
        // empty population may coexist with any different domain.
        if self.disjoint(other)? {
            return Ok(Compatibility::Compatible);
        }
        if ab == Decision::Proved || ba == Decision::Proved {
            return Ok(Compatibility::Nested);
        }
        // Only incomparable candidates need a search for witnesses.
        if self.refute_inclusion(other)? == Decision::Disproved
            && other.refute_inclusion(self)? == Decision::Disproved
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

    fn refute_inclusion(&self, other: &Self) -> Result<Decision> {
        for witness in witnesses(&self.source) {
            if other.disjoint(&Self::typed(witness))? {
                return Ok(Decision::Disproved);
            }
        }
        Ok(Decision::Unknown)
    }
}

pub(super) fn covers(domain: &ResolvedSource, receiver: &ResolvedSource, upper: Option<&Type>) -> Result<bool> {
    // Filtering only removes facts. A reader on the unfiltered population
    // covers the whole chain without revisiting its predicates.
    let root = receiver.unfiltered().id();
    if domain.id() == receiver.id() || domain.id() == root
        || matches!(domain.kind(), Kind::Union(parts)
            if parts.contains(receiver.id()) || parts.contains(root))
    {
        return Ok(true);
    }
    crate::interrupt::check()?;
    if let (Kind::Nominal(domain), Some(upper)) = (domain.kind(), upper) {
        if upper.subtype(domain)? {
            return Ok(true);
        }
    }
    if upper.is_some() && matches!(receiver.kind(), Kind::Nominal(_)) && source_empty(receiver)? {
        return Ok(true);
    }
    if let Kind::Filter {
        input,
        predicate,
        proof,
    } = receiver.kind()
    {
        if empty_filter(predicate, proof.as_deref())? || covers(domain, input, upper)? {
            return Ok(true);
        }
    }
    // A filter whose predicate is proven true keeps its whole input, as in
    // `Emailed & User` for `Emailed ⊆ User`.
    if let Kind::Filter {
        input, predicate, ..
    } = domain.kind()
    {
        if constant(predicate) == Some(true) && covers(input, receiver, upper)? {
            return Ok(true);
        }
    }
    if let (Some((input, key)), Some((candidate, other_key))) =
        (domain.observed_key(), receiver.observed_key())
    {
        return Ok(crate::canonical::key(key)?
            == crate::canonical::key(other_key)?
            && covers(input, candidate, None)?);
    }
    match (domain.kind(), receiver.kind()) {
        (
            Kind::Filter {
                input: a,
                proof: Some(left),
                ..
            },
            Kind::Filter {
                input: b,
                proof: Some(right),
                ..
            },
        ) if left.covers(right)? => covers(a, b, upper),
        (Kind::Nominal(a), Kind::Nominal(b)) if upper.is_some() => {
            b.subtype(a)
        }
        (_, Kind::Union(parts)) => {
            for part in parts.iter() {
                if !covers(domain, part, upper)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (Kind::Union(parts), _) => {
            for part in parts.iter() {
                if covers(part, receiver, upper)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => Ok(false),
    }
}

fn disjoint(a: &ResolvedSource, b: &ResolvedSource) -> Result<bool> {
    crate::interrupt::check()?;
    if a.id() == b.id() {
        return source_empty(a);
    }
    match (a.kind(), b.kind()) {
        (Kind::Nominal(a), Kind::Nominal(b)) => a.disjoint(b),
        (Kind::Union(parts), _) | (_, Kind::Union(parts)) => {
            let other = if matches!(a.kind(), Kind::Union(_)) { b } else { a };
            for part in parts.iter() {
                if !disjoint(part, other)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (
            Kind::Filter {
                input: a,
                proof: Some(left),
                ..
            },
            Kind::Filter {
                input: b,
                proof: Some(right),
                ..
            },
        ) if left.disjoint(right, || Ok(a.id() == b.id()))? => Ok(true),
        (
            Kind::Filter {
                input,
                predicate,
                proof,
            },
            _,
        )
        | (
            _,
            Kind::Filter {
                input,
                predicate,
                proof,
            },
        ) => {
            let other = if matches!(a.kind(), Kind::Filter { .. }) { b } else { a };
            if empty_filter(predicate, proof.as_deref())? {
                return Ok(true);
            }
            disjoint(input, other)
        }
        _ => Ok(false),
    }
}

fn source_empty(source: &ResolvedSource) -> Result<bool> {
    source.known_empty(|| match source.kind() {
        Kind::Nominal(domain) => domain.is_empty(),
        Kind::Filter { input, predicate, proof } => {
            Ok(empty_filter(predicate, proof.as_deref())? || source_empty(input)?)
        }
        Kind::Union(parts) => {
            for part in parts.iter() {
                if !source_empty(part)? {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        _ => Ok(false),
    })
}

// A complete base population or a literal supplies a witness in the
// logical type universe. An arbitrary subset can be empty.
fn witnesses(source: &ResolvedSource) -> Vec<Type> {
    match source.kind() {
        Kind::Nominal(domain) => nominal_witnesses(domain),
        Kind::Union(parts) => parts.iter().flat_map(witnesses).collect(),
        _ => Vec::new(),
    }
}

fn nominal_witnesses(domain: &Type) -> Vec<Type> {
    match domain {
        Type::Base(_) => vec![domain.clone()],
        Type::Set(_) => match domain.logical_node() {
            Some(crate::sets::Node::Union { parts }) => {
                parts.iter().flat_map(nominal_witnesses).collect()
            }
            Some(crate::sets::Node::Literal {
                primitive: Type::Base(_),
                ..
            }) => vec![domain.clone()],
            _ => vec![],
        },
        _ => Vec::new(),
    }
}

fn empty_filter(predicate: &Expr, proof: Option<&super::evaluation::FilterBound>) -> Result<bool> {
    Ok(constant(predicate) == Some(false)
        || proof
            .map(super::evaluation::FilterBound::is_empty)
            .transpose()?
            .unwrap_or(false))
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

/// Group keys remain available at the group grain even when their original
/// declaration was on the input facts. Use the same alias-insensitive formula
/// identity as logical populations.
pub(super) fn is_group_key(
    source: &ResolvedSource,
    key: &Expr,
    fetch: &mut dyn crate::storage::ReadCells,
) -> Result<bool> {
    let Kind::Group {
        key: Some(dimension),
        ..
    } = source.unfiltered().kind()
    else {
        return Ok(false);
    };
    let mut keys = PopulationKeys { fetch };
    let key = keys.expression(key.clone())?;
    let dimension = keys.expression(dimension.clone())?;
    Ok(crate::canonical::key(&dimension)? == crate::canonical::key(&key)?)
}

/// Predicate fingerprints refer to the chosen argument and function, without
/// the Name/Scope subscriptions that made the choice incremental. The keys
/// used in this temporary Source are comparison tokens, never graph inputs.
struct PopulationKeys<'a> {
    fetch: &'a mut dyn crate::storage::ReadCells,
}

impl PopulationKeys<'_> {
    fn cell(&mut self, id: CellId) -> Result<CellId> {
        self.cell_key(id, false)?
            .ok_or("missing population input".into())
    }

    fn cell_key(&mut self, id: CellId, skip_scope: bool) -> Result<Option<CellId>> {
        let cell = self.fetch.cell(&id)?;
        if skip_scope && matches!(cell.formula.operation, Operation::Scope(_)) {
            return Ok(None);
        }
        if let Some(key) = cell.population_identity.get() {
            return Ok(Some(*key));
        }
        let key = self.canonical_cell(&cell.formula, &cell.result)?;
        let _ = cell.population_identity.set(key);
        Ok(Some(key))
    }

    fn canonical_cell(&mut self, formula: &CellFormula, value: &Completed) -> Result<CellId> {
        crate::interrupt::count_work(crate::interrupt::WorkKind::PopulationKeys);
        // A declared property is identified by its precise declaration key.
        // Its result type supplies inference premises, not a second identity
        // for the predicate that reads that property.
        if let Operation::SourceField { key, .. } = &formula.operation {
            return Ok(CellId::digest(&crate::canonical::key(key)?));
        }
        let mut inputs = Vec::new();
        for input in &formula.inputs {
            let CellInput::Cell(input) = input else {
                continue;
            };
            if let Some(key) = self.cell_key(*input, formula.operation.is_lookup())? {
                inputs.push(key);
            }
        }
        if matches!(formula.operation, Operation::NamedValue { .. }) && inputs.len() == 1 {
            return Ok(inputs[0]);
        }
        let key = if let Completed {
            r#type: StaticType::Set(dtype),
            value:
                Value::Set {
                    source: None | Some(Source::Nominal { .. }),
                    ..
                },
            ..
        } = value
        {
            Domain::typed(dtype.clone()).key()?
        } else {
            // Lexical resolution inputs are preconditions, not population identity.
            let operation = match formula.operation.clone() {
                Operation::Member(member) => Operation::Member(Member {
                    name: if member.projection { member.name } else { None },
                    projection: member.projection,
                    path: member.path,
                    ..Default::default()
                }),
                Operation::PiecewiseMember(_) => Operation::PiecewiseMember(Member::default()),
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
            CellId::digest(&crate::canonical::key(&(operation, inputs))?)
        };
        Ok(key)
    }

    fn source(&mut self, source: Source) -> Result<Source> {
        let source = self.resolved(&ResolvedSource::owned(&source)?)?;
        Ok(Source::Input(source.id()))
    }

    fn resolved(&mut self, source: &ResolvedSource) -> Result<ResolvedSource> {
        source.normalize(|| self.normalize(source))
    }

    fn normalize(&mut self, source: &ResolvedSource) -> Result<ResolvedSource> {
        let kind = match source.kind() {
            Kind::Input(id) => Kind::Input(self.cell(*id)?),
            Kind::Union(parts) => return ResolvedSource::union(
                parts.normalize(&mut |part| self.resolved(part))?
            ),
            Kind::Product { parts, roles } => Kind::Product {
                parts: parts.iter().map(|(part, count)| Ok((self.resolved(part)?, *count)))
                    .collect::<Result<_>>()?,
                roles: roles.clone(),
            },
            Kind::Filter {
                input,
                predicate,
                proof,
            } => {
                let normalized = self.filter_predicate(input, predicate.clone())?;
                let input = self.resolved(input)?;
                let repeated = if let Kind::Filter {
                    predicate: previous,
                    ..
                } = input.kind()
                {
                    crate::canonical::key(previous)?
                        == crate::canonical::key(&normalized)?
                } else {
                    false
                };
                if constant(&normalized) == Some(true) || repeated {
                    return Ok(input);
                }
                let proof = match proof {
                    Some(proof) => Some(proof.clone()),
                    None => super::evaluation::Evaluator::filter_bound(predicate, self.fetch)?,
                };
                Kind::Filter { input, predicate: normalized, proof }
            }
            Kind::Image { input, key } => Kind::Image {
                input: self.resolved(input)?,
                key: self.expression(key.clone())?,
            },
            Kind::Group { input, key } => Kind::Group {
                input: self.resolved(input)?,
                key: key.as_ref().map(|key| self.expression(key.clone())).transpose()?,
            },
            Kind::Nominal(_) | Kind::Unit | Kind::Read(_) => return Ok(source.clone()),
        };
        ResolvedSource::new(kind)
    }

    fn filter_predicate(&mut self, input: &ResolvedSource, mut predicate: Expr) -> Result<Expr> {
        if let Expr::Input(id) = &predicate {
            let cell = self.fetch.cell(id)?;
            if let Value::Metric(plan) = &cell.result.value {
                if matches!(&plan.expression, Expr::Node(node) if matches!(node.as_ref(),
                    Expression { kind: ExpressionKind::NullCheck {..}, .. } | Expression { kind: ExpressionKind::Compare {..}, .. } | Expression { kind: ExpressionKind::Literal {..}, .. }))
                {
                    if let Some(population) = source::cell_source(&cell, self.fetch)? {
                        if covers(&population, input, None)? || matches!(population.kind(), Kind::Unit) {
                            predicate = plan.expression.clone();
                        }
                    }
                }
            }
        }
        self.expression(predicate)
    }

    fn expression(&mut self, expression: Expr) -> Result<Expr> {
        Ok(match expression {
            Expr::Input(id) => Expr::Input(self.cell(id)?),
            // These are physical recipe identities, not aliases of a logical value.
            choice @ Expr::ImplementationChoice(_) => choice,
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
    use crate::semantic_plan::identity::{BaseIdentity, BuiltinKind, NominalDeclKey};

    #[test]
    fn coverage_respects_narrowing_with_the_same_source() -> Result<()> {
        let number = Type::builtin(BuiltinKind::Number);
        let text = Type::builtin(BuiltinKind::String);
        let both = Domain {
            source: ResolvedSource::new(Kind::Read("values".into()))?,
            upper: number.union(&text)?,
        };
        let numbers = both.clone().nonnull(number);
        let strings = both.nonnull(text);
        assert_eq!(numbers.key()?, strings.key()?);
        assert!(numbers.covers(&numbers)?);
        assert!(!numbers.covers(&strings)?);
        assert!(!strings.covers(&numbers)?);
        Ok(())
    }

    #[test]
    fn unrelated_predicates_supply_no_witness_of_inequality() -> Result<()> {
        let upper = Type::builtin(BuiltinKind::Number);
        let filtered = |predicate| -> Result<Domain> {
            Ok(Domain {
                upper: upper.clone(),
                source: ResolvedSource::owned(&Source::Filter {
                    proof: None,
                    input: Box::new(Source::Nominal { domain: upper.clone() }),
                    predicate: Expr::Input(predicate),
                })?,
            })
        };
        let a = filtered(CellId::fixture("a"))?;
        let b = filtered(CellId::fixture("b"))?;
        assert_ne!(a.key()?, b.key()?);
        assert_eq!(a.coverage(&b)?, Decision::Unknown);
        assert_eq!(a.refute_inclusion(&b)?, Decision::Unknown);
        assert!(matches!(a.compatibility(&b)?, Compatibility::Unknown));

        let one = upper.literal(&1.into())?;
        let two = upper.literal(&2.into())?;
        let three = upper.literal(&3.into())?;
        let a = Domain::typed(one.union(&two)?);
        let b = Domain::typed(two.union(&three)?);
        assert_eq!(a.refute_inclusion(&b)?, Decision::Disproved);
        assert!(matches!(a.compatibility(&b)?, Compatibility::Overlap));
        Ok(())
    }

    #[test]
    fn tuple_roles_distinguish_same_name_metric_domains() -> Result<()> {
        let number = Type::builtin(BuiltinKind::Number);
        let triple = Domain::typed(Type::positioned(vec![number.clone(); 3]));
        let nested = Domain::typed(Type::positioned(vec![number.product(&number), number.clone()]));
        assert!(triple.disjoint(&nested)?);
        assert!(matches!(triple.compatibility(&nested)?, Compatibility::Compatible));
        Ok(())
    }

    fn literal(value: bool) -> Expr {
        Expr::Node(Box::new(Expression {
            meta: Default::default(),
            kind: ExpressionKind::Literal { value: value.into() },
        }))
    }

    /// A predicate proven true keeps exactly the input population.
    #[test]
    fn a_filter_proven_true_equals_its_input() {
        let user = Type::Base(BaseIdentity::Declared(NominalDeclKey {
            namespace: "shop".into(),
            name: "User".into(),
        }));
        let emailed = Source::Filter {
            proof: None,
            input: Box::new(Source::Nominal {
                domain: user.clone(),
            }),
            predicate: Expr::Input(CellId::fixture("email-defined")),
        };
        let both = Source::Filter {
            proof: None,
            input: Box::new(emailed.clone()),
            predicate: literal(true),
        };
        assert!(covers(&ResolvedSource::owned(&emailed).unwrap(), &ResolvedSource::owned(&both).unwrap(), Some(&user)).unwrap());
        assert!(covers(&ResolvedSource::owned(&both).unwrap(), &ResolvedSource::owned(&emailed).unwrap(), Some(&user)).unwrap());
        let none = Source::Filter {
            proof: None,
            input: Box::new(emailed.clone()),
            predicate: literal(false),
        };
        assert!(!covers(&ResolvedSource::owned(&none).unwrap(), &ResolvedSource::owned(&emailed).unwrap(), Some(&user)).unwrap());
    }
}
