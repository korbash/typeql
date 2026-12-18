//! Validate the shared wire schema at the worker boundary. The schema uses a
//! deliberately small JSON Schema vocabulary, also consumed by the TS generator.
use serde_json::Value;
use std::sync::LazyLock;
static SCHEMA: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../explorer.schema.json"))
        .expect("valid embedded wire schema")
});

const MAX_DEPTH: usize = 128;
const MAX_STEPS: usize = 1_000_000;
const PAGE_ITEMS: usize = 256;
const MAX_CATALOG_STEPS: usize = 32 * MAX_STEPS;

struct Budget {
    remaining: usize,
    // Only the top-level collections of a check catalog can
    // start pages. Nested arrays and failed variants spend the same page.
    catalog: Option<Catalog>,
}

struct Catalog {
    array_depth: usize,
    remaining: usize,
}

enum Failure {
    Mismatch(String),
    Limit(String),
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::Mismatch(message)
    }
}

fn check(
    schema: &Value,
    value: &Value,
    path: &str,
    depth: usize,
    budget: &mut Budget,
) -> Result<(), Failure> {
    if depth > MAX_DEPTH {
        return Err(Failure::Limit(format!(
            "{path}: wire validation depth exceeds {MAX_DEPTH}"
        )));
    }
    if let Some(catalog) = &mut budget.catalog {
        catalog.remaining = catalog.remaining.checked_sub(1).ok_or_else(|| {
            Failure::Limit(format!("{path}: wire validation catalog budget exhausted"))
        })?;
    }
    budget.remaining = budget.remaining.checked_sub(1).ok_or_else(|| {
        Failure::Limit(format!(
            "{path}: wire validation budget exhausted ({MAX_STEPS} steps)"
        ))
    })?;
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
            match check(choice, value, path, depth + 1, budget) {
                Ok(()) => return Ok(()),
                Err(Failure::Mismatch(_)) => continue,
                Err(limit @ Failure::Limit(_)) => return Err(limit),
            }
        }
        return Err(format!("{path}: no wire variant matched").into());
    }
    if let Some(expected) = schema.get("const") {
        if value != expected {
            return Err(format!("{path}: expected {expected}").into());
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
            _ => return Err(format!("unsupported wire type {kind}").into()),
        };
        if !valid {
            return Err(format!("{path}: expected {kind}").into());
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(item_schema) = schema.get("items") {
            let paged = budget
                .catalog
                .as_ref()
                .is_some_and(|c| depth == c.array_depth);
            let envelope = budget.remaining;
            for (index, item) in items.iter().enumerate() {
                if paged && index % PAGE_ITEMS == 0 {
                    budget.remaining = MAX_STEPS;
                }
                check(
                    item_schema,
                    item,
                    &format!("{path}[{index}]"),
                    depth + 1,
                    budget,
                )?;
            }
            if paged {
                budget.remaining = envelope;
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
                return Err(format!("{path}.{required}: missing required field").into());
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
                    return Err(format!("{path}.{name}: unknown field").into());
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
    let mut budget = Budget {
        remaining: MAX_STEPS,
        catalog: match name {
            "StatisticsManifest" => Some(1),
            "DataTests" => Some(0),
            _ => None,
        }
        .map(|array_depth| Catalog {
            array_depth,
            remaining: MAX_CATALOG_STEPS,
        }),
    };
    check(schema, value, name, 0, &mut budget).map_err(|error| match error {
        Failure::Mismatch(message) | Failure::Limit(message) => message,
    })
}
#[cfg(test)]
mod catalog_tests;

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
