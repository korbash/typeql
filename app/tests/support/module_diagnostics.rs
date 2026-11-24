//! Module graph diagnostics: inherited errors keep their names, one cause is
//! reported once at its origin, and user-facing messages name the places.
use super::*;

/// Every diagnostic as `file:line: message`, with the file relative to the model.
fn sites(model: &Model, report: &Value) -> Vec<String> {
    report["errors"]
        .as_array()
        .expect("diagnostic array")
        .iter()
        .map(|error| {
            let path = std::path::Path::new(error["path"].as_str().unwrap());
            let path = path.strip_prefix(&model.0).unwrap_or(path);
            format!(
                "{}:{}: {}",
                path.display(),
                error["line"],
                error["message"].as_str().unwrap()
            )
        })
        .collect()
}

#[test]
fn metric_on_an_erroneous_domain_is_published_with_the_original_cause() {
    let model = Model::new(&[
        (
            "demo/model.lua",
            r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
local Bad = Item:filter(Item.missing)
Bad:with_namespace(shop).score = Item.amount
return require('demo.reader')
"#,
        ),
        (
            "demo/reader.lua",
            r#"local tq = require('typeql')
local shop = tq.use('shop')
return shop.Item:filter(shop.Item.score:defined())
"#,
        ),
    ]);
    let report = model.rebuild();
    assert_eq!(
        sites(&model, &report),
        [
            "demo/model.lua:6: no metric missing",
            "demo/reader.lua:3: no metric missing",
        ],
        "{report}"
    );
    metric(&report, "shop", "score");
}

/// A metric published on a domain that failed in the same file keeps its name
/// and gives no diagnostic of its own; every reader, in the same file or in
/// other modules, with or without an import, inherits the original cause.
#[test]
fn readers_of_a_metric_on_a_failed_domain_get_the_original_cause() {
    let provider = r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
local Bad = Item:filter(Item.missing)
Bad:with_namespace(shop).score = Item.amount
local Scored = Item:filter(Item:with_namespace(shop).score:defined())
shop.Scored = Scored
return Scored
"#;
    let imported = r#"local tq = require('typeql')
require('demo.shop')
local shop = tq.use('shop')
return shop.Item:filter(shop.Item.score:gt(1))
"#;
    let viewed = r#"local tq = require('typeql')
require('demo.shop')
local shop = tq.namespace('shop')
return shop.Item:filter(shop.Item:with_namespace(shop).score:defined())
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            "require('demo.shop')\nrequire('demo.imported')\nreturn require('demo.viewed')\n",
        ),
        ("demo/shop.lua", provider),
        ("demo/imported.lua", imported),
        ("demo/viewed.lua", viewed),
    ]);
    let compile = |model: &Model, path: &str| {
        model.rpc_reply(
            "typeql/explorer",
            json!({"args":["--compile",json!({
                "selector":{"path":model.0.join(path)}
            }).to_string()]}),
        )
    };
    let expected = [
        "demo/imported.lua:4: no metric missing",
        "demo/shop.lua:6: no metric missing",
        "demo/viewed.lua:4: no metric missing",
    ];
    let mut report = model.rebuild();
    for round in ["cold", "warm"] {
        let mut actual = sites(&model, &report);
        actual.sort();
        assert_eq!(actual, expected, "{round}: {report}");
        metric(&report, "shop", "score");
        for path in ["demo/shop.lua", "demo/imported.lua", "demo/viewed.lua"] {
            assert_eq!(
                compile(&model, path)["error"]["message"],
                // The display read stage prefixes its failures with "SQL: ".
                "SQL: no metric missing",
                "{round} {path}"
            );
        }
        // Editing a reader rebuilds it against the retained failed name.
        report = model.save("demo/viewed.lua", &format!("{viewed}\n"));
    }
}

