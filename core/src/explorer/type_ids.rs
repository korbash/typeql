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

