//! Saved namespace changes exercise aggregate graph substitution, never consumer Lua.
use super::provider_writes::{changed_reads, counters, reads};
use super::*;
fn provider(value: &str, key: &str) -> String {
    format!("\nlocal core=tq.namespace('core')\ncore.User=tq.dimension{{key=tq.Integer}}\ncore.Deal=tq.dimension{{key=tq.Integer}}\ncore.Deal:with_namespace(core):declare('base',tq.Integer)\ncore.Key={key}\ncore.Deal:with_namespace(core):declare('key',core.Key|nil)\ncore.Deal:with_namespace(core):declare('flag',tq.Bool)\ntq.use('core')\ncore.Deal:with_namespace(core).value={value}\nreturn true\n")
}
const CONSUMER:&str="\ntq.use('core')\nlocal Deal=tq.namespace('core').Deal\nlocal Key=tq.namespace('core').Key\nlocal core=tq.namespace('core');core.Pair=Key*tq.Bool\nlocal Pair=core.Pair\n\nlocal out=tq.namespace('out')\ntq.set_default_namespace(tq.file_namespace('group_keys'))\nKey:with_namespace(out).total=Deal.value:sum{by=Deal.key}\nPair:with_namespace(out).paired=Deal.value:sum{by=tq.tuple(Deal.key,Deal.flag)}\ntq.Unit:with_namespace(out).all=Deal:count()\nKey:with_namespace(out).values=Deal.value:count{by=Deal.key}\nKey:with_namespace(out).distinct=Deal.value:uniq{by=Deal.key}\nKey:with_namespace(out).minimum=Deal.value:min{by=Deal.key}\nKey:with_namespace(out).maximum=Deal.value:max{by=Deal.key}\nKey:with_namespace(out).average=Deal.value:avg{by=Deal.key}\nKey:with_namespace(out).flags=Deal.flag:count{by=Deal.key}\nKey:with_namespace(out).dependent=Key.total+1\ntq.use('out',{only={'total'}})\nlocal observed_total=Key.total\nreturn true\n";
fn inspect(model: &Model, report: &Value, name: &str) -> Value {
    published_body(
        model,
        model.rpc("typeql/inspect", json!({"cell":named(report,"out",name)})),
    )
}
fn assert_consumer_unchanged(model: &Model, report: &Value) {
    assert_eq!(
        report["attempt"]["modules"],
        json!(["demo.provider"]),
        "{report}"
    );
    assert_eq!(report["attempt"]["modules_executed"], 1);
    assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
}
#[test]
fn aggregate_saved_provider_key_value_changes_and_repair_preserve_consumer_execution() {
    let initial = provider("core.Deal.base+1", "core.User");
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", &initial),
        ("demo/consumer.lua", CONSUMER),
    ]);
    let cold = std::time::Instant::now();
    let first = model.rebuild();
    eprintln!(
        "aggregate cold build {:?}: {}",
        cold.elapsed(),
        first["attempt"]
    );
    assert_eq!(first["errors"], json!([]));
    // Owned application keeps source anchors for public Names, without native metric-instance/type/role rows.

    let total = inspect(&model, &first, "total");
    assert_eq!(total["formula"]["operation"], "call");
    assert_eq!(total["formula"]["literals"]["method"], "sum");
    assert_eq!(
        total["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Declared":{"namespace":"core","name":"User"}}})
    );
    let all = inspect(&model, &first, "all");
    assert_eq!(
        all["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"Unit"}})
    );
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let body = provider("core.Deal.base+2", "core.User");
    let begin = std::time::Instant::now();
    let changed = model.save("demo/provider.lua", &body);
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    eprintln!(
        "aggregate body edit-to-hover {:?}: {}",
        begin.elapsed(),
        changed["attempt"]
    );
    assert_eq!(changed["errors"], json!([]));
    assert_consumer_unchanged(&model, &changed);

    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let changed_total = inspect(&model, &changed, "total");
    assert_ne!(
        named(&first, "out", "total"),
        named(&changed, "out", "total")
    );
    assert_eq!(
        total["result"]["type_hash"],
        changed_total["result"]["type_hash"]
    );
    assert_ne!(total["result"]["value"], changed_total["result"]["value"]);
    let key = provider("core.Deal.base+2", "tq.String");
    let changed_key = model.save("demo/provider.lua", &key);
    assert_eq!(changed_key["errors"], json!([]));
    assert_consumer_unchanged(&model, &changed_key);
    // Logical work is unchanged; ordinary fields no longer persist native row/declaration/type views.

    eprintln!("aggregate key change: {}", changed_key["attempt"]);
    let keyed = inspect(&model, &changed_key, "total");
    assert_eq!(
        keyed["result"]["type"]["Metric"]["domain"],
        json!({"Base":{"Builtin":"String"}})
    );
    assert_ne!(
        keyed["result"]["type_hash"],
        changed_total["result"]["type_hash"]
    );
    let (_, hover) = hover_type(&model, "demo/consumer.lua", CONSUMER, "Key.total");
    assert!(hover.contains("**Domain:** [`Key`]"), "{hover}");
    let broken = provider(
        "core.Deal:with_namespace(core):declare('bad',tq.String)",
        "tq.String",
    );
    let failed = model.save("demo/provider.lua", &broken);
    assert_consumer_unchanged(&model, &failed);

    eprintln!("aggregate invalid value: {}", failed["attempt"]);
    crate::diagnostic_messages::assert_errors(
        &failed,
        &[
            "sum requires a numeric metric",
            "sum requires a numeric metric",
            "avg requires a numeric metric",
            "sum requires a numeric metric",
        ],
    );
    let rejected = inspect(&model, &failed, "total");
    assert_eq!(rejected["formula"]["operation"], "call");
    assert_eq!(rejected["formula"]["literals"]["method"], "sum");
    assert_eq!(
        rejected["result"]["value"]["Error"]["message"],
        "sum requires a numeric metric"
    );
    assert_eq!(
        inspect(&model, &failed, "dependent")["result"]["value"],
        rejected["result"]["value"]
    );
    let repaired = model.save("demo/provider.lua", &key);
    assert_eq!(repaired["errors"], json!([]));
    assert_consumer_unchanged(&model, &repaired);
    eprintln!("aggregate repair: {}", repaired["attempt"]);
    assert_eq!(
        named(&repaired, "out", "total"),
        named(&changed_key, "out", "total")
    );
    assert_eq!(
        inspect(&model, &repaired, "total")["result"],
        keyed["result"]
    );
    // Each saved dot read contributes a Name, a cells.users edge, a region
    // and one index entry. The unused final read also owns a LocalValidation
    // (Name and edge). Its cell follows total even on error and repair.
    let reports = [&first, &changed, &changed_key, &failed, &repaired];
    let [cold, body_reads, key_reads, invalid, repair] = reports.map(|report| {
        let roots = reads(
            report,
            "demo.consumer",
            CONSUMER,
            &[("value", 7), ("key", 8), ("flag", 2), ("total", 2)],
        );
        let mut locals = report["names"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row[0]["kind"] == "local_validation");
        let check = locals.next().unwrap();
        assert!(locals.next().is_none());
        assert_eq!(check[0]["value"]["module"], "demo.consumer");
        assert_eq!(check[0]["value"]["check"], check[2]["cell"]);
        assert_eq!(check[2]["cell"], roots["total"].last().unwrap().1);
        roots
    });
    changed_reads(&cold, &body_reads, &["value", "total"]);
    changed_reads(&body_reads, &key_reads, &["key", "total"]);
    changed_reads(&key_reads, &invalid, &["value", "total"]);
    assert_eq!(key_reads, repair);
    let base = reads(&first, "demo.provider", &initial, &[("base", 1)]);
    for (report, text) in [(&changed, &body), (&changed_key, &key), (&repaired, &key)] {
        assert_eq!(reads(report, "demo.provider", text, &[("base", 1)]), base);
    }
    reads(&failed, "demo.provider", &broken, &[]);
    // The local check owns an additional diagnostic Name and user edge.
    // The user-facing list above suppresses the forwarded duplicate.
    let errors: Vec<_> = failed["names"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row[0]["kind"] == "diagnostic")
        .collect();
    assert_eq!(errors.len(), 5);
    assert!(errors
        .iter()
        .all(|row| row[0]["value"]["module"] == "demo.consumer"));
    assert_eq!(
        errors
            .iter()
            .filter(|row| row[2]["cell"] == invalid["total"].last().unwrap().1)
            .count(),
        1
    );

    // Replacing a read removes its old key and adds the new one. The
    // consumer's saved export keys change, without executing its Lua.
    // Key changes also replace nine public metric keys. The invalid formula
    // drops the provider read, adds bad and moves value within the same file.
    counters(
        &first,
        3,
        135,
        756,
        0,
        json!({
            "cells.formulas": 95, "cells.refcount": 95, "cells.results": 95, "cells.users": 210,
            "files": 24, "meta": 2, "modules": 3, "names": 97, "names.users": 56,
            "regions": 38, "regions.by_file": 38, "scopes": 3
        }),
    );
    counters(
        &changed,
        1,
        29,
        453,
        29,
        json!({
            "cells.formulas": 58, "cells.refcount": 58, "cells.results": 58, "cells.users": 154,
            "files": 1, "meta": 2, "modules": 2, "names": 38, "names.users": 46,
            "regions": 18, "regions.by_file": 18
        }),
    );
    counters(
        &changed_key,
        1,
        39,
        593,
        36,
        json!({
            "cells.formulas": 72, "cells.refcount": 74, "cells.results": 72, "cells.users": 188,
            "files": 1, "meta": 2, "modules": 2, "names": 53, "names.users": 53,
            "regions": 38, "regions.by_file": 38
        }),
    );
    for report in [&failed, &repaired] {
        counters(
            report,
            1,
            30,
            494,
            30,
            json!({
                "cells.formulas": 60, "cells.refcount": 63, "cells.results": 60, "cells.users": 167,
                "files": 1, "meta": 2, "modules": 2, "names": 46, "names.users": 52,
                "regions": 21, "regions.by_file": 20
            }),
        );
    }
}

