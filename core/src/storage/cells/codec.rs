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
pub(super) fn candidate(value: &Name) -> Result<Vec<u8>> {
    encode(&(Id(value.cell.0), &value.source, &value.metadata))
}
pub(super) fn read_candidate(bytes: &[u8]) -> Result<Name> {
    let (cell, source, metadata): (Id, Option<NameKey>, NameMetadata) = decode(bytes)?;
    Ok(Name {
        cell: cell.cell(),
        source,
        metadata,
    })
}
pub(super) fn user(value: &User) -> Result<Vec<u8>> {
    encode(&match value {
        User::Cell(cell) => StoredUser::Cell(Id(cell.0)),
        User::Name {
            key: value,
            declared_by,
        } => StoredUser::Name(value.clone(), declared_by.clone()),
    })
}
pub(super) fn read_user(bytes: &[u8]) -> Result<User> {
    Ok(match decode::<StoredUser>(bytes)? {
        StoredUser::Cell(cell) => User::Cell(cell.cell()),
        StoredUser::Name(key, declared_by) => User::Name { key, declared_by },
    })
}
// Encode the completed value and type inside a positional result envelope.
pub(super) fn result(value: &CellResult) -> Result<Vec<u8>> {
    encode(&(&value.value, &value.r#type, &value.type_hash, value.depth))
}
pub(super) fn read_error(bytes: &[u8]) -> Result<Option<crate::error::SemanticError>> {
    // The result is a four-element MessagePack array. Its first element
    // is the Value enum, encoded as a map of one variant name to its payload.
    let tag = match bytes {
        [0x94, 0x81, marker @ 0xa0..=0xbf, body @ ..] => {
            body.split_at_checked(usize::from(marker & 0x1f))
        }
        _ => None,
    };
    match tag {
        Some((b"Error", payload)) => decode(payload).map(Some),
        Some((
            b"Metric" | b"Set" | b"Literal" | b"Namespace" | b"Callable" | b"Scope"
            | b"Composition",
            [_, ..],
        )) => Ok(None),
        _ => Err(crate::CoreError::Storage(
            "storage decode: invalid result envelope".into(),
        )),
    }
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
