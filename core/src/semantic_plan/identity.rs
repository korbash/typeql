//! Proven identities of nominal type leaves. Display names, carriers and native
//! allocation handles cannot establish identity.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum BuiltinKind {
    String,
    Number,
    Bool,
    Null,
    Unit,
    Time,
    TimeOfDay,
    Duration,
    CalendarDuration,
    Record,
    Pair,
}
impl BuiltinKind {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Self::String => "String",
            Self::Number => "Number",
            Self::Bool => "Bool",
            Self::Null => "Null",
            Self::Unit => "Unit",
            Self::Time => "Time",
            Self::TimeOfDay => "TimeOfDay",
            Self::Duration => "Duration",
            Self::CalendarDuration => "CalendarDuration",
            Self::Record => "Record",
            Self::Pair => "Pair",
        }
    }
    pub(crate) fn primitive(&self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Number => "number",
            Self::Bool => "boolean",
            Self::Null => "null",
            Self::Unit => "unit",
            Self::Time => "datetime",
            Self::TimeOfDay => "time",
            Self::Duration => "duration",
            Self::CalendarDuration => "calendar_duration",
            Self::Record => "record",
            Self::Pair => "pair",
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct NominalDeclKey {
    pub namespace: String,
    pub name: String,
}
/// Identity of a metric declaration; exports and aliases preserve it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct MetricDeclKey {
    pub namespace: String,
    pub name: String,
    pub domain: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum BaseIdentity {
    Builtin(BuiltinKind),
    Declared(NominalDeclKey),
}
type Result<T> = std::result::Result<T, crate::CoreError>;
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn unhex(value: &str) -> Result<Vec<u8>> {
    if value.len() % 2 != 0 {
        return Err("invalid nominal identity encoding".into());
    }
    value
        .as_bytes()
        .chunks_exact(2)
        .map(|pair| {
            let s = std::str::from_utf8(pair).map_err(|_| {
                crate::CoreError::Invalid("invalid nominal identity encoding".into())
            })?;
            u8::from_str_radix(s, 16)
                .map_err(|_| crate::CoreError::Invalid("invalid nominal identity encoding".into()))
        })
        .collect()
}
impl BaseIdentity {
    pub(crate) fn key(&self) -> Result<String> {
        Ok(format!(
            "base:{}",
            hex(&crate::storage::canonical_key(self)?)
        ))
    }
    pub(crate) fn from_key(key: &str) -> Result<Self> {
        let data = key.strip_prefix("base:").ok_or_else(|| {
            crate::CoreError::Internal(format!(
                "nominal type {key} has no proven builtin/declaration identity"
            ))
        })?;
        rmp_serde::from_slice(&unhex(data)?)
            .map_err(|e| crate::CoreError::Invalid(format!("invalid nominal identity: {e}")))
    }
}
pub(crate) fn subset_key(declaration: &NominalDeclKey, parent_hash: &str) -> Result<String> {
    Ok(format!(
        "subset:{}:{parent_hash}",
        hex(&crate::storage::canonical_key(declaration)?)
    ))
}
pub(crate) fn subset_declaration(key: &str) -> Result<NominalDeclKey> {
    let value = key
        .strip_prefix("subset:")
        .and_then(|v| v.split_once(':'))
        .ok_or("opaque refinement has no proven declaration identity")?
        .0;
    rmp_serde::from_slice(&unhex(value)?)
        .map_err(|e| crate::CoreError::Invalid(format!("invalid refinement identity: {e}")))
}

/// Register a nominal or refinement node in the remaining native set algebra.
pub(crate) fn construct(
    engine: &mut crate::sets::Engine,
    declaration: crate::lua_boundary::TypeNodeDeclaration,
) -> Result<String> {
    use crate::lua_boundary::TypeNodeDeclaration::*;
    use super::Type;
    use crate::sets::Node;
    match declaration {
        NominalDimension { name, module, primitive, builtin } => {
            let identity = if let Some(builtin) = builtin {
                BaseIdentity::Builtin(builtin)
            } else {
                if name.is_empty() { return Err("nominal declaration has no name".into()); }
                BaseIdentity::Declared(NominalDeclKey {
                    namespace: module.filter(|module| !module.is_empty()).ok_or("nominal declaration has no module namespace")?,
                    name: name.clone(),
                })
            };
            let key = identity.key()?;
            let mut node = Node::syntax(key.clone(), "atom");
            node.base_union = true;
            match &identity {
                BaseIdentity::Builtin(kind) => {
                    if name != kind.name() {
                        return Err("builtin kind and declaration disagree".into());
                    }
                    node.name = kind.name().into();
                    node.primitive = kind.primitive().into();
                    if matches!(kind, BuiltinKind::Unit) {
                        node.singleton = serde_json::json!("unit");
                    }
                }
                BaseIdentity::Declared(declaration) => {
                    node.name = declaration.name.clone();
                    node.namespace = declaration.namespace.clone();
                    node.primitive = primitive.unwrap_or_default();
                }
            }
            engine.insert(node)?;
            Ok(key)
        }
        Refinement { name, module, parent, predicate, temporal, unit, step } => {
            let parent_type = Type::capture(engine, &parent)?;
            let predicate = predicate.unwrap_or_default();
            let temporal = temporal.unwrap_or_default();
            let unit = unit.unwrap_or_default();
            let mut node = Node::syntax(String::new(), "refinement");
            node.parent = parent;
            node.predicate = predicate;
            node.temporal = temporal;
            node.unit = unit;
            node.step = step;
            node.base_union = true;
            let key =
                if node.predicate.is_empty() && node.temporal.is_empty() && node.unit.is_empty() && step.is_none()
                {
                    if name.is_empty() { return Err("anonymous opaque refinement has no declaration key".into()); }
                    let declaration = NominalDeclKey {
                        namespace: module.filter(|module| !module.is_empty()).ok_or("opaque refinement has no module namespace")?,
                        name: name.clone(),
                    };
                    subset_key(&declaration, &parent_type.hash()?)?
                } else {
                    let mut normal = node.clone().try_map_refs(|key, role| {
                        if key.is_empty() {
                            Ok(Type::Absent)
                        } else if role == "parent" {
                            Ok(parent_type.clone())
                        } else {
                            Err("unexpected refinement type reference".into())
                        }
                    })?;
                    normal.key.clear();
                    format!("type:{}", Type::Set(Box::new(normal)).hash()?)
                };
            node.key = key.clone();
            node.name = name;
            engine.insert(node)?;
            Ok(key)
        }
    }
}

#[cfg(test)]
pub(super) fn construct_fixture(engine: &mut crate::sets::Engine, kind: &str, parts: &serde_json::Value) -> Result<String> {
    let request: crate::lua_boundary::TypeNodeRequest = serde_json::from_value(serde_json::json!({"kind":kind,"parts":parts})).unwrap();
    construct(engine, request.declaration)
}

impl MetricDeclKey {
 pub(crate) fn name_key(&self)->crate::storage::CellNameKey {crate::storage::CellNameKey{namespace:self.namespace.clone(),name:self.name.clone(),domain:Some(self.domain.clone())}}
 pub(crate) fn storage_name(&self)->String {self.name_key().storage_name()}
}
