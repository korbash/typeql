//! Positional graph rows keep binary cell IDs and use serde for their payloads.
use super::*;

struct Id([u8; 32]);
impl Serialize for Id {
    fn serialize<S: serde::Serializer>(
        &self,
        serializer: S,
    ) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_bytes(&self.0)
    }
}
impl<'de> Deserialize<'de> for Id {
    fn deserialize<D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Id;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("32-byte CellId")
            }
            fn visit_bytes<E: serde::de::Error>(self, value: &[u8]) -> std::result::Result<Id, E> {
                value
                    .try_into()
                    .map(Id)
                    .map_err(|_| E::invalid_length(value.len(), &self))
            }
        }
        deserializer.deserialize_bytes(Visitor)
    }
}
impl Id {
    fn cell(self) -> CellId {
        CellId(self.0)
    }
}
#[derive(Serialize, Deserialize)]
enum StoredUser {
    Module(String),
    Cell(Id),
    Name(NameKey, String),
    Resolution(Id),
}
pub(super) fn formula(value: &Formula) -> Result<Vec<u8>> {
    let inputs = value
        .inputs
        .iter()
        .map(|input| match input {
            Input::Cell(cell) => Ok(Id(cell.0)),
            Input::Name(_) => Err(storage_error("lookup key in a selected formula")),
        })
        .collect::<Result<Vec<_>>>()?;
    encode(&(&value.operation, inputs))
}
pub(super) fn read_formula(bytes: &[u8]) -> Result<Formula> {
    let (operation, inputs): (operation::Operation, Vec<Id>) = decode(bytes)?;
    Ok(Formula {
        operation,
        inputs: inputs
            .into_iter()
            .map(|id| Input::Cell(id.cell()))
            .collect(),
    })
}
// Public metadata flattens the owner and diagnostic locations for reports.
// Persist them in fixed slots, including diagnostics below a memoized call.
#[derive(Serialize, Deserialize)]
enum Provenance<P> {
    Ordinary(P),
    Call(Option<Box<Self>>),
    Diagnostic {
        location: DeclarationLocation,
        range: Option<SyntaxRange>,
        code: Option<DiagnosticCode>,
        metric: Option<String>,
        related: Vec<(DeclarationLocation, Option<String>)>,
        subject: DiagnosticSubject,
    },
}

impl<'a> From<&'a NameProvenance> for Provenance<&'a NameProvenance> {
    fn from(value: &'a NameProvenance) -> Self {
        match value {
            NameProvenance::Diagnostic { site, subject } => Self::Diagnostic {
                location: site.location.clone(),
                range: site.range.clone(),
                code: site.code,
                metric: site.metric.clone(),
                related: site
                    .related
                    .iter()
                    .map(|r| (r.location.clone(), r.name.clone()))
                    .collect(),
                subject: subject.clone(),
            },
            NameProvenance::CallResult { declaration } => {
                Self::Call(declaration.as_deref().map(|p| Box::new(Self::from(p))))
            }
            value => Self::Ordinary(value),
        }
    }
}

impl From<Provenance<NameProvenance>> for NameProvenance {
    fn from(value: Provenance<NameProvenance>) -> Self {
        match value {
            Provenance::Diagnostic {
                location,
                range,
                code,
                metric,
                related,
                subject,
            } => Self::Diagnostic {
                site: DiagnosticSite {
                    location,
                    range,
                    code,
                    metric,
                    related: related
                        .into_iter()
                        .map(|(location, name)| RelatedLocation { location, name })
                        .collect(),
                },
                subject,
            },
            Provenance::Call(declaration) => Self::CallResult {
                declaration: declaration.map(|p| Box::new((*p).into())),
            },
            Provenance::Ordinary(value) => value,
        }
    }
}

