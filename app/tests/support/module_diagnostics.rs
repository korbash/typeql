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
            r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
local Bad = Item:filter(Item.missing)
Bad:with_namespace(shop).score = Item.amount
return shop.Item:filter(Item.score:defined())
"#,
        ),
        (
            "demo/reader.lua",
            r#"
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
    let provider = r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer)
local Bad = Item:filter(Item.missing)
Bad:with_namespace(shop).score = Item.amount
local Scored = Item:filter(Item:with_namespace(shop).score:defined())
shop.Scored = Scored
return Scored
"#;
    let imported = r#"

local shop = tq.use('shop')
return shop.Item:filter(shop.Item.score:gt(1))
"#;
    let viewed = r#"

local shop = tq.namespace('shop')
return shop.Item:filter(shop.Item:with_namespace(shop).score:defined())
"#;
    let model = Model::new(&[
        (
            "demo/model.lua",
            "\n\nreturn true\n",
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
                // The original declaration cause is preserved by display reads.
                "no metric missing",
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
        r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
shop.Other = tq.dimension{key=tq.Integer}
local Item = shop.Item:with_namespace(shop)
local Other = shop.Other:with_namespace(shop)
Item:declare('amount', tq.Integer)
Other:declare('flag', tq.Bool)
local k = tq.tuple(Item.amount)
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
            "demo/model.lua:13: filter predicate on shop.Other is not applicable to receiver domain shop.Item",
        ]
    );
}

/// The operands of one operation are read on one set. Two selections of one
/// dimension have one type, so the refusal names the sets themselves: a
/// published one by its name, a local one by what it selects from, and two
/// sets are never called by one description.
#[test]
fn operands_on_different_selections_of_one_dimension_are_named_apart() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
local Item = shop.Item:with_namespace(shop)
Item:declare('amount', tq.Integer | nil)
Item:declare('bonus', tq.Integer | nil)
Item.rich = Item.amount:gt(1)
local Big = shop.Item:filter(Item.rich)
shop.Paid = Big:filter(Item.bonus:gt(0))
local big = Big:with_namespace(shop)
local paid = shop.Paid:with_namespace(shop)
local a = big.amount:coalesce(paid.bonus)
local Cheap = shop.Item:filter(Item.amount:lt(1))
local Free = shop.Item:filter(Item.bonus:lt(1))
local b = Cheap:with_namespace(shop).amount + Free:with_namespace(shop).bonus
return true
"#,
    )]);
    let report = model.rebuild();
    let found = sites(&model, &report);
    assert_eq!(found.len(), 2, "{report}");
    let sets = |message: &str, line: &str| -> (String, String) {
        assert!(message.starts_with(line), "{message}");
        let (operand, rest) = message
            .split_once(" operand on ")
            .and_then(|(_, rest)| rest.split_once(" is not applicable to receiver domain "))
            .unwrap_or_else(|| panic!("{message}"));
        let receiver = rest.split(';').next().unwrap();
        (operand.to_owned(), receiver.to_owned())
    };
    let (operand, receiver) = sets(&found[0], "demo/model.lua:12: coalesce");
    assert!(operand.contains("shop.Paid"), "{report}");
    assert!(receiver.contains("shop.Item") && receiver.contains("rich"), "{report}");
    assert_ne!(operand, receiver, "{report}");
    // Neither of the two local selections has a name of its own.
    let (operand, receiver) = sets(&found[1], "demo/model.lua:15: +");
    assert!(operand.contains("shop.Item") && receiver.contains("shop.Item"), "{report}");
    assert_ne!(operand, receiver, "{report}");
}

const ITEMS: &str = r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
local Item = shop.Item:with_namespace(shop)

local tables = tq.namespace('item_tables')
local items = shop.Item:materialized_as{database = 'fixture', TABLE = 'items'}
items.ID = Item.id.key[1]
tables.ITEMS = items
Item:require_storage{from={tables.ITEMS}}
shop.Order = tq.dimension{key=tq.Integer}
local Order = shop.Order:with_namespace(shop)

