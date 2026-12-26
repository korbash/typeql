//! Exact logical populations for name identity and selection. Bounds and proofs
//! are temporary reads of immutable inputs, never another saved dependency graph.
use super::{
    source::{self, Kind, ResolvedSource},
    values::{Completed, MetricType, Source, StaticType, Value},
    Expr, Type, TypeId,
};
use crate::formula::ExpressionKind;
use crate::{
    formula::Expression,
    storage::{
        cell_operation::{Member, Method, Operation},
        CellFormula, CellId, CellInput, GraphCell,
    },
};
use std::{cell::RefCell, collections::HashMap, sync::{Arc, OnceLock}};

type Result<T> = std::result::Result<T, crate::CoreError>;

/// The exact sets of one signature, each derived once from immutable inputs.
#[derive(Default)]
pub(crate) struct Domains {
    elements: OnceLock<Option<Arc<Domain>>>,
    declaration: OnceLock<Option<Arc<Domain>>>,
    values: OnceLock<Option<Arc<Domain>>>,
}

impl Domains {
    pub(crate) fn derived(&self) -> [(&'static str, usize, bool); 3] {
        let of = |name, slot: &OnceLock<_>| {
            (name, std::mem::size_of_val(slot), slot.get().is_some())
        };
        [
            of("elements", &self.elements),
            of("declaration", &self.declaration),
            of("values", &self.values),
        ]
    }
}

#[derive(Clone)]
pub(crate) struct Domain {
    upper: Type,
    source: ResolvedSource,
}

/// Where an operation takes its present values from. Name selection, typing
/// and the saved hash all follow this one rule: each of these returns a value
/// of the named source unchanged. Any other operation has only its static type.
enum Transfer {
    /// Facts of a dimension or present values of a metric.
    Input(CellId),
    /// Facts on which a metric is declared.
    Domain(CellId),
    /// A role of a tuple fact or value.
    Role(CellId, Vec<String>),
    /// The components by role. A literal one has only its type.
    Tuple(Vec<(String, Option<CellId>)>),
    /// One of the values that can be reached and present. They have an exact
    /// set only when all of theirs are proved to be the same one.
    Choice(Vec<CellId>),
    Widen,
}

impl Transfer {
    fn sources(&self) -> Vec<CellId> {
        match self {
            Self::Input(source) | Self::Role(source, _) => vec![*source],
            Self::Tuple(roles) => roles.iter().filter_map(|(_, source)| *source).collect(),
            Self::Choice(sources) => sources.clone(),
            Self::Domain(_) | Self::Widen => Vec::new(),
        }
    }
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
        if let Some(domain) = cell.domains.elements.get() {
            return Ok(domain.as_deref().cloned());
        }
        let domain = match &cell.result.r#type {
            StaticType::Set(upper) => Self::of_cell(upper, &cell, fetch).map(Some)?,
            _ => None,
        };
        let _ = cell.domains.elements.set(domain.clone().map(Arc::new));
        Ok(domain)
    }

    fn transfer(cell: &GraphCell, fetch: &mut dyn crate::storage::ReadCells) -> Result<Transfer> {
        let formula = &cell.formula;
        let inputs = super::subject::cells(formula);
        let input = |index: usize| inputs.get(index).map_or(Transfer::Widen, |id| Transfer::Input(*id));
        Ok(match &formula.operation {
            // The declared target set, or the body of a publication.
            Operation::SourceField { .. } | Operation::Formula { .. } => match formula.inputs.get(1) {
                Some(CellInput::Cell(id)) => Transfer::Input(*id),
                _ => Transfer::Widen,
            },
            Operation::NamedValue { .. } | Operation::Refine(_) => input(0),
            Operation::Member(member) if member.projection => match (inputs.first(), &member.name) {
                (Some(tuple), Some(role)) => Transfer::Role(*tuple, vec![role.clone()]),
                _ => Transfer::Widen,
            },
            Operation::Member(_) => super::subject::member_inputs(formula, fetch)?
                .map_or(Transfer::Widen, |(_, selected)| Transfer::Input(selected)),
            Operation::PreparedProjection(path) => inputs
                .first()
                .map_or(Transfer::Widen, |image| Transfer::Role(*image, path.clone())),
            Operation::Product { fields, .. } => Transfer::Tuple(
                fields
                    .iter()
                    .enumerate()
                    .map(|(index, field)| {
                        let role = field.name.clone().unwrap_or_else(|| (index + 1).to_string());
                        (role, field.value.input().and_then(|index| inputs.get(index).copied()))
                    })
                    .collect(),
            ),
            Operation::Case => Self::choice(cell, fetch)?,
            Operation::DiscriminatedInverse => {
                inputs.first().map_or(Transfer::Widen, |id| Transfer::Domain(*id))
            }
            Operation::Call { method, arguments } => match method {
                // The label of the other categories is a second source.
                Method::Top if arguments.iter().all(|options| {
                    options.option("other").is_none_or(|other| other.is_null())
                }) => input(0),
                Method::At
                | Method::Asof
                | Method::First
                | Method::Lag
                | Method::Min
                | Method::Max
                | Method::WithInverse
                | Method::InverseValue => input(0),
                // The target set, proved to contain every value.
                Method::AsType => input(1),
                Method::Coalesce | Method::Choose => Self::choice(cell, fetch)?,
                Method::Inverse => inputs.first().map_or(Transfer::Widen, |id| Transfer::Domain(*id)),
                _ => Transfer::Widen,
            },
            _ => Transfer::Widen,
        })
    }

    /// Only branches that can be taken enter the saved expression of a choice.
    fn choice(cell: &GraphCell, fetch: &mut dyn crate::storage::ReadCells) -> Result<Transfer> {
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        let Value::Metric(plan) = &cell.result.value else {
            return Ok(Transfer::Widen);
        };
        let mut chosen = Vec::new();
        // The branches still to visit, in the order of the choice.
        let mut pending = vec![&plan.expression];
        while let Some(value) = pending.pop() {
            match value {
                Expr::Input(id) | Expr::Apply { function: id, .. } => {
                    let dtype = match &fetch.cell(id)?.result.r#type {
                        StaticType::Metric(dtype) => dtype.result.clone(),
                        StaticType::Literal(dtype) => dtype.clone(),
                        _ => return Ok(Transfer::Widen),
                    };
                    if !dtype.without_null(&null)?.is_empty()? && !chosen.contains(id) {
                        chosen.push(*id);
                    }
                }
                Expr::Node(node) => match &node.kind {
                    ExpressionKind::Null {} => {}
                    ExpressionKind::Case { branches, default } => {
                        pending.push(default);
                        pending.extend(branches.iter().rev().map(|branch| &branch.then_value));
                    }
                    ExpressionKind::Coalesce { arguments } => {
                        // Nothing after an operand that is never null.
                        let mut reached = arguments.len();
                        for (index, argument) in arguments.iter().enumerate() {
                            if let Expr::Input(id) = argument {
                                let cell = fetch.cell(id)?;
                                if let StaticType::Metric(MetricType { result: dtype, .. }) | StaticType::Literal(dtype) = &cell.result.r#type {
                                    if dtype.disjoint(&null)? {
                                        reached = index + 1;
                                        break;
                                    }
                                }
                            }
                        }
                        pending.extend(arguments[..reached].iter().rev());
                    }
                    _ => return Ok(Transfer::Widen),
                },
                _ => return Ok(Transfer::Widen),
            }
        }
        Ok(Transfer::Choice(chosen))
    }

    /// The exact set of the present values of a metric, where its operation
    /// establishes one. A reference declared on a filtered set keeps that
    /// filter through publications, although its static type is the wider base.
    pub(crate) fn values_cell(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Self>> {
        let cell = fetch.cell(id)?;
        if !matches!(cell.result.r#type, StaticType::Metric(_)) {
            return Self::dimension_cell(id, fetch);
        }
        Ok(Self::values(&cell, fetch)?.as_deref().cloned())
    }

    fn values(
        cell: &Arc<GraphCell>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Arc<Self>>> {
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        // What a chain of formulas takes its values from can be as long as
        // the formula depth, so the sources are solved before their readers.
        let mut solved = HashMap::<CellId, Option<Arc<Self>>>::new();
        let mut pending = vec![(None, Arc::clone(cell), None)];
        loop {
            crate::interrupt::check()?;
            let (id, cell, transfer) = pending.pop().expect("the metric itself is solved last");
            if id.is_some_and(|id| solved.contains_key(&id)) {
                continue;
            }
            let values = if let Some(values) = cell.domains.values.get() {
                values.clone()
            } else if let Some(transfer) = transfer {
                let values = Self::transferred(&cell, transfer, &solved, &null, fetch)?;
                let _ = cell.domains.values.set(values.clone());
                values
            } else {
                let transfer = Self::transfer(&cell, fetch)?;
                let sources = transfer.sources();
                pending.push((id, cell, Some(transfer)));
                for source in sources {
                    if solved.contains_key(&source) {
                        continue;
                    }
                    let input = fetch.cell(&source)?;
                    if matches!(input.result.r#type, StaticType::Metric(_)) {
                        pending.push((Some(source), input, None));
                    }
                }
                continue;
            };
            match id {
                Some(id) => solved.insert(id, values),
                None => return Ok(values),
            };
        }
    }

    /// The set of one metric from the solved sets of its sources.
    fn transferred(
        cell: &GraphCell,
        transfer: Transfer,
        solved: &HashMap<CellId, Option<Arc<Self>>>,
        null: &Type,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Arc<Self>>> {
        let mut path = Vec::new();
        let mut source = |input: CellId| match solved.get(&input) {
            Some(values) => Ok(values.clone()),
            None => Ok::<_, crate::CoreError>(Self::dimension_cell(&input, fetch)?.map(Arc::new)),
        };
        let found = match transfer {
            Transfer::Input(input) => source(input)?,
            Transfer::Role(input, roles) => {
                path = roles;
                source(input)?
            }
            Transfer::Domain(metric) => Self::metric_cell(&metric, fetch)?.map(Arc::new),
            Transfer::Tuple(roles) => Self::tuple(cell, roles, solved, null)?.map(Arc::new),
            Transfer::Choice(sources) => Self::common(&sources, solved)?,
            Transfer::Widen => None,
        };
        let (Some(values), StaticType::Metric(dtype)) = (&found, &cell.result.r#type) else {
            return Ok(found);
        };
        let upper = dtype.result.without_null(null)?;
        if path.is_empty() && values.upper == upper {
            return Ok(found);
        }
        let source = path.iter().try_fold(values.source.clone(), |tuple, role| tuple.role(role));
        source.map(|source| Self::present(source, upper, null).map(Arc::new)).transpose()
    }

    /// The one set of all these values. Neither a common carrier nor a common
    /// bound proves it, and a set without an own recipe is its static type.
    fn common(
        sources: &[CellId],
        solved: &HashMap<CellId, Option<Arc<Self>>>,
    ) -> Result<Option<Arc<Self>>> {
        let mut common: Option<&Arc<Self>> = None;
        for source in sources {
            let Some(Some(values)) = solved.get(source) else { return Ok(None) };
            if !values.source.dynamic(false) {
                return Ok(None);
            }
            common = match common {
                None => Some(values),
                Some(known) if known.equivalent(values)? => {
                    // Equal sets can have different recipes. The order of
                    // the branches does not choose between them.
                    Some(if values.source.id() < known.source.id() { values } else { known })
                }
                Some(_) => return Ok(None),
            };
        }
        Ok(common.cloned())
    }

    /// Without null, under the bound of the metric that returns these values.
    fn present(mut source: ResolvedSource, upper: Type, null: &Type) -> Result<Self> {
        if let Kind::Union(parts) = source.kind() {
            source = ResolvedSource::union_of(
                parts.iter().filter(|part| part.nominal_domain() != Some(null)),
            )?;
        }
        Ok(Self { source, upper: upper.clone() }.nonnull(upper))
    }

    /// The product of the component sets. A null component stays a value of
    /// its role. Without an exact component the static type says as much.
    fn tuple(
        cell: &GraphCell,
        components: Vec<(String, Option<CellId>)>,
        solved: &HashMap<CellId, Option<Arc<Self>>>,
        null: &Type,
    ) -> Result<Option<Self>> {
        let StaticType::Metric(dtype) = &cell.result.r#type else {
            return Ok(None);
        };
        let mut parts = Vec::new();
        let mut roles = Vec::new();
        for (role, component) in components {
            let Some(bound) = dtype.result.role_projection(&role, null)?.map(|role| role.dtype) else {
                return Ok(None);
            };
            let mut part = match component.and_then(|component| solved.get(&component)?.as_ref()) {
                Some(values) => values.source.clone(),
                None => ResolvedSource::nominal(bound.without_null(null)?),
            };
            if !bound.disjoint(null)? {
                part = ResolvedSource::union_of([part, ResolvedSource::nominal(null.clone())].iter())?;
            }
            parts.push((part, 1));
            roles.push(role);
        }
        let source = ResolvedSource::new(Kind::Product { parts, roles })?;
        Ok(source.dynamic(false).then(|| Self { source, upper: dtype.result.clone() }))
    }

    fn metric_values(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Arc<Self>>> {
        let cell = fetch.cell(id)?;
        match &cell.result.r#type {
            StaticType::Metric(_) => Self::values(&cell, fetch),
            _ => Ok(None),
        }
    }

    /// The set that contains every key of an image or of a group. The domain
    /// of an aggregate in its hash and in the analysis is this one set.
    fn key_values(
        key: &Expr,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<ResolvedSource>> {
        let Expr::Input(key) = key else {
            return Ok(None);
        };
        Ok(Self::metric_values(key, fetch)?
            .map(|values| values.source.clone())
            .filter(|source| source.dynamic(false)))
    }

    /// Selection includes a possible null argument. The promise about the
    /// present targets of a relation alone says nothing about that argument.
    pub(crate) fn receiver_cell(
        id: &CellId,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<Option<Self>> {
        let cell = fetch.cell(id)?;
        let StaticType::Metric(dtype) = &cell.result.r#type else {
            return Self::dimension_cell(id, fetch);
        };
        let Some(present) = Self::values(&cell, fetch)? else {
            return Ok(None);
        };
        let null = Type::builtin(super::identity::BuiltinKind::Null);
        if dtype.result.disjoint(&null)? {
            return Ok(Some((*present).clone()));
        }
        Ok(Some(Self::union(&[&present, &Self::typed(null)])?))
    }

    pub(crate) fn declaration_cell(formula: &CellFormula) -> Option<CellId> {
        match (&formula.operation, formula.inputs.first()) {
            (
                Operation::Formula { .. }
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
        if let Some(domain) = cell.domains.declaration.get() {
            return Ok(domain.as_deref().cloned());
        }
        let domain = if let Some(input) = Self::declaration_cell(&cell.formula) {
            Self::dimension_cell(&input, fetch)?
        } else if let StaticType::Metric(dtype) = &cell.result.r#type {
            Some(Self::of_cell(&dtype.domain, &cell, fetch)?)
        } else {
            None
        };
        let _ = cell.domains.declaration.set(domain.clone().map(Arc::new));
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

    /// The own recipe of a set that its static type does not describe.
    fn population_id(&self) -> Option<TypeId> {
        Self::recipe_id(&self.source)
    }

    fn recipe_id(source: &ResolvedSource) -> Option<TypeId> {
        source.dynamic(false).then(|| TypeId::from_bytes(*source.id().as_bytes()))
    }

    /// Identity of the exact set. A whole static type is only its bound. An
    /// imported part and the same set written locally have equal recipes.
    fn exact_id(bound: &Type, exact: Option<TypeId>) -> TypeId {
        match exact {
            Some(exact) => TypeId::tagged(b"exact", &[bound.identity(), exact]),
            None => bound.identity(),
        }
    }

    /// Hash of a saved signature. The own condition of a set, the domain of
    /// a declaration and the target of a reference belong to the type. The
    /// observations of an aggregate belong only to its formula.
    pub(crate) fn signature_id(
        cell: &Arc<GraphCell>,
        fetch: &mut dyn crate::storage::ReadCells,
    ) -> Result<TypeId> {
        Ok(match &cell.result.r#type {
            StaticType::Set(upper) => {
                let set = Self::of_cell(upper, cell, fetch)?;
                TypeId::tagged(b"dimension", &[Self::exact_id(&set.upper, set.population_id())])
            }
            StaticType::Metric(dtype) => {
                let domain = if let Some(input) = Self::declaration_cell(&cell.formula) {
                    Self::dimension_cell(&input, fetch)?.and_then(|set| set.population_id())
                } else {
                    match source::cell_source(cell, fetch)?.as_ref().map(ResolvedSource::kind) {
                        // One without observations has the value null.
                        Some(Kind::Group { key: Some(key), .. }) => {
                            Self::key_values(key, fetch)?.as_ref().and_then(Self::recipe_id)
                        }
                        Some(Kind::Group { key: None, .. }) => None,
                        _ => Self::of_cell(&dtype.domain, cell, fetch)?.population_id(),
                    }
                };
                let result = Self::values(cell, fetch)?.and_then(|values| values.population_id());
                TypeId::metric(
                    Self::exact_id(&dtype.domain, domain),
                    // The bound of a reference keeps its Null.
                    Self::exact_id(&dtype.result, result),
                )
            }
            dtype => dtype.identity(),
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
    // Observed keys belong to the set of their key.
    if let Some(values) = a.key_values() {
        return disjoint(values, b);
    }
    if let Some(values) = b.key_values() {
        return disjoint(a, values);
    }
    match (a.kind(), b.kind()) {
        (Kind::Product { parts: a, roles: left }, Kind::Product { parts: b, roles: right }) => {
            // Tuples of one layout differ when any of their factors does.
            if left != right || !a.iter().map(|(_, width)| width).eq(b.iter().map(|(_, width)| width)) {
                return Ok(false);
            }
            for ((a, _), (b, _)) in a.iter().zip(b) {
                if disjoint(a, b)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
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
        (Kind::Filter { .. }, _) | (_, Kind::Filter { .. }) => {
            // A filter keeps the facts of its input with their identity, so
            // every test of a chain holds on each of its facts. Two chains
            // over one set differ wherever a test of one excludes a test of
            // the other, whichever of them was applied first.
            let (left, right) = (filter_tests(a), filter_tests(b));
            for (predicate, proof) in left.iter().chain(&right) {
                if empty_filter(predicate, *proof)? {
                    return Ok(true);
                }
            }
            let (below, other) = (a.unfiltered(), b.unfiltered());
            let same = below.id() == other.id();
            for left in left.iter().filter_map(|(_, proof)| *proof) {
                for right in right.iter().filter_map(|(_, proof)| *proof) {
                    if left.disjoint(right, || Ok(same))? {
                        return Ok(true);
                    }
                }
            }
            if same {
                return source_empty(below);
            }
            // The parts of a filtered union meet the other chain one by one.
            match (below.kind(), other.kind()) {
                (Kind::Union(_), _) => disjoint(below, b),
                (_, Kind::Union(_)) => disjoint(a, other),
                _ => disjoint(below, other),
            }
        }
        _ => Ok(false),
    }
}

/// The tests of the filters over a set, the outermost first.
fn filter_tests(mut source: &ResolvedSource) -> Vec<(&Expr, Option<&super::evaluation::FilterBound>)> {
    let mut tests = Vec::new();
    while let Kind::Filter { input, predicate, proof } = source.kind() {
        tests.push((predicate, proof.as_deref()));
        source = input;
    }
    tests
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
            .ok_or_else(|| crate::CoreError::Internal("missing population input".into()))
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
            Kind::Image { input, key, .. } => Kind::Image {
                input: self.resolved(input)?,
                key: self.expression(key.clone())?,
                values: Domain::key_values(key, self.fetch)?,
            },
            Kind::Group { input, key, .. } => Kind::Group {
                input: self.resolved(input)?,
                key: key.as_ref().map(|key| self.expression(key.clone())).transpose()?,
                values: match key {
                    Some(key) => Domain::key_values(key, self.fetch)?,
                    None => None,
                },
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

    /// Selections of one set by excluding tests of one value are disjoint,
    /// whichever comes first and whatever else either of them tests.
    #[test]
    fn excluding_tests_separate_filter_chains_in_either_order() -> Result<()> {
        use crate::semantic_plan::{evaluation::FilterBound, subject::Term};
        let state = Type::builtin(BuiltinKind::Number);
        let keys = Source::Nominal { domain: Type::builtin(BuiltinKind::String) };
        let latest = Term::Leaf(CellId::fixture("latest"));
        let (one, two) = (state.literal(&1.into())?, state.literal(&2.into())?);
        let branch = |version: i64| -> Result<Option<Arc<FilterBound>>> {
            let bound = if version == 1 { &one } else { &two };
            Ok(Some(Arc::new(FilterBound::value_test(latest.clone(), bound.clone()))))
        };
        let filtered = |input: &Source, name: &str, proof| -> Source {
            Source::Filter {
                proof,
                input: Box::new(input.clone()),
                predicate: Expr::Input(CellId::fixture(name)),
            }
        };
        let first = filtered(&keys, "first", branch(1)?);
        let second = filtered(&keys, "second", branch(2)?);
        let resolved = |source: &Source| ResolvedSource::owned(source);
        for (a, b) in [
            // A subset of one selection against the other selection.
            (filtered(&first, "window", None), second.clone()),
            // The excluding tests are not the outermost ones.
            (filtered(&first, "window", None), filtered(&second, "recent", None)),
            // They follow different earlier tests.
            (
                filtered(&filtered(&keys, "window", None), "first", branch(1)?),
                filtered(&filtered(&keys, "recent", None), "second", branch(2)?),
            ),
        ] {
            assert!(disjoint(&resolved(&a)?, &resolved(&b)?)?);
            assert!(disjoint(&resolved(&b)?, &resolved(&a)?)?);
        }
        let window = filtered(&first, "window", None);
        assert!(!disjoint(&resolved(&window)?, &resolved(&first)?)?);
        assert!(!disjoint(&resolved(&first)?, &resolved(&window)?)?);
        // The same tests of another set say nothing about its facts.
        let other = Source::Nominal { domain: Type::builtin(BuiltinKind::Bool) };
        let elsewhere = filtered(&other, "second", branch(2)?);
        assert!(disjoint(&resolved(&first)?, &resolved(&elsewhere)?)?, "the roots are disjoint types");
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
