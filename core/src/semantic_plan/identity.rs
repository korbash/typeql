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
    pub domain: crate::storage::CellId,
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

/// SDK constructor transport adapter. It uses explicit declaration facts and
/// existing set nodes; allocation order never enters the resulting key.
pub(crate) fn construct(
    engine: &mut crate::sets::Engine,
    kind: &str,
    parts: &serde_json::Value,
) -> Result<String> {
    use super::Type;
    use crate::sets::Node;
    match kind {
        "nominal-dimension" => {
            if !parts["project"].is_null() {
                return Err(
                    "nominal declaration needs a namespace, not a native project handle".into(),
                );
            }
            let identity = if let Some(builtin) = parts.get("builtin").filter(|v| !v.is_null()) {
                BaseIdentity::Builtin(serde_json::from_value(builtin.clone()).map_err(|e| {
                    crate::CoreError::Invalid(format!("unknown builtin type kind: {e}"))
                })?)
            } else {
                BaseIdentity::Declared(NominalDeclKey {
                    namespace: parts["module"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("nominal declaration has no module namespace")?
                        .into(),
                    name: parts["name"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("nominal declaration has no name")?
                        .into(),
                })
            };
            let key = identity.key()?;
            let mut node = Node::syntax(key.clone(), "atom");
            node.base_union = true;
            match &identity {
                BaseIdentity::Builtin(kind) => {
                    if parts["name"] != kind.name() {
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
                    node.primitive = parts["primitive"].as_str().unwrap_or("").into();
                }
            }
            engine.insert(node)?;
            Ok(key)
        }
        "refinement" => {
            let parent = parts["parent"].as_str().ok_or("refinement has no parent")?;
            let parent_type = Type::capture(engine, parent)?;
            let predicate = parts["predicate"].as_str().unwrap_or("");
            let temporal = parts["temporal"].as_str().unwrap_or("");
            let unit = parts["unit"].as_str().unwrap_or("");
            let step = parts["step"].as_f64();
            let mut node = Node::syntax(String::new(), "refinement");
            node.parent = parent.into();
            node.predicate = predicate.into();
            node.temporal = temporal.into();
            node.unit = unit.into();
            node.step = step;
            node.base_union = true;
            let key =
                if predicate.is_empty() && temporal.is_empty() && unit.is_empty() && step.is_none()
                {
                    let declaration = NominalDeclKey {
                        namespace: parts["module"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or("opaque refinement has no module namespace")?
                            .into(),
                        name: parts["name"]
                            .as_str()
                            .filter(|s| !s.is_empty())
                            .ok_or("anonymous opaque refinement has no declaration key")?
                            .into(),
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
            node.name = parts["name"].as_str().unwrap_or("").into();
            engine.insert(node)?;
            Ok(key)
        }
        _ => Err("not a type constructor identity".into()),
    }
}

impl MetricDeclKey {
 pub(crate) fn name_key(&self)->crate::storage::CellNameKey {crate::storage::CellNameKey{namespace:self.namespace.clone(),name:self.name.clone(),domain:Some(self.domain.0.clone())}}
 pub(crate) fn storage_name(&self)->String {self.name_key().storage_name()}
}