#[test]
fn owned_metric_reader_keeps_name_docs_definitions_completion_and_method_hover() {
    let provider="\nlocal core=tq.namespace('core')\ncore.User=tq.dimension{key=tq.Integer};local Row=core.User:with_namespace(core);Row:declare('raw',tq.String)\n--- Main score\nRow.score=Row.raw\n--- Alias score\nRow.alias=Row.raw\nreturn true\n";
    let consumer="\ntq.use('core',{only={'alias'}})\nlocal input=tq.namespace('core').User\n\nlocal value=input.alias\nlocal lowered=input.alias:lower()\nreturn true\n";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/consumer.lua", consumer),
    ]);
    let first = model.rebuild();
    assert_eq!(first["errors"], json!([]));
    let cell = named(&first, "core", "alias");
    assert_eq!(cell, named(&first, "core", "score"));
    for (source, doc, main) in [
        (provider.to_owned(), "Alias score", "Main score"),
        (
            provider
                .replace("Alias score", "Changed alias")
                .replace("Main score", "Changed main"),
            "Changed alias",
            "Changed main",
        ),
    ] {
        let report = model.save("demo/provider.lua", &source);
        assert_eq!(report["errors"], json!([]));
        for field in [
            "modules_executed",
            "new_cells",
            "factory_calls",
            "constructor_calls",
        ] {
            assert_eq!(
                report["attempt"][field].as_u64().unwrap_or(0),
                0,
                "{field}: {}",
                report["attempt"]
            );
        }
        assert_eq!(named(&report, "core", "alias"), cell);
        assert_eq!(module_executions(&model.0, "demo.consumer"), 1);
        let (_, hover) = hover_type(&model, "demo/consumer.lua", consumer, "input.alias");
        assert!(hover.contains(doc) && !hover.contains(main), "{hover}");
        let (_, main_hover) = hover_type(&model, "demo/provider.lua", &source, "Row.score");
        assert!(main_hover.contains(main), "{main_hover}");
        let definition = editor_at(
            &model,
            "textDocument/definition",
            "demo/consumer.lua",
            consumer,
            "input.alias",
        );
        assert_eq!(
            definition["uri"],
            typeql_lsp::platform::file_uri(&model.0.join("demo/provider.lua"))
        );
        assert_eq!(definition["range"]["start"]["line"], 6);
        let method = editor_at(
            &model,
            "textDocument/hover",
            "demo/consumer.lua",
            consumer,
            "input.alias:lower",
        );
        assert!(
            method["contents"]["value"]
                .as_str()
                .unwrap()
                .contains("**method:** `lower()"),
            "{method}"
        );
        let completion = editor_at(
            &model,
            "textDocument/completion",
            "demo/consumer.lua",
            consumer,
            "local value=input.",
        );
        let dot_labels: Vec<_> = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["label"].as_str().unwrap())
            .collect();
        assert_eq!(dot_labels, ["alias", "id"]);
        let method_completion = editor_at(
            &model,
            "textDocument/completion",
            "demo/consumer.lua",
            consumer,
            "input.alias:",
        );
        let method_items = method_completion["items"].as_array().unwrap();
        assert!(method_items.iter().any(|item| item["label"] == "lower"));
        assert!(method_items.iter().all(|item| item["kind"] == 2));
        let alias = completion["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "alias")
            .unwrap();
        assert!(
            alias["documentation"]["value"]
                .as_str()
                .unwrap()
                .contains(doc),
            "{alias}"
        );
    }
}