pub(super) fn candidate(value: &Name, resolved: CellId) -> Result<Vec<u8>> {
    let NameMetadata {
        origin,
        provenance,
        construction,
        blocked_metric_key,
    } = &value.metadata;
    encode(&(
        Id(resolved.0),
        &value.source,
        (
            origin,
            Provenance::from(provenance),
            construction,
            blocked_metric_key,
            (value.cell != resolved).then_some(Id(value.cell.0)),
        ),
    ))
}
pub(super) fn read_candidate(bytes: &[u8]) -> Result<(Name, CellId)> {
    type Metadata = (
        NameOwner,
        Provenance<NameProvenance>,
        Option<DeclarationLocation>,
        Option<NameKey>,
        Option<Id>,
    );
    let (cell, source, (origin, provenance, construction, blocked_metric_key, reader)): (
        Id,
        Option<NameKey>,
        Metadata,
    ) = decode(bytes)?;
    let resolved = cell.cell();
    let name = Name {
        cell: reader.map_or(resolved, Id::cell),
        source,
        metadata: NameMetadata {
            origin,
            provenance: provenance.into(),
            construction,
            blocked_metric_key,
        },
    };
    Ok((name, resolved))
}
pub(super) fn user(value: &User) -> Result<Vec<u8>> {
    encode(&match value {
        User::Module(module) => StoredUser::Module(module.clone()),
        User::Cell(cell) => StoredUser::Cell(Id(cell.0)),
        User::Resolution(reader) => StoredUser::Resolution(Id(reader.0)),
        User::Name {
            key: value,
            declared_by,
        } => StoredUser::Name(value.clone(), declared_by.clone()),
    })
}
pub(super) fn read_user(bytes: &[u8]) -> Result<User> {
    Ok(match decode::<StoredUser>(bytes)? {
        StoredUser::Module(module) => User::Module(module),
        StoredUser::Cell(cell) => User::Cell(cell.cell()),
        StoredUser::Resolution(reader) => User::Resolution(reader.cell()),
        StoredUser::Name(key, declared_by) => User::Name { key, declared_by },
    })
}
// A result row starts with a fixed header, so depth and type equality can be
// compared without decoding the rest. The body is relative to the formula:
// cell references are input slots, a type repeated from an input refers to
// it, and a set does not repeat its type or its nominal population.
const RESULT_HEADER: usize = 4 + 32;

#[derive(Serialize, Deserialize)]
enum StoredSet<E> {
    /// The plan and population that follow from the signature.
    #[serde(rename = "t")]
    Typed,
    /// All facts of an input dimension.
    #[serde(rename = "i")]
    Input(CellId),
    /// Facts of an input dimension on which an input condition is true.
    #[serde(rename = "f")]
    Refine,
    /// A partial predicate still refines by its own slot. Its guard cannot
    /// be reconstructed from the result's static bound.
    #[serde(rename = "g")]
    Guarded(Expr),
    #[serde(rename = "o")]
    Other(Option<E>),
}
#[derive(Serialize, Deserialize)]
enum StoredValue<S, V> {
    #[serde(rename = "s")]
    Set(StoredSet<S>),
    #[serde(rename = "v")]
    Value(V),
}

use crate::semantic_plan::{
    signature::{Filter, Signature},
    values::{SetPlan, Source, StaticType, Value},
    Expr, TypeId,
};

fn filter_slots(formula: &Formula) -> Option<Filter> {
    let operation::Operation::Call {
        method: operation::Method::Filter,
        arguments,
    } = &formula.operation
    else {
        return None;
    };
    let [argument] = arguments.as_slice() else {
        return None;
    };
    Some(Filter {
        input: 0,
        predicate: u32::try_from(argument.input()?).ok()?,
    })
}

