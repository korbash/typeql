use super::*;

#[path = "images/branches.rs"]
mod branches;

const SETUP: &str = r#"

local shop = tq.namespace('shop')
local reports = tq.namespace('reports')
tq.set_default_namespace(shop)
tq.use(shop)
shop.Order = tq.dimension{key=tq.Integer}
local Order = shop.Order
Order:declare('customer', tq.String)
Order:declare('purchase_day', tq.Integer)
local key = tq.tuple(Order.customer, Order.purchase_day)
"#;

#[test]
fn conditional_image_publishes_all_named_roles_before_and_after_its_provider() {
    let source = r#"
local n = tq.namespace("sensor")
n.Event = tq.dimension{key=tq.Integer}
local e = n.Event:with_namespace(n)
e:declare("site", tq.String | nil)
local t = n.Event:materialized_as{database="main",table="Events"}
t.K = e.id.key[1]
t.SITE = e.site
n.Events = t
"#;
    let image = r#"
local n = tq.namespace("sensor")
local e = n.Event:with_namespace(n)
local key = n.Event:case{{e.id.key[1]:gt(0), tq.tuple{num=e.id.key[1], place=e.site}}}
local a = key:image()
a.samples = n.Event:count{by=key}
n:with_fields_in(n).Readings = a
"#;
    let report = r#"
local n = tq.namespace("sensor")
local a = n.Readings:with_namespace(n)
local out = n.Readings:with_namespace(tq.file_namespace())
out.event = a.num
out.location = a.place
out.total = a.samples
return out
"#;
    for (first, last) in [(source, image), (image, source)] {
        let model = Model::new(&[("a.lua", first), ("z.lua", last), ("zz.lua", report)]);
        let saved = model.rebuild();
        assert_errors(&saved, &[]);
        for field in ["num", "place", "samples"] {
            assert_eq!(metric_cells(&saved, "sensor", field).len(), 1, "{field}");
        }
        let query = aggregate_sql(&model, "zz.lua");
        assert_eq!(
            sql_execution::check(
                &json!({
                    "tables":[{
                        "database":"main", "name":"Events",
                        "fields":[{"name":"K","kind":"integer"},{"name":"SITE","kind":"string"}],
                        "rows":[{"K":0,"SITE":"skip"},{"K":1,"SITE":"north"},{"K":2,"SITE":null}]
                    }],
                    "queries":[{
                        "name":"conditional tuple", "sql":query["sql"], "parameters":query["parameters"],
                        "expected":[{"event":1,"location":"north","total":1},{"event":2,"location":null,"total":1}]
                    }]
                }),
                false
            ),
            1
        );
    }
}

#[test]
fn conditional_image_requires_a_common_layout_even_with_late_nested_branches() {
    let provider = r#"
local n = tq.namespace("sensor")
n.Event = tq.dimension{key=tq.Integer}
n.Event:with_namespace(n):declare("site", tq.String | nil)
"#;
    let formula = r#"
local n = tq.namespace("sensor")
local e = n.Event:with_namespace(n)
local coords = tq.tuple{num=e.id.key[1], place=e.site}
local fallback = n.Event:case{{e.id.key[1]:lt(0), coords}}
local key = n.Event:case{{e.id.key[1]:gt(0), coords}, default=fallback}
n:with_fields_in(n).Readings = key:image{"order_no", "location"}
return n.Readings:with_namespace(n)
"#;
    let mixed = formula
        .replace("default=fallback", "default=tq.tuple{other=e.id.key[1], zone=e.site}")
        .replace("key:image{\"order_no\", \"location\"}", "key:image()");
    for (fields, base) in [("a.lua", "z.lua"), ("z.lua", "a.lua")] {
        let model = Model::new(&[(fields, formula), (base, provider)]);
        assert_errors(&model.rebuild(), &[]);
        assert_eq!(column_names(&display(&model, fields)), ["location", "order_no"]);
        let heterogeneous = Model::new(&[(fields, &mixed), (base, provider)]);
        assert_errors(&heterogeneous.rebuild(), &[]);
        assert_eq!(column_names(&display(&heterogeneous, fields)), ["id"]);
    }
}

