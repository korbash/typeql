//! Pure descriptor contract shared by the native runtime and WASM editor adapter.
use serde_json::value::RawValue;
use std::collections::BTreeMap;
/// The members of a descriptor object, each as its exact JSON text.
fn members(source: &str) -> Result<BTreeMap<String, &RawValue>, String> {
    let raw: &RawValue = serde_json::from_str(source).map_err(|e| e.to_string())?;
    if !raw.get().starts_with('{') {
        return Err("descriptor must be an object".into());
    }
    serde_json::from_str(raw.get()).map_err(|e| e.to_string())
}
/// Where the editor finds the project and its SDK. Only the editor adapter
/// reads it; the native runtime validates with `parse`.
#[allow(dead_code)]
#[derive(Debug)]
pub struct Locations {
    pub project: Option<String>,
    pub library: Option<String>,
    /// Whether the descriptor declares an SDK dependency.
    pub sdk: bool,
}
/// The location members alone, for the editor adapter that starts the
/// language server. Every other member is left unread: validating the whole
/// descriptor belongs to the language server and the CLI (`parse`).
#[allow(dead_code)]
pub fn locations(source: &str) -> Result<Locations, String> {
    let members = members(source)?;
    let text = |key: &str| -> Result<Option<String>, String> {
        members.get(key).map_or(Ok(None), |member| {
            serde_json::from_str(member.get())
                .map_err(|_| format!("descriptor {key} must be a string"))
        })
    };
    Ok(Locations {
        project: text("project")?,
        library: text("library")?,
        sdk: members.contains_key("sdk"),
    })
}
/// The descriptor as a JSON object. The `execution` member, when present,
/// holds the section's exact JSON text as a string: the section belongs to
/// Snowflake execution alone, which checks every value of it (a number such as
/// `1e400` that no JSON value can hold included) with the key it belongs to.
pub fn parse(source: &str) -> Result<serde_json::Value, String> {
    let members = members(source)?;
    let mut object = serde_json::Map::new();
    for (key, member) in members {
        let value = if key == "execution" {
            serde_json::Value::String(member.get().to_owned())
        } else {
            serde_json::from_str(member.get()).map_err(|e| e.to_string())?
        };
        object.insert(key, value);
    }
    let value = serde_json::Value::Object(object);
    let object = value.as_object().unwrap();
    // The execution section belongs to Snowflake execution alone; its errors,
    // including repeated keys, are reported when the limits are resolved.
    if let Some(path) = duplicate_key(source, |path| path[0] != "execution") {
        return Err(format!("duplicate descriptor field: {}", path.join(".")));
    }
    for (key, value) in object {
        if !matches!(key.as_str(), "project" | "library" | "sdk" | "execution") {
            return Err(format!("unknown descriptor field: {key}"));
        }
        if key == "execution" {
            continue;
        } else if key == "sdk" {
            let sdk = value
                .as_object()
                .ok_or("descriptor sdk must be an object")?;
            for field in sdk.keys() {
                if !matches!(field.as_str(), "source" | "revision" | "version") {
                    return Err(format!("unknown sdk dependency field: {field}"));
                }
            }
            for field in ["source", "revision", "version"] {
                if sdk
                    .get(field)
                    .and_then(|v| v.as_str())
                    .is_none_or(|s| s.trim().is_empty())
                {
                    return Err(format!("sdk {field} must be a nonempty string"));
                }
            }
            let revision = sdk["revision"].as_str().unwrap();
            if !valid_revision(revision) {
                return Err(
                    "sdk revision must be a 40-character lowercase hexadecimal commit ID".into(),
                );
            }
        } else if !value.is_null() && !value.is_string() {
            return Err(format!("descriptor {key} must be a string"));
        }
    }
    Ok(value)
}
/// Version 1 of the lock and the package store use the same revision spelling.
pub fn valid_revision(revision: &str) -> bool {
    revision.len() == 40
        && revision
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}
/// Path of the first object key repeated within one JSON object, or None for
/// valid JSON without repetitions. Plain text scan: the editor adapter shares
/// this file and depends on serde_json alone.
pub fn first_duplicate_key(source: &str) -> Option<Vec<String>> {
    duplicate_key(source, |_| true)
}