#[test]
fn expression_export_comments_are_authoritative_in_saved_inspection() {
    let provider="\nlocal ns=tq.namespace('docs')\ntq.use('docs')\nns.Item=tq.dimension{key=tq.Integer}\nlocal Item=ns.Item\n--- This comment is overridden.\nItem:with_namespace(ns):declare('amount',tq.Number,{doc='Explicit amount'})\n--- Twice the amount.\nItem:with_namespace(ns).double=Item.amount*2\n--- Alias description.\nItem:with_namespace(ns).alias=Item.double\nItem:with_namespace(ns).bare=Item.double\nreturn true\n";
    let reader="\nlocal ns=tq.namespace('docs');local Item=ns.Item:with_namespace(ns)\nlocal double,alias,bare,amount=Item.double,Item.alias,Item.bare,Item.amount\nreturn true\n";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/reader.lua", reader),
    ]);
    let before = model.rebuild();
    assert_eq!(before["errors"], json!([]), "{}", before["errors"]);
    let hover = |name| hover_type(&model, "demo/reader.lua", reader, name).1;
    assert!(hover("Item.double").contains("Twice the amount."));
    assert!(hover("Item.alias").contains("Alias description."));
    assert!(!hover("Item.bare").contains("Alias description."));
    assert!(!hover("Item.bare").contains("Twice the amount."));
    assert!(hover("Item.amount").contains("Explicit amount"));
    let changed = provider.replace("Twice the amount.", "Changed expression.");
    let after = model.save("demo/provider.lua", &changed);
    assert_eq!(after["errors"], json!([]), "{}", after["errors"]);
    assert_eq!(
        named(&before, "docs", "double"),
        named(&after, "docs", "double")
    );
    for field in ["modules_executed", "new_cells"] {
        assert_eq!(after["attempt"][field], 0, "{after}");
    }
    assert!(hover("Item.double").contains("Changed expression."));
    assert!(hover("Item.alias").contains("Alias description."));
}