#[test]
fn one_cause_is_reported_once_at_its_origin() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
shop.Other = tq.dimension()
local Item = shop.Item:with_namespace(shop)
local Other = shop.Other:with_namespace(shop)
Item:declare('amount', tq.Integer)
Other:declare('flag', tq.Bool)
local k = tq.tuple{a = Item.amount}
local img = k:image()
local f = Item:filter(k:defined())
shop.K = img
local x = Item:filter(Other.flag)
shop.E = x
local y = x:filter(Item.amount:gt(1))
return f
"#,
    )]);
    assert_eq!(
        sites(&model, &model.rebuild()),
        [
            "demo/model.lua:9: tq.tuple expects at least two values",
            "demo/model.lua:13: filter predicate on Other is not applicable to receiver domain Item",
        ]
    );
}

const ITEMS: &str = r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
local Item = shop.Item:with_namespace(shop)
Item:declare('id', tq.Integer, {inverse = true})
local raw = tq.file_namespace('raw')
raw.Item = tq.dimension()
local rows = raw.Item:with_namespace(raw)
rows:declare('id', tq.Integer)
local items = rows:materialized_as{database = 'fixture', TABLE = 'items'}
Item:from(items, function(read)
  local out = read:with_namespace(tq.file_namespace('item_out'))
  out.id = read:with_namespace(items.columns).id
  return out
end, {identity = 'id'})
shop.Order = tq.dimension()
local Order = shop.Order:with_namespace(shop)
Order:declare('id', tq.Integer, {inverse = true})
Order:declare('item', shop.Item | nil)
raw.Order = tq.dimension()
local physical = raw.Order:with_namespace(raw)
physical:declare('id', tq.Integer)
physical:declare('item_id', tq.Integer)
local orders = physical:materialized_as{database = 'fixture', table = 'orders'}
Order:from({orders = orders, items = items}, function(read)
  local columns = read.orders:with_namespace(orders.columns)
  local out = read.orders:with_namespace(tq.file_namespace('order_out'))
  out.id = columns.id
  out.item = Item.id:inverse(columns.item_id)
  return out
end, {identity = 'id'})
return Order
"#;

#[test]
fn recovery_over_a_failing_source_carries_the_original_cause_to_other_modules() {
    let reader = r#"local tq = require('typeql')
require('demo.items')
local shop = tq.use('shop')
local v = shop.Order:with_namespace(tq.file_namespace('view'))
v.id = shop.Order.id
return v
"#;
    let compile = |model: &Model| {
        model.rpc_reply(
            "typeql/explorer",
            json!({"args":["--compile",json!({
                "selector":{"path":model.0.join("demo/model.lua")}
            }).to_string()]}),
        )
    };
    let working = Model::new(&[
        ("demo/model.lua", reader),
        ("demo/items.lua", &ITEMS.replace("TABLE", "table")),
    ]);
    assert_eq!(sites(&working, &working.rebuild()), Vec::<String>::new());
    assert!(compile(&working)["result"]["sql"].is_string());

    let failing = Model::new(&[
        ("demo/model.lua", reader),
        ("demo/items.lua", &ITEMS.replace("TABLE", "tabel")),
    ]);
    let report = failing.rebuild();
    assert_eq!(
        sites(&failing, &report),
        ["demo/items.lua:10: unknown materialized_as option tabel"],
        "{report}"
    );
    assert_eq!(
        compile(&failing)["error"]["message"],
        "unknown materialized_as option tabel"
    );
}

#[test]
fn second_default_namespace_names_the_first_call() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"local tq = require('typeql')
local shop = tq.namespace('shop')
tq.set_default_namespace(shop)
tq.set_default_namespace(tq.namespace('other'))
return tq.Unit
"#,
    )]);
    assert_eq!(
        sites(&model, &model.rebuild()),
        ["demo/model.lua:4: the default namespace of demo/model.lua is already set at line 3; tq.set_default_namespace is called once per file"]
    );
}