#[test]
fn local_image_shows_prepared_fields_without_publishing_names() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Days = key:image{'buyer', 'day'}
Days.orders = 2
Days.total = Days.orders + 3
return Days
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders", "total"]
    );
    assert!(
        !report["names"].as_array().unwrap().iter().any(|row| {
            row[0] == "shop"
                && row[1].as_str().is_some_and(|key| {
                    matches!(
                        key.split('\0').next(),
                        Some("buyer" | "day" | "orders" | "total")
                    )
                })
        }),
        "{report}"
    );
}

#[test]
fn image_exports_fields_in_one_operation_and_aliases_only_object() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Days = tq.tuple{buyer = Order.customer, day = Order.purchase_day}:image()
Days.orders = 2
shop:with_fields_in(reports).Days = Days
shop.Alias = shop.Days
return shop.Alias:with_namespace(reports)
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders"]
    );
    for [namespace, name] in [
        ["shop", "Days"],
        ["shop", "Alias"],
        ["reports", "buyer"],
        ["reports", "day"],
        ["reports", "orders"],
    ] {
        assert_eq!(
            report["names"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|row| {
                    row[0] == namespace
                        && row[1].as_str().and_then(|key| key.split('\0').next()) == Some(name)
                })
                .count(),
            1,
            "expected one {namespace}.{name}, got {report}"
        );
    }
}

#[test]
fn image_field_conflict_leaves_no_partial_export() {
    let source = format!(
        "{SETUP}{}",
        r#"
local occupied = key:image()
shop.Occupied = occupied
shop.Occupied:with_namespace(reports).day = 1
local Days = key:image{'buyer', 'day'}
shop:with_fields_in(reports).Days = Days
return shop.Occupied:with_namespace(reports)
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(column_names(&display(&model, "demo/model.lua")), ["day"]);
    assert!(
        !report["names"].as_array().unwrap().iter().any(|row| {
            row[0] == "shop" && row[1] == "Days"
                || row[0] == "reports"
                    && row[1].as_str().and_then(|key| key.split('\0').next()) == Some("buyer")
        }),
        "{report}"
    );
    assert_eq!(
        messages(&report),
        ["duplicate export reports.day"],
        "{report}"
    );
}

fn messages(report: &Value) -> Vec<&str> {
    let mut messages: Vec<_> = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|error| error["message"].as_str().unwrap())
        .collect();
    messages.sort_unstable();
    messages.dedup();
    messages
}

