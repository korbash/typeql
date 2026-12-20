//! Logical subjects of proofs on an immutable expression DAG.
//!
//! A term describes the computation at a fact. Exact cells carry typed inputs
//! for opaque operations (including stages). Applications retain both the
//! selected declaration and the path to the receiving fact. No row-local
//! evidence is saved in a cell. Looking through a property and matching an
//! exact stored computation remain separate operations in `values`.
use super::{
    domains::Domain,
    values::{StaticType, Value},
    Expr, Type,
};
use crate::storage::{
    cell_operation::{Argument, Datum, Method, Operation},
    CellFormula, CellId, CellInput,
};
use std::{collections::HashSet, sync::Arc};

type Result<T> = std::result::Result<T, crate::CoreError>;
type Fetch<'a> = dyn crate::storage::ReadCells + 'a;

/// Normalized logical expression. Child edges share the cached input nodes.
#[derive(Clone, Debug)]
pub(crate) enum Term {
    /// A declared property or an opaque metric.
    Leaf(CellId),
    /// `receiver.function`: a metric applied to a metric value.
    Apply {
        function: Arc<Term>,
        /// Exact declaration selected during name resolution.
        selected: CellId,
        /// Exact declaration population of the selected metric, for comparing projections.
        domain: Option<CellId>,
        receiver: Arc<Term>,
    },
    /// A named role of a tuple value.
    Project { parent: Arc<Term>, role: String },
    /// A named tuple built from components.
    Tuple(Vec<(String, Arc<Term>)>),
    /// `value:is(nil)` (`absent`) or `value:is_not(nil)`.
    Presence { value: Arc<Term>, absent: bool },
    /// `value:is(Set)`, a membership check of a fact value.
    Member { value: Arc<Term>, set: CellId },
    /// An annotation names an exact computation. Only the forward
    /// expression belongs to the subject of a value proof.
    Annotated { cell: CellId, value: Arc<Term> },
    /// A declaration on a narrower population than its body. The body
    /// may be observed directly only under a covering application.
    Restricted {
        cell: CellId,
        domain: CellId,
        body: Arc<Term>,
    },
    /// `case` with its (condition, value) branches and default value.
    Case {
        cell: CellId,
        branches: Vec<(Arc<Term>, Arc<Term>)>,
        default: Arc<Term>,
    },
    /// A literal value inside a `case`.
    Literal(Datum, Type),
    /// Any other operation over its parts.
    Other {
        cell: CellId,
        kind: OtherKind,
        parts: Vec<Arc<Term>>,
    },
}

pub(crate) type TermBucket = (std::mem::Discriminant<Term>, Option<CellId>);

impl Term {
    /// Identify direct observations of one fact, including reads of the
    /// same declaration on a filter. A projected value retains its role.
    pub(crate) fn direct_slot(&self) -> Option<(CellId, Option<String>)> {
        match self {
            Self::Leaf(field) => Some((*field, None)),
            Self::Project { parent, role } => match parent.as_ref() {
                Self::Leaf(field) => Some((*field, Some(role.clone()))),
                _ => None,
            },
            _ => None,
        }
    }

    /// A candidate index only. The same metric can have different receivers.
    /// Always compare the full terms within the bucket.
    pub(crate) fn bucket(&self) -> TermBucket {
        let address = match self {
            Self::Leaf(cell)
            | Self::Annotated { cell, .. }
            | Self::Restricted { cell, .. }
            | Self::Case { cell, .. }
            | Self::Other { cell, .. }
            | Self::Apply { selected: cell, .. }
            | Self::Member { set: cell, .. } => Some(*cell),
            _ => None,
        };
        (std::mem::discriminant(self), address)
    }
}