fn filter_inputs(
    formula: &Formula,
    inputs: &[Option<Arc<Cell>>],
    filter: Filter,
) -> Result<(CellId, CellId)> {
    let part = |slot: u32| -> Result<_> {
        let slot = slot as usize;
        let (Some(Input::Cell(id)), Some(Some(input))) =
            (formula.inputs.get(slot), inputs.get(slot))
        else {
            return Err(storage_error("invalid filter input slot"));
        };
        Ok((*id, &input.result.r#type))
    };
    match (part(filter.input)?, part(filter.predicate)?) {
        ((input, StaticType::Set(_)), (predicate, StaticType::Metric(_))) => Ok((input, predicate)),
        _ => Err(storage_error("filter needs a set and a metric")),
    }
}

/// `inputs` holds one entry per formula input, empty for a name.
pub(super) fn body(
    value: &CellResult,
    formula: &Formula,
    inputs: &[Option<Arc<Cell>>],
) -> Result<Vec<u8>> {
    with_slots(formula, || {
        let mut filter = None;
        let stored = match (&value.value, &value.r#type) {
            (
                Value::Set {
                    plan: SetPlan::Static(plan),
                    source,
                },
                StaticType::Set(dtype),
            ) if plan == dtype => {
                let set = match source {
                    Some(Source::Nominal { domain }) if domain == dtype => StoredSet::Typed,
                    Some(Source::Input(id)) => StoredSet::Input(*id),
                    Some(Source::Filter {
                        input,
                        predicate,
                        proof: None,
                    }) if filter_slots(formula).is_some() => {
                        let slots = filter_slots(formula).expect("matched filter");
                        let (receiver, test) = filter_inputs(formula, inputs, slots)?;
                        if !matches!(&**input, Source::Input(id) if *id == receiver) {
                            return Err(storage_error("filter disagrees with its formula inputs"));
                        }
                        filter = Some(slots);
                        match predicate {
                            Expr::Input(id) if *id == test => StoredSet::Refine,
                            expr if guarded_filter(expr, receiver, test) => {
                                StoredSet::Guarded(expr.clone())
                            }
                            _ => return Err(storage_error("filter predicate disagrees with its input")),
                        }
                    }
                    _ => StoredSet::Other(source.as_ref()),
                };
                StoredValue::Set(set)
            }
            (value, _) => StoredValue::Value(value),
        };
        let signature = Signature::write(
            &value.r#type,
            inputs
                .iter()
                .map(|cell| cell.as_ref().map(|cell| &cell.result.r#type)),
            filter,
        )?;
        encode(&(signature, stored))
    })
}

pub(super) fn result(cell: &Cell, inputs: &[Option<Arc<Cell>>]) -> Result<Vec<u8>> {
    let hash = cell
        .type_hash
        .get()
        .ok_or_else(|| crate::CoreError::Internal("a saved result has no type hash".into()))?;
    let body = body(&cell.result, &cell.formula, inputs)?;
    let mut row = Vec::with_capacity(RESULT_HEADER + body.len());
    row.extend_from_slice(&cell.result.depth.to_le_bytes());
    row.extend_from_slice(hash.as_bytes());
    row.extend_from_slice(&body);
    Ok(row)
}

pub(super) fn read_result(
    bytes: &[u8],
    formula: &Formula,
    inputs: &[Option<Arc<Cell>>],
) -> Result<(TypeId, CellResult)> {
    let (Some(depth), Some(hash), Some(body)) = (
        bytes.first_chunk::<4>(),
        bytes.get(4..RESULT_HEADER),
        bytes.get(RESULT_HEADER..),
    ) else {
        return Err(crate::CoreError::Storage("truncated result row".into()));
    };
    let (signature, stored): (Signature, StoredValue<Source, Value>) =
        with_slots(formula, || decode(body))?;
    let (r#type, predicate) = signature.read(|slot| {
        inputs
            .get(slot as usize)?
            .as_ref()
            .map(|cell| &cell.result.r#type)
    })?;
    if matches!(stored, StoredValue::Set(StoredSet::Refine | StoredSet::Guarded(_))) != predicate.is_some()
        || (matches!(r#type, StaticType::Set(_))
            && filter_slots(formula).map(|filter| filter.predicate) != predicate)
    {
        return Err(storage_error("filter result disagrees with its signature"));
    }
    let value = match stored {
        StoredValue::Value(value) => value,
        StoredValue::Set(set) => {
            let StaticType::Set(dtype) = &r#type else {
                return Err(crate::CoreError::Storage(
                    "a set result has another type".into(),
                ));
            };
            let source = match set {
                StoredSet::Typed => Some(Source::Nominal {
                    domain: dtype.clone(),
                }),
                StoredSet::Input(id) => Some(Source::Input(id)),
                StoredSet::Refine | StoredSet::Guarded(_) => {
                    let slots = filter_slots(formula)
                        .ok_or_else(|| storage_error("missing filter operation"))?;
                    let (input, test) = filter_inputs(formula, inputs, slots)?;
                    let predicate = match set {
                        StoredSet::Guarded(expr) if guarded_filter(&expr, input, test) => expr,
                        StoredSet::Guarded(_) => return Err(storage_error("invalid filter guard")),
                        _ => Expr::Input(test),
                    };
                    Some(Source::Filter {
                        input: Box::new(Source::Input(input)),
                        predicate,
                        proof: None,
                    })
                }
                StoredSet::Other(source) => source,
            };
            Value::Set {
                plan: SetPlan::Static(dtype.clone()),
                source,
            }
        }
    };
    let type_hash = TypeId::from_bytes(hash.try_into().expect("checked header length"));
    Ok((
        type_hash,
        CellResult {
            value,
            r#type,
            depth: u32::from_le_bytes(*depth),
        },
    ))
}

/// The application kernel wraps a partial predicate in one or more
/// single-arm CASE guards. An empty application is simply NULL.
fn guarded_filter(mut expr: &Expr, input: CellId, test: CellId) -> bool {
    use crate::formula::ExpressionKind;
    while let Expr::Node(node) = expr {
        match &node.kind {
            ExpressionKind::Null {} => return true,
            ExpressionKind::Case { branches, default }
                if branches.len() == 1
                    && matches!(default, Expr::Node(n) if matches!(n.kind, ExpressionKind::Null {})) =>
            {
                expr = &branches[0].then_value;
            }
            _ => return false,
        }
    }
    matches!(expr, Expr::Apply { receiver, function } if *receiver == input && *function == test)
}

#[derive(Default)]
struct Slots {
    inputs: Vec<Option<CellId>>,
    /// When distinct readers select one address, its occurrences in the
    /// resolved body no longer distinguish the original operand slots.
    capture: Option<Vec<u32>>,
    replay: Option<std::vec::IntoIter<u32>>,
    invalid: bool,
}

thread_local! {
    static SLOTS: std::cell::RefCell<Slots> = Default::default();
}

fn with_slots<T>(formula: &Formula, body: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Restore(Slots);
    impl Drop for Restore {
        fn drop(&mut self) {
            SLOTS.set(std::mem::take(&mut self.0));
        }
    }
    let inputs = formula
        .inputs
        .iter()
        .map(|input| match input {
            Input::Cell(id) => Some(*id),
            Input::Name(_) => None,
        })
        .collect();
    let _restore = Restore(SLOTS.replace(Slots {
        inputs,
        ..Default::default()
    }));
    body()
}

/// Use the ordinary nested row codec for both directions. The signature
/// bound contains no process-local addresses. Only the exact value has
/// input slots. No copy of that value is persisted for a reader.
pub(super) fn project(
    value: &CellResult,
    source: &Formula,
    destination: &Formula,
    replay: Option<&[u32]>,
) -> Result<(CellResult, Vec<u32>)> {
    if source.inputs.len() != destination.inputs.len() {
        return Err(storage_error("inconsistent projection arity"));
    }
    if source.inputs == destination.inputs {
        if replay.is_some_and(|slots| !slots.is_empty()) {
            return Err(storage_error("unexpected reader slot mapping"));
        }
        return Ok((value.clone(), Vec::new()));
    }
    let (definition, reader) = if replay.is_some() {
        (source, destination)
    } else {
        (destination, source)
    };
    let mut seen = std::collections::BTreeMap::new();
    let ambiguous = definition
        .inputs
        .iter()
        .zip(&reader.inputs)
        .any(|(target, reader)| seen.insert(target, reader).is_some_and(|old| old != reader));
    let (bytes, redirects) = with_slots(source, || {
        SLOTS.with_borrow_mut(|slots| {
            if ambiguous {
                match replay {
                    None => slots.capture = Some(vec![]),
                    Some(values) => slots.replay = Some(values.to_vec().into_iter()),
                }
            } else if replay.is_some_and(|values| !values.is_empty()) {
                slots.invalid = true;
            }
        });
        let bytes = encode(&value.value)?;
        SLOTS.with_borrow_mut(|slots| {
            if slots.invalid || slots.replay.as_ref().is_some_and(|rest| rest.len() != 0) {
                return Err(storage_error("invalid reader slot mapping"));
            }
            Ok((bytes, slots.capture.take().unwrap_or_default()))
        })
    })?;
    let mapped = with_slots(destination, || decode(&bytes))?;
    let result = CellResult {
        value: mapped,
        r#type: value.r#type.clone(),
        depth: value.depth,
    };
    result.validate_inputs(destination)?;
    Ok((result, redirects))
}

/// The slot of a direct input while a result body is being encoded.
pub(in crate::storage) fn slot(id: &CellId) -> Option<u64> {
    SLOTS.with_borrow_mut(|slots| {
        let index = slots
            .inputs
            .iter()
            .position(|slot| slot.as_ref() == Some(id))?;
        if let Some(record) = &mut slots.capture {
            record.push(index as u32);
        }
        if let Some(replay) = &mut slots.replay {
            if let Some(slot) = replay.next() {
                if slots.inputs.get(slot as usize) == Some(&Some(*id)) {
                    return Some(slot as u64);
                }
            }
            slots.invalid = true;
        }
        Some(index as u64)
    })
}

pub(super) fn input_at(slot: u64) -> Option<CellId> {
    SLOTS.with_borrow(|slots| *slots.inputs.get(usize::try_from(slot).ok()?)?)
}
