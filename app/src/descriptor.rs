//! Pure descriptor contract shared by the native runtime and WASM editor adapter.
pub fn parse(source: &str) -> Result<serde_json::Value, String> {
    let value: serde_json::Value = serde_json::from_str(source).map_err(|e| e.to_string())?;
    let object = value.as_object().ok_or("descriptor must be an object")?;
    for (key, value) in object {
        if !matches!(key.as_str(), "project" | "library" | "entrypoint" | "sdk") {
            return Err(format!("unknown descriptor field: {key}"));
        }
        if key == "sdk" {
            let sdk = value
                .as_object()
                .ok_or("descriptor sdk must be an object")?;
            for field in sdk.keys() {
                if !matches!(field.as_str(), "source" | "revision" | "version") {
                    return Err(format!("unknown sdk dependency field: {field}"));
                }
            }
            for field in ["source", "revision", "version"] {
                if !sdk
                    .get(field)
                    .and_then(|v| v.as_str())
                    .is_some_and(|s| !s.trim().is_empty())
                {
                    return Err(format!("sdk {field} must be a nonempty string"));
                }
            }
            let revision = sdk["revision"].as_str().unwrap();
            if !matches!(revision.len(), 40 | 64)
                || !revision.bytes().all(|b| b.is_ascii_hexdigit())
            {
                return Err("sdk revision must be a full hexadecimal commit ID".into());
            }
        } else if !value.is_null() && !value.is_string() {
            return Err(format!("descriptor {key} must be a string"));
        }
    }
    if let Some(entrypoint) = value["entrypoint"].as_str() {
        if entrypoint
            .split('.')
            .any(|p| p.is_empty() || !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return Err("entrypoint must be a Lua module name".into());
        }
    }
    Ok(value)
}
pub fn library<'a>(
    explicit: Option<&'a str>,
    is_sdk: bool,
    environment: Option<&'a str>,
    installed: Option<&'a str>,
) -> &'a str {
    explicit
        .or_else(|| is_sdk.then_some("."))
        .or(environment)
        .or(installed)
        .unwrap_or(".")
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn descriptor_contract_and_sdk_precedence() {
        for source in [
            r#"{"library":"/work/my sdk","entrypoint":"acme.model"}"#,
            r#"{"project":"../consumer"}"#,
            "{}",
        ] {
            assert!(parse(source).is_ok());
        }
        for source in [
            "[]",
            r#"{"library":7}"#,
            r#"{"libary":"typo"}"#,
            r#"{"entrypoint":"bad-name"}"#,
        ] {
            assert!(parse(source).is_err());
        }
        assert_eq!(
            library(Some("local"), true, Some("env"), Some("installed")),
            "local"
        );
        assert_eq!(library(None, true, Some("env"), Some("installed")), ".");
        assert_eq!(library(None, false, Some("env"), Some("installed")), "env");
        assert_eq!(library(None, false, None, Some("installed")), "installed");
    }
    #[test]
    fn dependency_requires_an_exact_complete_declaration() {
        let valid = serde_json::json!({"sdk": {
            "source": "https://example.test/typeql", "version": "0.3.0",
            "revision": "0123456789abcdef0123456789abcdef01234567"
        }});
        assert!(parse(&valid.to_string()).is_ok());
        for field in ["source", "version", "revision"] {
            let mut missing = valid.clone();
            missing["sdk"].as_object_mut().unwrap().remove(field);
            assert!(parse(&missing.to_string()).is_err(), "{field}");
        }
        let mut partial = valid.clone();
        partial["sdk"]["revision"] = "abc".into();
        assert!(parse(&partial.to_string()).is_err());
        let mut typo = valid;
        typo["sdk"]["versions"] = "0.3.0".into();
        assert!(parse(&typo.to_string()).is_err());
    }
}