#[test]
fn symbolic_operation_uses_the_method_receiver_without_a_construction_read() {
    let provider="local ns=tq.namespace('core');ns.Item=tq.dimension{key=tq.Integer};ns.Item:with_namespace(ns):declare('amount',tq.Number);return true";
    let reader="local ns=tq.use('core');local input=ns.Item;local out=tq.namespace('out');input:with_namespace(out).rounded=input.amount:floor();return true";
    let model = Model::new(&[
        (
            "demo/model.lua",
            "return true",
        ),
        ("demo/provider.lua", provider),
        ("demo/reader.lua", reader),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{}", report["errors"]);
    let rounded = inspect(&model, &report, "rounded");
    assert_eq!(
        rounded["result"]["value"]["Metric"]["expression"]["Node"]["tag"],
        "call"
    );
    assert_eq!(
        rounded["result"]["value"]["Metric"]["expression"]["Node"]["name"],
        "floor"
    );
}

#[test]
fn unnamed_grouping_keys_and_missing_methods_have_precise_diagnostics() {
    let source = r#"

local ns=tq.namespace('diagnostic_groups')
tq.set_default_namespace(ns)
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row:with_namespace(ns)
D:declare('amount',tq.Number)
D.value=7
local bare=D.amount:sum{by=D.amount}
local numbered=D.amount:sum{by={D.amount}}
local mixed=D.amount:sum{by={amount=D.amount,D.amount}}
local missing_metric=D.filter
local missing_method=D:value()
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    let mut errors = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["message"].as_str().unwrap())
        .collect::<Vec<_>>();
    errors.sort_unstable();
    assert_eq!(
        errors,
        [
            "aggregation by requires a scalar key metric",
            "aggregation by requires a scalar key metric",
            "no method value for receiver",
            "no metric filter",
        ]
    );
}

#[test]
fn removed_builder_names_use_the_normal_missing_method_diagnostic() {
    let source = r#"

local ns=tq.namespace('diagnostic_methods')
ns.Row=tq.dimension{key=tq.Integer}
local D=ns.Row:with_namespace(ns)
D:keys{}
D:nest()
D:assign()
D:drop()
D:describe()
D:alias()
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    let expected = ["keys", "nest", "assign", "drop", "describe", "alias"]
        .map(|name| format!("no method {name} for receiver"));
    assert_eq!(messages(&report["errors"]).collect::<Vec<_>>(), expected);
}
