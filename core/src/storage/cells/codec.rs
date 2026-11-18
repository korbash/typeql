//! Compact graph rows. These tuples are the disposable storage format, separate
//! from named transport packets and the canonical formula identity encoding.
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
        CellId(self.0.iter().map(|byte| format!("{byte:02x}")).collect())
    }
}
type Key = (String, String, Option<String>);
fn key(value: &NameKey) -> Key {
    (
        value.namespace.clone(),
        value.name.clone(),
        value.domain.clone(),
    )
}
fn name((namespace, name, domain): Key) -> NameKey {
    NameKey {
        namespace,
        name,
        domain,
    }
}
#[derive(Serialize, Deserialize)]
enum StoredInput {
    Cell(Id),
    Name(Key),
}
#[derive(Serialize, Deserialize)]
enum StoredUser {
    Cell(Id),
    Module(String),
    Name(Key, String),
}
fn compact(value: &impl Serialize) -> Result<Vec<u8>> {
    rmp_serde::to_vec(value)
        .map_err(|error| crate::CoreError::Storage(format!("storage encode: {error}")))
}
pub(super) fn formula(value: &Formula) -> Result<Vec<u8>> {
    let inputs = value
        .inputs
        .iter()
        .map(|input| {
            Ok(match input {
                Input::Cell(cell) => StoredInput::Cell(Id(cell.bytes()?)),
                Input::Name(value) => StoredInput::Name(key(value)),
            })
        })
        .collect::<Result<Vec<_>>>()?;
    compact(&(&value.operation, inputs, &value.literals))
}
pub(super) fn read_formula(bytes: &[u8]) -> Result<Formula> {
    let (operation, inputs, literals): (String, Vec<StoredInput>, Value) = decode(bytes)?;
    Ok(Formula {
        operation,
        inputs: inputs
            .into_iter()
            .map(|input| match input {
                StoredInput::Cell(id) => Input::Cell(id.cell()),
                StoredInput::Name(key) => Input::Name(name(key)),
            })
            .collect(),
        literals,
    })
}
pub(super) fn candidate(value: &Name) -> Result<Vec<u8>> {
    compact(&(
        Id(value.cell.bytes()?),
        value.source.as_ref().map(key),
        &value.metadata,
    ))
}
pub(super) fn read_candidate(bytes: &[u8]) -> Result<Name> {
    let (cell, source, metadata): (Id, Option<Key>, Value) = decode(bytes)?;
    Ok(Name {
        cell: cell.cell(),
        source: source.map(name),
        metadata,
    })
}
pub(super) fn user(value: &User) -> Result<Vec<u8>> {
    compact(&match value {
        User::Cell(cell) => StoredUser::Cell(Id(cell.bytes()?)),
        User::Module(module) => StoredUser::Module(module.clone()),
        User::Name {
            key: value,
            declared_by,
        } => StoredUser::Name(key(value), declared_by.clone()),
    })
}
pub(super) fn read_user(bytes: &[u8]) -> Result<User> {
    Ok(match decode::<StoredUser>(bytes)? {
        StoredUser::Cell(cell) => User::Cell(cell.cell()),
        StoredUser::Module(module) => User::Module(module),
        StoredUser::Name(key, declared_by) => User::Name {
            key: name(key),
            declared_by,
        },
    })
}
// The completed value contains legacy tagged/flattened expression DTOs until
// step 5.4. Keep their named codec; the result envelope itself is positional.
pub(super) fn result(value: &CellResult) -> Result<Vec<u8>> {
    encode(&(&value.value, &value.r#type, &value.type_hash))
}
pub(super) fn read_result(bytes: &[u8]) -> Result<CellResult> {
    let (value, r#type, type_hash) = decode(bytes)?;
    Ok(CellResult {
        value,
        r#type,
        type_hash,
    })
}