impl PartialEq for Term {
    fn eq(&self, other: &Self) -> bool {
        let mut pending = vec![(self, other)];
        let mut seen = HashSet::new();
        while let Some((left, right)) = pending.pop() {
            if std::ptr::eq(left, right)
                || !seen.insert((left as *const Term, right as *const Term))
            {
                continue;
            }
            crate::interrupt::count_work(crate::interrupt::WorkKind::RecoveryPairs);
            // Terms share immutable subexpressions. Compare an edge under
            // the same worklist even when it occurs in several case arms.
            let matches = match (left, right) {
                (Self::Leaf(left), Self::Leaf(right)) => left == right,
                (Self::Literal(left, ty), Self::Literal(right, other)) => {
                    ty == other && left == right
                }
                (
                    Self::Apply {
                        function,
                        selected,
                        receiver,
                        domain,
                    },
                    Self::Apply {
                        function: other,
                        selected: key,
                        receiver: argument,
                        domain: other_domain,
                    },
                ) => {
                    pending.extend([
                        (function.as_ref(), other.as_ref()),
                        (receiver.as_ref(), argument.as_ref()),
                    ]);
                    selected == key && domain == other_domain
                }
                (
                    Self::Project { parent, role },
                    Self::Project {
                        parent: other,
                        role: name,
                    },
                ) => {
                    pending.push((parent, other));
                    role == name
                }
                (Self::Tuple(left), Self::Tuple(right)) => {
                    left.len() == right.len()
                        && left.iter().zip(right).all(|((role, part), (name, other))| {
                            pending.push((part, other));
                            role == name
                        })
                }
                (
                    Self::Presence { value, absent },
                    Self::Presence {
                        value: other,
                        absent: flag,
                    },
                ) => {
                    pending.push((value, other));
                    absent == flag
                }
                (
                    Self::Member { value, set },
                    Self::Member {
                        value: other,
                        set: target,
                    },
                ) => {
                    pending.push((value, other));
                    set == target
                }
                (
                    Self::Annotated { cell, value },
                    Self::Annotated {
                        cell: key,
                        value: other,
                    },
                ) => {
                    pending.push((value, other));
                    cell == key
                }
                (
                    Self::Restricted { cell, domain, body },
                    Self::Restricted {
                        cell: key,
                        domain: other,
                        body: value,
                    },
                ) => {
                    pending.push((body, value));
                    cell == key && domain == other
                }
                (
                    Self::Case {
                        cell,
                        branches,
                        default,
                    },
                    Self::Case {
                        cell: key,
                        branches: other,
                        default: fallback,
                    },
                ) => {
                    pending.push((default, fallback));
                    for ((condition, value), (test, result)) in branches.iter().zip(other) {
                        pending.push((condition, test));
                        pending.push((value, result));
                    }
                    cell == key && branches.len() == other.len()
                }
                (
                    Self::Other { cell, kind, parts },
                    Self::Other {
                        cell: key,
                        kind: operation,
                        parts: other,
                    },
                ) => {
                    pending.extend(
                        parts
                            .iter()
                            .zip(other)
                            .map(|(part, other)| (part.as_ref(), other.as_ref())),
                    );
                    cell == key && kind == operation && parts.len() == other.len()
                }
                _ => false,
            };
            if !matches {
                return false;
            }
        }
        true
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum OtherKind {
    Arithmetic {
        operator: crate::formula::Operator,
        operands: [Option<Datum>; 2],
    },
    Call(String),
    Opaque,
}

/// A true AND requires each operand to be true. Queue the cells in
/// evaluation order and return whether any inline literal permits a
/// match. Other predicates, including OR, remain indivisible.
pub(crate) fn push_conjuncts(formula: &CellFormula, pending: &mut Vec<CellId>) -> Option<bool> {
    let Operation::Call {
        method: Method::And,
        arguments,
    } = &formula.operation
    else {
        return None;
    };
    match formula.inputs.as_slice() {
        [CellInput::Cell(left), CellInput::Cell(right)] => {
            pending.extend([*right, *left]);
            Some(true)
        }
        [CellInput::Cell(left)] => {
            let value = arguments.first()?.scalar()?;
            pending.push(*left);
            Some(value.as_bool() == Some(true))
        }
        _ => None,
    }
}

/// The fact dimension and role path followed by a structural projection.
/// Keep the original root while following nested projections, even when
/// a named read goes through the prepared fields of an image.
pub(crate) fn fact_projection(
    mut cell: CellId,
    fetch: &mut Fetch<'_>,
) -> Result<Option<(CellId, Vec<String>)>> {
    let mut reversed = Vec::new();
    loop {
        let (formula, value) = fetch.read(&cell)?;
        if matches!(value.value, Value::Set { .. }) {
            reversed.reverse();
            return Ok(Some((cell, reversed)));
        }
        let Value::Metric(plan) = value.value else {
            return Ok(None);
        };
        cell = match (&formula.operation, plan.expression) {
            (Operation::PreparedProjection(path), _) => {
                reversed.extend(path.iter().rev().cloned());
                let Some(CellInput::Cell(receiver)) = formula.inputs.first() else {
                    return Ok(None);
                };
                *receiver
            }
            (Operation::Member(member), _) if member.projection => {
                let (Some(role), Some(CellInput::Cell(receiver))) =
                    (&member.name, formula.inputs.first())
                else {
                    return Ok(None);
                };
                reversed.push(role.clone());
                *receiver
            }
            (Operation::Member(_), Expr::Apply { function, receiver })
                if matches!(fetch.read(&receiver)?.1.value, Value::Set { .. }) => function,
            (Operation::NamedValue { .. }, Expr::Input(input)) => input,
            _ => return Ok(None),
        };
    }
}

/// A projection of the exact image population, without a change of domain.
pub(crate) fn image_projection(
    cell: CellId,
    fetch: &mut Fetch<'_>,
) -> Result<Option<(CellId, Domain, Vec<String>)>> {
    let Some((root, path)) = fact_projection(cell, fetch)? else { return Ok(None); };
    let Some(image) = Domain::dimension_cell(&root, fetch)? else { return Ok(None); };
    let Some(domain) = Domain::metric_cell(&cell, fetch)? else { return Ok(None); };
    Ok((image.is_image() && domain.equivalent(&image)?).then_some((root, domain, path)))
}

pub(crate) fn cells(formula: &CellFormula) -> Vec<CellId> {
    formula
        .inputs
        .iter()
        .filter_map(|input| match input {
            CellInput::Cell(cell) => Some(*cell),
            CellInput::Name(_) => None,
        })
        .collect()
}

/// Outermost filter of a saved dimension, following object aliases.
pub(crate) fn filter_inputs(
    mut formula: CellFormula,
    fetch: &mut Fetch<'_>,
) -> Result<Option<(CellId, CellId)>> {
    loop {
        let mut inputs = formula.inputs.into_iter().filter_map(|input| match input {
            CellInput::Cell(cell) => Some(cell),
            CellInput::Name(_) => None,
        });
        match (
            &formula.operation,
            inputs.next(),
            inputs.next(),
            inputs.next(),
        ) {
            (
                Operation::NamedValue { .. } | Operation::PreparedFields(_),
                Some(selected),
                _,
                _,
            ) => formula = fetch.read(&selected)?.0,
            (
                Operation::Call {
                    method: Method::Filter,
                    arguments,
                },
                Some(receiver),
                Some(predicate),
                None,
            ) if arguments.as_slice() == [Argument::Input(1)] => {
                return Ok(Some((receiver, predicate)));
            }
            _ => return Ok(None),
        }
    }
}

/// A member or interface always has its receiver, even before a
/// successful selection (for example, while completing a partial name).
pub(crate) fn member_receiver(formula: &CellFormula) -> Option<&CellId> {
    formula.inputs.iter().find_map(|input| match input {
        CellInput::Cell(cell) => Some(cell),
        CellInput::Name(_) => None,
    })
}

/// Receiver, then all selected declarations, without the lookup scope.
pub(crate) fn member_cells(
    formula: &CellFormula,
    fetch: &mut Fetch,
) -> Result<Vec<CellId>> {
    let mut inputs = Vec::new();
    for cell in cells(formula) {
        if !matches!(fetch.cell(&cell)?.formula.operation, Operation::Scope(_)) {
            inputs.push(cell);
        }
    }
    Ok(inputs)
}

/// Only a single-declaration application has one selected metric.
pub(crate) fn member_inputs(
    formula: &CellFormula,
    fetch: &mut Fetch,
) -> Result<Option<(CellId, CellId)>> {
    Ok(match member_cells(formula, fetch)?.as_slice() {
        [receiver, selected] => Some((*receiver, *selected)),
        _ => None,
    })
}

/// The product below the filters over `set` (`None`: `set` is not a
/// filtered product).
fn unfiltered_product(set: &CellId, fetch: &mut Fetch) -> Result<Option<CellId>> {
    use crate::semantic_plan::values::Source;
    let mut current = *set;
    let mut seen = 0;
    loop {
        let below = match fetch.read(&current)?.1.value {
            Value::Set {
                source: Some(Source::Filter { input, .. }),
                ..
            } => match *input {
                Source::Input(below) => below,
                _ => break,
            },
            _ => break,
        };
        current = below;
        seen += 1;
        if seen > crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
            break;
        }
    }
    // The planner names the roles of a pair on the product itself (the
    // set whose source is the product, below views such as
    // `PreparedFields`).
    let mut probe = current;
    let mut product = false;
    for _ in 0..crate::semantic_plan::depth::MAX_FORMULA_DEPTH {
        match fetch.read(&probe)?.1.value {
            Value::Set {
                source: Some(Source::Input(below)),
                ..
            } => probe = below,
            Value::Set {
                source: Some(Source::Product { .. }),
                ..
            } => {
                product = true;
                break;
            }
            _ => break,
        }
    }
    Ok((current != *set && product).then_some(probe))
}

/// The normalized term of a metric cell.
pub(crate) fn term(cell: &CellId, fetch: &mut Fetch) -> Result<Term> {
    Ok(term_at(cell, fetch, 0)?.as_ref().clone())
}

/// A view supplies declarations, while a table equation usually contains
/// their applications. Match the two on the facts being recovered. Keep
/// a narrower declaration opaque unless it covers the entire target.
pub(crate) fn term_on(cell: &CellId, target: &Domain, fetch: &mut Fetch) -> Result<Term> {
    let value = term_at(cell, fetch, 0)?;
    if let Term::Restricted { cell, .. } = value.as_ref() {
        if let Some(declaration) = Domain::metric_cell(cell, fetch)? {
            if declaration.covers(target)? {
                return Ok(Term::under_declaration(value).as_ref().clone());
            }
        }
    }
    Ok(value.as_ref().clone())
}

pub(crate) fn prepare(
    cell: &CellId,
    entry: &crate::storage::GraphCell,
    fetch: &mut Fetch,
) -> Result<()> {
    crate::interrupt::charge(0)?;
    term_for(cell, entry, fetch, 0).map(drop)
}

fn term_at(cell: &CellId, fetch: &mut Fetch, depth: usize) -> Result<Arc<Term>> {
    crate::interrupt::charge(0)?;
    let limit = crate::semantic_plan::depth::MAX_FORMULA_DEPTH;
    if depth > limit {
        crate::interrupt::check()?;
        return Ok(Arc::new(Term::Leaf(*cell)));
    }
    let entry = fetch.cell(cell)?;
    term_for(cell, &entry, fetch, depth)
}

fn term_for(
    cell: &CellId,
    entry: &crate::storage::GraphCell,
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Arc<Term>> {
    let complete =
        depth + entry.result.depth as usize <= crate::semantic_plan::depth::MAX_FORMULA_DEPTH;
    if complete {
        if let Some(term) = entry.subject.get() {
            return Ok(Arc::clone(term));
        }
    }
    crate::interrupt::check()?;
    crate::interrupt::count_work(crate::interrupt::WorkKind::RecoveryTerms);
    let term = Arc::new(term_node(cell, entry, fetch, depth)?);
    if complete {
        let _ = entry.subject.set(Arc::clone(&term));
    }
    Ok(term)
}

pub(crate) fn application_domain(selected: &CellId, fetch: &mut Fetch) -> Result<Option<CellId>> {
    crate::semantic_plan::domains::Domain::metric_cell(selected, fetch)?
        .map(|domain| domain.key())
        .transpose()
}

fn term_node(
    cell: &CellId,
    entry: &crate::storage::GraphCell,
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Term> {
    let formula = &entry.formula;
    if matches!(
        formula.operation,
        Operation::SourceField { .. } | Operation::HistoryProjection(_)
    ) {
        return Ok(Term::Leaf(*cell));
    }
    let inputs = cells(formula);
    let nested = |cell: &CellId, fetch: &mut Fetch| term_at(cell, fetch, depth + 1);
    Ok(match &formula.operation {
        Operation::NamedValue { .. } | Operation::Refine(_) if !inputs.is_empty() => {
            nested(&inputs[0], fetch)?.as_ref().clone()
        }
        // A guarded body is a different computation, even when the
        // static result type happens to agree. A direct application is
        // safe on the declaration population. Only the same exact source
        // also permits removing its restriction outside that population.
        Operation::Formula { unique: false } if inputs.len() >= 2 => {
            let body = inputs[1];
            if super::application::direct_set_metric(&entry.result.value, fetch)? != Some(body) {
                return Ok(Term::Leaf(*cell));
            }
            let value = nested(&body, fetch)?;
            let Some(domain) = Domain::dimension_cell(&inputs[0], fetch)? else {
                return Ok(Term::Leaf(*cell));
            };
            let key = domain.key()?;
            if application_domain(&body, fetch)? == Some(key) {
                value.as_ref().clone()
            } else {
                Term::Restricted {
                    cell: *cell,
                    domain: key,
                    body: value,
                }
            }
        }
        // A filter keeps the facts of its input: a role of a fact of a
        // filtered product is that role of the same pair of the product.
        Operation::Member(member) if member.projection && !inputs.is_empty() => {
            if let ([input], Some(role)) = (inputs.as_slice(), &member.name) {
                if let Some(base) = unfiltered_product(input, fetch)? {
                    return Ok(Term::Leaf(
                        CellFormula {
                            operation: Operation::PreparedProjection(vec![role.clone()]),
                            inputs: vec![CellInput::Cell(base)],
                        }
                        .id()?,
                    ));
                }
            }
            Term::Project {
                parent: nested(&inputs[0], fetch)?,
                role: member.name.clone().unwrap_or_default(),
            }
        }
        Operation::Member(member) if !member.projection => {
            let Some((receiver_cell, selected)) = member_inputs(formula, fetch)? else {
                return Ok(Term::Leaf(*cell));
            };
            let (_, receiver) = fetch.read(&receiver_cell)?;
            match receiver.value {
                Value::Set { .. } => {
                    if crate::semantic_plan::application::direct_set_metric(
                        &entry.result.value,
                        fetch,
                    )? == Some(selected)
                    {
                        Term::under_declaration(nested(&selected, fetch)?)
                            .as_ref()
                            .clone()
                    } else {
                        // This read includes a membership guard. Its underlying
                        // formula need not be Null when the guard rejects a fact.
                        Term::Leaf(*cell)
                    }
                }
                Value::Metric(_) => Term::Apply {
                    function: Term::under_declaration(nested(&selected, fetch)?),
                    selected,
                    domain: application_domain(&selected, fetch)?,
                    receiver: nested(&receiver_cell, fetch)?,
                },
                _ => Term::Leaf(*cell),
            }
        }
        Operation::Product { fields, .. } => {
            let mut roles = Vec::new();
            for (index, field) in fields.iter().enumerate() {
                let Some(input) = field.value.input().and_then(|index| inputs.get(index)) else {
                    return Ok(Term::Leaf(*cell));
                };
                let role = field
                    .name
                    .clone()
                    .unwrap_or_else(|| (index + 1).to_string());
                roles.push((role, nested(input, fetch)?));
            }
            Term::Tuple(roles)
        }
        Operation::Call {
            method: Method::WithInverse,
            ..
        } if inputs.len() == 2 => Term::Annotated {
            cell: *cell,
            value: nested(&inputs[0], fetch)?,
        },
        Operation::Case if inputs.len() >= 2 && inputs.len() % 2 == 0 => {
            let mut branches = Vec::new();
            for pair in inputs[1..inputs.len() - 1].chunks_exact(2) {
                branches.push((
                    case_part(&pair[0], fetch, depth)?,
                    case_part(&pair[1], fetch, depth)?,
                ));
            }
            Term::Case {
                cell: *cell,
                branches,
                default: case_part(&inputs[inputs.len() - 1], fetch, depth)?,
            }
        }
        Operation::Call {
            method: method @ (Method::Is | Method::IsNot),
            arguments,
        } if !inputs.is_empty() => match arguments.as_slice() {
            [Argument::Scalar(Datum::Null)] => Term::Presence {
                value: nested(&inputs[0], fetch)?,
                absent: *method == Method::Is,
            },
            [Argument::Dimension(index) | Argument::Input(index)]
                if *method == Method::Is && inputs.len() > *index =>
            {
                Term::Member {
                    value: nested(&inputs[0], fetch)?,
                    set: inputs[*index],
                }
            }
            _ => other(
                *cell,
                OtherKind::Call(method.name().into()),
                &inputs,
                fetch,
                depth,
            )?,
        },
        Operation::Binary { operator, operands } => other(
            *cell,
            OtherKind::Arithmetic {
                operator: *operator,
                operands: operands.clone(),
            },
            &inputs,
            fetch,
            depth,
        )?,
        Operation::Call { method, .. } => other(
            *cell,
            OtherKind::Call(method.name().into()),
            &inputs,
            fetch,
            depth,
        )?,
        Operation::Unary(operator) => other(
            *cell,
            OtherKind::Arithmetic {
                operator: *operator,
                operands: [None, None],
            },
            &inputs,
            fetch,
            depth,
        )?,
        Operation::Case => other(*cell, OtherKind::Opaque, &inputs, fetch, depth)?,
        _ => Term::Leaf(*cell),
    })
}

/// The literal of a literal cell.
pub(crate) fn literal(cell: &CellId, fetch: &mut Fetch) -> Result<Option<Datum>> {
    let (formula, _) = fetch.read(cell)?;
    Ok(match formula.operation {
        Operation::Literal(value) | Operation::TypedLiteral { value, .. } => Some(value),
        Operation::LiftLiteral => match cells(&formula).get(1) {
            Some(inner) => literal(inner, fetch)?,
            None => None,
        },
        _ => None,
    })
}

fn case_part(cell: &CellId, fetch: &mut Fetch, depth: usize) -> Result<Arc<Term>> {
    if let Some(value) = literal(cell, fetch)? {
        let entry = fetch.cell(cell)?;
        let dtype = match &entry.result.r#type {
            StaticType::Metric(metric) => metric.result.clone(),
            StaticType::Literal(dtype) => dtype.clone(),
            _ => return term_at(cell, fetch, depth + 1),
        };
        return Ok(Arc::new(Term::Literal(value, dtype)));
    }
    term_at(cell, fetch, depth + 1)
}

fn other(
    cell: CellId,
    kind: OtherKind,
    inputs: &[CellId],
    fetch: &mut Fetch,
    depth: usize,
) -> Result<Term> {
    let mut parts = Vec::new();
    for input in inputs {
        // The exact cell retains all non-value inputs.
        if matches!(fetch.read(input)?.1.value, Value::Metric(_)) {
            parts.push(term_at(input, fetch, depth + 1)?);
        }
    }
    Ok(Term::Other { cell, kind, parts })
}

impl Term {
    /// Use only for an unguarded set application, or when the caller
    /// retains the selected declaration and its guard on the application.
    fn under_declaration(value: Arc<Self>) -> Arc<Self> {
        match value.as_ref() {
            Self::Restricted { body, .. } => Arc::clone(body),
            _ => value,
        }
    }

    /// Whether `target` is this term or occurs inside it.
    pub(crate) fn contains(&self, target: &Term) -> bool {
        self.contains_once(target, &mut HashSet::new())
    }

    fn contains_once(&self, target: &Term, seen: &mut HashSet<*const Term>) -> bool {
        if !seen.insert(self) {
            return false;
        }
        if self == target {
            return true;
        }
        let mut contains = |term: &Term| term.contains_once(target, seen);
        match self {
            Term::Leaf(_) | Term::Literal(..) => false,
            Term::Apply {
                function, receiver, ..
            } => contains(receiver) || contains(function),
            Term::Project { parent, .. } => contains(parent),
            Term::Tuple(roles) => roles.iter().any(|(_, term)| contains(term)),
            Term::Presence { value, .. } | Term::Member { value, .. } => contains(value),
            Term::Annotated { value, .. } => contains(value),
            Term::Restricted { body, .. } => contains(body),
            Term::Case {
                branches, default, ..
            } => {
                contains(default)
                    || branches
                        .iter()
                        .any(|(condition, value)| contains(condition) || contains(value))
            }
            Term::Other { parts, .. } => parts.iter().any(|part| contains(part)),
        }
    }
}

#[test]
fn subjects_compare_shared_case_edges_once() {
    let build = |leaf| {
        let mut term = Arc::new(Term::Literal(
            leaf,
            Type::builtin(super::identity::BuiltinKind::Number),
        ));
        for i in 0..40u8 {
            term = Arc::new(Term::Case {
                cell: CellId::digest(&[i]),
                branches: vec![(term.clone(), term.clone())],
                default: term,
            });
        }
        term
    };
    assert_eq!(build(1.into()), build(1.into()));
    assert_ne!(build(1.into()), build(2.into()));
}

/// The place where a selected metric observes a fact. `path` is relative
/// to the current analysis frame. Stage-changing operations on that path
/// (aggregate, image, window) compare by exact computation. We do not
/// descend into their inputs in search of a projection.
struct Place<'a> {
    population: Option<CellId>,
    selected: CellId,
    path: &'a Term,
}

impl<'a> Place<'a> {
    fn application(subject: &'a Term) -> Option<(Self, &'a Term)> {
        let Term::Apply {
            domain,
            selected,
            receiver,
            function,
        } = subject
        else {
            return None;
        };
        Some((
            Self {
                population: *domain,
                selected: *selected,
                path: receiver,
            },
            function,
        ))
    }

