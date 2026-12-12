//! Validate the shared wire schema at the worker boundary. The schema uses a
//! deliberately small JSON Schema vocabulary, also consumed by the TS generator.
use serde_json::Value;
use std::sync::LazyLock;
static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../explorer.schema.json"))
        .expect("valid embedded wire schema")
});

fn check(
    schema: &Value,
    value: &Value,
    path: &str,
    depth: usize,
    budget: &mut usize,
) -> Result<(), String> {
    if depth > 128 || *budget == 0 {
        return Err(format!("{path}: wire validation limit exceeded"));
    }
    *budget -= 1;
    if let Some(reference) = schema["$ref"].as_str() {
        let name = reference
            .strip_prefix("#/$defs/")
            .ok_or_else(|| format!("unsupported schema reference {reference}"))?;
        let target = SCHEMA["$defs"]
            .get(name)
            .ok_or_else(|| format!("unknown wire type {name}"))?;
        return check(target, value, path, depth + 1, budget);
    }
    if let Some(choices) = schema["anyOf"].as_array() {
        for choice in choices {
            if check(choice, value, path, depth + 1, budget).is_ok() {
                return Ok(());
            }
        }
        return Err(format!("{path}: no wire variant matched"));
    }
    if let Some(expected) = schema.get("const") {
        if value != expected {
            return Err(format!("{path}: expected {expected}"));
        }
    }
    if let Some(kind) = schema["type"].as_str() {
        let valid = match kind {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            _ => return Err(format!("unsupported wire type {kind}")),
        };
        if !valid {
            return Err(format!("{path}: expected {kind}"));
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(item_schema) = schema.get("items") {
            for (index, item) in items.iter().enumerate() {
                check(
                    item_schema,
                    item,
                    &format!("{path}[{index}]"),
                    depth + 1,
                    budget,
                )?;
            }
        }
    }
    if let Some(fields) = value.as_object() {
        for required in schema["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            if !fields.contains_key(required) {
                return Err(format!("{path}.{required}: missing required field"));
            }
        }
        for (name, child) in fields {
            if let Some(property) = schema["properties"].get(name) {
                check(
                    property,
                    child,
                    &format!("{path}.{name}"),
                    depth + 1,
                    budget,
                )?;
            } else if let Some(additional) = schema.get("additionalProperties") {
                if additional == false {
                    return Err(format!("{path}.{name}: unknown field"));
                }
                if additional.is_object() {
                    check(
                        additional,
                        child,
                        &format!("{path}.{name}"),
                        depth + 1,
                        budget,
                    )?;
                }
            }
        }
    }
    Ok(())
}
pub fn validate(name: &str, value: &Value) -> Result<(), String> {
    let schema = SCHEMA["$defs"]
        .get(name)
        .ok_or_else(|| format!("unknown wire contract {name}"))?;
    check(schema, value, name, 0, &mut 1_000_000)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_missing_and_mistyped_fields_and_validates_recursive_links() {
        assert!(validate("ExplorerViewResult", &json!({"reset":true})).is_err());
        assert!(validate("ExplorerViewResult", &json!({"reset":true,"unexpected":1})).is_err());
        assert!(validate("ExplorerSession", &json!({"version":"v","session":"s"})).is_err());
        assert!(validate(
            "ExplorerSession",
            &json!({"version":1,"session":"s","root":"r"})
        )
        .is_err());
        validate(
            "InspectionLink",
            &json!({"name":"root","parts":[{"name":"child"}]}),
        )
        .unwrap();
        assert!(validate(
            "InspectionLink",
            &json!({"name":"root","parts":[{"name":false}]})
        )
        .is_err());
    }

    #[test]
    fn statistics_wire_distinguishes_input_evidence_from_accepted_measurements() {
        let run = json!({
            "version": 1, "compiler": "sdk", "model": "m", "dialect": "snowflake",
            "scope": {"connection": "test", "role": "reader", "policy": "p"},
            "slice": "data", "observed_at": 42, "sources": {"Events": {"slice": "data"}},
            "results": [{"job": "count", "fingerprint": "hash",
                "slice": "data", "outcome": {"kind": "summary", "columns": ["r"], "rows": [[0]]}}]
        });
        validate("CompletedRun", &run).unwrap();
        assert!(validate("AcceptanceReport", &run).is_err());
        let mut report = json!({
            "run_id": "run",
            "rejection": null, "checks": {"key": {"status": "fail", "violations": 1}},
            "jobs": {}, "freshness": {}, "observations": [{
                "job": "count", "column": "n", "key": {"kind": "logical", "population": "events"},
                "origin": "summary", "fingerprint": "hash", "prerequisites": ["key"],
                "value": null, "estimated": false, "rejection": {"kind": "prerequisite", "check": "key"}
            }]
        });
        validate("AcceptanceReport", &report).unwrap();
        report.as_object_mut().unwrap().remove("run_id");
        assert!(validate("AcceptanceReport", &report).is_err());
        report["run_id"] = json!(42);
        assert!(validate("AcceptanceReport", &report).is_err());
        report["run_id"] = json!("run");
        report["observations"][0]["key"]["table"] = json!("Events");
        assert!(validate("AcceptanceReport", &report).is_err());
    }

    #[test]
    fn search_wire_preserves_unpriced_work_without_inventing_a_total() {
        let mut cost = json!({
            "version": 1, "total": null, "known": 0, "unknown": {"Events": 1},
            "overflow": false, "reads": 1, "operations": [{
                "kind": "read", "table": "Events", "population": null, "left": null,
                "right": null, "output": null, "cost": null, "basis": "unknown"
            }]
        });
        validate("PlanCost", &cost).unwrap();
        cost["unknown"]["Events"] = json!("one");
        assert!(validate("PlanCost", &cost).is_err());
    }
}
