//! Proven identities of nominal type leaves. Display names, carriers and native
//! allocation handles cannot establish identity.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct NominalDeclKey {
    pub namespace: String,
    pub name: String,
}
/// Identity of a metric declaration; exports and aliases preserve it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct MetricDeclKey {
    pub namespace: String,
    pub name: String,
    pub domain: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum BaseIdentity {
    Builtin(BuiltinKind),
    Declared(NominalDeclKey),
}
type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
pub(crate) fn unhex(value: &str) -> Result<Vec<u8>> {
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

pub(crate) fn construct(
    wire: &crate::sets::TypeWire,
    declaration: crate::lua_boundary::TypeNodeDeclaration,
) -> Result<String> {
    use crate::lua_boundary::TypeNodeDeclaration::*;
    use crate::sets::TypeWire;
    use super::Type;
    match declaration {
        NominalDimension { name, module, primitive, builtin } => {
            if let Some(kind) = builtin {
                if name != kind.name() {
                    return Err("builtin kind and declaration disagree".into());
                }
                Type::builtin(kind).wire_key()
            } else {
                if name.is_empty() {
                    return Err("nominal declaration has no name".into());
                }
                let namespace = module.filter(|module| !module.is_empty()).ok_or("nominal declaration has no module namespace")?;
                let dtype = Type::Base(BaseIdentity::Declared(NominalDeclKey { namespace, name }));
                TypeWire::present(&dtype, "", primitive.as_deref().unwrap_or(""))
            }
        }
        Refinement { name, module, parent, predicate, temporal, unit, step } => {
            let parent = wire.dtype(&parent)?;
            let mut node = Type::syntax("refinement");
            node.predicate = predicate.unwrap_or_default();
            node.temporal = temporal.unwrap_or_default();
            node.unit = unit.unwrap_or_default();
            node.step = step;
            node.base_union = true;
            if node.predicate.is_empty() && node.temporal.is_empty() && node.unit.is_empty() && step.is_none() {
                if name.is_empty() {
                    return Err("anonymous opaque refinement has no declaration key".into());
                }
                let namespace = module.filter(|module| !module.is_empty()).ok_or("opaque refinement has no module namespace")?;
                return Type::OpaqueSubset { declaration: NominalDeclKey { namespace, name }, parent: Box::new(parent) }.wire_key();
            }
            node.parent = parent;
            Type::from(node).wire_key()
        }
    }
}


impl MetricDeclKey {
 pub(crate) fn name_key(&self)->crate::storage::CellNameKey {crate::storage::CellNameKey{namespace:self.namespace.clone(),name:self.name.clone(),domain:Some(self.domain.clone())}}
 pub(crate) fn storage_name(&self)->String {self.name_key().storage_name()}
}