#[test]
fn image_projection_names_and_qualified_local_writes_have_exact_diagnostics() {
    for (expression, expected) in [
        (
            "key:image{'buyer'}",
            "image expects 2 projection names, got 1",
        ),
        (
            "key:image{'buyer', 'buyer'}",
            "duplicate image projection name buyer",
        ),
        (
            "key:image{'buyer', '2day'}",
            "image projection name must be an identifier",
        ),
        (
            "key:image{[2]='day'}",
            "image projection names must be a list",
        ),
    ] {
        let source = format!("{SETUP}local D={expression}\nreturn true\n");
        let model = Model::new(&[("demo/model.lua", &source)]);
        let report = model.rebuild();
        assert_eq!(messages(&report), [expected], "{report}");
        assert_eq!(report["errors"][0]["line"], 12, "{report}");
    }
    let source = format!(
        "{SETUP}{}",
        r#"
local Days = key:image{'buyer', 'day'}
Days.day = 1
Days:with_namespace(reports).other = 2
shop.Days = Days:with_namespace(reports)
return Days:with_namespace(reports)
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    let found = messages(&report);
    assert_eq!(found.len(), 3, "{report}");
    assert_eq!(found[0], "cannot export a qualified local dimension", "{report}");
    assert_eq!(found[2], "duplicate prepared field day", "{report}");
    // The refusal names the local set by what it is and where it was built
    // (the image on the line above the write), and how to write the field.
    let built = report["errors"]
        .as_array()
        .unwrap()
        .iter()
        .find(|error| error["message"] == found[1])
        .map(|error| error["line"].as_u64().unwrap() - 2)
        .unwrap();
    assert!(found[1].starts_with("cannot prepare a field through a qualified local dimension"), "{report}");
    for part in ["image".to_owned(), format!("line {built}"), "not published".to_owned(), "without with_namespace".to_owned()] {
        assert!(found[1].contains(&part), "{part}: {report}");
    }
    assert_eq!(column_names(&display(&model, "demo/model.lua")), ["id"]);
}

#[test]
fn image_projections_and_imports_use_the_same_ambiguity_rule() {
    // The image of a string key holds strings, never integers: the
    // imported metric cannot apply and the local role is the one function.
    let source = format!(
        "{SETUP}{}",
        r#"
local broad = tq.namespace('broad')
tq.Integer:with_namespace(broad).address = 23
tq.use(broad)
local addresses = Order.customer:image{'address'}
local published = Order.customer:image()
shop.Addresses = published
shop.Addresses:with_namespace(reports).visible = 42
tq.use(reports)
local from_local = addresses.address
addresses.local_read = from_local:lower()
return addresses
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["address", "local_read", "visible"]
    );

    let equal = source.replace(
        "shop.Addresses:with_namespace(reports).visible = 42",
        "shop.Addresses:with_namespace(reports).address = 42",
    );
    let model = Model::new(&[("demo/model.lua", &equal)]);
    let report = model.rebuild();
    assert_eq!(messages(&report), ["ambiguous metric address"], "{report}");

    // An imported metric on every string applies to the facts of the image
    // too. The local role is narrower and covers the image, yet neither
    // gives it priority: the read and the display are ambiguous.
    let wide = source.replace("tq.Integer:with_namespace(broad)", "tq.String:with_namespace(broad)");
    let report = Model::new(&[("demo/model.lua", &wide)]).rebuild();
    let found = messages(&report);
    assert!(!found.is_empty(), "{report}");
    assert!(
        found.iter().all(|message| *message == "ambiguous metric address"),
        "{report}"
    );
    let hidden = wide.replace("tq.use(broad)", "tq.use(broad, {hide={'address'}})");
    let report = Model::new(&[("demo/model.lua", &hidden)]).rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
}

#[test]
fn exported_image_forbids_base_declarations_at_its_creation_site() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Sales = key:image{'buyer', 'day'}
shop.Sales = Sales
shop.Sales:declare('impossible', tq.Number)
shop.Subset = tq.dimension(shop.Sales)
shop.Sales.total = 5
return shop.Sales:with_namespace(shop:only{'buyer','day','total'})
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(
        messages(&report),
        [
            "declare requires a declared base dimension",
            "dimension parent must be a built-in or declared base dimension",
        ],
        "{report}"
    );
    for error in report["errors"].as_array().unwrap() {
        assert_eq!(error["related"][0]["line"], 13, "{error}");
    }
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "total"]
    );
}

#[test]
fn local_root_defers_formula_reads_and_method_calls_until_its_export() {
    let source = r#"

local shop = tq.namespace('shop')
tq.set_default_namespace(shop)
tq.use(shop)
local D = tq.dimension{key=tq.Integer}
D.amount = 7
D.total = D.amount + 1
local F = D:filter(true)
shop.Item = D
return F
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["amount", "total"]
    );

    let no_export = source.replace("shop.Item = D\n", "");
    let model = Model::new(&[("demo/model.lua", &no_export)]);
    let report = model.rebuild();
    assert_eq!(
        messages(&report),
        ["local dimension must be exported before its references can be resolved",],
        "{report}"
    );
}

