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
enum StoredInput {
    Cell(Id),
    Name(NameKey),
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
        .map(|input| {
            Ok(match input {
                Input::Cell(cell) => StoredInput::Cell(Id(cell.0)),
                Input::Name(value) => StoredInput::Name(value.clone()),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    encode(&(&value.operation, inputs))
}
pub(super) fn read_formula(bytes: &[u8]) -> Result<Formula> {
    let (operation, inputs): (operation::Operation, Vec<StoredInput>) = decode(bytes)?;
    Ok(Formula {
        operation,
        inputs: inputs
            .into_iter()
            .map(|input| match input {
                StoredInput::Cell(id) => Input::Cell(id.cell()),
                StoredInput::Name(key) => Input::Name(key),
            })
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
    Refine(CellId, CellId),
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
    signature::Signature,
    values::{SetPlan, Source, StaticType, Value},
    Expr, Type, TypeId,
};

fn stored_set<'a>(source: &'a Option<Source>, dtype: &Type) -> StoredSet<&'a Source> {
    match source {
        Some(Source::Nominal { domain }) if domain == dtype => StoredSet::Typed,
        Some(Source::Input(id)) => StoredSet::Input(*id),
        Some(Source::Filter { input, predicate: Expr::Input(predicate), .. }) => match &**input {
            Source::Input(id) => StoredSet::Refine(*id, *predicate),
            _ => StoredSet::Other(source.as_ref()),
        },
        source => StoredSet::Other(source.as_ref()),
    }
}

/// `inputs` holds one entry per formula input, empty for a name.
pub(super) fn body(
    value: &CellResult,
    formula: &Formula,
    inputs: &[Option<Arc<Cell>>],
) -> Result<Vec<u8>> {
    let signature = Signature::write(
        &value.r#type,
        inputs.iter().map(|cell| cell.as_ref().map(|cell| &cell.result.r#type)),
    )?;
    let stored = match (&value.value, &value.r#type) {
        (Value::Set { plan: SetPlan::Static(plan), source }, StaticType::Set(dtype))
            if plan == dtype =>
        {
            StoredValue::Set(stored_set(source, dtype))
        }
        (value, _) => StoredValue::Value(value),
    };
    with_slots(formula, || encode(&(signature, stored)))
}

pub(super) fn result(cell: &Cell, inputs: &[Option<Arc<Cell>>]) -> Result<Vec<u8>> {
    let hash = cell.type_hash.get().ok_or_else(|| {
        crate::CoreError::Internal("a saved result has no type hash".into())
    })?;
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
    let (Some(depth), Some(hash), Some(body)) =
        (bytes.first_chunk::<4>(), bytes.get(4..RESULT_HEADER), bytes.get(RESULT_HEADER..))
    else {
        return Err(crate::CoreError::Storage("truncated result row".into()));
    };
    let (signature, stored): (Signature, StoredValue<Source, Value>) =
        with_slots(formula, || decode(body))?;
    let r#type = signature.read(|slot| {
        inputs.get(slot as usize)?.as_ref().map(|cell| &cell.result.r#type)
    })?;
    let value = match stored {
        StoredValue::Value(value) => value,
        StoredValue::Set(set) => {
            let StaticType::Set(dtype) = &r#type else {
                return Err(crate::CoreError::Storage("a set result has another type".into()));
            };
            let source = match set {
                StoredSet::Typed => Some(Source::Nominal { domain: dtype.clone() }),
                StoredSet::Input(id) => Some(Source::Input(id)),
                StoredSet::Refine(id, predicate) => Some(Source::Filter {
                    input: Box::new(Source::Input(id)),
                    predicate: Expr::Input(predicate),
                    proof: None,
                }),
                StoredSet::Other(source) => source,
            };
            Value::Set { plan: SetPlan::Static(dtype.clone()), source }
        }
    };
    let type_hash = TypeId::from_bytes(hash.try_into().expect("checked header length"));
    Ok((type_hash, CellResult { value, r#type, depth: u32::from_le_bytes(*depth) }))
}

thread_local! {
    // Serde passes no context to a nested CellId. The table lives only while
    // one result body is encoded or decoded.
    static SLOTS: std::cell::RefCell<Vec<Option<CellId>>> = const { std::cell::RefCell::new(Vec::new()) };
}

fn with_slots<T>(formula: &Formula, body: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Restore(Vec<Option<CellId>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SLOTS.set(std::mem::take(&mut self.0));
        }
    }
    let slots = formula.inputs.iter().map(|input| match input {
        Input::Cell(id) => Some(*id),
        Input::Name(_) => None,
    });
    let _restore = Restore(SLOTS.replace(slots.collect()));
    body()
}

/// The slot of a direct input while a result body is being encoded.
pub(in crate::storage) fn slot(id: &CellId) -> Option<u64> {
    SLOTS.with_borrow(|slots| slots.iter().position(|slot| slot.as_ref() == Some(id)))
        .map(|slot| slot as u64)
}

pub(super) fn input_at(slot: u64) -> Option<CellId> {
    SLOTS.with_borrow(|slots| *slots.get(usize::try_from(slot).ok()?)?)
}
