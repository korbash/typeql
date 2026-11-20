#[cfg(test)]
use crate::semantic_plan::identity::{unhex, BaseIdentity};
use crate::semantic_plan::{identity::hex, Type};
use crate::CoreError;

/// Opaque type IDs in Explorer and inspection documents.
pub(crate) fn encode(dtype: &Type) -> Result<String, CoreError> {
    match dtype {
        Type::Absent => return Ok(String::new()),
        Type::Base(identity) => return identity.key(),
        _ if dtype.tag() == "empty" => return Ok("0".into()),
        _ if dtype.tag() == "any" => return Ok("1".into()),
        _ => {}
    }
    // Keep the two historical display fields in the public ID format.
    let bytes = rmp_serde::to_vec(&(dtype, ("", "")))
        .map_err(|error| CoreError::Internal(error.to_string()))?;
    Ok(format!("set:{}", hex(&bytes)))
}

#[cfg(test)]
pub(super) fn decode(key: &str) -> Result<Type, CoreError> {
    match key {
        "0" => Ok(Type::empty()),
        "1" => Ok(Type::any()),
        "" => Err("missing set reference".into()),
        _ if key.starts_with("base:") => Ok(Type::Base(BaseIdentity::from_key(key)?)),
        _ => {
            let packed = key
                .strip_prefix("set:")
                .ok_or_else(|| format!("unknown set reference {key}"))?;
            let (dtype, _): (Type, (String, String)) = rmp_serde::from_slice(&unhex(packed)?)
                .map_err(|error| CoreError::Invalid(format!("invalid set reference: {error}")))?;
            Ok(dtype)
        }
    }
}