#[test]
fn image_sql_deduplicates_rows_and_keeps_tuple_null_components() {
    let source = r#"

local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local key = tq.tuple{buyer = Deal.buyer, country = Deal.country}
local Days = key:image()
Days.orders = 2
Days.total = Days.orders + 3
return Days
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([
            {"id":1,"buyer":"B","country":"FR"},
            {"id":2,"buyer":"B","country":"FR"},
            {"id":3,"buyer":"B"},
            {"id":4,"buyer":"","country":"US"},
            {"id":5}
        ]))],
        "queries":[{"name":"local image","sql":query["sql"],"parameters":query["parameters"],
            "expected":[
                {"buyer":"B","country":"FR","orders":2,"total":5},
                {"buyer":"B","country":null,"orders":2,"total":5},
                {"buyer":"","country":"US","orders":2,"total":5},
                {"buyer":null,"country":null,"orders":2,"total":5}
            ]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn tuple_image_projects_grouped_leaves_over_tagged_source_parts() {
    let conformance: Value = serde_json::from_str(include_str!(
        "../../../spec/snowflake_conformance/cases.json"
    ))
    .unwrap();
    for (name, source) in [
        (
            "16_product_key_image",
            include_str!("../../../spec/snowflake_conformance/models/16_product_key_image.lua"),
        ),
        (
            "21b_variant_tuple_int_vs_double",
            include_str!(
                "../../../spec/snowflake_conformance/models/21b_variant_tuple_int_vs_double.lua"
            ),
        ),
    ] {
        let model = Model::new(&[
            ("demo/model.lua", source),
            (
                "support.lua",
                include_str!("../../../spec/snowflake_conformance/support.lua"),
            ),
        ]);
        assert_errors(&model.rebuild(), &[]);
        let query = aggregate_sql(&model, "demo/model.lua");
        sql_execution::validate_grouped_projections(query["sql"].as_str().unwrap());
        let mut expected = conformance[name]["rows"].clone();
        if name == "21b_variant_tuple_int_vs_double" {
            // Snowflake's transport sends exact large numbers as strings.
            for row in expected.as_array_mut().unwrap() {
                if let Some(integer) = row[2].as_str() {
                    row[2] = json!(integer.parse::<i64>().unwrap());
                }
            }
        }
        assert_eq!(
            sql_execution::check(
                &json!({
                    "tables": [],
                    "queries": [{"name": name, "sql": query["sql"],
                        "parameters": query["parameters"], "expected": expected}]
                }),
                false
            ),
            1
        );
    }
}

#[test]
fn narrowed_image_roles_and_product_fields_are_sql_scalars() {
    let source =
        include_str!("../../../spec/snowflake_conformance/models/44_narrowed_union_scalars.lua");
    let model = Model::new(&[("demo/model.lua", source)]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    let shape = sql_execution::profile(sql);
    assert!(
        shape.occurrences("function:TRIM") > 0 && shape.occurrences("function:GET") == 0,
        "{sql}"
    );
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [],
                "queries": [{
                    "name": "narrowed image roles and product fields",
                    "sql": sql, "parameters": query["parameters"],
                    "expected": [[7, null, "first", "ALPHA!"], [null, 9, "second", null]]
                }]
            }),
            false
        ),
        1
    );
}

