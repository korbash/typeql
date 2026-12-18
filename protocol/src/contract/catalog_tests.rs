use super::*;
use serde_json::json;

#[test]
fn full_catalog_exceeds_one_budget_and_checks_the_tail_in_place() {
    // Even just the "when" and "seconds" variants consume >1M steps.
    let mut packet = json!({
        "version":1, "compiler":"test", "model":"v1", "dialect":"snowflake",
        "scope":{"connection":"lab","role":"reader","policy":"all"}, "slice":null,
        "jobs":[], "subsets":[], "checks":[]
    });
    let count = 32_000;
    packet["checks"] = Value::Array(
        (0..count)
            .map(|i| {
                json!({
                    "id":i.to_string(), "kind":"when", "unit":"seconds", "guarantee":"present",
                    "declarations":[], "prerequisites":[],
                    "evidence":{"kind":"no_evidence", "reason":"no independent source"}
                })
            })
            .collect(),
    );
    validate("StatisticsManifest", &packet).unwrap();
    packet["checks"][count - 1]["id"] = Value::Null;
    let error = validate("StatisticsManifest", &packet).unwrap_err();
    assert!(
        error.contains("checks[31999].id: expected string"),
        "{error}"
    );
    packet["checks"] = json!([]);
    packet["version"] = json!(2);
    assert!(validate("StatisticsManifest", &packet)
        .unwrap_err()
        .contains(".version"));
}

#[test]
fn pages_never_reset_nested_work_or_the_catalog_limit() {
    let list = json!({"type":"array","items":{"type":"string"}});
    let values = Value::Array(vec![json!("x"); PAGE_ITEMS + 1]);
    let limited = |depth, catalog| {
        let mut budget = Budget {
            remaining: PAGE_ITEMS,
            catalog,
        };
        match check(&list, &values, "list", depth, &mut budget) {
            Err(Failure::Limit(message)) => message,
            _ => panic!("missing validation limit"),
        }
    };
    assert!(limited(0, None).contains("budget exhausted"));
    assert!(limited(
        2,
        Some(Catalog {
            array_depth: 1,
            remaining: MAX_CATALOG_STEPS
        })
    )
    .contains("budget exhausted"));
    let error = limited(
        1,
        Some(Catalog {
            array_depth: 1,
            remaining: PAGE_ITEMS + 1,
        }),
    );
    assert!(
        error.contains("[256]: wire validation catalog budget exhausted"),
        "{error}"
    );
}

#[test]
fn alternatives_cannot_hide_resource_errors() {
    let schema = json!({"anyOf":[{"const":false},{"const":true}]});
    for (depth, remaining, why) in [(MAX_DEPTH, MAX_STEPS, "depth"), (0, 2, "budget")] {
        let mut budget = Budget {
            remaining,
            catalog: None,
        };
        let Err(Failure::Limit(message)) =
            check(&schema, &json!(true), "choice", depth, &mut budget)
        else {
            panic!("expected {why} failure");
        };
        assert!(message.contains(why), "{message}");
    }
}