#[test]
fn use_options_name_only_existing_metrics() {
    let provider = r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
Item:declare('name', tq.String)
return Item
"#;
    // §7.3: options act only on metrics, so an object-only name is no metric.
    for (options, expected) in [
        (
            "only = {'amount', 'missing'}",
            "tq.use option only: no metric missing in namespace shop",
        ),
        (
            "hide = {'missing'}",
            "tq.use option hide: no metric missing in namespace shop",
        ),
        (
            "rename = {missing = 'other'}",
            "tq.use option rename: no metric missing in namespace shop",
        ),
        (
            "only = {'Item', 'amount'}",
            "tq.use option only: no metric Item in namespace shop",
        ),
        (
            "hide = {'Item'}",
            "tq.use option hide: no metric Item in namespace shop",
        ),
        (
            "rename = {Item = 'Thing'}",
            "tq.use option rename: no metric Item in namespace shop",
        ),
    ] {
        let source = format!(
            "local tq = require('typeql')\nrequire('demo.provider')\nlocal shop = tq.use('shop', {{{options}}})\nreturn shop.Item\n"
        );
        let model = Model::new(&[("demo/model.lua", &source), ("demo/provider.lua", provider)]);
        assert_eq!(
            sites(&model, &model.rebuild()),
            [format!("demo/model.lua:3: {expected}")],
            "{options}"
        );
    }
    let source = "local tq = require('typeql')\nrequire('demo.provider')\nlocal shop = tq.use('shop', {only = {'amount', 'name'}, hide = {'name'}, rename = {amount = 'total'}, prefix = 'p_'})\nreturn shop.Item\n";
    let model = Model::new(&[("demo/model.lua", source), ("demo/provider.lua", provider)]);
    assert_eq!(sites(&model, &model.rebuild()), Vec::<String>::new());
    // Declaring the name in the namespace repairs the import without editing it.
    let source = "local tq = require('typeql')\nrequire('demo.provider')\nlocal shop = tq.use('shop', {hide = {'missing'}})\nreturn shop.Item\n";
    let model = Model::new(&[("demo/model.lua", source), ("demo/provider.lua", provider)]);
    assert_eq!(
        sites(&model, &model.rebuild()),
        ["demo/model.lua:3: tq.use option hide: no metric missing in namespace shop"]
    );
    let repaired = model.save(
        "demo/provider.lua",
        &provider.replace(
            "return Item",
            "Item:declare('missing', tq.Bool)\nreturn Item",
        ),
    );
    assert_eq!(sites(&model, &repaired), Vec::<String>::new());
}

/// Namespace views share the `tq.use` option rule (§7.3): a view used by
/// `tq.use` or `include` names metrics only, never object-only names.
#[test]
fn namespace_view_options_name_only_existing_metrics() {
    let provider = r#"local tq = require('typeql')
local shop = tq.namespace('shop')
shop.Item = tq.dimension()
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
Item:declare('name', tq.String)
return Item
"#;
    for (view, expected) in [
        ("only{'Item', 'amount'}", "only: no metric Item"),
        ("hide{'Item'}", "hide: no metric Item"),
        ("rename{Item = 'Thing'}", "rename: no metric Item"),
        ("only{'amount'}", ""),
        ("hide{'name'}", ""),
        ("rename{amount = 'total'}", ""),
    ] {
        for (consumer, operation) in [
            ("tq.use(view)", "tq.use"),
            ("tq.namespace('public'):include(view)", "include"),
        ] {
            let source = format!(
                "local tq = require('typeql')\nrequire('demo.provider')\nlocal view = tq.namespace('shop'):{view}\n{consumer}\nreturn tq.namespace('shop').Item\n"
            );
            let model = Model::new(&[("demo/model.lua", &source), ("demo/provider.lua", provider)]);
            let expected = if expected.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "demo/model.lua:4: {operation} option {expected} in namespace shop"
                )]
            };
            assert_eq!(
                sites(&model, &model.rebuild()),
                expected,
                "{view} {consumer}"
            );
        }
    }
}