fn duplicate_key(source: &str, report: impl Fn(&[String]) -> bool) -> Option<Vec<String>> {
    serde_json::from_str::<&serde_json::value::RawValue>(source).ok()?;
    enum Frame {
        Object {
            keys: std::collections::BTreeSet<String>,
            key: Option<String>,
            expecting_key: bool,
        },
        Array(usize),
    }
    let mut stack: Vec<Frame> = Vec::new();
    let path = |stack: &[Frame]| {
        stack
            .iter()
            .map(|frame| match frame {
                Frame::Object { key, .. } => key.clone().unwrap_or_default(),
                Frame::Array(index) => index.to_string(),
            })
            .collect::<Vec<_>>()
    };
    let bytes = source.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                let begin = at;
                at += 1;
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                if let Some(Frame::Object {
                    keys,
                    key,
                    expecting_key: expecting @ true,
                }) = stack.last_mut()
                {
                    let name: String = serde_json::from_str(&source[begin..=at]).ok()?;
                    *expecting = false;
                    let repeated = !keys.insert(name.clone());
                    *key = Some(name);
                    if repeated {
                        let repeated_path = path(&stack);
                        if report(&repeated_path) {
                            return Some(repeated_path);
                        }
                    }
                }
            }
            b'{' => stack.push(Frame::Object {
                keys: Default::default(),
                key: None,
                expecting_key: true,
            }),
            b'[' => stack.push(Frame::Array(0)),
            b'}' | b']' => {
                stack.pop();
            }
            b',' => match stack.last_mut() {
                Some(Frame::Object { expecting_key, .. }) => *expecting_key = true,
                Some(Frame::Array(index)) => *index += 1,
                None => {}
            },
            _ => {}
        }
        at += 1;
    }
    None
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
            r#"{"library":"/work/my sdk"}"#,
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
    fn execution_section_is_left_to_execution_and_other_keys_are_unique() {
        // Shapes of the execution section are checked with their source when
        // the limits are resolved; they never prevent loading the project.
        for source in [
            r#"{"execution":{"retries":3,"max_rows":"10"}}"#,
            r#"{"execution":{"max_rows":1,"max_rows":2}}"#,
            r#"{"execution":[120]}"#,
            r#"{"execution":null}"#,
            r#"{"execution":{"max_rows":1e400}}"#,
        ] {
            assert!(parse(source).is_ok(), "{source}");
        }
        assert_eq!(
            parse(r#"{"library":"a","library":"b"}"#).unwrap_err(),
            "duplicate descriptor field: library"
        );
        assert_eq!(
            first_duplicate_key(r#"{"execution":{"max_rows":1,"max_rows":2}}"#),
            Some(vec!["execution".to_owned(), "max_rows".to_owned()])
        );
        assert_eq!(
            first_duplicate_key(r#"{"a":[{"b":1},{"b":2,"c":{"d":1,"d":1}}]}"#),
            Some(
                vec!["a", "1", "c", "d"]
                    .into_iter()
                    .map(String::from)
                    .collect()
            )
        );
        assert_eq!(first_duplicate_key(r#"{"a":{"b":1},"c":{"b":1}}"#), None);
        let both = r#"{"execution":{"max_rows":1,"max_rows":2},"sdk":{"revision":"a","revi\u0073ion":"b"}}"#;
        assert_eq!(
            parse(both).unwrap_err(),
            "duplicate descriptor field: sdk.revision"
        );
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
        for revision in ["abc".to_owned(), "A".repeat(40), "a".repeat(64)] {
            partial["sdk"]["revision"] = revision.into();
            assert!(parse(&partial.to_string()).is_err());
        }
        let mut typo = valid;
        typo["sdk"]["versions"] = "0.3.0".into();
        assert!(parse(&typo.to_string()).is_err());
    }
}