    fn same(&self, other: &Self) -> bool {
        (self.selected == other.selected
            || (self.population.is_some() && self.population == other.population))
            && self.path == other.path
    }
}

/// Relative projections are useful even when the selected declarations
/// differ. Follow a function only when the receiving facts coincide.
pub(crate) fn projection_relative_to(
    subject: &Term,
    parent: &Term,
    path: &mut Vec<String>,
) -> bool {
    if subject == parent {
        return true;
    }
    if let (Some((place, function)), Some((other, applied))) =
        (Place::application(subject), Place::application(parent))
    {
        if place.same(&other) && projection_relative_to(function, applied, path) {
            return true;
        }
    }
    if let Term::Project {
        parent: inner,
        role,
    } = subject
    {
        if projection_relative_to(inner, parent, path) {
            path.push(role.clone());
            return true;
        }
    }
    false
}

/// A projection and every possible ancestor share an index bucket.
/// Full matching still checks receivers and declaration domains.
pub(super) fn projection_bucket(mut term: &Term) -> TermBucket {
    loop {
        term = match term {
            Term::Project { parent, .. } => parent,
            Term::Apply { function, .. } => function,
            _ => return term.bucket(),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::semantic_plan::identity::BuiltinKind;

    #[test]
    fn exact_typed_literals_do_not_share_a_text_carrier() {
        let text = Datum::String("2026-01-01".into());
        let value = |kind| Term::Literal(text.clone(), Type::builtin(kind));
        assert_ne!(value(BuiltinKind::String), value(BuiltinKind::Time));
    }

    #[test]
    fn a_restricted_subject_only_exposes_its_body_under_a_covering_application() {
        let body = Arc::new(Term::Leaf(CellId::fixture("User.rate")));
        let restricted = Arc::new(Term::Restricted {
            cell: CellId::fixture("PremiumUser.rate"),
            domain: CellId::fixture("PremiumUser"),
            body: body.clone(),
        });
        assert_ne!(restricted, body);
        assert!(Arc::ptr_eq(
            &body,
            &Term::under_declaration(restricted.clone())
        ));
        assert_ne!(restricted, body);
    }

    #[test]
    fn projections_do_not_cross_opaque_stages_or_receiver_paths() {
        let stage = |id| {
            Arc::new(Term::Other {
                cell: CellId::fixture(id),
                kind: OtherKind::Opaque,
                parts: vec![Arc::new(Term::Leaf(CellId::fixture("Deal.buyer")))],
            })
        };
        let apply = |path| Term::Apply {
            function: Arc::new(Term::Leaf(CellId::fixture("User.country"))),
            selected: CellId::fixture("User.country"),
            domain: Some(CellId::fixture("User")),
            receiver: path,
        };
        let observed = apply(stage("before"));
        for other in [
            apply(stage("after")),
            apply(Arc::new(Term::Leaf(CellId::fixture("Deal.seller")))),
        ] {
            assert_ne!(observed, other);
            assert!(!projection_relative_to(&observed, &other, &mut Vec::new()));
        }
    }
}
