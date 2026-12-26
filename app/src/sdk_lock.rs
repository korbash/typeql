//! Shared by the runtime, GitHub selector and the local package store.
//! Check keys against the source before trusting a deserialized revision.
use super::contract;
use serde_json::Value;

pub(crate) fn object(source: &str) -> Result<Value, String> {
    let value: Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    if !value.is_object() || contract::first_duplicate_key(source).is_some() {
        return Err("expected a single object with unique keys".into());
    }
    Ok(value)
}

pub(crate) fn generate(sdk: &serde_json::Value) -> Result<serde_json::Value, String> {
    use sha2::{Digest, Sha256};
    // Fixed field order makes the digest independent of JSON formatting and key order.
    #[derive(serde::Serialize)]
    struct Requirement<'a> {
        source: &'a str,
        revision: &'a str,
        version: &'a str,
    }
    let field = |key: &str| {
        sdk[key]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| format!("typeql.lock requires a nonempty {key}"))
    };
    let requirement = Requirement {
        source: field("source")?,
        revision: field("revision")?,
        version: field("version")?,
    };
    // The v1 SDK package store addresses a full lower-case SHA-1.
    if !contract::valid_revision(requirement.revision) {
        return Err(
            "typeql.lock requires a 40-character lowercase hexadecimal sdk revision".into(),
        );
    }
    let bytes = serde_json::to_vec(&requirement).map_err(|e| e.to_string())?;
    Ok(serde_json::json!({
        "lock_version": 1,
        "source": requirement.source,
        "revision": requirement.revision,
        "version": requirement.version,
        "manifest_sha256": format!("{:x}", Sha256::digest(bytes)),
    }))
}

pub(crate) fn verified(source: &str, allow_legacy: bool) -> Result<Value, String> {
    let value = object(source)?;
    if allow_legacy && value.get("lock_version").is_none() && value.get("manifest_sha256").is_none()
    {
        if !value["revision"]
            .as_str()
            .is_some_and(contract::valid_revision)
        {
            return Err("expected a 40-character lowercase hexadecimal SDK revision".into());
        }
    } else if generate(&value)? != value {
        return Err("invalid version 1 SDK lock or manifest digest".into());
    }
    Ok(value)
}
