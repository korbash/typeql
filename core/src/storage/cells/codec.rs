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

pub(super) fn candidate(value: &Name) -> Result<Vec<u8>> {
    let NameMetadata {
        origin,
        provenance,
        construction,
        blocked_metric_key,
    } = &value.metadata;
    encode(&(
        Id(value.cell.0),
        &value.source,
        (
            origin,
            Provenance::from(provenance),
            construction,
            blocked_metric_key,
        ),
    ))
}
pub(super) fn read_candidate(bytes: &[u8]) -> Result<Name> {
    type Metadata = (
        NameOwner,
        Provenance<NameProvenance>,
        Option<DeclarationLocation>,
        Option<NameKey>,
    );
    let (cell, source, (origin, provenance, construction, blocked_metric_key)): (
        Id,
        Option<NameKey>,
        Metadata,
    ) = decode(bytes)?;
    Ok(Name {
        cell: cell.cell(),
        source,
        metadata: NameMetadata {
            origin,
            provenance: provenance.into(),
            construction,
            blocked_metric_key,
        },
    })
}
pub(super) fn user(value: &User) -> Result<Vec<u8>> {
    encode(&match value {
        User::Module(module) => StoredUser::Module(module.clone()),
        User::Cell(cell) => StoredUser::Cell(Id(cell.0)),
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
        StoredUser::Name(key, declared_by) => User::Name { key, declared_by },
    })
}
// Encode the completed value and type inside a positional result envelope.
pub(super) fn result(value: &CellResult) -> Result<Vec<u8>> {
    encode(&(&value.value, &value.r#type, &value.type_hash, value.depth))
}
pub(super) fn read_result(bytes: &[u8]) -> Result<CellResult> {
    let (value, r#type, type_hash, depth) = decode(bytes)?;
    Ok(CellResult {
        value,
        r#type,
        type_hash,
        depth,
    })
}