Order:declare('item', shop.Item | nil)
local orders = shop.Order:materialized_as{database = 'fixture', table = 'orders'}
orders.ID = Order.id.key[1]
orders.ITEM_ID = Order.item:with_namespace(shop).id.key[1]
tables.ORDERS = orders
Order:require_storage{from={tables.ORDERS}}
return Order
"#;

#[test]
fn failed_explicit_source_and_independent_reference_proof_leave_id_readable() {
    let reader = r#"

local shop = tq.use('shop')
local v = shop.Order:with_namespace(tq.file_namespace('view'))
v.identifier = shop.Order.id.key[1]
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

    let broken = ITEMS.replace("TABLE", "tabel");
    let failing = Model::new(&[("demo/model.lua", reader), ("demo/items.lua", &broken)]);
    let report = failing.rebuild();
    // Item explicitly names the broken table. Its cause is reported once.
    // Order independently requires a way to decode its item reference.
    let original = "demo/items.lua:9: unknown materialized_as option tabel";
    let missing = "demo/items.lua:19: Order.item: у Item нет физической реализации";
    assert_eq!(sites(&failing, &report), [original, missing], "{report}");

    // The reader needs neither the reference nor either storage proof.
    let reply = compile(&failing);
    let sql = reply["result"]["sql"]
        .as_str()
        .unwrap_or_else(|| panic!("{reply}"));
    assert!(sql.contains("orders") && !sql.contains("ITEM_ID"), "{sql}");

    // A second publication can satisfy Order, but cannot repair the
    // explicit Item requirement by substituting a different table.
    let alternative = broken.replace(
        "return Order",
        r#"local other = shop.Item:materialized_as{database = 'fixture', table = 'other'}
other.ID = Item.id.key[1]
tables.OTHER = other
return Order"#,
    );
    let report = failing.save("demo/items.lua", &alternative);
    assert_eq!(sites(&failing, &report), [original], "{report}");
}

#[test]
fn second_default_namespace_names_the_first_call() {
    let model = Model::new(&[(
        "demo/model.lua",
        r#"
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
    let provider = r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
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
            "\n\nlocal shop = tq.use('shop', {{{options}}})\nreturn shop.Item\n"
        );
        let model = Model::new(&[("demo/model.lua", &source), ("demo/provider.lua", provider)]);
        assert_eq!(
            sites(&model, &model.rebuild()),
            [format!("demo/model.lua:3: {expected}")],
            "{options}"
        );
    }
    let source = "\n\nlocal shop = tq.use('shop', {only = {'amount', 'name'}, hide = {'name'}, rename = {amount = 'total'}, prefix = 'p_'})\nreturn shop.Item\n";
    let model = Model::new(&[("demo/model.lua", source), ("demo/provider.lua", provider)]);
    assert_eq!(sites(&model, &model.rebuild()), Vec::<String>::new());
    // Declaring the name in the namespace repairs the import without editing it.
    let source = "\n\nlocal shop = tq.use('shop', {hide = {'missing'}})\nreturn shop.Item\n";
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

/// Namespace views share the `tq.use` option rule (§7.3): a view names metrics
/// only, never object-only names. It is checked once, at the call that creates
/// it, whether it is used by `tq.use`, by `include` or not at all.
#[test]
fn namespace_view_options_name_only_existing_metrics() {
    let provider = r#"
local shop = tq.namespace('shop')
shop.Item = tq.dimension{key=tq.Integer}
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
        for consumer in [
            "tq.use(view)",
            "tq.namespace('public'):include(view)",
            "local unused = true",
        ] {
            let source = format!(
                "\n\nlocal view = tq.namespace('shop'):{view}\n{consumer}\nreturn tq.namespace('shop').Item\n"
            );
            let model = Model::new(&[("demo/model.lua", &source), ("demo/provider.lua", provider)]);
            let expected = if expected.is_empty() {
                Vec::new()
            } else {
                vec![format!(
                    "demo/model.lua:3: namespace view option {expected} in namespace shop"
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
