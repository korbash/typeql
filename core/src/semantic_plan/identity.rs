//! Proven identities of nominal type leaves. Display names, carriers and runtime
//! allocation handles cannot establish identity.
use super::Type;
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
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
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) struct NominalDeclKey {
    pub namespace: String,
    pub name: String,
}
impl NominalDeclKey {
    pub(crate) fn root_domain_key(&self) -> Result<crate::storage::CellId> {
        super::domains::Domain::typed(Type::Base(BaseIdentity::Declared(self.clone()))).key()
    }
}

/// Keep the storage field outside the user identifier alphabet. Recovery
/// metadata and diagnostics use the corresponding public path.
pub(crate) const BASE_KEY_FIELD: &str = "@key";
pub(crate) const BASE_KEY_LABEL: &str = "id.key";
pub(crate) fn metric_label(name: &str) -> &str {
    match name {
        BASE_KEY_FIELD | "@key[1]" | "@key.whole" => BASE_KEY_LABEL,
        _ => name,
    }
}

/// Identity of a metric declaration; exports and aliases preserve it.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct MetricDeclKey {
    pub namespace: String,
    pub name: String,
    pub domain: crate::storage::CellId,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub(crate) enum BaseIdentity {
    Builtin(BuiltinKind),
    Declared(NominalDeclKey),
}
type Result<T> = std::result::Result<T, crate::CoreError>;
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
impl BaseIdentity {
    pub(crate) fn key(&self) -> Result<String> {
        Ok(format!("base:{}", hex(&crate::canonical::key(self)?)))
    }
}

impl MetricDeclKey {
    pub(crate) fn name_key(&self) -> crate::storage::CellNameKey {
        crate::storage::CellNameKey::metric(self.namespace.clone(), self.name.clone(), self.domain)
    }
}

/// A private, unforgeable role (outside the alphabet of user identifiers).
/// The typed fact already carries the concrete constructor and its payload.
/// A present wrapper keeps ID(null) distinct from a missing result, without
/// computing or comparing a second, serialized copy of the key.
pub(crate) const ID_ROLE: &str = "@id";

pub(crate) fn is_system_id<T>(fields: &[crate::sets::Component<T>]) -> bool {
    matches!(fields, [field] if field.name == ID_ROLE)
}

/// A local key has one fixed list of primitive bases. SQL carriers alone
/// cannot prove this: e.g. Number and Duration both use a numeric carrier.
pub(crate) fn validate_base_key(dtype: &Type, null: &Type) -> Result<()> {
    fn primitive(dtype: &Type, role: &str) -> Result<()> {
        for kind in [
            BuiltinKind::String,
            BuiltinKind::Number,
            BuiltinKind::Bool,
            BuiltinKind::Time,
            BuiltinKind::TimeOfDay,
            BuiltinKind::Duration,
            BuiltinKind::CalendarDuration,
        ] {
            if dtype.subtype(&Type::builtin(kind))? {
                return Ok(());
            }
        }
        Err(format!(
            "dimension key requires one non-null primitive base per position in a flat key; {role} has type {}",
            dtype.presentation()?
        ).into())
    }

    if dtype.is_empty()? || !dtype.disjoint(null)? {
        return Err("dimension key requires a nonempty result type without null".into());
    }
    if dtype.is_unit_carrier() {
        return Ok(());
    }
    if let Some(fields) = dtype.product_layout(null)? {
        for field in fields.iter() {
            primitive(&field.dtype, &field.name)?;
        }
        return Ok(());
    }
    primitive(dtype, "key")
}