#[test]
fn scalar_image_sql_drops_null_and_keeps_empty_string() {
    let source = r#"
local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local People = Deal.buyer:image{'address'}
People.is_a = People.address:eq('A')
return People
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["address", "is_a"]
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([
            {"id":1,"buyer":"A"}, {"id":2,"buyer":"A"}, {"id":3,"buyer":""}, {"id":4}
        ]))],
        "queries":[{"name":"scalar image","sql":query["sql"],"parameters":query["parameters"],
            "expected":[{"address":"A","is_a":true},{"address":"","is_a":false}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn chained_filter_image_hover_selects_the_final_saved_cell() {
    let source = format!(
        "{SETUP}{}",
        r#"
local I = Order:filter(Order.purchase_day:is_not()).customer:image()
I.orders = 2
local used = I.orders
return I
"#
    );
    let file = "demo/model.lua";
    let model = Model::new(&[(file, &source)]);
    assert_errors(&model.rebuild(), &[]);
    let hover = image_editor_request(&model, file, &source, "textDocument/hover", "I.orders", 4);
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|s| s.contains("Number")),
        "{hover}"
    );
}

#[test]
fn local_image_completion_and_hover_resolve_prepared_fields() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Key = tq.tuple{buyer=Order.customer, day=Order.purchase_day}
local Days = Key:image()
Days.orders = 2
local used = Days.orders
return Days
"#
    );
    let file = "demo/model.lua";
    let model = Model::new(&[(file, &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let editor = |method: &str, needle: &str| {
        let offset = source.find(needle).unwrap() + needle.len();
        let head = &source[..offset];
        model.rpc(method, json!({
            "textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(file))},
            "position":{"line":head.matches('\n').count(),"character":head.rsplit('\n').next().unwrap().len()}
        }))
    };
    let completion = editor("textDocument/completion", "local used = Days.");
    let labels: Vec<_> = completion["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["buyer", "day", "id", "orders"], "{completion}");
    let hover = editor("textDocument/hover", "local used = Days.ord");
    assert!(
        hover["contents"]["value"]
            .as_str()
            .is_some_and(|value| value.contains("`Number`")),
        "{hover}"
    );
}

fn image_editor_request(
    model: &Model,
    file: &str,
    source: &str,
    method: &str,
    token: &str,
    inside: usize,
) -> Value {
    let offset = source.find(token).unwrap() + inside;
    let head = &source[..offset];
    model.rpc(
        method,
        json!({
            "textDocument":{"uri":typeql_lsp::platform::file_uri(&model.0.join(file))},
            "position":{
                "line":head.matches('\n').count(),
                "character":head.rsplit('\n').next().unwrap().len()
            }
        }),
    )
}

#[test]
fn factory_image_editor_requests_without_a_unique_instance_are_unavailable() {
    let source = format!(
        "{SETUP}{}",
        r#"
local function image(key)
    local Rows = key:image{'value'}
    Rows.total = 1
    local value = Rows.value
    return Rows
end
shop:with_fields_in(reports).Customers = image(Order.customer)
shop:with_fields_in(reports).Days = image(Order.purchase_day)
return shop.Customers
"#
    );
    let file = "demo/model.lua";
    let model = Model::new(&[(file, &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");

    let request =
        |method, token, inside| image_editor_request(&model, file, &source, method, token, inside);
    assert_eq!(request("textDocument/hover", "Rows = key", 1), Value::Null);
    assert_eq!(request("textDocument/hover", "Rows.total", 7), Value::Null);
    assert_eq!(
        request("textDocument/definition", "Rows.total", 7),
        Value::Null
    );
    assert_eq!(
        request("textDocument/definition", "Rows.value", 7),
        Value::Null
    );
    assert_eq!(
        request("textDocument/completion", "Rows.value", "Rows.".len()),
        json!({"isIncomplete":false,"items":[]})
    );
}

#[test]
fn prepared_export_editor_resolves_its_receiver_and_published_target() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Days = key:image{'buyer', 'day'}
shop:with_fields_in(reports).Days = Days
return shop.Days
"#
    );
    let file = "demo/model.lua";
    let model = Model::new(&[(file, &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");

    let export = "shop:with_fields_in(reports).Days";
    let receiver = image_editor_request(&model, file, &source, "textDocument/hover", export, 2);
    let first = source[..source.find("shop.Order =").unwrap()].lines().count() + 1;
    let uri = typeql_lsp::platform::file_uri(&model.0.join(file));
    assert_eq!(
        receiver["contents"]["value"],
        format!(
            "**namespace:** `shop`\n\n**Объявления в файлах**\n\n- [`{file}:{first}`]({uri}#L{first})"
        )
    );
    let target_offset = export.len() - 2;
    let target = image_editor_request(
        &model,
        file,
        &source,
        "textDocument/hover",
        export,
        target_offset,
    );
    assert!(
        target["contents"]["value"]
            .as_str()
            .is_some_and(
                |value| value.starts_with("**dimension:**") && value.contains("Declared at")
            ),
        "{target}"
    );
    let definition = image_editor_request(
        &model,
        file,
        &source,
        "textDocument/definition",
        export,
        target_offset,
    );
    let declaration_line = source[..source.find(export).unwrap()].matches('\n').count();
    assert_eq!(definition["range"]["start"]["line"], declaration_line);
}

#[test]
fn saved_local_image_returns_keep_their_fields_until_the_caller_exports_them() {
    let producer = format!(
        "{SETUP}{}",
        r#"
local function days()
local Days = key:image{'buyer', 'day'}
Days.orders = 2
return Days
end
tq.namespace('fixture_images').days=days
return days()
"#
    );
    let consumer = r#"

local consumer = tq.namespace('consumer')
local report = tq.namespace('caller_report')
tq.set_default_namespace(report)
local Days = tq.use('fixture_images').days()
Days.total = Days.orders + 3
consumer.Days = Days
return consumer.Days:with_namespace(report)
"#;
    let model = Model::new(&[
        ("demo/model.lua", consumer),
        ("demo/producer.lua", &producer),
    ]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders", "total"]
    );
    assert_eq!(
        column_names(&display(&model, "demo/producer.lua")),
        ["buyer", "day", "orders"]
    );
    let rebuilt = model.save("demo/model.lua", &consumer.replace(" + 3", " + 4"));
    assert_eq!(rebuilt["errors"], json!([]), "{rebuilt}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders", "total"]
    );
}

#[test]
fn named_products_prepare_and_export_roles_through_the_same_descriptor() {
    let source = format!(
        "{SETUP}{}",
        r#"
local Grid = tq.product{buyer=tq.String, day=tq.Integer}
Grid.orders = 2
Grid.total = Grid.orders + 3
shop:with_fields_in(reports).Grid = Grid
shop.Alias = shop.Grid
return Grid
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders", "total"]
    );
    let qualified = model.save(
        "demo/model.lua",
        &source.replace("return Grid", "return shop.Alias:with_namespace(reports)"),
    );
    assert_eq!(qualified["errors"], json!([]), "{qualified}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "day", "orders", "total"]
    );
}

#[test]
fn positional_image_uses_the_tuple_arity_through_a_published_metric() {
    let source = format!(
        "{SETUP}{}",
        r#"
Order.lookup_key=tq.tuple(Order.customer, Order.purchase_day, Order.customer)
local Days = Order.lookup_key:image{'buyer', 'day', 'customer'}
return Days
"#
    );
    let model = Model::new(&[("demo/model.lua", &source)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(
        column_names(&display(&model, "demo/model.lua")),
        ["buyer", "customer", "day"]
    );
}

#[test]
fn sales_counts_original_facts_when_all_amounts_are_null() {
    let source = r#"

local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local key = tq.tuple(Deal.buyer, Deal.country)
local Sales = key:image{'buyer', 'country'}
Sales.orders = Deal:count{by = key}
Sales.total = Deal.amount:sum{by = key}
return Sales
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([
            {"id":1,"buyer":"B","country":"FR"},
            {"id":2,"buyer":"B","country":"FR"},
            {"id":3,"buyer":"B"}
        ]))],
        "queries":[{"name":"Sales","sql":query["sql"],"parameters":query["parameters"],
            "expected":[
                {"buyer":"B","country":"FR","orders":2,"total":null},
                {"buyer":"B","country":null,"orders":1,"total":null}
            ]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn factory_preserves_actual_all_and_unit_keys_at_each_level() {
    let source = r#"

local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local report = tq.use('probe_cube').build
local Rows = report(Deal, tq.namespace('metric_sql'), function(input)
  return {buyer=input:case{{input.id.key[1]:eq(3),tq.unit},default=input.buyer}}
end, {'buyer'}, {{},{'buyer'}}, {
  orders=function(input,key) return input:count{by=key} end,
  mean=function(input,key) return input.amount:avg{by=key} end,
  distinct=function(input,key) return input.amount:uniq{by=key} end,
})
Rows.is_text=Rows.buyer:eq('all')
return Rows
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([
            {"id":1,"buyer":"all","amount":8},
            {"id":2,"buyer":"all","amount":8},
            {"id":3,"amount":2},
            {"id":4,"amount":100}
        ]))],
        "queries":[{"name":"typed levels","sql":query["sql"],"parameters":query["parameters"],
            "expected":[
                {"buyer":"all","level":"buyer","orders":2,"mean":8,"distinct":1,"is_text":true},
                {"buyer":"all","level":"buyer","orders":1,"mean":2,"distinct":1,"is_text":false},
                {"buyer":"all","level":"","orders":3,"mean":6,"distinct":2,"is_text":false}
            ]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn scalar_image_without_fields_displays_each_system_id_once() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            "local Deal=tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql')); return Deal.buyer:image()",
        ),
        ("demo/deals.lua", DEALS),
    ]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    assert_eq!(column_names(&display(&model, "demo/model.lua")), ["id"]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([
            {"id":1,"buyer":"A"}, {"id":2,"buyer":"A"}, {"id":3,"buyer":""}, {"id":4}
        ]))],
        "queries":[{"name":"unlabelled scalar image","sql":query["sql"],"parameters":query["parameters"],
            "expected":[{"id":r#"{"type":"String","key":["A"]}"#},{"id":r#"{"type":"String","key":[""]}"#}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn scalar_image_explicit_report_preserves_empty_and_null_labels() {
    let source = r#"
local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local Buyers = Deal.buyer:image{'address'}

local shop = tq.namespace('display_shop')
local printed = tq.namespace('printed')
shop:with_fields_in(printed).Buyers = Buyers
local view=shop.Buyers:with_namespace(printed)
local out=shop.Buyers:with_namespace(tq.file_namespace('labels'))
out.caption=view:case{{view.address:eq('A'),''}}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    let report = model.rebuild();
    assert_eq!(report["errors"], json!([]), "{report}");
    assert_eq!(column_names(&display(&model, "demo/model.lua")), ["caption"]);
    assert!(!report["names"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| { row[1].as_str().and_then(|key| key.split('\0').next()) == Some("_value") }));
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([{"id":1,"buyer":"A"},{"id":2,"buyer":"A"},
                                   {"id":3,"buyer":"B"},{"id":4}]))],
        "queries":[{"name":"nullable display label","sql":query["sql"],
                    "parameters":query["parameters"],
                    "expected":[{"caption":""},{"caption":null}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn removed_display_setting_is_rejected_on_every_receiver() {
    let source = r#"

local ns = tq.use('shop')
ns.Item = tq.dimension{key=tq.Integer}
local Item = ns.Item
Item._value = 'label'
local Same = Item | Item
Same:with_namespace(ns)._value = 'other label'
Same._value = 'another label'
Item:with_namespace(ns):declare('_value', tq.String)
Item:with_namespace(ns).shown = Item._value
return true
"#;
    let model = Model::new(&[("demo/model.lua", source)]);
    let report = model.rebuild();
    assert_eq!(
        messages(&report),
        ["_value has been removed. Select id or an explicit metric in the report"]
    );
    let mut lines: Vec<_> = report["errors"].as_array().unwrap().iter()
        .map(|error| error["line"].as_u64().unwrap()).collect();
    lines.sort_unstable();
    assert_eq!(lines, [6, 8, 9, 10, 11], "{report}");
}

#[test]
fn display_of_a_tuple_defaults_to_json_and_allows_an_explicit_scalar_formula() {
    let source = r#"

local Deal = tq.namespace('metric_sql').Deal:with_namespace(tq.namespace('metric_sql'))
local BuyerCountry = tq.product{buyer=tq.String|nil,country=tq.String|nil}
local out = Deal:with_namespace(tq.namespace('out'))
out.pair = tq.tuple{buyer=Deal.buyer,country=Deal.country}
return out
"#;
    let model = Model::new(&[("demo/model.lua", source), ("demo/deals.lua", DEALS)]);
    assert_eq!(model.rebuild()["errors"], json!([]));
    let raw = model.command(&["sql", "demo/model.lua"]);
    assert!(
        raw.status.success(),
        "{}",
        String::from_utf8_lossy(&raw.stderr)
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables":[deal_table(json!([{"id":1,"buyer":"A","country":"FR"},{"id":2,"buyer":"B"}]))],
                "queries":[{"name":"JSON tuple display","sql":query["sql"],"parameters":query["parameters"],
                    "expected":[{"pair":"{\"buyer\":\"A\",\"country\":\"FR\"}"},{"pair":"{\"buyer\":\"B\",\"country\":null}"}]}]
            }),
            false
        ),
        1
    );
    let configured = source.replace(
        "out.pair = tq.tuple{buyer=Deal.buyer,country=Deal.country}",
        "out.pair = Deal.buyer .. ':' .. Deal.country",
    );
    assert_eq!(
        model.save("demo/model.lua", &configured)["errors"],
        json!([])
    );
    let query = aggregate_sql(&model, "demo/model.lua");
    let fixture = json!({
        "tables":[deal_table(json!([{"id":1,"buyer":"A","country":"FR"},{"id":2,"buyer":"B"}]))],
        "queries":[{"name":"scalar label for a tuple","sql":query["sql"],"parameters":query["parameters"],
                    "expected":[{"pair":"A:FR"},{"pair":null}]}]
    });
    assert_eq!(sql_execution::check(&fixture, false), 1);
}

#[test]
fn cube_levels_with_the_same_observations_share_grouping_sets() {
    let name = "probe_g02_cube_2axes";
    let model = Model::new(&[
        (
            "demo/model.lua",
            include_str!("../../../spec/snowflake_conformance/models/probe_g02_cube_2axes.lua"),
        ),
        (
            "probe_rows.lua",
            include_str!("../../../spec/snowflake_conformance/probe_rows.lua"),
        ),
    ]);
    assert_errors(&model.rebuild(), &[]);
    let query = aggregate_sql(&model, "demo/model.lua");
    let sql = query["sql"].as_str().unwrap();
    assert_eq!(
        sql_execution::profile(sql).occurrences("clause:grouping_sets"),
        1,
        "{sql}"
    );
    sql_execution::validate_grouped_projections(sql);
    let manifest: Value = serde_json::from_str(include_str!(
        "../../../spec/snowflake_conformance/cases.json"
    ))
    .unwrap();
    let columns = manifest[name]["columns"].as_array().unwrap();
    let rows = manifest[name]["rows"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            columns
                .iter()
                .zip(row.as_array().unwrap())
                .map(|(name, value)| (name.as_str().unwrap().to_owned(), value.clone()))
                .collect::<serde_json::Map<String, Value>>()
        })
        .collect::<Vec<_>>();
    assert_eq!(
        sql_execution::check(
            &json!({
                "tables": [], "queries": [{"name":name,"sql":sql,"parameters":query["parameters"],"expected":rows}]
            }),
            false
        ),
        1
    );
}
