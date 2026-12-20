//! Temporal method construction and provider-only saved substitutions.
use super::provider_writes::{changed_reads, counters, reads};
use super::*;
fn provider(offset: u64, unit: &str, value_type: &str) -> String {
    format!("\nlocal core=tq.namespace('core')\ncore.Input=tq.dimension{{key=tq.Integer}}\ncore.Input:with_namespace(core):declare('base',{value_type})\ncore.Input:with_namespace(core):declare('start',tq.Time)\ncore.Input:with_namespace(core):declare('number',tq.Number)\ncore.Input:with_namespace(core):declare('text',tq.String |nil)\ncore.Input:with_namespace(core):declare('duration',tq.Hours)\ntq.use('core')\ncore.Input:with_namespace(core).value=core.Input.base+core.Input.duration*{offset}\ncore.Input:with_namespace(core).epoch=core.Input.number:to_datetime{{unit='{unit}'}}\nreturn true\n")
}
const CONSUMER:&str="\ntq.use('core')\nlocal Input=tq.namespace('core').Input\n\nlocal ns=tq.namespace('out');local out=Input:with_namespace(ns);local total=tq.Unit:with_namespace(ns)\nout.day=Input.value:to_day()\nout.month=Input.value:to_month()\nout.diff=Input.value:diff(Input.start,{unit='month'})\nout.epoch_day=Input.epoch:to_day()\nout.parsed=Input.text:to_date{format='YYYY-MM-DD'}\nout.zone=Input.value:to_timezone('Europe/Moscow')\nout.seconds=Input.duration:in_seconds()\ntotal.latest=Input.value:max():to_day()\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)}))
}
fn provider_only(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}
#[test]
fn temporal_saved_provider_body_unit_and_type_changes_update_owned_plans_and_hover_without_consumer_lua(
) {
    let first_provider = provider(1, "millisecond", "tq.Time");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", &first_provider),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    eprintln!("date initial {}", first["attempt"]); /* Public Names retain source anchors without native metric/type/role rows. */
    for (name, needle) in [
        ("day", "Day"),
        ("month", "Month"),
        ("diff", "Number"),
        ("epoch_day", "Day"),
        ("parsed", "Day | Null"),
        ("seconds", "Integer"),
        ("latest", "Day | Null"),
    ] {
        let (label, hover) = hover_type(
            &model,
            "demo/consumer.lua",
            CONSUMER,
            &format!("{}.{name}", if name == "latest" { "total" } else { "out" }),
        );
        assert_eq!(label, needle, "{name}: {hover}");
        let info = inspect(&model, &first, name);
        assert!(info["result"]["value"]["Metric"].is_object(), "{info}");
    }
    let old_day = inspect(&model, &first, "day");
    let old_epoch = inspect(&model, &first, "epoch_day");
    let old_latest = inspect(&model, &first, "latest");
    let start = std::time::Instant::now();
    let body = model.save("demo/provider.lua", &provider(2, "millisecond", "tq.Time"));
    assert_eq!(body["errors"], json!([]));
    provider_only(&model, &body); /* Ordinary field publication no longer rewrites its row/native declaration views. */
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "out.day");
    assert!(hover.contains("[`Day`]"), "{hover}");
    eprintln!(
        "date body edit-to-hover {:?}: {}",
        start.elapsed(),
        body["attempt"]
    );
    let body_day = inspect(&model, &body, "day");
    assert_ne!(named(&first, "out", "day"), named(&body, "out", "day"));
    assert_eq!(
        old_day["result"]["type_hash"],
        body_day["result"]["type_hash"]
    );
    assert_ne!(old_day["result"]["value"], body_day["result"]["value"]);
    let unit = model.save("demo/provider.lua", &provider(2, "second", "tq.Time"));
    assert_eq!(unit["errors"], json!([]));
    provider_only(&model, &unit); /* Only the changed temporal expression is persisted. */
    eprintln!("date unit {}", unit["attempt"]);
    let unit_epoch = inspect(&model, &unit, "epoch_day");
    assert_ne!(
        named(&body, "out", "epoch_day"),
        named(&unit, "out", "epoch_day")
    );
    assert_eq!(
        old_epoch["result"]["type_hash"],
        unit_epoch["result"]["type_hash"]
    );
    assert_ne!(old_epoch["result"]["value"], unit_epoch["result"]["value"]);
    let failed = model.save("demo/provider.lua", &provider(2, "fortnight", "tq.Time"));
    provider_only(&model, &failed);
    crate::diagnostic_messages::assert_errors(
        &failed,
        &["to_datetime unit must be 'second' or 'millisecond'"; 2],
    );
    eprintln!("date invalid unit {}", failed["attempt"]);
    let error = inspect(&model, &failed, "epoch_day");
    assert_eq!(
        error["result"]["value"]["Error"]["message"],
        "to_datetime unit must be 'second' or 'millisecond'"
    );
    let repaired = model.save("demo/provider.lua", &provider(2, "second", "tq.Time"));
    assert_eq!(repaired["errors"], json!([]));
    provider_only(&model, &repaired);
    assert_eq!(
        named(&repaired, "out", "epoch_day"),
        named(&unit, "out", "epoch_day")
    );
    assert_eq!(
        inspect(&model, &repaired, "epoch_day")["result"],
        unit_epoch["result"]
    );
    eprintln!("date repair {}", repaired["attempt"]);
    let typed = model.save("demo/provider.lua", &provider(2, "second", "tq.Hour |nil"));
    assert_eq!(typed["errors"], json!([]));
    provider_only(&model, &typed); /* Type edits retain the same logical work without rebuilding a field catalogue. */
    eprintln!("date type {}", typed["attempt"]);
    let (label, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "out.day");
    assert_eq!(label, "Day | Null", "{hover}");
    let latest = inspect(&model, &typed, "latest");
    assert_eq!(
        latest["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"Unit"}})
    );
    assert_eq!(
        latest["result"]["type_hash"],
        old_latest["result"]["type_hash"]
    );
    // Each read has a Name, a cells.users edge, a region and one index
    // entry. Replacing it removes all four rows and inserts four more.
    // Updating the consumer's export keys also writes its module record.
    let reports = [&first, &body, &unit, &failed, &repaired, &typed];
    let [cold, value, epoch, invalid, repair, type_edit] = reports.map(|report| {
        reads(
            report,
            "demo.consumer",
            CONSUMER,
            &[
                ("value", 5),
                ("start", 1),
                ("epoch", 1),
                ("text", 1),
                ("duration", 1),
            ],
        )
    });
    changed_reads(&cold, &value, &["value"]);
    changed_reads(&value, &epoch, &["epoch"]);
    changed_reads(&epoch, &invalid, &["epoch"]);
    let mut diagnostics: Vec<_> = failed["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row[0]["kind"] == "diagnostic")
        .map(|row| row[0]["value"]["module"].as_str().unwrap())
        .collect();
    diagnostics.sort_unstable();
    assert_eq!(
        diagnostics,
        ["demo.consumer", "demo.provider", "demo.provider"]
    );
    assert_eq!(repair, epoch);
    changed_reads(&repair, &type_edit, &["value"]);

    // Replacing Time with Hour | nil shifts all provider reads by two
    // tokens. Only base changes cell. Five otherwise unchanged public Names
    // also move their publication anchors past the two new tokens.
    let provider_reads = |report: &Value, source: &str| {
        reads(
            report,
            "demo.provider",
            source,
            &[("base", 1), ("duration", 1), ("number", 1)],
        )
    };
    let original = provider_reads(&first, &first_provider);
    for report in [&body, &unit, &failed, &repaired] {
        // Offset and unit edits change literal values only.
        assert_eq!(provider_reads(report, &first_provider), original);
    }
    let shifted = provider_reads(&typed, &provider(2, "second", "tq.Hour |nil"));
    for (field, rows) in original {
        let (token, cell) = &rows[0];
        let (next_token, next_cell) = &shifted[&field][0];
        assert_eq!(*next_token, token + 2, "{field}");
        assert_eq!(cell != next_cell, field == "base", "{field}");
    }
    for field in ["start", "number", "text", "duration", "epoch"] {
        assert_eq!(
            named(&repaired, "core", field),
            named(&typed, "core", field)
        );
    }

    counters(
        &first,
        3,
        121,
        688,
        0,
        json!({
            "cells.formulas": 90, "cells.refcount": 90, "cells.results": 90, "cells.users": 190,
            "files": 24, "meta": 2, "modules": 3, "names": 81, "names.users": 59,
            "regions": 28, "regions.by_file": 28, "scopes": 3
        }),
    );
    counters(
        &body,
        1,
        21,
        291,
        21,
        json!({
            "cells.formulas": 42, "cells.refcount": 42, "cells.results": 42, "cells.users": 96,
            "files": 1, "meta": 2, "modules": 2, "names": 22, "names.users": 22,
            "regions": 10, "regions.by_file": 10
        }),
    );
    counters(
        &unit,
        1,
        7,
        104,
        7,
        json!({
            "cells.formulas": 14, "cells.refcount": 14, "cells.results": 14, "cells.users": 32,
            "files": 1, "meta": 2, "modules": 2, "names": 6, "names.users": 14,
            "regions": 3, "regions.by_file": 2
        }),
    );
    for report in [&failed, &repaired] {
        counters(
            report,
            1,
            7,
            110,
            7,
            json!({
                "cells.formulas": 14, "cells.refcount": 14, "cells.results": 14, "cells.users": 35,
                "files": 1, "meta": 2, "modules": 2, "names": 9, "names.users": 14,
                "regions": 3, "regions.by_file": 2
            }),
        );
    }
    counters(
        &typed,
        1,
        24,
        375,
        23,
        json!({
            "cells.formulas": 47, "cells.refcount": 50, "cells.results": 47, "cells.users": 118,
            "files": 1, "meta": 2, "modules": 2, "names": 35, "names.users": 34,
            "regions": 23, "regions.by_file": 16
        }),
    );
}
