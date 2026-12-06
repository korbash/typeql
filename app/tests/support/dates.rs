//! Temporal method construction and provider-only saved substitutions.
use super::*;
fn provider(offset: u64, unit: &str, value_type: &str) -> String {
    format!("\nlocal core=tq.namespace('core')\ncore.Input=tq.dimension()\ncore.Input:with_namespace(core):declare('base',{value_type})\ncore.Input:with_namespace(core):declare('start',tq.Time)\ncore.Input:with_namespace(core):declare('number',tq.Number)\ncore.Input:with_namespace(core):declare('text',tq.String |nil)\ncore.Input:with_namespace(core):declare('duration',tq.Hours)\ntq.use('core')\ncore.Input:with_namespace(core).value=core.Input.base+core.Input.duration*{offset}\ncore.Input:with_namespace(core).epoch=core.Input.number:to_datetime{{unit='{unit}'}}\nreturn true\n")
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
fn counters(report: &Value, modules: u64, cells: u64, writes: u64, deleted: u64) {
    for (field, expected) in [
        ("modules_executed", modules),
        ("new_cells", cells),
        ("writes", writes),
        ("deleted_cells", deleted),
        ("factory_calls", 0),
        ("constructor_calls", 0),
    ] {
        assert_eq!(
            report["attempt"][field], expected,
            "{field}: {}",
            report["attempt"]
        );
    }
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
    // The consumer also declares `core` (tq.namespace): its parked
    // namespace entry adds one Name, one names.users and one cells.users row.
    // Reading the source member adds one callable observation in names.users.
    assert_eq!(
        first["attempt"]["write_tables"],
        json!({
            "cells.formulas": 90, "cells.refcount": 90, "cells.results": 90, "cells.users": 178,
            "files": 24, "meta": 2, "modules": 3, "names": 69, "names.users": 59,
            "regions": 16, "regions.by_file": 23, "scopes": 3
        })
    );
    // A value/type edit replaces value plus day/month/diff/zone/latest (six);
    // a unit/error edit replaces epoch plus epoch_day (two). Exact writes include
    // their Cell/Name ownership edges and current presentation metadata.
    // The cold build no longer loads the separate dimensions/schema Lua module.
    // Parked `core` of the consumer: +3 rows; re-executed declarations no
    // longer rewrite Names for a new run-local node (review 8, H).
    // NonZeroNumber is registered on the cold build; text targets are literals.
    counters(&first, 3, 121, 647, 0);
    counters(&body, 1, 21, 250, 21);
    counters(&unit, 1, 7, 95, 7);
    counters(&failed, 1, 7, 101, 7);
    counters(&repaired, 1, 7, 101, 7);
    counters(&typed, 1, 24, 305, 23);
}
