//! Proven identities of nominal type leaves. Display names, carriers and native
//! allocation handles cannot establish identity.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BuiltinKind {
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
#[cfg(test)]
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
    #[cfg(test)]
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

impl MetricDeclKey {
    pub(crate) fn name_key(&self) -> crate::storage::CellNameKey {
        crate::storage::CellNameKey {
            namespace: self.namespace.clone(),
            name: self.name.clone(),
            domain: Some(self.domain.clone()),
        }
    }
    pub(crate) fn storage_name(&self) -> String {
        self.name_key().storage_name()
    }
}
